//! The settings screen (issue #23): device type and identity, notifications, theme and font
//! size, the composer's Enter key, autostart, and the logout.
//!
//! Every value is daemon-owned (`line_core::Settings`), so it survives GUI restarts. A
//! control sends the whole settings with one value changed ([`settings::save`]) and shows
//! the new value once the daemon's `AppEvent::Settings` reached the store.

mod identity;

use gpui::{
    AnyElement, App, Context, Entity, FocusHandle, Focusable, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{
    Disableable as _, IconName, Selectable as _, Sizable as _, WindowExt as _,
    alert::Alert,
    button::{Button, ButtonGroup, ButtonVariant, ButtonVariants as _},
    h_flex,
    input::Input,
    notification::Notification,
    radio::{Radio, RadioGroup},
    switch::Switch,
    v_flex,
};
use line_core::{
    ColorScheme, DEFAULT_FONT_SIZE, DeviceKind, EnterKey, FONT_SIZES, IdentityOverride,
    NotificationPreview, Settings,
};
use line_ipc::Request;
use tracing::debug;

use crate::components::device::{DEVICES, device_hint, device_id, device_label};
use crate::icons::AppIcon;
use crate::system::ipc::Daemon;
use crate::system::keymap::SETTINGS_CONTEXT;
use crate::system::settings;
use crate::system::store::Store;
use crate::views::auth::logout::confirm_logout;
use crate::{
    strings,
    theme::{ActiveTokens as _, Tokens},
};

use identity::IdentityFields;

/// Width of the settings column.
const WIDTH: f32 = 640.;

/// Notification contents in the order the radio group lists them.
const PREVIEWS: [(NotificationPreview, &str); 3] = [
    (
        NotificationPreview::Full,
        strings::NOTIFICATION_PREVIEW_FULL,
    ),
    (
        NotificationPreview::SenderOnly,
        strings::NOTIFICATION_PREVIEW_SENDER_ONLY,
    ),
    (
        NotificationPreview::Hidden,
        strings::NOTIFICATION_PREVIEW_HIDDEN,
    ),
];

/// Colour schemes in the order the button group lists them.
const SCHEMES: [(ColorScheme, &str); 3] = [
    (ColorScheme::System, strings::THEME_SYSTEM),
    (ColorScheme::Light, strings::THEME_LIGHT),
    (ColorScheme::Dark, strings::THEME_DARK),
];

/// The settings screen, shown in place of the chats or the login screens.
pub struct SettingsView {
    store: Entity<Store>,
    focus: FocusHandle,
    identity: IdentityFields,
    _subscriptions: [Subscription; 1],
}

impl SettingsView {
    /// Shows and edits the settings of `store`.
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut identity = IdentityFields::new(window, cx);
        let stored = store.read(cx).settings().identity.clone();
        identity.follow(&stored, window, cx);
        let _subscriptions = [cx.observe_in(&store, window, |this, store, window, cx| {
            let stored = store.read(cx).settings().identity.clone();
            this.identity.follow(&stored, window, cx);
            cx.notify();
        })];
        Self {
            store,
            focus: cx.focus_handle(),
            identity,
            _subscriptions,
        }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.store
            .update(cx, |store, cx| store.show_settings(false, cx));
    }

    /// Saves the current settings with `edit` applied, unless that changes nothing.
    fn change(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut Settings),
    ) {
        let current = self.store.read(cx).settings();
        let mut changed = current.clone();
        edit(&mut changed);
        if changed != *current {
            settings::save(changed, window, cx);
        }
    }

    /// A new device type is saved at once without a session. With one, it is saved only
    /// once the user agreed to log out, because it applies from the next login.
    fn choose_device(&self, device: DeviceKind, window: &mut Window, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        if device == store.settings().device {
            return;
        }
        let changed = store.settings().clone().with_device(device);
        if !store.logged_in() {
            settings::save(changed, window, cx);
            return;
        }
        window.open_alert_dialog(cx, move |alert, _, cx| {
            let t = *cx.tokens();
            let changed = changed.clone();
            alert
                .confirm()
                .title(strings::DEVICE_CHANGE_TITLE)
                .description(
                    v_flex()
                        .gap_2()
                        .child(strings::DEVICE_CHANGE_DESCRIPTION)
                        .when(device.shares_pc_login_slot(), |this| {
                            this.child(
                                div()
                                    .text_color(t.warning_text)
                                    .child(strings::PC_SLOT_WARNING_DETAIL),
                            )
                        }),
                )
                .ok_text(strings::DEVICE_CHANGE_CONFIRM)
                .ok_variant(ButtonVariant::Danger)
                .cancel_text(strings::CANCEL)
                .on_ok(move |_, window, cx| {
                    change_device_and_log_out(changed.clone(), window, cx);
                    true
                })
        });
    }

    fn save_identity(
        &self,
        identity: IdentityOverride,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.change(window, cx, |settings| settings.identity = identity);
    }

    fn header(&self, t: &Tokens, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .px_4()
            .py_3()
            .gap_2()
            .bg(t.surface)
            .border_b_1()
            .border_color(t.border)
            .child(
                Button::new("settings-back")
                    .ghost()
                    .small()
                    .icon(IconName::ArrowLeft)
                    .label(strings::BACK)
                    .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
            )
            .child(
                div()
                    .text_lg()
                    .font_weight(FontWeight::BOLD)
                    .child(strings::SETTINGS),
            )
    }

    fn account(
        &self,
        settings: &Settings,
        logged_in: bool,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let device = settings.device;
        let devices = v_flex()
            .gap_2()
            .child(
                RadioGroup::vertical("device")
                    .children(
                        DEVICES
                            .iter()
                            .map(|d| Radio::new(device_id(*d)).label(device_label(*d))),
                    )
                    .selected_index(DEVICES.iter().position(|d| *d == device))
                    .on_change(cx.listener(|this, ix: &usize, window, cx| {
                        if let Some(device) = DEVICES.get(*ix) {
                            this.choose_device(*device, window, cx);
                        }
                    })),
            )
            .child(hint(device_hint(device), t))
            .when(device.shares_pc_login_slot(), |this| {
                this.child(
                    Alert::warning("pc-slot-warning", strings::PC_SLOT_WARNING_DETAIL)
                        .title(strings::PC_SLOT_WARNING)
                        .bg(t.warning)
                        .border_color(t.warning)
                        .text_color(t.on_warning),
                )
            });

        let typed = self.identity.typed(cx);
        let shown = self.identity.shown();
        let identity = v_flex()
            .gap_3()
            .children(self.identity.inputs().map(|(label, input)| {
                v_flex()
                    .gap_1()
                    .child(hint(label, t))
                    .child(Input::new(input).small())
            }))
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("identity-reset")
                            .outline()
                            .small()
                            .label(strings::IDENTITY_RESET)
                            .disabled(*shown == IdentityOverride::default())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.save_identity(IdentityOverride::default(), window, cx);
                            })),
                    )
                    .child(
                        Button::new("identity-save")
                            .primary()
                            .small()
                            .label(strings::IDENTITY_SAVE)
                            .disabled(typed == *shown)
                            .on_click(cx.listener(|this, _, window, cx| {
                                let typed = this.identity.typed(cx);
                                this.save_identity(typed, window, cx);
                            })),
                    ),
            );

        card(t)
            .child(stacked(
                strings::DEVICE_HEADING,
                logged_in.then_some(strings::DEVICE_CHANGE_HINT),
                devices,
                t,
            ))
            .child(stacked(
                strings::IDENTITY_HEADING,
                Some(strings::IDENTITY_HINT),
                identity,
                t,
            ))
            .when(logged_in, |this| {
                this.child(field(
                    strings::LOGOUT,
                    Some(strings::LOGOUT_DESCRIPTION.into()),
                    Button::new("settings-logout")
                        .danger()
                        .small()
                        .icon(AppIcon::LogOut)
                        .label(strings::LOGOUT)
                        .on_click(|_, window, cx| confirm_logout(window, cx)),
                    t,
                ))
            })
    }

    fn notifications(
        &self,
        settings: &Settings,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let on = settings.notifications;
        let selected = PREVIEWS
            .iter()
            .position(|(preview, _)| *preview == settings.notification_preview);
        card(t)
            .child(field(
                strings::NOTIFICATIONS_ON,
                Some(strings::NOTIFICATIONS_ON_HINT.into()),
                Switch::new("notifications")
                    .checked(on)
                    .on_click(cx.listener(|this, on: &bool, window, cx| {
                        this.change(window, cx, |s| s.notifications = *on);
                    })),
                t,
            ))
            .child(stacked(
                strings::NOTIFICATION_PREVIEW_HEADING,
                Some(strings::NOTIFICATION_PRIVACY_HINT),
                RadioGroup::vertical("notification-preview")
                    .children(PREVIEWS.iter().enumerate().map(|(ix, (_, label))| {
                        Radio::new(("notification-preview", ix)).label(*label)
                    }))
                    .selected_index(selected)
                    .disabled(!on)
                    .on_change(cx.listener(|this, ix: &usize, window, cx| {
                        if let Some((preview, _)) = PREVIEWS.get(*ix) {
                            let preview = *preview;
                            this.change(window, cx, |s| s.notification_preview = preview);
                        }
                    })),
                t,
            ))
    }

    fn display(&self, settings: &Settings, t: &Tokens, cx: &mut Context<Self>) -> impl IntoElement {
        let schemes = ButtonGroup::new("color-scheme")
            .outline()
            .small()
            .children(SCHEMES.iter().enumerate().map(|(ix, (scheme, label))| {
                Button::new(("color-scheme", ix))
                    .label(*label)
                    .selected(*scheme == settings.color_scheme)
            }))
            .on_click(cx.listener(|this, clicked: &Vec<usize>, window, cx| {
                if let Some((scheme, _)) = clicked.first().and_then(|ix| SCHEMES.get(*ix)) {
                    let scheme = *scheme;
                    this.change(window, cx, |s| s.color_scheme = scheme);
                }
            }));
        let sizes = ButtonGroup::new("font-size")
            .outline()
            .small()
            .children(FONT_SIZES.map(|size| {
                Button::new(("font-size", usize::from(size)))
                    .label(size.to_string())
                    .selected(size == settings.font_size)
            }))
            .on_click(cx.listener(|this, clicked: &Vec<usize>, window, cx| {
                if let Some(size) = clicked
                    .first()
                    .and_then(|ix| FONT_SIZES.into_iter().nth(*ix))
                {
                    this.change(window, cx, |s| s.font_size = size);
                }
            }));
        card(t)
            .child(field(strings::THEME, None, schemes, t))
            .child(field(
                strings::FONT_SIZE,
                Some(strings::font_size_hint(DEFAULT_FONT_SIZE).into()),
                sizes,
                t,
            ))
    }

    fn input(&self, settings: &Settings, t: &Tokens, cx: &mut Context<Self>) -> impl IntoElement {
        card(t).child(field(
            strings::ENTER_SENDS,
            Some(strings::ENTER_SENDS_HINT.into()),
            Switch::new("enter-sends")
                .checked(settings.enter_key == EnterKey::Send)
                .on_click(cx.listener(|this, on: &bool, window, cx| {
                    let enter_key = if *on {
                        EnterKey::Send
                    } else {
                        EnterKey::Newline
                    };
                    this.change(window, cx, |s| s.enter_key = enter_key);
                })),
            t,
        ))
    }

    fn startup(&self, settings: &Settings, t: &Tokens, cx: &mut Context<Self>) -> impl IntoElement {
        card(t).child(field(
            strings::AUTOSTART,
            Some(strings::AUTOSTART_HINT.into()),
            Switch::new("autostart")
                .checked(settings.autostart)
                .on_click(cx.listener(|this, on: &bool, window, cx| {
                    this.change(window, cx, |s| s.autostart = *on);
                })),
            t,
        ))
    }
}

