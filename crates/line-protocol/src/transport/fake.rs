//! In-process [`RpcTransport`] for tests and the demo daemon: requests go to handlers
//! registered per [`Endpoint`], and scripted outcomes can be queued in front of them.

use std::collections::{HashMap, VecDeque};
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};

use crate::endpoint::Endpoint;

use super::{MAX_RESPONSE_BODY, RpcRequest, RpcResponse, RpcTransport, TransportError};

type Outcome = Result<RpcResponse, TransportError>;
type BoxedOutcome = Pin<Box<dyn Future<Output = Outcome> + Send>>;
type Handler = Arc<dyn Fn(RpcRequest) -> BoxedOutcome + Send + Sync>;

/// Routes each call to an in-process handler.
///
/// For every call, in order:
/// 1. the request is recorded ([`Self::take_calls`]);
/// 2. the oldest outcome scripted for its endpoint ([`Self::script`]) is returned, if any;
/// 3. otherwise the endpoint's handler ([`Self::route`]) answers;
/// 4. otherwise the call gets an empty-body `404`, as for a path LEGY does not serve.
///
/// A response body longer than [`MAX_RESPONSE_BODY`], scripted or from a handler, becomes
/// [`TransportError::ResponseTooLarge`], as with the real transport.
///
/// Handlers are async, so a long-poll handler can wait for a test to publish an event;
/// dropping the call future drops the handler future.
#[derive(Default)]
pub struct FakeTransport {
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    handlers: HashMap<Endpoint, Handler>,
    scripted: HashMap<Endpoint, VecDeque<Outcome>>,
    calls: Vec<RpcRequest>,
}

enum Dispatch {
    Ready(Outcome),
    Handler(Handler),
}

impl FakeTransport {
    /// A transport with no routes.
    pub fn new() -> Self {
        FakeTransport::default()
    }

    /// Answers calls to `endpoint` with `handler`, replacing any earlier handler.
    pub fn route<F, Fut>(&self, endpoint: Endpoint, handler: F)
    where
        F: Fn(RpcRequest) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Outcome> + Send + 'static,
    {
        let handler: Handler =
            Arc::new(move |request| -> BoxedOutcome { Box::pin(handler(request)) });
        self.lock().handlers.insert(endpoint, handler);
    }

    /// Queues `outcome` for the next call to `endpoint` that finds no earlier scripted
    /// outcome. Use it for statuses (`410`, `403`), rotated tokens and transport errors.
    pub fn script(&self, endpoint: Endpoint, outcome: Outcome) {
        self.lock()
            .scripted
            .entry(endpoint)
            .or_default()
            .push_back(outcome);
    }

