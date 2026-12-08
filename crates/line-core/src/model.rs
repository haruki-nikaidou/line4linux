//! Domain entities: messages, contacts, profiles, chats, read markers, E2EE and send state.
//!
//! Research: `docs/src/prepare/line-api.md` §5.2 (`Message`), §5.5 (`Contact`, `Profile`),
//! §5.6 (`Chat`, `GroupExtra`), §4.4 (plaintext consent); `e2ee.md` §18 (E2EE state).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::content::{ContentMetadata, ContentType};
use crate::id::{ChatId, ClientMsgId, MessageId, Mid, Timestamp};
use crate::macros::open_i32_enum;
use crate::reaction::Reaction;
use crate::redacted::Redacted;

open_i32_enum! {
    /// `Message.messageRelationType`.
    pub enum RelationType {
        /// Forwarded from `related`.
        Forward = 0,
        /// Automatic reply.
        AutoReply = 1,
        /// Subordinate message.
        Subordinate = 2,
        /// Reply to `related`.
        Reply = 3,
    }
}

/// `relatedMessageId` + `messageRelationType` of a message (reply or forward target).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RelatedMessage {
    /// The target message.
    pub id: MessageId,
    /// How it relates.
    pub relation: RelationType,
}

/// Letter Sealing version of a sealed message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SealVersion {
    /// Letter Sealing v1 (AES-CBC + MAC).
    V1,
    /// Letter Sealing v2 (AES-GCM).
    V2,
}

/// Why a sealed message could not be opened (`e2ee.md` §16, §18).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DecryptFailure {
    /// The sender or receiver key id is unknown (rejected, never guessed).
    UnknownKeyId,
    /// The peer or group key needed could not be obtained.
    MissingKey,
    /// The MAC or GCM tag did not verify.
    AuthenticationFailed,
    /// Chunks or payload JSON are malformed.
    Malformed,
    /// An `e2eeVersion` this build does not implement.
    UnsupportedVersion,
}

/// End-to-end encryption state of one message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum E2eeState {
    /// Sent or received without Letter Sealing.
    Plain,
    /// Sealed and successfully opened.
    Sealed(SealVersion),
    /// Sealed but could not be opened; the message has no text.
    CannotDecrypt {
        /// Why.
        reason: DecryptFailure,
    },
}

/// A message as stored by the engine and shown by the GUI.
///
/// Invariants: `chat` follows [`ChatId::for_message`]; `metadata` never holds key material;
/// `text` is the plaintext (opened if it was sealed) and is `None` for non-text content or
/// when it could not be decrypted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    /// Server id.
    pub id: MessageId,
    /// The conversation it belongs to.
    pub chat: ChatId,
    /// Sender (`from`).
    pub from: Mid,
    /// Recipient (`to`): peer, group or room.
    pub to: Mid,
    /// `createdTime`.
    pub created_at: Timestamp,
    /// `contentType`.
    pub content_type: ContentType,
    /// Plaintext body.
    pub text: Option<Redacted<String>>,
    /// `contentMetadata` without key material.
    pub metadata: ContentMetadata,
    /// Reply or forward target.
    pub related: Option<RelatedMessage>,
    /// Current reactions.
    pub reactions: Vec<Reaction>,
    /// Group read count, when known.
    pub read_count: Option<u32>,
    /// Encryption state.
    pub e2ee: E2eeState,
    /// Unsent by its sender (送信取消); the local copy is kept.
    pub unsent: bool,
    /// Set on our own messages sent from this client, to match the pending bubble.
    pub client_msg_id: Option<ClientMsgId>,
}

open_i32_enum! {
    /// `Contact.status`.
    pub enum ContactStatus {
        /// `UNSPECIFIED`.
        Unspecified = 0,
        /// `FRIEND`.
        Friend = 1,
        /// `FRIEND_BLOCKED`.
        FriendBlocked = 2,
        /// `RECOMMEND`.
        Recommend = 3,
        /// `RECOMMEND_BLOCKED`.
        RecommendBlocked = 4,
        /// `DELETED`.
        Deleted = 5,
        /// `DELETED_BLOCKED`.
        DeletedBlocked = 6,
    }
}

