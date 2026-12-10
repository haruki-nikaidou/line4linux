//! Letter Sealing v1 and v2 for 1:1 and group messages (e2ee.md §6, §7, §8.2, §9.3).

use std::fmt;

use aws_lc_rs::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use aws_lc_rs::constant_time::verify_slices_are_equal;
use zeroize::Zeroizing;

use super::primitives::{
    cbc_decrypt_raw, cbc_pkcs7_encrypt, ecb_encrypt_block, random, sha256, strip_pkcs7,
};
use super::{E2eeError, KeyId, Secret32, fold, kdf_iv, kdf_key};

const V1_SALT_LEN: usize = 8;
const V1_MAC_LEN: usize = 16;
const V2_SALT_LEN: usize = 16;
const GCM_TAG_LEN: usize = 16;
const MID_LEN: usize = 33;

/// Letter Sealing message format version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SealVersion {
    V1,
    V2,
}

/// The five `Message.chunks` of a sealed message (e2ee.md §8.2).
/// v1: `[salt(8), C, MAC(16), BE32 sender key id, BE32 receiver key id]`
/// v2: `[salt(16), C‖tag, nonce(12 or 16), BE32 sender key id, BE32 receiver/group key id]`
#[derive(Clone)]
pub struct SealedChunks([Vec<u8>; 5]);

impl fmt::Debug for SealedChunks {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("SealedChunks")
            .field(&self.0.each_ref().map(Vec::len))
            .finish()
    }
}

impl SealedChunks {
    /// Takes the first five wire chunks; fewer than five means "not sealed".
    pub fn from_wire(chunks: &[Vec<u8>]) -> Result<Self, E2eeError> {
        chunks
            .first_chunk::<5>()
            .map(|five| Self(five.clone()))
            .ok_or(E2eeError::MalformedChunks)
    }

    pub fn into_wire(self) -> Vec<Vec<u8>> {
        self.0.into()
    }

    /// Sender and receiver (or group) key ids, decoded as big-endian unsigned integers of any
    /// length (`byte2int`); values that do not fit in `KeyId` are rejected.
    pub fn key_ids(&self) -> Result<(KeyId, KeyId), E2eeError> {
        Ok((byte2int(&self.0[3])?, byte2int(&self.0[4])?))
    }
}

/// Big-endian unsigned integer of any length; leading zero bytes are allowed.
fn byte2int(bytes: &[u8]) -> Result<KeyId, E2eeError> {
    if bytes.is_empty() {
        return Err(E2eeError::MalformedChunks);
    }
    let mut value: u64 = 0;
    for &byte in bytes {
        value = (value << 8) | u64::from(byte);
        if value > KeyId::MAX as u64 {
            return Err(E2eeError::MalformedChunks);
        }
    }
    KeyId::try_from(value).map_err(|_| E2eeError::MalformedChunks)
}

/// Fields of the message envelope that v2 authenticates (82-byte AAD).
#[derive(Debug, Clone, Copy)]
pub struct Envelope<'a> {
    /// `Message.to`: recipient mid (1:1) or group mid.
    pub to: &'a str,
    /// `Message.from`: sender mid.
    pub from: &'a str,
    pub sender_key_id: KeyId,
    /// Receiver key id (1:1) or group key id (group).
    pub receiver_key_id: KeyId,
    /// Numeric `ContentType`, never its name.
    pub content_type: i32,
}

/// Version to open with: `e2eeVersion` from contentMetadata (absent ⇒ 2), cross-checked
/// against the salt length (8 ⇒ v1, 16 ⇒ v2).
pub fn detect_version(
    e2ee_version: Option<&str>,
    chunks: &SealedChunks,
) -> Result<SealVersion, E2eeError> {
    let (version, salt_len) = match e2ee_version {
        None | Some("2") => (SealVersion::V2, V2_SALT_LEN),
        Some("1") => (SealVersion::V1, V1_SALT_LEN),
        Some(_) => return Err(E2eeError::VersionMismatch),
    };
    if chunks.0[0].len() != salt_len {
        return Err(E2eeError::VersionMismatch);
    }
    Ok(version)
}

