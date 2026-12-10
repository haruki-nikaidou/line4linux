//! [`MediaKeyRepo`] on [`SqlStore`]: the `e2ee_media_key` table.

use line_core::MessageId;
use line_protocol::e2ee::Secret32;

use super::SqlStore;
use super::repos::{corrupt, db};
use crate::store::{MediaKeyRepo, StoreError};

impl MediaKeyRepo for SqlStore {
    async fn put_media_key(
        &self,
        message: MessageId,
        key_material: &Secret32,
    ) -> Result<(), StoreError> {
        let id = message.get();
        let key = &key_material.expose()[..];
        let mut tx = self.begin_write().await?;
        sqlx::query!(
            "INSERT INTO e2ee_media_key (message_id, key_material) VALUES (?1, ?2)
             ON CONFLICT (message_id) DO UPDATE SET key_material = excluded.key_material",
            id,
            key
        )
        .execute(&mut *tx)
        .await
        .map_err(db)?;
        self.commit(tx).await
    }

    async fn media_key(&self, message: MessageId) -> Result<Option<Secret32>, StoreError> {
        let id = message.get();
        let row = sqlx::query_scalar!(
            "SELECT key_material FROM e2ee_media_key WHERE message_id = ?1",
            id
        )
        .fetch_optional(&self.reader)
        .await
        .map_err(db)?;
        row.map(|bytes| {
            <[u8; 32]>::try_from(bytes.as_slice())
                .map(Secret32::from_bytes)
                .map_err(|_| corrupt("media key"))
        })
        .transpose()
    }
}
