//! Shared test inputs: the key vectors of `docs/src/prepare/e2ee.md §15.3` and hex helpers.

use super::Secret32;

pub(crate) const SENDER_PRIV: &str =
    "a546e36bf0527c9d3b16154b82465edd62144c0ac1fc5a18506a2244ba449ac4";
pub(crate) const RECEIVER_PRIV: &str =
    "4b66e9d4d1b4673c5ad22691957d6af5c11b6421e0ea01d42ca4169e7918ba0d";
pub(crate) const SENDER_PUB: &str =
    "1c9fd88f45606d932a80c71824ae151d15d73e77de38e8e000852e614fae7019";
pub(crate) const RECEIVER_PUB: &str =
    "ff63fe57bfbf43fa3f563628b149af704d3db625369c49983650347a6a71e00e";
/// `X25519(SENDER_PRIV, RECEIVER_PUB) = X25519(RECEIVER_PRIV, SENDER_PUB)`.
pub(crate) const SHARED: &str = "739311d35d8d3c41da4062c799a6c748808a31343facaaa7aa7e311908c1846e";

/// Decodes hex, skipping ASCII whitespace so multi-line vectors paste as-is.
pub(crate) fn hex(s: &str) -> Vec<u8> {
    let digits: Vec<u8> = s.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    assert!(digits.len().is_multiple_of(2), "odd number of hex digits");
    digits
        .chunks(2)
        .map(|pair| {
            let pair = std::str::from_utf8(pair).expect("hex digits are ASCII");
            u8::from_str_radix(pair, 16).expect("invalid hex digit")
        })
        .collect()
}

pub(crate) fn hex32(s: &str) -> [u8; 32] {
    hex(s).try_into().expect("expected 32 bytes of hex")
}

pub(crate) fn secret(s: &str) -> Secret32 {
    Secret32::from_bytes(hex32(s))
}