/// A mid as it enters the AAD: `u`, `c` or `r`, then 32 lowercase hex digits.
fn mid_bytes(mid: &str) -> Result<&[u8; MID_LEN], E2eeError> {
    let bytes: &[u8; MID_LEN] = mid
        .as_bytes()
        .try_into()
        .map_err(|_| E2eeError::InvalidMid)?;
    let well_formed = matches!(bytes[0], b'u' | b'c' | b'r')
        && bytes[1..]
            .iter()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    if well_formed {
        Ok(bytes)
    } else {
        Err(E2eeError::InvalidMid)
    }
}

/// The 82-byte v2 AAD: to ‖ from ‖ BE32(sender) ‖ BE32(receiver) ‖ BE32(2) ‖ BE32(content type).
pub fn aad_v2(env: &Envelope<'_>) -> Result<[u8; 82], E2eeError> {
    let to = mid_bytes(env.to)?;
    let from = mid_bytes(env.from)?;
    let mut aad = [0u8; 82];
    aad[..33].copy_from_slice(to);
    aad[33..66].copy_from_slice(from);
    aad[66..70].copy_from_slice(&env.sender_key_id.to_be_bytes());
    aad[70..74].copy_from_slice(&env.receiver_key_id.to_be_bytes());
    aad[74..78].copy_from_slice(&2i32.to_be_bytes());
    aad[78..82].copy_from_slice(&env.content_type.to_be_bytes());
    Ok(aad)
}

fn gcm_key(key: &Secret32) -> Result<LessSafeKey, E2eeError> {
    UnboundKey::new(&AES_256_GCM, key.expose())
        .map(LessSafeKey::new)
        .map_err(|_| E2eeError::Crypto)
}

/// v2 seal: random 16-byte salt, nonce = BE64(nonce_counter) ‖ 4 random bytes, AES-256-GCM.
/// `nonce_counter` is the caller's persisted per-chat counter; the caller bumps it after use.
pub fn seal_v2(
    secret: &Secret32,
    env: &Envelope<'_>,
    nonce_counter: u64,
    plaintext: &[u8],
) -> Result<SealedChunks, E2eeError> {
    let mut nonce = [0u8; 12];
    nonce[..8].copy_from_slice(&nonce_counter.to_be_bytes());
    nonce[8..].copy_from_slice(&random::<4>()?);
    seal_v2_with(secret, env, random::<16>()?, nonce, plaintext)
}

fn seal_v2_with(
    secret: &Secret32,
    env: &Envelope<'_>,
    salt: [u8; V2_SALT_LEN],
    nonce: [u8; 12],
    plaintext: &[u8],
) -> Result<SealedChunks, E2eeError> {
    let aad = aad_v2(env)?;
    let key = gcm_key(&kdf_key(secret, &salt))?;
    let mut sealed = Vec::with_capacity(plaintext.len() + GCM_TAG_LEN);
    sealed.extend_from_slice(plaintext);
    key.seal_in_place_append_tag(
        Nonce::assume_unique_for_key(nonce),
        Aad::from(&aad[..]),
        &mut sealed,
    )
    .map_err(|_| E2eeError::Crypto)?;
    Ok(SealedChunks([
        salt.to_vec(),
        sealed,
        nonce.to_vec(),
        env.sender_key_id.to_be_bytes().to_vec(),
        env.receiver_key_id.to_be_bytes().to_vec(),
    ]))
}

