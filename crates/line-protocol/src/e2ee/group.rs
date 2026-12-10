//! Group shared keys: generation, wrapping per member, and the group message secret
//! (e2ee.md §4.5, §9.1–§9.3).

use super::primitives::{
    cbc_decrypt_raw, cbc_pkcs7_encrypt, kdf_iv, kdf_key, random_secret, strip_pkcs7, x25519,
};
use super::{E2eeError, Secret32};

/// RFC 7748 clamping, in place.
fn clamp(k: &mut [u8; 32]) {
    k[0] &= 248;
    k[31] &= 127;
    k[31] |= 64;
}

/// Whether `k` is unchanged by `clamp`.
#[cfg(feature = "legacy-unclamped")]
fn is_clamped(k: &[u8; 32]) -> bool {
    k[0] & 7 == 0 && k[31] & 0xc0 == 0x40
}

/// A fresh group shared key: 32 CSPRNG bytes, clamped (k[0] &= 248; k[31] &= 127; k[31] |= 64).
pub fn generate_group_key() -> Result<Secret32, E2eeError> {
    let mut key = random_secret()?;
    clamp(key.expose_mut());
    Ok(key)
}

/// P8: AES-256-CBC + PKCS#7 under the saltless key/IV of X25519(creator, member) → 48 bytes.
pub fn wrap_group_key(
    creator_private: &Secret32,
    member_public: &[u8; 32],
    group_key: &Secret32,
) -> Result<[u8; 48], E2eeError> {
    let s = x25519(creator_private, member_public)?;
    let wrapped = cbc_pkcs7_encrypt(&kdf_key(&s, &[]), &kdf_iv(&s, &[]), group_key.expose())?;
    wrapped.try_into().map_err(|_| E2eeError::Crypto)
}

/// Inverse of `wrap_group_key`, using our private key for `receiverKeyId` and the creator's
/// public key for `creatorKeyId`.
pub fn unwrap_group_key(
    receiver_private: &Secret32,
    creator_public: &[u8; 32],
    wrapped: &[u8],
) -> Result<Secret32, E2eeError> {
    if wrapped.len() != 48 {
        return Err(E2eeError::MalformedChunks);
    }
    let s = x25519(receiver_private, creator_public)?;
    let mut plain = cbc_decrypt_raw(&kdf_key(&s, &[]), &kdf_iv(&s, &[]), wrapped)?;
    strip_pkcs7(&mut plain)?;
    if plain.len() != 32 {
        return Err(E2eeError::MalformedChunks);
    }
    let mut key = Secret32::from_bytes([0; 32]);
    key.expose_mut().copy_from_slice(&plain);
    Ok(key)
}

/// S = X25519(g, sender_public), clamped (standard RFC 7748).
pub fn group_shared_secret(
    group_key: &Secret32,
    sender_public: &[u8; 32],
) -> Result<Secret32, E2eeError> {
    x25519(group_key, sender_public)
}

/// Feature `legacy-unclamped`: S over all 256 bits of `group_key` (curve25519-dalek
/// `mul_bits_be`), for groups created by buggy third-party clients. Returns `None` when
/// `group_key` is already clamped, because the result would equal `group_shared_secret`.
#[cfg(feature = "legacy-unclamped")]
pub fn group_shared_secret_unclamped(
    group_key: &Secret32,
    sender_public: &[u8; 32],
) -> Result<Option<Secret32>, E2eeError> {
    if is_clamped(group_key.expose()) {
        return Ok(None);
    }
    let shared = Secret32::from_bytes(x25519_unclamped(group_key.expose(), sender_public));
    if shared.expose().iter().all(|&b| b == 0) {
        return Err(E2eeError::WeakSharedSecret);
    }
    Ok(Some(shared))
}

