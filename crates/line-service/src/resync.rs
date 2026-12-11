//! Initial and full sync: rebuilds our profile, contacts, chats and the chat list's recent
//! messages from LINE when the sync loop asks for a [`Resync`].
//!
//! Research: `docs/src/prepare/line-protocol.md` §5.3 (bootstrap, full and partial sync),
//! `docs/src/prepare/line-api.md` §4.2–§4.4 (`getAllContactIds`, `getContactsV2`,
//! `getAllChatMids`, `getChats`, `getMessageBoxes`, `getRecentMessagesV2`). Contract:
//! `docs/src/architecture/service.md` ("Initial sync and history").

use std::time::{SystemTime, UNIX_EPOCH};

use line_api::{ApiError, MessageAnchor, TalkApi};
use line_core::{
    ChatId, DomainEvent, HISTORY_PAGE_SIZE, Message, MessageId, Mid, ReadMarker, Timestamp,
};
use line_protocol::idl::{self, MessageBoxListRequest, SyncCategories};
use tokio::sync::Mutex;
use tracing::warn;

use crate::store::{MessageRepo, Store, Upsert};
use crate::sync::decode::wire_message;
use crate::sync::{ReceivePipeline, Resync, SyncError};

/// Mids or chats per `getContactsV2` / `getChats` call (`line-api.md` §4.2, §4.3).
pub const FETCH_CHUNK: usize = 100;

/// Message boxes per `getMessageBoxes` page.
pub const MESSAGE_BOX_PAGE: i32 = 100;

/// Most pages fetched per chat to count its unread messages: our own messages between the
/// unread ones can push them past the first page.
const UNREAD_PAGES: usize = 4;

/// Rebuilds local state from LINE for one [`Resync`].
///
/// `Initial`, `Full` and `Partial` with `SyncCategories::ALL` run every step, in order:
/// profile, contacts, chats, message boxes. Any other `Partial` runs the steps of its
/// categories (`PROFILE`, `CONTACT`, `GROUP`, `MESSAGE`) and ignores the rest. Local data
/// the server no longer lists is kept, and every step is idempotent, so a failed run is
/// simply run again.
pub struct Resyncer<A, S, P> {
    me: Mid,
    api: A,
    store: S,
    pipeline: Mutex<P>,
}

/// Which steps one run takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Steps {
    profile: bool,
    contacts: bool,
    chats: bool,
    messages: bool,
}

impl Steps {
    const ALL: Steps = Steps {
        profile: true,
        contacts: true,
        chats: true,
        messages: true,
    };

    fn of(resync: &Resync) -> Steps {
        match resync {
            Resync::Initial | Resync::Full { .. } => Steps::ALL,
            Resync::Partial { categories } if categories.contains_key(&SyncCategories::ALL) => {
                Steps::ALL
            }
            Resync::Partial { categories } => Steps {
                profile: categories.contains_key(&SyncCategories::PROFILE),
                contacts: categories.contains_key(&SyncCategories::CONTACT),
                chats: categories.contains_key(&SyncCategories::GROUP),
                messages: categories.contains_key(&SyncCategories::MESSAGE),
            },
        }
    }
}

impl<A: TalkApi, S: Store, P: ReceivePipeline> Resyncer<A, S, P> {
    /// A resyncer for the account `me`; sealed messages are opened by `pipeline`.
    pub fn new(me: Mid, api: A, store: S, pipeline: P) -> Self {
        Resyncer {
            me,
            api,
            store,
            pipeline: Mutex::new(pipeline),
        }
    }

    /// Runs the steps `resync` asks for and returns the events of what changed, in order;
    /// the caller publishes them. Refusals that will not change on a retry (`NotFound`,
    /// `InvalidRequest`, `NotCapable`) skip their call; any other error stops the run.
    pub async fn run(&self, resync: &Resync) -> Result<Vec<DomainEvent>, SyncError> {
        let steps = Steps::of(resync);
        let mut events = Vec::new();
        if steps.profile {
            self.profile(&mut events).await?;
        }
        if steps.contacts {
            self.contacts(&mut events).await?;
        }
        if steps.chats {
            self.chats(&mut events).await?;
        }
        if steps.messages {
            self.message_boxes(&mut events).await?;
        }
        Ok(events)
    }

