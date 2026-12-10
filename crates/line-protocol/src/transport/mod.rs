//! Byte-level LEGY RPC transport contract
//! (docs/src/prepare/line-protocol.md §3, contract: docs/src/architecture/transport.md).
//!
//! An [`RpcTransport`] posts an already encoded Thrift body to an [`Endpoint`] and hands back
//! the effective status, the body and a rotated access token. Encoding, decoding and typed
//! calls live above it (`line-api`); [`LegyTransport`] is the HTTPS implementation, and it
//! renders its headers with [`crate::identity::render_headers`].

pub mod fake;
pub mod legy;

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use line_core::Redacted;

use crate::endpoint::Endpoint;
use crate::thrift::Proto;

pub use fake::FakeTransport;
pub use legy::{LegyBuildError, LegyTransport, LegyTransportBuilder};

/// Header names of the LEGY surface (docs/src/prepare/line-protocol.md §3.1, §3.2, §7).
/// Names are lowercase, as HTTP/2 requires.
pub mod header {
    /// Client identity: `<DEVICE>\t<appVersion>\t<systemName>\t<systemVersion>`.
    pub const X_LINE_APPLICATION: &str = "x-line-application";
    /// User agent, rendered from the identity profile.
    pub const USER_AGENT: &str = "user-agent";
    /// Access token, or the QR login session id during login. Never logged.
    pub const X_LINE_ACCESS: &str = "x-line-access";
    /// Locale of server-generated text.
    pub const X_LAL: &str = "x-lal";
    /// Protocol version; `1` enables status wrapping in [`X_LC`].
    pub const X_LPV: &str = "x-lpv";
    /// Logical HTTP method.
    pub const X_LHM: &str = "x-lhm";
    /// Long-poll hold time the server may use, in milliseconds.
    pub const X_LST: &str = "x-lst";
    /// Body type of Thrift requests.
    pub const CONTENT_TYPE: &str = "content-type";
    /// Accepted body type of Thrift responses.
    pub const ACCEPT: &str = "accept";
    /// Response: the rotated access token. Never logged.
    pub const X_LINE_NEXT_ACCESS: &str = "x-line-next-access";
    /// Response: the real status when the request carried `x-lpv: 1`.
    pub const X_LC: &str = "x-lc";
    /// OBS upload request: base64 JSON upload parameters.
    pub const X_OBS_PARAMS: &str = "x-obs-params";
    /// OBS request: base64 JSON talk metadata.
    pub const X_TALK_META: &str = "x-talk-meta";
    /// OBS upload response: object id.
    pub const X_OBS_OID: &str = "x-obs-oid";
    /// OBS upload response: object hash.
    pub const X_OBS_HASH: &str = "x-obs-hash";
    /// OBS upload response: group id of a grouped-image upload.
    pub const X_LINE_MESSAGE_GID: &str = "x-line-message-gid";
}

/// Media type of Thrift bodies (docs/src/prepare/line-protocol.md §3.1).
pub const THRIFT_CONTENT_TYPE: &str = "application/x-thrift";

/// Client timeout of an ordinary RPC (docs/src/prepare/line-protocol.md §3.6).
pub const RPC_TIMEOUT: Duration = Duration::from_secs(30);
/// Client timeout of the `/SYNC4` long-poll, which sends no `x-lst`
/// (docs/src/prepare/line-protocol.md §3.6).
pub const SYNC_TIMEOUT: Duration = Duration::from_secs(180);
/// Added to an `x-lst` hold to get the client timeout of that long-poll
/// (docs/src/prepare/line-protocol.md §3.6).
pub const LONG_POLL_GRACE: Duration = Duration::from_secs(5);

/// Idle long-poll status: `/SYNC4` answers it with an empty body; re-poll immediately
/// (docs/src/prepare/line-protocol.md §3.3).
pub const STATUS_IDLE_LONG_POLL: u16 = 410;

/// Largest response body a transport accepts, in bytes. A larger body is
/// [`TransportError::ResponseTooLarge`]; implementations stop reading at the limit instead of
/// buffering the rest. **[INFERENCE]**: no source gives a size; 16 MiB is far above any
/// Thrift reply the MVP expects and bounds the memory a broken or hostile peer can claim.
pub const MAX_RESPONSE_BODY: usize = 16 * 1024 * 1024;

