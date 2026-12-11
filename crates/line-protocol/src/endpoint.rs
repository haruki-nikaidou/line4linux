//! MVP LEGY endpoints: path and Thrift protocol
//! (docs/src/prepare/line-protocol.md §0.1, docs/src/prepare/line-api.md §2.2).

use crate::thrift::Proto;

/// Default LEGY host (docs/src/prepare/line-api.md §2.1).
pub const LEGY_HOST: &str = "legy.line-apps.com";
/// Failover LEGY host (docs/src/prepare/line-api.md §2.1).
pub const LEGY_BACKUP_HOST: &str = "legy-backup.line-apps.com";

/// A Thrift endpoint the MVP calls. Every one is a `POST https://<legy-host><path>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Endpoint {
    /// TalkService: `/S4`.
    Talk,
    /// SyncService `sync` long-poll: `/SYNC4`.
    Sync,
    /// SecondaryQrCodeLoginService: `/acct/lgn/sq/v1`.
    SecondaryQrLogin,
    /// SecondaryQrCodeLoginPermitNoticeService (long-poll): `/acct/lp/lgn/sq/v1`.
    SecondaryQrLoginPermitNotice,
    /// AccessTokenRefreshService: `/EXT/auth/tokenrefresh/v1`.
    TokenRefresh,
    /// AuthService (`logoutV2`, …): `/AS4`.
    Auth,
    /// AuthService `logoutZ`: `/RS4`.
    AuthRs,
    /// ShopService (owned sticker and emoji products): `/TSHOP4`.
    Shop,
}

impl Endpoint {
    /// Every MVP endpoint.
    pub const ALL: [Endpoint; 8] = [
        Endpoint::Talk,
        Endpoint::Sync,
        Endpoint::SecondaryQrLogin,
        Endpoint::SecondaryQrLoginPermitNotice,
        Endpoint::TokenRefresh,
        Endpoint::Auth,
        Endpoint::AuthRs,
        Endpoint::Shop,
    ];

    /// Request path on the LEGY host.
    pub const fn path(self) -> &'static str {
        match self {
            Endpoint::Talk => "/S4",
            Endpoint::Sync => "/SYNC4",
            Endpoint::SecondaryQrLogin => "/acct/lgn/sq/v1",
            Endpoint::SecondaryQrLoginPermitNotice => "/acct/lp/lgn/sq/v1",
            Endpoint::TokenRefresh => "/EXT/auth/tokenrefresh/v1",
            Endpoint::Auth => "/AS4",
            Endpoint::AuthRs => "/RS4",
            Endpoint::Shop => "/TSHOP4",
        }
    }

    /// Protocol of the request and response bodies. Every MVP endpoint is compact.
    pub const fn proto(self) -> Proto {
        Proto::Compact
    }

    /// The exception struct declared in result field 1 of every method on this endpoint
    /// (docs/src/prepare/line-api.md §2.2: `EXCEPTION_TYPES` maps `/S4` and `/SYNC4` to
    /// `TalkException`; the QR login services throw `SecondaryQrCodeException`;
    /// AccessTokenRefreshService throws `AccessTokenRefreshException`, §3.6; `logoutV2` and
    /// `logoutZ` declare `TalkException`, §3.7; ShopService throws `ShopException`, §4.11).
    pub const fn exception(self) -> DeclaredException {
        match self {
            Endpoint::Talk | Endpoint::Sync | Endpoint::Auth | Endpoint::AuthRs => {
                DeclaredException::TalkException
            }
            Endpoint::SecondaryQrLogin | Endpoint::SecondaryQrLoginPermitNotice => {
                DeclaredException::SecondaryQrCodeException
            }
            Endpoint::TokenRefresh => DeclaredException::AccessTokenRefreshException,
            Endpoint::Shop => DeclaredException::ShopException,
        }
    }

    /// The endpoint serving `path`, if it is an MVP endpoint.
    pub fn from_path(path: &str) -> Option<Endpoint> {
        Endpoint::ALL.into_iter().find(|e| e.path() == path)
    }
}

/// A declared service exception struct (result field 1), named as in the IDL. The typed structs
/// are `line_protocol::idl::{TalkException, SecondaryQrCodeException,
/// AccessTokenRefreshException, ShopException}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DeclaredException {
    /// `TalkException {1: ErrorCode code, 2: string reason, 3: map<string,string> parameterMap}`.
    TalkException,
    /// `SecondaryQrCodeException {1: SecondaryQrCodeErrorCode code, 2: string alertMessage}`.
    SecondaryQrCodeException,
    /// `AccessTokenRefreshException {1: AccessTokenRefreshErrorCode errorCode, 2: i64 reasonCode}`.
    AccessTokenRefreshException,
    /// `ShopException {1: ShopErrorCode code, 2: string reason, 3: map<string,string> parameterMap}`.
    ShopException,
}

impl DeclaredException {
    /// The IDL name of the exception struct.
    pub const fn name(self) -> &'static str {
        match self {
            DeclaredException::TalkException => "TalkException",
            DeclaredException::SecondaryQrCodeException => "SecondaryQrCodeException",
            DeclaredException::AccessTokenRefreshException => "AccessTokenRefreshException",
            DeclaredException::ShopException => "ShopException",
        }
    }
}
