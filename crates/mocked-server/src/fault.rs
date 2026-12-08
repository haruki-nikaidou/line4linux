//! Scenario and fault injection: TalkException codes (119, 8, logout reasons, rate limits),
//! HTTP statuses, latency, a connection reset mid-body, the 503 HTML page and LEGY's empty 404
//! (docs/src/prepare/line-protocol.md §3.3, §10.3 "Fault injection";
//! docs/src/prepare/line-api.md §6).

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use line_protocol::idl::ErrorCode;

/// Body of the 503 page [`Fault::ServiceUnavailableHtml`] sends: a non-Thrift error page.
pub const SERVICE_UNAVAILABLE_HTML: &str = "<!DOCTYPE html>\n<html><head><title>503 Service Unavailable</title></head>\n<body><h1>503 Service Unavailable</h1></body></html>\n";

/// A `TalkException` a Thrift endpoint answers with, as its declared exception
/// (docs/src/prepare/line-protocol.md §1.3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TalkError {
    /// `ErrorCode` value (docs/src/prepare/line-api.md §6.2).
    pub code: ErrorCode,
    /// `reason`; logout reasons arrive here (docs/src/prepare/line-api.md §6.3).
    pub reason: String,
}

impl TalkError {
    /// A `TalkException` with `code` and `reason`.
    pub fn new(code: ErrorCode, reason: impl Into<String>) -> TalkError {
        TalkError {
            code,
            reason: reason.into(),
        }
    }
}

/// Logout reasons LINE sends when a session is gone (docs/src/prepare/line-api.md §6.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LogoutReason {
    /// `NOT_AUTHORIZED_DEVICE` (sent as code 8).
    NotAuthorizedDevice,
    /// `AUTHENTICATION_DIVESTED_BY_OTHER_DEVICE`.
    DivestedByOtherDevice,
    /// `EXPIRED`.
    Expired,
    /// `LOG_OUT`.
    LogOut,
    /// `REVOKE`.
    Revoke,
    /// `DEVICE_LOSE`.
    DeviceLose,
    /// `IDENTIFY_MODIFIED`.
    IdentifyModified,
    /// `V3_TOKEN_CLIENT_LOGGED_OUT`.
    V3TokenClientLoggedOut,
    /// `DELETED_ACCOUNT`.
    DeletedAccount,
    /// A reason starting with `suspended`.
    Suspended,
}

impl LogoutReason {
    /// Every logout reason.
    pub const ALL: [LogoutReason; 10] = [
        LogoutReason::NotAuthorizedDevice,
        LogoutReason::DivestedByOtherDevice,
        LogoutReason::Expired,
        LogoutReason::LogOut,
        LogoutReason::Revoke,
        LogoutReason::DeviceLose,
        LogoutReason::IdentifyModified,
        LogoutReason::V3TokenClientLoggedOut,
        LogoutReason::DeletedAccount,
        LogoutReason::Suspended,
    ];

    /// The reason string on the wire.
    pub const fn as_str(self) -> &'static str {
        match self {
            LogoutReason::NotAuthorizedDevice => "NOT_AUTHORIZED_DEVICE",
            LogoutReason::DivestedByOtherDevice => "AUTHENTICATION_DIVESTED_BY_OTHER_DEVICE",
            LogoutReason::Expired => "EXPIRED",
            LogoutReason::LogOut => "LOG_OUT",
            LogoutReason::Revoke => "REVOKE",
            LogoutReason::DeviceLose => "DEVICE_LOSE",
            LogoutReason::IdentifyModified => "IDENTIFY_MODIFIED",
            LogoutReason::V3TokenClientLoggedOut => "V3_TOKEN_CLIENT_LOGGED_OUT",
            LogoutReason::DeletedAccount => "DELETED_ACCOUNT",
            LogoutReason::Suspended => "suspended",
        }
    }

    /// The `TalkException` carrying this reason: code 8 for `NOT_AUTHORIZED_DEVICE`,
    /// otherwise `AUTHENTICATION_FAILED` (1) with the reason string
    /// (docs/src/prepare/line-api.md §6.2, §6.3).
    pub fn talk_error(self) -> TalkError {
        let code = match self {
            LogoutReason::NotAuthorizedDevice => ErrorCode::NOT_AUTHORIZED_DEVICE,
            _ => ErrorCode::AUTHENTICATION_FAILED,
        };
        TalkError::new(code, self.as_str())
    }
}

