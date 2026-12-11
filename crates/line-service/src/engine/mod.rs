//! [`Engine`]: the real [`Backend`]. It composes the M3 parts (login, keyring, SQLCipher
//! store, sync loop, key store, send queue, media, history, picker) into the daemon's
//! engine.
//!
//! - **Account.** One local account: the first `db-key` item in the keyring. Its database
//!   lives at `data_dir/line4linux.db`; its `session` item ([`SessionPayload`]) holds the
//!   device type, the certificate and the tokens. With tokens and a stored profile the
//!   session resumes at start (or once the keyring is unlocked).
//! - **Login** ([`login`]): QR + PIN through `LineClient`; the credentials go to the keyring
//!   before the login continues; a login as another LINE account replaces the local one.
//! - **Session end.** A logout by LINE or a must-upgrade answer, seen by the sync loop, the
//!   proactive refresh, a command or the picker, ends the session ([`Engine::end_session`]):
//!   the runtime stops, the tokens are forgotten, the certificate and the database stay.
//!
//! Contract: `docs/src/architecture/service.md` ("Engine").

mod handler;
mod login;
mod runtime;
mod sink;

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use line_api::{AuthApi as _, ReqSeq, TalkApi as _};
use line_core::{
    AppError, AppEvent, Chat, ChatId, ChatKind, ChatListEntry, ClientMsgId, Contact, DaemonState,
    DomainEvent, HistoryPage, HistoryRequest, KeyringState, LoginStep, MediaFile, MediaRequest,
    MessageId, Mid, Outgoing, PickerCatalog, PlaintextConsent, PredefinedReaction, ReactionKind,
    ReadMarker, SearchHit, SearchQuery, SessionState, Settings, Snapshot, SyncState, Timestamp,
};
use line_protocol::identity::{DeviceNames, IdentityProfile};
use tokio::sync::broadcast;
use tokio::task::AbortHandle;
use tracing::{debug, error, info, warn};

use crate::backend::{Backend, EVENT_CHANNEL_CAPACITY, validate_settings};
use crate::secret::{
    AccountId, KeyringSecretStore, SecretKind, SecretStore, SessionPayload, delete_account,
};
use crate::store::{
    AccountRepo, ChatRepo, ContactRepo, DB_FILE_NAME, DbKey, MessageRepo, OutboxRepo, SqlStore,
    StoreReqSeq,
};
use runtime::{ChainSource, Client, Launch, Runtime, RuntimeParts, SessionEnd};
use sink::{KeyringSessionSink, Slot};

/// Where LINE is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Network {
    /// LINE's servers (LEGY, OBS and the CDN hosts), trusting the system roots.
    Line,
    /// One `host:port` serving LEGY, OBS and the CDN, trusting only `ca_pem` (the tests'
    /// `mocked-server`).
    Custom {
        /// `host:port`.
        host: String,
        /// The PEM certificate(s) to trust.
        ca_pem: String,
    },
}

/// What the engine needs from the daemon.
#[derive(Debug, Clone)]
pub struct EngineConfig {
    /// `$XDG_DATA_HOME/line4linux`; the database is `data_dir/`[`DB_FILE_NAME`].
    pub data_dir: PathBuf,
    /// `$XDG_CACHE_HOME/line4linux`: the media cache.
    pub cache_dir: PathBuf,
    /// Where LINE is.
    pub network: Network,
    /// The Secret Service.
    pub secrets: KeyringSecretStore,
    /// This machine's names, sent at login.
    pub device_names: DeviceNames,
}

impl EngineConfig {
    /// The daemon's configuration: LINE's servers, the session bus's Secret Service and
    /// the detected machine names.
    pub fn new(data_dir: PathBuf, cache_dir: PathBuf) -> Self {
        EngineConfig {
            data_dir,
            cache_dir,
            network: Network::Line,
            secrets: KeyringSecretStore::new(),
            device_names: DeviceNames::detect(),
        }
    }

    fn db_path(&self) -> PathBuf {
        self.data_dir.join(DB_FILE_NAME)
    }
}

