//! Media E2EE (e2ee.md §10.2, §10.3): HKDF key derivation, AES-256-CTR and the HMAC-SHA256
//! tag over the whole ciphertext or over the per-chunk hash list (video).

use std::fmt;

use aws_lc_rs::cipher::{AES_256, EncryptingKey, EncryptionContext, UnboundCipherKey};
use aws_lc_rs::{constant_time, hkdf, hmac};
use zeroize::Zeroizing;

use super::primitives::{random_secret, sha256};
use super::{E2eeError, Secret32};

/// Length of the HMAC-SHA256 tag appended to every media blob.
pub const MEDIA_TAG_LEN: usize = 32;
/// Chunk size of the video hash list: 128 KiB = 8192 AES blocks.
pub const MEDIA_CHUNK_LEN: usize = 131_072;

/// AES blocks per hash-list chunk.
const BLOCKS_PER_CHUNK: usize = MEDIA_CHUNK_LEN / 16;
/// Length of one hash-list entry (SHA-256).
const HASH_LEN: usize = 32;

/// Tag over the whole ciphertext (image, audio, file) or over the chunk-hash list (video).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TagMode {
    Whole,
    Chunked,
}

/// P12: HKDF-SHA256(ikm = KM, salt = empty, info = "FileEncryption", L = 76).
pub struct MediaKeys {
    pub enc_key: Secret32,
    pub mac_key: Secret32,
    pub iv: [u8; 12],
}

impl fmt::Debug for MediaKeys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MediaKeys(<redacted>)")
    }
}

/// Output length of the media HKDF.
struct Len76;

impl hkdf::KeyType for Len76 {
    fn len(&self) -> usize {
        76
    }
}

/// Derives `encKey ‖ macKey ‖ iv12` from the key material KM.
pub fn media_keys(key_material: &Secret32) -> Result<MediaKeys, E2eeError> {
    let mut okm = Zeroizing::new([0u8; 76]);
    hkdf::Salt::new(hkdf::HKDF_SHA256, &[])
        .extract(key_material.expose())
        .expand(&[b"FileEncryption"], Len76)
        .and_then(|okm_out| okm_out.fill(okm.as_mut_slice()))
        .map_err(|_| E2eeError::Crypto)?;
    let mut enc_key = Secret32::from_bytes([0; 32]);
    enc_key.expose_mut().copy_from_slice(&okm[..32]);
    let mut mac_key = Secret32::from_bytes([0; 32]);
    mac_key.expose_mut().copy_from_slice(&okm[32..64]);
    let mut iv = [0u8; 12];
    iv.copy_from_slice(&okm[64..]);
    Ok(MediaKeys {
        enc_key,
        mac_key,
        iv,
    })
}

/// A fresh 32-byte KM from the CSPRNG.
pub fn generate_key_material() -> Result<Secret32, E2eeError> {
    random_secret()
}

/// Encrypted media ready for upload.
pub struct EncryptedMedia {
    /// C ‖ tag, uploaded to OBS.
    pub blob: Vec<u8>,
    /// Chunked mode only: SHA256(C_0) ‖ … ‖ SHA256(C_N), uploaded as the `__ud-hash` sidecar.
    pub hash_list: Option<Vec<u8>>,
}

impl fmt::Debug for EncryptedMedia {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EncryptedMedia")
            .field("blob_len", &self.blob.len())
            .field("hash_list_len", &self.hash_list.as_ref().map(Vec::len))
            .finish()
    }
}

/// AES-256-CTR in place, starting at counter block `iv12 ‖ BE32(first_block)`. CTR is its
/// own inverse, so this both encrypts and decrypts.
///
/// aws-lc increments the full 128-bit counter block, WebCrypto (`length: 32`) only its low
/// 32 bits; the two agree below 2³² blocks (64 GiB).
fn ctr_xor(keys: &MediaKeys, first_block: u32, data: &mut [u8]) -> Result<(), E2eeError> {
    if data.is_empty() {
        return Ok(());
    }
    let mut block = [0u8; 16];
    block[..12].copy_from_slice(&keys.iv);
    block[12..].copy_from_slice(&first_block.to_be_bytes());
    let key = UnboundCipherKey::new(&AES_256, keys.enc_key.expose())
        .and_then(EncryptingKey::ctr)
        .map_err(|_| E2eeError::Crypto)?;
    key.less_safe_encrypt(data, EncryptionContext::Iv128(block.into()))
        .map_err(|_| E2eeError::Crypto)?;
    Ok(())
}

