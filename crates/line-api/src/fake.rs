//! [`FakeLineApi`]: a scripted, in-memory implementation of [`AuthApi`], [`TalkApi`],
//! [`E2eeKeyApi`], [`ShopApi`] and [`ObsTokenSource`] for engine tests. Synthetic data only.
//!
//! Every method records an [`ApiCall`] and answers with the oldest outcome scripted for it in
//! [`Script`]. An unscripted call fails with [`ApiError::Transport`] naming the method, so a
//! missing script line shows up as a failure, never as invented data.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};

use async_trait::async_trait;
use line_core::{Chat, ChatId, Contact, MessageId, Mid, PredefinedReaction, Profile, Redacted};
use line_protocol::idl;
use line_protocol::transport::TransportError;

use crate::auth::{AuthApi, LoginCredentials, LoginProgress, Tokens};
use crate::e2ee::{E2eeKeyApi, GroupKeyRegistration};
use crate::error::ApiError;
use crate::obs::ObsTokenSource;
use crate::req_seq::ReqSeq;
use crate::shop::ShopApi;
use crate::talk::{ChatMids, MessageAnchor, TalkApi};

/// Scripted fake of the line-api traits. Clones share one script and one call log.
#[derive(Debug, Clone, Default)]
pub struct FakeLineApi {
    state: Arc<Mutex<State>>,
}

#[derive(Debug, Default)]
struct State {
    script: Script,
    calls: Vec<ApiCall>,
    next_attempt: u64,
    live_attempt: Option<u64>,
}

/// One scripted step of the fake login. [`FakeLineApi`] turns it into the matching
/// [`LoginProgress`].
#[derive(Debug, Clone)]
pub enum FakeLoginStep {
    /// [`LoginProgress::ShowQr`].
    ShowQr {
        /// The URL to show.
        url: Redacted<String>,
    },
    /// [`LoginProgress::Waiting`].
    Waiting,
    /// [`LoginProgress::ShowPin`].
    ShowPin {
        /// The PIN to show.
        pin: Redacted<String>,
    },
    /// [`LoginProgress::Persist`].
    Persist(Box<LoginCredentials>),
    /// [`LoginProgress::Done`].
    Done(Profile),
}

/// The login attempt of [`FakeLineApi`]. Only the newest attempt can continue.
#[derive(Debug)]
pub struct FakeLoginSession {
    attempt: u64,
}

/// Outcomes per method, oldest first. `login` serves both `begin_login` and `continue_login`.
#[derive(Debug, Default)]
#[allow(missing_docs)]
pub struct Script {
    pub login: VecDeque<Result<FakeLoginStep, ApiError>>,
    pub refresh: VecDeque<Result<Tokens, ApiError>>,
    pub report_refreshed_token: VecDeque<Result<(), ApiError>>,
    pub logout: VecDeque<Result<(), ApiError>>,
    pub get_profile: VecDeque<Result<Profile, ApiError>>,
    pub get_all_contact_ids: VecDeque<Result<Vec<Mid>, ApiError>>,
    pub get_contacts: VecDeque<Result<Vec<Contact>, ApiError>>,
    pub get_all_chat_mids: VecDeque<Result<ChatMids, ApiError>>,
    pub get_chats: VecDeque<Result<Vec<Chat>, ApiError>>,
    pub get_message_boxes: VecDeque<Result<idl::MessageBoxList, ApiError>>,
    pub get_recent_messages: VecDeque<Result<Vec<idl::Message>, ApiError>>,
    pub get_previous_messages: VecDeque<Result<Vec<idl::Message>, ApiError>>,
    pub send_message: VecDeque<Result<idl::Message, ApiError>>,
    pub unsend_message: VecDeque<Result<(), ApiError>>,
    pub react: VecDeque<Result<(), ApiError>>,
    pub cancel_reaction: VecDeque<Result<(), ApiError>>,
    pub send_chat_checked: VecDeque<Result<(), ApiError>>,
    pub get_read_ranges: VecDeque<Result<Vec<idl::TMessageReadRange>, ApiError>>,
    pub determine_media_flow: VecDeque<Result<idl::DetermineMediaMessageFlowResponse, ApiError>>,
    pub get_last_op_revision: VecDeque<Result<i64, ApiError>>,
    pub sync: VecDeque<Result<Option<idl::SyncResponse>, ApiError>>,
    pub get_own_public_keys: VecDeque<Result<Vec<idl::E2EEPublicKey>, ApiError>>,
    pub get_public_key: VecDeque<Result<idl::E2EEPublicKey, ApiError>>,
    pub negotiate_public_key: VecDeque<Result<idl::E2EENegotiationResult, ApiError>>,
    pub get_last_public_keys: VecDeque<Result<BTreeMap<Mid, idl::E2EEPublicKey>, ApiError>>,
    pub get_group_shared_key: VecDeque<Result<idl::E2EEGroupSharedKey, ApiError>>,
    pub get_last_group_shared_key: VecDeque<Result<idl::E2EEGroupSharedKey, ApiError>>,
    pub register_group_key: VecDeque<Result<idl::E2EEGroupSharedKey, ApiError>>,
    pub access_token: VecDeque<Result<Redacted<String>, ApiError>>,
    pub acquire_obs_token: VecDeque<Result<Redacted<String>, ApiError>>,
    pub owned_products: VecDeque<Result<idl::ProductSummaryList, ApiError>>,
}

