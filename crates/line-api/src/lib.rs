//! Typed LINE service contract the engine (`line-service`) consumes.
//!
//! - [`AuthApi`]: QR + PIN login as resumable steps, token refresh, logout.
//! - [`TalkApi`]: profile, contacts, chats, history, send, unsend, reactions, read receipts,
//!   media flow, sync.
//! - [`E2eeKeyApi`]: Letter Sealing key RPCs (never identity-key registration).
//! - [`ApiError`] and [`classify`]: what a failure means and what to do about it.
//! - [`ReqSeqSource`] / [`ReqSeq`]: persisted, never reused request sequence numbers.
//! - [`fake::FakeLineApi`]: scripted in-memory implementation of all three traits.
//!
//! The implementations over `line_protocol::transport::RpcTransport` are milestone M3.
//! Contract: `docs/src/architecture/api.md`; error model: `docs/src/architecture/errors.md`.

pub mod auth;
pub mod e2ee;
pub mod error;
pub mod fake;
pub mod req_seq;
pub mod talk;

pub use auth::{AuthApi, KeyChain, KeyPair, LoginCredentials, LoginProgress, RetryPolicy, Tokens};
pub use e2ee::{E2eeKeyApi, GroupKeyRegistration};
pub use error::{ApiError, CallContext, CallFailure, LogoutReason, RateLimit, Retry, classify};
pub use req_seq::{MemoryReqSeqSource, ReqSeq, ReqSeqExhausted, ReqSeqSource};
pub use talk::{ChatMids, MessageAnchor, TalkApi};

/// Everything the engine needs from LINE; implemented by every type that implements the three
/// service traits.
pub trait LineApi: AuthApi + TalkApi + E2eeKeyApi {}

impl<T: AuthApi + TalkApi + E2eeKeyApi> LineApi for T {}
