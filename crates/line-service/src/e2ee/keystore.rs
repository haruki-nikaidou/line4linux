//! [`KeyStore`]: our identity keychain, peer and group keys, TOFU state and the send-side
//! key plan ([`SealKeys`]).
//!
//! Research: `docs/src/prepare/e2ee.md` §4.4 (our key replaced on the phone), §7.4 (key
//! selection), §8.3 (version choice), §9 (group keys), §16 D3–D6 (exact key ids, TOFU,
//! replay). The receive half is in [`receive`](super::receive).

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use aws_lc_rs::constant_time::verify_slices_are_equal;
use line_api::{ApiError, E2eeKeyApi, GroupKeyRegistration};
use line_core::{AppEvent, ChatId, ChatKind, DecryptFailure, DomainEvent, Mid, Timestamp};
use line_protocol::e2ee::{
    E2eeError, KeyChain, KeyId, KeyPair, KeychainError, SealVersion, Secret32, generate_group_key,
    group_shared_secret, group_shared_secret_unclamped, unwrap_group_key, wrap_group_key, x25519,
};
use line_protocol::idl;
use tokio::sync::broadcast;
use tokio::time::Instant;
use tracing::{debug, warn};

use super::{
    Invalidate, KeyError, KeyPipeline, NotSealable, SealKey, SealKeys, SealPlan, decode_keychain,
    fingerprint,
};
use crate::secret::{AccountId, SecretError, SecretKind, SecretStore};
use crate::store::{Store, StoreError};
use crate::sync::SyncError;

/// How long a `negotiateE2EEPublicKey` answer is reused for sends to that peer.
pub const NEGOTIATION_TTL: Duration = Duration::from_secs(3600);
/// How long replay records are kept (`e2ee.md` §16 D6); older ones are pruned at load.
pub const REPLAY_RETENTION: Duration = Duration::from_secs(90 * 24 * 3600);
/// The most member keys one group key may be wrapped for; the server refuses more with
/// `E2EE_*` 100 (`e2ee.md` §9.4).
pub const MAX_GROUP_KEY_MEMBERS: usize = 50;

/// `keyVersion` of `getE2EEPublicKey`.
const PUBLIC_KEY_VERSION: i32 = 1;
/// `keyVersion` of `getE2EEGroupSharedKey` and `getLastE2EEGroupSharedKey`.
const GROUP_KEY_VERSION: i32 = 2;
/// `keyVersion` of `registerE2EEGroupKey` (`e2ee.md` §9.1).
const REGISTER_KEY_VERSION: i32 = 1;

/// A failure a later retry may fix: a key RPC or the key tables failed.
#[derive(Debug)]
pub(super) enum Hard {
    Api(ApiError),
    Store(StoreError),
}

impl From<ApiError> for Hard {
    fn from(error: ApiError) -> Self {
        Hard::Api(error)
    }
}

impl From<StoreError> for Hard {
    fn from(error: StoreError) -> Self {
        Hard::Store(error)
    }
}

impl From<Hard> for SyncError {
    fn from(error: Hard) -> Self {
        match error {
            Hard::Api(error) => SyncError::Api(error),
            Hard::Store(error) => SyncError::Store(error),
        }
    }
}

impl From<Hard> for KeyError {
    fn from(error: Hard) -> Self {
        match error {
            Hard::Api(error) => KeyError::Api(error),
            Hard::Store(error) => KeyError::Store(error),
        }
    }
}

/// A key lookup: `Ok(Err(_))` is a lasting reason the message cannot be opened.
pub(super) type Lookup<T> = Result<Result<T, DecryptFailure>, Hard>;

/// Now, as a [`Timestamp`].
pub(super) fn now() -> Timestamp {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));
    Timestamp::from_millis(millis)
}

/// The Letter Sealing version of a `specVersion`: 1 is v1, 2 and later v2, anything else
/// is no Letter Sealing.
fn seal_version(spec_version: Option<i32>) -> Option<SealVersion> {
    match spec_version? {
        1 => Some(SealVersion::V1),
        v if v >= 2 => Some(SealVersion::V2),
        _ => None,
    }
}

fn allowed_types(types: Option<&BTreeSet<idl::ContentType>>) -> BTreeSet<i32> {
    types.into_iter().flatten().map(|ty| ty.0).collect()
}

/// A 32-byte X25519 public key with its id, as the server sent it.
fn wire_key(key: &idl::E2EEPublicKey) -> Option<(KeyId, [u8; 32])> {
    Some((key.key_id?, key.key_data.as_deref()?.try_into().ok()?))
}

/// What `negotiateE2EEPublicKey` said about a peer.
#[derive(Debug, Clone)]
enum Negotiated {
    /// No Letter Sealing (`specVersion` ≤ 0, no key, or no such peer key).
    Disabled,
    Key {
        key_id: KeyId,
        public: [u8; 32],
        version: SealVersion,
        allowed_types: BTreeSet<i32>,
    },
}