/// A call the fake received, with its arguments.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs)]
pub enum ApiCall {
    BeginLogin {
        certificate: Option<Redacted<String>>,
    },
    ContinueLogin,
    Refresh {
        refresh_token: Redacted<String>,
    },
    ReportRefreshedToken {
        access_token: Redacted<String>,
    },
    Logout,
    GetProfile,
    GetAllContactIds,
    GetContacts {
        mids: Vec<Mid>,
    },
    GetAllChatMids,
    GetChats {
        chats: Vec<ChatId>,
    },
    GetMessageBoxes {
        request: idl::MessageBoxListRequest,
    },
    GetRecentMessages {
        chat: ChatId,
        count: u16,
    },
    GetPreviousMessages {
        chat: ChatId,
        before: MessageAnchor,
        count: u16,
    },
    SendMessage {
        seq: ReqSeq,
        message: Box<idl::Message>,
    },
    UnsendMessage {
        seq: ReqSeq,
        message: MessageId,
    },
    React {
        seq: ReqSeq,
        message: MessageId,
        reaction: PredefinedReaction,
    },
    CancelReaction {
        seq: ReqSeq,
        message: MessageId,
    },
    SendChatChecked {
        seq: ReqSeq,
        chat: ChatId,
        last: MessageId,
    },
    GetReadRanges {
        chats: Vec<ChatId>,
    },
    DetermineMediaFlow {
        chat: ChatId,
    },
    GetLastOpRevision,
    Sync {
        request: idl::SyncRequest,
    },
    GetOwnPublicKeys,
    GetPublicKey {
        mid: Mid,
        key_version: i32,
        key_id: i32,
    },
    NegotiatePublicKey {
        mid: Mid,
    },
    GetLastPublicKeys {
        chat: ChatId,
    },
    GetGroupSharedKey {
        chat: ChatId,
        key_version: i32,
        group_key_id: i32,
    },
    GetLastGroupSharedKey {
        chat: ChatId,
        key_version: i32,
    },
    RegisterGroupKey {
        registration: GroupKeyRegistration,
    },
    AccessToken,
    AcquireObsToken,
    GetOwnedProducts {
        shop: String,
        offset: i32,
        country: Option<String>,
    },
}

