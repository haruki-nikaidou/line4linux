//! The E2EE key store against `mocked-server` over `LineClient` and `LegyTransport`: sealed
//! messages fetched from the server open, the seeded group key unwraps, and a group without
//! a key gets one registered (docs/src/prepare/e2ee.md §7.4, §9). Synthetic keys only.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use async_trait::async_trait;
use bytes::Bytes;
use line_api::{LineClient, SessionSink, TalkApi as _, TokenSink, Tokens};
use line_core::{ChatId, E2eeState, Mid, Redacted, SealVersion};
use line_protocol::e2ee::{
    KeyChain, KeyPair, Payload, Secret32, group_shared_secret, public_key, x25519,
};
use line_protocol::endpoint::Endpoint;
use line_protocol::identity::{DeviceNames, IdentityProfile};
use line_protocol::idl;
use line_protocol::transport::LegyTransport;
use line_service::e2ee::{KeyStore, SealKey, SealKeys as _, SealPlan, seal};
use line_service::{FakeStore, ReceivePipeline as _};
use mocked_server::fixtures::{self, MidKind};
use mocked_server::{Account, MockServer, services};
use tokio::sync::broadcast;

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

/// The fake LEGY serving `account`, and a way to make clients with a session on it.
struct World {
    account: Account,
    server: MockServer,
    transport: Arc<LegyTransport>,
}

impl World {
    async fn new(account: Account) -> World {
        let server = MockServer::builder()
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
        World {
            account,
            server,
            transport,
        }
    }

    fn client(&self) -> LineClient<Arc<LegyTransport>> {
        let client = LineClient::new(Arc::clone(&self.transport), &profile(), Arc::new(NoSink));
        let tokens = self.server.tokens().issue();
        client.resume(
            Redacted::new(tokens.access),
            Redacted::new(tokens.refresh),
            None,
        );
        client
    }

    fn me(&self) -> Mid {
        Mid::parse(&self.account.mid()).unwrap()
    }

    /// Our identity keys as handed over at login, current last.
    fn our_keys(&self) -> KeyChain {
        let keys: Vec<KeyPair> = self
            .account
            .identity_keys()
            .into_iter()
            .map(|key| KeyPair {
                key_id: key.key_id,
                public: key.public,
                private: Secret32::from_bytes(key.private),
            })
            .collect();
        KeyChain {
            current_key_id: keys.last().unwrap().key_id,
            keys,
        }
    }

    fn key_store(&self) -> KeyStore<LineClient<Arc<LegyTransport>>, FakeStore> {
        let (events, _) = broadcast::channel(8);
        KeyStore::new(
            self.me(),
            Some(self.our_keys()),
            self.client(),
            FakeStore::new(),
            events,
        )
    }

    /// Delivers `text` from synthetic user `from` to `to`, sealed v2 with `secret` and
    /// `key_ids`; returns the message id.
    fn deliver_sealed(
        &self,
        (from, to, to_kind): (u64, &str, MidKind),
        secret: Secret32,
        (sender_key_id, receiver_key_id): (i32, i32),
        text: &str,
    ) -> String {
        let from = fixtures::mid(MidKind::User, from);
        let key = SealKey {
            version: line_protocol::e2ee::SealVersion::V2,
            secret,
            sender_key_id,
            receiver_key_id,
            allowed_types: BTreeSet::new(),
        };
        let payload = Payload::Text {
            text: text.into(),
            replace: None,
        };
        let mut message = fixtures::text_message(900, &from, to, to_kind);
        message.text = None;
        message.chunks = Some(
            seal(&key, 1, to, &from, 0, &payload)
                .unwrap()
                .into_iter()
                .map(Bytes::from)
                .collect(),
        );
        message.content_metadata = Some(BTreeMap::from([
            ("e2eeVersion".to_owned(), "2".to_owned()),
            ("contentType".to_owned(), "0".to_owned()),
        ]));
        let id = message.id.clone().unwrap();
        self.account.deliver(message);
        id
    }

    /// Message `id` of `chat` as `getRecentMessagesV2` returns it.
    async fn fetch(&self, chat: &str, id: &str) -> idl::Message {
        let chat = ChatId::parse(chat).unwrap();
        let recent = self.client().get_recent_messages(&chat, 20).await.unwrap();
        recent
            .into_iter()
            .find(|message| message.id.as_deref() == Some(id))
            .expect("the delivered message is served")
    }
}

#[tokio::test]
async fn a_peer_sealed_message_fetched_from_the_server_opens() {
    let world = World::new(Account::synthetic(1)).await;
    let me = world.account.mid();
    let ours = world.our_keys();
    let current = ours.keys.last().unwrap();
    let friend = Secret32::from_bytes(fixtures::identity_private_key(2, 1));
    let secret = x25519(&friend, &current.public).unwrap();
    let ids = (fixtures::key_id(1), current.key_id);
    let id = world.deliver_sealed((2, &me, MidKind::User), secret, ids, "こんにちは");

    let wire = world.fetch(&fixtures::mid(MidKind::User, 2), &id).await;
    let mut pipeline = world.key_store().pipeline();
    let opened = pipeline.open(&wire).await.unwrap().unwrap();
    assert_eq!(opened.e2ee, E2eeState::Sealed(SealVersion::V2));
    assert_eq!(opened.text.unwrap().expose(), "こんにちは");
}

/// The seeded group key of group `me` is wrapped by our own current key for itself: a
/// member's message under it opens, and a send plan uses it.
#[tokio::test]
async fn the_seeded_group_key_opens_messages_and_seals_sends() {
    let world = World::new(Account::synthetic(1)).await;
    let chat = world.account.member_chat_mids()[0].clone();
    let group_key = Secret32::from_bytes(world.account.group_private_key(&chat, 1).unwrap());
    let friend = Secret32::from_bytes(fixtures::identity_private_key(2, 1));
    let secret = group_shared_secret(&group_key, &public_key(&friend).unwrap()).unwrap();
    let id = world.deliver_sealed(
        (2, &chat, MidKind::Group),
        secret,
        (fixtures::key_id(1), 1),
        "集合",
    );

    let keys = world.key_store();
    let wire = world.fetch(&chat, &id).await;
    let opened = keys.pipeline().open(&wire).await.unwrap().unwrap();
    assert_eq!(opened.text.unwrap().expose(), "集合");

    let SealPlan::Sealed(key) = keys
        .seal_plan(&ChatId::parse(&chat).unwrap())
        .await
        .unwrap()
    else {
        panic!("the seeded group is sealable");
    };
    let current = world.our_keys().keys.pop().unwrap();
    let expected = group_shared_secret(&group_key, &current.public).unwrap();
    assert_eq!(key.secret.expose(), expected.expose());
    assert_eq!(
        (key.sender_key_id, key.receiver_key_id),
        (current.key_id, 1)
    );
}

/// A group without a key gets one registered for every member, ourselves included (the
/// server refuses a registration without the caller).
#[tokio::test]
async fn a_group_without_a_key_gets_one_registered() {
    let world = World::new(Account::synthetic_sized(1, 3, 1)).await;
    let chat = ChatId::parse(&fixtures::mid(MidKind::Group, 3)).unwrap();

    let plan = world.key_store().seal_plan(&chat).await.unwrap();
    assert!(matches!(plan, SealPlan::Sealed(_)), "{plan:?}");
    assert_eq!(world.account.registered_group_keys(), 1);
}
