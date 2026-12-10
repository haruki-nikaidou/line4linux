//! Requests, responses and plain (JSON / GET) routes.

use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;

use bytes::Bytes;
use hyper::header::{CONTENT_TYPE, HeaderName, HeaderValue};
use hyper::{HeaderMap, Method, StatusCode, Version};
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::fault::FaultPlan;
use crate::headers::{self, HeaderRules};
use crate::tokens::TokenStore;

/// A fully read request, as handlers see it.
#[derive(Debug, Clone)]
pub struct MockRequest {
    /// HTTP method.
    pub method: Method,
    /// Path without the query.
    pub path: String,
    /// Raw query string, if any.
    pub query: Option<String>,
    /// HTTP version the client used (negotiated by ALPN).
    pub version: Version,
    /// Request headers.
    pub headers: HeaderMap,
    /// Request body.
    pub body: Bytes,
    pub(crate) tokens: TokenStore,
    pub(crate) faults: FaultPlan,
}

impl MockRequest {
    /// Value of header `name` as text.
    pub fn header(&self, name: &str) -> Option<&str> {
        headers::text(&self.headers, name)
    }

    /// The `x-line-access` value.
    pub fn access_token(&self) -> Option<&str> {
        self.header(headers::X_LINE_ACCESS)
    }

    /// Parses the body as JSON.
    pub fn json<T: DeserializeOwned>(&self) -> Result<T, serde_json::Error> {
        serde_json::from_slice(&self.body)
    }

    /// The server's token registry, so scenario handlers can issue, expire or rotate tokens.
    pub fn tokens(&self) -> &TokenStore {
        &self.tokens
    }

    /// The server's fault plan, so a handler can arm faults for later requests.
    pub fn faults(&self) -> &FaultPlan {
        &self.faults
    }
}

/// A response a handler returns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MockResponse {
    /// Status (moved into `x-lc` when the request sent `x-lpv: 1`).
    pub status: StatusCode,
    /// Response headers.
    pub headers: HeaderMap,
    /// Response body.
    pub body: Bytes,
}

impl MockResponse {
    /// `status` with an empty body.
    pub fn empty(status: StatusCode) -> MockResponse {
        MockResponse {
            status,
            headers: HeaderMap::new(),
            body: Bytes::new(),
        }
    }

    /// `200` with `body` and `content-type`.
    pub fn bytes(content_type: &'static str, body: impl Into<Bytes>) -> MockResponse {
        MockResponse::empty(StatusCode::OK)
            .header(CONTENT_TYPE, HeaderValue::from_static(content_type))
            .with_body(body)
    }

    /// `200` with a Thrift body (`application/x-thrift`).
    pub fn thrift(body: impl Into<Bytes>) -> MockResponse {
        MockResponse::bytes("application/x-thrift", body)
    }

    /// `200` with `value` as JSON, or `500` when `value` cannot be serialised.
    pub fn json<T: Serialize + ?Sized>(value: &T) -> MockResponse {
        match serde_json::to_vec(value) {
            Ok(body) => MockResponse::bytes("application/json", body),
            Err(_) => MockResponse::empty(StatusCode::INTERNAL_SERVER_ERROR),
        }
    }

    /// Sets the status.
    pub fn with_status(mut self, status: StatusCode) -> MockResponse {
        self.status = status;
        self
    }

    /// Replaces the body.
    pub fn with_body(mut self, body: impl Into<Bytes>) -> MockResponse {
        self.body = body.into();
        self
    }

    /// Sets header `name`.
    pub fn header(mut self, name: HeaderName, value: HeaderValue) -> MockResponse {
        self.headers.insert(name, value);
        self
    }
}

/// Boxed future a handler returns.
pub type HandlerFuture<T> = Pin<Box<dyn Future<Output = T> + Send + 'static>>;

pub(crate) type PlainHandler =
    Arc<dyn Fn(MockRequest) -> HandlerFuture<MockResponse> + Send + Sync>;

/// A plain (non-Thrift) route: an async handler plus its header requirements.
#[derive(Clone)]
pub struct PlainRoute {
    pub(crate) handler: PlainHandler,
    pub(crate) rules: HeaderRules,
}

impl std::fmt::Debug for PlainRoute {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PlainRoute")
            .field("rules", &self.rules)
            .finish_non_exhaustive()
    }
}

impl PlainRoute {
    /// A route answered by `handler`, with no header requirements.
    pub fn new<F, Fut>(handler: F) -> PlainRoute
    where
        F: Fn(MockRequest) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = MockResponse> + Send + 'static,
    {
        PlainRoute {
            handler: Arc::new(move |req| Box::pin(handler(req))),
            rules: HeaderRules::NONE,
        }
    }

    /// Sets the header requirements.
    pub fn headers(mut self, rules: HeaderRules) -> PlainRoute {
        self.rules = rules;
        self
    }
}

/// One request as the server received it, for assertions in tests.
#[derive(Debug, Clone)]
pub struct RecordedRequest {
    /// HTTP method.
    pub method: Method,
    /// Path without the query.
    pub path: String,
    /// HTTP version.
    pub version: Version,
    /// Request headers.
    pub headers: HeaderMap,
    /// Request body.
    pub body: Bytes,
    /// Client address of the connection the request came on: requests with the same `peer`
    /// shared one connection (HTTP/1.1 keep-alive or one h2 connection).
    pub peer: SocketAddr,
}
