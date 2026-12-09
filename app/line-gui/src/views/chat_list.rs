//! The sidebar (issue #19): heading with the account menu, search entry and the chat list.
//!
//! Rows are a `uniform_list` (gpui-ce.md §5.3): avatar (daemon-provided picture, initials
//! fallback), name, last-message preview, time, unread pill, pin and mute icons and the
//! 「暗号化されていません」 badge. Typing in the search entry filters chats by name at once and,
//! after a short pause, asks the daemon for messages (`Request::Search`). Up/Down move the
//! selection while the list or the search entry has focus; Alt+Up/Down and Ctrl+K work
//! anywhere in the main window (see `system::keymap`).

use std::{
    collections::{HashMap, HashSet},
    ops::Range,
    path::PathBuf,
    time::Duration,
};

use chrono::Local;
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, FocusHandle, Focusable, FontWeight,
    HighlightStyle, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    ScrollStrategy, StatefulInteractiveElement as _, Styled as _, StyledText, Subscription, Task,
    UniformListScrollHandle, Window, div, prelude::FluentBuilder as _, px, rgb_to_hsla,
    uniform_list,
};
use gpui_component::{
    Icon, IconName, Sizable as _,
    avatar::Avatar,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState, MoveDown, MoveUp},
    menu::{DropdownMenu as _, PopupMenuItem},
    v_flex,
};
use line_core::{
    ChatEncryption, ChatId, ChatListEntry, MediaRequest, MediaSource, MediaVariant, Redacted,
    SearchHit, SearchQuery,
};
use line_ipc::{Request, RequestError, Response};
use tracing::{debug, warn};

use crate::icons::AppIcon;
use crate::system::ipc::Daemon;
use crate::system::keymap::{CHAT_LIST_CONTEXT, SelectNextChat, SelectPrevChat};
use crate::system::store::{Connection, Store};
use crate::{
    strings,
    theme::{ActiveTokens as _, Tokens},
    views::{format, login},
};

/// Width of the sidebar.
const WIDTH: f32 = 300.;

/// Height of a chat row (uniform for `uniform_list`).
const ROW_HEIGHT: f32 = 64.;

/// Side of a chat row's avatar.
const AVATAR: f32 = 44.;

/// Unread counts above this show as `999+`.
const MAX_UNREAD: u32 = 999;

/// Pause after the last keystroke before the message search runs.
const SEARCH_DEBOUNCE: Duration = Duration::from_millis(300);

/// Message hits asked for per search.
const SEARCH_LIMIT: u16 = 50;

/// The message search for the current query.
enum MessageSearch {
    /// Nothing typed.
    Idle,
    /// Waiting for the pause or the daemon.
    Running,
    /// The daemon's hits, newest first.
    Done(Vec<SearchHit>),
    /// The daemon could not search.
    Failed,
}

/// The chat list in the sidebar.
pub struct ChatListView {
    store: Entity<Store>,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    search: Entity<InputState>,
    /// The trimmed search text.
    query: String,
    messages: MessageSearch,
    /// The pending search; dropping it cancels it.
    search_task: Task<()>,
    /// Chat pictures in the daemon's media cache.
    pictures: HashMap<ChatId, PathBuf>,
    /// Chats whose picture was requested (or is known to be unavailable).
    requested: HashSet<ChatId>,
    _subscriptions: [Subscription; 2],
}

/// The chats whose name contains `query` (case-insensitive), as indices into `chats`.
pub fn filter_chats(chats: &[ChatListEntry], query: &str) -> Vec<usize> {
    let query = query.to_lowercase();
    chats
        .iter()
        .enumerate()
        .filter(|(_, entry)| query.is_empty() || entry.name.to_lowercase().contains(&query))
        .map(|(ix, _)| ix)
        .collect()
}

