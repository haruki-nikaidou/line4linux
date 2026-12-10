//! The upload side of [`MediaSend`](crate::send::MediaSend): sealed uploads with their
//! sidecars (`e2ee.md` §10.3, `line-protocol.md` §7.4) and the message-first plain flow
//! (`line-protocol.md` §7.3).

use std::io;
use std::path::Path;

use bytes::Bytes;
use futures::stream;
use line_api::{ApiError, MediaError, ObsTokenSource, TalkApi};
use line_core::objects::content::keys;
use line_core::{ContentMetadata, MessageId, OutgoingContent, SendFailure};
use line_protocol::e2ee::{
    E2eeError, MEDIA_TAG_LEN, TagMode, generate_key_material, media_encrypt,
};
use line_protocol::obs::{
    CdnClient, MediaType, OCTET_STREAM, ObjectPath, ObsClient, UploadParams, UploadResult,
    UploadTarget,
};
use serde::Serialize;
use tokio::io::AsyncReadExt as _;
use tracing::{debug, warn};
use uuid::Uuid;

use super::{MAX_UPLOAD_BYTES, MediaService, PLAIN_SID, default_extension, extension};
use crate::send::SealedUpload;
use crate::store::{AttachmentKind, Store};

/// `MEDIA_CONTENT_INFO` of a sealed image (`e2ee.md` §10.3).
const MEDIA_CONTENT_INFO: &str = "MEDIA_CONTENT_INFO";
/// `e2eeMark` of a sealed video (`e2ee.md` §10.3).
const E2EE_MARK: &str = "e2eeMark";
/// The MIME type a sealed video is uploaded with when its extension names none.
const VIDEO_MP4: &str = "video/mp4";

/// `MEDIA_CONTENT_INFO`, keys in linejs order.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ContentInfo<'a> {
    category: &'static str,
    file_size: usize,
    extension: &'a str,
    animated: bool,
}

impl<A, O, S, C> MediaService<A, O, S, C>
where
    A: TalkApi + ObsTokenSource + Clone,
    O: ObsClient,
    S: Store,
    C: CdnClient,
{
    /// Encrypts the file with fresh key material and uploads it to `talk/<sid>/reqid-<uuid>`,
    /// then the image's `__ud-preview` (the same blob: no thumbnail is generated) or the
    /// video's `__ud-hash`; both must answer the main OID.
    pub(super) async fn sealed_upload(
        &self,
        content: &OutgoingContent,
    ) -> Result<SealedUpload, SendFailure> {
        let (kind, path) = local_media(content).ok_or(SendFailure::MediaUnreadable)?;
        let data = read_file(path).await?;
        let name = file_name(path, kind);
        let ext = extension(&name);
        let gif = kind == AttachmentKind::Image && ext.as_deref() == Some("gif");
        let key_material = generate_key_material().map_err(crypto_failure)?;
        let mode = if kind == AttachmentKind::Video {
            TagMode::Chunked
        } else {
            TagMode::Whole
        };
        let encrypted = media_encrypt(&key_material, &data, mode).map_err(crypto_failure)?;
        drop(data);
        let blob = Bytes::from(encrypted.blob);
        let blob_len = blob.len();
        let sid = sealed_sid(kind);
        let params = |oid: String, name: String, content_type: &str, len: usize| UploadParams {
            target: UploadTarget::Object(ObjectPath::talk(sid, oid)),
            media_type: MediaType::File,
            name,
            content_type: content_type.to_owned(),
            len: len as u64,
            cat: gif.then(|| "original".to_owned()),
            duration_ms: None,
            talk_meta: None,
        };

        // A video keeps its MIME type, so LINE clients can stream it (`line-protocol.md` §7.3).
        let main_type = match kind {
            AttachmentKind::Video => mime_type(ext.as_deref()).unwrap_or(VIDEO_MP4),
            _ => OCTET_STREAM,
        };
        let reqid = format!("reqid-{}", Uuid::new_v4());
        let oid = self
            .upload(
                params(reqid, name.clone(), main_type, blob_len),
                blob.clone(),
            )
            .await?
            .oid;
        let sidecar = match (kind, encrypted.hash_list) {
            (AttachmentKind::Image, _) => Some(("__ud-preview", name.clone(), blob)),
            (AttachmentKind::Video, Some(list)) if !list.is_empty() => {
                Some(("__ud-hash", "hash".to_owned(), Bytes::from(list)))
            }
            _ => None,
        };
        if let Some((suffix, sidecar_name, body)) = sidecar {
            let len = body.len();
            let sidecar = params(format!("{oid}{suffix}"), sidecar_name, OCTET_STREAM, len);
            if self.upload(sidecar, body).await?.oid != oid {
                warn!("OBS answered a media sidecar with another object id");
                return Err(SendFailure::Network);
            }
        }

        // A video reports its ciphertext without the tag, other media the whole blob
        // (`e2ee.md` §10.3).
        let file_size = match kind {
            AttachmentKind::Video => blob_len - MEDIA_TAG_LEN,
            _ => blob_len,
        };
        let mut metadata = ContentMetadata::new();
        metadata.insert(keys::SID, sid);
        metadata.insert(keys::OID, oid);
        metadata.insert(keys::FILE_SIZE, file_size.to_string());
        match kind {
            AttachmentKind::Image => {
                let info = ContentInfo {
                    category: "original",
                    file_size,
                    extension: ext.as_deref().unwrap_or(default_extension(kind)),
                    animated: gif,
                };
                let info = serde_json::to_string(&info).expect("serializing plain fields");
                metadata.insert(MEDIA_CONTENT_INFO, info);
            }
            AttachmentKind::Video => metadata.insert(E2EE_MARK, "2"),
            AttachmentKind::Audio | AttachmentKind::File => {}
        }
        Ok(SealedUpload {
            content_type: kind.content_type(),
            metadata,
            key_material,
            file_name: Some(name),
        })
    }

    /// Uploads the file to `talk/m/<message>` after `sendMessage` returned it.
    pub(super) async fn plain_upload(
        &self,
        message: MessageId,
        content: &OutgoingContent,
    ) -> Result<(), SendFailure> {
        let (kind, path) = local_media(content).ok_or(SendFailure::MediaUnreadable)?;
        let data = Bytes::from(read_file(path).await?);
        let name = file_name(path, kind);
        let content_type = mime_type(extension(&name).as_deref()).unwrap_or(OCTET_STREAM);
        let params = UploadParams {
            target: UploadTarget::Object(ObjectPath::talk(PLAIN_SID, message.to_string())),
            media_type: obs_media_type(kind),
            name,
            content_type: content_type.to_owned(),
            len: data.len() as u64,
            cat: (kind == AttachmentKind::Image).then(|| "original".to_owned()),
            duration_ms: None,
            talk_meta: None,
        };
        self.upload(params, data).await.map(drop)
    }

    /// One upload after a limiter token.
    async fn upload(&self, params: UploadParams, body: Bytes) -> Result<UploadResult, SendFailure> {
        self.inner
            .limiter
            .acquire()
            .await
            .map_err(|_| SendFailure::RateLimited)?;
        self.inner
            .obs
            .upload(params, || stream::iter([Ok::<_, io::Error>(body.clone())]))
            .await
            .map_err(|error| match error {
                MediaError::Api(ApiError::RateLimited(_)) => SendFailure::RateLimited,
                MediaError::Api(_) | MediaError::Obs(_) => SendFailure::Network,
            })
    }
}

