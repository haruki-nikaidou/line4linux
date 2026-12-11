//! The media pipeline and cache (issue #46): [`MediaService`] downloads (and decrypts) message
//! media from OBS and stickers, emoji and pictures from the public CDN into an on-disk cache,
//! and implements the send pipeline's [`MediaSend`] seam: the media flow and the sealed and
//! plain uploads.
//!
//! Research: `docs/src/prepare/line-protocol.md` §7 (OBS paths, uploads, downloads, the CDN);
//! `e2ee.md` §10 (media encryption, sidecars, metadata); `line-api.md` §5.4 (metadata keys).
//! Contract: `docs/src/architecture/service.md` ("Media pipeline and cache").

mod cache;
mod fetch;
mod flow;
mod upload;

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use line_api::{ApiError, ObsSession, ObsTokenSource, TalkApi};
use line_core::{ChatId, ContentMetadata, ContentType, MessageId, OutgoingContent, SendFailure};
use line_protocol::obs::cdn::Cdn;
use line_protocol::obs::{CdnClient, ObsClient};

use crate::limit::RateLimiter;
use crate::send::{MediaFlow, MediaSend, SealedUpload};
use crate::store::{AttachmentKind, Store};
use cache::Cache;
use flow::FlowCache;

pub use flow::DEFAULT_FLOW_TTL;

/// Largest file [`MediaSend::upload_sealed`] and [`MediaSend::upload_plain`] send
/// (`SendFailure::MediaUnreadable` beyond). **[INFERENCE]**: OkLine advises "tens of MB"
/// (`line-protocol.md` §7.3); no reference states LINE's limit.
pub const MAX_UPLOAD_BYTES: u64 = 100 * 1024 * 1024;

/// Largest media body [`MediaService::fetch`] reads into memory before verifying it.
/// **[INFERENCE]**: LINE's file size limit is not documented in the references.
pub const MAX_DOWNLOAD_BYTES: u64 = 1 << 30;

/// Bytes of cached files kept before the least recently used ones are deleted.
pub const CACHE_BUDGET_BYTES: u64 = 1 << 30;

/// OBS sid of plain message media (`line-protocol.md` §7.2).
const PLAIN_SID: &str = "m";

/// Message media from OBS, stickers, emoji and pictures from the CDN, cached on disk; the
/// media side of sending. Clones share the cache index, the flow cache and the OBS token.
///
/// Every OBS request and every CDN `GET` takes a token of the [`RateLimiter`] first;
/// `determineMediaMessageFlow` goes through `api`, which the engine passes as
/// [`Limited`](crate::limit::Limited).
pub struct MediaService<A, O, S, C> {
    inner: Arc<Inner<A, O, S, C>>,
}

struct Inner<A, O, S, C> {
    api: A,
    obs: ObsSession<O, A>,
    cdn_client: C,
    cdn: Cdn,
    store: S,
    limiter: RateLimiter,
    cache: Cache,
    flows: FlowCache,
}

impl<A, O, S, C> Clone for MediaService<A, O, S, C> {
    fn clone(&self) -> Self {
        MediaService {
            inner: self.inner.clone(),
        }
    }
}

impl<A, O, S, C> MediaService<A, O, S, C>
where
    A: TalkApi + ObsTokenSource + Clone,
    O: ObsClient,
    S: Store,
    C: CdnClient,
{
    /// A service caching under `cache_root` (created with mode 0700 when first written).
    pub fn new(
        api: A,
        obs: O,
        cdn_client: C,
        cdn: Cdn,
        store: S,
        limiter: RateLimiter,
        cache_root: PathBuf,
    ) -> Self {
        MediaService {
            inner: Arc::new(Inner {
                obs: ObsSession::new(obs, api.clone()),
                api,
                cdn_client,
                cdn,
                store,
                limiter,
                cache: Cache::new(cache_root, CACHE_BUDGET_BYTES),
                flows: FlowCache::default(),
            }),
        }
    }

    /// Deletes everything under the cache root (logout). The index rows that remain point at
    /// missing files, which count as misses.
    pub async fn wipe(&self) -> std::io::Result<()> {
        self.inner.cache.wipe().await
    }
}

