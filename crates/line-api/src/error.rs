//! [`ApiError`]: what a failed LINE call means for the engine, and [`classify`], which derives
//! it from a transport failure, an undecodable reply or a declared service exception.
//!
//! Research: docs/src/prepare/line-api.md §3.2 (`SecondaryQrCodeException`), §3.6 (refresh
//! outcomes), §4.10 (not capable), §6 (error codes, logout reasons, HTTP status, rate limits),
//! §8.3 item 2 (must upgrade); docs/src/prepare/line-protocol.md §1.3 (field-1 exceptions,
//! 119 refresh-once, 8 logged out) and §3.3 (statuses). Contract:
//! docs/src/architecture/api.md and docs/src/architecture/errors.md.

use line_core::{AppError, KickReason, LoginFailure};
use line_protocol::idl::{
    AccessTokenRefreshErrorCode, AccessTokenRefreshException, ErrorCode, SecondaryQrCodeErrorCode,
    SecondaryQrCodeException, ServiceException, ShopErrorCode, ShopException, TalkException,
};
use line_protocol::thrift::DecodeError;
use line_protocol::transport::TransportError;

/// Why a LINE call failed, by what the caller has to do about it.
///
/// Messages are for developers and never contain tokens, bodies or the server's free-text
/// `reason`. The user-visible state each variant leads to is the table in
/// `docs/src/architecture/api.md`; [`AppError::from`] is its request-error column.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ApiError {
    /// The session is gone: the user has to log in again. Never retried.
    #[error("logged out: {reason:?}")]
    LoggedOut {
        /// What ended the session.
        reason: LogoutReason,
    },
    /// The server requires a newer client: stop and tell the user, no automatic retry
    /// (`line-api.md` §8.3 item 2).
    #[error("the server requires a newer client version")]
    MustUpgrade,
    /// "API method not capable": the device type lacks this method (`line-api.md` §4.10). Hide
    /// the feature.
    #[error("API method not capable on this device type")]
    NotCapable,
    /// Rate limit or congestion signal: back off for minutes, never retry at once
    /// (`line-api.md` §6.5).
    #[error("rate limited: {0:?}")]
    RateLimited(RateLimit),
    /// A Letter Sealing error code (`E2EE_*`): the E2EE send policy decides (`line-api.md` §4.4,
    /// §6.2).
    #[error("E2EE error {code:?}")]
    E2ee {
        /// The `TalkException` code.
        code: ErrorCode,
    },
    /// The call may succeed after the given action.
    #[error("retryable: {0:?}")]
    Retryable(Retry),
    /// The server refused this request as sent; do not retry it.
    #[error("invalid request: {code:?}")]
    InvalidRequest {
        /// The exception code, when the rejection carries one this build can name
        /// (`TalkException.code`).
        code: Option<ErrorCode>,
    },
    /// The target (message box, message, user) does not exist.
    #[error("not found: {code:?}")]
    NotFound {
        /// The `TalkException` code.
        code: ErrorCode,
    },
    /// The QR login was refused (`SecondaryQrCodeException`); the user may start a new one.
    #[error("login rejected: {code:?}")]
    LoginRejected {
        /// `SecondaryQrCodeException.code`, when present.
        code: Option<SecondaryQrCodeErrorCode>,
    },
    /// The QR code or PIN was not confirmed within the server's long-poll budget
    /// (`longPollingMaxCount`, `line-api.md` §3.2 steps 4 and 7).
    #[error("the login QR code or PIN expired")]
    LoginExpired,
    /// No usable response: network, timeout, or an HTTP status without a class of its own.
    #[error(transparent)]
    Transport(TransportError),
    /// The response was not a decodable Thrift reply, or was a `TApplicationException`
    /// (`line-protocol.md` §1.3).
    #[error("undecodable reply: {0}")]
    Protocol(DecodeError),
    /// The Letter Sealing keys handed over at login are unusable (e2ee.md §5.4); the attempt
    /// ends and no key is registered.
    #[error("login key hand-over failed: {0:?}")]
    KeyHandOver(KeyHandOverFailure),
}

/// Why the login key hand-over failed (`docs/src/prepare/e2ee.md` §5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KeyHandOverFailure {
    /// The ephemeral QR key pair could not be generated.
    KeyGeneration,
    /// The handed-over keychain is malformed, does not decrypt or fails validation.
    Keychain,
    /// The server publishes other key data under our current key id than the keychain
    /// holds.
    Mismatch,
}

