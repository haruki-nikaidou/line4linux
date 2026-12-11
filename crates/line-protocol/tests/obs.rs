//! `HttpObsClient` and the CDN URL helpers against `mocked-server`'s fake OBS and CDN over real
//! TLS (issue #38): upload-and-send, dedup, E2EE companions, grouped images, streamed downloads,
//! `object_info.obs`, expiry, `X-Talk-Meta` on E2EE downloads, body length and body errors, an
//! expired token, and the public CDN layouts.

use std::io;

use bytes::Bytes;
use futures::{Stream, StreamExt, stream};
use line_core::{Redacted, StickerImage};
use line_protocol::identity::{DeviceNames, IdentityProfile};
use line_protocol::obs::cdn::{Cdn, PictureSize};
use line_protocol::obs::{
    DownloadRequest, HttpObsClient, MediaType, OCTET_STREAM, ObjectPath, ObsClient, ObsError,
    TalkMeta, UploadParams, UploadTarget,
};
use mocked_server::{MockServer, ObsStore, fixtures};

const PEER: &str = "u0123456789abcdef0123456789abcdef";
const REQID: &str = "reqid-00000000-0000-4000-8000-000000000001";

struct Harness {
    server: MockServer,
    store: ObsStore,
    obs: HttpObsClient,
    access: Redacted<String>,
}

async fn harness() -> Harness {
    let store = ObsStore::new();
    let server = MockServer::builder()
        .obs(&store)
        .cdn()
        .start()
        .await
        .expect("server starts");
    let obs = HttpObsClient::builder(IdentityProfile::desktop_win(DeviceNames::from_raw(
        Some("synthetic-host"),
        None,
    )))
    .host(format!("127.0.0.1:{}", server.addr().port()))
    .trust_only(server.ca_pem())
    .build()
    .expect("client builds");
    let access = Redacted::new(server.tokens().issue().access);
    Harness {
        server,
        store,
        obs,
        access,
    }
}

