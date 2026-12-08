//! In-memory fakes for tests of code on either side of the socket (GUI tests, daemon
//! wiring tests): a closure-backed [`Handler`] and an in-process connection over
//! `UnixStream::pair`.

use std::sync::{Mutex, PoisonError};

use line_core::{AppError, Snapshot};
use tokio::net::UnixStream;
use tokio::task::JoinHandle;

use crate::client::{ConnectError, Connection, DEFAULT_EVENT_CAPACITY, handshake};
use crate::protocol::{Request, Response};
use crate::server::{Handler, ServeError, Server};

/// A [`Handler`] that serves a fixed snapshot and answers requests with a closure.
pub struct FnHandler<F> {
    snapshot: Mutex<Snapshot>,
    respond: F,
}

impl<F> FnHandler<F>
where
    F: Fn(Request) -> Result<Response, AppError> + Send + Sync + 'static,
{
    /// Serves `snapshot` and answers every request with `respond`.
    pub fn new(snapshot: Snapshot, respond: F) -> Self {
        FnHandler {
            snapshot: Mutex::new(snapshot),
            respond,
        }
    }

    /// Replaces the snapshot sent on the next connection or resync.
    pub fn set_snapshot(&self, snapshot: Snapshot) {
        *self.snapshot.lock().unwrap_or_else(PoisonError::into_inner) = snapshot;
    }
}

impl<F> Handler for FnHandler<F>
where
    F: Fn(Request) -> Result<Response, AppError> + Send + Sync + 'static,
{
    async fn snapshot(&self) -> Snapshot {
        self.snapshot
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    async fn handle(&self, request: Request) -> Result<Response, AppError> {
        (self.respond)(request)
    }
}

/// Connects a client to `server` in-process: `UnixStream::pair`, the server side on a
/// spawned task (returned), the client side through the normal handshake.
pub async fn connect_in_memory<H: Handler>(
    server: &Server<H>,
    build: &str,
) -> Result<(Connection, JoinHandle<Result<(), ServeError>>), ConnectError> {
    let (client_end, server_end) = UnixStream::pair().map_err(ConnectError::Connect)?;
    let server = server.clone();
    let task = tokio::spawn(async move { server.serve_connection(server_end).await });
    let connection = handshake(client_end, build, DEFAULT_EVENT_CAPACITY).await?;
    Ok((connection, task))
}
