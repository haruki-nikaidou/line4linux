//! The SQLCipher store: every repository of [`Store`](super::Store) on sqlx.
//!
//! Research: `docs/src/prepare/linux-platform.md` §4.2 (compile-time checked queries and
//! `.sqlx/`), §4.3 (migrations), §4.4 (one writer and one reader pool, WAL), §4.5 (FTS5
//! trigram), §4.7 (modes) and §4.8 (raw-key SQLCipher); `e2ee.md` §17.3 (the key lives in the
//! keyring item `db-key`).

mod e2ee;
mod media;
mod media_key;
mod repos;
mod sticker;

use std::fmt;
use std::fs::{self, DirBuilder, OpenOptions, Permissions};
use std::io;
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _, PermissionsExt as _};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Deserialize;
use sqlx::sqlite::{
    SqliteConnectOptions, SqliteJournalMode, SqlitePool, SqlitePoolOptions, SqliteSynchronous,
};
use thiserror::Error;
use tokio::sync::watch;
use zeroize::Zeroizing;

use crate::secret::{AccountId, Secret, SecretError, SecretKind, SecretStore};

/// File name of the database inside the data directory (`$XDG_DATA_HOME/line4linux/`, §9.2).
pub const DB_FILE_NAME: &str = "line4linux.db";
/// Connections of the reader pool; the writer pool has exactly one.
pub const READER_CONNECTIONS: u32 = 4;
/// How long a statement waits for a lock before failing with `SQLITE_BUSY`.
pub const BUSY_TIMEOUT: Duration = Duration::from_secs(5);
/// Writer idle time after which the WAL is checkpointed and truncated.
pub const CHECKPOINT_IDLE: Duration = Duration::from_secs(30);

/// SQLite's `SQLITE_NOTADB`: the file is not a database, or the key is wrong.
const SQLITE_NOTADB: &str = "26";

/// The migrations in `crates/line-service/migrations`, embedded at compile time.
pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

/// The raw 256-bit SQLCipher key (§4.8). Zeroed on drop and never printed.
pub struct DbKey(Zeroizing<[u8; 32]>);

impl DbKey {
    /// A fresh random key from the system CSPRNG (aws-lc-rs).
    pub fn generate() -> Self {
        let mut key = Zeroizing::new([0u8; 32]);
        aws_lc_rs::rand::fill(&mut key[..]).expect("the system CSPRNG failed");
        DbKey(key)
    }

    /// The key of `account`'s `db-key` item; on first run a new key is generated and
    /// stored first. Fails like [`SecretStore::get`] and [`SecretStore::put`], and with
    /// [`SecretError::Backend`] when the stored payload is malformed.
    pub async fn load_or_create(
        secrets: &impl SecretStore,
        account: &AccountId,
    ) -> Result<DbKey, SecretError> {
        if let Some(secret) = secrets.get(account, SecretKind::DbKey).await? {
            return DbKey::from_secret(&secret);
        }
        let key = DbKey::generate();
        secrets
            .put(account, SecretKind::DbKey, key.to_secret())
            .await?;
        Ok(key)
    }

    /// The `db-key` item payload: UTF-8 JSON `{"key":"<64 lowercase hex>"}`.
    pub fn to_secret(&self) -> Secret {
        let hex = self.hex();
        Secret::new(format!("{{\"key\":\"{}\"}}", hex.as_str()).into_bytes())
    }

