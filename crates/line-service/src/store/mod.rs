//! Storage repositories.
//!
//! Research: `docs/src/prepare/linux-platform.md` §4.5 (search), §4.6 (schema sketch), §3.5
//! (what lives in SQLite rather than the keyring); `line-protocol.md` §5.4 (persist the
//! cursor with the applied operations) and §9.3 (`reqSeq` allocation through the store);
//! `line-api.md` §1.4 (`reqSeq` is a persistent counter that is never reused).
//! [`SqlStore`] is the SQLCipher implementation (sqlx); [`FakeStore`] is the in-memory
//! fake. [`StoreReqSeq`] turns a store into `line-api`'s
//! [`ReqSeqSource`](line_api::ReqSeqSource).
//!
//! A store value is bound to one local account. Every method may run concurrently with the
//! others; each one is atomic.

#[cfg(test)]
mod contract;
#[cfg(test)]
mod contract_e2ee;
#[cfg(test)]
mod contract_media;
#[cfg(test)]
mod contract_sticker;
mod e2ee;
pub mod fake;
mod media;
mod media_key;
pub mod sql;
mod sticker;

use line_core::{
    AppError, Chat, ChatId, ChatListEntry, ClientMsgId, Contact, ContentType, DomainEvent,
    HistoryPage, HistoryRequest, Message, MessageId, MessagePreview, Mid, OutboxEntry,
    PlaintextConsent, Profile, ReactionKind, ReadMarker, Redacted, SearchHit, SearchQuery,
    SendState, Settings, TextRange, Timestamp, objects::content::keys,
};
use thiserror::Error;

use crate::sync::SyncCursor;

pub use e2ee::{E2eeRepo, ReplayCheck};
pub use fake::FakeStore;
pub use media::{AttachmentKind, AttachmentRecord, CacheKind, MediaRepo};
pub use media_key::MediaKeyRepo;
pub use sql::{DB_FILE_NAME, DbKey, OpenError, SqlStore};
pub use sticker::StickerRepo;

/// Characters of text kept in a chat-list preview.
const PREVIEW_CHARS: usize = 100;
/// Characters of context on each side of the first match in a search snippet.
const SNIPPET_CONTEXT_CHARS: usize = 20;

/// The chat-list preview of a message: its text, or the alternative text of a Flex, rich or
/// HTML message.
fn preview(message: &Message) -> MessagePreview {
    let text = match (&message.text, message.content_type) {
        (Some(text), _) => Some(text.expose().as_str()),
        (None, ContentType::Flex | ContentType::Rich | ContentType::Html) => {
            message.metadata.get(keys::ALT_TEXT)
        }
        (None, _) => None,
    };
    MessagePreview {
        id: message.id,
        from: message.from.clone(),
        at: message.created_at,
        content_type: message.content_type,
        text: text.map(|text| {
            Redacted::new(match text.char_indices().nth(PREVIEW_CHARS) {
                Some((cut, _)) => text[..cut].to_owned(),
                None => text.to_owned(),
            })
        }),
        e2ee: message.e2ee,
        unsent: message.unsent,
    }
}

/// The snippet around the first ASCII-case-insensitive match of `needle` (already
/// lowercase) and the byte ranges of all matches inside it.
fn snippet(text: &str, needle: &str) -> Option<(String, Vec<TextRange>)> {
    let haystack = text.to_ascii_lowercase();
    let first = haystack.find(needle)?;
    let start = text[..first]
        .char_indices()
        .rev()
        .nth(SNIPPET_CONTEXT_CHARS - 1)
        .map_or(0, |(i, _)| i);
    let after = first + needle.len();
    let end = text[after..]
        .char_indices()
        .nth(SNIPPET_CONTEXT_CHARS)
        .map_or(text.len(), |(i, _)| after + i);
    let matches = haystack[start..end]
        .match_indices(needle)
        .map(|(i, m)| TextRange {
            start: i as u32,
            end: (i + m.len()) as u32,
        })
        .collect();
    Some((text[start..end].to_owned(), matches))
}

