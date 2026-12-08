//! Client identity and request header rendering
//! (docs/src/prepare/line-api.md §1, docs/src/prepare/line-protocol.md §3.1, §7.1;
//! contract: docs/src/architecture/transport.md).
//!
//! The default copies the official LINE for Windows client (owner decision 2026-12-03,
//! line-api.md §1.1.1 profile C). The profile is a config value; [`IdentityProfile::desktop_win`]
//! is the pinned default, which a maintainer script bumps from LINE's `update_info.json`.
//! `systemName` and the `user-agent` shape follow from the device type, so a profile cannot
//! mix the values of two clients.

use std::fmt;
use std::time::Duration;

use line_core::{DeviceKind, Redacted};
use serde::{Deserialize, Serialize};

use crate::transport::{THRIFT_CONTENT_TYPE, header};

/// `DESKTOPWIN` app version: newest LINE for Windows on 2026-12-03
/// (line-api.md §1.1 "Official versions", §1.1.1 profile C).
pub const DESKTOPWIN_APP_VERSION: &str = "26.6.0.4004";
/// `DESKTOPWIN` `systemVersion` recorded from LINE for Windows; the meaning of `-11NT` is
/// **[UNVERIFIED]**, so the recorded value is copied (line-api.md §1.1.1).
pub const DESKTOPWIN_SYSTEM_VERSION: &str = "10.0.26100-11NT";
/// `IOSIPAD` app version: LINE for iOS on 2026-12-03 (line-api.md §1.1 "Official versions").
/// **[UNVERIFIED]** that the iPad app sends this exact value; linejs sends `26.7.2`.
pub const IOSIPAD_APP_VERSION: &str = "26.19.0";
/// `IOSIPAD` `systemVersion`: the linejs default (line-api.md §1.1). **[UNVERIFIED]** against
/// an official iPad client.
pub const IOSIPAD_SYSTEM_VERSION: &str = "18.0";
/// `ANDROIDSECONDARY` app version: the linejs default (line-api.md §1.1); the research has no
/// observed official Android version. **[UNVERIFIED]**.
pub const ANDROIDSECONDARY_APP_VERSION: &str = "26.6.2";
/// `ANDROIDSECONDARY` `systemVersion`: the linejs default (line-api.md §1.1).
/// **[UNVERIFIED]** against an official Android client.
pub const ANDROIDSECONDARY_SYSTEM_VERSION: &str = "16";
/// Locale sent as `x-lal` (line-api.md §1.3: use `ja_JP`).
pub const LOCALE: &str = "ja_JP";
/// `x-lpv` value; it enables `x-lc` status wrapping (line-protocol.md §3.3).
pub const PROTOCOL_VERSION: &str = "1";
/// Device and model name when the machine has no usable hostname or DMI model.
/// **[INFERENCE]**: line-api.md §3.2 only says "a generic PC name"; this value is ours.
pub const GENERIC_DEVICE_NAME: &str = "PC";

/// Device type claimed in `x-line-application` (line-api.md §1.1): `DESKTOPWIN` by default,
/// `IOSIPAD` and `ANDROIDSECONDARY` as the owner-approved alternatives.
///
/// The primary types `ANDROID` and `IOS` cannot be represented, so a config naming them
/// fails to deserialize (owner decision 2026-12-03).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum DeviceType {
    /// LINE for Windows. The default; shares the PC login slot.
    #[default]
    #[serde(rename = "DESKTOPWIN")]
    DesktopWin,
    /// LINE for iPad; tablet slot, v1 tokens by default in linejs.
    #[serde(rename = "IOSIPAD")]
    IosIpad,
    /// Android secondary device; its own slot.
    #[serde(rename = "ANDROIDSECONDARY")]
    AndroidSecondary,
}

