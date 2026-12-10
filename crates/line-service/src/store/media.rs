//! [`MediaRepo`]: the attachment index of message media and the LRU index of the media cache.

use line_core::{ContentType, MessageId, Redacted, Timestamp};

use super::StoreError;

/// The kind of media a message carries (`attachment.kind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AttachmentKind {
    /// `IMAGE` (1), GIFs included.
    Image,
    /// `VIDEO` (2).
    Video,
    /// `AUDIO` (3).
    Audio,
    /// `FILE` (14).
    File,
}

impl AttachmentKind {
    /// The kind of a message's content type; `None` for content without a media object.
    pub fn of(content_type: ContentType) -> Option<Self> {
        match content_type {
            ContentType::Image => Some(AttachmentKind::Image),
            ContentType::Video => Some(AttachmentKind::Video),
            ContentType::Audio => Some(AttachmentKind::Audio),
            ContentType::File => Some(AttachmentKind::File),
            _ => None,
        }
    }

    /// The message content type of this kind.
    pub fn content_type(self) -> ContentType {
        match self {
            AttachmentKind::Image => ContentType::Image,
            AttachmentKind::Video => ContentType::Video,
            AttachmentKind::Audio => ContentType::Audio,
            AttachmentKind::File => ContentType::File,
        }
    }

    /// Column value.
    pub const fn as_str(self) -> &'static str {
        match self {
            AttachmentKind::Image => "image",
            AttachmentKind::Video => "video",
            AttachmentKind::Audio => "audio",
            AttachmentKind::File => "file",
        }
    }

    pub(crate) fn parse(text: &str) -> Option<Self> {
        [
            AttachmentKind::Image,
            AttachmentKind::Video,
            AttachmentKind::Audio,
            AttachmentKind::File,
        ]
        .into_iter()
        .find(|kind| kind.as_str() == text)
    }
}

/// The media object of one message: where it lives on OBS and where the cache holds it.
///
/// Paths are relative to the cache root. The E2EE key material is not here: it lives in
/// [`MediaKeyRepo`](super::MediaKeyRepo).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentRecord {
    /// The message.
    pub message: MessageId,
    /// What the media is.
    pub kind: AttachmentKind,
    /// The OBS object id it was downloaded from.
    pub obs_oid: Option<String>,
    /// The OBS sid (`m`, `emi`, `emv`, `ema`, `emf`) it was downloaded from.
    pub obs_service: Option<String>,
    /// Bytes of the original file, once downloaded.
    pub size: Option<u64>,
    /// `FILE_NAME`.
    pub file_name: Option<Redacted<String>>,
    /// The cached original.
    pub local_path: Option<String>,
    /// The cached preview.
    pub thumb_path: Option<String>,
}

/// What a media cache file is (`media_cache.kind`): one directory under the cache root each.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CacheKind {
    /// Original message media (`media/`).
    Media,
    /// Message media previews (`thumbs/`).
    Thumb,
    /// Sticker and emoji images (`stickers/`).
    Sticker,
    /// Profile and group pictures (`avatars/`).
    Avatar,
}

impl CacheKind {
    /// Column value.
    pub const fn as_str(self) -> &'static str {
        match self {
            CacheKind::Media => "media",
            CacheKind::Thumb => "thumb",
            CacheKind::Sticker => "sticker",
            CacheKind::Avatar => "avatar",
        }
    }

    /// The directory of this kind under the cache root.
    pub const fn dir(self) -> &'static str {
        match self {
            CacheKind::Media => "media",
            CacheKind::Thumb => "thumbs",
            CacheKind::Sticker => "stickers",
            CacheKind::Avatar => "avatars",
        }
    }
}

/// The `attachment` rows of message media and the `media_cache` LRU index.
///
/// Invariants:
///
/// - One attachment per message; it needs the message row ([`StoreError::NotFound`]
///   otherwise) and goes with it when its chat is removed.
/// - Cache paths are relative to the cache root and unique; the oldest entry is the one with
///   the smallest `last_access` (then path) that is not pinned.
/// - Removing a cache entry also clears every attachment path that points at it.
pub trait MediaRepo: Send + Sync {
    /// The attachment of `message`, if recorded.
    fn attachment(
        &self,
        message: MessageId,
    ) -> impl Future<Output = Result<Option<AttachmentRecord>, StoreError>> + Send;
    /// Records or replaces the attachment of `record.message`.
    fn upsert_attachment(
        &self,
        record: AttachmentRecord,
    ) -> impl Future<Output = Result<(), StoreError>> + Send;
    /// Indexes the cache file `path` of `bytes` bytes, or moves its last access to `at`.
    fn touch_cache(
        &self,
        path: &str,
        kind: CacheKind,
        bytes: u64,
        at: Timestamp,
    ) -> impl Future<Output = Result<(), StoreError>> + Send;
    /// The bytes of every indexed cache file.
    fn cache_total(&self) -> impl Future<Output = Result<u64, StoreError>> + Send;
    /// The least recently used unpinned cache file and its size.
    fn oldest_cache_entry(
        &self,
    ) -> impl Future<Output = Result<Option<(String, u64)>, StoreError>> + Send;
    /// Forgets the cache file `path` and clears the attachment paths that point at it.
    fn remove_cache_entry(&self, path: &str)
    -> impl Future<Output = Result<(), StoreError>> + Send;
}
