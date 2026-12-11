//! The repository contract as tests, run against every [`Store`] implementation
//! ([`FakeStore`](super::FakeStore) and [`SqlStore`](super::SqlStore)) through
//! [`store_contract_tests!`].

use line_core::{
    Chat, ChatEncryption, ChatId, ClientMsgId, Contact, ContentMetadata, ContentType, DomainEvent,
    E2eeState, GroupExtra, HistoryCursor, HistoryPage, HistoryRequest, KeyFingerprint,
    MembershipChange, Message, MessageId, Mid, OutboxEntry, Outgoing, OutgoingContent,
    PlaintextConsent, PredefinedReaction, Profile, ReactionKind, ReadMarker, Redacted, SealVersion,
    SearchQuery, SendFailure, SendState, Settings, TextRange, Timestamp,
};

use super::{Store, StoreError, StoreReqSeq, SyncChange, TALK_REQ_SEQ_COUNTER, Upsert, snippet};
use crate::sync::SyncCursor;

/// A store under test, plus the one hook the contract cannot reach through the traits.
pub(crate) trait TestStore: Store + Clone + 'static {
    /// Sets the next value of a `reqSeq` counter, as if that many had been allocated.
    async fn set_next_req_seq(&self, counter: &str, next: i64);

    /// Releases what the store holds (connections) before the test ends.
    async fn close(&self);
}

/// Expands to one `#[tokio::test]` per contract test. `$open` is an async fn returning a
/// guard (kept alive for the whole test, e.g. a `TempDir`) and a fresh, empty store.
macro_rules! store_contract_tests {
    ($open:path) => {
        $crate::store::contract::store_contract_tests!(
            @tests $open,
            history_pages_backwards_oldest_first,
            chat_list_is_derived_from_details_messages_markers_and_consent,
            read_counts_derive_from_markers_that_only_move_forward,
            unsent_is_sticky_and_reactions_set_replace_and_remove,
            upserts_report_what_changed,
            search_matches_substrings_newest_first,
            search_follows_edits_and_removals,
            outbox_is_ordered_and_idempotent,
            apply_sync_persists_changes_with_the_cursor_and_drops_replays,
            account_settings_and_cursor_round_trip,
            req_seq_is_per_counter_never_reused_and_never_wraps,
            store_req_seq_issues_line_api_values_from_the_store,
            media_keys_round_trip_and_replace,
        );
    };
    (@tests $open:path, $($name:ident),* $(,)?) => {
        $(
            #[tokio::test]
            async fn $name() {
                let (_guard, store) = $open().await;
                $crate::store::contract::$name(store.clone()).await;
                $crate::store::contract::TestStore::close(&store).await;
            }
        )*
    };
}
pub(crate) use store_contract_tests;

fn mid(prefix: char, n: u64) -> Mid {
    Mid::parse(&format!("{prefix}{n:032x}")).unwrap()
}

fn chat(m: &Mid) -> ChatId {
    ChatId::new(m.clone()).unwrap()
}

fn id(n: i64) -> MessageId {
    MessageId::new(n).unwrap()
}

fn msg(n: i64, chat: &ChatId, from: &Mid, at: i64, text: &str) -> Message {
    Message {
        id: id(n),
        chat: chat.clone(),
        from: from.clone(),
        to: chat.mid().clone(),
        created_at: Timestamp::from_millis(at),
        content_type: ContentType::Text,
        text: Some(Redacted::new(text.to_owned())),
        metadata: ContentMetadata::new(),
        rich: None,
        related: None,
        reactions: Vec::new(),
        read_count: None,
        e2ee: E2eeState::Sealed(SealVersion::V2),
        unsent: false,
        client_msg_id: None,
    }
}

fn contact(m: &Mid, name: &str) -> Contact {
    Contact {
        mid: m.clone(),
        display_name: name.to_owned(),
        display_name_override: None,
        status_message: None,
        picture_path: None,
        status: line_core::ContactStatus::Friend,
        relation: None,
        favorite: false,
    }
}

