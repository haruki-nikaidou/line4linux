//! Login and onboarding (issue #18): the first-run Terms of Use notice, keyring setup and
//! unlock, the device type and its PC-slot warning, the QR code and PIN steps, login failures,
//! the kicked and upgrade-required states, and the logout confirmation.
//!
//! The view only reflects the daemon's state ([`screen`]) and sends requests on clicks. A
//! login is started by the user only, never retried by code (AGENTS.md hard rule 5).

use std::rc::Rc;

use gpui::{
    AnyElement, Context, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    div, prelude::FluentBuilder as _, px,
};
use gpui_component::{
    Disableable as _, IconName, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariant, ButtonVariants as _},
    checkbox::Checkbox,
    h_flex,
    notification::Notification,
    radio::{Radio, RadioGroup},
    spinner::Spinner,
    v_flex,
};
use line_core::{
    AppError, DaemonState, DeviceKind, KeyringState, KickReason, LoginFailure, LoginStep, Redacted,
    SessionState, Settings,
};
use line_ipc::{Request, RequestError, Response};
use tracing::{debug, warn};

use crate::icons::AppIcon;
use crate::system::{ipc::Daemon, store::Store, terms::TermsNotice};
use crate::{
    strings,
    theme::{ActiveTokens as _, Tokens},
    views::qr::{QrMatrix, qr_code},
};

/// Width of the centred card.
const CARD_WIDTH: f32 = 480.;

/// Side of the QR code, quiet zone included.
const QR_SIDE: f32 = 240.;

/// Device types in the order the radio group lists them.
const DEVICES: [DeviceKind; 3] = [
    DeviceKind::DesktopWin,
    DeviceKind::IosIpad,
    DeviceKind::AndroidSecondary,
];

/// Why the last login attempt (or the request to start one) failed, as the user sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginProblem {
    /// The QR code or PIN expired.
    Expired,
    /// The phone does not allow logins from other devices (QR-login code 3,
    /// `NOT_ALLOWED_QR_CODE_LOGIN`, line-api.md §3.2).
    NotAllowed,
    /// No network.
    Network,
    /// The credentials could not be stored in the keyring.
    Keyring,
    /// Refused by the server, with its code when there is one.
    Rejected(Option<i32>),
}

impl LoginProblem {
    /// The problem a `LoginStep::Error` reports; `None` for a cancel (the user's own action)
    /// and for upgrade required, which has its own screen.
    pub fn from_failure(failure: LoginFailure) -> Option<Self> {
        Some(match failure {
            LoginFailure::Cancelled | LoginFailure::UpgradeRequired => return None,
            LoginFailure::Timeout => Self::Expired,
            LoginFailure::QrRejected { code: 3 } => Self::NotAllowed,
            LoginFailure::QrRejected { code } | LoginFailure::Rejected { code } => {
                Self::Rejected(Some(code))
            }
            LoginFailure::Network => Self::Network,
            LoginFailure::NoSecretService | LoginFailure::KeyringLocked => Self::Keyring,
        })
    }

    /// The problem of a failed `StartLogin` request; `None` when a login is already running.
    pub fn from_request(error: &RequestError) -> Option<Self> {
        Some(match error {
            RequestError::Daemon(AppError::LoginState) => return None,
            RequestError::Daemon(AppError::NoSecretService | AppError::KeyringLocked) => {
                Self::Keyring
            }
            RequestError::Daemon(AppError::QrLoginRejected { code: 3 }) => Self::NotAllowed,
            RequestError::Daemon(
                AppError::Server { code } | AppError::QrLoginRejected { code },
            ) => Self::Rejected(Some(*code)),
            RequestError::Daemon(AppError::Network) | RequestError::Disconnected => Self::Network,
            _ => Self::Rejected(None),
        })
    }