impl DeviceType {
    /// Wire name, e.g. `DESKTOPWIN`.
    pub const fn as_str(self) -> &'static str {
        match self {
            DeviceType::DesktopWin => "DESKTOPWIN",
            DeviceType::IosIpad => "IOSIPAD",
            DeviceType::AndroidSecondary => "ANDROIDSECONDARY",
        }
    }

    /// `systemName` field of `x-line-application`: `WINDOWS` as recorded from LINE for
    /// Windows (line-api.md §1.1.1); `iOS` and `Android OS` are the linejs values
    /// (line-api.md §1.1), **[UNVERIFIED]** against official clients.
    pub const fn system_name(self) -> &'static str {
        match self {
            DeviceType::DesktopWin => "WINDOWS",
            DeviceType::IosIpad => "iOS",
            DeviceType::AndroidSecondary => "Android OS",
        }
    }

    /// Whether logging in signs out an official LINE for Windows/Mac session of the same
    /// account, which the UI must say before login (line-api.md §1.1, §3.9).
    pub const fn shares_pc_login_slot(self) -> bool {
        matches!(self, DeviceType::DesktopWin)
    }
}

impl fmt::Display for DeviceType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl From<DeviceKind> for DeviceType {
    fn from(kind: DeviceKind) -> Self {
        match kind {
            DeviceKind::DesktopWin => DeviceType::DesktopWin,
            DeviceKind::IosIpad => DeviceType::IosIpad,
            DeviceKind::AndroidSecondary => DeviceType::AndroidSecondary,
        }
    }
}

/// Everything the client claims to be. Stored with the credentials and reused for every
/// login: tokens are probably bound to the device type (line-api.md §1.1.1, **[INFERENCE]**).
///
/// Only the values an official client update changes are fields; `systemName` and the
/// `user-agent` shape come from [`DeviceType`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IdentityProfile {
    /// Device type in `x-line-application`.
    pub device_type: DeviceType,
    /// App version in `x-line-application` and `user-agent`.
    pub app_version: String,
    /// `systemVersion` field of `x-line-application` (and of `user-agent` on Windows).
    pub system_version: String,
    /// Login `systemName` shown on the phone: the machine's hostname (line-api.md §3.2).
    pub hostname: String,
    /// Login `modelName` shown on the phone: the DMI product name (line-api.md §3.2).
    pub model: String,
}

impl IdentityProfile {
    /// The pinned default: LINE for Windows, profile C of line-api.md §1.1.1.
    pub fn desktop_win(names: DeviceNames) -> Self {
        IdentityProfile::for_device(DeviceType::DesktopWin, names)
    }

    /// `IOSIPAD` with the research values; see [`IOSIPAD_APP_VERSION`] for what is
    /// unverified. The login names an official iPad sends are not researched: the machine's
    /// names are sent **[UNVERIFIED]**.
    pub fn ios_ipad(names: DeviceNames) -> Self {
        IdentityProfile::for_device(DeviceType::IosIpad, names)
    }

    /// `ANDROIDSECONDARY` with the linejs values; see [`ANDROIDSECONDARY_APP_VERSION`]. The
    /// login names an official Android sub device sends are not researched: the machine's
    /// names are sent **[UNVERIFIED]**.
    pub fn android_secondary(names: DeviceNames) -> Self {
        IdentityProfile::for_device(DeviceType::AndroidSecondary, names)
    }

    /// The pinned profile of `device_type`.
    pub fn for_device(device_type: DeviceType, names: DeviceNames) -> Self {
        let (app_version, system_version) = match device_type {
            DeviceType::DesktopWin => (DESKTOPWIN_APP_VERSION, DESKTOPWIN_SYSTEM_VERSION),
            DeviceType::IosIpad => (IOSIPAD_APP_VERSION, IOSIPAD_SYSTEM_VERSION),
            DeviceType::AndroidSecondary => (
                ANDROIDSECONDARY_APP_VERSION,
                ANDROIDSECONDARY_SYSTEM_VERSION,
            ),
        };
        IdentityProfile {
            device_type,
            app_version: app_version.to_owned(),
            system_version: system_version.to_owned(),
            hostname: names.hostname,
            model: names.model,
        }
    }

    /// `x-line-application`: `<DEVICE>\t<appVersion>\t<systemName>\t<systemVersion>`,
    /// TAB-separated (line-api.md §1.2).
    pub fn x_line_application(&self) -> String {
        format!(
            "{}\t{}\t{}\t{}",
            self.device_type,
            self.app_version,
            self.device_type.system_name(),
            self.system_version
        )
    }

