//! line4linux daemon: process wiring around a `line_service::Backend`.
//!
//! Lifecycle (`docs/src/architecture/README.md`, `linux-platform.md` §5): logging →
//! runtime directory (0700) → `flock(daemon.lock)` → listener (socket activation or
//! self-bound, 0600) → Backend → `READY=1` → serve until SIGTERM/SIGINT or the tray's 終了 →
//! `STOPPING=1`, close clients, remove a self-bound socket, release the lock.
//!
//! The binary is generic over [`Backend`]: [`serve`] takes any implementation. By default
//! it serves the LINE engine (`line_service::Engine`); `--demo` serves the synthetic
//! `DemoBackend` instead.

pub mod adapter;
pub mod autostart;
pub mod cli;
pub mod error;
pub mod gui;
pub mod instance;
pub mod listener;
pub mod logging;
pub mod notifications;
pub mod strings;
pub mod tray;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use line_ipc::{Event, EventPublisher, RuntimeDir, RuntimeDirSource, Server};
use line_service::{Backend, DemoBackend, DemoConfig, Engine, EngineConfig};
use sd_notify::NotifyState;
use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::Notify;

use crate::autostart::Autostart;
use crate::gui::Gui;
use crate::notifications::DaemonHost;

pub use crate::adapter::{BackendHandler, forward_events};
pub use crate::cli::Options;
pub use crate::error::{EXIT_ALREADY_RUNNING, EXIT_USAGE, StartError};
pub use crate::instance::InstanceLock;
pub use crate::listener::{IpcListener, SocketCleanup};

/// Build string sent in `Welcome` and printed by `--version`.
pub const BUILD: &str = concat!("line-daemon ", env!("CARGO_PKG_VERSION"));

/// Seed of the demo data, so every `--demo` run shows the same synthetic chats.
pub const DEMO_SEED: u64 = 1;

/// How long the tray's 終了 waits for connected GUIs to quit before the daemon stops anyway.
pub const QUIT_GRACE: Duration = Duration::from_secs(2);

/// Runs the daemon until SIGTERM, SIGINT or the tray's 終了. Must run inside a tokio runtime.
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
        let data_dir = dirs::data_dir()
            .context("no data directory (XDG_DATA_HOME or HOME)")?
            .join(line_ipc::XDG_SUBDIR);
        let cache_dir = dirs::cache_dir()
            .context("no cache directory (XDG_CACHE_HOME or HOME)")?
            .join(line_ipc::XDG_SUBDIR);
        logging::create_private_dir(&cache_dir)
            .with_context(|| format!("creating the media cache {}", cache_dir.display()))?;
        let engine = Engine::start(EngineConfig::new(data_dir, cache_dir)).await;
        tracing::info!("serving the LINE engine");
        let result = serve(
            engine.clone(),
            listener,
            shutdown,
            DesktopEnv::detect().await,
        )
        .await;
        engine.shutdown().await;
        return result;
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
    serve(backend, listener, shutdown, DesktopEnv::detect().await).await
}

/// The desktop the daemon talks to: the D-Bus session bus (notifications, tray, badge,
/// autostart) and the user's configuration directory (autostart's `.desktop` file).
#[derive(Debug, Clone, Default)]
pub struct DesktopEnv {
    /// The session bus; `None` runs without notifications, tray and badge.
    pub session_bus: Option<zbus::Connection>,
    /// `$XDG_CONFIG_HOME`.
    pub config_dir: Option<PathBuf>,
}

impl DesktopEnv {
    /// The session bus of `DBUS_SESSION_BUS_ADDRESS` and `dirs::config_dir()`.
    pub async fn detect() -> DesktopEnv {
        DesktopEnv {
            session_bus: session_bus().await,
            config_dir: dirs::config_dir(),
        }
    }
}