fn body(chunks: &[&'static [u8]]) -> impl Stream<Item = io::Result<Bytes>> + Send + 'static {
    stream::iter(
        chunks
            .iter()
            .map(|chunk| Ok(Bytes::from_static(chunk)))
            .collect::<Vec<_>>(),
    )
}

fn params(target: UploadTarget, len: u64) -> UploadParams {
    UploadParams {
        target,
        media_type: MediaType::Image,
        name: "synthetic.jpg".to_owned(),
        content_type: OCTET_STREAM.to_owned(),
        len,
        cat: Some("original".to_owned()),
        duration_ms: None,
        talk_meta: None,
    }
}

fn is_oid(oid: &str) -> bool {
    oid.len() == 32 && oid.bytes().all(|b| b.is_ascii_hexdigit())
}

async fn read_all(download: line_protocol::obs::ObsDownload) -> Vec<u8> {
    let chunks: Vec<Bytes> = download
        .body
        .map(|chunk| chunk.expect("body chunk"))
        .collect()
        .await;
    chunks.concat()
}

#[tokio::test]
async fn upload_and_send_then_identical_reupload_is_deduplicated() {
    let h = harness().await;
    let send = UploadTarget::Send {
        reqseq: 7,
        to: PEER.to_owned(),
    };
    let first = h
        .obs
        .upload(
            h.access.clone(),
            params(send, 9),
            body(&[b"abc", b"def", b"ghi"]),
        )
        .await
        .expect("upload");
    assert!(first.created);
    assert!(is_oid(&first.oid), "{}", first.oid);
    assert!(first.hash.is_some());
    assert_eq!(first.gid, None);
    let sent = &h.store.uploads()[0];
    assert_eq!(sent.params_json["oid"], "reqseq");
    assert_eq!(sent.params_json["reqseq"], "7");
    assert_eq!(sent.params_json["tomid"], PEER);
    assert_eq!(sent.params_json["ver"], "2.0");

    let again = UploadTarget::Object(ObjectPath::talk("m", first.oid.clone()));
    let second = h
        .obs
        .upload(h.access.clone(), params(again, 9), body(&[b"abcdefghi"]))
        .await
        .expect("re-upload");
    assert!(!second.created);
    assert_eq!(second.oid, first.oid);
}

#[tokio::test]
async fn e2ee_upload_preview_answers_the_object_id() {
    let h = harness().await;
    let target = UploadTarget::Object(ObjectPath::talk("emi", REQID));
    let object = h
        .obs
        .upload(h.access.clone(), params(target, 4), body(&[b"seal"]))
        .await
        .expect("upload");
    let preview = UploadTarget::Object(ObjectPath::talk(
        "emi",
        format!("{}__ud-preview", object.oid),
    ));
    let preview = h
        .obs
        .upload(h.access.clone(), params(preview, 3), body(&[b"pre"]))
        .await
        .expect("preview upload");
    assert_eq!(preview.oid, object.oid);

    // E2EE media needs X-Talk-Meta to download.
    let path = ObjectPath::talk("emi", object.oid.clone());
    let without = h
        .obs
        .download(
            h.access.clone(),
            DownloadRequest {
                path: path.clone(),
                variant: None,
                talk_meta: None,
            },
        )
        .await;
    assert!(matches!(without, Err(ObsError::Status { status: 400 })));
    let with = h
        .obs
        .download(
            h.access.clone(),
            DownloadRequest {
                path,
                variant: None,
                talk_meta: Some(TalkMeta::for_e2ee_download("600000000000000001")),
            },
        )
        .await
        .expect("E2EE download");
    assert_eq!(read_all(with).await, b"seal");
}

#[tokio::test]
async fn first_grouped_image_gets_a_group_id() {
    let h = harness().await;
    let mut upload = params(
        UploadTarget::Send {
            reqseq: 8,
            to: PEER.to_owned(),
        },
        3,
    );
    upload.talk_meta = Some(TalkMeta::for_grouped_image("0", 1, 2));
    let result = h
        .obs
        .upload(h.access.clone(), upload, body(&[b"img"]))
        .await
        .expect("upload");
    assert!(
        result.gid.as_deref().is_some_and(is_oid),
        "{:?}",
        result.gid
    );
}

#[tokio::test]
async fn download_streams_the_object_and_object_info_describes_it() {
    let h = harness().await;
    let data = fixtures::image_bytes(1, 300_000);
    let path = ObjectPath::talk("m", "600000000000000042");
    h.store.insert(
        &path.url_path(None),
        "image/jpeg",
        Bytes::from(data.clone()),
    );
    let download = h
        .obs
        .download(
            h.access.clone(),
            DownloadRequest {
                path: path.clone(),
                variant: None,
                talk_meta: None,
            },
        )
        .await
        .expect("download");
    assert_eq!(download.content_type.as_deref(), Some("image/jpeg"));
    assert_eq!(download.len, Some(data.len() as u64));
    assert_eq!(read_all(download).await, data);

    let target = UploadTarget::Object(ObjectPath::talk("m", "600000000000000043"));
    h.obs
        .upload(h.access.clone(), params(target, 5), body(&[b"12345"]))
        .await
        .expect("upload");
    let info = h
        .obs
        .object_info(
            h.access.clone(),
            ObjectPath::talk("m", "600000000000000043"),
        )
        .await
        .expect("object_info");
    assert_eq!(info.name.as_deref(), Some("synthetic.jpg"));
    assert_eq!(info.size, Some(5));
    assert_eq!(info.media_type.as_deref(), Some("image"));
}

#[tokio::test]
async fn expired_objects_and_expired_tokens_are_statuses() {
    let h = harness().await;
    let path = ObjectPath::talk("m", "600000000000000044");
    h.store
        .insert(&path.url_path(None), OCTET_STREAM, Bytes::from_static(b"x"));
    h.store.expire(&path.url_path(None));
    let request = DownloadRequest {
        path,
        variant: None,
        talk_meta: None,
    };
    let expired = h.obs.download(h.access.clone(), request.clone()).await;
    assert!(matches!(expired, Err(ObsError::Status { status: 404 })));

    h.server.tokens().expire(h.access.expose());
    let refused = h.obs.download(h.access.clone(), request).await;
    assert!(matches!(refused, Err(ObsError::Status { status: 401 })));
}

#[tokio::test]
async fn a_body_of_the_wrong_length_or_a_failing_body_is_reported() {
    let h = harness().await;
    let target = || UploadTarget::Object(ObjectPath::talk("m", "600000000000000045"));
    let short = h
        .obs
        .upload(h.access.clone(), params(target(), 10), body(&[b"12345"]))
        .await;
    assert!(
        matches!(
            short,
            Err(ObsError::BodyLength {
                declared: 10,
                actual: 5
            })
        ),
        "{short:?}"
    );

    let failing = stream::iter([
        Ok(Bytes::from_static(b"12")),
        Err(io::Error::other("synthetic read failure")),
    ]);
    let broken = h
        .obs
        .upload(h.access.clone(), params(target(), 10), failing)
        .await;
    assert!(matches!(broken, Err(ObsError::Body(_))), "{broken:?}");
    assert!(h.store.uploads().is_empty());
}

#[tokio::test]
async fn cdn_urls_reach_the_cdn_layouts() {
    let h = harness().await;
    let client = reqwest::Client::builder()
        .tls_certs_only([
            reqwest::Certificate::from_pem(h.server.ca_pem().as_bytes()).expect("CA PEM")
        ])
        .build()
        .expect("client builds");
    let cdn = Cdn::with_base(h.server.base_url());
    for url in [
        cdn.sticker("52002734", None, StickerImage::Animation),
        cdn.sticker("52002734", None, StickerImage::Still),
        cdn.sticker("52002734", Some("h1"), StickerImage::Popup),
        cdn.sticon("5ac1bfd5040ab15980c9b435", "001"),
        cdn.profile_picture(&fixtures::picture_path(1), PictureSize::Small),
    ] {
        let path = url
            .strip_prefix(&h.server.base_url())
            .expect("URL under the base")
            .to_owned();
        let response = client.get(&url).send().await.expect("CDN request");
        assert_eq!(response.status(), 200, "{path}");
        let bytes = response.bytes().await.expect("CDN body");
        assert_eq!(
            bytes.as_ref(),
            fixtures::cdn_image(&path).as_slice(),
            "{path}"
        );
    }
}
