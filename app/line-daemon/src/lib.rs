//! line4linux daemon: process wiring around a `line_service::Backend`.
//!
//! Lifecycle (`docs/src/architecture/README.md`, `linux-platform.md` §5): logging →
//! runtime directory (0700) → `flock(daemon.lock)` → listener (socket activation or
//! self-bound, 0600) → Backend → `READY=1` → serve until SIGTERM/SIGINT → `STOPPING=1`,
//! close clients, remove a self-bound socket, release the lock.
//!
//! The binary is generic over [`Backend`]: [`serve`] takes any implementation. In
//! milestone M1 only `--demo` (`DemoBackend`) exists; without it the daemon exits with
//! [`StartError::NoEngine`].

pub mod adapter;
pub mod cli;
pub mod error;
pub mod instance;
pub mod listener;
pub mod logging;
pub mod strings;

use std::sync::Arc;

use anyhow::Context;
use line_ipc::{EventPublisher, RuntimeDir, RuntimeDirSource, Server};
use line_service::{Backend, DemoBackend, DemoConfig};
use sd_notify::NotifyState;
use tokio::signal::unix::{SignalKind, signal};

pub use crate::adapter::{BackendHandler, forward_events};
pub use crate::cli::{Command, Options};
pub use crate::error::{EXIT_ALREADY_RUNNING, EXIT_USAGE, StartError};
pub use crate::instance::InstanceLock;
pub use crate::listener::{IpcListener, SocketCleanup};

/// Build string sent in `Welcome` and printed by `--version`.
pub const BUILD: &str = concat!("line-daemon ", env!("CARGO_PKG_VERSION"));

/// Seed of the demo data, so every `--demo` run shows the same synthetic chats.
pub const DEMO_SEED: u64 = 1;

/// Runs the daemon until SIGTERM or SIGINT. Must run inside a tokio runtime.
pub async fn run(options: Options) -> anyhow::Result<()> {
    // Registered first, so a signal during start-up is not lost.
    let mut sigterm = signal(SignalKind::terminate()).context("installing the SIGTERM handler")?;
    let mut sigint = signal(SignalKind::interrupt()).context("installing the SIGINT handler")?;
    let shutdown = async move {
        tokio::select! {
            _ = sigterm.recv() => tracing::info!("SIGTERM received; shutting down"),
            _ = sigint.recv() => tracing::info!("SIGINT received; shutting down"),
        }
    };

    let runtime_dir = RuntimeDir::resolve()?;
    if runtime_dir.source == RuntimeDirSource::CacheFallback {
        tracing::warn!(
            path = %runtime_dir.path.display(),
            "XDG_RUNTIME_DIR is not set; using the cache fallback as runtime directory"
        );
    }
    runtime_dir.create().with_context(|| {
        format!(
            "creating the runtime directory {}",
            runtime_dir.path.display()
        )
    })?;
    let lock = InstanceLock::acquire(&runtime_dir.lock_path())?;
    tracing::debug!(lock = %lock.path().display(), "single-instance lock taken");
    let listener = IpcListener::open(&runtime_dir.socket_path())?;

    if !options.demo {
        return Err(StartError::NoEngine.into());
    }
    // Decrypted-media stand-ins live here, so the directory is private like the real cache.
    let cache_dir = dirs::cache_dir()
        .context("no cache directory (XDG_CACHE_HOME or HOME) for the demo media")?
        .join(line_ipc::XDG_SUBDIR)
        .join("demo");
    logging::create_private_dir(&cache_dir)
        .with_context(|| format!("creating the demo cache {}", cache_dir.display()))?;
    let mut config = DemoConfig::new(DEMO_SEED, cache_dir);
    options.scenario.configure(&mut config);
    let backend = DemoBackend::new(config).await;
    tracing::info!("serving the demo backend");
    serve(backend, listener, shutdown).await
}

/// Serves `backend` on `listener` until `shutdown` completes: publishes the Backend's
/// events, sends `READY=1`, then on shutdown sends `STOPPING=1`, closes every client
/// connection and removes a self-bound socket file.
///
/// Fails if the Backend closes its event channel (it has stopped working).
pub async fn serve<B: Backend>(
    backend: B,
    listener: IpcListener,
    shutdown: impl Future<Output = ()>,
) -> anyhow::Result<()> {
    let publisher = EventPublisher::default();
    // Before the first connection, so no event is lost.
    let events = backend.subscribe();
    let handler = Arc::new(BackendHandler::new(backend, publisher.clone()));
    let (listener, _socket_cleanup) = listener.into_tokio()?;
    let server = Server::new(Arc::clone(&handler), publisher.clone(), BUILD);

    notify(&[NotifyState::Ready, NotifyState::Status("serving")]);
    tracing::info!("ready");

    let result = tokio::select! {
        () = server.serve(listener) => Ok(()),
        () = forward_events(events, &publisher) => {
            Err(anyhow::anyhow!("the backend closed its event channel"))
        }
        () = shutdown => Ok(()),
    };
    notify(&[NotifyState::Stopping]);
    result?;
    tracing::info!("stopped");
    Ok(())
}

/// `sd_notify`; a no-op outside systemd (`NOTIFY_SOCKET` unset).
fn notify(state: &[NotifyState<'_>]) {
    if let Err(error) = sd_notify::notify(state) {
        tracing::warn!(%error, "sd_notify failed");
    }
}
