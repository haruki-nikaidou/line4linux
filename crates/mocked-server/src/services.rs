//! Ready-made Thrift services of MVP endpoints, backed by the server's
//! [`TokenStore`](crate::TokenStore), a synthetic [`Account`] and its [`Phone`]. Register them
//! with [`MockServerBuilder::endpoint`](crate::MockServerBuilder::endpoint):
//!
//! | Service | Endpoint |
//! |---|---|
//! | [`secondary_qr_login`] | `Endpoint::SecondaryQrLogin` |
//! | [`secondary_qr_login_permit_notice`] | `Endpoint::SecondaryQrLoginPermitNotice` |
//! | [`token_refresh`] | `Endpoint::TokenRefresh` |
//! | [`talk`] | `Endpoint::Talk` |
//! | [`sync`] | `Endpoint::Sync` |
//! | [`logout_v2`] | `Endpoint::Auth` |
//! | [`logout_z`] | `Endpoint::AuthRs` |
//! | [`shop`] | `Endpoint::Shop` |

use std::collections::BTreeMap;
use std::future::ready;

use hyper::StatusCode;
use line_protocol::idl::access_token_refresh_service::{
    RefreshArgs, ReportRefreshedAccessTokenArgs,
};
use line_protocol::idl::auth_service::{LogoutV2Args, LogoutZArgs};
use line_protocol::idl::secondary_qr_code_login_permit_notice_service::{
    CheckPinCodeVerifiedArgs, CheckQrCodeVerifiedArgs,
};
use line_protocol::idl::secondary_qr_code_login_service::{
    CreatePinCodeArgs, CreateQrCodeForSecureArgs, CreateSessionArgs, QrCodeLoginV2ForSecureArgs,
    VerifyCertificateArgs,
};
use line_protocol::idl::shop_service::GetOwnedProductSummariesArgs;
use line_protocol::idl::sync_service::SyncArgs;
use line_protocol::idl::talk_service::{
    AcquireEncryptedAccessTokenArgs, CancelReactionArgs, DetermineMediaMessageFlowArgs,
    GetAllChatMidsArgs, GetAllContactIdsArgs, GetChatsArgs, GetContactsV2Args,
    GetE2EEGroupSharedKeyArgs, GetE2EEPublicKeyArgs, GetE2EEPublicKeysArgs,
    GetLastE2EEGroupSharedKeyArgs, GetLastE2EEPublicKeysArgs, GetLastOpRevisionArgs,
    GetMessageBoxesArgs, GetMessageReadRangeArgs, GetPreviousMessagesV2WithRequestArgs,
    GetProfileArgs, GetRecentMessagesV2Args, NegotiateE2EEPublicKeyArgs, ReactArgs,
    RegisterE2EEGroupKeyArgs, SendChatCheckedArgs, SendMessageArgs, UnsendMessageArgs,
};
use line_protocol::idl::{
    AccessTokenRefreshErrorCode, AccessTokenRefreshException, CheckPinCodeVerifiedResponse,
    CheckQrCodeVerifiedResponse, CreatePinCodeResponse, CreateQrCodeForSecureResponse,
    CreateQrSessionResponse, QrCodeLoginV2Response, RefreshAccessTokenResponse,
    RefreshApiRetryPolicy, ReportRefreshedAccessTokenResponse, RetryPolicy,
    SecondaryQrCodeErrorCode, SecondaryQrCodeException, ShopErrorCode, ShopException,
    TokenV3IssueResult, VerifyCertificateResponse,
};
use line_protocol::thrift::Reply;

use crate::account::Account;
use crate::fixtures;
use crate::headers::HeaderRules;
use crate::phone::{DeviceLogin, LoginSession, Phone, PhoneState};
use crate::route::MockRequest;
use crate::thrift::ThriftService;

/// `durationUntilRefreshInSec` of an issued or refreshed token. Synthetic.
pub const REFRESH_DURATION_SECS: i64 = 24 * 60 * 60;