    fn title(self) -> SharedString {
        match self {
            Self::Expired => strings::LOGIN_EXPIRED.into(),
            Self::NotAllowed => strings::LOGIN_NOT_ALLOWED.into(),
            Self::Network => strings::LOGIN_NETWORK.into(),
            Self::Keyring => strings::LOGIN_KEYRING.into(),
            Self::Rejected(Some(code)) => strings::login_rejected(code).into(),
            Self::Rejected(None) => strings::LOGIN_FAILED.into(),
        }
    }

    fn hint(self) -> &'static str {
        match self {
            Self::NotAllowed => strings::LOGIN_NOT_ALLOWED_HINT,
            _ => strings::LOGIN_RETRY_HINT,
        }
    }
}

/// What the login view shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Screen {
    /// The server wants a newer client; the daemon stopped (no login button).
    UpgradeRequired,
    /// First run: the Terms of Use and ban-risk notice.
    Terms,
    /// No Secret Service provider: setup instructions (owner decision, linux-platform.md §3.8).
    NoKeyring,
    /// The keyring is locked (linux-platform.md §3.7).
    KeyringLocked {
        /// The unlock prompt is open.
        unlocking: bool,
        /// The last unlock was dismissed or failed.
        failed: bool,
    },
    /// The session was ended remotely.
    Kicked(KickReason),
    /// Ready to log in: device type, PC-slot warning and the login button, with the reason the
    /// last attempt failed.
    Start(Option<LoginProblem>),
    /// A login was started; the QR code is on its way.
    Preparing,
    /// Scan this QR code.
    Qr(Redacted<SharedString>),
    /// Enter this PIN on the phone.
    Pin(Redacted<SharedString>),
    /// Logged in; the chat list follows.
    Done,
}

/// The view's own state next to the daemon's.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Local {
    /// The Terms of Use notice was accepted (persisted, [`TermsNotice`]).
    pub terms_accepted: bool,
    /// The "I have read it" box of the Terms of Use notice is ticked.
    pub terms_checked: bool,
    /// A `StartLogin` request is on its way.
    pub starting: bool,
    /// Why the last `StartLogin` request failed.
    pub request_problem: Option<LoginProblem>,
    /// An `UnlockKeyring` request is on its way.
    pub unlocking: bool,
    /// The last `UnlockKeyring` request failed.
    pub unlock_failed: bool,
    /// The user read the kicked notice and went on to the login screen.
    pub kick_seen: bool,
}

/// The screen for the daemon's `state`, its latest login `step` and the view's `local` state.
pub fn screen(state: &DaemonState, step: Option<&LoginStep>, local: &Local) -> Screen {
    if state.session == SessionState::UpgradeRequired
        || step == Some(&LoginStep::Error(LoginFailure::UpgradeRequired))
    {
        return Screen::UpgradeRequired;
    }
    match &state.session {
        SessionState::LoggedIn { .. } => return Screen::Done,
        SessionState::LoggingIn => {
            return match step {
                Some(LoginStep::Qr { url }) => {
                    Screen::Qr(Redacted::new(url.expose().clone().into()))
                }
                Some(LoginStep::Pin { pin }) => {
                    Screen::Pin(Redacted::new(pin.expose().clone().into()))
                }
                Some(LoginStep::Done { .. }) => Screen::Done,
                Some(LoginStep::Error(_)) | None => Screen::Preparing,
            };
        }
        _ if local.starting => return Screen::Preparing,
        _ => {}
    }
    if !local.terms_accepted {
        return Screen::Terms;
    }
    match state.keyring {
        KeyringState::NoSecretService => return Screen::NoKeyring,
        KeyringState::NeedsUnlock => {
            return Screen::KeyringLocked {
                unlocking: local.unlocking,
                failed: local.unlock_failed,
            };
        }
        KeyringState::Ready => {}
    }
    if let SessionState::Kicked { reason } = state.session
        && !local.kick_seen
    {
        return Screen::Kicked(reason);
    }
    let failed = match step {
        Some(LoginStep::Error(failure)) => LoginProblem::from_failure(*failure),
        _ => None,
    };
    Screen::Start(local.request_problem.or(failed))
}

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
        let settings = Settings {
            device,
            ..self.store.read(cx).settings().clone()
        };
        let reply = cx
            .global::<Daemon>()
            .request(Request::SetSettings(settings));
        cx.spawn_in(window, async move |_, cx| {
            if let Err(error) = reply.await {
                debug!("SetSettings failed: {error}");
                let _ = cx.update(|window, cx| {
                    window.push_notification(Notification::error(strings::SETTINGS_FAILED), cx);
                });
            }
        })
        .detach();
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
}

