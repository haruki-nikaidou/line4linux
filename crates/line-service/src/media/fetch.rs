//! [`MediaService::fetch`]: message media from OBS (verified and decrypted when sealed),
//! stickers, emoji and pictures from the public CDN, through the cache.

use std::path::PathBuf;

use futures::StreamExt as _;
use line_api::{MediaError, ObsTokenSource, TalkApi};
use line_core::{
    AppError, ChatId, E2eeState, MediaFile, MediaInfo, MediaRequest, MediaSource, MediaVariant,
    Message, MessageId, Mid, Redacted,
};
use line_protocol::e2ee::{
    ChunkedMediaDecryptor, E2eeError, MEDIA_CHUNK_LEN, MEDIA_TAG_LEN, Secret32, TagMode,
    media_verify_then_decrypt,
};
use line_protocol::obs::cdn::{PictureSize, StickerImage};
use line_protocol::obs::{
    CdnClient, DownloadRequest, ObjectPath, ObsClient, ObsDownload, ObsError, TalkMeta,
};
use tracing::warn;

use super::cache::{Cache, sha256_hex};
use super::{
    Inner, MAX_DOWNLOAD_BYTES, MediaService, PLAIN_SID, default_extension, extension, now_millis,
};
use crate::store::{AttachmentKind, AttachmentRecord, CacheKind, Store};

/// Length of one entry of a video's `__ud-hash` list (SHA-256).
const CHUNK_HASH_LEN: usize = 32;