/// The search hit for `text` of a message, if it contains `needle` (already lowercase).
fn search_hit(
    chat: ChatId,
    message: MessageId,
    from: Mid,
    at: Timestamp,
    text: &str,
    needle: &str,
) -> Option<SearchHit> {
    let (snippet, matches) = snippet(text, needle)?;
    Some(SearchHit {
        chat,
        message,
        from,
        at,
        snippet: Redacted::new(snippet),
        matches,
    })
}

/// Why a storage operation failed.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum StoreError {
    /// The row to change does not exist.
    #[error("not found")]
    NotFound,
    /// A `reqSeq` counter reached `i32::MAX`; values are never reused, so it cannot wrap.
    #[error("reqSeq counter `{0}` exhausted")]
    ReqSeqExhausted(String),
    /// The database failed (message for developers; never contains message bodies).
    #[error("storage failure: {0}")]
    Backend(String),
}

impl From<StoreError> for AppError {
    fn from(err: StoreError) -> Self {
        match err {
            StoreError::NotFound => AppError::NotFound,
            other => AppError::Internal(other.to_string()),
        }
    }
}

/// What an upsert did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Upsert {
    /// A new row.
    Inserted,
    /// An existing row changed.
    Updated,
    /// The row already held exactly this.
    Unchanged,
}

impl Upsert {
    /// Inserted or updated.
    pub fn changed(self) -> bool {
        self != Upsert::Unchanged
    }
}

/// The `reqSeq` counter of TalkService requests (`line-protocol.md` §5.4: counters per name).
pub const TALK_REQ_SEQ_COUNTER: &str = "talk";

/// `line-api`'s [`ReqSeqSource`](line_api::ReqSeqSource) backed by one named counter of a
/// [`SyncRepo`]: every value comes from [`SyncRepo::next_req_seq`], so it is persisted before
/// it is issued and never reused, even across restarts.
#[derive(Debug, Clone)]
pub struct StoreReqSeq<S> {
    store: S,
    counter: String,
}

impl<S: SyncRepo> StoreReqSeq<S> {
    /// A source issuing values of `counter`.
    pub fn new(store: S, counter: impl Into<String>) -> Self {
        StoreReqSeq {
            store,
            counter: counter.into(),
        }
    }

    /// The source for TalkService requests ([`TALK_REQ_SEQ_COUNTER`]).
    pub fn talk(store: S) -> Self {
        Self::new(store, TALK_REQ_SEQ_COUNTER)
    }
}

#[async_trait::async_trait]
impl<S: SyncRepo> line_api::ReqSeqSource for StoreReqSeq<S> {
    type Error = StoreError;

    async fn issue(&self) -> Result<i32, StoreError> {
        self.store.next_req_seq(&self.counter).await
    }
}

/// One change decoded from a sync operation, ready to persist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncChange {
    /// `Operation.createdTime`: when it happened (used for reaction and membership times).
    pub at: Timestamp,
    /// What happened.
    pub event: DomainEvent,
}

/// Our profile and the settings the daemon owns (`kv` table).
pub trait AccountRepo: Send + Sync {
    /// Our profile, once logged in.
    fn profile(&self) -> impl Future<Output = Result<Option<Profile>, StoreError>> + Send;
    /// Replaces our profile. Its mid is "me" for read markers, unread counts and read
    /// counts.
    fn set_profile(&self, profile: Profile) -> impl Future<Output = Result<(), StoreError>> + Send;
    /// The settings; `Settings::default()` until set.
    fn settings(&self) -> impl Future<Output = Result<Settings, StoreError>> + Send;
    /// Replaces the settings.
    fn set_settings(
        &self,
        settings: Settings,
    ) -> impl Future<Output = Result<(), StoreError>> + Send;
}

/// Contacts by mid.
pub trait ContactRepo: Send + Sync {
    /// Inserts or replaces a contact.
    fn upsert_contact(
        &self,
        contact: Contact,
    ) -> impl Future<Output = Result<Upsert, StoreError>> + Send;
    /// Contacts in the order asked; unknown mids are left out.
    fn contacts(
        &self,
        mids: &[Mid],
    ) -> impl Future<Output = Result<Vec<Contact>, StoreError>> + Send;
}