/// The chat `delta` rows away from `selected` in `order`, clamped to the ends; the first
/// row when nothing (or a chat outside `order`) is selected.
pub fn step(order: &[&ChatId], selected: Option<&ChatId>, delta: isize) -> Option<usize> {
    let last = order.len().checked_sub(1)?;
    let Some(current) = selected.and_then(|s| order.iter().position(|c| *c == s)) else {
        return Some(0);
    };
    Some(current.saturating_add_signed(delta).min(last))
}

impl ChatListView {
    /// Renders the chats of `store` and re-renders when it changes.
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(strings::SEARCH));
        let _subscriptions = [
            cx.observe(&store, |this, store, cx| {
                this.fetch_pictures(&store, cx);
                cx.notify();
            }),
            cx.subscribe_in(
                &search,
                window,
                |this, _, event: &InputEvent, window, cx| {
                    match event {
                        InputEvent::Change => this.query_changed(cx),
                        InputEvent::PressEnter { .. } => {
                            // Open the first match and continue with the keyboard in the list.
                            this.select_step(0, cx);
                            window.focus(&this.focus, cx);
                        }
                        InputEvent::Focus | InputEvent::Blur => {}
                    }
                },
            ),
        ];
        Self {
            store,
            focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            search,
            query: String::new(),
            messages: MessageSearch::Idle,
            search_task: Task::ready(()),
            pictures: HashMap::new(),
            requested: HashSet::new(),
            _subscriptions,
        }
    }

    /// Moves the keyboard focus to the search entry.
    pub fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search
            .update(cx, |search, cx| search.focus(window, cx));
    }

    /// Selects the chat `delta` rows away from the selected one (`0`: the first shown chat
    /// unless one is selected).
    pub fn select_step(&mut self, delta: isize, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        let shown = filter_chats(store.chats(), &self.query);
        let order: Vec<&ChatId> = shown.iter().map(|ix| &store.chats()[*ix].chat).collect();
        let selected = store.selected().map(|entry| &entry.chat);
        let Some(target) = step(&order, selected, delta) else {
            return;
        };
        let chat = order[target].clone();
        self.store.update(cx, |store, cx| store.select(chat, cx));
        self.scroll.scroll_to_item(target, ScrollStrategy::Nearest);
    }

    fn query_changed(&mut self, cx: &mut Context<Self>) {
        let query = self.search.read(cx).value().trim().to_owned();
        if query == self.query {
            return;
        }
        self.query = query.clone();
        if query.is_empty() {
            self.messages = MessageSearch::Idle;
            self.search_task = Task::ready(());
            cx.notify();
            return;
        }
        self.messages = MessageSearch::Running;
        self.search_task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SEARCH_DEBOUNCE).await;
            let Ok(reply) = this.update(cx, |_, cx| {
                cx.global::<Daemon>().request(Request::Search(SearchQuery {
                    text: Redacted::new(query.clone()),
                    chat: None,
                    limit: SEARCH_LIMIT,
                }))
            }) else {
                return;
            };
            let reply = reply.await;
            let _ = this.update(cx, |this, cx| {
                if this.query != query {
                    return;
                }
                this.messages = match reply {
                    Ok(Response::SearchHits(hits)) => MessageSearch::Done(hits),
                    Ok(_) => {
                        warn!("the daemon answered a search with another kind");
                        MessageSearch::Failed
                    }
                    Err(error) => {
                        debug!("search failed: {error}");
                        MessageSearch::Failed
                    }
                };
                cx.notify();
            });
        });
        cx.notify();
    }

    /// Asks the daemon once per chat for the picture of every chat that has one. The daemon
    /// downloads it into its cache and answers with the path (gpui-ce.md §5.2).
    fn fetch_pictures(&mut self, store: &Entity<Store>, cx: &mut Context<Self>) {
        let store = store.read(cx);
        if store.connection() != Connection::Online || !store.logged_in() {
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

    fn open(&mut self, chat: ChatId, window: &mut Window, cx: &mut Context<Self>) {
        self.store.update(cx, |store, cx| store.select(chat, cx));
        window.focus(&self.focus, cx);
    }

    /// Rows `range` of the shown chats.
    fn rows(&self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = *cx.tokens();
        let store = self.store.read(cx);
        let shown = filter_chats(store.chats(), &self.query);
        let selected = store.selected().map(|entry| entry.chat.clone());
        shown
            .get(range.clone())
            .unwrap_or_default()
            .iter()
            .zip(range)
            .map(|(chat_ix, ix)| {
                let entry = &store.chats()[*chat_ix];
                let is_selected = selected.as_ref() == Some(&entry.chat);
                self.row(ix, entry, is_selected, &t, cx)
            })
            .collect()
    }

    fn avatar(&self, chat: &ChatId, name: &str) -> Avatar {
        Avatar::new()
            .with_size(px(AVATAR))
            .name(name.to_owned())
            .when_some(self.pictures.get(chat), |avatar, path| {
                avatar.src(path.clone())
            })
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
        let icon = |icon: AppIcon| {
            Icon::new(icon)
                .xsmall()
                .flex_shrink_0()
                .text_color(t.text_muted)
        };
        h_flex()
            .id(("chat-row", ix))
            .w_full()
            .h(px(ROW_HEIGHT))
            .gap_3()
            .px_3()
            .cursor_pointer()
            .when(selected, |this| this.bg(t.surface_hover))
            .hover(|style| style.bg(t.surface_hover))
            .on_click(cx.listener(move |this, _, window, cx| this.open(chat.clone(), window, cx)))
            .child(self.avatar(&entry.chat, &entry.name))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(
                        h_flex()
                            .gap_1()
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(entry.name.clone()),
                            )
                            .when(entry.favorite, |this| this.child(icon(AppIcon::Pin)))
                            .when(entry.muted, |this| this.child(icon(AppIcon::BellOff)))
                            .child(div().flex_1())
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
                            .when(not_sealed, |this| this.child(not_sealed_badge(t)))
                            .when(entry.unread > 0, |this| {
                                this.child(unread_pill(entry.unread, entry.muted, t))
                            }),
                    ),
            )
            .into_any_element()
    }

    fn hit_row(&self, ix: usize, hit: &SearchHit, t: &Tokens, cx: &Context<Self>) -> AnyElement {
        let store = self.store.read(cx);
        let entry = store.chats().iter().find(|entry| entry.chat == hit.chat);
        let chat_name = entry.map_or(strings::UNKNOWN_CHAT, |entry| entry.name.as_str());
        let snippet = hit.snippet.expose().clone();
        let highlights: Vec<_> = valid_ranges(&snippet, &hit.matches)
            .into_iter()
            .map(|range| {
                (
                    range,
                    HighlightStyle {
                        font_weight: Some(FontWeight::BOLD),
                        color: Some(rgb_to_hsla(t.accent_strong)),
                        ..HighlightStyle::default()
                    },
                )
            })
            .collect();
        let (chat, message, at) = (hit.chat.clone(), hit.message, hit.at);
        h_flex()
            .id(("search-hit", ix))
            .w_full()
            .gap_3()
            .px_3()
            .py_2()
            .cursor_pointer()
            .hover(|style| style.bg(t.surface_hover))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.store
                    .update(cx, |store, cx| store.reveal(chat.clone(), message, at, cx));
                window.focus(&this.focus, cx);
            }))
            .child(self.avatar(&hit.chat, chat_name))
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
                                    .child(chat_name.to_owned()),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_xs()
                                    .text_color(t.text_muted)
                                    .child(format::time_label(at, Local::now())),
                            ),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(t.text_muted)
                            .line_clamp(2)
                            .child(StyledText::new(snippet).with_highlights(highlights)),
                    ),
            )
            .into_any_element()
    }

    fn header(&self, t: &Tokens) -> impl IntoElement {
        h_flex()
            .px_4()
            .py_3()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .text_lg()
                    .font_weight(FontWeight::BOLD)
                    .child(strings::CHATS),
            )
            .child(
                Button::new("account-menu")
                    .ghost()
                    .small()
                    .icon(IconName::Ellipsis)
                    .tooltip(strings::MENU)
                    .dropdown_menu(|menu, _, _| {
                        menu.item(
                            PopupMenuItem::new(strings::LOGOUT)
                                .icon(AppIcon::LogOut)
                                .on_click(|_, window, cx| login::confirm_logout(window, cx)),
                        )
                    }),
            )
            .text_color(t.text)
    }

    /// The search results: matching chats, then matching messages.
    fn results(&self, t: &Tokens, cx: &Context<Self>) -> AnyElement {
        let store = self.store.read(cx);
        let selected = store.selected().map(|entry| entry.chat.clone());
        let chats: Vec<AnyElement> = filter_chats(store.chats(), &self.query)
            .into_iter()
            .enumerate()
            .map(|(ix, chat_ix)| {
                let entry = &store.chats()[chat_ix];
                self.row(ix, entry, selected.as_ref() == Some(&entry.chat), t, cx)
            })
            .collect();
        let no_chats = chats.is_empty();
        let messages: AnyElement = match &self.messages {
            MessageSearch::Idle => div().into_any_element(),
            MessageSearch::Running => muted_line(strings::SEARCHING, t).into_any_element(),
            MessageSearch::Failed => muted_line(strings::SEARCH_FAILED, t).into_any_element(),
            MessageSearch::Done(hits) if hits.is_empty() => {
                muted_line(strings::NO_MESSAGE_HITS, t).into_any_element()
            }
            MessageSearch::Done(hits) => v_flex()
                .children(
                    hits.iter()
                        .enumerate()
                        .map(|(ix, hit)| self.hit_row(ix, hit, t, cx)),
                )
                .into_any_element(),
        };
        v_flex()
            .id("search-results")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .child(section(strings::SEARCH_CHATS, t))
            .when(no_chats, |this| {
                this.child(muted_line(strings::NO_CHAT_HITS, t))
            })
            .children(chats)
            .child(section(strings::SEARCH_MESSAGES, t))
            .child(messages)
            .into_any_element()
    }
}

