//! `mocked-server`: a fake LEGY for tests and manual runs (docs/src/prepare/line-protocol.md
//! §10.3, docs/src/prepare/line-api.md §8.1).
//!
//! Start one in-process from a `#[tokio::test]`:
//!
//! ```no_run
//! # async fn demo() -> Result<(), Box<dyn std::error::Error>> {
//! use mocked_server::{MockServer, ThriftService};
//! use line_protocol::endpoint::Endpoint;
//!
//! let server = MockServer::builder()
//!     .endpoint(Endpoint::Talk, ThriftService::new().void_method("noop"))
//!     .start()
//!     .await?;
//! let client = reqwest::Client::builder()
//!     .tls_certs_only([reqwest::Certificate::from_pem(server.ca_pem().as_bytes())?])
//!     .build()?;
//! let url = server.url("/S4");
//! # let _ = (client, url);
//! # Ok(())
//! # }
//! ```
//!
//! The server speaks TLS with a certificate from a CA generated at start ([`MockServer::ca_pem`])
//! and negotiates HTTP/1.1 or h2 by ALPN. Each request runs through: route lookup → Thrift
//! `CALL` decoding → [faults](FaultPlan) → [header checks](HeaderRules) → handler →
//! [token rotation](TokenStore::rotate_on_next_response) → `x-lpv` → `x-lc` wrapping. Token
//! rotation also applies to fault answers (statuses, `TalkException`s, a reset mid-body), not
//! to the gateway pages (503 HTML, empty 404). [`MockServer::requests`] records every request
//! with the client address of its connection. Fixtures come from [`fixtures`] and are
//! synthetic (AGENTS.md hard rule 3); [`services`] has ready-made endpoint services (login,
//! token refresh, talk, sync, logout) over a synthetic [`Account`] and its [`Phone`], and
//! [`MockServerBuilder::obs`] / [`MockServerBuilder::cdn`] add a fake OBS and CDN.

pub mod account;
pub mod fault;
pub mod fixtures;
pub mod headers;
pub mod obs;
pub mod phone;
mod route;
mod server;
pub mod services;
mod thrift;
mod tls;
mod tokens;

pub use account::{Account, DEFAULT_SYNC_HOLD, IdentityKey};
pub use fault::{Fault, FaultPlan, FaultRule, LogoutReason, RateLimit, TalkError};
pub use headers::HeaderRules;
pub use obs::{ObsStore, StoredUpload};
pub use phone::{DeviceLogin, Phone};
pub use route::{HandlerFuture, MockRequest, MockResponse, PlainRoute, RecordedRequest};
pub use server::{MockServer, MockServerBuilder};
pub use thrift::{ThriftCall, ThriftService};
pub use tls::TestCa;
pub use tokens::{Refreshed, TokenPair, TokenState, TokenStore};

/// Errors starting a server.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Binding or inspecting the listener failed.
    #[error("listener: {0}")]
    Io(#[from] std::io::Error),
    /// Generating the test CA or the server certificate failed.
    #[error("certificate generation: {0}")]
    Certificate(#[from] rcgen::Error),
    /// Building the TLS configuration failed.
    #[error("TLS configuration: {0}")]
    Tls(#[from] rustls::Error),
}
