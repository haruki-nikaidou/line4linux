//! Server + client over `UnixStream::pair`.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use futures::{SinkExt, StreamExt};
use line_core::{
    AppError, AppEvent, ChatEncryption, ChatId, ChatListEntry, DaemonState, KeyringState, Settings,
    Snapshot, SyncState, Timestamp,
};
use line_ipc::{
    ConnectError, Event, EventFrame, EventPublisher, Frame, Handler, PROTO_VERSION, Request,
    RequestError, Response, ServeError, Server, fake, framed, handshake,
};
use tokio::net::UnixStream;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

const PEER: &str = "u0123456789abcdef0123456789abcdef";

fn entry() -> ChatListEntry {
    ChatListEntry {
        chat: ChatId::parse(PEER).unwrap(),
        name: "テストユーザー".into(),
        has_picture: false,
        last_message: None,
        unread: 0,
        encryption: ChatEncryption::Sealed,
        muted: false,
        favorite: false,
        last_activity: Timestamp::from_millis(1_700_000_000_000),
    }
}

#[derive(Default)]
struct TestHandler {
    snapshots: AtomicUsize,
}

impl Handler for TestHandler {
    async fn snapshot(&self) -> Snapshot {
        self.snapshots.fetch_add(1, Ordering::SeqCst);
        Snapshot {
            state: DaemonState {
                keyring: KeyringState::Ready,
                demo: true,
                ..DaemonState::default()
            },
            chats: vec![entry()],
            ..Snapshot::default()
        }
    }

    async fn handle(&self, request: Request) -> Result<Response, AppError> {
        match request {
            Request::ListChats => Ok(Response::Chats(vec![entry()])),
            Request::GetSettings => Ok(Response::Settings(Settings::default())),
            _ => Err(AppError::Unsupported),
        }
    }
}

fn start_server(
    publisher: EventPublisher,
) -> (
    UnixStream,
    Arc<TestHandler>,
    JoinHandle<Result<(), ServeError>>,
) {
    let (client_end, server_end) = UnixStream::pair().unwrap();
    let handler = Arc::new(TestHandler::default());
    let server = Server::new(Arc::clone(&handler), publisher, "daemon-test");
    let task = tokio::spawn(async move { server.serve_connection(server_end).await });
    (client_end, handler, task)
}

async fn next_event(events: &mut mpsc::Receiver<EventFrame>) -> EventFrame {
    events.recv().await.expect("connection closed")
}

#[tokio::test]
async fn handshake_snapshot_and_one_request() {
    let publisher = EventPublisher::new(16);
    let (stream, handler, _server) = start_server(publisher.clone());
    let mut connection = handshake(stream, "gui-test", 8).await.unwrap();
    assert_eq!(connection.daemon_build, "daemon-test");

    let first = next_event(&mut connection.events).await;
    assert_eq!(first.seq, 0);
    let Event::Snapshot(snapshot) = first.event else {
        panic!("first event must be the snapshot, got {:?}", first.event);
    };
    assert!(snapshot.state.demo);
    assert_eq!(snapshot.chats, vec![entry()]);
    assert_eq!(handler.snapshots.load(Ordering::SeqCst), 1);

    assert_eq!(connection.client.list_chats().await.unwrap(), vec![entry()]);
    assert_eq!(
        connection.client.logout().await,
        Err(RequestError::Daemon(AppError::Unsupported))
    );

    let seq = publisher
        .publish(Event::App(AppEvent::Sync(SyncState::Live)))
        .unwrap();
    assert_eq!(seq, 1);
    let pushed = next_event(&mut connection.events).await;
    assert_eq!(
        pushed,
        EventFrame {
            seq: 1,
            event: Event::App(AppEvent::Sync(SyncState::Live)),
        }
    );
}

