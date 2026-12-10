//! Thrift endpoints: decode the `CALL`, dispatch on the method name, answer a `REPLY` with
//! success or the declared exception, or an `EXCEPTION` message carrying a
//! `TApplicationException` for unknown methods and undecodable arguments
//! (docs/src/prepare/line-protocol.md §1.3, §10.3 "Thrift RPC"). Encoding and decoding go
//! through the server-side helpers of [`line_protocol::thrift`].

use std::collections::HashMap;
use std::sync::Arc;

use hyper::StatusCode;
use line_protocol::idl::{self, TalkException};
use line_protocol::thrift::{
    self, ApplicationException, ApplicationExceptionType, Call, DecodeError, Proto, Reply,
    ThriftRead, ThriftWrite,
};

use crate::fault::{Fault, TalkError};
use crate::headers::HeaderRules;
use crate::route::{HandlerFuture, MockRequest, MockResponse};

/// A decoded Thrift `CALL` (or `ONEWAY`).
#[derive(Debug, Clone)]
pub struct ThriftCall {
    call: Call,
}

impl ThriftCall {
    /// Method name.
    pub fn method(&self) -> &str {
        &self.call.name
    }

    /// Sequence id the reply echoes.
    pub fn seq_id(&self) -> i32 {
        self.call.seq_id
    }

    /// Decodes the arguments struct.
    pub fn args<A: ThriftRead>(&self) -> Result<A, DecodeError> {
        self.call.decode_args()
    }

    /// The decoded message (arguments as a dynamic `Value`).
    pub fn raw(&self) -> &Call {
        &self.call
    }
}

type MethodHandler =
    Arc<dyn Fn(Proto, ThriftCall, MockRequest) -> HandlerFuture<MockResponse> + Send + Sync>;

/// The Thrift methods served on one path. The protocol defaults to compact (every MVP
/// endpoint, docs/src/prepare/line-protocol.md §0.1) and the header rules to
/// [`HeaderRules::APPLICATION`]; [`MockServerBuilder::endpoint`](crate::MockServerBuilder::endpoint)
/// sets the endpoint's protocol.
#[derive(Clone)]
pub struct ThriftService {
    proto: Proto,
    rules: HeaderRules,
    methods: HashMap<String, MethodHandler>,
}

impl std::fmt::Debug for ThriftService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ThriftService")
            .field("proto", &self.proto)
            .field("rules", &self.rules)
            .field("methods", &self.methods.keys().collect::<Vec<_>>())
            .finish()
    }
}

impl Default for ThriftService {
    fn default() -> Self {
        ThriftService::new()
    }
}

impl ThriftService {
    /// A compact-protocol service without methods.
    pub fn new() -> ThriftService {
        ThriftService {
            proto: Proto::Compact,
            rules: HeaderRules::APPLICATION,
            methods: HashMap::new(),
        }
    }

    /// Sets the protocol of request and response bodies.
    pub fn proto(mut self, proto: Proto) -> ThriftService {
        self.proto = proto;
        self
    }

    /// Sets the header requirements.
    pub fn headers(mut self, rules: HeaderRules) -> ThriftService {
        self.rules = rules;
        self
    }

    /// Serves a generated method: `A` is its `*Args` struct, and the handler answers with the
    /// method's success value or declared exception. Undecodable arguments get a
    /// `TApplicationException` (`PROTOCOL_ERROR`).
    pub fn method<A, F, Fut>(self, handler: F) -> ThriftService
    where
        A: idl::Method + ThriftRead + Send + 'static,
        A::Success: ThriftWrite + Send + 'static,
        A::Exception: ThriftWrite + Send + 'static,
        F: Fn(A, MockRequest) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Reply<A::Success, A::Exception>> + Send + 'static,
    {
        let handler = Arc::new(handler);
        self.handler(A::NAME, move |call: ThriftCall, req| {
            let handler = handler.clone();
            async move {
                match call.args::<A>() {
                    Ok(args) => Ok(handler(args, req).await),
                    Err(err) => Err(ApplicationException {
                        message: Some(err.to_string()),
                        kind: ApplicationExceptionType::PROTOCOL_ERROR,
                    }),
                }
            }
        })
    }

