//! `DemoBackend`: a synthetic, in-memory [`Backend`] for `line-daemon --demo`.
//!
//! It serves [`Fixtures`] generated from a seed through the same [`FakeStore`] and
//! [`FakeSecretStore`] the tests use, scripts a QR + PIN login with fake values, runs sends
//! through the outbox state machine (including plaintext consent and failures), and plays
//! a deterministic script of incoming events at a configurable interval so the daemon can
//! drive notifications. Nothing leaves the process; media fetches write small synthetic
//! files into the configured cache directory.

mod fixtures;
mod media;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use line_core::{
    AppError, AppEvent, Chat, ChatEncryption, ChatId, ChatKind, ChatListEntry, ClientMsgId,
    Contact, ContentMetadata, ContentType, DaemonState, DomainEvent, E2eeState, HistoryPage,
    HistoryRequest, KeyFingerprint, KeyringState, KickReason, LoginFailure, LoginStep, MediaFile,
    MediaRequest, MediaSource, MediaVariant, MentionTarget, Message, MessageId, Mid, OutboxEntry,
    Outgoing, OutgoingContent, PickerCatalog, PlaintextConsent, PredefinedReaction, Profile,
    ReactionKind, ReadMarker, RelatedMessage, RelationType, SealVersion, SearchHit, SearchQuery,
    SendFailure, SendState, SessionState, Settings, Snapshot, StickerImage, SyncState, Timestamp,
    objects::content::keys,
};
use tokio::sync::broadcast;
use tokio::task::{AbortHandle, JoinHandle};

use crate::backend::{Backend, EVENT_CHANNEL_CAPACITY, validate_settings};
use crate::secret::{
    AccountId, FakeSecretStore, Secret, SecretError, SecretKind, SecretStore, delete_account,
};
use crate::store::{
    AccountRepo, ChatRepo, ContactRepo, FakeStore, MessageRepo, OutboxRepo, StickerRepo,
    SyncChange, SyncRepo, Upsert,
};
use crate::sync::SyncCursor;

pub use fixtures::Fixtures;
use fixtures::{Content, Envelope, Rng, TEXTS, account_uuid, build_message, mention};

/// A send whose text contains this fails with `SendFailure::Network` on its first attempt;
/// a retry succeeds.
pub const FAIL_TRIGGER: &str = "送信失敗";

/// How the demo behaves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DemoConfig {
    /// Seed of the fixtures and of the incoming script.
    pub seed: u64,
    /// Directory media fetches write into (created on demand).
    pub cache_dir: PathBuf,
    /// Period of the incoming script; `None` disables it.
    pub incoming_interval: Option<Duration>,
    /// Pause between login steps (three of them) and between send states.
    pub step_delay: Duration,
    /// Start with a session (only when `keyring` is `Ready`, as a real daemon needs the
    /// keyring to read its token).
    pub start_logged_in: bool,
    /// Initial keyring state, to show the `NoSecretService` and `NeedsUnlock` flows.
    pub keyring: KeyringState,
    /// The first `unlock_keyring` fails as if the user dismissed the prompt
    /// (`AppError::KeyringLocked`); later ones unlock. Only matters in `NeedsUnlock`.
    pub dismiss_first_unlock: bool,
    /// How the scripted login ends: `None` logs in; a failure ends the attempt with
    /// `LoginStep::Error` after the QR step, or after the PIN step for `Timeout` (the PIN
    /// expired). `UpgradeRequired` also moves the session to `SessionState::UpgradeRequired`.
    pub login_failure: Option<LoginFailure>,
    /// Ends every session this long after it started (at start-up or after a login) with
    /// `SessionState::Kicked { reason: OtherDevice }`, as when official LINE for PC takes the
    /// login slot back; `None` never kicks.
    pub kick_after: Option<Duration>,
}

impl DemoConfig {
    /// Default period of the incoming script.
    pub const DEFAULT_INCOMING_INTERVAL: Duration = Duration::from_secs(30);
    /// Default pause between login and send steps.
    pub const DEFAULT_STEP_DELAY: Duration = Duration::from_millis(800);

    /// Logged in, keyring ready, incoming messages every 30 s.
    pub fn new(seed: u64, cache_dir: impl Into<PathBuf>) -> Self {
        DemoConfig {
            seed,
            cache_dir: cache_dir.into(),
            incoming_interval: Some(Self::DEFAULT_INCOMING_INTERVAL),
            step_delay: Self::DEFAULT_STEP_DELAY,
            start_logged_in: true,
            keyring: KeyringState::Ready,
            dismiss_first_unlock: false,
            login_failure: None,
            kick_after: None,
        }
    }
}

#[derive(Debug)]
struct State {
    session: SessionState,
    sync: SyncState,
    login: Option<LoginStep>,
    login_task: Option<AbortHandle>,
    login_attempt: u64,
    next_id: i64,
    last_at: i64,
    rng: Rng,
    tick: u64,
    attempts: HashMap<ClientMsgId, u32>,
    /// Outbox entries claimed by a delivery (or by a retry/discard deciding on them). A
    /// claimed entry is changed by its claimant only, which serializes the outbox
    /// transitions of one `client_msg_id`.
    claimed: HashSet<ClientMsgId>,
}

/// Where a claimed outbox entry goes next.
enum Decision {
    /// Start delivery, sealed or plain.
    Deliver { plain: bool },
    /// Stay in the outbox; `Some` carries a stored state change to publish.
    Park(Option<Box<OutboxEntry>>),
}

#[derive(Debug)]
struct Shared {
    config: DemoConfig,
    store: FakeStore,
    keyring: FakeSecretStore,
    account: AccountId,
    me: Profile,
    peer_chats: Vec<ChatId>,
    group_chats: Vec<ChatId>,
    events: broadcast::Sender<AppEvent>,
    state: Mutex<State>,
}

/// The synthetic backend. See the module docs and `docs/src/architecture/service.md`.
#[derive(Debug)]
pub struct DemoBackend {
    shared: Arc<Shared>,
    ticker: Option<JoinHandle<()>>,
}

impl Drop for DemoBackend {
    fn drop(&mut self) {
        if let Some(ticker) = &self.ticker {
            ticker.abort();
        }
    }
}

/// Side of a demo sticker image in pixels.
const STICKER_SIDE: u32 = 240;

/// How long after sending our message can be unsent: LINE's 24 hours, seen on the Chrome
/// surface with code 71 (chrome-gateway.md, [UNVERIFIED] for the native surface). Every
/// fixture message is older, so unsending one shows the failure; a message sent in the demo
/// can be unsent.
const UNSEND_WINDOW_MS: i64 = 24 * 60 * 60 * 1000;

/// `TalkException` code of an unsend after the window.
const UNSEND_EXPIRED: i32 = 71;

fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