fn group_chat(m: &Mid, name: &str) -> Chat {
    Chat {
        id: chat(m),
        name: name.to_owned(),
        picture_path: None,
        created_at: Some(Timestamp::from_millis(5)),
        notifications_disabled: false,
        favorite_at: None,
        group: Some(GroupExtra::default()),
    }
}

fn profile(me: &Mid) -> Profile {
    Profile {
        mid: me.clone(),
        display_name: "デモ".into(),
        status_message: None,
        picture_path: None,
        region_code: None,
    }
}

fn ids(page: &HistoryPage) -> Vec<i64> {
    page.messages.iter().map(|m| m.id.get()).collect()
}

fn query(text: &str, chat: Option<ChatId>, limit: u16) -> SearchQuery {
    SearchQuery {
        text: Redacted::new(text.to_owned()),
        chat,
        limit,
    }
}

pub(crate) async fn history_pages_backwards_oldest_first(store: impl TestStore) {
    let peer = mid('u', 2);
    let c = chat(&peer);
    for n in 1..=120 {
        // 60 and 61 share a timestamp: the id breaks the tie.
        let at = if n == 61 { 1060 } else { 1000 + n };
        store
            .upsert_message(msg(n, &c, &peer, at, "テキスト"))
            .await
            .unwrap();
    }
    let mut request = HistoryRequest {
        chat: c.clone(),
        before: None,
        limit: 50,
    };
    let first = store.history(&request).await.unwrap();
    assert_eq!(ids(&first), (71..=120).collect::<Vec<_>>());
    assert_eq!(first.older, Some(HistoryCursor::before(&first.messages[0])));

    request.before = first.older;
    let second = store.history(&request).await.unwrap();
    assert_eq!(ids(&second), (21..=70).collect::<Vec<_>>());

    request.before = second.older;
    request.limit = 0;
    let last = store.history(&request).await.unwrap();
    assert_eq!(ids(&last), (1..=20).collect::<Vec<_>>());
    assert_eq!(last.older, None);

    let unknown = HistoryRequest {
        chat: chat(&mid('u', 9)),
        before: None,
        limit: 50,
    };
    let empty = store.history(&unknown).await.unwrap();
    assert!(empty.messages.is_empty() && empty.older.is_none());
}