/// SHA-256 of each `MEDIA_CHUNK_LEN` slice of the ciphertext, concatenated (linejs
/// `chunkDigests`); empty for an empty ciphertext.
fn hash_list(c: &[u8]) -> Vec<u8> {
    let mut list = Vec::with_capacity(c.len().div_ceil(MEDIA_CHUNK_LEN) * HASH_LEN);
    for chunk in c.chunks(MEDIA_CHUNK_LEN) {
        list.extend_from_slice(&sha256(chunk));
    }
    list
}

fn hmac_key(keys: &MediaKeys) -> hmac::Key {
    hmac::Key::new(hmac::HMAC_SHA256, keys.mac_key.expose())
}

/// AES-256-CTR from counter block `iv ‖ 00000000`, then HMAC-SHA256 per `mode`; the blob is
/// `C ‖ tag`. In `Chunked` mode the tag covers the hash list, which is returned as the body of
/// the `__ud-hash` sidecar.
///
/// Previews are encrypted with the same KM as the original, as LINE clients require for
/// interop. Both start at counter 0, so the server can XOR the two ciphertexts to get the XOR
/// of the plaintexts over their common prefix (keystream reuse, e2ee.md §10.3).
pub fn media_encrypt(
    key_material: &Secret32,
    plaintext: &[u8],
    mode: TagMode,
) -> Result<EncryptedMedia, E2eeError> {
    let keys = media_keys(key_material)?;
    let mut blob = Vec::with_capacity(plaintext.len() + MEDIA_TAG_LEN);
    blob.extend_from_slice(plaintext);
    ctr_xor(&keys, 0, &mut blob)?;
    let key = hmac_key(&keys);
    let (tag, hash_list) = match mode {
        TagMode::Whole => (hmac::sign(&key, &blob), None),
        TagMode::Chunked => {
            let list = hash_list(&blob);
            (hmac::sign(&key, &list), Some(list))
        }
    };
    blob.extend_from_slice(tag.as_ref());
    Ok(EncryptedMedia { blob, hash_list })
}

/// Checks length ≥ 32, verifies the tag in constant time, then decrypts.
pub fn media_verify_then_decrypt(
    key_material: &Secret32,
    blob: &[u8],
    mode: TagMode,
) -> Result<Vec<u8>, E2eeError> {
    let Some(split) = blob.len().checked_sub(MEDIA_TAG_LEN) else {
        return Err(E2eeError::Truncated);
    };
    let (c, tag) = blob.split_at(split);
    let keys = media_keys(key_material)?;
    let key = hmac_key(&keys);
    let verified = match mode {
        TagMode::Whole => hmac::verify(&key, c, tag),
        TagMode::Chunked => hmac::verify(&key, &hash_list(c), tag),
    };
    verified.map_err(|_| E2eeError::AuthenticationFailed)?;
    let mut plaintext = c.to_vec();
    ctr_xor(&keys, 0, &mut plaintext)?;
    Ok(plaintext)
}

/// Streaming / random-access decryption of chunked (video) media.
pub struct ChunkedMediaDecryptor {
    keys: MediaKeys,
    /// Verified hash list: one SHA-256 per `MEDIA_CHUNK_LEN` ciphertext chunk.
    hash_list: Vec<u8>,
}

impl fmt::Debug for ChunkedMediaDecryptor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ChunkedMediaDecryptor(<redacted>)")
    }
}

impl ChunkedMediaDecryptor {
    /// Verifies HMAC(mac_key, hash_list) == tag before anything is decrypted.
    pub fn new(
        key_material: &Secret32,
        hash_list: &[u8],
        tag: &[u8; 32],
    ) -> Result<Self, E2eeError> {
        if !hash_list.len().is_multiple_of(HASH_LEN) {
            return Err(E2eeError::Truncated);
        }
        let keys = media_keys(key_material)?;
        hmac::verify(&hmac_key(&keys), hash_list, tag)
            .map_err(|_| E2eeError::AuthenticationFailed)?;
        Ok(Self {
            keys,
            hash_list: hash_list.to_vec(),
        })
    }