/// `tokenIssueTimeEpochSec` of a token issued now: the wall clock, so the client's proactive
/// refresh falls [`REFRESH_DURATION_SECS`] ahead instead of in the past (a fixed past issue
/// time made every refresh due at once).
fn issue_time_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

/// `initialDelayInMillis`, `maxDelayInMillis`, `multiplier`, `jitterRate` of every retry
/// policy the fakes send. Synthetic.
const RETRY_POLICY: (i64, i64, f64, f64) = (1000, 60_000, 2.0, 0.1);

type QrReply<S> = Reply<S, SecondaryQrCodeException>;

fn qr_error<S>(code: SecondaryQrCodeErrorCode) -> QrReply<S> {
    Reply::Exception(SecondaryQrCodeException {
        code: Some(code),
        alert_message: None,
    })
}

/// Runs `f` on the login session `id` unless an upgrade is required (`APP_UPGRADE_REQUIRED`)
/// or the session is unknown (`INVALID_CONTEXT`).
fn with_session<S>(
    phone: &Phone,
    id: Option<String>,
    f: impl FnOnce(&mut PhoneState, &str) -> QrReply<S>,
) -> QrReply<S> {
    let mut state = phone.lock();
    if state.upgrade_required {
        return qr_error(SecondaryQrCodeErrorCode::APP_UPGRADE_REQUIRED);
    }
    match id.filter(|id| state.sessions.contains_key(id)) {
        Some(id) => f(&mut state, &id),
        None => qr_error(SecondaryQrCodeErrorCode::INVALID_CONTEXT),
    }
}