impl Focusable for ChatListView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// `ranges` that are sorted, disjoint and on char boundaries of `text` (the daemon's byte
/// offsets are not trusted to be).
fn valid_ranges(text: &str, ranges: &[line_core::TextRange]) -> Vec<Range<usize>> {
    let mut valid: Vec<Range<usize>> = Vec::new();
    for range in ranges {
        let (start, end) = (range.start as usize, range.end as usize);
        let after_previous = valid.last().is_none_or(|last| last.end <= start);
        if start < end
            && end <= text.len()
            && text.is_char_boundary(start)
            && text.is_char_boundary(end)
            && after_previous
        {
            valid.push(start..end);
        }
    }
    valid
}

fn section(title: &'static str, t: &Tokens) -> impl IntoElement {
    div()
        .px_4()
        .pt_3()
        .pb_1()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(t.text_muted)
        .child(title)
}

fn muted_line(text: &'static str, t: &Tokens) -> impl IntoElement {
    div()
        .px_4()
        .py_2()
        .text_sm()
        .text_color(t.text_muted)
        .child(text)
}

/// The persistent 「暗号化されていません」 badge (warning tokens, ui-oklch.md §8 item 6).
pub fn not_sealed_badge(t: &Tokens) -> impl IntoElement {
    div()
        .flex_shrink_0()
        .px_1p5()
        .rounded_sm()
        .text_xs()
        .bg(t.warning)
        .text_color(t.on_warning)
        .child(strings::NOT_ENCRYPTED)
}

