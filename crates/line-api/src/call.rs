//! The RPC call layer the `line-api` implementations run on: one typed request over an
//! [`RpcTransport`], classification of its failure, adoption of `x-line-next-access`, and the
//! single replay after a token refresh.
//!
//! - [`send`]: one request, no token logic. Login, the token refresh itself and anything else
//!   that carries its own `x-line-access` value use it.
//! - [`RpcClient::call`]: a session call. It sends the [`TokenStore`]'s token, adopts a rotated
//!   one, and on [`Retry::RefreshToken`] (119, or HTTP 400/401/403) refreshes through the
//!   [`TokenRefresher`] and replays the request exactly once.
//!
//! Research: docs/src/prepare/line-protocol.md §1.3 (result struct, exception struct by path,
//! 119 refresh-once, 8 logged out) and §3.2 (`x-line-next-access`); docs/src/prepare/line-api.md
//! §3.6 (reactive refresh), §6 (error classes) and §9 item 4 (adopting `x-line-next-access`).
//! Contract: docs/src/architecture/api.md.

use std::any::Any;
use std::fmt;
use std::sync::Arc;

use arc_swap::ArcSwap;
use async_trait::async_trait;
use line_core::Redacted;
use line_protocol::idl::{Method, ServiceException};
use line_protocol::thrift::{self, DecodeError, Reply, Value};
use line_protocol::transport::{RpcRequest, RpcTransport};
use tokio::sync::Mutex;

use crate::error::{ApiError, CallContext, Retry, classify};

/// The outcome of one request sent with [`send`].
#[derive(Debug)]
pub struct Sent<S> {
    /// The method's return value (`()` for `void` methods), or the classified failure.
    pub result: Result<S, ApiError>,
    /// The `x-line-next-access` token of the response, also when the call failed after the
    /// response head arrived. Whoever owns the token stores it.
    pub next_access: Option<Redacted<String>>,
}

/// A request carrying `args` to the method's endpoint, without `x-line-access`.
pub fn request<A: Method>(args: &A) -> RpcRequest {
    RpcRequest::new(A::ENDPOINT, args.encode_call())
}

/// Sends `request` (built with [`request`] for method `A`) once and decodes the reply.
///
/// A failure is classified in `context`: a non-200 status, an undecodable body, or the
/// declared exception of the request's endpoint (`TalkException` on `/S4`,
/// `AccessTokenRefreshException` on the refresh path, …). An empty result struct is the
/// success of a `void` method and [`DecodeError::MissingResult`] for any other. Never retries.
pub async fn send<A, T>(
    transport: &T,
    context: CallContext,
    request: RpcRequest,
) -> Sent<A::Success>
where
    A: Method,
    A::Success: 'static,
    T: RpcTransport,
{
    debug_assert_eq!(
        request.endpoint,
        A::ENDPOINT,
        "request built for another method"
    );
    let mut response = match transport.call(request).await {
        Ok(response) => response,
        Err(error) => {
            return Sent {
                next_access: error.next_access().cloned(),
                result: Err(classify(context, error.into())),
            };
        }
    };
    let next_access = response.next_access.take();
    let result = match response.error_for_status() {
        Ok(body) => decode::<A>(context, &body),
        Err(error) => Err(classify(context, error.into())),
    };
    Sent {
        result,
        next_access,
    }
}

fn decode<A>(context: CallContext, body: &[u8]) -> Result<A::Success, ApiError>
where
    A: Method,
    A::Success: 'static,
{
    match thrift::decode_reply::<A::Success, Value>(A::ENDPOINT.proto(), body) {
        Ok(Reply::Success(success)) => Ok(success),
        Ok(Reply::Void) => void().ok_or(ApiError::Protocol(DecodeError::MissingResult)),
        // The exception struct is the one the endpoint declares (`line-protocol.md` §1.3).
        Ok(Reply::Exception(value)) => {
            match ServiceException::from_value(A::ENDPOINT.exception(), &value) {
                Ok(exception) => Err(classify(context, exception.into())),
                Err(error) => Err(ApiError::Protocol(error)),
            }
        }
        Err(error) => Err(classify(context, error.into())),
    }
}

