//! [`RateLimiter`]: the client-side request budget, and [`Limited`], which puts it in front of
//! the line-api traits (`line-api.md` §6.5).
//!
//! Every call through [`Limited`] takes one token from a bucket of [`BURST`] tokens refilled at
//! [`TOKENS_PER_SECOND`]. A rate-limit or congestion signal in a result pauses all calls for
//! [`RATE_LIMIT_PAUSE`]; `ABUSE_BLOCK` stops them for the life of the process. The `/SYNC4`
//! long-poll and `getLastOpRevision` take no token (the sync loop has its own back-off) but
//! their signals still pause the limiter. Contract: `docs/src/architecture/service.md` ("Rate
//! limiter").

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use async_trait::async_trait;
use line_api::{
    ApiError, ChatMids, E2eeKeyApi, GroupKeyRegistration, MessageAnchor, ObsTokenSource, RateLimit,
    ReqSeq, ShopApi, TalkApi,
};
use line_core::{Chat, ChatId, Contact, MessageId, Mid, PredefinedReaction, Profile, Redacted};
use line_protocol::idl::{self, ErrorCode};
use tokio::sync::watch;
use tokio::time::{Instant, sleep_until};
use tracing::warn;

use crate::sync::RATE_LIMIT_PAUSE;

/// Sustained request rate: 3 requests per second (`line-api.md` §6.5).
pub const TOKENS_PER_SECOND: f64 = 3.0;

/// Requests allowed in a burst on a full bucket (`line-api.md` §6.5).
pub const BURST: u32 = 5;

/// What the limiter lets through right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LimiterState {
    /// Calls pass, at most at the bucket's rate.
    Open,
    /// A rate-limit signal arrived: every call fails until `until`.
    Paused {
        /// When calls pass again.
        until: Instant,
        /// The signal that caused the pause.
        signal: RateLimit,
    },
    /// `ABUSE_BLOCK`: no call passes until the process restarts.
    Blocked,
}

/// The token bucket and the pause state of one session. Clones share both.
#[derive(Debug, Clone)]
pub struct RateLimiter {
    inner: Arc<Mutex<Bucket>>,
    state: Arc<watch::Sender<LimiterState>>,
}

#[derive(Debug)]
struct Bucket {
    /// Tokens left; negative while calls wait for tokens they reserved.
    tokens: f64,
    /// When `tokens` was last refilled.
    refilled: Instant,
    pause: Option<(Instant, RateLimit)>,
    blocked: bool,
}

impl Bucket {
    fn refill(&mut self, now: Instant) {
        let elapsed = now.saturating_duration_since(self.refilled).as_secs_f64();
        self.tokens = (self.tokens + elapsed * TOKENS_PER_SECOND).min(f64::from(BURST));
        self.refilled = now;
    }
}

const BLOCKED: ApiError = ApiError::RateLimited(RateLimit::Code(ErrorCode::ABUSE_BLOCK));

impl Default for RateLimiter {
    fn default() -> Self {
        Self::new()
    }
}

impl RateLimiter {
    /// A limiter with a full bucket of [`BURST`] tokens, on the tokio clock.
    pub fn new() -> Self {
        RateLimiter {
            inner: Arc::new(Mutex::new(Bucket {
                tokens: f64::from(BURST),
                refilled: Instant::now(),
                pause: None,
                blocked: false,
            })),
            state: Arc::new(watch::Sender::new(LimiterState::Open)),
        }
    }

    /// Takes one token, waiting for it when the bucket is empty. Fails at once while paused
    /// (`RateLimited` with the pause's signal) or blocked (`RateLimited(ABUSE_BLOCK)`), and
    /// when a pause starts while it waits.
    pub async fn acquire(&self) -> Result<(), ApiError> {
        let ready_at = {
            let mut bucket = self.lock();
            let now = Instant::now();
            self.check(&mut bucket, now)?;
            bucket.refill(now);
            bucket.tokens -= 1.0;
            if bucket.tokens >= 0.0 {
                return Ok(());
            }
            now + Duration::from_secs_f64(-bucket.tokens / TOKENS_PER_SECOND)
        };
        sleep_until(ready_at).await;
        let mut bucket = self.lock();
        self.check(&mut bucket, Instant::now())
    }