pub(crate) async fn chat_list_is_derived_from_details_messages_markers_and_consent(
    store: impl TestStore,
) {
    let me = mid('u', 1);
    let peer = mid('u', 2);
    let member = mid('u', 3);
    let group = mid('c', 1);
    let room = mid('r', 1);
    let (peer_chat, group_chat_id) = (chat(&peer), chat(&group));
    store.set_profile(profile(&me)).await.unwrap();

    let mut peer_contact = contact(&peer, "こぐま");
    peer_contact.favorite = true;
    store.upsert_contact(peer_contact).await.unwrap();
    let mut g = group_chat(&group, "読書会");
    g.notifications_disabled = true;
    store.upsert_chat(g).await.unwrap();
    store.upsert_chat(group_chat(&room, "")).await.unwrap();

    store
        .upsert_message(msg(1, &peer_chat, &peer, 10, "a"))
        .await
        .unwrap();
    store
        .upsert_message(msg(2, &peer_chat, &peer, 20, "b"))
        .await
        .unwrap();
    store
        .upsert_message(msg(3, &peer_chat, &me, 30, "c"))
        .await
        .unwrap();
    store
        .upsert_message(msg(4, &group_chat_id, &member, 50, "d"))
        .await
        .unwrap();
    store
        .set_read_marker(ReadMarker {
            chat: peer_chat.clone(),
            reader: me.clone(),
            up_to: id(1),
        })
        .await
        .unwrap();

    let list = store.list_entries().await.unwrap();
    let order: Vec<_> = list.iter().map(|e| e.chat.clone()).collect();
    assert_eq!(
        order,
        [group_chat_id.clone(), peer_chat.clone(), chat(&room)]
    );

    let g = &list[0];
    assert_eq!((g.name.as_str(), g.unread, g.muted), ("読書会", 1, true));
    assert_eq!(g.encryption, ChatEncryption::Unknown);
    let p = &list[1];
    assert_eq!((p.name.as_str(), p.unread, p.favorite), ("こぐま", 1, true));
    assert_eq!(p.last_message.as_ref().unwrap().id, id(3));
    assert_eq!(p.last_activity, Timestamp::from_millis(30));
    assert_eq!(list[2].last_activity, Timestamp::from_millis(5));
    assert!(list[2].last_message.is_none());

    store.set_sealable(&peer_chat, true).await.unwrap();
    store.set_sealable(&group_chat_id, false).await.unwrap();
    assert_eq!(
        store.plaintext_consent(&group_chat_id).await.unwrap(),
        PlaintextConsent::NotAsked
    );
    let entry = store.list_entry(&group_chat_id).await.unwrap().unwrap();
    assert_eq!(
        entry.encryption,
        ChatEncryption::NotSealed(PlaintextConsent::NotAsked)
    );
    store
        .set_plaintext_consent(&group_chat_id, PlaintextConsent::Granted)
        .await
        .unwrap();
    let entry = store.list_entry(&group_chat_id).await.unwrap().unwrap();
    assert_eq!(
        entry.encryption,
        ChatEncryption::NotSealed(PlaintextConsent::Granted)
    );
    let entry = store.list_entry(&peer_chat).await.unwrap().unwrap();
    assert_eq!(entry.encryption, ChatEncryption::Sealed);

    assert!(store.remove_chat(&peer_chat).await.unwrap());
    assert_eq!(store.list_entry(&peer_chat).await.unwrap(), None);
    assert_eq!(store.message(id(1)).await.unwrap(), None);
    assert_eq!(store.read_marker(&peer_chat, &me).await.unwrap(), None);
    assert!(!store.remove_chat(&peer_chat).await.unwrap());
}

pub(crate) async fn read_counts_derive_from_markers_that_only_move_forward(store: impl TestStore) {
    let me = mid('u', 1);
    let (a, b) = (mid('u', 2), mid('u', 3));
    let g = chat(&mid('c', 1));
    store.set_profile(profile(&me)).await.unwrap();
    let mut mine = msg(10, &g, &me, 10, "x");
    mine.read_count = Some(99);
    store.upsert_message(mine).await.unwrap();
    store
        .upsert_message(msg(11, &g, &me, 11, "y"))
        .await
        .unwrap();
    store
        .upsert_message(msg(12, &g, &a, 12, "z"))
        .await
        .unwrap();

    let marker = |reader: &Mid, n| ReadMarker {
        chat: g.clone(),
        reader: reader.clone(),
        up_to: id(n),
    };
    assert!(store.set_read_marker(marker(&a, 10)).await.unwrap());
    assert!(store.set_read_marker(marker(&b, 12)).await.unwrap());
    assert!(!store.set_read_marker(marker(&b, 11)).await.unwrap());
    assert_eq!(store.read_marker(&g, &b).await.unwrap(), Some(id(12)));
    // Our own marker does not count as a reader.
    store.set_read_marker(marker(&me, 12)).await.unwrap();

    let count = |n| {
        let store = store.clone();
        async move { store.message(id(n)).await.unwrap().unwrap().read_count }
    };
    assert_eq!(count(10).await, Some(2));
    assert_eq!(count(11).await, Some(1));
    assert_eq!(count(12).await, None);
    let page = store
        .history(&HistoryRequest {
            chat: g.clone(),
            before: None,
            limit: 0,
        })
        .await
        .unwrap();
    let counts: Vec<_> = page.messages.iter().map(|m| m.read_count).collect();
    assert_eq!(counts, [Some(2), Some(1), None]);
}