    /// `user-agent` (line-api.md §1.2): `DESKTOP:WINDOWS:<systemVersion>(<appVersion>)` as
    /// recorded from LINE for Windows; `Line/<appVersion>` for the other types, the linejs
    /// and CHRLINE shape, **[UNVERIFIED]** against official clients.
    pub fn user_agent(&self) -> String {
        match self.device_type {
            DeviceType::DesktopWin => format!(
                "DESKTOP:{}:{}({})",
                self.device_type.system_name(),
                self.system_version,
                self.app_version
            ),
            DeviceType::IosIpad | DeviceType::AndroidSecondary => {
                format!("Line/{}", self.app_version)
            }
        }
    }

    /// Checks a profile before it is used, so it never claims a combination no official
    /// client sends:
    /// - `app_version` has the device type's shape: four dot-separated numbers for
    ///   `DESKTOPWIN` (`26.6.0.4004`), three for `IOSIPAD` and `ANDROIDSECONDARY`;
    /// - `system_version` has its shape: `10.0.<build>-<n>NT` for `DESKTOPWIN`, one to three
    ///   dot-separated numbers otherwise;
    /// - `hostname` and `model` are non-empty and free of control characters.
    pub fn validate(&self) -> Result<(), IdentityError> {
        let device_type = self.device_type;
        let app_parts = match device_type {
            DeviceType::DesktopWin => 4..=4,
            DeviceType::IosIpad | DeviceType::AndroidSecondary => 3..=3,
        };
        if !is_dotted_numeric(&self.app_version, app_parts) {
            return Err(IdentityError::AppVersion {
                device_type,
                value: self.app_version.clone(),
            });
        }
        let system_ok = match device_type {
            DeviceType::DesktopWin => is_windows_system_version(&self.system_version),
            DeviceType::IosIpad | DeviceType::AndroidSecondary => {
                is_dotted_numeric(&self.system_version, 1..=3)
            }
        };
        if !system_ok {
            return Err(IdentityError::SystemVersion {
                device_type,
                value: self.system_version.clone(),
            });
        }
        for (field, value) in [("hostname", &self.hostname), ("model", &self.model)] {
            if value.trim().is_empty() || value.chars().any(char::is_control) {
                return Err(IdentityError::InvalidField(field));
            }
        }
        Ok(())
    }
}

fn is_dotted_numeric(value: &str, parts: std::ops::RangeInclusive<usize>) -> bool {
    let mut count = 0;
    for part in value.split('.') {
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
        count += 1;
    }
    parts.contains(&count)
}

/// `10.0.<build>-<n>NT`, the shape recorded from LINE for Windows (line-api.md §1.1.1).
fn is_windows_system_version(value: &str) -> bool {
    let Some((version, suffix)) = value.split_once('-') else {
        return false;
    };
    let Some(n) = suffix.strip_suffix("NT") else {
        return false;
    };
    version.starts_with("10.0.")
        && is_dotted_numeric(version, 3..=3)
        && !n.is_empty()
        && n.bytes().all(|b| b.is_ascii_digit())
}

/// An [`IdentityProfile`] that must not be sent.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum IdentityError {
    /// The app version does not have the device type's shape.
    #[error("app version `{value}` is not a {device_type} app version")]
    AppVersion {
        /// The profile's device type.
        device_type: DeviceType,
        /// The rejected value.
        value: String,
    },
    /// The system version does not have the device type's shape.
    #[error("system version `{value}` is not a {device_type} system version")]
    SystemVersion {
        /// The profile's device type.
        device_type: DeviceType,
        /// The rejected value.
        value: String,
    },
    /// The named field is empty or contains a control character.
    #[error("identity field `{0}` is empty or contains a control character")]
    InvalidField(&'static str),
}

/// Names of this machine as the official client reports them at login (line-api.md §3.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceNames {
    /// Hostname, sent as the login `systemName`.
    pub hostname: String,
    /// DMI product name, sent as the login `modelName`.
    pub model: String,
}