/// Serves `backend` on `listener` until `shutdown` completes or the user picks 終了 in the
/// tray: publishes the Backend's events, shows desktop notifications, the tray and the
/// launcher badge, applies `Settings::autostart`, sends `READY=1`, then on shutdown sends
/// `STOPPING=1`, closes every client connection and removes a self-bound socket file.
///
/// Fails if the Backend closes its event channel (it has stopped working). Without a D-Bus
/// session bus the daemon runs without notifications, tray and badge; without a tray host it
/// runs without a visible tray.
pub async fn serve<B: Backend>(
    backend: B,
    listener: IpcListener,
    shutdown: impl Future<Output = ()>,
    desktop_env: DesktopEnv,
) -> anyhow::Result<()> {
    let publisher = EventPublisher::default();
    // Before the first connection and the first snapshot, so no event is lost.
    let events = backend.subscribe();
    let notifier_events = backend.subscribe();
    let tray_events = backend.subscribe();
    let autostart_events = backend.subscribe();
    let gui = Arc::new(Gui::new(publisher.clone()));
    let handler = Arc::new(BackendHandler::new(backend, Arc::clone(&gui)));
    let (listener, _socket_cleanup) = listener.into_tokio()?;
    let server = Server::new(Arc::clone(&handler), publisher.clone(), BUILD);
    let host = DaemonHost::new(Arc::clone(&handler), Arc::clone(&gui));
    let quit = Notify::new();
    let desktop = async {
        let DesktopEnv {
            session_bus: session,
            config_dir,
        } = desktop_env;
        let autostart = Autostart::new(session.clone(), config_dir);
        tokio::join!(
            notify_desktop(session.as_ref(), &host, notifier_events),
            tray::run(
                handler.backend(),
                &gui,
                session.as_ref(),
                tray_events,
                &quit
            ),
            autostart::run(handler.backend(), &autostart, autostart_events),
        );
        // Without notifications and tray the daemon keeps serving.
        std::future::pending::<()>().await;
    };
    // Runs next to the server, so the GUIs still get the event.
    let quit_requested = async {
        quit.notified().await;
        close_guis(&publisher).await;
    };

    notify(&[NotifyState::Ready, NotifyState::Status("serving")]);
    tracing::info!("ready");

    let result = tokio::select! {
        () = server.serve(listener) => Ok(()),
        () = forward_events(events, &publisher) => {
            Err(anyhow::anyhow!("the backend closed its event channel"))
        }
        () = desktop => Ok(()),
        () = quit_requested => Ok(()),
        () = shutdown => Ok(()),
    };
    notify(&[NotifyState::Stopping]);
    result?;
    tracing::info!("stopped");
    Ok(())
}

/// The D-Bus session bus, if there is one.
async fn session_bus() -> Option<zbus::Connection> {
    match zbus::Connection::session().await {
        Ok(connection) => Some(connection),
        Err(error) => {
            tracing::warn!(
                %error,
                "no D-Bus session bus; desktop notifications, the tray and the badge are off"
            );
            None
        }
    }
}

/// Shows desktop notifications on the session bus; returns when that is impossible or the
/// Backend stopped.
async fn notify_desktop<B: Backend>(
    session: Option<&zbus::Connection>,
    host: &DaemonHost<B>,
    events: tokio::sync::broadcast::Receiver<line_core::AppEvent>,
) {
    let Some(connection) = session else { return };
    if let Err(error) = notifications::run(connection, host, events).await {
        tracing::warn!(%error, "desktop notifications are off");
    }
}

/// Asks every connected GUI to quit ([`Event::Quit`]) and waits up to [`QUIT_GRACE`] for them
/// to disconnect: a GUI that kept running would reconnect and, under socket activation,
/// start the daemon again.
async fn close_guis(publisher: &EventPublisher) {
    if let Err(error) = publisher.publish(Event::Quit) {
        tracing::error!(%error, "asking the GUI to quit failed");
        return;
    }
    let disconnected = async {
        while publisher.client_count() > 0 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    if tokio::time::timeout(QUIT_GRACE, disconnected)
        .await
        .is_err()
    {
        tracing::warn!("a GUI did not quit in time; stopping anyway");
    }
}

/// `sd_notify`; a no-op outside systemd (`NOTIFY_SOCKET` unset).
fn notify(state: &[NotifyState<'_>]) {
    if let Err(error) = sd_notify::notify(state) {
        tracing::warn!(%error, "sd_notify failed");
    }
}