pub(crate) async fn unsent_is_sticky_and_reactions_set_replace_and_remove(store: impl TestStore) {
    let peer = mid('u', 2);
    let me = mid('u', 1);
    let c = chat(&peer);
    assert!(!store.mark_unsent(id(5)).await.unwrap());
    store
        .upsert_message(msg(5, &c, &peer, 1, "取り消すよ"))
        .await
        .unwrap();
    assert!(store.mark_unsent(id(5)).await.unwrap());
    assert!(!store.mark_unsent(id(5)).await.unwrap());
    // A replayed copy does not resurrect it.
    store
        .upsert_message(msg(5, &c, &peer, 1, "取り消すよ"))
        .await
        .unwrap();
    assert!(store.message(id(5)).await.unwrap().unwrap().unsent);

    let love = Some(ReactionKind::Predefined(PredefinedReaction::Love));
    let fun = Some(ReactionKind::Predefined(PredefinedReaction::Fun));
    let at = Timestamp::from_millis(7);
    assert!(
        store
            .set_reaction(id(5), &me, love.clone(), at)
            .await
            .unwrap()
    );
    assert!(!store.set_reaction(id(5), &me, love, at).await.unwrap());
    assert!(
        store
            .set_reaction(id(5), &me, fun.clone(), at)
            .await
            .unwrap()
    );
    assert!(
        store
            .set_reaction(id(5), &peer, fun.clone(), at)
            .await
            .unwrap()
    );
    let reactions = store.message(id(5)).await.unwrap().unwrap().reactions;
    assert_eq!(reactions.len(), 2);
    assert_eq!(reactions[0].from, me);
    assert_eq!(Some(reactions[0].kind.clone()), fun);
    // A copy without reactions keeps the stored ones.
    store
        .upsert_message(msg(5, &c, &peer, 1, "取り消すよ"))
        .await
        .unwrap();
    assert_eq!(
        store.message(id(5)).await.unwrap().unwrap().reactions,
        reactions
    );
    assert!(store.set_reaction(id(5), &me, None, at).await.unwrap());
    assert!(!store.set_reaction(id(5), &me, None, at).await.unwrap());
    assert!(!store.set_reaction(id(6), &me, None, at).await.unwrap());
    assert_eq!(
        store.message(id(5)).await.unwrap().unwrap().reactions.len(),
        1
    );
}

pub(crate) async fn upserts_report_what_changed(store: impl TestStore) {
    let peer = mid('u', 2);
    let c = chat(&peer);
    let mut m = msg(1, &c, &peer, 1, "本文");
    m.metadata.insert("STKID", "1");
    m.related = Some(line_core::RelatedMessage {
        id: id(9),
        relation: line_core::RelationType::Reply,
    });
    m.client_msg_id = Some(ClientMsgId::from_uuid(uuid::Uuid::from_u128(3)));
    assert_eq!(
        store.upsert_message(m.clone()).await.unwrap(),
        Upsert::Inserted
    );
    assert_eq!(
        store.upsert_message(m.clone()).await.unwrap(),
        Upsert::Unchanged
    );
    assert_eq!(store.message(id(1)).await.unwrap(), Some(m.clone()));
    let mut failed = m.clone();
    failed.text = None;
    failed.e2ee = E2eeState::CannotDecrypt {
        reason: line_core::DecryptFailure::UnknownKeyId,
    };
    assert_eq!(
        store.upsert_message(failed.clone()).await.unwrap(),
        Upsert::Updated
    );
    assert_eq!(store.message(id(1)).await.unwrap(), Some(failed));

    let k = contact(&peer, "くま");
    assert_eq!(
        store.upsert_contact(k.clone()).await.unwrap(),
        Upsert::Inserted
    );
    assert_eq!(
        store.upsert_contact(k.clone()).await.unwrap(),
        Upsert::Unchanged
    );
    let mut renamed = k.clone();
    renamed.display_name_override = Some("くまさん".into());
    renamed.relation = Some(line_core::ContactRelation::Both);
    assert_eq!(
        store.upsert_contact(renamed.clone()).await.unwrap(),
        Upsert::Updated
    );
    let other = mid('u', 9);
    assert_eq!(
        store.contacts(&[other, peer.clone()]).await.unwrap(),
        [renamed]
    );

    let group = mid('c', 4);
    let mut g = group_chat(&group, "部活");
    let extra = g.group.as_mut().unwrap();
    extra.creator = Some(peer.clone());
    extra
        .members
        .insert(peer.clone(), Timestamp::from_millis(3));
    extra
        .invitees
        .insert(mid('u', 7), Timestamp::from_millis(4));
    assert_eq!(
        store.upsert_chat(g.clone()).await.unwrap(),
        Upsert::Inserted
    );
    assert_eq!(
        store.upsert_chat(g.clone()).await.unwrap(),
        Upsert::Unchanged
    );
    assert_eq!(store.chat(&chat(&group)).await.unwrap(), Some(g.clone()));
    g.group = None;
    g.favorite_at = Some(Timestamp::from_millis(8));
    assert_eq!(store.upsert_chat(g.clone()).await.unwrap(), Upsert::Updated);
    assert_eq!(store.chat(&chat(&group)).await.unwrap(), Some(g));
}