/// The unread pill; muted chats get a quieter one.
fn unread_pill(unread: u32, muted: bool, t: &Tokens) -> impl IntoElement {
    let label = if unread > MAX_UNREAD {
        format!("{MAX_UNREAD}{}", strings::UNREAD_OVERFLOW)
    } else {
        unread.to_string()
    };
    let (bg, fg) = if muted {
        (t.surface_hover, t.text_muted)
    } else {
        (t.unread_badge, t.unread_badge_text)
    };
    div()
        .flex_shrink_0()
        .min_w(px(20.))
        .px_1p5()
        .rounded_full()
        .bg(bg)
        .text_color(fg)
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
        let count = store.chats().len();
        let list = if self.query.is_empty() {
            uniform_list(
                "chat-list",
                count,
                cx.processor(|this, range: Range<usize>, _, cx| this.rows(range, cx)),
            )
            .track_scroll(&self.scroll)
            .flex_1()
            .min_h_0()
            .into_any_element()
        } else {
            self.results(&t, cx)
        };
        v_flex()
            .key_context(CHAT_LIST_CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &SelectPrevChat, _, cx| this.select_step(-1, cx)))
            .on_action(cx.listener(|this, _: &SelectNextChat, _, cx| this.select_step(1, cx)))
            // A single-line search entry does not use Up/Down; they bubble up to here.
            .on_action(cx.listener(|this, _: &MoveUp, _, cx| this.select_step(-1, cx)))
            .on_action(cx.listener(|this, _: &MoveDown, _, cx| this.select_step(1, cx)))
            .w(px(WIDTH))
            .flex_shrink_0()
            .h_full()
            .bg(t.surface)
            .border_r_1()
            .border_color(t.border)
            .child(self.header(&t))
            .child(
                div().px_3().pb_2().child(
                    Input::new(&self.search)
                        .small()
                        .cleanable(true)
                        .prefix(Icon::new(IconName::Search).small().text_color(t.text_muted)),
                ),
            )
            .children(
                empty
                    .filter(|_| self.query.is_empty())
                    .map(|text| muted_line(text, &t)),
            )
            .child(list)
    }
}

