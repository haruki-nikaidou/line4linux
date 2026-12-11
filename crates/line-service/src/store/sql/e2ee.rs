//! [`E2eeRepo`] on [`SqlStore`]: the `e2ee_*` tables and `key_fingerprint`.

use line_core::{ChatId, KeyFingerprint, MessageId, Mid, Timestamp};
use line_protocol::e2ee::{KeyId, Secret32};

use super::SqlStore;
use super::repos::{corrupt, db};
use crate::store::{E2eeRepo, ReplayCheck, StoreError};

/// A stored 32-byte key column.
fn key32(bytes: &[u8], what: &str) -> Result<[u8; 32], StoreError> {
    <[u8; 32]>::try_from(bytes).map_err(|_| corrupt(what))
}

impl E2eeRepo for SqlStore {
    async fn peer_key(&self, mid: &Mid, key_id: KeyId) -> Result<Option<[u8; 32]>, StoreError> {
        let mid = mid.as_str();
        let row = sqlx::query_scalar!(
            "SELECT public_key FROM e2ee_peer_key WHERE mid = ?1 AND key_id = ?2",
            mid,
            key_id
        )
        .fetch_optional(&self.reader)
        .await
        .map_err(db)?;
        row.map(|bytes| key32(&bytes, "peer key")).transpose()
    }

    async fn put_peer_key(
        &self,
        mid: &Mid,
        key_id: KeyId,
        public: &[u8; 32],
        at: Timestamp,
    ) -> Result<(), StoreError> {
        let (mid, public, at) = (mid.as_str(), &public[..], at.millis());
        let mut tx = self.begin_write().await?;
        sqlx::query!(
            "INSERT INTO e2ee_peer_key (mid, key_id, public_key, first_seen_at, fetched_at)
             VALUES (?1, ?2, ?3, ?4, ?4)
             ON CONFLICT (mid, key_id) DO UPDATE
             SET public_key = excluded.public_key, fetched_at = excluded.fetched_at",
            mid,
            key_id,
            public,
            at
        )
        .execute(&mut *tx)
        .await
        .map_err(db)?;
        self.commit(tx).await
    }

    async fn tofu_key(&self, mid: &Mid) -> Result<Option<(KeyId, [u8; 32])>, StoreError> {
        let mid = mid.as_str();
        let row = sqlx::query!(
            r#"SELECT key_id AS "key_id: i32", public_key FROM e2ee_tofu_key WHERE mid = ?1"#,
            mid
        )
        .fetch_optional(&self.reader)
        .await
        .map_err(db)?;
        row.map(|row| Ok((row.key_id, key32(&row.public_key, "TOFU key")?)))
            .transpose()
    }

    async fn record_key_change(
        &self,
        mid: &Mid,
        key_id: KeyId,
        public: &[u8; 32],
        fingerprint: &KeyFingerprint,
        at: Timestamp,
    ) -> Result<(), StoreError> {
        let (mid, public, at) = (mid.as_str(), &public[..], at.millis());
        let fingerprint = fingerprint.0.as_str();
        let mut tx = self.begin_write().await?;
        sqlx::query!(
            "INSERT INTO e2ee_tofu_key (mid, key_id, public_key, first_seen_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (mid) DO UPDATE SET key_id = excluded.key_id,
                 public_key = excluded.public_key, first_seen_at = excluded.first_seen_at",
            mid,
            key_id,
            public,
            at
        )
        .execute(&mut *tx)
        .await
        .map_err(db)?;
        sqlx::query!(
            "INSERT INTO key_fingerprint (mid, fingerprint) VALUES (?1, ?2)
             ON CONFLICT (mid) DO UPDATE SET fingerprint = excluded.fingerprint",
            mid,
            fingerprint
        )
        .execute(&mut *tx)
        .await
        .map_err(db)?;
        self.commit(tx).await
    }

    async fn group_key(
        &self,
        chat: &ChatId,
        group_key_id: KeyId,
    ) -> Result<Option<Secret32>, StoreError> {
        let chat = chat.as_str();
        let row = sqlx::query_scalar!(
            "SELECT private_key FROM e2ee_group_key WHERE chat_mid = ?1 AND group_key_id = ?2",
            chat,
            group_key_id
        )
        .fetch_optional(&self.reader)
        .await
        .map_err(db)?;
        row.map(|bytes| key32(&bytes, "group key").map(Secret32::from_bytes))
            .transpose()
    }

