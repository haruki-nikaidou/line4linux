//! The HTTPS [`RpcTransport`]: plain Thrift over TLS to the LEGY hosts, with the official
//! client's headers (docs/src/prepare/line-protocol.md §3, §9.2–§9.3;
//! docs/src/prepare/line-api.md §1.2–§1.3, §2.1; contract: docs/src/architecture/transport.md).
//!
//! - reqwest with native-tls, HTTP/1.1 only, one keep-alive pool for every RPC. The pool opens
//!   a new connection whenever every pooled one is busy, so a pending long-poll never holds
//!   up an RPC (§3.4, §9.3: "pool size ≥ 2 per host").
//! - `accept-encoding` is left to reqwest, which then decompresses transparently (§3.7).
//! - No `/enc` (§4.2).
//! - Host failover: a call whose connection cannot be established goes to the next host,
//!   which stays the active host for later calls. Nothing else is resent.

use std::fmt;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use bytes::{Bytes, BytesMut};
use line_core::Redacted;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue as WireValue, SERVER};
use reqwest::{Certificate, Client, StatusCode, Url};
use tokio::time::{Instant, timeout_at};

use crate::endpoint::{LEGY_BACKUP_HOST, LEGY_HOST};
use crate::identity::{
    Header, HeaderValue, IdentityError, IdentityProfile, RequestKind, render_headers,
};

use super::{
    MAX_RESPONSE_BODY, RpcRequest, RpcResponse, RpcTransport, TransportError, effective_status,
    header,
};

/// Time allowed to open a TCP + TLS connection to one host before the call moves to the next
/// host. **[INFERENCE]**: no reference gives a value; it leaves room for both hosts within
/// [`super::RPC_TIMEOUT`].
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// [`RpcTransport`] over HTTPS to LEGY.
///
/// Every call is `POST https://<active host><endpoint path>` with the headers
/// [`render_headers`] gives for the configured [`IdentityProfile`]. Cheap to share behind an
/// `Arc`; concurrent calls run on separate pooled connections.
pub struct LegyTransport {
    client: Client,
    profile: IdentityProfile,
    hosts: Box<[String]>,
    active: AtomicUsize,
}

impl fmt::Debug for LegyTransport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LegyTransport")
            .field("device_type", &self.profile.device_type)
            .field("hosts", &self.hosts)
            .field("active_host", &self.active_host())
            .finish_non_exhaustive()
    }
}

/// Configures a [`LegyTransport`]. Get one from [`LegyTransport::builder`].
#[derive(Debug)]
pub struct LegyTransportBuilder {
    profile: IdentityProfile,
    hosts: Vec<String>,
    trust_only: Option<Vec<u8>>,
}

/// Why a [`LegyTransport`] could not be built. Messages carry no secrets: the profile and
/// hosts are public configuration.
#[derive(Debug, thiserror::Error)]
pub enum LegyBuildError {
    /// The identity profile is not one an official client sends.
    #[error("identity profile: {0}")]
    Identity(#[from] IdentityError),
    /// No host was configured.
    #[error("no LEGY host configured")]
    NoHost,
    /// A host is not a bare `host[:port]` authority.
    #[error("not a host[:port]: {0:?}")]
    Host(String),
    /// The trusted certificate is not valid PEM.
    #[error("trusted certificate is not a valid PEM certificate")]
    Certificate,
    /// reqwest refused the client configuration.
    #[error("HTTP client: {0}")]
    Client(String),
}

impl LegyTransportBuilder {
    /// Hosts to call, as `host[:port]`, primary first. Default: [`LEGY_HOST`], then
    /// [`LEGY_BACKUP_HOST`] (docs/src/prepare/line-api.md §2.1).
    pub fn hosts<I, S>(mut self, hosts: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.hosts = hosts.into_iter().map(Into::into).collect();
        self
    }

    /// Trusts only the certificate(s) in `pem` instead of the system roots: for
    /// `mocked-server` and its generated test CA.
    pub fn trust_only(mut self, pem: impl Into<Vec<u8>>) -> Self {
        self.trust_only = Some(pem.into());
        self
    }

