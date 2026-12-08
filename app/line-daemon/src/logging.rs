//! Log output (`linux-platform.md` §9.3): journald when the daemon's stdout or stderr is
//! connected to the journal, otherwise a daily rolling file in
//! `$XDG_STATE_HOME/line4linux/logs/` plus stderr.
//!
//! The filter comes from `RUST_LOG` (default `info`). Never log secrets or message bodies;
//! wrap them in `line_core::Redacted`.

use std::fs::{self, DirBuilder, File, Permissions};
use std::io;
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use anyhow::Context;
use line_ipc::XDG_SUBDIR;
use tracing_appender::non_blocking::WorkerGuard;
use tracing_appender::rolling::{RollingFileAppender, Rotation};
use tracing_subscriber::EnvFilter;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

/// File name prefix of the rolling log files (`line-daemon.YYYY-MM-DD.log`).
pub const LOG_FILE_PREFIX: &str = "line-daemon";

/// How many daily log files are kept.
pub const MAX_LOG_FILES: usize = 7;

/// Where the logs go.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LogTarget {
    /// The systemd journal, with structured fields.
    Journald,
    /// Rolling files in this directory, plus stderr.
    File(PathBuf),
    /// Stderr only: there is no state directory (no `$XDG_STATE_HOME` and no `$HOME`).
    Stderr,
}

/// Keeps the file writer flushing; drop it last, when the process exits.
#[derive(Debug)]
#[must_use = "dropping the guard stops writing the log file"]
pub struct LogGuard {
    target: LogTarget,
    _writer: Option<WorkerGuard>,
}

impl LogGuard {
    /// Where the logs go.
    pub fn target(&self) -> &LogTarget {
        &self.target
    }
}

/// Installs the global `tracing` subscriber.
pub fn init() -> anyhow::Result<LogGuard> {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));

    if under_journald() {
        match tracing_journald::layer() {
            Ok(journald) => {
                tracing_subscriber::registry()
                    .with(filter)
                    .with(journald)
                    .try_init()?;
                return Ok(LogGuard {
                    target: LogTarget::Journald,
                    _writer: None,
                });
            }
            // Fall through to the file: stderr goes to the journal anyway.
            Err(error) => eprintln!("journald logging unavailable ({error}); logging to a file"),
        }
    }

    let Some(dir) = log_dir() else {
        tracing_subscriber::registry()
            .with(filter)
            .with(tracing_subscriber::fmt::layer().with_writer(io::stderr))
            .try_init()?;
        tracing::warn!("no state directory (XDG_STATE_HOME or HOME); logging to stderr only");
        return Ok(LogGuard {
            target: LogTarget::Stderr,
            _writer: None,
        });
    };

    create_private_dir(&dir)
        .with_context(|| format!("creating the log directory {}", dir.display()))?;
    let appender = RollingFileAppender::builder()
        .rotation(Rotation::DAILY)
        .filename_prefix(LOG_FILE_PREFIX)
        .filename_suffix("log")
        .max_log_files(MAX_LOG_FILES)
        .build(&dir)
        .with_context(|| format!("opening a log file in {}", dir.display()))?;
    let (writer, guard) = tracing_appender::non_blocking(appender);
    let file = tracing_subscriber::fmt::layer()
        .with_ansi(false)
        .with_writer(writer);
    tracing_subscriber::registry()
        .with(filter)
        .with(file)
        .with(tracing_subscriber::fmt::layer().with_writer(io::stderr))
        .try_init()?;
    Ok(LogGuard {
        target: LogTarget::File(dir),
        _writer: Some(guard),
    })
}

/// `$XDG_STATE_HOME/line4linux/logs` (`linux-platform.md` §9.2).
pub fn log_dir() -> Option<PathBuf> {
    dirs::state_dir().map(|state| state.join(XDG_SUBDIR).join("logs"))
}

/// Whether stdout or stderr is the journal stream systemd announced in `$JOURNAL_STREAM`.
/// The variable alone is not enough: it is inherited by children whose output goes
/// elsewhere, so systemd.exec says to compare it with `fstat` of fd 1/2.
fn under_journald() -> bool {
    let Some(value) = std::env::var_os("JOURNAL_STREAM") else {
        return false;
    };
    let Some(value) = value.to_str() else {
        return false;
    };
    let (stdout, stderr) = (io::stdout(), io::stderr());
    let ids = [stdout.as_fd(), stderr.as_fd()]
        .into_iter()
        .filter_map(file_id);
    journal_stream_matches(value, ids)
}

/// Whether `JOURNAL_STREAM` (`<st_dev>:<st_ino>`, both decimal) names one of `ids`.
fn journal_stream_matches(value: &str, ids: impl IntoIterator<Item = (u64, u64)>) -> bool {
    let Some((dev, ino)) = value.split_once(':') else {
        return false;
    };
    let (Ok(dev), Ok(ino)) = (dev.parse::<u64>(), ino.parse::<u64>()) else {
        return false;
    };
    ids.into_iter().any(|id| id == (dev, ino))
}

/// `(st_dev, st_ino)` of an open file descriptor.
fn file_id(fd: BorrowedFd<'_>) -> Option<(u64, u64)> {
    let file = File::from(fd.try_clone_to_owned().ok()?);
    let metadata = file.metadata().ok()?;
    Some((metadata.dev(), metadata.ino()))
}

/// Creates `path` (and parents) and sets it to mode 0700.
pub(crate) fn create_private_dir(path: &Path) -> io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(path)?;
    fs::set_permissions(path, Permissions::from_mode(0o700))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn journal_stream_must_match_an_open_descriptor() {
        let file = tempfile::tempfile().unwrap();
        let id = file_id(file.as_fd()).unwrap();
        let value = format!("{}:{}", id.0, id.1);

        assert!(journal_stream_matches(&value, [(1, 1), id]));
        assert!(!journal_stream_matches(&value, [(id.0, id.1 + 1)]));
        assert!(!journal_stream_matches("", [id]));
        assert!(!journal_stream_matches(&format!("{}", id.0), [id]));
        assert!(!journal_stream_matches("x:1", [id]));
    }
}
