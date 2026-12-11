//! Every `TalkApi` and `E2eeKeyApi` RPC of `LineClient` against the synthetic account of
//! `mocked-server` (issue #37): the mapped results equal the fixtures, and the server saw the
//! arguments the contract promises.

mod common;

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use bytes::Bytes;
use common::{World, world};
use line_api::{
    ApiError, ChatMids, E2eeKeyApi, GroupKeyRegistration, MemoryReqSeqSource, MessageAnchor,
    ReqSeq, TalkApi,
};
use line_core::{ChatId, ContactStatus, MessageId, Mid, PredefinedReaction, Timestamp};
use line_protocol::endpoint::Endpoint;
use line_protocol::idl::talk_service::{
    GetChatsArgs, GetContactsV2Args, GetPreviousMessagesV2WithRequestArgs, SendChatCheckedArgs,
};
use line_protocol::idl::{
    self, ContentType, ErrorCode, MediaMessageFlow, MessageBoxListRequest, OpType, SyncRequest,
    SyncTriggerReason, TalkSyncReason,
};
use mocked_server::fixtures::{self, MidKind};
use mocked_server::{Fault, FaultRule, TalkError};

fn mid(s: &str) -> Mid {
    Mid::parse(s).unwrap()
}

fn chat(s: &str) -> ChatId {
    ChatId::parse(s).unwrap()
}

fn id(message: &idl::Message) -> MessageId {
    message.id.as_deref().unwrap().parse().unwrap()
}

async fn seq(source: &MemoryReqSeqSource) -> ReqSeq {
    ReqSeq::next(source).await.unwrap()
}

/// The world with a session, plus the 1:1 chat with the first friend and the member group.
async fn session() -> (World, ChatId, ChatId) {
    let w = world().await;
    w.resume();
    let peer = chat(&fixtures::mid(MidKind::User, 2));
    let group = chat(&w.account.member_chat_mids()[0]);
    (w, peer, group)
}

#[tokio::test]
async fn profile_contacts_and_chats_map_to_line_core() {
    let (w, _, group) = session().await;
    let profile = w.client.get_profile().await.unwrap();
    assert_eq!(profile.mid.as_str(), w.account.mid());
    assert_eq!(profile.display_name, fixtures::display_name(1));
    assert_eq!(profile.picture_path, Some(fixtures::picture_path(1)));

    let friends = w.client.get_all_contact_ids().await.unwrap();
    let expected: Vec<Mid> = w.account.friend_mids().iter().map(|m| mid(m)).collect();
    assert_eq!(friends, expected);

    let chats = w.client.get_all_chat_mids().await.unwrap();
    assert_eq!(
        chats,
        ChatMids {
            member: vec![group.clone()],
            invited: w
                .account
                .invited_chat_mids()
                .iter()
                .map(|c| chat(c))
                .collect(),
        }
    );

    let both: Vec<ChatId> = chats.member.iter().chain(&chats.invited).cloned().collect();
    let got = w.client.get_chats(&both).await.unwrap();
    assert_eq!(got.len(), 2);
    let member = got.iter().find(|c| c.id == group).unwrap();
    assert_eq!(member.name, fixtures::group_name(1));
    let extra = member.group.as_ref().unwrap();
    assert_eq!(extra.members.len(), 3);
    assert_eq!(
        extra.creator.as_ref().map(Mid::as_str),
        Some(w.account.mid().as_str())
    );
    let invited = got.iter().find(|c| c.id != group).unwrap();
    assert!(
        invited
            .group
            .as_ref()
            .unwrap()
            .invitees
            .contains_key(&mid(&w.account.mid()))
    );
    let args: GetChatsArgs = w
        .calls(Endpoint::Talk)
        .last()
        .unwrap()
        .decode_args()
        .unwrap();
    let request = args.request.unwrap();
    assert_eq!(request.with_members, Some(true));
    assert_eq!(request.with_invitees, Some(true));
    assert_eq!(args.sync_reason, Some(TalkSyncReason::INTERNAL));
}

