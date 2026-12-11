//! The QR "ForSecure" + PIN login of `LineClient` against `mocked-server` (issue #35): the full
//! flow with the keychain hand-over, certificate reuse and its PIN fallback, must-upgrade, a
//! refused login, the long-poll budget, a failing `getProfile`, a withheld keychain and a key
//! that does not match the published one.

mod common;

use common::{World, world};
use line_api::{
    ApiError, AuthApi, KeyHandOverFailure, LoginCredentials, LoginProgress, LogoutReason,
    QrLoginSession, RateLimit, TalkApi,
};
use line_core::{Profile, Redacted};
use line_protocol::endpoint::Endpoint;
use line_protocol::idl::SecondaryQrCodeErrorCode;
use mocked_server::{DeviceLogin, Fault, FaultRule, TokenState, fixtures};

type Step = Result<LoginProgress<QrLoginSession>, ApiError>;

fn qr(step: Step) -> (String, QrLoginSession) {
    match step {
        Ok(LoginProgress::ShowQr { url, session }) => (url.into_inner(), session),
        other => panic!("expected ShowQr, got {other:?}"),
    }
}

fn waiting(step: Step) -> QrLoginSession {
    match step {
        Ok(LoginProgress::Waiting { session }) => session,
        other => panic!("expected Waiting, got {other:?}"),
    }
}

fn pin(step: Step) -> (String, QrLoginSession) {
    match step {
        Ok(LoginProgress::ShowPin { pin, session }) => (pin.into_inner(), session),
        other => panic!("expected ShowPin, got {other:?}"),
    }
}

fn persist(step: Step) -> (LoginCredentials, QrLoginSession) {
    match step {
        Ok(LoginProgress::Persist {
            credentials,
            session,
        }) => (*credentials, session),
        other => panic!("expected Persist, got {other:?}"),
    }
}

fn done(step: Step) -> Profile {
    match step {
        Ok(LoginProgress::Done { profile }) => profile,
        other => panic!("expected Done, got {other:?}"),
    }
}

/// QR, scan, PIN, entry: up to `Persist`.
async fn to_persist(w: &World, certificate: Option<&str>) -> (LoginCredentials, QrLoginSession) {
    let certificate = certificate.map(|c| Redacted::new(c.to_owned()));
    let (url, session) = qr(w.client.begin_login(certificate).await);
    assert!(w.phone.scan(&url));
    let (code, session) = pin(w.client.continue_login(session).await);
    assert!(w.phone.enter_pin(&code));
    persist(w.client.continue_login(session).await)
}

#[tokio::test]
async fn qr_and_pin_login_hands_the_keychain_over() {
    let w = world().await;
    let (url, session) = qr(w.client.begin_login(None).await);
    assert!(url.contains("?secret="), "{url}");
    assert!(url.ends_with("&e2eeVersion=1"), "{url}");
    let session = waiting(w.client.continue_login(session).await);

    assert!(w.phone.scan(&url));
    let (code, session) = pin(w.client.continue_login(session).await);
    assert_eq!(code, fixtures::pin_code(1));
    assert!(w.phone.enter_pin(&code));
    let (credentials, session) = persist(w.client.continue_login(session).await);

    assert_eq!(credentials.mid.as_str(), w.account.mid());
    assert!(
        w.phone
            .issued_certificates()
            .contains(credentials.certificate.expose())
    );
    assert_eq!(
        w.server
            .tokens()
            .state(credentials.tokens.access_token.expose()),
        Some(TokenState::Valid)
    );
    assert!(credentials.tokens.refresh_token.is_some());
    assert!(credentials.tokens.refresh_at.is_some());
    assert!(credentials.tokens.retry_policy.is_some());
    let chain = credentials
        .key_chain
        .as_ref()
        .expect("keychain handed over");
    assert_eq!(chain.current_key_id, fixtures::key_id(2));
    let got: Vec<_> = chain
        .keys
        .iter()
        .map(|k| (k.key_id, k.public, *k.private.expose()))
        .collect();
    let expected: Vec<_> = w
        .account
        .identity_keys()
        .into_iter()
        .map(|k| (k.key_id, k.public, k.private))
        .collect();
    assert_eq!(got, expected);
    // Nothing reached /S4 before the engine could store the credentials.
    assert!(w.requests(Endpoint::Talk).is_empty());

    let profile = done(w.client.continue_login(session).await);
    assert_eq!(profile.mid.as_str(), w.account.mid());
    assert_eq!(
        w.methods(Endpoint::Talk),
        ["getProfile", "getE2EEPublicKeys"]
    );

    let polls = w.requests(Endpoint::SecondaryQrLoginPermitNotice);
    assert_eq!(polls.len(), 3);
    for poll in polls {
        let header = |name: &str| poll.headers.get(name).and_then(|v| v.to_str().ok());
        assert_eq!(
            header("x-line-access"),
            Some(fixtures::auth_session_id(1).as_str())
        );
        assert_eq!(header("x-lst"), Some("1000"));
    }
    assert_eq!(
        w.phone.logins(),
        [DeviceLogin {
            system_name: "synthetic-host".to_owned(),
            model_name: "PC".to_owned(),
        }]
    );
}

