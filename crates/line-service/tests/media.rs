//! The media pipeline end to end (issue #46): `MediaService` over `HttpObsClient` and a
//! rate-limited `LineClient` against `mocked-server`'s OBS, CDN and talk service, with a
//! SQLCipher store and a cache in a temporary directory. Synthetic data only.

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use line_api::{LineClient, SessionSink, TokenSink, Tokens};
use line_core::objects::content::keys;
use line_core::{
    AppError, ChatId, Contact, ContactStatus, ContentMetadata, ContentType, E2eeState,
    MediaRequest, MediaSource, MediaVariant, Message, MessageId, Mid, OutgoingContent, Redacted,
    SealVersion, StickerImage, Timestamp,
};
use line_protocol::endpoint::Endpoint;
use line_protocol::identity::{DeviceNames, IdentityProfile};
use line_protocol::idl::{self, MediaMessageFlow};
use line_protocol::obs::HttpObsClient;
use line_protocol::obs::cdn::Cdn;
use line_protocol::transport::LegyTransport;
use line_service::limit::{Limited, RateLimiter};
use line_service::media::MediaService;
use line_service::send::{MediaFlow, MediaSend as _};
use line_service::store::MediaKeyRepo as _;
use line_service::{AccountId, ContactRepo as _, DB_FILE_NAME, DbKey, MessageRepo as _, SqlStore};
use mocked_server::{Account, MockServer, ObsStore, fixtures, services};

type Api = Limited<Arc<LineClient<Arc<LegyTransport>>>>;

struct NoSink;

#[async_trait]
impl TokenSink for NoSink {
    async fn persist(&self, _: &Redacted<String>) {}
}

#[async_trait]
impl SessionSink for NoSink {
    async fn refreshed(&self, _: &Tokens) {}
}

fn profile() -> IdentityProfile {
    IdentityProfile::desktop_win(DeviceNames::from_raw(Some("synthetic-host"), None))
}

/// `len` deterministic bytes.
fn synthetic(len: usize, seed: u8) -> Vec<u8> {
    (0..len)
        .map(|i| (i.wrapping_mul(31) % 251) as u8 ^ seed)
        .collect()
}

struct World {
    server: MockServer,
    account: Account,
    obs: ObsStore,
    store: SqlStore,
    service: MediaService<Api, HttpObsClient, SqlStore, HttpObsClient>,
    cache: PathBuf,
    dir: tempfile::TempDir,
}

/// The fake LEGY with a synthetic account, its OBS and the CDN; a session; a store and a
/// cache root in a temporary directory.
async fn world() -> World {
    let account = Account::synthetic(1);
    let obs = ObsStore::new();
    let server = MockServer::builder()
        .endpoint(Endpoint::Talk, services::talk(&account))
        .obs(&obs)
        .cdn()
        .start()
        .await
        .expect("server starts");
    let host = format!("127.0.0.1:{}", server.addr().port());
    let transport = Arc::new(
        LegyTransport::builder(profile())
            .hosts([host.clone()])
            .trust_only(server.ca_pem())
            .build()
            .expect("transport builds"),
    );
    let client = Arc::new(LineClient::new(transport, &profile(), Arc::new(NoSink)));
    let tokens = server.tokens().issue();
    client.resume(
        Redacted::new(tokens.access),
        Redacted::new(tokens.refresh),
        None,
    );
    let http = || {
        HttpObsClient::builder(profile())
            .host(host.clone())
            .trust_only(server.ca_pem())
            .build()
            .expect("OBS client builds")
    };
    let dir = tempfile::tempdir().unwrap();
    let store = SqlStore::open(
        &dir.path().join("data").join(DB_FILE_NAME),
        &DbKey::generate(),
        &AccountId::new_random(),
    )
    .await
    .expect("store opens");
    let limiter = RateLimiter::new();
    let cache = dir.path().join("cache");
    let service = MediaService::new(
        Limited::new(client, limiter.clone()),
        http(),
        http(),
        Cdn::with_base(server.base_url()),
        store.clone(),
        limiter,
        cache.clone(),
    );
    World {
        server,
        account,
        obs,
        store,
        service,
        cache,
        dir,
    }
}

impl World {
    /// A local file to send.
    fn file(&self, name: &str, data: &[u8]) -> PathBuf {
        let path = self.dir.path().join(name);
        std::fs::write(&path, data).unwrap();
        path
    }

    fn peer(&self) -> Mid {
        Mid::parse(&self.account.friend_mids()[0]).unwrap()
    }