    async fn put_group_key(
        &self,
        chat: &ChatId,
        group_key_id: KeyId,
        key: &Secret32,
        at: Timestamp,
    ) -> Result<(), StoreError> {
        let (chat, key, at) = (chat.as_str(), &key.expose()[..], at.millis());
        let mut tx = self.begin_write().await?;
        sqlx::query!(
            "INSERT INTO e2ee_group_key (chat_mid, group_key_id, private_key, fetched_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (chat_mid, group_key_id) DO UPDATE
             SET private_key = excluded.private_key, fetched_at = excluded.fetched_at",
            chat,
            group_key_id,
            key,
            at
        )
        .execute(&mut *tx)
        .await
        .map_err(db)?;
        self.commit(tx).await
    }

    async fn next_nonce(&self, chat: &ChatId) -> Result<u64, StoreError> {
        let chat = chat.as_str();
        let mut tx = self.begin_write().await?;
        // Starts at 1 (`next` = 2 after the first value).
        let value = sqlx::query_scalar!(
            r#"INSERT INTO e2ee_nonce_counter (chat_mid, next) VALUES (?1, 2)
               ON CONFLICT (chat_mid) DO UPDATE SET next = next + 1
               RETURNING next - 1 AS "value!: i64""#,
            chat
        )
        .fetch_one(&mut *tx)
        .await
        .map_err(db)?;
        self.commit(tx).await?;
        u64::try_from(value).map_err(|_| corrupt("nonce counter"))
    }

    async fn check_replay(
        &self,
        chat: &ChatId,
        from: &Mid,
        salt: &[u8],
        message: MessageId,
        at: Timestamp,
    ) -> Result<ReplayCheck, StoreError> {
        let (chat, from, message, at) = (chat.as_str(), from.as_str(), message.get(), at.millis());
        let mut tx = self.begin_write().await?;
        let seen = sqlx::query_scalar!(
            "SELECT message_id FROM e2ee_replay WHERE chat_mid = ?1 AND from_mid = ?2 AND salt = ?3",
            chat,
            from,
            salt
        )
        .fetch_optional(&mut *tx)
        .await
        .map_err(db)?;
        let check = match seen {
            Some(seen) if seen == message => ReplayCheck::Same,
            Some(_) => ReplayCheck::Replay,
            None => {
                sqlx::query!(
                    "INSERT INTO e2ee_replay (chat_mid, from_mid, salt, seen_at, message_id)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    chat,
                    from,
                    salt,
                    at,
                    message
                )
                .execute(&mut *tx)
                .await
                .map_err(db)?;
                ReplayCheck::New
            }
        };
        self.commit(tx).await?;
        Ok(check)
    }

    async fn prune_replay(&self, before: Timestamp) -> Result<(), StoreError> {
        let before = before.millis();
        let mut tx = self.begin_write().await?;
        sqlx::query!("DELETE FROM e2ee_replay WHERE seen_at < ?1", before)
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        self.commit(tx).await
    }
}

#[cfg(test)]
mod tests {
    use line_core::{ChatId, MessageId, Mid, Timestamp};

    use crate::secret::AccountId;
    use crate::store::sql::{DB_FILE_NAME, DbKey, SqlStore};
    use crate::store::{E2eeRepo, ReplayCheck};

    /// The nonce counter and replay records live in the database: a reopened store neither
    /// reuses a nonce nor forgets a salt.
    #[tokio::test]
    async fn nonces_and_replay_records_survive_a_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let (path, key, account) = (
            dir.path().join(DB_FILE_NAME),
            DbKey::generate(),
            AccountId::new_random(),
        );
        let chat = ChatId::parse(&format!("c{:032x}", 1)).unwrap();
        let from = Mid::parse(&format!("u{:032x}", 2)).unwrap();
        let message = MessageId::new(7).unwrap();
        let at = Timestamp::from_millis(100);

        let store = SqlStore::open(&path, &key, &account).await.unwrap();
        assert_eq!(store.next_nonce(&chat).await.unwrap(), 1);
        assert_eq!(store.next_nonce(&chat).await.unwrap(), 2);
        let check = store.check_replay(&chat, &from, b"salt", message, at);
        assert_eq!(check.await.unwrap(), ReplayCheck::New);
        store.close().await;

        let store = SqlStore::open(&path, &key, &account).await.unwrap();
        assert_eq!(store.next_nonce(&chat).await.unwrap(), 3);
        let other = MessageId::new(8).unwrap();
        let check = store.check_replay(&chat, &from, b"salt", other, at);
        assert_eq!(check.await.unwrap(), ReplayCheck::Replay);
        store.close().await;
    }
}
