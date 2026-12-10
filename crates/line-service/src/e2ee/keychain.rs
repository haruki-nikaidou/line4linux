//! The payload of the keyring item `e2ee-self` ([`SecretKind::E2eeSelf`]): the identity
//! keychain handed over at login (`e2ee.md` §5.4, §17.3).
//!
//! UTF-8 JSON `{"current_key_id": i32, "keys": [{"key_id": i32, "public": "<base64>",
//! "private": "<base64>"}]}`, standard base64 with padding. Private keys only pass through
//! zeroizing buffers.
//!
//! [`SecretKind::E2eeSelf`]: crate::secret::SecretKind::E2eeSelf

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use line_protocol::e2ee::{KeyChain, KeyId, KeyPair, Secret32, public_key};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::secret::Secret;

/// Why an `e2ee-self` payload was rejected. Names the failing key id, never key bytes.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum KeychainPayloadError {
    /// Not the JSON shape above.
    #[error("the e2ee-self item is not keychain JSON")]
    Json,
    /// A key is not 32 bytes of standard base64.
    #[error("key {0} is not 32 bytes of base64")]
    InvalidKey(KeyId),
    /// A key id appears twice.
    #[error("duplicate key id {0}")]
    DuplicateKeyId(KeyId),
    /// A public key is not the public key of its private key.
    #[error("key {0}: public key does not match its private key")]
    PublicKeyMismatch(KeyId),
    /// The current key id names no key.
    #[error("current key id {0} is not in the keychain")]
    CurrentKeyMissing(KeyId),
}

#[derive(Serialize, Deserialize)]
struct ChainJson<'a> {
    current_key_id: KeyId,
    #[serde(borrow)]
    keys: Vec<KeyJson<'a>>,
}

#[derive(Serialize, Deserialize)]
struct KeyJson<'a> {
    key_id: KeyId,
    public: &'a str,
    private: &'a str,
}

/// The `e2ee-self` payload of `chain`.
pub fn encode_keychain(chain: &KeyChain) -> Secret {
    let base64 = |bytes: &[u8; 32]| {
        let mut out = Zeroizing::new(String::with_capacity(44));
        STANDARD.encode_string(bytes, &mut out);
        out
    };
    let encoded: Vec<(KeyId, Zeroizing<String>, Zeroizing<String>)> = chain
        .keys
        .iter()
        .map(|key| {
            (
                key.key_id,
                base64(&key.public),
                base64(key.private.expose()),
            )
        })
        .collect();
    let json = ChainJson {
        current_key_id: chain.current_key_id,
        keys: encoded
            .iter()
            .map(|(key_id, public, private)| KeyJson {
                key_id: *key_id,
                public,
                private,
            })
            .collect(),
    };
    // Sized so the buffer never reallocates and leaves a copy of a private key behind.
    let mut out = Zeroizing::new(Vec::with_capacity(64 + 160 * chain.keys.len()));
    serde_json::to_writer(&mut *out, &json).expect("serializing into a Vec cannot fail");
    Secret::new(std::mem::take(&mut *out))
}

/// Parses and validates an `e2ee-self` payload: every key is 32 bytes, ids are unique, each
/// public key matches its private key, and the current key id is present.
pub fn decode_keychain(secret: &Secret) -> Result<KeyChain, KeychainPayloadError> {
    let json: ChainJson<'_> =
        serde_json::from_slice(secret.expose()).map_err(|_| KeychainPayloadError::Json)?;
    let mut keys: Vec<KeyPair> = Vec::with_capacity(json.keys.len());
    for key in &json.keys {
        if keys.iter().any(|seen| seen.key_id == key.key_id) {
            return Err(KeychainPayloadError::DuplicateKeyId(key.key_id));
        }
        let invalid = || KeychainPayloadError::InvalidKey(key.key_id);
        let private = Secret32::from_bytes(*decode32(key.private).ok_or_else(invalid)?);
        let public = *decode32(key.public).ok_or_else(invalid)?;
        if public_key(&private).map_err(|_| invalid())? != public {
            return Err(KeychainPayloadError::PublicKeyMismatch(key.key_id));
        }
        keys.push(KeyPair {
            key_id: key.key_id,
            public,
            private,
        });
    }
    if !keys.iter().any(|key| key.key_id == json.current_key_id) {
        return Err(KeychainPayloadError::CurrentKeyMissing(json.current_key_id));
    }
    Ok(KeyChain {
        current_key_id: json.current_key_id,
        keys,
    })
}