    async fn profile(&self, events: &mut Vec<DomainEvent>) -> Result<(), SyncError> {
        let Some(profile) = settle(self.api.get_profile().await)? else {
            return Ok(());
        };
        if self.store.profile().await?.as_ref() != Some(&profile) {
            self.store.set_profile(profile.clone()).await?;
            events.push(DomainEvent::ProfileUpdated(profile));
        }
        Ok(())
    }

    async fn contacts(&self, events: &mut Vec<DomainEvent>) -> Result<(), SyncError> {
        let Some(mids) = settle(self.api.get_all_contact_ids().await)? else {
            return Ok(());
        };
        for chunk in mids.chunks(FETCH_CHUNK) {
            let Some(contacts) = settle(self.api.get_contacts(chunk).await)? else {
                continue;
            };
            for contact in contacts {
                if self.store.upsert_contact(contact.clone()).await?.changed() {
                    events.push(DomainEvent::ContactUpdated(contact));
                }
            }
        }
        Ok(())
    }

    async fn chats(&self, events: &mut Vec<DomainEvent>) -> Result<(), SyncError> {
        let Some(mids) = settle(self.api.get_all_chat_mids().await)? else {
            return Ok(());
        };
        let mut ids = mids.member;
        for invited in mids.invited {
            if !ids.contains(&invited) {
                ids.push(invited);
            }
        }
        for chunk in ids.chunks(FETCH_CHUNK) {
            let Some(chats) = settle(self.api.get_chats(chunk).await)? else {
                continue;
            };
            for chat in chats {
                if self.store.upsert_chat(chat.clone()).await?.changed() {
                    events.push(DomainEvent::ChatUpdated(chat));
                }
            }
        }
        Ok(())
    }

    async fn message_boxes(&self, events: &mut Vec<DomainEvent>) -> Result<(), SyncError> {
        let mut min_chat_id: Option<String> = None;
        loop {
            let request = MessageBoxListRequest {
                min_chat_id: min_chat_id.clone(),
                max_chat_id: None,
                active_only: Some(true),
                message_box_count_limit: Some(MESSAGE_BOX_PAGE),
                with_unread_count: Some(true),
                last_messages_per_message_box_count: Some(1),
                unread_only: Some(false),
                last_op_revision: None,
            };
            let Some(list) = settle(self.api.get_message_boxes(request).await)? else {
                return Ok(());
            };
            let boxes = list.message_boxes.unwrap_or_default();
            let last = boxes.last().and_then(|b| b.id.clone());
            for message_box in boxes {
                self.message_box(message_box, events).await?;
            }
            match last {
                Some(last)
                    if list.has_next == Some(true) && min_chat_id.as_ref() != Some(&last) =>
                {
                    min_chat_id = Some(last);
                }
                _ => return Ok(()),
            }
        }
    }

    /// Stores one box: its last message, our read marker and, when more than one message is
    /// unread, enough recent messages for the unread count (up to [`HISTORY_PAGE_SIZE`]).
    async fn message_box(
        &self,
        message_box: idl::ExtendedMessageBox,
        events: &mut Vec<DomainEvent>,
    ) -> Result<(), SyncError> {
        let Some(chat) = message_box
            .id
            .as_deref()
            .and_then(|id| ChatId::parse(id).ok())
        else {
            return Ok(());
        };
        let mut pipeline = self.pipeline.lock().await;
        let last = message_box.last_messages.unwrap_or_default();
        let stored = store_wire(&self.me, &self.store, &mut *pipeline, last).await?;
        push_upserted(events, stored);

        let last_seen = message_box.last_seen_message_id.unwrap_or(0);
        if last_seen > 0
            && let Ok(up_to) = MessageId::new(last_seen)
        {
            let marker = ReadMarker {
                chat: chat.clone(),
                reader: self.me.clone(),
                up_to,
            };
            if self.store.set_read_marker(marker.clone()).await? {
                events.push(DomainEvent::Read(marker));
            }
        }

        let unread = message_box.unread_count.unwrap_or(0);
        if unread > 1 {
            self.unread(&chat, unread, last_seen, &mut *pipeline, events)
                .await?;
        }
        Ok(())
    }

