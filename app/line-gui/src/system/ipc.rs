//! The IPC thread and its two-channel bridge to the gpui main thread (gpui-ce.md §8.3).
//!
//! A dedicated `std::thread` owns a tokio `current_thread` runtime and the daemon connection
//! (`line_ipc::connect`). It turns daemon events into [`StoreEvent`]s on a bounded channel,
//! which a gpui foreground task drains in batches into the [`Store`]. Views send requests
//! through an unbounded channel whose `send` never blocks, and await the reply on a oneshot.
//! `tokio::sync` channels are runtime-agnostic, so the gpui side needs no tokio runtime.
//!
//! The thread reconnects with [`Backoff`] after the daemon goes away, and stops on a protocol
//! version mismatch and when the daemon quits with [`Event::Quit`].

use std::{path::PathBuf, time::Duration};

use gpui::{App, AsyncApp, Global, WeakEntity};
use line_ipc::{Connection, Event, EventFrame, Request, RequestError, Response};
use tokio::sync::{
    mpsc::{self, Receiver, Sender, UnboundedReceiver, UnboundedSender},
    oneshot,
};
use tracing::{debug, info, warn};

use crate::system::store::{self, Store, StoreEvent};

/// Capacity of the event channel; it back-pressures the socket if the UI stalls.
pub const EVENT_CAPACITY: usize = 256;

/// The most events applied to the store in one update.
pub const MAX_BATCH: usize = 512;

/// Build string sent in `Hello` (for the daemon's logs).
pub const BUILD: &str = concat!("line-gui ", env!("CARGO_PKG_VERSION"));

/// A request for the daemon and where its reply goes.
pub struct DaemonCommand {
    request: Request,
    reply: oneshot::Sender<Result<Response, RequestError>>,
}

/// The GUI ends of the bridge.
pub struct Bridge {
    /// Requests to the daemon, wrapped as the [`Daemon`] global.
    pub daemon: Daemon,
    /// Events for the store, drained by [`pump`].
    pub ev_rx: Receiver<StoreEvent>,
}

/// The request side of the bridge, a gpui global so any view can ask the daemon.
#[derive(Clone)]
pub struct Daemon {
    cmd_tx: UnboundedSender<DaemonCommand>,
}

impl Global for Daemon {}

impl Daemon {
    /// Queues `request` and returns its reply. Never blocks; the future is runtime-agnostic.
    /// While the daemon is unreachable the reply is [`RequestError::Disconnected`].
    pub fn request(
        &self,
        request: Request,
    ) -> impl Future<Output = Result<Response, RequestError>> + use<> {
        let (reply, response) = oneshot::channel();
        let sent = self.cmd_tx.send(DaemonCommand { request, reply });
        async move {
            sent.map_err(|_| RequestError::Disconnected)?;
            response.await.map_err(|_| RequestError::Disconnected)?
        }
    }
}

#[cfg(test)]
impl Daemon {
    /// A daemon whose requests arrive on the returned receiver, for view tests.
    pub fn fake() -> (Daemon, UnboundedReceiver<DaemonCommand>) {
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        (Daemon { cmd_tx }, cmd_rx)
    }
}

#[cfg(test)]
impl DaemonCommand {
    /// The request and where its reply goes.
    pub fn into_parts(self) -> (Request, oneshot::Sender<Result<Response, RequestError>>) {
        (self.request, self.reply)
    }
}

/// Spawns the `line-ipc` thread, which connects to the daemon socket at `socket` on a tokio
/// `current_thread` runtime, and returns the GUI ends of the bridge.
pub fn spawn(socket: PathBuf) -> std::io::Result<Bridge> {
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let (ev_tx, ev_rx) = mpsc::channel(EVENT_CAPACITY);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    std::thread::Builder::new()
        .name("line-ipc".into())
        .spawn(move || runtime.block_on(session(socket, cmd_rx, ev_tx)))?;
    Ok(Bridge {
        daemon: Daemon { cmd_tx },
        ev_rx,
    })
}

/// Drains `ev_rx` on the gpui foreground executor: waits for one event, takes whatever else
/// is queued (up to [`MAX_BATCH`]) and applies the batch to `store` in a single update, so
/// observers re-render once per batch. Stops when the channel closes or the store is gone.
pub fn pump(mut ev_rx: Receiver<StoreEvent>, store: WeakEntity<Store>, cx: &mut App) {
    cx.spawn(async move |cx: &mut AsyncApp| {
        let mut batch = Vec::with_capacity(MAX_BATCH);
        while let Some(first) = ev_rx.recv().await {
            batch.push(first);
            while batch.len() < MAX_BATCH {
                match ev_rx.try_recv() {
                    Ok(event) => batch.push(event),
                    Err(_) => break,
                }
            }
            let applied = store.update(cx, |store, cx| store.apply_batch(batch.drain(..), cx));
            if applied.is_err() {
                break;
            }
        }
    })
    .detach();
}

