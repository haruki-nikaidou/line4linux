//! 「ログイン時に起動」 (`Settings::autostart`, `linux-platform.md` §5.4).
//!
//! [`run`] applies the setting at start-up and whenever it changes. When the systemd user
//! manager on the session bus knows the daemon unit, the unit is enabled or disabled
//! (`EnableUnitFiles` / `DisableUnitFiles`, then `Reload`, like `systemctl --user enable`), and
//! an XDG autostart entry an earlier run wrote is removed. Otherwise (no session bus, no
//! systemd, the unit is not installed) the daemon writes or removes
//! `$XDG_CONFIG_HOME/autostart/<APP_ID>.Daemon.desktop`. Never both: a second start would only
//! fail on the single-instance lock.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::Context as _;
use line_core::AppEvent;
use line_service::Backend;
use tokio::sync::broadcast;
use tokio::sync::broadcast::error::RecvError;
use zbus::{Connection, fdo};

use crate::strings;

/// The daemon's service unit (`app/line-daemon/systemd/`).
pub const DAEMON_UNIT: &str = "io.github.haruki_nikaidou.Line4Linux.Daemon.service";

/// File name of the XDG autostart entry.
pub const DESKTOP_ENTRY: &str = "io.github.haruki_nikaidou.Line4Linux.Daemon.desktop";

/// `org.freedesktop.systemd1.Manager`, the calls `systemctl --user enable/disable` makes.
#[zbus::proxy(
    interface = "org.freedesktop.systemd1.Manager",
    default_service = "org.freedesktop.systemd1",
    default_path = "/org/freedesktop/systemd1"
)]
pub trait Manager {
    /// `enabled`, `disabled`, `static`, `masked`, …; fails with `FileNotFound` for a unit
    /// the manager has no file for.
    fn get_unit_file_state(&self, file: &str) -> zbus::Result<String>;

    /// Creates the `[Install]` symlinks; returns whether the units have install information
    /// and the changes made (type, file name, destination).
    fn enable_unit_files(
        &self,
        files: &[&str],
        runtime: bool,
        force: bool,
    ) -> zbus::Result<(bool, Vec<(String, String, String)>)>;

    /// Removes the `[Install]` symlinks; returns the changes made.
    fn disable_unit_files(
        &self,
        files: &[&str],
        runtime: bool,
    ) -> zbus::Result<Vec<(String, String, String)>>;

    /// Reloads the unit files (`systemctl --user daemon-reload`).
    fn reload(&self) -> zbus::Result<()>;
}

/// How autostart is set up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mechanism {
    /// The systemd user unit.
    Systemd,
    /// The XDG autostart entry.
    DesktopEntry,
}

/// Where autostart is configured.
#[derive(Debug, Clone)]
pub struct Autostart {
    session: Option<Connection>,
    entry: Option<PathBuf>,
}

impl Autostart {
    /// Uses the systemd user manager on `session` and the XDG autostart directory under
    /// `config_dir` (`$XDG_CONFIG_HOME`).
    pub fn new(session: Option<Connection>, config_dir: Option<PathBuf>) -> Self {
        Autostart {
            session,
            entry: config_dir.map(|dir| dir.join("autostart").join(DESKTOP_ENTRY)),
        }
    }

    /// Turns autostart on or off and returns the mechanism used; does nothing that is already
    /// in place.
    pub async fn apply(&self, enabled: bool) -> anyhow::Result<Mechanism> {
        if let Some((manager, state)) = self.systemd().await? {
            set_unit(&manager, &state, enabled).await?;
            if let Some(entry) = &self.entry
                && remove_entry(entry)?
            {
                tracing::info!("removed the XDG autostart entry; systemd starts the daemon");
            }
            return Ok(Mechanism::Systemd);
        }
        let entry = self
            .entry
            .as_deref()
            .context("no config directory (XDG_CONFIG_HOME or HOME) for the autostart entry")?;
        let changed = if enabled {
            write_entry(entry)?
        } else {
            remove_entry(entry)?
        };
        if changed {
            tracing::info!(enabled, "autostart changed through the XDG autostart entry");
        }
        Ok(Mechanism::DesktopEntry)
    }

    /// The user manager and the unit file state of [`DAEMON_UNIT`]; `None` when there is no
    /// session bus or no systemd on it, or when systemd has no such unit file.
    async fn systemd(&self) -> anyhow::Result<Option<(ManagerProxy<'_>, String)>> {
        let Some(session) = &self.session else {
            return Ok(None);
        };
        let manager = ManagerProxy::new(session).await?;
        match manager.get_unit_file_state(DAEMON_UNIT).await {
            Ok(state) => Ok(Some((manager, state))),
            Err(zbus::Error::FDO(error))
                if matches!(
                    *error,
                    fdo::Error::ServiceUnknown(_)
                        | fdo::Error::NameHasNoOwner(_)
                        | fdo::Error::FileNotFound(_)
                ) =>
            {
                tracing::debug!(%error, "systemd does not manage the daemon unit");
                Ok(None)
            }
            Err(error) => Err(error).context("asking systemd for the daemon unit's state"),
        }
    }
}

