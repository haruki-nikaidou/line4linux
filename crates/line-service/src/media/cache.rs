//! The on-disk media cache: one directory per [`CacheKind`] under the cache root, files named
//! by content or URL hash, written through a synced temporary file and never rewritten, and
//! indexed in [`MediaRepo`] for LRU eviction.

use std::fmt::Write as _;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};

use aws_lc_rs::digest::{SHA256, digest};
use line_core::{AppError, Timestamp};
use tokio::fs;
use tokio::io::AsyncWriteExt as _;
use tracing::warn;
use uuid::Uuid;

use super::now_millis;
use crate::store::{CacheKind, MediaRepo};

/// Mode of the cache directories: the cache holds decrypted media.
const DIR_MODE: u32 = 0o700;
/// Mode of cached files.
const FILE_MODE: u32 = 0o600;

/// The cache under one root with a byte budget.
#[derive(Debug)]
pub(super) struct Cache {
    root: PathBuf,
    budget: u64,
    /// The last access time handed out, so access times strictly increase.
    clock: AtomicI64,
}

impl Cache {
    pub(super) fn new(root: PathBuf, budget: u64) -> Self {
        Cache {
            root,
            budget,
            clock: AtomicI64::new(0),
        }
    }

    /// The path of `name` of `kind`, relative to the root.
    pub(super) fn rel_path(kind: CacheKind, name: &str) -> String {
        format!("{}/{name}", kind.dir())
    }

    /// The absolute path of `rel`.
    pub(super) fn absolute(&self, rel: &str) -> Result<PathBuf, AppError> {
        std::path::absolute(self.root.join(rel)).map_err(io_error)
    }

    /// The absolute path of the cached file `rel`, touching its LRU entry, or `None` when the
    /// file is missing.
    pub(super) async fn hit<S: MediaRepo>(
        &self,
        store: &S,
        rel: &str,
        kind: CacheKind,
    ) -> Result<Option<PathBuf>, AppError> {
        let len = match fs::metadata(self.root.join(rel)).await {
            Ok(meta) if meta.is_file() => meta.len(),
            Ok(_) => return Ok(None),
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(io_error(err)),
        };
        store.touch_cache(rel, kind, len, self.tick()).await?;
        self.absolute(rel).map(Some)
    }

    /// Stores `data` as `name` of `kind` and indexes it; returns its relative path. A file of
    /// that name stays as it is: names come from the content or the URL, and files are never
    /// rewritten. Call [`Cache::evict`] once the file is referenced.
    pub(super) async fn put<S: MediaRepo>(
        &self,
        store: &S,
        kind: CacheKind,
        name: &str,
        data: &[u8],
    ) -> Result<String, AppError> {
        let dir = self.root.join(kind.dir());
        fs::DirBuilder::new()
            .recursive(true)
            .mode(DIR_MODE)
            .create(&dir)
            .await
            .map_err(io_error)?;
        let rel = Self::rel_path(kind, name);
        let path = self.root.join(&rel);
        if !fs::try_exists(&path).await.map_err(io_error)? {
            let tmp = dir.join(format!(".tmp-{}", Uuid::new_v4()));
            place(&tmp, &path, data).await.map_err(io_error)?;
        }
        store
            .touch_cache(&rel, kind, data.len() as u64, self.tick())
            .await?;
        Ok(rel)
    }

    /// Deletes the least recently used files while the index holds more than the budget.
    /// `keep` (the file just stored) is never deleted, even when it alone is over budget.
    pub(super) async fn evict<S: MediaRepo>(&self, store: &S, keep: &str) -> Result<(), AppError> {
        while store.cache_total().await? > self.budget {
            let Some((rel, _)) = store.oldest_cache_entry().await? else {
                break;
            };
            if rel == keep {
                break;
            }
            if let Err(err) = fs::remove_file(self.root.join(&rel)).await
                && err.kind() != io::ErrorKind::NotFound
            {
                warn!(error = %err, "could not delete an evicted media cache file");
            }
            store.remove_cache_entry(&rel).await?;
        }
        Ok(())
    }

    /// Deletes everything under the root; the root itself stays.
    pub(super) async fn wipe(&self) -> io::Result<()> {
        let mut entries = match fs::read_dir(&self.root).await {
            Ok(entries) => entries,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(err) => return Err(err),
        };
        while let Some(entry) = entries.next_entry().await? {
            if entry.file_type().await?.is_dir() {
                fs::remove_dir_all(entry.path()).await?;
            } else {
                fs::remove_file(entry.path()).await?;
            }
        }
        Ok(())
    }