/// The group key sends to a chat use.
#[derive(Debug, Clone)]
struct LatestGroupKey {
    group_key_id: KeyId,
    key: Secret32,
    version: SealVersion,
    allowed_types: BTreeSet<i32>,
}

#[derive(Debug, Default)]
struct Cache {
    negotiated: HashMap<Mid, (Instant, Negotiated)>,
    latest_group_keys: HashMap<ChatId, LatestGroupKey>,
    /// Chats whose next plan registers a new group key (`E2EE_RECREATE_GROUP_KEY`, 99).
    recreate: HashSet<ChatId>,
    not_allowed: HashSet<ChatId>,
}

pub(super) struct Inner<A, S> {
    pub(super) me: Mid,
    chain: Option<KeyChain>,
    pub(super) api: A,
    pub(super) store: S,
    events: broadcast::Sender<AppEvent>,
    own_key_notice: AtomicBool,
    cache: Mutex<Cache>,
    /// Serializes fetching and registering group keys for sends, so concurrent sends to
    /// one group register at most one key.
    group_plans: tokio::sync::Mutex<()>,
}

/// The E2EE key store of one session (`e2ee.md` §18): our keychain, peer keys by exact
/// `(mid, keyId)`, group keys by generation, TOFU and replay state, and the send-side plan.
/// Clones share everything.
pub struct KeyStore<A, S> {
    pub(super) inner: Arc<Inner<A, S>>,
}

impl<A, S> Clone for KeyStore<A, S> {
    fn clone(&self) -> Self {
        KeyStore {
            inner: Arc::clone(&self.inner),
        }
    }
}

impl<A: E2eeKeyApi, S: Store> KeyStore<A, S> {
    /// A key store for `me`. `chain` is the keychain handed over at login; `None` runs the
    /// session without Letter Sealing (`e2ee.md` §4.4). Key-change notices go to `events`.
    pub fn new(
        me: Mid,
        chain: Option<KeyChain>,
        api: A,
        store: S,
        events: broadcast::Sender<AppEvent>,
    ) -> Self {
        KeyStore {
            inner: Arc::new(Inner {
                me,
                chain,
                api,
                store,
                events,
                own_key_notice: AtomicBool::new(false),
                cache: Mutex::new(Cache::default()),
                group_plans: tokio::sync::Mutex::new(()),
            }),
        }
    }

    /// The key store of `account`: its keychain from the keyring item `e2ee-self` (none:
    /// no Letter Sealing), with replay records older than [`REPLAY_RETENTION`] pruned. A
    /// malformed item fails with [`SecretError::Backend`].
    pub async fn load<R: SecretStore>(
        me: Mid,
        account: &AccountId,
        secrets: &R,
        api: A,
        store: S,
        events: broadcast::Sender<AppEvent>,
    ) -> Result<Self, KeyError> {
        let chain = match secrets.get(account, SecretKind::E2eeSelf).await? {
            Some(secret) => Some(
                decode_keychain(&secret)
                    .map_err(|error| SecretError::Backend(error.to_string()))?,
            ),
            None => None,
        };
        let retention = i64::try_from(REPLAY_RETENTION.as_millis()).unwrap_or(i64::MAX);
        store
            .prune_replay(Timestamp::from_millis(
                now().millis().saturating_sub(retention),
            ))
            .await?;
        Ok(Self::new(me, chain, api, store, events))
    }

    /// The receive pipeline that opens sealed messages with these keys.
    pub fn pipeline(&self) -> KeyPipeline<A, S> {
        KeyPipeline { keys: self.clone() }
    }

    fn cache(&self) -> MutexGuard<'_, Cache> {
        self.inner
            .cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn emit(&self, event: DomainEvent) {
        // Nobody listening is fine: the event is a notice, the state is stored.
        let _ = self.inner.events.send(AppEvent::Domain(event));
    }

    /// Our key pair `key_id`. An id newer than our current key means the phone replaced our
    /// key: that is reported once per process as `OwnKeyChanged` (re-login notice).
    pub(super) fn own_key(&self, key_id: KeyId) -> Result<&KeyPair, DecryptFailure> {
        let chain = self
            .inner
            .chain
            .as_ref()
            .ok_or(DecryptFailure::MissingKey)?;
        if let Some(key) = chain.keys.iter().find(|key| key.key_id == key_id) {
            return Ok(key);
        }
        if key_id > chain.current_key_id && !self.inner.own_key_notice.swap(true, Ordering::Relaxed)
        {
            warn!(
                key_id,
                "a message is sealed for a newer key of ours: log in again"
            );
            self.emit(DomainEvent::OwnKeyChanged);
        }
        Err(DecryptFailure::UnknownKeyId)
    }