#[cfg(test)]
mod tests {
    use line_core::{TextRange, Timestamp};

    use super::*;

    fn entry(n: u8, name: &str) -> ChatListEntry {
        ChatListEntry {
            chat: ChatId::parse(&format!("c{n:032x}")).unwrap(),
            name: name.to_owned(),
            has_picture: false,
            last_message: None,
            unread: 0,
            encryption: ChatEncryption::Sealed,
            muted: false,
            favorite: false,
            last_activity: Timestamp::from_millis(0),
        }
    }

    #[test]
    fn filters_names_case_insensitively() {
        let chats = [
            entry(1, "読書会"),
            entry(2, "Board Games"),
            entry(3, "料理クラブ"),
        ];
        assert_eq!(filter_chats(&chats, ""), [0, 1, 2]);
        assert_eq!(filter_chats(&chats, "board"), [1]);
        assert_eq!(filter_chats(&chats, "クラブ"), [2]);
        assert!(filter_chats(&chats, "ハイキング").is_empty());
    }

    #[test]
    fn steps_clamp_at_the_ends() {
        let chats = [entry(1, "a"), entry(2, "b"), entry(3, "c")];
        let order: Vec<&ChatId> = chats.iter().map(|e| &e.chat).collect();
        assert_eq!(step(&order, None, 1), Some(0));
        assert_eq!(step(&order, Some(&chats[0].chat), 1), Some(1));
        assert_eq!(step(&order, Some(&chats[2].chat), 1), Some(2));
        assert_eq!(step(&order, Some(&chats[0].chat), -1), Some(0));
        // A selection hidden by the filter starts over at the top.
        assert_eq!(step(&order[1..], Some(&chats[0].chat), 1), Some(0));
        assert_eq!(step(&[], None, 1), None);
    }

    #[test]
    fn drops_search_ranges_it_cannot_draw() {
        let text = "あいう abc";
        let range = |start, end| TextRange { start, end };
        assert_eq!(
            valid_ranges(
                text,
                &[range(0, 3), range(1, 4), range(10, 13), range(10, 20)]
            ),
            [0..3, 10..13]
        );
    }
}