/// The Montgomery ladder over all 256 bits of the little-endian scalar `k`, no clamping.
#[cfg(feature = "legacy-unclamped")]
fn x25519_unclamped(k: &[u8; 32], u: &[u8; 32]) -> [u8; 32] {
    let bits = (0..256).rev().map(|i| (k[i / 8] >> (i % 8)) & 1 == 1);
    curve25519_dalek::montgomery::MontgomeryPoint(*u)
        .mul_bits_be(bits)
        .to_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::e2ee::primitives::public_key;
    use crate::e2ee::test_vectors::*;

    const G_PRIV: &str = "404142434445464748494a4b4c4d4e4f505152535455565758595a5b5c5d5e5f";
    const G_PUB: &str = "79a631eede1bf9c98f12032cdeadd0e7a079398fc786b88cc846ec89af85a51a";
    const WRAPPED: &str = "9909fa6c8b74e1e5380085ca49e77e9fcc3112c3742ee99ebcc280c843468e9b
                           52c10292b9d73e8212a99bfbb8644d30";
    const GROUP_S: &str = "98e7c11bb414fdccef0908b6cbce8b2cfe10783ea42aac5db9d0421e05af4652";

    /// Deterministic clamped key number `i` (distinct for distinct `i`).
    fn fixed_key(i: u8) -> Secret32 {
        let mut k = [i.wrapping_mul(37).wrapping_add(11); 32];
        k[1] = i;
        clamp(&mut k);
        Secret32::from_bytes(k)
    }

    // docs/src/prepare/e2ee.md §15.3 (group-key wrap).
    #[test]
    fn group_wrap_known_answer() {
        let g = secret(G_PRIV);
        let wrapped = wrap_group_key(&secret(SENDER_PRIV), &hex32(RECEIVER_PUB), &g).unwrap();
        assert_eq!(wrapped.to_vec(), hex(WRAPPED));

        let unwrapped =
            unwrap_group_key(&secret(RECEIVER_PRIV), &hex32(SENDER_PUB), &wrapped).unwrap();
        assert_eq!(unwrapped.expose(), g.expose());

        assert_eq!(public_key(&g).unwrap(), hex32(G_PUB));
        let s = group_shared_secret(&g, &hex32(SENDER_PUB)).unwrap();
        assert_eq!(s.expose(), &hex32(GROUP_S));
        let s2 = x25519(&secret(SENDER_PRIV), &hex32(G_PUB)).unwrap();
        assert_eq!(s2.expose(), &hex32(GROUP_S));
    }

    // Ported from linejs `group_key_clamp.test.ts`:
    // https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/group_key_clamp.test.ts#L90-L118
    // Copyright (c) 2024-2026 Evex Developers. MIT License.
    #[test]
    fn generated_group_keys_are_clamped_and_round_trip() {
        let own = fixed_key(5);
        let own_pub = public_key(&own).unwrap();
        let mut chrline = [0u8; 32];
        chrline[31] = 0x40;

        let keys: Vec<Secret32> = (0..8).map(|_| generate_group_key().unwrap()).collect();
        for (i, g) in keys.iter().enumerate() {
            let k = g.expose();
            assert_eq!(k[0] & 7, 0);
            assert_eq!(k[31] & 0xc0, 0x40);
            assert_ne!(k, &chrline);
            for other in &keys[i + 1..] {
                assert_ne!(k, other.expose());
            }
            let wrapped = wrap_group_key(&own, &own_pub, g).unwrap();
            let unwrapped = unwrap_group_key(&own, &own_pub, &wrapped).unwrap();
            assert_eq!(unwrapped.expose(), k);
        }
    }

    #[test]
    fn unwrap_rejects_bad_input() {
        let receiver = secret(RECEIVER_PRIV);
        let creator_pub = hex32(SENDER_PUB);
        for len in [47, 64] {
            assert!(matches!(
                unwrap_group_key(&receiver, &creator_pub, &vec![0; len]),
                Err(E2eeError::MalformedChunks)
            ));
        }

        let mut tampered = hex(WRAPPED);
        tampered[47] ^= 1;
        assert!(matches!(
            unwrap_group_key(&receiver, &creator_pub, &tampered),
            Err(E2eeError::Padding)
        ));

        assert!(unwrap_group_key(&fixed_key(1), &creator_pub, &hex(WRAPPED)).is_err());
    }

    #[cfg(feature = "legacy-unclamped")]
    mod unclamped {
        use super::*;

        const BASEPOINT: [u8; 32] = {
            let mut b = [0; 32];
            b[0] = 9;
            b
        };

        // Ported from linejs `group_key_clamp.test.ts`:
        // https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/group_key_clamp.test.ts#L21-L30
        // Copyright (c) 2024-2026 Evex Developers. MIT License.
        #[test]
        fn rfc7748_vector_on_clamped_scalar() {
            let mut scalar =
                hex32("a546e36bf0527c9d3b16154b82465edd62144c0ac1fc5a18506a2244ba449ac4");
            clamp(&mut scalar);
            let u = hex32("e6db6867583030db3594c1a424b15f7c726624ec26b3353b10a903a6d0ab1c4c");
            assert_eq!(
                x25519_unclamped(&scalar, &u),
                hex32("c3da55379de9c6908e94ea4df28d084f32eccf03491c71f754b4075577a28552")
            );
        }

        // Ported from linejs `group_key_clamp.test.ts`:
        // https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/group_key_clamp.test.ts#L32-L38
        // Copyright (c) 2024-2026 Evex Developers. MIT License.
        #[test]
        fn equals_x25519_for_clamped_keys() {
            for i in 0..8 {
                let private = fixed_key(i);
                let peer = public_key(&fixed_key(i + 100)).unwrap();
                assert_eq!(
                    &x25519_unclamped(private.expose(), &peer),
                    x25519(&private, &peer).unwrap().expose()
                );
                assert!(
                    group_shared_secret_unclamped(&private, &peer)
                        .unwrap()
                        .is_none()
                );
            }
        }

        // Ported from linejs `group_key_clamp.test.ts`:
        // https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/group_key_clamp.test.ts#L40-L48
        // Copyright (c) 2024-2026 Evex Developers. MIT License.
        #[test]
        fn unclamped_key_agrees_with_its_unclamped_public_key() {
            let g = Secret32::from_bytes([0xff; 32]);
            let member = fixed_key(3);
            let member_pub = public_key(&member).unwrap();
            let group_pub = x25519_unclamped(g.expose(), &BASEPOINT);

            let from_group = group_shared_secret_unclamped(&g, &member_pub)
                .unwrap()
                .expect("key is unclamped");
            let from_member = x25519(&member, &group_pub).unwrap();
            assert_eq!(from_group.expose(), from_member.expose());
            assert_ne!(
                from_group.expose(),
                group_shared_secret(&g, &member_pub).unwrap().expose()
            );
        }
    }
}
