//! Login and onboarding (issue #18): the first-run Terms of Use notice, keyring setup and
//! unlock, the device type and its PC-slot warning, the QR code and PIN steps, login failures,
//! and the kicked and upgrade-required states.
//!
//! The view only reflects the daemon's state ([`screen()`]) and sends requests on clicks. A
//! login is started by the user only, never retried by code (AGENTS.md hard rule 5).

mod card;
mod qr;
mod screen;

use std::rc::Rc;

use gpui::{
    AnyElement, Context, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    div, prelude::FluentBuilder as _, px,
};
use gpui_component::{
    Disableable as _, IconName, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    h_flex,
    notification::Notification,
    radio::{Radio, RadioGroup},
    spinner::Spinner,
    v_flex,
};
use line_core::{DeviceKind, SessionState};
use line_ipc::Request;
use tracing::{debug, warn};

use crate::components::device::{DEVICES, device_hint, device_id, device_label};
use crate::icons::AppIcon;
use crate::system::{ipc::Daemon, settings, store::Store, terms::TermsNotice};
use crate::{
    strings,
    theme::{ActiveTokens as _, Tokens},
};

use card::{
    actions, card, code_block, error_box, paragraph, paragraphs, status_icon, steps, title,
    warning_box,
};
use qr::{QrMatrix, qr_code};
use screen::{Local, LoginProblem, Screen, kick_reason, screen};

/// Side of the QR code, quiet zone included.
const QR_SIDE: f32 = 240.;

/// Full-window login and onboarding, shown while there is no session.
pub struct LoginView {
    store: Entity<Store>,
    local: Local,
    /// The rendered QR code and the URL it encodes.
    qr: Option<(SharedString, Rc<QrMatrix>)>,
}

