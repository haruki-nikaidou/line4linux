//! `KeyringSecretStore` against a real provider: gnome-keyring on a private D-Bus session bus,
//! like `dbus-run-session` with an unlocked test keyring (docs/src/prepare/linux-platform.md
//! §3.7, §3.8, §10). The user's own bus and keyring are never touched: each test starts its
//! own `dbus-daemon` and `gnome-keyring-daemon` (both from the dev shell) with every XDG
//! directory inside a temporary directory, and kills them on drop.

use std::io::{BufRead as _, BufReader, Write as _};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use futures::StreamExt as _;
use line_core::KeyringState;
use line_service::secret::{SECRET_APPLICATION, label};
use line_service::{AccountId, KeyringSecretStore, Secret, SecretError, SecretKind, SecretStore};
use oo7::dbus::Service;
use tempfile::TempDir;
use zbus::message::Type;
use zbus::{MatchRule, MessageStream, ObjectPath, OwnedObjectPath, OwnedVariant, Variant};

/// The login keyring's password inside the test session (synthetic).
const PASSWORD: &str = "line4linux-test";

/// A private session bus, optionally with gnome-keyring on it; both are killed on drop.
struct Session {
    keyring: Option<Child>,
    bus: Child,
    address: String,
    dir: TempDir,
}