    /// Fetches the newest messages of `chat` until `min(unread, HISTORY_PAGE_SIZE)` messages
    /// from others after `last_seen` are stored, the history ends, or [`UNREAD_PAGES`] pages
    /// were read.
    async fn unread(
        &self,
        chat: &ChatId,
        unread: i64,
        last_seen: i64,
        pipeline: &mut P,
        events: &mut Vec<DomainEvent>,
    ) -> Result<(), SyncError> {
        let target = u16::try_from(unread)
            .unwrap_or(u16::MAX)
            .min(HISTORY_PAGE_SIZE);
        let Some(mut page) = settle(self.api.get_recent_messages(chat, target).await)? else {
            return Ok(());
        };
        let mut counted = 0usize;
        for pages in 1.. {
            let full = page.len() >= usize::from(target);
            let stored = store_wire(&self.me, &self.store, pipeline, page).await?;
            counted += stored
                .iter()
                .filter(|(m, _)| m.from != self.me && m.id.get() > last_seen)
                .count();
            let oldest = stored.iter().map(|(m, _)| (m.created_at, m.id)).min();
            push_upserted(events, stored);
            let Some((delivered_at, id)) = oldest else {
                break;
            };
            if counted >= usize::from(target)
                || !full
                || pages >= UNREAD_PAGES
                || id.get() <= last_seen
            {
                break;
            }
            // [INFERENCE] `createdTime` stands in for `deliveredTime` (service.md).
            let anchor = MessageAnchor { delivered_at, id };
            match settle(self.api.get_previous_messages(chat, anchor, target).await)? {
                Some(older) => page = older,
                None => break,
            }
        }
        Ok(())
    }
}

/// Turns wire messages fetched outside sync into stored messages: decoded (sealed ones opened
/// by `pipeline`) and upserted. Messages that do not decode or that `pipeline` drops are left
/// out; the rest come back with what their upsert did.
pub(crate) async fn store_wire<S: MessageRepo, P: ReceivePipeline>(
    me: &Mid,
    store: &S,
    pipeline: &mut P,
    wires: Vec<idl::Message>,
) -> Result<Vec<(Message, Upsert)>, SyncError> {
    let at = now();
    let mut stored = Vec::with_capacity(wires.len());
    for wire in wires {
        let own = wire.from.as_deref() == Some(me.as_str());
        if let Some(message) = wire_message(me, pipeline, wire, own, at).await? {
            let upsert = store.upsert_message(message.clone()).await?;
            stored.push((message, upsert));
        }
    }
    Ok(stored)
}

/// `MessageUpserted` for every message whose upsert changed something.
fn push_upserted(events: &mut Vec<DomainEvent>, stored: Vec<(Message, Upsert)>) {
    events.extend(
        stored
            .into_iter()
            .filter(|(_, upsert)| upsert.changed())
            .map(|(message, _)| DomainEvent::MessageUpserted(message)),
    );
}

/// Now, as the time of messages that carry none.
fn now() -> Timestamp {
    Timestamp::from_millis(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX)),
    )
}