/// SecondaryQrCodeLoginService for `Endpoint::SecondaryQrLogin` (docs/src/prepare/line-api.md
/// §3.2), driven by `phone`:
///
/// - `createSession` opens a login session ([`fixtures::auth_session_id`]);
/// - `createQrCodeForSecure` answers the callback URL, the phone's long-poll budget and a nonce;
/// - `verifyCertificate` accepts, once the QR code was scanned, a certificate the phone issued
///   (else `VERIFICATION_FAILED`);
/// - `createPinCode` issues the session's PIN ([`fixtures::pin_code`]) once `verifyCertificate`
///   was asked after the scan (else `INVALID_CONTEXT`, as LINE answers);
/// - `qrCodeLoginV2ForSecure` needs a scanned session, a verified certificate or PIN and the
///   session's nonce; it records the [`DeviceLogin`], issues tokens and a certificate, and hands
///   the keychain over (unless [`Phone::withhold_keychain`]).
///
/// Unknown sessions get `INVALID_CONTEXT`; [`Phone::require_upgrade`] makes every method answer
/// `APP_UPGRADE_REQUIRED`.
pub fn secondary_qr_login(phone: &Phone) -> ThriftService {
    let (create, qr, verify, pin, login) = (
        phone.clone(),
        phone.clone(),
        phone.clone(),
        phone.clone(),
        phone.clone(),
    );
    ThriftService::new()
        .method::<CreateSessionArgs, _, _>(move |_, _| {
            let mut state = create.lock();
            let reply = if state.upgrade_required {
                qr_error(SecondaryQrCodeErrorCode::APP_UPGRADE_REQUIRED)
            } else {
                state.next += 1;
                let n = state.next;
                let id = fixtures::auth_session_id(n);
                state.sessions.insert(
                    id.clone(),
                    LoginSession {
                        n,
                        nonce: fixtures::nonce(n),
                        client_public: None,
                        scanned: false,
                        certificate_checked: false,
                        certificate_verified: false,
                        pin: None,
                        pin_verified: false,
                    },
                );
                Reply::Success(CreateQrSessionResponse {
                    auth_session_id: Some(id),
                })
            };
            ready(reply)
        })
        .method::<CreateQrCodeForSecureArgs, _, _>(move |args, _| {
            let id = args.request.and_then(|r| r.auth_session_id);
            ready(with_session(&qr, id, |state, id| {
                Reply::Success(CreateQrCodeForSecureResponse {
                    callback_url: Some(fixtures::qr_callback_url(id)),
                    long_polling_max_count: Some(state.long_polling_max_count),
                    long_polling_interval_sec: Some(state.long_polling_interval_sec),
                    nonce: Some(state.sessions[id].nonce.clone()),
                })
            }))
        })
        .method::<VerifyCertificateArgs, _, _>(move |args, _| {
            let request = args.request.unwrap_or_default();
            ready(with_session(
                &verify,
                request.auth_session_id,
                |state, id| {
                    let known = request
                        .certificate
                        .is_some_and(|c| state.certificates.contains(&c));
                    let session = state.sessions.get_mut(id).expect("checked");
                    if !session.scanned {
                        return qr_error(SecondaryQrCodeErrorCode::INVALID_CONTEXT);
                    }
                    session.certificate_checked = true;
                    if known {
                        session.certificate_verified = true;
                        Reply::Success(VerifyCertificateResponse::default())
                    } else {
                        qr_error(SecondaryQrCodeErrorCode::VERIFICATION_FAILED)
                    }
                },
            ))
        })
        .method::<CreatePinCodeArgs, _, _>(move |args, _| {
            let id = args.request.and_then(|r| r.auth_session_id);
            ready(with_session(&pin, id, |state, id| {
                let session = state.sessions.get_mut(id).expect("checked");
                if !session.scanned || !session.certificate_checked {
                    return qr_error(SecondaryQrCodeErrorCode::INVALID_CONTEXT);
                }
                let pin = fixtures::pin_code(session.n);
                session.pin = Some(pin.clone());
                Reply::Success(CreatePinCodeResponse {
                    pin_code: Some(pin),
                })
            }))
        })
        .method::<QrCodeLoginV2ForSecureArgs, _, _>(move |args, request: MockRequest| {
            let body = args.request.unwrap_or_default();
            ready(with_session(
                &login,
                body.auth_session_id.clone(),
                |state, id| {
                    let session = &state.sessions[id];
                    let ready_to_log_in = session.scanned
                        && (session.certificate_verified || session.pin_verified)
                        && body.nonce.as_deref() == Some(session.nonce.as_str());
                    if !ready_to_log_in {
                        return qr_error(SecondaryQrCodeErrorCode::INVALID_CONTEXT);
                    }
                    let meta_data = state.key_hand_over(session);
                    state.logins.push(DeviceLogin {
                        system_name: body.system_name.unwrap_or_default(),
                        model_name: body.model_name.unwrap_or_default(),
                    });
                    state.next += 1;
                    let certificate = fixtures::certificate(state.next);
                    state.certificates.push(certificate.clone());
                    let tokens = request.tokens().issue();
                    let (initial, max, multiplier, jitter) = RETRY_POLICY;
                    Reply::Success(QrCodeLoginV2Response {
                        certificate: Some(certificate),
                        mid: Some(state.account.mid()),
                        token_v3_issue_result: Some(TokenV3IssueResult {
                            access_token: Some(tokens.access),
                            refresh_token: Some(tokens.refresh),
                            duration_until_refresh_in_sec: Some(REFRESH_DURATION_SECS),
                            refresh_api_retry_policy: Some(RefreshApiRetryPolicy {
                                initial_delay_in_millis: Some(initial),
                                max_delay_in_millis: Some(max),
                                multiplier: Some(multiplier),
                                jitter_rate: Some(jitter),
                            }),
                            login_session_id: Some(id.to_owned()),
                            token_issue_time_epoch_sec: Some(issue_time_secs()),
                        }),
                        meta_data: Some(meta_data),
                        ..QrCodeLoginV2Response::default()
                    })
                },
            ))
        })
}

/// Runs a long-poll check on the session named by both the request body and `x-line-access`
/// (`INVALID_CONTEXT` otherwise): `Ok(None)` ends the window with `410`.
fn poll_session(
    phone: &Phone,
    id: Option<String>,
    request: &MockRequest,
    check: impl FnOnce(&PhoneState, &LoginSession) -> Option<QrReply<()>>,
) -> Option<QrReply<()>> {
    let state = phone.lock();
    if state.upgrade_required {
        return Some(qr_error(SecondaryQrCodeErrorCode::APP_UPGRADE_REQUIRED));
    }
    match id
        .filter(|id| request.access_token() == Some(id.as_str()))
        .and_then(|id| state.sessions.get(&id))
    {
        Some(session) => check(&state, session),
        None => Some(qr_error(SecondaryQrCodeErrorCode::INVALID_CONTEXT)),
    }
}

