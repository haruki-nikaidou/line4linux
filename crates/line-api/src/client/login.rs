//! [`AuthApi`] for [`LineClient`]: the QR "ForSecure" + PIN login with the keychain hand-over
//! (issue #35), refresh, report and logout (issue #36).
//!
//! Research: docs/src/prepare/line-api.md §3.2 (steps, long-poll budget, certificate reuse),
//! §3.5–§3.7; docs/src/prepare/e2ee.md §5 (hand-over, the check against
//! `getE2EEPublicKeys`). Contract: docs/src/architecture/api.md.

use std::time::Duration;

use async_trait::async_trait;
use line_core::{Mid, Redacted};
use line_protocol::e2ee::{LoginKeyPair, decrypt_keychain, parse_login_metadata};
use line_protocol::idl::auth_service::{LogoutV2Args, LogoutZArgs};
use line_protocol::idl::secondary_qr_code_login_permit_notice_service::{
    CheckPinCodeVerifiedArgs, CheckQrCodeVerifiedArgs,
};
use line_protocol::idl::secondary_qr_code_login_service::{
    CreatePinCodeArgs, CreateQrCodeForSecureArgs, CreateSessionArgs, QrCodeLoginV2ForSecureArgs,
    VerifyCertificateArgs,
};
use line_protocol::idl::{
    CheckPinCodeVerifiedRequest, CheckQrCodeVerifiedRequest, CreatePinCodeRequest,
    CreateQrCodeRequest, Method, QrCodeLoginV2ForSecureRequest, VerifyCertificateRequest,
};
use line_protocol::thrift::DecodeError;
use line_protocol::transport::{RpcTransport, TransportError};

use super::LineClient;
use crate::auth::{AuthApi, LoginCredentials, LoginProgress, RetryPolicy, Tokens};
use crate::call;
use crate::e2ee::E2eeKeyApi;
use crate::error::{ApiError, CallContext, KeyHandOverFailure, Retry};
use crate::talk::TalkApi;
use crate::token::{RefreshSchedule, refresh_at, refresh_tokens, report_refreshed};

/// Long-polls per wait when `createQrCodeForSecure` announces none (linejs's default).
const DEFAULT_MAX_POLLS: u32 = 12;
/// `x-lst` hold when `createQrCodeForSecure` announces none (linejs's default).
const DEFAULT_POLL_INTERVAL: Duration = Duration::from_secs(30);

/// One QR login attempt between [`AuthApi::continue_login`] steps. `Debug` prints no secret:
/// the session id, nonce, certificate and tokens are [`Redacted`], the key pair prints
/// `<redacted>`.
#[derive(Debug)]
pub struct QrLoginSession {
    auth_session_id: Redacted<String>,
    nonce: Redacted<String>,
    /// The ephemeral X25519 pair whose public key is in the QR code; consumed by the
    /// hand-over.
    key_pair: Option<LoginKeyPair>,
    /// The certificate of the last login, tried before falling back to a PIN.
    certificate: Option<Redacted<String>>,
    /// `x-lst` of each long-poll.
    interval: Duration,
    /// Long-poll windows allowed per wait (QR, then PIN).
    max_polls: u32,
    polls_used: u32,
    stage: Stage,
}

#[derive(Debug)]
enum Stage {
    AwaitQr,
    AwaitPin,
    Persisted(Box<Persisted>),
}

/// What the step after [`LoginProgress::Persist`] needs.
#[derive(Debug)]
struct Persisted {
    access_token: Redacted<String>,
    refresh_token: Redacted<String>,
    schedule: Option<RefreshSchedule>,
    /// The current key id of the handed-over keychain and its public key.
    own_key: Option<(i32, [u8; 32])>,
}

impl QrLoginSession {
    /// A long-poll window ended without an answer: wait again, or give up once the budget is
    /// spent.
    fn window_ended(mut self) -> Result<LoginProgress<QrLoginSession>, ApiError> {
        self.polls_used += 1;
        if self.polls_used >= self.max_polls {
            Err(ApiError::LoginExpired)
        } else {
            Ok(LoginProgress::Waiting { session: self })
        }
    }
}

