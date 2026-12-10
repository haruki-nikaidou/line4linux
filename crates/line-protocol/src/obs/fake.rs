//! In-memory [`ObsClient`] and [`CdnClient`] for tests and the demo daemon.

use std::collections::{HashMap, VecDeque};
use std::io;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use bytes::{Bytes, BytesMut};
use futures::{Stream, StreamExt, stream};
use line_core::Redacted;

use super::cdn::CdnClient;
use super::{
    DownloadRequest, MediaType, ObjectInfo, ObjectPath, ObsClient, ObsDownload, ObsError,
    UploadParams, UploadResult, UploadTarget,
};

/// Stores objects in memory, keyed by their OBS path, and CDN objects keyed by URL. Clones
/// share the state.
///
/// - Uploads to `reqseq` ([`UploadTarget::Send`]) and to `reqid-…` oids get a fresh
///   synthetic OID, as OBS assigns one (docs/src/prepare/line-protocol.md §7.3, §7.4);
///   other uploads keep their oid, except that a `<OID>__ud-preview` / `<OID>__ud-hash`
///   companion answers `<OID>`, as OBS does (§7.4). Re-uploading identical bytes answers
///   "not created".
/// - The hash is a fake digest of the bytes, not LINE's algorithm.
/// - Downloads stream in [`FakeObs::CHUNK_SIZE`] pieces; a missing object is `404`.
/// - CDN `get`s answer what [`FakeObs::insert_url`] stored, else `404`.
/// - [`FakeObs::fail_next`] queues errors that the next operations return instead.
#[derive(Clone, Default)]
pub struct FakeObs {
    state: Arc<Mutex<State>>,
}

#[derive(Default)]
struct State {
    objects: HashMap<String, Stored>,
    cdn: HashMap<String, Bytes>,
    next_oid: u64,
    failures: VecDeque<ObsError>,
    uploads: Vec<UploadParams>,
    downloads: Vec<DownloadRequest>,
    cdn_requests: Vec<String>,
}

struct Stored {
    data: Bytes,
    content_type: String,
    name: Option<String>,
    media_type: Option<MediaType>,
    hash: String,
}

impl FakeObs {
    /// Size of the chunks a download streams.
    pub const CHUNK_SIZE: usize = 64 * 1024;

    /// An empty store.
    pub fn new() -> Self {
        FakeObs::default()
    }

    /// Seeds an object, e.g. media a synthetic message refers to.
    pub fn insert(
        &self,
        path: &ObjectPath,
        variant: Option<&str>,
        content_type: &str,
        data: impl Into<Bytes>,
    ) {
        let data = data.into();
        let stored = Stored {
            hash: fake_hash(&data),
            data,
            content_type: content_type.to_owned(),
            name: None,
            media_type: None,
        };
        self.lock().objects.insert(path.url_path(variant), stored);
    }

    /// The stored bytes of an object.
    pub fn object(&self, path: &ObjectPath, variant: Option<&str>) -> Option<Bytes> {
        self.lock()
            .objects
            .get(&path.url_path(variant))
            .map(|stored| stored.data.clone())
    }

    /// Seeds a public CDN object at `url`.
    pub fn insert_url(&self, url: &str, data: impl Into<Bytes>) {
        self.lock().cdn.insert(url.to_owned(), data.into());
    }

    /// Makes the next operation (of any kind) fail with `error`.
    pub fn fail_next(&self, error: ObsError) {
        self.lock().failures.push_back(error);
    }

    /// Parameters of every upload received since the last call, oldest first.
    pub fn take_uploads(&self) -> Vec<UploadParams> {
        std::mem::take(&mut self.lock().uploads)
    }

    /// Every download request received since the last call, oldest first.
    pub fn take_downloads(&self) -> Vec<DownloadRequest> {
        std::mem::take(&mut self.lock().downloads)
    }

