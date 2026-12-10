//! The initial sync end to end: `Resyncer` over `LineClient` and `LegyTransport` against
//! `mocked-server`'s `/S4`, into a SQLCipher store (docs/src/prepare/line-protocol.md §5.3).
//! Synthetic data only.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use async_trait::async_trait;
use line_api::{LineClient, SessionSink, TalkApi as _, TokenSink, Tokens};
use line_core::{ContentMetadata, DecryptFailure, E2eeState, Mid, Redacted};
use line_protocol::endpoint::Endpoint;
use line_protocol::identity::{DeviceNames, IdentityProfile};
use line_protocol::idl::{self, MessageBoxListRequest};
use line_protocol::thrift::{Proto, decode_call};
use line_protocol::transport::LegyTransport;
use line_service::resync::Resyncer;
use line_service::{
    AccountId, ChatRepo as _, ContactRepo as _, DB_FILE_NAME, DbKey, Opened, ReceivePipeline,
    Resync, SqlStore, SyncError,
};
use mocked_server::{Account, MockServer, services};

struct NoSink;

#[async_trait]
impl TokenSink for NoSink {
    async fn persist(&self, _: &Redacted<String>) {}
}

#[async_trait]
impl SessionSink for NoSink {
    async fn refreshed(&self, _: &Tokens) {}
}

/// The synthetic account has no sealed messages; one would stay undecryptable.
struct Pipeline;

impl ReceivePipeline for Pipeline {
    async fn open(&mut self, _: &idl::Message) -> Result<Option<Opened>, SyncError> {
        Ok(Some(Opened {
            e2ee: E2eeState::CannotDecrypt {
                reason: DecryptFailure::UnknownKeyId,
            },
            text: None,
            metadata: ContentMetadata::new(),
        }))
    }
}

fn profile() -> IdentityProfile {
    IdentityProfile::desktop_win(DeviceNames::from_raw(Some("synthetic-host"), None))
}

#[tokio::test]
async fn initial_sync_stores_contacts_chats_and_unread_counts() {
    let account = Account::synthetic_sized(1, 300, 40);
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
    let client = Arc::new(LineClient::new(transport, &profile(), Arc::new(NoSink)));
    let tokens = server.tokens().issue();
    client.resume(
        Redacted::new(tokens.access),
        Redacted::new(tokens.refresh),
        None,
    );
    let dir = tempfile::tempdir().unwrap();
    let store = SqlStore::open(
        &dir.path().join("line4linux").join(DB_FILE_NAME),
        &DbKey::generate(),
        &AccountId::new_random(),
    )
    .await
    .expect("store opens");
    let me = Mid::parse(&account.mid()).unwrap();

    let resyncer = Resyncer::new(me, client.clone(), store.clone(), Pipeline);
    resyncer.run(&Resync::Initial).await.expect("resync runs");

    let talk_methods: Vec<String> = server
        .requests()
        .into_iter()
        .filter(|r| r.path == Endpoint::Talk.path())
        .map(|r| decode_call(Proto::Compact, &r.body).unwrap().name)
        .collect();
    assert_eq!(
        talk_methods
            .iter()
            .filter(|m| m.as_str() == "getContactsV2")
            .count(),
        3
    );

    let ids = client.get_all_contact_ids().await.unwrap();
    assert_eq!(ids.len(), 300);
    assert_eq!(store.contacts(&ids).await.unwrap().len(), 300);

    // The mock's view: every box with its unread count, and every group.
    let boxes = client
        .get_message_boxes(MessageBoxListRequest {
            with_unread_count: Some(true),
            ..MessageBoxListRequest::default()
        })
        .await
        .unwrap();
    let mut expected: BTreeMap<String, u32> = boxes
        .message_boxes
        .unwrap()
        .into_iter()
        .map(|b| {
            let unread = u32::try_from(b.unread_count.unwrap()).unwrap();
            (b.id.unwrap(), unread)
        })
        .collect();
    let chats = client.get_all_chat_mids().await.unwrap();
    for chat in chats.member.iter().chain(&chats.invited) {
        expected.entry(chat.as_str().to_owned()).or_insert(0);
    }
    // 41 1:1 boxes, the two seeded groups and 40 more.
    assert_eq!(expected.len(), 41 + 2 + 40);

    let listed: BTreeMap<String, u32> = store
        .list_entries()
        .await
        .unwrap()
        .into_iter()
        .map(|entry| (entry.chat.as_str().to_owned(), entry.unread))
        .collect();
    assert_eq!(listed, expected);
    assert!(
        listed.values().collect::<BTreeSet<_>>().len() > 1,
        "the fixture has different unread counts"
    );
}