    /// The public key `key_id` of `mid` (ours from the keychain), fetched by exact id and
    /// cached in the store.
    pub(super) async fn public_key(&self, mid: &Mid, key_id: KeyId) -> Lookup<[u8; 32]> {
        if *mid == self.inner.me {
            return Ok(self.own_key(key_id).map(|key| key.public));
        }
        if let Some(public) = self.inner.store.peer_key(mid, key_id).await? {
            return Ok(Ok(public));
        }
        let key = match self
            .inner
            .api
            .get_public_key(mid, PUBLIC_KEY_VERSION, key_id)
            .await
        {
            Ok(key) => key,
            Err(ApiError::NotFound { .. }) => return Ok(Err(DecryptFailure::MissingKey)),
            Err(error) => return Err(error.into()),
        };
        match wire_key(&key) {
            Some((id, public)) if id == key_id => {
                self.inner
                    .store
                    .put_peer_key(mid, key_id, &public, now())
                    .await?;
                Ok(Ok(public))
            }
            _ => Ok(Err(DecryptFailure::MissingKey)),
        }
    }

    /// Unwraps a group key the server sent: our private key `receiverKeyId` and the
    /// creator's public key `creatorKeyId` (`e2ee.md` §9.2).
    async fn unwrap(&self, shared: &idl::E2EEGroupSharedKey) -> Lookup<Secret32> {
        let (Some(receiver_key_id), Some(creator_key_id), Some(wrapped)) = (
            shared.receiver_key_id,
            shared.creator_key_id,
            shared.encrypted_shared_key.as_deref(),
        ) else {
            return Ok(Err(DecryptFailure::Malformed));
        };
        let Some(creator) = shared.creator.as_deref().and_then(|c| Mid::parse(c).ok()) else {
            return Ok(Err(DecryptFailure::Malformed));
        };
        let private = match self.own_key(receiver_key_id) {
            Ok(key) => &key.private,
            Err(failure) => return Ok(Err(failure)),
        };
        let creator_public = match self.public_key(&creator, creator_key_id).await? {
            Ok(public) => public,
            Err(failure) => return Ok(Err(failure)),
        };
        Ok(unwrap_group_key(private, &creator_public, wrapped)
            .map_err(|_| DecryptFailure::Malformed))
    }

    /// Group key generation `group_key_id` of `chat`: stored, else fetched by that exact id
    /// and unwrapped. A cached generation never answers for another one.
    pub(super) async fn group_key(&self, chat: &ChatId, group_key_id: KeyId) -> Lookup<Secret32> {
        if let Some(key) = self.inner.store.group_key(chat, group_key_id).await? {
            return Ok(Ok(key));
        }
        let shared = match self
            .inner
            .api
            .get_group_shared_key(chat, GROUP_KEY_VERSION, group_key_id)
            .await
        {
            Ok(shared) => shared,
            Err(ApiError::NotFound { .. }) => return Ok(Err(DecryptFailure::MissingKey)),
            Err(error) => return Err(error.into()),
        };
        if shared.group_key_id != Some(group_key_id) {
            return Ok(Err(DecryptFailure::MissingKey));
        }
        let key = match self.unwrap(&shared).await? {
            Ok(key) => key,
            Err(failure) => return Ok(Err(failure)),
        };
        self.inner
            .store
            .put_group_key(chat, group_key_id, &key, now())
            .await?;
        Ok(Ok(key))
    }

    /// TOFU (`e2ee.md` §16 D5): the first key seen for `peer` is trusted silently; a newer
    /// key id, or other bytes under the same id, replaces it and emits `KeyChanged` with
    /// the new fingerprint. An older id (a message sealed before a rotation) changes
    /// nothing.
    pub(super) async fn observe_key(
        &self,
        peer: &Mid,
        key_id: KeyId,
        public: &[u8; 32],
    ) -> Result<(), StoreError> {
        let store = &self.inner.store;
        let trusted = store.tofu_key(peer).await?;
        let changed = matches!(trusted, Some((trusted_id, trusted))
            if key_id > trusted_id || (key_id == trusted_id && trusted != *public));
        if trusted.is_some() && !changed {
            return Ok(());
        }
        let fingerprint = fingerprint(public);
        store
            .record_key_change(peer, key_id, public, &fingerprint, now())
            .await?;
        if changed {
            debug!(peer = %peer, key_id, "a peer's key changed");
            self.emit(DomainEvent::KeyChanged {
                mid: peer.clone(),
                fingerprint: Some(fingerprint),
            });
        }
        Ok(())
    }

    /// Our current key pair.
    fn current_key(chain: &KeyChain) -> Result<&KeyPair, KeyError> {
        chain
            .keys
            .iter()
            .find(|key| key.key_id == chain.current_key_id)
            .ok_or(KeyError::Crypto(E2eeError::Keychain(
                KeychainError::CurrentKeyMissing(chain.current_key_id),
            )))
    }

