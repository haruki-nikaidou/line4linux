//! Sync operations → the domain changes to persist: the `OpType` mapping.
//!
//! Research: `docs/src/prepare/line-api.md` §5.7 (`Operation`, the `OpType` table and its
//! params), §4.9 (calls are shown as missed calls only); `e2ee.md` §4.4 (our own key replaced
//! on the phone → re-login), §18 (sealed messages go to the receive pipeline). Contract:
//! `docs/src/architecture/service.md` ("Operation decoding").
//!
//! [`OperationDecoder`] is what the engine's [`SyncHandler::decode`](super::SyncHandler::decode)
//! runs. Sealed messages are opened by a [`ReceivePipeline`]; our own sends are recognised by
//! their `reqSeq` through [`SentEchoes`].

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use line_api::{ApiError, ReqSeq, TalkApi};
use line_core::{
    ChatId, ChatKind, ContentMetadata, ContentType, DomainEvent, E2eeState, MembershipChange,
    Message, MessageId, Mid, MidType, PredefinedReaction, Reaction, ReactionChange, ReactionKind,
    ReadMarker, Redacted, RelatedMessage, RelationType, Timestamp,
};
use line_protocol::idl::{self, OpType, Operation, ServiceCode};
use tracing::{debug, warn};

use super::SyncError;
use crate::rich;
use crate::store::{MessageRepo, SyncChange};

/// What the E2EE receive pipeline made of a sealed message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Opened {
    /// `Sealed(version)` when it opened, `CannotDecrypt { reason }` when it did not.
    pub e2ee: E2eeState,
    /// The plaintext text of a text message; `None` for other content and on failure.
    pub text: Option<Redacted<String>>,
    /// Entries recovered from the payload (`REPLACE`, `FILE_NAME`, …), set over the envelope's
    /// `contentMetadata`. Key material never gets in: [`ContentMetadata`] drops it.
    pub metadata: ContentMetadata,
}

/// Opens sealed messages (`e2ee.md` §18, receive pipeline): key selection, Letter Sealing v1/v2,
/// the payload, replay and TOFU state.
///
/// Contract: a message that cannot be opened (unknown key id, failed MAC or tag, malformed
/// chunks or payload) is `Ok` with `E2eeState::CannotDecrypt`, so the message is still stored
/// and shown. An `Err` (a key fetch that may succeed later) fails the whole batch, which the
/// sync loop polls again after its back-off. `Ok(None)` drops the message (a possible replay,
/// `e2ee.md` §16 D6); it is neither stored nor shown.
pub trait ReceivePipeline: Send {
    /// Opens `message`, whose `chunks` hold at least five entries ([`is_sealed`]).
    fn open(
        &mut self,
        message: &idl::Message,
    ) -> impl Future<Output = Result<Option<Opened>, SyncError>> + Send;
}

/// Whether `message` is sealed: five or more `chunks` (`e2ee.md` §18 step 1).
pub fn is_sealed(message: &idl::Message) -> bool {
    message
        .chunks
        .as_ref()
        .is_some_and(|chunks| chunks.len() >= 5)
}

/// The `reqSeq` values of our own `sendMessage` calls whose `SEND_MESSAGE` echo has not
/// arrived yet (`line-api.md` §5.7: drop the echo of a send we made).
///
/// The send pipeline calls [`expect`](SentEchoes::expect) before the request goes out and
/// [`forget`](SentEchoes::forget) when it gives the message up; the decoder drops the
/// matching echo once. An echo matches only when its `to` is the chat we sent to, because
/// another device numbers its requests on its own and may reuse the value. Clones share the
/// set. It is not persisted: an echo that arrives after a restart is stored like any other
/// message from another device.
#[derive(Debug, Clone, Default)]
pub struct SentEchoes {
    pending: Arc<Mutex<HashMap<i32, ChatId>>>,
}

impl SentEchoes {
    /// An empty set.
    pub fn new() -> Self {
        Self::default()
    }

    /// A `sendMessage` to `chat` is about to go out with `seq`.
    pub fn expect(&self, seq: ReqSeq, chat: ChatId) {
        self.lock().insert(seq.get(), chat);
    }

    /// The send with `seq` was given up; its echo, if any, is no longer ours to drop.
    pub fn forget(&self, seq: ReqSeq) {
        self.lock().remove(&seq.get());
    }

