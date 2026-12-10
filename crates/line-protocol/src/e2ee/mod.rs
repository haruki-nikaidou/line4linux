//! Pure Letter Sealing crypto: key agreement, message sealing, group keys, media
//! encryption and the login key hand-over. No I/O, no state, and nothing here logs.
//!
//! Contract: `docs/src/architecture/e2ee.md`; algorithms: `docs/src/prepare/e2ee.md`.

use std::fmt;

use zeroize::Zeroizing;

mod group;
mod login;
mod media;
mod payload;
mod primitives;
mod sealing;
#[cfg(test)]
mod test_vectors;

#[cfg(feature = "legacy-unclamped")]
pub use group::group_shared_secret_unclamped;
pub use group::{generate_group_key, group_shared_secret, unwrap_group_key, wrap_group_key};
pub use login::{E2eeLoginInfo, KeyChain, LoginKeyPair, decrypt_keychain, parse_login_metadata};
pub use media::{
    ChunkedMediaDecryptor, EncryptedMedia, MEDIA_CHUNK_LEN, MEDIA_TAG_LEN, MediaKeys, TagMode,
    generate_key_material, media_encrypt, media_keys, media_verify_then_decrypt,
};
pub use payload::{LocationPayload, Payload, decode_payload, encode_payload};
pub use primitives::{fold, kdf_iv, kdf_key, public_key, x25519};
pub use sealing::{
    Envelope, SealVersion, SealedChunks, aad_v2, detect_version, open_v1, open_v2, seal_v1, seal_v2,
};

/// Key id as carried in `E2EEPublicKey.keyId` (Thrift i32).
pub type KeyId = i32;

/// 32 bytes of secret material: an X25519 private key, a shared secret, a group key,
/// a message key or media key material. Zeroized on drop; `Debug` prints `<redacted>`.
#[derive(Clone)]
pub struct Secret32(Zeroizing<[u8; 32]>);

impl Secret32 {
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(Zeroizing::new(bytes))
    }

    /// Raw bytes, for the storage boundary only (keyring, SQLCipher columns).
    pub fn expose(&self) -> &[u8; 32] {
        &self.0
    }

    /// Mutable raw bytes, for filling and clamping in place.
    pub(crate) fn expose_mut(&mut self) -> &mut [u8; 32] {
        &mut self.0
    }
}

impl fmt::Debug for Secret32 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret32(<redacted>)")
    }
}

/// One generation of the account's identity key.
#[derive(Debug, Clone)]
pub struct KeyPair {
    pub key_id: KeyId,
    pub public: [u8; 32],
    pub private: Secret32,
}

/// Content types that may be sealed: NONE, IMAGE, VIDEO, AUDIO, FILE, LOCATION.
pub const SEALABLE_CONTENT_TYPES: [i32; 6] = [0, 1, 2, 3, 14, 15];

/// Errors of the E2EE functions. Messages name the failure, never secret values.
#[derive(Debug, thiserror::Error)]
pub enum E2eeError {
    #[error("malformed sealed chunks or key encoding")]
    MalformedChunks,
    #[error("e2eeVersion disagrees with the salt length")]
    VersionMismatch,
    #[error("mid is not 33 characters of [ucr] and 32 lowercase hex digits")]
    InvalidMid,
    #[error("public key is not 32 bytes")]
    InvalidPublicKey,
    #[error("X25519 produced the all-zero shared secret")]
    WeakSharedSecret,
    #[error("envelope key ids differ from the chunks' key ids")]
    KeyIdMismatch,
    #[error("unsupported GCM nonce length {0}")]
    UnsupportedNonceLength(usize),
    #[error("authentication failed")]
    AuthenticationFailed,
    #[error("invalid PKCS#7 padding")]
    Padding,
    #[error("input is truncated")]
    Truncated,
    /// Names the failing field, never its value.
    #[error("invalid payload: {0}")]
    Payload(String),
    #[error("invalid login keychain: {0}")]
    Keychain(#[from] KeychainError),
    #[error("cryptographic backend failure")]
    Crypto,
}

/// Validation failures of the keychain handed over at login (e2ee.md §5.4).
#[derive(Debug, thiserror::Error)]
pub enum KeychainError {
    #[error("not a Thrift Compact E2EEKeyChain")]
    Decode,
    #[error("keychain is empty")]
    Empty,
    #[error("duplicate key id {0}")]
    DuplicateKeyId(KeyId),
    #[error("key {0} is not 32 bytes")]
    InvalidKeyLength(KeyId),
    #[error("key {0}: public key does not match its private key")]
    PublicKeyMismatch(KeyId),
    #[error("current key id {0} is not in the keychain")]
    CurrentKeyMissing(KeyId),
}