/// One Thrift call on the wire. `Debug` prints the body length only and the token as
/// `<redacted>`: bodies carry message text, tokens and certificates (AGENTS.md hard rule 4).
#[derive(Clone, PartialEq, Eq)]
pub struct RpcRequest {
    /// Where the body goes; also selects the [`Proto`] of both bodies.
    pub endpoint: Endpoint,
    /// Value of `x-line-access`: the access token, the QR login session id during login,
    /// or `None` before login.
    pub access: Option<Redacted<String>>,
    /// The encoded Thrift message, in [`Self::proto`].
    pub body: Bytes,
    /// Server hold time sent as `x-lst` (milliseconds on the wire). `None` for ordinary
    /// calls and for `/SYNC4`, which sends no hint.
    pub long_poll: Option<Duration>,
}

impl RpcRequest {
    /// An ordinary call without a token and without a long-poll hold.
    pub fn new(endpoint: Endpoint, body: impl Into<Bytes>) -> Self {
        RpcRequest {
            endpoint,
            access: None,
            body: body.into(),
            long_poll: None,
        }
    }

    /// Sets the value of `x-line-access`.
    pub fn with_access(mut self, access: Redacted<String>) -> Self {
        self.access = Some(access);
        self
    }

    /// Sets the `x-lst` server hold.
    pub fn with_long_poll(mut self, hold: Duration) -> Self {
        self.long_poll = Some(hold);
        self
    }

    /// Protocol of the request and response bodies.
    pub const fn proto(&self) -> Proto {
        self.endpoint.proto()
    }

    /// Client timeout the transport applies: the `x-lst` hold plus [`LONG_POLL_GRACE`],
    /// [`SYNC_TIMEOUT`] on `/SYNC4`, otherwise [`RPC_TIMEOUT`].
    pub fn timeout(&self) -> Duration {
        match (self.long_poll, self.endpoint) {
            (Some(hold), _) => hold + LONG_POLL_GRACE,
            (None, Endpoint::Sync) => SYNC_TIMEOUT,
            (None, _) => RPC_TIMEOUT,
        }
    }
}

impl fmt::Debug for RpcRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RpcRequest")
            .field("endpoint", &self.endpoint)
            .field("access", &self.access)
            .field("body_len", &self.body.len())
            .field("long_poll", &self.long_poll)
            .finish()
    }
}

/// What LEGY answered. `Debug` prints the body length only and the token as `<redacted>`.
#[derive(Clone, PartialEq, Eq)]
pub struct RpcResponse {
    /// Effective status: `x-lc` when present, otherwise the HTTP status
    /// ([`effective_status`]). `200` carries a Thrift reply, which may hold a declared
    /// exception.
    pub status: u16,
    /// Response body in the request's [`Proto`]; empty for most non-200 statuses. At most
    /// [`MAX_RESPONSE_BODY`] bytes.
    pub body: Bytes,
    /// Token from `x-line-next-access`. Any response on any path may carry it; the caller
    /// replaces its stored token before looking at the status.
    pub next_access: Option<Redacted<String>>,
}

impl RpcResponse {
    /// A `200` reply carrying `body`.
    pub fn ok(body: impl Into<Bytes>) -> Self {
        RpcResponse {
            status: 200,
            body: body.into(),
            next_access: None,
        }
    }

    /// An empty-body reply with `status`, e.g. [`STATUS_IDLE_LONG_POLL`].
    pub fn with_status(status: u16) -> Self {
        RpcResponse {
            status,
            body: Bytes::new(),
            next_access: None,
        }
    }

    /// Adds a rotated token (`x-line-next-access`).
    pub fn with_next_access(mut self, token: Redacted<String>) -> Self {
        self.next_access = Some(token);
        self
    }

    /// The Thrift body of a `200`, or [`TransportError::Status`]. Take
    /// [`Self::next_access`] first: this drops it.
    pub fn error_for_status(self) -> Result<Bytes, TransportError> {
        match self.status {
            200 => Ok(self.body),
            status => Err(TransportError::Status { status }),
        }
    }
}

