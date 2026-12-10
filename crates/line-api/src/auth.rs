//! Login, token refresh and logout: [`AuthApi`].
//!
//! Research: docs/src/prepare/line-api.md §3.2 (QR "ForSecure" + PIN steps, certificate reuse),
//! §3.5–§3.8 (tokens, refresh, logout, what to persist), §6.5 (never loop logins);
//! docs/src/prepare/e2ee.md §5 (keychain hand-over). Owner decision: QR + PIN only, no
//! password login.

use std::time::Duration;

use async_trait::async_trait;
use line_core::{Mid, Profile, Redacted, Timestamp};
use line_protocol::e2ee::KeyChain;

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
#[async_trait]
pub trait AuthApi: Send + Sync {
    /// State of one login attempt between steps: the auth session id, the ephemeral E2EE key
    /// pair, the nonce and the poll budget. Dropping it abandons the attempt.
    type LoginSession: Send + 'static;

    /// Starts a login: `createSession`, `createQrCodeForSecure`, and the QR URL with our
    /// ephemeral public key as `secret` (§3.2 steps 1–3). Returns [`LoginProgress::ShowQr`].
    ///
    /// `certificate` is the one saved from the last login; when the server still accepts it,
    /// the PIN step is skipped (§3.2 step 5).
    async fn begin_login(
        &self,
        certificate: Option<Redacted<String>>,
    ) -> Result<LoginProgress<Self::LoginSession>, ApiError>;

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
    async fn continue_login(
        &self,
        session: Self::LoginSession,
    ) -> Result<LoginProgress<Self::LoginSession>, ApiError>;

    /// `refresh` on `/EXT/auth/tokenrefresh/v1` (§3.6). The result carries the new access token
    /// and, when the server rotated it, the new refresh token: store both.
    async fn refresh(&self, refresh_token: &Redacted<String>) -> Result<Tokens, ApiError>;

    /// `reportRefreshedAccessToken` after a refresh, best effort (§3.6).
    async fn report_refreshed_token(&self, access_token: &Redacted<String>)
    -> Result<(), ApiError>;

    /// Ends the session on the server: `logoutV2` on `/AS4`, `logoutZ` on `/RS4` as fallback
    /// (§3.7). Deleting the stored credentials is the engine's job.
    async fn logout(&self) -> Result<(), ApiError>;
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

impl RetryPolicy {
    /// The policy when the server sends none: 1 s, doubling by 1.5 up to 60 s, 10 % jitter.
    /// These are line-rs's defaults
    /// (<https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/src/request/mod.rs#L654-L660>,
    /// Copyright (c) 2026 Softnetics Company Limited and Evex Developers, MIT License).
    pub const DEFAULT: RetryPolicy = RetryPolicy {
        initial_delay: Duration::from_millis(1000),
        max_delay: Duration::from_millis(60_000),
        multiplier: 1.5,
        jitter_rate: 0.1,
    };

    /// The wait before retry number `attempt` (0 for the first retry):
    /// `min(initial × multiplier^attempt, max) × (1 + jitter_rate × unit)`, with `unit` a
    /// random value in `[-1, 1]` (clamped). Never negative.
    pub fn delay(&self, attempt: u32, unit: f64) -> Duration {
        let exponent = i32::try_from(attempt).unwrap_or(i32::MAX);
        let base = (self.initial_delay.as_secs_f64() * self.multiplier.powi(exponent))
            .min(self.max_delay.as_secs_f64());
        let factor = 1.0 + self.jitter_rate * unit.clamp(-1.0, 1.0);
        Duration::try_from_secs_f64((base * factor).max(0.0)).unwrap_or(self.max_delay)
    }

    /// [`delay`](Self::delay) with a fresh random `unit`, from the standard library's randomly
    /// keyed hasher (not for cryptography).
    pub fn jittered(&self, attempt: u32) -> Duration {
        self.delay(attempt, crate::token::jitter_unit())
    }

    /// A policy from the wire fields (milliseconds), or `None` unless all four are present
    /// and sensible: a positive initial delay, a maximum not below it, a finite multiplier of at
    /// least 1 and a jitter rate in `[0, 1]`.
    pub(crate) fn from_wire(
        initial_ms: Option<i64>,
        max_ms: Option<i64>,
        multiplier: Option<f64>,
        jitter: Option<f64>,
    ) -> Option<RetryPolicy> {
        let (initial, max, multiplier, jitter) = (initial_ms?, max_ms?, multiplier?, jitter?);
        let sensible = initial > 0
            && max >= initial
            && multiplier.is_finite()
            && multiplier >= 1.0
            && (0.0..=1.0).contains(&jitter);
        sensible.then(|| RetryPolicy {
            initial_delay: Duration::from_millis(initial.unsigned_abs()),
            max_delay: Duration::from_millis(max.unsigned_abs()),
            multiplier,
            jitter_rate: jitter,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delay_grows_within_its_jitter_band_and_caps_at_max() {
        let policy = RetryPolicy {
            initial_delay: Duration::from_millis(1000),
            max_delay: Duration::from_millis(4000),
            multiplier: 2.0,
            jitter_rate: 0.1,
        };
        for (attempt, expected_ms) in [(0, 1000.0), (1, 2000.0), (2, 4000.0), (3, 4000.0)] {
            for unit in [-1.0, -0.5, 0.0, 0.7, 1.0, 5.0, -5.0] {
                let ms = policy.delay(attempt, unit).as_secs_f64() * 1000.0;
                assert!(
                    (expected_ms * 0.9 - 1e-6..=expected_ms * 1.1 + 1e-6).contains(&ms),
                    "attempt {attempt}, unit {unit}: {ms} ms"
                );
            }
        }
        assert_eq!(policy.delay(u32::MAX, 0.0), Duration::from_millis(4000));
    }

    #[test]
    fn wire_policies_need_every_field_and_sane_values() {
        let ok = RetryPolicy::from_wire(Some(1000), Some(60_000), Some(2.0), Some(0.1));
        assert_eq!(
            ok,
            Some(RetryPolicy {
                initial_delay: Duration::from_secs(1),
                max_delay: Duration::from_secs(60),
                multiplier: 2.0,
                jitter_rate: 0.1,
            })
        );
        for bad in [
            (None, Some(60_000), Some(2.0), Some(0.1)),
            (Some(0), Some(60_000), Some(2.0), Some(0.1)),
            (Some(1000), Some(999), Some(2.0), Some(0.1)),
            (Some(1000), Some(60_000), Some(0.5), Some(0.1)),
            (Some(1000), Some(60_000), Some(f64::NAN), Some(0.1)),
            (Some(1000), Some(60_000), Some(2.0), Some(1.5)),
        ] {
            assert_eq!(RetryPolicy::from_wire(bad.0, bad.1, bad.2, bad.3), None);
        }
    }
}