/// SecondaryQrCodeLoginPermitNoticeService for `Endpoint::SecondaryQrLoginPermitNotice`
/// (docs/src/prepare/line-api.md §3.2 steps 4 and 7). `x-line-access` must carry the session
/// id. The fake never holds a request: a window without news ends at once with `410`.
///
/// - `checkQrCodeVerified`: `410` until [`Phone::scan`], then success, or
///   `NOT_ALLOWED_QR_CODE_LOGIN` after [`Phone::disallow_login`];
/// - `checkPinCodeVerified`: `410` until [`Phone::enter_pin`], then success.
pub fn secondary_qr_login_permit_notice(phone: &Phone) -> ThriftService {
    let (qr, pin) = (phone.clone(), phone.clone());
    ThriftService::new()
        .method_or_status::<CheckQrCodeVerifiedArgs, _, _>(move |args, request| {
            let id = args.request.and_then(|r| r.auth_session_id);
            let reply = poll_session(&qr, id, &request, |state, session| {
                if !session.scanned {
                    None
                } else if !state.login_allowed {
                    Some(qr_error(
                        SecondaryQrCodeErrorCode::NOT_ALLOWED_QR_CODE_LOGIN,
                    ))
                } else {
                    Some(Reply::Void)
                }
            });
            ready(
                reply
                    .map(|r| success_as(r, CheckQrCodeVerifiedResponse::default()))
                    .ok_or(StatusCode::GONE),
            )
        })
        .method_or_status::<CheckPinCodeVerifiedArgs, _, _>(move |args, request| {
            let id = args.request.and_then(|r| r.auth_session_id);
            let reply = poll_session(&pin, id, &request, |_, session| {
                session.pin_verified.then_some(Reply::Void)
            });
            ready(
                reply
                    .map(|r| success_as(r, CheckPinCodeVerifiedResponse::default()))
                    .ok_or(StatusCode::GONE),
            )
        })
}

/// Turns the `Void` of a check into the method's (empty) response struct.
fn success_as<S>(reply: QrReply<()>, success: S) -> QrReply<S> {
    match reply {
        Reply::Exception(e) => Reply::Exception(e),
        Reply::Success(()) | Reply::Void => Reply::Success(success),
    }
}

/// AccessTokenRefreshService for `Endpoint::TokenRefresh` (docs/src/prepare/line-api.md §3.6).
///
/// - `refresh` exchanges a refresh token the server issued for a new access token
///   ([`TokenStore::refresh`](crate::TokenStore::refresh): the old access token is revoked; the
///   refresh token rotates only when armed) and sends a retry policy. An unknown or revoked
///   refresh token gets `AccessTokenRefreshException` `INVALID_REQUEST` (1000).
/// - `reportRefreshedAccessToken` records a valid access token
///   ([`TokenStore::reported`](crate::TokenStore::reported)); an unknown one gets
///   `INVALID_REQUEST`.
///
/// No access token is required.
pub fn token_refresh() -> ThriftService {
    ThriftService::new()
        .method::<RefreshArgs, _, _>(move |args, request| {
            let refreshed = args
                .request
                .and_then(|request| request.refresh_token)
                .and_then(|refresh| request.tokens().refresh(&refresh));
            let (initial, max, multiplier, jitter) = RETRY_POLICY;
            ready(match refreshed {
                Some(refreshed) => Reply::Success(RefreshAccessTokenResponse {
                    access_token: Some(refreshed.access),
                    refresh_token: refreshed.refresh,
                    duration_until_refresh_in_sec: Some(REFRESH_DURATION_SECS),
                    token_issue_time_epoch_sec: Some(issue_time_secs()),
                    retry_policy: Some(RetryPolicy {
                        initial_delay_in_millis: Some(initial),
                        max_delay_in_millis: Some(max),
                        multiplier: Some(multiplier),
                        jitter_rate: Some(jitter),
                    }),
                }),
                None => invalid_refresh_request(),
            })
        })
        .method::<ReportRefreshedAccessTokenArgs, _, _>(move |args, request| {
            let reported = args
                .request
                .and_then(|r| r.access_token)
                .is_some_and(|access| request.tokens().report(&access));
            ready(if reported {
                Reply::Success(ReportRefreshedAccessTokenResponse::default())
            } else {
                invalid_refresh_request()
            })
        })
}

