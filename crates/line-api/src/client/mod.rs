//! [`LineClient`]: the real [`AuthApi`](crate::AuthApi), [`TalkApi`](crate::TalkApi),
//! [`E2eeKeyApi`](crate::E2eeKeyApi) and [`ObsTokenSource`](crate::ObsTokenSource) over an
//! [`RpcTransport`], with one session slot.
//!
//! - Login ([`login`]) runs on [`call::send`](crate::call::send) and installs the session it
//!   creates; [`LineClient::resume`] installs a stored one instead.
//! - Every session call goes through the session's [`RpcClient`]: rotated tokens are adopted,
//!   and a refused token is refreshed once through a [`SessionRefresher`].
//! - [`LineClient::run_proactive_refresh`] refreshes the token when its schedule says so.
//!
//! Contract: docs/src/architecture/api.md ("LineClient").

mod login;
mod map;
mod talk;

use std::fmt;
use std::sync::{Arc, Weak};

use arc_swap::ArcSwapOption;
use async_trait::async_trait;
use line_core::Redacted;
use line_protocol::identity::IdentityProfile;
use line_protocol::idl::talk_service::AcquireEncryptedAccessTokenArgs;
use line_protocol::idl::{FeatureType, Method};
use line_protocol::thrift::DecodeError;
use line_protocol::transport::RpcTransport;
use tokio::sync::watch;
use tokio::time::{sleep, sleep_until};

use crate::call::{RpcClient, TokenStore};
use crate::error::{ApiError, CallContext, LogoutReason};
use crate::obs::{ObsTokenSource, parse_obs_token};
use crate::token::{RefreshSchedule, SessionRefresher, SessionSink, deadline, jitter_unit};

pub use login::QrLoginSession;

/// The LINE client of one account.
///
/// `T` is shared by the login, the session and the token refresh, so it is cheap to clone
/// (an `Arc<LegyTransport>`). The session slot is empty until a login finishes or
/// [`Self::resume`] installs stored credentials; calls without a session fail with
/// [`ApiError::LoggedOut`] ([`LogoutReason::NoSession`]).
pub struct LineClient<T> {
    transport: T,
    system_name: String,
    model_name: String,
    sink: Arc<dyn SessionSink>,
    session: ArcSwapOption<Session<T>>,
}

/// An installed session: its call client and the schedule its refresher publishes.
struct Session<T> {
    rpc: RpcClient<T, SessionRefresher<T>>,
    schedule: watch::Receiver<Option<RefreshSchedule>>,
}

impl<T> fmt::Debug for LineClient<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LineClient")
            .field("system_name", &self.system_name)
            .field("model_name", &self.model_name)
            .field("session", &self.session.load().is_some())
            .finish_non_exhaustive()
    }
}

fn no_session() -> ApiError {
    ApiError::LoggedOut {
        reason: LogoutReason::NoSession,
    }
}

/// Failures the proactive refresh backs off from and retries.
fn transient(error: &ApiError) -> bool {
    matches!(
        error,
        ApiError::Retryable(_)
            | ApiError::Transport(_)
            | ApiError::Protocol(_)
            | ApiError::RateLimited(_)
    )
}

