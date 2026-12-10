//! Engine-style use of `FakeLineApi`: a tiny engine drives a scripted QR + PIN login and a send
//! through the public line-api contract, the way `line-service` does. Synthetic data only.

use line_api::fake::{ApiCall, FakeLineApi, FakeLoginStep};
use line_api::{
    ApiError, CallContext, LineApi, LoginCredentials, LoginProgress, MemoryReqSeqSource, RateLimit,
    ReqSeq, Retry, Tokens, classify,
};
use line_core::{
    ChatId, KickReason, LoginFailure, LoginStep, Mid, Profile, Redacted, SessionState, Timestamp,
};
use line_protocol::e2ee::{KeyChain, KeyPair, Secret32};
use line_protocol::idl::{self, ErrorCode, ServiceException, TalkException};

const ME: &str = "u0123456789abcdef0123456789abcdef";
const PEER: &str = "uffeeddccbbaa99887766554433221100";
const REFRESH_TOKEN: &str = "synthetic-refresh-token";

/// What the engine keeps; the keyring is a field here.
struct MiniEngine<A> {
    api: A,
    req_seq: MemoryReqSeqSource,
    keyring: Option<LoginCredentials>,
    session: SessionState,
    shown: Vec<LoginStep>,
    /// Calls made after the credentials were persisted, to check persist-before-profile.
    calls_at_persist: Option<usize>,
}

impl<A: LineApi> MiniEngine<A> {
    fn new(api: A) -> Self {
        Self {
            api,
            req_seq: MemoryReqSeqSource::default(),
            keyring: None,
            session: SessionState::LoggedOut,
            shown: Vec::new(),
            calls_at_persist: None,
        }
    }

    /// Drives one login attempt to its end. An error ends it; nothing is retried.
    async fn login(&mut self, certificate: Option<Redacted<String>>, fake: &FakeLineApi) {
        self.session = SessionState::LoggingIn;
        let mut step = self.api.begin_login(certificate).await;
        loop {
            step = match step {
                Ok(LoginProgress::ShowQr { url, session }) => {
                    self.shown.push(LoginStep::Qr { url });
                    self.api.continue_login(session).await
                }
                Ok(LoginProgress::Waiting { session }) => self.api.continue_login(session).await,
                Ok(LoginProgress::ShowPin { pin, session }) => {
                    self.shown.push(LoginStep::Pin { pin });
                    self.api.continue_login(session).await
                }
                Ok(LoginProgress::Persist {
                    credentials,
                    session,
                }) => {
                    self.keyring = Some(*credentials);
                    self.calls_at_persist = Some(fake.calls().len());
                    self.api.continue_login(session).await
                }
                Ok(LoginProgress::Done { profile }) => {
                    self.shown.push(LoginStep::Done {
                        me: profile.clone(),
                    });
                    self.session = SessionState::LoggedIn { me: profile };
                    return;
                }
                Err(error) => {
                    let (failure, session) = match error {
                        ApiError::MustUpgrade => {
                            (LoginFailure::UpgradeRequired, SessionState::UpgradeRequired)
                        }
                        ApiError::LoginExpired => (LoginFailure::Timeout, SessionState::LoggedOut),
                        ApiError::LoginRejected { code: Some(code) } => (
                            LoginFailure::QrRejected { code: code.0 },
                            SessionState::LoggedOut,
                        ),
                        _ => (LoginFailure::Network, SessionState::LoggedOut),
                    };
                    self.shown.push(LoginStep::Error(failure));
                    self.session = session;
                    return;
                }
            };
        }
    }

    /// Sends a text with a fresh reqSeq. A 119 refreshes the token and replays once with the same
    /// reqSeq; every other error is returned as is (rate limits back off in the send queue).
    async fn send_text(&mut self, to: &ChatId, text: &str) -> Result<idl::Message, ApiError> {
        let seq = ReqSeq::next(&self.req_seq).await.expect("reqSeq");
        let message = idl::Message {
            to: Some(to.as_str().to_owned()),
            text: Some(text.to_owned()),
            content_type: Some(idl::ContentType(0)),
            ..idl::Message::default()
        };
        match self.api.send_message(seq, message.clone()).await {
            Err(ApiError::Retryable(Retry::RefreshToken)) => {
                let refresh_token = self
                    .keyring
                    .as_ref()
                    .and_then(|credentials| credentials.tokens.refresh_token.clone())
                    .expect("refresh token");
                match self.api.refresh(&refresh_token).await {
                    Ok(tokens) => {
                        if let Some(credentials) = &mut self.keyring {
                            credentials.tokens.access_token = tokens.access_token;
                        }
                    }
                    Err(error @ ApiError::LoggedOut { reason }) => {
                        self.session = SessionState::Kicked {
                            reason: reason.kick_reason(),
                        };
                        return Err(error);
                    }
                    Err(error) => return Err(error),
                }
                self.api.send_message(seq, message).await
            }
            other => other,
        }
    }
}