    /// Checks the profile and the hosts and builds the HTTP client.
    pub fn build(self) -> Result<LegyTransport, LegyBuildError> {
        self.profile.validate()?;
        if self.hosts.is_empty() {
            return Err(LegyBuildError::NoHost);
        }
        if let Some(host) = self.hosts.iter().find(|host| !is_authority(host)) {
            return Err(LegyBuildError::Host(host.clone()));
        }
        // HTTP/1.1 keep-alive for RPC, as linejs and line-rs do (line-protocol.md §3.4).
        // No reqwest timeout: `call` applies the request's own deadline.
        let mut builder = Client::builder()
            .tls_backend_native()
            .http1_only()
            .connect_timeout(CONNECT_TIMEOUT);
        if let Some(pem) = &self.trust_only {
            let certs =
                Certificate::from_pem_bundle(pem).map_err(|_| LegyBuildError::Certificate)?;
            if certs.is_empty() {
                return Err(LegyBuildError::Certificate);
            }
            builder = builder.tls_certs_only(certs);
        }
        let client = builder
            .build()
            .map_err(|err| LegyBuildError::Client(describe(&err)))?;
        Ok(LegyTransport {
            client,
            profile: self.profile,
            hosts: self.hosts.into_boxed_slice(),
            active: AtomicUsize::new(0),
        })
    }
}

/// `true` for a bare `host[:port]`: no scheme, credentials, path, query or fragment.
pub(crate) fn is_authority(host: &str) -> bool {
    !host.contains(['/', '?', '#', '@'])
        && Url::parse(&format!("https://{host}/")).is_ok_and(|url| url.host_str().is_some())
}

impl LegyTransport {
    /// A builder for `profile` with the default hosts and the system trust roots.
    pub fn builder(profile: IdentityProfile) -> LegyTransportBuilder {
        LegyTransportBuilder {
            profile,
            hosts: vec![LEGY_HOST.to_owned(), LEGY_BACKUP_HOST.to_owned()],
            trust_only: None,
        }
    }

    /// The host calls currently go to: the primary until a connection to it fails.
    pub fn active_host(&self) -> &str {
        &self.hosts[self.active.load(Ordering::Relaxed)]
    }

    /// Makes the host after `failed` active, unless a concurrent call already moved on.
    /// Returns the index now active.
    fn fail_over_from(&self, failed: usize) -> usize {
        let next = (failed + 1) % self.hosts.len();
        match self
            .active
            .compare_exchange(failed, next, Ordering::Relaxed, Ordering::Relaxed)
        {
            Ok(_) => {
                tracing::warn!(
                    from = %self.hosts[failed],
                    to = %self.hosts[next],
                    "LEGY host unreachable, failing over"
                );
                next
            }
            Err(now) => now,
        }
    }

    /// Sends the request and waits for the response head. Moves to the next host only when
    /// the connection could not be established, so the request never reached a server.
    async fn send(&self, request: &RpcRequest) -> Result<reqwest::Response, TransportError> {
        let headers = wire_headers(&self.profile, request)?;
        let mut index = self.active.load(Ordering::Relaxed);
        let mut remaining = self.hosts.len();
        loop {
            remaining -= 1;
            let url = format!("https://{}{}", self.hosts[index], request.endpoint.path());
            let result = self
                .client
                .post(url)
                .headers(headers.clone())
                .body(request.body.clone())
                .send()
                .await;
            match result {
                Err(err) if err.is_connect() && remaining > 0 => {
                    tracing::debug!(error = %describe(&err), "connection failed");
                    index = self.fail_over_from(index);
                }
                Err(err) => return Err(TransportError::Connection(describe(&err))),
                Ok(response) => return Ok(response),
            }
        }
    }
}

impl RpcTransport for LegyTransport {
    async fn call(&self, request: RpcRequest) -> Result<RpcResponse, TransportError> {
        let after = request.timeout();
        let deadline = Instant::now() + after;
        let response = match timeout_at(deadline, self.send(&request)).await {
            Ok(response) => response?,
            Err(_) => {
                return Err(TransportError::Timeout {
                    after,
                    next_access: None,
                });
            }
        };
        let head = Head::of(&response);
        let body = match timeout_at(deadline, read_body(response)).await {
            Ok(Ok(body)) => body,
            Ok(Err(BodyError::TooLarge)) => {
                return Err(TransportError::ResponseTooLarge {
                    limit: MAX_RESPONSE_BODY,
                    next_access: head.next_access,
                });
            }
            Ok(Err(BodyError::Broken)) => {
                return Err(TransportError::Unparsable {
                    status: head.status.as_u16(),
                    next_access: head.next_access,
                });
            }
            Err(_) => {
                return Err(TransportError::Timeout {
                    after,
                    next_access: head.next_access,
                });
            }
        };
        head.into_response(body)
    }
}

/// [`render_headers`] as a header map; tokens are marked sensitive so the HTTP stack never
/// prints or HPACK-indexes them.
fn wire_headers(
    profile: &IdentityProfile,
    request: &RpcRequest,
) -> Result<HeaderMap, TransportError> {
    let rendered = render_headers(
        profile,
        request.access.as_ref(),
        RequestKind::Thrift {
            long_poll: request.long_poll,
        },
    );
    header_map(rendered).map_err(|name| {
        // The name is a constant; the value (possibly a token) is never printed.
        TransportError::Connection(format!("{name} is not a valid header value"))
    })
}

/// Rendered headers as a header map, secrets marked sensitive. `Err` names the header whose
/// value is not a valid header value; the value itself is never returned.
pub(crate) fn header_map(rendered: Vec<Header>) -> Result<HeaderMap, &'static str> {
    let mut headers = HeaderMap::with_capacity(rendered.len());
    for item in rendered {
        let mut value = WireValue::from_str(item.value.expose()).map_err(|_| item.name)?;
        if let HeaderValue::Secret(_) = item.value {
            value.set_sensitive(true);
        }
        headers.insert(HeaderName::from_static(item.name), value);
    }
    Ok(headers)
}