/// v2 open. `env` key ids must equal `chunks.key_ids()`. Accepts 12-byte nonces; 16-byte
/// nonces (CHRLINE-era senders) only with the `gcm-nonce16` feature.
pub fn open_v2(
    secret: &Secret32,
    env: &Envelope<'_>,
    chunks: &SealedChunks,
) -> Result<Zeroizing<Vec<u8>>, E2eeError> {
    let [salt, sealed, nonce, _, _] = &chunks.0;
    if salt.len() != V2_SALT_LEN || sealed.len() < GCM_TAG_LEN {
        return Err(E2eeError::MalformedChunks);
    }
    if chunks.key_ids()? != (env.sender_key_id, env.receiver_key_id) {
        return Err(E2eeError::KeyIdMismatch);
    }
    let aad = aad_v2(env)?;
    match nonce.len() {
        12 => open_gcm_nonce12(&kdf_key(secret, salt), nonce, &aad, sealed),
        #[cfg(feature = "gcm-nonce16")]
        16 => open_gcm_nonce16(&kdf_key(secret, salt), nonce, &aad, sealed),
        len => Err(E2eeError::UnsupportedNonceLength(len)),
    }
}

fn open_gcm_nonce12(
    key: &Secret32,
    nonce: &[u8],
    aad: &[u8],
    sealed: &[u8],
) -> Result<Zeroizing<Vec<u8>>, E2eeError> {
    let nonce = Nonce::try_assume_unique_for_key(nonce).map_err(|_| E2eeError::Crypto)?;
    let mut buf = Zeroizing::new(sealed.to_vec());
    let len = gcm_key(key)?
        .open_in_place(nonce, Aad::from(aad), &mut buf)
        .map_err(|_| E2eeError::AuthenticationFailed)?
        .len();
    buf.truncate(len);
    Ok(buf)
}

/// AES-256-GCM with a 16-byte nonce (GHASH-derived counter), which aws-lc-rs lacks
/// (e2ee.md §7.3, §17.1).
#[cfg(feature = "gcm-nonce16")]
fn open_gcm_nonce16(
    key: &Secret32,
    nonce: &[u8],
    aad: &[u8],
    sealed: &[u8],
) -> Result<Zeroizing<Vec<u8>>, E2eeError> {
    use aes_gcm::aead::consts::U16;
    use aes_gcm::{AeadInOut, AesGcm, KeyInit, Nonce as GcmNonce, Tag, aes::Aes256};

    let cipher =
        AesGcm::<Aes256, U16>::new_from_slice(key.expose()).map_err(|_| E2eeError::Crypto)?;
    let nonce = GcmNonce::<U16>::try_from(nonce).map_err(|_| E2eeError::Crypto)?;
    let (ciphertext, tag) = sealed.split_at(sealed.len() - GCM_TAG_LEN);
    let tag = Tag::<U16>::try_from(tag).map_err(|_| E2eeError::Crypto)?;
    let mut buf = Zeroizing::new(ciphertext.to_vec());
    cipher
        .decrypt_inout_detached(&nonce, aad, buf.as_mut_slice().into(), &tag)
        .map_err(|_| E2eeError::AuthenticationFailed)?;
    Ok(buf)
}

/// v1 seal, only when the peer negotiated specVersion = 1: random 8-byte salt,
/// AES-256-CBC + PKCS#7, MAC = AES-256-ECB(Key, fold(SHA256(C))).
pub fn seal_v1(
    secret: &Secret32,
    sender_key_id: KeyId,
    receiver_key_id: KeyId,
    plaintext: &[u8],
) -> Result<SealedChunks, E2eeError> {
    seal_v1_with(
        secret,
        sender_key_id,
        receiver_key_id,
        random::<V1_SALT_LEN>()?,
        plaintext,
    )
}

fn seal_v1_with(
    secret: &Secret32,
    sender_key_id: KeyId,
    receiver_key_id: KeyId,
    salt: [u8; V1_SALT_LEN],
    plaintext: &[u8],
) -> Result<SealedChunks, E2eeError> {
    let key = kdf_key(secret, &salt);
    let ciphertext = cbc_pkcs7_encrypt(&key, &kdf_iv(secret, &salt), plaintext)?;
    let mac = v1_mac(&key, &ciphertext)?;
    Ok(SealedChunks([
        salt.to_vec(),
        ciphertext,
        mac.to_vec(),
        sender_key_id.to_be_bytes().to_vec(),
        receiver_key_id.to_be_bytes().to_vec(),
    ]))
}