impl<A, O, S, C> MediaService<A, O, S, C>
where
    A: TalkApi + ObsTokenSource + Clone,
    O: ObsClient,
    S: Store,
    C: CdnClient,
{
    /// Downloads (and decrypts) `request` into the cache and returns its absolute path; a
    /// cached file is returned without a request. The file is complete when this returns and
    /// is never rewritten.
    ///
    /// Errors: `NotFound` for an unknown message, picture or key, an expired or missing
    /// object; `Invalid` for a message without media; `RateLimited` while the limiter is
    /// paused; `Network` for other transport failures; `Internal` for media that does not
    /// verify (nothing is written) and cache I/O failures.
    pub async fn fetch(&self, request: MediaRequest) -> Result<MediaFile, AppError> {
        let cdn = &self.inner.cdn;
        let path = match request.source {
            MediaSource::Message(id) => self.message_media(id, request.variant).await?,
            MediaSource::Sticker {
                sticker_id,
                animated,
            } => {
                let image = if animated {
                    StickerImage::Animated
                } else {
                    StickerImage::Static
                };
                let url = cdn.sticker(&sticker_id, image);
                self.cdn_file(url, CacheKind::Sticker, "png").await?
            }
            MediaSource::Sticon {
                product_id,
                sticon_id,
            } => {
                let url = cdn.sticon(&product_id, &sticon_id);
                self.cdn_file(url, CacheKind::Sticker, "png").await?
            }
            MediaSource::Picture(mid) => {
                let picture = self.picture_path(&mid).await?.ok_or(AppError::NotFound)?;
                let size = match request.variant {
                    MediaVariant::Thumbnail => PictureSize::Small,
                    MediaVariant::Full => PictureSize::Original,
                };
                let url = cdn.profile_picture(&picture, size);
                self.cdn_file(url, CacheKind::Avatar, "jpg").await?
            }
        };
        Ok(MediaFile { path })
    }

    async fn message_media(
        &self,
        id: MessageId,
        variant: MediaVariant,
    ) -> Result<PathBuf, AppError> {
        let Inner { store, cache, .. } = &*self.inner;
        let message = store.message(id).await?.ok_or(AppError::NotFound)?;
        let kind = AttachmentKind::of(message.content_type)
            .ok_or_else(|| AppError::Invalid("the message has no media".into()))?;
        let cache_kind = match variant {
            MediaVariant::Full => CacheKind::Media,
            MediaVariant::Thumbnail => CacheKind::Thumb,
        };
        let record = store.attachment(id).await?;
        let cached = record.as_ref().and_then(|record| match variant {
            MediaVariant::Full => record.local_path.as_deref(),
            MediaVariant::Thumbnail => record.thumb_path.as_deref(),
        });
        if let Some(rel) = cached
            && let Some(path) = cache.hit(store, rel, cache_kind).await?
        {
            return Ok(path);
        }

        let media = message
            .metadata
            .media()
            .map_err(|_| AppError::Invalid("malformed media metadata".into()))?;
        // The object of an expired file is gone (`line-protocol.md` §7.6); the timestamp is in
        // seconds (`line-api.md` §5.4).
        if media
            .file_expire_timestamp
            .is_some_and(|seconds| seconds.saturating_mul(1000) <= now_millis())
        {
            return Err(AppError::NotFound);
        }
        let (sid, oid, data) = if message.e2ee == E2eeState::Plain {
            let oid = id.to_string();
            let preview = (variant == MediaVariant::Thumbnail).then_some("preview");
            let data = self
                .download(ObjectPath::talk(PLAIN_SID, oid.as_str()), preview, None)
                .await?;
            (PLAIN_SID.to_owned(), oid, data)
        } else {
            self.sealed_media(&message, &media, kind, variant).await?
        };

        let name = format!(
            "{}.{}",
            sha256_hex(&data),
            cache_extension(kind, variant, media.file_name.as_deref())
        );
        let rel = cache.put(store, cache_kind, &name, &data).await?;
        let mut record = record.unwrap_or(AttachmentRecord {
            message: id,
            kind,
            obs_oid: None,
            obs_service: None,
            size: None,
            file_name: None,
            local_path: None,
            thumb_path: None,
        });
        record.kind = kind;
        record.obs_oid = Some(oid);
        record.obs_service = Some(sid);
        record.file_name = media.file_name.map(Redacted::new);
        match variant {
            MediaVariant::Full => {
                record.size = Some(data.len() as u64);
                record.local_path = Some(rel.clone());
            }
            MediaVariant::Thumbnail => record.thumb_path = Some(rel.clone()),
        }
        store.upsert_attachment(record).await?;
        cache.evict(store, &rel).await?;
        cache.absolute(&rel)
    }

    /// Downloads, verifies and decrypts sealed media (`e2ee.md` §10.2, §10.3); returns the
    /// sid, the oid and the plaintext.
    async fn sealed_media(
        &self,
        message: &Message,
        media: &MediaInfo,
        kind: AttachmentKind,
        variant: MediaVariant,
    ) -> Result<(String, String, Vec<u8>), AppError> {
        let key = self
            .inner
            .store
            .media_key(message.id)
            .await?
            .ok_or(AppError::NotFound)?;
        let (Some(sid), Some(oid)) = (&media.service_id, &media.object_id) else {
            return Err(AppError::NotFound);
        };
        let talk_meta = TalkMeta::for_e2ee_download(&message.id.to_string());
        let get = |oid: String| {
            self.download(
                ObjectPath::talk(sid.as_str(), oid),
                None,
                Some(talk_meta.clone()),
            )
        };
        let opened = match variant {
            MediaVariant::Thumbnail => {
                let blob = get(format!("{oid}__ud-preview")).await?;
                media_verify_then_decrypt(&key, &blob, TagMode::Whole)
            }
            MediaVariant::Full if kind == AttachmentKind::Video => {
                let hash_list = get(format!("{oid}__ud-hash")).await?;
                let blob = get(oid.clone()).await?;
                open_chunked(&key, &hash_list, &blob)
            }
            MediaVariant::Full => {
                let blob = get(oid.clone()).await?;
                media_verify_then_decrypt(&key, &blob, TagMode::Whole)
            }
        };
        let data = opened.map_err(|_| {
            warn!(message = %message.id, "message media did not verify");
            AppError::Internal("media did not verify".into())
        })?;
        Ok((sid.clone(), oid.clone(), data))
    }

    /// One OBS download, read whole (at most [`MAX_DOWNLOAD_BYTES`]).
    async fn download(
        &self,
        path: ObjectPath,
        variant: Option<&str>,
        talk_meta: Option<TalkMeta>,
    ) -> Result<Vec<u8>, AppError> {
        self.inner.limiter.acquire().await?;
        let download = self
            .inner
            .obs
            .download(DownloadRequest {
                path,
                variant: variant.map(str::to_owned),
                talk_meta,
            })
            .await
            .map_err(|error| match error {
                MediaError::Obs(error) => obs_error(error),
                MediaError::Api(error) => error.into(),
            })?;
        read_body(download).await
    }

    /// A CDN object through the cache, named by the hash of its URL (CDN objects are
    /// immutable per URL, `line-protocol.md` §7.6).
    async fn cdn_file(&self, url: String, kind: CacheKind, ext: &str) -> Result<PathBuf, AppError> {
        let Inner { store, cache, .. } = &*self.inner;
        let name = format!("{}.{ext}", sha256_hex(url.as_bytes()));
        if let Some(path) = cache
            .hit(store, &Cache::rel_path(kind, &name), kind)
            .await?
        {
            return Ok(path);
        }
        self.inner.limiter.acquire().await?;
        let data = self.inner.cdn_client.get(&url).await.map_err(obs_error)?;
        let rel = cache.put(store, kind, &name, &data).await?;
        cache.evict(store, &rel).await?;
        cache.absolute(&rel)
    }

    /// The picture path of `mid`: our profile, a contact, or a group or room.
    async fn picture_path(&self, mid: &Mid) -> Result<Option<String>, AppError> {
        let store = &self.inner.store;
        if let Some(profile) = store.profile().await?
            && profile.mid == *mid
        {
            return Ok(profile.picture_path);
        }
        if let Some(contact) = store.contacts(std::slice::from_ref(mid)).await?.pop() {
            return Ok(contact.picture_path);
        }
        if let Ok(chat) = ChatId::new(mid.clone())
            && let Some(chat) = store.chat(&chat).await?
        {
            return Ok(chat.picture_path);
        }
        Ok(None)
    }
}

