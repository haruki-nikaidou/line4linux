//! History paging: pages from the store, backfilled from LINE when the store runs out.
//!
//! Research: `docs/src/prepare/line-api.md` §4.4 (`getRecentMessagesV2`,
//! `getPreviousMessagesV2WithRequest`), `docs/src/prepare/linux-platform.md` §6.2 (page size).
//! Contract: `docs/src/architecture/service.md` ("Initial sync and history").

use std::collections::HashMap;
use std::sync::{Mutex as SyncMutex, MutexGuard};

use line_api::{ApiError, MessageAnchor, TalkApi};
use line_core::{
    AppError, ChatId, HISTORY_PAGE_SIZE, HistoryCursor, HistoryPage, HistoryRequest, Mid,
};
use line_protocol::idl;
use tokio::sync::Mutex;

use crate::resync::store_wire;
use crate::store::Store;
use crate::sync::{ReceivePipeline, SyncError};

/// Loads history pages: the store first, LINE for what it lacks.
///
/// The first newest-page request of a chat fetches its recent messages; a page shorter than
/// asked is backfilled with older messages from LINE until LINE runs out. Fetched messages
/// are stored but emit no events, so old messages never notify. What LINE has left per chat
/// is kept in memory; concurrent loads of one chat may fetch twice, which the idempotent
/// upserts make harmless.
pub struct HistoryLoader<A, S, P> {
    me: Mid,
    api: A,
    store: S,
    pipeline: Mutex<P>,
    remote: SyncMutex<HashMap<ChatId, Remote>>,
}

/// What this process knows about a chat's history on LINE.
#[derive(Debug, Clone, Copy, Default)]
struct Remote {
    /// The newest page was fetched.
    recent_fetched: bool,
    /// LINE has nothing older than what is stored.
    exhausted: bool,
}

impl<A: TalkApi, S: Store, P: ReceivePipeline> HistoryLoader<A, S, P> {
    /// A loader for the account `me`; sealed messages are opened by `pipeline`.
    pub fn new(me: Mid, api: A, store: S, pipeline: P) -> Self {
        HistoryLoader {
            me,
            api,
            store,
            pipeline: Mutex::new(pipeline),
            remote: SyncMutex::new(HashMap::new()),
        }
    }

    /// One page of `request.chat`, oldest first; `request.limit == 0` means
    /// [`HISTORY_PAGE_SIZE`]. `older` is set while older messages may exist locally or on
    /// LINE, and `None` once both ran out.
    pub async fn load(&self, request: HistoryRequest) -> Result<HistoryPage, AppError> {
        let limit = match request.limit {
            0 => HISTORY_PAGE_SIZE,
            n => n,
        };
        let chat = &request.chat;

        if request.before.is_none() && !self.remote(chat).recent_fetched {
            let fetched = self.api.get_recent_messages(chat, limit).await;
            let exhausted = self.store_fetched(fetched, limit).await?;
            self.update(chat, |remote| {
                remote.recent_fetched = true;
                remote.exhausted |= exhausted;
            });
        }

        let mut page = self.store.history(&request).await?;

        if page.messages.len() < usize::from(limit)
            && !self.remote(chat).exhausted
            && let Some(anchor) = page
                .messages
                .first()
                .map(HistoryCursor::before)
                .or(request.before)
        {
            // [INFERENCE] `createdTime` stands in for `deliveredTime` (service.md).
            let anchor = MessageAnchor {
                delivered_at: anchor.created_at,
                id: anchor.id,
            };
            let fetched = self.api.get_previous_messages(chat, anchor, limit).await;
            if self.store_fetched(fetched, limit).await? {
                self.update(chat, |remote| remote.exhausted = true);
            }
            page = self.store.history(&request).await?;
        }

        if page.older.is_none()
            && !self.remote(chat).exhausted
            && let Some(first) = page.messages.first()
        {
            page.older = Some(HistoryCursor::before(first));
        }
        Ok(page)
    }

    /// Stores a fetched page; `true` when LINE has nothing beyond it (a page shorter than
    /// `limit`, or `NotFound`).
    async fn store_fetched(
        &self,
        fetched: Result<Vec<idl::Message>, ApiError>,
        limit: u16,
    ) -> Result<bool, AppError> {
        let wires = match fetched {
            Ok(wires) => wires,
            Err(ApiError::NotFound { .. }) => return Ok(true),
            Err(error) => return Err(error.into()),
        };
        let short = wires.len() < usize::from(limit);
        let mut pipeline = self.pipeline.lock().await;
        store_wire(&self.me, &self.store, &mut *pipeline, wires)
            .await
            .map_err(|error| match error {
                SyncError::Api(error) => AppError::from(error),
                SyncError::Store(error) => AppError::from(error),
            })?;
        Ok(short)
    }

    fn remote(&self, chat: &ChatId) -> Remote {
        self.lock().get(chat).copied().unwrap_or_default()
    }

