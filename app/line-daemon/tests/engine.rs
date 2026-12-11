//! The daemon with the real engine end to end: `line_daemon::serve` over `Engine`, against
//! `mocked-server`, with gnome-keyring on a private session bus and an IPC client, one test per
//! journey of issue #49. Synthetic data and keys only; nothing reaches LINE (AGENTS.md hard
//! rule 7).

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::time::Duration;

use bytes::Bytes;
use common::keyring::Keyring;
use line_core::objects::content::keys;
use line_core::{
    AppError, AppEvent, ChatId, ClientMsgId, DomainEvent, E2eeState, HistoryCursor, HistoryRequest,
    KickReason, LoginFailure, LoginStep, MediaRequest, MediaSource, MediaVariant, Mention,
    MentionTarget, Message, MessageId, Mid, Outgoing, OutgoingContent, PickerCatalog,
    PredefinedReaction, ReactionKind, Redacted, SealVersion, SendFailure, SendState, SessionState,
    Snapshot, Sticker, StickerKind, SyncState,
};
use line_daemon::{DesktopEnv, IpcListener};
use line_ipc::{Connection, Event, RequestError};
use line_protocol::e2ee::{
    Envelope, Payload, SealedChunks, Secret32, decode_payload, group_shared_secret, open_v2,
    public_key, x25519,
};
use line_protocol::endpoint::Endpoint;
use line_protocol::identity::DeviceNames;
use line_protocol::idl::{self, OpType, Operation};
use line_protocol::thrift;
use line_service::e2ee::{SealKey, seal};
use line_service::{Engine, EngineConfig, Network, SecretKind, SecretStore as _, SessionPayload};
use mocked_server::fixtures::{self, MidKind};
use mocked_server::{Account, Fault, FaultRule, MockServer, ObsStore, Phone, RateLimit, services};
use tempfile::TempDir;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::{sleep, timeout};

/// Long enough for any step on a loaded machine.
const PATIENCE: Duration = Duration::from_secs(20);

/// A served engine and its client.
struct Running {
    engine: Engine,
    stop: oneshot::Sender<()>,
    task: JoinHandle<anyhow::Result<()>>,
    conn: Connection,
}

/// The fake LEGY with synthetic account 1 and its phone, gnome-keyring, temporary XDG
/// directories, and the daemon when it runs.
struct World {
    account: Account,
    phone: Phone,
    obs: ObsStore,
    server: MockServer,
    keyring: Keyring,
    dirs: TempDir,
    daemon: Option<Running>,
    /// The snapshot of the last connection.
    snapshot: Option<Snapshot>,
}

