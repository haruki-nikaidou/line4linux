//! In-memory [`Store`](super::Store) for tests and the demo backend.

use std::collections::{BTreeMap, BTreeSet, btree_map::Entry};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use line_core::{
    Chat, ChatEncryption, ChatId, ChatKind, ChatListEntry, ClientMsgId, Contact, ContentType,
    DomainEvent, GroupExtra, HISTORY_PAGE_SIZE, HistoryCursor, HistoryPage, HistoryRequest,
    KeyFingerprint, MembershipChange, Message, MessageId, MessagePreview, Mid, OutboxEntry,
    PlaintextConsent, Profile, Reaction, ReactionKind, ReadMarker, Redacted, SearchHit,
    SearchQuery, SendState, Settings, TextRange, Timestamp, objects::content::keys,
};

use super::{
    AccountRepo, ChatRepo, ContactRepo, MessageRepo, OutboxRepo, StoreError, SyncChange, SyncRepo,
    Upsert,
};
use crate::sync::SyncCursor;

/// Characters of text kept in a chat-list preview.
const PREVIEW_CHARS: usize = 100;
/// Characters of context on each side of the first match in a search snippet.
const SNIPPET_CONTEXT_CHARS: usize = 20;

#[derive(Debug, Default)]
struct Inner {
    profile: Option<Profile>,
    settings: Settings,
    contacts: BTreeMap<Mid, Contact>,
    chats: BTreeMap<ChatId, Chat>,
    sealable: BTreeMap<ChatId, bool>,
    consent: BTreeMap<ChatId, PlaintextConsent>,
    messages: BTreeMap<MessageId, Message>,
    timeline: BTreeMap<ChatId, BTreeSet<(Timestamp, MessageId)>>,
    markers: BTreeMap<(ChatId, Mid), MessageId>,
    fingerprints: BTreeMap<Mid, Option<KeyFingerprint>>,
    outbox: Vec<OutboxEntry>,
    cursor: SyncCursor,
    req_seq: BTreeMap<String, i64>,
}

/// An in-memory store that follows every repository contract of [`Store`](super::Store).
///
/// Clones share the same data. Each method takes one lock, so each is atomic and
/// [`apply_sync`](SyncRepo::apply_sync) applies a whole batch and its cursor at once.
/// Nothing survives the process; "persisted" means "kept for the lifetime of the value".
#[derive(Debug, Clone, Default)]
pub struct FakeStore {
    inner: Arc<Mutex<Inner>>,
}