/// What ended a session (`line-api.md` §6.3, §3.6, §6.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LogoutReason {
    /// `NOT_AUTHORIZED_DEVICE` (code 8 or reason): revoked from the phone, or the slot was taken.
    NotAuthorizedDevice,
    /// `AUTHENTICATION_DIVESTED_BY_OTHER_DEVICE`: another client took the login slot.
    DivestedByOtherDevice,
    /// `V3_TOKEN_CLIENT_LOGGED_OUT`.
    TokenLoggedOut,
    /// `DEVICE_LOSE`.
    DeviceLose,
    /// `IDENTIFY_MODIFIED`: e-mail, password or phone number changed.
    IdentifyModified,
    /// `DELETED_ACCOUNT`.
    DeletedAccount,
    /// A reason starting with `suspended`.
    Suspended,
    /// `EXPIRED` (only accepted from session and refresh calls).
    Expired,
    /// `LOG_OUT` (only accepted from session and refresh calls).
    LogOut,
    /// `REVOKE` (only accepted from session and refresh calls).
    Revoke,
    /// `AUTHENTICATION_FAILED` (code 1): a forced logout of a secondary device.
    AuthenticationFailed,
    /// `NOT_AVAILABLE_USER` (code 7) from a session call: the account is gone.
    NotAvailableUser,
    /// The token refresh was refused (`AccessTokenRefreshException` `INVALID_REQUEST`, 1000).
    RefreshRejected,
    /// The token refresh answered HTTP 400, 401 or 403.
    Unauthorized {
        /// The effective status.
        status: u16,
    },
    /// No session is installed: login has not finished, or logout or `end_session` ended it;
    /// never sent by the server.
    NoSession,
}

impl LogoutReason {
    /// The reason shown to the user in [`line_core::SessionState::Kicked`].
    pub fn kick_reason(self) -> KickReason {
        match self {
            LogoutReason::DivestedByOtherDevice => KickReason::OtherDevice,
            LogoutReason::NotAuthorizedDevice
            | LogoutReason::TokenLoggedOut
            | LogoutReason::DeviceLose
            | LogoutReason::Expired
            | LogoutReason::LogOut
            | LogoutReason::Revoke
            | LogoutReason::RefreshRejected => KickReason::Revoked,
            LogoutReason::AuthenticationFailed => KickReason::Other {
                code: Some(ErrorCode::AUTHENTICATION_FAILED.0),
            },
            LogoutReason::NotAvailableUser => KickReason::Other {
                code: Some(ErrorCode::NOT_AVAILABLE_USER.0),
            },
            LogoutReason::IdentifyModified
            | LogoutReason::DeletedAccount
            | LogoutReason::Suspended
            | LogoutReason::Unauthorized { .. }
            | LogoutReason::NoSession => KickReason::Other { code: None },
        }
    }
}

/// Which rate-limit signal arrived (`line-api.md` §6.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RateLimit {
    /// `EXCESSIVE_ACCESS` (4), `ABUSE_BLOCK` (35), `CONGESTION_CONTROL` (58) or `SERVER_BUSY`
    /// (101). After `ABUSE_BLOCK` the engine stops sending entirely.
    Code(ErrorCode),
    /// HTTP 429 or 5xx.
    Http {
        /// The effective status.
        status: u16,
    },
}

/// What has to happen before a retryable call is tried again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Retry {
    /// `MUST_REFRESH_V3_TOKEN` (119), or HTTP 400/401/403 on a session or talk call: refresh
    /// the access token, then replay the request **once**; a failed refresh is
    /// [`ApiError::LoggedOut`] (`line-api.md` §3.6, §6.4).
    RefreshToken,
    /// `REFRESH_MEDIA_FLOW` (122): call `determineMediaMessageFlow` again, then retry once.
    RefreshMediaFlow,
    /// `SHOULD_RETRY` (115): transient; retry once.
    Once,
    /// `RETRY_REQUIRED` (1001) from the token refresh: back off with the server's retry
    /// policy, keep the old token meanwhile (`line-api.md` §3.6).
    BackOff,
    /// HTTP 408 or 410: the long-poll window ended without news; poll again
    /// (`line-api.md` §3.2 step 4, `line-protocol.md` §3.3).
    PollAgain,
    /// `ShopException` `INTERNAL_SERVER_ERROR`, `SERVICE_IN_MAINTENANCE_MODE` or
    /// `SERVICE_UNAVAILABLE`: the shop is down. Keep what is cached and try again at the next
    /// trigger (login, `NOTIFIED_UPDATE_PURCHASES`, the user), never at once
    /// (`line-api.md` §4.11).
    Later,
}

