//! [`ApiError`]: what a failed LINE call means for the engine, and [`classify`], which derives
//! it from a transport failure, an undecodable reply or a declared service exception.
//!
//! Research: docs/src/prepare/line-api.md §3.2 (`SecondaryQrCodeException`), §3.6 (refresh
//! outcomes), §4.10 (not capable), §6 (error codes, logout reasons, HTTP status, rate limits),
//! §8.3 item 2 (must upgrade); docs/src/prepare/line-protocol.md §1.3 (field-1 exceptions,
//! 119 refresh-once, 8 logged out) and §3.3 (statuses). Contract:
//! docs/src/architecture/api.md and docs/src/architecture/errors.md.

use line_core::{AppError, KickReason};
use line_protocol::idl::{
    AccessTokenRefreshErrorCode, AccessTokenRefreshException, ErrorCode, SecondaryQrCodeErrorCode,
    SecondaryQrCodeException, ServiceException, TalkException,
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
            | LogoutReason::Unauthorized { .. } => KickReason::Other { code: None },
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
    /// Every other TalkService or SyncService call.
    Talk,
}

impl CallContext {
    /// Contexts where the generic logout reasons `EXPIRED`, `LOG_OUT`, `REVOKE` and
    /// `NOT_AVAILABLE_USER` mean "this session is gone" (`line-api.md` §6.3: an expired
    /// invitation ticket also says `EXPIRED`).
    fn checks_session(self) -> bool {
        matches!(self, CallContext::Session | CallContext::TokenRefresh)
    }

    /// Contexts where 11/50/101 mean the client is too old (issue #34; `line-api.md` §8.3).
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
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use line_protocol::idl::sync_service::SyncArgs;
    use line_protocol::idl::{Method, ServiceException};
    use line_protocol::thrift::{ApplicationException, Reply};

    use super::*;

    fn talk(context: CallContext, code: Option<i32>, reason: Option<&str>) -> ApiError {
        let exception = TalkException {
            code: code.map(ErrorCode),
            reason: reason.map(str::to_owned),
            ..TalkException::default()
        };
        classify(context, ServiceException::Talk(exception).into())
    }

    fn code(context: CallContext, code: i32) -> ApiError {
        talk(context, Some(code), None)
    }

    fn status(context: CallContext, status: u16) -> ApiError {
        classify(context, TransportError::Status { status }.into())
    }

    #[test]
    fn golden_119_reply_means_refresh_then_replay_once() {
        // Compact `sync` reply carrying TalkException 119 (line-protocol.md §1.3).
        let body = [
            0x82, 0x41, 0x00, 0x04, b's', b'y', b'n', b'c', 0x1c, 0x15, 0xee, 0x01, 0x18, 0x01,
            b'x', 0x1b, 0x00, 0x00, 0x00,
        ];
        let Ok(Reply::Exception(exception)) = SyncArgs::decode_reply(&body) else {
            panic!("expected a declared exception");
        };
        let error = classify(CallContext::Talk, ServiceException::Talk(exception).into());
        assert_eq!(error, ApiError::Retryable(Retry::RefreshToken));
    }

    #[test]
    fn http_statuses() {
        for context in [CallContext::Login, CallContext::Talk] {
            assert_eq!(status(context, 408), ApiError::Retryable(Retry::PollAgain));
            assert_eq!(status(context, 410), ApiError::Retryable(Retry::PollAgain));
        }
        for code in [429, 500, 503, 599] {
            assert_eq!(
                status(CallContext::Talk, code),
                ApiError::RateLimited(RateLimit::Http { status: code })
            );
        }
        for code in [400, 401, 403] {
            assert_eq!(
                status(CallContext::Talk, code),
                ApiError::Retryable(Retry::RefreshToken)
            );
            assert_eq!(
                status(CallContext::Session, code),
                ApiError::Retryable(Retry::RefreshToken)
            );
            assert_eq!(
                status(CallContext::TokenRefresh, code),
                ApiError::LoggedOut {
                    reason: LogoutReason::Unauthorized { status: code }
                }
            );
            assert_eq!(
                status(CallContext::Login, code),
                ApiError::Transport(TransportError::Status { status: code })
            );
        }
        assert_eq!(
            status(CallContext::Talk, 404),
            ApiError::Transport(TransportError::Status { status: 404 })
        );
    }