pub(crate) async fn search_matches_substrings_newest_first(store: impl TestStore) {
    let peer = mid('u', 2);
    let other = mid('u', 3);
    let (c, d) = (chat(&peer), chat(&other));
    store
        .upsert_message(msg(1, &c, &peer, 1, "明日の会議は十時から"))
        .await
        .unwrap();
    store
        .upsert_message(msg(2, &d, &other, 2, "会議室を予約しました"))
        .await
        .unwrap();
    store
        .upsert_message(msg(3, &c, &peer, 3, "Meeting notes: MEETING"))
        .await
        .unwrap();
    let mut gone = msg(4, &c, &peer, 4, "会議は中止");
    gone.unsent = true;
    store.upsert_message(gone).await.unwrap();
    let mut sealed = msg(5, &c, &peer, 5, "");
    sealed.text = None;
    store.upsert_message(sealed).await.unwrap();
    store
        .upsert_message(msg(6, &d, &other, 6, "東京タワーで待ち合わせ"))
        .await
        .unwrap();
    store
        .upsert_message(msg(7, &d, &other, 7, "東京駅に着いた"))
        .await
        .unwrap();

    let hits = store.search(&query("会議", None, 10)).await.unwrap();
    let found: Vec<_> = hits.iter().map(|h| h.message.get()).collect();
    assert_eq!(found, [2, 1]);
    let hit = &hits[1];
    let snippet = hit.snippet.expose();
    let range = hit.matches[0];
    assert_eq!(&snippet[range.start as usize..range.end as usize], "会議");
    assert_eq!(
        (hit.chat.clone(), hit.from.clone()),
        (c.clone(), peer.clone())
    );
    assert_eq!(hit.at, Timestamp::from_millis(1));

    let in_chat = store
        .search(&query("会議", Some(d.clone()), 10))
        .await
        .unwrap();
    assert_eq!(in_chat.len(), 1);
    assert_eq!(
        store.search(&query("会議", None, 1)).await.unwrap().len(),
        1
    );
    assert!(store.search(&query("", None, 10)).await.unwrap().is_empty());
    assert!(
        store
            .search(&query("会議", None, 0))
            .await
            .unwrap()
            .is_empty()
    );

    let tower = store.search(&query("東京タワー", None, 10)).await.unwrap();
    let found: Vec<_> = tower.iter().map(|h| h.message.get()).collect();
    assert_eq!(found, [6]);
    let tokyo = store.search(&query("東京", None, 10)).await.unwrap();
    let found: Vec<_> = tokyo.iter().map(|h| h.message.get()).collect();
    assert_eq!(found, [7, 6]);

    let ascii = store.search(&query("meeting", None, 10)).await.unwrap();
    assert_eq!(ascii.len(), 1);
    assert_eq!(ascii[0].matches.len(), 2);
    assert_eq!(ascii[0].snippet.expose(), "Meeting notes: MEETING");
    // A quote or LIKE wildcard in the query is matched literally.
    assert!(
        store
            .search(&query("\"%_", None, 10))
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        store
            .search(&query("%", None, 10))
            .await
            .unwrap()
            .is_empty()
    );
}

