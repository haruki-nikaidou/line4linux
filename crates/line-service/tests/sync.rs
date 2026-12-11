//! The sync loop end to end: `LongPollSource` over `LineClient` and `LegyTransport` against
//! `mocked-server`'s `/SYNC4`, into a SQLCipher store (docs/src/prepare/line-protocol.md
//! §5.3–§5.6, §9.3). Synthetic data only.

use std::ops::RangeInclusive;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use line_api::{LineClient, LogoutReason, SessionSink, TalkApi as _, TokenSink, Tokens};
use line_core::{
    ChatId, ContentMetadata, ContentType, DomainEvent, E2eeState, Message, Mid, Redacted,
    SyncState, Timestamp,
};
use line_protocol::endpoint::Endpoint;
use line_protocol::identity::{DeviceNames, IdentityProfile};
use line_protocol::idl::{Operation, SyncTriggerReason};
use line_protocol::transport::LegyTransport;
use line_service::{
    AccountId, DB_FILE_NAME, DbKey, FakeSyncHandler, LongPollSource, MessageRepo as _, Resync,
    SqlStore, SyncChange, SyncExit, SyncLog, SyncLoop, SyncRepo as _,
};
use mocked_server::fixtures::{self, MidKind};
use mocked_server::{Account, Fault, FaultRule, MockServer, services};
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio::time::{sleep, timeout};

/// Long enough for any step of these tests on a loaded machine.
const PATIENCE: Duration = Duration::from_secs(30);

struct NoSink;

#[async_trait]
impl TokenSink for NoSink {
    async fn persist(&self, _: &Redacted<String>) {}
}

#[async_trait]
impl SessionSink for NoSink {
    async fn refreshed(&self, _: &Tokens) {}
}

fn profile() -> IdentityProfile {
    IdentityProfile::desktop_win(DeviceNames::from_raw(Some("synthetic-host"), None))
}

/// Decodes a `RECEIVE_MESSAGE` operation into its message, as the real mapping will.
fn decode(op: &Operation) -> Option<SyncChange> {
    let message = op.message.as_ref()?;
    let from = Mid::parse(message.from.as_deref()?).ok()?;
    let at = Timestamp::from_millis(message.created_time?);
    Some(SyncChange {
        at,
        event: DomainEvent::MessageUpserted(Message {
            id: message.id.as_deref()?.parse().ok()?,
            chat: ChatId::new(from.clone()).ok()?,
            from,
            to: Mid::parse(message.to.as_deref()?).ok()?,
            created_at: at,
            content_type: ContentType::Text,
            text: message.text.clone().map(Redacted::new),
            metadata: ContentMetadata::new(),
            rich: None,
            related: None,
            reactions: Vec::new(),
            read_count: None,
            e2ee: E2eeState::Plain,
            unsent: false,
            client_msg_id: None,
        }),
    })
}

fn revisions(log: &SyncLog) -> Vec<i64> {
    log.decoded.iter().map(|op| op.revision.unwrap()).collect()
}

struct World {
    server: MockServer,
    account: Account,
    client: Arc<LineClient<Arc<LegyTransport>>>,
    path: PathBuf,
    key: DbKey,
    id: AccountId,
    _dir: tempfile::TempDir,
}

/// The fake LEGY with a synthetic account (last op revision 100, idle polls held for
/// 300 ms), a client with a session, and an empty database path.
async fn world() -> World {
    let account = Account::synthetic(1);
    account.set_sync_hold(Duration::from_millis(300));
    let server = MockServer::builder()
        .endpoint(Endpoint::TokenRefresh, services::token_refresh())
        .endpoint(Endpoint::Talk, services::talk(&account))
        .endpoint(Endpoint::Sync, services::sync(&account))
        .start()
        .await
        .expect("server starts");
    let transport = Arc::new(
        LegyTransport::builder(profile())
            .hosts([format!("127.0.0.1:{}", server.addr().port())])
            .trust_only(server.ca_pem())
            .build()
            .expect("transport builds"),
    );
    let client = Arc::new(LineClient::new(transport, &profile(), Arc::new(NoSink)));
    let tokens = server.tokens().issue();
    client.resume(
        Redacted::new(tokens.access),
        Redacted::new(tokens.refresh),
        None,
    );
    let dir = tempfile::tempdir().unwrap();
    World {
        server,
        account,
        client,
        path: dir.path().join("line4linux").join(DB_FILE_NAME),
        key: DbKey::generate(),
        id: AccountId::new_random(),
        _dir: dir,
    }
}