/// The result of a fetch: refusals that will not change on a retry skip it, every other error
/// fails the run so the sync loop retries the whole resync (as `settle` in `sync::decode`).
fn settle<T>(result: Result<T, ApiError>) -> Result<Option<T>, SyncError> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(
            error @ (ApiError::NotFound { .. }
            | ApiError::InvalidRequest { .. }
            | ApiError::NotCapable),
        ) => {
            warn!(%error, "skipping a resync fetch the server refused");
            Ok(None)
        }
        Err(error) => Err(error.into()),
    }
}

#[cfg(test)]
mod tests {
    //! The resync steps against `FakeLineApi` and `FakeStore`, with synthetic mids and ids.

    use std::collections::BTreeMap;

    use line_api::Retry;
    use line_api::fake::{ApiCall, FakeLineApi};
    use line_core::{ContactStatus, ContentMetadata, DecryptFailure, E2eeState, Profile};
    use line_protocol::idl::ErrorCode;

    use super::*;
    use crate::store::{AccountRepo, ChatRepo, ContactRepo, FakeStore};
    use crate::sync::Opened;

    const AT: i64 = 1_700_000_000_000;

    fn u(n: u16) -> Mid {
        Mid::parse(&format!("u{n:032x}")).unwrap()
    }

    fn me() -> Mid {
        u(0xee)
    }

    fn profile() -> Profile {
        Profile {
            mid: me(),
            display_name: "わたし".into(),
            status_message: None,
            picture_path: None,
            region_code: None,
        }
    }

    fn peer() -> Mid {
        u(1)
    }

    fn peer_chat() -> ChatId {
        ChatId::new(peer()).unwrap()
    }

    fn wire(n: i64, from: &Mid, to: &Mid) -> idl::Message {
        idl::Message {
            from: Some(from.to_string()),
            to: Some(to.to_string()),
            id: Some(n.to_string()),
            created_time: Some(AT + n),
            text: Some("こんにちは".into()),
            content_type: Some(idl::ContentType::NONE),
            ..idl::Message::default()
        }
    }

    fn message_box(id: &Mid, last: Vec<idl::Message>) -> idl::ExtendedMessageBox {
        idl::ExtendedMessageBox {
            id: Some(id.to_string()),
            last_seen_message_id: Some(0),
            unread_count: Some(0),
            last_messages: Some(last),
            ..idl::ExtendedMessageBox::default()
        }
    }

    fn contact(mid: Mid) -> line_core::Contact {
        line_core::Contact {
            mid,
            display_name: "さくら".into(),
            display_name_override: None,
            status_message: None,
            picture_path: None,
            status: ContactStatus::Unspecified,
            relation: None,
            favorite: false,
        }
    }

    /// Plain messages never reach it; a sealed one would stay undecryptable.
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

    fn partial(category: SyncCategories) -> Resync {
        Resync::Partial {
            categories: BTreeMap::from([(category, 1)]),
        }
    }

    async fn world() -> (
        FakeLineApi,
        FakeStore,
        Resyncer<FakeLineApi, FakeStore, Pipeline>,
    ) {
        let (api, store) = (FakeLineApi::new(), FakeStore::new());
        store.set_profile(profile()).await.unwrap();
        let resyncer = Resyncer::new(me(), api.clone(), store.clone(), Pipeline);
        (api, store, resyncer)
    }

    /// A contact-only partial sync lists the friends, then fetches them 100 at a time, and
    /// touches nothing else.
    #[tokio::test]
    async fn partial_contact_sync_fetches_contacts_in_chunks_of_100_only() {
        let (api, store, resyncer) = world().await;
        let mids: Vec<Mid> = (1..=250).map(u).collect();
        api.script(|s| {
            s.get_all_contact_ids.push_back(Ok(mids.clone()));
            s.get_contacts.push_back(Ok(vec![contact(u(1))]));
            s.get_contacts.push_back(Err(ApiError::NotFound {
                code: ErrorCode::NOT_FOUND,
            }));
            s.get_contacts.push_back(Ok(vec![contact(u(250))]));
        });

        let events = resyncer
            .run(&partial(SyncCategories::CONTACT))
            .await
            .unwrap();

        assert_eq!(
            api.take_calls(),
            [
                ApiCall::GetAllContactIds,
                ApiCall::GetContacts {
                    mids: mids[..100].to_vec()
                },
                ApiCall::GetContacts {
                    mids: mids[100..200].to_vec()
                },
                ApiCall::GetContacts {
                    mids: mids[200..].to_vec()
                },
            ]
        );
        assert_eq!(
            events,
            [
                DomainEvent::ContactUpdated(contact(u(1))),
                DomainEvent::ContactUpdated(contact(u(250))),
            ]
        );
        assert_eq!(store.contacts(&[u(1), u(250)]).await.unwrap().len(), 2);
    }

