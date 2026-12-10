//! Key fingerprints for the key-change notice (`e2ee.md` §16 D5). LINE's own format is
//! **[UNVERIFIED]**, so this is our own, labelled [`FINGERPRINT_LABEL`].

use std::fmt::Write as _;

use aws_lc_rs::digest::{SHA256, digest};
use line_core::KeyFingerprint;

/// What the UI calls the value of [`fingerprint`], so it is not mistaken for LINE's.
pub const FINGERPRINT_LABEL: &str = "line4linux fingerprint";

/// SHA-256 of `public` as 64 lowercase hex digits in 16 groups of 4, separated by single
/// spaces.
pub fn fingerprint(public: &[u8; 32]) -> KeyFingerprint {
    let hash = digest(&SHA256, public);
    let mut out = String::with_capacity(79);
    for (i, pair) in hash.as_ref().chunks(2).enumerate() {
        if i > 0 {
            out.push(' ');
        }
        for byte in pair {
            write!(out, "{byte:02x}").expect("writing to a String cannot fail");
        }
    }
    KeyFingerprint(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_sha256_in_sixteen_groups_of_four_hex_digits() {
        // SHA-256 of 32 zero bytes.
        assert_eq!(
            fingerprint(&[0; 32]).0,
            "6668 7aad f862 bd77 6c8f c18b 8e9f 8e20 \
             0897 1485 6ee2 33b3 902a 591d 0d5f 2925"
        );
    }
}