    /// Every request received since the last call, oldest first.
    pub fn take_calls(&self) -> Vec<RpcRequest> {
        std::mem::take(&mut self.lock().calls)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        // A test that panicked inside a handler must not hide its own failure behind
        // poisoning; the state stays consistent because every update is a single step.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl RpcTransport for FakeTransport {
    async fn call(&self, request: RpcRequest) -> Outcome {
        let dispatch = {
            let mut state = self.lock();
            state.calls.push(request.clone());
            let endpoint = request.endpoint;
            match state
                .scripted
                .get_mut(&endpoint)
                .and_then(VecDeque::pop_front)
            {
                Some(outcome) => Dispatch::Ready(outcome),
                None => match state.handlers.get(&endpoint) {
                    Some(handler) => Dispatch::Handler(Arc::clone(handler)),
                    None => Dispatch::Ready(Ok(RpcResponse::with_status(404))),
                },
            }
        };
        let outcome = match dispatch {
            Dispatch::Ready(outcome) => outcome,
            Dispatch::Handler(handler) => handler(request).await,
        };
        match outcome {
            Ok(response) if response.body.len() > MAX_RESPONSE_BODY => {
                Err(TransportError::ResponseTooLarge {
                    limit: MAX_RESPONSE_BODY,
                })
            }
            outcome => outcome,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use bytes::Bytes;
    use line_core::Redacted;

    use super::*;

    fn token(value: &str) -> Redacted<String> {
        Redacted::new(value.to_owned())
    }

    #[tokio::test]
    async fn oversized_bodies_are_rejected() {
        let fake = FakeTransport::new();
        fake.script(
            Endpoint::Talk,
            Ok(RpcResponse::ok(vec![0_u8; MAX_RESPONSE_BODY + 1])),
        );
        fake.script(
            Endpoint::Talk,
            Ok(RpcResponse::ok(vec![0_u8; MAX_RESPONSE_BODY])),
        );
        let call = || fake.call(RpcRequest::new(Endpoint::Talk, Bytes::new()));
        assert_eq!(
            call().await,
            Err(TransportError::ResponseTooLarge {
                limit: MAX_RESPONSE_BODY
            })
        );
        assert_eq!(call().await.unwrap().body.len(), MAX_RESPONSE_BODY);
    }

    /// Acceptance (issue #11): `noop` goes through the fake with the real codec and the
    /// generated types, on both sides of the wire.
    #[tokio::test]
    async fn noop_through_the_fake_transport() {
        use crate::idl::talk_service::NoopArgs;
        use crate::idl::{ErrorCode, Method, TalkException};
        use crate::thrift::{Reply, decode_call};

        let fake = FakeTransport::new();
        fake.route(NoopArgs::ENDPOINT, |request: RpcRequest| async move {
            let call = decode_call(request.proto(), &request.body)
                .map_err(|_| TransportError::Unparsable { status: 200 })?;
            assert_eq!(call.name, NoopArgs::NAME);
            assert_eq!(call.decode_args::<NoopArgs>().unwrap(), NoopArgs::default());
            let authorized = request
                .access
                .as_ref()
                .is_some_and(|access| access.expose() == "synthetic-access");
            let response = if authorized {
                RpcResponse::ok(NoopArgs::encode_reply(call.seq_id, &Reply::Void))
                    .with_next_access(token("synthetic-next"))
            } else {
                let exception = TalkException {
                    code: Some(ErrorCode::MUST_REFRESH_V3_TOKEN),
                    ..TalkException::default()
                };
                RpcResponse::ok(NoopArgs::encode_reply(
                    call.seq_id,
                    &Reply::Exception(exception),
                ))
            };
            Ok(response)
        });

        let request = RpcRequest::new(NoopArgs::ENDPOINT, NoopArgs::default().encode_call())
            .with_access(token("synthetic-access"));
        let mut response = fake.call(request).await.unwrap();
        let rotated = response.next_access.take().unwrap();
        assert_eq!(rotated.expose(), "synthetic-next");
        let body = response.error_for_status().unwrap();
        assert_eq!(NoopArgs::decode_reply(&body).unwrap(), Reply::Void);

        let stale = RpcRequest::new(NoopArgs::ENDPOINT, NoopArgs::default().encode_call())
            .with_access(token("synthetic-stale"));
        let body = fake.call(stale).await.unwrap().error_for_status().unwrap();
        match NoopArgs::decode_reply(&body).unwrap() {
            Reply::Exception(exception) => {
                assert_eq!(exception.code, Some(ErrorCode::MUST_REFRESH_V3_TOKEN));
            }
            other => panic!("expected TalkException, got {other:?}"),
        }
        assert_eq!(fake.take_calls().len(), 2);
    }

    #[tokio::test]
    async fn routes_by_endpoint_and_records_calls() {
        let fake = FakeTransport::new();
        fake.route(Endpoint::Talk, |request: RpcRequest| async move {
            Ok(RpcResponse::ok(request.body))
        });

        let request = RpcRequest::new(Endpoint::Talk, Bytes::from_static(b"echo"))
            .with_access(token("synthetic-access"));
        let response = fake.call(request.clone()).await.unwrap();
        assert_eq!(response, RpcResponse::ok(Bytes::from_static(b"echo")));

        let unrouted = fake
            .call(RpcRequest::new(Endpoint::Auth, Bytes::new()))
            .await
            .unwrap();
        assert_eq!(unrouted.status, 404);

        let calls = fake.take_calls();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0], request);
        assert_eq!(calls[1].endpoint, Endpoint::Auth);
        assert!(fake.take_calls().is_empty());
    }

    #[tokio::test]
    async fn scripted_outcomes_come_first_in_order() {
        let fake = FakeTransport::new();
        fake.route(Endpoint::Sync, |_| async {
            Ok(RpcResponse::ok(Bytes::from_static(b"ops")))
        });
        fake.script(Endpoint::Sync, Ok(RpcResponse::with_status(410)));
        fake.script(
            Endpoint::Sync,
            Err(TransportError::Timeout {
                after: Duration::from_secs(180),
            }),
        );
        fake.script(
            Endpoint::Sync,
            Ok(RpcResponse::ok(Bytes::new()).with_next_access(token("synthetic-next"))),
        );

        let sync = || fake.call(RpcRequest::new(Endpoint::Sync, Bytes::new()));
        let idle = sync().await.unwrap().error_for_status().unwrap_err();
        assert!(idle.is_idle_long_poll());
        assert_eq!(
            sync().await,
            Err(TransportError::Timeout {
                after: Duration::from_secs(180)
            })
        );
        let rotated = sync().await.unwrap();
        assert_eq!(
            rotated.next_access.as_ref().map(|t| t.expose().as_str()),
            Some("synthetic-next")
        );
        assert_eq!(sync().await.unwrap().body, Bytes::from_static(b"ops"));
    }

    #[tokio::test]
    async fn a_long_poll_handler_waits_for_the_test() {
        let fake = FakeTransport::new();
        let gate = Arc::new(tokio::sync::Notify::new());
        let released = Arc::clone(&gate);
        fake.route(Endpoint::Sync, move |_| {
            let released = Arc::clone(&released);
            async move {
                released.notified().await;
                Ok(RpcResponse::ok(Bytes::from_static(b"event")))
            }
        });

        let poll = fake.call(RpcRequest::new(Endpoint::Sync, Bytes::new()));
        let (response, ()) = tokio::join!(poll, async { gate.notify_one() });
        assert_eq!(response.unwrap().body, Bytes::from_static(b"event"));
    }
}