    /// The plan for a 1:1 chat with `peer` (`e2ee.md` §8.3): the negotiated key, reused
    /// for [`NEGOTIATION_TTL`].
    async fn plan_peer(&self, peer: &Mid, current: &KeyPair) -> Result<SealPlan, KeyError> {
        let cached = self
            .cache()
            .negotiated
            .get(peer)
            .filter(|(expires, _)| Instant::now() < *expires)
            .map(|(_, negotiated)| negotiated.clone());
        let negotiated = match cached {
            Some(negotiated) => negotiated,
            None => {
                let negotiated = self.negotiate(peer).await?;
                self.cache().negotiated.insert(
                    peer.clone(),
                    (Instant::now() + NEGOTIATION_TTL, negotiated.clone()),
                );
                negotiated
            }
        };
        let Negotiated::Key {
            key_id,
            public,
            version,
            allowed_types,
        } = negotiated
        else {
            return Ok(SealPlan::NotSealable(NotSealable::PeerDisabled));
        };
        Ok(SealPlan::Sealed(SealKey {
            version,
            secret: x25519(&current.private, &public)?,
            sender_key_id: current.key_id,
            receiver_key_id: key_id,
            allowed_types,
        }))
    }

    /// Asks the server for `peer`'s current key; runs TOFU on it and stores it.
    async fn negotiate(&self, peer: &Mid) -> Result<Negotiated, KeyError> {
        let result = match self.inner.api.negotiate_public_key(peer).await {
            Ok(result) => result,
            Err(ApiError::NotFound { .. }) => return Ok(Negotiated::Disabled),
            Err(error) => return Err(error.into()),
        };
        let (Some(version), Some((key_id, public))) = (
            seal_version(result.spec_version),
            result.public_key.as_ref().and_then(wire_key),
        ) else {
            return Ok(Negotiated::Disabled);
        };
        self.observe_key(peer, key_id, &public).await?;
        self.inner
            .store
            .put_peer_key(peer, key_id, &public, now())
            .await?;
        Ok(Negotiated::Key {
            key_id,
            public,
            version,
            allowed_types: allowed_types(result.allowed_types.as_ref()),
        })
    }

    /// The plan for group or room `chat`: its latest group key, registering one when the
    /// server has none or after [`Invalidate::GroupKey`] (`e2ee.md` §9.1–§9.3).
    async fn plan_group(&self, chat: &ChatId, current: &KeyPair) -> Result<SealPlan, KeyError> {
        let _serial = self.inner.group_plans.lock().await;
        let (cached, recreate) = {
            let cache = self.cache();
            (
                cache.latest_group_keys.get(chat).cloned(),
                cache.recreate.contains(chat),
            )
        };
        let latest = match cached {
            Some(latest) => latest,
            None => {
                let latest = if recreate {
                    self.register(chat, current).await?
                } else {
                    self.fetch_latest(chat, current).await?
                };
                match latest {
                    Ok(latest) => latest,
                    Err(reason) => return Ok(SealPlan::NotSealable(reason)),
                }
            }
        };
        // The official apps run X25519 over the whole group key without clamping (e2ee.md
        // §4.5); for a clamped key that is the standard result.
        let secret = match group_shared_secret_unclamped(&latest.key, &current.public)? {
            Some(secret) => secret,
            None => group_shared_secret(&latest.key, &current.public)?,
        };
        Ok(SealPlan::Sealed(SealKey {
            version: latest.version,
            secret,
            sender_key_id: current.key_id,
            receiver_key_id: latest.group_key_id,
            allowed_types: latest.allowed_types,
        }))
    }

    /// `getLastE2EEGroupSharedKey`, unwrapped and cached; registers a key on `NOT_FOUND`.
    async fn fetch_latest(
        &self,
        chat: &ChatId,
        current: &KeyPair,
    ) -> Result<Result<LatestGroupKey, NotSealable>, KeyError> {
        let shared = match self
            .inner
            .api
            .get_last_group_shared_key(chat, GROUP_KEY_VERSION)
            .await
        {
            Ok(shared) => shared,
            Err(ApiError::NotFound { .. }) => return self.register(chat, current).await,
            Err(error) => return Err(error.into()),
        };
        let latest = self.accept(chat, &shared, None).await?;
        Ok(Ok(latest))
    }

    /// Unwraps `shared` (and checks it equals `expected` when we just registered it),
    /// stores it and makes it the chat's latest group key.
    async fn accept(
        &self,
        chat: &ChatId,
        shared: &idl::E2EEGroupSharedKey,
        expected: Option<&Secret32>,
    ) -> Result<LatestGroupKey, KeyError> {
        let unusable = KeyError::Crypto(E2eeError::MalformedChunks);
        let Some(group_key_id) = shared.group_key_id else {
            return Err(unusable);
        };
        let key = match self.unwrap(shared).await? {
            Ok(key) => key,
            Err(failure) => {
                warn!(chat = %chat, group_key_id, ?failure, "the group key cannot be unwrapped");
                return Err(unusable);
            }
        };
        if let Some(expected) = expected
            && verify_slices_are_equal(key.expose(), expected.expose()).is_err()
        {
            return Err(unusable);
        }
        self.inner
            .store
            .put_group_key(chat, group_key_id, &key, now())
            .await?;
        let latest = LatestGroupKey {
            group_key_id,
            key,
            version: seal_version(shared.spec_version).unwrap_or(SealVersion::V2),
            allowed_types: allowed_types(shared.allowed_types.as_ref()),
        };
        let mut cache = self.cache();
        cache.recreate.remove(chat);
        cache.latest_group_keys.insert(chat.clone(), latest.clone());
        Ok(latest)
    }

