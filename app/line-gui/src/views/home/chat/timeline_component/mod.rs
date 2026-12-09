//! The timeline of the open chat (issue #20): its messages in our own bubbles.
//!
//! The rows come from [`rows::build`]; a `list` with a bottom-aligned `ListState` follows the
//! newest message (gpui-ce.md §5.3). Store changes are applied with one `splice` per rebuild
//! ([`rows::diff`]), so a page loaded above keeps the visible rows in place and changed rows
//! are remeasured. Scrolling to the top loads the next older page. `MarkRead` is sent only
//! while the newest row is visible and the window is active (gpui-ce.md §8.3). Stickers,
//! photos and files (issue #22) are fetched as their rows come into view ([`media`]). Message
//! texts are selectable ([`message_text`]); a bubble's menu and its hover action bar reply,
//! react, copy and unsend (issue #54, [`actions`]).

mod actions;
mod bubble;
mod media;
mod message_text;
mod rich;
mod rows;
mod text;

use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
};

use chrono::Local;
use gpui::{
    Context, Entity, FollowMode, IntoElement, ListAlignment, ListState, ParentElement as _, Render,
    Styled as _, Subscription, Window, div, list, prelude::FluentBuilder as _, px,
};
use gpui_component::h_flex;
use line_core::{
    ChatId, ChatKind, ChatListEntry, DEFAULT_FONT_SIZE, HISTORY_PAGE_SIZE, HistoryCursor,
    HistoryRequest, MediaRequest, MediaSource, MediaVariant, MessageId, Mid,
};
use line_ipc::{Request, RequestError, Response};
use tracing::{debug, warn};

use crate::components::empty_state;
use crate::system::ipc::Daemon;
use crate::system::media as media_files;
use crate::system::store::{Connection, NoticeKind, RevealMessage, Store};
use crate::{strings, theme::ActiveTokens as _};

use actions::{Hover, RowContext};
use rows::Row;

/// The messages of the open chat, newest at the bottom.
pub struct TimelineView {
    store: Entity<Store>,
    list: ListState,
    /// Rows of the shown chat, oldest first.
    rows: Rc<Vec<Row>>,
    /// The chat the list state shows.
    shown: Option<ChatId>,
    /// Chats whose newest page is on its way.
    loading: HashSet<ChatId>,
    /// The older page on its way.
    loading_older: Option<(ChatId, HistoryCursor)>,
    /// Chats whose history the daemon refused on this connection.
    failed: HashSet<ChatId>,
    /// Senders whose contact was requested on this connection.
    contacts_requested: HashSet<Mid>,
    /// The newest message each chat was marked read up to by this view.
    marked: HashMap<ChatId, MessageId>,
    /// A search hit to scroll to.
    reveal: Option<RevealMessage>,
    /// The bubble the pointer is over, and the one whose action bar it is over.
    hover_line: Option<MessageId>,
    hover_bar: Option<MessageId>,
    /// The bubble whose action bar has a picker or menu open: its bar stays.
    pinned: Option<MessageId>,
    connection: Connection,
    /// The font size the rows were measured with (ui-oklch.md §6: remeasure after a change).
    font_size: u8,
    _subscriptions: [Subscription; 4],
}

