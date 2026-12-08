//! tokio server helper for `line-daemon`.
//!
//! The daemon builds one [`EventPublisher`], hands a [`Handler`] and the publisher to a
//! [`Server`], and runs [`Server::serve`] on a listener it got from socket activation or
//! bound itself. Per connection the server checks `SO_PEERCRED`, runs the `Hello` /
//! `Welcome` handshake, pushes the handler's [`Snapshot`] as the first event, then
//! dispatches requests concurrently and forwards published events.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use line_core::{AppError, Snapshot};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::broadcast;
use tokio::sync::broadcast::error::RecvError;
use tokio::task::JoinSet;
use tokio_util::codec::Framed;

use crate::PROTO_VERSION;
use crate::codec::{CodecError, EncodedFrame, FrameCodec, framed};
use crate::peer::{PeerError, verify_same_uid};
use crate::protocol::{Event, Frame, Request, Response};

/// Per-client event queue length used by the daemon (`linux-platform.md` §6.2).
pub const DEFAULT_QUEUE_CAPACITY: usize = 1024;

/// How long a new connection may take to send `Hello`.
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

const ACCEPT_BACKOFF: Duration = Duration::from_millis(100);

/// What the daemon serves. Implementations wrap the engine `Backend`.
pub trait Handler: Send + Sync + 'static {
    /// Current full state, pushed as the first event of every connection and after a
    /// resync.
    fn snapshot(&self) -> impl Future<Output = Snapshot> + Send;

    /// Carries out one request. Requests of one connection run concurrently.
    fn handle(&self, request: Request) -> impl Future<Output = Result<Response, AppError>> + Send;
}

/// One entry of the per-client queues.
#[derive(Debug, Clone)]
enum Queued {
    /// A published event, already encoded.
    Event(EncodedFrame),
    /// [`EventPublisher::resync_all`]: everything numbered up to `seq` is in the queue
    /// before this entry.
    Resync { seq: u64 },
}

#[derive(Debug)]
struct PublisherInner {
    tx: broadcast::Sender<Queued>,
    last_seq: Mutex<u64>,
}

/// Fans events out to every connected client.
///
/// Each event is encoded once and numbered from one daemon-wide counter. Every client has
/// a bounded queue (the capacity given to [`EventPublisher::new`], rounded up to a power of
/// two); a client that falls further behind loses its queue and gets
/// [`Event::ResyncRequired`] followed by a fresh snapshot. [`EventPublisher::resync_all`]
/// does the same for every client on demand.
#[derive(Debug, Clone)]
pub struct EventPublisher {
    inner: Arc<PublisherInner>,
}

impl EventPublisher {
    /// A publisher whose per-client queues hold `queue_capacity` events.
    ///
    /// # Panics
    /// If `queue_capacity` is 0.
    pub fn new(queue_capacity: usize) -> Self {
        let (tx, _) = broadcast::channel(queue_capacity);
        EventPublisher {
            inner: Arc::new(PublisherInner {
                tx,
                last_seq: Mutex::new(0),
            }),
        }
    }

    /// Publishes `event` to every connected client and returns its sequence number.
    ///
    /// Fails only when the encoded event exceeds [`crate::MAX_FRAME_LEN`]; nothing is
    /// published then. `Event::Snapshot` and `Event::ResyncRequired` are not published:
    /// the connection tasks send them (use [`EventPublisher::resync_all`]).
    pub fn publish(&self, event: Event) -> Result<u64, CodecError> {
        debug_assert!(
            !matches!(event, Event::Snapshot(_) | Event::ResyncRequired),
            "snapshots and resyncs are sent per connection; use resync_all"
        );
        let mut last_seq = self.lock_seq();
        let seq = *last_seq + 1;
        let frame = EncodedFrame::new(&Frame::Event { seq, body: event })?;
        *last_seq = seq;
        // No receivers just means no client is connected.
        let _ = self.inner.tx.send(Queued::Event(frame));
        Ok(seq)
    }