    /// Waits until a pause ends; takes no token. Fails while blocked, like [`acquire`].
    ///
    /// [`acquire`]: RateLimiter::acquire
    pub async fn wait_ready(&self) -> Result<(), ApiError> {
        loop {
            let until = {
                let mut bucket = self.lock();
                match self.check(&mut bucket, Instant::now()) {
                    Ok(()) => return Ok(()),
                    Err(error) if bucket.blocked => return Err(error),
                    Err(_) => match bucket.pause {
                        Some((until, _)) => until,
                        None => return Ok(()),
                    },
                }
            };
            sleep_until(until).await;
        }
    }

    /// Notes the outcome of a call: a rate-limit signal pauses the limiter for
    /// [`RATE_LIMIT_PAUSE`] (a newer pause replaces an older one only when it ends later),
    /// `ABUSE_BLOCK` blocks it for good. Other results change nothing.
    pub fn observe<T>(&self, result: &Result<T, ApiError>) {
        let Err(ApiError::RateLimited(signal)) = result else {
            return;
        };
        let mut bucket = self.lock();
        if bucket.blocked {
            return;
        }
        if *signal == RateLimit::Code(ErrorCode::ABUSE_BLOCK) {
            warn!("ABUSE_BLOCK: stopping all requests until restart");
            bucket.blocked = true;
            bucket.pause = None;
            self.state.send_replace(LimiterState::Blocked);
            return;
        }
        let until = Instant::now() + RATE_LIMIT_PAUSE.jittered(0);
        if bucket.pause.is_some_and(|(old, _)| old >= until) {
            return;
        }
        warn!(?signal, "rate limited: pausing requests");
        bucket.pause = Some((until, *signal));
        self.state.send_replace(LimiterState::Paused {
            until,
            signal: *signal,
        });
    }

    /// The current state; an expired pause reads as `Open`.
    pub fn state(&self) -> LimiterState {
        let mut bucket = self.lock();
        // Only clears an expired pause; the error is not needed here.
        let _ = self.check(&mut bucket, Instant::now());
        *self.state.borrow()
    }

    /// Follows the state. A pause's end is published when a call or [`state`] notices it.
    ///
    /// [`state`]: RateLimiter::state
    pub fn subscribe(&self) -> watch::Receiver<LimiterState> {
        self.state.subscribe()
    }