/// Rate-limit and congestion signals (docs/src/prepare/line-api.md §6.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RateLimit {
    /// `EXCESSIVE_ACCESS` (4).
    ExcessiveAccess,
    /// `ABUSE_BLOCK` (35).
    AbuseBlock,
    /// `CONGESTION_CONTROL` (58).
    CongestionControl,
    /// HTTP `429 Too Many Requests`.
    TooManyRequests,
}

/// What the server does instead of (or before) answering normally.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fault {
    /// Wait this long, then answer normally (or apply the next matching fault).
    Latency(Duration),
    /// Send the status line, headers and part of the body, then abort: the HTTP/1.1
    /// connection closes before the announced length, an h2 stream is reset.
    ResetMidBody,
    /// `503` with a `text/html` error page ([`SERVICE_UNAVAILABLE_HTML`]); never wrapped in
    /// `x-lc` (docs/src/prepare/line-protocol.md §3.3).
    ServiceUnavailableHtml,
    /// `404` with an empty body and `server: legy`, LEGY's gateway rejection; never wrapped
    /// in `x-lc` (docs/src/prepare/line-protocol.md §3.3).
    LegyEmptyNotFound,
    /// This HTTP status with an empty body, wrapped in `x-lc` when the request sent `x-lpv: 1`
    /// (e.g. `410` for an idle long-poll, `401`, `429`).
    Status(u16),
    /// A Thrift `REPLY` carrying this `TalkException`. Only Thrift routes can apply it;
    /// elsewhere the server answers `500`.
    Talk(TalkError),
}

impl Fault {
    /// `MUST_REFRESH_V3_TOKEN` (119).
    pub fn must_refresh_token() -> Fault {
        Fault::Talk(TalkError::new(
            ErrorCode::MUST_REFRESH_V3_TOKEN,
            "MUST_REFRESH_V3_TOKEN",
        ))
    }

    /// `NOT_AUTHORIZED_DEVICE` (8).
    pub fn not_authorized_device() -> Fault {
        Fault::Talk(LogoutReason::NotAuthorizedDevice.talk_error())
    }

    /// `MUST_UPGRADE` (50): the app version is too old (docs/src/prepare/line-api.md §1.1.1).
    pub fn must_upgrade() -> Fault {
        Fault::Talk(TalkError::new(ErrorCode::MUST_UPGRADE, "MUST_UPGRADE"))
    }

    /// The `TalkException` for a logout reason ([`LogoutReason::talk_error`]).
    pub fn logout(reason: LogoutReason) -> Fault {
        Fault::Talk(reason.talk_error())
    }

    /// A rate-limit signal: a `TalkException` with code 4, 35 or 58, or HTTP 429.
    pub fn rate_limit(kind: RateLimit) -> Fault {
        let (code, reason) = match kind {
            RateLimit::ExcessiveAccess => (ErrorCode::EXCESSIVE_ACCESS, "EXCESSIVE_ACCESS"),
            RateLimit::AbuseBlock => (ErrorCode::ABUSE_BLOCK, "ABUSE_BLOCK"),
            RateLimit::CongestionControl => (ErrorCode::CONGESTION_CONTROL, "CONGESTION_CONTROL"),
            RateLimit::TooManyRequests => return Fault::Status(429),
        };
        Fault::Talk(TalkError::new(code, reason))
    }
}

/// One injected fault and the requests it applies to.
#[derive(Debug, Clone)]
pub struct FaultRule {
    fault: Fault,
    path: Option<String>,
    method: Option<String>,
    remaining: Option<usize>,
}

impl FaultRule {
    /// A rule applying `fault` once, to the next request on any path.
    pub fn new(fault: Fault) -> FaultRule {
        FaultRule {
            fault,
            path: None,
            method: None,
            remaining: Some(1),
        }
    }

    /// Only requests to exactly this path.
    pub fn path(mut self, path: impl Into<String>) -> FaultRule {
        self.path = Some(path.into());
        self
    }

    /// Only Thrift calls of this method name (implies a Thrift route).
    pub fn method(mut self, method: impl Into<String>) -> FaultRule {
        self.method = Some(method.into());
        self
    }

    /// Apply to the next `n` matching requests instead of one.
    pub fn times(mut self, n: usize) -> FaultRule {
        self.remaining = Some(n);
        self
    }

