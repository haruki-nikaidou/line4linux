//! Typed LINE service contract the engine (`line-service`) consumes, and its implementation.
//!
//! - [`AuthApi`]: QR + PIN login as resumable steps, token refresh, logout.
//! - [`TalkApi`]: profile, contacts, chats, history, send, unsend, reactions, read receipts,
//!   media flow, sync.
//! - [`E2eeKeyApi`]: Letter Sealing key RPCs (never identity-key registration).
//! - [`ApiError`] and [`classify`]: what a failure means and what to do about it.
//! - [`call`]: the call layer over `line_protocol::transport::RpcTransport`: typed requests,
//!   the [`TokenStore`] adopting `x-line-next-access`, and refresh-and-replay-once through a
//!   [`TokenRefresher`].
//! - [`LineClient`]: the implementation of all three traits on the call layer, with the
//!   token lifecycle of [`token`] ([`SessionSink`], [`RefreshSchedule`], the proactive
//!   refresh).
//! - [`ObsSession`]: OBS media with the plain → encrypted OBS token fallback.
//! - [`ShopApi`] and [`shop`]: owned sticker and emoji products (`getOwnedProductSummaries`)
//!   as picker packages.
//! - [`ReqSeqSource`] / [`ReqSeq`]: persisted, never reused request sequence numbers.
//! - [`fake::FakeLineApi`]: scripted in-memory implementation of the traits.
//!
//! Contract: `docs/src/architecture/api.md`; error model: `docs/src/architecture/errors.md`.

pub mod auth;
pub mod call;
pub mod client;
pub mod e2ee;
pub mod error;
pub mod fake;
pub mod obs;
pub mod req_seq;
pub mod shop;
pub mod talk;
pub mod token;

pub use auth::{AuthApi, LoginCredentials, LoginProgress, RetryPolicy, Tokens};
pub use call::{RpcClient, TokenRefresher, TokenSink, TokenStore};
pub use client::{LineClient, QrLoginSession};
pub use e2ee::{E2eeKeyApi, GroupKeyRegistration};
pub use error::{
    ApiError, CallContext, CallFailure, KeyHandOverFailure, LogoutReason, RateLimit, Retry,
    classify,
};
pub use obs::{MediaError, ObsSession, ObsTokenSource};
pub use req_seq::{MemoryReqSeqSource, ReqSeq, ReqSeqExhausted, ReqSeqSource};
pub use shop::{OWNED_PAGE_SIZE, ShopApi};
pub use talk::{ChatMids, MessageAnchor, TalkApi};
pub use token::{RefreshSchedule, SessionSink};

/// Everything the engine needs from LINE; implemented by every type that implements the three
/// service traits.
pub trait LineApi: AuthApi + TalkApi + E2eeKeyApi {}

impl<T: AuthApi + TalkApi + E2eeKeyApi> LineApi for T {}
