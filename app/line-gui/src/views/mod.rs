//! Views, laid out like routes: `auth/` holds the screens shown without a session, `home/` the
//! sidebar and the open chat, `settings/` the settings screen. Each directory's `mod.rs` holds
//! the view of that route; the pieces only it uses sit next to it, as `name.rs` or
//! `name_component/`. Components shared by several views are in [`crate::components`].
//! Colours come only from [`crate::theme::ActiveTokens`], text only from [`crate::strings`].
//!
//! This module is the window content: CSD title bar when needed, connection banner, and the
//! settings screen when it is open, else the login and onboarding screens (no session) or the
//! home view.

pub mod auth;
pub mod home;
pub mod settings;

use gpui::{
    AnyElement, AppContext as _, Context, Decorations, Entity, Focusable as _,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, Styled as _, Subscription,
    Window, div, prelude::FluentBuilder as _,
};
use gpui_component::{TitleBar, alert::Alert, v_flex};

use crate::system::fonts::UiFont;
use crate::system::keymap::{CloseSettings, OpenSettings};
use crate::system::store::{Connection, RaiseWindow, Store};
use crate::{
    strings,
    theme::{self, ActiveTokens as _},
};

use auth::login::LoginView;
use home::HomeView;
use settings::SettingsView;

/// The root view mounted inside `gpui_component::Root`.
pub struct RootView {
    store: Entity<Store>,
    login: Entity<LoginView>,
    home: Entity<HomeView>,
    settings: Entity<SettingsView>,
    /// The settings screen was shown in the last frame (to move the focus when it opens or
    /// closes).
    showing_settings: bool,
    _subscriptions: [Subscription; 3],
}

impl RootView {
    /// Builds the layout over `store`, applies the colour scheme and font size from the
    /// daemon's settings, follows the system light/dark appearance and raises the window when
    /// the daemon asks.
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let login = cx.new(|cx| LoginView::new(store.clone(), cx));
        let home = cx.new(|cx| HomeView::new(store.clone(), window, cx));
        let settings = cx.new(|cx| SettingsView::new(store.clone(), window, cx));
        let _subscriptions = [
            cx.observe(&store, |_, store, cx| {
                let settings = store.read(cx).settings();
                let (scheme, font_size) = (settings.color_scheme, settings.font_size);
                theme::apply_settings(scheme, font_size, cx);
                cx.notify();
            }),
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
            settings,
            showing_settings: false,
            _subscriptions,
        }
    }

    fn show_settings(&mut self, open: bool, cx: &mut Context<Self>) {
        self.store
            .update(cx, |store, cx| store.show_settings(open, cx));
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
        let has_snapshot = store.daemon().is_some();
        let show_settings = has_snapshot && store.settings_open();
        let show_login = has_snapshot && !store.logged_in();
        // The keyboard goes with the screen: into the settings when they open, back to the
        // chat list when they close.
        if show_settings != self.showing_settings {
            self.showing_settings = show_settings;
            if show_settings {
                window.focus(&self.settings.focus_handle(cx), cx);
            } else if !show_login {
                window.focus(&self.home.focus_handle(cx), cx);
            }
        }
        let content = if show_settings {
            self.settings.clone().into_any_element()
        } else if show_login {
            div()
                .flex_1()
                .min_h_0()
                .child(self.login.clone())
                .into_any_element()
        } else {
            self.home.clone().into_any_element()
        };
        v_flex()
            .on_action(cx.listener(|this, _: &OpenSettings, _, cx| this.show_settings(true, cx)))
            .on_action(cx.listener(|this, _: &CloseSettings, _, cx| this.show_settings(false, cx)))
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
