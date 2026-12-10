//! The call layer (issue #34) over `LegyTransport` against `mocked-server`: 119 → refresh →
//! one replay, a refused refresh logging out, a rotated token persisted before the next
//! request, `NOT_AUTHORIZED_DEVICE`, every rate-limit signal, and must-upgrade by context.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use line_api::call::{self, RpcClient, TokenRefresher, TokenSink, TokenStore};
use line_api::{ApiError, CallContext, LogoutReason, RateLimit, Retry};
use line_core::Redacted;
use line_protocol::endpoint::Endpoint;
use line_protocol::identity::{DeviceNames, IdentityProfile};
use line_protocol::idl::access_token_refresh_service::RefreshArgs;
use line_protocol::idl::talk_service::{GetProfileArgs, NoopArgs};
use line_protocol::idl::{ErrorCode, RefreshAccessTokenRequest};
use line_protocol::thrift::{DecodeError, Reply};
use line_protocol::transport::LegyTransport;
use mocked_server::{
    Fault, FaultRule, HeaderRules, MockServer, ThriftService, TokenPair, fixtures, services,
};

/// Records every persisted token.
#[derive(Clone, Default)]
struct Persisted(Arc<Mutex<Vec<String>>>);

impl Persisted {
    fn tokens(&self) -> Vec<String> {
        self.0.lock().unwrap().clone()
    }
}

#[async_trait]
impl TokenSink for Persisted {
    async fn persist(&self, access_token: &Redacted<String>) {
        self.0.lock().unwrap().push(access_token.expose().clone());
    }
}

/// `refresh` on the refresh endpoint with a fixed refresh token, counting its calls.
struct Refresher {
    transport: Arc<LegyTransport>,
    refresh_token: String,
    calls: Arc<AtomicUsize>,
}

#[async_trait]
impl TokenRefresher for Refresher {
    async fn refresh(&self) -> Result<Redacted<String>, ApiError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let args = RefreshArgs {
            request: Some(RefreshAccessTokenRequest {
                refresh_token: Some(self.refresh_token.clone()),
            }),
        };
        let response = call::send::<RefreshArgs, _>(
            &self.transport,
            CallContext::TokenRefresh,
            call::request(&args),
        )
        .await
        .result?;
        response
            .access_token
            .map(Redacted::new)
            .ok_or(ApiError::Protocol(DecodeError::MissingResult))
    }
}

struct Harness {
    server: MockServer,
    issued: TokenPair,
    client: RpcClient<Arc<LegyTransport>, Refresher>,
    persisted: Persisted,
    refreshes: Arc<AtomicUsize>,
}

impl Harness {
    async fn start() -> Harness {
        let server = MockServer::builder()
            .endpoint(
                Endpoint::Talk,
                ThriftService::new()
                    .headers(HeaderRules::AUTHENTICATED)
                    .void_method("noop")
                    .method::<GetProfileArgs, _, _>(|_, _| async {
                        Reply::Success(fixtures::profile(1))
                    }),
            )
            .endpoint(Endpoint::TokenRefresh, services::token_refresh())
            .start()
            .await
            .expect("server starts");
        let issued = server.tokens().issue();
        let transport = Arc::new(
            LegyTransport::builder(IdentityProfile::desktop_win(DeviceNames::from_raw(
                Some("synthetic-host"),
                None,
            )))
            .hosts([format!("127.0.0.1:{}", server.addr().port())])
            .trust_only(server.ca_pem())
            .build()
            .expect("transport builds"),
        );
        let persisted = Persisted::default();
        let refreshes = Arc::new(AtomicUsize::new(0));
        let refresher = Refresher {
            transport: transport.clone(),
            refresh_token: issued.refresh.clone(),
            calls: refreshes.clone(),
        };
        let tokens = TokenStore::new(Redacted::new(issued.access.clone()), persisted.clone());
        let client = RpcClient::new(transport, Arc::new(tokens), refresher);
        Harness {
            server,
            issued,
            client,
            persisted,
            refreshes,
        }
    }

    async fn noop(&self) -> Result<(), ApiError> {
        self.client
            .call(CallContext::Talk, &NoopArgs::default())
            .await
    }

    async fn get_profile(&self) -> Result<line_protocol::idl::Profile, ApiError> {
        self.client
            .call(CallContext::Session, &GetProfileArgs::default())
            .await
    }

    fn current(&self) -> String {
        self.client.tokens().current().expose().clone()
    }

    /// `(path, x-line-access)` of every request the server received.
    fn requests(&self) -> Vec<(String, Option<String>)> {
        self.server
            .requests()
            .into_iter()
            .map(|request| {
                let access = request
                    .headers
                    .get("x-line-access")
                    .map(|value| value.to_str().unwrap().to_owned());
                (request.path, access)
            })
            .collect()
    }

    fn refreshes(&self) -> usize {
        self.refreshes.load(Ordering::SeqCst)
    }
}

const TALK: &str = "/S4";
const REFRESH: &str = "/EXT/auth/tokenrefresh/v1";

#[tokio::test]
async fn must_refresh_token_refreshes_and_replays_once() {
    let h = Harness::start().await;
    assert!(h.server.tokens().expire(&h.issued.access));

    let profile = h.get_profile().await.expect("the replay succeeds");

    assert_eq!(profile, fixtures::profile(1));
    assert_eq!(h.refreshes(), 1);
    let fresh = h.current();
    assert_ne!(fresh, h.issued.access);
    assert_eq!(h.persisted.tokens(), std::slice::from_ref(&fresh));
    assert_eq!(
        h.requests(),
        [
            (TALK.to_owned(), Some(h.issued.access.clone())),
            (REFRESH.to_owned(), None),
            (TALK.to_owned(), Some(fresh)),
        ]
    );
}

