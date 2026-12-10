//! The send pipeline end to end: a sealed 1:1 text through `SendQueue` and `LineClient` over
//! `LegyTransport` against `mocked-server`, opened by the peer with its own key
//! (docs/src/prepare/e2ee.md §7, §8; line-api.md §4.4). Synthetic keys only.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use line_api::{ApiError, LineClient, SessionSink, TokenSink, Tokens};
use line_core::{
    AppEvent, ChatId, ClientMsgId, ContentMetadata, ContentType, DomainEvent, E2eeState, MessageId,
    Mid, Outgoing, OutgoingContent, Redacted, SendFailure, SendState,
};
use line_protocol::e2ee::{
    Envelope, Payload, SEALABLE_CONTENT_TYPES, SealVersion, SealedChunks, Secret32, decode_payload,
    open_v2, public_key, x25519,
};
use line_protocol::endpoint::Endpoint;
use line_protocol::identity::{DeviceNames, IdentityProfile};
use line_protocol::transport::LegyTransport;
use line_service::e2ee::{Invalidate, KeyError, SealKey, SealKeys, SealPlan};
use line_service::limit::{Limited, RateLimiter};
use line_service::send::{MediaFlow, MediaSend, SealedUpload, SendQueue};
use line_service::{FakeStore, MessageRepo as _, SentEchoes};
use mocked_server::fixtures::{self, MidKind};
use mocked_server::{Account, MockServer, services};
use tokio::sync::broadcast;
use tokio::time::timeout;

/// Long enough for any step of this test on a loaded machine.
const PATIENCE: Duration = Duration::from_secs(30);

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

/// The key store's answer for a peer whose key is known: always this key, nonces counting up.
struct KnownPeer {
    key: SealKey,
    nonce: AtomicU64,
}

impl SealKeys for KnownPeer {
    async fn seal_plan(&self, _: &ChatId) -> Result<SealPlan, KeyError> {
        Ok(SealPlan::Sealed(self.key.clone()))
    }

    async fn invalidate(&self, _: &ChatId, _: Invalidate) {}

    async fn mark_not_allowed(&self, _: &ChatId) {}

    async fn next_nonce(&self, _: &ChatId) -> Result<u64, KeyError> {
        Ok(self.nonce.fetch_add(1, Ordering::SeqCst) + 1)
    }
}

/// This test sends no media.
struct NoMedia;

impl MediaSend for NoMedia {
    async fn flow(&self, _: &ChatId, _: ContentType) -> Result<MediaFlow, ApiError> {
        Err(ApiError::NotCapable)
    }

    async fn refresh_flow(&self, _: &ChatId) {}

    async fn upload_sealed(
        &self,
        _: &ChatId,
        _: &OutgoingContent,
    ) -> Result<SealedUpload, SendFailure> {
        Err(SendFailure::MediaUnreadable)
    }

    async fn plain_metadata(&self, _: &OutgoingContent) -> Result<ContentMetadata, SendFailure> {
        Err(SendFailure::MediaUnreadable)
    }

    async fn upload_plain(&self, _: MessageId, _: &OutgoingContent) -> Result<(), SendFailure> {
        Err(SendFailure::MediaUnreadable)
    }
}

#[tokio::test]
async fn a_sealed_text_reaches_the_server_and_opens_with_the_peer_key() {
    let account = Account::synthetic(1);
    let server = MockServer::builder()
        .endpoint(Endpoint::TokenRefresh, services::token_refresh())
        .endpoint(Endpoint::Talk, services::talk(&account))
        .start()
        .await
        .expect("server starts");
    let transport = Arc::new(
        LegyTransport::builder(profile())
            .hosts([format!("127.0.0.1:{}", server.addr().port())])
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

    // Our current key is generation 2; friend 2 has one key, generation 1.
    let me = Mid::parse(&fixtures::mid(MidKind::User, 1)).unwrap();
    let peer = ChatId::parse(&fixtures::mid(MidKind::User, 2)).unwrap();
    let ours = Secret32::from_bytes(fixtures::identity_private_key(1, 2));
    let theirs = Secret32::from_bytes(fixtures::identity_private_key(2, 1));
    let key = SealKey {
        version: SealVersion::V2,
        secret: x25519(&ours, &public_key(&theirs).unwrap()).unwrap(),
        sender_key_id: fixtures::key_id(2),
        receiver_key_id: fixtures::key_id(1),
        allowed_types: SEALABLE_CONTENT_TYPES.into_iter().collect(),
    };
    let limiter = RateLimiter::new();
    let store = FakeStore::new();
    let (events, mut received) = broadcast::channel(64);
    let queue = SendQueue::new(
        me.clone(),
        Limited::new(Arc::clone(&client), limiter.clone()),
        store.clone(),
        KnownPeer {
            key,
            nonce: AtomicU64::new(0),
        },
        NoMedia,
        limiter,
        SentEchoes::new(),
        events,
    );
    queue.start().await.unwrap();

    let body = "こんにちは、テスト";
    let outgoing = Outgoing {
        client_msg_id: ClientMsgId::new_random(),
        chat: peer.clone(),
        content: OutgoingContent::Text {
            text: Redacted::new(body.into()),
            mentions: Vec::new(),
            sticons: Vec::new(),
        },
        reply_to: None,
    };
    let id = outgoing.client_msg_id;
    queue.send(outgoing).await.unwrap();
    let stored = timeout(PATIENCE, async {
        let mut stored = None;
        loop {
            match received.recv().await.expect("the queue is alive") {
                AppEvent::Domain(DomainEvent::MessageUpserted(message)) => stored = Some(message),
                AppEvent::OutboxRemoved { client_msg_id } if client_msg_id == id => {
                    break stored.expect("the local copy is published first");
                }
                AppEvent::Outbox(entry) if matches!(entry.state, SendState::Failed { .. }) => {
                    panic!("the send failed: {:?}", entry.state);
                }
                _ => {}
            }
        }
    })
    .await
    .expect("the send finishes in time");
    queue.shutdown().await;

    let [(_, sent)] = account.sent().try_into().expect("one sendMessage");
    assert_eq!(sent.to.as_deref(), Some(peer.as_str()));
    assert_eq!(sent.from, None);
    assert_eq!(sent.text, None);
    let metadata = sent.content_metadata.as_ref().unwrap();
    assert_eq!(metadata.get("e2eeVersion").map(String::as_str), Some("2"));
    assert_eq!(metadata.get("contentType").map(String::as_str), Some("0"));
    let chunks: Vec<Vec<u8>> = sent
        .chunks
        .as_ref()
        .expect("sealed")
        .iter()
        .map(|chunk| chunk.to_vec())
        .collect();
    let chunks = SealedChunks::from_wire(&chunks).unwrap();
    let peer_secret = x25519(&theirs, &public_key(&ours).unwrap()).unwrap();
    let envelope = Envelope {
        to: peer.as_str(),
        from: me.as_str(),
        sender_key_id: fixtures::key_id(2),
        receiver_key_id: fixtures::key_id(1),
        content_type: 0,
    };
    let plaintext = open_v2(&peer_secret, &envelope, &chunks).expect("the peer opens it");
    let Payload::Text { text, .. } = decode_payload(0, &plaintext).unwrap() else {
        panic!("not a text payload");
    };
    assert_eq!(text, body);

    assert_eq!(stored.e2ee, E2eeState::Sealed(line_core::SealVersion::V2));
    assert_eq!(stored.client_msg_id, Some(id));
    assert_eq!(
        stored.text.as_ref().map(|text| text.expose().as_str()),
        Some(body)
    );
    assert!(store.message(stored.id).await.unwrap().is_some());
}
