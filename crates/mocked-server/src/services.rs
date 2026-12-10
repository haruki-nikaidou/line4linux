//! Ready-made Thrift services of MVP endpoints, backed by the server's
//! [`TokenStore`](crate::TokenStore). Register them with
//! [`MockServerBuilder::endpoint`](crate::MockServerBuilder::endpoint).

use line_protocol::idl::access_token_refresh_service::RefreshArgs;
use line_protocol::idl::{
    AccessTokenRefreshErrorCode, AccessTokenRefreshException, RefreshAccessTokenResponse,
};
use line_protocol::thrift::Reply;

use crate::fixtures;
use crate::thrift::ThriftService;

/// `durationUntilRefreshInSec` of a refreshed token. Synthetic.
pub const REFRESH_DURATION_SECS: i64 = 24 * 60 * 60;

/// AccessTokenRefreshService for `Endpoint::TokenRefresh` (docs/src/prepare/line-api.md §3.6).
///
/// `refresh` exchanges a refresh token the server issued for a new access token
/// ([`TokenStore::refresh`](crate::TokenStore::refresh): the old access token is revoked, the
/// refresh token is not rotated). An unknown or revoked refresh token gets
/// `AccessTokenRefreshException` `INVALID_REQUEST` (1000). No access token is required.
pub fn token_refresh() -> ThriftService {
    ThriftService::new().method::<RefreshArgs, _, _>(|args, request| {
        let access = args
            .request
            .and_then(|request| request.refresh_token)
            .and_then(|refresh| request.tokens().refresh(&refresh));
        async move {
            match access {
                Some(access) => Reply::Success(RefreshAccessTokenResponse {
                    access_token: Some(access),
                    duration_until_refresh_in_sec: Some(REFRESH_DURATION_SECS),
                    token_issue_time_epoch_sec: Some(fixtures::BASE_TIME_MILLIS / 1000),
                    ..RefreshAccessTokenResponse::default()
                }),
                None => Reply::Exception(AccessTokenRefreshException {
                    error_code: Some(AccessTokenRefreshErrorCode::INVALID_REQUEST),
                    reason_code: None,
                }),
            }
        }
    })
}