impl ApiCall {
    /// The trait method that was called (`"send_message"`).
    pub fn method(&self) -> &'static str {
        match self {
            ApiCall::BeginLogin { .. } => "begin_login",
            ApiCall::ContinueLogin => "continue_login",
            ApiCall::Refresh { .. } => "refresh",
            ApiCall::ReportRefreshedToken { .. } => "report_refreshed_token",
            ApiCall::Logout => "logout",
            ApiCall::GetProfile => "get_profile",
            ApiCall::GetAllContactIds => "get_all_contact_ids",
            ApiCall::GetContacts { .. } => "get_contacts",
            ApiCall::GetAllChatMids => "get_all_chat_mids",
            ApiCall::GetChats { .. } => "get_chats",
            ApiCall::GetMessageBoxes { .. } => "get_message_boxes",
            ApiCall::GetRecentMessages { .. } => "get_recent_messages",
            ApiCall::GetPreviousMessages { .. } => "get_previous_messages",
            ApiCall::SendMessage { .. } => "send_message",
            ApiCall::UnsendMessage { .. } => "unsend_message",
            ApiCall::React { .. } => "react",
            ApiCall::CancelReaction { .. } => "cancel_reaction",
            ApiCall::SendChatChecked { .. } => "send_chat_checked",
            ApiCall::GetReadRanges { .. } => "get_read_ranges",
            ApiCall::DetermineMediaFlow { .. } => "determine_media_flow",
            ApiCall::GetLastOpRevision => "get_last_op_revision",
            ApiCall::Sync { .. } => "sync",
            ApiCall::GetOwnPublicKeys => "get_own_public_keys",
            ApiCall::GetPublicKey { .. } => "get_public_key",
            ApiCall::NegotiatePublicKey { .. } => "negotiate_public_key",
            ApiCall::GetLastPublicKeys { .. } => "get_last_public_keys",
            ApiCall::GetGroupSharedKey { .. } => "get_group_shared_key",
            ApiCall::GetLastGroupSharedKey { .. } => "get_last_group_shared_key",
            ApiCall::RegisterGroupKey { .. } => "register_group_key",
            ApiCall::AccessToken => "access_token",
            ApiCall::AcquireObsToken => "acquire_obs_token",
            ApiCall::GetOwnedProducts { .. } => "get_owned_products",
        }
    }
}

impl FakeLineApi {
    /// An empty fake: every call fails until scripted.
    pub fn new() -> Self {
        Self::default()
    }

    /// Edits the script, for example
    /// `fake.script(|s| s.get_profile.push_back(Ok(profile)))`.
    pub fn script<R>(&self, edit: impl FnOnce(&mut Script) -> R) -> R {
        edit(&mut self.lock().script)
    }

    /// Scripts a full QR + PIN login: QR, PIN, credentials to persist, then `profile`.
    pub fn script_qr_pin_login(
        &self,
        url: Redacted<String>,
        pin: Redacted<String>,
        credentials: LoginCredentials,
        profile: Profile,
    ) {
        self.script(|script| {
            script.login.extend([
                Ok(FakeLoginStep::ShowQr { url }),
                Ok(FakeLoginStep::ShowPin { pin }),
                Ok(FakeLoginStep::Persist(Box::new(credentials))),
                Ok(FakeLoginStep::Done(profile)),
            ]);
        });
    }

    /// Scripts a login where the saved certificate skips the PIN: QR, credentials, `profile`.
    pub fn script_certificate_login(
        &self,
        url: Redacted<String>,
        credentials: LoginCredentials,
        profile: Profile,
    ) {
        self.script(|script| {
            script.login.extend([
                Ok(FakeLoginStep::ShowQr { url }),
                Ok(FakeLoginStep::Persist(Box::new(credentials))),
                Ok(FakeLoginStep::Done(profile)),
            ]);
        });
    }

    /// Every call so far, oldest first.
    pub fn calls(&self) -> Vec<ApiCall> {
        self.lock().calls.clone()
    }

