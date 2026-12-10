//! The TLS listener, the route table and the request pipeline:
//! faults → header checks → handler → token rotation → `x-lpv` wrapping.

use std::collections::HashMap;
use std::convert::Infallible;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use futures::StreamExt;
use http_body_util::combinators::BoxBody;
use http_body_util::{BodyExt, Full, StreamBody};
use hyper::body::{Frame, Incoming};
use hyper::header::{CONTENT_LENGTH, CONTENT_TYPE, HeaderValue, SERVER};
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto;
use line_protocol::endpoint::Endpoint;
use tokio::net::{TcpListener, TcpStream};
use tokio::task::{JoinHandle, JoinSet};
use tokio_rustls::TlsAcceptor;

use crate::Error;
use crate::fault::{Fault, FaultPlan, SERVICE_UNAVAILABLE_HTML};
use crate::headers::{self, HeaderRules};
use crate::route::{MockRequest, MockResponse, PlainRoute, RecordedRequest};
use crate::thrift::{ThriftCall, ThriftService};
use crate::tls::TestCa;
use crate::tokens::{TokenState, TokenStore};

/// Response body type of the server.
type Body = BoxBody<Bytes, io::Error>;

/// How many body bytes [`Fault::ResetMidBody`] sends before aborting, and how many it announces.
const RESET_SENT: usize = 16;
const RESET_ANNOUNCED: usize = 64;

/// Everything registered on one path.
#[derive(Default)]
struct PathRoutes {
    thrift: Option<ThriftService>,
    plain: HashMap<Method, PlainRoute>,
}

/// State shared by every connection of one server.
struct Shared {
    routes: HashMap<String, PathRoutes>,
    /// Routes matched by path prefix when no exact path matches; the longest prefix wins.
    prefixes: Vec<(String, PathRoutes)>,
    tokens: TokenStore,
    faults: FaultPlan,
    log: Arc<Mutex<Vec<RecordedRequest>>>,
}

/// Configures a [`MockServer`]. Get one from [`MockServer::builder`].
pub struct MockServerBuilder {
    listen: SocketAddr,
    extra_names: Vec<String>,
    routes: HashMap<String, PathRoutes>,
    prefixes: Vec<(String, PathRoutes)>,
    tokens: TokenStore,
    faults: FaultPlan,
}

impl std::fmt::Debug for MockServerBuilder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MockServerBuilder")
            .field("listen", &self.listen)
            .field("paths", &self.routes.keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

impl MockServerBuilder {
    /// Listening address. Default `127.0.0.1:0` (an ephemeral port).
    pub fn listen(mut self, addr: SocketAddr) -> MockServerBuilder {
        self.listen = addr;
        self
    }

    /// Adds a DNS name the server certificate is valid for, besides `localhost`, the loopback
    /// addresses and the LEGY hosts.
    pub fn hostname(mut self, name: impl Into<String>) -> MockServerBuilder {
        self.extra_names.push(name.into());
        self
    }

    /// The token registry the server will use, so tokens can be issued before start.
    pub fn tokens(&self) -> &TokenStore {
        &self.tokens
    }

    /// The fault plan the server will use, so faults can be armed before start.
    pub fn faults(&self) -> &FaultPlan {
        &self.faults
    }

    /// Registers a plain route for `method` on `path`, replacing an earlier one.
    pub fn route(
        mut self,
        method: Method,
        path: impl Into<String>,
        route: PlainRoute,
    ) -> MockServerBuilder {
        self.routes
            .entry(path.into())
            .or_default()
            .plain
            .insert(method, route);
        self
    }

    /// Registers a plain route for `method` on every path that starts with `prefix` (e.g. OBS
    /// objects under `/r/`), replacing an earlier one for the same prefix and method. An
    /// exact-path route wins over a prefix; among prefixes the longest wins. Fault rules
    /// still match the exact request path.
    pub fn prefix_route(
        mut self,
        method: Method,
        prefix: impl Into<String>,
        route: PlainRoute,
    ) -> MockServerBuilder {
        let prefix = prefix.into();
        let index = match self.prefixes.iter().position(|(p, _)| *p == prefix) {
            Some(index) => index,
            None => {
                self.prefixes.push((prefix, PathRoutes::default()));
                self.prefixes.len() - 1
            }
        };
        self.prefixes[index].1.plain.insert(method, route);
        self
    }

    /// Registers a `GET` handler without header requirements.
    pub fn get<F, Fut>(self, path: impl Into<String>, handler: F) -> MockServerBuilder
    where
        F: Fn(MockRequest) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = MockResponse> + Send + 'static,
    {
        self.route(Method::GET, path, PlainRoute::new(handler))
    }

    /// Registers a `POST` handler without header requirements.
    pub fn post<F, Fut>(self, path: impl Into<String>, handler: F) -> MockServerBuilder
    where
        F: Fn(MockRequest) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = MockResponse> + Send + 'static,
    {
        self.route(Method::POST, path, PlainRoute::new(handler))
    }

    /// Serves a Thrift service on `POST path`, replacing an earlier one.
    pub fn thrift(mut self, path: impl Into<String>, service: ThriftService) -> MockServerBuilder {
        self.routes.entry(path.into()).or_default().thrift = Some(service);
        self
    }

    /// Serves a Thrift service on an MVP endpoint's path, with the endpoint's protocol.
    pub fn endpoint(self, endpoint: Endpoint, service: ThriftService) -> MockServerBuilder {
        self.thrift(endpoint.path(), service.proto(endpoint.proto()))
    }

    /// Generates the test CA, binds the listener and starts serving in a background task.
    pub async fn start(self) -> Result<MockServer, Error> {
        let ca = TestCa::generate()?;
        let config = ca.server_config(&self.extra_names)?;
        let listener = TcpListener::bind(self.listen).await?;
        let addr = listener.local_addr()?;
        let log = Arc::new(Mutex::new(Vec::new()));
        let shared = Arc::new(Shared {
            routes: self.routes,
            prefixes: self.prefixes,
            tokens: self.tokens.clone(),
            faults: self.faults.clone(),
            log: log.clone(),
        });
        let task = tokio::spawn(accept_loop(
            listener,
            TlsAcceptor::from(Arc::new(config)),
            shared,
        ));
        Ok(MockServer {
            addr,
            ca_pem: ca.ca_pem(),
            tokens: self.tokens,
            faults: self.faults,
            log,
            task,
        })
    }
}

/// A running fake LEGY server. Dropping it stops the listener and every open connection.
pub struct MockServer {
    addr: SocketAddr,
    ca_pem: String,
    tokens: TokenStore,
    faults: FaultPlan,
    log: Arc<Mutex<Vec<RecordedRequest>>>,
    task: JoinHandle<()>,
}

impl std::fmt::Debug for MockServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MockServer")
            .field("addr", &self.addr)
            .finish_non_exhaustive()
    }
}

