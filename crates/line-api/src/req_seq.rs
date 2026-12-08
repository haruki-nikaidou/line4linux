//! Request sequence numbers (`reqSeq` / `seq`) of mutating Talk RPCs.
//!
//! Research: docs/src/prepare/line-api.md §1.4 (a persistent monotonic counter; reusing a value
//! makes a request look like a retry of an earlier one), §4.4 (E2EE retries keep the same
//! `reqSeq`), §5.7 (the server echoes it in our own `SEND_MESSAGE` operation).

use std::sync::atomic::{AtomicI32, Ordering};

use async_trait::async_trait;

/// Issues request sequence numbers. Implemented by the engine on top of its database.
///
/// Contract for implementations:
/// - every value is persisted before `issue` returns it, so a restart never issues it again;
/// - values strictly increase and are never reused for another request;
/// - when the `i32` range is exhausted, `issue` fails instead of wrapping.
#[async_trait]
pub trait ReqSeqSource: Send + Sync {
    /// Why no value could be issued (for example a storage failure).
    type Error: std::error::Error + Send + Sync + 'static;

    /// Issues and persists the next value.
    async fn issue(&self) -> Result<i32, Self::Error>;
}

/// A request sequence number issued by a [`ReqSeqSource`]; the send methods of
/// [`TalkApi`](crate::TalkApi) take one.
///
/// Take a fresh one per request. The only allowed reuse is resending the **same** message after
/// an E2EE error that asks for re-encryption (`line-api.md` §4.4), which is why it is `Copy`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ReqSeq(i32);

impl ReqSeq {
    /// Issues the next value from `source`.
    pub async fn next<S: ReqSeqSource + ?Sized>(source: &S) -> Result<Self, S::Error> {
        source.issue().await.map(ReqSeq)
    }

    /// The wire value.
    pub const fn get(self) -> i32 {
        self.0
    }
}

/// An in-memory [`ReqSeqSource`] that persists nothing: for tests and fakes only.
#[derive(Debug)]
pub struct MemoryReqSeqSource {
    next: AtomicI32,
}

impl MemoryReqSeqSource {
    /// A source whose first value is `first`.
    pub const fn starting_at(first: i32) -> Self {
        Self {
            next: AtomicI32::new(first),
        }
    }
}

impl Default for MemoryReqSeqSource {
    /// Starts at 1.
    fn default() -> Self {
        Self::starting_at(1)
    }
}

/// The `i32` range of a [`MemoryReqSeqSource`] is used up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("request sequence numbers exhausted")]
pub struct ReqSeqExhausted;

#[async_trait]
impl ReqSeqSource for MemoryReqSeqSource {
    type Error = ReqSeqExhausted;

    async fn issue(&self) -> Result<i32, ReqSeqExhausted> {
        self.next
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |value| {
                value.checked_add(1)
            })
            .map_err(|_| ReqSeqExhausted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn values_increase_and_never_wrap() {
        let source = MemoryReqSeqSource::default();
        let first = ReqSeq::next(&source).await.unwrap();
        let second = ReqSeq::next(&source).await.unwrap();
        assert_eq!((first.get(), second.get()), (1, 2));
        assert!(second > first);

        let source = MemoryReqSeqSource::starting_at(i32::MAX - 1);
        assert_eq!(ReqSeq::next(&source).await.unwrap().get(), i32::MAX - 1);
        assert_eq!(ReqSeq::next(&source).await, Err(ReqSeqExhausted));
        assert_eq!(ReqSeq::next(&source).await, Err(ReqSeqExhausted));
    }
}
