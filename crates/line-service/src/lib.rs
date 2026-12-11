//! The daemon engine's contracts and their in-memory fakes.
//!
//! - [`backend`]: [`Backend`], what `line-daemon` serves over IPC.
//! - [`engine`]: [`Engine`], the real [`Backend`] that composes everything below.
//! - [`secret`]: [`SecretStore`], credentials in the Secret Service: [`KeyringSecretStore`]
//!   (oo7) and [`FakeSecretStore`].
//! - [`store`]: storage repository traits ([`Store`]): [`SqlStore`] (SQLCipher through sqlx,
//!   migrations in `migrations/`) and [`FakeStore`]; E2EE state ([`E2eeRepo`]), media keys
//!   ([`MediaKeyRepo`]) and the media cache index ([`MediaRepo`]).
//! - [`rich`]: Flex, rich and HTML messages parsed into the `line_core::RichContent` tree the
//!   GUI draws, within fixed limits.
//! - [`sync`]: [`EventSource`], one batch of sync operations plus the new cursor,
//!   [`LongPollSource`] over `line_api::TalkApi::sync`, and [`FakeEventSource`];
//!   [`SyncLoop`], the task that applies batches through a [`SyncHandler`] and stores the
//!   cursor, with [`FakeSyncHandler`]; [`OperationDecoder`], the `OpType` mapping, with the
//!   [`ReceivePipeline`] seam for sealed messages and [`SentEchoes`] for our own sends.
//!   Errors are `line_api::ApiError`; `reqSeq` values reach `line-api` through
//!   [`StoreReqSeq`].
//! - `demo` (feature `demo`): `DemoBackend`, a deterministic synthetic [`Backend`].
//! - [`limit`]: [`RateLimiter`], the client-side request budget, and [`Limited`], which puts
//!   it in front of the line-api traits.
//! - [`resync`]: [`Resyncer`], the initial and full sync (profile, contacts, chats, message
//!   boxes). [`history`]: [`HistoryLoader`], local history pages backfilled from LINE.
//! - [`e2ee`]: [`KeyStore`], the Letter Sealing key store, with [`KeyPipeline`] (the
//!   [`ReceivePipeline`]) and [`SealKeys`] (what the send pipeline asks), plus the keychain
//!   payload and key fingerprints.
//! - [`send`]: [`SendQueue`], the outbox workers with sealing, plaintext consent and the
//!   retry table, and the [`MediaSend`] seam.
//! - [`media`]: [`MediaService`], OBS and CDN media with the file cache; it implements
//!   [`MediaSend`].
//! - [`picker`]: [`PickerService`], the sticker and emoji picker over the stored owned
//!   products, refreshed from ShopService.
//!
//! Contract: `docs/src/architecture/service.md`.

pub mod backend;
pub mod e2ee;
pub mod engine;
pub mod history;
pub mod limit;
pub mod media;
pub mod picker;
pub mod resync;
pub mod rich;
pub mod secret;
pub mod send;
pub mod store;
pub mod sync;

#[cfg(feature = "demo")]
pub mod demo;

pub use backend::{Backend, EVENT_CHANNEL_CAPACITY, validate_settings};
pub use e2ee::{
    Invalidate, KeyError, KeyPipeline, KeyStore, KeychainPayloadError, NotSealable, SealKey,
    SealKeys, SealPlan, decode_keychain, encode_keychain, fingerprint,
};
pub use engine::{Engine, EngineConfig, Network};
pub use history::HistoryLoader;
pub use limit::{Limited, LimiterState, RateLimiter};
pub use media::MediaService;
pub use picker::{PICKER_REFRESH_INTERVAL, PickerService};
pub use resync::Resyncer;
pub use secret::{
    AccountId, FakeSecretStore, KeyringSecretStore, Secret, SecretError, SecretKind, SecretStore,
    SessionPayload, SessionTokens, StoredRetryPolicy,
};
pub use send::{MediaFlow, MediaSend, SealedUpload, SendQueue};
pub use store::{
    AccountRepo, AttachmentKind, AttachmentRecord, CacheKind, ChatRepo, ContactRepo, DB_FILE_NAME,
    DbKey, E2eeRepo, FakeStore, MediaKeyRepo, MediaRepo, MessageRepo, OpenError, OutboxRepo,
    ReplayCheck, SqlStore, StickerRepo, Store, StoreError, StoreReqSeq, SyncChange, SyncRepo,
    TALK_REQ_SEQ_COUNTER, Upsert,
};
pub use sync::{
    EventSource, FakeEventFeed, FakeEventSource, FakeSyncHandler, LongPollSource, Opened,
    OperationDecoder, RATE_LIMIT_PAUSE, ReceivePipeline, Resync, SYNC_BACKOFF, SYNC_BATCH_COUNT,
    SentEchoes, SyncBatch, SyncCursor, SyncError, SyncExit, SyncHandler, SyncLog, SyncLoop,
    is_sealed,
};

#[cfg(feature = "demo")]
pub use demo::{DemoBackend, DemoConfig, Fixtures};
