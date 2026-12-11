//! The SQLCipher store on disk: migrations on an empty database, file modes, the `db-key`
//! item, what a wrong key does, and logout (docs/src/prepare/linux-platform.md §4.3, §4.7,
//! §4.8).

use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

use line_core::{KeyringState, Mid, Profile};
use line_service::secret::delete_account;
use line_service::store::sql::MIGRATOR;
use line_service::{
    AccountId, AccountRepo as _, DB_FILE_NAME, DbKey, FakeSecretStore, OpenError, Secret,
    SecretKind, SecretStore as _, SqlStore,
};
use sqlx::sqlite::SqliteConnectOptions;
use sqlx::{ConnectOptions as _, Connection as _};

fn mode(path: &Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

fn profile() -> Profile {
    Profile {
        mid: Mid::parse(&format!("u{:032x}", 1)).unwrap(),
        display_name: "デモ".into(),
        status_message: None,
        picture_path: None,
        region_code: None,
    }
}

/// The hex key of the `db-key` item, as the test reads it from the keyring.
async fn stored_hex(keyring: &FakeSecretStore, account: &AccountId) -> String {
    let secret = keyring
        .get(account, SecretKind::DbKey)
        .await
        .unwrap()
        .unwrap();
    let payload: serde_json::Value = serde_json::from_slice(secret.expose()).unwrap();
    let hex = payload["key"].as_str().unwrap().to_owned();
    assert_eq!(hex.len(), 64);
    hex
}

#[tokio::test]
async fn first_run_creates_the_key_and_migrates_an_empty_private_database() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("line4linux");
    let path = data.join(DB_FILE_NAME);
    let keyring = FakeSecretStore::new(KeyringState::Ready);
    let account = AccountId::new_random();

    let key = DbKey::load_or_create(&keyring, &account).await.unwrap();
    let store = SqlStore::open(&path, &key, &account).await.unwrap();
    store.set_profile(profile()).await.unwrap();
    store.close().await;

    assert_eq!(mode(&data), 0o700);
    assert_eq!(mode(&path), 0o600);
    let header = std::fs::read(&path).unwrap();
    assert!(
        !header.starts_with(b"SQLite format 3"),
        "file is not encrypted"
    );

    // Every migration ran, with the raw key from the keyring item.
    let hex = stored_hex(&keyring, &account).await;
    let mut conn = SqliteConnectOptions::new()
        .filename(&path)
        .pragma("key", format!("\"x'{hex}'\""))
        .connect()
        .await
        .unwrap();
    let applied: Vec<(i64, bool)> =
        sqlx::query_as("SELECT version, success FROM _sqlx_migrations ORDER BY version")
            .fetch_all(&mut conn)
            .await
            .unwrap();
    let expected: Vec<(i64, bool)> = MIGRATOR.iter().map(|m| (m.version, true)).collect();
    assert_eq!(applied, expected);
    conn.close().await.unwrap();

    // The next run finds its account in the keyring (the database is still encrypted), reads
    // the same key back and finds the data.
    let found = keyring.accounts(SecretKind::DbKey).await.unwrap();
    assert_eq!(found, [account]);
    let account = found[0];
    let key = DbKey::load_or_create(&keyring, &account).await.unwrap();
    assert_eq!(keyring.item_count(), 1);
    let store = SqlStore::open(&path, &key, &account).await.unwrap();
    assert_eq!(store.profile().await.unwrap(), Some(profile()));
    store.close().await;

    let other = AccountId::new_random();
    assert_eq!(
        SqlStore::open(&path, &key, &other).await.unwrap_err(),
        OpenError::OtherAccount
    );
}

#[tokio::test]
async fn opening_without_the_key_fails_with_code_26() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(DB_FILE_NAME);
    let account = AccountId::new_random();
    let store = SqlStore::open(&path, &DbKey::generate(), &account)
        .await
        .unwrap();
    store.set_profile(profile()).await.unwrap();
    store.close().await;

    assert_eq!(
        SqlStore::open(&path, &DbKey::generate(), &account)
            .await
            .unwrap_err(),
        OpenError::NotADatabase
    );

    let mut unkeyed = SqliteConnectOptions::new()
        .filename(&path)
        .connect()
        .await
        .unwrap();
    let err = sqlx::query("SELECT count(*) FROM profile")
        .fetch_one(&mut unkeyed)
        .await
        .unwrap_err();
    let code = err.as_database_error().and_then(|e| e.code());
    assert_eq!(code.as_deref(), Some("26"), "{err}");
    unkeyed.close().await.unwrap();
}

#[tokio::test]
async fn logout_forgets_the_account_and_the_next_login_starts_fresh() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(DB_FILE_NAME);
    let keyring = FakeSecretStore::new(KeyringState::Ready);
    let account = AccountId::new_random();
    keyring
        .put(&account, SecretKind::Session, Secret::new(b"{}".to_vec()))
        .await
        .unwrap();
    let key = DbKey::load_or_create(&keyring, &account).await.unwrap();
    let store = SqlStore::open(&path, &key, &account).await.unwrap();
    store.set_profile(profile()).await.unwrap();

    store.destroy().await.unwrap();
    delete_account(&keyring, &account).await.unwrap();
    assert_eq!(keyring.item_count(), 0);
    let left: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert!(left.is_empty(), "database files left behind: {left:?}");

    // The next login finds no account, so it starts a new one with a new key, and the
    // database opens empty instead of failing with code 26.
    assert!(
        keyring
            .accounts(SecretKind::DbKey)
            .await
            .unwrap()
            .is_empty()
    );
    let next = AccountId::new_random();
    let key = DbKey::load_or_create(&keyring, &next).await.unwrap();
    let store = SqlStore::open(&path, &key, &next).await.unwrap();
    assert_eq!(store.profile().await.unwrap(), None);
    store.close().await;
}
