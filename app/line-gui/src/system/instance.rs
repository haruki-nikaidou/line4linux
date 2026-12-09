//! Single instance (`linux-platform.md` §5.3): the first `line-gui` holds `flock` on
//! `gui.lock` in the runtime directory for its whole life. A second one forwards its
//! xdg-activation token and `--open-chat` to the daemon (`Request::ActivateGui`), which raises
//! the running GUI with `Event::Activate`, and exits without opening a window.
//!
//! The lock, not the daemon's client count, decides: two GUIs started at once (a double
//! click on a launcher) would each see the other connected and both exit.

use std::fs::{File, OpenOptions, TryLockError};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::time::Duration;

use anyhow::Context as _;
use line_core::ChatId;
use line_ipc::RuntimeDir;

use crate::system::ipc;

/// Environment variable a launcher passes the xdg-activation token in.
const ACTIVATION_TOKEN_ENV: &str = "XDG_ACTIVATION_TOKEN";

/// How long a second instance waits for the daemon, per step.
const FORWARD_TIMEOUT: Duration = Duration::from_secs(10);

/// Whether this process is the GUI.
pub enum Instance {
    /// No other GUI runs; the lock is held until the process exits (the file descriptor is
    /// close-on-exec, so programs the GUI opens never inherit it).
    First(File),
    /// Another GUI holds the lock.
    Running,
}

/// Takes the GUI lock in `dir`, creating the directory (0700) if needed.
pub fn acquire(dir: &RuntimeDir) -> anyhow::Result<Instance> {
    dir.create()
        .with_context(|| format!("creating the runtime directory {}", dir.path.display()))?;
    let path = dir.gui_lock_path();
    let file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(&path)
        .with_context(|| format!("opening the lock file {}", path.display()))?;
    match file.try_lock() {
        Ok(()) => Ok(Instance::First(file)),
        Err(TryLockError::WouldBlock) => Ok(Instance::Running),
        Err(TryLockError::Error(error)) => {
            Err(error).with_context(|| format!("locking {}", path.display()))
        }
    }
}

/// Asks the daemon at `socket` to raise the running GUI and open `chat`, passing on the
/// launcher's xdg-activation token.
pub fn forward(socket: &Path, chat: Option<ChatId>) -> anyhow::Result<()> {
    let token = std::env::var(ACTIVATION_TOKEN_ENV).ok();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("start a tokio runtime")?;
    runtime.block_on(async {
        let connection =
            tokio::time::timeout(FORWARD_TIMEOUT, line_ipc::connect(socket, ipc::BUILD))
                .await
                .context("the daemon did not answer in time")?
                .context("connect to the daemon")?;
        tokio::time::timeout(FORWARD_TIMEOUT, connection.client.activate_gui(token, chat))
            .await
            .context("the daemon did not answer in time")?
            .context("ask the daemon to raise the GUI")
    })
}

#[cfg(test)]
mod tests {
    use line_ipc::RuntimeDirSource;

    use super::*;

    #[test]
    fn the_lock_admits_one_gui_until_it_exits() {
        let base = tempfile::tempdir().unwrap();
        let dir = RuntimeDir {
            path: base.path().join("run"),
            source: RuntimeDirSource::Xdg,
        };
        let first = acquire(&dir).unwrap();
        assert!(matches!(first, Instance::First(_)));
        assert!(matches!(acquire(&dir).unwrap(), Instance::Running));
        drop(first);
        assert!(matches!(acquire(&dir).unwrap(), Instance::First(_)));
    }
}
