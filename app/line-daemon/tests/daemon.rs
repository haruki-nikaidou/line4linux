//! Runs the real `line-daemon` binary on a temporary runtime directory
//! (`XDG_RUNTIME_DIR` override) and talks to it with the `line-ipc` client.

use std::fs;
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixDatagram, UnixListener};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use line_core::{
    AppError, AppEvent, ClientMsgId, ColorScheme, DeviceKind, EnterKey, IdentityOverride,
    KeyringState, NotificationPreview, Outgoing, OutgoingContent, Redacted, SessionState, Settings,
};
use line_daemon::{BUILD, EXIT_ALREADY_RUNNING, logging, strings};
use line_ipc::{
    APP_ID, Connection, Event, EventFrame, Request, RequestError, Response, SOCKET_FILE,
};
use tempfile::TempDir;

const TIMEOUT: Duration = Duration::from_secs(20);

/// Temporary XDG directories plus a fake `NOTIFY_SOCKET`.
struct Env {
    root: TempDir,
    notify: UnixDatagram,
}

impl Env {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        for dir in ["run", "state", "cache", "config", "data"] {
            fs::create_dir(root.path().join(dir)).unwrap();
        }
        fs::set_permissions(root.path().join("run"), fs::Permissions::from_mode(0o700)).unwrap();
        let notify = UnixDatagram::bind(root.path().join("notify.sock")).unwrap();
        notify.set_read_timeout(Some(TIMEOUT)).unwrap();
        Env { root, notify }
    }

    fn runtime_dir(&self) -> PathBuf {
        self.root.path().join("run").join(APP_ID)
    }

    fn socket(&self) -> PathBuf {
        self.runtime_dir().join(SOCKET_FILE)
    }

    /// `line-daemon <args>` in this environment. Stdout and stderr are left unset, so
    /// `output()` captures them and [`Daemon::spawn`] discards them.
    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_line-daemon"));
        command.args(args);
        self.configure(&mut command);
        command
    }

    fn configure(&self, command: &mut Command) {
        let root = self.root.path();
        command
            .env("XDG_RUNTIME_DIR", root.join("run"))
            .env("XDG_STATE_HOME", root.join("state"))
            .env("XDG_DATA_HOME", root.join("data"))
            .env("XDG_CACHE_HOME", root.join("cache"))
            // The demo applies `Settings::autostart` (on by default) to the XDG autostart entry.
            .env("XDG_CONFIG_HOME", root.join("config"))
            .env("NOTIFY_SOCKET", root.join("notify.sock"))
            .env("RUST_LOG", "info")
            .env_remove("JOURNAL_STREAM")
            // No session bus in the temporary runtime directory: no desktop notifications.
            .env_remove("DBUS_SESSION_BUS_ADDRESS")
            .env_remove("LISTEN_FDS")
            .env_remove("LISTEN_PID")
            .env_remove("LISTEN_FDNAMES")
            .stdin(Stdio::null());
    }

    /// Waits for the daemon's `READY=1`.
    fn wait_ready(&self) {
        let mut buffer = [0; 512];
        let len = self.notify.recv(&mut buffer).expect("no sd_notify message");
        let message = std::str::from_utf8(&buffer[..len]).unwrap();
        assert!(message.lines().any(|line| line == "READY=1"), "{message}");
    }
}

/// A running daemon; killed if the test fails before it is stopped.
struct Daemon(Child);

impl Daemon {
    fn spawn(mut command: Command) -> Self {
        Daemon(
            command
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        )
    }

