//! gnome-keyring on a private session bus, like `dbus-run-session` with an unlocked test
//! keyring (docs/src/prepare/linux-platform.md §3.7, §10): each test starts its own
//! `dbus-daemon` and `gnome-keyring-daemon` (both from the dev shell) with every XDG directory
//! inside a temporary directory, and kills them on drop. The user's own bus and keyring are
//! never touched.

#![allow(dead_code)]

use std::io::Write as _;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use futures::StreamExt as _;
use line_service::KeyringSecretStore;
use tempfile::TempDir;
use zbus::message::Type;
use zbus::{MatchRule, MessageStream};

use super::Bus;

/// The login keyring's password inside the test session (synthetic).
const PASSWORD: &str = "line4linux-test";

/// gnome-keyring with its login keyring created and unlocked, on its own bus.
pub struct Keyring {
    keyring: Child,
    bus: Bus,
    _dir: TempDir,
}

impl Keyring {
    pub async fn start() -> Keyring {
        let bus = Bus::start();
        let conn = bus.connect().await;
        // Subscribe before starting the provider, so its arrival is not missed.
        let rule = MatchRule::builder()
            .msg_type(Type::Signal)
            .sender("org.freedesktop.DBus")
            .member("NameOwnerChanged")
            .arg(0, "org.freedesktop.secrets")
            .build()
            .unwrap();
        let mut owners = MessageStream::for_match_rule(rule, &conn, None)
            .await
            .unwrap();

        let dir = tempfile::tempdir().unwrap();
        let dirs = ["home", "data", "config", "run"].map(|name| {
            let path = dir.path().join(name);
            std::fs::create_dir(&path).unwrap();
            std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o700))
                .unwrap();
            path
        });
        let mut keyring = Command::new("gnome-keyring-daemon")
            .args(["--foreground", "--components=secrets", "--unlock"])
            .arg(format!(
                "--control-directory={}",
                dirs[3].join("keyring").display()
            ))
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("DBUS_SESSION_BUS_ADDRESS", &bus.address)
            .env("HOME", &dirs[0])
            .env("XDG_DATA_HOME", &dirs[1])
            .env("XDG_CONFIG_HOME", &dirs[2])
            .env("XDG_RUNTIME_DIR", &dirs[3])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("gnome-keyring-daemon (in the dev shell) must be on PATH");
        let mut stdin = keyring.stdin.take().unwrap();
        stdin.write_all(PASSWORD.as_bytes()).unwrap();
        drop(stdin);
        let keyring = Keyring {
            keyring,
            bus,
            _dir: dir,
        };

        tokio::time::timeout(Duration::from_secs(20), owners.next())
            .await
            .expect("gnome-keyring did not claim org.freedesktop.secrets")
            .unwrap()
            .unwrap();
        keyring
    }

    /// The bus address.
    pub fn address(&self) -> &str {
        &self.bus.address
    }

    /// A fresh store on this keyring: nothing in memory, every read goes to the provider.
    pub fn store(&self) -> KeyringSecretStore {
        KeyringSecretStore::with_address(self.bus.address.as_str())
    }
}

impl Drop for Keyring {
    fn drop(&mut self) {
        let _ = self.keyring.kill();
        let _ = self.keyring.wait();
    }
}