impl Session {
    /// A bus where nobody provides `org.freedesktop.secrets`.
    fn bus_only() -> Session {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("bus.conf");
        std::fs::write(
            &config,
            format!(
                r#"<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:path={}</listen>
  <auth>EXTERNAL</auth>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>
"#,
                dir.path().join("bus").display()
            ),
        )
        .unwrap();
        let mut bus = Command::new("dbus-daemon")
            .arg(format!("--config-file={}", config.display()))
            .args(["--nofork", "--print-address=1"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .expect("dbus-daemon (in the dev shell) must be on PATH");
        let mut address = String::new();
        BufReader::new(bus.stdout.take().unwrap())
            .read_line(&mut address)
            .unwrap();
        Session {
            keyring: None,
            bus,
            address: address.trim().to_owned(),
            dir,
        }
    }

    /// A bus with gnome-keyring, its login keyring created and unlocked with [`PASSWORD`].
    async fn with_keyring() -> Session {
        let mut session = Session::bus_only();
        let conn = session.connect().await;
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

        let root = session.dir.path();
        let dirs = ["home", "data", "config", "run"].map(|name| {
            let dir = root.join(name);
            std::fs::create_dir(&dir).unwrap();
            std::fs::set_permissions(&dir, std::os::unix::fs::PermissionsExt::from_mode(0o700))
                .unwrap();
            dir
        });
        let mut keyring = Command::new("gnome-keyring-daemon")
            .args(["--foreground", "--components=secrets", "--unlock"])
            .arg(format!(
                "--control-directory={}",
                dirs[3].join("keyring").display()
            ))
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("DBUS_SESSION_BUS_ADDRESS", &session.address)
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
        session.keyring = Some(keyring);

        tokio::time::timeout(Duration::from_secs(20), owners.next())
            .await
            .expect("gnome-keyring did not claim org.freedesktop.secrets")
            .unwrap()
            .unwrap();
        session
    }

    async fn connect(&self) -> zbus::Connection {
        zbus::connection::Builder::address(self.address.as_str())
            .build()
            .await
            .unwrap()
    }

    fn store(&self) -> KeyringSecretStore {
        KeyringSecretStore::with_address(self.address.as_str())
    }

    /// The test's own view of the provider.
    async fn service(&self) -> Service {
        Service::new_with_connection(&self.connect().await)
            .await
            .unwrap()
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Some(keyring) = &mut self.keyring {
            let _ = keyring.kill();
            let _ = keyring.wait();
        }
        let _ = self.bus.kill();
        let _ = self.bus.wait();
    }
}

fn secret(text: &str) -> Secret {
    Secret::new(text.as_bytes().to_vec())
}

async fn get(store: &KeyringSecretStore, account: &AccountId, kind: SecretKind) -> Option<String> {
    store
        .get(account, kind)
        .await
        .unwrap()
        .map(|s| String::from_utf8(s.expose().to_vec()).unwrap())
}

/// Unlocks the login collection without a prompt, through gnome-keyring's internal
/// interface (what Seahorse uses), as a user unlocking it elsewhere would.
async fn unlock_elsewhere(session: &Session, collection: &ObjectPath<'_>) {
    let conn = session.connect().await;
    let reply = conn
        .call_method(
            Some("org.freedesktop.secrets"),
            "/org/freedesktop/secrets",
            Some("org.freedesktop.Secret.Service"),
            "OpenSession",
            &("plain", Variant::from("")),
        )
        .await
        .unwrap();
    let (_, secret_session): (OwnedVariant, OwnedObjectPath) = reply.body().deserialize().unwrap();
    let master = (
        secret_session,
        Vec::<u8>::new(),
        PASSWORD.as_bytes().to_vec(),
        "text/plain",
    );
    conn.call_method(
        Some("org.freedesktop.secrets"),
        "/org/freedesktop/secrets",
        Some("org.gnome.keyring.InternalUnsupportedGuiltRiddenInterface"),
        "UnlockWithMasterPassword",
        &(collection, master),
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn items_round_trip_with_the_attribute_schema_and_label() {
    let session = Session::with_keyring().await;
    let store = session.store();
    let account = AccountId::new_random();
    assert_eq!(store.state().await, KeyringState::Ready);

    store
        .put(&account, SecretKind::Session, secret(r#"{"token":"one"}"#))
        .await
        .unwrap();
    store
        .put(&account, SecretKind::Session, secret(r#"{"token":"two"}"#))
        .await
        .unwrap();
    store
        .put(&account, SecretKind::DbKey, secret(r#"{"key":"00"}"#))
        .await
        .unwrap();
    let other = AccountId::new_random();
    store
        .put(&other, SecretKind::Session, secret(r#"{"token":"other"}"#))
        .await
        .unwrap();

    // A fresh store has nothing in memory: it reads the provider.
    let fresh = session.store();
    assert_eq!(
        get(&fresh, &account, SecretKind::Session).await.as_deref(),
        Some(r#"{"token":"two"}"#)
    );
    assert_eq!(get(&fresh, &account, SecretKind::E2eeSelf).await, None);

    let service = session.service().await;
    let collection = service.default_collection().await.unwrap();
    let items = collection
        .search_items(&[("application", SECRET_APPLICATION)])
        .await
        .unwrap();
    assert_eq!(items.len(), 3, "put replaced instead of adding");
    let mut both = vec![account, other];
    both.sort();
    assert_eq!(fresh.accounts(SecretKind::Session).await.unwrap(), both);
    assert_eq!(fresh.accounts(SecretKind::DbKey).await.unwrap(), [account]);
    assert_eq!(fresh.accounts(SecretKind::E2eeSelf).await.unwrap(), []);
    let items = collection
        .search_items(&line_service::secret::attributes(
            &account,
            SecretKind::Session,
        ))
        .await
        .unwrap();
    let [item] = items.as_slice() else {
        panic!("expected one session item, got {}", items.len());
    };
    let attrs = item.attributes().await.unwrap();
    assert_eq!(attrs["xdg:schema"], line_service::secret::SECRET_SCHEMA);
    assert_eq!(attrs["account"], account.to_string());
    assert_eq!(attrs["kind"], "session");
    assert_eq!(attrs["version"], "1");
    assert_eq!(
        item.label().await.unwrap(),
        label(&account.to_string(), SecretKind::Session)
    );

    store.set_display_name(&account, "デモ").await.unwrap();
    assert_eq!(
        item.label().await.unwrap(),
        "line4linux (デモ) – session [io.github.haruki_nikaidou.Line4Linux]"
    );

    store.delete(&account, SecretKind::Session).await.unwrap();
    store.delete(&account, SecretKind::Session).await.unwrap();
    assert_eq!(get(&store, &account, SecretKind::Session).await, None);
    assert_eq!(
        get(&session.store(), &account, SecretKind::Session).await,
        None
    );
    assert_eq!(
        get(&session.store(), &other, SecretKind::Session)
            .await
            .as_deref(),
        Some(r#"{"token":"other"}"#)
    );
}

#[tokio::test]
async fn no_provider_on_the_bus_is_no_secret_service() {
    let session = Session::bus_only();
    let store = session.store();
    let account = AccountId::new_random();
    assert_eq!(store.state().await, KeyringState::NoSecretService);
    assert_eq!(
        store.put(&account, SecretKind::Session, secret("{}")).await,
        Err(SecretError::NoProvider)
    );
    assert_eq!(
        store.get(&account, SecretKind::Session).await,
        Err(SecretError::NoProvider)
    );
    assert_eq!(store.unlock().await, Err(SecretError::NoProvider));
    assert_eq!(store.wait_unlocked().await, Err(SecretError::NoProvider));

    // No session bus at all is the same.
    let gone = KeyringSecretStore::with_address(format!(
        "unix:path={}",
        Path::new(session.dir.path()).join("missing").display()
    ));
    assert_eq!(gone.state().await, KeyringState::NoSecretService);
}

#[tokio::test]
async fn a_locked_collection_refuses_items_until_it_is_unlocked() {
    let session = Session::with_keyring().await;
    let store = session.store();
    let account = AccountId::new_random();
    store
        .put(&account, SecretKind::E2eeSelf, secret(r#"{"keys":{}}"#))
        .await
        .unwrap();

    let service = session.service().await;
    let collection = service.default_collection().await.unwrap();
    collection.lock(None).await.unwrap();

    let fresh = session.store();
    assert_eq!(fresh.state().await, KeyringState::NeedsUnlock);
    assert_eq!(
        fresh.get(&account, SecretKind::E2eeSelf).await,
        Err(SecretError::Locked)
    );
    assert_eq!(
        fresh.put(&account, SecretKind::Session, secret("{}")).await,
        Err(SecretError::Locked)
    );
    assert_eq!(
        fresh.accounts(SecretKind::E2eeSelf).await,
        Err(SecretError::Locked)
    );
    // What the store already read or wrote stays readable without prompting.
    assert_eq!(
        get(&store, &account, SecretKind::E2eeSelf).await.as_deref(),
        Some(r#"{"keys":{}}"#)
    );
    // The test session has no prompter, so the provider dismisses the unlock prompt.
    assert_eq!(fresh.unlock().await, Err(SecretError::Dismissed));
    assert_eq!(fresh.state().await, KeyringState::NeedsUnlock);

    let mut waiter = {
        let fresh = fresh.clone();
        tokio::spawn(async move { fresh.wait_unlocked().await })
    };
    assert!(
        tokio::time::timeout(Duration::from_millis(300), &mut waiter)
            .await
            .is_err(),
        "wait_unlocked returned while the collection was locked"
    );
    unlock_elsewhere(&session, collection.path()).await;
    let unlocked = tokio::time::timeout(Duration::from_secs(10), waiter)
        .await
        .expect("wait_unlocked missed the unlock")
        .unwrap();
    assert_eq!(unlocked, Ok(()));
    assert_eq!(fresh.state().await, KeyringState::Ready);
    assert_eq!(
        get(&fresh, &account, SecretKind::E2eeSelf).await.as_deref(),
        Some(r#"{"keys":{}}"#)
    );
}
