//! The engine's QR + PIN login (`line-api.md` §3.2): the steps as `AppEvent::LoginStep`,
//! the credentials into the keyring before the login continues, and the session's runtime
//! once LINE hands over the profile. Never retried automatically (AGENTS.md hard rule 5).

use std::sync::Arc;

use line_api::{AuthApi as _, LoginCredentials, LoginProgress};
use line_core::{
    AppError, AppEvent, DeviceKind, KeyringState, LoginFailure, LoginStep, Profile, Redacted,
    SessionState,
};
use line_protocol::e2ee::KeyChain;
use line_protocol::identity::IdentityProfile;
use tracing::{error, info, warn};

use super::runtime::{ChainSource, Client};
use super::{Engine, client, identity};
use crate::e2ee::encode_keychain;
use crate::secret::{
    AccountId, SecretError, SecretKind, SecretStore, SessionPayload, SessionTokens, delete_account,
};
use crate::store::{AccountRepo as _, DbKey, SqlStore};

/// Whether a login may start in `session`.
fn may_log_in(session: &SessionState) -> Result<(), AppError> {
    match session {
        SessionState::LoggingIn | SessionState::LoggedIn { .. } => Err(AppError::LoginState),
        // The daemon stops talking to LINE until the client is updated.
        SessionState::UpgradeRequired => Err(AppError::UpgradeRequired),
        SessionState::LoggedOut | SessionState::Kicked { .. } => Ok(()),
    }
}

/// What a keyring failure while storing credentials means for the login.
fn secret_failure(error: SecretError) -> LoginFailure {
    match error {
        SecretError::NoProvider => LoginFailure::NoSecretService,
        SecretError::Locked | SecretError::Dismissed => LoginFailure::KeyringLocked,
        SecretError::Backend(_) => {
            error!(%error, "storing the credentials failed");
            LoginFailure::Network
        }
    }
}

impl Engine {
    /// `Backend::start_login`.
    pub(super) async fn begin_login(&self) -> Result<(), AppError> {
        let inner = &self.inner;
        match inner.config.secrets.state().await {
            KeyringState::NoSecretService => return Err(AppError::NoSecretService),
            KeyringState::NeedsUnlock => return Err(AppError::KeyringLocked),
            KeyringState::Ready => {}
        }
        self.keyring_ready().await;
        let settings = {
            let state = inner.state();
            may_log_in(&state.session)?;
            state.settings.clone()
        };
        let device = settings.device;
        let profile = identity(device, &inner.config.device_names, &settings);
        // The certificate skips the PIN, but only for the device type it was issued to.
        let certificate = inner
            .slot
            .lock()
            .await
            .payload
            .as_ref()
            .filter(|payload| payload.device == device)
            .and_then(|payload| payload.certificate.clone());
        let client = client(&inner.config, &inner.slot, &profile)?;
        let attempt = {
            let mut state = inner.state();
            may_log_in(&state.session)?;
            state.session = SessionState::LoggingIn;
            state.login = None;
            state.login_attempt += 1;
            self.emit(AppEvent::Session(SessionState::LoggingIn));
            state.login_attempt
        };
        let task =
            tokio::spawn(
                self.clone()
                    .run_login(attempt, client, profile, device, certificate),
            );
        inner.state().login_task = Some(task.abort_handle());
        Ok(())
    }

    /// `Backend::cancel_login`. A cancelled login keeps no tokens.
    pub(super) async fn abort_login(&self) -> Result<(), AppError> {
        let inner = &self.inner;
        let task = {
            let mut state = inner.state();
            if state.session != SessionState::LoggingIn {
                return Err(AppError::LoginState);
            }
            state.login_attempt += 1;
            state.login = None;
            state.session = SessionState::LoggedOut;
            self.emit(AppEvent::LoginStep(LoginStep::Error(
                LoginFailure::Cancelled,
            )));
            self.emit(AppEvent::Session(SessionState::LoggedOut));
            state.login_task.take()
        };
        if let Some(task) = task {
            task.abort();
        }
        let _lifecycle = inner.lifecycle.lock().await;
        inner
            .slot
            .lock()
            .await
            .clear_tokens(&inner.config.secrets)
            .await;
        Ok(())
    }