fn missing(field: &'static str) -> ApiError {
    ApiError::Protocol(DecodeError::MissingField(field))
}

/// A long-poll that ended without news: the timeout, `408` or `410`.
fn window_ended(error: &ApiError) -> bool {
    matches!(
        error,
        ApiError::Retryable(Retry::PollAgain) | ApiError::Transport(TransportError::Timeout { .. })
    )
}

impl<T: RpcTransport + Clone + 'static> LineClient<T> {
    /// A login RPC without `x-line-access`.
    async fn login_call<A>(&self, args: &A) -> Result<A::Success, ApiError>
    where
        A: Method,
        A::Success: 'static,
    {
        call::send::<A, T>(&self.transport, CallContext::Login, call::request(args))
            .await
            .result
    }

    /// One long-poll of the attempt: the session id as `x-line-access`, the interval as `x-lst`.
    async fn poll<A>(&self, session: &QrLoginSession, args: &A) -> Result<A::Success, ApiError>
    where
        A: Method,
        A::Success: 'static,
    {
        let request = call::request(args)
            .with_access(session.auth_session_id.clone())
            .with_long_poll(session.interval);
        call::send::<A, T>(&self.transport, CallContext::Login, request)
            .await
            .result
    }

    fn session_id(session: &QrLoginSession) -> Option<String> {
        Some(session.auth_session_id.expose().clone())
    }

    /// Waits for the QR scan, then logs in with the certificate or asks for a PIN.
    async fn await_qr(
        &self,
        mut session: QrLoginSession,
    ) -> Result<LoginProgress<QrLoginSession>, ApiError> {
        let check = CheckQrCodeVerifiedArgs {
            request: Some(CheckQrCodeVerifiedRequest {
                auth_session_id: Self::session_id(&session),
            }),
        };
        match self.poll(&session, &check).await {
            Ok(_) => {}
            Err(error) if window_ended(&error) => return session.window_ended(),
            Err(error) => return Err(error),
        }
        // Asked even without a saved certificate: LINE hands out a PIN only after
        // `verifyCertificate` failed, else `createPinCode` answers `INVALID_CONTEXT`
        // (line-api.md §3.2, live 2026-12-11).
        let verify = VerifyCertificateArgs {
            request: Some(VerifyCertificateRequest {
                auth_session_id: Self::session_id(&session),
                certificate: session.certificate.clone().map(Redacted::into_inner),
            }),
        };
        match self.login_call(&verify).await {
            Ok(_) => return self.login_v2(session).await,
            // No certificate, or one the server no longer accepts: fall back to a PIN.
            Err(ApiError::LoginRejected { .. }) => {}
            Err(error) => return Err(error),
        }
        let create = CreatePinCodeArgs {
            request: Some(CreatePinCodeRequest {
                auth_session_id: Self::session_id(&session),
            }),
        };
        let pin = self
            .login_call(&create)
            .await?
            .pin_code
            .ok_or_else(|| missing("pinCode"))?;
        session.stage = Stage::AwaitPin;
        session.polls_used = 0;
        Ok(LoginProgress::ShowPin {
            pin: Redacted::new(pin),
            session,
        })
    }

    /// Waits for the PIN, then logs in.
    async fn await_pin(
        &self,
        session: QrLoginSession,
    ) -> Result<LoginProgress<QrLoginSession>, ApiError> {
        let check = CheckPinCodeVerifiedArgs {
            request: Some(CheckPinCodeVerifiedRequest {
                auth_session_id: Self::session_id(&session),
            }),
        };
        match self.poll(&session, &check).await {
            Ok(_) => self.login_v2(session).await,
            Err(error) if window_ended(&error) => session.window_ended(),
            Err(error) => Err(error),
        }
    }

    /// `qrCodeLoginV2ForSecure` and the keychain hand-over (§3.2 steps 8–10).
    async fn login_v2(
        &self,
        mut session: QrLoginSession,
    ) -> Result<LoginProgress<QrLoginSession>, ApiError> {
        let args = QrCodeLoginV2ForSecureArgs {
            request: Some(QrCodeLoginV2ForSecureRequest {
                auth_session_id: Self::session_id(&session),
                system_name: Some(self.system_name.clone()),
                model_name: Some(self.model_name.clone()),
                auto_login_is_required: Some(true),
                nonce: Some(session.nonce.expose().clone()),
            }),
        };
        let response = self.login_call(&args).await?;
        let certificate = response.certificate.ok_or_else(|| missing("certificate"))?;
        let issued = response
            .token_v3_issue_result
            .ok_or_else(|| missing("tokenV3IssueResult"))?;
        let access_token =
            Redacted::new(issued.access_token.ok_or_else(|| missing("accessToken"))?);
        let refresh_token = Redacted::new(
            issued
                .refresh_token
                .ok_or_else(|| missing("refreshToken"))?,
        );
        let mid = response.mid.ok_or_else(|| missing("mid"))?;
        let mid =
            Mid::try_from(mid).map_err(|_| ApiError::Protocol(DecodeError::InvalidField("mid")))?;
        let tokens = Tokens {
            access_token: access_token.clone(),
            refresh_token: Some(refresh_token.clone()),
            refresh_at: refresh_at(
                issued.token_issue_time_epoch_sec,
                issued.duration_until_refresh_in_sec,
            ),
            retry_policy: issued.refresh_api_retry_policy.and_then(|policy| {
                RetryPolicy::from_wire(
                    policy.initial_delay_in_millis,
                    policy.max_delay_in_millis,
                    policy.multiplier,
                    policy.jitter_rate,
                )
            }),
        };

        // The key pair leaves the session here whatever happens: it is single-use.
        let key_pair = session.key_pair.take();
        let keychain_failure = ApiError::KeyHandOver(KeyHandOverFailure::Keychain);
        let key_chain = match parse_login_metadata(&response.meta_data.unwrap_or_default()) {
            Err(_) => return Err(keychain_failure),
            // No keychain: the session runs without E2EE, and no key is ever registered.
            Ok(None) => None,
            Ok(Some(info)) => {
                let key_pair = key_pair.ok_or(keychain_failure.clone())?;
                Some(decrypt_keychain(key_pair, &info).map_err(|_| keychain_failure)?)
            }
        };
        let own_key = key_chain.as_ref().and_then(|chain| {
            chain
                .keys
                .iter()
                .find(|key| key.key_id == chain.current_key_id)
                .map(|key| (key.key_id, key.public))
        });

        session.stage = Stage::Persisted(Box::new(Persisted {
            access_token,
            refresh_token,
            schedule: RefreshSchedule::from_tokens(&tokens),
            own_key,
        }));
        Ok(LoginProgress::Persist {
            credentials: Box::new(LoginCredentials {
                mid,
                certificate: Redacted::new(certificate),
                tokens,
                key_chain,
            }),
            session,
        })
    }

    /// Installs the persisted session, reads our profile and checks the handed-over key against
    /// the one the server publishes (§3.2 step 11, e2ee.md §5.4).
    async fn finish_login(
        &self,
        persisted: Persisted,
    ) -> Result<LoginProgress<QrLoginSession>, ApiError> {
        let Persisted {
            access_token,
            refresh_token,
            schedule,
            own_key,
        } = persisted;
        self.install(access_token, refresh_token, schedule);
        // A failure here keeps the session: the engine already stored its credentials.
        let profile = self.get_profile().await?;
        if let Some((key_id, public)) = own_key {
            match self.get_own_public_keys().await {
                Ok(published) => {
                    let mismatch = published.iter().any(|key| {
                        key.key_id == Some(key_id) && key.key_data.as_deref() != Some(&public[..])
                    });
                    if mismatch {
                        self.end_session();
                        return Err(ApiError::KeyHandOver(KeyHandOverFailure::Mismatch));
                    }
                }
                Err(error @ (ApiError::LoggedOut { .. } | ApiError::MustUpgrade)) => {
                    return Err(error);
                }
                // Inconclusive: proceed, as linejs does (`e2ee/mod.ts` L145-L179).
                Err(_) => {}
            }
        }
        Ok(LoginProgress::Done { profile })
    }
}