    /// Checks SHA256(chunk) against entry `index` of the hash list, then decrypts with
    /// counter block iv ‖ BE32(index · 8192).
    pub fn decrypt_chunk(&self, index: usize, chunk: &[u8]) -> Result<Vec<u8>, E2eeError> {
        let entry = self
            .hash_list
            .as_chunks::<HASH_LEN>()
            .0
            .get(index)
            .ok_or(E2eeError::MalformedChunks)?;
        constant_time::verify_slices_are_equal(&sha256(chunk), entry)
            .map_err(|_| E2eeError::AuthenticationFailed)?;
        let first_block = index
            .checked_mul(BLOCKS_PER_CHUNK)
            .and_then(|block| u32::try_from(block).ok())
            .ok_or(E2eeError::MalformedChunks)?;
        let mut plaintext = chunk.to_vec();
        ctr_xor(&self.keys, first_block, &mut plaintext)?;
        Ok(plaintext)
    }
}

#[cfg(test)]
mod tests {
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD;

    use super::*;
    use crate::e2ee::test_vectors::*;

    fn km_0_to_31() -> Secret32 {
        Secret32::from_bytes(std::array::from_fn(|i| i as u8))
    }

    /// Two full chunks and a partial third, so the chunking matters.
    fn video_plaintext() -> Vec<u8> {
        (0..2 * MEDIA_CHUNK_LEN + 4097)
            .map(|i| (i * 31 % 251) as u8)
            .collect()
    }

    fn tag_of(blob: &[u8]) -> [u8; 32] {
        blob[blob.len() - MEDIA_TAG_LEN..].try_into().unwrap()
    }

    // docs/src/prepare/e2ee.md §15.3 (media, KM = 000102…1f).
    #[test]
    fn media_keys_known_answer() {
        let keys = media_keys(&km_0_to_31()).unwrap();
        assert_eq!(
            keys.enc_key.expose(),
            &hex32("54480d998f8e329e5a0a33fdc64f6aee8d9b0edb7a2792f8e52c33d59b1b72e0")
        );
        assert_eq!(
            keys.mac_key.expose(),
            &hex32("682c748ebd8593d84ae2974fe79b5448cc7dbf05c419f4b554d14d3f26e25536")
        );
        assert_eq!(keys.iv.as_slice(), hex("70679ffec9e08b4e8f569eb1"));
    }

    // Ported from OkLine `test_e2ee.py`:
    // https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/tests/test_e2ee.py#L350-L361
    // Copyright (c) 2026 OkLine contributors. MIT License.
    #[test]
    fn okline_blob_vector() {
        let km = km_0_to_31();
        let enc = media_encrypt(&km, b"okline", TagMode::Whole).unwrap();
        assert_eq!(
            STANDARD.encode(&enc.blob),
            "OgtqusWMqZLZ+9pICPfDisnDS5CoOqmDISRWpW794GeFPdNFmWI="
        );
        assert!(enc.hash_list.is_none());
        assert_eq!(
            media_verify_then_decrypt(&km, &enc.blob, TagMode::Whole).unwrap(),
            b"okline"
        );
    }

    // Ported from linejs `keymaterial_hmac.test.ts`:
    // https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/keymaterial_hmac.test.ts#L30-L117
    // Copyright (c) 2024-2026 Evex Developers. MIT License.
    #[test]
    fn whole_round_trip_and_rejections() {
        let km = generate_key_material().unwrap();
        let raw = b"secret media payload";
        let enc = media_encrypt(&km, raw, TagMode::Whole).unwrap();
        assert_eq!(enc.blob.len(), raw.len() + MEDIA_TAG_LEN);
        assert_eq!(
            media_verify_then_decrypt(&km, &enc.blob, TagMode::Whole).unwrap(),
            raw
        );

        let mut tampered = enc.blob.clone();
        tampered[0] ^= 0x01;
        assert!(matches!(
            media_verify_then_decrypt(&km, &tampered, TagMode::Whole),
            Err(E2eeError::AuthenticationFailed)
        ));

        let wrong = Secret32::from_bytes([7; 32]);
        assert!(matches!(
            media_verify_then_decrypt(&wrong, &enc.blob, TagMode::Whole),
            Err(E2eeError::AuthenticationFailed)
        ));

        assert!(matches!(
            media_verify_then_decrypt(&Secret32::from_bytes([0; 32]), &[0; 10], TagMode::Whole),
            Err(E2eeError::Truncated)
        ));
    }