    /// Whether the `SEND_MESSAGE` with `req_seq` to `to` echoes one of our sends; a match is
    /// consumed.
    fn take(&self, req_seq: i32, to: Option<&str>) -> bool {
        let mut pending = self.lock();
        let ours = pending
            .get(&req_seq)
            .is_some_and(|chat| Some(chat.as_str()) == to);
        if ours {
            pending.remove(&req_seq);
        }
        ours
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<i32, ChatId>> {
        self.pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// Turns sync operations into [`SyncChange`]s (`line-api.md` §5.7).
///
/// - Messages (25, 26, edits 158/159) become `MessageUpserted`; sealed ones are opened by the
///   [`ReceivePipeline`] first. A `SEND_MESSAGE` whose `reqSeq` is in [`SentEchoes`] is
///   dropped: the send pipeline stores that message itself.
/// - Read state (40, 55) becomes `Read`; unsends (64/65) `MessageUnsent` (the local copy is
///   kept); reactions (139/140) `ReactionChanged`, with `curr: null` as `None`.
/// - Membership (60, 61, 123–133) becomes `Membership`; chat ops (120–122), and membership
///   ops whose member params are missing, re-fetch the chat (`ChatUpdated`); 41 removes it.
/// - Contact ops (2, 4–7, 49) re-fetch the contact (`ContactUpdated`), or our profile
///   (`ProfileUpdated`) for our own mid and for 1.
/// - An incoming call (50) is a `MissedCall`: this client cannot answer calls. Its cancel
///   (51) adds nothing.
/// - 72/77 naming our own mid are `OwnKeyChanged` (re-login notice).
/// - Anything else, and operations whose params do not parse, are skipped with only their
///   type logged.
///
/// Re-fetches are collected over the batch, made once per kind (`getProfile`, `getContactsV2`,
/// `getChats`) and appended after the other changes, so the fetched state never hides a
/// membership change of the same batch. A re-fetch the server refuses for good (`NotFound`,
/// `InvalidRequest`, `NotCapable`) is skipped; any other error fails the batch.
pub struct OperationDecoder<A, S, P> {
    me: Mid,
    api: A,
    store: S,
    pipeline: P,
    echoes: SentEchoes,
}

impl<A, S, P> OperationDecoder<A, S, P>
where
    A: TalkApi,
    S: MessageRepo,
    P: ReceivePipeline,
{
    /// A decoder for the account `me`: `api` re-fetches contacts, chats and our profile,
    /// `store` finds the chat of a message an operation refers to.
    pub fn new(me: Mid, api: A, store: S, pipeline: P, echoes: SentEchoes) -> Self {
        OperationDecoder {
            me,
            api,
            store,
            pipeline,
            echoes,
        }
    }

    /// The changes of `operations` (in server order), in order.
    pub async fn decode(
        &mut self,
        operations: Vec<Operation>,
    ) -> Result<Vec<SyncChange>, SyncError> {
        let mut batch = Batch::default();
        for op in operations {
            let Some(ty) = op.r#type else {
                debug!("skipping an operation without a type");
                continue;
            };
            if self.operation(ty, op, &mut batch).await?.is_none() {
                debug!(op_type = ty.0, "skipping a malformed operation");
            }
        }
        self.refresh(&mut batch).await?;
        Ok(batch.changes)
    }

    /// Decodes one operation into `batch`; `None` when its params do not parse.
    async fn operation(
        &mut self,
        ty: OpType,
        op: Operation,
        batch: &mut Batch,
    ) -> Result<Option<()>, SyncError> {
        let at = Timestamp::from_millis(op.created_time.unwrap_or_default());
        let (p1, p2, p3) = (
            op.param1.as_deref(),
            op.param2.as_deref(),
            op.param3.as_deref(),
        );
        let me = &self.me;
        let decoded = match ty {
            OpType::SEND_MESSAGE
            | OpType::RECEIVE_MESSAGE
            | OpType::EDIT_MESSAGE
            | OpType::NOTIFIED_EDIT_MESSAGE => {
                let Some(wire) = op.message else {
                    return Ok(None);
                };
                if ty == OpType::SEND_MESSAGE
                    && op
                        .req_seq
                        .is_some_and(|seq| self.echoes.take(seq, wire.to.as_deref()))
                {
                    debug!("dropping the echo of our own send");
                    return Ok(Some(()));
                }
                let own = matches!(ty, OpType::SEND_MESSAGE | OpType::EDIT_MESSAGE);
                let Some(message) = self.message(wire, own, at).await? else {
                    return Ok(None);
                };
                batch.chats.insert(message.id, message.chat.clone());
                batch.push(at, DomainEvent::MessageUpserted(message));
                Some(())
            }
            OpType::DESTROY_MESSAGE | OpType::NOTIFIED_DESTROY_MESSAGE => {
                let Some(message) = message_id(p2) else {
                    return Ok(None);
                };
                let hint = chat(p1);
                let Some(chat) = self.chat_of(message, hint, batch).await? else {
                    return Ok(None);
                };
                batch.push(at, DomainEvent::MessageUnsent { chat, message });
                Some(())
            }
            OpType::SEND_REACTION | OpType::NOTIFIED_SEND_REACTION => {
                let (Some(message), Some(change)) = (
                    message_id(p1),
                    p2.and_then(|p| ReactionChange::parse(p).ok()),
                ) else {
                    return Ok(None);
                };
                let actor = if ty == OpType::SEND_REACTION {
                    Some(me.clone())
                } else {
                    // A missing actor can only be inferred in a 1:1 chat, where `chatMid` is
                    // the peer (beeper `resolveReactionSenderMID`).
                    user(p3).or_else(|| {
                        (p3.is_none_or(str::is_empty)
                            && change.chat_mid.kind() == MidType::User
                            && &change.chat_mid != me)
                            .then(|| change.chat_mid.clone())
                    })
                };
                let Some(actor) = actor else {
                    return Ok(None);
                };
                let hint = ChatId::for_message(&actor, &change.chat_mid, me).ok();
                let Some(chat) = self.chat_of(message, hint, batch).await? else {
                    return Ok(None);
                };
                batch.push(
                    at,
                    DomainEvent::ReactionChanged {
                        chat,
                        message,
                        actor,
                        reaction: change.current,
                    },
                );
                Some(())
            }
            _ => self.state_operation(ty, at, [p1, p2, p3], batch),
        };
        Ok(decoded)
    }

    /// Operations that need neither the store nor the receive pipeline.
    fn state_operation(
        &self,
        ty: OpType,
        at: Timestamp,
        [p1, p2, p3]: [Option<&str>; 3],
        batch: &mut Batch,
    ) -> Option<()> {
        let me = &self.me;
        let membership =
            |batch: &mut Batch, chat: &ChatId, member: Mid, change: MembershipChange| {
                batch.push(
                    at,
                    DomainEvent::Membership {
                        chat: chat.clone(),
                        member,
                        change,
                    },
                );
            };
        // Members named by `param`, or a re-fetch of the chat when there are none.
        let members_or_refresh =
            |batch: &mut Batch, chat: ChatId, param: Option<&str>, change: &MembershipChange| {
                let members = members(param);
                if members.is_empty() {
                    batch.refresh_chat(chat, at);
                    return;
                }
                for member in members {
                    membership(batch, &chat, member, change.clone());
                }
            };
        match ty {
            OpType::SEND_CHAT_CHECKED => {
                let chat = chat(p1).filter(|chat| chat.mid() != me)?;
                let up_to = message_id(p2)?;
                batch.push(
                    at,
                    DomainEvent::Read(ReadMarker {
                        chat,
                        reader: me.clone(),
                        up_to,
                    }),
                );
            }
            OpType::NOTIFIED_READ_MESSAGE => {
                let (chat_mid, reader, up_to) = (mid(p1)?, user(p2)?, message_id(p3)?);
                // In a 1:1 chat the reader is the peer, whichever mid `chatMid` holds.
                let chat = ChatId::for_message(&reader, &chat_mid, me)
                    .ok()
                    .filter(|chat| chat.mid() != me)?;
                batch.push(
                    at,
                    DomainEvent::Read(ReadMarker {
                        chat,
                        reader,
                        up_to,
                    }),
                );
            }
            OpType::SEND_CHAT_REMOVED => {
                let chat = chat(p1).filter(|chat| chat.mid() != me)?;
                batch.push(at, DomainEvent::ChatRemoved { chat });
            }
            OpType::NOTIFIED_JOIN_CHAT => {
                let chat = group(p1)?;
                members_or_refresh(batch, chat, p2, &MembershipChange::Joined);
            }
            OpType::NOTIFIED_LEAVE_CHAT => {
                // The chat and the member come in either order (beeper checks the prefix).
                let (chat, member) = match group(p1) {
                    Some(chat) => (chat, p2),
                    None => (group(p2)?, p1),
                };
                members_or_refresh(batch, chat, member, &MembershipChange::Left);
            }
            OpType::CREATE_CHAT | OpType::UPDATE_CHAT | OpType::NOTIFIED_UPDATE_CHAT => {
                batch.refresh_chat(group(p1)?, at);
            }
            OpType::INVITE_INTO_CHAT | OpType::NOTIFIED_INVITE_INTO_CHAT => {
                let chat = group(p1)?;
                let invitees = members(p3);
                // An invitation for us brings a chat we may not know yet.
                if invitees.is_empty() || invitees.contains(me) {
                    batch.refresh_chat(chat.clone(), at);
                }
                for invitee in invitees {
                    membership(batch, &chat, invitee, MembershipChange::Invited);
                }
            }
            OpType::CANCEL_CHAT_INVITATION | OpType::NOTIFIED_CANCEL_CHAT_INVITATION => {
                let chat = group(p1)?;
                members_or_refresh(batch, chat, p3, &MembershipChange::InvitationCancelled);
            }
            OpType::DELETE_SELF_FROM_CHAT => {
                membership(batch, &group(p1)?, me.clone(), MembershipChange::Left);
            }
            OpType::NOTIFIED_DELETE_SELF_FROM_CHAT => {
                let chat = group(p1)?;
                members_or_refresh(batch, chat, p2, &MembershipChange::Left);
            }
            OpType::ACCEPT_CHAT_INVITATION => {
                // We joined: the details of a chat we were only invited to are incomplete.
                let chat = group(p1)?;
                membership(batch, &chat, me.clone(), MembershipChange::Joined);
                batch.refresh_chat(chat, at);
            }
            OpType::NOTIFIED_ACCEPT_CHAT_INVITATION => {
                let chat = group(p1)?;
                members_or_refresh(batch, chat, p2, &MembershipChange::Joined);
            }
            OpType::REJECT_CHAT_INVITATION => {
                let chat = group(p1)?;
                membership(
                    batch,
                    &chat,
                    me.clone(),
                    MembershipChange::InvitationRejected,
                );
            }
            OpType::DELETE_OTHER_FROM_CHAT => {
                // We removed someone: the removed mid is `param3`, or `param2` (beeper).
                let chat = group(p1)?;
                let removed = Some(members(p3))
                    .filter(|removed| !removed.is_empty())
                    .unwrap_or_else(|| members(p2));
                let change = MembershipChange::Removed {
                    by: Some(me.clone()),
                };
                if removed.is_empty() {
                    batch.refresh_chat(chat.clone(), at);
                }
                for member in removed {
                    membership(batch, &chat, member, change.clone());
                }
            }
            OpType::NOTIFIED_DELETE_OTHER_FROM_CHAT => {
                let chat = group(p1)?;
                let change = MembershipChange::Removed { by: user(p2) };
                members_or_refresh(batch, chat, p3, &change);
            }
            OpType::UPDATE_PROFILE => batch.refresh_profile(at),
            OpType::NOTIFIED_UPDATE_PROFILE
            | OpType::ADD_CONTACT
            | OpType::NOTIFIED_ADD_CONTACT
            | OpType::BLOCK_CONTACT
            | OpType::UNBLOCK_CONTACT
            | OpType::UPDATE_CONTACT => {
                let mid =
                    mid(p1).filter(|mid| matches!(mid.kind(), MidType::User | MidType::Bot))?;
                if &mid == me {
                    batch.refresh_profile(at);
                } else {
                    batch.refresh_contact(mid, at);
                }
            }
            OpType::NOTIFIED_RECEIVED_CALL => {
                // `param1` is the caller (linejs `parseIncomingAudioCall`), or the call id
                // with the caller in `param2` (linejs `parseIncomingCall`).
                let caller = [p1, p2]
                    .into_iter()
                    .find_map(|param| user(param).filter(|caller| caller != me))?;
                batch.push(
                    at,
                    DomainEvent::MissedCall {
                        chat: ChatId::new(caller.clone()).ok()?,
                        caller,
                        at,
                    },
                );
            }
            OpType::REGISTER_E2EE_PUBLICKEY | OpType::NOTIFIED_E2EE_KEY_UPDATE => {
                // Which param holds the mid is unverified: any of them naming us counts.
                if [p1, p2, p3]
                    .into_iter()
                    .any(|param| mid(param).as_ref() == Some(me))
                {
                    batch.push(at, DomainEvent::OwnKeyChanged);
                } else {
                    // A peer's new key is noticed by the receive pipeline (TOFU) when a
                    // message sealed with it arrives.
                    debug!(op_type = ty.0, "ignoring a peer key operation");
                }
            }
            // The incoming call already became a missed call.
            OpType::CANCEL_CALL => debug!(op_type = ty.0, "ignoring operation"),
            _ => debug!(op_type = ty.0, "skipping an unhandled operation"),
        }
        Some(())
    }

    /// See [`wire_message`].
    async fn message(
        &mut self,
        wire: idl::Message,
        own: bool,
        at: Timestamp,
    ) -> Result<Option<Message>, SyncError> {
        wire_message(&self.me, &mut self.pipeline, wire, own, at).await
    }

    /// The chat of `message`: from this batch, else the store, else `hint` (an operation's
    /// chat param). `None` when none of them names a chat other than our own mid.
    async fn chat_of(
        &self,
        message: MessageId,
        hint: Option<ChatId>,
        batch: &Batch,
    ) -> Result<Option<ChatId>, SyncError> {
        if let Some(chat) = batch.chats.get(&message) {
            return Ok(Some(chat.clone()));
        }
        if let Some(stored) = self.store.message(message).await? {
            return Ok(Some(stored.chat));
        }
        Ok(hint.filter(|chat| chat.mid() != &self.me))
    }

    /// Fetches what the batch asked to re-fetch and appends it.
    async fn refresh(&self, batch: &mut Batch) -> Result<(), SyncError> {
        if let Some(at) = batch.profile
            && let Some(profile) = settle(self.api.get_profile().await)?
        {
            batch.push(at, DomainEvent::ProfileUpdated(profile));
        }
        if !batch.contacts.is_empty() {
            let mids: Vec<Mid> = batch.contacts.iter().map(|(mid, _)| mid.clone()).collect();
            for contact in settle(self.api.get_contacts(&mids).await)?.unwrap_or_default() {
                let at = Batch::time_of(&batch.contacts, &contact.mid);
                batch.push(at, DomainEvent::ContactUpdated(contact));
            }
        }
        if !batch.refreshed_chats.is_empty() {
            let chats: Vec<ChatId> = batch
                .refreshed_chats
                .iter()
                .map(|(chat, _)| chat.clone())
                .collect();
            for chat in settle(self.api.get_chats(&chats).await)?.unwrap_or_default() {
                let at = Batch::time_of(&batch.refreshed_chats, &chat.id);
                batch.push(at, DomainEvent::ChatUpdated(chat));
            }
        }
        Ok(())
    }
}

/// A wire message as stored for the account `me`; `None` when its ids do not parse, it is not
/// in a chat this client shows (OpenChat), or `pipeline` dropped it (a possible replay). `own`
/// marks our own messages (sent or edited from another device), whose `from` the server may
/// leave out; `at` is the time used when the message carries none. Sealed messages are opened
/// by `pipeline`.
pub(crate) async fn wire_message<P: ReceivePipeline>(
    me: &Mid,
    pipeline: &mut P,
    wire: idl::Message,
    own: bool,
    at: Timestamp,
) -> Result<Option<Message>, SyncError> {
    let from = match wire.from.as_deref() {
        Some(from) => Mid::parse(from).ok(),
        None if own => Some(me.clone()),
        None => None,
    };
    let (Some(from), Some(to), Some(id)) = (
        from,
        mid(wire.to.as_deref()),
        message_id(wire.id.as_deref()),
    ) else {
        return Ok(None);
    };
    let Ok(chat) = ChatId::for_message(&from, &to, me) else {
        return Ok(None);
    };
    let opened = if is_sealed(&wire) {
        match pipeline.open(&wire).await? {
            Some(opened) => Some(opened),
            None => return Ok(None),
        }
    } else {
        None
    };
    let content_type = wire
        .content_type
        .map_or(ContentType::Text, |ty| ContentType::from_i32(ty.0));
    let mut metadata = ContentMetadata::from(wire.content_metadata.unwrap_or_default());
    let (text, e2ee) = match opened {
        Some(opened) => {
            for (key, value) in opened.metadata.iter() {
                metadata.insert(key, value);
            }
            (opened.text, opened.e2ee)
        }
        // The text of other content types (a location's title, …) is not message text.
        None => (
            wire.text
                .filter(|text| content_type == ContentType::Text && !text.is_empty())
                .map(Redacted::new),
            E2eeState::Plain,
        ),
    };
    let related = wire
        .related_message_service_code
        .is_none_or(|service| service != ServiceCode::SQUARE)
        .then(|| {
            Some(RelatedMessage {
                id: message_id(wire.related_message_id.as_deref())?,
                relation: RelationType::from_i32(wire.message_relation_type?.0),
            })
        })
        .flatten();
    Ok(Some(Message {
        id,
        chat,
        from,
        to,
        created_at: wire
            .created_time
            .filter(|&millis| millis > 0)
            .map_or(at, Timestamp::from_millis),
        content_type,
        text,
        rich: rich::parse(content_type, &metadata).ok().map(Redacted::new),
        metadata,
        related,
        reactions: reactions(wire.reactions),
        read_count: None,
        e2ee,
        unsent: false,
        client_msg_id: None,
    }))
}

/// The result of a re-fetch: refusals that will not change on a retry skip it, every other
/// error fails the batch so the sync loop backs off and polls it again.
fn settle<T>(result: Result<T, ApiError>) -> Result<Option<T>, SyncError> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(
            error @ (ApiError::NotFound { .. }
            | ApiError::InvalidRequest { .. }
            | ApiError::NotCapable),
        ) => {
            warn!(%error, "skipping a re-fetch the server refused");
            Ok(None)
        }
        Err(error) => Err(error.into()),
    }
}

