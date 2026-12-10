//! [`MediaRepo`] on [`SqlStore`]: the `attachment` and `media_cache` tables.

use line_core::{MessageId, Redacted, Timestamp};

use super::SqlStore;
use super::repos::{corrupt, db};
use crate::store::{AttachmentKind, AttachmentRecord, CacheKind, MediaRepo, StoreError};

/// A size column read back as `u64`.
fn size_of(value: i64, what: &str) -> Result<u64, StoreError> {
    u64::try_from(value).map_err(|_| corrupt(what))
}

/// A size written as an SQLite integer.
fn size_column(value: u64, what: &str) -> Result<i64, StoreError> {
    i64::try_from(value).map_err(|_| StoreError::Backend(format!("{what} out of range")))
}

impl MediaRepo for SqlStore {
    async fn attachment(&self, message: MessageId) -> Result<Option<AttachmentRecord>, StoreError> {
        let id = message.get();
        let row = sqlx::query!(
            "SELECT kind, obs_oid, obs_service, size, file_name, local_path, thumb_path
             FROM attachment WHERE message_id = ?1 ORDER BY id LIMIT 1",
            id
        )
        .fetch_optional(&self.reader)
        .await
        .map_err(db)?;
        let Some(row) = row else {
            return Ok(None);
        };
        Ok(Some(AttachmentRecord {
            message,
            kind: AttachmentKind::parse(&row.kind).ok_or_else(|| corrupt("attachment kind"))?,
            obs_oid: row.obs_oid,
            obs_service: row.obs_service,
            size: row
                .size
                .map(|size| size_of(size, "attachment size"))
                .transpose()?,
            file_name: row.file_name.map(Redacted::new),
            local_path: row.local_path,
            thumb_path: row.thumb_path,
        }))
    }

    async fn upsert_attachment(&self, record: AttachmentRecord) -> Result<(), StoreError> {
        let id = record.message.get();
        let kind = record.kind.as_str();
        let size = record
            .size
            .map(|size| size_column(size, "attachment size"))
            .transpose()?;
        let file_name = record.file_name.as_ref().map(|name| name.expose().as_str());
        let state = if record.local_path.is_some() || record.thumb_path.is_some() {
            "local"
        } else {
            "remote"
        };
        let mut tx = self.begin_write().await?;
        let known = sqlx::query_scalar!("SELECT id FROM message WHERE id = ?1", id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(db)?;
        if known.is_none() {
            return Err(StoreError::NotFound);
        }
        let updated = sqlx::query!(
            "UPDATE attachment SET kind = ?2, obs_oid = ?3, obs_service = ?4, size = ?5,
                 file_name = ?6, local_path = ?7, thumb_path = ?8, state = ?9
             WHERE message_id = ?1",
            id,
            kind,
            record.obs_oid,
            record.obs_service,
            size,
            file_name,
            record.local_path,
            record.thumb_path,
            state
        )
        .execute(&mut *tx)
        .await
        .map_err(db)?
        .rows_affected();
        if updated == 0 {
            sqlx::query!(
                "INSERT INTO attachment (message_id, kind, obs_oid, obs_service, size, file_name,
                     local_path, thumb_path, state)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                id,
                kind,
                record.obs_oid,
                record.obs_service,
                size,
                file_name,
                record.local_path,
                record.thumb_path,
                state
            )
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        }
        self.commit(tx).await
    }

    async fn touch_cache(
        &self,
        path: &str,
        kind: CacheKind,
        bytes: u64,
        at: Timestamp,
    ) -> Result<(), StoreError> {
        let kind = kind.as_str();
        let bytes = size_column(bytes, "cache file size")?;
        let at = at.millis();
        let mut tx = self.begin_write().await?;
        sqlx::query!(
            "INSERT INTO media_cache (path, kind, bytes, last_access) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (path) DO UPDATE SET
                 kind = excluded.kind, bytes = excluded.bytes, last_access = excluded.last_access",
            path,
            kind,
            bytes,
            at
        )
        .execute(&mut *tx)
        .await
        .map_err(db)?;
        self.commit(tx).await
    }

    async fn cache_total(&self) -> Result<u64, StoreError> {
        let total = sqlx::query_scalar!(
            r#"SELECT COALESCE(SUM(bytes), 0) AS "total!: i64" FROM media_cache"#
        )
        .fetch_one(&self.reader)
        .await
        .map_err(db)?;
        size_of(total, "cache size")
    }

    async fn oldest_cache_entry(&self) -> Result<Option<(String, u64)>, StoreError> {
        let row = sqlx::query!(
            r#"SELECT path AS "path!", bytes FROM media_cache WHERE pinned = 0
               ORDER BY last_access, path LIMIT 1"#
        )
        .fetch_optional(&self.reader)
        .await
        .map_err(db)?;
        row.map(|row| Ok((row.path, size_of(row.bytes, "cache file size")?)))
            .transpose()
    }

    async fn remove_cache_entry(&self, path: &str) -> Result<(), StoreError> {
        let mut tx = self.begin_write().await?;
        sqlx::query!("DELETE FROM media_cache WHERE path = ?1", path)
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        sqlx::query!(
            "UPDATE attachment SET
                 local_path = CASE WHEN local_path = ?1 THEN NULL ELSE local_path END,
                 thumb_path = CASE WHEN thumb_path = ?1 THEN NULL ELSE thumb_path END,
                 state = CASE WHEN COALESCE(local_path, ?1) = ?1 AND COALESCE(thumb_path, ?1) = ?1
                              THEN 'remote' ELSE state END
             WHERE local_path = ?1 OR thumb_path = ?1",
            path
        )
        .execute(&mut *tx)
        .await
        .map_err(db)?;
        self.commit(tx).await
    }
}