/// The plain flow's `contentMetadata`: `FILE_SIZE`, plus `FILE_NAME` for files.
pub(super) async fn plain_metadata(
    content: &OutgoingContent,
) -> Result<ContentMetadata, SendFailure> {
    let (kind, path) = local_media(content).ok_or(SendFailure::MediaUnreadable)?;
    let meta = tokio::fs::metadata(path).await.map_err(unreadable)?;
    if !meta.is_file() || meta.len() > MAX_UPLOAD_BYTES {
        return Err(SendFailure::MediaUnreadable);
    }
    let mut metadata = ContentMetadata::new();
    metadata.insert(keys::FILE_SIZE, meta.len().to_string());
    if kind == AttachmentKind::File {
        metadata.insert(keys::FILE_NAME, file_name(path, kind));
    }
    Ok(metadata)
}

/// The kind and local file of media content; `None` for content without a file.
fn local_media(content: &OutgoingContent) -> Option<(AttachmentKind, &Path)> {
    match content {
        OutgoingContent::Image { path } => Some((AttachmentKind::Image, path)),
        OutgoingContent::Video { path } => Some((AttachmentKind::Video, path)),
        OutgoingContent::Audio { path } => Some((AttachmentKind::Audio, path)),
        OutgoingContent::File { path } => Some((AttachmentKind::File, path)),
        OutgoingContent::Text { .. }
        | OutgoingContent::Sticker(_)
        | OutgoingContent::Location(_) => None,
    }
}

/// The file, at most [`MAX_UPLOAD_BYTES`].
async fn read_file(path: &Path) -> Result<Vec<u8>, SendFailure> {
    let file = tokio::fs::File::open(path).await.map_err(unreadable)?;
    let mut data = Vec::new();
    file.take(MAX_UPLOAD_BYTES + 1)
        .read_to_end(&mut data)
        .await
        .map_err(unreadable)?;
    if data.len() as u64 > MAX_UPLOAD_BYTES {
        return Err(SendFailure::MediaUnreadable);
    }
    Ok(data)
}

/// The name the file is sent under.
fn file_name(path: &Path, kind: AttachmentKind) -> String {
    path.file_name().map_or_else(
        || format!("line.{}", default_extension(kind)),
        |name| name.to_string_lossy().into_owned(),
    )
}

fn unreadable(err: io::Error) -> SendFailure {
    // The path stays out of the log: file names can be personal.
    debug!(error.kind = ?err.kind(), "a media file to send cannot be read");
    SendFailure::MediaUnreadable
}

fn crypto_failure(err: E2eeError) -> SendFailure {
    warn!(error = %err, "media encryption failed");
    SendFailure::Network
}

/// OBS sid of sealed media of `kind` (`line-protocol.md` §7.2).
fn sealed_sid(kind: AttachmentKind) -> &'static str {
    match kind {
        AttachmentKind::Image => "emi",
        AttachmentKind::Video => "emv",
        AttachmentKind::Audio => "ema",
        AttachmentKind::File => "emf",
    }
}

/// `type` of a plain upload of `kind`.
fn obs_media_type(kind: AttachmentKind) -> MediaType {
    match kind {
        AttachmentKind::Image => MediaType::Image,
        AttachmentKind::Video => MediaType::Video,
        AttachmentKind::Audio => MediaType::Audio,
        AttachmentKind::File => MediaType::File,
    }
}

/// The MIME type of a file extension, for the formats LINE clients send.
fn mime_type(ext: Option<&str>) -> Option<&'static str> {
    match ext? {
        "jpg" | "jpeg" => Some("image/jpeg"),
        "png" => Some("image/png"),
        "gif" => Some("image/gif"),
        "mp4" => Some(VIDEO_MP4),
        "m4a" => Some("audio/mp4"),
        _ => None,
    }
}
