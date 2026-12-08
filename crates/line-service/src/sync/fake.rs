//! In-memory [`EventSource`] fed by the test.

use std::sync::{Arc, Mutex, PoisonError};

use line_api::ApiError;
use line_protocol::transport::TransportError;
use tokio::sync::mpsc;

use super::{EventSource, SyncBatch, SyncCursor};

type Answer = Result<SyncBatch, ApiError>;

/// The error [`FakeEventSource`] returns once its feed is dropped and drained.
pub fn feed_dropped() -> ApiError {
    ApiError::Transport(TransportError::Connection(
        "FakeEventSource: feed dropped".into(),
    ))
}

/// An [`EventSource`] that answers with whatever its [`FakeEventFeed`] pushed, in order.
///
/// [`next_batch`](EventSource::next_batch) waits until an answer is pushed (like a
/// long-poll) and returns [`feed_dropped()`] (a `Transport` connection error, as
/// `line_api::fake::FakeLineApi` does for unscripted calls) once the feed is dropped and
/// drained. Every cursor it was asked with is recorded, so tests can check that the caller
/// resumes from the cursor it persisted.
#[derive(Debug)]
pub struct FakeEventSource {
    answers: mpsc::UnboundedReceiver<Answer>,
    requested: Arc<Mutex<Vec<SyncCursor>>>,
}

/// The test's end of a [`FakeEventSource`].
#[derive(Debug, Clone)]
pub struct FakeEventFeed {
    answers: mpsc::UnboundedSender<Answer>,
    requested: Arc<Mutex<Vec<SyncCursor>>>,
}

impl FakeEventSource {
    /// A source and the feed that drives it.
    pub fn new() -> (FakeEventSource, FakeEventFeed) {
        let (tx, rx) = mpsc::unbounded_channel();
        let requested = Arc::new(Mutex::new(Vec::new()));
        (
            FakeEventSource {
                answers: rx,
                requested: Arc::clone(&requested),
            },
            FakeEventFeed {
                answers: tx,
                requested,
            },
        )
    }
}

impl FakeEventFeed {
    /// Queues the next answer; `false` if the source is gone.
    pub fn push(&self, answer: Result<SyncBatch, ApiError>) -> bool {
        self.answers.send(answer).is_ok()
    }

