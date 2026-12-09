//! The window content: CSD title bar when needed, connection banner, and either the login
//! and onboarding screens (no session) or the sidebar and timeline.

use gpui::{
    AnyElement, AppContext as _, Context, Decorations, Entity, Focusable as _,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, Styled as _, Subscription,
    Window, div, prelude::FluentBuilder as _,
};
use gpui_component::{TitleBar, alert::Alert, h_flex, v_flex};

use crate::system::fonts::UiFont;
use crate::system::keymap::{FocusSearch, MAIN_CONTEXT, SelectNextChat, SelectPrevChat};
use crate::system::store::{Connection, RaiseWindow, Store};
use crate::{
    strings,
    theme::{self, ActiveTokens as _},
    views::{chat_list::ChatListView, login::LoginView, timeline::TimelineView},
};

/// The root view mounted inside `gpui_component::Root`.
pub struct RootView {
    store: Entity<Store>,
    login: Entity<LoginView>,
    chat_list: Entity<ChatListView>,
    timeline: Entity<TimelineView>,
    _subscriptions: [Subscription; 3],
}

impl RootView {
    /// Builds the layout over `store`, follows the system light/dark appearance and raises
    /// the window when the daemon asks.
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let login = cx.new(|cx| LoginView::new(store.clone(), cx));
        let chat_list = cx.new(|cx| ChatListView::new(store.clone(), window, cx));
        let timeline = cx.new(|cx| TimelineView::new(store.clone(), window, cx));
        let _subscriptions = [
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.subscribe_in(&store, window, |_, _, raise: &RaiseWindow, window, _| {
                // A token works only on Wayland and only once; otherwise ask for focus.
                let activated = raise
                    .token
                    .as_deref()
                    .is_some_and(|token| window.activate_with_token(token));
                if !activated {
                    window.activate();
                }
            }),
            window.observe_window_appearance(|window, cx| {
                theme::set_appearance(window.appearance(), cx);
            }),
        ];
        Self {
            store,
            login,
            chat_list,
            timeline,
            _subscriptions,
        }
    }

    fn banner(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let t = cx.tokens();
        match self.store.read(cx).connection() {
            Connection::Connecting | Connection::Online => None,
            Connection::Reconnecting => Some(
                Alert::warning("connection-banner", strings::RECONNECTING)
                    .banner()
                    .bg(t.warning)
                    .border_color(t.warning)
                    .text_color(t.on_warning)
                    .into_any_element(),
            ),
            Connection::VersionMismatch => Some(
                Alert::error("connection-banner", strings::VERSION_MISMATCH_HINT)
                    .title(strings::VERSION_MISMATCH)
                    .bg(t.danger)
                    .border_color(t.danger)
                    .text_color(t.on_danger)
                    .rounded_none()
                    .into_any_element(),
            ),
        }
    }

    /// The sidebar and the timeline, with the keys that work anywhere in them.
    fn main(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        // Start with the chat list focused, so the arrow keys work at once.
        if window.focused(cx).is_none() {
            let handle = self.chat_list.focus_handle(cx);
            window.focus(&handle, cx);
        }
        h_flex()
            .key_context(MAIN_CONTEXT)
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
            .child(self.timeline.clone())
            .into_any_element()
    }
}

impl Render for RootView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        // CSD fallback: we ask for server-side decorations; when the compositor declines, the
        // window is client-decorated and draws the kit's title bar (the kit's Root adds the
        // border and resize handles).
        let client_decorated = matches!(window.window_decorations(), Decorations::Client { .. });
        let store = self.store.read(cx);
        // Without a snapshot the last known layout stays (the banner explains); a snapshot
        // without a session shows the login screens.
        let show_login = store.daemon().is_some() && !store.logged_in();
        let content = if show_login {
            div()
                .flex_1()
                .min_h_0()
                .child(self.login.clone())
                .into_any_element()
        } else {
            self.main(window, cx)
        };
        v_flex()
            .size_full()
            .font(cx.global::<UiFont>().font())
            .bg(t.bg)
            .text_color(t.text)
            .when(client_decorated, |this| {
                this.child(TitleBar::new().child(div().text_sm().child(strings::APP_NAME)))
            })
            .children(self.banner(cx))
            .child(content)
    }
}
