//! The daemon engine's contracts and their in-memory fakes.
//!
//! - [`backend`]: [`Backend`], what `line-daemon` serves over IPC.
//! - [`secret`]: [`SecretStore`], credentials in the Secret Service: [`KeyringSecretStore`]
//!   (oo7) and [`FakeSecretStore`].
//! - [`store`]: storage repository traits ([`Store`]): [`SqlStore`] (SQLCipher through sqlx,
//!   migrations in `migrations/`) and [`FakeStore`].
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
//! - [`limit`]: [`RateLimiter`](limit::RateLimiter), the client-side request budget, and
//!   [`Limited`](limit::Limited), which puts it in front of the line-api traits.
//! - [`e2ee`]: the Letter Sealing seams of the send pipeline ([`SealKeys`](e2ee::SealKeys),
//!   [`seal`](e2ee::seal)).
//! - [`send`]: the media seam of the send pipeline ([`MediaSend`](send::MediaSend)).
//! - [`resync`], [`history`], [`media`]: the initial sync, history paging and the media
//!   pipeline.
//!
//! Contract: `docs/src/architecture/service.md`.

pub mod backend;
pub mod e2ee;
pub mod history;
pub mod limit;
pub mod media;
pub mod resync;
pub mod rich;
pub mod secret;
pub mod send;
pub mod store;
pub mod sync;

#[cfg(feature = "demo")]
pub mod demo;

pub use backend::{Backend, EVENT_CHANNEL_CAPACITY, validate_settings};
pub use secret::{
    AccountId, FakeSecretStore, KeyringSecretStore, Secret, SecretError, SecretKind, SecretStore,
};
pub use store::{
    AccountRepo, ChatRepo, ContactRepo, DB_FILE_NAME, DbKey, FakeStore, MessageRepo, OpenError,
    OutboxRepo, SqlStore, Store, StoreError, StoreReqSeq, SyncChange, SyncRepo,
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