/// Group and room details, per-chat E2EE capability and plaintext consent, and the chat list.
///
/// The chat list is derived, never written directly: a chat is listed when it has details
/// (group or room) or at least one message. Its row takes the name from the details or the
/// peer's contact (`Contact::name`), the last message by `(created_at, id)`, the unread
/// count (messages from others after our read marker), the encryption badge from
/// [`set_sealable`](ChatRepo::set_sealable) and the stored consent, and sorts by last
/// activity (newest first, then chat id).
pub trait ChatRepo: Send + Sync {
    /// Inserts or replaces a group or room.
    fn upsert_chat(&self, chat: Chat) -> impl Future<Output = Result<Upsert, StoreError>> + Send;
    /// A group or room.
    fn chat(&self, id: &ChatId) -> impl Future<Output = Result<Option<Chat>, StoreError>> + Send;
    /// Forgets a chat: details, messages, read markers, consent and capability. `false` if
    /// nothing was stored.
    fn remove_chat(&self, id: &ChatId) -> impl Future<Output = Result<bool, StoreError>> + Send;
    /// Records whether Letter Sealing works for the chat (the badge is `Unknown` until set).
    fn set_sealable(
        &self,
        id: &ChatId,
        sealable: bool,
    ) -> impl Future<Output = Result<(), StoreError>> + Send;
    /// The user's plaintext answer for the chat; `NotAsked` until set.
    fn plaintext_consent(
        &self,
        id: &ChatId,
    ) -> impl Future<Output = Result<PlaintextConsent, StoreError>> + Send;
    /// Stores the user's plaintext answer (asked once per chat, owner decision 2026-12-03).
    fn set_plaintext_consent(
        &self,
        id: &ChatId,
        consent: PlaintextConsent,
    ) -> impl Future<Output = Result<(), StoreError>> + Send;
    /// The list row of one chat, if listed.
    fn list_entry(
        &self,
        id: &ChatId,
    ) -> impl Future<Output = Result<Option<ChatListEntry>, StoreError>> + Send;
    /// The whole chat list, newest activity first.
    fn list_entries(&self) -> impl Future<Output = Result<Vec<ChatListEntry>, StoreError>> + Send;
}

/// Messages, reactions, read markers, history and search.
///
/// Invariants:
///
/// - Messages are keyed by server id; an upsert replaces the earlier copy, except that a
///   message once unsent stays unsent (the local copy is kept, marked 送信取消), and a copy
///   without reactions keeps the stored ones (reactions change through `set_reaction`).
/// - `read_count` is derived from read markers: on our own messages it is the number of
///   other readers whose marker is at or after the message; on others' messages it is
///   `None`. The value in an upserted message is ignored.
/// - Read markers only move forward.
pub trait MessageRepo: Send + Sync {
    /// Inserts or replaces a message.
    fn upsert_message(
        &self,
        message: Message,
    ) -> impl Future<Output = Result<Upsert, StoreError>> + Send;
    /// One message.
    fn message(
        &self,
        id: MessageId,
    ) -> impl Future<Output = Result<Option<Message>, StoreError>> + Send;
    /// One page of history, oldest first, strictly before `request.before` by
    /// `(created_at, id)`. `limit == 0` means `HISTORY_PAGE_SIZE`. `older` is the cursor of
    /// the first message of the page when older messages exist, else `None`.
    fn history(
        &self,
        request: &HistoryRequest,
    ) -> impl Future<Output = Result<HistoryPage, StoreError>> + Send;
    /// Marks a message unsent; `false` if unknown or already unsent.
    fn mark_unsent(&self, id: MessageId) -> impl Future<Output = Result<bool, StoreError>> + Send;
    /// Sets, replaces (`Some`) or removes (`None`) `actor`'s reaction; `false` if the message
    /// is unknown or nothing changed.
    fn set_reaction(
        &self,
        id: MessageId,
        actor: &Mid,
        reaction: Option<ReactionKind>,
        at: Timestamp,
    ) -> impl Future<Output = Result<bool, StoreError>> + Send;
    /// Moves a read marker forward; `false` if it would not advance.
    fn set_read_marker(
        &self,
        marker: ReadMarker,
    ) -> impl Future<Output = Result<bool, StoreError>> + Send;
    /// `reader`'s last read message in `chat`.
    fn read_marker(
        &self,
        chat: &ChatId,
        reader: &Mid,
    ) -> impl Future<Output = Result<Option<MessageId>, StoreError>> + Send;
    /// Substring search over message text (ASCII case-insensitive; unsent and undecryptable
    /// messages are skipped), newest first, at most `query.limit` hits. Snippets are cut on
    /// character boundaries around the first match; `matches` are byte ranges in the
    /// snippet.
    fn search(
        &self,
        query: &SearchQuery,
    ) -> impl Future<Output = Result<Vec<SearchHit>, StoreError>> + Send;
}