impl LoginView {
    /// Shows the login state of `store`.
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        cx.observe(&store, |this, store, cx| {
            let session = store.read(cx).daemon().map(|daemon| daemon.session.clone());
            if matches!(
                session,
                Some(SessionState::LoggingIn | SessionState::LoggedIn { .. })
            ) {
                // The attempt is running; the next kick is news again.
                this.local.starting = false;
                this.local.kick_seen = false;
            }
            cx.notify();
        })
        .detach();
        let terms_accepted = cx.global::<TermsNotice>().accepted();
        Self {
            store,
            local: Local {
                terms_accepted,
                ..Local::default()
            },
            qr: None,
        }
    }

    fn accept_terms(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(error) = cx.global_mut::<TermsNotice>().accept() {
            warn!("could not record the accepted notice: {error}");
            window.push_notification(Notification::warning(strings::TERMS_NOT_SAVED), cx);
        }
        self.local.terms_accepted = true;
        cx.notify();
    }

    /// Starts a login. Only ever called from a button click.
    fn start_login(&mut self, cx: &mut Context<Self>) {
        if self.local.starting {
            return;
        }
        self.local.starting = true;
        self.local.request_problem = None;
        let reply = cx.global::<Daemon>().request(Request::StartLogin);
        cx.spawn(async move |this, cx| {
            let reply = reply.await;
            this.update(cx, |this, cx| {
                if let Err(error) = reply {
                    debug!("StartLogin failed: {error}");
                    this.local.starting = false;
                    this.local.request_problem = LoginProblem::from_request(&error);
                }
                cx.notify();
            })
        })
        .detach();
        cx.notify();
    }

    fn cancel_login(&mut self, cx: &mut Context<Self>) {
        let reply = cx.global::<Daemon>().request(Request::CancelLogin);
        cx.background_executor()
            .spawn(async move {
                if let Err(error) = reply.await {
                    debug!("CancelLogin failed: {error}");
                }
            })
            .detach();
    }

    fn unlock_keyring(&mut self, cx: &mut Context<Self>) {
        if self.local.unlocking {
            return;
        }
        self.local.unlocking = true;
        self.local.unlock_failed = false;
        let reply = cx.global::<Daemon>().request(Request::UnlockKeyring);
        cx.spawn(async move |this, cx| {
            let reply = reply.await;
            this.update(cx, |this, cx| {
                this.local.unlocking = false;
                if let Err(error) = reply {
                    debug!("UnlockKeyring failed: {error}");
                    this.local.unlock_failed = true;
                }
                cx.notify();
            })
        })
        .detach();
        cx.notify();
    }

    fn set_device(&mut self, device: DeviceKind, window: &mut Window, cx: &mut Context<Self>) {
        let settings = self.store.read(cx).settings().clone().with_device(device);
        settings::save(settings, window, cx);
    }

    /// The QR code for `url`, encoded once per URL.
    fn qr_matrix(&mut self, url: &SharedString) -> Option<Rc<QrMatrix>> {
        if self.qr.as_ref().map(|(shown, _)| shown) != Some(url) {
            let matrix = QrMatrix::encode(url)?;
            self.qr = Some((url.clone(), Rc::new(matrix)));
        }
        self.qr.as_ref().map(|(_, matrix)| matrix.clone())
    }

    fn terms(&self, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let checked = self.local.terms_checked;
        card(t)
            .child(title(strings::TERMS_TITLE))
            .child(paragraphs(&strings::TERMS_BODY, t))
            .child(
                Checkbox::new("terms-read")
                    .label(strings::TERMS_CHECK)
                    .checked(checked)
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.local.terms_checked = *checked;
                        cx.notify();
                    })),
            )
            .child(
                actions().child(
                    Button::new("terms-accept")
                        .primary()
                        .label(strings::TERMS_ACCEPT)
                        .disabled(!checked)
                        .on_click(cx.listener(|this, _, window, cx| this.accept_terms(window, cx))),
                ),
            )
            .into_any_element()
    }

    fn start(
        &self,
        problem: Option<LoginProblem>,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let device = self.store.read(cx).settings().device;
        let selected = DEVICES.iter().position(|d| *d == device);
        let label = if problem.is_some() {
            strings::LOGIN_AGAIN
        } else {
            strings::LOGIN
        };
        card(t)
            .child(title(strings::LOGIN_TITLE))
            .children(problem.map(|problem| error_box(problem.title(), problem.hint(), t)))
            .child(paragraph(strings::LOGIN_INTRO, t))
            .child(
                v_flex()
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(strings::DEVICE_HEADING),
                    )
                    .child(
                        RadioGroup::vertical("device")
                            .children(
                                DEVICES
                                    .iter()
                                    .map(|d| Radio::new(device_id(*d)).label(device_label(*d))),
                            )
                            .selected_index(selected)
                            .on_change(cx.listener(|this, ix: &usize, window, cx| {
                                if let Some(device) = DEVICES.get(*ix) {
                                    this.set_device(*device, window, cx);
                                }
                            })),
                    )
                    .child(paragraph(device_hint(device), t)),
            )
            .when(device.shares_pc_login_slot(), |this| {
                this.child(warning_box(
                    strings::PC_SLOT_WARNING,
                    strings::PC_SLOT_WARNING_DETAIL,
                    t,
                ))
            })
            .child(
                actions().child(
                    Button::new("login")
                        .primary()
                        .label(label)
                        .on_click(cx.listener(|this, _, _, cx| this.start_login(cx))),
                ),
            )
            .into_any_element()
    }

    fn render_screen(&mut self, screen: Screen, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        match screen {
            Screen::UpgradeRequired => card(t)
                .child(status_icon(IconName::TriangleAlert, t.danger))
                .child(title(strings::UPGRADE_REQUIRED))
                .child(paragraph(strings::UPGRADE_REQUIRED_HINT, t))
                .child(
                    actions().child(
                        Button::new("upgrade-settings")
                            .primary()
                            .icon(IconName::Settings)
                            .label(strings::SETTINGS)
                            .on_click(cx.listener(|this, _, _, cx| this.open_settings(cx))),
                    ),
                )
                .into_any_element(),
            Screen::Terms => self.terms(t, cx),
            Screen::NoKeyring => card(t)
                .child(status_icon(AppIcon::Lock, t.warning_text))
                .child(title(strings::NO_KEYRING))
                .child(paragraphs(&strings::NO_KEYRING_BODY, t))
                .child(code_block(strings::NO_KEYRING_NIXOS, t))
                .child(paragraph(strings::NO_KEYRING_RESTART, t))
                .child(code_block(strings::RESTART_DAEMON_COMMAND, t))
                .into_any_element(),
            Screen::KeyringLocked { unlocking, failed } => card(t)
                .child(status_icon(AppIcon::Lock, t.warning_text))
                .child(title(strings::KEYRING_LOCKED))
                .child(paragraph(
                    if unlocking {
                        strings::KEYRING_UNLOCKING
                    } else {
                        strings::KEYRING_LOCKED_HINT
                    },
                    t,
                ))
                .when(failed, |this| {
                    this.child(error_box(
                        strings::KEYRING_UNLOCK_FAILED.into(),
                        strings::KEYRING_UNLOCK_FAILED_HINT,
                        t,
                    ))
                })
                .child(
                    actions().child(
                        Button::new("unlock")
                            .primary()
                            .label(strings::KEYRING_UNLOCK)
                            .loading(unlocking)
                            .on_click(cx.listener(|this, _, _, cx| this.unlock_keyring(cx))),
                    ),
                )
                .into_any_element(),
            Screen::Kicked(reason) => card(t)
                .child(status_icon(IconName::Info, t.text_muted))
                .child(title(strings::KICKED))
                .child(paragraph(kick_reason(reason), t))
                .child(
                    actions().child(
                        Button::new("kicked-continue")
                            .primary()
                            .label(strings::LOGIN_AGAIN)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.local.kick_seen = true;
                                cx.notify();
                            })),
                    ),
                )
                .into_any_element(),
            Screen::Start(problem) => self.start(problem, t, cx),
            Screen::Preparing => card(t)
                .child(h_flex().justify_center().child(Spinner::new().large()))
                .child(title(strings::LOGIN_PREPARING))
                .child(cancel_button(cx))
                .into_any_element(),
            Screen::Qr(url) => {
                let code = self
                    .qr_matrix(url.expose())
                    .map(|matrix| qr_code(matrix, px(QR_SIDE), t));
                let missing = code.is_none();
                card(t)
                    .child(title(strings::QR_TITLE))
                    .child(
                        h_flex()
                            .justify_center()
                            .py_2()
                            .children(code)
                            .when(missing, |this| {
                                this.child(paragraph(strings::QR_UNAVAILABLE, t))
                            }),
                    )
                    .child(steps(&strings::QR_STEPS, t))
                    .child(cancel_button(cx))
                    .into_any_element()
            }
            Screen::Pin(pin) => card(t)
                .child(status_icon(AppIcon::Smartphone, t.accent_strong))
                .child(title(strings::PIN_TITLE))
                .child(
                    h_flex().justify_center().py_3().child(
                        div()
                            .text_size(px(40.))
                            .font_weight(FontWeight::BOLD)
                            .letter_spacing(px(8.))
                            .child(pin.into_inner()),
                    ),
                )
                .child(paragraph(strings::PIN_HINT, t))
                .child(paragraph(strings::PIN_TIME_LIMIT, t))
                .child(cancel_button(cx))
                .into_any_element(),
            Screen::Done => card(t)
                .child(h_flex().justify_center().child(Spinner::new().large()))
                .child(title(strings::LOGIN_DONE))
                .into_any_element(),
        }
    }

    fn open_settings(&mut self, cx: &mut Context<Self>) {
        self.store
            .update(cx, |store, cx| store.show_settings(true, cx));
    }
}

impl Render for LoginView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let store = self.store.read(cx);
        let screen = store
            .daemon()
            .map(|daemon| screen(daemon, store.login(), &self.local));
        let body = screen.map(|screen| self.render_screen(screen, &t, cx));
        // The settings (font size, theme, device type, identity) are reachable before a login.
        let settings = Button::new("login-settings")
            .ghost()
            .small()
            .icon(IconName::Settings)
            .tooltip(strings::SETTINGS)
            .on_click(cx.listener(|this, _, _, cx| this.open_settings(cx)));
        div()
            .relative()
            .size_full()
            .child(
                v_flex()
                    .id("login")
                    .size_full()
                    .overflow_y_scroll()
                    .items_center()
                    .py_8()
                    .children(body),
            )
            .child(div().absolute().top_2().right_2().child(settings))
    }
}

fn cancel_button(cx: &mut Context<LoginView>) -> impl IntoElement {
    actions().child(
        Button::new("login-cancel")
            .ghost()
            .label(strings::CANCEL)
            .on_click(cx.listener(|this, _, _, cx| this.cancel_login(cx))),
    )
}
