//! The timeline pane: the selected chat's header and a minimal read-only message list.
//!
//! Each message is one line (sender, time, body) in a plain bubble; the real bubble and the
//! composer replace this in M2 (issues #20, #21). The view fetches the newest history page and
//! unknown senders' contacts through [`Daemon`] and hands the answers to the [`Store`], which
//! also applies live upserts and unsends.

use std::{collections::HashSet, rc::Rc};

use chrono::Local;
use gpui::{
    App, Context, Entity, FollowMode, FontWeight, IntoElement, ListAlignment, ListState,
    ParentElement as _, Render, SharedString, Styled as _, Window, div, list,
    prelude::FluentBuilder as _, px, relative,
};
use gpui_component::{h_flex, v_flex};
use line_core::{
    ChatEncryption, ChatId, ChatKind, ChatListEntry, HISTORY_PAGE_SIZE, HistoryRequest, Mid,
};
use line_ipc::{Request, RequestError, Response};
use tracing::{debug, warn};

use crate::system::ipc::Daemon;
use crate::system::store::{Connection, Store};
use crate::{
    strings,
    theme::{ActiveTokens as _, Tokens},
    views::format,
};

/// One rendered message line.
struct Row {
    sender: SharedString,
    time: SharedString,
    body: SharedString,
    own: bool,
}

/// The pane right of the sidebar.
pub struct TimelineView {
    store: Entity<Store>,
    list: ListState,
    /// Rows of the shown chat, oldest first; rebuilt on every store change.
    rows: Rc<Vec<Row>>,
    /// The chat and row count the list state was last reset for.
    shown: Option<(ChatId, usize)>,
    /// Chats whose first history page is on its way.
    loading: HashSet<ChatId>,
    /// Chats whose history the daemon refused on this connection.
    failed: HashSet<ChatId>,
    /// Senders whose contact was requested on this connection.
    contacts_requested: HashSet<Mid>,
    connection: Connection,
}

impl TimelineView {
    /// Shows the chat selected in `store`.
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        cx.observe(&store, |this, store, cx| {
            this.sync(&store, cx);
            cx.notify();
        })
        .detach();
        let list = ListState::new(0, ListAlignment::Bottom, px(400.));
        list.set_follow_mode(FollowMode::Tail);
        Self {
            store,
            list,
            rows: Rc::default(),
            shown: None,
            loading: HashSet::new(),
            failed: HashSet::new(),
            contacts_requested: HashSet::new(),
            connection: Connection::default(),
        }
    }

    /// Fetches what the selected chat needs and rebuilds its rows.
    fn sync(&mut self, store: &Entity<Store>, cx: &mut Context<Self>) {
        let connection = store.read(cx).connection();
        if connection != self.connection {
            self.connection = connection;
            if connection == Connection::Online {
                // A new connection: retry what failed and refresh names.
                self.failed.clear();
                self.contacts_requested.clear();
            }
        }
        let Some(entry) = store.read(cx).selected().cloned() else {
            self.rows = Rc::default();
            self.shown = None;
            return;
        };
        if store.read(cx).timeline(&entry.chat).is_none() {
            self.load_history(&entry.chat, cx);
        }
        self.request_unknown_senders(store, &entry, cx);
        self.rows = Rc::new(rows(store.read(cx), &entry));
        let shown = (entry.chat, self.rows.len());
        if self.shown.as_ref() != Some(&shown) {
            self.list.reset(shown.1);
            self.shown = Some(shown);
        } else {
            self.list.remeasure();
        }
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
                            .update(cx, |store, cx| store.apply_history(page, cx));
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

    /// Asks once per connection for the contacts of senders the store cannot name.
    fn request_unknown_senders(
        &mut self,
        store: &Entity<Store>,
        entry: &ChatListEntry,
        cx: &mut Context<Self>,
    ) {
        let store = store.read(cx);
        let Some(timeline) = store.timeline(&entry.chat) else {
            return;
        };
        let mids: Vec<Mid> = timeline
            .messages()
            .iter()
            .map(|message| &message.from)
            .filter(|from| store.me() != Some(*from))
            .filter(|from| !is_peer(entry, from) && store.contact(from).is_none())
            .filter(|from| !self.contacts_requested.contains(*from))
            .cloned()
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        if mids.is_empty() {
            return;
        }
        self.contacts_requested.extend(mids.iter().cloned());
        let reply = cx.global::<Daemon>().request(Request::GetContacts { mids });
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
}

/// Whether `from` is the other party of a 1:1 chat, whose name is the chat's name.
fn is_peer(entry: &ChatListEntry, from: &Mid) -> bool {
    entry.chat.kind() == ChatKind::Peer && entry.chat.mid() == from
}

/// The rows of `entry`'s loaded timeline, oldest first.
fn rows(store: &Store, entry: &ChatListEntry) -> Vec<Row> {
    let Some(timeline) = store.timeline(&entry.chat) else {
        return Vec::new();
    };
    let now = Local::now();
    timeline
        .messages()
        .iter()
        .map(|message| {
            let own = store.me() == Some(&message.from);
            let sender = if own {
                strings::ME
            } else if is_peer(entry, &message.from) {
                entry.name.as_str()
            } else {
                store
                    .contact(&message.from)
                    .map_or(strings::UNKNOWN_SENDER, |contact| contact.name())
            };
            let body = if message.unsent {
                strings::UNSENT.to_owned()
            } else {
                format::body(message.content_type, message.text.as_ref())
            };
            Row {
                sender: SharedString::from(sender.to_owned()),
                time: format::stamp(message.created_at, now).into(),
                body: body.into(),
                own,
            }
        })
        .collect()
}

fn render_row(row: &Row, cx: &App) -> gpui::AnyElement {
    let t = cx.tokens();
    let (bg, fg) = if row.own {
        (t.bubble_self, t.bubble_self_text)
    } else {
        (t.bubble_other, t.bubble_other_text)
    };
    h_flex()
        .w_full()
        .px_4()
        .py_1()
        .when(row.own, |this| this.justify_end())
        .child(
            v_flex()
                .max_w(relative(0.75))
                .min_w_0()
                .px_3()
                .py_1p5()
                .rounded_lg()
                .bg(bg)
                .text_color(fg)
                // The other party's bubble is close to the background in the light theme
                // (ui-oklch.md §5.3), so it gets an outline.
                .when(!row.own, |this| this.border_1().border_color(t.border))
                .child(
                    h_flex()
                        .gap_2()
                        .text_xs()
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .truncate()
                                .child(row.sender.clone()),
                        )
                        .child(div().flex_shrink_0().child(row.time.clone())),
                )
                .child(div().truncate().child(row.body.clone())),
        )
        .into_any_element()
}