/// Which kind of call failed; some codes mean different things per context.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CallContext {
    /// The QR login RPCs (`/acct/lgn/sq/v1`, `/acct/lp/lgn/sq/v1`).
    Login,
    /// `AccessTokenRefreshService` (`refresh`, `reportRefreshedAccessToken`).
    TokenRefresh,
    /// Calls that check or end the session: `getProfile` (also right after login),
    /// `logoutV2`, `logoutZ`. Generic logout reasons and must-upgrade codes count here.
    Session,
    /// Every other TalkService, SyncService or ShopService call.
    Talk,
}

impl CallContext {
    /// Contexts where the generic logout reasons `EXPIRED`, `LOG_OUT`, `REVOKE` and
    /// `NOT_AVAILABLE_USER` mean "this session is gone" (`line-api.md` §6.3: an expired
    /// invitation ticket also says `EXPIRED`).
    fn checks_session(self) -> bool {
        matches!(self, CallContext::Session | CallContext::TokenRefresh)
    }

    /// Contexts where 11 and 50 mean the client is too old (issue #34; `line-api.md` §8.3).
    fn checks_version(self) -> bool {
        matches!(self, CallContext::Login | CallContext::Session)
    }
}

/// A failed call before classification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallFailure {
    /// The transport produced no usable reply (including a non-200 effective status).
    Transport(TransportError),
    /// The reply did not decode.
    Decode(DecodeError),
    /// The reply carried the endpoint's declared exception (result field 1).
    Exception(ServiceException),
}

impl From<TransportError> for CallFailure {
    fn from(error: TransportError) -> Self {
        CallFailure::Transport(error)
    }
}

impl From<DecodeError> for CallFailure {
    fn from(error: DecodeError) -> Self {
        CallFailure::Decode(error)
    }
}

impl From<ServiceException> for CallFailure {
    fn from(exception: ServiceException) -> Self {
        CallFailure::Exception(exception)
    }
}

/// Classifies a failed call made in `context`. Pure; the rules are the table in
/// `docs/src/architecture/api.md`.
pub fn classify(context: CallContext, failure: CallFailure) -> ApiError {
    match failure {
        CallFailure::Transport(error) => classify_transport(context, error),
        CallFailure::Decode(error) => ApiError::Protocol(error),
        CallFailure::Exception(ServiceException::Talk(exception)) => {
            classify_talk(context, &exception)
        }
        CallFailure::Exception(ServiceException::SecondaryQrCode(exception)) => {
            classify_qr(&exception)
        }
        CallFailure::Exception(ServiceException::AccessTokenRefresh(exception)) => {
            classify_refresh(&exception)
        }
        CallFailure::Exception(ServiceException::Shop(exception)) => classify_shop(&exception),
    }
}

fn classify_transport(context: CallContext, error: TransportError) -> ApiError {
    let TransportError::Status { status } = error else {
        return ApiError::Transport(error);
    };
    match status {
        408 | 410 => ApiError::Retryable(Retry::PollAgain),
        429 | 500..=599 => ApiError::RateLimited(RateLimit::Http { status }),
        400 | 401 | 403 => match context {
            CallContext::TokenRefresh => ApiError::LoggedOut {
                reason: LogoutReason::Unauthorized { status },
            },
            CallContext::Session | CallContext::Talk => ApiError::Retryable(Retry::RefreshToken),
            CallContext::Login => ApiError::Transport(error),
        },
        _ => ApiError::Transport(error),
    }
}

/// Logout reasons that cannot be confused with unrelated failures; accepted from any call
/// (line-rs `LogoutReason::from_error_for`, `line-api.md` §6.3).
const SPECIFIC_LOGOUT_REASONS: [(&str, LogoutReason); 6] = [
    ("NOT_AUTHORIZED_DEVICE", LogoutReason::NotAuthorizedDevice),
    (
        "AUTHENTICATION_DIVESTED_BY_OTHER_DEVICE",
        LogoutReason::DivestedByOtherDevice,
    ),
    ("V3_TOKEN_CLIENT_LOGGED_OUT", LogoutReason::TokenLoggedOut),
    ("DEVICE_LOSE", LogoutReason::DeviceLose),
    ("IDENTIFY_MODIFIED", LogoutReason::IdentifyModified),
    ("DELETED_ACCOUNT", LogoutReason::DeletedAccount),
];

/// Logout reasons too generic to trust outside session and refresh calls.
const GENERIC_LOGOUT_REASONS: [(&str, LogoutReason); 3] = [
    ("EXPIRED", LogoutReason::Expired),
    ("LOG_OUT", LogoutReason::LogOut),
    ("REVOKE", LogoutReason::Revoke),
];

/// Substring of the `reason` LINE sends for a method the device type lacks (linejs and
/// line-rs match it case-insensitively, `line-api.md` §4.10).
const NOT_CAPABLE_REASON: &str = "api method not capable";