    /// An access time: the wall clock, but after every earlier one, so the LRU order is total.
    fn tick(&self) -> Timestamp {
        let now = now_millis();
        let next = |prev: i64| now.max(prev.saturating_add(1));
        let prev = self
            .clock
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |prev| {
                Some(next(prev))
            })
            .unwrap_or_else(|prev| prev);
        Timestamp::from_millis(next(prev))
    }
}

/// Writes `data` to `path` through `tmp` (written, synced, renamed), so `path` appears
/// complete or not at all. When `path` exists by the time `tmp` is synced, it stays and `tmp`
/// is deleted.
async fn place(tmp: &Path, path: &Path, data: &[u8]) -> io::Result<()> {
    let moved = async {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(FILE_MODE)
            .open(tmp)
            .await?;
        file.write_all(data).await?;
        file.flush().await?;
        file.sync_all().await?;
        drop(file);
        if fs::try_exists(path).await? {
            return Ok(false);
        }
        fs::rename(tmp, path).await.map(|()| true)
    }
    .await;
    if !matches!(moved, Ok(true))
        && let Err(err) = fs::remove_file(tmp).await
        && err.kind() != io::ErrorKind::NotFound
    {
        warn!(error = %err, "could not delete a temporary media cache file");
    }
    moved.map(drop)
}

/// Lowercase hex SHA-256 of `data`: the name of cached content and of cached URLs.
pub(super) fn sha256_hex(data: &[u8]) -> String {
    let mut hex = String::with_capacity(64);
    for byte in digest(&SHA256, data).as_ref() {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

/// A cache I/O failure. `io::Error` messages carry no path.
pub(super) fn io_error(err: io::Error) -> AppError {
    AppError::Internal(format!("media cache: {err}"))
}

#[cfg(test)]
mod tests {
    use crate::store::FakeStore;

    use super::*;

    fn files(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[tokio::test]
    async fn eviction_drops_the_least_recently_used_files_over_budget() {
        let dir = tempfile::tempdir().unwrap();
        let store = FakeStore::new();
        let cache = Cache::new(dir.path().to_owned(), 25);
        let put = async |name: &str, len: usize| {
            let rel = cache
                .put(&store, CacheKind::Sticker, name, &vec![0; len])
                .await
                .unwrap();
            cache.evict(&store, &rel).await.unwrap();
            rel
        };

        let a = put("a.png", 10).await;
        put("b.png", 10).await;
        // Reading `a` makes `b` the least recently used.
        assert!(
            cache
                .hit(&store, &a, CacheKind::Sticker)
                .await
                .unwrap()
                .is_some()
        );
        put("c.png", 10).await;
        let stickers = dir.path().join("stickers");
        assert_eq!(files(&stickers), ["a.png", "c.png"]);
        assert_eq!(store.cache_total().await.unwrap(), 20);
        assert!(
            cache
                .hit(&store, "stickers/b.png", CacheKind::Sticker)
                .await
                .unwrap()
                .is_none()
        );

        // A file over the whole budget pushes out the rest but stays itself.
        put("d.png", 30).await;
        assert_eq!(files(&stickers), ["d.png"]);
        assert_eq!(store.cache_total().await.unwrap(), 30);
    }

    #[tokio::test]
    async fn a_cached_name_is_never_rewritten_and_leaves_no_temporary_file() {
        let dir = tempfile::tempdir().unwrap();
        let store = FakeStore::new();
        let cache = Cache::new(dir.path().to_owned(), u64::MAX);

        let rel = cache
            .put(&store, CacheKind::Media, "x.bin", b"first")
            .await
            .unwrap();
        let again = cache
            .put(&store, CacheKind::Media, "x.bin", b"second")
            .await
            .unwrap();
        assert_eq!(again, rel);
        let path = cache.absolute(&rel).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"first");
        assert_eq!(files(&dir.path().join("media")), ["x.bin"]);

        use std::os::unix::fs::PermissionsExt as _;
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&dir.path().join("media")), DIR_MODE);
        assert_eq!(mode(&path), FILE_MODE);
    }
}