struct Running {
    stop: watch::Sender<bool>,
    task: JoinHandle<SyncExit>,
    handler: FakeSyncHandler,
    store: SqlStore,
}

impl World {
    async fn open(&self) -> SqlStore {
        SqlStore::open(&self.path, &self.key, &self.id)
            .await
            .expect("store opens")
    }

    /// Starts a loop on the database, as the daemon does at start-up.
    async fn start(&self) -> Running {
        let store = self.open().await;
        let handler = FakeSyncHandler::with_decoder(decode);
        let (stop, shutdown) = watch::channel(false);
        let sync = SyncLoop::new(
            LongPollSource::new(self.client.clone()),
            store.clone(),
            handler.clone(),
            self.client.clone(),
        );
        Running {
            stop,
            task: tokio::spawn(sync.run(shutdown)),
            handler,
            store,
        }
    }

    /// Delivers text messages `numbers` from the first friend; returns their revisions.
    fn deliver(&self, numbers: RangeInclusive<u64>) -> Vec<i64> {
        let me = self.account.mid();
        let peer = fixtures::mid(MidKind::User, 2);
        numbers
            .map(|n| {
                self.account
                    .deliver(fixtures::text_message(n, &peer, &me, MidKind::User))
            })
            .collect()
    }

    /// The `lastRevision` of every sync request, oldest first.
    fn polled(&self) -> Vec<i64> {
        self.account
            .sync_requests()
            .iter()
            .map(|r| r.last_revision.unwrap())
            .collect()
    }