fn logout_reason(
    context: CallContext,
    code: Option<ErrorCode>,
    reason: Option<&str>,
) -> Option<LogoutReason> {
    // CHRLINE matches the code name or the reason exactly, plus `suspended*`.
    let names = [code.and_then(ErrorCode::name), reason];
    let lookup = |table: &[(&str, LogoutReason)]| {
        names.iter().flatten().find_map(|name| {
            table
                .iter()
                .find(|(known, _)| known == name)
                .map(|(_, reason)| *reason)
        })
    };
    if let Some(found) = lookup(&SPECIFIC_LOGOUT_REASONS) {
        return Some(found);
    }
    if reason.is_some_and(|reason| reason.starts_with("suspended")) {
        return Some(LogoutReason::Suspended);
    }
    if context.checks_session()
        && let Some(found) = lookup(&GENERIC_LOGOUT_REASONS)
    {
        return Some(found);
    }
    match code? {
        ErrorCode::AUTHENTICATION_FAILED => Some(LogoutReason::AuthenticationFailed),
        ErrorCode::NOT_AVAILABLE_USER if context.checks_session() => {
            Some(LogoutReason::NotAvailableUser)
        }
        _ => None,
    }
}

fn classify_talk(context: CallContext, exception: &TalkException) -> ApiError {
    let reason = exception.reason.as_deref();
    if let Some(reason) = logout_reason(context, exception.code, reason) {
        return ApiError::LoggedOut { reason };
    }
    if reason.is_some_and(|reason| reason.to_ascii_lowercase().contains(NOT_CAPABLE_REASON)) {
        return ApiError::NotCapable;
    }
    let Some(code) = exception.code else {
        return ApiError::InvalidRequest { code: None };
    };
    match code {
        ErrorCode::MUST_REFRESH_V3_TOKEN => ApiError::Retryable(Retry::RefreshToken),
        ErrorCode::REFRESH_MEDIA_FLOW => ApiError::Retryable(Retry::RefreshMediaFlow),
        ErrorCode::SHOULD_RETRY => ApiError::Retryable(Retry::Once),
        ErrorCode::INCOMPATIBLE_APP_VERSION | ErrorCode::MUST_UPGRADE => {
            if context.checks_version() {
                ApiError::MustUpgrade
            } else {
                // 11 also answers Flex sends from personal accounts (`line-api.md` §4.4).
                ApiError::NotCapable
            }
        }
        // [INFERENCE from the name] `NOT_AVAILABLE_API` (117).
        ErrorCode::NOT_AVAILABLE_API => ApiError::NotCapable,
        ErrorCode::EXCESSIVE_ACCESS
        | ErrorCode::ABUSE_BLOCK
        | ErrorCode::CONGESTION_CONTROL
        | ErrorCode::SERVER_BUSY => ApiError::RateLimited(RateLimit::Code(code)),
        ErrorCode::NOT_FOUND
        | ErrorCode::NO_SUCH_MESSAGE_BOX
        | ErrorCode::NOT_AVAILABLE_MESSAGE_BOX
        | ErrorCode::MESSAGE_NOT_FOUND
        | ErrorCode::NOT_AVAILABLE_USER => ApiError::NotFound { code },
        _ if code.name().is_some_and(|name| name.starts_with("E2EE_")) => ApiError::E2ee { code },
        _ => ApiError::InvalidRequest { code: Some(code) },
    }
}

fn classify_qr(exception: &SecondaryQrCodeException) -> ApiError {
    match exception.code {
        Some(SecondaryQrCodeErrorCode::APP_UPGRADE_REQUIRED) => ApiError::MustUpgrade,
        code => ApiError::LoginRejected { code },
    }
}

fn classify_refresh(exception: &AccessTokenRefreshException) -> ApiError {
    match exception.error_code {
        Some(AccessTokenRefreshErrorCode::INVALID_REQUEST) => ApiError::LoggedOut {
            reason: LogoutReason::RefreshRejected,
        },
        Some(AccessTokenRefreshErrorCode::RETRY_REQUIRED) => ApiError::Retryable(Retry::BackOff),
        _ => ApiError::InvalidRequest { code: None },
    }
}