    /// Every call so far, oldest first, clearing the log.
    pub fn take_calls(&self) -> Vec<ApiCall> {
        std::mem::take(&mut self.lock().calls)
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        // A test that panicked while holding the lock already failed; keep serving the rest.
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn answer<T>(
        &self,
        call: ApiCall,
        queue: impl FnOnce(&mut Script) -> &mut VecDeque<Result<T, ApiError>>,
    ) -> Result<T, ApiError> {
        let mut state = self.lock();
        let method = call.method();
        state.calls.push(call);
        queue(&mut state.script)
            .pop_front()
            .unwrap_or_else(|| Err(unscripted(method)))
    }

    /// Records `call` and turns the next scripted login step into progress. `continuing` is the
    /// attempt of the session passed to `continue_login`, `None` for `begin_login`.
    fn login_step(
        &self,
        call: ApiCall,
        continuing: Option<u64>,
    ) -> Result<LoginProgress<FakeLoginSession>, ApiError> {
        let mut state = self.lock();
        let method = call.method();
        state.calls.push(call);
        let attempt = match continuing {
            None => {
                state.next_attempt += 1;
                state.next_attempt
            }
            // A newer `begin_login` replaced this attempt, or it already ended.
            Some(attempt) if state.live_attempt != Some(attempt) => {
                return Err(ApiError::LoginExpired);
            }
            Some(attempt) => attempt,
        };
        state.live_attempt = Some(attempt);
        let step = state
            .script
            .login
            .pop_front()
            .unwrap_or_else(|| Err(unscripted(method)));
        let session = FakeLoginSession { attempt };
        let progress = match step {
            Ok(FakeLoginStep::ShowQr { url }) => LoginProgress::ShowQr { url, session },
            Ok(FakeLoginStep::Waiting) => LoginProgress::Waiting { session },
            Ok(FakeLoginStep::ShowPin { pin }) => LoginProgress::ShowPin { pin, session },
            Ok(FakeLoginStep::Persist(credentials)) => LoginProgress::Persist {
                credentials,
                session,
            },
            Ok(FakeLoginStep::Done(profile)) => {
                state.live_attempt = None;
                LoginProgress::Done { profile }
            }
            Err(error) => {
                state.live_attempt = None;
                return Err(error);
            }
        };
        Ok(progress)
    }
}

fn unscripted(method: &str) -> ApiError {
    ApiError::Transport(TransportError::Connection(format!(
        "FakeLineApi: nothing scripted for {method}"
    )))
}

#[async_trait]
impl AuthApi for FakeLineApi {
    type LoginSession = FakeLoginSession;

    async fn begin_login(
        &self,
        certificate: Option<Redacted<String>>,
    ) -> Result<LoginProgress<FakeLoginSession>, ApiError> {
        self.login_step(ApiCall::BeginLogin { certificate }, None)
    }

    async fn continue_login(
        &self,
        session: FakeLoginSession,
    ) -> Result<LoginProgress<FakeLoginSession>, ApiError> {
        self.login_step(ApiCall::ContinueLogin, Some(session.attempt))
    }

    async fn refresh(&self, refresh_token: &Redacted<String>) -> Result<Tokens, ApiError> {
        let call = ApiCall::Refresh {
            refresh_token: refresh_token.clone(),
        };
        self.answer(call, |s| &mut s.refresh)
    }

    async fn report_refreshed_token(
        &self,
        access_token: &Redacted<String>,
    ) -> Result<(), ApiError> {
        let call = ApiCall::ReportRefreshedToken {
            access_token: access_token.clone(),
        };
        self.answer(call, |s| &mut s.report_refreshed_token)
    }

    async fn logout(&self) -> Result<(), ApiError> {
        self.answer(ApiCall::Logout, |s| &mut s.logout)
    }
}

#[async_trait]
impl TalkApi for FakeLineApi {
    async fn get_profile(&self) -> Result<Profile, ApiError> {
        self.answer(ApiCall::GetProfile, |s| &mut s.get_profile)
    }

    async fn get_all_contact_ids(&self) -> Result<Vec<Mid>, ApiError> {
        self.answer(ApiCall::GetAllContactIds, |s| &mut s.get_all_contact_ids)
    }

    async fn get_contacts(&self, mids: &[Mid]) -> Result<Vec<Contact>, ApiError> {
        let call = ApiCall::GetContacts {
            mids: mids.to_vec(),
        };
        self.answer(call, |s| &mut s.get_contacts)
    }

    async fn get_all_chat_mids(&self) -> Result<ChatMids, ApiError> {
        self.answer(ApiCall::GetAllChatMids, |s| &mut s.get_all_chat_mids)
    }

    async fn get_chats(&self, chats: &[ChatId]) -> Result<Vec<Chat>, ApiError> {
        let call = ApiCall::GetChats {
            chats: chats.to_vec(),
        };
        self.answer(call, |s| &mut s.get_chats)
    }

    async fn get_message_boxes(
        &self,
        request: idl::MessageBoxListRequest,
    ) -> Result<idl::MessageBoxList, ApiError> {
        let call = ApiCall::GetMessageBoxes { request };
        self.answer(call, |s| &mut s.get_message_boxes)
    }

    async fn get_recent_messages(
        &self,
        chat: &ChatId,
        count: u16,
    ) -> Result<Vec<idl::Message>, ApiError> {
        let call = ApiCall::GetRecentMessages {
            chat: chat.clone(),
            count,
        };
        self.answer(call, |s| &mut s.get_recent_messages)
    }