    /// Parses a `db-key` item payload.
    pub fn from_secret(secret: &Secret) -> Result<DbKey, SecretError> {
        #[derive(Deserialize)]
        struct Payload<'a> {
            key: &'a str,
        }
        let malformed = || SecretError::Backend("the db-key item is malformed".into());
        let payload: Payload<'_> =
            serde_json::from_slice(secret.expose()).map_err(|_| malformed())?;
        let hex = payload.key.as_bytes();
        if hex.len() != 64 {
            return Err(malformed());
        }
        let mut key = Zeroizing::new([0u8; 32]);
        let digit = |c: u8| (c as char).to_digit(16).ok_or_else(malformed);
        for (byte, [high, low]) in key.iter_mut().zip(hex.as_chunks::<2>().0) {
            *byte = (digit(*high)? << 4 | digit(*low)?) as u8;
        }
        Ok(DbKey(key))
    }

    fn hex(&self) -> Zeroizing<String> {
        let mut hex = Zeroizing::new(String::with_capacity(64));
        for byte in self.0.iter() {
            for nibble in [byte >> 4, byte & 0xf] {
                hex.push(char::from_digit(u32::from(nibble), 16).expect("a nibble is a hex digit"));
            }
        }
        hex
    }

    /// The `PRAGMA key` value in SQLCipher's raw-key form, `"x'<64 hex>'"`, which skips
    /// PBKDF2. sqlx keeps it in the connect options for as long as the pools open
    /// connections, so it cannot be zeroed after use.
    fn pragma(&self) -> String {
        format!("\"x'{}'\"", self.hex().as_str())
    }
}

impl fmt::Debug for DbKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DbKey(<redacted>)")
    }
}

/// Why the database could not be opened.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum OpenError {
    /// The data directory or the database file could not be created or restricted.
    #[error("cannot prepare the database file: {0}")]
    Io(String),
    /// SQLite code 26 (`SQLITE_NOTADB`): the key does not open the file, or it is not a
    /// database.
    #[error("wrong key or not a database (SQLite code 26)")]
    NotADatabase,
    /// The database belongs to another local account.
    #[error("the database belongs to another account")]
    OtherAccount,
    /// A migration failed (message for developers).
    #[error("migration failed: {0}")]
    Migration(String),
    /// Any other database failure (message for developers).
    #[error("database failure: {0}")]
    Database(String),
}

impl OpenError {
    fn from_sqlx(err: sqlx::Error) -> Self {
        match &err {
            sqlx::Error::Database(db) if db.code().as_deref() == Some(SQLITE_NOTADB) => {
                OpenError::NotADatabase
            }
            _ => OpenError::Database(err.to_string()),
        }
    }

    fn from_migrate(err: sqlx::migrate::MigrateError) -> Self {
        match err {
            sqlx::migrate::MigrateError::Execute(err) => match OpenError::from_sqlx(err) {
                OpenError::Database(msg) => OpenError::Migration(msg),
                other => other,
            },
            other => OpenError::Migration(other.to_string()),
        }
    }
}

/// The SQLCipher database of one local account (`docs/src/architecture/service.md`).
///
/// Writes go through a pool of one connection, multi-statement writes in `BEGIN IMMEDIATE`
/// transactions; reads go through a read-only pool of [`READER_CONNECTIONS`]. The database
/// runs in WAL mode with `synchronous = NORMAL` and foreign keys on; after
/// [`CHECKPOINT_IDLE`] without writes the WAL is checkpointed and truncated. Clones share
/// the pools.
#[derive(Debug, Clone)]
pub struct SqlStore {
    path: Arc<Path>,
    writer: SqlitePool,
    reader: SqlitePool,
    /// Bumped after every write; the checkpoint task ends when the last clone drops it.
    writes: Arc<watch::Sender<()>>,
}