impl<T: RpcTransport + Clone + 'static> LineClient<T> {
    /// A client without a session. The login sends `profile.hostname` as `systemName` and
    /// `profile.model` as `modelName`; `sink` stores every token change.
    pub fn new(transport: T, profile: &IdentityProfile, sink: Arc<dyn SessionSink>) -> Self {
        LineClient {
            transport,
            system_name: profile.hostname.clone(),
            model_name: profile.model.clone(),
            sink,
            session: ArcSwapOption::empty(),
        }
    }

    /// Installs a stored session (tokens from the keyring), replacing any. `access_token` is
    /// already persisted. A running [`Self::run_proactive_refresh`] of the replaced session
    /// returns; start one for this session.
    pub fn resume(
        &self,
        access_token: Redacted<String>,
        refresh_token: Redacted<String>,
        schedule: Option<RefreshSchedule>,
    ) {
        self.install(access_token, refresh_token, schedule);
    }

    /// Clears the session slot without calling the server (logout, a kicked session).
    pub fn end_session(&self) {
        self.session.store(None);
    }

    /// The session's current access token.
    pub fn access_token(&self) -> Result<Arc<Redacted<String>>, ApiError> {
        Ok(self.session()?.rpc.tokens().current())
    }

    fn install(
        &self,
        access_token: Redacted<String>,
        refresh_token: Redacted<String>,
        schedule: Option<RefreshSchedule>,
    ) {
        let (sender, receiver) = watch::channel(schedule);
        let refresher = SessionRefresher::new(
            self.transport.clone(),
            refresh_token,
            self.sink.clone(),
            sender,
        );
        let tokens = TokenStore::new(access_token, self.sink.clone());
        let rpc = RpcClient::new(self.transport.clone(), Arc::new(tokens), refresher);
        self.session.store(Some(Arc::new(Session {
            rpc,
            schedule: receiver,
        })));
    }

    fn session(&self) -> Result<Arc<Session<T>>, ApiError> {
        self.session.load_full().ok_or_else(no_session)
    }

    /// A session call of method `A`.
    async fn call<A>(&self, context: CallContext, args: &A) -> Result<A::Success, ApiError>
    where
        A: Method + Sync,
        A::Success: Send + 'static,
    {
        self.session()?.rpc.call(context, args).await
    }

    /// Refreshes the session's access token whenever its [`RefreshSchedule`] is due, until the
    /// session ends. Returns why it stopped:
    ///
    /// - [`LogoutReason::NoSession`] when the slot is empty, or the session it started with was
    ///   ended or replaced;
    /// - any refresh failure other than a transient one (`Retryable`, `Transport`, `Protocol`,
    ///   `RateLimited`), e.g. [`LogoutReason::RefreshRejected`].
    ///
    /// Transient failures back off with the schedule's retry policy and try again. A refresh
    /// (proactive or reactive) publishes the next schedule; a token without one waits until a
    /// refresh publishes one.
    pub async fn run_proactive_refresh(&self) -> ApiError {
        let (session, mut schedule) = match self.session.load_full() {
            Some(session) => (Arc::downgrade(&session), session.schedule.clone()),
            None => return no_session(),
        };
        let mut attempt = 0;
        loop {
            let current = *schedule.borrow_and_update();
            let Some(plan) = current else {
                if schedule.changed().await.is_err() {
                    return no_session();
                }
                attempt = 0;
                continue;
            };
            tokio::select! {
                changed = schedule.changed() => {
                    if changed.is_err() {
                        return no_session();
                    }
                    attempt = 0;
                    continue;
                }
                () = sleep_until(deadline(plan.refresh_at)) => {}
            }
            match refresh_now(&session).await {
                Ok(()) => attempt = 0,
                Err(error) if transient(&error) => {
                    let wait = plan.retry_policy.delay(attempt, jitter_unit());
                    attempt = attempt.saturating_add(1);
                    tokio::select! {
                        changed = schedule.changed() => {
                            if changed.is_err() {
                                return no_session();
                            }
                            attempt = 0;
                        }
                        () = sleep(wait) => {}
                    }
                }
                Err(error) => return error,
            }
        }
    }
}

/// One proactive refresh of `session`, holding it only for the call.
async fn refresh_now<T: RpcTransport>(session: &Weak<Session<T>>) -> Result<(), ApiError> {
    let session = session.upgrade().ok_or_else(no_session)?;
    session.rpc.refresh_now().await
}

#[async_trait]
impl<T: RpcTransport + Clone + 'static> ObsTokenSource for LineClient<T> {
    async fn access_token(&self) -> Result<Redacted<String>, ApiError> {
        Ok(self.session()?.rpc.tokens().current().as_ref().clone())
    }

    async fn acquire_obs_token(&self) -> Result<Redacted<String>, ApiError> {
        let args = AcquireEncryptedAccessTokenArgs {
            feature_type: Some(FeatureType::OBS_GENERAL),
        };
        let raw = self.call(CallContext::Talk, &args).await?;
        parse_obs_token(&raw)
            .map(|token| Redacted::new(token.to_owned()))
            .ok_or(ApiError::Protocol(DecodeError::InvalidField(
                "acquireEncryptedAccessToken",
            )))
    }
}