/// The changes of one batch so far, and what to re-fetch at its end.
#[derive(Default)]
struct Batch {
    changes: Vec<SyncChange>,
    /// Chats of the messages decoded in this batch (not stored yet).
    chats: HashMap<MessageId, ChatId>,
    /// Re-fetch our profile; the time of the last operation asking for it.
    profile: Option<Timestamp>,
    contacts: Vec<(Mid, Timestamp)>,
    refreshed_chats: Vec<(ChatId, Timestamp)>,
}

impl Batch {
    fn push(&mut self, at: Timestamp, event: DomainEvent) {
        self.changes.push(SyncChange { at, event });
    }

    fn refresh_profile(&mut self, at: Timestamp) {
        self.profile = Some(at);
    }

    fn refresh_contact(&mut self, mid: Mid, at: Timestamp) {
        note(&mut self.contacts, mid, at);
    }

    fn refresh_chat(&mut self, chat: ChatId, at: Timestamp) {
        note(&mut self.refreshed_chats, chat, at);
    }

    /// When `key` was last asked for; a fetched entity the batch did not ask for (it should
    /// not happen) gets the latest time.
    fn time_of<K: PartialEq>(list: &[(K, Timestamp)], key: &K) -> Timestamp {
        list.iter()
            .find(|(k, _)| k == key)
            .or(list.last())
            .map_or(Timestamp::from_millis(0), |(_, at)| *at)
    }
}

