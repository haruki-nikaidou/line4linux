//! OBS (object storage) media transport contract
//! (docs/src/prepare/line-protocol.md §7; contract: docs/src/architecture/transport.md).
//!
//! Bodies stream in both directions. E2EE media crypto is not done here: callers upload
//! ciphertext and decrypt what they download (docs/src/prepare/e2ee.md).

pub mod cdn;
pub mod fake;
mod https;

use std::fmt;
use std::io;
use std::pin::Pin;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use bytes::Bytes;
use futures::Stream;
use line_core::Redacted;
use serde::{Deserialize, Deserializer, Serialize};

pub use cdn::CdnClient;
pub use fake::FakeObs;
pub use https::{HttpObsClient, HttpObsClientBuilder, OBS_READ_TIMEOUT, ObsBuildError};

/// Default OBS host (docs/src/prepare/line-protocol.md §7.1).
pub const OBS_HOST: &str = "obs.line-apps.com";
/// `content-type` of uploads other than streamable video (docs/src/prepare/line-protocol.md §7.3).
pub const OCTET_STREAM: &str = "application/octet-stream";

/// An object on OBS: `/r/<service>/<sid>/<oid>` (docs/src/prepare/line-protocol.md §7.2).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ObjectPath {
    /// `talk` for 1:1 and group chats; `g2`, `myhome`, `album` are post-MVP.
    pub service: String,
    /// `m` for plain message media, `emi`/`emv`/`ema`/`emf` for E2EE image, video, audio,
    /// file, `p` for profile images.
    pub sid: String,
    /// Object id: a message id, a server-assigned OID, or a `reqid-<uuid>` /
    /// `<OID>__ud-preview` / `<OID>__ud-hash` upload name.
    pub oid: String,
}

impl ObjectPath {
    /// `/r/talk/<sid>/<oid>`.
    pub fn talk(sid: impl Into<String>, oid: impl Into<String>) -> Self {
        ObjectPath {
            service: "talk".to_owned(),
            sid: sid.into(),
            oid: oid.into(),
        }
    }

    /// Request path on [`OBS_HOST`], with an optional variant segment (`preview`,
    /// `object_info.obs`, a size such as `w800`).
    pub fn url_path(&self, variant: Option<&str>) -> String {
        match variant {
            Some(variant) => format!("/r/{}/{}/{}/{variant}", self.service, self.sid, self.oid),
            None => format!("/r/{}/{}/{}", self.service, self.sid, self.oid),
        }
    }
}

/// `type` in `X-Obs-Params` (docs/src/prepare/line-protocol.md §7.3). GIFs upload as
/// [`MediaType::Image`] with `cat: original`; E2EE uploads use [`MediaType::File`] (§7.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MediaType {
    /// `image`.
    Image,
    /// `video`.
    Video,
    /// `audio`.
    Audio,
    /// `file`.
    File,
}

impl MediaType {
    /// Wire value.
    pub const fn as_str(self) -> &'static str {
        match self {
            MediaType::Image => "image",
            MediaType::Video => "video",
            MediaType::Audio => "audio",
            MediaType::File => "file",
        }
    }
}

/// Where an upload goes (docs/src/prepare/line-protocol.md §7.3, §7.4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UploadTarget {
    /// A known object path: message-first plain media (`/r/talk/m/<messageId>`), E2EE media
    /// (`/r/talk/emi/reqid-<uuid>`) and its `__ud-preview` / `__ud-hash` companions.
    Object(ObjectPath),
    /// Upload-and-send to `/r/talk/m/reqseq`: OBS creates the message itself.
    Send {
        /// The persisted, never reused request sequence number (line-api.md §1.4).
        reqseq: i32,
        /// Chat mid of the recipient (`tomid`).
        to: String,
    },
}

impl UploadTarget {
    /// The object path the upload is posted to.
    pub fn path(&self) -> ObjectPath {
        match self {
            UploadTarget::Object(path) => path.clone(),
            UploadTarget::Send { .. } => ObjectPath::talk("m", "reqseq"),
        }
    }
}

/// One upload. The body itself is passed to [`ObsClient::upload`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadParams {
    /// Destination.
    pub target: UploadTarget,
    /// `type`.
    pub media_type: MediaType,
    /// `name`: the file name.
    pub name: String,
    /// `content-type` of the body: [`OCTET_STREAM`], or the real MIME type of a video so
    /// it can stream (§7.3).
    pub content_type: String,
    /// Exact body length in bytes. The HTTP client sends it as `Content-Length`; whether
    /// OBS accepts chunked uploads is unknown, so none is sent **[INFERENCE]**.
    pub len: u64,
    /// `cat`: `original` for images and GIFs.
    pub cat: Option<String>,
    /// `duration` in milliseconds for audio and video; LINE shows it verbatim.
    pub duration_ms: Option<u64>,
    /// `X-Talk-Meta`, e.g. for grouped images (§7.5).
    pub talk_meta: Option<TalkMeta>,
}