open_i32_enum! {
    /// `Contact.relation`.
    pub enum ContactRelation {
        /// `ONEWAY`.
        OneWay = 0,
        /// `BOTH`.
        Both = 1,
        /// `NOT_REGISTERED`.
        NotRegistered = 2,
    }
}

/// Subset of `Contact` the client shows (no phone numbers or e-mail addresses).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Contact {
    /// The contact's mid.
    pub mid: Mid,
    /// `displayName` as the contact set it.
    pub display_name: String,
    /// `displayNameOverridden`: our own name for the contact.
    pub display_name_override: Option<String>,
    /// `statusMessage`.
    pub status_message: Option<String>,
    /// `picturePath` (append to the profile CDN host; fetched by the daemon).
    pub picture_path: Option<String>,
    /// Friendship / block state.
    pub status: ContactStatus,
    /// Relation, when sent.
    pub relation: Option<ContactRelation>,
    /// Marked as favourite.
    pub favorite: bool,
}

impl Contact {
    /// The name to show: our override, else the contact's own display name.
    pub fn name(&self) -> &str {
        self.display_name_override
            .as_deref()
            .unwrap_or(&self.display_name)
    }
}

/// Subset of our own `Profile`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Profile {
    /// Our mid.
    pub mid: Mid,
    /// `displayName`.
    pub display_name: String,
    /// `statusMessage`.
    pub status_message: Option<String>,
    /// `picturePath`.
    pub picture_path: Option<String>,
}

/// Subset of `GroupExtra`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupExtra {
    /// `creator`.
    pub creator: Option<Mid>,
    /// `memberMids` with join time.
    pub members: BTreeMap<Mid, Timestamp>,
    /// `inviteeMids` with invitation time.
    pub invitees: BTreeMap<Mid, Timestamp>,
    /// `preventedJoinByTicket`.
    pub prevented_join_by_ticket: bool,
    /// `autoName`: the name is generated from member names.
    pub auto_name: bool,
}

/// Subset of `Chat` (groups and rooms; 1:1 chats have no `Chat` object).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chat {
    /// `chatMid`.
    pub id: ChatId,
    /// `chatName`.
    pub name: String,
    /// `picturePath`.
    pub picture_path: Option<String>,
    /// `createdTime`.
    pub created_at: Option<Timestamp>,
    /// `notificationDisabled`.
    pub notifications_disabled: bool,
    /// `favoriteTimestamp`, when favourite.
    pub favorite_at: Option<Timestamp>,
    /// `extra.groupExtra`.
    pub group: Option<GroupExtra>,
}

/// Someone read a chat up to a message (`NOTIFIED_READ_MESSAGE`), or we did
/// (`SEND_CHAT_CHECKED`, `reader` = our mid).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ReadMarker {
    /// The chat.
    pub chat: ChatId,
    /// Who read.
    pub reader: Mid,
    /// Last message read (inclusive).
    pub up_to: MessageId,
}

/// A displayable fingerprint of a peer's E2EE public key, computed by the engine.
/// Public data, not a secret.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct KeyFingerprint(pub String);

/// The user's answer to "send without encryption?" for one chat (owner decision
/// 2026-12-03, `line-api.md` §4.4): asked once per chat, then stored.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PlaintextConsent {
    /// Not asked yet; a plain send waits for the answer.
    #[default]
    NotAsked,
    /// The user allowed plain sends in this chat.
    Granted,
    /// The user refused; plain sends fail.
    Refused,
}

/// Why an outgoing message failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SendFailure {
    /// The chat cannot be sealed and the user refused plaintext.
    PlaintextRefused,
    /// Rate limited; retry later.
    RateLimited,
    /// Network or server unavailable.
    Network,
    /// The local media file could not be read.
    MediaUnreadable,
    /// The server rejected the message with this `TalkException` code.
    Rejected {
        /// `TalkException.code`.
        code: i32,
    },
}

/// Lifecycle of an outgoing message in the engine's send queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SendState {
    /// Waiting in the queue.
    Queued,
    /// The chat cannot be sealed; waiting for the user's plaintext consent.
    AwaitingConsent,
    /// Being sent (media upload or RPC in flight).
    Sending,
    /// Accepted by the server under this id.
    Sent {
        /// The server id.
        id: MessageId,
    },
    /// Failed; the GUI may retry or discard it.
    Failed {
        /// Why.
        reason: SendFailure,
    },
}
