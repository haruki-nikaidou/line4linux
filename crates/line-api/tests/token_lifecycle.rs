//! The proactive refresh of `LineClient::run_proactive_refresh` on tokio's paused clock over a
//! `FakeTransport` (issue #36): it fires at `refresh_at` and follows the next schedule, backs
//! off with the retry policy on transient failures, stops on a rejected refresh, and stops when
//! the session ends.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use line_api::{
    ApiError, LineClient, LogoutReason, RefreshSchedule, RetryPolicy, SessionSink, TokenSink,
    Tokens,
};
use line_core::{Redacted, Timestamp};
use line_protocol::endpoint::Endpoint;
use line_protocol::identity::{DeviceNames, IdentityProfile};
use line_protocol::idl::access_token_refresh_service::{
    RefreshArgs, ReportRefreshedAccessTokenArgs,
};
use line_protocol::idl::{
    AccessTokenRefreshErrorCode, AccessTokenRefreshException, Method, RefreshAccessTokenResponse,
    ReportRefreshedAccessTokenResponse,
};
use line_protocol::thrift::{self, Proto, Reply};
use line_protocol::transport::{FakeTransport, RpcResponse, TransportError};
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep};

/// What the fake refresh endpoint answers next.
#[derive(Debug, Clone, Copy)]
enum Answer {
    /// A new token, due again in an hour.
    Refreshed,
    /// `RETRY_REQUIRED`.
    RetryRequired,
    /// `INVALID_REQUEST`.
    Rejected,
    /// The connection fails.
    Unreachable,
}

#[derive(Default)]
struct Sink {
    persisted: Mutex<Vec<String>>,
}

#[async_trait]
impl TokenSink for Sink {
    async fn persist(&self, access_token: &Redacted<String>) {
        self.persisted
            .lock()
            .unwrap()
            .push(access_token.expose().clone());
    }
}

#[async_trait]
impl SessionSink for Sink {
    async fn refreshed(&self, _: &Tokens) {}
}

#[derive(Default)]
struct Log {
    answers: VecDeque<Answer>,
    refreshes: Vec<Instant>,
    reports: usize,
}

struct Lifecycle {
    client: Arc<LineClient<Arc<FakeTransport>>>,
    sink: Arc<Sink>,
    log: Arc<Mutex<Log>>,
}

fn wall_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

fn answer(answer: Answer, n: usize) -> Result<RpcResponse, TransportError> {
    let reply = match answer {
        Answer::Refreshed => Reply::Success(RefreshAccessTokenResponse {
            access_token: Some(format!("synthetic-access-{n}")),
            duration_until_refresh_in_sec: Some(3600),
            token_issue_time_epoch_sec: Some(wall_millis() / 1000),
            ..RefreshAccessTokenResponse::default()
        }),
        Answer::RetryRequired => Reply::Exception(AccessTokenRefreshException {
            error_code: Some(AccessTokenRefreshErrorCode::RETRY_REQUIRED),
            reason_code: None,
        }),
        Answer::Rejected => Reply::Exception(AccessTokenRefreshException {
            error_code: Some(AccessTokenRefreshErrorCode::INVALID_REQUEST),
            reason_code: None,
        }),
        Answer::Unreachable => {
            return Err(TransportError::Connection("synthetic outage".to_owned()));
        }
    };
    Ok(RpcResponse::ok(RefreshArgs::encode_reply(0, &reply)))
}

/// A session due at `due_in` from now with `policy`, and the refresh endpoint answering
/// `answers` in order.
fn lifecycle(due_in: Duration, policy: RetryPolicy, answers: &[Answer]) -> Lifecycle {
    let transport = Arc::new(FakeTransport::new());
    let log = Arc::new(Mutex::new(Log {
        answers: answers.iter().copied().collect(),
        ..Log::default()
    }));
    let handler_log = log.clone();
    transport.route(Endpoint::TokenRefresh, move |request| {
        let call = thrift::decode_call(Proto::Compact, &request.body).expect("a call");
        let mut log = handler_log.lock().unwrap();
        let outcome = if call.name == ReportRefreshedAccessTokenArgs::NAME {
            log.reports += 1;
            Ok(RpcResponse::ok(
                ReportRefreshedAccessTokenArgs::encode_reply(
                    0,
                    &Reply::Success(ReportRefreshedAccessTokenResponse::default()),
                ),
            ))
        } else {
            assert_eq!(call.name, RefreshArgs::NAME);
            log.refreshes.push(Instant::now());
            let next = log.answers.pop_front().expect("an answer is scripted");
            answer(next, log.refreshes.len())
        };
        std::future::ready(outcome)
    });
    let sink = Arc::new(Sink::default());
    let profile = IdentityProfile::desktop_win(DeviceNames::from_raw(Some("synthetic-host"), None));
    let client = Arc::new(LineClient::new(transport, &profile, sink.clone()));
    let refresh_at = Timestamp::from_millis(wall_millis() + due_in.as_millis() as i64);
    client.resume(
        Redacted::new("synthetic-access-0".to_owned()),
        Redacted::new("synthetic-refresh".to_owned()),
        Some(RefreshSchedule {
            refresh_at,
            retry_policy: policy,
        }),
    );
    Lifecycle { client, sink, log }
}

