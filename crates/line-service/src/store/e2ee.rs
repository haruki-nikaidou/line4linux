//! [`E2eeRepo`]: the Letter Sealing state the key store persists (`e2ee.md` §16, §17.3).

use line_core::{ChatId, KeyFingerprint, MessageId, Mid, Timestamp};
use line_protocol::e2ee::{KeyId, Secret32};

use super::StoreError;

/// What [`E2eeRepo::check_replay`] found for a `(chat, sender, salt)` triple.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplayCheck {
    /// Never seen: recorded now.
    New,
    /// Seen before for this same message (the message was fetched again).
    Same,
    /// Seen before for another message: a possible replay (`e2ee.md` §16 D6).
    Replay,
}

/// Peer keys, TOFU state, group keys, nonce counters and replay records.
///
/// Invariants:
///
/// - Peer keys are keyed by the exact `(mid, keyId)`; storing one again keeps its
///   `first_seen_at` and updates `fetched_at`.
/// - [`record_key_change`](E2eeRepo::record_key_change) replaces the peer's TOFU key and its
///   latest fingerprint (the `KeyChanged` state of
///   [`apply_sync`](super::SyncRepo::apply_sync)) in one transaction.
/// - Group keys are keyed by generation `(chat, groupKeyId)`, never by chat alone.
/// - [`next_nonce`](E2eeRepo::next_nonce) hands out 1, 2, 3, … per chat, persisted before it
///   returns and never reset, also not by `remove_chat`.
pub trait E2eeRepo: Send + Sync {
    /// The public key `key_id` of `mid`, if stored.
    fn peer_key(
        &self,
        mid: &Mid,
        key_id: KeyId,
    ) -> impl Future<Output = Result<Option<[u8; 32]>, StoreError>> + Send;

    /// Stores the public key `key_id` of `mid`, fetched at `at`.
    fn put_peer_key(
        &self,
        mid: &Mid,
        key_id: KeyId,
        public: &[u8; 32],
        at: Timestamp,
    ) -> impl Future<Output = Result<(), StoreError>> + Send;

    /// The key this client trusts for `mid` (TOFU, `e2ee.md` §16 D5), if any.
    fn tofu_key(
        &self,
        mid: &Mid,
    ) -> impl Future<Output = Result<Option<(KeyId, [u8; 32])>, StoreError>> + Send;

    /// Trusts `public` (`key_id`) for `mid` from `at` on and stores `fingerprint` as the
    /// peer's latest one.
    fn record_key_change(
        &self,
        mid: &Mid,
        key_id: KeyId,
        public: &[u8; 32],
        fingerprint: &KeyFingerprint,
        at: Timestamp,
    ) -> impl Future<Output = Result<(), StoreError>> + Send;

    /// The unwrapped group key `group_key_id` of `chat`, if stored.
    fn group_key(
        &self,
        chat: &ChatId,
        group_key_id: KeyId,
    ) -> impl Future<Output = Result<Option<Secret32>, StoreError>> + Send;

    /// Stores the unwrapped group key `group_key_id` of `chat`, fetched at `at`.
    fn put_group_key(
        &self,
        chat: &ChatId,
        group_key_id: KeyId,
        key: &Secret32,
        at: Timestamp,
    ) -> impl Future<Output = Result<(), StoreError>> + Send;

    /// The next v2 nonce counter of `chat`, starting at 1; the following value is persisted
    /// before this one is returned.
    fn next_nonce(&self, chat: &ChatId) -> impl Future<Output = Result<u64, StoreError>> + Send;

    /// Looks up `(chat, from, salt)`; records it for `message` at `at` when it is new.
    fn check_replay(
        &self,
        chat: &ChatId,
        from: &Mid,
        salt: &[u8],
        message: MessageId,
        at: Timestamp,
    ) -> impl Future<Output = Result<ReplayCheck, StoreError>> + Send;

    /// Forgets the replay records seen before `before`.
    fn prune_replay(
        &self,
        before: Timestamp,
    ) -> impl Future<Output = Result<(), StoreError>> + Send;
}