    /// Whether `attempt` is the running login.
    fn current(&self, attempt: u64) -> bool {
        let state = self.inner.state();
        state.login_attempt == attempt && state.session == SessionState::LoggingIn
    }

    /// Publishes a step of `attempt` if it is still the running login.
    fn login_step(&self, attempt: u64, step: LoginStep) -> bool {
        let mut state = self.inner.state();
        if state.login_attempt != attempt || state.session != SessionState::LoggingIn {
            return false;
        }
        state.login = Some(step.clone());
        self.emit(AppEvent::LoginStep(step));
        true
    }

    /// Ends `attempt` with `failure` if it is still the running login.
    fn fail_login(&self, attempt: u64, failure: LoginFailure) {
        let mut state = self.inner.state();
        if state.login_attempt != attempt || state.session != SessionState::LoggingIn {
            return;
        }
        state.login_task = None;
        state.login = None;
        // A must-upgrade answer stops the session for good (`line-api.md` §1.1.1).
        state.session = if failure == LoginFailure::UpgradeRequired {
            SessionState::UpgradeRequired
        } else {
            SessionState::LoggedOut
        };
        self.emit(AppEvent::LoginStep(LoginStep::Error(failure)));
        self.emit(AppEvent::Session(state.session.clone()));
    }

    /// The login task of `attempt`.
    async fn run_login(
        self,
        attempt: u64,
        client: Arc<Client>,
        profile: IdentityProfile,
        device: DeviceKind,
        certificate: Option<Redacted<String>>,
    ) {
        let mut chain = None;
        let mut persisted = false;
        let mut step = client.begin_login(certificate).await;
        loop {
            step = match step {
                Ok(LoginProgress::ShowQr { url, session }) => {
                    if !self.login_step(attempt, LoginStep::Qr { url }) {
                        return;
                    }
                    client.continue_login(session).await
                }
                Ok(LoginProgress::Waiting { session }) => {
                    if !self.current(attempt) {
                        return;
                    }
                    client.continue_login(session).await
                }
                Ok(LoginProgress::ShowPin { pin, session }) => {
                    if !self.login_step(attempt, LoginStep::Pin { pin }) {
                        return;
                    }
                    client.continue_login(session).await
                }
                Ok(LoginProgress::Persist {
                    credentials,
                    session,
                }) => {
                    if let Err(failure) = self.persist(attempt, device, &credentials).await {
                        self.fail_login(attempt, failure);
                        return;
                    }
                    persisted = true;
                    chain = credentials.key_chain;
                    client.continue_login(session).await
                }
                Ok(LoginProgress::Done { profile: me }) => {
                    self.finish_login(attempt, me, client, &profile, chain)
                        .await;
                    return;
                }
                Err(error) => {
                    info!(%error, "the login failed");
                    if persisted {
                        let inner = &self.inner;
                        inner
                            .slot
                            .lock()
                            .await
                            .clear_tokens(&inner.config.secrets)
                            .await;
                    }
                    self.fail_login(attempt, error.login_failure());
                    return;
                }
            };
        }
    }