/// Records a re-fetch of `key` once, at the time of its last request.
fn note<K: PartialEq>(list: &mut Vec<(K, Timestamp)>, key: K, at: Timestamp) {
    match list.iter_mut().find(|(k, _)| *k == key) {
        Some(entry) => entry.1 = at,
        None => list.push((key, at)),
    }
}

/// A mid, if `param` is one.
fn mid(param: Option<&str>) -> Option<Mid> {
    Mid::parse(param?).ok()
}

/// A user mid, if `param` is one.
fn user(param: Option<&str>) -> Option<Mid> {
    mid(param).filter(|mid| mid.kind() == MidType::User)
}

/// The users and bots of a `\x1e`-separated mid list (line-rs `split_mids`).
fn members(param: Option<&str>) -> Vec<Mid> {
    param
        .into_iter()
        .flat_map(|param| param.split('\u{1e}'))
        .filter_map(|mid| Mid::parse(mid).ok())
        .filter(|mid| matches!(mid.kind(), MidType::User | MidType::Bot))
        .collect()
}

/// A chat id, if `param` is one.
fn chat(param: Option<&str>) -> Option<ChatId> {
    ChatId::parse(param?).ok()
}

/// A group or room id, if `param` is one.
fn group(param: Option<&str>) -> Option<ChatId> {
    chat(param).filter(|chat| chat.kind() != ChatKind::Peer)
}

/// A message id, if `param` is one.
fn message_id(param: Option<&str>) -> Option<MessageId> {
    param?.parse().ok()
}

