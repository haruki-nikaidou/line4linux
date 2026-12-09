//! line4linux GUI: a thin gpui-ce client of `line-daemon` (AGENTS.md, gpui-ce.md §8).

mod app;
mod assets;
mod components;
mod format;
mod icons;
mod strings;
pub mod system;
mod theme;
mod views;

use std::ffi::OsString;

use anyhow::Context as _;
use line_core::ChatId;
use line_ipc::RuntimeDir;
use system::instance::{self, Instance};
use system::ipc;
use tracing::{info, warn};
use tracing_subscriber::EnvFilter;

/// Selects a chat at start-up; the daemon passes it when a notification starts the GUI.
const OPEN_CHAT: &str = "--open-chat";

fn main() -> anyhow::Result<()> {
    system::images::return_freed_frames();
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();
    let open_chat = open_chat(std::env::args_os().skip(1));
    let runtime_dir = RuntimeDir::resolve().context("locate the daemon socket")?;
    let socket = runtime_dir.socket_path();
    // Held until the process exits.
    let _lock = match instance::acquire(&runtime_dir) {
        Ok(Instance::First(lock)) => Some(lock),
        Ok(Instance::Running) => {
            info!("line-gui is already running; asking the daemon to raise it");
            return instance::forward(&socket, open_chat);
        }
        Err(error) => {
            warn!("{error:#}; running without the single-instance lock");
            None
        }
    };
    let bridge = ipc::spawn(socket).context("start the IPC thread")?;
    app::run(bridge, open_chat);
    Ok(())
}

/// The chat of `--open-chat <chat>` (or `--open-chat=<chat>`), the last one if repeated.
/// Other arguments and invalid chat ids are logged and ignored, so a launcher's extra
/// arguments never keep the window from opening.
fn open_chat(mut args: impl Iterator<Item = OsString>) -> Option<ChatId> {
    let mut chat = None;
    while let Some(arg) = args.next() {
        let inline = arg
            .to_str()
            .and_then(|arg| arg.strip_prefix(OPEN_CHAT)?.strip_prefix('='));
        let value = if let Some(value) = inline {
            Some(value.into())
        } else if arg == OPEN_CHAT {
            args.next()
        } else {
            warn!("ignoring the argument {arg:?}");
            continue;
        };
        match value
            .as_ref()
            .and_then(|value| value.to_str())
            .map(ChatId::parse)
        {
            Some(Ok(id)) => chat = Some(id),
            _ => warn!("{OPEN_CHAT} needs a chat id"),
        }
    }
    chat
}

#[cfg(test)]
mod tests {
    use super::*;

    const PEER: &str = "u00000000000000000000000000000002";

    fn parse(args: &[&str]) -> Option<ChatId> {
        open_chat(args.iter().map(OsString::from))
    }

    #[test]
    fn open_chat_takes_a_chat_id_in_either_form_and_ignores_the_rest() {
        let peer = ChatId::parse(PEER).ok();
        assert_eq!(parse(&["--open-chat", PEER]), peer);
        assert_eq!(parse(&[&format!("--open-chat={PEER}")]), peer);
        assert_eq!(parse(&["--unknown", "--open-chat", PEER]), peer);
        assert_eq!(parse(&["--open-chat", "not-a-mid"]), None);
        assert_eq!(parse(&["--open-chat"]), None);
        assert_eq!(parse(&["--open-chatter"]), None);
    }
}
