//! The daemon's side of the GUI: which chat the GUI shows (`Request::SetFocus`), and raising
//! or starting the GUI with an xdg-activation token (`linux-platform.md` §7.6).
//!
//! With a GUI connected, [`Gui::activate`] publishes [`Event::Activate`] and the GUI raises its
//! window with the token. Without one it starts `line-gui` with the token in
//! `XDG_ACTIVATION_TOKEN` and the chat in `--open-chat`: through a transient systemd user unit
//! when the daemon runs under systemd, so the GUI does not inherit the daemon's sandbox, and as
//! a detached child otherwise.

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use line_core::ChatId;
use line_ipc::{CodecError, Event, EventPublisher};
use tokio::process::Command;

/// File name of the GUI binary, looked up next to `line-daemon`, else on `PATH`.
pub const GUI_BINARY: &str = "line-gui";

/// GUI option that selects a chat at start-up.
pub const OPEN_CHAT_OPTION: &str = "--open-chat";

/// Environment variable a Wayland client reads its xdg-activation token from.
pub const ACTIVATION_TOKEN_ENV: &str = "XDG_ACTIVATION_TOKEN";

/// What the daemon knows about the GUI and how it reaches it.
#[derive(Debug)]
pub struct Gui {
    publisher: EventPublisher,
    focus: Mutex<Option<ChatId>>,
}

impl Gui {
    /// Raises GUIs connected through `publisher`.
    pub fn new(publisher: EventPublisher) -> Self {
        Gui {
            publisher,
            focus: Mutex::new(None),
        }
    }

    /// Records the chat the GUI shows in its active window (`Request::SetFocus`).
    pub fn set_focus(&self, chat: Option<ChatId>) {
        tracing::debug!(focused = chat.is_some(), "GUI focus");
        *self.focus.lock().unwrap_or_else(PoisonError::into_inner) = chat;
    }

    /// The chat the GUI shows in its active window. `None` while no GUI is connected, so a
    /// GUI that went away without reporting does not keep a chat silent.
    pub fn focused_chat(&self) -> Option<ChatId> {
        if self.publisher.client_count() == 0 {
            return None;
        }
        self.focus
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Raises the GUI and opens `chat`, handing `token` to the compositor: publishes
    /// [`Event::Activate`] when a GUI is connected, otherwise starts one in the background.
    ///
    /// Fails only when the event cannot be encoded.
    pub fn activate(&self, token: Option<String>, chat: Option<ChatId>) -> Result<(), CodecError> {
        if self.publisher.client_count() > 0 {
            self.publisher.publish(Event::Activate { token, chat })?;
        } else {
            tokio::spawn(launch(token, chat));
        }
        Ok(())
    }
}

/// Starts the GUI; failures are logged.
async fn launch(token: Option<String>, chat: Option<ChatId>) {
    let binary = gui_binary();
    let mut args = vec![binary.into_os_string()];
    if let Some(chat) = &chat {
        args.push(OPEN_CHAT_OPTION.into());
        args.push(chat.to_string().into());
    }
    // `INVOCATION_ID` is set for every unit systemd starts.
    if std::env::var_os("INVOCATION_ID").is_some() {
        match systemd_run(&args, token.as_deref()).await {
            Ok(()) => {
                tracing::info!("started the GUI in a transient user unit");
                return;
            }
            Err(error) => {
                tracing::warn!(%error, "systemd-run failed; starting the GUI directly");
            }
        }
    }
    match spawn_detached(&args, token.as_deref()) {
        Ok(()) => tracing::info!("started the GUI"),
        Err(error) => tracing::warn!(%error, "starting the GUI failed"),
    }
}

/// `line-gui` next to this executable (a source build or one package), else the name for a
/// `PATH` lookup.
fn gui_binary() -> PathBuf {
    std::env::current_exe()
        .ok()
        .map(|exe| exe.with_file_name(GUI_BINARY))
        .filter(|path| path.is_file())
        .unwrap_or_else(|| PathBuf::from(GUI_BINARY))
}

/// `systemd-run --user` with a unit named after the App ID, as desktop launchers do
/// (`app-<APP_ID>-<random>.service`); the user manager's environment has `WAYLAND_DISPLAY`.
async fn systemd_run(args: &[OsString], token: Option<&str>) -> std::io::Result<()> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    let unit = format!(
        "app-{}-{:x}{:x}.service",
        line_ipc::APP_ID,
        std::process::id(),
        nanos
    );
    let mut command = Command::new("systemd-run");
    command.args(["--user", "--collect", "--quiet", "--unit", &unit]);
    if let Some(token) = token {
        command.arg(format!("--setenv={ACTIVATION_TOKEN_ENV}={token}"));
    }
    let status = command
        .arg("--")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .status()
        .await?;
    if status.success() {
        Ok(())
    } else {
        Err(std::io::Error::other(format!(
            "systemd-run exited with {status}"
        )))
    }
}

/// The GUI as a child in its own process group, reaped in the background.
fn spawn_detached(args: &[OsString], token: Option<&str>) -> std::io::Result<()> {
    let (program, args) = args.split_first().expect("the program is always there");
    let mut command = Command::new(program);
    command
        .args(args)
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(token) = token {
        command.env(ACTIVATION_TOKEN_ENV, token);
    }
    let mut child = command.spawn()?;
    tokio::spawn(async move {
        if let Err(error) = child.wait().await {
            tracing::debug!(%error, "waiting for the GUI failed");
        }
    });
    Ok(())
}