fn mid(value: &str) -> Mid {
    Mid::parse(value).unwrap()
}

fn profile() -> Profile {
    Profile {
        mid: mid(ME),
        display_name: "Synthetic User".into(),
        status_message: None,
        picture_path: None,
    }
}

fn tokens(access: &str, refresh: Option<&str>) -> Tokens {
    Tokens {
        access_token: Redacted::new(access.into()),
        refresh_token: refresh.map(|token| Redacted::new(token.into())),
        refresh_at: Some(Timestamp::from_millis(1_700_000_000_000)),
        retry_policy: None,
    }
}

fn credentials() -> LoginCredentials {
    LoginCredentials {
        mid: mid(ME),
        certificate: Redacted::new("synthetic-certificate".into()),
        tokens: tokens("synthetic-access-1", Some(REFRESH_TOKEN)),
        key_chain: Some(KeyChain {
            current_key_id: 7,
            keys: vec![KeyPair {
                key_id: 7,
                public: [9; 32],
                private: Secret32::from_bytes([3; 32]),
            }],
        }),
    }
}

fn talk_exception(code: ErrorCode) -> ApiError {
    let exception = TalkException {
        code: Some(code),
        reason: Some("synthetic".into()),
        ..TalkException::default()
    };
    classify(CallContext::Talk, ServiceException::Talk(exception).into())
}

fn server_copy(id: &str) -> idl::Message {
    idl::Message {
        id: Some(id.into()),
        from: Some(ME.into()),
        to: Some(PEER.into()),
        created_time: Some(1_700_000_000_123),
        ..idl::Message::default()
    }
}

async fn logged_in_engine(fake: &FakeLineApi) -> MiniEngine<FakeLineApi> {
    fake.script_qr_pin_login(
        Redacted::new("https://example.invalid/qr?secret=synthetic".into()),
        Redacted::new("123456".into()),
        credentials(),
        profile(),
    );
    let mut engine = MiniEngine::new(fake.clone());
    engine.login(None, fake).await;
    engine
}

#[tokio::test]
async fn scripted_qr_pin_login_then_send_with_an_injected_119() {
    let fake = FakeLineApi::new();
    let mut engine = logged_in_engine(&fake).await;

    assert_eq!(
        engine.shown,
        [
            LoginStep::Qr {
                url: Redacted::new("https://example.invalid/qr?secret=synthetic".into())
            },
            LoginStep::Pin {
                pin: Redacted::new("123456".into())
            },
            LoginStep::Done { me: profile() },
        ]
    );
    assert_eq!(engine.session, SessionState::LoggedIn { me: profile() });
    let stored = engine.keyring.as_ref().expect("credentials persisted");
    assert_eq!(stored.mid, mid(ME));
    assert_eq!(
        stored.key_chain.as_ref().map(|chain| chain.current_key_id),
        Some(7)
    );
    // Persisted after QR, PIN and the credential step, before the step that calls getProfile.
    assert_eq!(engine.calls_at_persist, Some(3));
    assert_eq!(
        fake.take_calls(),
        [
            ApiCall::BeginLogin { certificate: None },
            ApiCall::ContinueLogin,
            ApiCall::ContinueLogin,
            ApiCall::ContinueLogin,
        ]
    );

    // Send: the first attempt hits MUST_REFRESH_V3_TOKEN, the replay succeeds.
    fake.script(|s| {
        s.send_message
            .push_back(Err(talk_exception(ErrorCode::MUST_REFRESH_V3_TOKEN)));
        s.send_message.push_back(Ok(server_copy("1001")));
        s.refresh.push_back(Ok(tokens(
            "synthetic-access-2",
            Some("synthetic-refresh-2"),
        )));
    });
    let peer = ChatId::parse(PEER).unwrap();
    let sent = engine.send_text(&peer, "hello").await.unwrap();
    assert_eq!(sent.id.as_deref(), Some("1001"));
    assert_eq!(
        engine.keyring.as_ref().unwrap().tokens.access_token,
        Redacted::new("synthetic-access-2".to_owned())
    );

    let calls = fake.take_calls();
    let methods: Vec<_> = calls.iter().map(ApiCall::method).collect();
    assert_eq!(methods, ["send_message", "refresh", "send_message"]);
    let seqs: Vec<_> = calls
        .iter()
        .filter_map(|call| match call {
            ApiCall::SendMessage { seq, message } => {
                assert_eq!(message.text.as_deref(), Some("hello"));
                Some(seq.get())
            }
            _ => None,
        })
        .collect();
    assert_eq!(seqs, [1, 1], "the replay keeps the reqSeq");

    // The next send takes a fresh reqSeq; a rate limit is returned, not retried.
    fake.script(|s| {
        s.send_message
            .push_back(Err(talk_exception(ErrorCode::EXCESSIVE_ACCESS)))
    });
    assert_eq!(
        engine.send_text(&peer, "again").await,
        Err(ApiError::RateLimited(RateLimit::Code(
            ErrorCode::EXCESSIVE_ACCESS
        )))
    );
    let calls = fake.take_calls();
    assert!(matches!(
        calls.as_slice(),
        [ApiCall::SendMessage { seq, .. }] if seq.get() == 2
    ));
}