    /// Registers a new group key for every member key (`e2ee.md` §9.1), wrapped with our
    /// current key; we are added when the server leaves us out.
    async fn register(
        &self,
        chat: &ChatId,
        current: &KeyPair,
    ) -> Result<Result<LatestGroupKey, NotSealable>, KeyError> {
        let me = &self.inner.me;
        let mut members = Vec::new();
        for (mid, key) in self.inner.api.get_last_public_keys(chat).await? {
            if mid == *me {
                continue;
            }
            let Some((key_id, public)) = wire_key(&key) else {
                return Ok(Err(NotSealable::MemberWithoutKey));
            };
            members.push((mid, key_id, public));
        }
        members.push((me.clone(), current.key_id, current.public));

        let joined = self.inner.store.chat(chat).await?;
        let missing = joined
            .iter()
            .filter_map(|chat| chat.group.as_ref())
            .flat_map(|group| group.members.keys())
            .any(|member| !members.iter().any(|(mid, ..)| mid == member));
        if missing {
            return Ok(Err(NotSealable::MemberWithoutKey));
        }
        if members.len() > MAX_GROUP_KEY_MEMBERS {
            return Ok(Err(NotSealable::TooManyMembers));
        }

        let group_key = generate_group_key()?;
        let mut registration = GroupKeyRegistration {
            key_version: REGISTER_KEY_VERSION,
            chat: chat.clone(),
            members: Vec::with_capacity(members.len()),
            key_ids: Vec::with_capacity(members.len()),
            encrypted_shared_keys: Vec::with_capacity(members.len()),
        };
        for (mid, key_id, public) in members {
            let wrapped = wrap_group_key(&current.private, &public, &group_key)?;
            registration.members.push(mid);
            registration.key_ids.push(key_id);
            registration
                .encrypted_shared_keys
                .push(wrapped.to_vec().into());
        }
        let shared = self.inner.api.register_group_key(registration).await?;
        debug!(chat = %chat, group_key_id = ?shared.group_key_id, "registered a group key");
        self.accept(chat, &shared, Some(&group_key)).await.map(Ok)
    }
}

impl<A: E2eeKeyApi, S: Store> SealKeys for KeyStore<A, S> {
    async fn seal_plan(&self, chat: &ChatId) -> Result<SealPlan, KeyError> {
        let Some(chain) = self.inner.chain.as_ref() else {
            return Ok(SealPlan::NotSealable(NotSealable::NoKeychain));
        };
        if self.cache().not_allowed.contains(chat) {
            return Ok(SealPlan::NotSealable(NotSealable::NotAllowed));
        }
        let current = Self::current_key(chain)?;
        match chat.kind() {
            ChatKind::Peer => self.plan_peer(chat.mid(), current).await,
            ChatKind::Group | ChatKind::Room => self.plan_group(chat, current).await,
        }
    }

    async fn invalidate(&self, chat: &ChatId, what: Invalidate) {
        let mut cache = self.cache();
        match what {
            Invalidate::Negotiation => {
                cache.negotiated.remove(chat.mid());
            }
            Invalidate::GroupKey => {
                cache.latest_group_keys.remove(chat);
                cache.recreate.insert(chat.clone());
            }
        }
    }

    async fn mark_not_allowed(&self, chat: &ChatId) {
        self.cache().not_allowed.insert(chat.clone());
    }

    async fn next_nonce(&self, chat: &ChatId) -> Result<u64, KeyError> {
        Ok(self.inner.store.next_nonce(chat).await?)
    }
}

/// Fixtures shared by the key store and receive pipeline tests: synthetic mids and keys.
#[cfg(test)]
pub(super) mod testing {
    use std::collections::BTreeMap;

    use async_trait::async_trait;
    use line_api::fake::FakeLineApi;
    use line_protocol::e2ee::public_key;

    use super::*;
    use crate::store::FakeStore;

    pub(crate) fn user(n: u8) -> Mid {
        Mid::parse(&format!("u{n:032x}")).unwrap()
    }

    pub(crate) fn me() -> Mid {
        user(0xee)
    }

    pub(crate) fn group() -> ChatId {
        ChatId::parse(&format!("c{:032x}", 7)).unwrap()
    }

    pub(crate) fn pair(key_id: KeyId, seed: u8) -> KeyPair {
        let private = Secret32::from_bytes([seed; 32]);
        KeyPair {
            key_id,
            public: public_key(&private).unwrap(),
            private,
        }
    }

    /// Our keychain: generations 1 and 2 (current).
    pub(crate) fn our_keys() -> KeyChain {
        KeyChain {
            current_key_id: 2,
            keys: vec![pair(1, 0x11), pair(2, 0x12)],
        }
    }

    pub(crate) fn our_key(key_id: KeyId) -> KeyPair {
        our_keys()
            .keys
            .into_iter()
            .find(|key| key.key_id == key_id)
            .unwrap()
    }