    /// The cursors `next_batch` was called with, oldest first.
    pub fn requested_cursors(&self) -> Vec<SyncCursor> {
        self.requested
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl EventSource for FakeEventSource {
    async fn next_batch(&mut self, cursor: &SyncCursor) -> Result<SyncBatch, ApiError> {
        self.requested
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(cursor.clone());
        self.answers
            .recv()
            .await
            .unwrap_or_else(|| Err(feed_dropped()))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use line_api::fake::{ApiCall, FakeLineApi};
    use line_api::{LogoutReason, RateLimit, Retry};
    use line_protocol::idl::{
        FullSyncResponse, OpType, Operation, OperationResponse, PartialFullSyncResponse,
        SyncCategories, SyncResponse, SyncTriggerReason, TGlobalEvents, TIndividualEvents,
    };

    use super::*;
    use crate::sync::{LongPollSource, Resync, SYNC_BATCH_COUNT};

    fn op(revision: i64) -> Operation {
        Operation {
            revision: Some(revision),
            r#type: Some(OpType::RECEIVE_MESSAGE),
            ..Operation::default()
        }
    }

    fn cursor(revision: i64, global: i64, individual: i64) -> SyncCursor {
        SyncCursor {
            revision,
            global_revision: global,
            individual_revision: individual,
            partial_full_syncs: BTreeMap::new(),
        }
    }

    #[tokio::test]
    async fn answers_in_order_records_cursors_and_closes() {
        let (mut source, feed) = FakeEventSource::new();
        let first = SyncBatch {
            operations: vec![op(11), op(12)],
            cursor: cursor(12, 0, 0),
            has_more: true,
            resync: None,
        };
        assert!(feed.push(Ok(first.clone())));
        let offline = ApiError::Transport(TransportError::Connection("offline".into()));
        assert!(feed.push(Err(offline.clone())));

        let start = SyncCursor::default();
        assert_eq!(source.next_batch(&start).await, Ok(first.clone()));
        assert_eq!(source.next_batch(&first.cursor).await, Err(offline));
        assert_eq!(feed.requested_cursors(), vec![start, first.cursor.clone()]);

        drop(feed);
        assert_eq!(source.next_batch(&first.cursor).await, Err(feed_dropped()));
    }

    #[tokio::test]
    async fn long_poll_source_wraps_talk_api_sync() {
        let api = FakeLineApi::new();
        let operations = SyncResponse {
            operation_response: Some(OperationResponse {
                operations: Some(vec![op(41), op(42)]),
                ..OperationResponse::default()
            }),
            ..SyncResponse::default()
        };
        let kicked = ApiError::LoggedOut {
            reason: LogoutReason::DivestedByOtherDevice,
        };
        let limited = ApiError::RateLimited(RateLimit::Http { status: 429 });
        api.script(|s| {
            s.sync.push_back(Ok(None)); // idle 410
            s.sync.push_back(Err(ApiError::Retryable(Retry::PollAgain))); // 408
            s.sync.push_back(Ok(Some(operations)));
            s.sync.push_back(Err(limited.clone()));
            s.sync.push_back(Err(kicked.clone()));
        });
        let mut source = LongPollSource::new(api.clone());
        let start = cursor(40, 3, 4);

        for _ in 0..2 {
            let idle = source.next_batch(&start).await.unwrap();
            assert_eq!(idle.cursor, start);
            assert!(idle.operations.is_empty() && !idle.has_more && idle.resync.is_none());
        }
        let batch = source.next_batch(&start).await.unwrap();
        assert_eq!(batch.cursor, cursor(42, 3, 4));
        assert_eq!(batch.operations.len(), 2);
        // Everything else reaches the caller unchanged, with its class intact.
        assert_eq!(source.next_batch(&batch.cursor).await, Err(limited));
        assert_eq!(source.next_batch(&batch.cursor).await, Err(kicked));

        let requests: Vec<_> = api
            .take_calls()
            .into_iter()
            .map(|call| match call {
                ApiCall::Sync { request } => request,
                other => panic!("unexpected call {}", other.method()),
            })
            .collect();
        assert_eq!(requests.len(), 5);
        assert_eq!(requests[0], start.to_request(SYNC_BATCH_COUNT));
        assert_eq!(requests[3].last_revision, Some(42));
        assert_eq!(requests[3].last_global_revision, Some(3));
        assert_eq!(requests[3].count, Some(SYNC_BATCH_COUNT));
    }

    #[test]
    fn operations_advance_the_cursor_and_never_rewind_it() {
        let previous = cursor(100, 5, 7);
        let response = SyncResponse {
            operation_response: Some(OperationResponse {
                operations: Some(vec![op(103), op(101), op(102)]),
                has_more_ops: Some(true),
                global_events: Some(TGlobalEvents {
                    events: None,
                    last_revision: Some(9),
                }),
                individual_events: Some(TIndividualEvents {
                    events: None,
                    last_revision: Some(0),
                }),
            }),
            ..SyncResponse::default()
        };
        let batch = SyncBatch::from_response(&previous, response);
        assert_eq!(batch.cursor, cursor(103, 9, 7));
        assert_eq!(batch.operations.len(), 3);
        assert!(batch.has_more);
        assert_eq!(batch.resync, None);

        // Replayed (older) operations do not move the revision back.
        let replay = SyncResponse {
            operation_response: Some(OperationResponse {
                operations: Some(vec![op(99)]),
                ..OperationResponse::default()
            }),
            ..SyncResponse::default()
        };
        assert_eq!(
            SyncBatch::from_response(&batch.cursor, replay).cursor,
            batch.cursor
        );

        // An empty response (idle poll) keeps the cursor.
        let idle = SyncBatch::from_response(&batch.cursor, SyncResponse::default());
        assert_eq!(idle.cursor, batch.cursor);
        assert!(idle.operations.is_empty());
    }

    #[test]
    fn full_and_partial_resync() {
        let previous = cursor(100, 5, 7);
        let full = SyncResponse {
            full_sync_response: Some(FullSyncResponse {
                reasons: Some([SyncTriggerReason::REVISION_GAP_TOO_LARGE_SERVER].into()),
                next_revision: Some(500),
            }),
            ..SyncResponse::default()
        };
        let batch = SyncBatch::from_response(&previous, full);
        assert_eq!(batch.cursor, cursor(499, 5, 7));
        assert_eq!(
            batch.resync,
            Some(Resync::Full {
                reasons: [SyncTriggerReason::REVISION_GAP_TOO_LARGE_SERVER].into()
            })
        );

        let categories: BTreeMap<SyncCategories, i64> =
            [(SyncCategories(3), 42), (SyncCategories(4), 0)].into();
        let partial = SyncResponse {
            partial_full_sync_response: Some(PartialFullSyncResponse {
                target_categories: Some(categories.clone()),
            }),
            ..SyncResponse::default()
        };
        let batch = SyncBatch::from_response(&previous, partial);
        assert_eq!(batch.cursor.revision, 100);
        assert_eq!(batch.cursor.partial_full_syncs, BTreeMap::from([(3, 42)]));
        assert_eq!(batch.resync, Some(Resync::Partial { categories }));

        let request = batch.cursor.to_request(100);
        assert_eq!(request.last_revision, Some(100));
        assert_eq!(request.count, Some(100));
        assert_eq!(
            request.last_partial_full_syncs,
            Some(BTreeMap::from([(3, 42)]))
        );
        assert_eq!(previous.to_request(1).last_partial_full_syncs, None);
    }
}