#[tokio::test]
async fn daemon_refuses_another_protocol_version_and_closes() {
    let (stream, _handler, server) = start_server(EventPublisher::new(16));
    let mut io = framed(stream);
    io.send(Frame::Hello {
        proto: PROTO_VERSION + 1,
        build: "future-gui".into(),
    })
    .await
    .unwrap();
    match io.next().await {
        Some(Ok(Frame::Welcome {
            proto,
            error: Some(reason),
            ..
        })) => {
            assert_eq!(proto, PROTO_VERSION);
            assert!(reason.contains("version mismatch"), "{reason}");
        }
        other => panic!("expected a refusing Welcome, got {other:?}"),
    }
    assert!(
        io.next().await.is_none(),
        "the daemon must close the socket"
    );
    assert!(matches!(
        server.await.unwrap(),
        Err(ServeError::VersionMismatch { client }) if client == PROTO_VERSION + 1
    ));
}

#[tokio::test]
async fn client_reports_a_version_mismatch_distinctly() {
    let (gui_end, daemon_end) = UnixStream::pair().unwrap();
    let fake_daemon = tokio::spawn(async move {
        let mut io = framed(daemon_end);
        let hello = io.next().await.unwrap().unwrap();
        assert!(matches!(hello, Frame::Hello { proto, .. } if proto == PROTO_VERSION));
        io.send(Frame::Welcome {
            proto: PROTO_VERSION + 1,
            build: "future-daemon".into(),
            error: Some("protocol version mismatch".into()),
        })
        .await
        .unwrap();
    });
    let error = handshake(gui_end, "gui-test", 8).await.unwrap_err();
    assert!(error.is_version_mismatch());
    assert!(matches!(
        error,
        ConnectError::VersionMismatch { daemon_proto, ref daemon_build }
            if daemon_proto == PROTO_VERSION + 1 && daemon_build == "future-daemon"
    ));
    fake_daemon.await.unwrap();
}

#[tokio::test]
async fn queue_overflow_yields_resync_required_and_a_new_snapshot() {
    let publisher = EventPublisher::new(4);
    let (stream, handler, _server) = start_server(publisher.clone());
    let mut connection = handshake(stream, "gui-test", 64).await.unwrap();
    let first = next_event(&mut connection.events).await;
    assert!(matches!(first.event, Event::Snapshot(_)));

    // Publishing without yielding: the server task cannot drain its queue meanwhile.
    for _ in 0..10 {
        publisher
            .publish(Event::App(AppEvent::Keyring(KeyringState::Ready)))
            .unwrap();
    }

    let resync = next_event(&mut connection.events).await;
    assert_eq!(
        resync,
        EventFrame {
            seq: 10,
            event: Event::ResyncRequired,
        }
    );
    let snapshot = next_event(&mut connection.events).await;
    assert_eq!(snapshot.seq, 10);
    assert!(matches!(snapshot.event, Event::Snapshot(_)));
    assert_eq!(handler.snapshots.load(Ordering::SeqCst), 2);

    // Delivery continues with the next number.
    publisher
        .publish(Event::App(AppEvent::Sync(SyncState::Live)))
        .unwrap();
    assert_eq!(next_event(&mut connection.events).await.seq, 11);
    assert_eq!(
        connection.client.settings().await.unwrap(),
        Settings::default()
    );
}

#[tokio::test]
async fn requests_fail_once_the_daemon_is_gone() {
    let handler = Arc::new(fake::FnHandler::new(
        Snapshot::default(),
        |request| match request {
            Request::ListChats => Ok(Response::Chats(Vec::new())),
            _ => Err(AppError::Unsupported),
        },
    ));
    let server = Server::new(handler, EventPublisher::default(), "fake-daemon");
    let (mut connection, server) = fake::connect_in_memory(&server, "gui-test").await.unwrap();
    let first = next_event(&mut connection.events).await;
    assert_eq!(first.event, Event::Snapshot(Box::default()));
    assert_eq!(connection.client.list_chats().await, Ok(Vec::new()));
    server.abort();
    let _ = server.await;
    assert!(connection.events.recv().await.is_none());
    connection.driver.await.unwrap().unwrap();
    assert_eq!(
        connection.client.list_chats().await,
        Err(RequestError::Disconnected)
    );
}