pub(crate) async fn search_follows_edits_and_removals(store: impl TestStore) {
    let peer = mid('u', 2);
    let c = chat(&peer);
    store
        .upsert_message(msg(1, &c, &peer, 1, "旧い文面のメッセージ"))
        .await
        .unwrap();
    store
        .upsert_message(msg(1, &c, &peer, 1, "新しい文面のメッセージ"))
        .await
        .unwrap();
    assert!(
        store
            .search(&query("旧い文面", None, 10))
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        store
            .search(&query("新しい文面", None, 10))
            .await
            .unwrap()
            .len(),
        1
    );
    store.mark_unsent(id(1)).await.unwrap();
    assert!(
        store
            .search(&query("新しい文面", None, 10))
            .await
            .unwrap()
            .is_empty()
    );

    store
        .upsert_message(msg(2, &c, &peer, 2, "消えるメッセージ"))
        .await
        .unwrap();
    store.remove_chat(&c).await.unwrap();
    assert!(
        store
            .search(&query("メッセージ", None, 10))
            .await
            .unwrap()
            .is_empty()
    );
}

#[test]
fn snippets_cut_on_char_boundaries() {
    let text = format!("{}検索{}", "あ".repeat(30), "い".repeat(30));
    let (snippet, matches) = snippet(&text, "検索").unwrap();
    assert_eq!(
        snippet,
        format!("{}検索{}", "あ".repeat(20), "い".repeat(20))
    );
    assert_eq!(matches, [TextRange { start: 60, end: 66 }]);
}

fn entry(n: u128, chat: &ChatId) -> OutboxEntry {
    OutboxEntry {
        outgoing: Outgoing {
            client_msg_id: ClientMsgId::from_uuid(uuid::Uuid::from_u128(n)),
            chat: chat.clone(),
            content: OutgoingContent::Text {
                text: Redacted::new("送信".into()),
                mentions: Vec::new(),
                sticons: Vec::new(),
            },
            reply_to: None,
        },
        queued_at: Timestamp::from_millis(n as i64),
        state: SendState::Queued,
    }
}

pub(crate) async fn outbox_is_ordered_and_idempotent(store: impl TestStore) {
    let c = chat(&mid('u', 2));
    // Ids that sort the other way round: the queue keeps insertion order.
    let (one, two) = (entry(9, &c), entry(2, &c));
    let id1 = one.outgoing.client_msg_id;
    assert_eq!(store.enqueue(one.clone()).await.unwrap(), Upsert::Inserted);
    assert_eq!(store.enqueue(two.clone()).await.unwrap(), Upsert::Inserted);
    let mut again = one.clone();
    again.state = SendState::Sending;
    assert_eq!(store.enqueue(again).await.unwrap(), Upsert::Unchanged);
    assert_eq!(store.outbox().await.unwrap(), [one.clone(), two.clone()]);

    let failed = SendState::Failed {
        reason: SendFailure::Network,
    };
    let changed = store.set_outbox_state(id1, failed).await.unwrap();
    assert_eq!(changed.state, failed);
    assert_eq!(
        store.outbox_entry(id1).await.unwrap().unwrap().state,
        failed
    );

    assert!(store.remove_outbox(id1).await.unwrap());
    assert!(!store.remove_outbox(id1).await.unwrap());
    assert_eq!(
        store.set_outbox_state(id1, SendState::Queued).await,
        Err(StoreError::NotFound)
    );
    assert_eq!(store.outbox_entry(id1).await.unwrap(), None);
    assert_eq!(store.outbox().await.unwrap(), [two]);
}