fn encryption_badge(encryption: ChatEncryption, t: &Tokens) -> Option<gpui::AnyElement> {
    match encryption {
        ChatEncryption::Unknown => None,
        ChatEncryption::Sealed => Some(
            div()
                .text_xs()
                .text_color(t.text_muted)
                .child(strings::ENCRYPTED)
                .into_any_element(),
        ),
        ChatEncryption::NotSealed(_) => Some(
            div()
                .px_1p5()
                .rounded_sm()
                .text_xs()
                .bg(t.warning)
                .text_color(t.on_warning)
                .child(strings::NOT_ENCRYPTED)
                .into_any_element(),
        ),
    }
}

impl Render for TimelineView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let pane = v_flex().flex_1().min_w_0().h_full().bg(t.bg);
        let centered = |text: &'static str| {
            v_flex()
                .flex_1()
                .items_center()
                .justify_center()
                .text_color(t.text_muted)
                .child(text)
        };
        let store = self.store.read(cx);
        let Some(entry) = store.selected() else {
            return pane.child(centered(strings::SELECT_CHAT));
        };
        let header = h_flex()
            .gap_3()
            .px_4()
            .py_3()
            .bg(t.surface)
            .border_b_1()
            .border_color(t.border)
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_lg()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(entry.name.clone()),
            )
            .children(encryption_badge(entry.encryption, &t));
        let body = match store.timeline(&entry.chat) {
            Some(_) if self.rows.is_empty() => centered(strings::NO_MESSAGES).into_any_element(),
            Some(_) => {
                let rows = self.rows.clone();
                list(self.list.clone(), move |ix, _, cx| {
                    render_row(&rows[ix], cx)
                })
                .flex_1()
                .min_h_0()
                .py_2()
                .into_any_element()
            }
            None if self.failed.contains(&entry.chat) => {
                centered(strings::HISTORY_FAILED).into_any_element()
            }
            None => centered(strings::LOADING_MESSAGES).into_any_element(),
        };
        pane.child(header).child(body)
    }
}