/// Why a connected session ended.
enum Ended {
    /// The daemon closed the connection or it broke; reconnect.
    Disconnected,
    /// The GUI dropped its end of the bridge; stop the thread.
    GuiGone,
    /// The daemon quits and asked the GUI to quit too; stop the thread without reconnecting,
    /// which would start the daemon again.
    Quit,
}

/// The IPC thread's main loop: connect, mirror events, serve requests, reconnect with
/// backoff. Returns when the GUI is gone.
async fn session(
    socket: PathBuf,
    mut cmd_rx: UnboundedReceiver<DaemonCommand>,
    ev_tx: Sender<StoreEvent>,
) {
    let mut backoff = Backoff::new();
    let mut reported = store::Connection::Connecting;
    loop {
        let state = match line_ipc::connect(&socket, BUILD).await {
            Ok(connection) => {
                info!(daemon = %connection.daemon_build, "connected to the daemon");
                backoff.reset();
                reported = store::Connection::Online;
                if ev_tx
                    .send(StoreEvent::Connection(store::Connection::Online))
                    .await
                    .is_err()
                {
                    return;
                }
                match serve(connection, &mut cmd_rx, &ev_tx).await {
                    Ended::GuiGone | Ended::Quit => return,
                    Ended::Disconnected => store::Connection::Reconnecting,
                }
            }
            Err(error) if error.is_version_mismatch() => {
                warn!("{error}; not retrying");
                if ev_tx
                    .send(StoreEvent::Connection(store::Connection::VersionMismatch))
                    .await
                    .is_ok()
                {
                    // Terminal: answer requests until the GUI quits.
                    while let Some(command) = cmd_rx.recv().await {
                        let _ = command.reply.send(Err(RequestError::Disconnected));
                    }
                }
                return;
            }
            Err(error) => {
                debug!("daemon unreachable: {error}");
                store::Connection::Reconnecting
            }
        };
        if state != reported {
            reported = state;
            if ev_tx.send(StoreEvent::Connection(state)).await.is_err() {
                return;
            }
        }
        let delay = tokio::time::sleep(backoff.next_delay());
        tokio::pin!(delay);
        loop {
            tokio::select! {
                () = &mut delay => break,
                command = cmd_rx.recv() => match command {
                    Some(command) => {
                        let _ = command.reply.send(Err(RequestError::Disconnected));
                    }
                    None => return,
                },
            }
        }
    }
}

/// Mirrors one connection: forwards its events to the store and its requests to the daemon.
async fn serve(
    mut connection: Connection,
    cmd_rx: &mut UnboundedReceiver<DaemonCommand>,
    ev_tx: &Sender<StoreEvent>,
) -> Ended {
    loop {
        tokio::select! {
            frame = connection.events.recv() => match frame {
                Some(EventFrame { event, .. }) => {
                    let quit = matches!(event, Event::Quit);
                    let Some(event) = store_event(event) else { continue };
                    if ev_tx.send(event).await.is_err() {
                        return Ended::GuiGone;
                    }
                    if quit {
                        info!("the daemon quits; quitting too");
                        return Ended::Quit;
                    }
                }
                None => {
                    match (&mut connection.driver).await {
                        Ok(Ok(())) => info!("the daemon closed the connection"),
                        Ok(Err(error)) => warn!("daemon connection failed: {error}"),
                        Err(error) => warn!("daemon connection driver panicked: {error}"),
                    }
                    return Ended::Disconnected;
                }
            },
            command = cmd_rx.recv() => match command {
                Some(DaemonCommand { request, reply }) => {
                    let client = connection.client.clone();
                    tokio::spawn(async move {
                        let _ = reply.send(client.request(request).await);
                    });
                }
                None => return Ended::GuiGone,
            },
        }
    }
}

/// Maps a daemon event onto the store. `ResyncRequired` needs nothing: the daemon sends a new
/// `Snapshot` right after it.
fn store_event(event: Event) -> Option<StoreEvent> {
    match event {
        Event::Snapshot(snapshot) => Some(StoreEvent::Snapshot(snapshot)),
        Event::App(event) => Some(StoreEvent::App(Box::new(event))),
        Event::Activate { token, chat } => Some(StoreEvent::Activate { token, chat }),
        Event::Quit => Some(StoreEvent::Quit),
        Event::ResyncRequired => None,
    }
}

/// Exponential reconnect delay: 250 ms doubling up to 10 s, reset after a good connection.
#[derive(Debug, Clone)]
pub struct Backoff {
    next: Duration,
}

impl Backoff {
    const FIRST: Duration = Duration::from_millis(250);
    const MAX: Duration = Duration::from_secs(10);

    /// A backoff that starts at the shortest delay.
    pub fn new() -> Self {
        Self { next: Self::FIRST }
    }

    /// Returns the delay to wait now and doubles the following one, up to the cap.
    pub fn next_delay(&mut self) -> Duration {
        let delay = self.next;
        self.next = (self.next * 2).min(Self::MAX);
        delay
    }

    /// Starts over at the shortest delay, after a connection succeeded.
    pub fn reset(&mut self) {
        self.next = Self::FIRST;
    }
}

