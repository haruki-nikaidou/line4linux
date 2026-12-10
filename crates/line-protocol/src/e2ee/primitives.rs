//! Primitives shared by every Letter Sealing flow (e2ee.md §3, §17.1), all on aws-lc-rs.

use aws_lc_rs::agreement::{self, UnparsedPublicKey, X25519};
use aws_lc_rs::cipher::{
    AES_256, DecryptingKey, DecryptionContext, EncryptingKey, EncryptionContext,
    PaddedBlockEncryptingKey, UnboundCipherKey,
};
use aws_lc_rs::digest::{self, SHA256};
use zeroize::Zeroizing;

use super::{E2eeError, Secret32};

/// P1: X25519 with RFC 7748 clamping. Rejects the all-zero shared secret
/// (a low-order peer public key).
pub fn x25519(private: &Secret32, peer_public: &[u8; 32]) -> Result<Secret32, E2eeError> {
    let private = agreement::PrivateKey::from_private_key(&X25519, private.expose())
        .map_err(|_| E2eeError::Crypto)?;
    agreement::agree(
        &private,
        UnparsedPublicKey::new(&X25519, peer_public),
        E2eeError::WeakSharedSecret,
        |shared| {
            let mut out = Secret32::from_bytes([0; 32]);
            out.expose_mut().copy_from_slice(shared);
            Ok(out)
        },
    )
}

/// `X25519(k, 9)`: the public key of an X25519 private key.
pub fn public_key(private: &Secret32) -> Result<[u8; 32], E2eeError> {
    let private = agreement::PrivateKey::from_private_key(&X25519, private.expose())
        .map_err(|_| E2eeError::Crypto)?;
    let public = private
        .compute_public_key()
        .map_err(|_| E2eeError::Crypto)?;
    public.as_ref().try_into().map_err(|_| E2eeError::Crypto)
}

/// Folds a SHA-256 hash to 16 bytes: `out[i] = h[i] ^ h[i + 16]` (e2ee.md §1).
pub fn fold(hash: &[u8; 32]) -> [u8; 16] {
    std::array::from_fn(|i| hash[i] ^ hash[i + 16])
}

/// P2/P7: `SHA256(secret ‖ salt ‖ "Key")`; an empty salt gives the saltless wrap key.
pub fn kdf_key(secret: &Secret32, salt: &[u8]) -> Secret32 {
    let mut out = Secret32::from_bytes([0; 32]);
    out.expose_mut()
        .copy_from_slice(sha256_parts(&[secret.expose(), salt, b"Key"]).as_ref());
    out
}

/// P3/P7: `fold(SHA256(secret ‖ salt ‖ "IV"))`.
pub fn kdf_iv(secret: &Secret32, salt: &[u8]) -> [u8; 16] {
    let digest = sha256_parts(&[secret.expose(), salt, b"IV"]);
    fold(
        digest
            .as_ref()
            .try_into()
            .expect("SHA-256 output is 32 bytes"),
    )
}

fn sha256_parts(parts: &[&[u8]]) -> digest::Digest {
    let mut ctx = digest::Context::new(&SHA256);
    for part in parts {
        ctx.update(part);
    }
    ctx.finish()
}

pub(crate) fn sha256(data: &[u8]) -> [u8; 32] {
    digest::digest(&SHA256, data)
        .as_ref()
        .try_into()
        .expect("SHA-256 output is 32 bytes")
}

/// `N` bytes from aws-lc-rs's CSPRNG.
pub(crate) fn random<const N: usize>() -> Result<[u8; N], E2eeError> {
    let mut out = [0; N];
    aws_lc_rs::rand::fill(&mut out).map_err(|_| E2eeError::Crypto)?;
    Ok(out)
}

/// 32 CSPRNG bytes written straight into a zeroizing buffer.
pub(crate) fn random_secret() -> Result<Secret32, E2eeError> {
    let mut out = Secret32::from_bytes([0; 32]);
    aws_lc_rs::rand::fill(out.expose_mut()).map_err(|_| E2eeError::Crypto)?;
    Ok(out)
}

fn aes256(key: &Secret32) -> Result<UnboundCipherKey, E2eeError> {
    UnboundCipherKey::new(&AES_256, key.expose()).map_err(|_| E2eeError::Crypto)
}

/// AES-256-CBC with PKCS#7 padding.
pub(crate) fn cbc_pkcs7_encrypt(
    key: &Secret32,
    iv: &[u8; 16],
    plaintext: &[u8],
) -> Result<Vec<u8>, E2eeError> {
    let key = PaddedBlockEncryptingKey::cbc_pkcs7(aes256(key)?).map_err(|_| E2eeError::Crypto)?;
    let mut buf = Vec::with_capacity(plaintext.len() + 16);
    buf.extend_from_slice(plaintext);
    key.less_safe_encrypt(&mut buf, EncryptionContext::Iv128((*iv).into()))
        .map_err(|_| E2eeError::Crypto)?;
    Ok(buf)
}

/// AES-256-CBC decryption without removing padding. Empty input or input that is not a
/// whole number of blocks is `MalformedChunks`.
pub(crate) fn cbc_decrypt_raw(
    key: &Secret32,
    iv: &[u8; 16],
    ciphertext: &[u8],
) -> Result<Zeroizing<Vec<u8>>, E2eeError> {
    if ciphertext.is_empty() || !ciphertext.len().is_multiple_of(16) {
        return Err(E2eeError::MalformedChunks);
    }
    let key = DecryptingKey::cbc(aes256(key)?).map_err(|_| E2eeError::Crypto)?;
    let mut buf = Zeroizing::new(ciphertext.to_vec());
    key.decrypt(&mut buf, DecryptionContext::Iv128((*iv).into()))
        .map_err(|_| E2eeError::Crypto)?;
    Ok(buf)
}