    /// Stores message `n` from the first friend, as the receive or send pipeline would.
    async fn message(
        &self,
        n: i64,
        content_type: ContentType,
        metadata: ContentMetadata,
        e2ee: E2eeState,
    ) -> MessageId {
        let id = MessageId::new(700_000_000_000_000_000 + n).unwrap();
        let peer = self.peer();
        let message = Message {
            id,
            chat: ChatId::new(peer.clone()).unwrap(),
            from: peer,
            to: Mid::parse(&self.account.mid()).unwrap(),
            created_at: Timestamp::from_millis(fixtures::time_millis(n.unsigned_abs())),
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
        };
        self.store.upsert_message(message).await.unwrap();
        id
    }

    async fn fetch(&self, source: MediaSource, variant: MediaVariant) -> Result<PathBuf, AppError> {
        let request = MediaRequest { source, variant };
        self.service.fetch(request).await.map(|file| file.path)
    }

    /// Requests whose path starts with `prefix`.
    fn requests_to(&self, prefix: &str) -> usize {
        self.server
            .requests()
            .iter()
            .filter(|request| request.path.starts_with(prefix))
            .count()
    }
}

#[tokio::test]
async fn sealed_image_video_audio_and_file_round_trip_byte_for_byte() {
    let w = world().await;
    let chat = ChatId::new(w.peer()).unwrap();
    type Make = fn(PathBuf) -> OutgoingContent;
    // A video of two full 128 KiB chunks and a partial one, so the hash list matters.
    let cases: [(Make, &str, usize, &str); 4] = [
        (
            |path| OutgoingContent::Image { path },
            "写真.png",
            5_000,
            "emi",
        ),
        (
            |path| OutgoingContent::Video { path },
            "動画.mp4",
            2 * 131_072 + 4_097,
            "emv",
        ),
        (
            |path| OutgoingContent::Audio { path },
            "音声.m4a",
            7_000,
            "ema",
        ),
        (
            |path| OutgoingContent::File { path },
            "資料.pdf",
            9_000,
            "emf",
        ),
    ];
    for (n, (make, name, len, sid)) in cases.into_iter().enumerate() {
        let data = synthetic(len, n as u8);
        let content = make(w.file(name, &data));
        let upload = w
            .service
            .upload_sealed(&chat, &content)
            .await
            .expect("sealed upload");
        assert_eq!(upload.file_name.as_deref(), Some(name));
        assert_eq!(upload.metadata.get(keys::SID), Some(sid));
        // A video reports its ciphertext without the tag, other media the whole blob.
        let file_size = if sid == "emv" { len } else { len + 32 };
        assert_eq!(
            upload.metadata.get(keys::FILE_SIZE),
            Some(file_size.to_string().as_str()),
            "{name}"
        );

        let id = w
            .message(
                n as i64,
                upload.content_type,
                upload.metadata.clone(),
                E2eeState::Sealed(SealVersion::V2),
            )
            .await;
        w.store
            .put_media_key(id, &upload.key_material)
            .await
            .unwrap();
        let fetched = w
            .fetch(MediaSource::Message(id), MediaVariant::Full)
            .await
            .expect("fetch");
        assert!(fetched.starts_with(&w.cache));
        assert_eq!(std::fs::read(&fetched).unwrap(), data, "{name}");

        if sid == "emi" {
            // The preview is the same blob: no thumbnail is generated.
            let preview = w
                .fetch(MediaSource::Message(id), MediaVariant::Thumbnail)
                .await
                .expect("preview");
            assert_eq!(std::fs::read(preview).unwrap(), data);
            let info: serde_json::Value =
                serde_json::from_str(upload.metadata.get("MEDIA_CONTENT_INFO").unwrap()).unwrap();
            assert_eq!(info["extension"], "png");
            assert_eq!(info["animated"], false);
        }
        if sid == "emv" {
            assert_eq!(upload.metadata.get("e2eeMark"), Some("2"));
        }
    }

    let uploads: Vec<String> = w.obs.uploads().into_iter().map(|u| u.path).collect();
    let companion = |sid: &str, suffix: &str| {
        uploads
            .iter()
            .any(|path| path.starts_with(&format!("/r/talk/{sid}/")) && path.ends_with(suffix))
    };
    assert!(companion("emi", "__ud-preview"));
    assert!(companion("emv", "__ud-hash"));
    assert!(!companion("emv", "__ud-preview"));
    assert_eq!(uploads.len(), 6);
}