    pub(crate) fn wire(key: &KeyPair) -> idl::E2EEPublicKey {
        idl::E2EEPublicKey {
            version: Some(1),
            key_id: Some(key.key_id),
            key_data: Some(key.public.to_vec().into()),
            created_time: Some(1),
        }
    }

    pub(crate) fn sealable() -> BTreeSet<idl::ContentType> {
        line_protocol::e2ee::SEALABLE_CONTENT_TYPES
            .into_iter()
            .map(idl::ContentType)
            .collect()
    }

    /// Group key `group_key_id` of [`group`], created by `creator` and wrapped for our
    /// key `receiver`.
    pub(crate) fn shared_key(
        group_key_id: KeyId,
        group_key: &Secret32,
        creator: (&Mid, &KeyPair),
        receiver: &KeyPair,
    ) -> idl::E2EEGroupSharedKey {
        let wrapped = wrap_group_key(&creator.1.private, &receiver.public, group_key).unwrap();
        idl::E2EEGroupSharedKey {
            key_version: Some(1),
            group_key_id: Some(group_key_id),
            creator: Some(creator.0.to_string()),
            creator_key_id: Some(creator.1.key_id),
            receiver: Some(me().to_string()),
            receiver_key_id: Some(receiver.key_id),
            encrypted_shared_key: Some(wrapped.to_vec().into()),
            allowed_types: Some(sealable()),
            spec_version: Some(2),
        }
    }

    /// [`FakeLineApi`], except that `registerE2EEGroupKey` answers like the server: with
    /// the registering member's own wrapped copy as group key 1.
    #[derive(Clone)]
    pub(crate) struct EchoApi(pub(crate) FakeLineApi);

    #[async_trait]
    impl E2eeKeyApi for EchoApi {
        async fn get_own_public_keys(&self) -> Result<Vec<idl::E2EEPublicKey>, ApiError> {
            self.0.get_own_public_keys().await
        }

        async fn get_public_key(
            &self,
            mid: &Mid,
            key_version: i32,
            key_id: i32,
        ) -> Result<idl::E2EEPublicKey, ApiError> {
            self.0.get_public_key(mid, key_version, key_id).await
        }

        async fn negotiate_public_key(
            &self,
            mid: &Mid,
        ) -> Result<idl::E2EENegotiationResult, ApiError> {
            self.0.negotiate_public_key(mid).await
        }

        async fn get_last_public_keys(
            &self,
            chat: &ChatId,
        ) -> Result<BTreeMap<Mid, idl::E2EEPublicKey>, ApiError> {
            self.0.get_last_public_keys(chat).await
        }

        async fn get_group_shared_key(
            &self,
            chat: &ChatId,
            key_version: i32,
            group_key_id: i32,
        ) -> Result<idl::E2EEGroupSharedKey, ApiError> {
            self.0
                .get_group_shared_key(chat, key_version, group_key_id)
                .await
        }

        async fn get_last_group_shared_key(
            &self,
            chat: &ChatId,
            key_version: i32,
        ) -> Result<idl::E2EEGroupSharedKey, ApiError> {
            self.0.get_last_group_shared_key(chat, key_version).await
        }

        async fn register_group_key(
            &self,
            registration: GroupKeyRegistration,
        ) -> Result<idl::E2EEGroupSharedKey, ApiError> {
            // Records the call; the fake's own (unscripted) answer is not used.
            let _ = self.0.register_group_key(registration.clone()).await;
            let me = me();
            let index = registration.members.iter().position(|m| *m == me).unwrap();
            Ok(idl::E2EEGroupSharedKey {
                key_version: Some(registration.key_version),
                group_key_id: Some(1),
                creator: Some(me.to_string()),
                creator_key_id: Some(registration.key_ids[index]),
                receiver: Some(me.to_string()),
                receiver_key_id: Some(registration.key_ids[index]),
                encrypted_shared_key: Some(registration.encrypted_shared_keys[index].clone()),
                allowed_types: Some(sealable()),
                spec_version: Some(2),
            })
        }
    }

    pub(crate) struct Harness {
        pub(crate) api: FakeLineApi,
        pub(crate) store: FakeStore,
        pub(crate) keys: KeyStore<EchoApi, FakeStore>,
        events: broadcast::Receiver<AppEvent>,
    }

    impl Harness {
        pub(crate) fn new(chain: Option<KeyChain>) -> Self {
            let (api, store) = (FakeLineApi::new(), FakeStore::new());
            let (events, receiver) = broadcast::channel(16);
            let keys = KeyStore::new(me(), chain, EchoApi(api.clone()), store.clone(), events);
            Harness {
                api,
                store,
                keys,
                events: receiver,
            }
        }

        /// The domain events emitted so far.
        pub(crate) fn events(&mut self) -> Vec<DomainEvent> {
            std::iter::from_fn(|| self.events.try_recv().ok())
                .filter_map(|event| match event {
                    AppEvent::Domain(event) => Some(event),
                    _ => None,
                })
                .collect()
        }