#[tokio::test]
async fn serve_accepts_clients_on_a_bound_socket() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(line_ipc::SOCKET_FILE);
    let listener = tokio::net::UnixListener::bind(&path).unwrap();
    let server = Server::new(
        Arc::new(TestHandler::default()),
        EventPublisher::default(),
        "daemon-test",
    );
    let accept_loop = tokio::spawn(async move { server.serve(listener).await });
    for _ in 0..2 {
        let mut connection = line_ipc::connect(&path, "gui-test").await.unwrap();
        assert!(matches!(
            next_event(&mut connection.events).await.event,
            Event::Snapshot(_)
        ));
        assert_eq!(connection.client.list_chats().await.unwrap(), vec![entry()]);
    }
    accept_loop.abort();
}

#[tokio::test]
async fn resync_all_resyncs_every_client_without_consuming_a_number() {
    let publisher = EventPublisher::new(16);
    let mut clients = Vec::new();
    for _ in 0..2 {
        let (stream, handler, _server) = start_server(publisher.clone());
        let mut connection = handshake(stream, "gui-test", 16).await.unwrap();
        let first = next_event(&mut connection.events).await;
        assert!(matches!(first.event, Event::Snapshot(_)));
        clients.push((connection, handler));
    }

    let live = Event::App(AppEvent::Sync(SyncState::Live));
    assert_eq!(publisher.publish(live.clone()).unwrap(), 1);
    assert_eq!(publisher.resync_all(), 1);
    assert_eq!(publisher.publish(live.clone()).unwrap(), 2);

    for (connection, handler) in &mut clients {
        let events = &mut connection.events;
        assert_eq!(
            next_event(events).await,
            EventFrame {
                seq: 1,
                event: live.clone()
            }
        );
        assert_eq!(
            next_event(events).await,
            EventFrame {
                seq: 1,
                event: Event::ResyncRequired
            }
        );
        let snapshot = next_event(events).await;
        assert_eq!(snapshot.seq, 1);
        assert!(matches!(snapshot.event, Event::Snapshot(_)));
        assert_eq!(
            next_event(events).await,
            EventFrame {
                seq: 2,
                event: live.clone()
            }
        );
        assert_eq!(handler.snapshots.load(Ordering::SeqCst), 2);
    }
}

/// Signals when a request starts, waits for `gate`, then signals completion.
struct GatedHandler {
    started: mpsc::UnboundedSender<()>,
    gate: tokio::sync::Notify,
    done: mpsc::UnboundedSender<()>,
}

impl Handler for GatedHandler {
    async fn snapshot(&self) -> Snapshot {
        Snapshot::default()
    }

    async fn handle(&self, _request: Request) -> Result<Response, AppError> {
        let _ = self.started.send(());
        self.gate.notified().await;
        let _ = self.done.send(());
        Ok(Response::Done)
    }
}

#[tokio::test]
async fn requests_already_received_complete_after_the_client_disconnects() {
    let (started_tx, mut started) = mpsc::unbounded_channel();
    let (done_tx, mut done) = mpsc::unbounded_channel();
    let handler = Arc::new(GatedHandler {
        started: started_tx,
        gate: tokio::sync::Notify::new(),
        done: done_tx,
    });
    let server = Server::new(
        Arc::clone(&handler),
        EventPublisher::default(),
        "daemon-test",
    );
    let (client_end, server_end) = UnixStream::pair().unwrap();
    let serving = tokio::spawn(async move { server.serve_connection(server_end).await });

    let mut io = framed(client_end);
    io.send(Frame::Hello {
        proto: PROTO_VERSION,
        build: "gui-test".into(),
    })
    .await
    .unwrap();
    assert!(matches!(
        io.next().await,
        Some(Ok(Frame::Welcome { error: None, .. }))
    ));
    assert!(matches!(
        io.next().await,
        Some(Ok(Frame::Event {
            body: Event::Snapshot(_),
            ..
        }))
    ));
    io.send(Frame::Req {
        id: 1,
        body: Request::Logout,
    })
    .await
    .unwrap();
    started.recv().await.unwrap();

    // The GUI goes away while the request is in flight.
    drop(io);
    serving.await.unwrap().unwrap();
    handler.gate.notify_one();
    tokio::time::timeout(std::time::Duration::from_secs(5), done.recv())
        .await
        .expect("the in-flight request must run to completion")
        .unwrap();
}
