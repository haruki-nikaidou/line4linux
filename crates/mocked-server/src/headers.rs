//! LEGY request/response header names, per-route header requirements and `x-lpv` → `x-lc`
//! status wrapping (docs/src/prepare/line-protocol.md §3.1–§3.3, §10.3 "Headers").

use hyper::HeaderMap;

/// Client identity, `<DEVICE>\t<appVersion>\t<systemName>\t<systemVersion>`.
pub const X_LINE_APPLICATION: &str = "x-line-application";
/// Access token (or the QR session id during login).
pub const X_LINE_ACCESS: &str = "x-line-access";
/// Rotated access token in a response; the client replaces its stored token.
pub const X_LINE_NEXT_ACCESS: &str = "x-line-next-access";
/// `1` asks LEGY to answer `200` and carry the real status in [`X_LC`].
pub const X_LPV: &str = "x-lpv";
/// Real status code of a response wrapped because of [`X_LPV`].
pub const X_LC: &str = "x-lc";
/// Long-poll server timeout hint in milliseconds.
pub const X_LST: &str = "x-lst";

/// Which identity headers a route insists on. A request missing `x-line-application` gets
/// `400`; one without a known access token gets `403` (an unauthenticated `/S4` answers `403`,
/// docs/src/prepare/line-protocol.md §3.3). The `400` is our choice: what LEGY does without
/// `x-line-application` is not documented **[INFERENCE]**.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeaderRules {
    /// `x-line-application` must be present and non-empty.
    pub application: bool,
    /// `x-line-access` must carry a token the server's [`TokenStore`](crate::TokenStore)
    /// knows. An expired token gets `MUST_REFRESH_V3_TOKEN` (119) on Thrift routes and `401`
    /// elsewhere.
    pub access_token: bool,
}

impl HeaderRules {
    /// No requirement (static and OBS-like routes).
    pub const NONE: HeaderRules = HeaderRules {
        application: false,
        access_token: false,
    };
    /// `x-line-application` only (login endpoints). The default for Thrift routes.
    pub const APPLICATION: HeaderRules = HeaderRules {
        application: true,
        access_token: false,
    };
    /// `x-line-application` and a known `x-line-access` token.
    pub const AUTHENTICATED: HeaderRules = HeaderRules {
        application: true,
        access_token: true,
    };
}

/// Value of a header as text, if present and valid visible ASCII.
pub(crate) fn text<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|v| v.to_str().ok())
}

/// `true` when the request asked for status wrapping (`x-lpv: 1`).
pub(crate) fn wants_lc(headers: &HeaderMap) -> bool {
    text(headers, X_LPV).is_some_and(|v| v.trim() == "1")
}
