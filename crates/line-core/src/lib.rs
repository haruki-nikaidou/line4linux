//! Shared, I/O-free domain types of line4linux.
//!
//! - [`id`]: mids, chat ids (with the chat-id rule), message ids, client message ids,
//!   timestamps.
//! - [`content`]: `ContentType` and typed `contentMetadata` helpers (mentions with UTF-16
//!   offsets, stickers, sticons, media keys, edit markers).
//! - [`reaction`]: reactions and the reaction operation's `param2` JSON.
//! - [`model`]: messages, contacts, profiles, chats, read markers, E2EE / send / consent state.
//! - [`event`]: domain events.
//! - [`app`]: view types shared by the engine `Backend` and the IPC protocol.
//! - [`Redacted`]: keeps secrets and message bodies out of logs.
//!
//! Contract: `docs/src/architecture/core.md`.

mod macros;
mod redacted;

pub mod app;
pub mod content;
pub mod event;
pub mod id;
pub mod model;
pub mod reaction;

pub use app::{
    AppError, AppEvent, ChatEncryption, ChatListEntry, DaemonState, DeviceKind, HISTORY_PAGE_SIZE,
    HistoryCursor, HistoryPage, HistoryRequest, KeyringState, KickReason, LoginFailure, LoginStep,
    MediaFile, MediaRequest, MediaSource, MediaVariant, MessagePreview, NotificationPreview,
    OutboxEntry, Outgoing, OutgoingContent, SearchHit, SearchQuery, SessionState, Settings,
    Snapshot, SyncState, TextRange,
};
pub use content::{
    ContentMetadata, ContentType, EditInfo, MediaInfo, Mention, MentionTarget, MetadataError,
    Sticker, Sticon,
};
pub use event::{DomainEvent, MembershipChange};
pub use id::{
    ChatId, ChatIdError, ChatKind, ClientMsgId, MessageId, MessageIdError, Mid, MidError, MidType,
    Timestamp,
};
pub use model::{
    Chat, Contact, ContactRelation, ContactStatus, DecryptFailure, E2eeState, GroupExtra,
    KeyFingerprint, Message, PlaintextConsent, Profile, ReadMarker, RelatedMessage, RelationType,
    SealVersion, SendFailure, SendState,
};
pub use reaction::{PaidReaction, PredefinedReaction, Reaction, ReactionChange, ReactionKind};
pub use redacted::Redacted;