/// Strict PKCS#7 removal: the last byte `n` is in `1..=16`, `n <= len`, and the last `n`
/// bytes all equal `n`. On failure `buf` is left untouched.
pub(crate) fn strip_pkcs7(buf: &mut Zeroizing<Vec<u8>>) -> Result<(), E2eeError> {
    let n = *buf.last().ok_or(E2eeError::Padding)? as usize;
    if n == 0 || n > 16 || n > buf.len() {
        return Err(E2eeError::Padding);
    }
    let start = buf.len() - n;
    if buf[start..].iter().any(|&b| b as usize != n) {
        return Err(E2eeError::Padding);
    }
    buf.truncate(start);
    Ok(())
}

/// One AES-256-ECB block (the v1 MAC).
pub(crate) fn ecb_encrypt_block(key: &Secret32, block: &[u8; 16]) -> Result<[u8; 16], E2eeError> {
    let key = EncryptingKey::ecb(aes256(key)?).map_err(|_| E2eeError::Crypto)?;
    let mut out = *block;
    key.less_safe_encrypt(&mut out, EncryptionContext::None)
        .map_err(|_| E2eeError::Crypto)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::e2ee::test_vectors::*;

    // Keys and KDF outputs: docs/src/prepare/e2ee.md §15.3.
    #[test]
    fn x25519_agrees_on_the_shared_secret() {
        let shared = hex32(SHARED);
        let a = x25519(&secret(SENDER_PRIV), &hex32(RECEIVER_PUB)).unwrap();
        let b = x25519(&secret(RECEIVER_PRIV), &hex32(SENDER_PUB)).unwrap();
        assert_eq!(a.expose(), &shared);
        assert_eq!(b.expose(), &shared);
    }

    #[test]
    fn public_key_matches_vectors() {
        assert_eq!(public_key(&secret(SENDER_PRIV)).unwrap(), hex32(SENDER_PUB));
        assert_eq!(
            public_key(&secret(RECEIVER_PRIV)).unwrap(),
            hex32(RECEIVER_PUB)
        );
    }

    // RFC 7748 §5.2, first X25519 test vector.
    #[test]
    fn x25519_rfc7748_vector() {
        let out = x25519(
            &secret("a546e36bf0527c9d3b16154b82465edd62144c0ac1fc5a18506a2244ba449ac4"),
            &hex32("e6db6867583030db3594c1a424b15f7c726624ec26b3353b10a903a6d0ab1c4c"),
        )
        .unwrap();
        assert_eq!(
            out.expose(),
            &hex32("c3da55379de9c6908e94ea4df28d084f32eccf03491c71f754b4075577a28552")
        );
    }

    #[test]
    fn x25519_rejects_all_zero_shared_secret() {
        let err = x25519(&secret(SENDER_PRIV), &[0; 32]).unwrap_err();
        assert!(matches!(err, E2eeError::WeakSharedSecret), "{err:?}");
    }

    #[test]
    fn kdf_matches_vectors() {
        let s = secret(SHARED);
        let v1_salt = hex("0102030405060708");
        assert_eq!(
            kdf_key(&s, &v1_salt).expose(),
            &hex32("c5010add0bfb59d3b73d8d765cc2bf65ed764978601954479be64a4e76cda8d4")
        );
        assert_eq!(
            kdf_iv(&s, &v1_salt).to_vec(),
            hex("322293ea206aa75cc945b47db39ce7d2")
        );
        assert_eq!(
            kdf_key(&s, &hex("0102030405060708090a0b0c0d0e0f10")).expose(),
            &hex32("08525a357a40bfdee9ca78de8490a9ec3bb764104d72b1282f8923c394b207a9")
        );
        assert_eq!(
            kdf_key(&s, &[]).expose(),
            &hex32("85710b8b9a957c2c5b302fb9af3a5b5c298b5d17f98d8b6735634ccae07837ea")
        );
        assert_eq!(
            kdf_iv(&s, &[]).to_vec(),
            hex("b27e6b6e7ea8e949926cc0fccee8dfe4")
        );
    }

    #[test]
    fn strip_pkcs7_is_strict() {
        for bad in [&[1, 2, 0][..], &[17; 32][..], &[9, 3, 2, 3][..]] {
            let mut buf = Zeroizing::new(bad.to_vec());
            assert!(matches!(strip_pkcs7(&mut buf), Err(E2eeError::Padding)));
            assert_eq!(&buf[..], bad, "buffer must stay untouched");
        }
        let mut good = Zeroizing::new(vec![7, 3, 3, 3]);
        strip_pkcs7(&mut good).unwrap();
        assert_eq!(&good[..], &[7]);
    }

    #[test]
    fn cbc_round_trips_through_raw_decrypt() {
        let key = secret(SHARED);
        let iv = [5; 16];
        let ct = cbc_pkcs7_encrypt(&key, &iv, b"sixteen bytes!!!").unwrap();
        assert_eq!(ct.len(), 32);
        let mut pt = cbc_decrypt_raw(&key, &iv, &ct).unwrap();
        strip_pkcs7(&mut pt).unwrap();
        assert_eq!(&pt[..], b"sixteen bytes!!!");
        assert!(matches!(
            cbc_decrypt_raw(&key, &iv, &ct[..31]),
            Err(E2eeError::MalformedChunks)
        ));
    }
}