impl World {
    async fn new() -> World {
        let account = Account::synthetic(1);
        account.set_sync_hold(Duration::from_millis(300));
        let phone = Phone::new(&account);
        phone.set_long_polling(100, 1);
        let obs = ObsStore::new();
        let server = MockServer::builder()
            .endpoint(
                Endpoint::SecondaryQrLogin,
                services::secondary_qr_login(&phone),
            )
            .endpoint(
                Endpoint::SecondaryQrLoginPermitNotice,
                services::secondary_qr_login_permit_notice(&phone),
            )
            .endpoint(Endpoint::TokenRefresh, services::token_refresh())
            .endpoint(Endpoint::Talk, services::talk(&account))
            .endpoint(Endpoint::Sync, services::sync(&account))
            .endpoint(Endpoint::Auth, services::logout_v2())
            .endpoint(Endpoint::AuthRs, services::logout_z())
            .endpoint(Endpoint::Shop, services::shop())
            .obs(&obs)
            .cdn()
            .start()
            .await
            .expect("server starts");
        let keyring = Keyring::start().await;
        let dirs = tempfile::tempdir().unwrap();
        for dir in ["data", "cache", "config", "run", "files"] {
            let path = dirs.path().join(dir);
            std::fs::create_dir(&path).unwrap();
            std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o700))
                .unwrap();
        }
        World {
            account,
            phone,
            obs,
            server,
            keyring,
            dirs,
            daemon: None,
            snapshot: None,
        }
    }

    /// A started world, logged in and live.
    async fn logged_in() -> World {
        let mut w = World::new().await;
        w.start_daemon().await;
        w.login().await;
        w
    }

    fn dir(&self, name: &str) -> PathBuf {
        self.dirs.path().join(name)
    }

    /// Starts the engine and `serve`, connects a client and takes its snapshot.
    async fn start_daemon(&mut self) {
        let config = EngineConfig {
            data_dir: self.dir("data"),
            cache_dir: self.dir("cache"),
            network: Network::Custom {
                host: format!("127.0.0.1:{}", self.server.addr().port()),
                ca_pem: self.server.ca_pem().to_owned(),
            },
            secrets: self.keyring.store(),
            device_names: DeviceNames::from_raw(Some("synthetic-host"), None),
        };
        let engine = Engine::start(config).await;
        let socket = self.dir("run").join("daemon.sock");
        let listener = IpcListener::open(&socket).unwrap();
        let (stop, stopped) = oneshot::channel::<()>();
        let desktop = DesktopEnv {
            session_bus: None,
            config_dir: Some(self.dir("config")),
        };
        let task = tokio::spawn(line_daemon::serve(
            engine.clone(),
            listener,
            async {
                let _ = stopped.await;
            },
            desktop,
        ));
        let mut conn = timeout(PATIENCE, line_ipc::connect(&socket, "engine-test"))
            .await
            .expect("connect in time")
            .expect("connects");
        let frame = timeout(PATIENCE, conn.events.recv())
            .await
            .expect("the snapshot arrives in time")
            .expect("connected");
        let Event::Snapshot(snapshot) = frame.event else {
            panic!("the first event is not the snapshot");
        };
        self.snapshot = Some(*snapshot);
        self.daemon = Some(Running {
            engine,
            stop,
            task,
            conn,
        });
    }

    /// Stops `serve` and the engine.
    async fn stop_daemon(&mut self) {
        let running = self.daemon.take().expect("the daemon runs");
        drop(running.conn);
        let _ = running.stop.send(());
        running.task.await.unwrap().unwrap();
        running.engine.shutdown().await;
    }

    fn conn(&mut self) -> &mut Connection {
        &mut self.daemon.as_mut().expect("the daemon runs").conn
    }

    fn client(&self) -> &line_ipc::Client {
        &self.daemon.as_ref().expect("the daemon runs").conn.client
    }

    /// The next engine event that `pick` maps to `Some`, skipping the rest.
    async fn wait_for<T>(&mut self, mut pick: impl FnMut(&AppEvent) -> Option<T>) -> T {
        let conn = self.conn();
        timeout(PATIENCE, async {
            loop {
                let frame = conn.events.recv().await.expect("the daemon is connected");
                if let Event::App(event) = &frame.event
                    && let Some(found) = pick(event)
                {
                    return found;
                }
            }
        })
        .await
        .expect("the event arrives in time")
    }

    /// Waits for exactly `event`.
    async fn wait_event(&mut self, event: AppEvent) {
        self.wait_for(|e| (*e == event).then_some(())).await;
    }

    /// QR, scan, PIN, entry; returns once the session is live.
    async fn login(&mut self) {
        self.client().start_login().await.unwrap();
        let url = self.wait_for(qr).await;
        assert!(self.phone.scan(&url));
        let pin = self.wait_for(pin).await;
        assert!(self.phone.enter_pin(&pin));
        self.wait_for(logged_in).await;
        self.wait_event(AppEvent::Sync(SyncState::Live)).await;
    }

    /// The stored `session` item of the only account.
    async fn session_item(&self) -> SessionPayload {
        let store = self.keyring.store();
        let [account] = store
            .accounts(SecretKind::Session)
            .await
            .unwrap()
            .try_into()
            .expect("one account");
        let secret = store
            .get(&account, SecretKind::Session)
            .await
            .unwrap()
            .expect("a session item");
        SessionPayload::decode(&secret).unwrap()
    }

    fn me(&self) -> Mid {
        Mid::parse(&self.account.mid()).unwrap()
    }

    /// The 1:1 chat with friend 2.
    fn peer(&self) -> ChatId {
        ChatId::parse(&fixtures::mid(MidKind::User, 2)).unwrap()
    }

    /// The member group.
    fn group(&self) -> ChatId {
        ChatId::parse(&self.account.member_chat_mids()[0]).unwrap()
    }

    /// Newest history page of `chat`.
    async fn history(&self, chat: &ChatId) -> Vec<Message> {
        self.client()
            .load_history(HistoryRequest {
                chat: chat.clone(),
                before: None,
                limit: 50,
            })
            .await
            .unwrap()
            .messages
    }

    /// A message of `chat` from someone else.
    async fn peer_message(&self, chat: &ChatId) -> Message {
        let me = self.me();
        self.history(chat)
            .await
            .into_iter()
            .rev()
            .find(|m| m.from != me)
            .expect("a message from someone else")
    }

    /// Sends `content` to `chat` and waits until it is sent; returns the local copy.
    async fn send(&mut self, chat: &ChatId, content: OutgoingContent) -> Message {
        self.send_reply(chat, content, None).await
    }

    async fn send_reply(
        &mut self,
        chat: &ChatId,
        content: OutgoingContent,
        reply_to: Option<MessageId>,
    ) -> Message {
        let id = ClientMsgId::new_random();
        self.client()
            .send_message(Outgoing {
                client_msg_id: id,
                chat: chat.clone(),
                content,
                reply_to,
            })
            .await
            .unwrap();
        self.wait_for(|e| match e {
            AppEvent::Domain(DomainEvent::MessageUpserted(m)) if m.client_msg_id == Some(id) => {
                Some(m.clone())
            }
            AppEvent::Outbox(entry)
                if entry.outgoing.client_msg_id == id
                    && matches!(entry.state, SendState::Failed { .. }) =>
            {
                panic!("the send failed: {:?}", entry.state)
            }
            _ => None,
        })
        .await
    }

    /// Waits for the stored message `id`.
    async fn wait_message(&mut self, id: &str) -> Message {
        self.wait_for(|e| match e {
            AppEvent::Domain(DomainEvent::MessageUpserted(m)) if m.id.to_string() == id => {
                Some(m.clone())
            }
            _ => None,
        })
        .await
    }

    /// Delivers `text` as message `n` from friend `from` to `to`, sealed v2 with `secret`
    /// and `key_ids`; returns its id.
    fn deliver_sealed(
        &self,
        n: u64,
        (from, to, to_kind): (u64, &str, MidKind),
        secret: Secret32,
        (sender_key_id, receiver_key_id): (i32, i32),
        text: &str,
    ) -> String {
        let from = fixtures::mid(MidKind::User, from);
        let key = SealKey {
            version: line_protocol::e2ee::SealVersion::V2,
            secret,
            sender_key_id,
            receiver_key_id,
            allowed_types: BTreeSet::new(),
        };
        let payload = Payload::Text {
            text: text.into(),
            replace: None,
        };
        let mut message = fixtures::text_message(n, &from, to, to_kind);
        message.text = None;
        message.chunks = Some(
            seal(&key, 1, to, &from, 0, &payload)
                .unwrap()
                .into_iter()
                .map(Bytes::from)
                .collect(),
        );
        message.content_metadata = Some(BTreeMap::from([
            ("e2eeVersion".to_owned(), "2".to_owned()),
            ("contentType".to_owned(), "0".to_owned()),
        ]));
        let id = message.id.clone().unwrap();
        self.account.deliver(message);
        id
    }

    /// Queues operation `ty` with its params at the next revision.
    fn push(&self, ty: OpType, params: [Option<String>; 3]) {
        let [param1, param2, param3] = params;
        self.account.push_operation(Operation {
            revision: Some(self.account.last_op_revision() + 1),
            created_time: Some(fixtures::time_millis(6000)),
            r#type: Some(ty),
            param1,
            param2,
            param3,
            ..Operation::default()
        });
    }

    /// The last `sendMessage` as the server got it.
    fn last_sent(&self) -> idl::Message {
        self.account.sent().last().expect("a sendMessage").1.clone()
    }

    /// Thrift method names called on `endpoint`, in order.
    fn methods(&self, endpoint: Endpoint) -> Vec<String> {
        self.server
            .requests()
            .into_iter()
            .filter(|r| r.path == endpoint.path())
            .map(|r| {
                thrift::decode_call(endpoint.proto(), &r.body)
                    .expect("a Thrift call")
                    .name
            })
            .collect()
    }

    /// The picker once `ready` accepts it.
    async fn picker_when(&self, ready: impl Fn(&PickerCatalog) -> bool) -> PickerCatalog {
        timeout(PATIENCE, async {
            loop {
                let catalog = self.client().picker().await.unwrap();
                if ready(&catalog) {
                    return catalog;
                }
                sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("the picker is ready in time")
    }

    /// A local file to send.
    fn file(&self, name: &str, data: &[u8]) -> PathBuf {
        let path = self.dir("files").join(name);
        std::fs::write(&path, data).unwrap();
        path
    }

    /// Stops what still runs; every test ends with it.
    async fn finish(mut self) {
        if self.daemon.is_some() {
            self.stop_daemon().await;
        }
    }
}

fn qr(event: &AppEvent) -> Option<String> {
    match event {
        AppEvent::LoginStep(LoginStep::Qr { url }) => Some(url.expose().clone()),
        _ => None,
    }
}

fn pin(event: &AppEvent) -> Option<String> {
    match event {
        AppEvent::LoginStep(LoginStep::Pin { pin }) => Some(pin.expose().clone()),
        _ => None,
    }
}

fn logged_in(event: &AppEvent) -> Option<line_core::Profile> {
    match event {
        AppEvent::Session(SessionState::LoggedIn { me }) => Some(me.clone()),
        _ => None,
    }
}

fn text(body: &str) -> OutgoingContent {
    OutgoingContent::Text {
        text: Redacted::new(body.to_owned()),
        mentions: Vec::new(),
        sticons: Vec::new(),
    }
}

/// Opens the sealed v2 text `sent` by `from` with `secret`, as its receiver would.
fn open_text(
    sent: &idl::Message,
    from: &str,
    secret: &Secret32,
    (sender, receiver): (i32, i32),
) -> String {
    let chunks: Vec<Vec<u8>> = sent
        .chunks
        .as_ref()
        .expect("sealed")
        .iter()
        .map(|chunk| chunk.to_vec())
        .collect();
    let chunks = SealedChunks::from_wire(&chunks).unwrap();
    let envelope = Envelope {
        to: sent.to.as_deref().unwrap(),
        from,
        sender_key_id: sender,
        receiver_key_id: receiver,
        content_type: 0,
    };
    let plaintext = open_v2(secret, &envelope, &chunks).expect("the receiver opens it");
    let Payload::Text { text, .. } = decode_payload(0, &plaintext).unwrap() else {
        panic!("not a text payload");
    };
    text
}

#[tokio::test(flavor = "multi_thread")]
async fn qr_and_pin_login_stores_credentials_and_syncs() {
    let mut w = World::new().await;
    w.start_daemon().await;
    assert!(!w.snapshot.as_ref().unwrap().state.demo);
    w.client().start_login().await.unwrap();
    let mut steps = Vec::new();
    loop {
        let step = w
            .wait_for(|e| match e {
                AppEvent::LoginStep(step) => Some(step.clone()),
                _ => None,
            })
            .await;
        match &step {
            LoginStep::Qr { url } => assert!(w.phone.scan(url.expose())),
            LoginStep::Pin { pin } => assert!(w.phone.enter_pin(pin.expose())),
            LoginStep::Done { .. } => {}
            LoginStep::Error(failure) => panic!("the login failed: {failure:?}"),
        }
        let done = matches!(step, LoginStep::Done { .. });
        steps.push(std::mem::discriminant(&step));
        if done {
            break;
        }
    }
    let expected = [
        LoginStep::Qr {
            url: Redacted::new(String::new()),
        },
        LoginStep::Pin {
            pin: Redacted::new(String::new()),
        },
        LoginStep::Done {
            me: line_core::Profile {
                mid: w.me(),
                display_name: String::new(),
                status_message: None,
                picture_path: None,
                region_code: None,
            },
        },
    ]
    .map(|step| std::mem::discriminant(&step));
    assert_eq!(steps, expected);
    w.wait_event(AppEvent::Sync(SyncState::Live)).await;

    let store = w.keyring.store();
    let [account] = store
        .accounts(SecretKind::DbKey)
        .await
        .unwrap()
        .try_into()
        .expect("one local account");
    for kind in [SecretKind::Session, SecretKind::E2eeSelf] {
        assert_eq!(store.accounts(kind).await.unwrap(), [account], "{kind:?}");
    }
    let payload = w.session_item().await;
    assert!(payload.certificate.is_some());
    assert!(payload.tokens.is_some());
    assert_eq!(payload.mid, w.me());

    let chats: Vec<ChatId> = w
        .client()
        .list_chats()
        .await
        .unwrap()
        .into_iter()
        .map(|entry| entry.chat)
        .collect();
    assert!(chats.contains(&w.peer()), "{chats:?}");
    assert!(chats.contains(&w.group()), "{chats:?}");
    w.finish().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn forced_logout_then_certificate_login_skips_the_pin() {
    let mut w = World::logged_in().await;
    w.server
        .faults()
        .push(FaultRule::new(Fault::not_authorized_device()).path(Endpoint::Sync.path()));
    w.wait_event(AppEvent::Session(SessionState::Kicked {
        reason: KickReason::Revoked,
    }))
    .await;
    let payload = w.session_item().await;
    assert!(payload.certificate.is_some());
    assert_eq!(payload.tokens, None);

    let before = w.methods(Endpoint::SecondaryQrLogin).len();
    w.client().start_login().await.unwrap();
    let url = w.wait_for(qr).await;
    assert!(w.phone.scan(&url));
    let step = w
        .wait_for(|e| match e {
            AppEvent::LoginStep(step @ (LoginStep::Pin { .. } | LoginStep::Done { .. })) => {
                Some(step.clone())
            }
            AppEvent::LoginStep(LoginStep::Error(failure)) => panic!("failed: {failure:?}"),
            _ => None,
        })
        .await;
    assert!(matches!(step, LoginStep::Done { .. }), "{step:?}");
    let second = w.methods(Endpoint::SecondaryQrLogin).split_off(before);
    assert!(
        second.iter().any(|m| m == "verifyCertificate"),
        "{second:?}"
    );
    assert!(!second.iter().any(|m| m == "createPinCode"), "{second:?}");
    w.finish().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn rejected_refresh_kicks_the_session() {
    let mut w = World::logged_in().await;
    let peer = w.peer();
    let message = w.peer_message(&peer).await;
    let tokens = w.session_item().await.tokens.unwrap();
    w.server.tokens().expire(tokens.access_token.expose());
    w.server
        .tokens()
        .revoke_refresh(tokens.refresh_token.expose());
    // The read receipt meets the refused refresh (or the sync loop does first).
    let _ = w.client().mark_read(peer, message.id).await;
    w.wait_event(AppEvent::Session(SessionState::Kicked {
        reason: KickReason::Revoked,
    }))
    .await;
    assert_eq!(w.session_item().await.tokens, None);
    w.finish().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn expired_token_is_refreshed_and_persisted() {
    let mut w = World::logged_in().await;
    let old = w.session_item().await.tokens.unwrap().access_token;
    w.server.tokens().expire(old.expose());
    let peer = w.peer();
    w.send(&peer, text("期限切れのあと")).await;
    let new = timeout(PATIENCE, async {
        loop {
            let access = w.session_item().await.tokens.unwrap().access_token;
            if access != old {
                return access;
            }
            sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the new token is stored");
    timeout(PATIENCE, async {
        while !w.server.tokens().reported().contains(new.expose()) {
            sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the new token is reported");
    w.finish().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn restart_resumes_session_and_cursor() {
    let mut w = World::logged_in().await;
    let polls = w.account.sync_requests();
    let revision = polls.last().unwrap().last_revision;
    w.stop_daemon().await;

    let before = w.account.sync_requests().len();
    let peer = fixtures::mid(MidKind::User, 2);
    let mut message = fixtures::text_message(5001, &peer, &w.account.mid(), MidKind::User);
    message.content_metadata = Some(BTreeMap::new());
    let delivered = message.id.clone().unwrap();
    w.account.deliver(message);

    w.start_daemon().await;
    assert!(
        matches!(
            w.snapshot.as_ref().unwrap().state.session,
            SessionState::LoggedIn { .. }
        ),
        "{:?}",
        w.snapshot.as_ref().unwrap().state.session
    );
    w.wait_message(&delivered).await;
    assert_eq!(w.account.sync_requests()[before].last_revision, revision);
    let bootstraps = w
        .methods(Endpoint::Talk)
        .into_iter()
        .filter(|m| m == "getLastOpRevision")
        .count();
    assert_eq!(bootstraps, 1);
    w.finish().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn sealed_one_to_one_text_both_directions() {
    let mut w = World::logged_in().await;
    let me = w.account.mid();
    let ours = Secret32::from_bytes(fixtures::identity_private_key(1, 2));
    let friend = Secret32::from_bytes(fixtures::identity_private_key(2, 1));
    let secret = x25519(&friend, &public_key(&ours).unwrap()).unwrap();
    let ids = (fixtures::key_id(1), fixtures::key_id(2));
    let incoming = w.deliver_sealed(5002, (2, &me, MidKind::User), secret, ids, "こんにちは");
    let received = w.wait_message(&incoming).await;
    assert_eq!(received.e2ee, E2eeState::Sealed(SealVersion::V2));
    assert_eq!(received.text.unwrap().expose(), "こんにちは");

    let peer = w.peer();
    let sent = w.send(&peer, text("お返事です")).await;
    assert_eq!(sent.e2ee, E2eeState::Sealed(SealVersion::V2));
    let wire = w.last_sent();
    let secret = x25519(&friend, &public_key(&ours).unwrap()).unwrap();
    let opened = open_text(
        &wire,
        &w.account.mid(),
        &secret,
        (fixtures::key_id(2), fixtures::key_id(1)),
    );
    assert_eq!(opened, "お返事です");
    w.finish().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn sealed_group_text_both_directions() {
    let mut w = World::logged_in().await;
    let chat = w.group();
    let group_key = Secret32::from_bytes(w.account.group_private_key(chat.as_str(), 1).unwrap());
    let friend = Secret32::from_bytes(fixtures::identity_private_key(2, 1));
    let secret = group_shared_secret(&group_key, &public_key(&friend).unwrap()).unwrap();
    let incoming = w.deliver_sealed(
        5003,
        (2, chat.as_str(), MidKind::Group),
        secret,
        (fixtures::key_id(1), 1),
        "集合",
    );
    let received = w.wait_message(&incoming).await;
    assert_eq!(received.e2ee, E2eeState::Sealed(SealVersion::V2));
    assert_eq!(received.text.unwrap().expose(), "集合");

    w.send(&chat, text("了解")).await;
    let ours = Secret32::from_bytes(fixtures::identity_private_key(1, 2));
    let secret = group_shared_secret(&group_key, &public_key(&ours).unwrap()).unwrap();
    let opened = open_text(
        &w.last_sent(),
        &w.account.mid(),
        &secret,
        (fixtures::key_id(2), 1),
    );
    assert_eq!(opened, "了解");
    w.finish().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn reply_and_mention_reach_line() {
    let mut w = World::logged_in().await;
    let peer = w.peer();
    let target = w.peer_message(&peer).await;
    let friend = Mid::parse(&fixtures::mid(MidKind::User, 2)).unwrap();
    let content = OutgoingContent::Text {
        text: Redacted::new("@ともだち 見て".to_owned()),
        mentions: vec![Mention {
            start: 0,
            end: 5,
            target: MentionTarget::User(friend.clone()),
        }],
        sticons: Vec::new(),
    };
    w.send_reply(&peer, content, Some(target.id)).await;
    let wire = w.last_sent();
    assert_eq!(
        wire.related_message_id.as_deref(),
        Some(target.id.to_string().as_str())
    );
    assert_eq!(
        wire.message_relation_type,
        Some(idl::MessageRelationType::REPLY)
    );
    let mention = wire
        .content_metadata
        .as_ref()
        .and_then(|m| m.get(keys::MENTION))
        .expect("MENTION stays plaintext");
    assert!(mention.contains(friend.as_str()), "{mention}");
    w.finish().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn picker_lists_owned_packages() {
    let w = World::logged_in().await;
    let catalog = w
        .picker_when(|c| !c.stickers.is_empty() && !c.emojis.is_empty())
        .await;
    let ids: Vec<&str> = catalog
        .stickers
        .iter()
        .map(|p| p.package_id.as_str())
        .collect();
    let expected: Vec<String> = (1..=6).map(fixtures::sticker_product_id).collect();
    assert_eq!(ids, expected);
    let kinds: Vec<StickerKind> = catalog.stickers.iter().map(|p| p.kind).collect();
    assert_eq!(
        kinds,
        [
            StickerKind::Static,
            StickerKind::Animated,
            StickerKind::Sound,
            StickerKind::AnimatedSound,
            StickerKind::Popup,
            StickerKind::PopupSound,
        ]
    );
    let orders: Vec<String> = (1..=8).map(|n| format!("{n:03}")).collect();
    assert_eq!(catalog.emojis.len(), 2);
    for product in &catalog.emojis {
        assert_eq!(product.emojis, orders);
    }
    w.finish().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn stickers_feed_recent_lists() {
    let mut w = World::logged_in().await;
    let catalog = w.picker_when(|c| !c.stickers.is_empty()).await;
    let package = &catalog.stickers[0];
    let sticker = package.sticker(&package.stickers[0]);
    let peer = w.peer();
    w.send(&peer, OutgoingContent::Sticker(sticker.clone()))
        .await;
    let wire = w.last_sent();
    assert_eq!(wire.content_type, Some(idl::ContentType::STICKER));
    let metadata = wire.content_metadata.unwrap_or_default();
    for key in [keys::STKPKGID, keys::STKID, keys::STKVER, keys::STKHASH] {
        assert!(metadata.contains_key(key), "{key} missing: {metadata:?}");
    }
    let catalog = w.picker_when(|c| !c.recent_used.is_empty()).await;
    assert_eq!(catalog.recent_used[0], sticker);

    let friend = fixtures::mid(MidKind::User, 2);
    let mut message = fixtures::text_message(5004, &friend, &w.account.mid(), MidKind::User);
    message.text = None;
    message.content_type = Some(idl::ContentType::STICKER);
    message.content_metadata = Some(BTreeMap::from([
        (keys::STKPKGID.to_owned(), "90000003".to_owned()),
        (keys::STKID.to_owned(), "900003001".to_owned()),
        (keys::STKVER.to_owned(), "1".to_owned()),
    ]));
    let delivered = message.id.clone().unwrap();
    w.account.deliver(message);
    w.wait_message(&delivered).await;
    let catalog = w.client().picker().await.unwrap();
    assert_eq!(
        catalog.recent_received.first(),
        Some(&Sticker {
            package_id: "90000003".into(),
            sticker_id: "900003001".into(),
            version: Some("1".into()),
            text: None,
            option: None,
            hash: None,
        })
    );
    w.finish().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn sealed_media_round_trip() {
    let mut w = World::logged_in().await;
    let peer = w.peer();
    type Make = fn(PathBuf) -> OutgoingContent;
    let cases: [(Make, &str, &str); 3] = [
        (|path| OutgoingContent::Image { path }, "写真.png", "emi"),
        (|path| OutgoingContent::Video { path }, "動画.mp4", "emv"),
        (|path| OutgoingContent::File { path }, "資料.txt", "emf"),
    ];
    for (n, (make, name, sid)) in cases.into_iter().enumerate() {
        let data = fixtures::image_bytes(n as u64 + 1, 20_000);
        let sent = w.send(&peer, make(w.file(name, &data))).await;
        assert!(
            w.obs
                .uploads()
                .iter()
                .any(|u| u.path.starts_with(&format!("/r/talk/{sid}/"))),
            "no {sid} upload"
        );
        let file = w
            .client()
            .fetch_media(MediaRequest {
                source: MediaSource::Message(sent.id),
                variant: MediaVariant::Full,
            })
            .await
            .unwrap();
        assert_eq!(std::fs::read(&file.path).unwrap(), data, "{name}");
    }
    w.finish().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn reactions_both_directions() {
    let mut w = World::logged_in().await;
    let peer = w.peer();
    let target = w.peer_message(&peer).await;
    let me = w.me();
    w.client()
        .react(target.id, PredefinedReaction::Love)
        .await
        .unwrap();
    assert_eq!(
        w.account.reaction(&target.id.to_string()),
        Some(PredefinedReaction::Love.to_i32())
    );
    let actor = w
        .wait_for(|e| match e {
            AppEvent::Domain(DomainEvent::ReactionChanged {
                message,
                actor,
                reaction: Some(_),
                ..
            }) if *message == target.id => Some(actor.clone()),
            _ => None,
        })
        .await;
    assert_eq!(actor, me);
    w.client().unreact(target.id).await.unwrap();
    assert_eq!(w.account.reaction(&target.id.to_string()), None);

    let friend = fixtures::mid(MidKind::User, 2);
    w.push(
        OpType::NOTIFIED_SEND_REACTION,
        [
            Some(target.id.to_string()),
            Some(format!(
                r#"{{"chatMid":"{}","curr":{{"predefinedReactionType":3}}}}"#,
                w.account.mid()
            )),
            Some(friend.clone()),
        ],
    );
    let (actor, reaction) = w
        .wait_for(|e| match e {
            AppEvent::Domain(DomainEvent::ReactionChanged {
                message,
                actor,
                reaction,
                ..
            }) if *message == target.id && actor.as_str() != me.as_str() => {
                Some((actor.clone(), reaction.clone()))
            }
            _ => None,
        })
        .await;
    assert_eq!(actor.as_str(), friend);
    assert!(matches!(reaction, Some(ReactionKind::Predefined(_))));
    w.finish().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn read_receipts_both_directions() {
    let mut w = World::logged_in().await;
    let peer = w.peer();
    let target = w.peer_message(&peer).await;
    let me = w.me();
    w.client().mark_read(peer.clone(), target.id).await.unwrap();
    assert!(
        w.account
            .read_marks()
            .contains(&(peer.as_str().to_owned(), target.id.to_string()))
    );
    let reader = w
        .wait_for(|e| match e {
            AppEvent::Domain(DomainEvent::Read(marker)) if marker.up_to == target.id => {
                Some(marker.reader.clone())
            }
            _ => None,
        })
        .await;
    assert_eq!(reader, me);

    let ours = w.send(&peer, text("読んでね")).await;
    let friend = fixtures::mid(MidKind::User, 2);
    w.push(
        OpType::NOTIFIED_READ_MESSAGE,
        [
            Some(friend.clone()),
            Some(friend.clone()),
            Some(ours.id.to_string()),
        ],
    );
    let reader = w
        .wait_for(|e| match e {
            AppEvent::Domain(DomainEvent::Read(marker)) if marker.up_to == ours.id => {
                Some(marker.reader.clone())
            }
            _ => None,
        })
        .await;
    assert_eq!(reader.as_str(), friend);
    w.finish().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn unsent_messages_stay_in_history() {
    let mut w = World::logged_in().await;
    let peer = w.peer();
    let ours = w.send(&peer, text("取り消すメッセージ")).await;
    w.client().unsend(ours.id).await.unwrap();
    assert!(w.account.unsent().contains(&ours.id.to_string()));
    w.wait_event(AppEvent::Domain(DomainEvent::MessageUnsent {
        chat: peer.clone(),
        message: ours.id,
    }))
    .await;

    let theirs = w.peer_message(&peer).await;
    w.push(
        OpType::NOTIFIED_DESTROY_MESSAGE,
        [
            Some(peer.as_str().to_owned()),
            Some(theirs.id.to_string()),
            None,
        ],
    );
    w.wait_event(AppEvent::Domain(DomainEvent::MessageUnsent {
        chat: peer.clone(),
        message: theirs.id,
    }))
    .await;
    let history = w.history(&peer).await;
    for gone in [ours.id, theirs.id] {
        let message = history
            .iter()
            .find(|m| m.id == gone)
            .expect("an unsent message stays in the history");
        assert!(message.unsent);
    }
    w.finish().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn history_pages_back_to_the_first_message() {
    let mut w = World::new().await;
    let friend = fixtures::mid(MidKind::User, 3);
    for n in 5001..=5130 {
        w.account.deliver(fixtures::text_message(
            n,
            &friend,
            &w.account.mid(),
            MidKind::User,
        ));
    }
    let last: i64 = fixtures::message_id(5130).parse().unwrap();
    w.account.set_last_seen(&friend, last);
    w.start_daemon().await;
    w.login().await;

    let chat = ChatId::parse(&friend).unwrap();
    let mut before: Option<HistoryCursor> = None;
    let mut ids = Vec::new();
    let mut sizes = Vec::new();
    loop {
        let page = w
            .client()
            .load_history(HistoryRequest {
                chat: chat.clone(),
                before,
                limit: 50,
            })
            .await
            .unwrap();
        sizes.push(page.messages.len());
        // Each page is oldest first; pages go back in time.
        let page_ids: Vec<i64> = page.messages.iter().map(|m| m.id.get()).collect();
        assert!(page_ids.is_sorted(), "{page_ids:?}");
        ids.splice(0..0, page_ids);
        match page.older {
            Some(cursor) => before = Some(cursor),
            None => break,
        }
        assert!(sizes.len() < 5, "too many pages: {sizes:?}");
    }
    assert_eq!(sizes, [50, 50, 30]);
    let expected: Vec<i64> = (5001..=5130)
        .map(|n| fixtures::message_id(n).parse().unwrap())
        .collect();
    assert_eq!(ids, expected);
    w.finish().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn must_upgrade_at_login() {
    let mut w = World::new().await;
    w.start_daemon().await;
    w.phone.require_upgrade();
    w.client().start_login().await.unwrap();
    w.wait_event(AppEvent::LoginStep(LoginStep::Error(
        LoginFailure::UpgradeRequired,
    )))
    .await;
    w.wait_event(AppEvent::Session(SessionState::UpgradeRequired))
        .await;
    assert!(matches!(
        w.client().start_login().await,
        Err(RequestError::Daemon(AppError::UpgradeRequired))
    ));
    w.finish().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn must_upgrade_mid_session() {
    let mut w = World::logged_in().await;
    w.server.faults().push(
        FaultRule::new(Fault::must_upgrade())
            .path(Endpoint::Talk.path())
            .method("getProfile"),
    );
    w.push(OpType::UPDATE_PROFILE, [None, None, None]);
    w.wait_event(AppEvent::Session(SessionState::UpgradeRequired))
        .await;
    w.finish().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn rate_limited_send_pauses_commands() {
    let mut w = World::logged_in().await;
    let peer = w.peer();
    let target = w.peer_message(&peer).await;
    w.server.faults().push(
        FaultRule::new(Fault::rate_limit(RateLimit::ExcessiveAccess))
            .path(Endpoint::Talk.path())
            .method("sendMessage"),
    );
    let id = ClientMsgId::new_random();
    w.client()
        .send_message(Outgoing {
            client_msg_id: id,
            chat: peer.clone(),
            content: text("混雑中"),
            reply_to: None,
        })
        .await
        .unwrap();
    let failure = w
        .wait_for(|e| match e {
            AppEvent::Outbox(entry) if entry.outgoing.client_msg_id == id => match entry.state {
                SendState::Failed { reason } => Some(reason),
                _ => None,
            },
            _ => None,
        })
        .await;
    assert_eq!(failure, SendFailure::RateLimited);
    assert!(matches!(
        w.client().react(target.id, PredefinedReaction::Love).await,
        Err(RequestError::Daemon(AppError::RateLimited))
    ));
    assert_eq!(w.account.reaction(&target.id.to_string()), None);
    w.finish().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn rate_limited_sync_goes_offline_for_minutes() {
    let mut w = World::logged_in().await;
    w.server.faults().push(
        FaultRule::new(Fault::rate_limit(RateLimit::ExcessiveAccess)).path(Endpoint::Sync.path()),
    );
    let wait = w
        .wait_for(|e| match e {
            AppEvent::Sync(SyncState::Offline { retry_in_secs }) => Some(*retry_in_secs),
            _ => None,
        })
        .await
        .expect("a retry is scheduled");
    assert!((240..=360).contains(&wait), "{wait}");
    w.finish().await;
}