    /// Like [`ThriftService::method`], but the handler may answer a bare HTTP status with an
    /// empty body (`Err(status)`), as a long-poll window ends with `410`.
    pub fn method_or_status<A, F, Fut>(mut self, handler: F) -> ThriftService
    where
        A: idl::Method + ThriftRead + Send + 'static,
        A::Success: ThriftWrite + Send + 'static,
        A::Exception: ThriftWrite + Send + 'static,
        F: Fn(A, MockRequest) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Reply<A::Success, A::Exception>, StatusCode>> + Send + 'static,
    {
        let handler = Arc::new(handler);
        let dispatch: MethodHandler = Arc::new(move |proto, call: ThriftCall, req| {
            let handler = handler.clone();
            Box::pin(async move {
                let method = call.method().to_owned();
                let seq_id = call.seq_id();
                match call.args::<A>() {
                    Ok(args) => match handler(args, req).await {
                        Ok(reply) => MockResponse::thrift(thrift::encode_reply(
                            proto, &method, seq_id, &reply,
                        )),
                        Err(status) => MockResponse::empty(status),
                    },
                    Err(err) => MockResponse::thrift(thrift::encode_application_exception(
                        proto,
                        &method,
                        seq_id,
                        &ApplicationException {
                            message: Some(err.to_string()),
                            kind: ApplicationExceptionType::PROTOCOL_ERROR,
                        },
                    )),
                }
            })
        });
        self.methods.insert(A::NAME.to_owned(), dispatch);
        self
    }

    /// Serves method `name` with a handler that reads the call itself (for methods without
    /// generated types, or to inspect the dynamic arguments). Returning `Err` answers with a
    /// `TApplicationException` message instead of a `REPLY`.
    pub fn handler<R, E, F, Fut>(mut self, name: &str, handler: F) -> ThriftService
    where
        R: ThriftWrite + Send + 'static,
        E: ThriftWrite + Send + 'static,
        F: Fn(ThriftCall, MockRequest) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Reply<R, E>, ApplicationException>> + Send + 'static,
    {
        let handler = Arc::new(handler);
        let dispatch: MethodHandler = Arc::new(move |proto, call, req| {
            let handler = handler.clone();
            Box::pin(async move {
                let method = call.method().to_owned();
                let seq_id = call.seq_id();
                MockResponse::thrift(match handler(call, req).await {
                    Ok(reply) => thrift::encode_reply(proto, &method, seq_id, &reply),
                    Err(exc) => thrift::encode_application_exception(proto, &method, seq_id, &exc),
                })
            })
        });
        self.methods.insert(name.to_owned(), dispatch);
        self
    }

    /// Serves `name` as a `void` method that always succeeds (e.g. `noop`).
    pub fn void_method(self, name: &str) -> ThriftService {
        self.handler(name, |_, _| async { Ok(Reply::<(), TalkException>::Void) })
    }

    pub(crate) fn rules(&self) -> HeaderRules {
        self.rules
    }

    /// Decodes the body as a `CALL`; `None` when it is not one.
    pub(crate) fn decode(&self, body: &[u8]) -> Option<ThriftCall> {
        thrift::decode_call(self.proto, body)
            .ok()
            .map(|call| ThriftCall { call })
    }

    /// A `REPLY` carrying the `TalkException` of a [`Fault::Talk`] (other faults never reach
    /// here). Talk faults always use `TalkException`, whatever the service declares.
    pub(crate) fn talk_exception(&self, call: &ThriftCall, fault: &Fault) -> MockResponse {
        let Fault::Talk(TalkError { code, reason }) = fault else {
            return MockResponse::empty(hyper::StatusCode::INTERNAL_SERVER_ERROR);
        };
        let exception = TalkException {
            code: Some(*code),
            reason: Some(reason.clone()),
            parameter_map: Some(Default::default()),
        };
        MockResponse::thrift(thrift::encode_reply(
            self.proto,
            call.method(),
            call.seq_id(),
            &Reply::<(), TalkException>::Exception(exception),
        ))
    }

    /// Runs the handler of `call`, or answers `TApplicationException` (`UNKNOWN_METHOD`).
    pub(crate) async fn call(&self, call: ThriftCall, req: MockRequest) -> MockResponse {
        match self.methods.get(call.method()) {
            Some(handler) => handler(self.proto, call, req).await,
            None => MockResponse::thrift(thrift::encode_application_exception(
                self.proto,
                call.method(),
                call.seq_id(),
                &ApplicationException::unknown_method(call.method()),
            )),
        }
    }
}