impl Drop for MockServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl MockServer {
    /// A builder listening on `127.0.0.1:0` with no routes.
    pub fn builder() -> MockServerBuilder {
        MockServerBuilder {
            listen: SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
            extra_names: Vec::new(),
            routes: HashMap::new(),
            prefixes: Vec::new(),
            tokens: TokenStore::default(),
            faults: FaultPlan::default(),
        }
    }

    /// The bound address (with the real port when the builder asked for port 0).
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// `https://<ip>:<port>` without a trailing slash; an unspecified listen address is
    /// replaced by the loopback address of its family.
    pub fn base_url(&self) -> String {
        let ip = match self.addr.ip() {
            IpAddr::V4(ip) if ip.is_unspecified() => IpAddr::V4(Ipv4Addr::LOCALHOST),
            IpAddr::V6(ip) if ip.is_unspecified() => IpAddr::V6(Ipv6Addr::LOCALHOST),
            ip => ip,
        };
        format!("https://{}", SocketAddr::new(ip, self.addr.port()))
    }

    /// [`base_url`](Self::base_url) followed by `path`.
    pub fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base_url())
    }

    /// PEM of the test CA that signed the server certificate. Clients trust it in tests,
    /// e.g. `reqwest::ClientBuilder::tls_certs_only([Certificate::from_pem(..)?])`.
    pub fn ca_pem(&self) -> &str {
        &self.ca_pem
    }

    /// The server's token registry.
    pub fn tokens(&self) -> &TokenStore {
        &self.tokens
    }

    /// The server's fault plan.
    pub fn faults(&self) -> &FaultPlan {
        &self.faults
    }

    /// Every request received so far, in arrival order.
    pub fn requests(&self) -> Vec<RecordedRequest> {
        self.log.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

async fn accept_loop(listener: TcpListener, acceptor: TlsAcceptor, shared: Arc<Shared>) {
    // Owning the connection tasks here means aborting this task aborts all of them.
    let mut conns = JoinSet::new();
    loop {
        tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok((tcp, _)) => {
                    conns.spawn(serve_connection(tcp, acceptor.clone(), shared.clone()));
                }
                Err(err) => {
                    tracing::warn!(%err, "accept failed");
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            },
            Some(_) = conns.join_next(), if !conns.is_empty() => {}
        }
    }
}