pub(crate) async fn apply_sync_persists_changes_with_the_cursor_and_drops_replays(
    store: impl TestStore,
) {
    let me = mid('u', 1);
    let peer = mid('u', 2);
    let group = mid('c', 1);
    let g = chat(&group);
    store.set_profile(profile(&me)).await.unwrap();
    store
        .upsert_chat(group_chat(&group, "週末ハイキング部"))
        .await
        .unwrap();
    let at = Timestamp::from_millis(100);
    let change = |event| SyncChange { at, event };
    let changes = vec![
        change(DomainEvent::MessageUpserted(msg(
            1,
            &g,
            &peer,
            90,
            "こんにちは",
        ))),
        change(DomainEvent::ReactionChanged {
            chat: g.clone(),
            message: id(1),
            actor: me.clone(),
            reaction: Some(ReactionKind::Predefined(PredefinedReaction::Nice)),
        }),
        change(DomainEvent::Membership {
            chat: g.clone(),
            member: peer.clone(),
            change: MembershipChange::Joined,
        }),
        change(DomainEvent::KeyChanged {
            mid: peer.clone(),
            fingerprint: Some(KeyFingerprint("ab cd".into())),
        }),
        change(DomainEvent::MissedCall {
            chat: chat(&peer),
            caller: peer.clone(),
            at,
        }),
        change(DomainEvent::OwnKeyChanged),
    ];
    let cursor = SyncCursor {
        revision: 42,
        global_revision: 7,
        individual_revision: 8,
        partial_full_syncs: [(1, 11), (2, 12)].into(),
    };
    let applied = store
        .apply_sync(changes.clone(), cursor.clone())
        .await
        .unwrap();
    assert_eq!(applied.len(), 6);
    assert_eq!(store.cursor().await.unwrap(), cursor);
    let members = store
        .chat(&g)
        .await
        .unwrap()
        .unwrap()
        .group
        .unwrap()
        .members;
    assert_eq!(members.get(&peer), Some(&at));
    let reactions = store.message(id(1)).await.unwrap().unwrap().reactions;
    assert_eq!(reactions[0].at, at);

    // Replaying the same batch changes nothing; only the stateless notices remain.
    let next = SyncCursor {
        revision: 43,
        ..SyncCursor::default()
    };
    let replayed = store.apply_sync(changes, next.clone()).await.unwrap();
    assert!(matches!(
        replayed.as_slice(),
        [DomainEvent::MissedCall { .. }, DomainEvent::OwnKeyChanged]
    ));
    assert_eq!(store.cursor().await.unwrap(), next);

    let invitee = mid('u', 5);
    let membership = |member: &Mid, what| {
        change(DomainEvent::Membership {
            chat: g.clone(),
            member: member.clone(),
            change: what,
        })
    };
    let applied = store
        .apply_sync(
            vec![
                membership(&invitee, MembershipChange::Invited),
                membership(&invitee, MembershipChange::Invited),
                membership(&invitee, MembershipChange::Joined),
                membership(&peer, MembershipChange::Left),
                membership(&peer, MembershipChange::Removed { by: None }),
                change(DomainEvent::KeyChanged {
                    mid: peer.clone(),
                    fingerprint: None,
                }),
                change(DomainEvent::ProfileUpdated(profile(&me))),
                change(DomainEvent::MessageUnsent {
                    chat: g.clone(),
                    message: id(1),
                }),
                change(DomainEvent::Read(ReadMarker {
                    chat: g.clone(),
                    reader: peer.clone(),
                    up_to: id(1),
                })),
            ],
            next.clone(),
        )
        .await
        .unwrap();
    // The second invitation, the removal of a member who left and the unchanged profile
    // changed nothing.
    assert_eq!(applied.len(), 6);
    let extra = store.chat(&g).await.unwrap().unwrap().group.unwrap();
    assert_eq!(extra.members.keys().collect::<Vec<_>>(), [&invitee]);
    assert!(extra.invitees.is_empty());
    assert!(store.message(id(1)).await.unwrap().unwrap().unsent);

    let removed = store
        .apply_sync(
            vec![change(DomainEvent::ChatRemoved { chat: g.clone() })],
            next,
        )
        .await
        .unwrap();
    assert_eq!(removed.len(), 1);
    assert_eq!(store.chat(&g).await.unwrap(), None);
}