    async fn get_previous_messages(
        &self,
        chat: &ChatId,
        before: MessageAnchor,
        count: u16,
    ) -> Result<Vec<idl::Message>, ApiError> {
        let call = ApiCall::GetPreviousMessages {
            chat: chat.clone(),
            before,
            count,
        };
        self.answer(call, |s| &mut s.get_previous_messages)
    }

    async fn send_message(
        &self,
        seq: ReqSeq,
        message: idl::Message,
    ) -> Result<idl::Message, ApiError> {
        let call = ApiCall::SendMessage {
            seq,
            message: Box::new(message),
        };
        self.answer(call, |s| &mut s.send_message)
    }

    async fn unsend_message(&self, seq: ReqSeq, message: MessageId) -> Result<(), ApiError> {
        let call = ApiCall::UnsendMessage { seq, message };
        self.answer(call, |s| &mut s.unsend_message)
    }

    async fn react(
        &self,
        seq: ReqSeq,
        message: MessageId,
        reaction: PredefinedReaction,
    ) -> Result<(), ApiError> {
        let call = ApiCall::React {
            seq,
            message,
            reaction,
        };
        self.answer(call, |s| &mut s.react)
    }

    async fn cancel_reaction(&self, seq: ReqSeq, message: MessageId) -> Result<(), ApiError> {
        let call = ApiCall::CancelReaction { seq, message };
        self.answer(call, |s| &mut s.cancel_reaction)
    }

    async fn send_chat_checked(
        &self,
        seq: ReqSeq,
        chat: &ChatId,
        last: MessageId,
    ) -> Result<(), ApiError> {
        let call = ApiCall::SendChatChecked {
            seq,
            chat: chat.clone(),
            last,
        };
        self.answer(call, |s| &mut s.send_chat_checked)
    }

    async fn get_read_ranges(
        &self,
        chats: &[ChatId],
    ) -> Result<Vec<idl::TMessageReadRange>, ApiError> {
        let call = ApiCall::GetReadRanges {
            chats: chats.to_vec(),
        };
        self.answer(call, |s| &mut s.get_read_ranges)
    }

    async fn determine_media_flow(
        &self,
        chat: &ChatId,
    ) -> Result<idl::DetermineMediaMessageFlowResponse, ApiError> {
        let call = ApiCall::DetermineMediaFlow { chat: chat.clone() };
        self.answer(call, |s| &mut s.determine_media_flow)
    }

    async fn get_last_op_revision(&self) -> Result<i64, ApiError> {
        self.answer(ApiCall::GetLastOpRevision, |s| &mut s.get_last_op_revision)
    }

    async fn sync(&self, request: idl::SyncRequest) -> Result<Option<idl::SyncResponse>, ApiError> {
        self.answer(ApiCall::Sync { request }, |s| &mut s.sync)
    }
}

#[async_trait]
impl E2eeKeyApi for FakeLineApi {
    async fn get_own_public_keys(&self) -> Result<Vec<idl::E2EEPublicKey>, ApiError> {
        self.answer(ApiCall::GetOwnPublicKeys, |s| &mut s.get_own_public_keys)
    }

    async fn get_public_key(
        &self,
        mid: &Mid,
        key_version: i32,
        key_id: i32,
    ) -> Result<idl::E2EEPublicKey, ApiError> {
        let call = ApiCall::GetPublicKey {
            mid: mid.clone(),
            key_version,
            key_id,
        };
        self.answer(call, |s| &mut s.get_public_key)
    }

    async fn negotiate_public_key(
        &self,
        mid: &Mid,
    ) -> Result<idl::E2EENegotiationResult, ApiError> {
        let call = ApiCall::NegotiatePublicKey { mid: mid.clone() };
        self.answer(call, |s| &mut s.negotiate_public_key)
    }

    async fn get_last_public_keys(
        &self,
        chat: &ChatId,
    ) -> Result<BTreeMap<Mid, idl::E2EEPublicKey>, ApiError> {
        let call = ApiCall::GetLastPublicKeys { chat: chat.clone() };
        self.answer(call, |s| &mut s.get_last_public_keys)
    }