/// The engine. Clones share it. See the module docs and `docs/src/architecture/service.md`.
#[derive(Clone)]
pub struct Engine {
    inner: Arc<Inner>,
}

pub(crate) struct Inner {
    config: EngineConfig,
    events: broadcast::Sender<AppEvent>,
    slot: Slot,
    /// Serializes login finish, session end, logout, keyring-ready and shutdown.
    lifecycle: tokio::sync::Mutex<()>,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    session: SessionState,
    sync: SyncState,
    login: Option<LoginStep>,
    login_attempt: u64,
    login_task: Option<AbortHandle>,
    /// In memory until a database is open, then read from and written to it.
    settings: Settings,
    store: Option<SqlStore>,
    runtime: Option<Arc<Runtime>>,
    /// Ids of runtimes, so a late end of an old session is ignored.
    next_runtime: u64,
    /// The keyring was ready once and the account loaded.
    keyring_loaded: bool,
}

impl Inner {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn now() -> Timestamp {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));
    Timestamp::from_millis(millis)
}

impl Engine {
    /// Starts the engine. It never fails: problems are logged and shown as state. With a
    /// ready keyring the account is loaded (and its session resumed) now; otherwise once the
    /// keyring is unlocked.
    pub async fn start(config: EngineConfig) -> Engine {
        let engine = Engine {
            inner: Arc::new(Inner {
                config,
                events: broadcast::channel(EVENT_CHANNEL_CAPACITY).0,
                slot: Slot::default(),
                lifecycle: tokio::sync::Mutex::new(()),
                state: Mutex::new(State::default()),
            }),
        };
        match engine.inner.config.secrets.state().await {
            KeyringState::Ready => {
                let _lifecycle = engine.inner.lifecycle.lock().await;
                engine.load_account().await;
            }
            _ => {
                let weak = Arc::downgrade(&engine.inner);
                let secrets = engine.inner.config.secrets.clone();
                tokio::spawn(async move {
                    match secrets.wait_unlocked().await {
                        Ok(()) => {
                            if let Some(inner) = weak.upgrade() {
                                Engine { inner }.keyring_ready().await;
                            }
                        }
                        Err(error) => debug!(%error, "not waiting for the keyring"),
                    }
                });
            }
        }
        engine
    }

    /// Stops the login and the session's tasks and closes the database. Call before exit.
    pub async fn shutdown(&self) {
        let _lifecycle = self.inner.lifecycle.lock().await;
        let (task, runtime, store) = {
            let mut state = self.inner.state();
            (
                state.login_task.take(),
                state.runtime.take(),
                state.store.take(),
            )
        };
        if let Some(task) = task {
            task.abort();
        }
        if let Some(runtime) = runtime {
            runtime.stop().await;
        }
        if let Some(store) = store {
            store.close().await;
        }
    }

    fn emit(&self, event: AppEvent) {
        // No subscriber is not an error: events are also reflected in the next snapshot.
        let _ = self.inner.events.send(event);
    }

    fn require_runtime(&self) -> Result<Arc<Runtime>, AppError> {
        let state = self.inner.state();
        match (&state.session, &state.runtime) {
            (SessionState::LoggedIn { .. }, Some(runtime)) => Ok(runtime.clone()),
            _ => Err(AppError::NotLoggedIn),
        }
    }

