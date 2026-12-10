//! The per-chat cache of `determineMediaMessageFlow` answers (`e2ee.md` §10.1).

use std::collections::{BTreeMap, HashMap};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use line_core::{ChatId, ContentType};
use line_protocol::idl::{DetermineMediaMessageFlowResponse, MediaMessageFlow};
use tokio::time::Instant;

use crate::send::MediaFlow;

/// How long a flow answer is kept when it carries no positive `cacheTtlMillis`.
/// **[INFERENCE]**: no reference names a default.
pub const DEFAULT_FLOW_TTL: Duration = Duration::from_secs(60 * 60);

/// Flow answers by chat, each kept for its `cacheTtlMillis` on the tokio clock.
#[derive(Debug, Default)]
pub(super) struct FlowCache {
    chats: Mutex<HashMap<ChatId, Entry>>,
}

#[derive(Debug)]
struct Entry {
    /// `flowMap` by content type: `V2` is [`MediaFlow::Sealed`], anything else plain.
    flows: BTreeMap<i32, MediaFlow>,
    fetched: Instant,
    ttl: Duration,
}

impl Entry {
    /// A content type missing from `flowMap` goes the plain way.
    fn flow(&self, content_type: ContentType) -> MediaFlow {
        self.flows
            .get(&content_type.to_i32())
            .copied()
            .unwrap_or(MediaFlow::Plain)
    }
}

impl FlowCache {
    /// The cached flow of `content_type` in `chat`, unless missing or expired.
    pub(super) fn get(&self, chat: &ChatId, content_type: ContentType) -> Option<MediaFlow> {
        let chats = self.lock();
        let entry = chats.get(chat)?;
        (entry.fetched.elapsed() < entry.ttl).then(|| entry.flow(content_type))
    }

    /// Caches `response` for `chat` and returns the flow of `content_type` in it.
    pub(super) fn insert(
        &self,
        chat: &ChatId,
        response: &DetermineMediaMessageFlowResponse,
        content_type: ContentType,
    ) -> MediaFlow {
        let flows = response
            .flow_map
            .iter()
            .flatten()
            .map(|(content_type, flow)| {
                let flow = if *flow == MediaMessageFlow::V2 {
                    MediaFlow::Sealed
                } else {
                    MediaFlow::Plain
                };
                (content_type.0, flow)
            })
            .collect();
        let ttl = match response.cache_ttl_millis {
            Some(millis) if millis > 0 => Duration::from_millis(millis.unsigned_abs()),
            _ => DEFAULT_FLOW_TTL,
        };
        let entry = Entry {
            flows,
            fetched: Instant::now(),
            ttl,
        };
        let flow = entry.flow(content_type);
        self.lock().insert(chat.clone(), entry);
        flow
    }

    /// Drops the answer of `chat` (error 122 `REFRESH_MEDIA_FLOW`).
    pub(super) fn forget(&self, chat: &ChatId) {
        self.lock().remove(chat);
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<ChatId, Entry>> {
        // Every update is a single insert or remove, so a poisoned map is still consistent.
        self.chats.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