    /// An error that may pass on a retry fails the run, so the sync loop runs it again.
    #[tokio::test]
    async fn a_transient_failure_fails_the_run() {
        let (api, _, resyncer) = world().await;
        api.script(|s| {
            s.get_all_contact_ids.push_back(Ok(vec![u(1)]));
            s.get_contacts
                .push_back(Err(ApiError::Retryable(Retry::BackOff)));
        });
        let result = resyncer.run(&partial(SyncCategories::CONTACT)).await;
        assert_eq!(
            result,
            Err(SyncError::Api(ApiError::Retryable(Retry::BackOff)))
        );
    }

    /// Message boxes are paged from the last box of the previous page until `hasNext` ends.
    #[tokio::test]
    async fn message_box_paging_follows_min_chat_id() {
        let (api, store, resyncer) = world().await;
        api.script(|s| {
            s.get_message_boxes.push_back(Ok(idl::MessageBoxList {
                message_boxes: Some(vec![message_box(&u(1), vec![wire(1, &u(1), &me())])]),
                has_next: Some(true),
            }));
            s.get_message_boxes.push_back(Ok(idl::MessageBoxList {
                message_boxes: Some(vec![message_box(&u(2), vec![wire(2, &u(2), &me())])]),
                has_next: Some(false),
            }));
        });

        let events = resyncer
            .run(&partial(SyncCategories::MESSAGE))
            .await
            .unwrap();

        let requests: Vec<_> = api
            .take_calls()
            .into_iter()
            .map(|call| match call {
                ApiCall::GetMessageBoxes { request } => request,
                other => panic!("{other:?}"),
            })
            .collect();
        let first = MessageBoxListRequest {
            min_chat_id: None,
            max_chat_id: None,
            active_only: Some(true),
            message_box_count_limit: Some(100),
            with_unread_count: Some(true),
            last_messages_per_message_box_count: Some(1),
            unread_only: Some(false),
            last_op_revision: None,
        };
        let second = MessageBoxListRequest {
            min_chat_id: Some(u(1).to_string()),
            ..first.clone()
        };
        assert_eq!(requests, [first, second]);
        assert_eq!(events.len(), 2);
        assert_eq!(store.list_entries().await.unwrap().len(), 2);
    }

    /// Seven unread messages fetch the seven newest, so the chat list shows 7; the box's
    /// read position becomes our read marker.
    #[tokio::test]
    async fn unread_messages_are_fetched_for_the_unread_count() {
        let (api, store, resyncer) = world().await;
        let mut boxed = message_box(&peer(), vec![wire(10, &peer(), &me())]);
        boxed.unread_count = Some(7);
        boxed.last_seen_message_id = Some(3);
        api.script(|s| {
            s.get_message_boxes.push_back(Ok(idl::MessageBoxList {
                message_boxes: Some(vec![boxed]),
                has_next: Some(false),
            }));
            s.get_recent_messages.push_back(Ok((4..=10)
                .rev()
                .map(|n| wire(n, &peer(), &me()))
                .collect()));
        });

        let events = resyncer
            .run(&partial(SyncCategories::MESSAGE))
            .await
            .unwrap();

        let calls = api.take_calls();
        assert_eq!(
            calls[1..],
            [ApiCall::GetRecentMessages {
                chat: peer_chat(),
                count: 7
            }]
        );
        let marker = ReadMarker {
            chat: peer_chat(),
            reader: me(),
            up_to: MessageId::new(3).unwrap(),
        };
        assert!(events.contains(&DomainEvent::Read(marker)));
        // Message 10 came with the box; the recent page adds six more.
        assert_eq!(events.len(), 1 + 1 + 6);
        let entry = store.list_entry(&peer_chat()).await.unwrap().unwrap();
        assert_eq!(entry.unread, 7);
    }