    fn terminate(mut self) -> ExitStatus {
        // SAFETY: plain kill(2) on our own child, which has not been reaped yet.
        let result = unsafe { libc::kill(self.0.id() as libc::pid_t, libc::SIGTERM) };
        assert_eq!(result, 0);
        let deadline = Instant::now() + TIMEOUT;
        loop {
            if let Some(status) = self.0.try_wait().unwrap() {
                return status;
            }
            assert!(Instant::now() < deadline, "the daemon ignored SIGTERM");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        if self.0.try_wait().ok().flatten().is_none() {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

async fn connect(socket: &Path) -> Connection {
    tokio::time::timeout(TIMEOUT, line_ipc::connect(socket, "line-daemon-test"))
        .await
        .expect("connect timed out")
        .expect("connect failed")
}

async fn next_event(connection: &mut Connection) -> EventFrame {
    tokio::time::timeout(TIMEOUT, connection.events.recv())
        .await
        .expect("no event in time")
        .expect("connection closed")
}

/// Welcome, Snapshot, request round trips, and the Backend's events arriving as
/// `Event::App`.
async fn check_session(socket: &Path) {
    let mut connection = connect(socket).await;
    assert_eq!(connection.daemon_build, BUILD);

    let EventFrame {
        event: Event::Snapshot(snapshot),
        ..
    } = next_event(&mut connection).await
    else {
        panic!("the first event is not the snapshot");
    };
    assert!(snapshot.state.demo);

    let settings = connection
        .client
        .request(Request::GetSettings)
        .await
        .unwrap();
    assert_eq!(settings, Response::Settings(snapshot.settings.clone()));

    // A send is answered at once; its progress arrives as Backend events.
    let chat = snapshot
        .chats
        .first()
        .expect("the demo has chats")
        .chat
        .clone();
    let client_msg_id = ClientMsgId::new_random();
    let done = connection
        .client
        .request(Request::Send(Outgoing {
            client_msg_id,
            chat,
            content: OutgoingContent::Text {
                text: Redacted::new("synthetic test message".to_owned()),
                mentions: Vec::new(),
                sticons: Vec::new(),
            },
            reply_to: None,
        }))
        .await
        .unwrap();
    assert_eq!(done, Response::Done);
    loop {
        match next_event(&mut connection).await.event {
            Event::App(AppEvent::Outbox(entry))
                if entry.outgoing.client_msg_id == client_msg_id =>
            {
                break;
            }
            Event::App(_) => {}
            other => panic!("unexpected event {other:?}"),
        }
    }

    // Answered by the daemon itself and published to every client.
    let token = Some("activation-token".to_owned());
    let done = connection
        .client
        .request(Request::ActivateGui {
            token: token.clone(),
            chat: None,
        })
        .await
        .unwrap();
    assert_eq!(done, Response::Done);
    loop {
        match next_event(&mut connection).await.event {
            Event::Activate { token: got, chat } => {
                assert_eq!((got, chat), (token, None));
                break;
            }
            Event::App(_) => {}
            other => panic!("unexpected event {other:?}"),
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn demo_daemon_serves_a_client_and_stops_on_sigterm() {
    let env = Env::new();
    let daemon = Daemon::spawn(env.command(&["--demo"]));
    env.wait_ready();

    check_session(&env.socket()).await;

    let status = daemon.terminate();
    assert!(status.success(), "{status}");
    assert!(
        !env.socket().exists(),
        "the self-bound socket was not removed"
    );
    assert_eq!(
        fs::metadata(env.runtime_dir())
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );

    let logs = env.root.path().join("state/line4linux/logs");
    assert_eq!(
        fs::metadata(&logs).unwrap().permissions().mode() & 0o777,
        0o700
    );
    let log_file = fs::read_dir(&logs)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .find(|name| name.starts_with(logging::LOG_FILE_PREFIX))
        .expect("no log file");
    let log = fs::read_to_string(logs.join(log_file)).unwrap();
    assert!(log.contains("ready"), "{log}");
}

/// Issue #23: every setting reaches the demo backend over IPC and a new connection (a GUI
/// restart) gets it back in its snapshot; values the daemon must not use are refused.
#[tokio::test(flavor = "multi_thread")]
async fn settings_round_trip_and_survive_a_gui_restart() {
    let env = Env::new();
    let _daemon = Daemon::spawn(env.command(&["--demo"]));
    env.wait_ready();

    let mut first = connect(&env.socket()).await;
    let Event::Snapshot(snapshot) = next_event(&mut first).await.event else {
        panic!("the first event is not the snapshot");
    };
    // Every field differs from the default.
    let changed = Settings {
        notifications: false,
        notification_preview: NotificationPreview::SenderOnly,
        device: DeviceKind::IosIpad,
        identity: IdentityOverride {
            app_version: Some("26.20.1".to_owned()),
            system_version: Some("18.2".to_owned()),
            hostname: Some("synthetic-host".to_owned()),
            model: Some("synthetic-model".to_owned()),
        },
        enter_key: EnterKey::Newline,
        font_size: 20,
        color_scheme: ColorScheme::Dark,
        autostart: false,
    };
    assert_eq!(snapshot.settings, Settings::default());
    assert_ne!(snapshot.settings, changed);

    let done = first
        .client
        .request(Request::SetSettings(changed.clone()))
        .await
        .unwrap();
    assert_eq!(done, Response::Done);
    loop {
        match next_event(&mut first).await.event {
            Event::App(AppEvent::Settings(settings)) => {
                assert_eq!(settings, changed);
                break;
            }
            Event::App(_) => {}
            other => panic!("unexpected event {other:?}"),
        }
    }

    let refused = [
        Settings {
            font_size: 21,
            ..changed.clone()
        },
        // A Windows version on the iPad profile.
        Settings {
            identity: IdentityOverride {
                app_version: Some("26.6.0.4004".to_owned()),
                ..changed.identity.clone()
            },
            ..changed.clone()
        },
    ];
    for settings in refused {
        let reply = first.client.request(Request::SetSettings(settings)).await;
        assert!(
            matches!(reply, Err(RequestError::Daemon(AppError::Invalid(_)))),
            "{reply:?}"
        );
    }
    drop(first);

    let mut second = connect(&env.socket()).await;
    let Event::Snapshot(snapshot) = next_event(&mut second).await.event else {
        panic!("the first event is not the snapshot");
    };
    assert_eq!(snapshot.settings, changed);
    assert_eq!(second.client.settings().await.unwrap(), changed);
}

#[tokio::test(flavor = "multi_thread")]
async fn second_instance_exits_because_of_the_lock() {
    let env = Env::new();
    let first = Daemon::spawn(env.command(&["--demo"]));
    env.wait_ready();

    let second = env.command(&["--demo"]).output().unwrap();
    assert_eq!(second.status.code(), Some(i32::from(EXIT_ALREADY_RUNNING)));
    let stderr = String::from_utf8(second.stderr).unwrap();
    assert!(stderr.contains(strings::ALREADY_RUNNING), "{stderr}");
    assert!(stderr.contains("daemon.lock"), "{stderr}");

    // The first instance is unaffected and keeps its socket.
    check_session(&env.socket()).await;
    assert!(first.terminate().success());
}

#[tokio::test(flavor = "multi_thread")]
async fn serves_a_socket_activated_listener_and_leaves_it_in_place() {
    let env = Env::new();
    fs::create_dir(env.runtime_dir()).unwrap();
    let listener = UnixListener::bind(env.socket()).unwrap();
    let fd = listener.as_raw_fd();

    // What systemd does: the listener as fd 3, LISTEN_FDS=1, LISTEN_PID=<daemon pid>.
    let mut shell = Command::new("sh");
    shell
        .args(["-c", "export LISTEN_PID=$$; exec \"$0\" --demo"])
        .arg(env!("CARGO_BIN_EXE_line-daemon"));
    env.configure(&mut shell);
    shell.env("LISTEN_FDS", "1");
    // SAFETY: only async-signal-safe calls (dup2, fcntl) between fork and exec.
    unsafe {
        shell.pre_exec(move || {
            let result = if fd == 3 {
                libc::fcntl(3, libc::F_SETFD, 0)
            } else {
                libc::dup2(fd, 3)
            };
            if result == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let daemon = Daemon::spawn(shell);
    env.wait_ready();

    check_session(&env.socket()).await;

    assert!(daemon.terminate().success());
    assert!(
        env.socket().exists(),
        "the socket-activated socket was removed"
    );
    drop(listener);
}

/// Without a Secret Service the engine serves the logged-out state and refuses to log in
/// (owner decision: no credential storage without a provider).
#[tokio::test(flavor = "multi_thread")]
async fn without_demo_serves_the_engine_without_a_keyring() {
    let env = Env::new();
    let daemon = Daemon::spawn(env.command(&[]));
    env.wait_ready();

    let mut connection = connect(&env.socket()).await;
    let EventFrame {
        event: Event::Snapshot(snapshot),
        ..
    } = next_event(&mut connection).await
    else {
        panic!("the first event is not the snapshot");
    };
    assert!(!snapshot.state.demo);
    assert_eq!(snapshot.state.keyring, KeyringState::NoSecretService);
    assert_eq!(snapshot.state.session, SessionState::LoggedOut);
    assert!(matches!(
        connection.client.start_login().await,
        Err(RequestError::Daemon(AppError::NoSecretService))
    ));
    drop(connection);

    let status = daemon.terminate();
    assert!(status.success(), "{status}");
}
