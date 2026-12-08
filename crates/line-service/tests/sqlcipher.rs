//! Proves that the workspace links SQLCipher, not plain SQLite
//! (docs/src/prepare/linux-platform.md §4.8).

use sqlx::sqlite::SqliteConnectOptions;
use sqlx::{ConnectOptions, Connection};

/// Synthetic raw 256-bit key in SQLCipher's `x'<hex>'` form.
const KEY: &str = "\"x'000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f'\"";

#[tokio::test]
async fn keyed_database_reports_cipher_version() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("probe.db");

    let mut conn = SqliteConnectOptions::new()
        .filename(&path)
        .create_if_missing(true)
        .pragma("key", KEY)
        .connect()
        .await
        .unwrap();
    let version: String = sqlx::query_scalar("PRAGMA cipher_version")
        .fetch_one(&mut conn)
        .await
        .unwrap();
    assert!(
        !version.is_empty(),
        "PRAGMA cipher_version returned nothing"
    );
    sqlx::query("CREATE TABLE t (x INTEGER)")
        .execute(&mut conn)
        .await
        .unwrap();
    conn.close().await.unwrap();

    let header = std::fs::read(&path).unwrap();
    assert!(
        !header.starts_with(b"SQLite format 3"),
        "file is not encrypted"
    );

    let mut unkeyed = SqliteConnectOptions::new()
        .filename(&path)
        .connect()
        .await
        .unwrap();
    assert!(
        sqlx::query("SELECT count(*) FROM t")
            .fetch_one(&mut unkeyed)
            .await
            .is_err(),
        "an unkeyed connection read the encrypted database"
    );
}