#[derive(Serialize)]
struct ObsParamsJson<'a> {
    #[serde(rename = "type")]
    media_type: &'static str,
    ver: &'static str,
    name: &'a str,
    oid: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    tomid: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reqseq: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cat: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    duration: Option<String>,
}

impl UploadParams {
    /// The `X-Obs-Params` value: base64 of the JSON parameters, `ver` `2.0`, every value a
    /// string, keys in linejs order (docs/src/prepare/line-protocol.md §7.3).
    pub fn x_obs_params(&self) -> String {
        let (oid, tomid, reqseq) = match &self.target {
            UploadTarget::Object(path) => (path.oid.as_str(), None, None),
            UploadTarget::Send { reqseq, to } => {
                ("reqseq", Some(to.as_str()), Some(reqseq.to_string()))
            }
        };
        let json = ObsParamsJson {
            media_type: self.media_type.as_str(),
            ver: "2.0",
            name: &self.name,
            oid,
            tomid,
            reqseq,
            cat: self.cat.as_deref(),
            duration: self.duration_ms.map(|ms| ms.to_string()),
        };
        let json = serde_json::to_vec(&json).expect("serializing string fields cannot fail");
        STANDARD.encode(json)
    }
}

/// An `X-Talk-Meta` header value: base64 JSON (docs/src/prepare/line-protocol.md §7.4, §7.5).
#[derive(Clone, PartialEq, Eq)]
pub struct TalkMeta(String);

impl TalkMeta {
    /// A value built elsewhere (grouped-image or profile metadata, §7.5).
    pub fn from_header_value(value: String) -> Self {
        TalkMeta(value)
    }

    /// The metadata an E2EE media download sends:
    /// `base64(JSON{"message": base64(TBinary {4: id, 27: reactions = []})})` (§7.4).
    pub fn for_e2ee_download(message_id: &str) -> Self {
        let id_len = i32::try_from(message_id.len()).expect("message id fits in an i32");
        let mut message = Vec::with_capacity(message_id.len() + 15);
        message.extend_from_slice(&[0x0b, 0x00, 0x04]);
        message.extend_from_slice(&id_len.to_be_bytes());
        message.extend_from_slice(message_id.as_bytes());
        message.extend_from_slice(&[0x0f, 0x00, 0x1b, 0x0c, 0x00, 0x00, 0x00, 0x00, 0x00]);
        let json = serde_json::json!({ "message": STANDARD.encode(message) });
        TalkMeta(STANDARD.encode(json.to_string()))
    }

    /// The metadata of one upload of a grouped image (album) message:
    /// `base64(JSON{"message": base64(TBinary Message {18: contentMetadata = {GID, GSEQ,
    /// GTOTAL}})})`, the bytes `0d 00 12 0b 0b <i32 n> (k v)* 00` (§7.5). The first upload
    /// sends `gid` `"0"`; its [`UploadResult::gid`] is the group id of the rest. `seq` counts
    /// from 1.
    pub fn for_grouped_image(gid: &str, seq: u32, total: u32) -> Self {
        let message = crate::idl::Message {
            content_metadata: Some(std::collections::BTreeMap::from([
                ("GID".to_owned(), gid.to_owned()),
                ("GSEQ".to_owned(), seq.to_string()),
                ("GTOTAL".to_owned(), total.to_string()),
            ])),
            ..Default::default()
        };
        let bytes = crate::thrift::encode_value(crate::thrift::Proto::Binary, &message);
        let json = serde_json::json!({ "message": STANDARD.encode(bytes) });
        TalkMeta(STANDARD.encode(json.to_string()))
    }

    /// The header value.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for TalkMeta {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // It names a message; keep it out of logs like other message data.
        f.write_str("TalkMeta(<redacted>)")
    }
}

/// What OBS answered to an upload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadResult {
    /// `x-obs-oid`: the object id OBS stored the body under.
    pub oid: String,
    /// `x-obs-hash`, when OBS sent one (linejs treats it as optional).
    pub hash: Option<String>,
    /// `201 Created` (new object) rather than `200` (deduplicated, §7.3).
    pub created: bool,
    /// `x-line-message-gid`: the group id OBS assigned to a grouped-image upload sent with
    /// `GID` `"0"` ([`TalkMeta::for_grouped_image`], §7.5).
    pub gid: Option<String>,
}

/// One download: `GET /r/<service>/<sid>/<oid>[/<variant>]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadRequest {
    /// The object.
    pub path: ObjectPath,
    /// `preview`, a size such as `w800`, or `None` for the original.
    pub variant: Option<String>,
    /// `X-Talk-Meta`: required for E2EE media ([`TalkMeta::for_e2ee_download`]), not
    /// needed for plain media (§7.4).
    pub talk_meta: Option<TalkMeta>,
}