    /// Every CDN URL requested since the last call, oldest first.
    pub fn take_cdn_requests(&self) -> Vec<String> {
        std::mem::take(&mut self.lock().cdn_requests)
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        // Every update is a single step, so a panicking test leaves the state consistent.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl ObsClient for FakeObs {
    async fn upload<S>(
        &self,
        _access: Redacted<String>,
        params: UploadParams,
        body: S,
    ) -> Result<UploadResult, ObsError>
    where
        S: Stream<Item = io::Result<Bytes>> + Send + 'static,
    {
        {
            let mut state = self.lock();
            state.uploads.push(params.clone());
            if let Some(error) = state.failures.pop_front() {
                return Err(error);
            }
        }

        let mut body = std::pin::pin!(body);
        let mut data = BytesMut::with_capacity(usize::try_from(params.len).unwrap_or(0));
        while let Some(chunk) = body.next().await {
            data.extend_from_slice(&chunk.map_err(ObsError::Body)?);
        }
        let data = data.freeze();
        let actual = data.len() as u64;
        if actual != params.len {
            return Err(ObsError::BodyLength {
                declared: params.len,
                actual,
            });
        }

        let mut state = self.lock();
        let mut path = params.target.path();
        let server_assigned = match &params.target {
            UploadTarget::Send { .. } => true,
            UploadTarget::Object(path) => path.oid.starts_with("reqid-"),
        };
        if server_assigned {
            state.next_oid += 1;
            path.oid = format!("{:032x}", state.next_oid);
        }
        let hash = fake_hash(&data);
        let key = path.url_path(None);
        let created = state.objects.get(&key).is_none_or(|old| old.data != data);
        state.objects.insert(
            key,
            Stored {
                data,
                content_type: params.content_type,
                name: Some(params.name),
                media_type: Some(params.media_type),
                hash: hash.clone(),
            },
        );
        // A companion answers the object it belongs to (§7.4).
        let answered = ["__ud-preview", "__ud-hash"]
            .iter()
            .find_map(|suffix| path.oid.strip_suffix(suffix))
            .map(str::to_owned);
        Ok(UploadResult {
            oid: answered.unwrap_or(path.oid),
            hash: Some(hash),
            created,
            gid: None,
        })
    }

    async fn download(
        &self,
        _access: Redacted<String>,
        request: DownloadRequest,
    ) -> Result<ObsDownload, ObsError> {
        let mut state = self.lock();
        let key = request.path.url_path(request.variant.as_deref());
        state.downloads.push(request);
        if let Some(error) = state.failures.pop_front() {
            return Err(error);
        }
        let stored = state
            .objects
            .get(&key)
            .ok_or(ObsError::Status { status: 404 })?;
        let data = stored.data.clone();
        let chunks: Vec<Result<Bytes, ObsError>> = (0..data.len())
            .step_by(Self::CHUNK_SIZE)
            .map(|start| Ok(data.slice(start..data.len().min(start + Self::CHUNK_SIZE))))
            .collect();
        Ok(ObsDownload {
            content_type: Some(stored.content_type.clone()),
            len: Some(data.len() as u64),
            body: Box::pin(stream::iter(chunks)),
        })
    }

    async fn object_info(
        &self,
        _access: Redacted<String>,
        path: ObjectPath,
    ) -> Result<ObjectInfo, ObsError> {
        let mut state = self.lock();
        if let Some(error) = state.failures.pop_front() {
            return Err(error);
        }
        let stored = state
            .objects
            .get(&path.url_path(None))
            .ok_or(ObsError::Status { status: 404 })?;
        Ok(ObjectInfo {
            name: stored.name.clone(),
            mime: Some(stored.content_type.clone()),
            media_type: stored.media_type.map(|t| t.as_str().to_owned()),
            hash: Some(stored.hash.clone()),
            size: Some(stored.data.len() as u64),
            svc: Some(path.service),
            sid: Some(path.sid),
            oid: Some(path.oid),
            ..ObjectInfo::default()
        })
    }
}

impl CdnClient for FakeObs {
    async fn get(&self, url: &str) -> Result<Bytes, ObsError> {
        let mut state = self.lock();
        state.cdn_requests.push(url.to_owned());
        if let Some(error) = state.failures.pop_front() {
            return Err(error);
        }
        state
            .cdn
            .get(url)
            .cloned()
            .ok_or(ObsError::Status { status: 404 })
    }
}

/// 64-bit FNV-1a, hex: deterministic and dependency-free; only the fake uses it.
fn fake_hash(data: &[u8]) -> String {
    let hash = data.iter().fold(0xcbf2_9ce4_8422_2325_u64, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    });
    format!("{hash:016x}")
}

#[cfg(test)]
mod tests {
    use super::super::{OCTET_STREAM, TalkMeta};
    use super::*;

    fn token() -> Redacted<String> {
        Redacted::new("synthetic-access".to_owned())
    }

