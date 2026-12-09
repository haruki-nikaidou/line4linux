//! The main window with a session: the sidebar with the chat list, and the open chat.

pub mod chat;
mod chat_list_component;

use gpui::{
    App, AppContext as _, ClipboardItem, Context, Entity, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, Styled as _, Window,
};
use gpui_base::TextSelection;
use gpui_component::{h_flex, input::Copy};

use crate::system::keymap::{FocusSearch, MAIN_CONTEXT, SelectNextChat, SelectPrevChat};
use crate::system::store::Store;

use chat::ChatView;
use chat_list_component::ChatListView;

/// The sidebar and the open chat, with the keys that work anywhere in them.
pub struct HomeView {
    chat_list: Entity<ChatListView>,
    chat: Entity<ChatView>,
}

impl HomeView {
    /// Shows the chats of `store` and the selected one.
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let chat_list = cx.new(|cx| ChatListView::new(store.clone(), window, cx));
        let chat = cx.new(|cx| ChatView::new(store, window, cx));
        Self { chat_list, chat }
    }
}

impl Focusable for HomeView {
    /// The chat list, where the keyboard starts.
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.chat_list.focus_handle(cx)
    }
}

impl Render for HomeView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Start with the chat list focused, so the arrow keys work at once.
        if window.focused(cx).is_none() {
            let handle = self.chat_list.focus_handle(cx);
            window.focus(&handle, cx);
        }
        h_flex()
            .key_context(MAIN_CONTEXT)
            // Text selected in the timeline is copied even while the composer or the search
            // entry has the focus, whose inputs would otherwise copy their own (empty)
            // selection. A press anywhere clears the timeline's selection first, so what the
            // user selected last wins.
            .capture_action(|_: &Copy, window, cx| {
                let text = TextSelection::selected_text(window, cx);
                let text = text.trim();
                if !text.is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));
                    cx.stop_propagation();
                }
            })
            .on_action(cx.listener(|this, _: &FocusSearch, window, cx| {
                this.chat_list
                    .update(cx, |list, cx| list.focus_search(window, cx));
            }))
            .on_action(cx.listener(|this, _: &SelectPrevChat, _, cx| {
                this.chat_list
                    .update(cx, |list, cx| list.select_step(-1, cx));
            }))
            .on_action(cx.listener(|this, _: &SelectNextChat, _, cx| {
                this.chat_list
                    .update(cx, |list, cx| list.select_step(1, cx));
            }))
            .flex_1()
            .min_h_0()
            .items_stretch()
            .child(self.chat_list.clone())
            .child(self.chat.clone())
    }
}
