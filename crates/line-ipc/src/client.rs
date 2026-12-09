//! tokio client helper for `line-gui`.
//!
//! [`connect`] / [`handshake`] must run inside a tokio runtime (the GUI's dedicated
//! `current_thread` runtime thread, `gpui-ce.md` §8.3): they spawn the connection driver
//! there. [`Client`] requests and the [`Connection::events`] receiver are runtime-agnostic,
//! so gpui tasks may await them directly.

use std::collections::HashMap;
use std::io;
use std::path::Path;

use futures::{SinkExt, StreamExt};
use line_core::{
    AppError, Chat, ChatId, ChatListEntry, ClientMsgId, Contact, HistoryPage, HistoryRequest,
    MediaFile, MediaRequest, MessageId, Mid, Outgoing, PickerCatalog, PlaintextConsent,
    PredefinedReaction, SearchHit, SearchQuery, Settings,
};
use tokio::net::UnixStream;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio_util::codec::Framed;

use crate::PROTO_VERSION;
use crate::codec::{CodecError, FrameCodec, framed};
use crate::peer::{PeerError, verify_same_uid};
use crate::protocol::{Event, Frame, Request, Response};
use crate::server::HANDSHAKE_TIMEOUT;

/// Capacity of the event channel toward the GUI (`gpui-ce.md` §8.3). When the GUI stops
/// draining it, the driver stops reading the socket and the daemon eventually resyncs.
pub const DEFAULT_EVENT_CAPACITY: usize = 256;

/// One pushed event with its sequence number.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventFrame {
    /// See [`Event`] for the numbering rules.
    pub seq: u64,
    /// The event.
    pub event: Event,
}