/// Exactly 32 bytes of standard base64, decoded into a zeroizing buffer.
fn decode32(encoded: &str) -> Option<Zeroizing<[u8; 32]>> {
    // `decode_slice` refuses inputs whose decoded size might exceed the buffer.
    let mut buf = Zeroizing::new([0u8; 48]);
    let len = STANDARD.decode_slice(encoded, &mut buf[..]).ok()?;
    if len != 32 {
        return None;
    }
    let mut key = Zeroizing::new([0u8; 32]);
    key.copy_from_slice(&buf[..32]);
    Some(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair(key_id: KeyId, seed: u8) -> KeyPair {
        let private = Secret32::from_bytes([seed; 32]);
        KeyPair {
            key_id,
            public: public_key(&private).unwrap(),
            private,
        }
    }

    fn payload(json: serde_json::Value) -> Secret {
        Secret::new(json.to_string().into_bytes())
    }

    fn b64(bytes: &[u8]) -> String {
        STANDARD.encode(bytes)
    }

    #[test]
    fn round_trip_keeps_every_generation_and_the_current_id() {
        let chain = KeyChain {
            current_key_id: 1002,
            keys: vec![pair(1001, 1), pair(1002, 2)],
        };
        let decoded = decode_keychain(&encode_keychain(&chain)).unwrap();
        assert_eq!(decoded.current_key_id, 1002);
        let ids: Vec<KeyId> = decoded.keys.iter().map(|k| k.key_id).collect();
        assert_eq!(ids, [1001, 1002]);
        for (got, want) in decoded.keys.iter().zip(&chain.keys) {
            assert_eq!(got.public, want.public);
            assert_eq!(got.private.expose(), want.private.expose());
        }
    }

    /// linejs `login_keychain.test.ts`: a missing current id fails instead of falling back
    /// to another key.
    #[test]
    fn rejects_a_missing_current_key() {
        let key = pair(1, 1);
        let json = serde_json::json!({
            "current_key_id": 2,
            "keys": [{"key_id": 1, "public": b64(&key.public), "private": b64(key.private.expose())}],
        });
        assert_eq!(
            decode_keychain(&payload(json)).unwrap_err(),
            KeychainPayloadError::CurrentKeyMissing(2)
        );
    }

    /// linejs `login_keychain.test.ts`: duplicate ids are rejected.
    #[test]
    fn rejects_duplicate_key_ids() {
        let (a, b) = (pair(1, 1), pair(1, 2));
        let json = serde_json::json!({
            "current_key_id": 1,
            "keys": [
                {"key_id": 1, "public": b64(&a.public), "private": b64(a.private.expose())},
                {"key_id": 1, "public": b64(&b.public), "private": b64(b.private.expose())},
            ],
        });
        assert_eq!(
            decode_keychain(&payload(json)).unwrap_err(),
            KeychainPayloadError::DuplicateKeyId(1)
        );
    }

    /// linejs `login_keychain.test.ts`: historical pairs are validated too, not only the
    /// current one.
    #[test]
    fn rejects_an_old_generation_whose_public_key_does_not_match() {
        let (old, current) = (pair(1, 1), pair(2, 2));
        let json = serde_json::json!({
            "current_key_id": 2,
            "keys": [
                {"key_id": 1, "public": b64(&current.public), "private": b64(old.private.expose())},
                {"key_id": 2, "public": b64(&current.public), "private": b64(current.private.expose())},
            ],
        });
        assert_eq!(
            decode_keychain(&payload(json)).unwrap_err(),
            KeychainPayloadError::PublicKeyMismatch(1)
        );
    }

    #[test]
    fn rejects_keys_that_are_not_32_bytes() {
        let key = pair(1, 1);
        let json = serde_json::json!({
            "current_key_id": 1,
            "keys": [{"key_id": 1, "public": b64(&key.public), "private": b64(&[1; 31])}],
        });
        assert_eq!(
            decode_keychain(&payload(json)).unwrap_err(),
            KeychainPayloadError::InvalidKey(1)
        );
    }
}