    fn body(parts: &[&'static [u8]]) -> impl Stream<Item = io::Result<Bytes>> + Send + 'static {
        stream::iter(
            parts
                .iter()
                .map(|part| Ok(Bytes::from_static(part)))
                .collect::<Vec<_>>(),
        )
    }

    fn params(target: UploadTarget, len: u64) -> UploadParams {
        UploadParams {
            target,
            media_type: MediaType::File,
            name: "synthetic.bin".to_owned(),
            content_type: OCTET_STREAM.to_owned(),
            len,
            cat: None,
            duration_ms: None,
            talk_meta: None,
        }
    }

    async fn read_all(download: ObsDownload) -> Vec<u8> {
        let mut out = Vec::new();
        let mut body = download.body;
        while let Some(chunk) = body.next().await {
            out.extend_from_slice(&chunk.unwrap());
        }
        out
    }

    #[tokio::test]
    async fn upload_then_download_and_object_info() {
        let obs = FakeObs::new();
        let target = UploadTarget::Object(ObjectPath::talk("emi", "reqid-synthetic"));
        let uploaded = obs
            .upload(token(), params(target, 6), body(&[b"cip", b"her"]))
            .await
            .unwrap();
        assert!(uploaded.created);
        assert_ne!(uploaded.oid, "reqid-synthetic");

        let path = ObjectPath::talk("emi", uploaded.oid.clone());
        let preview = UploadTarget::Object(ObjectPath::talk(
            "emi",
            format!("{}__ud-preview", uploaded.oid),
        ));
        let preview_oid = obs
            .upload(token(), params(preview, 2), body(&[b"pv"]))
            .await
            .unwrap()
            .oid;
        assert_eq!(preview_oid, uploaded.oid);

        let download = obs
            .download(
                token(),
                DownloadRequest {
                    path: path.clone(),
                    variant: None,
                    talk_meta: Some(TalkMeta::for_e2ee_download("100000000000000001")),
                },
            )
            .await
            .unwrap();
        assert_eq!(download.len, Some(6));
        assert_eq!(read_all(download).await, b"cipher");
        let recorded = obs.take_downloads();
        assert_eq!(
            recorded[0].talk_meta,
            Some(TalkMeta::for_e2ee_download("100000000000000001"))
        );

        let info = obs.object_info(token(), path).await.unwrap();
        assert_eq!(info.size, Some(6));
        assert_eq!(info.hash, uploaded.hash);
        assert_eq!(info.media_type.as_deref(), Some("file"));
        assert_eq!(obs.take_uploads().len(), 2);
    }

    #[tokio::test]
    async fn identical_reupload_is_not_created() {
        let obs = FakeObs::new();
        let target = UploadTarget::Object(ObjectPath::talk("m", "100000000000000002"));
        let first = obs
            .upload(token(), params(target.clone(), 3), body(&[b"abc"]))
            .await
            .unwrap();
        let second = obs
            .upload(token(), params(target, 3), body(&[b"abc"]))
            .await
            .unwrap();
        assert!(first.created);
        assert!(!second.created);
        assert_eq!(first.oid, "100000000000000002");
        assert_eq!(
            first,
            UploadResult {
                created: true,
                ..second
            }
        );
    }

    #[tokio::test]
    async fn downloads_stream_in_chunks() {
        let obs = FakeObs::new();
        let path = ObjectPath::talk("m", "100000000000000003");
        let data = vec![7_u8; FakeObs::CHUNK_SIZE * 2 + 1];
        obs.insert(&path, Some("preview"), "image/jpeg", data.clone());
        let request = DownloadRequest {
            path,
            variant: Some("preview".to_owned()),
            talk_meta: None,
        };
        let download = obs.download(token(), request).await.unwrap();
        assert_eq!(download.content_type.as_deref(), Some("image/jpeg"));
        let sizes: Vec<usize> = download.body.map(|c| c.unwrap().len()).collect().await;
        assert_eq!(sizes, [FakeObs::CHUNK_SIZE, FakeObs::CHUNK_SIZE, 1]);
    }

    #[tokio::test]
    async fn errors_missing_objects_and_wrong_lengths() {
        let obs = FakeObs::new();
        let missing = DownloadRequest {
            path: ObjectPath::talk("m", "100000000000000004"),
            variant: None,
            talk_meta: None,
        };
        assert!(matches!(
            obs.download(token(), missing).await,
            Err(ObsError::Status { status: 404 })
        ));

        let target = UploadTarget::Send {
            reqseq: 1,
            to: "u0123456789abcdef0123456789abcdef".to_owned(),
        };
        assert!(matches!(
            obs.upload(token(), params(target.clone(), 5), body(&[b"abc"]))
                .await,
            Err(ObsError::BodyLength {
                declared: 5,
                actual: 3
            })
        ));

        obs.fail_next(ObsError::Timeout);
        assert!(matches!(
            obs.upload(token(), params(target.clone(), 3), body(&[b"abc"]))
                .await,
            Err(ObsError::Timeout)
        ));

        let broken = stream::iter(vec![Err(io::Error::other("synthetic read error"))]);
        assert!(matches!(
            obs.upload(token(), params(target, 3), broken).await,
            Err(ObsError::Body(_))
        ));
    }
}