/// What the response head says, read before the body.
struct Head {
    status: StatusCode,
    x_lc: Option<String>,
    from_legy_gateway: bool,
    next_access: Option<Redacted<String>>,
}

impl Head {
    fn of(response: &reqwest::Response) -> Head {
        let text = |name: &str| {
            response
                .headers()
                .get(name)
                .and_then(|value| value.to_str().ok())
        };
        Head {
            status: response.status(),
            x_lc: text(header::X_LC).map(str::to_owned),
            from_legy_gateway: text(SERVER.as_str()).is_some_and(|server| server.trim() == "legy"),
            next_access: text(header::X_LINE_NEXT_ACCESS)
                .map(str::trim)
                .filter(|token| !token.is_empty())
                .map(|token| Redacted::new(token.to_owned())),
        }
    }

    /// Classifies a complete response (docs/src/prepare/line-protocol.md §3.3). Every request
    /// sends `x-lpv: 1`, so LEGY's services answer `200` with the real status in `x-lc`; an
    /// unwrapped non-200 comes from in front of them:
    /// - empty `404` from `server: legy`: the gateway refused the request;
    /// - any other empty non-200: a bare status (e.g. `403`, `410`, `502`), returned as `Ok`;
    /// - a non-200 with a body: an error page (e.g. the 503 HTML), not Thrift.
    fn into_response(self, body: Bytes) -> Result<RpcResponse, TransportError> {
        let http = self.status.as_u16();
        let status = match self.x_lc.as_deref() {
            Some(x_lc) => {
                effective_status(http, Some(x_lc)).map_err(|_| TransportError::Unparsable {
                    status: http,
                    next_access: self.next_access.clone(),
                })?
            }
            None if http == 200 => http,
            None if body.is_empty() && http == 404 && self.from_legy_gateway => {
                return Err(TransportError::GatewayRejected {
                    status: http,
                    next_access: self.next_access,
                });
            }
            None if body.is_empty() => http,
            None => {
                return Err(TransportError::Unparsable {
                    status: http,
                    next_access: self.next_access,
                });
            }
        };
        Ok(RpcResponse {
            status,
            body,
            next_access: self.next_access,
        })
    }
}

enum BodyError {
    TooLarge,
    Broken,
}

/// Reads the body up to [`MAX_RESPONSE_BODY`] bytes. A single-chunk body is not copied.
async fn read_body(mut response: reqwest::Response) -> Result<Bytes, BodyError> {
    let announced = response.content_length();
    if announced.is_some_and(|len| len > MAX_RESPONSE_BODY as u64) {
        return Err(BodyError::TooLarge);
    }
    let mut first: Option<Bytes> = None;
    let mut rest = BytesMut::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| BodyError::Broken)? {
        let read = first.as_ref().map_or(0, Bytes::len) + rest.len();
        if read + chunk.len() > MAX_RESPONSE_BODY {
            return Err(BodyError::TooLarge);
        }
        match &first {
            None => first = Some(chunk),
            Some(head) => {
                if rest.is_empty() {
                    let capacity = announced
                        .map_or(0, |len| len as usize)
                        .max(read + chunk.len());
                    rest.reserve(capacity);
                    rest.extend_from_slice(head);
                }
                rest.extend_from_slice(&chunk);
            }
        }
    }
    Ok(if rest.is_empty() {
        first.unwrap_or_default()
    } else {
        rest.freeze()
    })
}

/// A reqwest error without its URL, with its causes (TCP, TLS, HTTP). No headers or bodies
/// appear in these messages.
pub(crate) fn describe(err: &reqwest::Error) -> String {
    use std::error::Error as _;
    use std::fmt::Write as _;

    let mut message = if err.is_connect() {
        "connect error".to_owned()
    } else if err.is_request() {
        "request error".to_owned()
    } else if err.is_builder() {
        "client configuration error".to_owned()
    } else {
        "HTTP error".to_owned()
    };
    let mut source = err.source();
    while let Some(cause) = source {
        let _ = write!(message, ": {cause}");
        source = cause.source();
    }
    message
}