    /// Makes every connected client resync: after the events already queued for it, each
    /// connection sends [`Event::ResyncRequired`] and then a fresh snapshot from the
    /// handler. Both carry the number of the last event published before this call and
    /// consume no number. Use it when the daemon itself lost events (e.g. it lagged behind
    /// the engine's event stream). Returns that number.
    pub fn resync_all(&self) -> u64 {
        let last_seq = self.lock_seq();
        let seq = *last_seq;
        // No receivers just means no client is connected.
        let _ = self.inner.tx.send(Queued::Resync { seq });
        seq
    }

    /// Number of clients currently subscribed.
    pub fn client_count(&self) -> usize {
        self.inner.tx.receiver_count()
    }

    /// Subscribes atomically with reading the counter: the receiver gets exactly the
    /// events numbered above the returned value.
    fn subscribe(&self) -> (u64, broadcast::Receiver<Queued>) {
        let last_seq = self.lock_seq();
        (*last_seq, self.inner.tx.subscribe())
    }

    fn lock_seq(&self) -> std::sync::MutexGuard<'_, u64> {
        self.inner
            .last_seq
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

impl Default for EventPublisher {
    fn default() -> Self {
        EventPublisher::new(DEFAULT_QUEUE_CAPACITY)
    }
}

/// Why a connection ended abnormally.
#[derive(Debug, thiserror::Error)]
pub enum ServeError {
    /// The peer is not our uid (or its credentials are unreadable).
    #[error(transparent)]
    Peer(#[from] PeerError),
    /// No `Hello` within [`HANDSHAKE_TIMEOUT`].
    #[error("no Hello within the handshake timeout")]
    HandshakeTimeout,
    /// The client speaks another protocol version; it was told so in `Welcome`.
    #[error("client protocol version {client} differs from ours ({PROTO_VERSION})")]
    VersionMismatch {
        /// The client's version.
        client: u32,
    },
    /// The client sent a frame that is not allowed at this point.
    #[error("protocol violation: {0}")]
    Protocol(&'static str),
    /// Framing or socket error.
    #[error(transparent)]
    Codec(#[from] CodecError),
}

struct ServerInner<H> {
    handler: Arc<H>,
    publisher: EventPublisher,
    build: String,
}

/// The IPC server. Cheap to clone.
pub struct Server<H> {
    inner: Arc<ServerInner<H>>,
}

impl<H> Clone for Server<H> {
    fn clone(&self) -> Self {
        Server {
            inner: Arc::clone(&self.inner),
        }
    }
}

impl<H: Handler> Server<H> {
    /// A server answering with `handler` and forwarding `publisher`'s events. `build` is
    /// sent in `Welcome` (for logs).
    pub fn new(handler: Arc<H>, publisher: EventPublisher, build: impl Into<String>) -> Self {
        Server {
            inner: Arc::new(ServerInner {
                handler,
                publisher,
                build: build.into(),
            }),
        }
    }

    /// Accepts connections forever, each on its own task. Dropping the future closes every
    /// connection. Accept errors are logged and retried after a short pause.
    pub async fn serve(&self, listener: UnixListener) {
        let mut connections = JoinSet::new();
        loop {
            tokio::select! {
                accepted = listener.accept() => match accepted {
                    Ok((stream, _)) => {
                        let server = self.clone();
                        connections.spawn(async move { server.run_logged(stream).await });
                    }
                    Err(error) => {
                        tracing::warn!(%error, "accepting an IPC connection failed");
                        tokio::time::sleep(ACCEPT_BACKOFF).await;
                    }
                },
                Some(_) = connections.join_next(), if !connections.is_empty() => {}
            }
        }
    }

    async fn run_logged(&self, stream: UnixStream) {
        match self.serve_connection(stream).await {
            Ok(()) => tracing::debug!("IPC client disconnected"),
            Err(error @ (ServeError::Peer(_) | ServeError::VersionMismatch { .. })) => {
                tracing::warn!(%error, "IPC connection refused");
            }
            Err(error) => tracing::debug!(%error, "IPC connection closed"),
        }
    }

    /// Serves one connection until the client closes it (`Ok`) or it fails.
    ///
    /// Requests already received run to completion even if the connection ends first
    /// (their responses are dropped), so a send or read receipt is not lost when the GUI
    /// closes.
    pub async fn serve_connection(&self, stream: UnixStream) -> Result<(), ServeError> {
        verify_same_uid(&stream)?;
        let mut io = framed(stream);
        self.handshake(&mut io).await?;

        let (seq, events) = self.inner.publisher.subscribe();
        self.send_snapshot(&mut io, seq).await?;

        let mut requests = JoinSet::new();
        let result = self.connection_loop(&mut io, events, &mut requests).await;
        requests.detach_all();
        result
    }

    async fn connection_loop(
        &self,
        io: &mut Framed<UnixStream, FrameCodec>,
        mut events: broadcast::Receiver<Queued>,
        requests: &mut JoinSet<Result<Response, AppError>>,
    ) -> Result<(), ServeError> {
        let publisher = &self.inner.publisher;
        let mut request_ids = HashMap::new();
        loop {
            tokio::select! {
                frame = io.next() => match frame {
                    None => return Ok(()),
                    Some(Err(error)) => return Err(error.into()),
                    Some(Ok(Frame::Req { id, body })) => {
                        let handler = Arc::clone(&self.inner.handler);
                        let task = requests.spawn(async move { handler.handle(body).await });
                        request_ids.insert(task.id(), id);
                    }
                    Some(Ok(_)) => return Err(ServeError::Protocol("only Req frames are allowed after the handshake")),
                },
                Some(joined) = requests.join_next_with_id(), if !requests.is_empty() => {
                    let (task, body) = match joined {
                        Ok((task, body)) => (task, body),
                        Err(error) => {
                            tracing::error!(%error, "IPC request handler failed");
                            (error.id(), Err(AppError::Internal("request handler panicked".into())))
                        }
                    };
                    let id = request_ids.remove(&task).expect("every request task is registered");
                    io.send(Frame::Resp { id, body }).await?;
                },
                received = events.recv() => match received {
                    Ok(Queued::Event(frame)) => io.send(frame).await?,
                    Ok(Queued::Resync { seq }) => self.send_resync(io, seq).await?,
                    Err(RecvError::Lagged(_)) => {
                        let (seq, resubscribed) = publisher.subscribe();
                        events = resubscribed;
                        self.send_resync(io, seq).await?;
                    }
                    // The publisher lives in `self`, so this cannot happen while serving.
                    Err(RecvError::Closed) => return Ok(()),
                },
            }
        }
    }

    async fn handshake(&self, io: &mut Framed<UnixStream, FrameCodec>) -> Result<(), ServeError> {
        let hello = tokio::time::timeout(HANDSHAKE_TIMEOUT, io.next())
            .await
            .map_err(|_| ServeError::HandshakeTimeout)?;
        let proto = match hello {
            Some(Ok(Frame::Hello { proto, .. })) => proto,
            Some(Ok(_)) => return Err(ServeError::Protocol("the first frame must be Hello")),
            Some(Err(error)) => return Err(error.into()),
            None => return Err(ServeError::Protocol("closed before Hello")),
        };
        let error = (proto != PROTO_VERSION).then(|| {
            format!("protocol version mismatch: daemon speaks {PROTO_VERSION}, client {proto}")
        });
        io.send(Frame::Welcome {
            proto: PROTO_VERSION,
            build: self.inner.build.clone(),
            error: error.clone(),
        })
        .await?;
        if error.is_some() {
            SinkExt::<Frame>::close(io).await?;
            return Err(ServeError::VersionMismatch { client: proto });
        }
        Ok(())
    }

    async fn send_resync(
        &self,
        io: &mut Framed<UnixStream, FrameCodec>,
        seq: u64,
    ) -> Result<(), ServeError> {
        io.send(Frame::Event {
            seq,
            body: Event::ResyncRequired,
        })
        .await?;
        self.send_snapshot(io, seq).await
    }

    async fn send_snapshot(
        &self,
        io: &mut Framed<UnixStream, FrameCodec>,
        seq: u64,
    ) -> Result<(), ServeError> {
        let snapshot = self.inner.handler.snapshot().await;
        io.send(Frame::Event {
            seq,
            body: Event::Snapshot(Box::new(snapshot)),
        })
        .await?;
        Ok(())
    }
}
