//! Start-up failures the user can act on, with their exit codes. The systemd unit lists
//! these codes in `RestartPreventExitStatus=`, so they do not cause a restart loop.

use std::fmt;
use std::path::PathBuf;

use crate::strings;

/// Exit code of a usage error, including a run without `--demo` while no engine exists
/// (`EX_USAGE`).
pub const EXIT_USAGE: u8 = 64;

/// Exit code when another daemon already owns the lock or the socket (`EX_TEMPFAIL`).
pub const EXIT_ALREADY_RUNNING: u8 = 75;

/// A start-up failure with a Japanese message for the terminal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartError {
    /// Another process holds `daemon.lock`.
    AlreadyRunning {
        /// The lock file.
        lock: PathBuf,
        /// The pid recorded in the lock file, if readable.
        pid: Option<u32>,
    },
    /// Another process listens on `daemon.sock` although we got the lock (typically the
    /// systemd socket unit, during a manual run).
    SocketInUse {
        /// The socket.
        socket: PathBuf,
    },
    /// No `--demo`: there is no LINE engine until milestone M3.
    NoEngine,
}

impl StartError {
    /// Japanese text for the terminal (`strings`).
    pub fn user_message(&self) -> &'static str {
        match self {
            StartError::AlreadyRunning { .. } => strings::ALREADY_RUNNING,
            StartError::SocketInUse { .. } => strings::SOCKET_IN_USE,
            StartError::NoEngine => strings::NO_ENGINE,
        }
    }

    /// The process exit code.
    pub fn exit_code(&self) -> u8 {
        match self {
            StartError::AlreadyRunning { .. } | StartError::SocketInUse { .. } => {
                EXIT_ALREADY_RUNNING
            }
            StartError::NoEngine => EXIT_USAGE,
        }
    }
}

impl fmt::Display for StartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StartError::AlreadyRunning {
                lock,
                pid: Some(pid),
            } => write!(
                f,
                "another line-daemon (pid {pid}) holds the lock {}",
                lock.display()
            ),
            StartError::AlreadyRunning { lock, pid: None } => {
                write!(f, "another line-daemon holds the lock {}", lock.display())
            }
            StartError::SocketInUse { socket } => write!(
                f,
                "another process listens on {}; start the daemon through its systemd socket unit",
                socket.display()
            ),
            StartError::NoEngine => {
                f.write_str("the LINE engine is not implemented yet; only --demo is available")
            }
        }
    }
}

impl std::error::Error for StartError {}