async fn serve_connection(tcp: TcpStream, acceptor: TlsAcceptor, shared: Arc<Shared>) {
    let Ok(peer) = tcp.peer_addr() else {
        return;
    };
    let tls = match acceptor.accept(tcp).await {
        Ok(tls) => tls,
        Err(err) => {
            tracing::debug!(%err, "TLS handshake failed");
            return;
        }
    };
    let service = service_fn(move |req| {
        let shared = shared.clone();
        async move { Ok::<_, Infallible>(handle(&shared, peer, req).await) }
    });
    if let Err(err) = auto::Builder::new(TokioExecutor::new())
        .serve_connection(TokioIo::new(tls), service)
        .await
    {
        tracing::debug!(%err, "connection ended with an error");
    }
}

/// What the pipeline produced.
enum Reply {
    /// A service response: token rotation and `x-lpv` wrapping apply.
    App(MockResponse),
    /// A service response whose body breaks off: token rotation applies, wrapping does not.
    Broken(Response<Body>),
    /// A gateway page no service produced, sent verbatim.
    Gateway(Response<Body>),
}

async fn handle(shared: &Shared, peer: SocketAddr, req: Request<Incoming>) -> Response<Body> {
    let (parts, incoming) = req.into_parts();
    let wrap = headers::wants_lc(&parts.headers);
    let token = headers::text(&parts.headers, headers::X_LINE_ACCESS).map(str::to_owned);
    let reply = match incoming.collect().await {
        Ok(collected) => {
            let request = MockRequest {
                method: parts.method,
                path: parts.uri.path().to_owned(),
                query: parts.uri.query().map(str::to_owned),
                version: parts.version,
                headers: parts.headers,
                body: collected.to_bytes(),
                tokens: shared.tokens.clone(),
                faults: shared.faults.clone(),
            };
            shared
                .log
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(RecordedRequest {
                    method: request.method.clone(),
                    path: request.path.clone(),
                    version: request.version,
                    headers: request.headers.clone(),
                    body: request.body.clone(),
                    peer,
                });
            tracing::debug!(method = %request.method, path = %request.path, "request");
            dispatch(shared, request).await
        }
        Err(_) => Reply::App(MockResponse::empty(StatusCode::BAD_REQUEST)),
    };
    match reply {
        Reply::App(mut response) => {
            rotate_token(&shared.tokens, token.as_deref(), &mut response.headers);
            finish(response, wrap)
        }
        Reply::Broken(mut response) => {
            rotate_token(&shared.tokens, token.as_deref(), response.headers_mut());
            response
        }
        Reply::Gateway(response) => response,
    }
}

/// Answers a pending [`TokenStore::rotate_on_next_response`] when the request carried a
/// valid token: the token is replaced and the new one goes into `x-line-next-access`.
fn rotate_token(tokens: &TokenStore, token: Option<&str>, headers: &mut hyper::HeaderMap) {
    if let Some(old) = token
        && tokens.state(old) == Some(TokenState::Valid)
        && tokens.take_pending_rotation()
    {
        let new = tokens.rotate(old);
        if let Ok(value) = HeaderValue::from_str(&new) {
            headers.insert(headers::X_LINE_NEXT_ACCESS, value);
        }
    }
}

async fn dispatch(shared: &Shared, request: MockRequest) -> Reply {
    let exact = shared.routes.get(&request.path);
    let Some(routes) = exact.or_else(|| {
        shared
            .prefixes
            .iter()
            .filter(|(prefix, _)| request.path.starts_with(prefix.as_str()))
            .max_by_key(|(prefix, _)| prefix.len())
            .map(|(_, routes)| routes)
    }) else {
        return Reply::App(MockResponse::empty(StatusCode::NOT_FOUND));
    };
    let thrift = match &routes.thrift {
        Some(service) if request.method == Method::POST => Some(service),
        _ => None,
    };
    let plain = routes.plain.get(&request.method);
    if thrift.is_none() && plain.is_none() {
        return Reply::App(MockResponse::empty(StatusCode::METHOD_NOT_ALLOWED));
    }

    let call = match thrift {
        Some(service) => match service.decode(&request.body) {
            Some(call) => Some(call),
            None => return Reply::App(MockResponse::empty(StatusCode::BAD_REQUEST)),
        },
        None => None,
    };

    let matched = shared
        .faults
        .take(&request.path, call.as_ref().map(ThriftCall::method));
    if !matched.delay.is_zero() {
        tokio::time::sleep(matched.delay).await;
    }
    if let Some(fault) = matched.terminal {
        return apply_fault(fault, thrift.zip(call.as_ref()));
    }

    let rules = match (thrift, plain) {
        (Some(service), _) => service.rules(),
        (None, Some(route)) => route.rules,
        (None, None) => unreachable!("checked above"),
    };
    let token = request.access_token().map(str::to_owned);
    if let Some(rejection) = check_headers(&request, rules, token.as_deref(), &shared.tokens) {
        return match (rejection, thrift.zip(call.as_ref())) {
            (Rejection::Expired, Some((service, call))) => {
                Reply::App(service.talk_exception(call, &Fault::must_refresh_token()))
            }
            (rejection, _) => Reply::App(MockResponse::empty(rejection.status())),
        };
    }

    match (thrift, call) {
        (Some(service), Some(call)) => Reply::App(service.call(call, request).await),
        _ => Reply::App(match plain {
            Some(route) => (route.handler)(request).await,
            None => MockResponse::empty(StatusCode::METHOD_NOT_ALLOWED),
        }),
    }
}