fn invalid_refresh_request<S>() -> Reply<S, AccessTokenRefreshException> {
    Reply::Exception(AccessTokenRefreshException {
        error_code: Some(AccessTokenRefreshErrorCode::INVALID_REQUEST),
        reason_code: None,
    })
}

/// Registers `Args` on `service` with a handler on a clone of `account`.
macro_rules! account_method {
    ($service:expr, $account:expr, $args:ty, $handler:ident) => {{
        let account = $account.clone();
        $service.method::<$args, _, _>(move |args, _| ready(account.$handler(args)))
    }};
}

/// TalkService for `Endpoint::Talk` over `account` (docs/src/prepare/line-api.md §4). Every
/// method needs a valid access token.
///
/// Lists of more than 100 mids or chats get `INVALID_LENGTH`; unknown message boxes, keys and
/// chats `NOT_FOUND`; unknown messages `MESSAGE_NOT_FOUND`; unsending someone else's message
/// `NOT_YOUR_MESSAGE`. Sends, unsends, reactions, read marks and group-key registrations are
/// recorded on the [`Account`]. `acquireEncryptedAccessToken` answers
/// `"3600\x1e<OBS token>"` ([`TokenStore::issue_obs_token`](crate::TokenStore::issue_obs_token)).
pub fn talk(account: &Account) -> ThriftService {
    let mut service = ThriftService::new().headers(HeaderRules::AUTHENTICATED);
    let profile = account.clone();
    service = service
        .method::<GetProfileArgs, _, _>(move |_, _| ready(Reply::Success(profile.profile())));
    let contacts = account.clone();
    service = service
        .method::<GetAllContactIdsArgs, _, _>(move |_, _| ready(contacts.get_all_contact_ids()));
    service = account_method!(service, account, GetContactsV2Args, get_contacts_v2);
    service = account_method!(service, account, GetAllChatMidsArgs, get_all_chat_mids);
    service = account_method!(service, account, GetChatsArgs, get_chats);
    service = account_method!(service, account, GetMessageBoxesArgs, get_message_boxes);
    service = account_method!(
        service,
        account,
        GetRecentMessagesV2Args,
        get_recent_messages
    );
    service = account_method!(
        service,
        account,
        GetPreviousMessagesV2WithRequestArgs,
        get_previous_messages
    );
    service = account_method!(service, account, SendMessageArgs, send_message);
    service = account_method!(service, account, UnsendMessageArgs, unsend_message);
    service = account_method!(service, account, ReactArgs, react);
    service = account_method!(service, account, CancelReactionArgs, cancel_reaction);
    service = account_method!(service, account, SendChatCheckedArgs, send_chat_checked);
    service = account_method!(
        service,
        account,
        GetMessageReadRangeArgs,
        get_message_read_range
    );
    service = account_method!(
        service,
        account,
        DetermineMediaMessageFlowArgs,
        determine_media_flow
    );
    let revision = account.clone();
    service = service.method::<GetLastOpRevisionArgs, _, _>(move |_, _| {
        ready(Reply::Success(revision.last_op_revision()))
    });
    let keys = account.clone();
    service = service
        .method::<GetE2EEPublicKeysArgs, _, _>(move |_, _| ready(keys.get_own_public_keys()));
    service = account_method!(service, account, GetE2EEPublicKeyArgs, get_public_key);
    service = account_method!(
        service,
        account,
        NegotiateE2EEPublicKeyArgs,
        negotiate_public_key
    );
    service = account_method!(
        service,
        account,
        GetLastE2EEPublicKeysArgs,
        get_last_public_keys
    );
    service = account_method!(
        service,
        account,
        GetE2EEGroupSharedKeyArgs,
        get_group_shared_key
    );
    service = account_method!(
        service,
        account,
        GetLastE2EEGroupSharedKeyArgs,
        get_last_group_shared_key
    );
    service = account_method!(
        service,
        account,
        RegisterE2EEGroupKeyArgs,
        register_group_key
    );
    service.method::<AcquireEncryptedAccessTokenArgs, _, _>(|_, request| {
        let token = request.tokens().issue_obs_token();
        ready(Reply::Success(format!("3600\u{1e}{token}")))
    })
}

