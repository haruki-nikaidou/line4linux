//! [`SyncLoop`]: the one task per account that polls an [`EventSource`], applies each batch
//! and is the only writer of the sync cursor (`line-protocol.md` §5.3–§5.6, §9.3).

use std::time::Duration;

use line_api::{ApiError, LogoutReason, RetryPolicy, TalkApi};
use line_core::SyncState;
use tokio::sync::watch;
use tokio::time::sleep;
use tracing::{info, warn};

use super::{EventSource, Resync, SyncCursor, SyncError, SyncHandler};
use crate::store::SyncRepo;

/// Back-off after a failed step: 1.5 s × 2ⁿ, at most 60 s, ±20 % jitter, the values line-rs
/// uses for polling errors and push reconnects (`line-protocol.md` §5.6,
/// <https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/src/push/backoff.rs#L18-L37>).
pub const SYNC_BACKOFF: RetryPolicy = RetryPolicy {
    initial_delay: Duration::from_millis(1500),
    max_delay: Duration::from_secs(60),
    multiplier: 2.0,
    jitter_rate: 0.2,
};

/// Pause after a rate-limit or congestion signal: 5 minutes ±20 %. OkLine advises stopping
/// "for minutes" (`line-api.md` §6.5); the length is ours **[INFERENCE]**.
pub const RATE_LIMIT_PAUSE: RetryPolicy = RetryPolicy {
    initial_delay: Duration::from_secs(300),
    max_delay: Duration::from_secs(300),
    multiplier: 1.0,
    jitter_rate: 0.2,
};

/// Why [`SyncLoop::run`] returned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncExit {
    /// The shutdown channel asked to stop (logout, daemon exit), or its sender is gone.
    Shutdown,
    /// The session is gone: `SessionState::Kicked { reason: reason.kick_reason() }`, or
    /// [`LogoutReason::NoSession`] after the engine ended the session itself.
    LoggedOut(LogoutReason),
    /// The server requires a newer client: `SessionState::UpgradeRequired`, never retried.
    MustUpgrade,
}

/// Drives one account's [`EventSource`] into its store (§9.3).
///
/// Each step resumes from the stored cursor: it polls `source`, runs a requested resync
/// through `handler`, decodes the operations through `handler`, and stores the changes with
/// the batch's cursor in one `apply_sync` transaction, then publishes the events that changed
/// something. An idle poll stores nothing and polls again at once; so does a batch with
/// `has_more`.
///
/// - **Bootstrap.** With an all-zero stored cursor (a fresh account), the loop asks `api` for
///   `getLastOpRevision`, runs [`Resync::Initial`] and stores that revision before the first
///   poll. A non-positive revision is ignored: the loop polls from zero and the server's
///   full sync sets the cursor (§5.3).
/// - **Errors.** `LoggedOut` and `MustUpgrade` end the loop ([`SyncExit`]). `RateLimited`
///   pauses for [`RATE_LIMIT_PAUSE`]. Everything else (transport, decode, store, resync
///   failures) backs off by [`SYNC_BACKOFF`]; the attempt count resets after the next
///   successful step. While waiting, the state is `SyncState::Offline`. After an error the
///   cursor is read from the store again, so nothing that was not stored is skipped.
/// - **State.** `Connecting` until the first answer, `CatchingUp` during a resync and while
///   `has_more`, `Live` otherwise, `Offline` while backing off, `Idle` once it returns; each
///   change goes to [`SyncHandler::set_state`].
/// - **Shutdown.** `shutdown` turning `true` (or its sender being dropped) ends the loop at
///   once: the pending step is dropped, which is safe because `apply_sync` is atomic and the
///   cursor only moves with it.
pub struct SyncLoop<E, S, H, A> {
    source: E,
    store: S,
    handler: H,
    api: A,
    /// The cursor the next poll resumes from; `None` until it is read from the store.
    cursor: Option<SyncCursor>,
    /// The state last reported to the handler.
    state: Option<SyncState>,
    /// Failed steps since the last successful one.
    failures: u32,
}