/// The send queue. Entries survive daemon restarts until sent or discarded.
pub trait OutboxRepo: Send + Sync {
    /// Appends an entry; `Unchanged` (and no change) if its `client_msg_id` is queued
    /// already, which makes retried IPC sends idempotent.
    fn enqueue(
        &self,
        entry: OutboxEntry,
    ) -> impl Future<Output = Result<Upsert, StoreError>> + Send;
    /// Changes an entry's state and returns it; `NotFound` if absent.
    fn set_outbox_state(
        &self,
        id: ClientMsgId,
        state: SendState,
    ) -> impl Future<Output = Result<OutboxEntry, StoreError>> + Send;
    /// One entry.
    fn outbox_entry(
        &self,
        id: ClientMsgId,
    ) -> impl Future<Output = Result<Option<OutboxEntry>, StoreError>> + Send;
    /// Removes an entry; `false` if absent.
    fn remove_outbox(
        &self,
        id: ClientMsgId,
    ) -> impl Future<Output = Result<bool, StoreError>> + Send;
    /// All entries in queue order.
    fn outbox(&self) -> impl Future<Output = Result<Vec<OutboxEntry>, StoreError>> + Send;
}

/// Sync cursor, atomic application of sync batches, and `reqSeq` allocation.
pub trait SyncRepo: Send + Sync {
    /// The stored cursor; all zero for a fresh account.
    fn cursor(&self) -> impl Future<Output = Result<SyncCursor, StoreError>> + Send;

    /// Applies the changes of one batch and stores `cursor`, **in one transaction**: either
    /// all of it is persisted or none (`line-protocol.md` §5.4). Applying is idempotent, so
    /// a replayed operation is harmless. Returns the events that changed stored state, in
    /// order (replays are dropped, so they are not notified twice); events with no stored
    /// state (`MissedCall`) are always returned.
    ///
    /// `MessageUpserted` → [`MessageRepo::upsert_message`]; `MessageUnsent` →
    /// [`MessageRepo::mark_unsent`]; `ReactionChanged` → [`MessageRepo::set_reaction`]
    /// at `at`; `Read` → [`MessageRepo::set_read_marker`]; `Membership` updates the group's
    /// members and invitees at `at`; `ContactUpdated`, `ProfileUpdated`, `ChatUpdated`,
    /// `ChatRemoved` → the matching repository method; `KeyChanged` stores the peer's
    /// latest fingerprint.
    fn apply_sync(
        &self,
        changes: Vec<SyncChange>,
        cursor: SyncCursor,
    ) -> impl Future<Output = Result<Vec<DomainEvent>, StoreError>> + Send;

    /// Allocates the next value of the named `reqSeq` counter (e.g. `"talk"`), starting at
    /// 0 and strictly increasing. Allocation is serialized and persisted before it returns,
    /// so a value is never handed out twice, even across restarts or when the request using
    /// it fails; at `i32::MAX` the counter is exhausted instead of wrapping. The engine
    /// reaches it through [`StoreReqSeq`].
    fn next_req_seq(&self, counter: &str) -> impl Future<Output = Result<i32, StoreError>> + Send;
}

/// Everything the engine stores. Implemented for every type that implements all
/// repositories.
pub trait Store:
    AccountRepo
    + ContactRepo
    + ChatRepo
    + MessageRepo
    + OutboxRepo
    + SyncRepo
    + MediaKeyRepo
    + E2eeRepo
    + MediaRepo
    + StickerRepo
{
}

impl<T> Store for T where
    T: AccountRepo
        + ContactRepo
        + ChatRepo
        + MessageRepo
        + OutboxRepo
        + SyncRepo
        + MediaKeyRepo
        + E2eeRepo
        + MediaRepo
        + StickerRepo
{
}