/// `Some(())` when `S` is `()`, the success type of `void` methods; `None` otherwise.
fn void<S: 'static>() -> Option<S> {
    let unit: Box<dyn Any> = Box::new(());
    unit.downcast::<S>().ok().map(|unit| *unit)
}

/// Stores the session's access token durably (the engine: the keyring).
#[async_trait]
pub trait TokenSink: Send + Sync {
    /// Persists `access_token`. [`TokenStore`] calls it before any request carries the token.
    /// Failures are the sink's to report: the server may already have revoked the old token,
    /// so the session uses the new one either way.
    async fn persist(&self, access_token: &Redacted<String>);
}

#[async_trait]
impl<S: TokenSink + ?Sized> TokenSink for Arc<S> {
    async fn persist(&self, access_token: &Redacted<String>) {
        (**self).persist(access_token).await;
    }
}

/// Gets a new access token when the current one is refused (`line-api.md` §3.6).
#[async_trait]
pub trait TokenRefresher: Send + Sync {
    /// Exchanges the stored refresh token for a new access token and stores a rotated refresh
    /// token itself. Returns the new access token; the [`TokenStore`] persists and installs it.
    ///
    /// Runs while the token store is locked, so it must issue its RPC with [`send`], never
    /// through [`RpcClient::call`]. Its error is what the refused call returns: a rejected
    /// refresh (classified in [`CallContext::TokenRefresh`]) is [`ApiError::LoggedOut`].
    async fn refresh(&self) -> Result<Redacted<String>, ApiError>;
}

/// The session's current access token.
///
/// Reads are lock-free. Every change (a rotated `x-line-next-access` token, a refreshed token)
/// is persisted through the [`TokenSink`] first and installed after, one change at a time, so
/// no request carries a token before it is stored.
pub struct TokenStore {
    current: ArcSwap<Redacted<String>>,
    sink: Box<dyn TokenSink>,
    /// Serialises changes: persisting and installing happen in one order, and concurrent
    /// refusals of one token refresh it once.
    update: Mutex<()>,
}

impl fmt::Debug for TokenStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TokenStore")
            .field("current", &self.current.load())
            .finish_non_exhaustive()
    }
}

impl TokenStore {
    /// A store holding `access_token`, which is already persisted.
    pub fn new(access_token: Redacted<String>, sink: impl TokenSink + 'static) -> Self {
        TokenStore {
            current: ArcSwap::from_pointee(access_token),
            sink: Box::new(sink),
            update: Mutex::new(()),
        }
    }

    /// The token the next request carries.
    pub fn current(&self) -> Arc<Redacted<String>> {
        self.current.load_full()
    }

    /// Persists `access_token`, then makes it current. A token equal to the current one is
    /// ignored.
    pub async fn replace(&self, access_token: Redacted<String>) {
        let _update = self.update.lock().await;
        self.install(access_token).await;
    }

    async fn install(&self, access_token: Redacted<String>) {
        if **self.current.load() == access_token {
            return;
        }
        self.sink.persist(&access_token).await;
        self.current.store(Arc::new(access_token));
    }

    /// Refreshes after the server refused `refused`, unless the token changed since that
    /// request was sent (another call refreshed it, or a response rotated it).
    async fn refresh<R: TokenRefresher>(
        &self,
        refused: &Arc<Redacted<String>>,
        refresher: &R,
    ) -> Result<(), ApiError> {
        let _update = self.update.lock().await;
        if !Arc::ptr_eq(&self.current.load(), refused) {
            return Ok(());
        }
        let access_token = refresher.refresh().await?;
        self.install(access_token).await;
        Ok(())
    }
}

