//! The daemon engine's contracts and their in-memory fakes.
//!
//! - [`backend`]: [`Backend`], what `line-daemon` serves over IPC.
//! - [`secret`]: [`SecretStore`], credentials in the Secret Service, and [`FakeSecretStore`].
//! - [`store`]: storage repository traits ([`Store`]) and [`FakeStore`].
//! - [`rich`]: Flex, rich and HTML messages parsed into the `line_core::RichContent` tree the
//!   GUI draws, within fixed limits.
//! - [`sync`]: [`EventSource`], one batch of sync operations plus the new cursor,
//!   [`LongPollSource`] over `line_api::TalkApi::sync`, and [`FakeEventSource`]. Errors are
//!   `line_api::ApiError`; `reqSeq` values reach `line-api` through [`StoreReqSeq`].
//! - `demo` (feature `demo`): `DemoBackend`, a deterministic synthetic [`Backend`].
//!
//! Contract: `docs/src/architecture/service.md`.

pub mod backend;
pub mod rich;
pub mod secret;
pub mod store;
pub mod sync;

#[cfg(feature = "demo")]
pub mod demo;

pub use backend::{Backend, EVENT_CHANNEL_CAPACITY, validate_settings};
pub use secret::{AccountId, FakeSecretStore, Secret, SecretError, SecretKind, SecretStore};
pub use store::{
    AccountRepo, ChatRepo, ContactRepo, FakeStore, MessageRepo, OutboxRepo, Store, StoreError,
    StoreReqSeq, SyncChange, SyncRepo, TALK_REQ_SEQ_COUNTER, Upsert,
};
pub use sync::{
    EventSource, FakeEventFeed, FakeEventSource, LongPollSource, Resync, SYNC_BATCH_COUNT,
    SyncBatch, SyncCursor,
};

#[cfg(feature = "demo")]
pub use demo::{DemoBackend, DemoConfig, Fixtures};
