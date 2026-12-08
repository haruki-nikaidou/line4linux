//! Single instance (`linux-platform.md` §5.3): `flock(LOCK_EX | LOCK_NB)` on
//! `daemon.lock` in the runtime directory, taken before the socket and the database.

use std::fs::{File, OpenOptions, TryLockError};
use std::io::{Read, Seek, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use anyhow::Context;

use crate::error::StartError;

/// The held lock; released when dropped (or when the process exits). The file itself
/// stays: deleting a lock file races with the next instance opening it.
#[derive(Debug)]
pub struct InstanceLock {
    _file: File,
    path: PathBuf,
}

impl InstanceLock {
    /// Takes the lock at `path` and records our pid in it. Fails with
    /// [`StartError::AlreadyRunning`] when another process holds it.
    pub fn acquire(path: &Path) -> anyhow::Result<Self> {
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(path)
            .with_context(|| format!("opening the lock file {}", path.display()))?;
        match file.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => {
                let mut content = String::new();
                let pid = file
                    .read_to_string(&mut content)
                    .ok()
                    .and_then(|_| content.trim().parse().ok());
                return Err(StartError::AlreadyRunning {
                    lock: path.to_owned(),
                    pid,
                }
                .into());
            }
            Err(TryLockError::Error(error)) => {
                return Err(error).with_context(|| format!("locking {}", path.display()));
            }
        }
        file.set_len(0)
            .and_then(|()| file.rewind())
            .and_then(|()| writeln!(file, "{}", std::process::id()))
            .with_context(|| format!("writing our pid to {}", path.display()))?;
        Ok(InstanceLock {
            _file: file,
            path: path.to_owned(),
        })
    }

    /// The lock file.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn second_lock_is_refused_until_the_first_is_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("daemon.lock");

        let first = InstanceLock::acquire(&path).unwrap();
        let error = InstanceLock::acquire(&path).unwrap_err();
        assert_eq!(
            error.downcast_ref::<StartError>(),
            Some(&StartError::AlreadyRunning {
                lock: path.clone(),
                pid: Some(std::process::id()),
            })
        );

        drop(first);
        InstanceLock::acquire(&path).unwrap();
    }
}