/// Enables or disables [`DAEMON_UNIT`] unless its `state` already says so.
async fn set_unit(manager: &ManagerProxy<'_>, state: &str, enabled: bool) -> anyhow::Result<()> {
    let changes = match (enabled, state == "enabled") {
        (true, false) => {
            let changes = manager
                .enable_unit_files(&[DAEMON_UNIT], false, false)
                .await
                .context("enabling the daemon unit")?
                .1;
            remove_linked_copy(&changes)?;
            changes
        }
        (false, true) => manager
            .disable_unit_files(&[DAEMON_UNIT], false)
            .await
            .context("disabling the daemon unit")?,
        _ => return Ok(()),
    };
    if !changes.is_empty() {
        manager
            .reload()
            .await
            .context("reloading the systemd user manager")?;
    }
    tracing::info!(
        enabled,
        from = state,
        "autostart changed through the systemd unit"
    );
    Ok(())
}

/// Undoes the part of `EnableUnitFiles` that would pin the installed version. When the unit
/// file found in the search path is a symlink that leads out of it (NixOS and Home-Manager link
/// every unit into `/nix/store`), systemd treats it as a linked unit file and also links the
/// unit itself into the user's config directory, at its resolved store path. That link
/// outranks the installed unit, so after an upgrade the service would keep starting the old
/// package. Only a link this call reported creating is removed; the unit stays enabled because
/// systemd follows the `.wants` link by name (`linux-platform.md` §5.4).
fn remove_linked_copy(changes: &[(String, String, String)]) -> anyhow::Result<()> {
    for (kind, link, target) in changes {
        let link = Path::new(link);
        // `<config>/systemd/user/<unit>`, not `<config>/systemd/user/<target>.wants/<unit>`.
        if kind == "symlink"
            && link.file_name() == Some(DAEMON_UNIT.as_ref())
            && link.parent().and_then(Path::extension).is_none()
        {
            fs::remove_file(link)
                .with_context(|| format!("removing the unit link {}", link.display()))?;
            tracing::info!(link = %link.display(), %target, "removed the linked copy of the daemon unit");
        }
    }
    Ok(())
}

/// The XDG autostart entry; `Exec` relies on `PATH`, so it survives an upgrade that moves
/// the binary (a Nix store path would not).
fn entry_contents() -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName={}\nComment={}\nExec=line-daemon\nNoDisplay=true\n",
        strings::AUTOSTART_NAME,
        strings::AUTOSTART_COMMENT
    )
}

/// Writes the entry unless it is already there; returns whether it changed. Written to a
/// temporary file first, so a session manager never reads half of it.
fn write_entry(entry: &Path) -> anyhow::Result<bool> {
    let contents = entry_contents();
    if fs::read_to_string(entry).is_ok_and(|current| current == contents) {
        return Ok(false);
    }
    let dir = entry
        .parent()
        .context("the autostart entry has no directory")?;
    fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let temporary = dir.join(format!(".{DESKTOP_ENTRY}.tmp"));
    fs::write(&temporary, contents)
        .and_then(|()| fs::rename(&temporary, entry))
        .with_context(|| format!("writing {}", entry.display()))?;
    Ok(true)
}

/// Removes the entry; returns whether there was one.
fn remove_entry(entry: &Path) -> anyhow::Result<bool> {
    match fs::remove_file(entry) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error).with_context(|| format!("removing {}", entry.display())),
    }
}

/// Applies `Settings::autostart` from `backend` now and again whenever an
/// [`AppEvent::Settings`] on `events` (subscribed before this is called) changes it, until the
/// Backend closes its event channel. Failures are logged; the next change tries again.
pub async fn run<B: Backend>(
    backend: &B,
    autostart: &Autostart,
    mut events: broadcast::Receiver<AppEvent>,
) {
    let mut applied = None;
    let mut next = Some(backend.settings().await);
    loop {
        match next.take() {
            Some(Ok(settings)) if applied != Some(settings.autostart) => {
                applied = Some(settings.autostart);
                if let Err(error) = autostart.apply(settings.autostart).await {
                    tracing::warn!(
                        error = format!("{error:#}"),
                        enabled = settings.autostart,
                        "applying autostart failed"
                    );
                }
            }
            Some(Err(error)) => tracing::warn!(%error, "reading the settings for autostart failed"),
            _ => {}
        }
        next = match events.recv().await {
            Ok(AppEvent::Settings(settings)) => Some(Ok(settings)),
            Ok(_) => None,
            Err(RecvError::Lagged(_)) => Some(backend.settings().await),
            Err(RecvError::Closed) => break,
        };
    }
}