/// An OBS or CDN failure as the GUI sees it: `404` is a missing or expired object.
fn obs_error(error: ObsError) -> AppError {
    match error {
        ObsError::Status { status: 404 } => AppError::NotFound,
        _ => AppError::Network,
    }
}

/// The whole body of `download`, at most [`MAX_DOWNLOAD_BYTES`].
async fn read_body(download: ObsDownload) -> Result<Vec<u8>, AppError> {
    let too_large = || AppError::Internal("media larger than the download limit".into());
    let declared = download.len.unwrap_or(0);
    if declared > MAX_DOWNLOAD_BYTES {
        return Err(too_large());
    }
    let mut data = Vec::with_capacity(usize::try_from(declared).unwrap_or(0));
    let mut body = download.body;
    while let Some(chunk) = body.next().await {
        let chunk = chunk.map_err(obs_error)?;
        if (data.len() + chunk.len()) as u64 > MAX_DOWNLOAD_BYTES {
            return Err(too_large());
        }
        data.extend_from_slice(&chunk);
    }
    Ok(data)
}

/// Verifies the tag over the `__ud-hash` list, then each 128 KiB chunk against its hash while
/// decrypting it (`e2ee.md` §10.2, video random access). The list must cover the ciphertext
/// exactly.
fn open_chunked(key: &Secret32, hash_list: &[u8], blob: &[u8]) -> Result<Vec<u8>, E2eeError> {
    let split = blob
        .len()
        .checked_sub(MEDIA_TAG_LEN)
        .ok_or(E2eeError::Truncated)?;
    let (ciphertext, tag) = blob.split_at(split);
    let tag: &[u8; MEDIA_TAG_LEN] = tag.try_into().map_err(|_| E2eeError::Truncated)?;
    let decryptor = ChunkedMediaDecryptor::new(key, hash_list, tag)?;
    if hash_list.len() / CHUNK_HASH_LEN != ciphertext.len().div_ceil(MEDIA_CHUNK_LEN) {
        return Err(E2eeError::MalformedChunks);
    }
    let mut plaintext = Vec::with_capacity(ciphertext.len());
    for (index, chunk) in ciphertext.chunks(MEDIA_CHUNK_LEN).enumerate() {
        plaintext.extend_from_slice(&decryptor.decrypt_chunk(index, chunk)?);
    }
    Ok(plaintext)
}

/// The extension of a cached message file: the original's for originals and image previews,
/// `jpg` for the previews of other media.
fn cache_extension(kind: AttachmentKind, variant: MediaVariant, file_name: Option<&str>) -> String {
    match (kind, variant) {
        (AttachmentKind::Image, _) | (_, MediaVariant::Full) => file_name
            .and_then(extension)
            .unwrap_or_else(|| default_extension(kind).to_owned()),
        (_, MediaVariant::Thumbnail) => "jpg".to_owned(),
    }
}
