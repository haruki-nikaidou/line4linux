# E2EE function contract (`line_protocol::e2ee`)

> **Status: implemented** in milestone M3 by issues
> [#30](https://github.com/haruki-nikaidou/line4linux/issues/30) (Letter Sealing v1/v2),
> [#31](https://github.com/haruki-nikaidou/line4linux/issues/31) (group keys),
> [#32](https://github.com/haruki-nikaidou/line4linux/issues/32) (media) and
> [#33](https://github.com/haruki-nikaidou/line4linux/issues/33) (login key hand-over).
> The optional RustCrypto fallbacks `legacy-unclamped` and `gcm-nonce16` are default features
> of `line-protocol`. Its callers (the `line-service` pipelines, `line-api` login,
> `mocked-server`) are built against the signatures on this page. A change to a signature here
> is a change to the contract: update this page in the same change.

The module holds **pure functions** for LINE's Letter Sealing: no I/O, no RPCs, no storage, no
caches. Key selection, caching, TOFU, replay tracking, retries and the plaintext-fallback policy
belong to `line-service` ([service.md](service.md)); the RPCs that fetch keys belong to
`line-api` ([api.md](api.md)). Every algorithm here is specified in
[e2ee.md](../prepare/e2ee.md); this page fixes the Rust surface, based on the sketch in
[e2ee.md §18](../prepare/e2ee.md#18-implementation-notes-for-line4linux-rs).

## Invariants

These hold for every function in the module (hard rule 6 and
[e2ee.md §16.2](../prepare/e2ee.md#162-interop-constraints-vs-our-choices)):

1. **Verify before trusting plaintext.** v1 checks the MAC (constant time) before CBC
   decryption; v2 returns plaintext only after the GCM tag verifies; media checks the HMAC (and,
   for video, each chunk hash) before decrypting. On failure no plaintext byte is returned, and
   padding errors are never retried with padding disabled.
2. **Reject unknown key ids.** Functions never fall back to "the latest" or "the only" key. A
   key id that is not in the caller's key set, or a keychain whose current key id is missing, is
   an error.
3. **Never register or rotate identity keys.** The module has no function that generates an
   identity key pair for registration. The only key generation is the login ephemeral pair and
   group shared keys ([e2ee.md §4.4](../prepare/e2ee.md#44-rotation-and-what-a-secondary-device-must-not-do)).
4. **Secret material is zeroizing.** Private keys, shared secrets, group keys, derived message
   keys, media key material (KM) and decrypted keychains live in `Secret32` or
   `Zeroizing<Vec<u8>>`. Their `Debug` prints `<redacted>`; they implement neither `Serialize`
   nor `Display`. Nothing in the module logs.
5. **aws-lc-rs first.** All mandatory primitives use `aws-lc-rs`
   ([e2ee.md §17.1](../prepare/e2ee.md#171-primitive--crate)). RustCrypto crates are allowed only
   for the two receive-only gaps, each behind a cargo feature: `curve25519-dalek` for legacy
   unclamped group keys (`legacy-unclamped`) and `aes-gcm` for 16-byte GCM nonces
   (`gcm-nonce16`). Both are on by default and can be disabled with `default-features = false`.
   The workspace declares `line-protocol` without its default features, so that
   `cargo test -p line-protocol --no-default-features` really runs without them (the
   `mocked-server` dev-dependency would otherwise switch them on); `line-service` enables both.
6. **Randomness comes from aws-lc-rs's CSPRNG** (salts, nonce suffixes, group keys, ephemeral
   keys). Known-answer tests use crate-private variants that take these bytes explicitly; the
   public API never accepts caller-chosen salts.
7. **Strict input validation.** Mids in the v2 AAD must be 33 ASCII characters: a `u`, `c` or
   `r` prefix and 32 lowercase hex digits; anything else is rejected, never padded or truncated
   ([e2ee.md §7.2](../prepare/e2ee.md#72-aad-byte-layout-82-bytes-for-standard-mids)). Public
   keys are exactly 32 bytes; all-zero shared secrets are rejected.

## Types

```rust
/// Key id as carried in `E2EEPublicKey.keyId` (Thrift i32).
pub type KeyId = i32;

/// 32 bytes of secret material: an X25519 private key, a shared secret, a group key,
/// a message key or media key material. Zeroized on drop; Debug prints `<redacted>`.
pub struct Secret32(zeroize::Zeroizing<[u8; 32]>);

impl Secret32 {
    pub fn from_bytes(bytes: [u8; 32]) -> Self;
    /// Raw bytes, for the storage boundary only (keyring, SQLCipher columns).
    pub fn expose(&self) -> &[u8; 32];
}

/// One generation of the account's identity key.
pub struct KeyPair {
    pub key_id: KeyId,
    pub public: [u8; 32],
    pub private: Secret32,
}

/// Letter Sealing message format version.
pub enum SealVersion { V1, V2 }

/// The five `Message.chunks` of a sealed message (e2ee.md §8.2).
/// v1: [salt(8), C, MAC(16), BE32 sender key id, BE32 receiver key id]
/// v2: [salt(16), C‖tag, nonce(12 or 16), BE32 sender key id, BE32 receiver/group key id]
pub struct SealedChunks([Vec<u8>; 5]);

impl SealedChunks {
    /// Takes the first five wire chunks; fewer than five means "not sealed".
    pub fn from_wire(chunks: &[Vec<u8>]) -> Result<Self, E2eeError>;
    pub fn into_wire(self) -> Vec<Vec<u8>>;
    /// Sender and receiver (or group) key ids, decoded as big-endian unsigned integers of any
    /// length (`byte2int`); values that do not fit in `KeyId` are rejected.
    pub fn key_ids(&self) -> Result<(KeyId, KeyId), E2eeError>;
}

/// Fields of the message envelope that v2 authenticates (82-byte AAD).
pub struct Envelope<'a> {
    pub to: &'a str,            // Message.to: recipient mid (1:1) or group mid
    pub from: &'a str,          // Message.from: sender mid
    pub sender_key_id: KeyId,
    pub receiver_key_id: KeyId, // receiver key id (1:1) or group key id (group)
    pub content_type: i32,      // numeric ContentType, never its name
}
```

Content types that may be sealed: `NONE` 0, `IMAGE` 1, `VIDEO` 2, `AUDIO` 3, `FILE` 14,
`LOCATION` 15 ([e2ee.md §2](../prepare/e2ee.md#2-what-is-end-to-end-encrypted-scope)), exported as
`pub const SEALABLE_CONTENT_TYPES: [i32; 6]`. Whether a given chat may seal a type is decided by
the caller from the negotiation's `allowedTypes`.

### Errors

```rust
#[derive(Debug, thiserror::Error)]
// `#[error(..)]` messages omitted here; they name the failure, never secret values.
pub enum E2eeError {
    MalformedChunks,                    // count, lengths or key-id encoding wrong
    VersionMismatch,                    // e2eeVersion disagrees with the salt length
    InvalidMid,                         // not 33 chars of [ucr] + 32 lowercase hex
    InvalidPublicKey,                   // not 32 bytes (after normalisation)
    WeakSharedSecret,                   // X25519 produced the all-zero value
    KeyIdMismatch,                      // Envelope key ids differ from the chunks' key ids
    UnsupportedNonceLength(usize),      // v2 nonce other than 12 (or 16 with `gcm-nonce16`)
    AuthenticationFailed,               // v1 MAC, v2 GCM tag, media HMAC or chunk hash
    Padding,                            // PKCS#7 invalid after a verified MAC
    Truncated,                          // media blob shorter than the 32-byte tag, etc.
    Payload(String),                    // plaintext or login metaData is not the expected JSON
    Keychain(KeychainError),            // login hand-over validation, see below
    Crypto,                             // aws-lc-rs reported an internal failure
}
```

`line-service` maps these to the message E2EE states in `line-core` (cannot decrypt, encrypted
for a key this device does not have, …); unknown key ids are detected by the caller before any
function here runs, because only the caller holds the key set
([e2ee.md §7.4](../prepare/e2ee.md#74-decryption-key-selection)).

## Functions

### Key agreement and derivation

| Function | Spec |
|---|---|
| `pub fn x25519(private: &Secret32, peer_public: &[u8; 32]) -> Result<Secret32, E2eeError>` | P1, RFC 7748 with clamping (aws-lc-rs `agreement::agree`); rejects an all-zero result |
| `pub fn public_key(private: &Secret32) -> Result<[u8; 32], E2eeError>` | `X25519(k, 9)`; used to validate keychain pairs |
| `pub fn fold(hash: &[u8; 32]) -> [u8; 16]` | `out[i] = h[i] ^ h[i+16]` ([§1](../prepare/e2ee.md#1-notation)) |
| `pub fn kdf_key(secret: &Secret32, salt: &[u8]) -> Secret32` | P2/P7: `SHA256(S ‖ salt ‖ "Key")`; empty salt for the saltless wrap |
| `pub fn kdf_iv(secret: &Secret32, salt: &[u8]) -> [u8; 16]` | P3/P7: `fold(SHA256(S ‖ salt ‖ "IV"))` |

Primitive numbers (P1–P17) refer to
[e2ee.md §3](../prepare/e2ee.md#3-primitive-inventory).

### Letter Sealing (1:1 and group messages)

```rust
/// Version to open with: `e2eeVersion` from contentMetadata (absent ⇒ 2), cross-checked
/// against the salt length (8 ⇒ v1, 16 ⇒ v2).
pub fn detect_version(e2ee_version: Option<&str>, chunks: &SealedChunks)
    -> Result<SealVersion, E2eeError>;

/// The 82-byte v2 AAD: to ‖ from ‖ BE32(sender) ‖ BE32(receiver) ‖ BE32(2) ‖ BE32(content type).
pub fn aad_v2(env: &Envelope<'_>) -> Result<[u8; 82], E2eeError>;

/// v2 seal: random 16-byte salt, nonce = BE64(nonce_counter) ‖ 4 random bytes, AES-256-GCM.
/// `nonce_counter` is the caller's persisted per-chat counter; the caller bumps it after use.
pub fn seal_v2(secret: &Secret32, env: &Envelope<'_>, nonce_counter: u64, plaintext: &[u8])
    -> Result<SealedChunks, E2eeError>;

/// v2 open. `env` key ids must equal `chunks.key_ids()`. Accepts 12-byte nonces; 16-byte
/// nonces (CHRLINE-era senders) only with the `gcm-nonce16` feature.
pub fn open_v2(secret: &Secret32, env: &Envelope<'_>, chunks: &SealedChunks)
    -> Result<Zeroizing<Vec<u8>>, E2eeError>;

/// v1 seal, only when the peer negotiated specVersion = 1: random 8-byte salt,
/// AES-256-CBC + PKCS#7, MAC = AES-256-ECB(Key, fold(SHA256(C))).
pub fn seal_v1(secret: &Secret32, sender_key_id: KeyId, receiver_key_id: KeyId, plaintext: &[u8])
    -> Result<SealedChunks, E2eeError>;

/// v1 open: constant-time MAC check first, then decrypt, then strict PKCS#7.
pub fn open_v1(secret: &Secret32, chunks: &SealedChunks)
    -> Result<Zeroizing<Vec<u8>>, E2eeError>;
```

`secret` is the X25519 shared secret the caller computed with `x25519` from the key pair it
selected ([e2ee.md §7.4](../prepare/e2ee.md#74-decryption-key-selection)). Group messages use the
same functions with `secret = group_shared_secret(g, sender_public)`, `to` = the group mid and
`receiver_key_id` = the group key id
([§9.3](../prepare/e2ee.md#93-group-message-encryption)). Specs:
[§6](../prepare/e2ee.md#6-letter-sealing-v1-11), [§7](../prepare/e2ee.md#7-letter-sealing-v2-11),
[§7.3](../prepare/e2ee.md#73-nonce), [§8.2](../prepare/e2ee.md#82-chunks-layout),
[§8.3](../prepare/e2ee.md#83-contentmetadata-flags).

### Plaintext payloads

```rust
pub enum Payload {
    /// NONE (0): {"text": …, "REPLACE"?: {…}}
    Text { text: String, replace: Option<serde_json::Value> },
    /// LOCATION (15): {"location": {title, address, latitude, longitude, …}}
    Location(LocationPayload),
    /// IMAGE/VIDEO/AUDIO/FILE: {"keyMaterial": b64(KM), "fileName": …}
    Media { key_material: Secret32, file_name: Option<String> },
}

pub struct LocationPayload {
    pub title: Option<String>,
    pub address: Option<String>,
    pub latitude: f64,
    pub longitude: f64,
    pub phone: Option<String>,
    pub category_id: Option<String>,
    pub provider: Option<String>,
    pub accuracy: Option<f64>,
    pub altitude_meters: Option<f64>,
}

pub fn encode_payload(payload: &Payload) -> Zeroizing<Vec<u8>>;
/// Lenient about unknown keys, strict about JSON validity and about the shape that
/// `content_type` requires.
pub fn decode_payload(content_type: i32, plaintext: &[u8]) -> Result<Payload, E2eeError>;
```

Spec: [e2ee.md §8.4](../prepare/e2ee.md#84-plaintext-payloads-utf-8-json-compact). The encoded
payload is wrapped in `Zeroizing` because the media variant carries KM.

### Group keys

```rust
/// A fresh group shared key: 32 CSPRNG bytes, clamped (k[0] &= 248; k[31] &= 127; k[31] |= 64).
pub fn generate_group_key() -> Result<Secret32, E2eeError>;

/// P8: AES-256-CBC + PKCS#7 under the saltless key/IV of X25519(creator, member) → 48 bytes.
pub fn wrap_group_key(creator_private: &Secret32, member_public: &[u8; 32], group_key: &Secret32)
    -> Result<[u8; 48], E2eeError>;

/// Inverse of `wrap_group_key`, using our private key for `receiverKeyId` and the creator's
/// public key for `creatorKeyId`.
pub fn unwrap_group_key(receiver_private: &Secret32, creator_public: &[u8; 32], wrapped: &[u8])
    -> Result<Secret32, E2eeError>;

/// S = X25519(g, sender_public), clamped (standard RFC 7748).
pub fn group_shared_secret(group_key: &Secret32, sender_public: &[u8; 32])
    -> Result<Secret32, E2eeError>;

/// Feature `legacy-unclamped`: S over all 256 bits of `group_key` (curve25519-dalek
/// `mul_bits_be`), for groups created by buggy third-party clients. Returns `None` when
/// `group_key` is already clamped, because the result would equal `group_shared_secret`.
#[cfg(feature = "legacy-unclamped")]
pub fn group_shared_secret_unclamped(group_key: &Secret32, sender_public: &[u8; 32])
    -> Result<Option<Secret32>, E2eeError>;
```

When the feature is on, callers try the unclamped secret first and then the clamped one, the
order linejs uses. Specs: [e2ee.md §4.5](../prepare/e2ee.md#45-clamping),
[§9.1](../prepare/e2ee.md#91-creating-and-registering-a-group-key),
[§9.2](../prepare/e2ee.md#92-retrieving-and-unwrapping).

### Media

```rust
pub const MEDIA_TAG_LEN: usize = 32;
pub const MEDIA_CHUNK_LEN: usize = 131_072; // 128 KiB = 8192 AES blocks

/// Tag over the whole ciphertext (image, audio, file) or over the chunk-hash list (video).
pub enum TagMode { Whole, Chunked }

/// P12: HKDF-SHA256(ikm = KM, salt = empty, info = "FileEncryption", L = 76).
pub struct MediaKeys { pub enc_key: Secret32, pub mac_key: Secret32, pub iv: [u8; 12] }
pub fn media_keys(key_material: &Secret32) -> Result<MediaKeys, E2eeError>;

/// A fresh 32-byte KM from the CSPRNG.
pub fn generate_key_material() -> Result<Secret32, E2eeError>;

pub struct EncryptedMedia {
    /// C ‖ tag, uploaded to OBS.
    pub blob: Vec<u8>,
    /// Chunked mode only: SHA256(C_0) ‖ … ‖ SHA256(C_N), uploaded as the `__ud-hash` sidecar.
    pub hash_list: Option<Vec<u8>>,
}

/// AES-256-CTR from counter block iv ‖ 00000000, then HMAC-SHA256 per `mode`.
/// Previews are encrypted with the same KM (required for interop; see the keystream-reuse
/// note in e2ee.md §10.3).
pub fn media_encrypt(key_material: &Secret32, plaintext: &[u8], mode: TagMode)
    -> Result<EncryptedMedia, E2eeError>;

/// Checks length ≥ 32, verifies the tag in constant time, then decrypts.
pub fn media_verify_then_decrypt(key_material: &Secret32, blob: &[u8], mode: TagMode)
    -> Result<Vec<u8>, E2eeError>;

/// Streaming / random-access decryption of chunked (video) media.
pub struct ChunkedMediaDecryptor { /* keys, verified hash list */ }

impl ChunkedMediaDecryptor {
    /// Verifies HMAC(mac_key, hash_list) == tag before anything is decrypted.
    pub fn new(key_material: &Secret32, hash_list: &[u8], tag: &[u8; 32])
        -> Result<Self, E2eeError>;
    /// Checks SHA256(chunk) against entry `index` of the hash list, then decrypts with
    /// counter block iv ‖ BE32(index · 8192).
    pub fn decrypt_chunk(&self, index: usize, chunk: &[u8]) -> Result<Vec<u8>, E2eeError>;
}
```

Decrypted media is ordinary content, not key material, so it is returned as `Vec<u8>`; where it
is stored is the media cache's concern. Specs: [e2ee.md §10.2](../prepare/e2ee.md#102-key-derivation-and-encryption),
[§10.3](../prepare/e2ee.md#103-upload-obs-and-message).

### Login key hand-over (QR + PIN)

```rust
/// Ephemeral X25519 pair for one QR login; dropped (and zeroized) when login ends.
pub struct LoginKeyPair { /* private: Secret32, public: [u8; 32] */ }

impl LoginKeyPair {
    pub fn generate() -> Result<Self, E2eeError>;
    pub fn public(&self) -> &[u8; 32];
    /// The query appended to the QR callback URL:
    /// "?secret=" + urlencode(base64(public)) + "&e2eeVersion=1".
    pub fn qr_secret_query(&self) -> String;
}

/// The `e2eeInfo` of a QR login response, base64 fields already decoded.
pub struct E2eeLoginInfo {
    pub key_id: KeyId,                 // the account's current key id
    pub public_key: Vec<u8>,           // server/primary public key, maybe type-prefixed
    pub encrypted_keychain: Vec<u8>,
    pub e2ee_version: Option<i32>,
}

/// Reads `metaData` either as flat keys {keyId, publicKey, encryptedKeyChain, e2eeVersion}
/// or as a nested JSON string under "e2eeInfo". `Ok(None)`: no keychain was handed over,
/// so the session runs without E2EE (never register a new key instead).
pub fn parse_login_metadata(meta: &std::collections::BTreeMap<String, String>)
    -> Result<Option<E2eeLoginInfo>, E2eeError>;

/// The account's identity keys handed to this device, all generations. `Clone`, so
/// `line_api::LoginCredentials` can carry it.
#[derive(Debug, Clone)]
pub struct KeyChain {
    pub current_key_id: KeyId,
    pub keys: Vec<KeyPair>,
}

/// S = X25519(e_priv, last 32 bytes of info.public_key); P7 AES-256-CBC decrypt (PKCS#7
/// stripped when valid, otherwise parsed raw); Thrift Compact `E2EEKeyChain` decode;
/// validation rules 1–3 and 5 of e2ee.md §5.4. Consumes the login key pair.
pub fn decrypt_keychain(login: LoginKeyPair, info: &E2eeLoginInfo)
    -> Result<KeyChain, E2eeError>;

#[derive(Debug, thiserror::Error)]
pub enum KeychainError {
    Decode,                          // not a Compact E2EEKeyChain
    Empty,                           // rule 1
    DuplicateKeyId(KeyId),           // rule 1
    InvalidKeyLength(KeyId),         // rule 2: key not 32 bytes
    PublicKeyMismatch(KeyId),        // rule 2: X25519(priv, 9) != pub
    CurrentKeyMissing(KeyId),        // rule 3: info.key_id not in the keychain
}
```

Rule 4 of [e2ee.md §5.4](../prepare/e2ee.md#54-keychain-plaintext-and-validation), comparing the
current key with `getE2EEPublicKeys()` once the access token is installed, needs an RPC and
therefore belongs to the login flow in `line-api` ([`LineClient`](api.md#lineclient-line_apiclient));
a mismatch aborts login without registering a replacement. `parse_login_metadata` takes the
generated `QrCodeLoginV2Response.metaData` map as it is. Flow:
[e2ee.md §5.1](../prepare/e2ee.md#51-qr-code-login-sqr-all-device-types).

## Deliberately absent

| Not provided | Why |
|---|---|
| Identity key generation or registration | invariant 3 |
| E-mail login `secret` (P11), `deviceSecret` (P10), RSA credential encryption (P15) | e-mail/password login is reference only, not in the MVP ([e2ee.md §14](../prepare/e2ee.md#14-login-credential-crypto-rsa), [§18](../prepare/e2ee.md#18-implementation-notes-for-line4linux-rs)) |
| AES-GCM-SIV QR identifier (P16) | no reference login path uses it ([§5.5](../prepare/e2ee.md#55-aes-gcm-siv-encrypted-qr-identifier-unverified-usage)) |
| Key backup restore, VoIP (P17) | not implementable from public information / post-MVP |
| Caches, key stores, counters, replay and TOFU state | engine state, owned by `line-service` |

## Tests and fakes

The module needs no fake: its functions are deterministic apart from the CSPRNG, and every
caller can use the real implementation with synthetic keys. Tests live in `line-protocol`:

- the known-answer vectors of [e2ee.md §15.3](../prepare/e2ee.md#153-known-answer-vectors-computed-for-this-page)
  (v1, v2, group wrap, media) and OkLine's media vector;
- the linejs vectors and negative cases of
  [§15.1](../prepare/e2ee.md#151-vectors-in-linejs-tests-mit-reusable-in-rust-unit-tests)
  (clamping, keychain fixture and its failures, chunked media tag, location AAD), ported with
  attribution (MIT);
- tamper, truncation and wrong-key cases that must fail before any plaintext is returned.

Key-selection and cache tests run in `line-service` against `mocked-server`, which uses this
module with synthetic keys to answer the E2EE RPCs ([Test strategy](testing.md)).