    // Ported from linejs `keymaterial_hmac.test.ts`:
    // https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/keymaterial_hmac.test.ts#L30-L117
    // Copyright (c) 2024-2026 Evex Developers. MIT License.
    #[test]
    fn chunked_tag_matches_published_construction() {
        let km = generate_key_material().unwrap();
        let raw = video_plaintext();
        let enc = media_encrypt(&km, &raw, TagMode::Chunked).unwrap();
        let c = &enc.blob[..enc.blob.len() - MEDIA_TAG_LEN];

        let hashes: Vec<u8> = (0..3)
            .flat_map(|i| sha256(&c[i * MEDIA_CHUNK_LEN..((i + 1) * MEDIA_CHUNK_LEN).min(c.len())]))
            .collect();
        assert_eq!(enc.hash_list.as_deref(), Some(hashes.as_slice()));

        let mac_key = media_keys(&km).unwrap().mac_key;
        let expected = hmac::sign(
            &hmac::Key::new(hmac::HMAC_SHA256, mac_key.expose()),
            &hashes,
        );
        assert_eq!(
            &enc.blob[enc.blob.len() - MEDIA_TAG_LEN..],
            expected.as_ref()
        );

        assert_eq!(
            media_verify_then_decrypt(&km, &enc.blob, TagMode::Chunked).unwrap(),
            raw
        );
        assert!(matches!(
            media_verify_then_decrypt(&km, &enc.blob, TagMode::Whole),
            Err(E2eeError::AuthenticationFailed)
        ));

        let short = media_encrypt(&km, &raw[..MEDIA_CHUNK_LEN + 10], TagMode::Chunked).unwrap();
        let mut tampered = short.blob;
        tampered[MEDIA_CHUNK_LEN + 3] ^= 0x01; // inside the second chunk
        assert!(matches!(
            media_verify_then_decrypt(&km, &tampered, TagMode::Chunked),
            Err(E2eeError::AuthenticationFailed)
        ));
    }

    #[test]
    fn chunked_decryptor_random_access_and_rejections() {
        let km = generate_key_material().unwrap();
        let raw = video_plaintext();
        let enc = media_encrypt(&km, &raw, TagMode::Chunked).unwrap();
        let list = enc.hash_list.clone().unwrap();
        let tag = tag_of(&enc.blob);
        let c = &enc.blob[..enc.blob.len() - MEDIA_TAG_LEN];
        let c_chunks: Vec<&[u8]> = c.chunks(MEDIA_CHUNK_LEN).collect();
        let p_chunks: Vec<&[u8]> = raw.chunks(MEDIA_CHUNK_LEN).collect();

        let dec = ChunkedMediaDecryptor::new(&km, &list, &tag).unwrap();
        for i in [2, 0, 1] {
            assert_eq!(dec.decrypt_chunk(i, c_chunks[i]).unwrap(), p_chunks[i]);
        }

        let mut bad_chunk = c_chunks[1].to_vec();
        bad_chunk[5] ^= 0x01;
        assert!(matches!(
            dec.decrypt_chunk(1, &bad_chunk),
            Err(E2eeError::AuthenticationFailed)
        ));
        assert!(matches!(
            dec.decrypt_chunk(3, c_chunks[0]),
            Err(E2eeError::MalformedChunks)
        ));

        let mut bad_list = list.clone();
        bad_list[40] ^= 0x01;
        assert!(matches!(
            ChunkedMediaDecryptor::new(&km, &bad_list, &tag),
            Err(E2eeError::AuthenticationFailed)
        ));
        assert!(matches!(
            ChunkedMediaDecryptor::new(&km, &list[..33], &tag),
            Err(E2eeError::Truncated)
        ));
    }

    #[test]
    fn empty_plaintext() {
        let km = generate_key_material().unwrap();

        let whole = media_encrypt(&km, &[], TagMode::Whole).unwrap();
        assert_eq!(whole.blob.len(), MEDIA_TAG_LEN);
        assert!(
            media_verify_then_decrypt(&km, &whole.blob, TagMode::Whole)
                .unwrap()
                .is_empty()
        );

        let chunked = media_encrypt(&km, &[], TagMode::Chunked).unwrap();
        assert_eq!(chunked.hash_list.as_deref(), Some(&[][..]));
        assert!(
            media_verify_then_decrypt(&km, &chunked.blob, TagMode::Chunked)
                .unwrap()
                .is_empty()
        );
    }
}
