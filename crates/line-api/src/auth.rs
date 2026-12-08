//! Login, token refresh and logout: [`AuthApi`].
//!
//! Research: docs/src/prepare/line-api.md §3.2 (QR "ForSecure" + PIN steps, certificate reuse),
//! §3.5–§3.8 (tokens, refresh, logout, what to persist), §6.5 (never loop logins);
//! docs/src/prepare/e2ee.md §5 (keychain hand-over). Owner decision: QR + PIN only, no
//! password login.

use std::fmt;
use std::time::Duration;

use line_core::{Mid, Profile, Redacted, Timestamp};
use zeroize::Zeroizing;

use crate::error::ApiError;

/// QR + PIN login, token refresh and logout (`line-api.md` §3).
///
/// Login is a state machine the engine drives one step at a time: [`begin_login`] shows a QR
/// code, each [`continue_login`] performs at most one wait (a long-poll) plus the calls that
/// follow it, and returns what to show next. Nothing here retries on its own: an `Err` ends
/// the attempt, and only the user starts a new one (AGENTS.md hard rule 5).
///
/// [`begin_login`]: AuthApi::begin_login
/// [`continue_login`]: AuthApi::continue_login
pub trait AuthApi: Send + Sync {
    /// State of one login attempt between steps: the auth session id, the ephemeral E2EE key
    /// pair, the nonce and the poll budget. Dropping it abandons the attempt.
    type LoginSession: Send + 'static;

    /// Starts a login: `createSession`, `createQrCodeForSecure`, and the QR URL with our
    /// ephemeral public key as `secret` (§3.2 steps 1–3). Returns [`LoginProgress::ShowQr`].
    ///
    /// `certificate` is the one saved from the last login; when the server still accepts it,
    /// the PIN step is skipped (§3.2 step 5).
    fn begin_login(
        &self,
        certificate: Option<Redacted<String>>,
    ) -> impl Future<Output = Result<LoginProgress<Self::LoginSession>, ApiError>> + Send;

    /// Runs the next step of the attempt in `session`:
    ///
    /// - after `ShowQr`: one `checkQrCodeVerified` long-poll; once scanned, `verifyCertificate`
    ///   and then either `qrCodeLoginV2ForSecure` ([`LoginProgress::Persist`]) or
    ///   `createPinCode` ([`LoginProgress::ShowPin`]);
    /// - after `ShowPin`: one `checkPinCodeVerified` long-poll, then `qrCodeLoginV2ForSecure`
    ///   and the keychain hand-over ([`LoginProgress::Persist`]);
    /// - after `Persist`: installs the new token, `getProfile` and the check of our key
    ///   against `getE2EEPublicKeys` ([`LoginProgress::Done`]).
    ///
    /// A long-poll window that ends without an answer (timeout, 408, 410) is
    /// [`LoginProgress::Waiting`]; once the server's `longPollingMaxCount` is used up the
    /// attempt fails with [`ApiError::LoginExpired`].
    fn continue_login(
        &self,
        session: Self::LoginSession,
    ) -> impl Future<Output = Result<LoginProgress<Self::LoginSession>, ApiError>> + Send;

    /// `refresh` on `/EXT/auth/tokenrefresh/v1` (§3.6). The result carries the new access token
    /// and, when the server rotated it, the new refresh token: store both.
    fn refresh(
        &self,
        refresh_token: &Redacted<String>,
    ) -> impl Future<Output = Result<Tokens, ApiError>> + Send;

    /// `reportRefreshedAccessToken` after a refresh, best effort (§3.6).
    fn report_refreshed_token(
        &self,
        access_token: &Redacted<String>,
    ) -> impl Future<Output = Result<(), ApiError>> + Send;

    /// Ends the session on the server: `logoutV2` on `/AS4`, `logoutZ` on `/RS4` as fallback
    /// (§3.7). Deleting the stored credentials is the engine's job.
    fn logout(&self) -> impl Future<Output = Result<(), ApiError>> + Send;
}

