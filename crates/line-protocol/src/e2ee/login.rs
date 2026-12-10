//! Login key hand-over (e2ee.md §5.1, §5.4): the ephemeral QR login key pair, the `e2eeInfo`
//! of the login response, and decryption plus validation of the handed-over keychain.

use std::collections::BTreeMap;
use std::fmt;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use zeroize::Zeroizing;

use super::primitives::{cbc_decrypt_raw, random_secret, strip_pkcs7};
use super::{
    E2eeError, KeyId, KeyPair, KeychainError, Secret32, kdf_iv, kdf_key, public_key, x25519,
};
use crate::thrift::{CompactReader, DecodeError, ProtoReader, TType};

/// Ephemeral X25519 pair for one QR login; dropped (and zeroized) when login ends.
pub struct LoginKeyPair {
    private: Secret32,
    public: [u8; 32],
}

impl LoginKeyPair {
    /// 32 CSPRNG bytes as the private key. No clamping: X25519 clamps internally, as
    /// tweetnacl does for linejs.
    pub fn generate() -> Result<Self, E2eeError> {
        Self::from_private(random_secret()?)
    }

    fn from_private(private: Secret32) -> Result<Self, E2eeError> {
        let public = public_key(&private)?;
        Ok(Self { private, public })
    }

    pub fn public(&self) -> &[u8; 32] {
        &self.public
    }

    /// The query appended to the QR callback URL:
    /// `"?secret=" + urlencode(base64(public)) + "&e2eeVersion=1"`, where `urlencode` is
    /// `encodeURIComponent` on the base64 alphabet (linejs `createSqrSecret`).
    pub fn qr_secret_query(&self) -> String {
        const PREFIX: &str = "?secret=";
        const SUFFIX: &str = "&e2eeVersion=1";
        let b64 = STANDARD.encode(self.public);
        let mut query = String::with_capacity(PREFIX.len() + 3 * b64.len() + SUFFIX.len());
        query.push_str(PREFIX);
        for c in b64.chars() {
            match c {
                '+' => query.push_str("%2B"),
                '/' => query.push_str("%2F"),
                '=' => query.push_str("%3D"),
                c => query.push(c),
            }
        }
        query.push_str(SUFFIX);
        query
    }
}

impl fmt::Debug for LoginKeyPair {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("LoginKeyPair(<redacted>)")
    }
}

/// The `e2eeInfo` of a QR login response, base64 fields already decoded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct E2eeLoginInfo {
    /// The account's current key id.
    pub key_id: KeyId,
    /// Server/primary public key, maybe type-prefixed (the last 32 bytes are the key).
    pub public_key: Vec<u8>,
    pub encrypted_keychain: Vec<u8>,
    pub e2ee_version: Option<i32>,
}

/// One `metaData` value: a flat string, or a member of the nested `e2eeInfo` JSON object.
#[derive(Clone, Copy)]
enum MetaValue<'a> {
    Flat(&'a str),
    Json(&'a serde_json::Value),
}

impl<'a> MetaValue<'a> {
    fn as_str(self) -> Option<&'a str> {
        match self {
            Self::Flat(s) => Some(s),
            Self::Json(v) => v.as_str(),
        }
    }

    /// A JSON integer or a decimal string that fits in `i32`.
    fn as_i32(self) -> Option<i32> {
        match self {
            Self::Json(serde_json::Value::Number(n)) => {
                n.as_i64().and_then(|n| i32::try_from(n).ok())
            }
            _ => self.as_str()?.parse().ok(),
        }
    }

    fn as_base64(self) -> Option<Vec<u8>> {
        STANDARD.decode(self.as_str()?).ok()
    }
}

fn invalid_field(field: &str) -> E2eeError {
    E2eeError::Payload(format!("e2eeInfo.{field} missing or invalid"))
}

/// Reads `metaData` either as flat keys {keyId, publicKey, encryptedKeyChain, e2eeVersion}
/// or as a nested JSON string under "e2eeInfo". `Ok(None)`: no keychain was handed over,
/// so the session runs without E2EE (never register a new key instead).
pub fn parse_login_metadata(
    meta: &BTreeMap<String, String>,
) -> Result<Option<E2eeLoginInfo>, E2eeError> {
    if let Some(nested) = meta.get("e2eeInfo") {
        let object: serde_json::Map<String, serde_json::Value> = serde_json::from_str(nested)
            .map_err(|_| E2eeError::Payload("e2eeInfo missing or invalid".to_owned()))?;
        read_login_info(|key| object.get(key).map(MetaValue::Json)).map(Some)
    } else if meta.contains_key("encryptedKeyChain") {
        read_login_info(|key| meta.get(key).map(|s| MetaValue::Flat(s))).map(Some)
    } else {
        Ok(None)
    }
}