impl FakeStore {
    /// An empty store.
    pub fn new() -> Self {
        FakeStore::default()
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn upsert<K: Ord, V: PartialEq>(map: &mut BTreeMap<K, V>, key: K, value: V) -> Upsert {
    match map.entry(key) {
        Entry::Vacant(slot) => {
            slot.insert(value);
            Upsert::Inserted
        }
        Entry::Occupied(mut slot) if *slot.get() != value => {
            slot.insert(value);
            Upsert::Updated
        }
        Entry::Occupied(_) => Upsert::Unchanged,
    }
}

impl Inner {
    fn me(&self) -> Option<&Mid> {
        self.profile.as_ref().map(|p| &p.mid)
    }

    /// A stored message with its derived read count.
    fn view(&self, message: &Message) -> Message {
        let mut message = message.clone();
        message.read_count = match self.me() {
            Some(me) if message.from == *me => Some(
                self.markers
                    .iter()
                    .filter(|((chat, reader), up_to)| {
                        *chat == message.chat && reader != me && **up_to >= message.id
                    })
                    .count() as u32,
            ),
            _ => None,
        };
        message
    }

    fn upsert_message(&mut self, mut message: Message) -> Upsert {
        message.read_count = None;
        let key = (message.created_at, message.id);
        if let Some(old) = self.messages.get(&message.id) {
            message.unsent |= old.unsent;
            if message.reactions.is_empty() {
                message.reactions.clone_from(&old.reactions);
            }
            if (old.chat != message.chat || old.created_at != message.created_at)
                && let Some(line) = self.timeline.get_mut(&old.chat)
            {
                line.remove(&(old.created_at, old.id));
            }
        }
        self.timeline
            .entry(message.chat.clone())
            .or_default()
            .insert(key);
        upsert(&mut self.messages, message.id, message)
    }

    fn mark_unsent(&mut self, id: MessageId) -> bool {
        match self.messages.get_mut(&id) {
            Some(m) if !m.unsent => {
                m.unsent = true;
                true
            }
            _ => false,
        }
    }

    fn set_reaction(
        &mut self,
        id: MessageId,
        actor: &Mid,
        reaction: Option<ReactionKind>,
        at: Timestamp,
    ) -> bool {
        let Some(message) = self.messages.get_mut(&id) else {
            return false;
        };
        let existing = message.reactions.iter().position(|r| r.from == *actor);
        match (existing, reaction) {
            (Some(i), None) => {
                message.reactions.remove(i);
                true
            }
            (None, None) => false,
            (Some(i), Some(kind)) if message.reactions[i].kind == kind => false,
            (Some(i), Some(kind)) => {
                message.reactions[i] = Reaction {
                    from: actor.clone(),
                    at,
                    kind,
                };
                true
            }
            (None, Some(kind)) => {
                message.reactions.push(Reaction {
                    from: actor.clone(),
                    at,
                    kind,
                });
                true
            }
        }
    }

    fn set_read_marker(&mut self, marker: ReadMarker) -> bool {
        match self.markers.entry((marker.chat, marker.reader)) {
            Entry::Vacant(slot) => {
                slot.insert(marker.up_to);
                true
            }
            Entry::Occupied(mut slot) if *slot.get() < marker.up_to => {
                slot.insert(marker.up_to);
                true
            }
            Entry::Occupied(_) => false,
        }
    }

    fn remove_chat(&mut self, id: &ChatId) -> bool {
        let mut removed = self.chats.remove(id).is_some();
        removed |= self.sealable.remove(id).is_some();
        removed |= self.consent.remove(id).is_some();
        if let Some(line) = self.timeline.remove(id) {
            removed = true;
            for (_, mid) in line {
                self.messages.remove(&mid);
            }
        }
        let before = self.markers.len();
        self.markers.retain(|(chat, _), _| chat != id);
        removed || self.markers.len() != before
    }

    fn membership(
        &mut self,
        chat: &ChatId,
        member: &Mid,
        change: &MembershipChange,
        at: Timestamp,
    ) -> bool {
        let Some(chat) = self.chats.get_mut(chat) else {
            return false;
        };
        let group = chat.group.get_or_insert_with(GroupExtra::default);
        match change {
            MembershipChange::Joined => {
                let invited = group.invitees.remove(member).is_some();
                group.members.insert(member.clone(), at).is_none() || invited
            }
            MembershipChange::Left | MembershipChange::Removed { .. } => {
                group.members.remove(member).is_some()
            }
            MembershipChange::Invited => group.invitees.insert(member.clone(), at).is_none(),
            MembershipChange::InvitationCancelled | MembershipChange::InvitationRejected => {
                group.invitees.remove(member).is_some()
            }
        }
    }

    fn apply(&mut self, change: &SyncChange) -> bool {
        match &change.event {
            DomainEvent::MessageUpserted(message) => self.upsert_message(message.clone()).changed(),
            DomainEvent::MessageUnsent { message, .. } => self.mark_unsent(*message),
            DomainEvent::ReactionChanged {
                message,
                actor,
                reaction,
                ..
            } => self.set_reaction(*message, actor, reaction.clone(), change.at),
            DomainEvent::Read(marker) => self.set_read_marker(marker.clone()),
            DomainEvent::Membership {
                chat,
                member,
                change: what,
            } => self.membership(chat, member, what, change.at),
            DomainEvent::ContactUpdated(contact) => {
                upsert(&mut self.contacts, contact.mid.clone(), contact.clone()).changed()
            }
            DomainEvent::ProfileUpdated(profile) => {
                let changed = self.profile.as_ref() != Some(profile);
                self.profile = Some(profile.clone());
                changed
            }
            DomainEvent::ChatUpdated(chat) => {
                upsert(&mut self.chats, chat.id.clone(), chat.clone()).changed()
            }
            DomainEvent::ChatRemoved { chat } => self.remove_chat(chat),
            DomainEvent::KeyChanged { mid, fingerprint } => {
                self.fingerprints.insert(mid.clone(), fingerprint.clone())
                    != Some(fingerprint.clone())
            }
            DomainEvent::MissedCall { .. } => true,
        }
    }

    fn list_entry(&self, id: &ChatId) -> Option<ChatListEntry> {
        let details = self.chats.get(id);
        let last = self
            .timeline
            .get(id)
            .and_then(|line| line.last())
            .and_then(|(_, mid)| self.messages.get(mid));
        if details.is_none() && last.is_none() {
            return None;
        }
        let contact = match id.kind() {
            ChatKind::Peer => self.contacts.get(id.mid()),
            ChatKind::Group | ChatKind::Room => None,
        };
        let name = details
            .map(|c| c.name.clone())
            .or_else(|| contact.map(|c| c.name().to_owned()))
            .unwrap_or_else(|| id.as_str().to_owned());
        let my_marker = self
            .me()
            .and_then(|me| self.markers.get(&(id.clone(), me.clone())));
        let unread = self.timeline.get(id).map_or(0, |line| {
            line.iter()
                .filter(|(_, mid)| my_marker.is_none_or(|marker| mid > marker))
                .filter_map(|(_, mid)| self.messages.get(mid))
                .filter(|m| Some(&m.from) != self.me())
                .count() as u32
        });
        let encryption = match self.sealable.get(id) {
            None => ChatEncryption::Unknown,
            Some(true) => ChatEncryption::Sealed,
            Some(false) => {
                ChatEncryption::NotSealed(self.consent.get(id).copied().unwrap_or_default())
            }
        };
        Some(ChatListEntry {
            chat: id.clone(),
            name,
            has_picture: details.map_or_else(
                || contact.is_some_and(|c| c.picture_path.is_some()),
                |c| c.picture_path.is_some(),
            ),
            last_message: last.map(preview),
            unread,
            encryption,
            muted: details.is_some_and(|c| c.notifications_disabled),
            favorite: details.map_or_else(
                || contact.is_some_and(|c| c.favorite),
                |c| c.favorite_at.is_some(),
            ),
            last_activity: last
                .map(|m| m.created_at)
                .or_else(|| details.and_then(|c| c.created_at))
                .unwrap_or(Timestamp::from_millis(0)),
        })
    }

    fn list_entries(&self) -> Vec<ChatListEntry> {
        let ids: BTreeSet<&ChatId> = self
            .chats
            .keys()
            .chain(
                self.timeline
                    .iter()
                    .filter(|(_, l)| !l.is_empty())
                    .map(|(k, _)| k),
            )
            .collect();
        let mut entries: Vec<_> = ids
            .into_iter()
            .filter_map(|id| self.list_entry(id))
            .collect();
        entries.sort_by(|a, b| {
            b.last_activity
                .cmp(&a.last_activity)
                .then_with(|| a.chat.cmp(&b.chat))
        });
        entries
    }

    fn history(&self, request: &HistoryRequest) -> HistoryPage {
        let limit = match request.limit {
            0 => HISTORY_PAGE_SIZE,
            n => n,
        } as usize;
        let empty = BTreeSet::new();
        let line = self.timeline.get(&request.chat).unwrap_or(&empty);
        let older: Vec<_> = match request.before {
            Some(c) => line.range(..(c.created_at, c.id)).collect(),
            None => line.iter().collect(),
        };
        let start = older.len().saturating_sub(limit);
        let messages: Vec<Message> = older[start..]
            .iter()
            .filter_map(|(_, id)| self.messages.get(id))
            .map(|m| self.view(m))
            .collect();
        HistoryPage {
            chat: request.chat.clone(),
            older: (start > 0)
                .then(|| messages.first().map(HistoryCursor::before))
                .flatten(),
            messages,
        }
    }

    fn search(&self, query: &SearchQuery) -> Vec<SearchHit> {
        let needle = query.text.expose().to_ascii_lowercase();
        if needle.is_empty() || query.limit == 0 {
            return Vec::new();
        }
        let mut hits: Vec<(Timestamp, MessageId, SearchHit)> = self
            .messages
            .values()
            .filter(|m| !m.unsent)
            .filter(|m| query.chat.as_ref().is_none_or(|c| *c == m.chat))
            .filter_map(|m| {
                let text = m.text.as_ref()?.expose();
                let (snippet, matches) = snippet(text, &needle)?;
                Some((
                    m.created_at,
                    m.id,
                    SearchHit {
                        chat: m.chat.clone(),
                        message: m.id,
                        from: m.from.clone(),
                        at: m.created_at,
                        snippet: Redacted::new(snippet),
                        matches,
                    },
                ))
            })
            .collect();
        hits.sort_by_key(|hit| std::cmp::Reverse((hit.0, hit.1)));
        hits.into_iter()
            .take(query.limit as usize)
            .map(|(_, _, hit)| hit)
            .collect()
    }
}

/// The chat-list preview of a message: its text, or the alternative text of a Flex, rich or
/// HTML message.
fn preview(message: &Message) -> MessagePreview {
    let text = match (&message.text, message.content_type) {
        (Some(text), _) => Some(text.expose().as_str()),
        (None, ContentType::Flex | ContentType::Rich | ContentType::Html) => {
            message.metadata.get(keys::ALT_TEXT)
        }
        (None, _) => None,
    };
    MessagePreview {
        id: message.id,
        from: message.from.clone(),
        at: message.created_at,
        content_type: message.content_type,
        text: text.map(|text| {
            Redacted::new(match text.char_indices().nth(PREVIEW_CHARS) {
                Some((cut, _)) => text[..cut].to_owned(),
                None => text.to_owned(),
            })
        }),
        e2ee: message.e2ee,
        unsent: message.unsent,
    }
}

/// The snippet around the first ASCII-case-insensitive match of `needle` (already
/// lowercase) and the byte ranges of all matches inside it.
fn snippet(text: &str, needle: &str) -> Option<(String, Vec<TextRange>)> {
    let haystack = text.to_ascii_lowercase();
    let first = haystack.find(needle)?;
    let start = text[..first]
        .char_indices()
        .rev()
        .nth(SNIPPET_CONTEXT_CHARS - 1)
        .map_or(0, |(i, _)| i);
    let after = first + needle.len();
    let end = text[after..]
        .char_indices()
        .nth(SNIPPET_CONTEXT_CHARS)
        .map_or(text.len(), |(i, _)| after + i);
    let matches = haystack[start..end]
        .match_indices(needle)
        .map(|(i, m)| TextRange {
            start: i as u32,
            end: (i + m.len()) as u32,
        })
        .collect();
    Some((text[start..end].to_owned(), matches))
}

impl AccountRepo for FakeStore {
    async fn profile(&self) -> Result<Option<Profile>, StoreError> {
        Ok(self.lock().profile.clone())
    }

    async fn set_profile(&self, profile: Profile) -> Result<(), StoreError> {
        self.lock().profile = Some(profile);
        Ok(())
    }

    async fn settings(&self) -> Result<Settings, StoreError> {
        Ok(self.lock().settings.clone())
    }

    async fn set_settings(&self, settings: Settings) -> Result<(), StoreError> {
        self.lock().settings = settings;
        Ok(())
    }
}

impl ContactRepo for FakeStore {
    async fn upsert_contact(&self, contact: Contact) -> Result<Upsert, StoreError> {
        Ok(upsert(
            &mut self.lock().contacts,
            contact.mid.clone(),
            contact,
        ))
    }

    async fn contacts(&self, mids: &[Mid]) -> Result<Vec<Contact>, StoreError> {
        let inner = self.lock();
        Ok(mids
            .iter()
            .filter_map(|m| inner.contacts.get(m).cloned())
            .collect())
    }
}

impl ChatRepo for FakeStore {
    async fn upsert_chat(&self, chat: Chat) -> Result<Upsert, StoreError> {
        Ok(upsert(&mut self.lock().chats, chat.id.clone(), chat))
    }

    async fn chat(&self, id: &ChatId) -> Result<Option<Chat>, StoreError> {
        Ok(self.lock().chats.get(id).cloned())
    }

    async fn remove_chat(&self, id: &ChatId) -> Result<bool, StoreError> {
        Ok(self.lock().remove_chat(id))
    }

    async fn set_sealable(&self, id: &ChatId, sealable: bool) -> Result<(), StoreError> {
        self.lock().sealable.insert(id.clone(), sealable);
        Ok(())
    }

    async fn plaintext_consent(&self, id: &ChatId) -> Result<PlaintextConsent, StoreError> {
        Ok(self.lock().consent.get(id).copied().unwrap_or_default())
    }

    async fn set_plaintext_consent(
        &self,
        id: &ChatId,
        consent: PlaintextConsent,
    ) -> Result<(), StoreError> {
        self.lock().consent.insert(id.clone(), consent);
        Ok(())
    }

    async fn list_entry(&self, id: &ChatId) -> Result<Option<ChatListEntry>, StoreError> {
        Ok(self.lock().list_entry(id))
    }

    async fn list_entries(&self) -> Result<Vec<ChatListEntry>, StoreError> {
        Ok(self.lock().list_entries())
    }
}

impl MessageRepo for FakeStore {
    async fn upsert_message(&self, message: Message) -> Result<Upsert, StoreError> {
        Ok(self.lock().upsert_message(message))
    }

    async fn message(&self, id: MessageId) -> Result<Option<Message>, StoreError> {
        let inner = self.lock();
        Ok(inner.messages.get(&id).map(|m| inner.view(m)))
    }

    async fn history(&self, request: &HistoryRequest) -> Result<HistoryPage, StoreError> {
        Ok(self.lock().history(request))
    }

    async fn mark_unsent(&self, id: MessageId) -> Result<bool, StoreError> {
        Ok(self.lock().mark_unsent(id))
    }

    async fn set_reaction(
        &self,
        id: MessageId,
        actor: &Mid,
        reaction: Option<ReactionKind>,
        at: Timestamp,
    ) -> Result<bool, StoreError> {
        Ok(self.lock().set_reaction(id, actor, reaction, at))
    }

    async fn set_read_marker(&self, marker: ReadMarker) -> Result<bool, StoreError> {
        Ok(self.lock().set_read_marker(marker))
    }

    async fn read_marker(
        &self,
        chat: &ChatId,
        reader: &Mid,
    ) -> Result<Option<MessageId>, StoreError> {
        Ok(self
            .lock()
            .markers
            .get(&(chat.clone(), reader.clone()))
            .copied())
    }

    async fn search(&self, query: &SearchQuery) -> Result<Vec<SearchHit>, StoreError> {
        Ok(self.lock().search(query))
    }
}

impl OutboxRepo for FakeStore {
    async fn enqueue(&self, entry: OutboxEntry) -> Result<Upsert, StoreError> {
        let mut inner = self.lock();
        let id = entry.outgoing.client_msg_id;
        if inner.outbox.iter().any(|e| e.outgoing.client_msg_id == id) {
            return Ok(Upsert::Unchanged);
        }
        inner.outbox.push(entry);
        Ok(Upsert::Inserted)
    }

    async fn set_outbox_state(
        &self,
        id: ClientMsgId,
        state: SendState,
    ) -> Result<OutboxEntry, StoreError> {
        let mut inner = self.lock();
        let entry = inner
            .outbox
            .iter_mut()
            .find(|e| e.outgoing.client_msg_id == id)
            .ok_or(StoreError::NotFound)?;
        entry.state = state;
        Ok(entry.clone())
    }

    async fn outbox_entry(&self, id: ClientMsgId) -> Result<Option<OutboxEntry>, StoreError> {
        Ok(self
            .lock()
            .outbox
            .iter()
            .find(|e| e.outgoing.client_msg_id == id)
            .cloned())
    }

    async fn remove_outbox(&self, id: ClientMsgId) -> Result<bool, StoreError> {
        let mut inner = self.lock();
        let before = inner.outbox.len();
        inner.outbox.retain(|e| e.outgoing.client_msg_id != id);
        Ok(inner.outbox.len() != before)
    }

    async fn outbox(&self) -> Result<Vec<OutboxEntry>, StoreError> {
        Ok(self.lock().outbox.clone())
    }
}

impl SyncRepo for FakeStore {
    async fn cursor(&self) -> Result<SyncCursor, StoreError> {
        Ok(self.lock().cursor.clone())
    }

    async fn apply_sync(
        &self,
        changes: Vec<SyncChange>,
        cursor: SyncCursor,
    ) -> Result<Vec<DomainEvent>, StoreError> {
        let mut inner = self.lock();
        let applied = changes
            .into_iter()
            .filter(|change| inner.apply(change))
            .map(|change| change.event)
            .collect();
        inner.cursor = cursor;
        Ok(applied)
    }

    async fn next_req_seq(&self, counter: &str) -> Result<i32, StoreError> {
        let mut inner = self.lock();
        let next = inner.req_seq.entry(counter.to_owned()).or_insert(0);
        let value =
            i32::try_from(*next).map_err(|_| StoreError::ReqSeqExhausted(counter.to_owned()))?;
        *next += 1;
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use line_core::{
        ContentMetadata, ContentType, E2eeState, Outgoing, OutgoingContent, PredefinedReaction,
        SealVersion, SendFailure,
    };

    use super::*;

    fn mid(prefix: char, n: u64) -> Mid {
        Mid::parse(&format!("{prefix}{n:032x}")).unwrap()
    }

    fn chat(m: &Mid) -> ChatId {
        ChatId::new(m.clone()).unwrap()
    }

    fn id(n: i64) -> MessageId {
        MessageId::new(n).unwrap()
    }

    fn msg(n: i64, chat: &ChatId, from: &Mid, at: i64, text: &str) -> Message {
        Message {
            id: id(n),
            chat: chat.clone(),
            from: from.clone(),
            to: chat.mid().clone(),
            created_at: Timestamp::from_millis(at),
            content_type: ContentType::Text,
            text: Some(Redacted::new(text.to_owned())),
            metadata: ContentMetadata::new(),
            rich: None,
            related: None,
            reactions: Vec::new(),
            read_count: None,
            e2ee: E2eeState::Sealed(SealVersion::V2),
            unsent: false,
            client_msg_id: None,
        }
    }

    fn contact(m: &Mid, name: &str) -> Contact {
        Contact {
            mid: m.clone(),
            display_name: name.to_owned(),
            display_name_override: None,
            status_message: None,
            picture_path: None,
            status: line_core::ContactStatus::Friend,
            relation: None,
            favorite: false,
        }
    }

    fn group_chat(m: &Mid, name: &str) -> Chat {
        Chat {
            id: chat(m),
            name: name.to_owned(),
            picture_path: None,
            created_at: Some(Timestamp::from_millis(5)),
            notifications_disabled: false,
            favorite_at: None,
            group: Some(GroupExtra::default()),
        }
    }

    async fn store_with_me(me: &Mid) -> FakeStore {
        let store = FakeStore::new();
        store
            .set_profile(Profile {
                mid: me.clone(),
                display_name: "デモ".into(),
                status_message: None,
                picture_path: None,
            })
            .await
            .unwrap();
        store
    }

    fn ids(page: &HistoryPage) -> Vec<i64> {
        page.messages.iter().map(|m| m.id.get()).collect()
    }

    #[tokio::test]
    async fn history_pages_backwards_oldest_first() {
        let peer = mid('u', 2);
        let c = chat(&peer);
        let store = FakeStore::new();
        for n in 1..=120 {
            // 60 and 61 share a timestamp: the id breaks the tie.
            let at = if n == 61 { 1060 } else { 1000 + n };
            store
                .upsert_message(msg(n, &c, &peer, at, "テキスト"))
                .await
                .unwrap();
        }
        let mut request = HistoryRequest {
            chat: c.clone(),
            before: None,
            limit: 50,
        };
        let first = store.history(&request).await.unwrap();
        assert_eq!(ids(&first), (71..=120).collect::<Vec<_>>());
        assert_eq!(first.older, Some(HistoryCursor::before(&first.messages[0])));

        request.before = first.older;
        let second = store.history(&request).await.unwrap();
        assert_eq!(ids(&second), (21..=70).collect::<Vec<_>>());

        request.before = second.older;
        request.limit = 0;
        let last = store.history(&request).await.unwrap();
        assert_eq!(ids(&last), (1..=20).collect::<Vec<_>>());
        assert_eq!(last.older, None);

        let unknown = HistoryRequest {
            chat: chat(&mid('u', 9)),
            before: None,
            limit: 50,
        };
        let empty = store.history(&unknown).await.unwrap();
        assert!(empty.messages.is_empty() && empty.older.is_none());
    }

    #[tokio::test]
    async fn chat_list_is_derived_from_details_messages_markers_and_consent() {
        let me = mid('u', 1);
        let peer = mid('u', 2);
        let member = mid('u', 3);
        let group = mid('c', 1);
        let room = mid('r', 1);
        let (peer_chat, group_chat_id) = (chat(&peer), chat(&group));
        let store = store_with_me(&me).await;

        let mut peer_contact = contact(&peer, "こぐま");
        peer_contact.favorite = true;
        store.upsert_contact(peer_contact).await.unwrap();
        let mut g = group_chat(&group, "読書会");
        g.notifications_disabled = true;
        store.upsert_chat(g).await.unwrap();
        store.upsert_chat(group_chat(&room, "")).await.unwrap();

        store
            .upsert_message(msg(1, &peer_chat, &peer, 10, "a"))
            .await
            .unwrap();
        store
            .upsert_message(msg(2, &peer_chat, &peer, 20, "b"))
            .await
            .unwrap();
        store
            .upsert_message(msg(3, &peer_chat, &me, 30, "c"))
            .await
            .unwrap();
        store
            .upsert_message(msg(4, &group_chat_id, &member, 50, "d"))
            .await
            .unwrap();
        store
            .set_read_marker(ReadMarker {
                chat: peer_chat.clone(),
                reader: me.clone(),
                up_to: id(1),
            })
            .await
            .unwrap();

        let list = store.list_entries().await.unwrap();
        let order: Vec<_> = list.iter().map(|e| e.chat.clone()).collect();
        assert_eq!(
            order,
            [group_chat_id.clone(), peer_chat.clone(), chat(&room)]
        );

        let g = &list[0];
        assert_eq!((g.name.as_str(), g.unread, g.muted), ("読書会", 1, true));
        assert_eq!(g.encryption, ChatEncryption::Unknown);
        let p = &list[1];
        assert_eq!((p.name.as_str(), p.unread, p.favorite), ("こぐま", 1, true));
        assert_eq!(p.last_message.as_ref().unwrap().id, id(3));
        assert_eq!(p.last_activity, Timestamp::from_millis(30));
        assert_eq!(list[2].last_activity, Timestamp::from_millis(5));
        assert!(list[2].last_message.is_none());

        store.set_sealable(&peer_chat, true).await.unwrap();
        store.set_sealable(&group_chat_id, false).await.unwrap();
        assert_eq!(
            store.plaintext_consent(&group_chat_id).await.unwrap(),
            PlaintextConsent::NotAsked
        );
        let entry = store.list_entry(&group_chat_id).await.unwrap().unwrap();
        assert_eq!(
            entry.encryption,
            ChatEncryption::NotSealed(PlaintextConsent::NotAsked)
        );
        store
            .set_plaintext_consent(&group_chat_id, PlaintextConsent::Granted)
            .await
            .unwrap();
        let entry = store.list_entry(&group_chat_id).await.unwrap().unwrap();
        assert_eq!(
            entry.encryption,
            ChatEncryption::NotSealed(PlaintextConsent::Granted)
        );
        let entry = store.list_entry(&peer_chat).await.unwrap().unwrap();
        assert_eq!(entry.encryption, ChatEncryption::Sealed);

        assert!(store.remove_chat(&peer_chat).await.unwrap());
        assert_eq!(store.list_entry(&peer_chat).await.unwrap(), None);
        assert_eq!(store.message(id(1)).await.unwrap(), None);
        assert!(!store.remove_chat(&peer_chat).await.unwrap());
    }

    #[tokio::test]
    async fn read_counts_derive_from_markers_that_only_move_forward() {
        let me = mid('u', 1);
        let (a, b) = (mid('u', 2), mid('u', 3));
        let g = chat(&mid('c', 1));
        let store = store_with_me(&me).await;
        let mut mine = msg(10, &g, &me, 10, "x");
        mine.read_count = Some(99);
        store.upsert_message(mine).await.unwrap();
        store
            .upsert_message(msg(11, &g, &me, 11, "y"))
            .await
            .unwrap();
        store
            .upsert_message(msg(12, &g, &a, 12, "z"))
            .await
            .unwrap();

        let marker = |reader: &Mid, n| ReadMarker {
            chat: g.clone(),
            reader: reader.clone(),
            up_to: id(n),
        };
        assert!(store.set_read_marker(marker(&a, 10)).await.unwrap());
        assert!(store.set_read_marker(marker(&b, 12)).await.unwrap());
        assert!(!store.set_read_marker(marker(&b, 11)).await.unwrap());
        assert_eq!(store.read_marker(&g, &b).await.unwrap(), Some(id(12)));
        // Our own marker does not count as a reader.
        store.set_read_marker(marker(&me, 12)).await.unwrap();

        let count = |n| {
            let store = store.clone();
            async move { store.message(id(n)).await.unwrap().unwrap().read_count }
        };
        assert_eq!(count(10).await, Some(2));
        assert_eq!(count(11).await, Some(1));
        assert_eq!(count(12).await, None);
    }

    #[tokio::test]
    async fn unsent_is_sticky_and_reactions_set_replace_and_remove() {
        let peer = mid('u', 2);
        let me = mid('u', 1);
        let c = chat(&peer);
        let store = FakeStore::new();
        assert!(!store.mark_unsent(id(5)).await.unwrap());
        store
            .upsert_message(msg(5, &c, &peer, 1, "取り消すよ"))
            .await
            .unwrap();
        assert!(store.mark_unsent(id(5)).await.unwrap());
        assert!(!store.mark_unsent(id(5)).await.unwrap());
        // A replayed copy does not resurrect it.
        store
            .upsert_message(msg(5, &c, &peer, 1, "取り消すよ"))
            .await
            .unwrap();
        assert!(store.message(id(5)).await.unwrap().unwrap().unsent);

        let love = Some(ReactionKind::Predefined(PredefinedReaction::Love));
        let fun = Some(ReactionKind::Predefined(PredefinedReaction::Fun));
        let at = Timestamp::from_millis(7);
        assert!(
            store
                .set_reaction(id(5), &me, love.clone(), at)
                .await
                .unwrap()
        );
        assert!(!store.set_reaction(id(5), &me, love, at).await.unwrap());
        assert!(
            store
                .set_reaction(id(5), &me, fun.clone(), at)
                .await
                .unwrap()
        );
        assert!(
            store
                .set_reaction(id(5), &peer, fun.clone(), at)
                .await
                .unwrap()
        );
        let reactions = store.message(id(5)).await.unwrap().unwrap().reactions;
        assert_eq!(reactions.len(), 2);
        assert_eq!(Some(reactions[0].kind.clone()), fun);
        assert!(store.set_reaction(id(5), &me, None, at).await.unwrap());
        assert!(!store.set_reaction(id(5), &me, None, at).await.unwrap());
        assert!(!store.set_reaction(id(6), &me, None, at).await.unwrap());
        assert_eq!(
            store.message(id(5)).await.unwrap().unwrap().reactions.len(),
            1
        );
    }

    #[tokio::test]
    async fn search_matches_substrings_newest_first() {
        let peer = mid('u', 2);
        let other = mid('u', 3);
        let (c, d) = (chat(&peer), chat(&other));
        let store = FakeStore::new();
        store
            .upsert_message(msg(1, &c, &peer, 1, "明日の会議は十時から"))
            .await
            .unwrap();
        store
            .upsert_message(msg(2, &d, &other, 2, "会議室を予約しました"))
            .await
            .unwrap();
        store
            .upsert_message(msg(3, &c, &peer, 3, "Meeting notes: MEETING"))
            .await
            .unwrap();
        let mut gone = msg(4, &c, &peer, 4, "会議は中止");
        gone.unsent = true;
        store.upsert_message(gone).await.unwrap();
        let mut sealed = msg(5, &c, &peer, 5, "");
        sealed.text = None;
        store.upsert_message(sealed).await.unwrap();

        let query = |text: &str, chat: Option<ChatId>, limit| SearchQuery {
            text: Redacted::new(text.to_owned()),
            chat,
            limit,
        };
        let hits = store.search(&query("会議", None, 10)).await.unwrap();
        let found: Vec<_> = hits.iter().map(|h| h.message.get()).collect();
        assert_eq!(found, [2, 1]);
        let hit = &hits[1];
        let snippet = hit.snippet.expose();
        let range = hit.matches[0];
        assert_eq!(&snippet[range.start as usize..range.end as usize], "会議");

        let in_chat = store
            .search(&query("会議", Some(d.clone()), 10))
            .await
            .unwrap();
        assert_eq!(in_chat.len(), 1);
        assert_eq!(
            store.search(&query("会議", None, 1)).await.unwrap().len(),
            1
        );
        assert!(store.search(&query("", None, 10)).await.unwrap().is_empty());

        let ascii = store.search(&query("meeting", None, 10)).await.unwrap();
        assert_eq!(ascii.len(), 1);
        assert_eq!(ascii[0].matches.len(), 2);
        assert_eq!(ascii[0].snippet.expose(), "Meeting notes: MEETING");
    }

    #[test]
    fn snippets_cut_on_char_boundaries() {
        let text = format!("{}検索{}", "あ".repeat(30), "い".repeat(30));
        let (snippet, matches) = snippet(&text, "検索").unwrap();
        assert_eq!(
            snippet,
            format!("{}検索{}", "あ".repeat(20), "い".repeat(20))
        );
        assert_eq!(matches, [TextRange { start: 60, end: 66 }]);
    }

    fn entry(n: u128, chat: &ChatId) -> OutboxEntry {
        OutboxEntry {
            outgoing: Outgoing {
                client_msg_id: ClientMsgId::from_uuid(uuid::Uuid::from_u128(n)),
                chat: chat.clone(),
                content: OutgoingContent::Text {
                    text: Redacted::new("送信".into()),
                    mentions: Vec::new(),
                    sticons: Vec::new(),
                },
                reply_to: None,
            },
            queued_at: Timestamp::from_millis(n as i64),
            state: SendState::Queued,
        }
    }

    #[tokio::test]
    async fn outbox_is_ordered_and_idempotent() {
        let c = chat(&mid('u', 2));
        let store = FakeStore::new();
        let (one, two) = (entry(1, &c), entry(2, &c));
        let id1 = one.outgoing.client_msg_id;
        assert_eq!(store.enqueue(one.clone()).await.unwrap(), Upsert::Inserted);
        assert_eq!(store.enqueue(two.clone()).await.unwrap(), Upsert::Inserted);
        let mut again = one.clone();
        again.state = SendState::Sending;
        assert_eq!(store.enqueue(again).await.unwrap(), Upsert::Unchanged);
        assert_eq!(store.outbox().await.unwrap(), [one.clone(), two.clone()]);

        let failed = SendState::Failed {
            reason: SendFailure::Network,
        };
        let changed = store.set_outbox_state(id1, failed).await.unwrap();
        assert_eq!(changed.state, failed);
        assert_eq!(
            store.outbox_entry(id1).await.unwrap().unwrap().state,
            failed
        );

        assert!(store.remove_outbox(id1).await.unwrap());
        assert!(!store.remove_outbox(id1).await.unwrap());
        assert_eq!(
            store.set_outbox_state(id1, SendState::Queued).await,
            Err(StoreError::NotFound)
        );
        assert_eq!(store.outbox().await.unwrap(), [two]);
    }

    #[tokio::test]
    async fn apply_sync_persists_changes_with_the_cursor_and_drops_replays() {
        let me = mid('u', 1);
        let peer = mid('u', 2);
        let group = mid('c', 1);
        let g = chat(&group);
        let store = store_with_me(&me).await;
        store
            .upsert_chat(group_chat(&group, "週末ハイキング部"))
            .await
            .unwrap();
        let at = Timestamp::from_millis(100);
        let change = |event| SyncChange { at, event };
        let changes = vec![
            change(DomainEvent::MessageUpserted(msg(
                1,
                &g,
                &peer,
                90,
                "こんにちは",
            ))),
            change(DomainEvent::ReactionChanged {
                chat: g.clone(),
                message: id(1),
                actor: me.clone(),
                reaction: Some(ReactionKind::Predefined(PredefinedReaction::Nice)),
            }),
            change(DomainEvent::Membership {
                chat: g.clone(),
                member: peer.clone(),
                change: MembershipChange::Joined,
            }),
            change(DomainEvent::KeyChanged {
                mid: peer.clone(),
                fingerprint: Some(KeyFingerprint("ab cd".into())),
            }),
            change(DomainEvent::MissedCall {
                chat: chat(&peer),
                caller: peer.clone(),
                at,
            }),
        ];
        let cursor = SyncCursor {
            revision: 42,
            ..SyncCursor::default()
        };
        let applied = store
            .apply_sync(changes.clone(), cursor.clone())
            .await
            .unwrap();
        assert_eq!(applied.len(), 5);
        assert_eq!(store.cursor().await.unwrap(), cursor);
        let members = store
            .chat(&g)
            .await
            .unwrap()
            .unwrap()
            .group
            .unwrap()
            .members;
        assert_eq!(members.get(&peer), Some(&at));
        let reactions = store.message(id(1)).await.unwrap().unwrap().reactions;
        assert_eq!(reactions[0].at, at);

        // Replaying the same batch changes nothing; only the stateless missed call remains.
        let next = SyncCursor {
            revision: 43,
            ..SyncCursor::default()
        };
        let replayed = store.apply_sync(changes, next.clone()).await.unwrap();
        assert!(matches!(
            replayed.as_slice(),
            [DomainEvent::MissedCall { .. }]
        ));
        assert_eq!(store.cursor().await.unwrap(), next);

        let removed = store
            .apply_sync(
                vec![change(DomainEvent::ChatRemoved { chat: g.clone() })],
                next,
            )
            .await
            .unwrap();
        assert_eq!(removed.len(), 1);
        assert_eq!(store.chat(&g).await.unwrap(), None);
    }

    #[tokio::test]
    async fn req_seq_is_per_counter_never_reused_and_never_wraps() {
        let store = FakeStore::new();
        let shared = store.clone();
        assert_eq!(store.next_req_seq("talk").await.unwrap(), 0);
        assert_eq!(shared.next_req_seq("talk").await.unwrap(), 1);
        assert_eq!(store.next_req_seq("obs").await.unwrap(), 0);
        assert_eq!(store.next_req_seq("talk").await.unwrap(), 2);

        store
            .lock()
            .req_seq
            .insert("talk".into(), i64::from(i32::MAX));
        assert_eq!(store.next_req_seq("talk").await.unwrap(), i32::MAX);
        assert_eq!(
            store.next_req_seq("talk").await,
            Err(StoreError::ReqSeqExhausted("talk".into()))
        );
    }

    #[tokio::test]
    async fn store_req_seq_issues_line_api_values_from_the_store() {
        use line_api::ReqSeq;

        use crate::store::{StoreReqSeq, TALK_REQ_SEQ_COUNTER};

        let store = FakeStore::new();
        // Values already allocated (e.g. before a restart) are never issued again.
        store.next_req_seq(TALK_REQ_SEQ_COUNTER).await.unwrap();
        store.next_req_seq(TALK_REQ_SEQ_COUNTER).await.unwrap();

        let source = StoreReqSeq::talk(store.clone());
        let first = ReqSeq::next(&source).await.unwrap();
        let second = ReqSeq::next(&StoreReqSeq::talk(store.clone()))
            .await
            .unwrap();
        assert_eq!((first.get(), second.get()), (2, 3));
        assert!(second > first);
        // The adapter consumed the store's counter: a direct allocation continues after it.
        assert_eq!(store.next_req_seq(TALK_REQ_SEQ_COUNTER).await.unwrap(), 4);
        // Other counters are independent.
        let obs = StoreReqSeq::new(store.clone(), "obs");
        assert_eq!(ReqSeq::next(&obs).await.unwrap().get(), 0);

        store
            .lock()
            .req_seq
            .insert(TALK_REQ_SEQ_COUNTER.into(), i64::from(i32::MAX) + 1);
        assert_eq!(
            ReqSeq::next(&source).await,
            Err(StoreError::ReqSeqExhausted(TALK_REQ_SEQ_COUNTER.into()))
        );
    }
}