/// The outcome of one login step. Every variant but `Done` hands the session back for the
/// next [`AuthApi::continue_login`].
#[derive(Debug)]
pub enum LoginProgress<S> {
    /// Show `url` as a QR code (`line_core::LoginStep::Qr`), then continue.
    ShowQr {
        /// The callback URL with our `secret`; short-lived, never logged.
        url: Redacted<String>,
        /// The attempt.
        session: S,
    },
    /// A long-poll window ended without an answer; keep showing the QR code or PIN and
    /// continue.
    Waiting {
        /// The attempt.
        session: S,
    },
    /// Show `pin` (`line_core::LoginStep::Pin`); the user enters it on the phone. Never logged
    /// or persisted.
    ShowPin {
        /// The six-digit PIN.
        pin: Redacted<String>,
        /// The attempt.
        session: S,
    },
    /// The server issued credentials. Store them in the keyring **before** continuing: the
    /// next step calls `getProfile`, and a failure there must not lose them (§3.2 step 11).
    Persist {
        /// What to store.
        credentials: Box<LoginCredentials>,
        /// The attempt.
        session: S,
    },
    /// Logged in (`line_core::LoginStep::Done`).
    Done {
        /// Our profile from `getProfile`.
        profile: Profile,
    },
}

/// What a successful QR login hands over (§3.2 steps 8–10, §3.8).
#[derive(Debug, Clone)]
pub struct LoginCredentials {
    /// Our mid (`QrCodeLoginV2Response.mid`).
    pub mid: Mid,
    /// The login certificate; it skips the PIN next time.
    pub certificate: Redacted<String>,
    /// Access and refresh token from `tokenV3IssueResult`.
    pub tokens: Tokens,
    /// Our Letter Sealing keys from `metaData`, decrypted with the attempt's ephemeral key.
    /// `None` when no keychain was handed over: the session runs without E2EE and the user is
    /// told; a new identity key is never registered (AGENTS.md hard rule 6).
    pub key_chain: Option<KeyChain>,
}

/// v3 tokens (§3.5, §3.6).
#[derive(Debug, Clone, PartialEq)]
pub struct Tokens {
    /// The access token (`x-line-access`).
    pub access_token: Redacted<String>,
    /// The refresh token. Always set after login; after a refresh, set only when the server
    /// rotated it (`RefreshAccessTokenResponse.refreshToken`).
    pub refresh_token: Option<Redacted<String>>,
    /// When to refresh proactively: `tokenIssueTimeEpochSec + durationUntilRefreshInSec`.
    pub refresh_at: Option<Timestamp>,
    /// The server's backoff policy for refresh retries.
    pub retry_policy: Option<RetryPolicy>,
}

/// `RefreshApiRetryPolicy` / `RetryPolicy` (§3.5).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RetryPolicy {
    /// First delay.
    pub initial_delay: Duration,
    /// Upper bound of the delay.
    pub max_delay: Duration,
    /// Growth factor per attempt.
    pub multiplier: f64,
    /// Random spread, as a fraction of the delay.
    pub jitter_rate: f64,
}

/// The account's identity keys handed to this device at login, all generations
/// (`docs/src/architecture/e2ee.md`, "Login key hand-over"). Same shape as
/// `line_protocol::e2ee::KeyChain` of the E2EE contract, which replaces it once that module
/// exists.
#[derive(Debug, Clone)]
pub struct KeyChain {
    /// The key id the server currently publishes for us.
    pub current_key_id: i32,
    /// Every generation, current one included.
    pub keys: Vec<KeyPair>,
}

/// One generation of the account's identity key.
#[derive(Clone)]
pub struct KeyPair {
    /// `E2EEPublicKey.keyId`.
    pub key_id: i32,
    /// X25519 public key.
    pub public: [u8; 32],
    /// X25519 private key; zeroized on drop, never printed.
    pub private: Zeroizing<[u8; 32]>,
}

impl fmt::Debug for KeyPair {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KeyPair")
            .field("key_id", &self.key_id)
            .field("private", &"<redacted>")
            .finish_non_exhaustive()
    }
}