impl<A, O, S, C> MediaSend for MediaService<A, O, S, C>
where
    A: TalkApi + ObsTokenSource + Clone,
    O: ObsClient,
    S: Store,
    C: CdnClient,
{
    async fn flow(&self, chat: &ChatId, content_type: ContentType) -> Result<MediaFlow, ApiError> {
        if let Some(flow) = self.inner.flows.get(chat, content_type) {
            return Ok(flow);
        }
        let response = self.inner.api.determine_media_flow(chat).await?;
        Ok(self.inner.flows.insert(chat, &response, content_type))
    }

    async fn refresh_flow(&self, chat: &ChatId) {
        self.inner.flows.forget(chat);
    }

    async fn upload_sealed(
        &self,
        _chat: &ChatId,
        content: &OutgoingContent,
    ) -> Result<SealedUpload, SendFailure> {
        self.sealed_upload(content).await
    }

    async fn plain_metadata(
        &self,
        content: &OutgoingContent,
    ) -> Result<ContentMetadata, SendFailure> {
        upload::plain_metadata(content).await
    }

    async fn upload_plain(
        &self,
        message: MessageId,
        content: &OutgoingContent,
    ) -> Result<(), SendFailure> {
        self.plain_upload(message, content).await
    }
}

/// The lowercase extension of `name` when it is a plain one (ASCII letters and digits, at most
/// 8), so it is safe in a cache file name.
fn extension(name: &str) -> Option<String> {
    Path::new(name)
        .extension()
        .and_then(OsStr::to_str)
        .filter(|ext| !ext.is_empty() && ext.len() <= 8)
        .filter(|ext| ext.bytes().all(|b| b.is_ascii_alphanumeric()))
        .map(str::to_ascii_lowercase)
}

/// The extension of media of `kind` whose name has none.
fn default_extension(kind: AttachmentKind) -> &'static str {
    match kind {
        AttachmentKind::Image => "jpg",
        AttachmentKind::Video => "mp4",
        AttachmentKind::Audio => "m4a",
        AttachmentKind::File => "bin",
    }
}