    /// Loads the local account: settings, the session item, and the session when it can
    /// resume. Runs under `lifecycle`; marks the keyring loaded.
    async fn load_account(&self) {
        let inner = &self.inner;
        let secrets = &inner.config.secrets;
        inner.state().keyring_loaded = true;
        let accounts = match secrets.accounts(SecretKind::DbKey).await {
            Ok(accounts) => accounts,
            Err(error) => {
                warn!(%error, "listing the keyring accounts failed");
                return;
            }
        };
        let Some(&account) = accounts.first() else {
            return;
        };
        if accounts.len() > 1 {
            warn!(
                count = accounts.len(),
                "several local accounts in the keyring; using the first"
            );
        }
        let mut slot = inner.slot.lock().await;
        slot.account = Some(account);
        slot.payload = match secrets.get(&account, SecretKind::Session).await {
            Ok(Some(secret)) => match SessionPayload::decode(&secret) {
                Ok(payload) => Some(payload),
                Err(error) => {
                    warn!(%error, "ignoring the session item");
                    None
                }
            },
            Ok(None) => None,
            Err(error) => {
                warn!(%error, "reading the session item failed");
                None
            }
        };
        let key = match DbKey::load_or_create(secrets, &account).await {
            Ok(key) => key,
            Err(error) => {
                error!(%error, "reading the database key failed");
                return;
            }
        };
        let store = match SqlStore::open(&inner.config.db_path(), &key, &account).await {
            Ok(store) => store,
            Err(error) => {
                error!(%error, "opening the database failed");
                return;
            }
        };
        match store.settings().await {
            Ok(settings) => inner.state().settings = settings,
            Err(error) => warn!(%error, "reading the settings failed"),
        }
        inner.state().store = Some(store.clone());
        let Some(payload) = slot.payload.clone() else {
            return;
        };
        drop(slot);
        let profile = match store.profile().await {
            Ok(Some(profile)) => profile,
            Ok(None) => return,
            Err(error) => {
                warn!(%error, "reading the profile failed");
                return;
            }
        };
        if let Some((runtime, launch)) = self
            .resume_runtime(&payload, store, account, &profile)
            .await
        {
            info!("resumed the stored session");
            {
                let mut state = inner.state();
                state.runtime = Some(runtime.clone());
                state.session = SessionState::LoggedIn { me: profile };
            }
            runtime.launch(launch, Arc::downgrade(inner));
        }
    }

    /// The keyring became ready (watcher, `unlock_keyring`, `start_login`): loads the
    /// account once and reports `Keyring(Ready)` and a resumed session. `true` when it
    /// reported.
    async fn keyring_ready(&self) -> bool {
        let _lifecycle = self.inner.lifecycle.lock().await;
        if self.inner.state().keyring_loaded {
            return false;
        }
        self.load_account().await;
        self.emit(AppEvent::Keyring(KeyringState::Ready));
        let session = self.inner.state().session.clone();
        if matches!(session, SessionState::LoggedIn { .. }) {
            self.emit(AppEvent::Session(session));
        }
        true
    }

    /// Ends session `id` the way LINE ended it: the runtime stops, the tokens are forgotten
    /// (the certificate stays), and the session becomes `Kicked` or `UpgradeRequired`. The
    /// database stays open.
    pub(crate) async fn end_session(&self, id: u64, end: SessionEnd) {
        let inner = &self.inner;
        let _lifecycle = inner.lifecycle.lock().await;
        let runtime = {
            let mut state = inner.state();
            if state
                .runtime
                .as_ref()
                .is_none_or(|runtime| runtime.id != id)
            {
                return;
            }
            state.runtime.take()
        };
        let Some(runtime) = runtime else {
            return;
        };
        runtime.stop().await;
        inner
            .slot
            .lock()
            .await
            .clear_tokens(&inner.config.secrets)
            .await;
        let session = match end {
            SessionEnd::Kicked(reason) => SessionState::Kicked { reason },
            SessionEnd::UpgradeRequired => SessionState::UpgradeRequired,
        };
        info!(?session, "the session ended");
        {
            let mut state = inner.state();
            state.session = session.clone();
            state.sync = SyncState::Idle;
        }
        self.emit(AppEvent::Session(session));
        self.emit(AppEvent::Sync(SyncState::Idle));
    }

    async fn emit_row(&self, runtime: &Runtime, chat: &ChatId) -> Result<(), AppError> {
        if let Some(entry) = runtime.store.list_entry(chat).await? {
            self.emit(AppEvent::ChatListUpdated(entry));
        }
        Ok(())
    }

    async fn chat_known(runtime: &Runtime, chat: &ChatId) -> Result<bool, AppError> {
        let store = &runtime.store;
        if store.list_entry(chat).await?.is_some() || store.chat(chat).await?.is_some() {
            return Ok(true);
        }
        Ok(chat.kind() == ChatKind::Peer
            && !store.contacts(&[chat.mid().clone()]).await?.is_empty())
    }