        /// The names of the calls made since the last look.
        pub(crate) fn calls(&self) -> Vec<&'static str> {
            self.api
                .take_calls()
                .iter()
                .map(line_api::fake::ApiCall::method)
                .collect()
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use line_api::fake::ApiCall;
    use line_core::{Chat, GroupExtra};

    use super::testing::*;
    use super::*;
    use crate::store::{ChatRepo as _, E2eeRepo as _};

    fn not_found() -> ApiError {
        ApiError::NotFound {
            code: idl::ErrorCode::NOT_FOUND,
        }
    }

    fn negotiated(key: &KeyPair, spec_version: i32) -> idl::E2EENegotiationResult {
        idl::E2EENegotiationResult {
            allowed_types: Some(sealable()),
            public_key: Some(wire(key)),
            spec_version: Some(spec_version),
        }
    }

    fn sealed(plan: SealPlan) -> SealKey {
        match plan {
            SealPlan::Sealed(key) => key,
            SealPlan::NotSealable(reason) => panic!("not sealable: {reason:?}"),
        }
    }

    fn not_sealable(plan: SealPlan) -> NotSealable {
        match plan {
            SealPlan::NotSealable(reason) => reason,
            SealPlan::Sealed(key) => panic!("sealed: {key:?}"),
        }
    }

    async fn store_group(store: &crate::store::FakeStore, members: &[Mid]) {
        let extra = GroupExtra {
            members: members
                .iter()
                .map(|m| (m.clone(), Timestamp::from_millis(1)))
                .collect(),
            ..GroupExtra::default()
        };
        let chat = Chat {
            id: group(),
            name: "週末ハイキング部".into(),
            picture_path: None,
            created_at: None,
            notifications_disabled: false,
            favorite_at: None,
            group: Some(extra),
        };
        store.upsert_chat(chat).await.unwrap();
    }

    /// The negotiated key is reused for [`NEGOTIATION_TTL`], then negotiated again; the
    /// secret is the one the peer computes from its side.
    #[tokio::test(start_paused = true)]
    async fn peer_plan_reuses_the_negotiation_until_the_ttl() {
        let mut h = Harness::new(Some(our_keys()));
        let (peer, peer_key) = (user(1), pair(5, 0x21));
        let chat = ChatId::new(peer.clone()).unwrap();
        h.api.script(|s| {
            s.negotiate_public_key
                .extend([Ok(negotiated(&peer_key, 2)), Ok(negotiated(&peer_key, 1))]);
        });

        let key = sealed(h.keys.seal_plan(&chat).await.unwrap());
        assert_eq!(key.version, SealVersion::V2);
        assert_eq!((key.sender_key_id, key.receiver_key_id), (2, 5));
        let theirs = x25519(&peer_key.private, &our_key(2).public).unwrap();
        assert_eq!(key.secret.expose(), theirs.expose());
        assert_eq!(
            key.allowed_types,
            line_protocol::e2ee::SEALABLE_CONTENT_TYPES.into()
        );

        tokio::time::advance(NEGOTIATION_TTL - Duration::from_secs(1)).await;
        sealed(h.keys.seal_plan(&chat).await.unwrap());
        assert_eq!(h.calls(), ["negotiate_public_key"]);

        tokio::time::advance(Duration::from_secs(2)).await;
        let key = sealed(h.keys.seal_plan(&chat).await.unwrap());
        assert_eq!(key.version, SealVersion::V1);
        assert_eq!(h.calls(), ["negotiate_public_key"]);
        // The first key seen is trusted silently.
        assert!(h.events().is_empty());
    }

    #[tokio::test]
    async fn invalidated_negotiation_is_asked_again() {
        let h = Harness::new(Some(our_keys()));
        let peer_key = pair(5, 0x21);
        let chat = ChatId::new(user(1)).unwrap();
        h.api.script(|s| {
            s.negotiate_public_key
                .extend([Ok(negotiated(&peer_key, 2)), Ok(negotiated(&peer_key, 2))]);
        });
        sealed(h.keys.seal_plan(&chat).await.unwrap());
        h.keys.invalidate(&chat, Invalidate::Negotiation).await;
        sealed(h.keys.seal_plan(&chat).await.unwrap());
        assert_eq!(h.calls(), ["negotiate_public_key", "negotiate_public_key"]);
    }

    #[tokio::test]
    async fn unsealable_peers_and_sessions_say_why() {
        let chat = ChatId::new(user(1)).unwrap();
        let without_keychain = Harness::new(None);
        let plan = without_keychain.keys.seal_plan(&chat).await.unwrap();
        assert_eq!(not_sealable(plan), NotSealable::NoKeychain);
        assert!(without_keychain.calls().is_empty());

        let h = Harness::new(Some(our_keys()));
        h.api.script(|s| {
            s.negotiate_public_key
                .push_back(Ok(negotiated(&pair(5, 0x21), -1)));
        });
        let plan = h.keys.seal_plan(&chat).await.unwrap();
        assert_eq!(not_sealable(plan), NotSealable::PeerDisabled);

        h.keys.mark_not_allowed(&group()).await;
        let plan = h.keys.seal_plan(&group()).await.unwrap();
        assert_eq!(not_sealable(plan), NotSealable::NotAllowed);
    }