/// Now, in unix milliseconds.
fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::time::Duration;

    use line_api::fake::{ApiCall, FakeLineApi};
    use line_core::StickerImage;
    use line_core::objects::content::keys;
    use line_core::{
        AppError, E2eeState, MediaFile, MediaRequest, MediaSource, MediaVariant, Message, Mid,
        Redacted, SealVersion, Timestamp,
    };
    use line_protocol::e2ee::{Secret32, TagMode, media_encrypt};
    use line_protocol::idl::{self, MediaMessageFlow};
    use line_protocol::obs::{FakeObs, OCTET_STREAM, ObjectPath};
    use tempfile::TempDir;
    use tokio::time::advance;

    use super::*;
    use crate::store::{FakeStore, MediaKeyRepo as _, MediaRepo as _, MessageRepo as _};

    const CDN_BASE: &str = "https://cdn.invalid";

    struct World {
        service: MediaService<FakeLineApi, FakeObs, FakeStore, FakeObs>,
        api: FakeLineApi,
        obs: FakeObs,
        cdn: FakeObs,
        store: FakeStore,
        root: PathBuf,
        _dir: TempDir,
    }

    fn world() -> World {
        let api = FakeLineApi::new();
        let token = || Ok(Redacted::new("synthetic-access".to_owned()));
        api.script(|s| s.access_token.extend(std::iter::repeat_with(token).take(8)));
        let (obs, cdn, store) = (FakeObs::new(), FakeObs::new(), FakeStore::new());
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("cache");
        let service = MediaService::new(
            api.clone(),
            obs.clone(),
            cdn.clone(),
            Cdn::with_base(CDN_BASE),
            store.clone(),
            RateLimiter::new(),
            root.clone(),
        );
        World {
            service,
            api,
            obs,
            cdn,
            store,
            root,
            _dir: dir,
        }
    }

    fn chat() -> ChatId {
        ChatId::new(Mid::parse(&format!("c{:032x}", 1)).unwrap()).unwrap()
    }

    fn id(n: i64) -> MessageId {
        MessageId::new(n).unwrap()
    }

    fn message(
        n: i64,
        content_type: ContentType,
        metadata: ContentMetadata,
        e2ee: E2eeState,
    ) -> Message {
        Message {
            id: id(n),
            chat: chat(),
            from: Mid::parse(&format!("u{:032x}", 2)).unwrap(),
            to: chat().mid().clone(),
            created_at: Timestamp::from_millis(n),
            content_type,
            text: None,
            metadata,
            rich: None,
            related: None,
            reactions: Vec::new(),
            read_count: None,
            e2ee,
            unsent: false,
            client_msg_id: None,
        }
    }

    async fn fetch(w: &World, n: i64, variant: MediaVariant) -> Result<MediaFile, AppError> {
        w.service
            .fetch(MediaRequest {
                source: MediaSource::Message(id(n)),
                variant,
            })
            .await
    }

    /// A sealed image message `n` whose OBS object is `plaintext` sealed under `sealed_with`,
    /// with `stored` as its key in the store.
    async fn sealed_image(w: &World, n: i64, plaintext: &[u8], sealed_with: u8, stored: u8) {
        let oid = format!("oid{n}");
        let blob = media_encrypt(
            &Secret32::from_bytes([sealed_with; 32]),
            plaintext,
            TagMode::Whole,
        )
        .unwrap()
        .blob;
        w.obs.insert(
            &ObjectPath::talk("emi", oid.as_str()),
            None,
            OCTET_STREAM,
            blob,
        );
        let mut metadata = ContentMetadata::new();
        metadata.insert(keys::SID, "emi");
        metadata.insert(keys::OID, oid);
        metadata.insert(keys::FILE_NAME, "写真.PNG");
        let sealed = E2eeState::Sealed(SealVersion::V2);
        let image = message(n, ContentType::Image, metadata, sealed);
        w.store.upsert_message(image).await.unwrap();
        let key = Secret32::from_bytes([stored; 32]);
        w.store.put_media_key(id(n), &key).await.unwrap();
    }

    fn flow_answer(ttl: Option<i64>) -> Result<idl::DetermineMediaMessageFlowResponse, ApiError> {
        Ok(idl::DetermineMediaMessageFlowResponse {
            flow_map: Some(BTreeMap::from([
                (idl::ContentType::IMAGE, MediaMessageFlow::V2),
                (idl::ContentType::VIDEO, MediaMessageFlow::V1),
            ])),
            cache_ttl_millis: ttl,
        })
    }

    async fn flow(w: &World, content_type: ContentType) -> Result<MediaFlow, ApiError> {
        w.service.flow(&chat(), content_type).await
    }

    fn flow_calls(api: &FakeLineApi) -> usize {
        let calls = api.take_calls();
        assert!(
            calls
                .iter()
                .all(|call| matches!(call, ApiCall::DetermineMediaFlow { .. }))
        );
        calls.len()
    }

    #[tokio::test(start_paused = true)]
    async fn flow_answers_are_cached_per_chat_until_their_ttl_or_a_refresh() {
        let w = world();
        w.api.script(|s| {
            s.determine_media_flow.extend([
                flow_answer(Some(60_000)),
                flow_answer(Some(60_000)),
                flow_answer(Some(0)),
                flow_answer(None),
            ]);
        });
        assert_eq!(flow(&w, ContentType::Image).await, Ok(MediaFlow::Sealed));
        assert_eq!(flow(&w, ContentType::Video).await, Ok(MediaFlow::Plain));
        // A content type missing from the map goes the plain way.
        assert_eq!(flow(&w, ContentType::Audio).await, Ok(MediaFlow::Plain));
        assert_eq!(flow_calls(&w.api), 1);

        advance(Duration::from_millis(59_999)).await;
        assert_eq!(flow(&w, ContentType::Image).await, Ok(MediaFlow::Sealed));
        assert_eq!(flow_calls(&w.api), 0);
        advance(Duration::from_millis(1)).await;
        assert_eq!(flow(&w, ContentType::Image).await, Ok(MediaFlow::Sealed));
        assert_eq!(flow_calls(&w.api), 1);

        // A refresh asks again; a TTL of 0 means the default.
        w.service.refresh_flow(&chat()).await;
        assert_eq!(flow(&w, ContentType::Image).await, Ok(MediaFlow::Sealed));
        assert_eq!(flow_calls(&w.api), 1);
        advance(DEFAULT_FLOW_TTL - Duration::from_millis(1)).await;
        assert_eq!(flow(&w, ContentType::Image).await, Ok(MediaFlow::Sealed));
        assert_eq!(flow_calls(&w.api), 0);
        advance(Duration::from_millis(1)).await;
        assert_eq!(flow(&w, ContentType::Image).await, Ok(MediaFlow::Sealed));
        assert_eq!(flow_calls(&w.api), 1);
    }

    #[tokio::test]
    async fn an_expired_file_is_not_found_without_a_request() {
        let w = world();
        // `FILE_EXPIRE_TIMESTAMP` is in seconds: 2023-11-14 has passed, 2096-10-02 has not.
        for (n, expires) in [(1, "1700000000"), (2, "4000000000")] {
            let mut metadata = ContentMetadata::new();
            metadata.insert(keys::FILE_EXPIRE_TIMESTAMP, expires);
            let file = message(n, ContentType::File, metadata, E2eeState::Plain);
            w.store.upsert_message(file).await.unwrap();
        }
        w.obs.insert(
            &ObjectPath::talk("m", "2"),
            None,
            OCTET_STREAM,
            &b"synthetic"[..],
        );

        assert_eq!(
            fetch(&w, 1, MediaVariant::Full).await,
            Err(AppError::NotFound)
        );
        assert!(w.obs.take_downloads().is_empty());
        assert!(w.api.take_calls().is_empty());

        let file = fetch(&w, 2, MediaVariant::Full).await.unwrap();
        assert_eq!(std::fs::read(file.path).unwrap(), b"synthetic");
    }

    #[tokio::test]
    async fn sealed_media_opens_into_the_cache_and_is_downloaded_once() {
        let w = world();
        let plaintext = b"synthetic image ".repeat(64);
        sealed_image(&w, 1, &plaintext, 7, 7).await;

        let first = fetch(&w, 1, MediaVariant::Full).await.unwrap();
        assert_eq!(std::fs::read(&first.path).unwrap(), plaintext);
        assert!(first.path.is_absolute());
        assert!(first.path.starts_with(w.root.join("media")));
        assert_eq!(first.path.extension().unwrap(), "png");
        let downloads = w.obs.take_downloads();
        assert_eq!(downloads.len(), 1);
        assert!(downloads[0].talk_meta.is_some());

        assert_eq!(fetch(&w, 1, MediaVariant::Full).await.unwrap(), first);
        assert!(w.obs.take_downloads().is_empty());
    }

    #[tokio::test]
    async fn media_that_does_not_verify_writes_nothing() {
        let w = world();
        sealed_image(&w, 1, b"synthetic image", 7, 8).await;

        assert_eq!(
            fetch(&w, 1, MediaVariant::Full).await,
            Err(AppError::Internal("media did not verify".into()))
        );
        assert!(!w.root.join("media").exists());
        assert_eq!(w.store.attachment(id(1)).await.unwrap(), None);
        assert_eq!(w.store.cache_total().await.unwrap(), 0);
    }

    #[tokio::test]
    async fn wipe_deletes_the_cache_and_the_next_fetch_downloads_again() {
        let w = world();
        let url = Cdn::with_base(CDN_BASE).sticker("52002734", Some("h1"), StickerImage::Popup);
        w.cdn.insert_url(&url, &b"synthetic sticker"[..]);
        let request = MediaRequest {
            source: MediaSource::Sticker {
                sticker_id: "52002734".into(),
                hash: Some("h1".into()),
                image: StickerImage::Popup,
            },
            variant: MediaVariant::Full,
        };

        let first = w.service.fetch(request.clone()).await.unwrap();
        assert_eq!(std::fs::read(&first.path).unwrap(), b"synthetic sticker");
        assert_eq!(w.service.fetch(request.clone()).await.unwrap(), first);
        assert_eq!(w.cdn.take_cdn_requests(), std::slice::from_ref(&url));

        w.service.wipe().await.unwrap();
        assert!(!first.path.exists());
        assert_eq!(std::fs::read_dir(&w.root).unwrap().count(), 0);
        assert_eq!(w.service.fetch(request).await.unwrap(), first);
        assert_eq!(w.cdn.take_cdn_requests(), [url]);
    }
}
