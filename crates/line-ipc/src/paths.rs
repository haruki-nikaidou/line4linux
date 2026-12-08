//! Where the daemon's socket and lock file live (`linux-platform.md` §9.2):
//! `$XDG_RUNTIME_DIR/<APP_ID>/`, or `$XDG_CACHE_HOME/line4linux/run/` without a runtime
//! directory (no logind). Both directories are mode 0700.

use std::fs::{self, DirBuilder, Permissions};
use std::io;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};

/// The frozen application id (keyring items, units, `.desktop` file, notifications, and
/// the runtime directory name).
pub const APP_ID: &str = "io.github.haruki_nikaidou.Line4Linux";

/// Name of the XDG data/cache/config/state subdirectories.
pub const XDG_SUBDIR: &str = "line4linux";

/// Socket file name inside the runtime directory (must match the systemd `.socket` unit).
pub const SOCKET_FILE: &str = "daemon.sock";

/// Single-instance lock file name inside the runtime directory.
pub const LOCK_FILE: &str = "daemon.lock";

/// Neither `$XDG_RUNTIME_DIR` nor a cache directory is known.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("neither XDG_RUNTIME_DIR nor a cache directory (XDG_CACHE_HOME or HOME) is set")]
pub struct NoRuntimeDir;

/// Where [`RuntimeDir`] came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuntimeDirSource {
    /// `$XDG_RUNTIME_DIR/<APP_ID>`.
    Xdg,
    /// `$XDG_CACHE_HOME/line4linux/run` because there is no runtime directory; the daemon
    /// should log a warning.
    CacheFallback,
}

/// The directory holding [`SOCKET_FILE`] and [`LOCK_FILE`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeDir {
    /// The directory.
    pub path: PathBuf,
    /// Where it came from.
    pub source: RuntimeDirSource,
}

impl RuntimeDir {
    /// Resolves the directory from the environment (via `dirs`).
    pub fn resolve() -> Result<Self, NoRuntimeDir> {
        Self::from_bases(dirs::runtime_dir(), dirs::cache_dir())
    }

    fn from_bases(runtime: Option<PathBuf>, cache: Option<PathBuf>) -> Result<Self, NoRuntimeDir> {
        match (runtime, cache) {
            (Some(runtime), _) => Ok(RuntimeDir {
                path: runtime.join(APP_ID),
                source: RuntimeDirSource::Xdg,
            }),
            (None, Some(cache)) => Ok(RuntimeDir {
                path: cache.join(XDG_SUBDIR).join("run"),
                source: RuntimeDirSource::CacheFallback,
            }),
            (None, None) => Err(NoRuntimeDir),
        }
    }

    /// The daemon socket.
    pub fn socket_path(&self) -> PathBuf {
        self.path.join(SOCKET_FILE)
    }

    /// The single-instance lock file.
    pub fn lock_path(&self) -> PathBuf {
        self.path.join(LOCK_FILE)
    }

    /// Creates the directory (and parents) and sets it to mode 0700.
    pub fn create(&self) -> io::Result<()> {
        create_private_dir(&self.path)
    }
}

fn create_private_dir(path: &Path) -> io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(path)?;
    fs::set_permissions(path, Permissions::from_mode(0o700))
}

/// The daemon socket path: `RuntimeDir::resolve()?.socket_path()`.
pub fn socket_path() -> Result<PathBuf, NoRuntimeDir> {
    RuntimeDir::resolve().map(|dir| dir.socket_path())
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    #[test]
    fn runtime_dir_prefers_xdg_runtime_dir() {
        let dir = RuntimeDir::from_bases(
            Some("/run/user/1000".into()),
            Some("/home/test/.cache".into()),
        )
        .unwrap();
        assert_eq!(dir.source, RuntimeDirSource::Xdg);
        assert_eq!(
            dir.socket_path(),
            Path::new("/run/user/1000/io.github.haruki_nikaidou.Line4Linux/daemon.sock")
        );
        assert_eq!(
            dir.lock_path(),
            Path::new("/run/user/1000/io.github.haruki_nikaidou.Line4Linux/daemon.lock")
        );
    }

    #[test]
    fn runtime_dir_falls_back_to_the_cache_dir() {
        let dir = RuntimeDir::from_bases(None, Some("/home/test/.cache".into())).unwrap();
        assert_eq!(dir.source, RuntimeDirSource::CacheFallback);
        assert_eq!(
            dir.socket_path(),
            Path::new("/home/test/.cache/line4linux/run/daemon.sock")
        );
        assert_eq!(RuntimeDir::from_bases(None, None), Err(NoRuntimeDir));
    }

    #[test]
    fn create_makes_a_private_directory() {
        let base = tempfile::tempdir().unwrap();
        let dir = RuntimeDir {
            path: base.path().join("a").join("run"),
            source: RuntimeDirSource::CacheFallback,
        };
        dir.create().unwrap();
        dir.create().unwrap();
        let mode = fs::metadata(&dir.path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
    }
}