impl DeviceNames {
    /// Reads `/proc/sys/kernel/hostname` and `/sys/class/dmi/id/product_name`. Missing
    /// values and firmware placeholders become [`GENERIC_DEVICE_NAME`].
    pub fn detect() -> Self {
        let read = |path| std::fs::read_to_string(path).ok();
        DeviceNames::from_raw(
            read("/proc/sys/kernel/hostname").as_deref(),
            read("/sys/class/dmi/id/product_name").as_deref(),
        )
    }

    /// [`Self::detect`] on already read values.
    pub fn from_raw(hostname: Option<&str>, dmi_product_name: Option<&str>) -> Self {
        let hostname = hostname
            .map(str::trim)
            .filter(|h| !h.is_empty() && !h.chars().any(char::is_control))
            .unwrap_or(GENERIC_DEVICE_NAME);
        let model = dmi_product_name
            .map(str::trim)
            .filter(|m| is_real_model(m))
            .unwrap_or(GENERIC_DEVICE_NAME);
        DeviceNames {
            hostname: hostname.to_owned(),
            model: model.to_owned(),
        }
    }
}

// The placeholder list and the 64-byte cap follow line-rs `is_real_model`:
// https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/src/device.rs#L97-L112
// Copyright (c) 2024-2026 Evex Developers, Copyright (c) 2026 Softnetics Company Limited.
// MIT License.
fn is_real_model(model: &str) -> bool {
    const PLACEHOLDERS: [&str; 8] = [
        "system product name",
        "to be filled by o.e.m.",
        "default string",
        "not applicable",
        "not specified",
        "none",
        "unknown",
        "o.e.m.",
    ];
    !model.is_empty()
        && model.len() <= 64
        && !model.chars().any(char::is_control)
        && !PLACEHOLDERS.contains(&model.to_ascii_lowercase().as_str())
}

/// Logical HTTP method sent as `x-lhm` (line-api.md §1.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LogicalMethod {
    /// `POST`.
    Post,
    /// `GET`.
    Get,
}

impl LogicalMethod {
    /// Wire value.
    pub const fn as_str(self) -> &'static str {
        match self {
            LogicalMethod::Post => "POST",
            LogicalMethod::Get => "GET",
        }
    }
}

/// What a request is, as far as its headers are concerned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestKind {
    /// Thrift RPC on the LEGY host, optionally with an `x-lst` server hold.
    Thrift {
        /// Server hold time for long-polls, sent as `x-lst` in milliseconds.
        long_poll: Option<Duration>,
    },
    /// OBS media request. The OBS client adds its own `content-type`, `x-obs-params` and
    /// `x-talk-meta` (line-protocol.md §7.1, §7.3).
    Obs {
        /// Logical method: `GET` for downloads and `object_info.obs`, `POST` for uploads.
        method: LogicalMethod,
    },
}

/// A header value; secrets stay [`Redacted`] until the HTTP client takes them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeaderValue {
    /// A value that may be logged.
    Public(String),
    /// A token: `Debug` prints `<redacted>`.
    Secret(Redacted<String>),
}

impl HeaderValue {
    /// The wire value. Call sites hand it to the HTTP client and nowhere else.
    pub fn expose(&self) -> &str {
        match self {
            HeaderValue::Public(value) => value,
            HeaderValue::Secret(value) => value.expose(),
        }
    }
}

/// One request header; names are lowercase.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
    /// Lowercase header name, one of [`crate::transport::header`].
    pub name: &'static str,
    /// Its value.
    pub value: HeaderValue,
}

