//! Shared, I/O-free domain types of line4linux.
//!
//! - [`objects`]: immutable value objects (ids, content metadata, reactions, relations,
//!   read markers, E2EE / send / consent state).
//! - [`entities`]: mutable data with an identity (messages, contacts, our profile, chats).
//! - [`event`]: domain events.
//! - [`app`]: view types shared by the engine `Backend` and the IPC protocol.
//! - [`Redacted`]: keeps secrets and message bodies out of logs.
//!
//! Contract: `docs/src/architecture/core.md`.

mod macros;
mod redacted;

pub mod app;
pub mod entities;
pub mod event;
pub mod objects;

pub use app::{
    AppError, AppEvent, ChatEncryption, ChatListEntry, ColorScheme, DEFAULT_FONT_SIZE, DaemonState,
    DeviceKind, EmojiPackage, EnterKey, FONT_SIZES, HISTORY_PAGE_SIZE, HistoryCursor, HistoryPage,
    HistoryRequest, IdentityOverride, KeyringState, KickReason, LocationShare, LoginFailure,
    LoginStep, MediaFile, MediaRequest, MediaSource, MediaVariant, MessagePreview,
    NotificationPreview, OutboxEntry, Outgoing, OutgoingContent, PickerCatalog, RECENT_STICKERS,
    SearchHit, SearchQuery, SessionState, Settings, Snapshot, StickerPackage, SyncState, TextRange,
};
pub use entities::chat::{Chat, GroupExtra};
pub use entities::contact::Contact;
pub use entities::message::Message;
pub use entities::profile::Profile;
pub use event::{DomainEvent, MembershipChange};
pub use objects::contact::{ContactRelation, ContactStatus};
pub use objects::content::{
    ContentMetadata, ContentType, EditInfo, MediaInfo, Mention, MentionTarget, MetadataError,
    Sticker, StickerImage, StickerKind, Sticon,
};
pub use objects::e2ee::{DecryptFailure, E2eeState, KeyFingerprint, PlaintextConsent, SealVersion};
pub use objects::id::{
    ChatId, ChatIdError, ChatKind, ClientMsgId, MessageId, MessageIdError, Mid, MidError, MidType,
    Timestamp,
};
pub use objects::message::{ReadMarker, RelatedMessage, RelationType};
pub use objects::reaction::{
    PaidReaction, PredefinedReaction, Reaction, ReactionChange, ReactionKind,
};
pub use objects::rich::{NotAWebLink, RichContent, RichLayout, RichNode, WebLink};
pub use objects::send::{SendFailure, SendState};
pub use redacted::Redacted;