fn read_login_info<'a>(
    get: impl Fn(&str) -> Option<MetaValue<'a>>,
) -> Result<E2eeLoginInfo, E2eeError> {
    let key_id = get("keyId")
        .and_then(MetaValue::as_i32)
        .ok_or_else(|| invalid_field("keyId"))?;
    let public_key = get("publicKey")
        .and_then(MetaValue::as_base64)
        .ok_or_else(|| invalid_field("publicKey"))?;
    let encrypted_keychain = get("encryptedKeyChain")
        .and_then(MetaValue::as_base64)
        .ok_or_else(|| invalid_field("encryptedKeyChain"))?;
    let e2ee_version = get("e2eeVersion")
        .map(|v| v.as_i32().ok_or_else(|| invalid_field("e2eeVersion")))
        .transpose()?;
    Ok(E2eeLoginInfo {
        key_id,
        public_key,
        encrypted_keychain,
        e2ee_version,
    })
}

/// The account's identity keys handed to this device, all generations.
#[derive(Debug, Clone)]
pub struct KeyChain {
    pub current_key_id: KeyId,
    pub keys: Vec<KeyPair>,
}

/// S = X25519(e_priv, last 32 bytes of info.public_key); P7 AES-256-CBC decrypt (PKCS#7
/// stripped when valid, otherwise parsed raw); Thrift Compact `E2EEKeyChain` decode;
/// validation rules 1–3 and 5 of e2ee.md §5.4. Consumes the login key pair.
pub fn decrypt_keychain(login: LoginKeyPair, info: &E2eeLoginInfo) -> Result<KeyChain, E2eeError> {
    let server_public: &[u8; 32] = info
        .public_key
        .len()
        .checked_sub(32)
        .and_then(|start| info.public_key[start..].try_into().ok())
        .ok_or(E2eeError::InvalidPublicKey)?;
    let shared = x25519(&login.private, server_public)?;
    drop(login);

    let ciphertext = &info.encrypted_keychain;
    if ciphertext.is_empty() || !ciphertext.len().is_multiple_of(16) {
        return Err(KeychainError::Decode.into());
    }
    let mut plaintext = cbc_decrypt_raw(&kdf_key(&shared, &[]), &kdf_iv(&shared, &[]), ciphertext)?;
    drop(shared);
    // linejs and CHRLINE decrypt without padding; strip PKCS#7 only when it is valid. Either
    // way the struct's STOP byte ends the parse, and valid padding never ends in a STOP byte.
    let _ = strip_pkcs7(&mut plaintext);

    let entries = match read_keychain(&mut CompactReader::new(&plaintext)) {
        Ok(Some(entries)) => entries,
        Ok(None) | Err(_) => return Err(KeychainError::Decode.into()),
    };
    drop(plaintext);
    validate(info.key_id, entries)
}

/// One `E2EEKey` as decoded; a missing key field is empty.
struct RawKey {
    key_id: KeyId,
    public: Vec<u8>,
    private: Zeroizing<Vec<u8>>,
}

/// Decodes `E2EEKeyChain { 1: list<E2EEKey> }` by hand, so private keys go straight into
/// zeroizing buffers. `Ok(None)`: valid Thrift, but not the keychain's shape.
fn read_keychain(r: &mut CompactReader<'_>) -> Result<Option<Vec<RawKey>>, DecodeError> {
    let mut entries = Vec::new();
    r.read_struct_begin()?;
    while let Some((ttype, id)) = r.read_field_begin()? {
        if (id, ttype) != (1, TType::List) {
            r.skip(ttype)?;
            continue;
        }
        let (elem, len) = r.read_list_begin()?;
        if elem != TType::Struct {
            return Ok(None);
        }
        entries.clear();
        for _ in 0..len {
            let Some(entry) = read_key(r)? else {
                return Ok(None);
            };
            entries.push(entry);
        }
        r.read_list_end();
    }
    r.read_struct_end();
    Ok(Some(entries))
}