    fn update(&self, chat: &ChatId, edit: impl FnOnce(&mut Remote)) {
        edit(self.lock().entry(chat.clone()).or_default());
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<ChatId, Remote>> {
        self.remote
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    //! Paging against `FakeLineApi` and `FakeStore`, with synthetic mids and ids.

    use line_api::fake::{ApiCall, FakeLineApi};
    use line_core::{ContentMetadata, DecryptFailure, E2eeState, MessageId, Timestamp};

    use super::*;
    use crate::store::FakeStore;
    use crate::sync::Opened;

    const AT: i64 = 1_700_000_000_000;

    fn u(n: u8) -> Mid {
        Mid::parse(&format!("u{n:032x}")).unwrap()
    }

    fn me() -> Mid {
        u(0xee)
    }

    fn chat() -> ChatId {
        ChatId::new(u(1)).unwrap()
    }

    fn wire(n: i64) -> idl::Message {
        idl::Message {
            from: Some(u(1).to_string()),
            to: Some(me().to_string()),
            id: Some(n.to_string()),
            created_time: Some(AT + n),
            text: Some("こんにちは".into()),
            content_type: Some(idl::ContentType::NONE),
            ..idl::Message::default()
        }
    }

    struct Pipeline;

    impl ReceivePipeline for Pipeline {
        async fn open(&mut self, _: &idl::Message) -> Result<Option<Opened>, SyncError> {
            Ok(Some(Opened {
                e2ee: E2eeState::CannotDecrypt {
                    reason: DecryptFailure::UnknownKeyId,
                },
                text: None,
                metadata: ContentMetadata::new(),
            }))
        }
    }

    fn ids(page: &HistoryPage) -> Vec<i64> {
        page.messages.iter().map(|m| m.id.get()).collect()
    }

    fn cursor(n: i64) -> HistoryCursor {
        HistoryCursor {
            created_at: Timestamp::from_millis(AT + n),
            id: MessageId::new(n).unwrap(),
        }
    }

    /// Opening a chat fetches its recent messages once; scrolling back fetches older ones
    /// before the oldest shown; a short page from LINE ends the history.
    #[tokio::test]
    async fn pages_backfill_from_line_until_it_runs_out() {
        let api = FakeLineApi::new();
        let loader = HistoryLoader::new(me(), api.clone(), FakeStore::new(), Pipeline);
        api.script(|s| {
            s.get_recent_messages
                .push_back(Ok((7..=9).rev().map(wire).collect()));
            s.get_previous_messages
                .push_back(Ok((4..=6).rev().map(wire).collect()));
            s.get_previous_messages.push_back(Ok(vec![wire(3)]));
        });
        let request = |before| HistoryRequest {
            chat: chat(),
            before,
            limit: 3,
        };

        let newest = loader.load(request(None)).await.unwrap();
        assert_eq!(ids(&newest), [7, 8, 9]);
        assert_eq!(newest.older, Some(cursor(7)));
        assert_eq!(
            api.take_calls(),
            [ApiCall::GetRecentMessages {
                chat: chat(),
                count: 3
            }]
        );

        // Reopening the chat reads the store only.
        loader.load(request(None)).await.unwrap();
        assert_eq!(api.take_calls(), []);

        let older = loader.load(request(newest.older)).await.unwrap();
        assert_eq!(ids(&older), [4, 5, 6]);
        assert_eq!(older.older, Some(cursor(4)));
        assert_eq!(
            api.take_calls(),
            [ApiCall::GetPreviousMessages {
                chat: chat(),
                before: MessageAnchor {
                    delivered_at: Timestamp::from_millis(AT + 7),
                    id: MessageId::new(7).unwrap(),
                },
                count: 3,
            }]
        );

        let oldest = loader.load(request(older.older)).await.unwrap();
        assert_eq!(ids(&oldest), [3]);
        assert_eq!(oldest.older, None);
        assert_eq!(
            api.take_calls(),
            [ApiCall::GetPreviousMessages {
                chat: chat(),
                before: MessageAnchor {
                    delivered_at: Timestamp::from_millis(AT + 4),
                    id: MessageId::new(4).unwrap(),
                },
                count: 3,
            }]
        );

        // The beginning is known: nothing more is asked of LINE.
        let empty = loader.load(request(Some(cursor(3)))).await.unwrap();
        assert!(empty.messages.is_empty());
        assert_eq!(empty.older, None);
        assert_eq!(api.take_calls(), []);
    }

    /// A chat LINE does not know has only its local history.
    #[tokio::test]
    async fn a_chat_line_does_not_know_ends_at_the_local_history() {
        let api = FakeLineApi::new();
        let loader = HistoryLoader::new(me(), api.clone(), FakeStore::new(), Pipeline);
        api.script(|s| {
            s.get_recent_messages.push_back(Err(ApiError::NotFound {
                code: idl::ErrorCode::NOT_FOUND,
            }));
        });
        let page = loader
            .load(HistoryRequest {
                chat: chat(),
                before: None,
                limit: 0,
            })
            .await
            .unwrap();
        assert!(page.messages.is_empty());
        assert_eq!(page.older, None);
        assert_eq!(api.take_calls().len(), 1);
    }
}
