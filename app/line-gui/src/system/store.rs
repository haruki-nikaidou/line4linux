//! Main-thread state mirrored from the daemon. No I/O: the IPC thread feeds it through
//! [`crate::ipc::pump`], views fetch history and contacts and hand the answers in, views read
//! and observe it, and local UI state (the selected chat) lives next to it.

use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

use gpui::{Context, EventEmitter};
use line_core::{
    AppEvent, ChatId, ChatListEntry, Contact, DaemonState, DomainEvent, HistoryCursor, HistoryPage,
    KeyFingerprint, LoginStep, MembershipChange, Message, MessageId, Mid, OutboxEntry, Reaction,
    ReactionKind, SessionState, Settings, Snapshot, Timestamp,
};

/// The GUI's view of the daemon connection.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Connection {
    /// The first connection attempt is in progress.
    #[default]
    Connecting,
    /// Handshake done; the snapshot and live events flow.
    Online,
    /// The daemon is unreachable or the connection dropped; the IPC thread retries with backoff.
    Reconnecting,
    /// The daemon speaks another protocol version. Terminal: the IPC thread stopped retrying.
    VersionMismatch,
}

/// An event for the [`Store`], produced by the IPC thread.
#[derive(Debug)]
pub enum StoreEvent {
    /// The connection state changed.
    Connection(Connection),
    /// The daemon's full state; replaces everything mirrored so far.
    Snapshot(Box<Snapshot>),
    /// A change after the snapshot.
    App(Box<AppEvent>),
    /// The daemon asks to raise the window (tray, notification, second launch) and maybe
    /// open a chat.
    Activate {
        /// xdg-activation token, when the daemon got one.
        token: Option<String>,
        /// Chat to select.
        chat: Option<ChatId>,
    },
    /// The daemon quits (the tray's 「終了」); the GUI quits with it.
    Quit,
}

/// Emitted by the [`Store`] when the window should come to the front; the root view, which
/// owns the window, handles it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RaiseWindow {
    /// xdg-activation token for Wayland, when available.
    pub token: Option<String>,
}

/// Emitted by the [`Store`] when a message should be scrolled into view (a search hit); the
/// chat is already selected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevealMessage {
    /// The chat.
    pub chat: ChatId,
    /// The message.
    pub message: MessageId,
    /// Its time, to know how far back to page.
    pub at: Timestamp,
}

/// Emitted by the [`Store`] when the user chose to reply to a message; the composer takes
/// the keyboard focus.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplyRequested {
    /// The chat.
    pub chat: ChatId,
}

/// Something that happened in a chat without being a message, shown as a row in its
/// timeline. Notices are local: they come from live events and are gone after a restart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    /// Unique per GUI process, in arrival order.
    pub id: u64,
    /// When it happened (arrival time when the event carries none).
    pub at: Timestamp,
    /// What happened.
    pub kind: NoticeKind,
}

/// What a [`Notice`] reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoticeKind {
    /// The peer's Letter Sealing key changed (e2ee.md §16 D5).
    KeyChanged {
        /// The peer.
        mid: Mid,
        /// Fingerprint of the new key, when known.
        fingerprint: Option<KeyFingerprint>,
    },
    /// A call we did not answer.
    MissedCall {
        /// The caller.
        caller: Mid,
    },
    /// Someone joined, left, was invited or removed.
    Membership {
        /// The member concerned.
        member: Mid,
        /// What happened.
        change: MembershipChange,
    },
}

/// The root store entity.
#[derive(Debug, Default)]
pub struct Store {
    connection: Connection,
    /// `None` until the first snapshot of the current connection arrived.
    daemon: Option<DaemonState>,
    /// The latest login step: the running attempt's, or the error that ended the last one.
    login: Option<LoginStep>,
    settings: Settings,
    /// Pinned chats first, then newest activity first.
    chats: Vec<ChatListEntry>,
    selected: Option<ChatId>,
    /// Loaded histories, per chat.
    timelines: HashMap<ChatId, Timeline>,
    /// Local notices, per chat, oldest first.
    notices: HashMap<ChatId, Vec<Notice>>,
    next_notice: u64,
    /// Contacts seen in events or fetched for sender names.
    contacts: HashMap<Mid, Contact>,
    /// Messages not sent yet (or failed), oldest first.
    outbox: Vec<OutboxEntry>,
    /// The message each chat's composer replies to (local UI state).
    replies: HashMap<ChatId, MessageId>,
    /// The settings screen is open (local UI state).
    settings_open: bool,
    /// Our E2EE key changed on another device during this session (`OwnKeyChanged`): the
    /// banner asks the user to log in again.
    own_key_changed: bool,
    /// Counts `AppEvent::PickerUpdated`: a shown picker reloads its catalog when it changes.
    picker_generation: u64,
}

