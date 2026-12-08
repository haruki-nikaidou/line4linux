//! Main-thread state mirrored from the daemon. No I/O: the IPC thread feeds it through
//! [`crate::ipc::pump`], views fetch history and contacts and hand the answers in, views read
//! and observe it, and local UI state (the selected chat) lives next to it.

use std::collections::HashMap;

use gpui::{Context, EventEmitter};
use line_core::{
    AppEvent, ChatId, ChatListEntry, Contact, DaemonState, DomainEvent, HistoryPage, Message,
    MessageId, Mid, SessionState, Snapshot, Timestamp,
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
}

/// Emitted by the [`Store`] when the window should come to the front; the root view, which
/// owns the window, handles it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RaiseWindow {
    /// xdg-activation token for Wayland, when available.
    pub token: Option<String>,
}

/// The root store entity.
#[derive(Debug, Default)]
pub struct Store {
    connection: Connection,
    /// `None` until the first snapshot of the current connection arrived.
    daemon: Option<DaemonState>,
    /// Newest activity first.
    chats: Vec<ChatListEntry>,
    selected: Option<ChatId>,
    /// Loaded histories, per chat.
    timelines: HashMap<ChatId, Timeline>,
    /// Contacts seen in events or fetched for sender names.
    contacts: HashMap<Mid, Contact>,
}

impl EventEmitter<RaiseWindow> for Store {}

impl Store {
    /// The current connection state.
    pub fn connection(&self) -> Connection {
        self.connection
    }

    /// The daemon state from the latest snapshot and events, once a snapshot arrived.
    pub fn daemon(&self) -> Option<&DaemonState> {
        self.daemon.as_ref()
    }

    /// The chat list, newest activity first.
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
                let Snapshot { state, chats, .. } = *snapshot;
                self.daemon = Some(state);
                self.chats = chats;
                self.sort_chats();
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
        }
    }

    /// Events not listed here (outbox, login, reactions, read markers, settings) have no
    /// view in M1.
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
            AppEvent::Session(session) => {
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
            _ => {}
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
            DomainEvent::ContactUpdated(contact) => {
                self.contacts.insert(contact.mid.clone(), contact);
            }
            DomainEvent::ChatRemoved { chat } => {
                self.chats.retain(|row| row.chat != chat);
                self.timelines.remove(&chat);
            }
            _ => {}
        }
    }

    /// Newest activity first; the sort is stable, so equal times keep the daemon's order.
    fn sort_chats(&mut self) {
        self.chats
            .sort_by_key(|entry| std::cmp::Reverse(entry.last_activity));
    }

    /// The loaded messages of `chat`, if its history was fetched on this connection.
    pub fn timeline(&self, chat: &ChatId) -> Option<&Timeline> {
        self.timelines.get(chat)
    }

    /// Merges a history page (the answer to `Request::LoadHistory`) into its chat's timeline
    /// and notifies observers. Paging further back is M2 (issue #20).
    pub fn apply_history(&mut self, page: HistoryPage, cx: &mut Context<Self>) {
        let timeline = self.timelines.entry(page.chat).or_default();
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

    /// Our own mid, once logged in.
    pub fn me(&self) -> Option<&Mid> {
        match &self.daemon.as_ref()?.session {
            SessionState::LoggedIn { me } => Some(&me.mid),
            _ => None,
        }
    }
}

/// Sort key of messages: ascending `(created_at, id)`, as history pages are ordered.
fn key(message: &Message) -> (Timestamp, MessageId) {
    (message.created_at, message.id)
}

/// The loaded part of one chat's history, oldest first.
#[derive(Debug, Default)]
pub struct Timeline {
    messages: Vec<Message>,
}

impl Timeline {
    /// Messages, ascending by `(created_at, id)`.
    pub fn messages(&self) -> &[Message] {
        &self.messages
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext as _, TestAppContext};
    use line_core::{ChatEncryption, SessionState, SyncState, Timestamp};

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
            related: None,
            reactions: Vec::new(),
            read_count: None,
            e2ee: line_core::E2eeState::Plain,
            unsent: false,
            client_msg_id: None,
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
                HistoryPage {
                    chat: chat_id(1),
                    messages: vec![message(10, 100, "一"), message(11, 200, "二")],
                    older: None,
                },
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

    fn app(event: AppEvent) -> StoreEvent {
        StoreEvent::App(Box::new(event))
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

    #[gpui::test]
    fn pump_drains_the_bridge_into_the_store(cx: &mut TestAppContext) {
        let store = cx.new(|_| Store::default());
        let (ev_tx, ev_rx) = tokio::sync::mpsc::channel(crate::ipc::EVENT_CAPACITY);
        cx.update(|cx| crate::ipc::pump(ev_rx, store.downgrade(), cx));

        ev_tx
            .try_send(StoreEvent::Connection(Connection::Online))
            .unwrap();
        ev_tx
            .try_send(snapshot(vec![entry(1, "デモ", 1, 3)]))
            .unwrap();
        cx.run_until_parked();

        store.read_with(cx, |store, _| {
            assert_eq!(store.connection(), Connection::Online);
            assert_eq!(names(store), ["デモ"]);
        });
    }
}