    async fn require_chat(&self, chat: &ChatId) -> Result<Arc<Runtime>, AppError> {
        let runtime = self.require_runtime()?;
        if Self::chat_known(&runtime, chat).await? {
            Ok(runtime)
        } else {
            Err(AppError::NotFound)
        }
    }

    /// A fresh TalkService `reqSeq`.
    async fn req_seq(runtime: &Runtime) -> Result<ReqSeq, AppError> {
        Ok(ReqSeq::next(&StoreReqSeq::talk(runtime.store.clone())).await?)
    }
}

impl Backend for Engine {
    async fn snapshot(&self) -> Snapshot {
        let (session, sync, login, settings, store) = {
            let state = self.inner.state();
            (
                state.session.clone(),
                state.sync,
                state.login.clone(),
                state.settings.clone(),
                state.store.clone(),
            )
        };
        let keyring = self.inner.config.secrets.state().await;
        let store = store.filter(|_| matches!(session, SessionState::LoggedIn { .. }));
        let (chats, outbox) = match &store {
            Some(store) => (
                store.list_entries().await.unwrap_or_default(),
                store.outbox().await.unwrap_or_default(),
            ),
            None => (Vec::new(), Vec::new()),
        };
        Snapshot {
            state: DaemonState {
                session,
                keyring,
                sync,
                demo: false,
            },
            login,
            settings,
            chats,
            outbox,
        }
    }

    fn subscribe(&self) -> broadcast::Receiver<AppEvent> {
        self.inner.events.subscribe()
    }

    async fn list_chats(&self) -> Result<Vec<ChatListEntry>, AppError> {
        Ok(self.require_runtime()?.store.list_entries().await?)
    }

    async fn get_chat(&self, chat: ChatId) -> Result<Option<Chat>, AppError> {
        let runtime = self.require_runtime()?;
        if let Some(found) = runtime.store.chat(&chat).await? {
            return Ok(Some(found));
        }
        if Self::chat_known(&runtime, &chat).await? {
            Ok(None)
        } else {
            Err(AppError::NotFound)
        }
    }

    async fn get_contacts(&self, mids: Vec<Mid>) -> Result<Vec<Contact>, AppError> {
        Ok(self.require_runtime()?.store.contacts(&mids).await?)
    }

    async fn load_history(&self, request: HistoryRequest) -> Result<HistoryPage, AppError> {
        let runtime = self.require_chat(&request.chat).await?;
        runtime.history.load(request).await
    }

    async fn send(&self, outgoing: Outgoing) -> Result<(), AppError> {
        self.require_runtime()?.queue.send(outgoing).await
    }

    async fn retry_send(&self, client_msg_id: ClientMsgId) -> Result<(), AppError> {
        self.require_runtime()?.queue.retry(client_msg_id).await
    }

    async fn discard_send(&self, client_msg_id: ClientMsgId) -> Result<(), AppError> {
        self.require_runtime()?.queue.discard(client_msg_id).await
    }

    async fn mark_read(&self, chat: ChatId, up_to: MessageId) -> Result<(), AppError> {
        let runtime = self.require_runtime()?;
        let store = &runtime.store;
        if store
            .message(up_to)
            .await?
            .is_none_or(|message| message.chat != chat)
        {
            return Err(AppError::NotFound);
        }
        if store
            .read_marker(&chat, &runtime.me)
            .await?
            .is_some_and(|read| read >= up_to)
        {
            return Ok(());
        }
        let seq = Self::req_seq(&runtime).await?;
        runtime.check(runtime.api.send_chat_checked(seq, &chat, up_to).await)?;
        let marker = ReadMarker {
            chat: chat.clone(),
            reader: runtime.me.clone(),
            up_to,
        };
        if store.set_read_marker(marker.clone()).await? {
            self.emit(AppEvent::Domain(DomainEvent::Read(marker)));
            self.emit_row(&runtime, &chat).await?;
        }
        Ok(())
    }