    /// Stores what the login issued, before the login continues (`line-api.md` §3.2 step
    /// 11): the account (a new one when the database belongs to another LINE account), the
    /// `session` item and the `e2ee-self` item.
    async fn persist(
        &self,
        attempt: u64,
        device: DeviceKind,
        credentials: &LoginCredentials,
    ) -> Result<(), LoginFailure> {
        let inner = &self.inner;
        let secrets = &inner.config.secrets;
        let _lifecycle = inner.lifecycle.lock().await;
        if !self.current(attempt) {
            return Err(LoginFailure::Cancelled);
        }
        let mut slot = inner.slot.lock().await;
        let open = inner.state().store.clone();
        let reuse = match (&open, slot.account) {
            (Some(store), Some(_)) => match store.profile().await {
                Ok(profile) => profile.is_none_or(|profile| profile.mid == credentials.mid),
                Err(error) => {
                    error!(%error, "reading the stored profile failed");
                    return Err(LoginFailure::Network);
                }
            },
            _ => false,
        };
        let account = match slot.account.filter(|_| reuse) {
            Some(account) => account,
            None => {
                // Another LINE account, or no usable database: the local account is replaced.
                let removed = match open {
                    Some(store) => {
                        inner.state().store = None;
                        store.destroy().await
                    }
                    None => SqlStore::remove_files(&inner.config.db_path()),
                };
                if let Err(error) = removed {
                    error!(%error, "deleting the old database failed");
                    return Err(LoginFailure::Network);
                }
                slot.payload = None;
                if let Some(old) = slot.account.take() {
                    delete_account(secrets, &old)
                        .await
                        .map_err(secret_failure)?;
                }
                let account = AccountId::new_random();
                let key = DbKey::load_or_create(secrets, &account)
                    .await
                    .map_err(secret_failure)?;
                slot.account = Some(account);
                let store = SqlStore::open(&inner.config.db_path(), &key, &account)
                    .await
                    .map_err(|error| {
                        error!(%error, "creating the database failed");
                        LoginFailure::Network
                    })?;
                let settings = inner.state().settings.clone();
                if let Err(error) = store.set_settings(settings).await {
                    warn!(%error, "storing the settings failed");
                }
                inner.state().store = Some(store);
                account
            }
        };
        let tokens = SessionTokens::from_login(&credentials.tokens);
        if tokens.is_none() {
            warn!("the login issued no refresh token; the session ends with the daemon");
        }
        slot.payload = Some(SessionPayload {
            device,
            mid: credentials.mid.clone(),
            certificate: Some(credentials.certificate.clone()),
            tokens,
        });
        slot.store(secrets).await.map_err(secret_failure)?;
        let keys = match &credentials.key_chain {
            Some(chain) => {
                secrets
                    .put(&account, SecretKind::E2eeSelf, encode_keychain(chain))
                    .await
            }
            None => secrets.delete(&account, SecretKind::E2eeSelf).await,
        };
        keys.map_err(secret_failure)
    }

    /// `attempt` logged in as `me`: stores the profile, starts the session's runtime and
    /// publishes `Done` and `LoggedIn`.
    async fn finish_login(
        &self,
        attempt: u64,
        me: Profile,
        client: Arc<Client>,
        profile: &IdentityProfile,
        chain: Option<KeyChain>,
    ) {
        let inner = &self.inner;
        let _lifecycle = inner.lifecycle.lock().await;
        if !self.current(attempt) {
            client.end_session();
            return;
        }
        let store = inner.state().store.clone();
        let account = inner.slot.lock().await.account;
        let (Some(store), Some(account)) = (store, account) else {
            client.end_session();
            self.fail_login(attempt, LoginFailure::Network);
            return;
        };
        if let Err(error) = store.set_profile(me.clone()).await {
            error!(%error, "storing the profile failed");
            client.end_session();
            self.fail_login(attempt, LoginFailure::Network);
            return;
        }
        if let Err(error) = inner
            .config
            .secrets
            .set_display_name(&account, &me.display_name)
            .await
        {
            warn!(%error, "relabelling the keyring items failed");
        }
        let started = self
            .start_runtime(
                me.mid.clone(),
                client.clone(),
                profile,
                ChainSource::Handed(chain),
                store,
                account,
            )
            .await;
        let Some((runtime, launch)) = started else {
            client.end_session();
            inner
                .slot
                .lock()
                .await
                .clear_tokens(&inner.config.secrets)
                .await;
            self.fail_login(attempt, LoginFailure::Network);
            return;
        };
        let published = {
            let mut state = inner.state();
            let current =
                state.login_attempt == attempt && state.session == SessionState::LoggingIn;
            if current {
                state.runtime = Some(runtime.clone());
                state.login_task = None;
                state.login = None;
                state.session = SessionState::LoggedIn { me: me.clone() };
                self.emit(AppEvent::LoginStep(LoginStep::Done { me: me.clone() }));
                self.emit(AppEvent::Session(SessionState::LoggedIn { me }));
            }
            current
        };
        if !published {
            runtime.stop().await;
            return;
        }
        info!("logged in");
        runtime.launch(launch, Arc::downgrade(inner));
        runtime.picker.refresh();
    }
}