impl EventEmitter<RaiseWindow> for Store {}
impl EventEmitter<RevealMessage> for Store {}
impl EventEmitter<ReplyRequested> for Store {}

impl Store {
    /// The current connection state.
    pub fn connection(&self) -> Connection {
        self.connection
    }

    /// The daemon state from the latest snapshot and events, once a snapshot arrived.
    pub fn daemon(&self) -> Option<&DaemonState> {
        self.daemon.as_ref()
    }

    /// Whether the daemon has a LINE session.
    pub fn logged_in(&self) -> bool {
        self.me().is_some()
    }

    /// The latest login step. After a failed attempt this is its `LoginStep::Error` until the
    /// next attempt starts, also across the resync that follows the session change.
    pub fn login(&self) -> Option<&LoginStep> {
        self.login.as_ref()
    }

    /// The daemon's settings.
    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// Whether the settings screen replaces the chats or the login screens.
    pub fn settings_open(&self) -> bool {
        self.settings_open
    }

    /// Opens or closes the settings screen (local UI state). The end of a session closes
    /// it, so a logout shows the login screen.
    pub fn show_settings(&mut self, open: bool, cx: &mut Context<Self>) {
        if self.settings_open != open {
            self.settings_open = open;
            cx.notify();
        }
    }

    /// Whether our E2EE key changed on another device since this session began, so new
    /// sealed messages cannot be opened until the user logs in again.
    pub fn own_key_changed(&self) -> bool {
        self.own_key_changed
    }

    /// How often the owned sticker and emoji products were refreshed in this GUI run.
    pub fn picker_generation(&self) -> u64 {
        self.picker_generation
    }

    /// Closes the settings screen and drops the re-login notice when the session ends.
    fn session_changed(&mut self, session: &SessionState) {
        if !matches!(session, SessionState::LoggedIn { .. }) {
            self.own_key_changed = false;
            if self.logged_in() {
                self.settings_open = false;
            }
        }
    }

    /// The chat list: pinned chats first, then newest activity first.
    pub fn chats(&self) -> &[ChatListEntry] {
        &self.chats
    }

    /// The selected chat, if it still exists.
    pub fn selected(&self) -> Option<&ChatListEntry> {
        let selected = self.selected.as_ref()?;
        self.chats.iter().find(|entry| &entry.chat == selected)
    }

    /// Selects `chat` (local UI state; nothing is sent to the daemon).
    pub fn select(&mut self, chat: ChatId, cx: &mut Context<Self>) {
        if self.selected.as_ref() != Some(&chat) {
            self.selected = Some(chat);
            cx.notify();
        }
    }

    /// Selects `chat` and asks the timeline to scroll `message` (sent at `at`) into view.
    pub fn reveal(
        &mut self,
        chat: ChatId,
        message: MessageId,
        at: Timestamp,
        cx: &mut Context<Self>,
    ) {
        self.select(chat.clone(), cx);
        cx.emit(RevealMessage { chat, message, at });
    }

    /// Applies `events` in order and notifies observers once.
    pub fn apply_batch(
        &mut self,
        events: impl IntoIterator<Item = StoreEvent>,
        cx: &mut Context<Self>,
    ) {
        for event in events {
            self.apply(event, cx);
        }
        cx.notify();
    }

    fn apply(&mut self, event: StoreEvent, cx: &mut Context<Self>) {
        match event {
            StoreEvent::Connection(connection) => self.connection = connection,
            StoreEvent::Snapshot(snapshot) => {
                let Snapshot {
                    state,
                    login,
                    settings,
                    chats,
                    outbox,
                } = *snapshot;
                // The snapshot carries only a login in progress. The error that ended the
                // last attempt arrives just before the session change whose resync brings
                // this snapshot, so it stays until the user starts a new attempt.
                self.login = match login {
                    Some(step) => Some(step),
                    None if matches!(state.session, SessionState::LoggedIn { .. }) => None,
                    None => self
                        .login
                        .take()
                        .filter(|step| matches!(step, LoginStep::Error(_))),
                };
                if !matches!(state.session, SessionState::LoggedIn { .. }) {
                    self.notices.clear();
                    self.replies.clear();
                }
                self.session_changed(&state.session);
                self.daemon = Some(state);
                self.settings = settings;
                self.chats = chats;
                self.sort_chats();
                self.outbox = outbox;
                self.outbox.sort_by_key(|entry| entry.queued_at);
                // History may have moved while disconnected; views reload what they show.
                self.timelines.clear();
            }
            StoreEvent::App(event) => self.apply_app(*event),
            StoreEvent::Activate { token, chat } => {
                if chat.is_some() {
                    self.selected = chat;
                }
                cx.emit(RaiseWindow { token });
            }
            StoreEvent::Quit => cx.quit(),
        }
    }

