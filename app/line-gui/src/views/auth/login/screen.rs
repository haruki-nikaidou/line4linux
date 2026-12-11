//! Which login screen to show, from the daemon's state, the latest login step and the view's
//! own state, and how a failed attempt or a kick is told to the user.

use gpui::SharedString;
use line_core::{
    AppError, DaemonState, KeyringState, KickReason, LoginFailure, LoginStep, Redacted,
    SessionState,
};
use line_ipc::RequestError;

use crate::strings;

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

    pub fn title(self) -> SharedString {
        match self {
            Self::Expired => strings::LOGIN_EXPIRED.into(),
            Self::NotAllowed => strings::LOGIN_NOT_ALLOWED.into(),
            Self::Network => strings::LOGIN_NETWORK.into(),
            Self::Keyring => strings::LOGIN_KEYRING.into(),
            Self::Rejected(Some(code)) => strings::login_rejected(code).into(),
            Self::Rejected(None) => strings::LOGIN_FAILED.into(),
        }
    }

    pub fn hint(self) -> &'static str {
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
    /// The Terms of Use notice was accepted (persisted, [`TermsNotice`](crate::system::terms::TermsNotice)).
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

pub fn kick_reason(reason: KickReason) -> SharedString {
    match reason {
        KickReason::OtherDevice => strings::KICKED_OTHER_DEVICE.into(),
        KickReason::Revoked => strings::KICKED_REVOKED.into(),
        KickReason::Other { code: Some(code) } => strings::kicked_code(code).into(),
        KickReason::Other { code: None } => strings::KICKED_OTHER.into(),
    }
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
            region_code: None,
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