/// `Message.reactions`, skipping entries without a valid mid or a reaction type.
fn reactions(wire: Option<Vec<idl::Reaction>>) -> Vec<Reaction> {
    wire.unwrap_or_default()
        .into_iter()
        .filter_map(|reaction| {
            Some(Reaction {
                from: Mid::try_from(reaction.from_user_mid?).ok()?,
                at: Timestamp::from_millis(reaction.at_millis.unwrap_or_default()),
                kind: ReactionKind::Predefined(PredefinedReaction::from_i32(
                    reaction.reaction_type?.predefined_reaction_type?.0,
                )),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    //! One test per operation type, with synthetic mids and ids.

    use std::collections::BTreeMap;

    use bytes::Bytes;
    use line_api::fake::{ApiCall, FakeLineApi};
    use line_api::{MemoryReqSeqSource, Retry};
    use line_core::objects::content::keys;
    use line_core::{
        Chat, Contact, ContactStatus, DecryptFailure, GroupExtra, Profile, SealVersion,
    };
    use line_protocol::idl::MessageRelationType;

    use super::*;
    use crate::store::{FakeStore, MessageRepo};

    const AT: i64 = 1_700_000_000_000;

    fn u(n: u8) -> Mid {
        Mid::parse(&format!("u{n:032x}")).unwrap()
    }

    fn me() -> Mid {
        u(0xee)
    }

    fn peer() -> Mid {
        u(1)
    }

    fn group_chat() -> ChatId {
        ChatId::parse(&format!("c{:032x}", 7)).unwrap()
    }

    fn peer_chat(mid: &Mid) -> ChatId {
        ChatId::new(mid.clone()).unwrap()
    }

    fn id(n: i64) -> MessageId {
        MessageId::new(n).unwrap()
    }

    fn op(ty: OpType, params: [&str; 3]) -> Operation {
        let param = |p: &str| (!p.is_empty()).then(|| p.to_owned());
        Operation {
            revision: Some(1),
            created_time: Some(AT),
            r#type: Some(ty),
            param1: param(params[0]),
            param2: param(params[1]),
            param3: param(params[2]),
            ..Operation::default()
        }
    }

    fn message_op(ty: OpType, message: idl::Message) -> Operation {
        Operation {
            message: Some(message),
            ..op(ty, ["", "", ""])
        }
    }

    /// A plain text message on the wire.
    fn wire(n: i64, from: &Mid, to: &Mid, text: &str) -> idl::Message {
        idl::Message {
            from: Some(from.to_string()),
            to: Some(to.to_string()),
            id: Some(n.to_string()),
            created_time: Some(AT - 10),
            text: Some(text.into()),
            content_type: Some(idl::ContentType::NONE),
            ..idl::Message::default()
        }
    }

    /// A text message as stored.
    fn stored(n: i64, chat: ChatId, from: &Mid, to: &Mid) -> Message {
        Message {
            id: id(n),
            chat,
            from: from.clone(),
            to: to.clone(),
            created_at: Timestamp::from_millis(AT - 10),
            content_type: ContentType::Text,
            text: Some(Redacted::new("やあ".into())),
            metadata: ContentMetadata::new(),
            rich: None,
            related: None,
            reactions: Vec::new(),
            read_count: None,
            e2ee: E2eeState::Plain,
            unsent: false,
            client_msg_id: None,
        }
    }

    fn contact(mid: &Mid) -> Contact {
        Contact {
            mid: mid.clone(),
            display_name: "さくら".into(),
            display_name_override: None,
            status_message: None,
            picture_path: None,
            status: ContactStatus::Unspecified,
            relation: None,
            favorite: false,
        }
    }

    fn chat_details(id: ChatId) -> Chat {
        Chat {
            id,
            name: "週末ハイキング部".into(),
            picture_path: None,
            created_at: None,
            notifications_disabled: false,
            favorite_at: None,
            group: Some(GroupExtra::default()),
        }
    }

    fn membership(member: Mid, change: MembershipChange) -> DomainEvent {
        DomainEvent::Membership {
            chat: group_chat(),
            member,
            change,
        }
    }

    /// Answers every sealed message with `result`, recording the ids it was asked to open.
    struct FakePipeline {
        result: Result<Option<Opened>, SyncError>,
        opened: Vec<Option<String>>,
    }

    impl ReceivePipeline for FakePipeline {
        async fn open(&mut self, message: &idl::Message) -> Result<Option<Opened>, SyncError> {
            self.opened.push(message.id.clone());
            self.result.clone()
        }
    }

    struct Harness {
        api: FakeLineApi,
        store: FakeStore,
        echoes: SentEchoes,
        decoder: OperationDecoder<FakeLineApi, FakeStore, FakePipeline>,
    }

    impl Harness {
        fn new() -> Self {
            let (api, store, echoes) = (FakeLineApi::new(), FakeStore::new(), SentEchoes::new());
            let pipeline = FakePipeline {
                result: Ok(Some(Opened {
                    e2ee: E2eeState::CannotDecrypt {
                        reason: DecryptFailure::UnknownKeyId,
                    },
                    text: None,
                    metadata: ContentMetadata::new(),
                })),
                opened: Vec::new(),
            };
            let decoder =
                OperationDecoder::new(me(), api.clone(), store.clone(), pipeline, echoes.clone());
            Harness {
                api,
                store,
                echoes,
                decoder,
            }
        }

        async fn events(&mut self, ops: Vec<Operation>) -> Vec<DomainEvent> {
            let changes = self.decoder.decode(ops).await.unwrap();
            changes.into_iter().map(|change| change.event).collect()
        }

        /// The re-fetch calls made, in order.
        fn fetches(&self) -> Vec<ApiCall> {
            self.api.calls()
        }
    }

    // ---- Messages: 25, 26, 158, 159 ----

    /// 26: an incoming message lands in the sender's 1:1 chat with its metadata, reply
    /// target and reactions; its text is plain.
    #[tokio::test]
    async fn receive_message_is_upserted_in_the_senders_chat() {
        let mut h = Harness::new();
        let mut message = wire(5, &peer(), &me(), "こんにちは");
        message.content_metadata = Some(BTreeMap::from([(
            keys::MENTION.into(),
            format!(r#"{{"MENTIONEES":[{{"S":"0","E":"3","M":"{}"}}]}}"#, me()),
        )]));
        message.related_message_id = Some("4".into());
        message.message_relation_type = Some(MessageRelationType::REPLY);
        message.reactions = Some(vec![idl::Reaction {
            from_user_mid: Some(me().to_string()),
            at_millis: Some(AT - 5),
            reaction_type: Some(idl::ReactionType {
                predefined_reaction_type: Some(idl::MessageReactionType::NICE),
            }),
        }]);
        let events = h
            .events(vec![message_op(OpType::RECEIVE_MESSAGE, message)])
            .await;

        let mut expected = stored(5, peer_chat(&peer()), &peer(), &me());
        expected.text = Some(Redacted::new("こんにちは".into()));
        expected.metadata.insert(
            keys::MENTION,
            format!(r#"{{"MENTIONEES":[{{"S":"0","E":"3","M":"{}"}}]}}"#, me()),
        );
        expected.related = Some(RelatedMessage {
            id: id(4),
            relation: RelationType::Reply,
        });
        expected.reactions = vec![Reaction {
            from: me(),
            at: Timestamp::from_millis(AT - 5),
            kind: ReactionKind::Predefined(PredefinedReaction::Nice),
        }];
        assert_eq!(events, [DomainEvent::MessageUpserted(expected)]);
        assert!(h.decoder.pipeline.opened.is_empty());
    }

    /// 25: our own message sent from another device belongs to the peer's chat, also when
    /// the server leaves `from` out.
    #[tokio::test]
    async fn send_message_from_another_device_is_upserted_in_the_peers_chat() {
        let mut h = Harness::new();
        let mut message = wire(6, &me(), &peer(), "おはよう");
        message.from = None;
        let events = h
            .events(vec![Operation {
                req_seq: Some(3),
                ..message_op(OpType::SEND_MESSAGE, message)
            }])
            .await;
        let [DomainEvent::MessageUpserted(message)] = events.as_slice() else {
            panic!("{events:?}");
        };
        assert_eq!((&message.chat, &message.from), (&peer_chat(&peer()), &me()));
    }

    /// 25: the echo of a send this client made is dropped once; a later operation with the
    /// same `reqSeq` is another device's.
    #[tokio::test]
    async fn send_message_echo_of_our_own_send_is_dropped_once() {
        let mut h = Harness::new();
        let seq = ReqSeq::next(&MemoryReqSeqSource::starting_at(9))
            .await
            .unwrap();
        h.echoes.expect(seq, peer_chat(&peer()));
        let echo = || Operation {
            req_seq: Some(9),
            ..message_op(OpType::SEND_MESSAGE, wire(6, &me(), &peer(), "おはよう"))
        };
        assert!(h.events(vec![echo()]).await.is_empty());
        assert_eq!(h.events(vec![echo()]).await.len(), 1);
    }

    /// 25: another device's send that happens to reuse our pending `reqSeq` for another chat
    /// is kept, and our echo is still dropped afterwards.
    #[tokio::test]
    async fn send_message_with_our_req_seq_to_another_chat_is_kept() {
        let mut h = Harness::new();
        let seq = ReqSeq::next(&MemoryReqSeqSource::starting_at(9))
            .await
            .unwrap();
        h.echoes.expect(seq, peer_chat(&peer()));
        let send = |n, to: &Mid| Operation {
            req_seq: Some(9),
            ..message_op(OpType::SEND_MESSAGE, wire(n, &me(), to, "おはよう"))
        };
        let events = h.events(vec![send(6, &u(2)), send(7, &peer())]).await;
        let [DomainEvent::MessageUpserted(kept)] = events.as_slice() else {
            panic!("{events:?}");
        };
        assert_eq!(kept.id, id(6));
    }

    /// 26 sealed: the receive pipeline opens it; its text and payload metadata replace the
    /// envelope's, which keeps its own keys.
    #[tokio::test]
    async fn sealed_message_is_opened_by_the_receive_pipeline() {
        let mut h = Harness::new();
        let mut payload = ContentMetadata::new();
        payload.insert(keys::REPLACE, r#"{"sticon":{"resources":[]}}"#);
        h.decoder.pipeline.result = Ok(Some(Opened {
            e2ee: E2eeState::Sealed(SealVersion::V2),
            text: Some(Redacted::new("ひみつ".into())),
            metadata: payload,
        }));
        let mut message = wire(8, &peer(), &me(), "");
        message.text = None;
        message.chunks = Some(vec![Bytes::from_static(&[1]); 5]);
        message.content_metadata = Some(BTreeMap::from([(keys::E2EE_VERSION.into(), "2".into())]));
        let events = h
            .events(vec![message_op(OpType::RECEIVE_MESSAGE, message)])
            .await;
        let [DomainEvent::MessageUpserted(opened)] = events.as_slice() else {
            panic!("{events:?}");
        };
        assert_eq!(h.decoder.pipeline.opened, [Some("8".to_owned())]);
        assert_eq!(opened.e2ee, E2eeState::Sealed(SealVersion::V2));
        assert_eq!(
            opened.text.as_ref().map(|t| t.expose().as_str()),
            Some("ひみつ")
        );
        assert_eq!(opened.metadata.get(keys::E2EE_VERSION), Some("2"));
        assert!(opened.metadata.get(keys::REPLACE).is_some());
    }

    /// A sealed message the pipeline drops (a possible replay) produces no change.
    #[tokio::test]
    async fn sealed_message_dropped_by_the_pipeline_is_not_stored() {
        let mut h = Harness::new();
        h.decoder.pipeline.result = Ok(None);
        let mut message = wire(8, &peer(), &me(), "");
        message.text = None;
        message.chunks = Some(vec![Bytes::from_static(&[1]); 5]);
        let events = h
            .events(vec![message_op(OpType::RECEIVE_MESSAGE, message)])
            .await;
        assert!(events.is_empty(), "{events:?}");
        assert_eq!(h.decoder.pipeline.opened, [Some("8".to_owned())]);
    }

    /// A pipeline error (a key fetch that may work later) fails the batch.
    #[tokio::test]
    async fn receive_pipeline_error_fails_the_batch() {
        let mut h = Harness::new();
        let error = SyncError::Api(ApiError::Retryable(Retry::PollAgain));
        h.decoder.pipeline.result = Err(error.clone());
        let mut message = wire(8, &peer(), &me(), "");
        message.chunks = Some(vec![Bytes::new(); 5]);
        let result = h
            .decoder
            .decode(vec![message_op(OpType::RECEIVE_MESSAGE, message)])
            .await;
        assert_eq!(result, Err(error));
    }

    /// 158: our own edit (from another device) replaces the message in the peer's chat.
    #[tokio::test]
    async fn edit_message_replaces_our_message() {
        let mut h = Harness::new();
        let mut message = wire(6, &me(), &peer(), "おはようございます");
        message.content_metadata = Some(BTreeMap::from([
            (keys::EDITED.into(), "true".into()),
            (keys::UPDATED_TIME.into(), AT.to_string()),
        ]));
        let events = h
            .events(vec![message_op(OpType::EDIT_MESSAGE, message)])
            .await;
        let [DomainEvent::MessageUpserted(edited)] = events.as_slice() else {
            panic!("{events:?}");
        };
        assert_eq!(edited.chat, peer_chat(&peer()));
        assert!(edited.metadata.edit().unwrap().edited);
    }

    /// 159: someone's edit in a group replaces their message there.
    #[tokio::test]
    async fn notified_edit_message_replaces_their_message() {
        let mut h = Harness::new();
        let mut message = wire(6, &peer(), group_chat().mid(), "修正しました");
        message.content_metadata = Some(BTreeMap::from([(keys::EDITED.into(), "true".into())]));
        let events = h
            .events(vec![message_op(OpType::NOTIFIED_EDIT_MESSAGE, message)])
            .await;
        let [DomainEvent::MessageUpserted(edited)] = events.as_slice() else {
            panic!("{events:?}");
        };
        assert_eq!(edited.chat, group_chat());
        assert_eq!(edited.text.as_ref().unwrap().expose(), "修正しました");
    }

    // ---- Read state: 40, 55 ----

    /// 40: we read a chat on another device.
    #[tokio::test]
    async fn send_chat_checked_moves_our_marker() {
        let mut h = Harness::new();
        let events = h
            .events(vec![op(
                OpType::SEND_CHAT_CHECKED,
                [peer().as_str(), "12", ""],
            )])
            .await;
        assert_eq!(
            events,
            [DomainEvent::Read(ReadMarker {
                chat: peer_chat(&peer()),
                reader: me(),
                up_to: id(12),
            })]
        );
    }

    /// 55: a read receipt names the reader; in a 1:1 chat the reader is the chat, whichever
    /// mid `chatMid` holds.
    #[tokio::test]
    async fn notified_read_message_moves_the_readers_marker() {
        let mut h = Harness::new();
        let events = h
            .events(vec![
                op(
                    OpType::NOTIFIED_READ_MESSAGE,
                    [group_chat().as_str(), u(2).as_str(), "20"],
                ),
                op(
                    OpType::NOTIFIED_READ_MESSAGE,
                    [me().as_str(), peer().as_str(), "21"],
                ),
            ])
            .await;
        assert_eq!(
            events,
            [
                DomainEvent::Read(ReadMarker {
                    chat: group_chat(),
                    reader: u(2),
                    up_to: id(20),
                }),
                DomainEvent::Read(ReadMarker {
                    chat: peer_chat(&peer()),
                    reader: peer(),
                    up_to: id(21),
                }),
            ]
        );
    }

    // ---- Unsend: 64, 65 ----

    /// 64: our unsend from another device marks the stored message, found in the store.
    #[tokio::test]
    async fn destroy_message_marks_a_stored_message_unsent() {
        let mut h = Harness::new();
        h.store
            .upsert_message(stored(30, peer_chat(&peer()), &me(), &peer()))
            .await
            .unwrap();
        // `chatMid` holding our own mid is no chat; the store knows the right one.
        let events = h
            .events(vec![op(OpType::DESTROY_MESSAGE, [me().as_str(), "30", ""])])
            .await;
        assert_eq!(
            events,
            [DomainEvent::MessageUnsent {
                chat: peer_chat(&peer()),
                message: id(30),
            }]
        );
    }

    /// 65: a peer unsends a message that arrived earlier in the same batch.
    #[tokio::test]
    async fn notified_destroy_message_marks_a_message_of_the_batch_unsent() {
        let mut h = Harness::new();
        let events = h
            .events(vec![
                message_op(
                    OpType::RECEIVE_MESSAGE,
                    wire(31, &peer(), group_chat().mid(), "まちがい"),
                ),
                op(OpType::NOTIFIED_DESTROY_MESSAGE, [me().as_str(), "31", ""]),
            ])
            .await;
        assert_eq!(
            events[1],
            DomainEvent::MessageUnsent {
                chat: group_chat(),
                message: id(31),
            }
        );
    }

    // ---- Reactions: 139, 140 ----

    /// 139: our own reaction (from another device) is ours.
    #[tokio::test]
    async fn send_reaction_sets_our_reaction() {
        let mut h = Harness::new();
        let param2 = format!(
            r#"{{"chatMid":"{}","curr":{{"predefinedReactionType":3}}}}"#,
            peer()
        );
        let events = h
            .events(vec![op(OpType::SEND_REACTION, ["40", &param2, ""])])
            .await;
        assert_eq!(
            events,
            [DomainEvent::ReactionChanged {
                chat: peer_chat(&peer()),
                message: id(40),
                actor: me(),
                reaction: Some(ReactionKind::Predefined(PredefinedReaction::Love)),
            }]
        );
    }

    /// 140: `curr: null` removes the actor's reaction.
    #[tokio::test]
    async fn notified_send_reaction_with_null_curr_removes_it() {
        let mut h = Harness::new();
        let param2 = format!(r#"{{"chatMid":"{}","curr":null}}"#, group_chat());
        let events = h
            .events(vec![op(
                OpType::NOTIFIED_SEND_REACTION,
                ["41", &param2, u(2).as_str()],
            )])
            .await;
        assert_eq!(
            events,
            [DomainEvent::ReactionChanged {
                chat: group_chat(),
                message: id(41),
                actor: u(2),
                reaction: None,
            }]
        );
    }

    /// 140 without an actor: only in a 1:1 chat, where the peer is the actor.
    #[tokio::test]
    async fn notified_send_reaction_without_actor_is_the_peers_in_a_1_1_chat() {
        let mut h = Harness::new();
        let reaction = |chat: &str| {
            format!(r#"{{"chatMid":"{chat}","curr":{{"predefinedReactionType":"2"}}}}"#)
        };
        let events = h
            .events(vec![
                op(
                    OpType::NOTIFIED_SEND_REACTION,
                    ["42", &reaction(peer().as_str()), ""],
                ),
                op(
                    OpType::NOTIFIED_SEND_REACTION,
                    ["43", &reaction(group_chat().as_str()), ""],
                ),
            ])
            .await;
        assert_eq!(
            events,
            [DomainEvent::ReactionChanged {
                chat: peer_chat(&peer()),
                message: id(42),
                actor: peer(),
                reaction: Some(ReactionKind::Predefined(PredefinedReaction::Nice)),
            }]
        );
    }

    // ---- Chats: 41, 120–122 ----

    /// 41: a chat deleted on another device is removed here.
    #[tokio::test]
    async fn send_chat_removed_removes_the_chat() {
        let mut h = Harness::new();
        let events = h
            .events(vec![op(
                OpType::SEND_CHAT_REMOVED,
                [peer().as_str(), "50", ""],
            )])
            .await;
        assert_eq!(
            events,
            [DomainEvent::ChatRemoved {
                chat: peer_chat(&peer()),
            }]
        );
    }

    /// 120: a new chat is fetched.
    #[tokio::test]
    async fn create_chat_fetches_the_chat() {
        let mut h = Harness::new();
        h.api
            .script(|s| s.get_chats.push_back(Ok(vec![chat_details(group_chat())])));
        let events = h
            .events(vec![op(
                OpType::CREATE_CHAT,
                [group_chat().as_str(), "", ""],
            )])
            .await;
        assert_eq!(
            events,
            [DomainEvent::ChatUpdated(chat_details(group_chat()))]
        );
    }

    /// 121 and 122 for the same chat in one batch make one `getChats`, after the other
    /// changes.
    #[tokio::test]
    async fn update_chat_ops_fetch_each_chat_once_at_the_end() {
        let mut h = Harness::new();
        h.api
            .script(|s| s.get_chats.push_back(Ok(vec![chat_details(group_chat())])));
        let events = h
            .events(vec![
                op(OpType::UPDATE_CHAT, [group_chat().as_str(), "", ""]),
                op(
                    OpType::NOTIFIED_JOIN_CHAT,
                    [group_chat().as_str(), u(3).as_str(), ""],
                ),
                op(
                    OpType::NOTIFIED_UPDATE_CHAT,
                    [group_chat().as_str(), "", ""],
                ),
            ])
            .await;
        assert_eq!(
            events,
            [
                membership(u(3), MembershipChange::Joined),
                DomainEvent::ChatUpdated(chat_details(group_chat())),
            ]
        );
        assert_eq!(
            h.fetches(),
            [ApiCall::GetChats {
                chats: vec![group_chat()]
            }]
        );
    }

    // ---- Membership: 60, 61, 123–133 ----

    /// 60: someone joined.
    #[tokio::test]
    async fn notified_join_chat_is_a_join() {
        let mut h = Harness::new();
        let events = h
            .events(vec![op(
                OpType::NOTIFIED_JOIN_CHAT,
                [group_chat().as_str(), u(3).as_str(), ""],
            )])
            .await;
        assert_eq!(events, [membership(u(3), MembershipChange::Joined)]);
    }

    /// 61: someone left; the chat and member params come in either order.
    #[tokio::test]
    async fn notified_leave_chat_is_a_leave_in_either_param_order() {
        let mut h = Harness::new();
        let events = h
            .events(vec![
                op(
                    OpType::NOTIFIED_LEAVE_CHAT,
                    [group_chat().as_str(), u(3).as_str(), ""],
                ),
                op(
                    OpType::NOTIFIED_LEAVE_CHAT,
                    [u(4).as_str(), group_chat().as_str(), ""],
                ),
            ])
            .await;
        assert_eq!(
            events,
            [
                membership(u(3), MembershipChange::Left),
                membership(u(4), MembershipChange::Left),
            ]
        );
    }

    /// 123: we invited people (from another device); `param3` lists them.
    #[tokio::test]
    async fn invite_into_chat_marks_each_invitee() {
        let mut h = Harness::new();
        let invitees = format!("{}\u{1e}{}", u(3), u(4));
        let events = h
            .events(vec![op(
                OpType::INVITE_INTO_CHAT,
                [group_chat().as_str(), me().as_str(), &invitees],
            )])
            .await;
        assert_eq!(
            events,
            [
                membership(u(3), MembershipChange::Invited),
                membership(u(4), MembershipChange::Invited),
            ]
        );
        assert!(h.fetches().is_empty());
    }

    /// 124: an invitation for us also fetches the chat, which we may not know yet.
    #[tokio::test]
    async fn notified_invite_into_chat_for_us_fetches_the_chat() {
        let mut h = Harness::new();
        h.api
            .script(|s| s.get_chats.push_back(Ok(vec![chat_details(group_chat())])));
        let events = h
            .events(vec![op(
                OpType::NOTIFIED_INVITE_INTO_CHAT,
                [group_chat().as_str(), peer().as_str(), me().as_str()],
            )])
            .await;
        assert_eq!(
            events,
            [
                membership(me(), MembershipChange::Invited),
                DomainEvent::ChatUpdated(chat_details(group_chat())),
            ]
        );
    }

    /// 125: we cancelled an invitation.
    #[tokio::test]
    async fn cancel_chat_invitation_cancels_it() {
        let mut h = Harness::new();
        let events = h
            .events(vec![op(
                OpType::CANCEL_CHAT_INVITATION,
                [group_chat().as_str(), "", u(3).as_str()],
            )])
            .await;
        assert_eq!(
            events,
            [membership(u(3), MembershipChange::InvitationCancelled)]
        );
    }

    /// 126 without the invitee: the chat is fetched instead.
    #[tokio::test]
    async fn notified_cancel_chat_invitation_without_invitee_fetches_the_chat() {
        let mut h = Harness::new();
        h.api
            .script(|s| s.get_chats.push_back(Ok(vec![chat_details(group_chat())])));
        let events = h
            .events(vec![op(
                OpType::NOTIFIED_CANCEL_CHAT_INVITATION,
                [group_chat().as_str(), "", ""],
            )])
            .await;
        assert_eq!(
            events,
            [DomainEvent::ChatUpdated(chat_details(group_chat()))]
        );
    }

    /// 127: we left (from another device).
    #[tokio::test]
    async fn delete_self_from_chat_is_our_leave() {
        let mut h = Harness::new();
        let events = h
            .events(vec![op(
                OpType::DELETE_SELF_FROM_CHAT,
                [group_chat().as_str(), "", ""],
            )])
            .await;
        assert_eq!(events, [membership(me(), MembershipChange::Left)]);
    }

    /// 128: someone left.
    #[tokio::test]
    async fn notified_delete_self_from_chat_is_their_leave() {
        let mut h = Harness::new();
        let events = h
            .events(vec![op(
                OpType::NOTIFIED_DELETE_SELF_FROM_CHAT,
                [group_chat().as_str(), u(3).as_str(), ""],
            )])
            .await;
        assert_eq!(events, [membership(u(3), MembershipChange::Left)]);
    }

    /// 129: we accepted an invitation: our join, then the full chat.
    #[tokio::test]
    async fn accept_chat_invitation_is_our_join_and_fetches_the_chat() {
        let mut h = Harness::new();
        h.api
            .script(|s| s.get_chats.push_back(Ok(vec![chat_details(group_chat())])));
        let events = h
            .events(vec![op(
                OpType::ACCEPT_CHAT_INVITATION,
                [group_chat().as_str(), "", ""],
            )])
            .await;
        assert_eq!(
            events,
            [
                membership(me(), MembershipChange::Joined),
                DomainEvent::ChatUpdated(chat_details(group_chat())),
            ]
        );
    }

    /// 130: someone accepted an invitation.
    #[tokio::test]
    async fn notified_accept_chat_invitation_is_their_join() {
        let mut h = Harness::new();
        let events = h
            .events(vec![op(
                OpType::NOTIFIED_ACCEPT_CHAT_INVITATION,
                [group_chat().as_str(), u(3).as_str(), ""],
            )])
            .await;
        assert_eq!(events, [membership(u(3), MembershipChange::Joined)]);
    }

    /// 131: we rejected an invitation.
    #[tokio::test]
    async fn reject_chat_invitation_is_our_rejection() {
        let mut h = Harness::new();
        let events = h
            .events(vec![op(
                OpType::REJECT_CHAT_INVITATION,
                [group_chat().as_str(), "", ""],
            )])
            .await;
        assert_eq!(
            events,
            [membership(me(), MembershipChange::InvitationRejected)]
        );
    }

    /// 132: we removed someone; the removed mid is `param3`, or `param2` when that is empty.
    #[tokio::test]
    async fn delete_other_from_chat_is_a_removal_by_us() {
        let mut h = Harness::new();
        let events = h
            .events(vec![
                op(
                    OpType::DELETE_OTHER_FROM_CHAT,
                    [group_chat().as_str(), me().as_str(), u(3).as_str()],
                ),
                op(
                    OpType::DELETE_OTHER_FROM_CHAT,
                    [group_chat().as_str(), u(4).as_str(), ""],
                ),
            ])
            .await;
        let by_us = MembershipChange::Removed { by: Some(me()) };
        assert_eq!(
            events,
            [membership(u(3), by_us.clone()), membership(u(4), by_us)]
        );
    }

    /// 133: someone removed others (`param2` the actor, `param3` the removed members).
    #[tokio::test]
    async fn notified_delete_other_from_chat_is_a_removal_by_the_actor() {
        let mut h = Harness::new();
        let removed = format!("{}\u{1e}{}", u(3), u(4));
        let events = h
            .events(vec![op(
                OpType::NOTIFIED_DELETE_OTHER_FROM_CHAT,
                [group_chat().as_str(), u(2).as_str(), &removed],
            )])
            .await;
        let by = MembershipChange::Removed { by: Some(u(2)) };
        assert_eq!(events, [membership(u(3), by.clone()), membership(u(4), by)]);
    }

    // ---- Contacts and profile: 1, 2, 4–7, 49 ----

    /// 2, 4, 5, 6, 7 and 49 re-fetch their contact; one `getContactsV2` serves the batch.
    #[tokio::test]
    async fn contact_ops_fetch_each_contact_once() {
        let mut h = Harness::new();
        h.api.script(|s| {
            s.get_contacts
                .push_back(Ok(vec![contact(&u(2)), contact(&u(3))]))
        });
        let ops = [
            (OpType::NOTIFIED_UPDATE_PROFILE, u(2)),
            (OpType::ADD_CONTACT, u(3)),
            (OpType::NOTIFIED_ADD_CONTACT, u(2)),
            (OpType::BLOCK_CONTACT, u(3)),
            (OpType::UNBLOCK_CONTACT, u(3)),
            (OpType::UPDATE_CONTACT, u(2)),
        ];
        let events = h
            .events(
                ops.iter()
                    .map(|(ty, mid)| op(*ty, [mid.as_str(), "", ""]))
                    .collect(),
            )
            .await;
        assert_eq!(
            events,
            [
                DomainEvent::ContactUpdated(contact(&u(2))),
                DomainEvent::ContactUpdated(contact(&u(3))),
            ]
        );
        assert_eq!(
            h.fetches(),
            [ApiCall::GetContacts {
                mids: vec![u(2), u(3)]
            }]
        );
    }

    /// 1, and 2 naming our own mid, re-fetch our profile.
    #[tokio::test]
    async fn profile_ops_fetch_our_profile() {
        let mut h = Harness::new();
        let profile = Profile {
            mid: me(),
            display_name: "わたし".into(),
            status_message: None,
            picture_path: None,
            region_code: None,
        };
        h.api
            .script(|s| s.get_profile.push_back(Ok(profile.clone())));
        let events = h
            .events(vec![
                op(OpType::UPDATE_PROFILE, ["", "", ""]),
                op(OpType::NOTIFIED_UPDATE_PROFILE, [me().as_str(), "", ""]),
            ])
            .await;
        assert_eq!(events, [DomainEvent::ProfileUpdated(profile)]);
        assert_eq!(h.fetches(), [ApiCall::GetProfile]);
    }

    /// A re-fetch the server refuses for good is skipped; a transport failure fails the batch
    /// so it is polled again.
    #[tokio::test]
    async fn refused_refetch_is_skipped_and_failed_refetch_fails_the_batch() {
        let mut h = Harness::new();
        let refused = ApiError::NotFound {
            code: idl::ErrorCode::NOT_FOUND,
        };
        let failed = ApiError::Retryable(Retry::PollAgain);
        h.api.script(|s| {
            s.get_contacts.push_back(Err(refused));
            s.get_contacts.push_back(Err(failed.clone()));
        });
        let ops = || vec![op(OpType::UPDATE_CONTACT, [u(2).as_str(), "", ""])];
        assert!(h.events(ops()).await.is_empty());
        assert_eq!(h.decoder.decode(ops()).await, Err(SyncError::Api(failed)));
    }

    // ---- Calls: 50, 51 ----

    /// 50: an incoming call is a missed call (this client cannot answer); its cancel (51)
    /// adds nothing.
    #[tokio::test]
    async fn received_call_is_a_missed_call_and_cancel_adds_nothing() {
        let mut h = Harness::new();
        let events = h
            .events(vec![
                op(
                    OpType::NOTIFIED_RECEIVED_CALL,
                    [peer().as_str(), "token", r#"{"k":"CA"}"#],
                ),
                op(OpType::CANCEL_CALL, ["call", peer().as_str(), ""]),
            ])
            .await;
        assert_eq!(
            events,
            [DomainEvent::MissedCall {
                chat: peer_chat(&peer()),
                caller: peer(),
                at: Timestamp::from_millis(AT),
            }]
        );
    }

    /// 50 with the call id first: the caller is `param2`.
    #[tokio::test]
    async fn received_call_finds_the_caller_in_param2() {
        let mut h = Harness::new();
        let events = h
            .events(vec![op(
                OpType::NOTIFIED_RECEIVED_CALL,
                ["call-id", peer().as_str(), "AUDIO"],
            )])
            .await;
        assert!(matches!(
            events.as_slice(),
            [DomainEvent::MissedCall { caller, .. }] if caller == &peer()
        ));
    }

    // ---- E2EE keys: 72, 77 ----

    /// 72 naming our mid: our key was registered elsewhere, so log in again.
    #[tokio::test]
    async fn register_e2ee_publickey_for_us_is_a_relogin_notice() {
        let mut h = Harness::new();
        let events = h
            .events(vec![op(
                OpType::REGISTER_E2EE_PUBLICKEY,
                [me().as_str(), "1234", ""],
            )])
            .await;
        assert_eq!(events, [DomainEvent::OwnKeyChanged]);
    }

    /// 77 naming our mid is the notice too; naming a peer it is left to the pipeline.
    #[tokio::test]
    async fn notified_e2ee_key_update_is_a_notice_only_for_us() {
        let mut h = Harness::new();
        let events = h
            .events(vec![
                op(OpType::NOTIFIED_E2EE_KEY_UPDATE, [peer().as_str(), "", ""]),
                op(OpType::NOTIFIED_E2EE_KEY_UPDATE, ["", me().as_str(), ""]),
            ])
            .await;
        assert_eq!(events, [DomainEvent::OwnKeyChanged]);
    }

    // ---- Everything else ----

    /// Unknown and unhandled types, and malformed params, are skipped without failing the
    /// batch.
    #[tokio::test]
    async fn unknown_and_malformed_operations_are_skipped() {
        let mut h = Harness::new();
        let events = h
            .events(vec![
                op(OpType(999), [peer().as_str(), "", ""]),
                op(OpType::NOTIFIED_TYPING, [peer().as_str(), "", ""]),
                op(OpType::SEND_CHAT_CHECKED, ["not a mid", "1", ""]),
                op(OpType::NOTIFIED_SEND_REACTION, ["44", "{", u(2).as_str()]),
                Operation {
                    r#type: None,
                    ..op(OpType::RECEIVE_MESSAGE, ["", "", ""])
                },
                op(
                    OpType::NOTIFIED_JOIN_CHAT,
                    [group_chat().as_str(), u(3).as_str(), ""],
                ),
            ])
            .await;
        assert_eq!(events, [membership(u(3), MembershipChange::Joined)]);
    }
}
