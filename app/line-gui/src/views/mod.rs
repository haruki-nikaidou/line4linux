//! Views, laid out like routes: `auth/` holds the screens shown without a session, `home/` the
//! sidebar and the open chat. Each directory's `mod.rs` holds the view of that route; the
//! pieces only it uses sit next to it, as `name.rs` or `name_component/`. Components shared by
//! several views are in [`crate::components`]. Colours come only from
//! [`crate::theme::ActiveTokens`], text only from [`crate::strings`].
//!
//! This module is the window content: CSD title bar when needed, connection banner, and either
//! the login and onboarding screens (no session) or the home view.

pub mod auth;
pub mod home;

use gpui::{
    AnyElement, AppContext as _, Context, Decorations, Entity, IntoElement, ParentElement as _,
    Render, Styled as _, Subscription, Window, div, prelude::FluentBuilder as _,
};
use gpui_component::{TitleBar, alert::Alert, v_flex};

use crate::system::fonts::UiFont;
use crate::system::store::{Connection, RaiseWindow, Store};
use crate::{
    strings,
    theme::{self, ActiveTokens as _},
};

use auth::login::LoginView;
use home::HomeView;

/// The root view mounted inside `gpui_component::Root`.
pub struct RootView {
    store: Entity<Store>,
    login: Entity<LoginView>,
    home: Entity<HomeView>,
    _subscriptions: [Subscription; 3],
}

impl RootView {
    /// Builds the layout over `store`, follows the system light/dark appearance and raises
    /// the window when the daemon asks.
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let login = cx.new(|cx| LoginView::new(store.clone(), cx));
        let home = cx.new(|cx| HomeView::new(store.clone(), window, cx));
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
            home,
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
            self.home.clone().into_any_element()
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
