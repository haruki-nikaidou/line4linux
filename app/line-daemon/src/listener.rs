//! The IPC listening socket: inherited from systemd socket activation (`listen_fds()`), or
//! bound by the daemon itself for manual runs (`linux-platform.md` §5.1, §5.3).

use std::fs::{self, Permissions};
use std::io::ErrorKind;
use std::os::fd::{FromRawFd, OwnedFd};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};

use crate::error::StartError;

/// The listening socket, not yet registered with tokio. Dropping it removes a self-bound
/// socket file.
#[derive(Debug)]
pub struct IpcListener {
    listener: UnixListener,
    cleanup: SocketCleanup,
}

impl IpcListener {
    /// Takes the socket-activated listener if systemd passed one, otherwise binds
    /// `socket_path` (mode 0600). Call it while holding the instance lock: a socket file
    /// nobody listens on is then stale and is replaced.
    pub fn open(socket_path: &Path) -> anyhow::Result<Self> {
        let fds = sd_notify::listen_fds().context("reading LISTEN_FDS")?;
        match fds.len() {
            0 => Self::bind(socket_path),
            1 => {
                let fd = fds.into_iter().next().expect("one descriptor");
                // SAFETY: systemd passed this descriptor (LISTEN_PID is our pid) and nothing
                // else in the process owns it; `listen_fds` reads it only once here.
                let listener = UnixListener::from(unsafe { OwnedFd::from_raw_fd(fd) });
                let address = listener
                    .local_addr()
                    .context("the socket-activated descriptor is not a Unix socket")?;
                tracing::info!(address = ?address.as_pathname(), "using the socket-activated listener");
                Ok(IpcListener {
                    listener,
                    cleanup: SocketCleanup(None),
                })
            }
            count => bail!("systemd passed {count} sockets; the socket unit must listen on one"),
        }
    }

    fn bind(path: &Path) -> anyhow::Result<Self> {
        match UnixStream::connect(path) {
            Ok(_) => {
                return Err(StartError::SocketInUse {
                    socket: path.to_owned(),
                }
                .into());
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) if error.kind() == ErrorKind::ConnectionRefused => {
                tracing::info!(path = %path.display(), "removing a stale socket");
                fs::remove_file(path)
                    .with_context(|| format!("removing the stale socket {}", path.display()))?;
            }
            Err(error) => {
                return Err(error).with_context(|| format!("probing {}", path.display()));
            }
        }
        let listener =
            UnixListener::bind(path).with_context(|| format!("binding {}", path.display()))?;
        let listener = IpcListener {
            listener,
            cleanup: SocketCleanup(Some(path.to_owned())),
        };
        // The runtime directory is 0700, so nobody else can connect before this.
        fs::set_permissions(path, Permissions::from_mode(0o600))
            .with_context(|| format!("setting the mode of {}", path.display()))?;
        tracing::info!(path = %path.display(), "listening on a self-bound socket");
        Ok(listener)
    }

    /// The socket file the daemon bound itself; `None` for a socket-activated listener,
    /// whose file belongs to systemd.
    pub fn self_bound_path(&self) -> Option<&Path> {
        self.cleanup.0.as_deref()
    }

    /// Registers the listener with the current tokio runtime. The returned
    /// [`SocketCleanup`] removes a self-bound socket file when dropped.
    pub fn into_tokio(self) -> anyhow::Result<(tokio::net::UnixListener, SocketCleanup)> {
        let IpcListener { listener, cleanup } = self;
        listener
            .set_nonblocking(true)
            .context("making the listener non-blocking")?;
        let listener = tokio::net::UnixListener::from_std(listener)
            .context("registering the listener with tokio")?;
        Ok((listener, cleanup))
    }
}

/// Removes a self-bound socket file on drop. Socket-activated sockets belong to systemd
/// and are left alone.
#[derive(Debug)]
#[must_use = "dropping it removes the socket file"]
pub struct SocketCleanup(Option<PathBuf>);

impl Drop for SocketCleanup {
    fn drop(&mut self) {
        if let Some(path) = self.0.take()
            && let Err(error) = fs::remove_file(&path)
            && error.kind() != ErrorKind::NotFound
        {
            tracing::warn!(path = %path.display(), %error, "removing the socket failed");
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};

    use super::*;

    #[test]
    fn binds_with_mode_0600_and_replaces_a_stale_socket() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("daemon.sock");
        // A socket file nobody listens on any more.
        drop(UnixListener::bind(&path).unwrap());

        let listener = IpcListener::bind(&path).unwrap();
        assert_eq!(listener.self_bound_path(), Some(path.as_path()));
        let metadata = fs::metadata(&path).unwrap();
        assert!(metadata.file_type().is_socket());
        assert_eq!(metadata.mode() & 0o777, 0o600);
        UnixStream::connect(&path).unwrap();
    }

    #[test]
    fn refuses_a_socket_someone_listens_on() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("daemon.sock");
        let _other = UnixListener::bind(&path).unwrap();

        let error = IpcListener::bind(&path).unwrap_err();
        assert_eq!(
            error.downcast_ref::<StartError>(),
            Some(&StartError::SocketInUse { socket: path })
        );
    }

    #[tokio::test]
    async fn cleanup_removes_only_a_self_bound_socket() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("daemon.sock");
        let (_listener, cleanup) = IpcListener::bind(&path).unwrap().into_tokio().unwrap();
        assert!(path.exists());
        drop(cleanup);
        assert!(!path.exists());
    }
}