#[tokio::test]
async fn refresh_rejected_kicks_the_session() {
    let fake = FakeLineApi::new();
    let mut engine = logged_in_engine(&fake).await;
    fake.take_calls();

    fake.script(|s| {
        s.send_message
            .push_back(Err(talk_exception(ErrorCode::MUST_REFRESH_V3_TOKEN)));
        s.refresh.push_back(Err(classify(
            CallContext::TokenRefresh,
            ServiceException::AccessTokenRefresh(idl::AccessTokenRefreshException {
                error_code: Some(idl::AccessTokenRefreshErrorCode::INVALID_REQUEST),
                ..idl::AccessTokenRefreshException::default()
            })
            .into(),
        )));
    });
    let peer = ChatId::parse(PEER).unwrap();
    assert!(matches!(
        engine.send_text(&peer, "hello").await,
        Err(ApiError::LoggedOut { .. })
    ));
    assert_eq!(
        engine.session,
        SessionState::Kicked {
            reason: KickReason::Revoked
        }
    );
    let methods: Vec<_> = fake.take_calls().iter().map(ApiCall::method).collect();
    assert_eq!(
        methods,
        ["send_message", "refresh"],
        "no replay after a failed refresh"
    );
}

#[tokio::test]
async fn certificate_login_skips_the_pin() {
    let fake = FakeLineApi::new();
    fake.script_certificate_login(
        Redacted::new("https://example.invalid/qr".into()),
        credentials(),
        profile(),
    );
    let mut engine = MiniEngine::new(fake.clone());
    let certificate = Redacted::new("synthetic-certificate".to_owned());
    engine.login(Some(certificate.clone()), &fake).await;

    assert!(matches!(
        engine.shown.as_slice(),
        [LoginStep::Qr { .. }, LoginStep::Done { .. }]
    ));
    assert_eq!(
        fake.calls()[0],
        ApiCall::BeginLogin {
            certificate: Some(certificate)
        }
    );
}

#[tokio::test]
async fn a_login_error_ends_the_attempt_without_retry() {
    let fake = FakeLineApi::new();
    fake.script(|s| {
        s.login.extend([
            Ok(FakeLoginStep::ShowQr {
                url: Redacted::new("https://example.invalid/qr".into()),
            }),
            Ok(FakeLoginStep::Waiting),
            Err(ApiError::MustUpgrade),
            // Never reached: the engine must not start another attempt by itself.
            Ok(FakeLoginStep::ShowQr {
                url: Redacted::new("https://example.invalid/qr2".into()),
            }),
        ]);
    });
    let mut engine = MiniEngine::new(fake.clone());
    engine.login(None, &fake).await;

    assert!(matches!(
        engine.shown.as_slice(),
        [
            LoginStep::Qr { .. },
            LoginStep::Error(LoginFailure::UpgradeRequired)
        ]
    ));
    assert_eq!(engine.session, SessionState::UpgradeRequired);
    assert_eq!(fake.calls().len(), 3);
    assert_eq!(fake.script(|s| s.login.len()), 1);
    assert!(engine.keyring.is_none());
}
