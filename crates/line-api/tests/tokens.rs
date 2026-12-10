//! Refresh, report and logout of `LineClient` against `mocked-server` (issue #36): a rotated
//! refresh token is stored and used, a revoked one logs out, and logout falls back from
//! `logoutV2` to `logoutZ` only when it has to.

mod common;

use common::world;
use line_api::{ApiError, AuthApi, LogoutReason, TalkApi};
use line_protocol::endpoint::Endpoint;
use mocked_server::{Fault, FaultRule};

#[tokio::test]
async fn a_rotated_refresh_token_is_stored_and_used() {
    let w = world().await;
    let pair = w.resume();
    w.server.tokens().rotate_refresh_on_next_refresh();
    w.server.tokens().expire(&pair.access);
    w.client
        .get_profile()
        .await
        .expect("refreshed and replayed");

    let refreshed = w.sink.refreshed();
    assert_eq!(refreshed.len(), 1);
    let rotated = refreshed[0].refresh_token.clone().expect("rotated");
    assert_ne!(rotated.expose(), &pair.refresh);
    let access = w
        .sink
        .persisted()
        .last()
        .cloned()
        .expect("new token persisted");
    assert_eq!(refreshed[0].access_token.expose(), &access);
    assert_eq!(w.server.tokens().reported(), std::slice::from_ref(&access));
    assert_eq!(w.client.access_token().unwrap().expose(), &access);

    // The old refresh token is gone on the server: only the rotated one can refresh now.
    w.server.tokens().expire(&access);
    w.client
        .get_profile()
        .await
        .expect("refreshed with the rotated token");
    assert_eq!(w.sink.refreshed().len(), 2);
}

#[tokio::test]
async fn a_revoked_refresh_token_logs_out() {
    let w = world().await;
    let pair = w.resume();
    w.server.tokens().revoke_refresh(&pair.refresh);
    w.server.tokens().expire(&pair.access);
    assert_eq!(
        w.client.get_profile().await,
        Err(ApiError::LoggedOut {
            reason: LogoutReason::RefreshRejected
        })
    );
}

#[tokio::test]
async fn logout_ends_the_session_with_logout_v2() {
    let w = world().await;
    let pair = w.resume();
    w.client.logout().await.expect("logged out");
    assert_eq!(w.server.tokens().state(&pair.access), None);
    assert_eq!(w.paths(), ["/AS4"]);
    assert_eq!(
        w.client.get_profile().await,
        Err(ApiError::LoggedOut {
            reason: LogoutReason::NoSession
        })
    );
    // Without a session there is nothing to do.
    w.client.logout().await.expect("no session");
    assert_eq!(w.paths(), ["/AS4"]);
}

#[tokio::test]
async fn a_failing_logout_v2_falls_back_to_logout_z() {
    let w = world().await;
    let pair = w.resume();
    w.server
        .faults()
        .push(FaultRule::new(Fault::Status(500)).path("/AS4"));
    w.client.logout().await.expect("logged out through logoutZ");
    assert_eq!(w.paths(), ["/AS4", "/RS4"]);
    assert_eq!(w.methods(Endpoint::AuthRs), ["logoutZ"]);
    assert_eq!(w.server.tokens().state(&pair.access), None);
}

#[tokio::test]
async fn a_session_the_server_already_ended_counts_as_logged_out() {
    let w = world().await;
    let pair = w.resume();
    w.server.tokens().logout(&pair.access);
    w.client.logout().await.expect("already logged out");
    assert!(w.requests(Endpoint::AuthRs).is_empty());
}
