//! In-memory [`Store`](super::Store) for tests and the demo backend.

use std::collections::{BTreeMap, BTreeSet, btree_map::Entry};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use line_core::{
    Chat, ChatEncryption, ChatId, ChatKind, ChatListEntry, ClientMsgId, Contact, ContentType,
    DomainEvent, EmojiPackage, GroupExtra, HISTORY_PAGE_SIZE, HistoryCursor, HistoryPage,
    HistoryRequest, KeyFingerprint, MembershipChange, Message, MessageId, Mid, OutboxEntry,
    PickerCatalog, PlaintextConsent, Profile, RECENT_STICKERS, Reaction, ReactionKind, ReadMarker,
    SearchHit, SearchQuery, SendState, Settings, Sticker, StickerPackage, Timestamp,
};
use line_protocol::e2ee::{KeyId, Secret32};

use super::sticker::{RECEIVED_SCAN, distinct_recent};
use super::{
    AccountRepo, AttachmentRecord, CacheKind, ChatRepo, ContactRepo, E2eeRepo, MediaKeyRepo,
    MediaRepo, MessageRepo, OutboxRepo, ReplayCheck, StickerRepo, StoreError, SyncChange, SyncRepo,
    Upsert, preview, search_hit,
};
use crate::sync::SyncCursor;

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
    media_keys: BTreeMap<MessageId, [u8; 32]>,
    /// `(mid, keyId)` → public key, first seen, fetched.
    peer_keys: BTreeMap<(Mid, KeyId), ([u8; 32], Timestamp, Timestamp)>,
    tofu: BTreeMap<Mid, (KeyId, [u8; 32])>,
    group_keys: BTreeMap<(ChatId, KeyId), [u8; 32]>,
    nonces: BTreeMap<ChatId, u64>,
    /// `(chat, from, salt)` → message, seen at.
    replay: BTreeMap<(ChatId, Mid, Vec<u8>), (MessageId, Timestamp)>,
    attachments: BTreeMap<MessageId, AttachmentRecord>,
    /// `media_cache`: path → (bytes, last access).
    media_cache: BTreeMap<String, (u64, Timestamp)>,
    sticker_packages: Vec<(StickerPackage, Option<Timestamp>)>,
    emoji_packages: Vec<(EmojiPackage, Option<Timestamp>)>,
    /// `recent_sticker`: newest first, one per `(package_id, sticker_id)`.
    recent_stickers: Vec<(Sticker, Timestamp)>,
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
                self.attachments.remove(&mid);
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
            DomainEvent::MissedCall { .. } | DomainEvent::OwnKeyChanged => true,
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
        let mut hits: Vec<SearchHit> = self
            .messages
            .values()
            .filter(|m| !m.unsent)
            .filter(|m| query.chat.as_ref().is_none_or(|c| *c == m.chat))
            .filter_map(|m| {
                let text = m.text.as_ref()?.expose();
                search_hit(
                    m.chat.clone(),
                    m.id,
                    m.from.clone(),
                    m.created_at,
                    text,
                    &needle,
                )
            })
            .collect();
        hits.sort_by_key(|hit| std::cmp::Reverse((hit.at, hit.message)));
        hits.truncate(query.limit as usize);
        hits
    }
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

impl MediaKeyRepo for FakeStore {
    async fn put_media_key(
        &self,
        message: MessageId,
        key_material: &Secret32,
    ) -> Result<(), StoreError> {
        self.lock()
            .media_keys
            .insert(message, *key_material.expose());
        Ok(())
    }

    async fn media_key(&self, message: MessageId) -> Result<Option<Secret32>, StoreError> {
        Ok(self
            .lock()
            .media_keys
            .get(&message)
            .map(|bytes| Secret32::from_bytes(*bytes)))
    }
}

impl E2eeRepo for FakeStore {
    async fn peer_key(&self, mid: &Mid, key_id: KeyId) -> Result<Option<[u8; 32]>, StoreError> {
        Ok(self
            .lock()
            .peer_keys
            .get(&(mid.clone(), key_id))
            .map(|(public, ..)| *public))
    }