impl fmt::Debug for RpcResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RpcResponse")
            .field("status", &self.status)
            .field("body_len", &self.body.len())
            .field("next_access", &self.next_access)
            .finish()
    }
}

/// Why a call produced no usable Thrift reply. Messages never contain headers, bodies or
/// tokens (docs/src/prepare/line-protocol.md §3.3).
///
/// Every error raised after the response head arrived carries that head's
/// `x-line-next-access` ([`Self::next_access`]): any response may rotate the token, and a
/// broken body must not lose it.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TransportError {
    /// LEGY answered with a non-200 effective status ([`RpcResponse::error_for_status`]).
    #[error("LEGY answered with status {status}")]
    Status {
        /// The effective status.
        status: u16,
    },
    /// No complete response within [`RpcRequest::timeout`].
    #[error("request timed out after {after:?}")]
    Timeout {
        /// The timeout that elapsed.
        after: Duration,
        /// Rotated token, when the head arrived before the body timed out.
        next_access: Option<Redacted<String>>,
    },
    /// DNS, TCP, TLS or HTTP failure before a response head arrived.
    #[error("connection failed: {0}")]
    Connection(String),
    /// A response that is not a LEGY Thrift response: a non-Thrift error page, an
    /// `x-lc` that is not a status code, or a body cut short.
    #[error("unparsable response with status {status}")]
    Unparsable {
        /// The HTTP status of that response.
        status: u16,
        /// Rotated token of that response.
        next_access: Option<Redacted<String>>,
    },
    /// The gateway refused the request before any service saw it, e.g. the empty-body
    /// `404` from `server: legy` seen on `/enc` since 2026-11-18.
    #[error("gateway rejected the request with status {status}")]
    GatewayRejected {
        /// The HTTP status of the rejection.
        status: u16,
        /// Rotated token of that response.
        next_access: Option<Redacted<String>>,
    },
    /// The response body exceeded [`MAX_RESPONSE_BODY`].
    #[error("response body exceeds {limit} bytes")]
    ResponseTooLarge {
        /// The limit that was exceeded.
        limit: usize,
        /// Rotated token of that response.
        next_access: Option<Redacted<String>>,
    },
}

impl TransportError {
    /// `410` on a long-poll: nothing happened; poll again.
    pub fn is_idle_long_poll(&self) -> bool {
        matches!(
            self,
            TransportError::Status {
                status: STATUS_IDLE_LONG_POLL
            }
        )
    }

    /// `400`/`401`/`403`, which the references treat as logged out
    /// (docs/src/prepare/line-protocol.md §3.3).
    pub fn is_unauthorized(&self) -> bool {
        matches!(
            self,
            TransportError::Status {
                status: 400 | 401 | 403
            }
        )
    }

    /// The `x-line-next-access` token of the response this error came from, if its head
    /// arrived and carried one. The caller stores it like the token of an `Ok` response.
    pub fn next_access(&self) -> Option<&Redacted<String>> {
        match self {
            TransportError::Timeout { next_access, .. }
            | TransportError::Unparsable { next_access, .. }
            | TransportError::GatewayRejected { next_access, .. }
            | TransportError::ResponseTooLarge { next_access, .. } => next_access.as_ref(),
            TransportError::Status { .. } | TransportError::Connection(_) => None,
        }
    }
}

/// Effective status of a response to a request sent with `x-lpv: 1`: LEGY answers `200` and
/// puts the real status in `x-lc` (docs/src/prepare/line-protocol.md §3.3).
///
/// Without `x-lc` the HTTP status stands. An `x-lc` that is not a three-digit status is
/// [`TransportError::Unparsable`] (without a token: the caller adds the response's).
pub fn effective_status(http_status: u16, x_lc: Option<&str>) -> Result<u16, TransportError> {
    let Some(raw) = x_lc else {
        return Ok(http_status);
    };
    match raw.trim().parse::<u16>() {
        Ok(status) if (100..=599).contains(&status) => Ok(status),
        _ => Err(TransportError::Unparsable {
            status: http_status,
            next_access: None,
        }),
    }
}

