//! End-to-end encryption values: per-message state, key fingerprints, plaintext consent.
//!
//! Research: `docs/src/prepare/e2ee.md` §16, §18 (E2EE state); `line-api.md` §4.4
//! (plaintext consent).

use serde::{Deserialize, Serialize};

/// Letter Sealing version of a sealed message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SealVersion {
    /// Letter Sealing v1 (AES-CBC + MAC).
    V1,
    /// Letter Sealing v2 (AES-GCM).
    V2,
}

/// Why a sealed message could not be opened (`e2ee.md` §16, §18).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DecryptFailure {
    /// The sender or receiver key id is unknown (rejected, never guessed).
    UnknownKeyId,
    /// The peer or group key needed could not be obtained.
    MissingKey,
    /// The MAC or GCM tag did not verify.
    AuthenticationFailed,
    /// Chunks or payload JSON are malformed.
    Malformed,
    /// An `e2eeVersion` this build does not implement.
    UnsupportedVersion,
}

/// End-to-end encryption state of one message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum E2eeState {
    /// Sent or received without Letter Sealing.
    Plain,
    /// Sealed and successfully opened.
    Sealed(SealVersion),
    /// Sealed but could not be opened; the message has no text.
    CannotDecrypt {
        /// Why.
        reason: DecryptFailure,
    },
}

/// A displayable fingerprint of a peer's E2EE public key, computed by the engine.
/// Public data, not a secret.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct KeyFingerprint(pub String);

/// The user's answer to "send without encryption?" for one chat (owner decision
/// 2026-12-03, `line-api.md` §4.4): asked once per chat, then stored.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PlaintextConsent {
    /// Not asked yet; a plain send waits for the answer.
    #[default]
    NotAsked,
    /// The user allowed plain sends in this chat.
    Granted,
    /// The user refused; plain sends fail.
    Refused,
}