#[tokio::test]
async fn a_refused_replay_is_not_replayed_again() {
    let h = Harness::start().await;
    h.server.faults().push(
        FaultRule::new(Fault::must_refresh_token())
            .path(TALK)
            .times(2),
    );

    let result = h.noop().await;

    assert_eq!(result, Err(ApiError::Retryable(Retry::RefreshToken)));
    assert_eq!(h.refreshes(), 1);
    let paths: Vec<_> = h.requests().into_iter().map(|(path, _)| path).collect();
    assert_eq!(paths, [TALK, REFRESH, TALK]);
}

#[tokio::test]
async fn concurrent_refusals_of_one_token_refresh_once() {
    let h = Harness::start().await;
    assert!(h.server.tokens().expire(&h.issued.access));

    let (first, second) = tokio::join!(h.noop(), h.noop());

    assert_eq!((first, second), (Ok(()), Ok(())));
    assert_eq!(h.refreshes(), 1);
    assert_eq!(h.persisted.tokens().len(), 1);
}

#[tokio::test]
async fn a_refused_refresh_logs_out_without_a_replay() {
    let h = Harness::start().await;
    assert!(h.server.tokens().expire(&h.issued.access));
    h.server.tokens().revoke_refresh(&h.issued.refresh);

    let result = h.noop().await;

    assert_eq!(
        result,
        Err(ApiError::LoggedOut {
            reason: LogoutReason::RefreshRejected
        })
    );
    let paths: Vec<_> = h.requests().into_iter().map(|(path, _)| path).collect();
    assert_eq!(paths, [TALK, REFRESH]);
    assert!(h.persisted.tokens().is_empty());
    assert_eq!(h.current(), h.issued.access);
}

#[tokio::test]
async fn a_rotated_token_is_persisted_before_the_next_request() {
    let h = Harness::start().await;
    h.server.tokens().rotate_on_next_response();

    h.noop().await.expect("first call");
    let rotated = h.current();
    assert_ne!(rotated, h.issued.access);
    assert_eq!(h.persisted.tokens(), std::slice::from_ref(&rotated));

    // The server revoked the old token: this succeeds only with the rotated one.
    h.noop().await.expect("second call");
    assert_eq!(h.refreshes(), 0);
    assert_eq!(h.requests()[1], (TALK.to_owned(), Some(rotated)));
}

#[tokio::test]
async fn a_rotated_token_on_a_failed_call_is_adopted() {
    let h = Harness::start().await;
    h.server.tokens().rotate_on_next_response();
    h.server.faults().push(FaultRule::new(Fault::rate_limit(
        mocked_server::RateLimit::ExcessiveAccess,
    )));

    let result = h.noop().await;

    assert!(
        matches!(result, Err(ApiError::RateLimited(_))),
        "{result:?}"
    );
    let rotated = h.current();
    assert_ne!(rotated, h.issued.access);
    assert_eq!(h.persisted.tokens(), [rotated]);
}

#[tokio::test]
async fn not_authorized_device_logs_out_without_a_refresh() {
    let h = Harness::start().await;
    h.server
        .faults()
        .push(FaultRule::new(Fault::not_authorized_device()));

    let result = h.noop().await;

    assert_eq!(
        result,
        Err(ApiError::LoggedOut {
            reason: LogoutReason::NotAuthorizedDevice
        })
    );
    assert_eq!(h.refreshes(), 0);
    assert_eq!(h.requests().len(), 1);
}

#[tokio::test]
async fn every_rate_limit_signal_is_classified_and_not_retried() {
    use mocked_server::RateLimit as Signal;

    let h = Harness::start().await;
    let cases = [
        (
            Fault::rate_limit(Signal::ExcessiveAccess),
            RateLimit::Code(ErrorCode::EXCESSIVE_ACCESS),
        ),
        (
            Fault::rate_limit(Signal::AbuseBlock),
            RateLimit::Code(ErrorCode::ABUSE_BLOCK),
        ),
        (
            Fault::rate_limit(Signal::CongestionControl),
            RateLimit::Code(ErrorCode::CONGESTION_CONTROL),
        ),
        (
            Fault::rate_limit(Signal::ServerBusy),
            RateLimit::Code(ErrorCode::SERVER_BUSY),
        ),
        (
            Fault::rate_limit(Signal::TooManyRequests),
            RateLimit::Http { status: 429 },
        ),
        (Fault::Status(500), RateLimit::Http { status: 500 }),
        (Fault::Status(503), RateLimit::Http { status: 503 }),
    ];
    assert_eq!(cases.len(), Signal::ALL.len() + 2, "a signal is missing");

    for (fault, expected) in cases.iter().cloned() {
        h.server.faults().push(FaultRule::new(fault));
        assert_eq!(h.noop().await, Err(ApiError::RateLimited(expected)));
    }
    assert_eq!(h.requests().len(), cases.len());
    assert_eq!(h.refreshes(), 0);
}

#[tokio::test]
async fn must_upgrade_counts_only_from_session_calls() {
    let h = Harness::start().await;
    h.server
        .faults()
        .push(FaultRule::new(Fault::must_upgrade()).always());

    assert_eq!(h.get_profile().await, Err(ApiError::MustUpgrade));
    assert_eq!(h.noop().await, Err(ApiError::NotCapable));
}