    /// Applies an engine event (no gpui effects needed).
    fn apply_app(&mut self, event: AppEvent) {
        match event {
            AppEvent::ChatListUpdated(entry) => {
                match self.chats.iter_mut().find(|row| row.chat == entry.chat) {
                    Some(row) => *row = entry,
                    None => self.chats.push(entry),
                }
                self.sort_chats();
            }
            AppEvent::Domain(event) => self.apply_domain(event),
            AppEvent::LoginStep(step) => self.login = Some(step),
            AppEvent::Session(session) => {
                // A new attempt forgets the last one's error; a session ends the login.
                if matches!(
                    session,
                    SessionState::LoggingIn | SessionState::LoggedIn { .. }
                ) {
                    self.login = None;
                }
                self.session_changed(&session);
                if let Some(daemon) = &mut self.daemon {
                    daemon.session = session;
                }
            }
            AppEvent::Sync(sync) => {
                if let Some(daemon) = &mut self.daemon {
                    daemon.sync = sync;
                }
            }
            AppEvent::Keyring(keyring) => {
                if let Some(daemon) = &mut self.daemon {
                    daemon.keyring = keyring;
                }
            }
            AppEvent::Settings(settings) => self.settings = settings,
            AppEvent::PickerUpdated => self.picker_generation += 1,
            AppEvent::Outbox(entry) => {
                let id = entry.outgoing.client_msg_id;
                match self
                    .outbox
                    .iter_mut()
                    .find(|e| e.outgoing.client_msg_id == id)
                {
                    Some(existing) => *existing = entry,
                    None => {
                        let at = self
                            .outbox
                            .partition_point(|e| e.queued_at <= entry.queued_at);
                        self.outbox.insert(at, entry);
                    }
                }
            }
            AppEvent::OutboxRemoved { client_msg_id } => self
                .outbox
                .retain(|e| e.outgoing.client_msg_id != client_msg_id),
        }
    }

    fn apply_domain(&mut self, event: DomainEvent) {
        match event {
            // Only loaded timelines track messages; the chat list row arrives separately.
            DomainEvent::MessageUpserted(message) => {
                if let Some(timeline) = self.timelines.get_mut(&message.chat) {
                    timeline.upsert(message);
                }
            }
            DomainEvent::MessageUnsent { chat, message } => {
                if let Some(timeline) = self.timelines.get_mut(&chat) {
                    timeline.mark_unsent(message);
                }
            }
            DomainEvent::ReactionChanged {
                chat,
                message,
                actor,
                reaction,
            } => {
                if let Some(timeline) = self.timelines.get_mut(&chat) {
                    timeline.set_reaction(message, actor, reaction);
                }
            }
            DomainEvent::ContactUpdated(contact) => {
                self.contacts.insert(contact.mid.clone(), contact);
            }
            DomainEvent::ProfileUpdated(profile) => {
                if let Some(DaemonState {
                    session: SessionState::LoggedIn { me },
                    ..
                }) = &mut self.daemon
                    && me.mid == profile.mid
                {
                    *me = profile;
                }
            }
            DomainEvent::ChatRemoved { chat } => {
                self.chats.retain(|row| row.chat != chat);
                self.timelines.remove(&chat);
                self.notices.remove(&chat);
                self.replies.remove(&chat);
            }
            DomainEvent::KeyChanged { mid, fingerprint } => {
                // Shown in the 1:1 chat with the peer.
                if let Ok(chat) = ChatId::new(mid.clone()) {
                    self.notice(chat, now(), NoticeKind::KeyChanged { mid, fingerprint });
                }
            }
            DomainEvent::MissedCall { chat, caller, at } => {
                self.notice(chat, at, NoticeKind::MissedCall { caller });
            }
            DomainEvent::OwnKeyChanged => self.own_key_changed = true,
            DomainEvent::Membership {
                chat,
                member,
                change,
            } => self.notice(chat, now(), NoticeKind::Membership { member, change }),
            // Read counts arrive as upserts of our messages and unread counts as chat-list
            // rows; group details have no view yet.
            DomainEvent::Read(_) | DomainEvent::ChatUpdated(_) => {}
        }
    }

    fn notice(&mut self, chat: ChatId, at: Timestamp, kind: NoticeKind) {
        let id = self.next_notice;
        self.next_notice += 1;
        let notices = self.notices.entry(chat).or_default();
        let ix = notices.partition_point(|n| n.at <= at);
        notices.insert(ix, Notice { id, at, kind });
    }