impl Render for LoginView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let store = self.store.read(cx);
        let screen = store
            .daemon()
            .map(|daemon| screen(daemon, store.login(), &self.local));
        let body = screen.map(|screen| self.render_screen(screen, &t, cx));
        v_flex()
            .id("login")
            .size_full()
            .overflow_y_scroll()
            .items_center()
            .py_8()
            .children(body)
    }
}

/// Opens the logout confirmation; logs out when the user confirms.
pub fn confirm_logout(window: &mut Window, cx: &mut gpui::App) {
    window.open_alert_dialog(cx, |alert, _, _| {
        alert
            .confirm()
            .title(strings::LOGOUT_TITLE)
            .description(strings::LOGOUT_DESCRIPTION)
            .ok_text(strings::LOGOUT)
            .ok_variant(ButtonVariant::Danger)
            .cancel_text(strings::CANCEL)
            .on_ok(|_, window, cx| {
                let reply = cx.global::<Daemon>().request(Request::Logout);
                window
                    .spawn(cx, async move |cx| match reply.await {
                        Ok(Response::Done) => {}
                        Ok(_) => warn!("the daemon answered Logout with another kind"),
                        Err(error) => {
                            debug!("Logout failed: {error}");
                            let _ = cx.update(|window, cx| {
                                window.push_notification(
                                    Notification::error(strings::LOGOUT_FAILED),
                                    cx,
                                );
                            });
                        }
                    })
                    .detach();
                true
            })
    });
}

fn device_id(device: DeviceKind) -> &'static str {
    match device {
        DeviceKind::DesktopWin => "device-desktopwin",
        DeviceKind::IosIpad => "device-iosipad",
        DeviceKind::AndroidSecondary => "device-androidsecondary",
    }
}

fn device_label(device: DeviceKind) -> &'static str {
    match device {
        DeviceKind::DesktopWin => strings::DEVICE_DESKTOPWIN,
        DeviceKind::IosIpad => strings::DEVICE_IOSIPAD,
        DeviceKind::AndroidSecondary => strings::DEVICE_ANDROIDSECONDARY,
    }
}

fn device_hint(device: DeviceKind) -> &'static str {
    match device {
        DeviceKind::DesktopWin => strings::DEVICE_DESKTOPWIN_HINT,
        DeviceKind::IosIpad => strings::DEVICE_IOSIPAD_HINT,
        DeviceKind::AndroidSecondary => strings::DEVICE_ANDROIDSECONDARY_HINT,
    }
}

fn kick_reason(reason: KickReason) -> SharedString {
    match reason {
        KickReason::OtherDevice => strings::KICKED_OTHER_DEVICE.into(),
        KickReason::Revoked => strings::KICKED_REVOKED.into(),
        KickReason::Other { code: Some(code) } => strings::kicked_code(code).into(),
        KickReason::Other { code: None } => strings::KICKED_OTHER.into(),
    }
}

fn card(t: &Tokens) -> gpui::Div {
    v_flex()
        .w(px(CARD_WIDTH))
        .max_w_full()
        .gap_4()
        .p_6()
        .rounded_lg()
        .bg(t.surface)
        .border_1()
        .border_color(t.border)
}

fn title(text: impl Into<SharedString>) -> impl IntoElement {
    div()
        .text_lg()
        .font_weight(FontWeight::BOLD)
        .text_center()
        .child(text.into())
}

