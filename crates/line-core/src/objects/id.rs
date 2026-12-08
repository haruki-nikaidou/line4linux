//! Identifiers: mids, chat ids, message ids, client message ids and timestamps.
//!
//! Research: `docs/src/prepare/line-api.md` §5.1 (mids), §5.2 (chat-id rule) and
//! `line-protocol.md` §1.4 (message ids are decimal `i64` strings on the wire).

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use thiserror::Error;
use uuid::Uuid;

/// Kind of a [`Mid`], given by its one-letter prefix (`MIDType` in the IDL).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum MidType {
    /// `u`, a user (`USER = 0`).
    User,
    /// `r`, a legacy multi-user room (`ROOM = 1`).
    Room,
    /// `c`, a group chat (`GROUP = 2`).
    Group,
    /// `s`, an OpenChat community (`SQUARE = 3`, post-MVP).
    Square,
    /// `m`, an OpenChat room (`SQUARE_CHAT = 4`, post-MVP).
    SquareChat,
    /// `p`, an OpenChat member (`SQUARE_MEMBER = 5`, post-MVP).
    SquareMember,
    /// `v`, a bot (`BOT = 6`).
    Bot,
    /// `t`, an OpenChat thread (`SQUARE_THREAD = 7`, post-MVP).
    SquareThread,
}

impl MidType {
    /// The one-letter prefix of mids of this kind.
    pub const fn prefix(self) -> char {
        match self {
            MidType::User => 'u',
            MidType::Room => 'r',
            MidType::Group => 'c',
            MidType::Square => 's',
            MidType::SquareChat => 'm',
            MidType::SquareMember => 'p',
            MidType::Bot => 'v',
            MidType::SquareThread => 't',
        }
    }

    /// The kind for a prefix letter, if it is one.
    pub const fn from_prefix(prefix: u8) -> Option<Self> {
        Some(match prefix {
            b'u' => MidType::User,
            b'r' => MidType::Room,
            b'c' => MidType::Group,
            b's' => MidType::Square,
            b'm' => MidType::SquareChat,
            b'p' => MidType::SquareMember,
            b'v' => MidType::Bot,
            b't' => MidType::SquareThread,
            _ => return None,
        })
    }

    /// The IDL `MIDType` value.
    pub const fn to_i32(self) -> i32 {
        match self {
            MidType::User => 0,
            MidType::Room => 1,
            MidType::Group => 2,
            MidType::Square => 3,
            MidType::SquareChat => 4,
            MidType::SquareMember => 5,
            MidType::Bot => 6,
            MidType::SquareThread => 7,
        }
    }

    /// The kind for an IDL `MIDType` value.
    pub const fn from_i32(value: i32) -> Option<Self> {
        Some(match value {
            0 => MidType::User,
            1 => MidType::Room,
            2 => MidType::Group,
            3 => MidType::Square,
            4 => MidType::SquareChat,
            5 => MidType::SquareMember,
            6 => MidType::Bot,
            7 => MidType::SquareThread,
            _ => return None,
        })
    }
}

/// Why a string is not a [`Mid`]. Never echoes the input (it may be personal data).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum MidError {
    /// A mid is exactly 33 bytes: a prefix and 32 hex digits.
    #[error("a mid is 33 characters long, got {0}")]
    Length(usize),
    /// The first character is not a known `MIDType` prefix.
    #[error("unknown mid prefix")]
    UnknownPrefix,
    /// The 32 characters after the prefix are not all lowercase hex digits.
    #[error("a mid body must be 32 lowercase hex digits")]
    NotLowerHex,
}

/// A LINE member id: one prefix letter ([`MidType`]) and 32 lowercase hex digits.
///
/// Anything else (uppercase hex, other lengths, unknown prefixes) is rejected, both by
/// [`Mid::parse`] and by deserialization.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Mid(Box<str>);

impl Mid {
    /// Length of every mid in bytes.
    pub const LEN: usize = 33;

    /// Validates and copies a mid.
    pub fn parse(s: &str) -> Result<Self, MidError> {
        Self::validate(s)?;
        Ok(Mid(s.into()))
    }