/// One `E2EEKey { 2: i32 keyId, 4: binary publicKey, 5: binary privateKey }`; `Ok(None)`
/// without a key id.
fn read_key(r: &mut CompactReader<'_>) -> Result<Option<RawKey>, DecodeError> {
    let mut key_id = None;
    let mut public = Vec::new();
    let mut private = Zeroizing::new(Vec::new());
    r.read_struct_begin()?;
    while let Some((ttype, id)) = r.read_field_begin()? {
        match (id, ttype) {
            (2, TType::I32) => key_id = Some(r.read_i32()?),
            (4, TType::Binary) => public = r.read_binary()?,
            (5, TType::Binary) => private = Zeroizing::new(r.read_binary()?),
            _ => r.skip(ttype)?,
        }
    }
    r.read_struct_end();
    Ok(key_id.map(|key_id| RawKey {
        key_id,
        public,
        private,
    }))
}

/// Rules 1–3 and 5 of e2ee.md §5.4, in wire order; no fallback to the only or latest key.
fn validate(current_key_id: KeyId, entries: Vec<RawKey>) -> Result<KeyChain, E2eeError> {
    if entries.is_empty() {
        return Err(KeychainError::Empty.into());
    }
    let mut keys: Vec<KeyPair> = Vec::with_capacity(entries.len());
    for entry in entries {
        let id = entry.key_id;
        if keys.iter().any(|key| key.key_id == id) {
            return Err(KeychainError::DuplicateKeyId(id).into());
        }
        let (Ok(public), 32) = (<[u8; 32]>::try_from(entry.public), entry.private.len()) else {
            return Err(KeychainError::InvalidKeyLength(id).into());
        };
        let mut private = Secret32::from_bytes([0; 32]);
        private.expose_mut().copy_from_slice(&entry.private);
        if public_key(&private)? != public {
            return Err(KeychainError::PublicKeyMismatch(id).into());
        }
        keys.push(KeyPair {
            key_id: id,
            public,
            private,
        });
    }
    if !keys.iter().any(|key| key.key_id == current_key_id) {
        return Err(KeychainError::CurrentKeyMissing(current_key_id).into());
    }
    Ok(KeyChain {
        current_key_id,
        keys,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::e2ee::primitives::cbc_pkcs7_encrypt;
    use crate::e2ee::test_vectors::*;
    use crate::idl;
    use crate::thrift::{Proto, encode_value};

    const IDS: [KeyId; 8] = [10, 20, 30, 40, 50, 60, 70, 80];
    const LOGIN_PRIV: [u8; 32] = [99; 32];
    const SERVER_PRIV: [u8; 32] = [100; 32];

    /// `(key id, private, public)` of one fixture key.
    type Expected = (KeyId, [u8; 32], [u8; 32]);

    struct Fixture {
        info: E2eeLoginInfo,
        /// Keys in wire order.
        keys: Vec<Expected>,
    }

    fn pub_of(private: [u8; 32]) -> [u8; 32] {
        public_key(&Secret32::from_bytes(private)).unwrap()
    }

    fn login() -> LoginKeyPair {
        LoginKeyPair::from_private(Secret32::from_bytes(LOGIN_PRIV)).unwrap()
    }

    /// Thrift Compact `E2EEKeyChain`; key `i` has private key `[i + 1; 32]`.
    fn keychain_plaintext(ids: &[KeyId], corrupt_first: bool) -> (Vec<u8>, Vec<Expected>) {
        let keys: Vec<_> = ids
            .iter()
            .zip(1u8..)
            .map(|(&id, fill)| (id, [fill; 32], pub_of([fill; 32])))
            .collect();
        let keychain = idl::E2EEKeyChain {
            keychain: Some(
                keys.iter()
                    .enumerate()
                    .map(|(i, (id, private, public))| idl::E2EEKey {
                        version: Some(1),
                        key_id: Some(*id),
                        public_key: Some(bytes::Bytes::copy_from_slice(
                            if corrupt_first && i == 0 {
                                &[0; 32]
                            } else {
                                public
                            },
                        )),
                        private_key: Some(bytes::Bytes::copy_from_slice(private)),
                        created_time: None,
                    })
                    .collect(),
            ),
        };
        (encode_value(Proto::Compact, &keychain).to_vec(), keys)
    }

    /// The primary's side: P7 under `X25519(SERVER_PRIV, login public)`.
    fn encrypt_for_login(plaintext: &[u8]) -> Vec<u8> {
        let shared = x25519(&Secret32::from_bytes(SERVER_PRIV), login().public()).unwrap();
        cbc_pkcs7_encrypt(&kdf_key(&shared, &[]), &kdf_iv(&shared, &[]), plaintext).unwrap()
    }

    fn info(key_id: KeyId, encrypted_keychain: Vec<u8>) -> E2eeLoginInfo {
        E2eeLoginInfo {
            key_id,
            public_key: pub_of(SERVER_PRIV).to_vec(),
            encrypted_keychain,
            e2ee_version: Some(2),
        }
    }

    fn fixture(ids: &[KeyId], corrupt_first: bool) -> Fixture {
        let (plaintext, keys) = keychain_plaintext(ids, corrupt_first);
        Fixture {
            info: info(80, encrypt_for_login(&plaintext)),
            keys,
        }
    }

    fn assert_all_keys(chain: &KeyChain, expected: &[Expected]) {
        assert_eq!(chain.keys.len(), expected.len());
        for (key, (id, private, public)) in chain.keys.iter().zip(expected) {
            assert_eq!(key.key_id, *id);
            assert_eq!(key.private.expose(), private);
            assert_eq!(&key.public, public);
        }
    }

    // Ported from linejs `login_keychain.test.ts`:
    // https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/login_keychain.test.ts#L10-L64
    // Copyright (c) 2024-2026 Evex Developers. MIT License.
    #[test]
    fn keychain_selects_current_key_and_keeps_every_generation() {
        let f = fixture(&IDS, false);
        let chain = decrypt_keychain(login(), &f.info).unwrap();
        assert_eq!(chain.current_key_id, 80);
        assert_all_keys(&chain, &f.keys);
        let current = chain.keys.iter().find(|k| k.key_id == 80).unwrap();
        assert_eq!(current.private.expose(), &[8; 32]);
    }

    // Ported from linejs `login_keychain.test.ts`:
    // https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/login_keychain.test.ts#L66-L74
    // Copyright (c) 2024-2026 Evex Developers. MIT License.
    #[test]
    fn keychain_missing_current_key_fails() {
        let mut f = fixture(&IDS, false);
        f.info.key_id = 999;
        assert!(matches!(
            decrypt_keychain(login(), &f.info),
            Err(E2eeError::Keychain(KeychainError::CurrentKeyMissing(999)))
        ));
    }

    // Ported from linejs `login_keychain.test.ts`:
    // https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/login_keychain.test.ts#L76-L80
    // Copyright (c) 2024-2026 Evex Developers. MIT License.
    #[test]
    fn keychain_rejects_historical_pair_mismatch() {
        let f = fixture(&IDS, true);
        assert!(matches!(
            decrypt_keychain(login(), &f.info),
            Err(E2eeError::Keychain(KeychainError::PublicKeyMismatch(10)))
        ));
    }

    // Ported from linejs `login_keychain.test.ts`:
    // https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/login_keychain.test.ts#L82-L86
    // Copyright (c) 2024-2026 Evex Developers. MIT License.
    #[test]
    fn keychain_rejects_duplicate_ids() {
        let f = fixture(&[80, 80], false);
        assert!(matches!(
            decrypt_keychain(login(), &f.info),
            Err(E2eeError::Keychain(KeychainError::DuplicateKeyId(80)))
        ));
    }

    // Ported from linejs `login_keychain.test.ts` (the explicit-id half; we never fall back
    // to the only key):
    // https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/login_keychain.test.ts#L125-L137
    // Copyright (c) 2024-2026 Evex Developers. MIT License.
    #[test]
    fn keychain_never_falls_back_to_the_only_key() {
        let mut f = fixture(&[80], false);
        f.info.key_id = 81;
        assert!(matches!(
            decrypt_keychain(login(), &f.info),
            Err(E2eeError::Keychain(KeychainError::CurrentKeyMissing(81)))
        ));
    }

    #[test]
    fn server_public_key_uses_last_32_bytes() {
        let f = fixture(&IDS, false);
        let mut prefixed = f.info.clone();
        prefixed.public_key.insert(0, 0x05);
        let chain = decrypt_keychain(login(), &prefixed).unwrap();
        assert_all_keys(&chain, &f.keys);

        let mut short = f.info.clone();
        short.public_key.truncate(31);
        assert!(matches!(
            decrypt_keychain(login(), &short),
            Err(E2eeError::InvalidPublicKey)
        ));
    }

    #[test]
    fn unpadded_keychain_parses_up_to_stop() {
        let (mut plaintext, keys) = keychain_plaintext(&IDS, false);
        plaintext.resize(plaintext.len().next_multiple_of(16), 0);
        let mut encrypted = encrypt_for_login(&plaintext);
        encrypted.truncate(encrypted.len() - 16);
        let chain = decrypt_keychain(login(), &info(80, encrypted)).unwrap();
        assert_all_keys(&chain, &keys);
    }

    #[test]
    fn wrong_login_key_fails() {
        let f = fixture(&IDS, false);
        let wrong = LoginKeyPair::from_private(Secret32::from_bytes([98; 32])).unwrap();
        assert!(decrypt_keychain(wrong, &f.info).is_err());
    }

    #[test]
    fn empty_or_unaligned_ciphertext_is_decode_error() {
        for len in [0, 17] {
            assert!(matches!(
                decrypt_keychain(login(), &info(80, vec![0; len])),
                Err(E2eeError::Keychain(KeychainError::Decode))
            ));
        }
    }

    fn meta(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    fn payload_field(result: Result<Option<E2eeLoginInfo>, E2eeError>) -> String {
        match result {
            Err(E2eeError::Payload(message)) => message,
            other => panic!("expected a Payload error, got {other:?}"),
        }
    }

    #[test]
    fn parse_flat_metadata() {
        let f = fixture(&IDS, false);
        let public = STANDARD.encode(&f.info.public_key);
        let encrypted = STANDARD.encode(&f.info.encrypted_keychain);
        let parsed = parse_login_metadata(&meta(&[
            ("keyId", "80"),
            ("publicKey", &public),
            ("encryptedKeyChain", &encrypted),
            ("e2eeVersion", "1"),
            ("unrelated", "x"),
        ]))
        .unwrap()
        .unwrap();
        assert_eq!(
            parsed,
            E2eeLoginInfo {
                e2ee_version: Some(1),
                ..f.info.clone()
            }
        );
        assert_all_keys(&decrypt_keychain(login(), &parsed).unwrap(), &f.keys);
    }

    #[test]
    fn parse_nested_metadata() {
        let f = fixture(&IDS, false);
        let nested = serde_json::json!({
            "keyId": 80,
            "publicKey": STANDARD.encode(&f.info.public_key),
            "encryptedKeyChain": STANDARD.encode(&f.info.encrypted_keychain),
            "e2eeVersion": 2,
        })
        .to_string();
        let parsed = parse_login_metadata(&meta(&[("e2eeInfo", &nested)]))
            .unwrap()
            .unwrap();
        assert_eq!(parsed, f.info);
    }

    #[test]
    fn parse_metadata_without_keychain_is_none() {
        assert_eq!(parse_login_metadata(&BTreeMap::new()).unwrap(), None);
        assert_eq!(
            parse_login_metadata(&meta(&[("keyId", "80"), ("publicKey", "AAAA")])).unwrap(),
            None
        );
    }

    #[test]
    fn parse_metadata_rejects_invalid_fields() {
        let public = STANDARD.encode(pub_of(SERVER_PRIV));
        assert_eq!(
            payload_field(parse_login_metadata(&meta(&[
                ("keyId", "80"),
                ("publicKey", "not base64!"),
                ("encryptedKeyChain", "AAAA"),
            ]))),
            "e2eeInfo.publicKey missing or invalid"
        );
        assert_eq!(
            payload_field(parse_login_metadata(&meta(&[
                ("keyId", "abc"),
                ("publicKey", &public),
                ("encryptedKeyChain", "AAAA"),
            ]))),
            "e2eeInfo.keyId missing or invalid"
        );
        assert_eq!(
            payload_field(parse_login_metadata(&meta(&[
                ("keyId", "80"),
                ("encryptedKeyChain", "AAAA"),
            ]))),
            "e2eeInfo.publicKey missing or invalid"
        );
        assert_eq!(
            payload_field(parse_login_metadata(&meta(&[("e2eeInfo", "{not json")]))),
            "e2eeInfo missing or invalid"
        );
    }

    #[test]
    fn qr_secret_query_url_encodes_base64() {
        // base64(SENDER_PUB) = HJ/Yj0VgbZMqgMcYJK4VHRXXPnfeOOjgAIUuYU+ucBk=, computed with
        // `xxd -r -p | base64` (docs/src/prepare/e2ee.md §15.3 keys).
        let login = LoginKeyPair::from_private(secret(SENDER_PRIV)).unwrap();
        assert_eq!(login.public(), &hex32(SENDER_PUB));
        assert_eq!(
            login.qr_secret_query(),
            "?secret=HJ%2FYj0VgbZMqgMcYJK4VHRXXPnfeOOjgAIUuYU%2BucBk%3D&e2eeVersion=1"
        );
    }

    #[test]
    fn generate_gives_distinct_consistent_pairs() {
        let a = LoginKeyPair::generate().unwrap();
        let b = LoginKeyPair::generate().unwrap();
        assert_eq!(a.public(), &public_key(&a.private).unwrap());
        assert_eq!(b.public(), &public_key(&b.private).unwrap());
        assert_ne!(a.private.expose(), b.private.expose());
        assert_ne!(a.public(), b.public());
    }
}