fn paragraph(text: impl Into<SharedString>, t: &Tokens) -> impl IntoElement {
    div()
        .text_sm()
        .line_height(gpui::relative(1.6))
        .text_color(t.text_muted)
        .child(text.into())
}

fn paragraphs(texts: &[&'static str], t: &Tokens) -> impl IntoElement {
    v_flex()
        .gap_2()
        .children(texts.iter().map(|text| paragraph(*text, t)))
}

fn steps(texts: &[&'static str], t: &Tokens) -> impl IntoElement {
    v_flex()
        .gap_1()
        .children(texts.iter().enumerate().map(|(ix, text)| {
            h_flex()
                .gap_2()
                .items_start()
                .text_sm()
                .child(
                    div()
                        .flex_shrink_0()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.accent_strong)
                        .child(format!("{}.", ix + 1)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_color(t.text_muted)
                        .child(*text),
                )
        }))
}

fn code_block(text: &'static str, t: &Tokens) -> impl IntoElement {
    div()
        .p_3()
        .rounded_md()
        .bg(t.bg)
        .border_1()
        .border_color(t.border)
        .font_family("monospace")
        .text_xs()
        .child(text)
}

fn status_icon(icon: impl Into<gpui_component::Icon>, color: gpui::Rgba) -> impl IntoElement {
    h_flex()
        .justify_center()
        .child(icon.into().size_8().text_color(color))
}

fn error_box(title: SharedString, hint: &'static str, t: &Tokens) -> impl IntoElement {
    v_flex()
        .gap_1()
        .p_3()
        .rounded_md()
        .border_1()
        .border_color(t.danger)
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.danger)
                .child(title),
        )
        .child(div().text_sm().text_color(t.text).child(hint))
}

fn warning_box(title: &'static str, detail: &'static str, t: &Tokens) -> impl IntoElement {
    v_flex()
        .gap_1()
        .p_3()
        .rounded_md()
        .bg(t.warning)
        .text_color(t.on_warning)
        .child(div().text_sm().font_weight(FontWeight::BOLD).child(title))
        .child(div().text_sm().child(detail))
}

fn actions() -> gpui::Div {
    h_flex().justify_center().gap_2()
}

fn cancel_button(cx: &mut Context<LoginView>) -> impl IntoElement {
    actions().child(
        Button::new("login-cancel")
            .ghost()
            .label(strings::CANCEL)
            .on_click(cx.listener(|this, _, _, cx| this.cancel_login(cx))),
    )
}

#[cfg(test)]
mod tests {
    use line_core::Profile;

    use super::*;

    fn state(session: SessionState, keyring: KeyringState) -> DaemonState {
        DaemonState {
            session,
            keyring,
            ..DaemonState::default()
        }
    }

    fn ready() -> Local {
        Local {
            terms_accepted: true,
            ..Local::default()
        }
    }

    fn error(failure: LoginFailure) -> LoginStep {
        LoginStep::Error(failure)
    }

