//! The sidebar: heading and chat list.

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
};

use chrono::Local;
use gpui::{
    AnyElement, Context, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{avatar::Avatar, h_flex, v_flex};
use line_core::{ChatEncryption, ChatId, ChatListEntry, MediaRequest, MediaSource, MediaVariant};
use line_ipc::{Request, RequestError, Response};
use tracing::{debug, warn};

use crate::system::ipc::Daemon;
use crate::system::store::{Connection, Store};
use crate::{
    strings,
    theme::{ActiveTokens as _, Tokens},
    views::format,
};

/// Width of the sidebar.
const WIDTH: f32 = 300.;

/// Unread counts above this show as `999+`.
const MAX_UNREAD: u32 = 999;

/// The chat list in the sidebar.
pub struct ChatListView {
    store: Entity<Store>,
    /// Chat pictures in the daemon's media cache.
    pictures: HashMap<ChatId, PathBuf>,
    /// Chats whose picture was requested (or is known to be unavailable).
    requested: HashSet<ChatId>,
}

impl ChatListView {
    /// Renders the chats of `store` and re-renders when it changes.
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        cx.observe(&store, |this, store, cx| {
            this.fetch_pictures(&store, cx);
            cx.notify();
        })
        .detach();
        Self {
            store,
            pictures: HashMap::new(),
            requested: HashSet::new(),
        }
    }

    /// Asks the daemon once per chat for the picture of every chat that has one. The daemon
    /// downloads it into its cache and answers with the path (gpui-ce.md §5.2).
    fn fetch_pictures(&mut self, store: &Entity<Store>, cx: &mut Context<Self>) {
        let store = store.read(cx);
        if store.connection() != Connection::Online {
            return;
        }
        let wanted: Vec<ChatId> = store
            .chats()
            .iter()
            .filter(|entry| entry.has_picture && !self.requested.contains(&entry.chat))
            .map(|entry| entry.chat.clone())
            .collect();
        for chat in wanted {
            self.requested.insert(chat.clone());
            let reply = cx
                .global::<Daemon>()
                .request(Request::FetchMedia(MediaRequest {
                    source: MediaSource::Picture(chat.mid().clone()),
                    variant: MediaVariant::Thumbnail,
                }));
            cx.spawn(async move |this, cx| {
                let reply = reply.await;
                this.update(cx, |this, cx| match reply {
                    Ok(Response::Media(file)) => {
                        this.pictures.insert(chat, file.path);
                        cx.notify();
                    }
                    Ok(_) => warn!("the daemon answered a picture request with another kind"),
                    // Ask again after the reconnect.
                    Err(RequestError::Disconnected) => {
                        this.requested.remove(&chat);
                    }
                    Err(error) => debug!("no chat picture: {error}"),
                })
            })
            .detach();
        }
    }

    fn row(
        &self,
        ix: usize,
        entry: &ChatListEntry,
        selected: bool,
        t: &Tokens,
        cx: &Context<Self>,
    ) -> AnyElement {
        let chat = entry.chat.clone();
        let preview = entry
            .last_message
            .as_ref()
            .map(format::preview)
            .unwrap_or_default();
        let time = entry
            .last_message
            .as_ref()
            .map(|message| format::time_label(message.at, Local::now()))
            .unwrap_or_default();
        let not_sealed = matches!(entry.encryption, ChatEncryption::NotSealed(_));
        h_flex()
            .id(("chat-row", ix))
            .gap_3()
            .px_3()
            .py_2()
            .cursor_pointer()
            .when(selected, |this| this.bg(t.surface_hover))
            .hover(|style| style.bg(t.surface_hover))
            .on_click(cx.listener(move |this, _, _, cx| {
                let chat = chat.clone();
                this.store.update(cx, |store, cx| store.select(chat, cx));
            }))
            .child(
                Avatar::new()
                    .name(entry.name.clone())
                    .when_some(self.pictures.get(&entry.chat), |avatar, path| {
                        avatar.src(path.clone())
                    }),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(entry.name.clone()),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_xs()
                                    .text_color(t.text_muted)
                                    .child(time),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_sm()
                                    .text_color(t.text_muted)
                                    .child(preview),
                            )
                            .when(not_sealed, |this| {
                                this.child(
                                    div()
                                        .flex_shrink_0()
                                        .px_1p5()
                                        .rounded_sm()
                                        .text_xs()
                                        .bg(t.warning)
                                        .text_color(t.on_warning)
                                        .child(strings::NOT_ENCRYPTED),
                                )
                            })
                            .when(entry.unread > 0, |this| {
                                this.child(unread_pill(entry.unread, t))
                            }),
                    ),
            )
            .into_any_element()
    }
}

fn unread_pill(unread: u32, t: &Tokens) -> impl IntoElement {
    let label = if unread > MAX_UNREAD {
        format!("{MAX_UNREAD}{}", strings::UNREAD_OVERFLOW)
    } else {
        unread.to_string()
    };
    div()
        .flex_shrink_0()
        .min_w(px(20.))
        .px_1p5()
        .rounded_full()
        .bg(t.unread_badge)
        .text_color(t.unread_badge_text)
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_center()
        .child(label)
}

impl Render for ChatListView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let store = self.store.read(cx);
        // Keep the last known chats while reconnecting; the banner says why they are stale.
        let empty = match store.daemon() {
            Some(_) if store.chats().is_empty() => Some(strings::NO_CHATS),
            Some(_) => None,
            None if store.connection() == Connection::VersionMismatch => None,
            None => Some(strings::LOADING),
        };
        let selected = store.selected().map(|entry| &entry.chat);
        let rows: Vec<_> = store
            .chats()
            .iter()
            .enumerate()
            .map(|(ix, entry)| {
                let is_selected = selected == Some(&entry.chat);
                self.row(ix, entry, is_selected, &t, cx)
            })
            .collect();
        v_flex()
            .w(px(WIDTH))
            .flex_shrink_0()
            .h_full()
            .bg(t.surface)
            .border_r_1()
            .border_color(t.border)
            .child(
                div()
                    .px_4()
                    .py_3()
                    .text_lg()
                    .font_weight(FontWeight::BOLD)
                    .child(strings::CHATS),
            )
            .children(empty.map(|text| {
                div()
                    .px_4()
                    .py_2()
                    .text_sm()
                    .text_color(t.text_muted)
                    .child(text)
            }))
            .child(
                v_flex()
                    .id("chat-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(rows),
            )
    }
}