    /// Pinned chats first, then newest activity first; the sort is stable, so equal keys
    /// keep the daemon's order.
    fn sort_chats(&mut self) {
        self.chats.sort_by_key(|entry| {
            (
                std::cmp::Reverse(entry.favorite),
                std::cmp::Reverse(entry.last_activity),
            )
        });
    }

    /// The loaded messages of `chat`, if its history was fetched on this connection.
    pub fn timeline(&self, chat: &ChatId) -> Option<&Timeline> {
        self.timelines.get(chat)
    }

    /// The local notices of `chat`, oldest first.
    pub fn notices(&self, chat: &ChatId) -> &[Notice] {
        self.notices.get(chat).map_or(&[], Vec::as_slice)
    }

    /// Merges a history page, the answer to `Request::LoadHistory` with `before`, into its
    /// chat's timeline and notifies observers. The newest page (`before == None`) starts a
    /// timeline; an older page continues paging only if it is the one the timeline asked for,
    /// so a page that arrives after a resync dropped the timeline is ignored.
    pub fn apply_history(
        &mut self,
        page: HistoryPage,
        before: Option<HistoryCursor>,
        cx: &mut Context<Self>,
    ) {
        let timeline = match before {
            None => self.timelines.entry(page.chat).or_insert_with(|| Timeline {
                messages: Vec::new(),
                older: page.older,
            }),
            Some(cursor) => match self.timelines.get_mut(&page.chat) {
                Some(timeline) if timeline.older == Some(cursor) => {
                    timeline.older = page.older;
                    timeline
                }
                _ => return,
            },
        };
        for message in page.messages {
            timeline.upsert(message);
        }
        cx.notify();
    }

    /// Remembers contacts (the answer to `Request::GetContacts`) and notifies observers.
    pub fn apply_contacts(&mut self, contacts: Vec<Contact>, cx: &mut Context<Self>) {
        for contact in contacts {
            self.contacts.insert(contact.mid.clone(), contact);
        }
        cx.notify();
    }

    /// A known contact.
    pub fn contact(&self, mid: &Mid) -> Option<&Contact> {
        self.contacts.get(mid)
    }

    /// The outbox entries of `chat`, oldest first.
    pub fn outbox(&self, chat: &ChatId) -> impl Iterator<Item = &OutboxEntry> {
        self.outbox
            .iter()
            .filter(move |entry| entry.outgoing.chat == *chat)
    }

    /// Every outbox entry, oldest first.
    pub fn outbox_entries(&self) -> &[OutboxEntry] {
        &self.outbox
    }

    /// The message `chat`'s composer replies to.
    pub fn reply_target(&self, chat: &ChatId) -> Option<MessageId> {
        self.replies.get(chat).copied()
    }

    /// Starts replying to `message` in `chat` and asks the composer to take the focus.
    pub fn reply(&mut self, chat: ChatId, message: MessageId, cx: &mut Context<Self>) {
        self.replies.insert(chat.clone(), message);
        cx.emit(ReplyRequested { chat });
        cx.notify();
    }

    /// Stops replying in `chat`.
    pub fn cancel_reply(&mut self, chat: &ChatId, cx: &mut Context<Self>) {
        if self.replies.remove(chat).is_some() {
            cx.notify();
        }
    }

    /// Our own mid, once logged in.
    pub fn me(&self) -> Option<&Mid> {
        match &self.daemon.as_ref()?.session {
            SessionState::LoggedIn { me } => Some(&me.mid),
            _ => None,
        }
    }

    /// The name to show for `mid` in `chat`: ours, the peer's (the chat's name), a contact's,
    /// or `None` when it is not known yet.
    pub fn name_of<'a>(&'a self, mid: &Mid, chat: &'a ChatListEntry) -> Option<&'a str> {
        if chat.chat.kind() == line_core::ChatKind::Peer && chat.chat.mid() == mid {
            return Some(&chat.name);
        }
        match &self.daemon.as_ref()?.session {
            SessionState::LoggedIn { me } if me.mid == *mid => Some(&me.display_name),
            _ => self.contacts.get(mid).map(Contact::name),
        }
    }
}

/// The local clock, for notices whose event carries no time.
fn now() -> Timestamp {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));
    Timestamp::from_millis(millis)
}

/// Sort key of messages: ascending `(created_at, id)`, as history pages are ordered.
fn key(message: &Message) -> (Timestamp, MessageId) {
    (message.created_at, message.id)
}

/// The loaded part of one chat's history, oldest first.
#[derive(Debug, Default)]
pub struct Timeline {
    messages: Vec<Message>,
    /// Cursor of the next older page; `None` once the beginning is loaded.
    older: Option<HistoryCursor>,
}