    /// Waits until the server holds a poll from `revision`.
    async fn wait_polled(&self, revision: i64) {
        timeout(PATIENCE, async {
            while self.polled().last() != Some(&revision) {
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("polled in time");
    }

    fn requests_on(&self, endpoint: Endpoint) -> Vec<mocked_server::RecordedRequest> {
        self.server
            .requests()
            .into_iter()
            .filter(|r| r.path == endpoint.path())
            .collect()
    }
}

impl Running {
    async fn wait_until(&self, done: impl Fn(&SyncLog) -> bool) {
        timeout(PATIENCE, self.handler.wait_until(done))
            .await
            .expect("the loop got there in time");
    }

    /// Asks the loop to stop and closes its store; returns how it ended and what it saw.
    async fn stop(self) -> (SyncExit, SyncLog) {
        self.stop.send_replace(true);
        let exit = timeout(PATIENCE, self.task)
            .await
            .expect("stopped in time")
            .unwrap();
        self.store.close().await;
        (exit, self.handler.log())
    }
}

#[tokio::test]
async fn restart_resumes_from_the_stored_cursor_without_loss_or_duplicates() {
    let w = world().await;

    // A fresh database bootstraps from `getLastOpRevision` (100), then polls from there.
    let run = w.start().await;
    run.wait_until(|log| log.resyncs == [Resync::Initial]).await;
    w.wait_polled(100).await;
    let (exit, log) = run.stop().await;
    assert_eq!(exit, SyncExit::Shutdown);
    assert!(log.decoded.is_empty());
    assert_eq!(
        w.requests_on(Endpoint::Talk).len(),
        1,
        "one getLastOpRevision"
    );

    // 150 operations arrive while the daemon is down: the restart catches up in two batches
    // (`hasMoreOps`), then 30 more arrive live through held polls.
    let mut expected = w.deliver(1..=150);
    let first = w.polled().len();
    let run = w.start().await;
    run.wait_until(|log| log.decoded.len() == 150).await;
    expected.extend(w.deliver(151..=180));
    run.wait_until(|log| log.published.len() == 180 && log.states.last() == Some(&SyncState::Live))
        .await;
    let (exit, log) = run.stop().await;
    assert_eq!(exit, SyncExit::Shutdown);
    assert_eq!(revisions(&log), expected);
    assert_eq!(expected, (101..=280).collect::<Vec<_>>());
    assert_eq!(w.polled()[first..first + 3], [100, 200, 250]);
    assert!(log.resyncs.is_empty());

    // 20 more while down again: the next start resumes at 280 and sees exactly those.
    let missed = w.deliver(181..=200);
    let first = w.polled().len();
    let run = w.start().await;
    run.wait_until(|log| log.published.len() == 20).await;
    let (_, log) = run.stop().await;
    assert_eq!(revisions(&log), missed);
    assert_eq!(w.polled()[first], 280);
    assert_eq!(
        w.requests_on(Endpoint::Talk).len(),
        1,
        "no second bootstrap"
    );

    // Every message is stored once, and the cursor is where the server is.
    let store = w.open().await;
    assert_eq!(store.cursor().await.unwrap().revision, 300);
    for n in 1..=200 {
        let id = fixtures::message_id(n).parse().unwrap();
        assert!(store.message(id).await.unwrap().is_some(), "message {n}");
    }
    store.close().await;
}

#[tokio::test]
async fn a_cursor_the_server_forgot_gets_a_full_resync() {
    let w = world().await;
    let run = w.start().await;
    w.wait_polled(100).await;
    run.stop().await;

    // The server drops its log while the daemon is down.
    w.deliver(1..=10);
    w.account.forget_operations_through(110);
    let run = w.start().await;
    w.wait_polled(110).await;
    let (_, log) = run.stop().await;
    assert_eq!(
        log.resyncs,
        [Resync::Full {
            reasons: [SyncTriggerReason::REVISION_GAP_TOO_LARGE_SERVER].into()
        }]
    );
    assert!(log.decoded.is_empty());
    assert!(log.states.contains(&SyncState::CatchingUp));
    // `nextRevision` is the server's last revision; the loop resumes there.
    let store = w.open().await;
    assert_eq!(store.cursor().await.unwrap().revision, 110);
    store.close().await;
}

#[tokio::test]
async fn a_held_poll_never_holds_up_an_rpc_and_shutdown_drops_it() {
    let w = world().await;
    w.account.set_sync_hold(Duration::from_secs(120));
    let run = w.start().await;
    w.wait_polled(100).await;

    let profile = timeout(Duration::from_secs(10), w.client.get_profile())
        .await
        .expect("an RPC is not queued behind the held poll")
        .unwrap();
    assert_eq!(profile.mid.as_str(), w.account.mid());
    let held = w.requests_on(Endpoint::Sync).last().unwrap().peer;
    let rpc = w.requests_on(Endpoint::Talk).last().unwrap().peer;
    assert_ne!(held, rpc, "the RPC ran on its own connection");

    let (exit, _) = run.stop().await;
    assert_eq!(exit, SyncExit::Shutdown);
}

#[tokio::test]
async fn a_kicked_session_ends_the_loop_by_itself() {
    let w = world().await;
    let run = w.start().await;
    w.wait_polled(100).await;
    w.server.faults().push(
        FaultRule::new(Fault::logout(
            mocked_server::LogoutReason::NotAuthorizedDevice,
        ))
        .path(Endpoint::Sync.path()),
    );
    let exit = timeout(PATIENCE, run.task)
        .await
        .expect("ended in time")
        .unwrap();
    // The shutdown sender is still alive: the loop stopped on the logout, not on a request.
    assert_eq!(exit, SyncExit::LoggedOut(LogoutReason::NotAuthorizedDevice));
    assert!(!*run.stop.borrow());
    assert_eq!(run.handler.log().states.last(), Some(&SyncState::Idle));
    run.store.close().await;
}