impl Focusable for SettingsView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for SettingsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let store = self.store.read(cx);
        let settings = store.settings().clone();
        let logged_in = store.logged_in();
        let sections: [(&str, AnyElement); 5] = [
            (
                strings::SETTINGS_ACCOUNT,
                self.account(&settings, logged_in, &t, cx)
                    .into_any_element(),
            ),
            (
                strings::SETTINGS_NOTIFICATIONS,
                self.notifications(&settings, &t, cx).into_any_element(),
            ),
            (
                strings::SETTINGS_DISPLAY,
                self.display(&settings, &t, cx).into_any_element(),
            ),
            (
                strings::SETTINGS_INPUT,
                self.input(&settings, &t, cx).into_any_element(),
            ),
            (
                strings::SETTINGS_STARTUP,
                self.startup(&settings, &t, cx).into_any_element(),
            ),
        ];
        v_flex()
            .key_context(SETTINGS_CONTEXT)
            .track_focus(&self.focus)
            .flex_1()
            .min_h_0()
            .child(self.header(&t, cx))
            .child(
                div()
                    .id("settings")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(v_flex().w_full().items_center().px_4().py_6().child(
                        v_flex().w(px(WIDTH)).max_w_full().gap_6().children(
                            sections.into_iter().map(|(title, body)| {
                                v_flex()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(t.text_muted)
                                            .child(title),
                                    )
                                    .child(body)
                            }),
                        ),
                    )),
            )
    }
}