impl Timeline {
    /// Messages, ascending by `(created_at, id)`.
    pub fn messages(&self) -> &[Message] {
        &self.messages
    }

    /// Where the next older page starts; `None` once the beginning of the chat is loaded.
    pub fn older(&self) -> Option<HistoryCursor> {
        self.older
    }

    /// A loaded message.
    pub fn message(&self, id: MessageId) -> Option<&Message> {
        self.messages.iter().find(|m| m.id == id)
    }

    /// Replaces the message with the same id, or inserts it in order.
    fn upsert(&mut self, message: Message) {
        if let Some(existing) = self.messages.iter_mut().find(|m| m.id == message.id) {
            *existing = message;
        } else {
            let at = self.messages.partition_point(|m| key(m) < key(&message));
            self.messages.insert(at, message);
        }
    }

    fn mark_unsent(&mut self, id: MessageId) {
        if let Some(message) = self.messages.iter_mut().find(|m| m.id == id) {
            message.unsent = true;
        }
    }

    /// Sets, replaces or (with `None`) removes `actor`'s reaction.
    fn set_reaction(&mut self, id: MessageId, actor: Mid, reaction: Option<ReactionKind>) {
        let Some(message) = self.messages.iter_mut().find(|m| m.id == id) else {
            return;
        };
        let existing = message.reactions.iter().position(|r| r.from == actor);
        match (existing, reaction) {
            (Some(ix), None) => {
                message.reactions.remove(ix);
            }
            (Some(ix), Some(kind)) => message.reactions[ix].kind = kind,
            (None, Some(kind)) => message.reactions.push(Reaction {
                from: actor,
                at: now(),
                kind,
            }),
            (None, None) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext as _, TestAppContext};
    use line_core::{
        ChatEncryption, KickReason, LoginFailure, PredefinedReaction, Profile, SessionState,
        SyncState, Timestamp,
    };

    /// Synthetic group ids: `c` + 32 lowercase hex.
    fn chat_id(n: u8) -> ChatId {
        ChatId::parse(&format!("c{n:032x}")).unwrap()
    }

    fn entry(n: u8, name: &str, at: i64, unread: u32) -> ChatListEntry {
        ChatListEntry {
            chat: chat_id(n),
            name: name.to_owned(),
            has_picture: false,
            last_message: None,
            unread,
            encryption: ChatEncryption::Sealed,
            muted: false,
            favorite: false,
            last_activity: Timestamp::from_millis(at),
        }
    }

    fn snapshot(chats: Vec<ChatListEntry>) -> StoreEvent {
        StoreEvent::Snapshot(Box::new(Snapshot {
            chats,
            ..Snapshot::default()
        }))
    }

    fn mid(n: u8) -> Mid {
        Mid::parse(&format!("u{n:032x}")).unwrap()
    }

    fn message(id: i64, at: i64, text: &str) -> Message {
        Message {
            id: MessageId::new(id).unwrap(),
            chat: chat_id(1),
            from: mid(1),
            to: chat_id(1).mid().clone(),
            created_at: Timestamp::from_millis(at),
            content_type: line_core::ContentType::Text,
            text: Some(line_core::Redacted::new(text.to_owned())),
            metadata: line_core::ContentMetadata::default(),
            rich: None,
            related: None,
            reactions: Vec::new(),
            read_count: None,
            e2ee: line_core::E2eeState::Plain,
            unsent: false,
            client_msg_id: None,
        }
    }

    fn page(messages: Vec<Message>, older: Option<HistoryCursor>) -> HistoryPage {
        HistoryPage {
            chat: chat_id(1),
            messages,
            older,
        }
    }

    fn texts(store: &Store) -> Vec<&str> {
        store
            .timeline(&chat_id(1))
            .unwrap()
            .messages()
            .iter()
            .map(|m| m.text.as_ref().unwrap().expose().as_str())
            .collect()
    }

    /// A history page lands in its chat's timeline; later upserts and unsends from events
    /// update it in `(created_at, id)` order, and events for unloaded chats are ignored.
    #[gpui::test]
    fn history_page_then_live_upserts(cx: &mut TestAppContext) {
        let store = cx.new(|_| Store::default());
        store.update(cx, |store, cx| {
            store.apply_batch([snapshot(vec![entry(1, "A", 1, 0)])], cx);
            store.apply_history(
                page(vec![message(10, 100, "一"), message(11, 200, "二")], None),
                None,
                cx,
            );
        });
        store.read_with(cx, |store, _| assert_eq!(texts(store), ["一", "二"]));

        let mut late = message(13, 300, "三");
        late.chat = chat_id(2);
        store.update(cx, |store, cx| {
            store.apply_batch(
                [
                    app(AppEvent::Domain(DomainEvent::MessageUpserted(message(
                        12, 300, "三",
                    )))),
                    // Edited copy of an existing message replaces it in place.
                    app(AppEvent::Domain(DomainEvent::MessageUpserted(message(
                        10,
                        100,
                        "一（編集）",
                    )))),
                    app(AppEvent::Domain(DomainEvent::MessageUnsent {
                        chat: chat_id(1),
                        message: MessageId::new(11).unwrap(),
                    })),
                    // A chat whose history is not loaded is left alone.
                    app(AppEvent::Domain(DomainEvent::MessageUpserted(late))),
                ],
                cx,
            );
        });
        store.read_with(cx, |store, _| {
            assert_eq!(texts(store), ["一（編集）", "二", "三"]);
            let timeline = store.timeline(&chat_id(1)).unwrap();
            assert!(timeline.messages()[1].unsent);
            assert!(store.timeline(&chat_id(2)).is_none());
        });

        // A new snapshot (reconnect) drops loaded histories so views reload them.
        store.update(cx, |store, cx| {
            store.apply_batch([snapshot(vec![entry(1, "A", 1, 0)])], cx);
        });
        store.read_with(cx, |store, _| {
            assert!(store.timeline(&chat_id(1)).is_none())
        });
    }

    /// Older pages prepend and move the cursor; a page for a cursor the timeline no longer
    /// waits for (stale, or after a resync) is dropped.
    #[gpui::test]
    fn older_pages_continue_from_the_cursor(cx: &mut TestAppContext) {
        let store = cx.new(|_| Store::default());
        let first = HistoryCursor::before(&message(10, 100, ""));
        let second = HistoryCursor::before(&message(8, 50, ""));
        store.update(cx, |store, cx| {
            store.apply_batch([snapshot(vec![entry(1, "A", 1, 0)])], cx);
            store.apply_history(page(vec![message(10, 100, "三")], Some(first)), None, cx);
            store.apply_history(
                page(
                    vec![message(8, 50, "一"), message(9, 60, "二")],
                    Some(second),
                ),
                Some(first),
                cx,
            );
            // The same page again (a duplicate answer) no longer matches the cursor.
            store.apply_history(page(vec![message(7, 10, "零")], None), Some(first), cx);
        });
        store.read_with(cx, |store, _| {
            assert_eq!(texts(store), ["一", "二", "三"]);
            assert_eq!(store.timeline(&chat_id(1)).unwrap().older(), Some(second));
        });
        store.update(cx, |store, cx| {
            store.apply_history(page(vec![message(7, 10, "零")], None), Some(second), cx);
        });
        store.read_with(cx, |store, _| {
            assert_eq!(texts(store), ["零", "一", "二", "三"]);
            assert_eq!(store.timeline(&chat_id(1)).unwrap().older(), None);
        });
        // After a resync dropped the timeline, an older page in flight is ignored.
        store.update(cx, |store, cx| {
            store.apply_batch([snapshot(vec![entry(1, "A", 1, 0)])], cx);
            store.apply_history(page(vec![message(9, 60, "二")], None), Some(second), cx);
        });
        store.read_with(cx, |store, _| {
            assert!(store.timeline(&chat_id(1)).is_none())
        });
    }

    /// Reactions change on loaded messages; missed calls and key changes become notices in
    /// time order, and a logged-out snapshot clears them.
    #[gpui::test]
    fn reactions_and_notices(cx: &mut TestAppContext) {
        let store = cx.new(|_| Store::default());
        let peer = ChatId::new(mid(2)).unwrap();
        let love = Some(ReactionKind::Predefined(PredefinedReaction::Love));
        let fun = Some(ReactionKind::Predefined(PredefinedReaction::Fun));
        let react = |actor: u8, reaction: Option<ReactionKind>| {
            app(AppEvent::Domain(DomainEvent::ReactionChanged {
                chat: chat_id(1),
                message: MessageId::new(10).unwrap(),
                actor: mid(actor),
                reaction,
            }))
        };
        store.update(cx, |store, cx| {
            store.apply_batch([logged_in(vec![entry(1, "A", 1, 0)])], cx);
            store.apply_history(page(vec![message(10, 100, "一")], None), None, cx);
            store.apply_batch(
                [
                    react(2, love.clone()),
                    react(3, love.clone()),
                    react(2, fun.clone()),
                    react(3, None),
                    app(AppEvent::Domain(DomainEvent::MissedCall {
                        chat: peer.clone(),
                        caller: mid(2),
                        at: Timestamp::from_millis(500),
                    })),
                    app(AppEvent::Domain(DomainEvent::MissedCall {
                        chat: peer.clone(),
                        caller: mid(2),
                        at: Timestamp::from_millis(400),
                    })),
                    app(AppEvent::Domain(DomainEvent::KeyChanged {
                        mid: mid(2),
                        fingerprint: None,
                    })),
                ],
                cx,
            );
        });
        store.read_with(cx, |store, _| {
            let reactions = &store.timeline(&chat_id(1)).unwrap().messages()[0].reactions;
            assert_eq!(reactions.len(), 1);
            assert_eq!(
                (&reactions[0].from, &Some(reactions[0].kind.clone())),
                (&mid(2), &fun)
            );
            let notices = store.notices(&peer);
            let times: Vec<i64> = notices.iter().map(|n| n.at.millis()).collect();
            assert_eq!(&times[..2], [400, 500]);
            assert!(matches!(notices[2].kind, NoticeKind::KeyChanged { .. }));
        });
        store.update(cx, |store, cx| {
            store.apply_batch([snapshot(Vec::new())], cx);
        });
        store.read_with(cx, |store, _| assert!(store.notices(&peer).is_empty()));
    }

    fn app(event: AppEvent) -> StoreEvent {
        StoreEvent::App(Box::new(event))
    }

    fn profile() -> Profile {
        Profile {
            mid: mid(9),
            display_name: "自分".to_owned(),
            status_message: None,
            picture_path: None,
            region_code: None,
        }
    }

    fn logged_in(chats: Vec<ChatListEntry>) -> StoreEvent {
        let mut snapshot = Snapshot {
            chats,
            ..Snapshot::default()
        };
        snapshot.state.session = SessionState::LoggedIn { me: profile() };
        StoreEvent::Snapshot(Box::new(snapshot))
    }

    fn names(store: &Store) -> Vec<&str> {
        store.chats().iter().map(|row| row.name.as_str()).collect()
    }

    #[gpui::test]
    fn applies_a_batch_in_order_and_notifies_once(cx: &mut TestAppContext) {
        let store = cx.new(|_| Store::default());
        let notified = std::rc::Rc::new(std::cell::Cell::new(0));
        let _observer = cx.update(|cx| {
            let notified = notified.clone();
            cx.observe(&store, move |_, _| notified.set(notified.get() + 1))
        });

        store.update(cx, |store, cx| {
            store.apply_batch(
                [
                    StoreEvent::Connection(Connection::Online),
                    snapshot(vec![
                        entry(1, "グループA", 100, 0),
                        entry(2, "グループB", 300, 2),
                    ]),
                    app(AppEvent::ChatListUpdated(entry(1, "グループA", 400, 1))),
                    app(AppEvent::ChatListUpdated(entry(3, "グループC", 200, 0))),
                    app(AppEvent::Domain(DomainEvent::ChatRemoved {
                        chat: chat_id(2),
                    })),
                    app(AppEvent::Sync(SyncState::Live)),
                ],
                cx,
            );
        });
        cx.run_until_parked();

        assert_eq!(notified.get(), 1);
        store.read_with(cx, |store, _| {
            assert_eq!(store.connection(), Connection::Online);
            assert_eq!(names(store), ["グループA", "グループC"]);
            assert_eq!(store.chats()[0].unread, 1);
            assert_eq!(store.daemon().unwrap().sync, SyncState::Live);
        });
    }

    /// Pinned chats come first, each part ordered by last activity.
    #[gpui::test]
    fn pinned_chats_first(cx: &mut TestAppContext) {
        let store = cx.new(|_| Store::default());
        let mut pinned = entry(1, "ピン留め", 100, 0);
        pinned.favorite = true;
        store.update(cx, |store, cx| {
            store.apply_batch(
                [snapshot(vec![
                    entry(2, "新しい", 300, 0),
                    pinned,
                    entry(3, "古い", 50, 0),
                ])],
                cx,
            );
        });
        store.read_with(cx, |store, _| {
            assert_eq!(names(store), ["ピン留め", "新しい", "古い"])
        });
    }

    #[gpui::test]
    fn snapshot_replaces_state_and_keeps_a_surviving_selection(cx: &mut TestAppContext) {
        let store = cx.new(|_| Store::default());
        store.update(cx, |store, cx| {
            store.apply_batch(
                [snapshot(vec![entry(1, "A", 1, 0), entry(2, "B", 2, 0)])],
                cx,
            );
            store.select(chat_id(1), cx);
            // Reconnect: the new snapshot no longer has B and adds C.
            store.apply_batch(
                [
                    StoreEvent::Connection(Connection::Reconnecting),
                    StoreEvent::Connection(Connection::Online),
                    snapshot(vec![entry(1, "A", 1, 0), entry(3, "C", 5, 0)]),
                    app(AppEvent::Session(SessionState::UpgradeRequired)),
                ],
                cx,
            );
        });
        store.read_with(cx, |store, _| {
            assert_eq!(names(store), ["C", "A"]);
            assert_eq!(store.selected().map(|row| row.name.as_str()), Some("A"));
            assert_eq!(
                store.daemon().unwrap().session,
                SessionState::UpgradeRequired
            );
        });
    }

    /// The error that ended a login survives the resync after the session change, and a new
    /// attempt (or a session) clears it.
    #[gpui::test]
    fn login_error_survives_the_resync(cx: &mut TestAppContext) {
        let store = cx.new(|_| Store::default());
        let failed = LoginStep::Error(LoginFailure::Timeout);
        store.update(cx, |store, cx| {
            store.apply_batch(
                [
                    snapshot(Vec::new()),
                    app(AppEvent::Session(SessionState::LoggingIn)),
                    app(AppEvent::LoginStep(LoginStep::Pin {
                        pin: "123456".to_owned().into(),
                    })),
                    app(AppEvent::LoginStep(failed.clone())),
                    app(AppEvent::Session(SessionState::LoggedOut)),
                    snapshot(Vec::new()),
                ],
                cx,
            );
        });
        store.read_with(cx, |store, _| assert_eq!(store.login(), Some(&failed)));
        store.update(cx, |store, cx| {
            store.apply_batch([app(AppEvent::Session(SessionState::LoggingIn))], cx);
        });
        store.read_with(cx, |store, _| assert_eq!(store.login(), None));

        // A kick is a session state, not a login step.
        store.update(cx, |store, cx| {
            let mut kicked = Snapshot::default();
            kicked.state.session = SessionState::Kicked {
                reason: KickReason::OtherDevice,
            };
            store.apply_batch([StoreEvent::Snapshot(Box::new(kicked))], cx);
        });
        store.read_with(cx, |store, _| {
            assert_eq!(store.login(), None);
            assert!(!store.logged_in());
        });
    }

    /// The outbox follows the snapshot and the `Outbox` / `OutboxRemoved` events per chat, in
    /// queue order; a state change keeps the entry's place.
    #[gpui::test]
    fn outbox_mirrors_the_daemon(cx: &mut TestAppContext) {
        use line_core::{ClientMsgId, Outgoing, OutgoingContent, Redacted, SendState};

        let outbox_entry = |chat: u8, at: i64, state| OutboxEntry {
            outgoing: Outgoing {
                client_msg_id: ClientMsgId::new_random(),
                chat: chat_id(chat),
                content: OutgoingContent::Text {
                    text: Redacted::new("送信".into()),
                    mentions: Vec::new(),
                    sticons: Vec::new(),
                },
                reply_to: None,
            },
            queued_at: Timestamp::from_millis(at),
            state,
        };
        let failed = outbox_entry(
            1,
            20,
            SendState::Failed {
                reason: line_core::SendFailure::Network,
            },
        );
        let other = outbox_entry(2, 10, SendState::AwaitingConsent);
        let mut early = outbox_entry(1, 5, SendState::Queued);
        let store = cx.new(|_| Store::default());
        store.update(cx, |store, cx| {
            let snapshot = Snapshot {
                outbox: vec![failed.clone(), other.clone()],
                ..Snapshot::default()
            };
            store.apply_batch(
                [
                    StoreEvent::Snapshot(Box::new(snapshot)),
                    app(AppEvent::Outbox(early.clone())),
                ],
                cx,
            );
        });
        let ids = |store: &Store, chat: u8| -> Vec<ClientMsgId> {
            store
                .outbox(&chat_id(chat))
                .map(|e| e.outgoing.client_msg_id)
                .collect()
        };
        store.read_with(cx, |store, _| {
            assert_eq!(
                ids(store, 1),
                [early.outgoing.client_msg_id, failed.outgoing.client_msg_id]
            );
            assert_eq!(ids(store, 2), [other.outgoing.client_msg_id]);
        });
        early.state = SendState::Sending;
        store.update(cx, |store, cx| {
            store.apply_batch(
                [
                    app(AppEvent::Outbox(early.clone())),
                    app(AppEvent::OutboxRemoved {
                        client_msg_id: failed.outgoing.client_msg_id,
                    }),
                ],
                cx,
            );
        });
        store.read_with(cx, |store, _| {
            let entries: Vec<_> = store.outbox(&chat_id(1)).collect();
            assert_eq!(entries, [&early]);
        });
    }
}
