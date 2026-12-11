//! Event sync: where operations come from, the cursor that resumes them, and the task that
//! drives them into the store.
//!
//! Research: `docs/src/prepare/line-protocol.md` §5.1 (`sync`), §5.3 (revision bookkeeping),
//! §5.4 (what to persist), §5.6 (backoff), §9.3 (one `EventSource` task per account, the
//! only writer of the cursor). [`LongPollSource`] (long-poll `/SYNC4` over
//! [`TalkApi::sync`]) is the first [`EventSource`]; HTTP/2 push fits the same trait later.
//! [`SyncLoop`] is that task: it applies each batch through a [`SyncHandler`] (the engine) and
//! [`SyncRepo::apply_sync`](crate::SyncRepo::apply_sync). [`OperationDecoder`] is the
//! `OpType` mapping the engine's [`SyncHandler::decode`] runs, handing sealed messages to a
//! [`ReceivePipeline`]. [`FakeEventSource`] and [`FakeSyncHandler`] are the in-memory fakes.
//!
//! Errors are `line-api`'s [`ApiError`] unchanged: it already carries everything the sync
//! loop needs (the logout reason for `SessionState::Kicked`, the rate-limit signal, must
//! upgrade, retry classes), and the engine handles it with the same table as every other
//! call (`docs/src/architecture/api.md`). [`SyncError`] adds the store's errors.

// `pub(crate)` for `decode::wire_message`, which stores messages fetched outside sync.
pub(crate) mod decode;
pub mod fake;
mod task;

use std::collections::{BTreeMap, BTreeSet};

use line_api::{ApiError, Retry, TalkApi};
use line_core::{DomainEvent, SyncState};
use line_protocol::idl::{Operation, SyncCategories, SyncRequest, SyncResponse, SyncTriggerReason};

use crate::store::{StoreError, SyncChange};

pub use decode::{Opened, OperationDecoder, ReceivePipeline, SentEchoes, is_sealed};
pub use fake::{FakeEventFeed, FakeEventSource, FakeSyncHandler, SyncLog, feed_dropped};
pub use task::{RATE_LIMIT_PAUSE, SYNC_BACKOFF, SyncExit, SyncLoop};

/// Operations asked for per `sync` call (`SyncRequest.count`, `line-protocol.md` §5.3).
pub const SYNC_BATCH_COUNT: i32 = 100;

/// Where sync resumes: the revisions sent in the next `SyncRequest` (§5.3, §5.4).
///
/// All zero for a fresh account. The engine persists it in the same transaction as the
/// changes of the batch that produced it (`SyncRepo::apply_sync`), exactly as received.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct SyncCursor {
    /// `lastRevision` (a.k.a. localRev).
    pub revision: i64,
    /// `lastGlobalRevision`.
    pub global_revision: i64,
    /// `lastIndividualRevision`.
    pub individual_revision: i64,
    /// `lastPartialFullSyncs` (category → revision) **[UNVERIFIED]**, §5.3.
    pub partial_full_syncs: BTreeMap<i32, i64>,
}

impl SyncCursor {
    /// The `SyncRequest` that resumes from this cursor. Empty maps are left out.
    pub fn to_request(&self, count: i32) -> SyncRequest {
        SyncRequest {
            last_revision: Some(self.revision),
            count: Some(count),
            last_global_revision: Some(self.global_revision),
            last_individual_revision: Some(self.individual_revision),
            full_sync_request_reason: None,
            last_partial_full_syncs: (!self.partial_full_syncs.is_empty())
                .then(|| self.partial_full_syncs.clone()),
        }
    }
}

/// Local state has to be rebuilt before sync continues (§5.3, §5.5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resync {
    /// A fresh account: no cursor yet. [`SyncLoop`] asks for this once, after
    /// `getLastOpRevision` and before it stores that revision, so nothing between the two is
    /// lost (§5.3 "Bootstrap"). Rebuild as for [`Resync::Full`].
    Initial,
    /// `fullSyncResponse`: rebuild contacts, chats and the profile, then fetch recent
    /// history.
    Full {
        /// `reasons`.
        reasons: BTreeSet<SyncTriggerReason>,
    },
    /// `partialFullSyncResponse`: rebuild these categories.
    Partial {
        /// `targetCategories` (category → revision).
        categories: BTreeMap<SyncCategories, i64>,
    },
}

/// One answer of the event source: operations in server order plus the cursor to persist
/// once they (and the resync, if any) are applied.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SyncBatch {
    /// The operations, in the order the server sent them. May be empty (idle long-poll).
    pub operations: Vec<Operation>,
    /// The cursor after this batch.
    pub cursor: SyncCursor,
    /// More operations are waiting: ask again without delay.
    pub has_more: bool,
    /// The server asked for a full or partial resync.
    pub resync: Option<Resync>,
}