fn session_secret() -> Secret {
    Secret::new(br#"{"surface":"demo"}"#.to_vec())
}

impl DemoBackend {
    /// Builds the demo world for `config.seed` and starts the incoming script. Must run
    /// inside a tokio runtime.
    pub async fn new(config: DemoConfig) -> DemoBackend {
        let fixtures = Fixtures::generate(config.seed);
        let store = FakeStore::new();
        // The fake store cannot fail; `expect` documents that.
        let fill = async {
            store.set_profile(fixtures.me.clone()).await?;
            for contact in &fixtures.contacts {
                store.upsert_contact(contact.clone()).await?;
            }
            for chat in &fixtures.chats {
                store.upsert_chat(chat.clone()).await?;
            }
            for (chat, sealable) in &fixtures.sealable {
                store.set_sealable(chat, *sealable).await?;
            }
            for (chat, consent) in &fixtures.consent {
                store.set_plaintext_consent(chat, *consent).await?;
            }
            for message in &fixtures.messages {
                store.upsert_message(message.clone()).await?;
            }
            for marker in &fixtures.read_markers {
                store.set_read_marker(marker.clone()).await?;
            }
            for entry in &fixtures.outbox {
                store.enqueue(entry.clone()).await?;
            }
            let at = Timestamp::from_millis(fixtures::DEMO_EPOCH_MS);
            let stickers = fixtures.picker.stickers.iter().map(|p| (p.clone(), None));
            store
                .replace_sticker_packages(stickers.collect(), at)
                .await?;
            let emojis = fixtures.picker.emojis.iter().map(|p| (p.clone(), None));
            store.replace_emoji_packages(emojis.collect(), at).await?;
            Ok::<_, crate::store::StoreError>(())
        };
        fill.await.expect("the in-memory store does not fail");

        let keyring = FakeSecretStore::new(config.keyring);
        keyring.dismiss_unlock(config.dismiss_first_unlock);
        let account = AccountId::from_uuid(account_uuid(config.seed));
        let logged_in = config.start_logged_in && config.keyring == KeyringState::Ready;
        if logged_in {
            keyring
                .put(&account, SecretKind::Session, session_secret())
                .await
                .expect("keyring is ready");
        }

        let mut peer_chats = Vec::new();
        let mut group_chats = Vec::new();
        for message in &fixtures.messages {
            let list = match message.chat.kind() {
                ChatKind::Peer => &mut peer_chats,
                ChatKind::Group => &mut group_chats,
                ChatKind::Room => continue,
            };
            if !list.contains(&message.chat) {
                list.push(message.chat.clone());
            }
        }

        let (session, sync) = if logged_in {
            (
                SessionState::LoggedIn {
                    me: fixtures.me.clone(),
                },
                SyncState::Live,
            )
        } else {
            (SessionState::LoggedOut, SyncState::Idle)
        };
        let shared = Arc::new(Shared {
            store,
            keyring,
            account,
            me: fixtures.me.clone(),
            peer_chats,
            group_chats,
            events: broadcast::channel(EVENT_CHANNEL_CAPACITY).0,
            state: Mutex::new(State {
                session,
                sync,
                login: None,
                login_task: None,
                login_attempt: 0,
                next_id: fixtures.next_message_id(),
                last_at: fixtures::DEMO_EPOCH_MS,
                rng: Rng::new(config.seed ^ 0x6c69_7665_5f64_656d),
                tick: 0,
                attempts: HashMap::new(),
                claimed: HashSet::new(),
            }),
            config,
        });
        let ticker = shared
            .config
            .incoming_interval
            .map(|period| tokio::spawn(run_ticker(Arc::downgrade(&shared), period)));
        if logged_in {
            shared.arm_kick(0);
        }
        DemoBackend { shared, ticker }
    }
}

/// Kicks the session of login `attempt` after `delay` unless it ended before.
async fn kick_later(shared: Weak<Shared>, attempt: u64, delay: Duration) {
    tokio::time::sleep(delay).await;
    if let Some(shared) = shared.upgrade() {
        shared.kick(attempt).await;
    }
}

async fn run_ticker(shared: Weak<Shared>, period: Duration) {
    let mut interval = tokio::time::interval(period);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    interval.tick().await; // the first tick is immediate
    loop {
        interval.tick().await;
        let Some(shared) = shared.upgrade() else {
            return;
        };
        shared.play_next().await;
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn emit(&self, event: AppEvent) {
        // No subscriber is not an error: events are also reflected in the next snapshot.
        let _ = self.events.send(event);
    }

    fn logged_in(&self) -> bool {
        matches!(self.lock().session, SessionState::LoggedIn { .. })
    }

    fn require_session(&self) -> Result<(), AppError> {
        if self.logged_in() {
            Ok(())
        } else {
            Err(AppError::NotLoggedIn)
        }
    }

    /// A fresh message id and a creation time after every earlier message.
    fn allocate(&self) -> (MessageId, Timestamp) {
        let mut st = self.lock();
        let id = MessageId::new(st.next_id).expect("positive id");
        st.next_id += 1;
        st.last_at = now_millis().max(st.last_at + 1);
        (id, Timestamp::from_millis(st.last_at))
    }

    async fn chat_known(&self, chat: &ChatId) -> Result<bool, AppError> {
        if self.store.list_entry(chat).await?.is_some() || self.store.chat(chat).await?.is_some() {
            return Ok(true);
        }
        Ok(chat.kind() == ChatKind::Peer
            && !self.store.contacts(&[chat.mid().clone()]).await?.is_empty())
    }

    async fn require_chat(&self, chat: &ChatId) -> Result<(), AppError> {
        self.require_session()?;
        if self.chat_known(chat).await? {
            Ok(())
        } else {
            Err(AppError::NotFound)
        }
    }

    async fn message(&self, id: MessageId) -> Result<Message, AppError> {
        self.require_session()?;
        self.store.message(id).await?.ok_or(AppError::NotFound)
    }

    async fn emit_list(&self, chat: &ChatId) -> Result<(), AppError> {
        if let Some(entry) = self.store.list_entry(chat).await? {
            self.emit(AppEvent::ChatListUpdated(entry));
        }
        Ok(())
    }

    async fn encryption(&self, chat: &ChatId) -> Result<ChatEncryption, AppError> {
        Ok(self
            .store
            .list_entry(chat)
            .await?
            .map_or(ChatEncryption::Unknown, |e| e.encryption))
    }

    async fn set_send_state(&self, id: ClientMsgId, state: SendState) -> Result<(), AppError> {
        let entry = self.store.set_outbox_state(id, state).await?;
        self.emit(AppEvent::Outbox(entry));
        Ok(())
    }

    /// Claims an outbox entry; `false` if someone else holds it.
    fn claim(&self, id: ClientMsgId) -> bool {
        self.lock().claimed.insert(id)
    }

    fn release(&self, id: ClientMsgId) {
        self.lock().claimed.remove(&id);
    }

    /// Moves a queued entry on (after a send or a consent answer): waits for consent,
    /// fails, or starts delivery. A no-op while the entry is claimed (being delivered).
    async fn route(self: &Arc<Self>, id: ClientMsgId) -> Result<(), AppError> {
        if !self.claim(id) {
            return Ok(());
        }
        self.route_claimed(id).await
    }

    /// [`route`](Self::route) for a caller that holds the claim. The claim passes to the
    /// delivery task when delivery starts; otherwise it is released before the new state
    /// is published, so a client reacting to that event finds the entry unclaimed.
    async fn route_claimed(self: &Arc<Self>, id: ClientMsgId) -> Result<(), AppError> {
        match self.decide(id).await {
            Ok(Decision::Deliver { plain }) => {
                tokio::spawn(Arc::clone(self).deliver(id, plain));
                Ok(())
            }
            Ok(Decision::Park(update)) => {
                self.release(id);
                if let Some(entry) = update {
                    self.emit(AppEvent::Outbox(*entry));
                }
                Ok(())
            }
            Err(err) => {
                self.release(id);
                Err(err)
            }
        }
    }

    /// Where a claimed entry goes next.
    async fn decide(&self, id: ClientMsgId) -> Result<Decision, AppError> {
        let entry = self
            .store
            .outbox_entry(id)
            .await?
            .ok_or(AppError::NotFound)?;
        let plain = match self.encryption(&entry.outgoing.chat).await? {
            ChatEncryption::NotSealed(PlaintextConsent::NotAsked) => {
                if entry.state == SendState::AwaitingConsent {
                    return Ok(Decision::Park(None));
                }
                let waiting = self
                    .store
                    .set_outbox_state(id, SendState::AwaitingConsent)
                    .await?;
                return Ok(Decision::Park(Some(Box::new(waiting))));
            }
            ChatEncryption::NotSealed(PlaintextConsent::Refused) => {
                let failed = SendState::Failed {
                    reason: SendFailure::PlaintextRefused,
                };
                let failed = self.store.set_outbox_state(id, failed).await?;
                return Ok(Decision::Park(Some(Box::new(failed))));
            }
            ChatEncryption::NotSealed(PlaintextConsent::Granted) => true,
            ChatEncryption::Sealed | ChatEncryption::Unknown => false,
        };
        if entry.state != SendState::Queued {
            self.set_send_state(id, SendState::Queued).await?;
        }
        Ok(Decision::Deliver { plain })
    }

    /// Delivery task; owns the entry's claim. `try_deliver` releases it before its last
    /// event on success; on an error it is released here.
    async fn deliver(self: Arc<Self>, id: ClientMsgId, plain: bool) {
        // The fake store cannot fail, and nobody else changes a claimed entry.
        if self.try_deliver(id, plain).await.is_err() {
            self.release(id);
        }
    }

    async fn try_deliver(&self, id: ClientMsgId, plain: bool) -> Result<(), AppError> {
        tokio::time::sleep(self.config.step_delay).await;
        let Some(entry) = self.store.outbox_entry(id).await? else {
            self.release(id);
            return Ok(());
        };
        self.set_send_state(id, SendState::Sending).await?;
        tokio::time::sleep(self.config.step_delay).await;
        let message = match self.compose(&entry.outgoing, plain).await {
            Ok(message) => message,
            Err(reason) => {
                let failed = self
                    .store
                    .set_outbox_state(id, SendState::Failed { reason })
                    .await?;
                self.release(id);
                self.emit(AppEvent::Outbox(failed));
                return Ok(());
            }
        };
        let chat = message.chat.clone();
        let sent = SendState::Sent { id: message.id };
        self.store.upsert_message(message.clone()).await?;
        if let OutgoingContent::Sticker(sticker) = &entry.outgoing.content {
            self.store
                .record_sticker_use(sticker, message.created_at)
                .await?;
            self.emit(AppEvent::PickerUpdated);
        }
        self.set_send_state(id, sent).await?;
        let stored = self.store.message(message.id).await?.unwrap_or(message);
        self.emit(AppEvent::Domain(DomainEvent::MessageUpserted(stored)));
        self.emit_list(&chat).await?;
        self.store.remove_outbox(id).await?;
        self.release(id);
        self.emit(AppEvent::OutboxRemoved { client_msg_id: id });
        Ok(())
    }

    /// The server copy of an outgoing message, or why it fails.
    async fn compose(&self, outgoing: &Outgoing, plain: bool) -> Result<Message, SendFailure> {
        let attempt = {
            let mut st = self.lock();
            let n = st.attempts.entry(outgoing.client_msg_id).or_insert(0);
            *n += 1;
            *n
        };
        let mut metadata = ContentMetadata::new();
        let (content_type, text) = match &outgoing.content {
            OutgoingContent::Text {
                text,
                mentions,
                sticons,
            } => {
                if attempt == 1 && text.expose().contains(FAIL_TRIGGER) {
                    return Err(SendFailure::Network);
                }
                metadata.set_mentions(mentions);
                metadata.set_sticons(sticons);
                (ContentType::Text, Some(text.clone()))
            }
            OutgoingContent::Sticker(sticker) => {
                metadata.set_sticker(sticker);
                (ContentType::Sticker, None)
            }
            OutgoingContent::Image { path }
            | OutgoingContent::Video { path }
            | OutgoingContent::Audio { path }
            | OutgoingContent::File { path } => {
                media_meta(path, &mut metadata, self).await?;
                let kind = match &outgoing.content {
                    OutgoingContent::Image { .. } => ContentType::Image,
                    OutgoingContent::Video { .. } => ContentType::Video,
                    OutgoingContent::Audio { .. } => ContentType::Audio,
                    _ => ContentType::File,
                };
                (kind, None)
            }
            OutgoingContent::Location(_) => (ContentType::Location, None),
        };
        let (id, at) = self.allocate();
        Ok(Message {
            id,
            chat: outgoing.chat.clone(),
            from: self.me.mid.clone(),
            to: outgoing.chat.mid().clone(),
            created_at: at,
            content_type,
            text,
            metadata,
            rich: None,
            related: outgoing.reply_to.map(|id| RelatedMessage {
                id,
                relation: RelationType::Reply,
            }),
            reactions: Vec::new(),
            read_count: None,
            e2ee: if plain {
                E2eeState::Plain
            } else {
                E2eeState::Sealed(SealVersion::V2)
            },
            unsent: false,
            client_msg_id: Some(outgoing.client_msg_id),
        })
    }

    async fn login_script(self: Arc<Self>, attempt: u64) {
        let (url, pin) = {
            let mut st = self.lock();
            let url = format!("https://line4linux.invalid/demo/login/{}", st.rng.hex(16));
            (url, format!("{:06}", st.rng.below(1_000_000)))
        };
        let wait = self.config.step_delay * 3;
        let failure = self.config.login_failure;
        if !self.login_step(attempt, LoginStep::Qr { url: url.into() }) {
            return;
        }
        tokio::time::sleep(wait).await;
        if let Some(failure) = failure.filter(|f| *f != LoginFailure::Timeout) {
            self.fail_login(attempt, failure);
            return;
        }
        if !self.login_step(attempt, LoginStep::Pin { pin: pin.into() }) {
            return;
        }
        tokio::time::sleep(wait).await;
        if let Some(failure) = failure {
            self.fail_login(attempt, failure);
            return;
        }
        let stored = self
            .keyring
            .put(&self.account, SecretKind::Session, session_secret())
            .await;
        match stored {
            Ok(()) => self.finish_login(attempt),
            Err(SecretError::NoProvider) => self.fail_login(attempt, LoginFailure::NoSecretService),
            Err(_) => self.fail_login(attempt, LoginFailure::KeyringLocked),
        }
    }

    /// Logs in if `attempt` is still the running login.
    fn finish_login(self: &Arc<Self>, attempt: u64) {
        {
            let mut st = self.lock();
            if st.login_attempt != attempt || st.session != SessionState::LoggingIn {
                return;
            }
            st.login_task = None;
            st.login = None;
            let me = self.me.clone();
            st.session = SessionState::LoggedIn { me: me.clone() };
            st.sync = SyncState::Live;
            self.emit(AppEvent::LoginStep(LoginStep::Done { me: me.clone() }));
            self.emit(AppEvent::Session(SessionState::LoggedIn { me }));
            self.emit(AppEvent::Sync(SyncState::Live));
        }
        self.arm_kick(attempt);
    }

    /// Ends `attempt` with `failure` if it is still the running login.
    fn fail_login(&self, attempt: u64, failure: LoginFailure) {
        let mut st = self.lock();
        if st.login_attempt != attempt || st.session != SessionState::LoggingIn {
            return;
        }
        st.login_task = None;
        st.login = None;
        // A must-upgrade answer stops the session for good (`line-api.md` §1.1.1).
        st.session = if failure == LoginFailure::UpgradeRequired {
            SessionState::UpgradeRequired
        } else {
            SessionState::LoggedOut
        };
        self.emit(AppEvent::LoginStep(LoginStep::Error(failure)));
        self.emit(AppEvent::Session(st.session.clone()));
    }

    /// Starts the kick timer of `config.kick_after` for the session of login `attempt`.
    fn arm_kick(self: &Arc<Self>, attempt: u64) {
        if let Some(delay) = self.config.kick_after {
            tokio::spawn(kick_later(Arc::downgrade(self), attempt, delay));
        }
    }

    /// Ends the session of login `attempt` remotely, if it is still the current one: another
    /// PC client took the login slot.
    async fn kick(&self, attempt: u64) {
        {
            let st = self.lock();
            if st.login_attempt != attempt || !matches!(st.session, SessionState::LoggedIn { .. }) {
                return;
            }
        }
        // The fake keyring cannot fail while it is ready, and a kicked session has no token.
        let _ = self
            .keyring
            .delete(&self.account, SecretKind::Session)
            .await;
        let mut st = self.lock();
        if st.login_attempt != attempt || !matches!(st.session, SessionState::LoggedIn { .. }) {
            return;
        }
        st.session = SessionState::Kicked {
            reason: KickReason::OtherDevice,
        };
        st.sync = SyncState::Idle;
        self.emit(AppEvent::Session(st.session.clone()));
        self.emit(AppEvent::Sync(SyncState::Idle));
    }

    /// Publishes a login step if `attempt` is still the running login.
    fn login_step(&self, attempt: u64, step: LoginStep) -> bool {
        let mut st = self.lock();
        if st.login_attempt != attempt || st.session != SessionState::LoggingIn {
            return false;
        }
        st.login = Some(step.clone());
        self.emit(AppEvent::LoginStep(step));
        true
    }

    /// Persists scripted changes like a sync batch and publishes what changed.
    async fn apply(&self, changes: Vec<SyncChange>) -> Result<(), AppError> {
        let chats: Vec<ChatId> = changes
            .iter()
            .filter_map(|c| match &c.event {
                DomainEvent::MessageUpserted(m) => Some(m.chat.clone()),
                DomainEvent::MessageUnsent { chat, .. }
                | DomainEvent::Read(ReadMarker { chat, .. }) => Some(chat.clone()),
                _ => None,
            })
            .collect();
        let cursor = self.store.cursor().await?;
        let next = SyncCursor {
            revision: cursor.revision + 1,
            ..cursor
        };
        for event in self.store.apply_sync(changes, next).await? {
            self.emit(AppEvent::Domain(event));
        }
        for chat in chats {
            self.emit_list(&chat).await?;
        }
        Ok(())
    }

    fn envelope(&self, chat: &ChatId, from: &Mid, plain: bool) -> Envelope {
        let (id, at) = self.allocate();
        let to = if chat.kind() == ChatKind::Peer {
            self.me.mid.clone()
        } else {
            chat.mid().clone()
        };
        Envelope {
            id,
            chat: chat.clone(),
            from: from.clone(),
            to,
            at,
            e2ee: if plain {
                E2eeState::Plain
            } else {
                E2eeState::Sealed(SealVersion::V2)
            },
        }
    }

    async fn incoming(&self, chat: &ChatId, from: &Mid, content: Content) -> Result<(), AppError> {
        let plain = matches!(self.encryption(chat).await?, ChatEncryption::NotSealed(_));
        let envelope = self.envelope(chat, from, plain);
        let at = envelope.at;
        let message = build_message(&mut self.lock().rng, envelope, content);
        self.apply(vec![SyncChange {
            at,
            event: DomainEvent::MessageUpserted(message),
        }])
        .await
    }

    /// The newest message of `chat` matching `pred` among the last page.
    async fn latest(
        &self,
        chat: &ChatId,
        pred: impl Fn(&Message) -> bool,
    ) -> Result<Option<Message>, AppError> {
        let page = self
            .store
            .history(&HistoryRequest {
                chat: chat.clone(),
                before: None,
                limit: 0,
            })
            .await?;
        Ok(page.messages.into_iter().rev().find(|m| pred(m)))
    }

    /// Runs the next step of the incoming script (only while logged in).
    async fn play_next(&self) {
        if !self.logged_in() {
            return;
        }
        // The fake store cannot fail.
        let _ = self.try_play_next().await;
    }

    async fn try_play_next(&self) -> Result<(), AppError> {
        let (step, peer, group, text, reaction, fingerprint) = {
            let mut st = self.lock();
            let step = st.tick % 9;
            st.tick += 1;
            let peer = st.rng.pick(&self.peer_chats).clone();
            let group = st.rng.pick(&self.group_chats).clone();
            let text = (*st.rng.pick(&TEXTS)).to_owned();
            let reaction = *st.rng.pick(&[
                PredefinedReaction::Nice,
                PredefinedReaction::Love,
                PredefinedReaction::Fun,
                PredefinedReaction::Amazing,
            ]);
            let fingerprint = (0..8).map(|_| st.rng.hex(4)).collect::<Vec<_>>().join(" ");
            (step, peer, group, text, reaction, fingerprint)
        };
        let me = self.me.mid.clone();
        let at = Timestamp::from_millis(now_millis());
        match step {
            0 => self.incoming(&peer, peer.mid(), Content::Text(text)).await,
            1 | 6 => {
                let members: Vec<Mid> = self
                    .store
                    .chat(&group)
                    .await?
                    .and_then(|c| c.group)
                    .map(|g| g.members.into_keys().filter(|m| *m != me).collect())
                    .unwrap_or_default();
                if members.is_empty() {
                    return Ok(());
                }
                let from = self.lock().rng.pick(&members).clone();
                let content = if step == 6 {
                    Content::Image
                } else if self.lock().rng.chance(50) {
                    mention(fixtures::ME_NAME, MentionTarget::User(me.clone()), &text)
                } else {
                    Content::Text(text)
                };
                self.incoming(&group, &from, content).await
            }
            2 => {
                // The first 1:1 chat (from a random one) whose peer has not read the newest
                // message reads it.
                let start = self.peer_chats.iter().position(|c| *c == peer).unwrap_or(0);
                let (tail, head) = self.peer_chats.split_at(start);
                for chat in head.iter().chain(tail) {
                    let Some(last) = self.latest(chat, |_| true).await? else {
                        continue;
                    };
                    let before = self.store.read_marker(chat, chat.mid()).await?;
                    if before.is_some_and(|b| b >= last.id) {
                        continue;
                    }
                    let marker = ReadMarker {
                        chat: chat.clone(),
                        reader: chat.mid().clone(),
                        up_to: last.id,
                    };
                    self.apply(vec![SyncChange {
                        at,
                        event: DomainEvent::Read(marker),
                    }])
                    .await?;
                    // Read counts are derived: republish our messages the receipt covered.
                    for message in self.latest_page(chat).await?.messages {
                        if message.from == me && before.is_none_or(|b| message.id > b) {
                            self.emit(AppEvent::Domain(DomainEvent::MessageUpserted(message)));
                        }
                    }
                    break;
                }
                Ok(())
            }
            3 => {
                let peer_mid = peer.mid().clone();
                let unreacted = |m: &Message| {
                    m.from == me && !m.unsent && m.reactions.iter().all(|r| r.from != peer_mid)
                };
                let Some(target) = self.latest(&peer, unreacted).await? else {
                    return Ok(());
                };
                self.apply(vec![SyncChange {
                    at,
                    event: DomainEvent::ReactionChanged {
                        chat: peer.clone(),
                        message: target.id,
                        actor: peer.mid().clone(),
                        reaction: Some(ReactionKind::Predefined(reaction)),
                    },
                }])
                .await
            }
            4 => {
                let animated = self.lock().rng.chance(50);
                self.incoming(&peer, peer.mid(), Content::Sticker { animated })
                    .await
            }
            5 => {
                self.apply(vec![SyncChange {
                    at,
                    event: DomainEvent::KeyChanged {
                        mid: peer.mid().clone(),
                        fingerprint: Some(KeyFingerprint(fingerprint)),
                    },
                }])
                .await
            }
            7 => {
                let from = peer.mid().clone();
                let Some(target) = self.latest(&peer, |m| m.from == from && !m.unsent).await?
                else {
                    return Ok(());
                };
                self.apply(vec![SyncChange {
                    at,
                    event: DomainEvent::MessageUnsent {
                        chat: peer.clone(),
                        message: target.id,
                    },
                }])
                .await
            }
            _ => {
                self.apply(vec![SyncChange {
                    at,
                    event: DomainEvent::MissedCall {
                        chat: peer.clone(),
                        caller: peer.mid().clone(),
                        at,
                    },
                }])
                .await
            }
        }
    }

    async fn latest_page(&self, chat: &ChatId) -> Result<HistoryPage, AppError> {
        Ok(self
            .store
            .history(&HistoryRequest {
                chat: chat.clone(),
                before: None,
                limit: 0,
            })
            .await?)
    }

    async fn media_path(&self, request: &MediaRequest) -> Result<MediaFile, AppError> {
        enum Kind {
            Png(u32, u32),
            /// A sticker character of this side and number of frames.
            Character(u32, u32),
            Wav,
            Text,
        }
        let full = request.variant == MediaVariant::Full;
        let photo = if full {
            Kind::Png(480, 360)
        } else {
            Kind::Png(160, 120)
        };
        let (key, kind) = match &request.source {
            MediaSource::Message(id) => {
                let message = self.message(*id).await?;
                if matches!(message.e2ee, E2eeState::CannotDecrypt { .. }) {
                    return Err(AppError::Invalid(
                        "the message could not be decrypted".into(),
                    ));
                }
                // The object of an expired file is gone (`line-protocol.md` §7.6: 404).
                let expires = message
                    .metadata
                    .media()
                    .ok()
                    .and_then(|media| media.file_expire_timestamp);
                if expires.is_some_and(|at| at < now_millis()) {
                    return Err(AppError::NotFound);
                }
                let kind = match message.content_type {
                    ContentType::Image => photo,
                    ContentType::Sticker => Kind::Character(STICKER_SIDE, 1),
                    ContentType::Video if !full => photo,
                    ContentType::Video => return Err(AppError::Unsupported),
                    ContentType::Audio | ContentType::File if !full => {
                        return Err(AppError::Invalid("no thumbnail for this message".into()));
                    }
                    ContentType::Audio => Kind::Wav,
                    ContentType::File => Kind::Text,
                    _ => return Err(AppError::Invalid("the message has no media".into())),
                };
                (format!("message:{id}"), kind)
            }
            MediaSource::Sticker {
                sticker_id,
                hash,
                image,
            } => {
                self.require_session()?;
                let frames = match image {
                    StickerImage::Still => 1,
                    StickerImage::Animation | StickerImage::Popup => media::STICKER_FRAMES,
                };
                let hash = hash.as_deref().unwrap_or("");
                (
                    format!("sticker:{sticker_id}:{hash}:{image:?}"),
                    Kind::Character(STICKER_SIDE, frames),
                )
            }
            MediaSource::Sticon {
                product_id,
                sticon_id,
            } => {
                self.require_session()?;
                (
                    format!("sticon:{product_id}:{sticon_id}"),
                    Kind::Character(72, 1),
                )
            }
            MediaSource::Picture(mid) => {
                self.require_session()?;
                let size = if full { 256 } else { 96 };
                (format!("picture:{mid}"), Kind::Png(size, size))
            }
        };
        let seed = media::fnv1a(key.as_bytes());
        let variant = if full { "full" } else { "thumb" };
        let ext = match kind {
            Kind::Png(..) | Kind::Character(..) => "png",
            Kind::Wav => "wav",
            Kind::Text => "txt",
        };
        let dir = std::path::absolute(&self.config.cache_dir).map_err(io_error)?;
        let path = dir.join(format!("demo-{seed:016x}-{variant}.{ext}"));
        if tokio::fs::try_exists(&path).await.map_err(io_error)? {
            return Ok(MediaFile { path });
        }
        let bytes = match kind {
            Kind::Png(w, h) => media::png(w, h, seed),
            Kind::Character(side, frames) => media::character(side, frames, seed),
            Kind::Wav => media::wav(seed),
            Kind::Text => "line4linux のデモ用ファイルです。\n実在のファイルではありません。\n"
                .as_bytes()
                .to_vec(),
        };
        tokio::fs::create_dir_all(&dir).await.map_err(io_error)?;
        let tmp = dir.join(format!(
            ".demo-{seed:016x}-{variant}.{}.tmp",
            self.lock().rng.hex(8)
        ));
        tokio::fs::write(&tmp, bytes).await.map_err(io_error)?;
        tokio::fs::rename(&tmp, &path).await.map_err(io_error)?;
        Ok(MediaFile { path })
    }
}

fn io_error(err: std::io::Error) -> AppError {
    AppError::Internal(format!("demo media cache: {err}"))
}

/// Writes `FILE_NAME`, `FILE_SIZE` and a synthetic `OID` for a local file.
async fn media_meta(
    path: &Path,
    metadata: &mut ContentMetadata,
    shared: &Shared,
) -> Result<(), SendFailure> {
    let info = tokio::fs::metadata(path)
        .await
        .map_err(|_| SendFailure::MediaUnreadable)?;
    if !info.is_file() {
        return Err(SendFailure::MediaUnreadable);
    }
    if let Some(name) = path.file_name() {
        metadata.insert(keys::FILE_NAME, name.to_string_lossy());
    }
    metadata.insert(keys::FILE_SIZE, info.len().to_string());
    metadata.insert(keys::OID, shared.lock().rng.hex(32));
    Ok(())
}

impl Backend for DemoBackend {
    async fn snapshot(&self) -> Snapshot {
        let s = &self.shared;
        let (session, sync, login) = {
            let st = s.lock();
            (st.session.clone(), st.sync, st.login.clone())
        };
        let logged_in = matches!(session, SessionState::LoggedIn { .. });
        Snapshot {
            state: DaemonState {
                session,
                keyring: s.keyring.state().await,
                sync,
                demo: true,
            },
            login,
            settings: s.store.settings().await.unwrap_or_default(),
            chats: if logged_in {
                s.store.list_entries().await.unwrap_or_default()
            } else {
                Vec::new()
            },
            outbox: if logged_in {
                s.store.outbox().await.unwrap_or_default()
            } else {
                Vec::new()
            },
        }
    }

    fn subscribe(&self) -> broadcast::Receiver<AppEvent> {
        self.shared.events.subscribe()
    }

    async fn list_chats(&self) -> Result<Vec<ChatListEntry>, AppError> {
        self.shared.require_session()?;
        Ok(self.shared.store.list_entries().await?)
    }

    async fn get_chat(&self, chat: ChatId) -> Result<Option<Chat>, AppError> {
        self.shared.require_chat(&chat).await?;
        Ok(self.shared.store.chat(&chat).await?)
    }

    async fn get_contacts(&self, mids: Vec<Mid>) -> Result<Vec<Contact>, AppError> {
        self.shared.require_session()?;
        Ok(self.shared.store.contacts(&mids).await?)
    }

    async fn load_history(&self, request: HistoryRequest) -> Result<HistoryPage, AppError> {
        self.shared.require_chat(&request.chat).await?;
        Ok(self.shared.store.history(&request).await?)
    }

    async fn send(&self, outgoing: Outgoing) -> Result<(), AppError> {
        let s = &self.shared;
        s.require_chat(&outgoing.chat).await?;
        if let OutgoingContent::Text { text, .. } = &outgoing.content
            && text.expose().trim().is_empty()
        {
            return Err(AppError::Invalid("empty text".into()));
        }
        if let Some(reply_to) = outgoing.reply_to {
            let target = s.store.message(reply_to).await?;
            if target.is_none_or(|m| m.chat != outgoing.chat) {
                return Err(AppError::NotFound);
            }
        }
        let id = outgoing.client_msg_id;
        let entry = OutboxEntry {
            outgoing,
            queued_at: Timestamp::from_millis(now_millis()),
            state: SendState::Queued,
        };
        if s.store.enqueue(entry.clone()).await? == Upsert::Unchanged {
            return Ok(());
        }
        s.emit(AppEvent::Outbox(entry));
        s.route(id).await
    }

    async fn retry_send(&self, client_msg_id: ClientMsgId) -> Result<(), AppError> {
        let s = &self.shared;
        s.require_session()?;
        if !s.claim(client_msg_id) {
            return Err(AppError::Invalid("the message is being sent".into()));
        }
        let requeued = async {
            let entry = s
                .store
                .outbox_entry(client_msg_id)
                .await?
                .ok_or(AppError::NotFound)?;
            if !matches!(entry.state, SendState::Failed { .. }) {
                return Err(AppError::Invalid("only failed sends can be retried".into()));
            }
            s.set_send_state(client_msg_id, SendState::Queued).await
        }
        .await;
        if let Err(err) = requeued {
            s.release(client_msg_id);
            return Err(err);
        }
        s.route_claimed(client_msg_id).await
    }

    async fn discard_send(&self, client_msg_id: ClientMsgId) -> Result<(), AppError> {
        let s = &self.shared;
        s.require_session()?;
        if !s.claim(client_msg_id) {
            return Err(AppError::Invalid("the message is being sent".into()));
        }
        let removed = s.store.remove_outbox(client_msg_id).await;
        s.release(client_msg_id);
        if !removed? {
            return Err(AppError::NotFound);
        }
        s.emit(AppEvent::OutboxRemoved { client_msg_id });
        Ok(())
    }

    async fn mark_read(&self, chat: ChatId, up_to: MessageId) -> Result<(), AppError> {
        let s = &self.shared;
        if s.message(up_to).await?.chat != chat {
            return Err(AppError::NotFound);
        }
        let marker = ReadMarker {
            chat: chat.clone(),
            reader: s.me.mid.clone(),
            up_to,
        };
        if s.store.set_read_marker(marker.clone()).await? {
            s.emit(AppEvent::Domain(DomainEvent::Read(marker)));
            s.emit_list(&chat).await?;
        }
        Ok(())
    }

    async fn react(
        &self,
        message: MessageId,
        reaction: PredefinedReaction,
    ) -> Result<(), AppError> {
        let s = &self.shared;
        let target = s.message(message).await?;
        let kind = Some(ReactionKind::Predefined(reaction));
        let at = Timestamp::from_millis(now_millis());
        if s.store
            .set_reaction(message, &s.me.mid, kind.clone(), at)
            .await?
        {
            s.emit(AppEvent::Domain(DomainEvent::ReactionChanged {
                chat: target.chat,
                message,
                actor: s.me.mid.clone(),
                reaction: kind,
            }));
        }
        Ok(())
    }

    async fn unreact(&self, message: MessageId) -> Result<(), AppError> {
        let s = &self.shared;
        let target = s.message(message).await?;
        let at = Timestamp::from_millis(now_millis());
        if s.store.set_reaction(message, &s.me.mid, None, at).await? {
            s.emit(AppEvent::Domain(DomainEvent::ReactionChanged {
                chat: target.chat,
                message,
                actor: s.me.mid.clone(),
                reaction: None,
            }));
        }
        Ok(())
    }

    async fn unsend(&self, message: MessageId) -> Result<(), AppError> {
        let s = &self.shared;
        let target = s.message(message).await?;
        if target.from != s.me.mid {
            return Err(AppError::Invalid(
                "only our own messages can be unsent".into(),
            ));
        }
        if !target.unsent && now_millis() - target.created_at.millis() > UNSEND_WINDOW_MS {
            return Err(AppError::Server {
                code: UNSEND_EXPIRED,
            });
        }
        if s.store.mark_unsent(message).await? {
            s.emit(AppEvent::Domain(DomainEvent::MessageUnsent {
                chat: target.chat.clone(),
                message,
            }));
            s.emit_list(&target.chat).await?;
        }
        Ok(())
    }

    async fn fetch_media(&self, request: MediaRequest) -> Result<MediaFile, AppError> {
        self.shared.media_path(&request).await
    }

    async fn search(&self, query: SearchQuery) -> Result<Vec<SearchHit>, AppError> {
        self.shared.require_session()?;
        Ok(self.shared.store.search(&query).await?)
    }

    async fn start_login(&self) -> Result<(), AppError> {
        let s = &self.shared;
        match s.keyring.state().await {
            KeyringState::NoSecretService => return Err(AppError::NoSecretService),
            KeyringState::NeedsUnlock => return Err(AppError::KeyringLocked),
            KeyringState::Ready => {}
        }
        let attempt = {
            let mut st = s.lock();
            match st.session {
                SessionState::LoggingIn | SessionState::LoggedIn { .. } => {
                    return Err(AppError::LoginState);
                }
                // The daemon stops talking to LINE until the client is updated.
                SessionState::UpgradeRequired => return Err(AppError::UpgradeRequired),
                SessionState::LoggedOut | SessionState::Kicked { .. } => {}
            }
            st.session = SessionState::LoggingIn;
            st.login = None;
            st.login_attempt += 1;
            s.emit(AppEvent::Session(SessionState::LoggingIn));
            st.login_attempt
        };
        let task = tokio::spawn(Arc::clone(s).login_script(attempt));
        s.lock().login_task = Some(task.abort_handle());
        Ok(())
    }

    async fn cancel_login(&self) -> Result<(), AppError> {
        let s = &self.shared;
        let mut st = s.lock();
        if st.session != SessionState::LoggingIn {
            return Err(AppError::LoginState);
        }
        if let Some(task) = st.login_task.take() {
            task.abort();
        }
        st.login_attempt += 1;
        st.login = None;
        st.session = SessionState::LoggedOut;
        s.emit(AppEvent::LoginStep(LoginStep::Error(
            LoginFailure::Cancelled,
        )));
        s.emit(AppEvent::Session(SessionState::LoggedOut));
        Ok(())
    }

    async fn logout(&self) -> Result<(), AppError> {
        let s = &self.shared;
        s.require_session()?;
        // The demo keeps its data in memory; a real engine destroys the database first.
        delete_account(&s.keyring, &s.account).await?;
        {
            let mut st = s.lock();
            st.session = SessionState::LoggedOut;
            st.sync = SyncState::Idle;
        }
        s.emit(AppEvent::Session(SessionState::LoggedOut));
        s.emit(AppEvent::Sync(SyncState::Idle));
        Ok(())
    }

    async fn unlock_keyring(&self) -> Result<(), AppError> {
        let s = &self.shared;
        let before = s.keyring.state().await;
        let unlocked = s.keyring.unlock().await;
        if unlocked == Err(SecretError::Dismissed) {
            // Only the first prompt is dismissed (`DemoConfig::dismiss_first_unlock`).
            s.keyring.dismiss_unlock(false);
        }
        unlocked?;
        let after = s.keyring.state().await;
        if before != after {
            s.emit(AppEvent::Keyring(after));
        }
        Ok(())
    }

    async fn settings(&self) -> Result<Settings, AppError> {
        Ok(self.shared.store.settings().await?)
    }

    async fn set_settings(&self, settings: Settings) -> Result<(), AppError> {
        validate_settings(&settings)?;
        let s = &self.shared;
        s.store.set_settings(settings.clone()).await?;
        s.emit(AppEvent::Settings(settings));
        Ok(())
    }

    async fn set_plaintext_consent(
        &self,
        chat: ChatId,
        consent: PlaintextConsent,
    ) -> Result<(), AppError> {
        let s = &self.shared;
        s.require_chat(&chat).await?;
        s.store.set_plaintext_consent(&chat, consent).await?;
        s.emit_list(&chat).await?;
        for entry in s.store.outbox().await? {
            if entry.outgoing.chat == chat && entry.state == SendState::AwaitingConsent {
                s.route(entry.outgoing.client_msg_id).await?;
            }
        }
        Ok(())
    }

    async fn picker(&self) -> Result<PickerCatalog, AppError> {
        self.shared.require_session()?;
        let now = Timestamp::from_millis(now_millis());
        Ok(self.shared.store.picker(now).await?)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use line_core::{HISTORY_PAGE_SIZE, Redacted, Sticker};
    use tokio::sync::broadcast::Receiver;

    use super::*;

    async fn backend_with(
        seed: u64,
        edit: impl FnOnce(&mut DemoConfig),
    ) -> (DemoBackend, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let mut config = DemoConfig::new(seed, dir.path());
        config.incoming_interval = None;
        config.step_delay = Duration::ZERO;
        edit(&mut config);
        (DemoBackend::new(config).await, dir)
    }

    async fn backend(seed: u64) -> (DemoBackend, tempfile::TempDir) {
        backend_with(seed, |_| {}).await
    }

    /// Chats in fixture order: five 1:1 chats, two groups, one room.
    fn chats(fixtures: &Fixtures) -> Vec<ChatId> {
        let mut chats: Vec<ChatId> = Vec::new();
        for m in &fixtures.messages {
            if !chats.contains(&m.chat) {
                chats.push(m.chat.clone());
            }
        }
        chats
    }

    async fn next(rx: &mut Receiver<AppEvent>) -> AppEvent {
        tokio::time::timeout(Duration::from_secs(5), rx.recv())
            .await
            .expect("an event in time")
            .expect("channel open")
    }

    async fn wait_for(rx: &mut Receiver<AppEvent>, pred: impl Fn(&AppEvent) -> bool) -> AppEvent {
        loop {
            let event = next(rx).await;
            if pred(&event) {
                return event;
            }
        }
    }

    fn text(chat: &ChatId, body: &str) -> Outgoing {
        Outgoing {
            client_msg_id: ClientMsgId::new_random(),
            chat: chat.clone(),
            content: OutgoingContent::Text {
                text: Redacted::new(body.to_owned()),
                mentions: Vec::new(),
                sticons: Vec::new(),
            },
            reply_to: None,
        }
    }

    fn outbox_state(event: &AppEvent) -> Option<SendState> {
        match event {
            AppEvent::Outbox(entry) => Some(entry.state),
            _ => None,
        }
    }

    #[test]
    fn fixtures_cover_every_mvp_case() {
        for seed in [0, 1, 2, u64::MAX] {
            let f = Fixtures::generate(seed);
            let me = &f.me.mid;
            let has = |pred: &dyn Fn(&Message) -> bool| f.messages.iter().any(pred);
            for kind in [
                ContentType::Text,
                ContentType::Sticker,
                ContentType::Image,
                ContentType::Video,
                ContentType::Audio,
                ContentType::File,
            ] {
                assert!(has(&|m| m.content_type == kind), "{kind:?} for seed {seed}");
            }
            assert!(has(&|m| m.metadata.sticons().unwrap().len() == 2));
            assert!(has(&|m| m
                .metadata
                .sticker()
                .unwrap()
                .is_some_and(|s: Sticker| s.kind().is_animated())));
            assert!(has(&|m| m
                .metadata
                .mentions()
                .unwrap()
                .iter()
                .any(|x| x.target == MentionTarget::User(me.clone()))));
            assert!(has(&|m| m
                .metadata
                .mentions()
                .unwrap()
                .iter()
                .any(|x| x.target == MentionTarget::All)));
            assert!(has(&|m| m
                .related
                .is_some_and(|r| r.relation == RelationType::Reply)));
            assert!(has(&|m| !m.reactions.is_empty()));
            assert!(has(&|m| m.unsent && m.from == *me));
            assert!(has(&|m| m.unsent && m.from != *me));
            assert!(has(
                &|m| matches!(m.e2ee, E2eeState::CannotDecrypt { .. }) && m.text.is_none()
            ));
            assert!(has(&|m| m.e2ee == E2eeState::Sealed(SealVersion::V2)));
            assert!(has(&|m| m.e2ee == E2eeState::Plain));
            assert!(has(&|m| m.metadata.edit().unwrap().edited));
            for kind in [
                ContentType::ChatEvent,
                ContentType::Call,
                ContentType::Flex,
                ContentType::Rich,
                ContentType::Html,
            ] {
                assert!(has(&|m| m.content_type == kind), "{kind:?} for seed {seed}");
            }
            for kind in [ContentType::Flex, ContentType::Rich, ContentType::Html] {
                assert!(has(&|m| m.content_type == kind && m.rich.is_some()));
            }
            // A broken Flex message falls back to its alternative text.
            assert!(has(&|m| m.content_type == ContentType::Flex
                && m.rich.is_none()
                && m.metadata.get(keys::ALT_TEXT).is_some()));
            assert!(has(&|m| m.content_type == ContentType::Payment));
            for m in &f.messages {
                let text = m.text.as_ref().map_or("", |t| t.expose().as_str());
                for mention in m.metadata.mentions().unwrap() {
                    assert!(mention.byte_range(text).is_some());
                }
                assert!(m.metadata.media().is_ok());
            }

            let kinds: BTreeSet<_> = chats(&f)
                .iter()
                .map(|c| format!("{:?}", c.kind()))
                .collect();
            assert_eq!(kinds.len(), 3, "1:1, group and room chats");
            let plain_not_asked = f
                .sealable
                .iter()
                .any(|(c, s)| !s && !f.consent.contains_key(c));
            assert!(plain_not_asked);
            assert!(f.consent.values().any(|c| *c == PlaintextConsent::Granted));
            let states: Vec<_> = f.outbox.iter().map(|e| e.state).collect();
            assert!(states.contains(&SendState::AwaitingConsent));
            assert!(states.iter().any(|s| matches!(s, SendState::Failed { .. })));
        }
    }

    #[tokio::test]
    async fn same_seed_serves_identical_data_and_other_seeds_differ() {
        let (a, _da) = backend(3).await;
        let (b, _db) = backend(3).await;
        let (c, _dc) = backend(4).await;
        let (sa, sb) = (a.snapshot().await, b.snapshot().await);
        assert_eq!(sa, sb);
        assert!(sa.state.demo);
        assert_eq!(sa.chats.len(), 8);
        assert_eq!(sa.outbox.len(), 2);
        for entry in &sa.chats {
            let request = HistoryRequest {
                chat: entry.chat.clone(),
                before: None,
                limit: HISTORY_PAGE_SIZE,
            };
            assert_eq!(
                a.load_history(request.clone()).await.unwrap(),
                b.load_history(request).await.unwrap()
            );
        }
        assert_ne!(sa.chats, c.snapshot().await.chats);
    }

    #[tokio::test]
    async fn history_pages_through_the_showcase_chat() {
        let (demo, _dir) = backend(5).await;
        let chat = chats(&Fixtures::generate(5))[0].clone();
        let mut request = HistoryRequest {
            chat: chat.clone(),
            before: None,
            limit: HISTORY_PAGE_SIZE,
        };
        let mut total = 0;
        let mut pages = 0;
        loop {
            let page = demo.load_history(request.clone()).await.unwrap();
            total += page.messages.len();
            pages += 1;
            let Some(older) = page.older else { break };
            request.before = Some(older);
        }
        assert_eq!((total, pages), (122, 3));

        let unknown = ChatId::new(Fixtures::generate(6).me.mid).unwrap();
        let missing = HistoryRequest {
            chat: unknown,
            before: None,
            limit: 10,
        };
        assert_eq!(demo.load_history(missing).await, Err(AppError::NotFound));
    }

    #[tokio::test]
    async fn send_goes_through_the_outbox_and_is_idempotent() {
        let (demo, _dir) = backend(9).await;
        let chat = chats(&Fixtures::generate(9))[0].clone();
        let mut rx = demo.subscribe();
        let outgoing = text(&chat, "テスト送信です");
        let id = outgoing.client_msg_id;
        demo.send(outgoing.clone()).await.unwrap();
        demo.send(outgoing).await.unwrap();

        assert_eq!(outbox_state(&next(&mut rx).await), Some(SendState::Queued));
        assert_eq!(outbox_state(&next(&mut rx).await), Some(SendState::Sending));
        let sent = outbox_state(&next(&mut rx).await);
        let Some(SendState::Sent { id: server_id }) = sent else {
            panic!("expected Sent, got {sent:?}");
        };
        let AppEvent::Domain(DomainEvent::MessageUpserted(message)) = next(&mut rx).await else {
            panic!("expected the server copy");
        };
        assert_eq!((message.id, message.client_msg_id), (server_id, Some(id)));
        assert_eq!(message.e2ee, E2eeState::Sealed(SealVersion::V2));
        assert!(
            matches!(next(&mut rx).await, AppEvent::ChatListUpdated(e) if e.last_message.as_ref().unwrap().id == server_id)
        );
        assert_eq!(
            next(&mut rx).await,
            AppEvent::OutboxRemoved { client_msg_id: id }
        );
        assert!(rx.try_recv().is_err(), "the repeated send was ignored");

        let empty = text(&chat, "  ");
        assert!(matches!(demo.send(empty).await, Err(AppError::Invalid(_))));
        let mut bad_reply = text(&chat, "返信");
        bad_reply.reply_to = Some(MessageId::new(1).unwrap());
        assert_eq!(demo.send(bad_reply).await, Err(AppError::NotFound));
    }

    /// The picker offers the fixture packages; a text with an emoji from it and a sticker
    /// from it arrive with their metadata, and emoji images can be fetched.
    #[tokio::test]
    async fn sends_stickers_and_emoji_from_the_picker() {
        let (demo, dir) = backend(10).await;
        let fixtures = Fixtures::generate(10);
        let chat = chats(&fixtures)[0].clone();
        let catalog = demo.picker().await.unwrap();
        assert_eq!(catalog.stickers, fixtures.picker.stickers);
        assert_eq!(catalog.emojis, fixtures.picker.emojis);
        assert!(catalog.recent_used.is_empty());
        assert!(!catalog.recent_received.is_empty());
        assert!(catalog.stickers.iter().any(|p| p.kind.is_animated()));
        let product = &catalog.emojis[0];
        let sticon = line_core::Sticon {
            start: 3,
            end: 4,
            product_id: product.product_id.clone(),
            sticon_id: product.emojis[0].clone(),
            version: product.version,
            resource_type: Some("STATIC".into()),
        };
        let mut rx = demo.subscribe();
        let mut outgoing = text(&chat, "いいね$");
        outgoing.content = OutgoingContent::Text {
            text: Redacted::new("いいね$".into()),
            mentions: Vec::new(),
            sticons: vec![sticon.clone()],
        };
        demo.send(outgoing).await.unwrap();
        let AppEvent::Domain(DomainEvent::MessageUpserted(message)) = wait_for(&mut rx, |e| {
            matches!(e, AppEvent::Domain(DomainEvent::MessageUpserted(_)))
        })
        .await
        else {
            unreachable!()
        };
        assert_eq!(message.metadata.sticons().unwrap(), [sticon]);

        let package = catalog
            .stickers
            .iter()
            .find(|p| p.kind.is_animated())
            .unwrap();
        let mut sticker = text(&chat, "");
        sticker.content = OutgoingContent::Sticker(package.sticker(&package.stickers[0]));
        demo.send(sticker).await.unwrap();
        let AppEvent::Domain(DomainEvent::MessageUpserted(message)) = wait_for(&mut rx, |e| {
            matches!(e, AppEvent::Domain(DomainEvent::MessageUpserted(_)))
        })
        .await
        else {
            unreachable!()
        };
        let sent = message.metadata.sticker().unwrap().unwrap();
        assert_eq!(sent.kind(), package.kind);
        assert_eq!(sent.package_id, package.package_id);
        assert_eq!(demo.picker().await.unwrap().recent_used, [sent]);

        let image = demo
            .fetch_media(MediaRequest {
                source: MediaSource::Sticon {
                    product_id: product.product_id.clone(),
                    sticon_id: product.emojis[1].clone(),
                },
                variant: MediaVariant::Thumbnail,
            })
            .await
            .unwrap();
        assert_eq!(image.path.parent(), Some(dir.path()));

        demo.logout().await.unwrap();
        assert_eq!(demo.picker().await, Err(AppError::NotLoggedIn));
    }

    #[tokio::test]
    async fn plaintext_sends_wait_for_consent() {
        let (demo, _dir) = backend(11).await;
        let fixtures = Fixtures::generate(11);
        let chat = chats(&fixtures)[2].clone(); // not sealable, consent not asked
        assert_eq!(
            demo.list_chats()
                .await
                .unwrap()
                .iter()
                .find(|e| e.chat == chat)
                .unwrap()
                .encryption,
            ChatEncryption::NotSealed(PlaintextConsent::NotAsked)
        );
        let mut rx = demo.subscribe();
        let outgoing = text(&chat, "暗号化なしのテスト");
        let id = outgoing.client_msg_id;
        demo.send(outgoing).await.unwrap();
        assert_eq!(outbox_state(&next(&mut rx).await), Some(SendState::Queued));
        assert_eq!(
            outbox_state(&next(&mut rx).await),
            Some(SendState::AwaitingConsent)
        );

        demo.set_plaintext_consent(chat.clone(), PlaintextConsent::Granted)
            .await
            .unwrap();
        let AppEvent::ChatListUpdated(entry) = next(&mut rx).await else {
            panic!("expected the badge update");
        };
        assert_eq!(
            entry.encryption,
            ChatEncryption::NotSealed(PlaintextConsent::Granted)
        );
        // Both our entry and the fixture entry waiting in the same chat are delivered, plain.
        let waiting = fixtures
            .outbox
            .iter()
            .find(|e| e.state == SendState::AwaitingConsent)
            .unwrap()
            .outgoing
            .client_msg_id;
        let mut pending: BTreeSet<ClientMsgId> = [id, waiting].into();
        while !pending.is_empty() {
            if let AppEvent::Domain(DomainEvent::MessageUpserted(m)) = next(&mut rx).await {
                assert_eq!(m.e2ee, E2eeState::Plain);
                pending.remove(&m.client_msg_id.unwrap());
            }
        }

        // Refused: further plain sends fail.
        demo.set_plaintext_consent(chat.clone(), PlaintextConsent::Refused)
            .await
            .unwrap();
        demo.send(text(&chat, "これは失敗する")).await.unwrap();
        let failed = SendState::Failed {
            reason: SendFailure::PlaintextRefused,
        };
        wait_for(&mut rx, |e| outbox_state(e) == Some(failed)).await;
    }

    // Multi-threaded: retrying right after the `Failed` event must find the entry released.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn failed_sends_can_be_retried_or_discarded() {
        let (demo, _dir) = backend(12).await;
        let fixtures = Fixtures::generate(12);
        let chat = chats(&fixtures)[1].clone();
        let mut rx = demo.subscribe();
        let outgoing = text(&chat, &format!("{FAIL_TRIGGER}のテスト"));
        let id = outgoing.client_msg_id;
        assert!(matches!(demo.retry_send(id).await, Err(AppError::NotFound)));
        demo.send(outgoing).await.unwrap();
        let failed = SendState::Failed {
            reason: SendFailure::Network,
        };
        wait_for(&mut rx, |e| outbox_state(e) == Some(failed)).await;

        demo.retry_send(id).await.unwrap();
        wait_for(&mut rx, |e| {
            *e == AppEvent::OutboxRemoved { client_msg_id: id }
        })
        .await;

        let leftover = fixtures
            .outbox
            .iter()
            .find(|e| matches!(e.state, SendState::Failed { .. }))
            .unwrap();
        let leftover = leftover.outgoing.client_msg_id;
        demo.discard_send(leftover).await.unwrap();
        assert_eq!(
            next(&mut rx).await,
            AppEvent::OutboxRemoved {
                client_msg_id: leftover
            }
        );
        assert_eq!(demo.discard_send(leftover).await, Err(AppError::NotFound));
        assert!(
            demo.snapshot()
                .await
                .outbox
                .iter()
                .all(|e| e.outgoing.client_msg_id != leftover)
        );
    }

    /// Messages of `chat` sent from this client as `id` (the last page).
    async fn sent_copies(demo: &DemoBackend, chat: &ChatId, id: ClientMsgId) -> usize {
        let page = demo
            .load_history(HistoryRequest {
                chat: chat.clone(),
                before: None,
                limit: HISTORY_PAGE_SIZE,
            })
            .await
            .unwrap();
        page.messages
            .iter()
            .filter(|m| m.client_msg_id == Some(id))
            .count()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn discard_is_refused_while_a_delivery_runs() {
        let (demo, _dir) = backend_with(20, |c| c.step_delay = Duration::from_millis(50)).await;
        let chat = chats(&Fixtures::generate(20))[0].clone();
        let mut rx = demo.subscribe();
        let outgoing = text(&chat, "取り消せない送信");
        let id = outgoing.client_msg_id;
        demo.send(outgoing).await.unwrap();
        // `send` hands the entry to the delivery task before it returns.
        assert_eq!(
            demo.discard_send(id).await,
            Err(AppError::Invalid("the message is being sent".into()))
        );

        // The delivery is complete and published, not stored silently.
        let mut published = false;
        loop {
            match next(&mut rx).await {
                AppEvent::Domain(DomainEvent::MessageUpserted(m))
                    if m.client_msg_id == Some(id) =>
                {
                    published = true;
                }
                AppEvent::OutboxRemoved { client_msg_id } if client_msg_id == id => break,
                _ => {}
            }
        }
        assert!(published);
        assert_eq!(sent_copies(&demo, &chat, id).await, 1);
        assert_eq!(demo.discard_send(id).await, Err(AppError::NotFound));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn concurrent_retries_deliver_once() {
        let (demo, _dir) = backend_with(21, |c| c.step_delay = Duration::from_millis(20)).await;
        let fixtures = Fixtures::generate(21);
        let failed = fixtures
            .outbox
            .iter()
            .find(|e| matches!(e.state, SendState::Failed { .. }))
            .unwrap();
        let (id, chat) = (failed.outgoing.client_msg_id, failed.outgoing.chat.clone());
        let demo = Arc::new(demo);
        let mut rx = demo.subscribe();

        let barrier = Arc::new(tokio::sync::Barrier::new(8));
        let tasks: Vec<_> = (0..8)
            .map(|_| {
                let (demo, barrier) = (Arc::clone(&demo), Arc::clone(&barrier));
                tokio::spawn(async move {
                    barrier.wait().await;
                    demo.retry_send(id).await
                })
            })
            .collect();
        let mut accepted = 0;
        for task in tasks {
            match task.await.unwrap() {
                Ok(()) => accepted += 1,
                Err(AppError::Invalid(_) | AppError::NotFound) => {}
                Err(other) => panic!("unexpected {other:?}"),
            }
        }
        assert_eq!(accepted, 1);

        let mut upserts = 0;
        loop {
            match next(&mut rx).await {
                AppEvent::Domain(DomainEvent::MessageUpserted(m))
                    if m.client_msg_id == Some(id) =>
                {
                    upserts += 1;
                }
                AppEvent::OutboxRemoved { client_msg_id } if client_msg_id == id => break,
                _ => {}
            }
        }
        // Wait past another delivery's duration: no second copy appears.
        tokio::time::sleep(Duration::from_millis(100)).await;
        while let Ok(event) = rx.try_recv() {
            assert!(
                !matches!(&event, AppEvent::Domain(DomainEvent::MessageUpserted(m)) if m.client_msg_id == Some(id))
            );
        }
        assert_eq!(upserts, 1);
        assert_eq!(sent_copies(&demo, &chat, id).await, 1);
    }

    #[tokio::test]
    async fn media_sends_check_the_local_file() {
        let (demo, dir) = backend(13).await;
        let chat = chats(&Fixtures::generate(13))[0].clone();
        let mut rx = demo.subscribe();
        let file = dir.path().join("写真.png");
        std::fs::write(&file, media::png(4, 4, 1)).unwrap();
        let mut image = text(&chat, "x");
        image.content = OutgoingContent::Image { path: file };
        demo.send(image).await.unwrap();
        let event = wait_for(&mut rx, |e| {
            matches!(e, AppEvent::Domain(DomainEvent::MessageUpserted(_)))
        })
        .await;
        let AppEvent::Domain(DomainEvent::MessageUpserted(message)) = event else {
            unreachable!()
        };
        assert_eq!(message.content_type, ContentType::Image);
        assert_eq!(
            message.metadata.media().unwrap().file_name.as_deref(),
            Some("写真.png")
        );

        let mut missing = text(&chat, "x");
        missing.content = OutgoingContent::File {
            path: dir.path().join("ない.txt"),
        };
        demo.send(missing).await.unwrap();
        let failed = SendState::Failed {
            reason: SendFailure::MediaUnreadable,
        };
        wait_for(&mut rx, |e| outbox_state(e) == Some(failed)).await;
    }

    #[tokio::test]
    async fn message_commands_publish_events() {
        let (demo, _dir) = backend(14).await;
        let fixtures = Fixtures::generate(14);
        let me = fixtures.me.mid.clone();
        let peer_chat = chats(&fixtures)[1].clone();
        let page = demo
            .load_history(HistoryRequest {
                chat: peer_chat.clone(),
                before: None,
                limit: HISTORY_PAGE_SIZE,
            })
            .await
            .unwrap();
        let theirs = page
            .messages
            .iter()
            .rev()
            .find(|m| m.from != me && !m.unsent)
            .unwrap()
            .id;
        let mine = page
            .messages
            .iter()
            .rev()
            .find(|m| m.from == me && !m.unsent)
            .unwrap()
            .id;
        let newest = page.messages.last().unwrap().id;
        let mut rx = demo.subscribe();

        demo.react(theirs, PredefinedReaction::Fun).await.unwrap();
        let reaction = Some(ReactionKind::Predefined(PredefinedReaction::Fun));
        assert_eq!(
            next(&mut rx).await,
            AppEvent::Domain(DomainEvent::ReactionChanged {
                chat: peer_chat.clone(),
                message: theirs,
                actor: me.clone(),
                reaction,
            })
        );
        demo.unreact(theirs).await.unwrap();
        assert!(matches!(
            next(&mut rx).await,
            AppEvent::Domain(DomainEvent::ReactionChanged { reaction: None, .. })
        ));

        assert!(matches!(
            demo.unsend(theirs).await,
            Err(AppError::Invalid(_))
        ));
        // Fixture messages are older than the unsend window.
        assert_eq!(
            demo.unsend(mine).await,
            Err(AppError::Server {
                code: UNSEND_EXPIRED
            })
        );
        let outgoing = text(&peer_chat, "取り消すメッセージ");
        let client_msg_id = outgoing.client_msg_id;
        demo.send(outgoing).await.unwrap();
        let AppEvent::Domain(DomainEvent::MessageUpserted(sent)) = wait_for(&mut rx, |e| {
            matches!(e, AppEvent::Domain(DomainEvent::MessageUpserted(m)) if m.client_msg_id == Some(client_msg_id))
        })
        .await
        else {
            unreachable!()
        };
        demo.unsend(sent.id).await.unwrap();
        wait_for(&mut rx, |e| {
            *e == AppEvent::Domain(DomainEvent::MessageUnsent {
                chat: peer_chat.clone(),
                message: sent.id,
            })
        })
        .await;
        assert!(
            demo.load_history(HistoryRequest {
                chat: peer_chat.clone(),
                before: None,
                limit: 5
            })
            .await
            .unwrap()
            .messages
            .iter()
            .any(|m| m.id == sent.id && m.unsent)
        );

        let unread = |list: Vec<ChatListEntry>| {
            list.into_iter()
                .find(|e| e.chat == peer_chat)
                .unwrap()
                .unread
        };
        assert!(unread(demo.list_chats().await.unwrap()) > 0);
        demo.mark_read(peer_chat.clone(), newest).await.unwrap();
        wait_for(&mut rx, |e| matches!(e, AppEvent::Domain(DomainEvent::Read(m)) if m.reader == me && m.up_to == newest)).await;
        assert_eq!(unread(demo.list_chats().await.unwrap()), 0);
        let other_chat = chats(&fixtures)[0].clone();
        assert_eq!(
            demo.mark_read(other_chat, newest).await,
            Err(AppError::NotFound)
        );

        // Read counts: our messages in the group carry the number of readers.
        let group = chats(&fixtures)[5].clone();
        let group_page = demo
            .load_history(HistoryRequest {
                chat: group.clone(),
                before: None,
                limit: 10,
            })
            .await
            .unwrap();
        assert!(
            group_page
                .messages
                .iter()
                .filter(|m| m.from == me)
                .all(|m| m.read_count.is_some())
        );
        assert!(
            group_page
                .messages
                .iter()
                .filter(|m| m.from != me)
                .all(|m| m.read_count.is_none())
        );
        assert!(
            group_page
                .messages
                .iter()
                .any(|m| m.read_count.is_some_and(|n| n > 0))
        );
        assert!(demo.get_chat(group).await.unwrap().is_some());
        assert_eq!(demo.get_chat(peer_chat.clone()).await.unwrap(), None);
        let contacts = demo
            .get_contacts(vec![peer_chat.mid().clone(), me.clone()])
            .await
            .unwrap();
        assert_eq!(contacts.len(), 1);

        let hits = demo
            .search(SearchQuery {
                text: Redacted::new("既読がつく".into()),
                chat: None,
                limit: 10,
            })
            .await
            .unwrap();
        assert_eq!(hits.len(), 1);
    }

    #[tokio::test]
    async fn scripted_login_logout_and_cancel() {
        let (demo, _dir) = backend_with(15, |c| c.start_logged_in = false).await;
        assert_eq!(demo.list_chats().await, Err(AppError::NotLoggedIn));
        let snapshot = demo.snapshot().await;
        assert_eq!(snapshot.state.session, SessionState::LoggedOut);
        assert!(snapshot.chats.is_empty() && snapshot.outbox.is_empty());
        assert_eq!(demo.cancel_login().await, Err(AppError::LoginState));

        let mut rx = demo.subscribe();
        demo.start_login().await.unwrap();
        assert_eq!(demo.start_login().await, Err(AppError::LoginState));
        assert_eq!(
            next(&mut rx).await,
            AppEvent::Session(SessionState::LoggingIn)
        );
        let AppEvent::LoginStep(LoginStep::Qr { url }) = next(&mut rx).await else {
            panic!("expected the QR step");
        };
        assert!(url.expose().starts_with("https://line4linux.invalid/"));
        let AppEvent::LoginStep(LoginStep::Pin { pin }) = next(&mut rx).await else {
            panic!("expected the PIN step");
        };
        assert_eq!(pin.expose().len(), 6);
        let me = Fixtures::generate(15).me;
        assert_eq!(
            next(&mut rx).await,
            AppEvent::LoginStep(LoginStep::Done { me: me.clone() })
        );
        assert_eq!(
            next(&mut rx).await,
            AppEvent::Session(SessionState::LoggedIn { me })
        );
        assert_eq!(next(&mut rx).await, AppEvent::Sync(SyncState::Live));
        assert_eq!(demo.list_chats().await.unwrap().len(), 8);
        assert_eq!(demo.start_login().await, Err(AppError::LoginState));

        demo.logout().await.unwrap();
        assert_eq!(
            next(&mut rx).await,
            AppEvent::Session(SessionState::LoggedOut)
        );
        assert_eq!(demo.list_chats().await, Err(AppError::NotLoggedIn));
        assert_eq!(demo.logout().await, Err(AppError::NotLoggedIn));
        // Settings are not tied to the session.
        let mut settings = demo.settings().await.unwrap();
        assert!(settings.notifications);
        settings.notifications = false;
        demo.set_settings(settings.clone()).await.unwrap();
        assert_eq!(
            wait_for(&mut rx, |e| matches!(e, AppEvent::Settings(_))).await,
            AppEvent::Settings(settings.clone())
        );
        assert_eq!(demo.snapshot().await.settings, settings);

        // A slow login can be cancelled; the script then stops.
        let (slow, _dir) = backend_with(15, |c| {
            c.start_logged_in = false;
            c.step_delay = Duration::from_secs(60);
        })
        .await;
        let mut rx = slow.subscribe();
        slow.start_login().await.unwrap();
        wait_for(&mut rx, |e| {
            matches!(e, AppEvent::LoginStep(LoginStep::Qr { .. }))
        })
        .await;
        assert!(matches!(
            slow.snapshot().await.login,
            Some(LoginStep::Qr { .. })
        ));
        slow.cancel_login().await.unwrap();
        assert_eq!(
            next(&mut rx).await,
            AppEvent::LoginStep(LoginStep::Error(LoginFailure::Cancelled))
        );
        assert_eq!(
            next(&mut rx).await,
            AppEvent::Session(SessionState::LoggedOut)
        );
        assert_eq!(slow.snapshot().await.login, None);
    }

    #[tokio::test]
    async fn keyring_states_gate_the_login() {
        let (none, _d1) = backend_with(16, |c| c.keyring = KeyringState::NoSecretService).await;
        assert_eq!(none.snapshot().await.state.session, SessionState::LoggedOut);
        assert_eq!(none.start_login().await, Err(AppError::NoSecretService));
        assert_eq!(none.unlock_keyring().await, Err(AppError::NoSecretService));

        let (locked, _d2) = backend_with(16, |c| c.keyring = KeyringState::NeedsUnlock).await;
        assert_eq!(locked.start_login().await, Err(AppError::KeyringLocked));
        let mut rx = locked.subscribe();
        locked.unlock_keyring().await.unwrap();
        assert_eq!(next(&mut rx).await, AppEvent::Keyring(KeyringState::Ready));
        assert_eq!(locked.snapshot().await.state.keyring, KeyringState::Ready);
        locked.start_login().await.unwrap();

        let (dismissed, _d3) = backend_with(16, |c| {
            c.keyring = KeyringState::NeedsUnlock;
            c.dismiss_first_unlock = true;
        })
        .await;
        assert_eq!(
            dismissed.unlock_keyring().await,
            Err(AppError::KeyringLocked)
        );
        assert_eq!(
            dismissed.snapshot().await.state.keyring,
            KeyringState::NeedsUnlock
        );
        dismissed.unlock_keyring().await.unwrap();
        assert_eq!(
            dismissed.snapshot().await.state.keyring,
            KeyringState::Ready
        );
    }

    /// Every scripted login failure ends the attempt by itself (no retry) and needs a new
    /// `start_login`; a must-upgrade answer stops the session.
    #[tokio::test]
    async fn scripted_login_failures() {
        for (failure, after_pin) in [
            (LoginFailure::Timeout, true),
            (LoginFailure::QrRejected { code: 3 }, false),
            (LoginFailure::Network, false),
            (LoginFailure::Rejected { code: 20 }, false),
            (LoginFailure::UpgradeRequired, false),
        ] {
            let (demo, _dir) = backend_with(20, |c| {
                c.start_logged_in = false;
                c.login_failure = Some(failure);
            })
            .await;
            let mut rx = demo.subscribe();
            demo.start_login().await.unwrap();
            assert_eq!(
                next(&mut rx).await,
                AppEvent::Session(SessionState::LoggingIn)
            );
            assert!(matches!(
                next(&mut rx).await,
                AppEvent::LoginStep(LoginStep::Qr { .. })
            ));
            if after_pin {
                assert!(matches!(
                    next(&mut rx).await,
                    AppEvent::LoginStep(LoginStep::Pin { .. })
                ));
            }
            assert_eq!(
                next(&mut rx).await,
                AppEvent::LoginStep(LoginStep::Error(failure))
            );
            let session = if failure == LoginFailure::UpgradeRequired {
                SessionState::UpgradeRequired
            } else {
                SessionState::LoggedOut
            };
            assert_eq!(next(&mut rx).await, AppEvent::Session(session.clone()));
            assert_eq!(demo.snapshot().await.state.session, session);
            let again = if failure == LoginFailure::UpgradeRequired {
                Err(AppError::UpgradeRequired)
            } else {
                Ok(())
            };
            assert_eq!(demo.start_login().await, again, "{failure:?}");
        }
    }

    /// `kick_after` ends the start-up session and every later one; a new login is up to the
    /// user.
    #[tokio::test]
    async fn sessions_are_kicked_after_the_configured_delay() {
        let (demo, _dir) =
            backend_with(21, |c| c.kick_after = Some(Duration::from_millis(20))).await;
        let mut rx = demo.subscribe();
        let kicked = AppEvent::Session(SessionState::Kicked {
            reason: KickReason::OtherDevice,
        });
        assert_eq!(wait_for(&mut rx, |e| *e == kicked).await, kicked);
        assert_eq!(next(&mut rx).await, AppEvent::Sync(SyncState::Idle));
        assert_eq!(demo.list_chats().await, Err(AppError::NotLoggedIn));
        assert!(demo.snapshot().await.chats.is_empty());

        demo.start_login().await.unwrap();
        wait_for(&mut rx, |e| {
            matches!(e, AppEvent::Session(SessionState::LoggedIn { .. }))
        })
        .await;
        assert_eq!(wait_for(&mut rx, |e| *e == kicked).await, kicked);
    }

    #[tokio::test]
    async fn media_fetch_writes_synthetic_files_once() {
        let (demo, dir) = backend(17).await;
        let fixtures = Fixtures::generate(17);
        let expired = |m: &Message| {
            m.metadata
                .media()
                .is_ok_and(|media| media.file_expire_timestamp.is_some())
        };
        let find = |kind: ContentType| {
            fixtures
                .messages
                .iter()
                .find(|m| {
                    m.content_type == kind
                        && !matches!(m.e2ee, E2eeState::CannotDecrypt { .. })
                        && !expired(m)
                })
                .unwrap()
                .id
        };
        let fetch = |source: MediaSource, variant: MediaVariant| {
            demo.fetch_media(MediaRequest { source, variant })
        };

        let image = fetch(
            MediaSource::Message(find(ContentType::Image)),
            MediaVariant::Full,
        )
        .await
        .unwrap();
        assert!(image.path.starts_with(dir.path()));
        assert!(image.path.is_absolute());
        assert_eq!(
            &std::fs::read(&image.path).unwrap()[..8],
            b"\x89PNG\r\n\x1a\n"
        );
        let again = fetch(
            MediaSource::Message(find(ContentType::Image)),
            MediaVariant::Full,
        )
        .await
        .unwrap();
        assert_eq!(again, image);
        let thumb = fetch(
            MediaSource::Message(find(ContentType::Image)),
            MediaVariant::Thumbnail,
        )
        .await
        .unwrap();
        assert_ne!(thumb, image);

        let audio = fetch(
            MediaSource::Message(find(ContentType::Audio)),
            MediaVariant::Full,
        )
        .await
        .unwrap();
        assert_eq!(&std::fs::read(&audio.path).unwrap()[..4], b"RIFF");
        let file = fetch(
            MediaSource::Message(find(ContentType::File)),
            MediaVariant::Full,
        )
        .await
        .unwrap();
        assert!(
            std::fs::read_to_string(&file.path)
                .unwrap()
                .contains("デモ")
        );
        let video = MediaSource::Message(find(ContentType::Video));
        assert!(fetch(video.clone(), MediaVariant::Thumbnail).await.is_ok());
        assert_eq!(
            fetch(video, MediaVariant::Full).await,
            Err(AppError::Unsupported)
        );
        assert!(matches!(
            fetch(
                MediaSource::Message(find(ContentType::Text)),
                MediaVariant::Full
            )
            .await,
            Err(AppError::Invalid(_))
        ));
        let sticker = MediaSource::Sticker {
            sticker_id: "../../etc".into(),
            hash: Some("../h".into()),
            image: StickerImage::Animation,
        };
        let sticker = fetch(sticker, MediaVariant::Full).await.unwrap();
        assert_eq!(sticker.path.parent(), Some(dir.path()));
        let has_chunk = |path: &std::path::Path, chunk: &[u8]| {
            std::fs::read(path).unwrap().windows(4).any(|w| w == chunk)
        };
        assert!(
            has_chunk(&sticker.path, b"acTL"),
            "animated stickers are APNG"
        );
        let still = MediaSource::Sticker {
            sticker_id: "1".into(),
            hash: None,
            image: StickerImage::Still,
        };
        let still = fetch(still, MediaVariant::Full).await.unwrap();
        assert!(!has_chunk(&still.path, b"acTL"));
        // Expired photos and files answer `NotFound`, as OBS answers 404.
        let gone = fixtures
            .messages
            .iter()
            .find(|m| expired(m) && !matches!(m.e2ee, E2eeState::CannotDecrypt { .. }))
            .unwrap();
        assert_eq!(
            fetch(MediaSource::Message(gone.id), MediaVariant::Full).await,
            Err(AppError::NotFound)
        );
        assert!(
            fetch(
                MediaSource::Picture(fixtures.me.mid.clone()),
                MediaVariant::Thumbnail
            )
            .await
            .is_ok()
        );
        let names: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert!(names.iter().all(|n| !n.to_string_lossy().ends_with(".tmp")));
    }

    #[tokio::test]
    async fn incoming_script_plays_every_step() {
        let (demo, _dir) = backend(18).await;
        let me = Fixtures::generate(18).me.mid;
        let mut rx = demo.subscribe();
        for _ in 0..9 {
            demo.shared.play_next().await;
        }
        let mut events = Vec::new();
        while let Ok(event) = rx.try_recv() {
            events.push(event);
        }
        let any = |pred: &dyn Fn(&DomainEvent) -> bool| {
            events
                .iter()
                .any(|e| matches!(e, AppEvent::Domain(d) if pred(d)))
        };
        assert!(any(
            &|d| matches!(d, DomainEvent::MessageUpserted(m) if m.from != me && m.content_type == ContentType::Text)
        ));
        assert!(any(
            &|d| matches!(d, DomainEvent::MessageUpserted(m) if m.content_type == ContentType::Sticker)
        ));
        assert!(any(
            &|d| matches!(d, DomainEvent::MessageUpserted(m) if m.content_type == ContentType::Image)
        ));
        assert!(any(
            &|d| matches!(d, DomainEvent::Read(m) if m.reader != me)
        ));
        assert!(any(
            &|d| matches!(d, DomainEvent::ReactionChanged { actor, .. } if *actor != me)
        ));
        assert!(any(&|d| matches!(
            d,
            DomainEvent::KeyChanged {
                fingerprint: Some(_),
                ..
            }
        )));
        assert!(any(&|d| matches!(d, DomainEvent::MessageUnsent { .. })));
        assert!(any(&|d| matches!(d, DomainEvent::MissedCall { .. })));
        assert!(
            events
                .iter()
                .any(|e| matches!(e, AppEvent::ChatListUpdated(_)))
        );

        // Logged out, the script is silent.
        demo.logout().await.unwrap();
        while rx.try_recv().is_ok() {}
        demo.shared.play_next().await;
        assert!(rx.try_recv().is_err());
    }
}
