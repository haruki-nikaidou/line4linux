//! [`StickerRepo`] on [`SqlStore`]: the `sticker_package`, `emoji_package` and
//! `recent_sticker` tables, and the sticker messages of the `message` table.

use line_core::{
    ContentMetadata, EmojiPackage, PickerCatalog, RECENT_STICKERS, Sticker, StickerPackage,
    Timestamp,
};

use super::SqlStore;
use super::repos::{corrupt, db, from_json, to_json};
use crate::store::sticker::{RECEIVED_SCAN, distinct_recent, kind_column, parse_kind};
use crate::store::{StickerRepo, StoreError};

/// A list position written as an SQLite integer.
fn position(index: usize) -> Result<i64, StoreError> {
    i64::try_from(index).map_err(|_| StoreError::Backend("package position out of range".into()))
}

/// [`RECENT_STICKERS`] as an SQL `LIMIT`.
const RECENT_LIMIT: i64 = RECENT_STICKERS as i64;

impl StickerRepo for SqlStore {
    async fn replace_sticker_packages(
        &self,
        packages: Vec<(StickerPackage, Option<Timestamp>)>,
        at: Timestamp,
    ) -> Result<(), StoreError> {
        let at = at.millis();
        let mut tx = self.begin_write().await?;
        sqlx::query!("DELETE FROM sticker_package")
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        for (index, (package, valid_until)) in packages.into_iter().enumerate() {
            let position = position(index)?;
            let kind = kind_column(package.kind);
            let stickers = to_json(&package.stickers)?;
            let valid_until = valid_until.map(Timestamp::millis);
            sqlx::query!(
                "INSERT INTO sticker_package
                     (package_id, version, name, kind, hash, stickers, position, valid_until,
                      fetched_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                package.package_id,
                package.version,
                package.name,
                kind,
                package.hash,
                stickers,
                position,
                valid_until,
                at
            )
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        }
        self.commit(tx).await
    }

    async fn replace_emoji_packages(
        &self,
        packages: Vec<(EmojiPackage, Option<Timestamp>)>,
        at: Timestamp,
    ) -> Result<(), StoreError> {
        let at = at.millis();
        let mut tx = self.begin_write().await?;
        sqlx::query!("DELETE FROM emoji_package")
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        for (index, (package, valid_until)) in packages.into_iter().enumerate() {
            let position = position(index)?;
            let version = package.version.map(i64::from);
            let emojis = to_json(&package.emojis)?;
            let valid_until = valid_until.map(Timestamp::millis);
            sqlx::query!(
                "INSERT INTO emoji_package
                     (product_id, version, name, emojis, position, valid_until, fetched_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                package.product_id,
                version,
                package.name,
                emojis,
                position,
                valid_until,
                at
            )
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        }
        self.commit(tx).await
    }

    async fn record_sticker_use(&self, sticker: &Sticker, at: Timestamp) -> Result<(), StoreError> {
        let json = to_json(sticker)?;
        let at = at.millis();
        let mut tx = self.begin_write().await?;
        sqlx::query!(
            "INSERT INTO recent_sticker (package_id, sticker_id, sticker, used_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (package_id, sticker_id) DO UPDATE SET
                 sticker = excluded.sticker, used_at = excluded.used_at",
            sticker.package_id,
            sticker.sticker_id,
            json,
            at
        )
        .execute(&mut *tx)
        .await
        .map_err(db)?;
        // Only the newest RECENT_STICKERS are ever shown.
        sqlx::query!(
            "DELETE FROM recent_sticker WHERE rowid NOT IN
                 (SELECT rowid FROM recent_sticker ORDER BY used_at DESC LIMIT ?1)",
            RECENT_LIMIT
        )
        .execute(&mut *tx)
        .await
        .map_err(db)?;
        self.commit(tx).await
    }

    async fn picker(&self, now: Timestamp) -> Result<PickerCatalog, StoreError> {
        let now = now.millis();
        let mut tx = self.begin_read().await?;
        let stickers = sqlx::query!(
            "SELECT package_id, version, name, kind, hash, stickers FROM sticker_package
             WHERE valid_until IS NULL OR valid_until > ?1
             ORDER BY position",
            now
        )
        .fetch_all(&mut *tx)
        .await
        .map_err(db)?
        .into_iter()
        .map(|row| {
            Ok(StickerPackage {
                package_id: row.package_id,
                version: row.version,
                name: row.name,
                kind: parse_kind(&row.kind).ok_or_else(|| corrupt("sticker kind"))?,
                hash: row.hash,
                stickers: from_json(&row.stickers)?,
            })
        })
        .collect::<Result<_, StoreError>>()?;
        let emojis = sqlx::query!(
            "SELECT product_id, version, name, emojis FROM emoji_package
             WHERE valid_until IS NULL OR valid_until > ?1
             ORDER BY position",
            now
        )
        .fetch_all(&mut *tx)
        .await
        .map_err(db)?
        .into_iter()
        .map(|row| {
            Ok(EmojiPackage {
                product_id: row.product_id,
                version: row
                    .version
                    .map(|v| u32::try_from(v).map_err(|_| corrupt("emoji product version")))
                    .transpose()?,
                name: row.name,
                emojis: from_json(&row.emojis)?,
            })
        })
        .collect::<Result<_, StoreError>>()?;
        let recent_used = sqlx::query_scalar!(
            "SELECT sticker FROM recent_sticker ORDER BY used_at DESC LIMIT ?1",
            RECENT_LIMIT
        )
        .fetch_all(&mut *tx)
        .await
        .map_err(db)?
        .iter()
        .map(|json| from_json(json))
        .collect::<Result<_, StoreError>>()?;
        let received = sqlx::query_scalar!(
            "SELECT metadata FROM message
             WHERE content_type = 7 AND from_mid != (SELECT mid FROM profile WHERE id = 1)
               AND unsent_at IS NULL
             ORDER BY created_at DESC, id DESC LIMIT ?1",
            RECEIVED_SCAN
        )
        .fetch_all(&mut *tx)
        .await
        .map_err(db)?;
        let recent_received = distinct_recent(received.iter().filter_map(|json| {
            from_json::<ContentMetadata>(json)
                .ok()?
                .sticker()
                .ok()
                .flatten()
        }));
        Ok(PickerCatalog {
            stickers,
            emojis,
            recent_used,
            recent_received,
        })
    }
}