    async fn put_peer_key(
        &self,
        mid: &Mid,
        key_id: KeyId,
        public: &[u8; 32],
        at: Timestamp,
    ) -> Result<(), StoreError> {
        let mut inner = self.lock();
        let entry = inner
            .peer_keys
            .entry((mid.clone(), key_id))
            .or_insert((*public, at, at));
        entry.0 = *public;
        entry.2 = at;
        Ok(())
    }

    async fn tofu_key(&self, mid: &Mid) -> Result<Option<(KeyId, [u8; 32])>, StoreError> {
        Ok(self.lock().tofu.get(mid).copied())
    }

    async fn record_key_change(
        &self,
        mid: &Mid,
        key_id: KeyId,
        public: &[u8; 32],
        fingerprint: &KeyFingerprint,
        _at: Timestamp,
    ) -> Result<(), StoreError> {
        let mut inner = self.lock();
        inner.tofu.insert(mid.clone(), (key_id, *public));
        inner
            .fingerprints
            .insert(mid.clone(), Some(fingerprint.clone()));
        Ok(())
    }

    async fn group_key(
        &self,
        chat: &ChatId,
        group_key_id: KeyId,
    ) -> Result<Option<Secret32>, StoreError> {
        Ok(self
            .lock()
            .group_keys
            .get(&(chat.clone(), group_key_id))
            .map(|bytes| Secret32::from_bytes(*bytes)))
    }

    async fn put_group_key(
        &self,
        chat: &ChatId,
        group_key_id: KeyId,
        key: &Secret32,
        _at: Timestamp,
    ) -> Result<(), StoreError> {
        self.lock()
            .group_keys
            .insert((chat.clone(), group_key_id), *key.expose());
        Ok(())
    }

    async fn next_nonce(&self, chat: &ChatId) -> Result<u64, StoreError> {
        let mut inner = self.lock();
        let next = inner.nonces.entry(chat.clone()).or_insert(1);
        let value = *next;
        *next += 1;
        Ok(value)
    }

    async fn check_replay(
        &self,
        chat: &ChatId,
        from: &Mid,
        salt: &[u8],
        message: MessageId,
        at: Timestamp,
    ) -> Result<ReplayCheck, StoreError> {
        let mut inner = self.lock();
        Ok(
            match inner
                .replay
                .entry((chat.clone(), from.clone(), salt.to_vec()))
            {
                Entry::Vacant(slot) => {
                    slot.insert((message, at));
                    ReplayCheck::New
                }
                Entry::Occupied(seen) if seen.get().0 == message => ReplayCheck::Same,
                Entry::Occupied(_) => ReplayCheck::Replay,
            },
        )
    }

    async fn prune_replay(&self, before: Timestamp) -> Result<(), StoreError> {
        self.lock().replay.retain(|_, (_, seen)| *seen >= before);
        Ok(())
    }
}

impl MediaRepo for FakeStore {
    async fn attachment(&self, message: MessageId) -> Result<Option<AttachmentRecord>, StoreError> {
        Ok(self.lock().attachments.get(&message).cloned())
    }

    async fn upsert_attachment(&self, record: AttachmentRecord) -> Result<(), StoreError> {
        let mut inner = self.lock();
        if !inner.messages.contains_key(&record.message) {
            return Err(StoreError::NotFound);
        }
        inner.attachments.insert(record.message, record);
        Ok(())
    }

    async fn touch_cache(
        &self,
        path: &str,
        _kind: CacheKind,
        bytes: u64,
        at: Timestamp,
    ) -> Result<(), StoreError> {
        self.lock().media_cache.insert(path.to_owned(), (bytes, at));
        Ok(())
    }

    async fn cache_total(&self) -> Result<u64, StoreError> {
        Ok(self
            .lock()
            .media_cache
            .values()
            .map(|(bytes, _)| bytes)
            .sum())
    }

    async fn oldest_cache_entry(&self) -> Result<Option<(String, u64)>, StoreError> {
        Ok(self
            .lock()
            .media_cache
            .iter()
            .min_by_key(|(path, (_, at))| (*at, *path))
            .map(|(path, (bytes, _))| (path.clone(), *bytes)))
    }