impl Default for Backoff {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use futures::{SinkExt as _, StreamExt as _};
    use line_core::{AppError, ChatEncryption, ChatId, ChatListEntry, Snapshot, Timestamp};
    use line_ipc::{EventPublisher, Frame, Handler, PROTO_VERSION, Server};
    use tokio::net::UnixListener;

    use crate::system::store::Connection;

    use super::*;

    #[test]
    fn backoff_doubles_to_the_cap_and_resets() {
        let mut backoff = Backoff::new();
        let delays: Vec<_> = (0..8).map(|_| backoff.next_delay().as_millis()).collect();
        assert_eq!(delays, [250, 500, 1000, 2000, 4000, 8000, 10_000, 10_000]);
        backoff.reset();
        assert_eq!(backoff.next_delay(), Duration::from_millis(250));
    }

    /// A daemon with one synthetic chat.
    struct FakeDaemon;

    fn demo_chat() -> ChatListEntry {
        ChatListEntry {
            chat: ChatId::parse("c0123456789abcdef0123456789abcdef").unwrap(),
            name: "デモグループ".to_owned(),
            has_picture: false,
            last_message: None,
            unread: 2,
            encryption: ChatEncryption::Sealed,
            muted: false,
            favorite: false,
            last_activity: Timestamp::from_millis(1),
        }
    }

    impl Handler for FakeDaemon {
        async fn snapshot(&self) -> Snapshot {
            Snapshot {
                chats: vec![demo_chat()],
                ..Snapshot::default()
            }
        }

        async fn handle(&self, request: Request) -> Result<Response, AppError> {
            match request {
                Request::ListChats => Ok(Response::Chats(vec![demo_chat()])),
                _ => Err(AppError::Unsupported),
            }
        }
    }

    struct Harness {
        _dir: tempfile::TempDir,
        socket: PathBuf,
        daemon: Daemon,
        ev_rx: Receiver<StoreEvent>,
    }

    impl Harness {
        fn start() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let socket = dir.path().join("daemon.sock");
            let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
            let (ev_tx, ev_rx) = mpsc::channel(EVENT_CAPACITY);
            tokio::spawn(session(socket.clone(), cmd_rx, ev_tx));
            Self {
                _dir: dir,
                socket,
                daemon: Daemon { cmd_tx },
                ev_rx,
            }
        }

        async fn next(&mut self) -> StoreEvent {
            tokio::time::timeout(Duration::from_secs(10), self.ev_rx.recv())
                .await
                .expect("an event within 10 s")
                .expect("the session is running")
        }

        async fn expect_connection(&mut self, expected: Connection) {
            match self.next().await {
                StoreEvent::Connection(state) => assert_eq!(state, expected),
                other => panic!("expected {expected:?}, got {other:?}"),
            }
        }

        async fn expect_snapshot(&mut self) {
            match self.next().await {
                StoreEvent::Snapshot(snapshot) => assert_eq!(snapshot.chats, [demo_chat()]),
                other => panic!("expected a snapshot, got {other:?}"),
            }
        }

        /// Starts a daemon on the socket; aborting the task closes its connections.
        fn serve(&self) -> tokio::task::JoinHandle<()> {
            let _ = std::fs::remove_file(&self.socket);
            let listener = UnixListener::bind(&self.socket).unwrap();
            let server = Server::new(Arc::new(FakeDaemon), EventPublisher::default(), "test");
            tokio::spawn(async move { server.serve(listener).await })
        }
    }

    /// Issue #15 acceptance: the banner state while the daemon is down, recovery after it
    /// comes back, and requests over the command channel.
    #[tokio::test]
    async fn reconnects_after_the_daemon_restarts() {
        let mut harness = Harness::start();
        harness.expect_connection(Connection::Reconnecting).await;

        let daemon = harness.serve();
        harness.expect_connection(Connection::Online).await;
        harness.expect_snapshot().await;
        let reply = harness.daemon.request(Request::ListChats).await;
        assert_eq!(reply, Ok(Response::Chats(vec![demo_chat()])));

        daemon.abort();
        harness.expect_connection(Connection::Reconnecting).await;
        let reply = harness.daemon.request(Request::ListChats).await;
        assert_eq!(reply, Err(RequestError::Disconnected));

        let _daemon = harness.serve();
        harness.expect_connection(Connection::Online).await;
        harness.expect_snapshot().await;
    }

    #[tokio::test]
    async fn stops_on_a_version_mismatch() {
        let mut harness = Harness::start();
        let listener = UnixListener::bind(&harness.socket).unwrap();
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut io = line_ipc::framed(stream);
            let hello = io.next().await;
            assert!(matches!(hello, Some(Ok(Frame::Hello { .. }))));
            io.send(Frame::Welcome {
                proto: PROTO_VERSION + 1,
                build: "newer daemon".to_owned(),
                error: None,
            })
            .await
            .unwrap();
        });

        harness.expect_connection(Connection::VersionMismatch).await;
        let reply = harness.daemon.request(Request::ListChats).await;
        assert_eq!(reply, Err(RequestError::Disconnected));
    }
}