#[tokio::test]
async fn an_expired_object_is_not_found() {
    let w = world().await;
    let content = OutgoingContent::File {
        path: w.file("期限切れ.txt", b"synthetic file"),
    };
    let upload = w
        .service
        .upload_sealed(&ChatId::new(w.peer()).unwrap(), &content)
        .await
        .expect("sealed upload");
    let oid = upload.metadata.get(keys::OID).unwrap().to_owned();
    let sealed = E2eeState::Sealed(SealVersion::V2);
    let id = w
        .message(1, upload.content_type, upload.metadata, sealed)
        .await;
    w.store
        .put_media_key(id, &upload.key_material)
        .await
        .unwrap();

    w.obs.expire(&format!("/r/talk/emf/{oid}"));
    assert_eq!(
        w.fetch(MediaSource::Message(id), MediaVariant::Full).await,
        Err(AppError::NotFound)
    );
}

#[tokio::test]
async fn stickers_and_pictures_come_from_the_cdn_once() {
    let w = world().await;
    let sticker = MediaSource::Sticker {
        sticker_id: "52002734".into(),
        hash: None,
        image: StickerImage::Animation,
    };
    let first = w
        .fetch(sticker.clone(), MediaVariant::Full)
        .await
        .expect("sticker");
    let path = "/stickershop/v1/sticker/52002734/android/sticker_animation.png";
    assert_eq!(std::fs::read(&first).unwrap(), fixtures::cdn_image(path));
    assert_eq!(w.fetch(sticker, MediaVariant::Full).await, Ok(first));
    assert_eq!(w.requests_to("/stickershop/"), 1);

    let hashed = MediaSource::Sticker {
        sticker_id: "52002734".into(),
        hash: Some("h1".into()),
        image: StickerImage::Popup,
    };
    let popup = w.fetch(hashed, MediaVariant::Full).await.expect("popup");
    let path = "/stickershop/v2/sticker/52002734/h1/android/sticker_popup.png";
    assert_eq!(std::fs::read(&popup).unwrap(), fixtures::cdn_image(path));
    assert_eq!(w.requests_to("/stickershop/"), 2);

    let friend = w.peer();
    let picture = fixtures::picture_path(2);
    w.store
        .upsert_contact(Contact {
            mid: friend.clone(),
            display_name: fixtures::display_name(2),
            display_name_override: None,
            status_message: None,
            picture_path: Some(picture.clone()),
            status: ContactStatus::Friend,
            relation: None,
            favorite: false,
        })
        .await
        .unwrap();
    let avatar = MediaSource::Picture(friend);
    let small = w
        .fetch(avatar.clone(), MediaVariant::Thumbnail)
        .await
        .expect("avatar");
    let small_path = format!("{picture}/small");
    assert_eq!(
        std::fs::read(&small).unwrap(),
        fixtures::cdn_image(&small_path)
    );
    assert_eq!(w.fetch(avatar, MediaVariant::Thumbnail).await, Ok(small));
    assert_eq!(w.requests_to(&small_path), 1);

    let stranger = Mid::parse(&w.account.friend_mids()[1]).unwrap();
    assert_eq!(
        w.fetch(MediaSource::Picture(stranger), MediaVariant::Full)
            .await,
        Err(AppError::NotFound)
    );
}

#[tokio::test]
async fn the_plain_flow_uploads_after_the_message_and_fetches_it_back() {
    let w = world().await;
    w.account
        .set_media_flow(idl::ContentType::IMAGE, MediaMessageFlow::V1);
    let group = ChatId::parse(&w.account.member_chat_mids()[0]).unwrap();
    assert_eq!(
        w.service.flow(&group, ContentType::Image).await,
        Ok(MediaFlow::Plain)
    );
    assert_eq!(
        w.service.flow(&group, ContentType::Video).await,
        Ok(MediaFlow::Sealed)
    );

    let data = synthetic(4_000, 9);
    let content = OutgoingContent::Image {
        path: w.file("plain.jpg", &data),
    };
    let metadata = w.service.plain_metadata(&content).await.expect("metadata");
    assert_eq!(metadata.get(keys::FILE_SIZE), Some("4000"));
    let id = w
        .message(1, ContentType::Image, metadata, E2eeState::Plain)
        .await;
    w.service
        .upload_plain(id, &content)
        .await
        .expect("plain upload");
    assert_eq!(
        w.obs.object(&format!("/r/talk/m/{id}")).as_deref(),
        Some(data.as_slice())
    );

    let fetched = w
        .fetch(MediaSource::Message(id), MediaVariant::Full)
        .await
        .expect("fetch");
    assert_eq!(std::fs::read(fetched).unwrap(), data);
}