#[tokio::test]
async fn get_contacts_chunks_at_100_and_drops_unknown_mids() {
    let (w, _, _) = session().await;
    assert_eq!(w.client.get_contacts(&[]).await.unwrap(), []);
    assert!(w.requests(Endpoint::Talk).is_empty());

    let mut mids: Vec<Mid> = w.account.friend_mids()[..2]
        .iter()
        .map(|m| mid(m))
        .collect();
    mids.extend((0..148).map(|n| mid(&fixtures::mid(MidKind::User, 1000 + n))));
    let contacts = w.client.get_contacts(&mids).await.unwrap();
    assert_eq!(
        contacts.iter().map(|c| c.mid.clone()).collect::<Vec<_>>(),
        mids[..2]
    );
    assert_eq!(contacts[0].display_name, fixtures::display_name(2));
    assert_eq!(contacts[0].status, ContactStatus::Friend);
    assert_eq!(contacts[0].picture_path, Some(fixtures::picture_path(2)));

    let sizes: Vec<usize> = w
        .calls(Endpoint::Talk)
        .iter()
        .map(|call| {
            let args: GetContactsV2Args = call.decode_args().unwrap();
            args.request.unwrap().target_user_mids.unwrap().len()
        })
        .collect();
    assert_eq!(sizes, [100, 50]);
}

#[tokio::test]
async fn history_rpcs_return_the_message_boxes() {
    let (w, peer, _) = session().await;
    let boxes = w
        .client
        .get_message_boxes(MessageBoxListRequest {
            message_box_count_limit: Some(1),
            last_messages_per_message_box_count: Some(2),
            ..MessageBoxListRequest::default()
        })
        .await
        .unwrap();
    assert_eq!(boxes.has_next, Some(true));
    let first = &boxes.message_boxes.unwrap()[0];
    assert_eq!(first.last_messages.as_ref().unwrap().len(), 2);

    let all = w.account.messages(peer.as_str());
    let recent = w.client.get_recent_messages(&peer, 3).await.unwrap();
    assert_eq!(recent, all[2..]);

    let anchor = MessageAnchor {
        delivered_at: Timestamp::from_millis(all[3].delivered_time.unwrap()),
        id: id(&all[3]),
    };
    let previous = w
        .client
        .get_previous_messages(&peer, anchor, 2)
        .await
        .unwrap();
    assert_eq!(previous, all[1..3]);
    let args: GetPreviousMessagesV2WithRequestArgs = w
        .calls(Endpoint::Talk)
        .last()
        .unwrap()
        .decode_args()
        .unwrap();
    let request = args.request.unwrap();
    let end = request.end_message_id.unwrap();
    assert_eq!(end.message_id, Some(anchor.id.get()));
    assert_eq!(end.delivered_time, Some(anchor.delivered_at.millis()));
    assert_eq!(request.messages_count, Some(2));
    assert_eq!(request.with_read_count, Some(true));
    assert_eq!(request.received_only, Some(false));

    assert!(matches!(
        w.client
            .get_recent_messages(&chat(&fixtures::mid(MidKind::User, 999)), 3)
            .await,
        Err(ApiError::NotFound {
            code: ErrorCode::NOT_FOUND
        })
    ));
}

#[tokio::test]
async fn send_unsend_react_and_read_receipts_reach_the_server() {
    let (w, peer, _) = session().await;
    let seqs = MemoryReqSeqSource::starting_at(40);
    let message = fixtures::text_message(0, &w.account.mid(), peer.as_str(), MidKind::User);
    let seq_1 = seq(&seqs).await;
    let copy = w
        .client
        .send_message(
            seq_1,
            idl::Message {
                id: None,
                created_time: None,
                ..message.clone()
            },
        )
        .await
        .unwrap();
    assert!(copy.id.is_some());
    assert_eq!(copy.from.as_deref(), Some(w.account.mid().as_str()));
    let sent = w.account.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].0, 40);
    assert_eq!(sent[0].1.text, message.text);

    let all = w.account.messages(peer.as_str());
    let theirs = id(&all[1]);
    let seq_2 = seq(&seqs).await;
    w.client
        .react(seq_2, theirs, PredefinedReaction::Love)
        .await
        .unwrap();
    assert_eq!(
        w.account.reaction(&theirs.to_string()),
        Some(PredefinedReaction::Love.to_i32())
    );
    let seq_3 = seq(&seqs).await;
    w.client.cancel_reaction(seq_3, theirs).await.unwrap();
    assert_eq!(w.account.reaction(&theirs.to_string()), None);

    let seq_4 = seq(&seqs).await;
    w.client
        .send_chat_checked(seq_4, &peer, theirs)
        .await
        .unwrap();
    assert_eq!(
        w.account.read_marks(),
        [(peer.as_str().to_owned(), theirs.to_string())]
    );
    let args: SendChatCheckedArgs = w
        .calls(Endpoint::Talk)
        .last()
        .unwrap()
        .decode_args()
        .unwrap();
    assert_eq!(args.seq, Some(43));
    assert_eq!(args.session_id, None);

    let ours = id(&copy);
    let seq_5 = seq(&seqs).await;
    w.client.unsend_message(seq_5, ours).await.unwrap();
    assert_eq!(w.account.unsent(), [ours.to_string()]);
    let seq_6 = seq(&seqs).await;
    assert!(matches!(
        w.client.unsend_message(seq_6, theirs).await,
        Err(ApiError::InvalidRequest {
            code: Some(ErrorCode::NOT_YOUR_MESSAGE)
        })
    ));
    let seq_7 = seq(&seqs).await;
    assert!(matches!(
        w.client.unsend_message(seq_7, ours).await,
        Err(ApiError::NotFound {
            code: ErrorCode::MESSAGE_NOT_FOUND
        })
    ));
}

