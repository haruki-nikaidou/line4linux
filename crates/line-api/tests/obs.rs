//! `ObsSession` over `HttpObsClient` and `LineClient` against `mocked-server` (issue #38): an OBS
//! that refuses the plain access token gets one `acquireEncryptedAccessToken` and one replay,
//! and the OBS token is reused afterwards.

mod common;

use std::io;

use bytes::Bytes;
use common::{World, host, profile, world};
use futures::{StreamExt, stream};
use line_api::ObsSession;
use line_protocol::endpoint::Endpoint;
use line_protocol::obs::{
    DownloadRequest, HttpObsClient, MediaType, OCTET_STREAM, ObjectPath, UploadParams, UploadTarget,
};
use mocked_server::RecordedRequest;

fn obs(w: &World) -> HttpObsClient {
    HttpObsClient::builder(profile())
        .host(host(&w.server))
        .trust_only(w.server.ca_pem())
        .build()
        .expect("client builds")
}

fn access_of(request: &RecordedRequest) -> String {
    request
        .headers
        .get("x-line-access")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_owned()
}

fn download(path: &ObjectPath) -> DownloadRequest {
    DownloadRequest {
        path: path.clone(),
        variant: None,
        talk_meta: None,
    }
}

#[tokio::test]
async fn a_refused_access_token_is_replaced_by_an_obs_token_once() {
    let w = world().await;
    let pair = w.resume();
    w.store.require_obs_token();
    let path = ObjectPath::talk("m", "600000000000000050");
    w.store.insert(
        &path.url_path(None),
        OCTET_STREAM,
        Bytes::from_static(b"media"),
    );
    let session = ObsSession::new(obs(&w), &w.client);

    let first = session.download(download(&path)).await.expect("download");
    let body: Vec<Bytes> = first.body.map(|c| c.unwrap()).collect().await;
    assert_eq!(body.concat(), b"media");
    let requests = w.server.requests();
    let paths: Vec<&str> = requests.iter().map(|r| r.path.as_str()).collect();
    assert_eq!(
        paths,
        [path.url_path(None).as_str(), "/S4", &path.url_path(None)]
    );
    assert_eq!(w.methods(Endpoint::Talk), ["acquireEncryptedAccessToken"]);
    assert_eq!(access_of(&requests[0]), pair.access);
    let obs_token = access_of(&requests[2]);
    assert!(w.server.tokens().is_obs_token(&obs_token));

    session
        .download(download(&path))
        .await
        .expect("second download");
    let requests = w.server.requests();
    assert_eq!(requests.len(), 4);
    assert_eq!(requests[3].path, path.url_path(None));
    assert_eq!(access_of(&requests[3]), obs_token);
}

#[tokio::test]
async fn an_upload_reopens_its_body_for_the_replay() {
    let w = world().await;
    w.resume();
    w.store.require_obs_token();
    let session = ObsSession::new(obs(&w), &w.client);
    let params = UploadParams {
        target: UploadTarget::Object(ObjectPath::talk("m", "600000000000000051")),
        media_type: MediaType::File,
        name: "synthetic.bin".to_owned(),
        content_type: OCTET_STREAM.to_owned(),
        len: 6,
        cat: None,
        duration_ms: None,
        talk_meta: None,
    };
    let result = session
        .upload(params, || {
            stream::iter([
                Ok::<_, io::Error>(Bytes::from_static(b"abc")),
                Ok(Bytes::from_static(b"def")),
            ])
        })
        .await
        .expect("upload after one replay");
    assert!(result.created);
    assert_eq!(
        w.store.object("/r/talk/m/600000000000000051").as_deref(),
        Some(&b"abcdef"[..])
    );
    assert_eq!(w.methods(Endpoint::Talk), ["acquireEncryptedAccessToken"]);
    assert_eq!(w.server.requests().len(), 3);
}