impl SqlStore {
    /// Opens (or creates) the database at `path` with `key`, for `account`.
    ///
    /// Before sqlx touches it, the parent directory is created with mode 0700 and the file
    /// with mode 0600 (§4.7; SQLite gives `-wal` and `-shm` the file's mode). Then every
    /// pending migration runs. A wrong key fails with [`OpenError::NotADatabase`]; a
    /// database created for another account with [`OpenError::OtherAccount`].
    pub async fn open(
        path: &Path,
        key: &DbKey,
        account: &AccountId,
    ) -> Result<SqlStore, OpenError> {
        prepare_file(path).map_err(|err| OpenError::Io(err.to_string()))?;
        let base = SqliteConnectOptions::new()
            .filename(path)
            .pragma("key", key.pragma())
            .foreign_keys(true)
            .busy_timeout(BUSY_TIMEOUT)
            .synchronous(SqliteSynchronous::Normal)
            .pragma("temp_store", "MEMORY");
        let writer = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(
                base.clone()
                    .journal_mode(SqliteJournalMode::Wal)
                    .optimize_on_close(true, None),
            )
            .await
            .map_err(OpenError::from_sqlx)?;
        MIGRATOR
            .run(&writer)
            .await
            .map_err(OpenError::from_migrate)?;

        let uuid = account.to_string();
        let now = now_millis();
        sqlx::query!(
            "INSERT INTO account (id, local_uuid, created_at) VALUES (1, ?1, ?2)
             ON CONFLICT (id) DO NOTHING",
            uuid,
            now
        )
        .execute(&writer)
        .await
        .map_err(OpenError::from_sqlx)?;
        let owner = sqlx::query_scalar!("SELECT local_uuid FROM account WHERE id = 1")
            .fetch_one(&writer)
            .await
            .map_err(OpenError::from_sqlx)?;
        if owner != uuid {
            writer.close().await;
            return Err(OpenError::OtherAccount);
        }

        let reader = SqlitePoolOptions::new()
            .max_connections(READER_CONNECTIONS)
            .connect_with(base.read_only(true))
            .await
            .map_err(OpenError::from_sqlx)?;
        let (writes, idle) = watch::channel(());
        tokio::spawn(checkpoint_when_idle(writer.clone(), idle));
        Ok(SqlStore {
            path: path.into(),
            writer,
            reader,
            writes: Arc::new(writes),
        })
    }

    /// Closes both pools (running `PRAGMA optimize` on the writer). Later calls on this
    /// store or its clones fail.
    ///
    /// Call it before the process exits: a test binary that exited with connections still
    /// open on sqlx's worker threads aborted in `free()` (2026-12-10), consistent with
    /// OpenSSL's exit handlers freeing state the open SQLCipher connections still use
    /// **[INFERENCE]**.
    pub async fn close(&self) {
        self.reader.close().await;
        self.writer.close().await;
    }

    /// Closes the store (and with it every clone) and deletes the database file with its
    /// `-wal`, `-shm` and `-journal` files; missing files are fine. Logout does this before
    /// [`delete_account`](crate::secret::delete_account) deletes the `db-key`, so the next login
    /// starts with an empty database instead of a file no key opens.
    pub async fn destroy(self) -> io::Result<()> {
        self.close().await;
        SqlStore::remove_files(&self.path)
    }

    /// Deletes the database file at `path` with its `-wal`, `-shm` and `-journal` files;
    /// missing files are fine. For a database no store has open.
    pub fn remove_files(path: &Path) -> io::Result<()> {
        for suffix in ["", "-wal", "-shm", "-journal"] {
            let mut file = path.as_os_str().to_owned();
            file.push(suffix);
            match fs::remove_file(&file) {
                Err(err) if err.kind() != io::ErrorKind::NotFound => return Err(err),
                _ => {}
            }
        }
        Ok(())
    }

    /// Records a write for the idle checkpoint.
    fn wrote(&self) {
        self.writes.send_replace(());
    }
}

/// Creates the parent directory (0700) and an empty database file (0600) if missing, and
/// restricts both modes when they exist already.
fn prepare_file(path: &Path) -> io::Result<()> {
    if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
        fs::set_permissions(dir, Permissions::from_mode(0o700))?;
    }
    OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .open(path)?;
    fs::set_permissions(path, Permissions::from_mode(0o600))
}

/// Runs `PRAGMA wal_checkpoint(TRUNCATE)` once the writer has been idle for
/// [`CHECKPOINT_IDLE`] after a write, so the `-wal` file does not grow without bound (§4.4).
/// Ends when the store is dropped.
async fn checkpoint_when_idle(writer: SqlitePool, mut writes: watch::Receiver<()>) {
    while writes.changed().await.is_ok() {
        loop {
            match tokio::time::timeout(CHECKPOINT_IDLE, writes.changed()).await {
                Ok(Ok(())) => continue,
                Ok(Err(_)) => return,
                Err(_idle) => break,
            }
        }
        if writer.is_closed() {
            return;
        }
        if let Err(err) = sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)")
            .execute(&writer)
            .await
        {
            tracing::warn!(error = %err, "WAL checkpoint failed");
        }
    }
}

/// Now, in unix milliseconds.
fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}