    /// `Err` while blocked or paused; clears a pause that has ended.
    fn check(&self, bucket: &mut Bucket, now: Instant) -> Result<(), ApiError> {
        if bucket.blocked {
            return Err(BLOCKED);
        }
        match bucket.pause {
            Some((until, signal)) if until > now => Err(ApiError::RateLimited(signal)),
            Some(_) => {
                bucket.pause = None;
                self.state.send_replace(LimiterState::Open);
                Ok(())
            }
            None => Ok(()),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Bucket> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// `api` behind `limiter`: each call takes a token first and reports its result to the
/// limiter. `sync` and `get_last_op_revision` take no token; `access_token` is a local read
/// and passes straight through.
#[derive(Debug, Clone)]
pub struct Limited<A> {
    api: A,
    limiter: RateLimiter,
}

impl<A> Limited<A> {
    /// Wraps `api`.
    pub fn new(api: A, limiter: RateLimiter) -> Self {
        Limited { api, limiter }
    }

    /// The limiter in front of the api.
    pub fn limiter(&self) -> &RateLimiter {
        &self.limiter
    }

    /// The wrapped api.
    pub fn inner(&self) -> &A {
        &self.api
    }
}

/// Takes a token, runs `$call`, reports its result.
macro_rules! limited {
    ($self:ident, $call:expr) => {{
        $self.limiter.acquire().await?;
        let result = $call.await;
        $self.limiter.observe(&result);
        result
    }};
}

/// Runs `$call` without a token, reports its result.
macro_rules! observed {
    ($self:ident, $call:expr) => {{
        let result = $call.await;
        $self.limiter.observe(&result);
        result
    }};
}

#[async_trait]
impl<A: TalkApi> TalkApi for Limited<A> {
    async fn get_profile(&self) -> Result<Profile, ApiError> {
        limited!(self, self.api.get_profile())
    }

    async fn get_all_contact_ids(&self) -> Result<Vec<Mid>, ApiError> {
        limited!(self, self.api.get_all_contact_ids())
    }

    async fn get_contacts(&self, mids: &[Mid]) -> Result<Vec<Contact>, ApiError> {
        limited!(self, self.api.get_contacts(mids))
    }

    async fn get_all_chat_mids(&self) -> Result<ChatMids, ApiError> {
        limited!(self, self.api.get_all_chat_mids())
    }

    async fn get_chats(&self, chats: &[ChatId]) -> Result<Vec<Chat>, ApiError> {
        limited!(self, self.api.get_chats(chats))
    }

    async fn get_message_boxes(
        &self,
        request: idl::MessageBoxListRequest,
    ) -> Result<idl::MessageBoxList, ApiError> {
        limited!(self, self.api.get_message_boxes(request))
    }

    async fn get_recent_messages(
        &self,
        chat: &ChatId,
        count: u16,
    ) -> Result<Vec<idl::Message>, ApiError> {
        limited!(self, self.api.get_recent_messages(chat, count))
    }

    async fn get_previous_messages(
        &self,
        chat: &ChatId,
        before: MessageAnchor,
        count: u16,
    ) -> Result<Vec<idl::Message>, ApiError> {
        limited!(self, self.api.get_previous_messages(chat, before, count))
    }

    async fn send_message(
        &self,
        seq: ReqSeq,
        message: idl::Message,
    ) -> Result<idl::Message, ApiError> {
        limited!(self, self.api.send_message(seq, message))
    }

    async fn unsend_message(&self, seq: ReqSeq, message: MessageId) -> Result<(), ApiError> {
        limited!(self, self.api.unsend_message(seq, message))
    }

    async fn react(
        &self,
        seq: ReqSeq,
        message: MessageId,
        reaction: PredefinedReaction,
    ) -> Result<(), ApiError> {
        limited!(self, self.api.react(seq, message, reaction))
    }

    async fn cancel_reaction(&self, seq: ReqSeq, message: MessageId) -> Result<(), ApiError> {
        limited!(self, self.api.cancel_reaction(seq, message))
    }

    async fn send_chat_checked(
        &self,
        seq: ReqSeq,
        chat: &ChatId,
        last: MessageId,
    ) -> Result<(), ApiError> {
        limited!(self, self.api.send_chat_checked(seq, chat, last))
    }

    async fn get_read_ranges(
        &self,
        chats: &[ChatId],
    ) -> Result<Vec<idl::TMessageReadRange>, ApiError> {
        limited!(self, self.api.get_read_ranges(chats))
    }

    async fn determine_media_flow(
        &self,
        chat: &ChatId,
    ) -> Result<idl::DetermineMediaMessageFlowResponse, ApiError> {
        limited!(self, self.api.determine_media_flow(chat))
    }

    async fn get_last_op_revision(&self) -> Result<i64, ApiError> {
        observed!(self, self.api.get_last_op_revision())
    }

    async fn sync(&self, request: idl::SyncRequest) -> Result<Option<idl::SyncResponse>, ApiError> {
        observed!(self, self.api.sync(request))
    }
}

#[async_trait]
impl<A: E2eeKeyApi> E2eeKeyApi for Limited<A> {
    async fn get_own_public_keys(&self) -> Result<Vec<idl::E2EEPublicKey>, ApiError> {
        limited!(self, self.api.get_own_public_keys())
    }

    async fn get_public_key(
        &self,
        mid: &Mid,
        key_version: i32,
        key_id: i32,
    ) -> Result<idl::E2EEPublicKey, ApiError> {
        limited!(self, self.api.get_public_key(mid, key_version, key_id))
    }

    async fn negotiate_public_key(
        &self,
        mid: &Mid,
    ) -> Result<idl::E2EENegotiationResult, ApiError> {
        limited!(self, self.api.negotiate_public_key(mid))
    }

    async fn get_last_public_keys(
        &self,
        chat: &ChatId,
    ) -> Result<BTreeMap<Mid, idl::E2EEPublicKey>, ApiError> {
        limited!(self, self.api.get_last_public_keys(chat))
    }

    async fn get_group_shared_key(
        &self,
        chat: &ChatId,
        key_version: i32,
        group_key_id: i32,
    ) -> Result<idl::E2EEGroupSharedKey, ApiError> {
        limited!(
            self,
            self.api
                .get_group_shared_key(chat, key_version, group_key_id)
        )
    }

    async fn get_last_group_shared_key(
        &self,
        chat: &ChatId,
        key_version: i32,
    ) -> Result<idl::E2EEGroupSharedKey, ApiError> {
        limited!(self, self.api.get_last_group_shared_key(chat, key_version))
    }

    async fn register_group_key(
        &self,
        registration: GroupKeyRegistration,
    ) -> Result<idl::E2EEGroupSharedKey, ApiError> {
        limited!(self, self.api.register_group_key(registration))
    }
}

#[async_trait]
impl<A: ObsTokenSource> ObsTokenSource for Limited<A> {
    async fn access_token(&self) -> Result<Redacted<String>, ApiError> {
        self.api.access_token().await
    }

    async fn acquire_obs_token(&self) -> Result<Redacted<String>, ApiError> {
        limited!(self, self.api.acquire_obs_token())
    }
}

#[async_trait]
impl<A: ShopApi> ShopApi for Limited<A> {
    async fn get_owned_products(
        &self,
        shop: &str,
        offset: i32,
        country: Option<&str>,
    ) -> Result<idl::ProductSummaryList, ApiError> {
        limited!(self, self.api.get_owned_products(shop, offset, country))
    }
}

#[cfg(test)]
mod tests {
    use line_api::fake::{ApiCall, FakeLineApi};

    use super::*;

    fn limited() -> (FakeLineApi, Limited<FakeLineApi>) {
        let api = FakeLineApi::new();
        (api.clone(), Limited::new(api, RateLimiter::new()))
    }

    /// Five calls pass at once; the sixth waits for the next token, a third of a second.
    #[tokio::test(start_paused = true)]
    async fn burst_then_the_sustained_rate() {
        let limiter = RateLimiter::new();
        let start = Instant::now();
        for _ in 0..BURST {
            limiter.acquire().await.unwrap();
        }
        assert_eq!(start.elapsed(), Duration::ZERO);
        limiter.acquire().await.unwrap();
        let waited = start.elapsed();
        assert!(
            waited >= Duration::from_millis(333) && waited <= Duration::from_millis(335),
            "{waited:?}"
        );
    }

    /// A rate-limit signal fails every call until the pause (5 min ± 20 %) is over.
    #[tokio::test(start_paused = true)]
    async fn rate_limit_signal_pauses_until_the_pause_ends() {
        let (api, limited) = limited();
        let signal = RateLimit::Code(ErrorCode::EXCESSIVE_ACCESS);
        api.script(|s| s.get_profile.push_back(Err(ApiError::RateLimited(signal))));
        assert!(limited.get_profile().await.is_err());
        let limiter = limited.limiter();
        let LimiterState::Paused { until, .. } = limiter.state() else {
            panic!("{:?}", limiter.state());
        };
        let pause = until - Instant::now();
        assert!(
            pause >= Duration::from_secs(240) && pause <= Duration::from_secs(360),
            "{pause:?}"
        );

        tokio::time::advance(Duration::from_secs(239)).await;
        assert_eq!(limiter.acquire().await, Err(ApiError::RateLimited(signal)));
        tokio::time::sleep_until(until).await;
        limiter.acquire().await.unwrap();
        assert_eq!(limiter.state(), LimiterState::Open);
    }

    /// `ABUSE_BLOCK` blocks for good, also after the length of a pause.
    #[tokio::test(start_paused = true)]
    async fn abuse_block_blocks_permanently() {
        let (api, limited) = limited();
        api.script(|s| s.get_chats.push_back(Err(BLOCKED)));
        assert!(limited.get_chats(&[]).await.is_err());
        tokio::time::advance(Duration::from_secs(3600)).await;
        assert_eq!(limited.limiter().state(), LimiterState::Blocked);
        assert_eq!(limited.limiter().acquire().await, Err(BLOCKED));
        assert_eq!(limited.limiter().wait_ready().await, Err(BLOCKED));
        api.take_calls();
        assert!(limited.get_chats(&[]).await.is_err());
        assert!(api.calls().is_empty(), "no call reaches the api");
    }

    /// The long-poll is not held back by a pause, and `wait_ready` sleeps until it ends.
    #[tokio::test(start_paused = true)]
    async fn sync_passes_while_paused() {
        let (api, limited) = limited();
        let signal = RateLimit::Http { status: 429 };
        api.script(|s| {
            s.get_profile.push_back(Err(ApiError::RateLimited(signal)));
            s.sync.push_back(Ok(None));
        });
        assert!(limited.get_profile().await.is_err());
        assert_eq!(limited.sync(idl::SyncRequest::default()).await, Ok(None));
        assert_eq!(
            api.calls().last(),
            Some(&ApiCall::Sync {
                request: idl::SyncRequest::default()
            })
        );

        let LimiterState::Paused { until, .. } = limited.limiter().state() else {
            panic!("not paused");
        };
        limited.limiter().wait_ready().await.unwrap();
        assert!(Instant::now() >= until);
    }
}
