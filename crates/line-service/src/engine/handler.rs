//! [`EngineSyncHandler`]: the engine's [`SyncHandler`]. It decodes operations, runs resyncs,
//! publishes stored changes as events with the chat-list rows they touch, and reports the
//! sync state.

use std::sync::Weak;

use line_core::{AppEvent, ChatId, DomainEvent, SessionState, SyncState};
use line_protocol::idl::{OpType, Operation};
use tokio::sync::broadcast;
use tracing::warn;

use super::Inner;
use super::runtime::{Api, Picker, Pipeline};
use crate::resync::Resyncer;
use crate::store::{ChatRepo, SqlStore, SyncChange};
use crate::sync::{OperationDecoder, Resync, SyncError, SyncHandler};

pub(crate) struct EngineSyncHandler {
    pub(crate) decoder: OperationDecoder<Api, SqlStore, Pipeline>,
    pub(crate) resyncer: Resyncer<Api, SqlStore, Pipeline>,
    pub(crate) store: SqlStore,
    pub(crate) picker: Picker,
    pub(crate) engine: Weak<Inner>,
    pub(crate) events: broadcast::Sender<AppEvent>,
}

/// The chat whose list row `event` may change.
fn affected(event: &DomainEvent) -> Option<ChatId> {
    match event {
        DomainEvent::MessageUpserted(message) => Some(message.chat.clone()),
        DomainEvent::MessageUnsent { chat, .. }
        | DomainEvent::ReactionChanged { chat, .. }
        | DomainEvent::Membership { chat, .. }
        | DomainEvent::MissedCall { chat, .. } => Some(chat.clone()),
        DomainEvent::Read(marker) => Some(marker.chat.clone()),
        DomainEvent::ChatUpdated(chat) => Some(chat.id.clone()),
        DomainEvent::ContactUpdated(contact) => ChatId::new(contact.mid.clone()).ok(),
        DomainEvent::ProfileUpdated(_)
        | DomainEvent::ChatRemoved { .. }
        | DomainEvent::KeyChanged { .. }
        | DomainEvent::OwnKeyChanged => None,
    }
}

impl EngineSyncHandler {
    fn emit(&self, event: AppEvent) {
        // Nobody listening is fine: the state is stored and in the next snapshot.
        let _ = self.events.send(event);
    }
}

impl SyncHandler for EngineSyncHandler {
    async fn decode(&mut self, operations: Vec<Operation>) -> Result<Vec<SyncChange>, SyncError> {
        if operations
            .iter()
            .any(|op| op.r#type == Some(OpType::NOTIFIED_UPDATE_PURCHASES))
        {
            self.picker.refresh();
        }
        self.decoder.decode(operations).await
    }

    async fn resync(&mut self, resync: &Resync) -> Result<(), SyncError> {
        let events = self.resyncer.run(resync).await?;
        self.publish(events).await;
        Ok(())
    }

    async fn publish(&mut self, events: Vec<DomainEvent>) {
        let mut chats: Vec<ChatId> = Vec::new();
        for event in events {
            if let Some(chat) = affected(&event)
                && !chats.contains(&chat)
            {
                chats.push(chat);
            }
            if let DomainEvent::ProfileUpdated(profile) = &event
                && let Some(inner) = self.engine.upgrade()
                && let SessionState::LoggedIn { me } = &mut inner.state().session
            {
                *me = profile.clone();
            }
            self.emit(AppEvent::Domain(event));
        }
        for chat in chats {
            match self.store.list_entry(&chat).await {
                Ok(Some(entry)) => self.emit(AppEvent::ChatListUpdated(entry)),
                Ok(None) => {}
                Err(error) => warn!(%error, "reading a chat-list row failed"),
            }
        }
    }

    fn set_state(&mut self, state: SyncState) {
        if let Some(inner) = self.engine.upgrade() {
            inner.state().sync = state;
        }
        self.emit(AppEvent::Sync(state));
    }
}