    /// `NOT_FOUND` from `getLastE2EEGroupSharedKey` registers a key wrapped for every member
    /// key, ourselves added; each member unwraps the same key from its copy.
    #[tokio::test]
    async fn group_key_is_registered_on_not_found_with_ourselves_added() {
        let h = Harness::new(Some(our_keys()));
        let (a, b) = ((user(1), pair(5, 0x21)), (user(2), pair(6, 0x22)));
        store_group(&h.store, &[me(), a.0.clone(), b.0.clone()]).await;
        h.api.script(|s| {
            s.get_last_group_shared_key.push_back(Err(not_found()));
            s.get_last_public_keys.push_back(Ok(BTreeMap::from([
                (a.0.clone(), wire(&a.1)),
                (b.0.clone(), wire(&b.1)),
            ])));
        });

        let key = sealed(h.keys.seal_plan(&group()).await.unwrap());
        let calls = h.api.take_calls();
        let Some(ApiCall::RegisterGroupKey { registration }) = calls.last() else {
            panic!("no registration: {calls:?}");
        };
        assert_eq!(registration.members, [a.0.clone(), b.0.clone(), me()]);
        assert_eq!(registration.key_ids, [5, 6, 2]);
        let ours = our_key(2);
        let unwrapped: Vec<Secret32> = [&a.1, &b.1, &ours]
            .iter()
            .zip(&registration.encrypted_shared_keys)
            .map(|(member, wrapped)| {
                unwrap_group_key(&member.private, &ours.public, wrapped).unwrap()
            })
            .collect();
        let group_key = &unwrapped[0];
        assert!(unwrapped.iter().all(|k| k.expose() == group_key.expose()));

        assert_eq!((key.sender_key_id, key.receiver_key_id), (2, 1));
        let expected = group_shared_secret(group_key, &ours.public).unwrap();
        assert_eq!(key.secret.expose(), expected.expose());
        let stored = h.store.group_key(&group(), 1).await.unwrap().unwrap();
        assert_eq!(stored.expose(), group_key.expose());
    }

    #[tokio::test]
    async fn group_without_keys_for_every_member_is_not_sealable() {
        let h = Harness::new(Some(our_keys()));
        let a = (user(1), pair(5, 0x21));
        // `user(2)` has joined but has no Letter Sealing key.
        store_group(&h.store, &[me(), a.0.clone(), user(2)]).await;
        h.api.script(|s| {
            s.get_last_group_shared_key.push_back(Err(not_found()));
            s.get_last_public_keys
                .push_back(Ok(BTreeMap::from([(a.0.clone(), wire(&a.1))])));
        });
        let plan = h.keys.seal_plan(&group()).await.unwrap();
        assert_eq!(not_sealable(plan), NotSealable::MemberWithoutKey);

        let members: BTreeMap<Mid, idl::E2EEPublicKey> =
            (1..=50).map(|n| (user(n), wire(&pair(5, n)))).collect();
        h.api.script(|s| {
            s.get_last_group_shared_key.push_back(Err(not_found()));
            s.get_last_public_keys.push_back(Ok(members));
        });
        store_group(&h.store, &[me()]).await;
        let plan = h.keys.seal_plan(&group()).await.unwrap();
        assert_eq!(not_sealable(plan), NotSealable::TooManyMembers);
        assert!(!h.calls().contains(&"register_group_key"));
    }

    /// The latest group key is fetched once; `E2EE_RECREATE_GROUP_KEY` (99) makes the next
    /// plan register a new one instead of fetching it again.
    #[tokio::test]
    async fn latest_group_key_is_cached_until_invalidated() {
        let h = Harness::new(Some(our_keys()));
        let creator = (user(1), pair(5, 0x21));
        let group_key = generate_group_key().unwrap();
        h.api.script(|s| {
            s.get_last_group_shared_key.push_back(Ok(shared_key(
                3,
                &group_key,
                (&creator.0, &creator.1),
                &our_key(2),
            )));
            s.get_public_key.push_back(Ok(wire(&creator.1)));
        });

        let key = sealed(h.keys.seal_plan(&group()).await.unwrap());
        assert_eq!(key.receiver_key_id, 3);
        let expected = group_shared_secret(&group_key, &our_key(2).public).unwrap();
        assert_eq!(key.secret.expose(), expected.expose());
        sealed(h.keys.seal_plan(&group()).await.unwrap());
        assert_eq!(h.calls(), ["get_last_group_shared_key", "get_public_key"]);

        h.keys.invalidate(&group(), Invalidate::GroupKey).await;
        h.api.script(|s| {
            s.get_last_public_keys
                .push_back(Ok(BTreeMap::from([(creator.0.clone(), wire(&creator.1))])));
        });
        let key = sealed(h.keys.seal_plan(&group()).await.unwrap());
        assert_eq!(key.receiver_key_id, 1);
        assert_eq!(h.calls(), ["get_last_public_keys", "register_group_key"]);
    }
}