    fn validate(s: &str) -> Result<MidType, MidError> {
        let bytes = s.as_bytes();
        if bytes.len() != Self::LEN {
            return Err(MidError::Length(bytes.len()));
        }
        let kind = MidType::from_prefix(bytes[0]).ok_or(MidError::UnknownPrefix)?;
        if !bytes[1..]
            .iter()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b))
        {
            return Err(MidError::NotLowerHex);
        }
        Ok(kind)
    }

    /// The kind given by the prefix.
    pub fn kind(&self) -> MidType {
        // Validated on construction.
        MidType::from_prefix(self.0.as_bytes()[0]).expect("mid prefix validated on construction")
    }

    /// The mid as sent on the wire.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Mid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Mid({})", self.0)
    }
}

impl fmt::Display for Mid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for Mid {
    type Err = MidError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Mid::parse(s)
    }
}

impl TryFrom<String> for Mid {
    type Error = MidError;

    fn try_from(s: String) -> Result<Self, Self::Error> {
        Self::validate(&s)?;
        Ok(Mid(s.into_boxed_str()))
    }
}

impl AsRef<str> for Mid {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl Serialize for Mid {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for Mid {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Mid::try_from(s).map_err(serde::de::Error::custom)
    }
}

/// Which kind of conversation a [`ChatId`] names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ChatKind {
    /// A 1:1 chat; the chat id is the peer's mid (a user or a bot).
    Peer,
    /// A group chat (`c…`).
    Group,
    /// A legacy multi-user room (`r…`).
    Room,
}

/// Why a mid cannot name a chat.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum ChatIdError {
    /// The mid is not a user, bot, group or room (OpenChat is post-MVP).
    #[error("a {0:?} mid does not name a chat")]
    NotAChat(MidType),
    /// The mid itself is invalid.
    #[error(transparent)]
    Mid(#[from] MidError),
}

/// The id of a conversation (the message-box id).
///
/// For a group or room it is the group or room mid; for a 1:1 chat it is the **peer's**
/// mid, never our own (`line-api.md` §5.2, §5.6).
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "Mid", into = "Mid")]
pub struct ChatId(Mid);

impl ChatId {
    /// Wraps a mid that can name a chat (user, bot, group or room).
    pub fn new(mid: Mid) -> Result<Self, ChatIdError> {
        match mid.kind() {
            MidType::User | MidType::Bot | MidType::Group | MidType::Room => Ok(ChatId(mid)),
            other => Err(ChatIdError::NotAChat(other)),
        }
    }

    /// Parses a chat id from its wire string.
    pub fn parse(s: &str) -> Result<Self, ChatIdError> {
        ChatId::new(Mid::parse(s)?)
    }

    /// The chat a message belongs to: `to` for a group or room; for a 1:1 chat `to` when
    /// we sent it (`from == me`), else `from` (`line-api.md` §5.2).
    pub fn for_message(from: &Mid, to: &Mid, me: &Mid) -> Result<Self, ChatIdError> {
        match to.kind() {
            MidType::Group | MidType::Room => ChatId::new(to.clone()),
            _ if from == me => ChatId::new(to.clone()),
            _ => ChatId::new(from.clone()),
        }
    }

    /// The kind of conversation.
    pub fn kind(&self) -> ChatKind {
        match self.0.kind() {
            MidType::Group => ChatKind::Group,
            MidType::Room => ChatKind::Room,
            _ => ChatKind::Peer,
        }
    }

    /// The underlying mid (peer, group or room).
    pub fn mid(&self) -> &Mid {
        &self.0
    }

    /// The wire string.
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl TryFrom<Mid> for ChatId {
    type Error = ChatIdError;

    fn try_from(mid: Mid) -> Result<Self, Self::Error> {
        ChatId::new(mid)
    }
}

impl From<ChatId> for Mid {
    fn from(chat: ChatId) -> Mid {
        chat.0
    }
}

impl fmt::Debug for ChatId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ChatId({})", self.0.as_str())
    }
}