impl Lifecycle {
    fn spawn(&self) -> JoinHandle<ApiError> {
        let client = self.client.clone();
        tokio::spawn(async move { client.run_proactive_refresh().await })
    }

    fn refreshes(&self) -> Vec<Instant> {
        self.log.lock().unwrap().refreshes.clone()
    }

    fn gaps(&self) -> Vec<Duration> {
        self.refreshes()
            .windows(2)
            .map(|pair| pair[1] - pair[0])
            .collect()
    }
}

fn no_jitter() -> RetryPolicy {
    RetryPolicy {
        initial_delay: Duration::from_millis(1000),
        max_delay: Duration::from_millis(4000),
        multiplier: 2.0,
        jitter_rate: 0.0,
    }
}

#[tokio::test(start_paused = true)]
async fn refreshes_when_due_and_follows_the_next_schedule() {
    let l = lifecycle(
        Duration::from_secs(3600),
        RetryPolicy::DEFAULT,
        &[Answer::Refreshed, Answer::Refreshed],
    );
    let task = l.spawn();
    sleep(Duration::from_secs(3590)).await;
    assert!(l.refreshes().is_empty());

    sleep(Duration::from_secs(20)).await;
    assert_eq!(l.refreshes().len(), 1);
    assert_eq!(l.log.lock().unwrap().reports, 1);
    assert_eq!(
        l.sink.persisted.lock().unwrap().last().map(String::as_str),
        Some("synthetic-access-1")
    );
    assert_eq!(
        l.client.access_token().unwrap().expose(),
        "synthetic-access-1"
    );

    sleep(Duration::from_secs(3600)).await;
    assert_eq!(l.refreshes().len(), 2);
    let gap = l.gaps()[0];
    assert!(
        gap.abs_diff(Duration::from_secs(3600)) <= Duration::from_secs(1),
        "{gap:?}"
    );
    task.abort();
}

#[tokio::test(start_paused = true)]
async fn retry_required_backs_off_with_the_retry_policy() {
    let l = lifecycle(
        Duration::ZERO,
        no_jitter(),
        &[
            Answer::RetryRequired,
            Answer::RetryRequired,
            Answer::RetryRequired,
            Answer::Refreshed,
        ],
    );
    let task = l.spawn();
    sleep(Duration::from_secs(10)).await;
    assert_eq!(
        l.gaps(),
        [
            Duration::from_secs(1),
            Duration::from_secs(2),
            Duration::from_secs(4)
        ]
    );
    assert_eq!(l.log.lock().unwrap().reports, 1);
    task.abort();
}

#[tokio::test(start_paused = true)]
async fn a_connection_failure_is_retried_after_the_initial_delay() {
    let l = lifecycle(
        Duration::ZERO,
        no_jitter(),
        &[Answer::Unreachable, Answer::Refreshed],
    );
    let task = l.spawn();
    sleep(Duration::from_secs(10)).await;
    assert_eq!(l.gaps(), [Duration::from_secs(1)]);
    task.abort();
}

#[tokio::test(start_paused = true)]
async fn a_rejected_refresh_stops_the_loop() {
    let l = lifecycle(Duration::ZERO, no_jitter(), &[Answer::Rejected]);
    let stopped = l.spawn().await.unwrap();
    assert_eq!(
        stopped,
        ApiError::LoggedOut {
            reason: LogoutReason::RefreshRejected
        }
    );
    assert_eq!(l.refreshes().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn ending_the_session_stops_the_loop() {
    let l = lifecycle(Duration::from_secs(3600), no_jitter(), &[]);
    let task = l.spawn();
    sleep(Duration::from_secs(1)).await;
    l.client.end_session();
    assert_eq!(
        task.await.unwrap(),
        ApiError::LoggedOut {
            reason: LogoutReason::NoSession
        }
    );
    assert!(l.refreshes().is_empty());
}