    #[test]
    fn other_transport_failures_stay_transport() {
        for error in [
            TransportError::Timeout {
                after: Duration::from_secs(30),
            },
            TransportError::Connection("synthetic".into()),
            TransportError::Unparsable { status: 503 },
            TransportError::GatewayRejected { status: 404 },
            TransportError::ResponseTooLarge {
                limit: line_protocol::transport::MAX_RESPONSE_BODY,
            },
        ] {
            assert_eq!(
                classify(CallContext::Talk, error.clone().into()),
                ApiError::Transport(error)
            );
        }
    }

    #[test]
    fn decode_errors_are_protocol_errors() {
        let application = DecodeError::Application(ApplicationException::unknown_method("x"));
        assert_eq!(
            classify(CallContext::Talk, application.clone().into()),
            ApiError::Protocol(application)
        );
        assert_eq!(
            classify(CallContext::Login, DecodeError::Eof.into()),
            ApiError::Protocol(DecodeError::Eof)
        );
        for context in [CallContext::Login, CallContext::Talk] {
            assert_eq!(
                classify(context, DecodeError::TooLarge.into()),
                ApiError::Protocol(DecodeError::TooLarge)
            );
        }
    }

    #[test]
    fn token_and_retry_codes() {
        let talk_ctx = CallContext::Talk;
        assert_eq!(
            code(talk_ctx, 119),
            ApiError::Retryable(Retry::RefreshToken)
        );
        assert_eq!(
            code(talk_ctx, 122),
            ApiError::Retryable(Retry::RefreshMediaFlow)
        );
        assert_eq!(code(talk_ctx, 115), ApiError::Retryable(Retry::Once));
    }

    #[test]
    fn specific_logout_reasons_count_everywhere() {
        let logged_out = |reason| ApiError::LoggedOut { reason };
        for context in [CallContext::Talk, CallContext::Session] {
            assert_eq!(
                code(context, 8),
                logged_out(LogoutReason::NotAuthorizedDevice)
            );
            assert_eq!(
                code(context, 1),
                logged_out(LogoutReason::AuthenticationFailed)
            );
            for (name, reason) in SPECIFIC_LOGOUT_REASONS {
                assert_eq!(talk(context, Some(1), Some(name)), logged_out(reason));
            }
            assert_eq!(
                talk(context, Some(0), Some("suspended: synthetic")),
                logged_out(LogoutReason::Suspended)
            );
        }
    }

    #[test]
    fn generic_logout_reasons_only_count_in_session_calls() {
        for (name, reason) in GENERIC_LOGOUT_REASONS {
            assert_eq!(
                talk(CallContext::Session, Some(0), Some(name)),
                ApiError::LoggedOut { reason }
            );
            assert_eq!(
                talk(CallContext::Talk, Some(0), Some(name)),
                ApiError::InvalidRequest {
                    code: Some(ErrorCode::ILLEGAL_ARGUMENT)
                }
            );
        }
        assert_eq!(
            code(CallContext::Session, 7),
            ApiError::LoggedOut {
                reason: LogoutReason::NotAvailableUser
            }
        );
        assert_eq!(
            code(CallContext::Talk, 7),
            ApiError::NotFound {
                code: ErrorCode::NOT_AVAILABLE_USER
            }
        );
    }

    #[test]
    fn must_upgrade_only_from_login_or_session_calls() {
        for value in [11, 50] {
            assert_eq!(code(CallContext::Session, value), ApiError::MustUpgrade);
            assert_eq!(code(CallContext::Talk, value), ApiError::NotCapable);
        }
        let qr = |value: Option<i32>| {
            let exception = SecondaryQrCodeException {
                code: value.map(SecondaryQrCodeErrorCode),
                ..SecondaryQrCodeException::default()
            };
            classify(
                CallContext::Login,
                ServiceException::SecondaryQrCode(exception).into(),
            )
        };
        assert_eq!(qr(Some(101)), ApiError::MustUpgrade);
        assert_eq!(
            qr(Some(3)),
            ApiError::LoginRejected {
                code: Some(SecondaryQrCodeErrorCode::NOT_ALLOWED_QR_CODE_LOGIN)
            }
        );
        assert_eq!(qr(None), ApiError::LoginRejected { code: None });
    }