impl fmt::Display for ChatId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0.as_str())
    }
}

impl FromStr for ChatId {
    type Err = ChatIdError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        ChatId::parse(s)
    }
}

/// Why a string or number is not a [`MessageId`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum MessageIdError {
    /// Not a canonical decimal number (digits only, no sign, no leading zero).
    #[error("a message id is a canonical positive decimal number")]
    NotDecimal,
    /// Zero, negative, or larger than `i64::MAX`.
    #[error("a message id is in 1..=i64::MAX")]
    OutOfRange,
}

/// A server message id: a positive `i64`, sent as a decimal string in `Message.id` and as
/// a plain `i64` in other RPCs (`line-api.md` §4.4, `line-protocol.md` §1.4).
///
/// Serde (IPC) uses the `i64`; [`FromStr`] / [`fmt::Display`] are the canonical wire string.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "i64", into = "i64")]
pub struct MessageId(i64);

impl MessageId {
    /// Wraps a positive id.
    pub const fn new(value: i64) -> Result<Self, MessageIdError> {
        if value > 0 {
            Ok(MessageId(value))
        } else {
            Err(MessageIdError::OutOfRange)
        }
    }

    /// The numeric id.
    pub const fn get(self) -> i64 {
        self.0
    }
}

impl TryFrom<i64> for MessageId {
    type Error = MessageIdError;

    fn try_from(value: i64) -> Result<Self, Self::Error> {
        MessageId::new(value)
    }
}

impl From<MessageId> for i64 {
    fn from(id: MessageId) -> i64 {
        id.0
    }
}

impl FromStr for MessageId {
    type Err = MessageIdError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let bytes = s.as_bytes();
        if bytes.is_empty() || !bytes.iter().all(u8::is_ascii_digit) || bytes[0] == b'0' {
            return Err(MessageIdError::NotDecimal);
        }
        let value: i64 = s.parse().map_err(|_| MessageIdError::OutOfRange)?;
        MessageId::new(value)
    }
}

impl fmt::Display for MessageId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

/// Our own id for an outgoing message, chosen by the GUI before it is sent.
///
/// It identifies the send across retries and lets the GUI match the server copy
/// ([`crate::Message::client_msg_id`]) to its pending bubble.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ClientMsgId(Uuid);

impl ClientMsgId {
    /// A fresh random (v4) id.
    pub fn new_random() -> Self {
        ClientMsgId(Uuid::new_v4())
    }

    /// Wraps an existing uuid.
    pub const fn from_uuid(uuid: Uuid) -> Self {
        ClientMsgId(uuid)
    }

    /// The uuid.
    pub const fn as_uuid(&self) -> &Uuid {
        &self.0
    }
}

impl fmt::Display for ClientMsgId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

/// Milliseconds since the Unix epoch (UTC), as LINE sends `createdTime` and friends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Timestamp(i64);

impl Timestamp {
    /// Wraps milliseconds since the epoch.
    pub const fn from_millis(millis: i64) -> Self {
        Timestamp(millis)
    }