/// `ShopException` (`line-api.md` §4.11). Whether `DESKTOPWIN` may call ShopService is
/// unverified, so the not-capable reason is honoured here too. `AUTHENTICATION_FAILED` is read
/// as an expired token **[INFERENCE from the name]**: refresh and replay once, and only a
/// refused refresh ends the session.
fn classify_shop(exception: &ShopException) -> ApiError {
    if exception
        .reason
        .as_deref()
        .is_some_and(|reason| reason.to_ascii_lowercase().contains(NOT_CAPABLE_REASON))
    {
        return ApiError::NotCapable;
    }
    match exception.code {
        Some(ShopErrorCode::AUTHENTICATION_FAILED) => ApiError::Retryable(Retry::RefreshToken),
        Some(
            ShopErrorCode::INTERNAL_SERVER_ERROR
            | ShopErrorCode::SERVICE_IN_MAINTENANCE_MODE
            | ShopErrorCode::SERVICE_UNAVAILABLE,
        ) => ApiError::Retryable(Retry::Later),
        _ => ApiError::InvalidRequest { code: None },
    }
}

/// The request-error column of the `ApiError` → user-visible state table
/// (`docs/src/architecture/api.md`). Session effects (kicked, upgrade required) are applied
/// by the engine; this only tells the GUI why the request failed.
impl From<ApiError> for AppError {
    fn from(error: ApiError) -> Self {
        match error {
            ApiError::LoggedOut { .. } => AppError::NotLoggedIn,
            ApiError::MustUpgrade => AppError::UpgradeRequired,
            ApiError::NotCapable => AppError::Unsupported,
            ApiError::RateLimited(_) => AppError::RateLimited,
            ApiError::E2ee { code } => AppError::Server { code: code.0 },
            ApiError::NotFound { .. } => AppError::NotFound,
            ApiError::InvalidRequest { code: Some(code) } => AppError::Server { code: code.0 },
            ApiError::LoginRejected { code: Some(code) } => {
                AppError::QrLoginRejected { code: code.0 }
            }
            ApiError::InvalidRequest { code: None } | ApiError::LoginRejected { code: None } => {
                AppError::Invalid("rejected by the server".into())
            }
            ApiError::LoginExpired => AppError::LoginState,
            ApiError::Retryable(_) | ApiError::Transport(_) | ApiError::Protocol(_) => {
                AppError::Network
            }
            ApiError::KeyHandOver(_) => AppError::Internal("E2EE key hand-over failed".into()),
        }
    }
}

impl ApiError {
    /// The login-step column of the `ApiError` → user-visible state table
    /// (`docs/src/architecture/api.md`): why a login attempt that failed with this error
    /// ended.
    pub fn login_failure(&self) -> LoginFailure {
        match self {
            ApiError::MustUpgrade => LoginFailure::UpgradeRequired,
            ApiError::LoginExpired => LoginFailure::Timeout,
            ApiError::LoginRejected { code: Some(code) } => {
                LoginFailure::QrRejected { code: code.0 }
            }
            ApiError::InvalidRequest { code: Some(code) } => {
                LoginFailure::Rejected { code: code.0 }
            }
            _ => LoginFailure::Network,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shop(code: ShopErrorCode, reason: &str) -> ApiError {
        let exception = ShopException {
            code: Some(code),
            reason: Some(reason.into()),
            parameter_map: None,
        };
        classify(CallContext::Talk, ServiceException::Shop(exception).into())
    }

    #[test]
    fn shop_exceptions_never_end_the_session_directly() {
        assert_eq!(
            shop(ShopErrorCode::AUTHENTICATION_FAILED, ""),
            ApiError::Retryable(Retry::RefreshToken)
        );
        assert_eq!(
            shop(ShopErrorCode::SERVICE_IN_MAINTENANCE_MODE, ""),
            ApiError::Retryable(Retry::Later)
        );
        assert_eq!(
            shop(ShopErrorCode::NOT_FOUND, "API method not capable"),
            ApiError::NotCapable
        );
        assert_eq!(
            shop(ShopErrorCode::NOT_FOUND, ""),
            ApiError::InvalidRequest { code: None }
        );
    }

    #[test]
    fn login_failures_follow_the_state_table() {
        let cases = [
            (ApiError::MustUpgrade, LoginFailure::UpgradeRequired),
            (ApiError::LoginExpired, LoginFailure::Timeout),
            (
                ApiError::LoginRejected {
                    code: Some(SecondaryQrCodeErrorCode(3)),
                },
                LoginFailure::QrRejected { code: 3 },
            ),
            (
                ApiError::InvalidRequest {
                    code: Some(ErrorCode(20)),
                },
                LoginFailure::Rejected { code: 20 },
            ),
            (
                ApiError::LoginRejected { code: None },
                LoginFailure::Network,
            ),
            (ApiError::Retryable(Retry::Later), LoginFailure::Network),
        ];
        for (error, failure) in cases {
            assert_eq!(error.login_failure(), failure, "{error:?}");
        }
    }
}
