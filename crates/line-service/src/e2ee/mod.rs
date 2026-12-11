//! Letter Sealing in the engine: the key store, the receive pipeline and the seams the send
//! pipeline uses ([`SealKeys`], [`seal`]).
//!
//! Research: `docs/src/prepare/e2ee.md` §8 (wire format), §11 (sealable types), §16 (state),
//! §18 (the send and receive pipelines). The crypto itself is `line_protocol::e2ee`. Contract:
//! `docs/src/architecture/service.md` ("E2EE key store and receive pipeline").

mod fingerprint;
mod keychain;
mod keystore;
mod receive;

pub use fingerprint::{FINGERPRINT_LABEL, fingerprint};
pub use keychain::{KeychainPayloadError, decode_keychain, encode_keychain};
pub use keystore::{KeyStore, MAX_GROUP_KEY_MEMBERS, NEGOTIATION_TTL, REPLAY_RETENTION};
pub use receive::KeyPipeline;

use std::collections::BTreeSet;
use std::fmt;

use line_api::ApiError;
use line_core::{AppError, ChatId};
use line_protocol::e2ee::{
    E2eeError, Envelope, KeyId, Payload, SealVersion, Secret32, encode_payload, seal_v1, seal_v2,
};

use crate::secret::SecretError;
use crate::store::StoreError;

/// Why a chat cannot be sealed now; sends go through plaintext consent (D7).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotSealable {
    /// No keychain was handed over at login: this session never seals.
    NoKeychain,
    /// The peer has no Letter Sealing key, or negotiated spec version 0.
    PeerDisabled,
    /// A group member has no public key.
    MemberWithoutKey,
    /// The group has more members than a group key may cover.
    TooManyMembers,
    /// The server refused sealing for this chat (`E2EE_*` 89, 98, 100) until restart.
    NotAllowed,
}

/// Keys for one sealed send. `Debug` is manual and prints no secret.
#[derive(Clone)]
pub struct SealKey {
    /// Letter Sealing version the peer negotiated.
    pub version: SealVersion,
    /// The 1:1 shared secret, or the group's shared secret for our key.
    pub secret: Secret32,
    /// Our current key id.
    pub sender_key_id: KeyId,
    /// The peer's key id, or the group key id.
    pub receiver_key_id: KeyId,
    /// Content types the peer accepts sealed.
    pub allowed_types: BTreeSet<i32>,
}

impl fmt::Debug for SealKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SealKey")
            .field("version", &self.version)
            .field("sender_key_id", &self.sender_key_id)
            .field("receiver_key_id", &self.receiver_key_id)
            .field("allowed_types", &self.allowed_types)
            .finish_non_exhaustive()
    }
}

/// How the next message to a chat goes out.
#[derive(Debug, Clone)]
pub enum SealPlan {
    /// Sealed with these keys.
    Sealed(SealKey),
    /// Not sealable now: plaintext needs the user's consent.
    NotSealable(NotSealable),
}

/// Which cached key state a send error invalidated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Invalidate {
    /// The peer's negotiated key (`E2EE_*` 83, 84, 86–88, 90): negotiate again.
    Negotiation,
    /// The group's current key (`E2EE_RECREATE_GROUP_KEY`, 99): register a new one.
    GroupKey,
}

/// Why the key store could not answer.
#[derive(Debug, thiserror::Error)]
pub enum KeyError {
    /// A key RPC failed.
    #[error(transparent)]
    Api(#[from] ApiError),
    /// The key tables failed.
    #[error(transparent)]
    Store(#[from] StoreError),
    /// The keyring failed.
    #[error(transparent)]
    Secret(#[from] SecretError),
    /// The key material is unusable.
    #[error("E2EE: {0}")]
    Crypto(#[from] E2eeError),
}

impl From<KeyError> for AppError {
    fn from(error: KeyError) -> Self {
        match error {
            KeyError::Api(error) => error.into(),
            KeyError::Store(error) => error.into(),
            KeyError::Secret(SecretError::Locked) => AppError::KeyringLocked,
            KeyError::Secret(error) => AppError::Internal(error.to_string()),
            KeyError::Crypto(_) => AppError::Internal("E2EE failure".into()),
        }
    }
}

/// What the send pipeline needs from the key store (`e2ee.md` §18 send steps 1–3).
pub trait SealKeys: Send + Sync {
    /// How the next message to `chat` goes out.
    fn seal_plan(&self, chat: &ChatId) -> impl Future<Output = Result<SealPlan, KeyError>> + Send;
    /// Drops cached key state of `chat` after a send error.
    fn invalidate(&self, chat: &ChatId, what: Invalidate) -> impl Future<Output = ()> + Send;
    /// The server refused sealing for `chat`: plan it as `NotSealable(NotAllowed)` until
    /// restart.
    fn mark_not_allowed(&self, chat: &ChatId) -> impl Future<Output = ()> + Send;
    /// The next v2 nonce counter of `chat`, persisted before it is returned and never reused.
    fn next_nonce(&self, chat: &ChatId) -> impl Future<Output = Result<u64, KeyError>> + Send;
}

/// Seals `payload` for `to` (v1 or v2 per `key.version`); the wire `chunks`.
pub fn seal(
    key: &SealKey,
    nonce: u64,
    to: &str,
    from: &str,
    content_type: i32,
    payload: &Payload,
) -> Result<Vec<Vec<u8>>, E2eeError> {
    let plaintext = encode_payload(payload);
    let chunks = match key.version {
        SealVersion::V2 => seal_v2(
            &key.secret,
            &Envelope {
                to,
                from,
                sender_key_id: key.sender_key_id,
                receiver_key_id: key.receiver_key_id,
                content_type,
            },
            nonce,
            &plaintext,
        )?,
        SealVersion::V1 => seal_v1(
            &key.secret,
            key.sender_key_id,
            key.receiver_key_id,
            &plaintext,
        )?,
    };
    Ok(chunks.into_wire())
}