#[tokio::test]
async fn read_ranges_media_flow_and_revision() {
    let (w, peer, _) = session().await;
    let ranges = w
        .client
        .get_read_ranges(std::slice::from_ref(&peer))
        .await
        .unwrap();
    assert_eq!(ranges.len(), 1);
    assert_eq!(ranges[0].chat_id.as_deref(), Some(peer.as_str()));
    let readers: Vec<&String> = ranges[0].ranges.as_ref().unwrap().keys().collect();
    assert_eq!(readers, [peer.as_str()]);

    let flow = w.client.determine_media_flow(&peer).await.unwrap();
    let map = flow.flow_map.unwrap();
    assert_eq!(map.len(), 4);
    assert_eq!(map.get(&ContentType::IMAGE), Some(&MediaMessageFlow::V2));

    assert_eq!(w.client.get_last_op_revision().await.unwrap(), 100);
}

#[tokio::test]
async fn sync_holds_until_an_operation_is_queued_or_ends_idle_with_410() {
    let (w, _, _) = session().await;
    let request = SyncRequest {
        last_revision: Some(100),
        count: Some(100),
        ..SyncRequest::default()
    };
    w.account.set_sync_hold(Duration::from_millis(200));
    let started = Instant::now();
    assert_eq!(w.client.sync(request.clone()).await.unwrap(), None);
    assert!(started.elapsed() >= Duration::from_millis(200));

    // A held request is answered as soon as an operation arrives.
    w.account.set_sync_hold(Duration::from_secs(60));
    let me = w.account.mid();
    let peer = fixtures::mid(MidKind::User, 2);
    let deliver = async {
        while w.account.sync_requests().len() < 2 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        w.account
            .deliver(fixtures::text_message(2000, &peer, &me, MidKind::User))
    };
    let (response, revision) = tokio::time::timeout(Duration::from_secs(10), async {
        tokio::join!(w.client.sync(request), deliver)
    })
    .await
    .expect("answered before the hold ends");
    assert_eq!(revision, 101);
    let ops = response
        .unwrap()
        .expect("an operation")
        .operation_response
        .unwrap()
        .operations
        .unwrap();
    assert_eq!(ops.len(), 1);
    assert_eq!(ops[0].revision, Some(101));
    assert_eq!(ops[0].r#type, Some(OpType::RECEIVE_MESSAGE));
    let message = ops[0].message.as_ref().unwrap();
    assert_eq!(message.id, Some(fixtures::message_id(2000)));
    // The message also joined its message box.
    assert_eq!(w.account.messages(&peer).last(), Some(message));
}

#[tokio::test]
async fn sync_pages_with_has_more_ops_and_full_syncs_a_forgotten_cursor() {
    let (w, _, _) = session().await;
    w.account.set_sync_hold(Duration::ZERO);
    let me = w.account.mid();
    let peer = fixtures::mid(MidKind::User, 2);
    for n in 0..150 {
        w.account
            .deliver(fixtures::text_message(3000 + n, &peer, &me, MidKind::User));
    }
    let sync = |last_revision: i64| {
        w.client.sync(SyncRequest {
            last_revision: Some(last_revision),
            count: Some(100),
            ..SyncRequest::default()
        })
    };
    let operations = |response: Option<idl::SyncResponse>| {
        response
            .expect("a response")
            .operation_response
            .expect("operations")
    };
    let revisions = |ops: &idl::OperationResponse| -> Vec<i64> {
        ops.operations
            .iter()
            .flatten()
            .map(|op| op.revision.unwrap())
            .collect()
    };

    let first = operations(sync(100).await.unwrap());
    assert_eq!(revisions(&first), (101..=200).collect::<Vec<_>>());
    assert_eq!(first.has_more_ops, Some(true));
    assert_eq!(first.global_events.unwrap().last_revision, Some(250));
    let rest = operations(sync(200).await.unwrap());
    assert_eq!(revisions(&rest), (201..=250).collect::<Vec<_>>());
    assert_eq!(rest.has_more_ops, Some(false));
    assert_eq!(sync(250).await.unwrap(), None);

    // Once the server forgot revisions up to 200, an older cursor gets a full sync; a cursor
    // at the edge of the log still gets operations.
    w.account.forget_operations_through(200);
    let full = sync(150)
        .await
        .unwrap()
        .unwrap()
        .full_sync_response
        .unwrap();
    assert_eq!(full.next_revision, Some(250));
    assert_eq!(
        full.reasons,
        Some([SyncTriggerReason::REVISION_GAP_TOO_LARGE_SERVER].into())
    );
    assert_eq!(revisions(&operations(sync(200).await.unwrap())).len(), 50);
    // A fresh cursor is older than any log.
    assert!(sync(0).await.unwrap().unwrap().full_sync_response.is_some());

    let asked: Vec<Option<i64>> = w
        .account
        .sync_requests()
        .iter()
        .map(|r| r.last_revision)
        .collect();
    assert_eq!(asked, [100, 200, 250, 150, 200, 0].map(Some).to_vec());
}

#[tokio::test]
async fn a_method_the_device_lacks_is_not_capable() {
    let (w, _, _) = session().await;
    w.server.faults().push(
        FaultRule::new(Fault::Talk(TalkError::new(
            ErrorCode::INVALID_STATE,
            "API method not capable",
        )))
        .path("/S4"),
    );
    assert_eq!(
        w.client.get_last_op_revision().await,
        Err(ApiError::NotCapable)
    );
}

#[tokio::test]
async fn e2ee_key_rpcs_return_the_account_keys() {
    let (w, peer, group) = session().await;
    let own = w.client.get_own_public_keys().await.unwrap();
    let expected: Vec<(Option<i32>, Option<Bytes>)> = w
        .account
        .identity_keys()
        .iter()
        .map(|k| (Some(k.key_id), Some(Bytes::copy_from_slice(&k.public))))
        .collect();
    assert_eq!(
        own.iter()
            .map(|k| (k.key_id, k.key_data.clone()))
            .collect::<Vec<_>>(),
        expected
    );

    let key = w
        .client
        .get_public_key(peer.mid(), 1, fixtures::key_id(1))
        .await
        .unwrap();
    assert_eq!(key.key_id, Some(fixtures::key_id(1)));
    assert!(matches!(
        w.client.get_public_key(peer.mid(), 1, 7).await,
        Err(ApiError::NotFound { .. })
    ));
    let negotiated = w.client.negotiate_public_key(peer.mid()).await.unwrap();
    assert_eq!(negotiated.public_key, Some(key));
    assert_eq!(negotiated.allowed_types.unwrap().len(), 6);

    let members = w.client.get_last_public_keys(&group).await.unwrap();
    let expected: BTreeSet<Mid> = [2, 3].map(|n| mid(&fixtures::mid(MidKind::User, n))).into();
    assert_eq!(members.into_keys().collect::<BTreeSet<_>>(), expected);

    let shared = w.client.get_group_shared_key(&group, 1, 1).await.unwrap();
    assert_eq!(shared.group_key_id, Some(1));
    assert_eq!(
        w.client.get_last_group_shared_key(&group, 1).await.unwrap(),
        shared
    );

    let me = mid(&w.account.mid());
    let registration = GroupKeyRegistration {
        key_version: 1,
        chat: group.clone(),
        members: vec![me.clone(), mid(&fixtures::mid(MidKind::User, 2))],
        key_ids: vec![fixtures::key_id(2), fixtures::key_id(1)],
        encrypted_shared_keys: vec![
            Bytes::from_static(b"wrapped-me"),
            Bytes::from_static(b"wrapped-2"),
        ],
    };
    let created = w.client.register_group_key(registration).await.unwrap();
    assert_eq!(created.group_key_id, Some(2));
    assert_eq!(
        created.encrypted_shared_key,
        Some(Bytes::from_static(b"wrapped-me"))
    );
    assert_eq!(w.account.registered_group_keys(), 1);
    assert_eq!(
        w.client.get_last_group_shared_key(&group, 1).await.unwrap(),
        created
    );
}