fn v1_mac(key: &Secret32, ciphertext: &[u8]) -> Result<[u8; V1_MAC_LEN], E2eeError> {
    ecb_encrypt_block(key, &fold(&sha256(ciphertext)))
}

/// v1 open: constant-time MAC check first, then decrypt, then strict PKCS#7.
pub fn open_v1(secret: &Secret32, chunks: &SealedChunks) -> Result<Zeroizing<Vec<u8>>, E2eeError> {
    let [salt, ciphertext, mac, _, _] = &chunks.0;
    if salt.len() != V1_SALT_LEN
        || ciphertext.is_empty()
        || !ciphertext.len().is_multiple_of(16)
        || mac.len() != V1_MAC_LEN
    {
        return Err(E2eeError::MalformedChunks);
    }
    let key = kdf_key(secret, salt);
    verify_slices_are_equal(&v1_mac(&key, ciphertext)?, mac)
        .map_err(|_| E2eeError::AuthenticationFailed)?;
    let mut plaintext = cbc_decrypt_raw(&key, &kdf_iv(secret, salt), ciphertext)?;
    strip_pkcs7(&mut plaintext)?;
    Ok(plaintext)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::e2ee::payload::{LocationPayload, Payload, decode_payload, encode_payload};
    use crate::e2ee::test_vectors::*;
    use crate::e2ee::{public_key, x25519};

    const TO: &str = "u8ae764e8e69e6bd4ecdd9b6ea0c40fce";
    const FROM: &str = "uf1a2b3c4d5e6f7a8b9c0d1e2f3a4b5c6";
    const V2_PLAINTEXT: &[u8] = br#"{"text":"hello from pure Go V2 test vector"}"#;
    const V2_SALT: &str = "0102030405060708090a0b0c0d0e0f10";
    const V2_NONCE: &str = "0000000000000001aabbccdd";

    fn env(content_type: i32) -> Envelope<'static> {
        Envelope {
            to: TO,
            from: FROM,
            sender_key_id: 42,
            receiver_key_id: 99,
            content_type,
        }
    }

    fn v2_vector() -> SealedChunks {
        seal_v2_with(
            &secret(SHARED),
            &env(0),
            hex(V2_SALT).try_into().unwrap(),
            hex(V2_NONCE).try_into().unwrap(),
            V2_PLAINTEXT,
        )
        .expect("seals")
    }

    /// `chunks` with one bit of `chunks[index][byte]` flipped.
    fn flipped(chunks: &SealedChunks, index: usize, byte: usize) -> SealedChunks {
        let mut wire = chunks.clone().into_wire();
        wire[index][byte] ^= 0x01;
        SealedChunks::from_wire(&wire).unwrap()
    }

    fn with_chunk(chunks: &SealedChunks, index: usize, value: Vec<u8>) -> SealedChunks {
        let mut wire = chunks.clone().into_wire();
        wire[index] = value;
        SealedChunks::from_wire(&wire).unwrap()
    }

    fn assert_err<T: fmt::Debug>(result: Result<T, E2eeError>, expected: E2eeError) {
        let err = result.expect_err("expected an error");
        assert_eq!(
            std::mem::discriminant(&err),
            std::mem::discriminant(&expected),
            "expected {expected:?}, got {err:?}"
        );
        if let (E2eeError::UnsupportedNonceLength(a), E2eeError::UnsupportedNonceLength(b)) =
            (&err, &expected)
        {
            assert_eq!(a, b);
        }
    }

    // docs/src/prepare/e2ee.md §15.3 (v2).
    #[test]
    fn v2_known_answer() {
        let aad = aad_v2(&env(0)).unwrap();
        assert_eq!(
            aad.to_vec(),
            hex(
                "75386165373634653865363965366264346563646439623665613063343066636575663161
                 32623363346435653666376138623963306431653266336134623563360000002a00000063
                 0000000200000000"
            )
        );
        let chunks = v2_vector();
        let sealed = hex(
            "2e4b593f4113650250bf8433720cd30ad6b2985a9b8b232393ecd9de71d154e31d55ebbaea793ef5efb1349c
             babbeb3b38f41bd1000fdedf3e7ed36f",
        );
        assert_eq!(
            chunks.clone().into_wire(),
            vec![
                hex(V2_SALT),
                sealed,
                hex(V2_NONCE),
                hex("0000002a"),
                hex("00000063"),
            ]
        );
        let opened = open_v2(&secret(SHARED), &env(0), &chunks).unwrap();
        assert_eq!(&opened[..], V2_PLAINTEXT);
    }

    #[test]
    fn seal_v2_uses_counter_and_fresh_salt() {
        let s = secret(SHARED);
        let first = seal_v2(&s, &env(0), 1, b"same input").unwrap();
        let second = seal_v2(&s, &env(0), 1, b"same input").unwrap();
        assert_eq!(first.0[2].len(), 12);
        assert_eq!(first.0[2][..8], 1u64.to_be_bytes());
        assert_eq!(first.key_ids().unwrap(), (42, 99));
        assert_ne!(first.0[0], second.0[0]);
        assert_eq!(&open_v2(&s, &env(0), &first).unwrap()[..], b"same input");
        assert_eq!(&open_v2(&s, &env(0), &second).unwrap()[..], b"same input");
    }

    #[test]
    fn v2_rejects_tampering() {
        let s = secret(SHARED);
        let chunks = v2_vector();
        let tag_byte = chunks.0[1].len() - 1;
        for (index, byte) in [(1, 0), (1, tag_byte), (0, 3), (2, 11)] {
            assert_err(
                open_v2(&s, &env(0), &flipped(&chunks, index, byte)),
                E2eeError::AuthenticationFailed,
            );
        }
        assert_err(
            open_v2(&s, &env(15), &chunks),
            E2eeError::AuthenticationFailed,
        );
        let swapped = Envelope {
            to: FROM,
            from: TO,
            ..env(0)
        };
        assert_err(
            open_v2(&s, &swapped, &chunks),
            E2eeError::AuthenticationFailed,
        );
        let other_ids = Envelope {
            receiver_key_id: 100,
            ..env(0)
        };
        assert_err(open_v2(&s, &other_ids, &chunks), E2eeError::KeyIdMismatch);
        let stranger = public_key(&Secret32::from_bytes([5; 32])).unwrap();
        let wrong = x25519(&secret(RECEIVER_PRIV), &stranger).unwrap();
        assert_err(
            open_v2(&wrong, &env(0), &chunks),
            E2eeError::AuthenticationFailed,
        );
        assert_err(
            open_v2(&s, &env(0), &with_chunk(&chunks, 1, vec![0; 15])),
            E2eeError::MalformedChunks,
        );
        assert_err(
            open_v2(&s, &env(0), &with_chunk(&chunks, 0, vec![0; 8])),
            E2eeError::MalformedChunks,
        );
    }

    #[test]
    fn aad_rejects_malformed_mids() {
        let valid = "u0123456789abcdef0123456789abcdef";
        assert!(
            aad_v2(&Envelope {
                to: valid,
                ..env(0)
            })
            .is_ok()
        );
        for bad in [
            "u0123456789abcdef0123456789abcde",
            "u0123456789abcdef0123456789abcdef0",
            "u0123456789ABCDEF0123456789abcdef",
            "x0123456789abcdef0123456789abcdef",
            "u0123456789abcdefg123456789abcdef",
        ] {
            assert_err(
                aad_v2(&Envelope { to: bad, ..env(0) }),
                E2eeError::InvalidMid,
            );
            assert_err(
                aad_v2(&Envelope {
                    from: bad,
                    ..env(0)
                }),
                E2eeError::InvalidMid,
            );
        }
        for prefix in ["c", "r"] {
            let mid = format!("{prefix}{}", &valid[1..]);
            assert!(aad_v2(&Envelope { to: &mid, ..env(0) }).is_ok());
        }
    }

    // docs/src/prepare/e2ee.md §15.3 (v1).
    #[test]
    fn v1_known_answer() {
        let plaintext = br#"{"text":"hello v1"}"#;
        let chunks = seal_v1_with(
            &secret(SHARED),
            42,
            99,
            hex("0102030405060708").try_into().unwrap(),
            plaintext,
        )
        .unwrap();
        assert_eq!(
            chunks.clone().into_wire(),
            vec![
                hex("0102030405060708"),
                hex("aeac94fb19c768448389b8634720fe19f680459dabbfb81874dd0f51f2720da9"),
                hex("48a290fe128bb2cb6294c3641f1103eb"),
                hex("0000002a"),
                hex("00000063"),
            ]
        );
        assert_eq!(&open_v1(&secret(SHARED), &chunks).unwrap()[..], plaintext);
    }

    #[test]
    fn seal_v1_round_trips_with_fresh_salt() {
        let s = secret(SHARED);
        let first = seal_v1(&s, 1, 2, b"v1 message").unwrap();
        let second = seal_v1(&s, 1, 2, b"v1 message").unwrap();
        assert_eq!(first.0[0].len(), 8);
        assert_ne!(first.0[0], second.0[0]);
        assert_eq!(first.key_ids().unwrap(), (1, 2));
        assert_eq!(&open_v1(&s, &first).unwrap()[..], b"v1 message");
    }

    #[test]
    fn v1_rejects_tampering_before_decrypting() {
        let s = secret(SHARED);
        let salt: [u8; 8] = hex("0102030405060708").try_into().unwrap();
        let chunks = seal_v1_with(&s, 42, 99, salt, &[b'x'; 40]).unwrap();
        assert_eq!(chunks.0[1].len(), 48);
        assert_err(
            open_v1(&s, &flipped(&chunks, 1, 0)),
            E2eeError::AuthenticationFailed,
        );
        assert_err(
            open_v1(&s, &flipped(&chunks, 2, 15)),
            E2eeError::AuthenticationFailed,
        );

        // A valid MAC over a ciphertext whose last block decrypts to b'x' bytes.
        let truncated = chunks.0[1][..16].to_vec();
        let mac = ecb_encrypt_block(&kdf_key(&s, &salt), &fold(&sha256(&truncated))).unwrap();
        let bad_padding = with_chunk(&with_chunk(&chunks, 1, truncated), 2, mac.to_vec());
        assert_err(open_v1(&s, &bad_padding), E2eeError::Padding);

        assert_err(
            open_v1(&s, &with_chunk(&chunks, 1, vec![0; 20])),
            E2eeError::MalformedChunks,
        );
        assert_err(
            open_v1(&s, &with_chunk(&chunks, 1, Vec::new())),
            E2eeError::MalformedChunks,
        );
        assert_err(
            open_v1(&s, &with_chunk(&chunks, 2, vec![0; 15])),
            E2eeError::MalformedChunks,
        );
        assert_err(
            open_v1(&s, &with_chunk(&chunks, 0, vec![0; 16])),
            E2eeError::MalformedChunks,
        );
    }

    #[cfg(feature = "gcm-nonce16")]
    #[test]
    fn v2_opens_16_byte_nonce() {
        use aes_gcm::aead::consts::U16;
        use aes_gcm::{AeadInOut, AesGcm, KeyInit, Nonce as GcmNonce, aes::Aes256};

        let s = secret(SHARED);
        let salt = [9u8; 16];
        let nonce = [7u8; 16];
        let cipher = AesGcm::<Aes256, U16>::new_from_slice(kdf_key(&s, &salt).expose()).unwrap();
        let mut sealed = b"from a CHRLINE sender".to_vec();
        cipher
            .encrypt_in_place(
                &GcmNonce::<U16>::from(nonce),
                &aad_v2(&env(0)).unwrap(),
                &mut sealed,
            )
            .unwrap();
        let chunks = SealedChunks::from_wire(&[
            salt.to_vec(),
            sealed,
            nonce.to_vec(),
            42i32.to_be_bytes().to_vec(),
            99i32.to_be_bytes().to_vec(),
        ])
        .unwrap();
        assert_eq!(
            &open_v2(&s, &env(0), &chunks).unwrap()[..],
            b"from a CHRLINE sender"
        );
        assert_err(
            open_v2(&s, &env(0), &flipped(&chunks, 1, 0)),
            E2eeError::AuthenticationFailed,
        );
    }

    #[cfg(not(feature = "gcm-nonce16"))]
    #[test]
    fn v2_rejects_16_byte_nonce_without_feature() {
        let chunks = with_chunk(&v2_vector(), 2, vec![7; 16]);
        assert_err(
            open_v2(&secret(SHARED), &env(0), &chunks),
            E2eeError::UnsupportedNonceLength(16),
        );
    }

    #[test]
    fn v2_rejects_other_nonce_lengths() {
        let chunks = with_chunk(&v2_vector(), 2, vec![7; 13]);
        assert_err(
            open_v2(&secret(SHARED), &env(0), &chunks),
            E2eeError::UnsupportedNonceLength(13),
        );
    }

    #[test]
    fn detects_version_from_metadata_and_salt() {
        let v2 = v2_vector();
        let v1 = with_chunk(&v2, 0, vec![0; 8]);
        assert_eq!(detect_version(None, &v2).unwrap(), SealVersion::V2);
        assert_eq!(detect_version(Some("2"), &v2).unwrap(), SealVersion::V2);
        assert_eq!(detect_version(Some("1"), &v1).unwrap(), SealVersion::V1);
        assert_err(detect_version(Some("2"), &v1), E2eeError::VersionMismatch);
        assert_err(detect_version(None, &v1), E2eeError::VersionMismatch);
        assert_err(detect_version(Some("1"), &v2), E2eeError::VersionMismatch);
        assert_err(detect_version(Some("3"), &v2), E2eeError::VersionMismatch);
    }

    #[test]
    fn key_ids_decode_any_length() {
        let base = v2_vector();
        for (encoded, expected) in [
            (vec![0, 0, 0, 42], 42),
            (vec![42], 42),
            (vec![0, 0, 0, 0, 0, 42], 42),
            (vec![0x7f, 0xff, 0xff, 0xff], i32::MAX),
        ] {
            let chunks = with_chunk(&base, 3, encoded);
            assert_eq!(chunks.key_ids().unwrap(), (expected, 99));
        }
        for bad in [vec![], vec![0x80, 0, 0, 0], vec![1, 0, 0, 0, 0]] {
            assert_err(
                with_chunk(&base, 4, bad).key_ids(),
                E2eeError::MalformedChunks,
            );
        }
    }

    #[test]
    fn from_wire_takes_first_five() {
        let wire = v2_vector().into_wire();
        assert_err(
            SealedChunks::from_wire(&wire[..4]),
            E2eeError::MalformedChunks,
        );
        let mut extended = wire.clone();
        extended.push(vec![1, 2, 3]);
        assert_eq!(
            SealedChunks::from_wire(&extended).unwrap().into_wire(),
            wire
        );
    }

    #[test]
    fn debug_prints_only_lengths() {
        assert_eq!(
            format!("{:?}", v2_vector()),
            "SealedChunks([16, 60, 12, 4, 4])"
        );
    }

    // Ported from linejs `location_decrypt.test.ts`:
    // https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/location_decrypt.test.ts#L109-L177
    // Copyright (c) 2024-2026 Evex Developers. MIT License.
    #[test]
    fn location_authenticates_numeric_content_type() {
        let s = secret(SHARED);
        let location = LocationPayload {
            title: Some("Station".into()),
            address: Some("1-1 Example".into()),
            latitude: 35.681,
            longitude: 139.767,
            phone: None,
            category_id: None,
            provider: None,
            accuracy: None,
            altitude_meters: None,
        };
        let plaintext = encode_payload(&Payload::Location(location.clone()));
        let chunks = seal_v2(&s, &env(15), 1, &plaintext).unwrap();
        let opened = open_v2(&s, &env(15), &chunks).unwrap();
        match decode_payload(15, &opened).unwrap() {
            Payload::Location(decoded) => assert!(decoded == location),
            other => panic!("expected a location, got {other:?}"),
        }
        assert_err(
            open_v2(&s, &env(0), &chunks),
            E2eeError::AuthenticationFailed,
        );
    }

    // Ported from linejs `key_selection.test.ts`:
    // https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/key_selection.test.ts#L102-L170
    // Copyright (c) 2024-2026 Evex Developers. MIT License.
    #[test]
    fn key_selection_pins_key_ids_from_envelope() {
        let a7 = Secret32::from_bytes([0x17; 32]);
        let b9 = Secret32::from_bytes([0x29; 32]);
        let b11 = Secret32::from_bytes([0x2b; 32]);
        let a7_pub = public_key(&a7).unwrap();
        let b9_pub = public_key(&b9).unwrap();
        let mid_a = "u0000000000000000000000000000000a";
        let mid_b = "u0000000000000000000000000000000b";
        let envelope = Envelope {
            to: mid_b,
            from: mid_a,
            sender_key_id: 7,
            receiver_key_id: 9,
            content_type: 0,
        };
        let plaintext = br#"{"text":"pinned"}"#;
        let chunks = seal_v2(&x25519(&a7, &b9_pub).unwrap(), &envelope, 1, plaintext).unwrap();

        // Received by B: our key by receiverKeyId, the sender's key by senderKeyId.
        let received = x25519(&b9, &a7_pub).unwrap();
        assert_eq!(
            &open_v2(&received, &envelope, &chunks).unwrap()[..],
            plaintext
        );
        // A's own sent message: our key by senderKeyId, the recipient's by receiverKeyId.
        let sent = x25519(&a7, &b9_pub).unwrap();
        assert_eq!(&open_v2(&sent, &envelope, &chunks).unwrap()[..], plaintext);
        // linejs's "latest key" fallback just fails authentication.
        let latest = x25519(&b11, &a7_pub).unwrap();
        assert_err(
            open_v2(&latest, &envelope, &chunks),
            E2eeError::AuthenticationFailed,
        );
    }

    // docs/src/prepare/e2ee.md §9.3 with g_priv from §15.3.
    #[test]
    fn group_message_opens_with_member_side_secret() {
        let g = secret("404142434445464748494a4b4c4d4e4f505152535455565758595a5b5c5d5e5f");
        let g_pub = public_key(&g).unwrap();
        let envelope = Envelope {
            to: "c0123456789abcdef0123456789abcdef",
            from: FROM,
            sender_key_id: 42,
            receiver_key_id: 3,
            content_type: 0,
        };
        let plaintext = br#"{"text":"hello group"}"#;
        let send_secret = x25519(&g, &hex32(SENDER_PUB)).unwrap();
        let chunks = seal_v2(&send_secret, &envelope, 7, plaintext).unwrap();
        assert_eq!(chunks.key_ids().unwrap(), (42, 3));
        let member_secret = x25519(&secret(SENDER_PRIV), &g_pub).unwrap();
        assert_eq!(
            &open_v2(&member_secret, &envelope, &chunks).unwrap()[..],
            plaintext
        );
    }
}