    /// Milliseconds since the epoch.
    pub const fn millis(self) -> i64 {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const USER_A: &str = "u0123456789abcdef0123456789abcdef";
    const USER_B: &str = "ufedcba9876543210fedcba9876543210";
    const GROUP: &str = "c00112233445566778899aabbccddeeff";
    const ROOM: &str = "r00112233445566778899aabbccddeeff";

    fn mid(s: &str) -> Mid {
        Mid::parse(s).unwrap()
    }

    #[test]
    fn mid_parsing_accepts_every_prefix_and_rejects_the_rest() {
        for (prefix, kind) in [
            ('u', MidType::User),
            ('r', MidType::Room),
            ('c', MidType::Group),
            ('s', MidType::Square),
            ('m', MidType::SquareChat),
            ('p', MidType::SquareMember),
            ('v', MidType::Bot),
            ('t', MidType::SquareThread),
        ] {
            let s = format!("{prefix}{}", "0a".repeat(16));
            let m = Mid::parse(&s).unwrap();
            assert_eq!(m.kind(), kind);
            assert_eq!(kind.prefix(), prefix);
            assert_eq!(MidType::from_i32(kind.to_i32()), Some(kind));
            assert_eq!(m.as_str(), s);
        }
        assert_eq!(Mid::parse(""), Err(MidError::Length(0)));
        assert_eq!(Mid::parse(&USER_A[..32]), Err(MidError::Length(32)));
        assert_eq!(Mid::parse(&format!("{USER_A}0")), Err(MidError::Length(34)));
        assert_eq!(
            Mid::parse("x0123456789abcdef0123456789abcdef"),
            Err(MidError::UnknownPrefix)
        );
        assert_eq!(
            Mid::parse("u0123456789ABCDEF0123456789abcdef"),
            Err(MidError::NotLowerHex)
        );
        assert_eq!(
            Mid::parse("u0123456789abcdeg0123456789abcdef"),
            Err(MidError::NotLowerHex)
        );
        // 33 bytes but multi-byte characters.
        assert_eq!(
            Mid::parse("uあ23456789abcdef0123456789abcde"),
            Err(MidError::NotLowerHex)
        );
    }

    #[test]
    fn mid_deserialization_validates() {
        let ok: Mid = serde_json::from_str(&format!("\"{USER_A}\"")).unwrap();
        assert_eq!(ok, mid(USER_A));
        assert!(serde_json::from_str::<Mid>("\"u123\"").is_err());
        assert_eq!(serde_json::to_string(&ok).unwrap(), format!("\"{USER_A}\""));
    }

    #[test]
    fn chat_id_rule_incoming_and_outgoing_one_to_one() {
        let me = mid(USER_A);
        let peer = mid(USER_B);
        // Incoming: the peer sent it to us, so the chat is the sender.
        let incoming = ChatId::for_message(&peer, &me, &me).unwrap();
        assert_eq!(incoming.mid(), &peer);
        assert_eq!(incoming.kind(), ChatKind::Peer);
        // Outgoing (also from another of our devices): the chat is the recipient.
        let outgoing = ChatId::for_message(&me, &peer, &me).unwrap();
        assert_eq!(outgoing, incoming);
    }

    #[test]
    fn chat_id_rule_groups_and_rooms_use_to() {
        let me = mid(USER_A);
        let peer = mid(USER_B);
        for (to, kind) in [(mid(GROUP), ChatKind::Group), (mid(ROOM), ChatKind::Room)] {
            let incoming = ChatId::for_message(&peer, &to, &me).unwrap();
            let outgoing = ChatId::for_message(&me, &to, &me).unwrap();
            assert_eq!(incoming.mid(), &to);
            assert_eq!(outgoing.mid(), &to);
            assert_eq!(incoming.kind(), kind);
        }
    }

    #[test]
    fn chat_id_rejects_openchat_mids() {
        let square = mid(&format!("s{}", "0".repeat(32)));
        assert_eq!(
            ChatId::new(square),
            Err(ChatIdError::NotAChat(MidType::Square))
        );
    }

    #[test]
    fn message_id_wire_form() {
        let id: MessageId = "618946633287860670".parse().unwrap();
        assert_eq!(id.get(), 618_946_633_287_860_670);
        assert_eq!(id.to_string(), "618946633287860670");
        assert_eq!("".parse::<MessageId>(), Err(MessageIdError::NotDecimal));
        assert_eq!("-1".parse::<MessageId>(), Err(MessageIdError::NotDecimal));
        assert_eq!("+1".parse::<MessageId>(), Err(MessageIdError::NotDecimal));
        assert_eq!("012".parse::<MessageId>(), Err(MessageIdError::NotDecimal));
        assert_eq!("0".parse::<MessageId>(), Err(MessageIdError::NotDecimal));
        assert_eq!(
            "9223372036854775808".parse::<MessageId>(),
            Err(MessageIdError::OutOfRange)
        );
        assert_eq!(MessageId::new(0), Err(MessageIdError::OutOfRange));
        assert!(serde_json::from_str::<MessageId>("-5").is_err());
    }
}