/// Why the header checks rejected a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Rejection {
    NoApplication,
    Unauthenticated,
    Expired,
}

impl Rejection {
    fn status(self) -> StatusCode {
        match self {
            Rejection::NoApplication => StatusCode::BAD_REQUEST,
            Rejection::Unauthenticated => StatusCode::FORBIDDEN,
            Rejection::Expired => StatusCode::UNAUTHORIZED,
        }
    }
}

fn check_headers(
    request: &MockRequest,
    rules: HeaderRules,
    token: Option<&str>,
    tokens: &TokenStore,
) -> Option<Rejection> {
    if rules.application
        && request
            .header(headers::X_LINE_APPLICATION)
            .is_none_or(|v| v.trim().is_empty())
    {
        return Some(Rejection::NoApplication);
    }
    if rules.access_token {
        return match token.and_then(|t| tokens.state(t)) {
            None => Some(Rejection::Unauthenticated),
            Some(TokenState::Expired) => Some(Rejection::Expired),
            Some(TokenState::Valid) => None,
        };
    }
    None
}

fn apply_fault(fault: Fault, thrift: Option<(&ThriftService, &ThriftCall)>) -> Reply {
    match fault {
        Fault::Latency(_) => unreachable!("latency is never terminal"),
        Fault::Status(code) => Reply::App(MockResponse::empty(
            StatusCode::from_u16(code).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
        )),
        Fault::Talk(_) => match thrift {
            Some((service, call)) => Reply::App(service.talk_exception(call, &fault)),
            None => Reply::App(MockResponse::empty(StatusCode::INTERNAL_SERVER_ERROR)),
        },
        Fault::ServiceUnavailableHtml => Reply::Gateway(
            Response::builder()
                .status(StatusCode::SERVICE_UNAVAILABLE)
                .header(CONTENT_TYPE, "text/html; charset=utf-8")
                .body(full(Bytes::from_static(
                    SERVICE_UNAVAILABLE_HTML.as_bytes(),
                )))
                .expect("static response parts are valid"),
        ),
        Fault::LegyEmptyNotFound => Reply::Gateway(
            Response::builder()
                .status(StatusCode::NOT_FOUND)
                .header(SERVER, "legy")
                .header(CONTENT_LENGTH, 0)
                .body(full(Bytes::new()))
                .expect("static response parts are valid"),
        ),
        Fault::ResetMidBody => {
            let head =
                futures::stream::iter([Ok(Frame::data(Bytes::from_static(&[0; RESET_SENT])))]);
            // Give the first chunk time to reach the client before the abort.
            let abort = futures::stream::once(async {
                tokio::time::sleep(Duration::from_millis(50)).await;
                Err(io::Error::new(
                    io::ErrorKind::ConnectionReset,
                    "injected reset mid-body",
                ))
            });
            Reply::Broken(
                Response::builder()
                    .status(StatusCode::OK)
                    .header(CONTENT_TYPE, "application/x-thrift")
                    .header(CONTENT_LENGTH, RESET_ANNOUNCED)
                    .body(BodyExt::boxed(StreamBody::new(head.chain(abort))))
                    .expect("static response parts are valid"),
            )
        }
    }
}

fn full(body: Bytes) -> Body {
    Full::new(body).map_err(|never| match never {}).boxed()
}

/// Turns an application response into the HTTP response, moving the status into `x-lc`
/// behind a `200` when the request sent `x-lpv: 1` (docs/src/prepare/line-protocol.md §3.3).
fn finish(response: MockResponse, wrap: bool) -> Response<Body> {
    let MockResponse {
        status,
        mut headers,
        body,
    } = response;
    let status = if wrap {
        headers.insert(headers::X_LC, HeaderValue::from(status.as_u16()));
        StatusCode::OK
    } else {
        status
    };
    let mut out = Response::new(full(body));
    *out.status_mut() = status;
    *out.headers_mut() = headers;
    out
}
