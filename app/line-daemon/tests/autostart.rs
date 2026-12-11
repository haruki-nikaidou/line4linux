//! `Settings::autostart` against a fake systemd user manager on a private session bus
//! ([`common::Bus`]) and a temporary config directory: the systemd unit when the manager knows
//! it, the XDG autostart entry otherwise, never both.

mod common;

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use common::Bus;
use line_daemon::autostart::{Autostart, DAEMON_UNIT, DESKTOP_ENTRY, Mechanism};
use tempfile::TempDir;
use zbus::fdo;

/// A call the fake manager received that changes something.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Call {
    Enable(Vec<String>),
    Disable(Vec<String>),
    Reload,
}

/// The `[Install]` section's directory under the user's unit config directory.
const WANTS_DIR: &str = "graphical-session.target.wants";

/// Where an installed unit file leads on NixOS and Home-Manager; never created, as after a
/// garbage collection.
const STORE_UNIT_DIR: &str =
    "/nix/store/00000000000000000000000000000000-line4linux/share/systemd/user";

/// `org.freedesktop.systemd1.Manager` with unit file states and a call log.
struct FakeManager {
    states: HashMap<String, String>,
    /// The user's unit config directory (`$XDG_CONFIG_HOME/systemd/user`).
    unit_dir: PathBuf,
    calls: Arc<Mutex<Vec<Call>>>,
}

impl FakeManager {
    fn record(&self, call: Call) {
        self.calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(call);
    }

    /// Sets the state of `files`; returns those whose state changed.
    fn set(&mut self, files: &[String], state: &str) -> Vec<String> {
        files
            .iter()
            .filter(|file| {
                self.states
                    .insert((*file).clone(), state.to_owned())
                    .as_deref()
                    != Some(state)
            })
            .cloned()
            .collect()
    }

    /// What systemd 262 links for a unit whose installed file is a symlink into `/nix/store`
    /// (NixOS, Home-Manager): the `[Install]` link and, as for a linked unit file, the unit
    /// itself, both at the resolved store path (`linux-platform.md` §5.4).
    fn links(&self, file: &str) -> [PathBuf; 2] {
        [
            self.unit_dir.join(WANTS_DIR).join(file),
            self.unit_dir.join(file),
        ]
    }
}

#[zbus::interface(name = "org.freedesktop.systemd1.Manager")]
impl FakeManager {
    fn get_unit_file_state(&self, file: &str) -> fdo::Result<String> {
        self.states
            .get(file)
            .cloned()
            .ok_or_else(|| fdo::Error::FileNotFound("No such file or directory".to_owned()))
    }

    fn enable_unit_files(
        &mut self,
        files: Vec<String>,
        _runtime: bool,
        _force: bool,
    ) -> (bool, Vec<(String, String, String)>) {
        self.record(Call::Enable(files.clone()));
        let mut changes = Vec::new();
        for file in self.set(&files, "enabled") {
            let target = Path::new(STORE_UNIT_DIR).join(&file);
            for link in self.links(&file) {
                fs::create_dir_all(link.parent().unwrap()).unwrap();
                std::os::unix::fs::symlink(&target, &link).unwrap();
                changes.push((
                    "symlink".to_owned(),
                    link.display().to_string(),
                    target.display().to_string(),
                ));
            }
        }
        (true, changes)
    }

    fn disable_unit_files(
        &mut self,
        files: Vec<String>,
        _runtime: bool,
    ) -> Vec<(String, String, String)> {
        self.record(Call::Disable(files.clone()));
        let mut changes = Vec::new();
        for file in self.set(&files, "disabled") {
            for link in self.links(&file) {
                if fs::remove_file(&link).is_ok() {
                    changes.push((
                        "unlink".to_owned(),
                        link.display().to_string(),
                        String::new(),
                    ));
                }
            }
        }
        changes
    }

    fn reload(&self) {
        self.record(Call::Reload);
    }
}

/// A private bus, optionally with the fake manager, and a temporary config directory.
struct Env {
    _bus: Bus,
    _manager: Option<zbus::Connection>,
    session: zbus::Connection,
    calls: Arc<Mutex<Vec<Call>>>,
    config: TempDir,
}