    /// Our own messages between the unread ones push them off the first page: older pages are
    /// fetched until every unread message is stored.
    #[tokio::test]
    async fn own_messages_between_unread_ones_fetch_older_pages() {
        let (api, store, resyncer) = world().await;
        let mut boxed = message_box(&peer(), vec![wire(5, &me(), &peer())]);
        boxed.unread_count = Some(2);
        api.script(|s| {
            s.get_message_boxes.push_back(Ok(idl::MessageBoxList {
                message_boxes: Some(vec![boxed]),
                has_next: Some(false),
            }));
            s.get_recent_messages
                .push_back(Ok(vec![wire(5, &me(), &peer()), wire(4, &peer(), &me())]));
            s.get_previous_messages
                .push_back(Ok(vec![wire(3, &me(), &peer()), wire(2, &peer(), &me())]));
        });

        resyncer
            .run(&partial(SyncCategories::MESSAGE))
            .await
            .unwrap();

        let calls = api.take_calls();
        assert_eq!(
            calls[2],
            ApiCall::GetPreviousMessages {
                chat: peer_chat(),
                before: MessageAnchor {
                    delivered_at: Timestamp::from_millis(AT + 4),
                    id: MessageId::new(4).unwrap(),
                },
                count: 2,
            }
        );
        assert_eq!(calls.len(), 3);
        let entry = store.list_entry(&peer_chat()).await.unwrap().unwrap();
        assert_eq!(entry.unread, 2);
    }

    /// A message unsent locally stays unsent when the resync fetches it again.
    #[tokio::test]
    async fn a_locally_unsent_message_stays_unsent() {
        let (api, store, resyncer) = world().await;
        let first = wire_message(&me(), &mut Pipeline, wire(9, &peer(), &me()), false, now())
            .await
            .unwrap()
            .unwrap();
        store.upsert_message(first).await.unwrap();
        let id = MessageId::new(9).unwrap();
        assert!(store.mark_unsent(id).await.unwrap());
        api.script(|s| {
            s.get_message_boxes.push_back(Ok(idl::MessageBoxList {
                message_boxes: Some(vec![message_box(&peer(), vec![wire(9, &peer(), &me())])]),
                has_next: Some(false),
            }));
        });

        resyncer
            .run(&partial(SyncCategories::MESSAGE))
            .await
            .unwrap();

        assert!(store.message(id).await.unwrap().unwrap().unsent);
    }

    /// An initial sync runs every step in order and reports only what changed.
    #[tokio::test]
    async fn initial_sync_runs_every_step_in_order() {
        let (api, _, resyncer) = world().await;
        api.script(|s| {
            s.get_profile.push_back(Ok(profile()));
            s.get_all_contact_ids.push_back(Ok(Vec::new()));
            s.get_all_chat_mids
                .push_back(Ok(line_api::ChatMids::default()));
            s.get_message_boxes
                .push_back(Ok(idl::MessageBoxList::default()));
        });

        let events = resyncer.run(&Resync::Initial).await.unwrap();

        let methods: Vec<_> = api.take_calls().iter().map(ApiCall::method).collect();
        assert_eq!(
            methods,
            [
                "get_profile",
                "get_all_contact_ids",
                "get_all_chat_mids",
                "get_message_boxes"
            ]
        );
        // The stored profile is unchanged.
        assert!(events.is_empty());
    }
}
