//! The [`E2eeRepo`](super::E2eeRepo) contract as tests, run against [`FakeStore`](super::FakeStore)
//! and [`SqlStore`](super::SqlStore) through [`e2ee_contract_tests!`].

use line_core::{ChatId, DomainEvent, KeyFingerprint, MessageId, Mid, Timestamp};
use line_protocol::e2ee::{KeyId, Secret32};

use super::contract::TestStore;
use super::{ReplayCheck, SyncChange};
use crate::sync::SyncCursor;

/// A store under test, plus what the E2EE contract cannot read through the traits.
pub(crate) trait TestE2eeStore: TestStore {
    /// The `first_seen_at` of peer key `(mid, key_id)`.
    async fn peer_key_first_seen(&self, mid: &Mid, key_id: KeyId) -> Option<Timestamp>;
}

/// Expands to one `#[tokio::test]` per E2EE contract test; `$open` as in
/// [`store_contract_tests!`](super::contract::store_contract_tests).
macro_rules! e2ee_contract_tests {
    ($open:path) => {
        $crate::store::contract_e2ee::e2ee_contract_tests!(
            @tests $open,
            peer_keys_are_exact_per_key_id_and_keep_first_seen,
            key_change_replaces_tofu_and_fingerprint,
            group_keys_are_per_generation,
            nonces_start_at_one_per_chat,
            replay_is_new_same_or_replay_until_pruned,
        );
    };
    (@tests $open:path, $($name:ident),* $(,)?) => {
        $(
            #[tokio::test]
            async fn $name() {
                let (_guard, store) = $open().await;
                $crate::store::contract_e2ee::$name(store.clone()).await;
                $crate::store::contract::TestStore::close(&store).await;
            }
        )*
    };
}
pub(crate) use e2ee_contract_tests;

fn user(n: u64) -> Mid {
    Mid::parse(&format!("u{n:032x}")).unwrap()
}

fn group(n: u64) -> ChatId {
    ChatId::parse(&format!("c{n:032x}")).unwrap()
}

fn id(n: i64) -> MessageId {
    MessageId::new(n).unwrap()
}

fn at(millis: i64) -> Timestamp {
    Timestamp::from_millis(millis)
}

/// `KeyChanged` for `mid` applied through `apply_sync`: `true` when it changed the stored
/// fingerprint.
async fn applies_key_changed(store: &impl TestStore, mid: &Mid, fingerprint: &str) -> bool {
    let change = SyncChange {
        at: at(1),
        event: DomainEvent::KeyChanged {
            mid: mid.clone(),
            fingerprint: Some(KeyFingerprint(fingerprint.into())),
        },
    };
    !store
        .apply_sync(vec![change], SyncCursor::default())
        .await
        .unwrap()
        .is_empty()
}

pub(crate) async fn peer_keys_are_exact_per_key_id_and_keep_first_seen(store: impl TestE2eeStore) {
    let (a, b) = (user(1), user(2));
    store.put_peer_key(&a, 1, &[1; 32], at(100)).await.unwrap();
    // Key ids are small per-account counters: another peer's key 1 is a different key.
    store.put_peer_key(&b, 1, &[2; 32], at(200)).await.unwrap();
    assert_eq!(store.peer_key(&a, 1).await.unwrap(), Some([1; 32]));
    assert_eq!(store.peer_key(&b, 1).await.unwrap(), Some([2; 32]));
    assert_eq!(store.peer_key(&a, 2).await.unwrap(), None);

    store.put_peer_key(&a, 1, &[1; 32], at(300)).await.unwrap();
    assert_eq!(store.peer_key_first_seen(&a, 1).await, Some(at(100)));
}

pub(crate) async fn key_change_replaces_tofu_and_fingerprint(store: impl TestE2eeStore) {
    let peer = user(1);
    assert_eq!(store.tofu_key(&peer).await.unwrap(), None);

    let first = KeyFingerprint("aaaa".into());
    store
        .record_key_change(&peer, 1, &[1; 32], &first, at(100))
        .await
        .unwrap();
    assert_eq!(store.tofu_key(&peer).await.unwrap(), Some((1, [1; 32])));

    let second = KeyFingerprint("bbbb".into());
    store
        .record_key_change(&peer, 2, &[2; 32], &second, at(200))
        .await
        .unwrap();
    assert_eq!(store.tofu_key(&peer).await.unwrap(), Some((2, [2; 32])));
    // The latest fingerprint is the one `apply_sync` compares a `KeyChanged` with.
    assert!(!applies_key_changed(&store, &peer, "bbbb").await);
    assert!(applies_key_changed(&store, &peer, "aaaa").await);
}

pub(crate) async fn group_keys_are_per_generation(store: impl TestE2eeStore) {
    let chat = group(1);
    store
        .put_group_key(&chat, 1, &Secret32::from_bytes([1; 32]), at(100))
        .await
        .unwrap();
    // A cached generation never answers for another one.
    assert!(store.group_key(&chat, 2).await.unwrap().is_none());
    store
        .put_group_key(&chat, 2, &Secret32::from_bytes([2; 32]), at(200))
        .await
        .unwrap();

    let one = store.group_key(&chat, 1).await.unwrap().unwrap();
    let two = store.group_key(&chat, 2).await.unwrap().unwrap();
    assert_eq!((one.expose(), two.expose()), (&[1; 32], &[2; 32]));
    assert!(store.group_key(&group(2), 1).await.unwrap().is_none());
}

pub(crate) async fn nonces_start_at_one_per_chat(store: impl TestE2eeStore) {
    let (a, b) = (group(1), group(2));
    for expected in 1..=3 {
        assert_eq!(store.next_nonce(&a).await.unwrap(), expected);
    }
    assert_eq!(store.next_nonce(&b).await.unwrap(), 1);
}

pub(crate) async fn replay_is_new_same_or_replay_until_pruned(store: impl TestE2eeStore) {
    let (chat, from, other) = (group(1), user(1), user(2));
    let check = |from: Mid, salt: &'static [u8], message: i64, seen: i64| {
        let (store, chat) = (store.clone(), chat.clone());
        async move {
            store
                .check_replay(&chat, &from, salt, id(message), at(seen))
                .await
                .unwrap()
        }
    };

    assert_eq!(
        check(from.clone(), b"salt-1", 1, 100).await,
        ReplayCheck::New
    );
    // The same message fetched again (history, a resync) is not a replay.
    assert_eq!(
        check(from.clone(), b"salt-1", 1, 150).await,
        ReplayCheck::Same
    );
    assert_eq!(
        check(from.clone(), b"salt-1", 2, 150).await,
        ReplayCheck::Replay
    );
    assert_eq!(check(other, b"salt-1", 3, 150).await, ReplayCheck::New);
    assert_eq!(
        check(from.clone(), b"salt-2", 4, 300).await,
        ReplayCheck::New
    );

    store.prune_replay(at(200)).await.unwrap();
    assert_eq!(
        check(from.clone(), b"salt-1", 2, 400).await,
        ReplayCheck::New
    );
    assert_eq!(check(from, b"salt-2", 5, 400).await, ReplayCheck::Replay);
}