impl<E, S, H, A> SyncLoop<E, S, H, A>
where
    E: EventSource,
    S: SyncRepo,
    H: SyncHandler,
    A: TalkApi,
{
    /// A loop polling `source` into `store` through `handler`; `api` answers the bootstrap's
    /// `getLastOpRevision`.
    pub fn new(source: E, store: S, handler: H, api: A) -> Self {
        SyncLoop {
            source,
            store,
            handler,
            api,
            cursor: None,
            state: None,
            failures: 0,
        }
    }

    /// Runs until the session ends or `shutdown` turns `true`.
    pub async fn run(mut self, mut shutdown: watch::Receiver<bool>) -> SyncExit {
        self.report(SyncState::Connecting);
        let exit = loop {
            let step = tokio::select! {
                biased;
                () = stopped(&mut shutdown) => break SyncExit::Shutdown,
                step = self.step() => step,
            };
            let wait = match step {
                Ok(state) => {
                    self.failures = 0;
                    self.report(state);
                    continue;
                }
                Err(error) => match self.wait_after(error) {
                    Ok(wait) => wait,
                    Err(exit) => break exit,
                },
            };
            self.report(SyncState::Offline {
                retry_in_secs: Some(wait.as_secs_f64().ceil() as u32),
            });
            tokio::select! {
                biased;
                () = stopped(&mut shutdown) => break SyncExit::Shutdown,
                () = sleep(wait) => {}
            }
        };
        self.report(SyncState::Idle);
        exit
    }

    /// One poll and what follows it; the state to report on success.
    async fn step(&mut self) -> Result<SyncState, SyncError> {
        // Taken out so that any error makes the next step read the stored cursor again.
        let cursor = match self.cursor.take() {
            Some(cursor) => cursor,
            None => self.start().await?,
        };
        let batch = self.source.next_batch(&cursor).await?;
        if let Some(resync) = &batch.resync {
            self.report(SyncState::CatchingUp);
            self.handler.resync(resync).await?;
        }
        let changes = if batch.operations.is_empty() {
            Vec::new()
        } else {
            self.handler.decode(batch.operations).await?
        };
        if batch.cursor == cursor && changes.is_empty() {
            self.cursor = Some(cursor);
        } else {
            let events = self.store.apply_sync(changes, batch.cursor.clone()).await?;
            self.cursor = Some(batch.cursor);
            if !events.is_empty() {
                self.handler.publish(events).await;
            }
        }
        Ok(if batch.has_more {
            SyncState::CatchingUp
        } else {
            SyncState::Live
        })
    }

    /// The stored cursor, bootstrapping a fresh account first (§5.3).
    async fn start(&mut self) -> Result<SyncCursor, SyncError> {
        let stored = self.store.cursor().await?;
        if stored != SyncCursor::default() {
            return Ok(stored);
        }
        let revision = self.api.get_last_op_revision().await?;
        if revision <= 0 {
            return Ok(stored);
        }
        self.report(SyncState::CatchingUp);
        self.handler.resync(&Resync::Initial).await?;
        let cursor = SyncCursor {
            revision,
            ..SyncCursor::default()
        };
        self.store.apply_sync(Vec::new(), cursor.clone()).await?;
        Ok(cursor)
    }

    /// How long to wait after `error`, or why to stop.
    fn wait_after(&mut self, error: SyncError) -> Result<Duration, SyncExit> {
        let attempt = self.failures;
        self.failures = self.failures.saturating_add(1);
        let wait = match &error {
            SyncError::Api(ApiError::LoggedOut { reason }) => {
                info!(?reason, "sync stopped: logged out");
                return Err(SyncExit::LoggedOut(*reason));
            }
            SyncError::Api(ApiError::MustUpgrade) => {
                info!("sync stopped: the server requires a newer client");
                return Err(SyncExit::MustUpgrade);
            }
            SyncError::Api(ApiError::RateLimited(_)) => RATE_LIMIT_PAUSE.jittered(0),
            _ => SYNC_BACKOFF.jittered(attempt),
        };
        warn!(%error, ?wait, "sync step failed; backing off");
        Ok(wait)
    }

    fn report(&mut self, state: SyncState) {
        if self.state != Some(state) {
            self.state = Some(state);
            self.handler.set_state(state);
        }
    }
}