impl TimelineView {
    /// Shows the chat selected in `store`.
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let list = ListState::new(0, ListAlignment::Bottom, px(600.));
        list.set_follow_mode(FollowMode::Tail);
        let view = cx.entity().downgrade();
        list.set_scroll_handler(move |_, window, cx| {
            // The list state is borrowed while this runs; look at it after the scroll.
            let view = view.clone();
            window.defer(cx, move |window, cx| {
                let _ = view.update(cx, |this, cx| this.after_layout(window, cx));
            });
        });
        let _subscriptions = [
            cx.observe_in(&store, window, |this, store, window, cx| {
                this.sync(&store, window, cx);
                cx.notify();
            }),
            cx.subscribe_in(
                &store,
                window,
                |this, _, event: &RevealMessage, window, cx| {
                    this.reveal = Some(event.clone());
                    cx.on_next_frame(window, |this, window, cx| this.after_layout(window, cx));
                },
            ),
            cx.observe_window_activation(window, |this, window, cx| this.after_layout(window, cx)),
            cx.observe(&media_files::files(cx), |_, _, cx| cx.notify()),
        ];
        Self {
            store,
            list,
            rows: Rc::default(),
            shown: None,
            loading: HashSet::new(),
            loading_older: None,
            failed: HashSet::new(),
            contacts_requested: HashSet::new(),
            marked: HashMap::new(),
            reveal: None,
            hover_line: None,
            hover_bar: None,
            pinned: None,
            connection: Connection::default(),
            font_size: DEFAULT_FONT_SIZE,
            _subscriptions,
        }
    }

    /// Fetches what the selected chat needs and brings the rows and the list state up to date.
    fn sync(&mut self, store: &Entity<Store>, window: &mut Window, cx: &mut Context<Self>) {
        let connection = store.read(cx).connection();
        if connection != self.connection {
            self.connection = connection;
            if connection == Connection::Online {
                // A new connection: retry what failed and refresh names.
                self.failed.clear();
                self.contacts_requested.clear();
                self.marked.clear();
            }
        }
        let font_size = store.read(cx).settings().font_size;
        if font_size != self.font_size {
            self.font_size = font_size;
            self.list.remeasure();
        }
        let Some(entry) = store.read(cx).selected().cloned() else {
            self.rows = Rc::default();
            self.shown = None;
            return;
        };
        if store.read(cx).timeline(&entry.chat).is_none() {
            self.load_history(&entry.chat, cx);
        }
        self.request_people(store, &entry, cx);
        let today = Local::now().date_naive();
        let rows = rows::build(store.read(cx), &entry, today);
        if self.shown.as_ref() != Some(&entry.chat) {
            self.list.reset(rows.len());
            self.list.set_follow_mode(FollowMode::Tail);
            self.shown = Some(entry.chat.clone());
            (self.hover_line, self.hover_bar, self.pinned) = (None, None, None);
        } else {
            let (replaced, count, changed) = rows::diff(&self.rows, &rows);
            if !replaced.is_empty() || count > 0 {
                self.list.splice(replaced, count);
            }
            for ix in changed {
                self.list.remeasure_items(ix..ix + 1);
            }
        }
        self.rows = Rc::new(rows);
        cx.on_next_frame(window, |this, window, cx| this.after_layout(window, cx));
    }

    /// Runs after the list was laid out: scrolls to a pending search hit, loads the next
    /// older page when the top is visible, and marks the chat read when the newest row is
    /// visible in the active window.
    fn after_layout(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.store.read(cx).selected().cloned() else {
            return;
        };
        if self.shown.as_ref() != Some(&entry.chat) || self.rows.is_empty() {
            return;
        }
        let older = self
            .store
            .read(cx)
            .timeline(&entry.chat)
            .and_then(|timeline| timeline.older());

        if let Some(reveal) = self.reveal.clone().filter(|r| r.chat == entry.chat) {
            let key = rows::RowKey::Message(reveal.message);
            if let Some(ix) = self.rows.iter().position(|row| row.key == key) {
                self.list.set_follow_mode(FollowMode::Normal);
                self.list.scroll_to_reveal_item(ix);
                self.reveal = None;
                cx.notify();
            } else if let Some(cursor) = older.filter(|cursor| cursor.created_at >= reveal.at) {
                // The hit is older than everything loaded: page back towards it.
                self.load_older(&entry.chat, cursor, cx);
            } else {
                self.reveal = None;
            }
        }

        if let Some(cursor) = older
            && self.list.item_is_above_viewport(0) == Some(false)
        {
            self.load_older(&entry.chat, cursor, cx);
        }

        let newest_visible = self.list.item_is_below_viewport(self.rows.len() - 1) == Some(false);
        if newest_visible && window.is_window_active() && entry.unread > 0 {
            self.mark_read(&entry, cx);
        }
    }

    fn mark_read(&mut self, entry: &ChatListEntry, cx: &mut Context<Self>) {
        let Some(newest) = self
            .store
            .read(cx)
            .timeline(&entry.chat)
            .and_then(|timeline| timeline.messages().last())
            .map(|message| message.id)
        else {
            return;
        };
        if self.marked.get(&entry.chat) == Some(&newest) {
            return;
        }
        self.marked.insert(entry.chat.clone(), newest);
        let reply = cx.global::<Daemon>().request(Request::MarkRead {
            chat: entry.chat.clone(),
            up_to: newest,
        });
        let chat = entry.chat.clone();
        cx.spawn(async move |this, cx| {
            if let Err(error) = reply.await {
                debug!("MarkRead failed: {error}");
                // Try again the next time the newest row is seen.
                let _ = this.update(cx, |this, _| this.marked.remove(&chat));
            }
        })
        .detach();
    }

    fn load_history(&mut self, chat: &ChatId, cx: &mut Context<Self>) {
        if self.connection != Connection::Online
            || self.failed.contains(chat)
            || !self.loading.insert(chat.clone())
        {
            return;
        }
        let reply = cx
            .global::<Daemon>()
            .request(Request::LoadHistory(HistoryRequest {
                chat: chat.clone(),
                before: None,
                limit: HISTORY_PAGE_SIZE,
            }));
        let chat = chat.clone();
        cx.spawn(async move |this, cx| {
            let reply = reply.await;
            this.update(cx, |this, cx| {
                this.loading.remove(&chat);
                match reply {
                    Ok(Response::History(page)) => {
                        this.store
                            .update(cx, |store, cx| store.apply_history(page, None, cx));
                    }
                    Ok(_) => {
                        warn!("the daemon answered a history request with another kind");
                        this.failed.insert(chat);
                    }
                    // Loaded again once the connection is back.
                    Err(RequestError::Disconnected) => {}
                    Err(error) => {
                        debug!("history request failed: {error}");
                        this.failed.insert(chat);
                    }
                }
                cx.notify();
            })
        })
        .detach();
    }

    /// Loads the page before `cursor`, once at a time.
    fn load_older(&mut self, chat: &ChatId, cursor: HistoryCursor, cx: &mut Context<Self>) {
        if self.connection != Connection::Online || self.loading_older.is_some() {
            return;
        }
        self.loading_older = Some((chat.clone(), cursor));
        let reply = cx
            .global::<Daemon>()
            .request(Request::LoadHistory(HistoryRequest {
                chat: chat.clone(),
                before: Some(cursor),
                limit: HISTORY_PAGE_SIZE,
            }));
        cx.spawn(async move |this, cx| {
            let reply = reply.await;
            this.update(cx, |this, cx| {
                this.loading_older = None;
                match reply {
                    Ok(Response::History(page)) => {
                        this.store
                            .update(cx, |store, cx| store.apply_history(page, Some(cursor), cx));
                    }
                    Ok(_) => warn!("the daemon answered a history request with another kind"),
                    // The next scroll to the top asks again.
                    Err(error) => debug!("older history request failed: {error}"),
                }
                cx.notify();
            })
        })
        .detach();
        cx.notify();
    }

    /// Asks once per connection for the contacts of people the store cannot name, and for
    /// the pictures of group senders.
    fn request_people(
        &mut self,
        store: &Entity<Store>,
        entry: &ChatListEntry,
        cx: &mut Context<Self>,
    ) {
        let store_ref = store.read(cx);
        let Some(timeline) = store_ref.timeline(&entry.chat) else {
            return;
        };
        let mut people: HashSet<Mid> = timeline
            .messages()
            .iter()
            .map(|message| message.from.clone())
            .collect();
        // Notices name people who may not have written anything here.
        for notice in store_ref.notices(&entry.chat) {
            match &notice.kind {
                NoticeKind::KeyChanged { mid, .. } => people.insert(mid.clone()),
                NoticeKind::MissedCall { caller } => people.insert(caller.clone()),
                NoticeKind::Membership { member, .. } => people.insert(member.clone()),
            };
        }
        let unknown: Vec<Mid> = people
            .iter()
            .filter(|mid| store_ref.name_of(mid, entry).is_none())
            .filter(|mid| !self.contacts_requested.contains(*mid))
            .cloned()
            .collect();
        let group = entry.chat.kind() != ChatKind::Peer;
        let pictures: Vec<MediaRequest> = people
            .into_iter()
            .filter(|mid| group && store_ref.me() != Some(mid))
            .filter(|mid| {
                store_ref
                    .contact(mid)
                    .is_some_and(|contact| contact.picture_path.is_some())
            })
            .map(|mid| MediaRequest {
                source: MediaSource::Picture(mid),
                variant: MediaVariant::Thumbnail,
            })
            .collect();
        if !unknown.is_empty() {
            self.contacts_requested.extend(unknown.iter().cloned());
            let reply = cx
                .global::<Daemon>()
                .request(Request::GetContacts { mids: unknown });
            let store = self.store.downgrade();
            cx.spawn(async move |_, cx| match reply.await {
                Ok(Response::Contacts(contacts)) => {
                    let _ = store.update(cx, |store, cx| store.apply_contacts(contacts, cx));
                }
                Ok(_) => warn!("the daemon answered a contacts request with another kind"),
                Err(error) => debug!("contacts request failed: {error}"),
            })
            .detach();
        }
        media_files::files(cx).update(cx, |files, cx| {
            for picture in &pictures {
                files.fetch(picture, cx);
            }
        });
    }

    /// Starts a reply to `message` of the shown chat.
    fn reply(&mut self, message: MessageId, cx: &mut Context<Self>) {
        let Some(chat) = self.shown.clone() else {
            return;
        };
        self.store
            .update(cx, |store, cx| store.reply(chat, message, cx));
    }

    /// The pointer entered or left `message`'s line or action bar.
    fn set_hover(
        &mut self,
        message: MessageId,
        part: Hover,
        hovered: bool,
        cx: &mut Context<Self>,
    ) {
        let slot = match part {
            Hover::Line => &mut self.hover_line,
            Hover::Bar => &mut self.hover_bar,
        };
        if hovered {
            *slot = Some(message);
        } else if *slot == Some(message) {
            *slot = None;
        } else {
            return;
        }
        cx.notify();
    }

    /// A picker or menu of `message`'s action bar opened or closed.
    fn set_pinned(&mut self, message: MessageId, open: bool, cx: &mut Context<Self>) {
        if open {
            self.pinned = Some(message);
        } else if self.pinned == Some(message) {
            self.pinned = None;
        } else {
            return;
        }
        cx.notify();
    }
}