    /// Issue #18 acceptance: every daemon state of the demo's scripted login has a screen.
    #[test]
    fn every_login_state_has_a_screen() {
        let out = state(SessionState::LoggedOut, KeyringState::Ready);
        let running = state(SessionState::LoggingIn, KeyringState::Ready);
        assert_eq!(screen(&out, None, &Local::default()), Screen::Terms);
        assert_eq!(screen(&out, None, &ready()), Screen::Start(None));
        assert_eq!(
            screen(
                &state(SessionState::LoggedOut, KeyringState::NoSecretService),
                None,
                &ready()
            ),
            Screen::NoKeyring
        );
        assert_eq!(
            screen(
                &state(SessionState::LoggedOut, KeyringState::NeedsUnlock),
                None,
                &ready()
            ),
            Screen::KeyringLocked {
                unlocking: false,
                failed: false
            }
        );
        let starting = Local {
            starting: true,
            ..ready()
        };
        assert_eq!(screen(&out, None, &starting), Screen::Preparing);
        assert_eq!(screen(&running, None, &ready()), Screen::Preparing);
        let qr = LoginStep::Qr {
            url: "https://line4linux.invalid/q".to_owned().into(),
        };
        assert_eq!(
            screen(&running, Some(&qr), &ready()),
            Screen::Qr(Redacted::new("https://line4linux.invalid/q".into()))
        );
        let pin = LoginStep::Pin {
            pin: "123456".to_owned().into(),
        };
        assert_eq!(
            screen(&running, Some(&pin), &ready()),
            Screen::Pin(Redacted::new("123456".into()))
        );
        let me = Profile {
            mid: line_core::Mid::parse("u0123456789abcdef0123456789abcdef").unwrap(),
            display_name: "デモ".into(),
            status_message: None,
            picture_path: None,
        };
        let done = LoginStep::Done { me: me.clone() };
        assert_eq!(screen(&running, Some(&done), &ready()), Screen::Done);
        assert_eq!(
            screen(
                &state(SessionState::LoggedIn { me }, KeyringState::Ready),
                None,
                &ready()
            ),
            Screen::Done
        );
    }

    #[test]
    fn failures_kicks_and_upgrades() {
        let out = state(SessionState::LoggedOut, KeyringState::Ready);
        let cases = [
            (LoginFailure::Timeout, Some(LoginProblem::Expired)),
            (
                LoginFailure::QrRejected { code: 3 },
                Some(LoginProblem::NotAllowed),
            ),
            (
                LoginFailure::QrRejected { code: 5 },
                Some(LoginProblem::Rejected(Some(5))),
            ),
            (
                LoginFailure::Rejected { code: 20 },
                Some(LoginProblem::Rejected(Some(20))),
            ),
            (LoginFailure::Network, Some(LoginProblem::Network)),
            (LoginFailure::KeyringLocked, Some(LoginProblem::Keyring)),
            (LoginFailure::Cancelled, None),
        ];
        for (failure, problem) in cases {
            assert_eq!(
                screen(&out, Some(&error(failure)), &ready()),
                Screen::Start(problem),
                "{failure:?}"
            );
        }
        // The request's own error wins over an older attempt's.
        let refused = Local {
            request_problem: Some(LoginProblem::Network),
            ..ready()
        };
        assert_eq!(
            screen(&out, Some(&error(LoginFailure::Timeout)), &refused),
            Screen::Start(Some(LoginProblem::Network))
        );

        let upgrade = state(SessionState::UpgradeRequired, KeyringState::Ready);
        assert_eq!(
            screen(&upgrade, None, &Local::default()),
            Screen::UpgradeRequired
        );
        assert_eq!(
            screen(&out, Some(&error(LoginFailure::UpgradeRequired)), &ready()),
            Screen::UpgradeRequired
        );

        let kicked = state(
            SessionState::Kicked {
                reason: KickReason::OtherDevice,
            },
            KeyringState::Ready,
        );
        assert_eq!(
            screen(&kicked, None, &ready()),
            Screen::Kicked(KickReason::OtherDevice)
        );
        let seen = Local {
            kick_seen: true,
            ..ready()
        };
        assert_eq!(screen(&kicked, None, &seen), Screen::Start(None));
    }

    #[test]
    fn request_errors_map_to_problems() {
        let daemon = |error| RequestError::Daemon(error);
        assert_eq!(
            LoginProblem::from_request(&daemon(AppError::LoginState)),
            None
        );
        assert_eq!(
            LoginProblem::from_request(&daemon(AppError::KeyringLocked)),
            Some(LoginProblem::Keyring)
        );
        assert_eq!(
            LoginProblem::from_request(&RequestError::Disconnected),
            Some(LoginProblem::Network)
        );
        assert_eq!(
            LoginProblem::from_request(&daemon(AppError::Internal("x".into()))),
            Some(LoginProblem::Rejected(None))
        );
    }
}