    async fn get_group_shared_key(
        &self,
        chat: &ChatId,
        key_version: i32,
        group_key_id: i32,
    ) -> Result<idl::E2EEGroupSharedKey, ApiError> {
        let call = ApiCall::GetGroupSharedKey {
            chat: chat.clone(),
            key_version,
            group_key_id,
        };
        self.answer(call, |s| &mut s.get_group_shared_key)
    }

    async fn get_last_group_shared_key(
        &self,
        chat: &ChatId,
        key_version: i32,
    ) -> Result<idl::E2EEGroupSharedKey, ApiError> {
        let call = ApiCall::GetLastGroupSharedKey {
            chat: chat.clone(),
            key_version,
        };
        self.answer(call, |s| &mut s.get_last_group_shared_key)
    }

    async fn register_group_key(
        &self,
        registration: GroupKeyRegistration,
    ) -> Result<idl::E2EEGroupSharedKey, ApiError> {
        let call = ApiCall::RegisterGroupKey { registration };
        self.answer(call, |s| &mut s.register_group_key)
    }
}

#[async_trait]
impl ObsTokenSource for FakeLineApi {
    async fn access_token(&self) -> Result<Redacted<String>, ApiError> {
        self.answer(ApiCall::AccessToken, |s| &mut s.access_token)
    }

    async fn acquire_obs_token(&self) -> Result<Redacted<String>, ApiError> {
        self.answer(ApiCall::AcquireObsToken, |s| &mut s.acquire_obs_token)
    }
}

#[async_trait]
impl ShopApi for FakeLineApi {
    async fn get_owned_products(
        &self,
        shop: &str,
        offset: i32,
        country: Option<&str>,
    ) -> Result<idl::ProductSummaryList, ApiError> {
        let call = ApiCall::GetOwnedProducts {
            shop: shop.to_owned(),
            offset,
            country: country.map(str::to_owned),
        };
        self.answer(call, |s| &mut s.owned_products)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn unscripted_calls_fail_and_are_recorded() {
        let fake = FakeLineApi::new();
        let error = fake.get_last_op_revision().await.unwrap_err();
        assert!(
            matches!(&error, ApiError::Transport(TransportError::Connection(message))
            if message.contains("get_last_op_revision"))
        );
        fake.script(|s| s.get_last_op_revision.push_back(Ok(42)));
        assert_eq!(fake.get_last_op_revision().await, Ok(42));
        assert_eq!(
            fake.take_calls(),
            [ApiCall::GetLastOpRevision, ApiCall::GetLastOpRevision]
        );
        assert!(fake.calls().is_empty());
    }

    #[tokio::test]
    async fn a_new_login_supersedes_the_old_attempt() {
        let fake = FakeLineApi::new();
        let qr = || {
            Ok(FakeLoginStep::ShowQr {
                url: Redacted::new("https://example.invalid/qr".into()),
            })
        };
        fake.script(|s| s.login.extend([qr(), qr()]));
        let Ok(LoginProgress::ShowQr { session: old, .. }) = fake.begin_login(None).await else {
            panic!("expected a QR code");
        };
        let Ok(LoginProgress::ShowQr { .. }) = fake.begin_login(None).await else {
            panic!("expected a QR code");
        };
        assert_eq!(
            fake.continue_login(old).await.unwrap_err(),
            ApiError::LoginExpired
        );
    }

    #[tokio::test]
    async fn a_failed_step_ends_the_attempt() {
        let fake = FakeLineApi::new();
        fake.script(|s| {
            s.login.extend([
                Ok(FakeLoginStep::ShowQr {
                    url: Redacted::new("https://example.invalid/qr".into()),
                }),
                Ok(FakeLoginStep::Waiting),
                Err(ApiError::LoginExpired),
            ]);
        });
        let Ok(LoginProgress::ShowQr { session, .. }) = fake.begin_login(None).await else {
            panic!("expected a QR code");
        };
        let Ok(LoginProgress::Waiting { session }) = fake.continue_login(session).await else {
            panic!("expected waiting");
        };
        assert_eq!(
            fake.continue_login(session).await.unwrap_err(),
            ApiError::LoginExpired
        );
        assert!(fake.script(|s| s.login.is_empty()));
    }
}