    async fn react(
        &self,
        message: MessageId,
        reaction: PredefinedReaction,
    ) -> Result<(), AppError> {
        let runtime = self.require_runtime()?;
        let target = runtime
            .store
            .message(message)
            .await?
            .ok_or(AppError::NotFound)?;
        let seq = Self::req_seq(&runtime).await?;
        runtime.check(runtime.api.react(seq, message, reaction).await)?;
        let kind = Some(ReactionKind::Predefined(reaction));
        if runtime
            .store
            .set_reaction(message, &runtime.me, kind.clone(), now())
            .await?
        {
            self.emit(AppEvent::Domain(DomainEvent::ReactionChanged {
                chat: target.chat,
                message,
                actor: runtime.me.clone(),
                reaction: kind,
            }));
        }
        Ok(())
    }

    async fn unreact(&self, message: MessageId) -> Result<(), AppError> {
        let runtime = self.require_runtime()?;
        let target = runtime
            .store
            .message(message)
            .await?
            .ok_or(AppError::NotFound)?;
        let seq = Self::req_seq(&runtime).await?;
        runtime.check(runtime.api.cancel_reaction(seq, message).await)?;
        if runtime
            .store
            .set_reaction(message, &runtime.me, None, now())
            .await?
        {
            self.emit(AppEvent::Domain(DomainEvent::ReactionChanged {
                chat: target.chat,
                message,
                actor: runtime.me.clone(),
                reaction: None,
            }));
        }
        Ok(())
    }

    async fn unsend(&self, message: MessageId) -> Result<(), AppError> {
        let runtime = self.require_runtime()?;
        let target = runtime
            .store
            .message(message)
            .await?
            .ok_or(AppError::NotFound)?;
        if target.from != runtime.me {
            return Err(AppError::Invalid("not our message".into()));
        }
        if target.unsent {
            return Ok(());
        }
        let seq = Self::req_seq(&runtime).await?;
        runtime.check(runtime.api.unsend_message(seq, message).await)?;
        if runtime.store.mark_unsent(message).await? {
            self.emit(AppEvent::Domain(DomainEvent::MessageUnsent {
                chat: target.chat.clone(),
                message,
            }));
            self.emit_row(&runtime, &target.chat).await?;
        }
        Ok(())
    }

    async fn fetch_media(&self, request: MediaRequest) -> Result<MediaFile, AppError> {
        self.require_runtime()?.media.fetch(request).await
    }

    async fn search(&self, query: SearchQuery) -> Result<Vec<SearchHit>, AppError> {
        Ok(self.require_runtime()?.store.search(&query).await?)
    }

    async fn start_login(&self) -> Result<(), AppError> {
        self.begin_login().await
    }

    async fn cancel_login(&self) -> Result<(), AppError> {
        self.abort_login().await
    }

    async fn logout(&self) -> Result<(), AppError> {
        let inner = &self.inner;
        self.require_runtime()?;
        match inner.config.secrets.state().await {
            KeyringState::Ready => {}
            KeyringState::NoSecretService => return Err(AppError::NoSecretService),
            KeyringState::NeedsUnlock => return Err(AppError::KeyringLocked),
        }
        let _lifecycle = inner.lifecycle.lock().await;
        let (runtime, store) = {
            let mut state = inner.state();
            if !matches!(state.session, SessionState::LoggedIn { .. }) {
                return Err(AppError::NotLoggedIn);
            }
            (state.runtime.take(), state.store.take())
        };
        if let Some(runtime) = runtime {
            runtime.halt().await;
            if let Err(error) = runtime.client.logout().await {
                warn!(%error, "logging out on the server failed");
            }
            runtime.client.end_session();
            if let Err(error) = runtime.media.wipe().await {
                warn!(%error, "wiping the media cache failed");
            }
        }
        if let Some(store) = store
            && let Err(error) = store.destroy().await
        {
            error!(%error, "deleting the database failed");
        }
        let deleted = {
            let mut slot = inner.slot.lock().await;
            slot.payload = None;
            match slot.account.take() {
                Some(account) => delete_account(&inner.config.secrets, &account).await,
                None => Ok(()),
            }
        };
        {
            let mut state = inner.state();
            state.session = SessionState::LoggedOut;
            state.sync = SyncState::Idle;
        }
        self.emit(AppEvent::Session(SessionState::LoggedOut));
        self.emit(AppEvent::Sync(SyncState::Idle));
        Ok(deleted?)
    }