/// Session calls over a transport: the token comes from the [`TokenStore`], rotated tokens
/// are adopted, and a refused token is refreshed once.
#[derive(Debug)]
pub struct RpcClient<T, R> {
    transport: T,
    tokens: Arc<TokenStore>,
    refresher: R,
}

impl<T: RpcTransport, R: TokenRefresher> RpcClient<T, R> {
    /// A client sending through `transport` with the token in `tokens`.
    pub fn new(transport: T, tokens: Arc<TokenStore>, refresher: R) -> Self {
        RpcClient {
            transport,
            tokens,
            refresher,
        }
    }

    /// The session's token store.
    pub fn tokens(&self) -> &Arc<TokenStore> {
        &self.tokens
    }

    /// Refreshes the current access token now (the proactive refresh), under the store's lock:
    /// when the token changed while waiting for the lock, the refresh is skipped. The new token
    /// is persisted and installed like a reactive refresh.
    pub async fn refresh_now(&self) -> Result<(), ApiError> {
        self.tokens
            .refresh(&self.tokens.current(), &self.refresher)
            .await
    }

    /// Calls method `A` with the current access token. `context` is
    /// [`CallContext::Session`] for `getProfile` and logout, [`CallContext::Talk`] otherwise.
    ///
    /// - A response's `x-line-next-access` token is persisted and installed before this
    ///   returns, whatever the outcome of the call.
    /// - On [`Retry::RefreshToken`] the token is refreshed (once for concurrent refusals of the
    ///   same token) and the request is replayed exactly once with the new token; the replay's
    ///   result is returned as it is. A failed refresh is returned instead and nothing is
    ///   replayed.
    /// - Every other failure is returned without a retry.
    pub async fn call<A>(&self, context: CallContext, args: &A) -> Result<A::Success, ApiError>
    where
        A: Method + Sync,
        A::Success: Send + 'static,
    {
        let request = request(args);
        let token = self.tokens.current();
        let result = self.send_with::<A>(context, request.clone(), &token).await;
        if !matches!(result, Err(ApiError::Retryable(Retry::RefreshToken))) {
            return result;
        }
        self.tokens.refresh(&token, &self.refresher).await?;
        let token = self.tokens.current();
        self.send_with::<A>(context, request, &token).await
    }

    async fn send_with<A>(
        &self,
        context: CallContext,
        request: RpcRequest,
        token: &Redacted<String>,
    ) -> Result<A::Success, ApiError>
    where
        A: Method,
        A::Success: Send + 'static,
    {
        let request = request.with_access(token.clone());
        let sent = send::<A, T>(&self.transport, context, request).await;
        if let Some(next_access) = sent.next_access {
            // Rare enough to log; when LINE rotates tokens is still open (line-api.md §9).
            tracing::debug!(method = A::NAME, "adopting a rotated access token");
            self.tokens.replace(next_access).await;
        }
        sent.result
    }
}

#[cfg(test)]
mod tests {
    use line_protocol::endpoint::Endpoint;
    use line_protocol::idl::talk_service::{GetProfileArgs, NoopArgs};
    use line_protocol::transport::{FakeTransport, RpcResponse};

    use super::*;

    fn void_reply<A: Method>() -> RpcResponse {
        RpcResponse::ok(A::encode_reply(0, &Reply::Void))
    }

    #[tokio::test]
    async fn an_empty_result_is_void_only_for_void_methods() {
        let fake = FakeTransport::new();
        fake.script(Endpoint::Talk, Ok(void_reply::<NoopArgs>()));
        fake.script(Endpoint::Talk, Ok(void_reply::<GetProfileArgs>()));

        let noop =
            send::<NoopArgs, _>(&fake, CallContext::Talk, request(&NoopArgs::default())).await;
        assert_eq!(noop.result, Ok(()));
        let profile = send::<GetProfileArgs, _>(
            &fake,
            CallContext::Session,
            request(&GetProfileArgs::default()),
        )
        .await;
        assert_eq!(
            profile.result,
            Err(ApiError::Protocol(DecodeError::MissingResult))
        );
    }
}