/// A response body arriving in chunks.
pub type ByteStream = Pin<Box<dyn Stream<Item = Result<Bytes, ObsError>> + Send>>;

/// A successful download whose body has not been read yet.
pub struct ObsDownload {
    /// `content-type` of the object.
    pub content_type: Option<String>,
    /// `content-length`, when sent.
    pub len: Option<u64>,
    /// The body.
    pub body: ByteStream,
}

impl fmt::Debug for ObsDownload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ObsDownload")
            .field("content_type", &self.content_type)
            .field("len", &self.len)
            .finish_non_exhaustive()
    }
}

/// `object_info.obs` metadata (docs/src/prepare/line-protocol.md §7.6). Every field is
/// optional: only the shape linejs declares is known.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ObjectInfo {
    /// Object status string.
    pub status: Option<String>,
    /// File name.
    pub name: Option<String>,
    /// MIME type.
    pub mime: Option<String>,
    /// Media type (`image`, `video`, …).
    #[serde(rename = "type")]
    pub media_type: Option<String>,
    /// Object hash.
    pub hash: Option<String>,
    /// Size in bytes; OBS sends a number or a decimal string.
    #[serde(default, deserialize_with = "number_or_string")]
    pub size: Option<u64>,
    /// Creation time, Unix milliseconds.
    pub ctime_millis: Option<i64>,
    /// Image dimensions.
    pub image_details: Option<ImageDetails>,
    /// Video details.
    pub video_mp4_details: Option<PlaybackDetails>,
    /// Audio details.
    pub audio_m4a_details: Option<PlaybackDetails>,
    /// Service (`talk`, …).
    pub svc: Option<String>,
    /// Sid.
    pub sid: Option<String>,
    /// Object id.
    pub oid: Option<String>,
}

/// `imageDetails` of [`ObjectInfo`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ImageDetails {
    /// Pixels.
    pub width: Option<u32>,
    /// Pixels.
    pub height: Option<u32>,
    /// Image format.
    pub format: Option<String>,
}

/// `videoMp4Details` / `audioM4aDetails` of [`ObjectInfo`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaybackDetails {
    /// Duration in milliseconds.
    pub duration_millis: Option<u64>,
    /// Pixels (video only).
    pub width: Option<u32>,
    /// Pixels (video only).
    pub height: Option<u32>,
}

fn number_or_string<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<u64>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Raw {
        Number(u64),
        Text(String),
    }
    match Option::<Raw>::deserialize(deserializer)? {
        None => Ok(None),
        Some(Raw::Number(n)) => Ok(Some(n)),
        Some(Raw::Text(s)) => s.trim().parse().map(Some).map_err(serde::de::Error::custom),
    }
}

/// Why an OBS request failed. Messages never contain URLs, tokens or bodies: OBS error
/// bodies can embed signed URLs (docs/src/prepare/line-protocol.md §7.6).
#[derive(Debug, thiserror::Error)]
pub enum ObsError {
    /// OBS answered with a non-success status; `404` means missing or expired (§7.6).
    #[error("OBS answered with status {status}")]
    Status {
        /// The HTTP status.
        status: u16,
    },
    /// No complete response in time.
    #[error("OBS request timed out")]
    Timeout,
    /// DNS, TCP, TLS or HTTP failure.
    #[error("OBS connection failed: {0}")]
    Connection(String),
    /// A response without `x-obs-oid`, or `object_info.obs` that is not the expected JSON.
    #[error("unparsable OBS response: {0}")]
    Unparsable(String),
    /// The upload body stream failed.
    #[error("reading the upload body failed")]
    Body(#[source] io::Error),
    /// The upload body was not [`UploadParams::len`] bytes long.
    #[error("upload body has {actual} bytes, {declared} declared")]
    BodyLength {
        /// [`UploadParams::len`].
        declared: u64,
        /// Bytes the stream produced.
        actual: u64,
    },
}

/// Uploads and downloads OBS objects.
///
/// Contract for implementations:
/// - send the identity headers from [`crate::identity::render_headers`] with
///   [`crate::identity::RequestKind::Obs`] and `access` as `x-line-access`, plus
///   `content-type` and `x-obs-params` ([`UploadParams::x_obs_params`]) on uploads and
///   `x-talk-meta` when given (§7.1, §7.3);
/// - treat `200` and `201` as success, every other status as [`ObsError::Status`];
/// - stream bodies without buffering whole files;
/// - never log tokens, URLs with tokens, or bodies.
pub trait ObsClient: Send + Sync {
    /// `POST` `body` (exactly `params.len` bytes) to `params.target`.
    fn upload<S>(
        &self,
        access: Redacted<String>,
        params: UploadParams,
        body: S,
    ) -> impl Future<Output = Result<UploadResult, ObsError>> + Send
    where
        S: Stream<Item = io::Result<Bytes>> + Send + 'static;