    async fn unlock_keyring(&self) -> Result<(), AppError> {
        let secrets = &self.inner.config.secrets;
        let before = secrets.state().await;
        secrets.unlock().await?;
        let after = secrets.state().await;
        let reported = after == KeyringState::Ready && self.keyring_ready().await;
        if before != after && !reported {
            self.emit(AppEvent::Keyring(after));
        }
        Ok(())
    }

    async fn settings(&self) -> Result<Settings, AppError> {
        Ok(self.inner.state().settings.clone())
    }

    async fn set_settings(&self, settings: Settings) -> Result<(), AppError> {
        validate_settings(&settings)?;
        let store = self.inner.state().store.clone();
        if let Some(store) = store {
            store.set_settings(settings.clone()).await?;
        }
        self.inner.state().settings = settings.clone();
        self.emit(AppEvent::Settings(settings));
        Ok(())
    }

    async fn set_plaintext_consent(
        &self,
        chat: ChatId,
        consent: PlaintextConsent,
    ) -> Result<(), AppError> {
        self.require_runtime()?
            .queue
            .set_consent(chat, consent)
            .await
    }

    async fn picker(&self) -> Result<PickerCatalog, AppError> {
        self.require_runtime()?.picker.catalog().await
    }
}

/// The identity a session of `device` sends: the device's pinned profile with the user's
/// overrides.
fn identity(
    device: line_core::DeviceKind,
    names: &DeviceNames,
    settings: &Settings,
) -> IdentityProfile {
    IdentityProfile::for_device(device.into(), names.clone()).with_override(&settings.identity)
}

/// A client of `profile` whose token changes go to the keyring through `slot`.
fn client(
    config: &EngineConfig,
    slot: &Slot,
    profile: &IdentityProfile,
) -> Result<Arc<Client>, AppError> {
    let transport = runtime::transport(profile, &config.network)?;
    let sink = KeyringSessionSink {
        secrets: config.secrets.clone(),
        slot: slot.clone(),
    };
    Ok(Arc::new(Client::new(transport, profile, Arc::new(sink))))
}

impl Engine {
    /// Builds a runtime for `me` on `store`; `None` (logged) when it cannot start. The
    /// caller publishes the session and then launches it.
    async fn start_runtime(
        &self,
        me: Mid,
        client: Arc<Client>,
        profile: &IdentityProfile,
        chain: ChainSource,
        store: SqlStore,
        account: AccountId,
    ) -> Option<(Arc<Runtime>, Launch)> {
        let inner = &self.inner;
        let id = {
            let mut state = inner.state();
            state.next_runtime += 1;
            state.next_runtime
        };
        let parts = RuntimeParts {
            id,
            me,
            client,
            profile,
            chain,
            store,
            account,
            config: &inner.config,
            events: inner.events.clone(),
            engine: Arc::downgrade(&self.inner),
        };
        match Runtime::start(parts).await {
            Ok(started) => Some(started),
            Err(error) => {
                error!(%error, "starting the session failed");
                None
            }
        }
    }

    /// Builds the runtime of the stored session of `payload` (from `load_account`).
    async fn resume_runtime(
        &self,
        payload: &SessionPayload,
        store: SqlStore,
        account: AccountId,
        me: &line_core::Profile,
    ) -> Option<(Arc<Runtime>, Launch)> {
        let inner = &self.inner;
        let tokens = payload.tokens.as_ref()?;
        let settings = inner.state().settings.clone();
        let names = &inner.config.device_names;
        let mut profile = identity(payload.device, names, &settings);
        if let Err(error) = profile.validate() {
            warn!(%error, "the identity override does not fit the session's device type; ignoring it");
            profile = IdentityProfile::for_device(payload.device.into(), names.clone());
        }
        let client = client(&inner.config, &inner.slot, &profile).ok()?;
        client.resume(
            tokens.access_token.clone(),
            tokens.refresh_token.clone(),
            payload.schedule(),
        );
        self.start_runtime(
            me.mid.clone(),
            client,
            &profile,
            ChainSource::Keyring,
            store,
            account,
        )
        .await
    }
}