/// Resolves once `shutdown` is `true` or its sender is gone.
async fn stopped(shutdown: &mut watch::Receiver<bool>) {
    // An error means the sender is gone, which also means stop.
    let _ = shutdown.wait_for(|stop| *stop).await;
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use line_api::RateLimit;
    use line_api::fake::{ApiCall, FakeLineApi};
    use line_core::{
        ChatId, ContentMetadata, ContentType, DomainEvent, E2eeState, Message, MessageId, Mid,
        Timestamp,
    };
    use line_protocol::idl::{OpType, Operation, SyncCategories, SyncTriggerReason};
    use line_protocol::transport::TransportError;
    use tokio::time::Instant;

    use super::*;
    use crate::store::{FakeStore, StoreError, SyncChange};
    use crate::sync::{FakeEventSource, FakeSyncHandler, SyncBatch};

    fn user(n: u64) -> Mid {
        Mid::parse(&format!("u{n:032x}")).unwrap()
    }

    fn cursor(revision: i64) -> SyncCursor {
        SyncCursor {
            revision,
            ..SyncCursor::default()
        }
    }

    /// An incoming message at `revision`, whose message id is the revision.
    fn op(revision: i64) -> Operation {
        Operation {
            revision: Some(revision),
            created_time: Some(1_000 + revision),
            r#type: Some(OpType::RECEIVE_MESSAGE),
            ..Operation::default()
        }
    }

    fn decode(op: &Operation) -> Option<SyncChange> {
        let id = op.revision?;
        let at = Timestamp::from_millis(op.created_time?);
        let from = user(2);
        Some(SyncChange {
            at,
            event: DomainEvent::MessageUpserted(Message {
                id: MessageId::new(id).unwrap(),
                chat: ChatId::new(from.clone()).unwrap(),
                from,
                to: user(1),
                created_at: at,
                content_type: ContentType::Text,
                text: None,
                metadata: ContentMetadata::new(),
                rich: None,
                related: None,
                reactions: Vec::new(),
                read_count: None,
                e2ee: E2eeState::Plain,
                unsent: false,
                client_msg_id: None,
            }),
        })
    }

    fn batch(revisions: &[i64], to: i64, has_more: bool) -> SyncBatch {
        SyncBatch {
            operations: revisions.iter().copied().map(op).collect(),
            cursor: cursor(to),
            has_more,
            resync: None,
        }
    }

    fn idle(at: i64) -> SyncBatch {
        batch(&[], at, false)
    }

    fn offline() -> ApiError {
        ApiError::Transport(TransportError::Connection("offline".into()))
    }

    fn message_ids(events: &[DomainEvent]) -> Vec<i64> {
        events
            .iter()
            .map(|event| match event {
                DomainEvent::MessageUpserted(m) => m.id.get(),
                other => panic!("unexpected event {other:?}"),
            })
            .collect()
    }

    fn revisions(ops: &[Operation]) -> Vec<i64> {
        ops.iter().map(|op| op.revision.unwrap()).collect()
    }

    async fn stored_at(revision: i64) -> FakeStore {
        let store = FakeStore::new();
        store
            .apply_sync(Vec::new(), cursor(revision))
            .await
            .unwrap();
        store
    }

    /// Waits (in steps of 10 ms, virtual time on a paused clock) until `done` holds.
    async fn eventually(done: impl Fn() -> bool) {
        while !done() {
            sleep(Duration::from_millis(10)).await;
        }
    }

    /// Records when each poll starts.
    struct Timed<E> {
        inner: E,
        polls: Arc<Mutex<Vec<Instant>>>,
    }

    impl<E: EventSource> EventSource for Timed<E> {
        async fn next_batch(&mut self, cursor: &SyncCursor) -> Result<SyncBatch, ApiError> {
            self.polls.lock().unwrap().push(Instant::now());
            self.inner.next_batch(cursor).await
        }
    }

    type Running = (
        watch::Sender<bool>,
        tokio::task::JoinHandle<SyncExit>,
        Arc<Mutex<Vec<Instant>>>,
    );

    /// Spawns a loop over a timed `source`.
    fn spawn(
        source: FakeEventSource,
        store: FakeStore,
        handler: FakeSyncHandler,
        api: FakeLineApi,
    ) -> Running {
        let polls = Arc::new(Mutex::new(Vec::new()));
        let source = Timed {
            inner: source,
            polls: polls.clone(),
        };
        let (stop, shutdown) = watch::channel(false);
        let task = tokio::spawn(SyncLoop::new(source, store, handler, api).run(shutdown));
        (stop, task, polls)
    }

    fn gaps(polls: &Mutex<Vec<Instant>>) -> Vec<Duration> {
        polls
            .lock()
            .unwrap()
            .windows(2)
            .map(|pair| pair[1] - pair[0])
            .collect()
    }

    #[tokio::test]
    async fn bootstraps_applies_each_batch_once_and_resumes_from_the_stored_cursor() {
        let store = FakeStore::new();
        let api = FakeLineApi::new();
        api.script(|s| s.get_last_op_revision.push_back(Ok(100)));
        let handler = FakeSyncHandler::with_decoder(decode);
        let (source, feed) = FakeEventSource::new();
        feed.push(Ok(batch(&[101, 102], 102, true)));
        feed.push(Ok(batch(&[102, 103], 103, false))); // replays 102
        feed.push(Ok(idle(103)));
        let (stop, task, _) = spawn(source, store.clone(), handler.clone(), api.clone());
        eventually(|| feed.requested_cursors().len() == 4).await;
        stop.send_replace(true);
        assert_eq!(task.await.unwrap(), SyncExit::Shutdown);

        let log = handler.log();
        assert_eq!(log.resyncs, [Resync::Initial]);
        assert_eq!(revisions(&log.decoded), [101, 102, 102, 103]);
        // The replayed operation was stored once and published once.
        assert_eq!(message_ids(&log.published), [101, 102, 103]);
        assert_eq!(
            log.states,
            [
                SyncState::Connecting,
                SyncState::CatchingUp,
                SyncState::Live,
                SyncState::Idle
            ]
        );
        assert_eq!(
            feed.requested_cursors(),
            [cursor(100), cursor(102), cursor(103), cursor(103)]
        );
        assert_eq!(store.cursor().await.unwrap(), cursor(103));
        assert_eq!(api.take_calls(), [ApiCall::GetLastOpRevision]);

        // A restart resumes from the stored cursor, without a second bootstrap.
        let handler = FakeSyncHandler::with_decoder(decode);
        let (source, feed) = FakeEventSource::new();
        feed.push(Ok(batch(&[104], 104, false)));
        let (stop, task, _) = spawn(source, store.clone(), handler.clone(), api.clone());
        eventually(|| feed.requested_cursors().len() == 2).await;
        stop.send_replace(true);
        assert_eq!(task.await.unwrap(), SyncExit::Shutdown);
        assert_eq!(feed.requested_cursors(), [cursor(103), cursor(104)]);
        let log = handler.log();
        assert_eq!(message_ids(&log.published), [104]);
        assert!(log.resyncs.is_empty());
        assert!(api.take_calls().is_empty());
    }

    #[tokio::test]
    async fn a_fresh_account_without_a_last_revision_polls_from_zero() {
        let api = FakeLineApi::new();
        api.script(|s| s.get_last_op_revision.push_back(Ok(0)));
        let handler = FakeSyncHandler::new();
        let (source, feed) = FakeEventSource::new();
        let (stop, task, _) = spawn(source, FakeStore::new(), handler.clone(), api);
        eventually(|| feed.requested_cursors().len() == 1).await;
        stop.send_replace(true);
        assert_eq!(task.await.unwrap(), SyncExit::Shutdown);
        assert_eq!(feed.requested_cursors(), [SyncCursor::default()]);
        assert!(handler.log().resyncs.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn resyncs_run_before_their_cursor_is_stored_and_partial_syncs_are_sent_back() {
        let store = stored_at(100).await;
        let handler = FakeSyncHandler::new();
        handler.fail_resync(SyncError::Api(offline()));
        let (source, feed) = FakeEventSource::new();
        let full = SyncBatch {
            resync: Some(Resync::Full {
                reasons: [SyncTriggerReason::REVISION_GAP_TOO_LARGE_SERVER].into(),
            }),
            ..idle(499)
        };
        let partial = SyncCursor {
            partial_full_syncs: [(3, 42)].into(),
            ..cursor(499)
        };
        feed.push(Ok(full.clone())); // the resync fails: nothing is stored
        feed.push(Ok(full.clone()));
        feed.push(Ok(SyncBatch {
            cursor: partial.clone(),
            resync: Some(Resync::Partial {
                categories: [(SyncCategories(3), 42)].into(),
            }),
            ..SyncBatch::default()
        }));
        let (stop, task, _) = spawn(source, store.clone(), handler.clone(), FakeLineApi::new());
        eventually(|| feed.requested_cursors().len() == 4).await;
        stop.send_replace(true);
        assert_eq!(task.await.unwrap(), SyncExit::Shutdown);

        assert_eq!(
            feed.requested_cursors(),
            [cursor(100), cursor(100), cursor(499), partial.clone()]
        );
        assert_eq!(store.cursor().await.unwrap(), partial);
        let resyncs = handler.log().resyncs;
        assert_eq!(resyncs.len(), 3);
        assert_eq!(
            resyncs[..2],
            [full.resync.clone().unwrap(), full.resync.unwrap()]
        );
        assert!(matches!(resyncs[2], Resync::Partial { .. }));
        // The stored partial full sync goes back to the server with the next poll.
        assert_eq!(
            partial.to_request(1).last_partial_full_syncs,
            Some([(3, 42)].into())
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_decode_stores_nothing_and_polls_the_same_cursor_again() {
        let store = stored_at(100).await;
        let handler = FakeSyncHandler::with_decoder(decode);
        handler.fail_decode(SyncError::Store(StoreError::Backend("disk full".into())));
        let (source, feed) = FakeEventSource::new();
        feed.push(Ok(batch(&[101], 101, false)));
        feed.push(Ok(batch(&[101], 101, false)));
        let (stop, task, _) = spawn(source, store.clone(), handler.clone(), FakeLineApi::new());
        eventually(|| feed.requested_cursors().len() == 3).await;
        stop.send_replace(true);
        assert_eq!(task.await.unwrap(), SyncExit::Shutdown);

        assert_eq!(
            feed.requested_cursors(),
            [cursor(100), cursor(100), cursor(101)]
        );
        let log = handler.log();
        assert_eq!(revisions(&log.decoded), [101, 101]);
        assert_eq!(message_ids(&log.published), [101]);
        assert_eq!(store.cursor().await.unwrap(), cursor(101));
    }

    #[tokio::test(start_paused = true)]
    async fn an_error_storm_backs_off_exponentially_and_a_success_resets_it() {
        let (source, feed) = FakeEventSource::new();
        for _ in 0..12 {
            feed.push(Err(offline()));
        }
        feed.push(Ok(idle(100)));
        feed.push(Err(offline()));
        let handler = FakeSyncHandler::new();
        let (stop, task, polls) = spawn(
            source,
            stored_at(100).await,
            handler.clone(),
            FakeLineApi::new(),
        );
        eventually(|| polls.lock().unwrap().len() == 15).await;
        stop.send_replace(true);
        assert_eq!(task.await.unwrap(), SyncExit::Shutdown);

        // 1.5 s × 2ⁿ, capped at 60 s, ±20 %; the timer rounds up to the millisecond.
        let within = |gap: Duration, attempt: i32| {
            let base = (1.5 * 2f64.powi(attempt)).min(60.0);
            let secs = gap.as_secs_f64();
            assert!(
                (base * 0.8..=base * 1.2 + 0.002).contains(&secs),
                "attempt {attempt}: waited {secs} s"
            );
        };
        let gaps = gaps(&polls);
        for (attempt, gap) in gaps[..12].iter().enumerate() {
            within(*gap, attempt as i32);
        }
        // After a success the next poll is immediate, and the next error starts over.
        assert_eq!(gaps[12], Duration::ZERO);
        within(gaps[13], 0);

        let states = handler.log().states;
        let offline: Vec<u32> = states
            .iter()
            .filter_map(|state| match state {
                SyncState::Offline { retry_in_secs } => *retry_in_secs,
                _ => None,
            })
            .collect();
        // Equal consecutive states are reported once, so there may be fewer than 13.
        assert!(!offline.is_empty());
        assert!(offline.iter().all(|&secs| (1..=72).contains(&secs)));
        assert!(states.contains(&SyncState::Live));
        assert_eq!(states.last(), Some(&SyncState::Idle));
    }

    #[tokio::test(start_paused = true)]
    async fn a_rate_limit_pauses_for_minutes() {
        let (source, feed) = FakeEventSource::new();
        feed.push(Err(ApiError::RateLimited(RateLimit::Http { status: 429 })));
        feed.push(Ok(idle(100)));
        let (stop, task, polls) = spawn(
            source,
            stored_at(100).await,
            FakeSyncHandler::new(),
            FakeLineApi::new(),
        );
        eventually(|| polls.lock().unwrap().len() == 3).await;
        stop.send_replace(true);
        assert_eq!(task.await.unwrap(), SyncExit::Shutdown);
        let gaps = gaps(&polls);
        assert!(
            (240.0..=360.002).contains(&gaps[0].as_secs_f64()),
            "{:?}",
            gaps[0]
        );
        assert_eq!(gaps[1], Duration::ZERO);
    }

    #[tokio::test]
    async fn logout_and_must_upgrade_end_the_loop_without_another_poll() {
        for (error, exit) in [
            (
                ApiError::LoggedOut {
                    reason: LogoutReason::DivestedByOtherDevice,
                },
                SyncExit::LoggedOut(LogoutReason::DivestedByOtherDevice),
            ),
            (ApiError::MustUpgrade, SyncExit::MustUpgrade),
        ] {
            let (source, feed) = FakeEventSource::new();
            feed.push(Err(error));
            feed.push(Ok(idle(100)));
            let handler = FakeSyncHandler::new();
            let (_stop, task, _) = spawn(
                source,
                stored_at(100).await,
                handler.clone(),
                FakeLineApi::new(),
            );
            assert_eq!(task.await.unwrap(), exit);
            assert_eq!(feed.requested_cursors().len(), 1);
            assert_eq!(
                handler.log().states,
                [SyncState::Connecting, SyncState::Idle]
            );
        }
    }

    #[tokio::test]
    async fn shutdown_ends_a_held_poll_and_a_back_off() {
        // A poll that never answers.
        let (source, feed) = FakeEventSource::new();
        let (stop, task, _) = spawn(
            source,
            stored_at(100).await,
            FakeSyncHandler::new(),
            FakeLineApi::new(),
        );
        eventually(|| feed.requested_cursors().len() == 1).await;
        stop.send_replace(true);
        assert_eq!(task.await.unwrap(), SyncExit::Shutdown);

        // A back-off, and the sender dropped rather than set.
        let (source, feed) = FakeEventSource::new();
        feed.push(Err(offline()));
        let handler = FakeSyncHandler::new();
        let (stop, task, _) = spawn(
            source,
            stored_at(100).await,
            handler.clone(),
            FakeLineApi::new(),
        );
        handler
            .wait_until(|log| matches!(log.states.last(), Some(SyncState::Offline { .. })))
            .await;
        drop(stop);
        assert_eq!(task.await.unwrap(), SyncExit::Shutdown);
        assert_eq!(feed.requested_cursors().len(), 1);
    }
}