    #[test]
    fn not_capable_reason() {
        assert_eq!(
            talk(
                CallContext::Talk,
                Some(20),
                Some("API method not capable: 'getContactsV3'")
            ),
            ApiError::NotCapable
        );
        assert_eq!(code(CallContext::Talk, 117), ApiError::NotCapable);
    }

    #[test]
    fn rate_limit_codes() {
        for value in [4, 35, 58, 101] {
            assert_eq!(
                code(CallContext::Talk, value),
                ApiError::RateLimited(RateLimit::Code(ErrorCode(value)))
            );
        }
    }

    #[test]
    fn e2ee_not_found_and_invalid_codes() {
        for value in [82, 83, 84, 86, 87, 88, 89, 90, 99] {
            assert_eq!(
                code(CallContext::Talk, value),
                ApiError::E2ee {
                    code: ErrorCode(value)
                }
            );
        }
        for value in [5, 25, 26, 64] {
            assert_eq!(
                code(CallContext::Talk, value),
                ApiError::NotFound {
                    code: ErrorCode(value)
                }
            );
        }
        for value in [0, 6, 9, 10, 20, 28, 36, 120, 127, 9999] {
            assert_eq!(
                code(CallContext::Talk, value),
                ApiError::InvalidRequest {
                    code: Some(ErrorCode(value))
                }
            );
        }
        assert_eq!(
            talk(CallContext::Talk, None, None),
            ApiError::InvalidRequest { code: None }
        );
    }

    #[test]
    fn token_refresh_codes() {
        let refresh = |value: i32| {
            let exception = AccessTokenRefreshException {
                error_code: Some(AccessTokenRefreshErrorCode(value)),
                ..AccessTokenRefreshException::default()
            };
            classify(
                CallContext::TokenRefresh,
                ServiceException::AccessTokenRefresh(exception).into(),
            )
        };
        assert_eq!(
            refresh(1000),
            ApiError::LoggedOut {
                reason: LogoutReason::RefreshRejected
            }
        );
        assert_eq!(refresh(1001), ApiError::Retryable(Retry::BackOff));
        assert_eq!(refresh(7), ApiError::InvalidRequest { code: None });
    }

    #[test]
    fn kick_reasons() {
        assert_eq!(
            LogoutReason::DivestedByOtherDevice.kick_reason(),
            KickReason::OtherDevice
        );
        assert_eq!(
            LogoutReason::NotAuthorizedDevice.kick_reason(),
            KickReason::Revoked
        );
        assert_eq!(
            LogoutReason::RefreshRejected.kick_reason(),
            KickReason::Revoked
        );
        assert_eq!(
            LogoutReason::AuthenticationFailed.kick_reason(),
            KickReason::Other { code: Some(1) }
        );
        assert_eq!(
            LogoutReason::Suspended.kick_reason(),
            KickReason::Other { code: None }
        );
    }

    #[test]
    fn app_errors() {
        let cases = [
            (
                ApiError::LoggedOut {
                    reason: LogoutReason::Revoke,
                },
                AppError::NotLoggedIn,
            ),
            (ApiError::MustUpgrade, AppError::UpgradeRequired),
            (ApiError::NotCapable, AppError::Unsupported),
            (
                ApiError::RateLimited(RateLimit::Http { status: 429 }),
                AppError::RateLimited,
            ),
            (
                ApiError::E2ee {
                    code: ErrorCode::E2EE_RETRY_ENCRYPT,
                },
                AppError::Server { code: 82 },
            ),
            (
                ApiError::NotFound {
                    code: ErrorCode::MESSAGE_NOT_FOUND,
                },
                AppError::NotFound,
            ),
            (
                ApiError::InvalidRequest {
                    code: Some(ErrorCode::NOT_YOUR_MESSAGE),
                },
                AppError::Server { code: 28 },
            ),
            (
                ApiError::LoginRejected {
                    code: Some(SecondaryQrCodeErrorCode::NOT_ALLOWED_QR_CODE_LOGIN),
                },
                AppError::QrLoginRejected { code: 3 },
            ),
            (ApiError::LoginExpired, AppError::LoginState),
            (ApiError::Retryable(Retry::Once), AppError::Network),
            (
                ApiError::Transport(TransportError::Status { status: 404 }),
                AppError::Network,
            ),
        ];
        for (error, expected) in cases {
            assert_eq!(AppError::from(error), expected);
        }
    }
}