/// Stores `settings` (with a new device type), then logs out so the next login uses it.
fn change_device_and_log_out(settings: Settings, window: &mut Window, cx: &mut App) {
    let daemon = cx.global::<Daemon>().clone();
    window
        .spawn(cx, async move |cx| {
            if let Err(error) = daemon.request(Request::SetSettings(settings)).await {
                let _ = cx.update(|window, cx| settings::failed(&error, window, cx));
                return;
            }
            if let Err(error) = daemon.request(Request::Logout).await {
                debug!("Logout failed: {error}");
                let _ = cx.update(|window, cx| {
                    window.push_notification(Notification::error(strings::LOGOUT_FAILED), cx);
                });
            }
        })
        .detach();
}

/// The box one section's settings sit in.
fn card(t: &Tokens) -> gpui::Div {
    v_flex()
        .gap_5()
        .p_4()
        .rounded_lg()
        .bg(t.surface)
        .border_1()
        .border_color(t.border)
}

/// Muted explanatory text.
fn hint(text: impl Into<SharedString>, t: &Tokens) -> impl IntoElement {
    div()
        .text_xs()
        .line_height(gpui::relative(1.5))
        .text_color(t.text_muted)
        .child(text.into())
}

/// A setting with its control on the right.
fn field(
    label: &'static str,
    detail: Option<SharedString>,
    control: impl IntoElement,
    t: &Tokens,
) -> impl IntoElement {
    h_flex()
        .gap_4()
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_1()
                .child(div().text_sm().child(label))
                .children(detail.map(|detail| hint(detail, t))),
        )
        .child(div().flex_shrink_0().child(control))
}

/// A setting with its control below the label.
fn stacked(
    label: &'static str,
    detail: Option<&'static str>,
    control: impl IntoElement,
    t: &Tokens,
) -> impl IntoElement {
    v_flex()
        .gap_2()
        .child(
            v_flex()
                .gap_1()
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(label),
                )
                .children(detail.map(|detail| hint(detail, t))),
        )
        .child(control)
}