impl SyncBatch {
    /// Builds the batch for a `sync` response, advancing `previous` by the rules of §5.3:
    ///
    /// - operations: `revision = max(revision, op.revision)`; `globalEvents.lastRevision`
    ///   and `individualEvents.lastRevision` replace theirs;
    /// - full sync: `revision = nextRevision - 1`, which replays at most one operation
    ///   (the "divergence" note; applying is idempotent);
    /// - partial full sync: `targetCategories` are merged into `partial_full_syncs`;
    /// - a missing or non-positive revision never changes the cursor.
    pub fn from_response(previous: &SyncCursor, response: SyncResponse) -> SyncBatch {
        let mut batch = SyncBatch {
            cursor: previous.clone(),
            ..SyncBatch::default()
        };
        let cursor = &mut batch.cursor;
        if let Some(ops) = response.operation_response {
            let operations = ops.operations.unwrap_or_default();
            if let Some(max) = operations.iter().filter_map(|op| op.revision).max()
                && max > cursor.revision
            {
                cursor.revision = max;
            }
            if let Some(rev) = ops.global_events.and_then(|g| g.last_revision)
                && rev > 0
            {
                cursor.global_revision = rev;
            }
            if let Some(rev) = ops.individual_events.and_then(|i| i.last_revision)
                && rev > 0
            {
                cursor.individual_revision = rev;
            }
            batch.operations = operations;
            batch.has_more = ops.has_more_ops.unwrap_or(false);
        } else if let Some(full) = response.full_sync_response {
            if let Some(next) = full.next_revision
                && next > 0
            {
                cursor.revision = next - 1;
            }
            batch.resync = Some(Resync::Full {
                reasons: full.reasons.unwrap_or_default(),
            });
        } else if let Some(partial) = response.partial_full_sync_response {
            let categories = partial.target_categories.unwrap_or_default();
            for (category, rev) in &categories {
                if *rev > 0 {
                    cursor.partial_full_syncs.insert(category.0, *rev);
                }
            }
            batch.resync = Some(Resync::Partial { categories });
        }
        batch
    }
}

/// A stream of operation batches (§9.3).
///
/// Contract:
///
/// - One source per account, driven by one task, which is the only writer of the cursor.
/// - [`next_batch`](EventSource::next_batch) waits (long-poll) until the server has
///   operations after `cursor`, or returns an empty batch with an unchanged cursor when an
///   idle poll ends (HTTP 408/410, [`Retry::PollAgain`]); the caller polls again at once.
/// - It never persists anything: the caller applies the batch and stores
///   [`SyncBatch::cursor`] in one transaction, then passes that cursor to the next call.
/// - Cancel-safe: dropping the future loses nothing, since the cursor only advances when the
///   caller stores it.
/// - It does not retry. Errors are [`ApiError`]s and the caller acts on their class
///   ([`SyncLoop`]): stop on `LoggedOut` (→ `SessionState::Kicked`) and `MustUpgrade`; pause
///   for minutes on `RateLimited`; back off with jitter on everything else (§5.6, hard rule
///   5). A source over `line-api` has already refreshed the token and replayed once on 119.
pub trait EventSource: Send {
    /// The next batch after `cursor`.
    fn next_batch(
        &mut self,
        cursor: &SyncCursor,
    ) -> impl Future<Output = Result<SyncBatch, ApiError>> + Send;
}

/// Why a step of the sync loop failed: a LINE call or the store.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SyncError {
    /// A LINE call failed; the loop acts on its class (see [`SyncLoop`]).
    #[error(transparent)]
    Api(#[from] ApiError),
    /// Reading or writing the store failed; the loop backs off.
    #[error(transparent)]
    Store(#[from] StoreError),
}

/// What [`SyncLoop`] needs from the rest of the engine around the store.
///
/// The engine implements it; [`FakeSyncHandler`] records what it is handed. The loop calls
/// one method at a time, from its own task.
pub trait SyncHandler: Send {
    /// Turns operations (in server order) into the changes to persist: the `OpType` mapping
    /// and the E2EE receive pipeline. Operations that change nothing map to nothing. An error
    /// fails the whole batch: nothing is stored, and after the back-off the loop polls the
    /// same cursor again, so the operations come back.
    fn decode(
        &mut self,
        operations: Vec<Operation>,
    ) -> impl Future<Output = Result<Vec<SyncChange>, SyncError>> + Send;

    /// Rebuilds local state for `resync`. It runs before the cursor that follows it is
    /// stored; an error leaves the stored cursor where it was, so the server asks again.
    fn resync(&mut self, resync: &Resync) -> impl Future<Output = Result<(), SyncError>> + Send;

    /// The events that changed stored state, in order, once they are persisted (replays are
    /// already dropped by `apply_sync`).
    fn publish(&mut self, events: Vec<DomainEvent>) -> impl Future<Output = ()> + Send;

    /// The sync state changed.
    fn set_state(&mut self, state: SyncState);
}

/// Long-poll sync over [`TalkApi::sync`] (`/SYNC4`, `line-protocol.md` §5.1): one call per
/// batch, requesting [`SYNC_BATCH_COUNT`] operations after the cursor.
#[derive(Debug, Clone)]
pub struct LongPollSource<T> {
    api: T,
}

impl<T: TalkApi> LongPollSource<T> {
    /// A source over `api`.
    pub fn new(api: T) -> Self {
        LongPollSource { api }
    }
}

impl<T: TalkApi> EventSource for LongPollSource<T> {
    async fn next_batch(&mut self, cursor: &SyncCursor) -> Result<SyncBatch, ApiError> {
        match self.api.sync(cursor.to_request(SYNC_BATCH_COUNT)).await {
            Ok(Some(response)) => Ok(SyncBatch::from_response(cursor, response)),
            Ok(None) | Err(ApiError::Retryable(Retry::PollAgain)) => Ok(SyncBatch {
                cursor: cursor.clone(),
                ..SyncBatch::default()
            }),
            Err(err) => Err(err),
        }
    }
}