    /// `GET` an object; the body streams from the returned [`ObsDownload`].
    fn download(
        &self,
        access: Redacted<String>,
        request: DownloadRequest,
    ) -> impl Future<Output = Result<ObsDownload, ObsError>> + Send;

    /// `GET .../object_info.obs` of an object.
    fn object_info(
        &self,
        access: Redacted<String>,
        path: ObjectPath,
    ) -> impl Future<Output = Result<ObjectInfo, ObsError>> + Send;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode_json(value: &str) -> serde_json::Value {
        serde_json::from_slice(&STANDARD.decode(value).unwrap()).unwrap()
    }

    #[test]
    fn upload_and_send_params() {
        let params = UploadParams {
            target: UploadTarget::Send {
                reqseq: 7,
                to: "u0123456789abcdef0123456789abcdef".to_owned(),
            },
            media_type: MediaType::Image,
            name: "synthetic.jpg".to_owned(),
            content_type: OCTET_STREAM.to_owned(),
            len: 3,
            cat: Some("original".to_owned()),
            duration_ms: None,
            talk_meta: None,
        };
        assert_eq!(params.target.path().url_path(None), "/r/talk/m/reqseq");
        let raw = String::from_utf8(STANDARD.decode(params.x_obs_params()).unwrap()).unwrap();
        assert_eq!(
            raw,
            r#"{"type":"image","ver":"2.0","name":"synthetic.jpg","oid":"reqseq","tomid":"u0123456789abcdef0123456789abcdef","reqseq":"7","cat":"original"}"#
        );
    }

    #[test]
    fn known_object_params_carry_duration() {
        let params = UploadParams {
            target: UploadTarget::Object(ObjectPath::talk("m", "100000000000000001")),
            media_type: MediaType::Audio,
            name: "synthetic.m4a".to_owned(),
            content_type: OCTET_STREAM.to_owned(),
            len: 3,
            cat: None,
            duration_ms: Some(1500),
            talk_meta: None,
        };
        assert_eq!(
            decode_json(&params.x_obs_params()),
            serde_json::json!({
                "type": "audio", "ver": "2.0", "name": "synthetic.m4a",
                "oid": "100000000000000001", "duration": "1500"
            })
        );
    }

    #[test]
    fn e2ee_download_meta_matches_the_documented_bytes() {
        let meta = TalkMeta::for_e2ee_download("123");
        let json = decode_json(meta.as_str());
        let message = STANDARD.decode(json["message"].as_str().unwrap()).unwrap();
        assert_eq!(
            message,
            [
                0x0b, 0x00, 0x04, 0x00, 0x00, 0x00, 0x03, b'1', b'2', b'3', 0x0f, 0x00, 0x1b, 0x0c,
                0x00, 0x00, 0x00, 0x00, 0x00
            ]
        );
        assert_eq!(format!("{meta:?}"), "TalkMeta(<redacted>)");
    }

    #[test]
    fn grouped_image_meta_matches_the_documented_layout() {
        let meta = TalkMeta::for_grouped_image("0", 1, 2);
        let json = decode_json(meta.as_str());
        let message = STANDARD.decode(json["message"].as_str().unwrap()).unwrap();
        let mut expected = vec![0x0d, 0x00, 0x12, 0x0b, 0x0b, 0x00, 0x00, 0x00, 0x03];
        for (key, value) in [("GID", "0"), ("GSEQ", "1"), ("GTOTAL", "2")] {
            for text in [key, value] {
                expected.extend_from_slice(&(text.len() as i32).to_be_bytes());
                expected.extend_from_slice(text.as_bytes());
            }
        }
        expected.push(0x00);
        assert_eq!(message, expected);
    }

    #[test]
    fn object_info_accepts_string_sizes() {
        let info: ObjectInfo = serde_json::from_str(
            r#"{"status":"normal","type":"image","size":"2048","ctimeMillis":1,
                "imageDetails":{"width":4,"height":3,"format":"jpeg","signature":"x"},
                "oid":"synthetic-oid","unknown":true}"#,
        )
        .unwrap();
        assert_eq!(info.size, Some(2048));
        assert_eq!(info.image_details.unwrap().width, Some(4));
        let numeric: ObjectInfo = serde_json::from_str(r#"{"size":10}"#).unwrap();
        assert_eq!(numeric.size, Some(10));
        assert_eq!(
            serde_json::from_str::<ObjectInfo>("{}").unwrap(),
            ObjectInfo::default()
        );
    }
}
