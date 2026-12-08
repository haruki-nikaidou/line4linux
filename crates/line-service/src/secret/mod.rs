//! Credentials in the Secret Service.
//!
//! Research: `docs/src/prepare/linux-platform.md` §3.5 (what goes into the keyring), §3.6
//! (one item per account and kind, attribute schema), §3.7 (locked collection) and §3.8
//! (no provider: the daemon refuses to log in; owner decision 2026-12-08). The real
//! implementation (oo7) comes with the engine; [`FakeSecretStore`] is the in-memory fake.

pub mod fake;

use std::fmt;

use line_core::{AppError, KeyringState, Redacted};
use thiserror::Error;
use uuid::Uuid;
use zeroize::Zeroizing;

pub use fake::FakeSecretStore;

/// `xdg:schema` attribute of every item (§3.6).
pub const SECRET_SCHEMA: &str = "io.github.haruki_nikaidou.Line4Linux.Secret";
/// `application` attribute of every item: the App ID (§3.6).
pub const SECRET_APPLICATION: &str = "io.github.haruki_nikaidou.Line4Linux";
/// `version` attribute: the payload schema version (§3.6).
pub const SECRET_PAYLOAD_VERSION: &str = "1";

/// The local account id used as the keyring `account` attribute (§3.6).
///
/// A random v4 UUID chosen on first login: attributes are stored in plaintext, so this is
/// never the LINE mid, a phone number or an e-mail address.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct AccountId(Uuid);

impl AccountId {
    /// A fresh random id.
    pub fn new_random() -> Self {
        AccountId(Uuid::new_v4())
    }

    /// Wraps an existing UUID (read back from the database).
    pub const fn from_uuid(uuid: Uuid) -> Self {
        AccountId(uuid)
    }

    /// The UUID.
    pub const fn as_uuid(&self) -> &Uuid {
        &self.0
    }
}

impl fmt::Display for AccountId {
    /// Hyphenated lowercase, as stored in the `account` attribute.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0.hyphenated(), f)
    }
}

/// Which secret of an account an item holds (`kind` attribute, §3.5–§3.6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SecretKind {
    /// Access token, refresh token with expiry, and the QR login certificate.
    Session,
    /// The 32-byte SQLCipher database key (hex).
    DbKey,
    /// The E2EE self key pairs (JSON map key id → key).
    E2eeSelf,
}

impl SecretKind {
    /// Every kind, in attribute order.
    pub const ALL: [SecretKind; 3] = [SecretKind::Session, SecretKind::DbKey, SecretKind::E2eeSelf];

    /// The `kind` attribute value.
    pub const fn attribute(self) -> &'static str {
        match self {
            SecretKind::Session => "session",
            SecretKind::DbKey => "db-key",
            SecretKind::E2eeSelf => "e2ee-self",
        }
    }
}

/// The lookup attributes of the item for `(account, kind)` (§3.6): `xdg:schema`,
/// `application`, `account`, `kind`, `version`.
pub fn attributes(account: &AccountId, kind: SecretKind) -> [(&'static str, String); 5] {
    [
        ("xdg:schema", SECRET_SCHEMA.to_owned()),
        ("application", SECRET_APPLICATION.to_owned()),
        ("account", account.to_string()),
        ("kind", kind.attribute().to_owned()),
        ("version", SECRET_PAYLOAD_VERSION.to_owned()),
    ]
}

/// A secret payload (UTF-8 JSON in practice, §3.6). Zeroed on drop and never printed.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(Redacted<Zeroizing<Vec<u8>>>);

impl Secret {
    /// Takes ownership of the bytes; they are zeroed when the secret is dropped.
    pub fn new(bytes: Vec<u8>) -> Self {
        Secret(Redacted::new(Zeroizing::new(bytes)))
    }

    /// The payload. Call sites are the places to audit.
    pub fn expose(&self) -> &[u8] {
        self.0.expose()
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(<redacted>)")
    }
}

/// Why a keyring operation failed.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SecretError {
    /// No Secret Service provider on the session bus (§3.8).
    #[error("no Secret Service provider")]
    NoProvider,
    /// The collection is locked; call [`SecretStore::unlock`] (§3.7).
    #[error("keyring collection is locked")]
    Locked,
    /// The user dismissed the provider's unlock prompt; the collection stays locked.
    #[error("unlock prompt dismissed")]
    Dismissed,
    /// Any other provider failure (message for developers, never contains secrets).
    #[error("Secret Service failure: {0}")]
    Backend(String),
}

impl From<SecretError> for AppError {
    fn from(err: SecretError) -> Self {
        match err {
            SecretError::NoProvider => AppError::NoSecretService,
            SecretError::Locked | SecretError::Dismissed => AppError::KeyringLocked,
            SecretError::Backend(msg) => AppError::Internal(msg),
        }
    }
}

/// Credential storage: one item per (account, [`SecretKind`]).
///
/// Invariants:
///
/// - `get`, `put` and `delete` fail with [`SecretError::NoProvider`] without a provider and
///   with [`SecretError::Locked`] while the collection is locked; they never prompt.
/// - Only [`unlock`](SecretStore::unlock) prompts (the provider shows its own dialog).
/// - `put` replaces the item of the same (account, kind); there is never more than one.
/// - `delete` of a missing item succeeds.
/// - Payloads are never logged ([`Secret`] prints `<redacted>`) and never written to disk
///   outside the provider.
pub trait SecretStore: Send + Sync {
    /// Current availability (`NoSecretService`, `NeedsUnlock`, `Ready`).
    fn state(&self) -> impl Future<Output = KeyringState> + Send;

    /// Asks the provider to unlock the collection. `Ok` when it is unlocked (or already
    /// was); [`SecretError::Dismissed`] when the user dismissed the prompt.
    fn unlock(&self) -> impl Future<Output = Result<(), SecretError>> + Send;

    /// The secret of `(account, kind)`, if stored.
    fn get(
        &self,
        account: &AccountId,
        kind: SecretKind,
    ) -> impl Future<Output = Result<Option<Secret>, SecretError>> + Send;

    /// Stores or replaces the secret of `(account, kind)`.
    fn put(
        &self,
        account: &AccountId,
        kind: SecretKind,
        secret: Secret,
    ) -> impl Future<Output = Result<(), SecretError>> + Send;

    /// Deletes the secret of `(account, kind)`; succeeds when there is none.
    fn delete(
        &self,
        account: &AccountId,
        kind: SecretKind,
    ) -> impl Future<Output = Result<(), SecretError>> + Send;
}