/// Sends encoded Thrift bodies to LEGY.
///
/// Contract for implementations:
/// - render the request headers with [`crate::identity::render_headers`] and
///   [`crate::identity::RequestKind::Thrift`], `POST https://<legy-host><endpoint path>`;
/// - apply [`RpcRequest::timeout`] and report it as [`TransportError::Timeout`];
/// - stop reading a body at [`MAX_RESPONSE_BODY`] bytes and report
///   [`TransportError::ResponseTooLarge`] (also when `content-length` announces more);
/// - return `Ok` for every response LEGY answered, with [`effective_status`] and the
///   `x-line-next-access` token, whatever the status; errors after the response head carry
///   that token ([`TransportError::next_access`]);
/// - never log `x-line-access`, `x-line-next-access` or bodies;
/// - never resend a request that may have reached a server: callers own retries, backoff
///   and token refresh (a request whose connection could not be established may go to the
///   next host, [`LegyTransport`]);
/// - stop the call when the returned future is dropped (long-poll cancellation,
///   docs/src/prepare/line-protocol.md §9.3).
pub trait RpcTransport: Send + Sync {
    /// Sends one call and waits for its response.
    fn call(
        &self,
        request: RpcRequest,
    ) -> impl Future<Output = Result<RpcResponse, TransportError>> + Send;
}

impl<T: RpcTransport + ?Sized> RpcTransport for &T {
    fn call(
        &self,
        request: RpcRequest,
    ) -> impl Future<Output = Result<RpcResponse, TransportError>> + Send {
        (**self).call(request)
    }
}

impl<T: RpcTransport + ?Sized> RpcTransport for Arc<T> {
    fn call(
        &self,
        request: RpcRequest,
    ) -> impl Future<Output = Result<RpcResponse, TransportError>> + Send {
        (**self).call(request)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn x_lc_replaces_the_http_status() {
        assert_eq!(effective_status(200, Some("410")), Ok(410));
        assert_eq!(effective_status(200, Some(" 200 ")), Ok(200));
        assert_eq!(effective_status(403, None), Ok(403));
        assert_eq!(
            effective_status(200, Some("legy")),
            Err(TransportError::Unparsable {
                status: 200,
                next_access: None
            })
        );
        assert_eq!(
            effective_status(200, Some("42")),
            Err(TransportError::Unparsable {
                status: 200,
                next_access: None
            })
        );
    }

    #[test]
    fn timeout_follows_the_long_poll_table() {
        let plain = RpcRequest::new(Endpoint::Talk, Bytes::new());
        assert_eq!(plain.timeout(), RPC_TIMEOUT);
        let sync = RpcRequest::new(Endpoint::Sync, Bytes::new());
        assert_eq!(sync.timeout(), SYNC_TIMEOUT);
        let qr = RpcRequest::new(Endpoint::SecondaryQrLoginPermitNotice, Bytes::new())
            .with_long_poll(Duration::from_millis(150_000));
        assert_eq!(qr.timeout(), Duration::from_secs(155));
    }

    #[test]
    fn non_200_becomes_a_status_error() {
        let idle = RpcResponse::with_status(STATUS_IDLE_LONG_POLL)
            .error_for_status()
            .unwrap_err();
        assert!(idle.is_idle_long_poll());
        assert!(!idle.is_unauthorized());
        let denied = RpcResponse::with_status(403)
            .error_for_status()
            .unwrap_err();
        assert!(denied.is_unauthorized());
        assert_eq!(
            RpcResponse::ok(Bytes::from_static(b"\x82")).error_for_status(),
            Ok(Bytes::from_static(b"\x82"))
        );
    }

    #[test]
    fn debug_output_hides_tokens_and_bodies() {
        let request = RpcRequest::new(Endpoint::Talk, Bytes::from_static(b"synthetic-body"))
            .with_access(Redacted::new("synthetic-access".to_owned()));
        let response = RpcResponse::ok(Bytes::from_static(b"synthetic-reply"))
            .with_next_access(Redacted::new("synthetic-next".to_owned()));
        let printed = format!("{request:?} {response:?}");
        assert!(!printed.contains("synthetic"), "{printed}");
        assert!(printed.contains("body_len: 14"), "{printed}");
        assert!(printed.contains("body_len: 15"), "{printed}");
    }
}