/// Connecting or the handshake failed.
#[derive(Debug, thiserror::Error)]
pub enum ConnectError {
    /// The socket could not be reached (daemon not running, socket missing).
    #[error("connecting to the daemon socket failed: {0}")]
    Connect(#[source] io::Error),
    /// The daemon speaks another protocol version (only one binary was updated). Not worth
    /// retrying: the GUI shows 「デーモンのバージョンが一致しません」.
    #[error(
        "daemon speaks protocol {daemon_proto} (build {daemon_build}), we speak {PROTO_VERSION}"
    )]
    VersionMismatch {
        /// The daemon's version.
        daemon_proto: u32,
        /// The daemon's build string.
        daemon_build: String,
    },
    /// The daemon refused the connection for another reason.
    #[error("daemon refused the connection: {0}")]
    Refused(String),
    /// The socket is owned by another user.
    #[error(transparent)]
    Peer(#[from] PeerError),
    /// No `Welcome` within the handshake timeout.
    #[error("no Welcome within the handshake timeout")]
    Timeout,
    /// The daemon closed the connection or sent something other than `Welcome`.
    #[error("handshake failed: {0}")]
    Protocol(&'static str),
    /// Framing or socket error.
    #[error(transparent)]
    Codec(#[from] CodecError),
}

impl ConnectError {
    /// Whether this is a protocol version mismatch.
    pub fn is_version_mismatch(&self) -> bool {
        matches!(self, ConnectError::VersionMismatch { .. })
    }
}

/// A request failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RequestError {
    /// The daemon answered with an error.
    #[error(transparent)]
    Daemon(#[from] AppError),
    /// The connection is gone; reconnect.
    #[error("disconnected from the daemon")]
    Disconnected,
    /// The daemon answered with a response of the wrong kind (a daemon bug).
    #[error("unexpected response kind")]
    UnexpectedResponse,
}

/// Why the connection driver stopped with an error. A clean close is `Ok(())`: the daemon
/// closed the socket, every [`Client`] was dropped, or the event receiver was dropped
/// (either one alone ends the connection; the GUI keeps both for the connection's life).
#[derive(Debug, thiserror::Error)]
pub enum ConnectionError {
    /// Framing or socket error.
    #[error(transparent)]
    Codec(#[from] CodecError),
    /// The daemon sent a frame that is not allowed after the handshake.
    #[error("protocol violation: {0}")]
    Protocol(&'static str),
}

struct Command {
    body: Request,
    reply: oneshot::Sender<Result<Response, RequestError>>,
}

/// Sends requests over a [`Connection`]. Cheap to clone; usable from any thread and any
/// executor.
#[derive(Debug, Clone)]
pub struct Client {
    commands: mpsc::UnboundedSender<Command>,
}

/// An established connection.
#[derive(Debug)]
pub struct Connection {
    /// Request handle.
    pub client: Client,
    /// Pushed events; the first is always the [`Event::Snapshot`]. Closes when the
    /// connection ends.
    pub events: mpsc::Receiver<EventFrame>,
    /// The daemon's build string from `Welcome`.
    pub daemon_build: String,
    /// The connection driver; finishes when the connection ends.
    pub driver: JoinHandle<Result<(), ConnectionError>>,
}

/// Connects to the daemon socket at `path` and runs the handshake.
pub async fn connect(path: &Path, build: &str) -> Result<Connection, ConnectError> {
    let stream = UnixStream::connect(path)
        .await
        .map_err(ConnectError::Connect)?;
    handshake(stream, build, DEFAULT_EVENT_CAPACITY).await
}

/// Runs the handshake on a connected stream and spawns the driver on the current runtime.
pub async fn handshake(
    stream: UnixStream,
    build: &str,
    event_capacity: usize,
) -> Result<Connection, ConnectError> {
    verify_same_uid(&stream)?;
    let mut io = framed(stream);
    io.send(Frame::Hello {
        proto: PROTO_VERSION,
        build: build.to_owned(),
    })
    .await?;
    let welcome = tokio::time::timeout(HANDSHAKE_TIMEOUT, io.next())
        .await
        .map_err(|_| ConnectError::Timeout)?;
    let daemon_build = match welcome {
        Some(Ok(Frame::Welcome { proto, build, .. })) if proto != PROTO_VERSION => {
            return Err(ConnectError::VersionMismatch {
                daemon_proto: proto,
                daemon_build: build,
            });
        }
        Some(Ok(Frame::Welcome {
            error: Some(reason),
            ..
        })) => return Err(ConnectError::Refused(reason)),
        Some(Ok(Frame::Welcome { build, .. })) => build,
        Some(Ok(_)) => return Err(ConnectError::Protocol("the first frame was not Welcome")),
        Some(Err(error)) => return Err(error.into()),
        None => return Err(ConnectError::Protocol("closed before Welcome")),
    };

    let (commands, command_rx) = mpsc::unbounded_channel();
    let (event_tx, events) = mpsc::channel(event_capacity);
    let driver = tokio::spawn(drive(io, command_rx, event_tx));
    Ok(Connection {
        client: Client { commands },
        events,
        daemon_build,
        driver,
    })
}

async fn drive(
    mut io: Framed<UnixStream, FrameCodec>,
    mut commands: mpsc::UnboundedReceiver<Command>,
    events: mpsc::Sender<EventFrame>,
) -> Result<(), ConnectionError> {
    let mut pending: HashMap<u64, oneshot::Sender<Result<Response, RequestError>>> = HashMap::new();
    let mut next_id: u64 = 0;
    loop {
        tokio::select! {
            frame = io.next() => match frame {
                None => return Ok(()),
                Some(Err(error)) => return Err(error.into()),
                Some(Ok(Frame::Resp { id, body })) => {
                    // A missing entry means the caller gave up waiting.
                    if let Some(reply) = pending.remove(&id) {
                        let _ = reply.send(body.map_err(RequestError::Daemon));
                    }
                }
                Some(Ok(Frame::Event { seq, body })) => {
                    if events.send(EventFrame { seq, event: body }).await.is_err() {
                        return Ok(());
                    }
                }
                Some(Ok(_)) => return Err(ConnectionError::Protocol("unexpected frame from the daemon")),
            },
            command = commands.recv() => match command {
                None => return Ok(()),
                Some(Command { body, reply }) => {
                    next_id += 1;
                    pending.insert(next_id, reply);
                    io.send(Frame::Req { id: next_id, body }).await?;
                }
            },
        }
    }
}

macro_rules! expect {
    ($response:expr, $pattern:pat => $value:expr) => {
        match $response? {
            $pattern => Ok($value),
            _ => Err(RequestError::UnexpectedResponse),
        }
    };
}

impl Client {
    /// Sends one request and waits for its response. Dropping the future abandons the wait
    /// (the daemon still carries the request out).
    pub async fn request(&self, body: Request) -> Result<Response, RequestError> {
        let (reply, response) = oneshot::channel();
        self.commands
            .send(Command { body, reply })
            .map_err(|_| RequestError::Disconnected)?;
        response.await.map_err(|_| RequestError::Disconnected)?
    }

    async fn done(&self, body: Request) -> Result<(), RequestError> {
        expect!(self.request(body).await, Response::Done => ())
    }

    /// [`Request::ListChats`].
    pub async fn list_chats(&self) -> Result<Vec<ChatListEntry>, RequestError> {
        expect!(self.request(Request::ListChats).await, Response::Chats(chats) => chats)
    }

    /// [`Request::GetChat`].
    pub async fn get_chat(&self, chat: ChatId) -> Result<Option<Chat>, RequestError> {
        expect!(self.request(Request::GetChat { chat }).await, Response::Chat(chat) => chat)
    }

    /// [`Request::GetContacts`].
    pub async fn get_contacts(&self, mids: Vec<Mid>) -> Result<Vec<Contact>, RequestError> {
        expect!(
            self.request(Request::GetContacts { mids }).await,
            Response::Contacts(contacts) => contacts
        )
    }

    /// [`Request::LoadHistory`].
    pub async fn load_history(&self, request: HistoryRequest) -> Result<HistoryPage, RequestError> {
        expect!(
            self.request(Request::LoadHistory(request)).await,
            Response::History(page) => page
        )
    }

    /// [`Request::Send`].
    pub async fn send_message(&self, outgoing: Outgoing) -> Result<(), RequestError> {
        self.done(Request::Send(outgoing)).await
    }

    /// [`Request::RetrySend`].
    pub async fn retry_send(&self, client_msg_id: ClientMsgId) -> Result<(), RequestError> {
        self.done(Request::RetrySend { client_msg_id }).await
    }

    /// [`Request::DiscardSend`].
    pub async fn discard_send(&self, client_msg_id: ClientMsgId) -> Result<(), RequestError> {
        self.done(Request::DiscardSend { client_msg_id }).await
    }

    /// [`Request::MarkRead`].
    pub async fn mark_read(&self, chat: ChatId, up_to: MessageId) -> Result<(), RequestError> {
        self.done(Request::MarkRead { chat, up_to }).await
    }

    /// [`Request::React`].
    pub async fn react(
        &self,
        message: MessageId,
        reaction: PredefinedReaction,
    ) -> Result<(), RequestError> {
        self.done(Request::React { message, reaction }).await
    }

    /// [`Request::Unreact`].
    pub async fn unreact(&self, message: MessageId) -> Result<(), RequestError> {
        self.done(Request::Unreact { message }).await
    }

    /// [`Request::Unsend`].
    pub async fn unsend(&self, message: MessageId) -> Result<(), RequestError> {
        self.done(Request::Unsend { message }).await
    }

    /// [`Request::FetchMedia`].
    pub async fn fetch_media(&self, request: MediaRequest) -> Result<MediaFile, RequestError> {
        expect!(
            self.request(Request::FetchMedia(request)).await,
            Response::Media(file) => file
        )
    }

    /// [`Request::Search`].
    pub async fn search(&self, query: SearchQuery) -> Result<Vec<SearchHit>, RequestError> {
        expect!(
            self.request(Request::Search(query)).await,
            Response::SearchHits(hits) => hits
        )
    }

    /// [`Request::StartLogin`].
    pub async fn start_login(&self) -> Result<(), RequestError> {
        self.done(Request::StartLogin).await
    }

    /// [`Request::CancelLogin`].
    pub async fn cancel_login(&self) -> Result<(), RequestError> {
        self.done(Request::CancelLogin).await
    }

    /// [`Request::Logout`].
    pub async fn logout(&self) -> Result<(), RequestError> {
        self.done(Request::Logout).await
    }

    /// [`Request::UnlockKeyring`].
    pub async fn unlock_keyring(&self) -> Result<(), RequestError> {
        self.done(Request::UnlockKeyring).await
    }

    /// [`Request::GetSettings`].
    pub async fn settings(&self) -> Result<Settings, RequestError> {
        expect!(
            self.request(Request::GetSettings).await,
            Response::Settings(settings) => settings
        )
    }

    /// [`Request::SetSettings`].
    pub async fn set_settings(&self, settings: Settings) -> Result<(), RequestError> {
        self.done(Request::SetSettings(settings)).await
    }

    /// [`Request::SetPlaintextConsent`].
    pub async fn set_plaintext_consent(
        &self,
        chat: ChatId,
        consent: PlaintextConsent,
    ) -> Result<(), RequestError> {
        self.done(Request::SetPlaintextConsent { chat, consent })
            .await
    }

    /// [`Request::GetPicker`].
    pub async fn picker(&self) -> Result<PickerCatalog, RequestError> {
        expect!(
            self.request(Request::GetPicker).await,
            Response::Picker(catalog) => catalog
        )
    }

    /// [`Request::ActivateGui`].
    pub async fn activate_gui(
        &self,
        token: Option<String>,
        chat: Option<ChatId>,
    ) -> Result<(), RequestError> {
        self.done(Request::ActivateGui { token, chat }).await
    }

    /// [`Request::SetFocus`].
    pub async fn set_focus(&self, chat: Option<ChatId>) -> Result<(), RequestError> {
        self.done(Request::SetFocus { chat }).await
    }
}