pub(crate) async fn account_settings_and_cursor_round_trip(store: impl TestStore) {
    assert_eq!(store.profile().await.unwrap(), None);
    assert_eq!(store.settings().await.unwrap(), Settings::default());
    assert_eq!(store.cursor().await.unwrap(), SyncCursor::default());

    let me = Profile {
        region_code: Some("JP".into()),
        ..profile(&mid('u', 1))
    };
    store.set_profile(me.clone()).await.unwrap();
    assert_eq!(store.profile().await.unwrap(), Some(me));
    let settings = Settings {
        notifications: false,
        font_size: 18,
        ..Settings::default()
    };
    store.set_settings(settings.clone()).await.unwrap();
    assert_eq!(store.settings().await.unwrap(), settings);
}

pub(crate) async fn req_seq_is_per_counter_never_reused_and_never_wraps(store: impl TestStore) {
    let shared = store.clone();
    assert_eq!(store.next_req_seq("talk").await.unwrap(), 0);
    assert_eq!(shared.next_req_seq("talk").await.unwrap(), 1);
    assert_eq!(store.next_req_seq("obs").await.unwrap(), 0);
    assert_eq!(store.next_req_seq("talk").await.unwrap(), 2);

    store.set_next_req_seq("talk", i64::from(i32::MAX)).await;
    assert_eq!(store.next_req_seq("talk").await.unwrap(), i32::MAX);
    assert_eq!(
        store.next_req_seq("talk").await,
        Err(StoreError::ReqSeqExhausted("talk".into()))
    );
    assert_eq!(
        store.next_req_seq("talk").await,
        Err(StoreError::ReqSeqExhausted("talk".into()))
    );
}

pub(crate) async fn store_req_seq_issues_line_api_values_from_the_store(store: impl TestStore) {
    use line_api::ReqSeq;

    // Values already allocated (e.g. before a restart) are never issued again.
    store.next_req_seq(TALK_REQ_SEQ_COUNTER).await.unwrap();
    store.next_req_seq(TALK_REQ_SEQ_COUNTER).await.unwrap();

    let source = StoreReqSeq::talk(store.clone());
    let first = ReqSeq::next(&source).await.unwrap();
    let second = ReqSeq::next(&StoreReqSeq::talk(store.clone()))
        .await
        .unwrap();
    assert_eq!((first.get(), second.get()), (2, 3));
    assert!(second > first);
    // The adapter consumed the store's counter: a direct allocation continues after it.
    assert_eq!(store.next_req_seq(TALK_REQ_SEQ_COUNTER).await.unwrap(), 4);
    // Other counters are independent.
    let obs = StoreReqSeq::new(store.clone(), "obs");
    assert_eq!(ReqSeq::next(&obs).await.unwrap().get(), 0);

    store
        .set_next_req_seq(TALK_REQ_SEQ_COUNTER, i64::from(i32::MAX) + 1)
        .await;
    assert_eq!(
        ReqSeq::next(&source).await,
        Err(StoreError::ReqSeqExhausted(TALK_REQ_SEQ_COUNTER.into()))
    );
}

pub(crate) async fn media_keys_round_trip_and_replace(store: impl TestStore) {
    use line_protocol::e2ee::Secret32;

    let key = |byte| Secret32::from_bytes([byte; 32]);
    store.put_media_key(id(7), &key(1)).await.unwrap();
    let stored = store.media_key(id(7)).await.unwrap().unwrap();
    assert_eq!(stored.expose(), &[1; 32]);

    store.put_media_key(id(7), &key(2)).await.unwrap();
    let replaced = store.media_key(id(7)).await.unwrap().unwrap();
    assert_eq!(replaced.expose(), &[2; 32]);
    assert!(store.media_key(id(8)).await.unwrap().is_none());
}