impl Render for TimelineView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let store = self.store.read(cx);
        let Some(entry) = store.selected() else {
            return div().into_any_element();
        };
        let loading_older = self
            .loading_older
            .as_ref()
            .is_some_and(|(chat, _)| *chat == entry.chat);
        match store.timeline(&entry.chat) {
            Some(_) if self.rows.is_empty() => {
                empty_state(strings::NO_MESSAGES, &t).into_any_element()
            }
            Some(_) => {
                let rows = self.rows.clone();
                let context = RowContext {
                    view: cx.entity().downgrade(),
                    bar: self.pinned.or(self.hover_bar).or(self.hover_line),
                };
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        list(self.list.clone(), move |ix, _, cx| {
                            bubble::render(ix, &rows[ix], &context, cx)
                        })
                        .size_full()
                        .py_2(),
                    )
                    .when(loading_older, |this| {
                        this.child(
                            h_flex().absolute().top_2().w_full().justify_center().child(
                                div()
                                    .px_3()
                                    .py_1()
                                    .rounded_full()
                                    .bg(t.surface_raised)
                                    .border_1()
                                    .border_color(t.border)
                                    .text_xs()
                                    .text_color(t.text_muted)
                                    .child(strings::LOADING_OLDER),
                            ),
                        )
                    })
                    .into_any_element()
            }
            None if self.failed.contains(&entry.chat) => {
                empty_state(strings::HISTORY_FAILED, &t).into_any_element()
            }
            None => empty_state(strings::LOADING_MESSAGES, &t).into_any_element(),
        }
    }
}