#[async_trait]
impl<T: RpcTransport + Clone + 'static> AuthApi for LineClient<T> {
    type LoginSession = QrLoginSession;

    async fn begin_login(
        &self,
        certificate: Option<Redacted<String>>,
    ) -> Result<LoginProgress<QrLoginSession>, ApiError> {
        let auth_session_id = self
            .login_call(&CreateSessionArgs::default())
            .await?
            .auth_session_id
            .ok_or_else(|| missing("authSessionId"))?;
        let qr = self
            .login_call(&CreateQrCodeForSecureArgs {
                request: Some(CreateQrCodeRequest {
                    auth_session_id: Some(auth_session_id.clone()),
                }),
            })
            .await?;
        let callback_url = qr.callback_url.ok_or_else(|| missing("callbackUrl"))?;
        let max_polls = qr
            .long_polling_max_count
            .and_then(|count| u32::try_from(count).ok())
            .filter(|&count| count > 0)
            .unwrap_or(DEFAULT_MAX_POLLS);
        let interval = qr
            .long_polling_interval_sec
            .and_then(|secs| u64::try_from(secs).ok())
            .filter(|&secs| secs > 0)
            .map_or(DEFAULT_POLL_INTERVAL, Duration::from_secs);
        let key_pair = LoginKeyPair::generate()
            .map_err(|_| ApiError::KeyHandOver(KeyHandOverFailure::KeyGeneration))?;
        let url = Redacted::new(format!("{callback_url}{}", key_pair.qr_secret_query()));
        Ok(LoginProgress::ShowQr {
            url,
            session: QrLoginSession {
                auth_session_id: Redacted::new(auth_session_id),
                nonce: Redacted::new(qr.nonce.unwrap_or_default()),
                key_pair: Some(key_pair),
                certificate,
                interval,
                max_polls,
                polls_used: 0,
                stage: Stage::AwaitQr,
            },
        })
    }

    async fn continue_login(
        &self,
        mut session: QrLoginSession,
    ) -> Result<LoginProgress<QrLoginSession>, ApiError> {
        match std::mem::replace(&mut session.stage, Stage::AwaitQr) {
            Stage::AwaitQr => self.await_qr(session).await,
            Stage::AwaitPin => {
                session.stage = Stage::AwaitPin;
                self.await_pin(session).await
            }
            Stage::Persisted(persisted) => self.finish_login(*persisted).await,
        }
    }

    async fn refresh(&self, refresh_token: &Redacted<String>) -> Result<Tokens, ApiError> {
        refresh_tokens(&self.transport, refresh_token).await
    }

    async fn report_refreshed_token(
        &self,
        access_token: &Redacted<String>,
    ) -> Result<(), ApiError> {
        report_refreshed(&self.transport, access_token).await
    }

    /// `logoutV2`, falling back to `logoutZ` (line-rs `service/auth.rs` L30-L48,
    /// <https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/src/service/auth.rs#L30-L48>).
    /// A session the server already ended counts as logged out. The slot is cleared either way.
    async fn logout(&self) -> Result<(), ApiError> {
        let Some(session) = self.session.load_full() else {
            return Ok(());
        };
        let result = match session
            .rpc
            .call(CallContext::Session, &LogoutV2Args::default())
            .await
        {
            Ok(()) | Err(ApiError::LoggedOut { .. }) => Ok(()),
            Err(_) => match session
                .rpc
                .call(CallContext::Session, &LogoutZArgs::default())
                .await
            {
                Ok(()) | Err(ApiError::LoggedOut { .. }) => Ok(()),
                Err(error) => Err(error),
            },
        };
        self.end_session();
        result
    }
}