impl Env {
    /// `units`: the unit file states the manager knows; `None` runs no manager at all.
    async fn new(units: Option<&[(&str, &str)]>) -> Env {
        let bus = Bus::start();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let config = tempfile::tempdir().unwrap();
        let manager = match units {
            Some(units) => Some(
                zbus::connection::Builder::address(bus.address.as_str())
                    .name("org.freedesktop.systemd1")
                    .serve_at(
                        "/org/freedesktop/systemd1",
                        FakeManager {
                            states: units
                                .iter()
                                .map(|(unit, state)| ((*unit).to_owned(), (*state).to_owned()))
                                .collect(),
                            unit_dir: config.path().join("systemd").join("user"),
                            calls: Arc::clone(&calls),
                        },
                    )
                    .build()
                    .await
                    .unwrap(),
            ),
            None => None,
        };
        let session = bus.connect().await;
        Env {
            _bus: bus,
            _manager: manager,
            session,
            calls,
            config,
        }
    }

    fn autostart(&self) -> Autostart {
        Autostart::new(
            Some(self.session.clone()),
            Some(self.config.path().to_owned()),
        )
    }

    fn entry(&self) -> PathBuf {
        self.config.path().join("autostart").join(DESKTOP_ENTRY)
    }

    fn unit_dir(&self) -> PathBuf {
        self.config.path().join("systemd").join("user")
    }

    /// The calls since the last time this was asked.
    fn take_calls(&self) -> Vec<Call> {
        std::mem::take(&mut self.calls.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

#[tokio::test]
async fn systemd_toggles_the_unit_and_removes_a_desktop_entry() {
    let env = Env::new(Some(&[(DAEMON_UNIT, "disabled")])).await;
    let autostart = env.autostart();
    std::fs::create_dir_all(env.entry().parent().unwrap()).unwrap();
    std::fs::write(env.entry(), "[Desktop Entry]\n").unwrap();
    let unit = vec![DAEMON_UNIT.to_owned()];

    assert_eq!(autostart.apply(true).await.unwrap(), Mechanism::Systemd);
    assert_eq!(env.take_calls(), [Call::Enable(unit.clone()), Call::Reload]);
    assert!(!env.entry().exists(), "never both");

    // Already enabled: nothing to do.
    assert_eq!(autostart.apply(true).await.unwrap(), Mechanism::Systemd);
    assert_eq!(env.take_calls(), []);

    assert_eq!(autostart.apply(false).await.unwrap(), Mechanism::Systemd);
    assert_eq!(env.take_calls(), [Call::Disable(unit), Call::Reload]);
    assert!(!env.entry().exists());
}

#[tokio::test]
async fn enabling_a_unit_linked_into_the_nix_store_leaves_no_copy_that_pins_the_version() {
    let env = Env::new(Some(&[(DAEMON_UNIT, "disabled")])).await;

    assert_eq!(
        env.autostart().apply(true).await.unwrap(),
        Mechanism::Systemd
    );
    assert!(
        env.unit_dir()
            .join(WANTS_DIR)
            .join(DAEMON_UNIT)
            .is_symlink(),
        "the unit stays enabled"
    );
    assert!(
        !env.unit_dir().join(DAEMON_UNIT).is_symlink(),
        "a link to the store path would outrank the upgraded unit"
    );
}

#[tokio::test]
async fn without_systemd_the_desktop_entry_is_written_and_removed() {
    let env = Env::new(None).await;
    let autostart = env.autostart();

    assert_eq!(
        autostart.apply(true).await.unwrap(),
        Mechanism::DesktopEntry
    );
    let entry = std::fs::read_to_string(env.entry()).unwrap();
    assert!(entry.starts_with("[Desktop Entry]\n"), "{entry}");
    assert!(
        entry.lines().any(|line| line == "Exec=line-daemon"),
        "{entry}"
    );
    assert!(
        entry.lines().any(|line| line == "Type=Application"),
        "{entry}"
    );

    assert_eq!(
        autostart.apply(false).await.unwrap(),
        Mechanism::DesktopEntry
    );
    assert!(!env.entry().exists());
    // Already off.
    assert_eq!(
        autostart.apply(false).await.unwrap(),
        Mechanism::DesktopEntry
    );
}

#[tokio::test]
async fn a_unit_systemd_does_not_know_falls_back_to_the_desktop_entry() {
    let env = Env::new(Some(&[])).await;

    assert_eq!(
        env.autostart().apply(true).await.unwrap(),
        Mechanism::DesktopEntry
    );
    assert!(env.entry().exists());
    assert_eq!(env.take_calls(), []);
}