/// Renders the identity and protocol headers of one request.
///
/// Pure: the same inputs give the same list. `access` is the token, or the QR session id
/// during login, and is omitted when `None`. `Host` and `accept-encoding` are left to the
/// HTTP client (line-protocol.md §3.7), and so is `content-type` of OBS requests.
///
/// Every kind gets `user-agent`, `x-line-application`, `x-lal`, `x-lpv`, `x-lhm` and
/// `x-line-access` (line-api.md §1.3, line-protocol.md §7.1); Thrift adds `content-type`,
/// `accept` and, for long-polls, `x-lst` (line-protocol.md §3.1).
pub fn render_headers(
    profile: &IdentityProfile,
    access: Option<&Redacted<String>>,
    kind: RequestKind,
) -> Vec<Header> {
    let public = |name, value: String| Header {
        name,
        value: HeaderValue::Public(value),
    };
    let method = match kind {
        RequestKind::Thrift { .. } => LogicalMethod::Post,
        RequestKind::Obs { method } => method,
    };
    let mut headers = Vec::with_capacity(9);
    headers.push(public(header::USER_AGENT, profile.user_agent()));
    headers.push(public(
        header::X_LINE_APPLICATION,
        profile.x_line_application(),
    ));
    headers.push(public(header::X_LAL, LOCALE.to_owned()));
    headers.push(public(header::X_LPV, PROTOCOL_VERSION.to_owned()));
    headers.push(public(header::X_LHM, method.as_str().to_owned()));
    if let RequestKind::Thrift { long_poll } = kind {
        headers.push(public(header::CONTENT_TYPE, THRIFT_CONTENT_TYPE.to_owned()));
        headers.push(public(header::ACCEPT, THRIFT_CONTENT_TYPE.to_owned()));
        if let Some(hold) = long_poll {
            headers.push(public(header::X_LST, hold.as_millis().to_string()));
        }
    }
    if let Some(access) = access {
        headers.push(Header {
            name: header::X_LINE_ACCESS,
            value: HeaderValue::Secret(access.clone()),
        });
    }
    headers
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names() -> DeviceNames {
        DeviceNames {
            hostname: "synthetic-host".to_owned(),
            model: "Synthetic Model 1".to_owned(),
        }
    }

    fn profile() -> IdentityProfile {
        IdentityProfile::desktop_win(names())
    }

    fn rendered(headers: &[Header]) -> Vec<(&'static str, &str)> {
        headers.iter().map(|h| (h.name, h.value.expose())).collect()
    }

    #[test]
    fn default_profile_copies_the_official_windows_client() {
        let profile = profile();
        assert_eq!(
            profile.x_line_application(),
            "DESKTOPWIN\t26.6.0.4004\tWINDOWS\t10.0.26100-11NT"
        );
        assert_eq!(
            profile.user_agent(),
            "DESKTOP:WINDOWS:10.0.26100-11NT(26.6.0.4004)"
        );
        assert!(profile.device_type.shares_pc_login_slot());
        assert_eq!(profile.validate(), Ok(()));
        assert_eq!(
            profile,
            IdentityProfile::for_device(DeviceType::default(), names())
        );
    }

    #[test]
    fn alternative_device_types_use_their_own_values() {
        let ipad = IdentityProfile::ios_ipad(names());
        assert_eq!(ipad.x_line_application(), "IOSIPAD\t26.19.0\tiOS\t18.0");
        assert_eq!(ipad.user_agent(), "Line/26.19.0");
        assert_eq!(ipad.validate(), Ok(()));
        assert!(!ipad.device_type.shares_pc_login_slot());

        let android = IdentityProfile::android_secondary(names());
        assert_eq!(
            android.x_line_application(),
            "ANDROIDSECONDARY\t26.6.2\tAndroid OS\t16"
        );
        assert_eq!(android.user_agent(), "Line/26.6.2");
        assert_eq!(android.validate(), Ok(()));

        for kind in [
            DeviceKind::DesktopWin,
            DeviceKind::IosIpad,
            DeviceKind::AndroidSecondary,
        ] {
            let profile = IdentityProfile::for_device(kind.into(), names());
            assert_eq!(profile.validate(), Ok(()), "{kind:?}");
        }
    }

    #[test]
    fn validate_rejects_mixed_client_values() {
        let ipad_with_windows_version = IdentityProfile {
            app_version: DESKTOPWIN_APP_VERSION.to_owned(),
            ..IdentityProfile::ios_ipad(names())
        };
        assert_eq!(
            ipad_with_windows_version.validate(),
            Err(IdentityError::AppVersion {
                device_type: DeviceType::IosIpad,
                value: DESKTOPWIN_APP_VERSION.to_owned(),
            })
        );
        let windows_with_ios_system = IdentityProfile {
            system_version: IOSIPAD_SYSTEM_VERSION.to_owned(),
            ..profile()
        };
        assert_eq!(
            windows_with_ios_system.validate(),
            Err(IdentityError::SystemVersion {
                device_type: DeviceType::DesktopWin,
                value: IOSIPAD_SYSTEM_VERSION.to_owned(),
            })
        );
        let android_with_windows_system = IdentityProfile {
            system_version: DESKTOPWIN_SYSTEM_VERSION.to_owned(),
            ..IdentityProfile::android_secondary(names())
        };
        assert!(matches!(
            android_with_windows_system.validate(),
            Err(IdentityError::SystemVersion { .. })
        ));
    }

    #[test]
    fn thrift_long_poll_headers() {
        let access = Redacted::new("synthetic-session-id".to_owned());
        let headers = render_headers(
            &profile(),
            Some(&access),
            RequestKind::Thrift {
                long_poll: Some(Duration::from_secs(150)),
            },
        );
        assert_eq!(
            rendered(&headers),
            [
                ("user-agent", "DESKTOP:WINDOWS:10.0.26100-11NT(26.6.0.4004)"),
                (
                    "x-line-application",
                    "DESKTOPWIN\t26.6.0.4004\tWINDOWS\t10.0.26100-11NT"
                ),
                ("x-lal", "ja_JP"),
                ("x-lpv", "1"),
                ("x-lhm", "POST"),
                ("content-type", "application/x-thrift"),
                ("accept", "application/x-thrift"),
                ("x-lst", "150000"),
                ("x-line-access", "synthetic-session-id"),
            ]
        );
        assert!(!format!("{headers:?}").contains("synthetic-session-id"));
    }

    #[test]
    fn obs_download_before_login_has_no_thrift_or_access_headers() {
        let headers = render_headers(
            &profile(),
            None,
            RequestKind::Obs {
                method: LogicalMethod::Get,
            },
        );
        let names: Vec<_> = headers.iter().map(|h| h.name).collect();
        assert_eq!(
            names,
            [
                "user-agent",
                "x-line-application",
                "x-lal",
                "x-lpv",
                "x-lhm"
            ]
        );
        assert_eq!(headers[4].value.expose(), "GET");
    }

    #[test]
    fn primary_device_types_do_not_deserialize() {
        let ok: DeviceType = serde_json::from_str("\"IOSIPAD\"").unwrap();
        assert_eq!(ok, DeviceType::IosIpad);
        for rejected in ["\"ANDROID\"", "\"IOS\"", "\"DESKTOPMAC\""] {
            assert!(
                serde_json::from_str::<DeviceType>(rejected).is_err(),
                "{rejected}"
            );
        }
    }

    #[test]
    fn validate_rejects_tabs_and_empty_fields() {
        let tab = IdentityProfile {
            app_version: "26.6.0\t1".to_owned(),
            ..profile()
        };
        assert!(matches!(
            tab.validate(),
            Err(IdentityError::AppVersion { .. })
        ));
        let newline = IdentityProfile {
            model: "Synthetic\nModel".to_owned(),
            ..profile()
        };
        assert_eq!(
            newline.validate(),
            Err(IdentityError::InvalidField("model"))
        );
        let empty = IdentityProfile {
            hostname: " ".to_owned(),
            ..profile()
        };
        assert_eq!(
            empty.validate(),
            Err(IdentityError::InvalidField("hostname"))
        );
    }

    #[test]
    fn device_names_fall_back_on_placeholders() {
        let names = DeviceNames::from_raw(Some("synthetic-host\n"), Some("Synthetic Model 1\n"));
        assert_eq!(names.hostname, "synthetic-host");
        assert_eq!(names.model, "Synthetic Model 1");

        let placeholder = DeviceNames::from_raw(None, Some("To be filled by O.E.M.\n"));
        assert_eq!(placeholder.hostname, GENERIC_DEVICE_NAME);
        assert_eq!(placeholder.model, GENERIC_DEVICE_NAME);
    }
}