    /// Apply to every matching request until the plan is cleared.
    pub fn always(mut self) -> FaultRule {
        self.remaining = None;
        self
    }

    fn matches(&self, path: &str, method: Option<&str>) -> bool {
        self.path.as_deref().is_none_or(|p| p == path)
            && self
                .method
                .as_deref()
                .is_none_or(|m| method.is_some_and(|called| called == m))
    }
}

/// The faults matched for one request.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Matched {
    /// Sum of every matching [`Fault::Latency`].
    pub delay: Duration,
    /// The first matching fault that replaces the normal answer.
    pub terminal: Option<Fault>,
}

/// Shared, cloneable list of fault rules of one server. Rules are matched in insertion order;
/// a rule whose count runs out is removed.
#[derive(Debug, Clone, Default)]
pub struct FaultPlan {
    rules: Arc<Mutex<Vec<FaultRule>>>,
}

impl FaultPlan {
    fn lock(&self) -> MutexGuard<'_, Vec<FaultRule>> {
        self.rules.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Adds a rule.
    pub fn push(&self, rule: FaultRule) {
        self.lock().push(rule);
    }

    /// Removes every rule.
    pub fn clear(&self) {
        self.lock().clear();
    }

    /// Number of rules still armed.
    pub fn len(&self) -> usize {
        self.lock().len()
    }

    /// `true` when no rule is armed.
    pub fn is_empty(&self) -> bool {
        self.lock().is_empty()
    }

    /// Consumes the rules matching a request to `path` (Thrift `method`, if any): every
    /// latency rule plus the first terminal rule.
    pub(crate) fn take(&self, path: &str, method: Option<&str>) -> Matched {
        let mut rules = self.lock();
        let mut matched = Matched::default();
        rules.retain_mut(|rule| {
            if !rule.matches(path, method) {
                return true;
            }
            match &rule.fault {
                Fault::Latency(d) => matched.delay += *d,
                _ if matched.terminal.is_some() => return true,
                fault => matched.terminal = Some(fault.clone()),
            }
            match &mut rule.remaining {
                None => true,
                Some(n) => {
                    *n -= 1;
                    *n > 0
                }
            }
        });
        matched
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_match_in_order_and_run_out() {
        let plan = FaultPlan::default();
        plan.push(FaultRule::new(Fault::Status(410)).path("/SYNC4").times(2));
        plan.push(FaultRule::new(Fault::LegyEmptyNotFound));
        plan.push(FaultRule::new(Fault::Latency(Duration::from_millis(5))).always());

        let m = plan.take("/SYNC4", Some("sync"));
        assert_eq!(m.terminal, Some(Fault::Status(410)));
        assert_eq!(m.delay, Duration::from_millis(5));
        assert_eq!(
            plan.take("/S4", None).terminal,
            Some(Fault::LegyEmptyNotFound)
        );
        assert_eq!(plan.take("/SYNC4", None).terminal, Some(Fault::Status(410)));
        let m = plan.take("/SYNC4", None);
        assert_eq!(m.terminal, None);
        assert_eq!(m.delay, Duration::from_millis(5));
        assert_eq!(plan.len(), 1);
    }

    #[test]
    fn method_rules_need_a_thrift_method() {
        let plan = FaultPlan::default();
        plan.push(FaultRule::new(Fault::must_refresh_token()).method("getProfile"));
        assert_eq!(plan.take("/S4", None).terminal, None);
        assert_eq!(plan.take("/S4", Some("noop")).terminal, None);
        assert_eq!(
            plan.take("/S4", Some("getProfile")).terminal,
            Some(Fault::must_refresh_token())
        );
        assert!(plan.is_empty());
    }

    #[test]
    fn logout_reasons_map_to_codes() {
        assert_eq!(
            LogoutReason::NotAuthorizedDevice.talk_error().code,
            ErrorCode::NOT_AUTHORIZED_DEVICE
        );
        for reason in &LogoutReason::ALL[1..] {
            let err = reason.talk_error();
            assert_eq!(err.code, ErrorCode::AUTHENTICATION_FAILED);
            assert_eq!(err.reason, reason.as_str());
        }
        assert_eq!(
            Fault::rate_limit(RateLimit::TooManyRequests),
            Fault::Status(429)
        );
    }
}
