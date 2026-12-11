//! The daemon ↔ GUI IPC protocol: postcard frames over a length-delimited Unix socket, a
//! version handshake, an `SO_PEERCRED` same-uid check, and tokio server and client helpers.
//!
//! - [`protocol`]: [`Frame`], [`Request`], [`Response`], [`Event`] (payloads from
//!   `line_core::app`).
//! - [`codec`]: [`framed`], [`FrameCodec`], [`MAX_FRAME_LEN`].
//! - [`paths`]: [`APP_ID`], [`socket_path`], [`RuntimeDir`].
//! - [`server`]: [`Server`], [`Handler`], [`EventPublisher`] for `line-daemon`.
//! - [`client`]: [`connect`], [`Client`], [`Connection`] for `line-gui`.
//! - [`fake`]: [`fake::FnHandler`] and [`fake::connect_in_memory`] for tests.
//!
//! Contract: `docs/src/architecture/ipc.md`.

pub mod client;
pub mod codec;
pub mod fake;
pub mod paths;
pub mod peer;
pub mod protocol;
pub mod server;

pub use client::{
    Client, ConnectError, Connection, ConnectionError, DEFAULT_EVENT_CAPACITY, EventFrame,
    RequestError, connect, handshake,
};
pub use codec::{CodecError, EncodedFrame, FrameCodec, MAX_FRAME_LEN, framed};
pub use paths::{
    APP_ID, GUI_LOCK_FILE, LOCK_FILE, NoRuntimeDir, RuntimeDir, RuntimeDirSource, SOCKET_FILE,
    XDG_SUBDIR, socket_path,
};
pub use peer::{PeerError, verify_same_uid};
pub use protocol::{Event, Frame, Request, Response};
pub use server::{
    DEFAULT_QUEUE_CAPACITY, EventPublisher, HANDSHAKE_TIMEOUT, Handler, ServeError, Server,
};

/// Protocol version exchanged in `Hello` / `Welcome`. Bump it on any change to the encoded
/// form of [`Frame`] or of a type it carries: postcard is not self-describing, so GUI and
/// daemon must agree exactly.
pub const PROTO_VERSION: u32 = 8;