#[tokio::test]
async fn a_saved_certificate_skips_the_pin() {
    let w = world().await;
    let (first, session) = to_persist(&w, None).await;
    done(w.client.continue_login(session).await);

    let (url, session) = qr(w.client.begin_login(Some(first.certificate.clone())).await);
    assert!(w.phone.scan(&url));
    let (second, session) = persist(w.client.continue_login(session).await);
    assert_ne!(second.certificate, first.certificate);
    done(w.client.continue_login(session).await);
    let methods = w.methods(Endpoint::SecondaryQrLogin);
    assert_eq!(
        methods.iter().filter(|m| *m == "createPinCode").count(),
        1,
        "{methods:?}"
    );
    // Asked by both logins: the first one has no certificate and falls back to the PIN.
    assert_eq!(
        methods.iter().filter(|m| *m == "verifyCertificate").count(),
        2
    );
}

#[tokio::test]
async fn an_unknown_certificate_falls_back_to_a_pin() {
    let w = world().await;
    let unknown = Redacted::new(fixtures::certificate(99));
    let (url, session) = qr(w.client.begin_login(Some(unknown)).await);
    assert!(w.phone.scan(&url));
    let (code, _) = pin(w.client.continue_login(session).await);
    assert_eq!(code, fixtures::pin_code(1));
}

#[tokio::test]
async fn a_required_upgrade_ends_the_attempt() {
    let w = world().await;
    w.phone.require_upgrade();
    assert!(matches!(
        w.client.begin_login(None).await,
        Err(ApiError::MustUpgrade)
    ));
}

#[tokio::test]
async fn a_login_refused_on_the_phone_is_rejected() {
    let w = world().await;
    w.phone.disallow_login();
    let (url, session) = qr(w.client.begin_login(None).await);
    assert!(w.phone.scan(&url));
    assert!(matches!(
        w.client.continue_login(session).await,
        Err(ApiError::LoginRejected {
            code: Some(SecondaryQrCodeErrorCode::NOT_ALLOWED_QR_CODE_LOGIN)
        })
    ));
}

#[tokio::test]
async fn an_unentered_pin_expires_with_the_poll_budget() {
    let w = world().await;
    w.phone.set_long_polling(2, 1);
    let (url, session) = qr(w.client.begin_login(None).await);
    assert!(w.phone.scan(&url));
    let (_, session) = pin(w.client.continue_login(session).await);
    let session = waiting(w.client.continue_login(session).await);
    assert!(matches!(
        w.client.continue_login(session).await,
        Err(ApiError::LoginExpired)
    ));
    let methods = w.methods(Endpoint::SecondaryQrLoginPermitNotice);
    assert_eq!(
        methods
            .iter()
            .filter(|m| *m == "checkPinCodeVerified")
            .count(),
        2
    );
}

#[tokio::test]
async fn a_failed_profile_keeps_the_persisted_session() {
    let w = world().await;
    let (_, session) = to_persist(&w, None).await;
    assert!(w.requests(Endpoint::Talk).is_empty());
    w.server.faults().push(
        FaultRule::new(Fault::Status(500))
            .path("/S4")
            .method("getProfile"),
    );
    assert!(matches!(
        w.client.continue_login(session).await,
        Err(ApiError::RateLimited(RateLimit::Http { status: 500 }))
    ));
    let profile = w.client.get_profile().await.expect("the session stays");
    assert_eq!(profile.mid.as_str(), w.account.mid());
}

#[tokio::test]
async fn without_a_keychain_the_session_runs_without_e2ee() {
    let w = world().await;
    w.phone.withhold_keychain();
    let (credentials, session) = to_persist(&w, None).await;
    assert!(credentials.key_chain.is_none());
    done(w.client.continue_login(session).await);
    assert_eq!(w.methods(Endpoint::Talk), ["getProfile"]);
}

#[tokio::test]
async fn a_published_key_that_differs_ends_the_session() {
    let w = world().await;
    w.account.publish_foreign_key();
    let (_, session) = to_persist(&w, None).await;
    assert!(matches!(
        w.client.continue_login(session).await,
        Err(ApiError::KeyHandOver(KeyHandOverFailure::Mismatch))
    ));
    let methods = w.methods(Endpoint::Talk);
    assert!(!methods.iter().any(|m| m == "registerE2EEPublicKey"));
    assert!(matches!(
        w.client.get_profile().await,
        Err(ApiError::LoggedOut {
            reason: LogoutReason::NoSession
        })
    ));
}