    async fn remove_cache_entry(&self, path: &str) -> Result<(), StoreError> {
        let mut inner = self.lock();
        inner.media_cache.remove(path);
        for record in inner.attachments.values_mut() {
            if record.local_path.as_deref() == Some(path) {
                record.local_path = None;
            }
            if record.thumb_path.as_deref() == Some(path) {
                record.thumb_path = None;
            }
        }
        Ok(())
    }
}

/// Whether a package stored with `valid_until` is still owned at `now`.
fn unexpired(valid_until: Option<Timestamp>, now: Timestamp) -> bool {
    valid_until.is_none_or(|until| until > now)
}

impl StickerRepo for FakeStore {
    async fn replace_sticker_packages(
        &self,
        packages: Vec<(StickerPackage, Option<Timestamp>)>,
        _at: Timestamp,
    ) -> Result<(), StoreError> {
        self.lock().sticker_packages = packages;
        Ok(())
    }

    async fn replace_emoji_packages(
        &self,
        packages: Vec<(EmojiPackage, Option<Timestamp>)>,
        _at: Timestamp,
    ) -> Result<(), StoreError> {
        self.lock().emoji_packages = packages;
        Ok(())
    }

    async fn record_sticker_use(&self, sticker: &Sticker, at: Timestamp) -> Result<(), StoreError> {
        let mut inner = self.lock();
        let recent = &mut inner.recent_stickers;
        recent.retain(|(s, _)| {
            (&s.package_id, &s.sticker_id) != (&sticker.package_id, &sticker.sticker_id)
        });
        let at_or_after = recent.partition_point(|(_, used)| *used > at);
        recent.insert(at_or_after, (sticker.clone(), at));
        recent.truncate(RECENT_STICKERS);
        Ok(())
    }

    async fn picker(&self, now: Timestamp) -> Result<PickerCatalog, StoreError> {
        let inner = self.lock();
        let mut received: Vec<&Message> = match inner.me() {
            Some(me) => inner
                .messages
                .values()
                .filter(|m| m.content_type == ContentType::Sticker && m.from != *me && !m.unsent)
                .collect(),
            None => Vec::new(),
        };
        received.sort_by_key(|m| std::cmp::Reverse((m.created_at, m.id)));
        received.truncate(usize::try_from(RECEIVED_SCAN).unwrap_or(usize::MAX));
        Ok(PickerCatalog {
            stickers: inner
                .sticker_packages
                .iter()
                .filter(|(_, until)| unexpired(*until, now))
                .map(|(package, _)| package.clone())
                .collect(),
            emojis: inner
                .emoji_packages
                .iter()
                .filter(|(_, until)| unexpired(*until, now))
                .map(|(package, _)| package.clone())
                .collect(),
            recent_used: inner
                .recent_stickers
                .iter()
                .map(|(sticker, _)| sticker.clone())
                .collect(),
            recent_received: distinct_recent(
                received
                    .into_iter()
                    .filter_map(|m| m.metadata.sticker().ok().flatten()),
            ),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::contract::{TestStore, store_contract_tests};
    use crate::store::contract_e2ee::{TestE2eeStore, e2ee_contract_tests};
    use crate::store::contract_media::media_contract_tests;
    use crate::store::contract_sticker::sticker_contract_tests;

    impl TestStore for FakeStore {
        async fn set_next_req_seq(&self, counter: &str, next: i64) {
            self.lock().req_seq.insert(counter.to_owned(), next);
        }

        async fn close(&self) {}
    }

    impl TestE2eeStore for FakeStore {
        async fn peer_key_first_seen(&self, mid: &Mid, key_id: KeyId) -> Option<Timestamp> {
            self.lock()
                .peer_keys
                .get(&(mid.clone(), key_id))
                .map(|(_, first_seen, _)| *first_seen)
        }
    }

    async fn open() -> ((), FakeStore) {
        ((), FakeStore::new())
    }

    store_contract_tests!(open);
    e2ee_contract_tests!(open);
    media_contract_tests!(open);
    sticker_contract_tests!(open);
}