/// SyncService for `Endpoint::Sync` over `account` (docs/src/prepare/line-protocol.md §5): the
/// operations of the log ([`Account::push_operation`], [`Account::deliver`]) after the
/// request's `lastRevision`, at most `count` with `hasMoreOps`; a full sync when that revision
/// is older than the log ([`Account::forget_operations_through`]). Without news the request
/// is held until an operation is queued or [`Account::set_sync_hold`] ends it with `410`.
/// Needs a valid access token.
pub fn sync(account: &Account) -> ThriftService {
    let account = account.clone();
    ThriftService::new()
        .headers(HeaderRules::AUTHENTICATED)
        .method_or_status::<SyncArgs, _, _>(move |args, _| {
            let account = account.clone();
            async move {
                account
                    .sync(args)
                    .await
                    .map(Reply::Success)
                    .ok_or(StatusCode::GONE)
            }
        })
}

/// AuthService `logoutV2` for `Endpoint::Auth` (docs/src/prepare/line-api.md §3.7): ends the
/// session of the request's access token
/// ([`TokenStore::logout`](crate::TokenStore::logout)).
pub fn logout_v2() -> ThriftService {
    ThriftService::new()
        .headers(HeaderRules::AUTHENTICATED)
        .method::<LogoutV2Args, _, _>(|_, request| ready(log_out(&request)))
}

/// AuthService `logoutZ` for `Endpoint::AuthRs`, the fallback of [`logout_v2`].
pub fn logout_z() -> ThriftService {
    ThriftService::new()
        .headers(HeaderRules::AUTHENTICATED)
        .method::<LogoutZArgs, _, _>(|_, request| ready(log_out(&request)))
}

fn log_out(request: &MockRequest) -> Reply<(), line_protocol::idl::TalkException> {
    if let Some(access) = request.access_token() {
        request.tokens().logout(access);
    }
    Reply::Void
}

/// ShopService for `Endpoint::Shop` (docs/src/prepare/line-api.md §4.11):
/// `getOwnedProductSummaries` pages [`fixtures::owned_products`] by the request's `offset` and
/// `limit`. An unknown shop, a negative offset or a limit below 1 answers `ShopException`
/// `ILLEGAL_ARGUMENT`. Needs an access token.
pub fn shop() -> ThriftService {
    ThriftService::new()
        .headers(HeaderRules::AUTHENTICATED)
        .method::<GetOwnedProductSummariesArgs, _, _>(|args, _| {
            let page = args
                .shop_id
                .as_deref()
                .and_then(fixtures::owned_products)
                .and_then(|products| {
                    let offset = usize::try_from(args.offset.unwrap_or(0)).ok()?;
                    let limit = usize::try_from(args.limit?).ok().filter(|&l| l > 0)?;
                    Some(fixtures::product_page(&products, offset, limit))
                });
            ready(match page {
                Some(page) => Reply::Success(page),
                None => Reply::Exception(ShopException {
                    code: Some(ShopErrorCode::ILLEGAL_ARGUMENT),
                    reason: Some("illegal argument".to_owned()),
                    parameter_map: Some(BTreeMap::new()),
                }),
            })
        })
}
