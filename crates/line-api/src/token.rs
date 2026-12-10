//! The token lifecycle of a session (issue #36): the `refresh` and
//! `reportRefreshedAccessToken` RPCs, the [`TokenRefresher`] the call layer uses, and the
//! schedule of the proactive refresh that [`crate::LineClient::run_proactive_refresh`] follows.
//!
//! Research: docs/src/prepare/line-api.md §3.5 (`tokenV3IssueResult`, retry policy), §3.6
//! (refresh, report, rotation of the refresh token). Contract: docs/src/architecture/api.md.

use std::hash::BuildHasher;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use arc_swap::ArcSwap;
use async_trait::async_trait;
use line_core::{Redacted, Timestamp};
use line_protocol::idl::access_token_refresh_service::{
    RefreshArgs, ReportRefreshedAccessTokenArgs,
};
use line_protocol::idl::{RefreshAccessTokenRequest, ReportRefreshedAccessTokenRequest};
use line_protocol::thrift::DecodeError;
use line_protocol::transport::RpcTransport;
use tokio::sync::watch;
use tokio::time::Instant;

use crate::auth::{RetryPolicy, Tokens};
use crate::call::{self, TokenRefresher, TokenSink};
use crate::error::{ApiError, CallContext};

/// Stores what a refresh changes (the engine: the keyring).
#[async_trait]
pub trait SessionSink: TokenSink {
    /// Called after every successful refresh, before the new access token is installed.
    /// Stores `tokens.refresh_token` when it is `Some` (the server rotated it), `refresh_at`
    /// and `retry_policy`. The access token itself arrives right after, through
    /// [`TokenSink::persist`].
    async fn refreshed(&self, tokens: &Tokens);
}

/// When the session's access token is due for a proactive refresh, and how to back off when
/// that refresh fails.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RefreshSchedule {
    /// `tokenIssueTimeEpochSec + durationUntilRefreshInSec`.
    pub refresh_at: Timestamp,
    /// The server's policy, or [`RetryPolicy::DEFAULT`].
    pub retry_policy: RetryPolicy,
}

impl RefreshSchedule {
    /// The schedule `tokens` carry; `None` without `refresh_at`.
    pub fn from_tokens(tokens: &Tokens) -> Option<Self> {
        Some(RefreshSchedule {
            refresh_at: tokens.refresh_at?,
            retry_policy: tokens.retry_policy.unwrap_or(RetryPolicy::DEFAULT),
        })
    }
}

/// `(issue + duration) × 1000` when both are present, saturating.
pub(crate) fn refresh_at(issue_sec: Option<i64>, duration_sec: Option<i64>) -> Option<Timestamp> {
    Some(Timestamp::from_millis(
        issue_sec?
            .saturating_add(duration_sec?)
            .saturating_mul(1000),
    ))
}

/// `refresh` on `/EXT/auth/tokenrefresh/v1`, without `x-line-access`. No session state
/// changes here.
pub(crate) async fn refresh_tokens<T: RpcTransport>(
    transport: &T,
    refresh_token: &Redacted<String>,
) -> Result<Tokens, ApiError> {
    let args = RefreshArgs {
        request: Some(RefreshAccessTokenRequest {
            refresh_token: Some(refresh_token.expose().clone()),
        }),
    };
    let response =
        call::send::<RefreshArgs, T>(transport, CallContext::TokenRefresh, call::request(&args))
            .await
            .result?;
    let access_token = response
        .access_token
        .ok_or(ApiError::Protocol(DecodeError::MissingField("accessToken")))?;
    let retry_policy = response.retry_policy.and_then(|policy| {
        RetryPolicy::from_wire(
            policy.initial_delay_in_millis,
            policy.max_delay_in_millis,
            policy.multiplier,
            policy.jitter_rate,
        )
    });
    Ok(Tokens {
        access_token: Redacted::new(access_token),
        refresh_token: response
            .refresh_token
            .filter(|token| !token.is_empty())
            .map(Redacted::new),
        refresh_at: refresh_at(
            response.token_issue_time_epoch_sec,
            response.duration_until_refresh_in_sec,
        ),
        retry_policy,
    })
}

/// `reportRefreshedAccessToken` with the new token as `x-line-access` and in the body.
pub(crate) async fn report_refreshed<T: RpcTransport>(
    transport: &T,
    access_token: &Redacted<String>,
) -> Result<(), ApiError> {
    let args = ReportRefreshedAccessTokenArgs {
        request: Some(ReportRefreshedAccessTokenRequest {
            access_token: Some(access_token.expose().clone()),
        }),
    };
    let request = call::request(&args).with_access(access_token.clone());
    call::send::<ReportRefreshedAccessTokenArgs, T>(transport, CallContext::TokenRefresh, request)
        .await
        .result
        .map(drop)
}

/// The [`TokenRefresher`] of a session: refreshes with the stored refresh token, hands the
/// result to the [`SessionSink`], keeps a rotated refresh token, publishes the next
/// [`RefreshSchedule`] and reports the new token (best effort).
pub(crate) struct SessionRefresher<T> {
    transport: T,
    refresh_token: ArcSwap<Redacted<String>>,
    sink: Arc<dyn SessionSink>,
    schedule: watch::Sender<Option<RefreshSchedule>>,
}

impl<T> SessionRefresher<T> {
    pub(crate) fn new(
        transport: T,
        refresh_token: Redacted<String>,
        sink: Arc<dyn SessionSink>,
        schedule: watch::Sender<Option<RefreshSchedule>>,
    ) -> Self {
        SessionRefresher {
            transport,
            refresh_token: ArcSwap::from_pointee(refresh_token),
            sink,
            schedule,
        }
    }
}

#[async_trait]
impl<T: RpcTransport> TokenRefresher for SessionRefresher<T> {
    async fn refresh(&self) -> Result<Redacted<String>, ApiError> {
        let refresh_token = self.refresh_token.load_full();
        let tokens = refresh_tokens(&self.transport, &refresh_token).await?;
        self.sink.refreshed(&tokens).await;
        if let Some(rotated) = &tokens.refresh_token {
            self.refresh_token.store(Arc::new(rotated.clone()));
        }
        // Always publish, `None` included, so a stale due time never fires again.
        self.schedule
            .send_replace(RefreshSchedule::from_tokens(&tokens));
        // Best effort (line-api.md §3.6): the new token works whether or not this succeeds.
        let _ = report_refreshed(&self.transport, &tokens.access_token).await;
        Ok(tokens.access_token)
    }
}

/// The instant `refresh_at` (wall clock) falls on, now when it has passed.
pub(crate) fn deadline(refresh_at: Timestamp) -> Instant {
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| {
            i64::try_from(since.as_millis()).unwrap_or(i64::MAX)
        });
    let wait = refresh_at.millis().saturating_sub(now_ms).max(0);
    Instant::now() + Duration::from_millis(wait.unsigned_abs())
}

/// A random value in `[-1, 1]` for [`RetryPolicy::delay`], from the standard library's
/// randomly keyed hasher (no extra dependency; not for cryptography).
pub(crate) fn jitter_unit() -> f64 {
    let bits = std::hash::RandomState::new().hash_one(std::time::Instant::now());
    // The top 53 bits fill an f64 mantissa exactly.
    (bits >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0
}
