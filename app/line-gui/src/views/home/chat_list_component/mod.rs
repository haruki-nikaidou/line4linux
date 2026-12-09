//! The sidebar (issue #19): heading with the account menu, search entry and the chat list.
//!
//! Rows are a `uniform_list` (gpui-ce.md §5.3): avatar (daemon-provided picture, initials
//! fallback), name, last-message preview, time, unread pill, pin and mute icons and the
//! 「暗号化されていません」 badge. Typing in the search entry filters chats by name at once and,
//! after a short pause, asks the daemon for messages (`Request::Search`). Up/Down move the
//! selection while the list or the search entry has focus; Alt+Up/Down and Ctrl+K work
//! anywhere in the main window (see `system::keymap`).

mod filter;
mod header;
mod labels;
mod row;
mod search;
mod unread_pill;

use std::ops::Range;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, ScrollStrategy, Styled as _,
    Subscription, Task, UniformListScrollHandle, Window, div, px, uniform_list,
};
use gpui_component::{
    Icon, IconName, Sizable as _,
    input::{Input, InputEvent, InputState, MoveDown, MoveUp},
    v_flex,
};
use line_core::{ChatId, MediaRequest, MediaSource, MediaVariant};

use crate::system::keymap::{CHAT_LIST_CONTEXT, SelectNextChat, SelectPrevChat};
use crate::system::media;
use crate::system::store::{Connection, Store};
use crate::{strings, theme::ActiveTokens as _};

use filter::{filter_chats, step};
use header::header;
use labels::muted_line;
use search::MessageSearch;

/// The picture of a chat (the group's, or the peer's).
fn picture(chat: &ChatId) -> MediaRequest {
    MediaRequest {
        source: MediaSource::Picture(chat.mid().clone()),
        variant: MediaVariant::Thumbnail,
    }
}

/// Width of the sidebar.
const WIDTH: f32 = 300.;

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
    _subscriptions: [Subscription; 3],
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
            cx.observe(&media::files(cx), |_, _, cx| cx.notify()),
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

    /// Asks the daemon for the picture of every chat that has one. The daemon downloads it
    /// into its cache and answers with the path (gpui-ce.md §5.2).
    fn fetch_pictures(&mut self, store: &Entity<Store>, cx: &mut Context<Self>) {
        let wanted: Vec<MediaRequest> = store
            .read(cx)
            .chats()
            .iter()
            .filter(|entry| entry.has_picture)
            .map(|entry| picture(&entry.chat))
            .collect();
        media::files(cx).update(cx, |files, cx| {
            for request in &wanted {
                files.fetch(request, cx);
            }
        });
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
}

impl Focusable for ChatListView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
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
            .child(header(&t))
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
