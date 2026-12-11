//! [`SessionPayload`]: what the `session` keyring item holds (`linux-platform.md` §3.5): the
//! device type the session logged in as, our mid, the login certificate and the tokens.

use std::time::Duration;

use line_api::{RefreshSchedule, RetryPolicy, Tokens};
use line_core::{DeviceKind, Mid, Redacted, Timestamp};
use serde::{Deserialize, Serialize};

use super::{Secret, SecretError};

/// Payload of the `session` keyring item: UTF-8 JSON.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionPayload {
    /// The device type the session logged in as; a resumed session keeps it.
    pub device: DeviceKind,
    /// Our mid.
    pub mid: Mid,
    /// The QR login certificate (`qrCert`): it skips the PIN at the next login.
    pub certificate: Option<Redacted<String>>,
    /// The session's tokens; `None` once the session ended (kicked, upgrade required) or
    /// when the login issued no refresh token.
    pub tokens: Option<SessionTokens>,
}

/// The tokens of a live session.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionTokens {
    /// The access token (`x-line-access`).
    pub access_token: Redacted<String>,
    /// The refresh token, replaced when a refresh rotates it.
    pub refresh_token: Redacted<String>,
    /// When to refresh proactively.
    pub refresh_at: Option<Timestamp>,
    /// The server's back-off policy for refresh retries.
    pub retry: Option<StoredRetryPolicy>,
}

impl SessionTokens {
    /// The tokens a login issued; `None` without a refresh token, since such a session
    /// cannot outlive the daemon.
    pub fn from_login(tokens: &Tokens) -> Option<SessionTokens> {
        Some(SessionTokens {
            access_token: tokens.access_token.clone(),
            refresh_token: tokens.refresh_token.clone()?,
            refresh_at: tokens.refresh_at,
            retry: tokens.retry_policy.map(StoredRetryPolicy::from),
        })
    }
}

/// [`RetryPolicy`] in the keyring item, in milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct StoredRetryPolicy {
    /// First delay.
    pub initial_ms: u64,
    /// Upper bound of the delay.
    pub max_ms: u64,
    /// Growth factor per attempt.
    pub multiplier: f64,
    /// Random spread, as a fraction of the delay.
    pub jitter_rate: f64,
}

impl From<RetryPolicy> for StoredRetryPolicy {
    fn from(policy: RetryPolicy) -> Self {
        let millis = |d: Duration| u64::try_from(d.as_millis()).unwrap_or(u64::MAX);
        StoredRetryPolicy {
            initial_ms: millis(policy.initial_delay),
            max_ms: millis(policy.max_delay),
            multiplier: policy.multiplier,
            jitter_rate: policy.jitter_rate,
        }
    }
}

impl From<StoredRetryPolicy> for RetryPolicy {
    fn from(policy: StoredRetryPolicy) -> Self {
        RetryPolicy {
            initial_delay: Duration::from_millis(policy.initial_ms),
            max_delay: Duration::from_millis(policy.max_ms),
            multiplier: policy.multiplier,
            jitter_rate: policy.jitter_rate,
        }
    }
}

impl SessionPayload {
    /// The item payload.
    pub fn encode(&self) -> Secret {
        Secret::new(serde_json::to_vec(self).expect("the session payload serializes"))
    }

    /// Parses an item payload; a malformed one fails with [`SecretError::Backend`].
    pub fn decode(secret: &Secret) -> Result<SessionPayload, SecretError> {
        serde_json::from_slice(secret.expose())
            .map_err(|_| SecretError::Backend("malformed session item".into()))
    }

    /// The proactive refresh schedule of the stored tokens, if they carry one.
    pub fn schedule(&self) -> Option<RefreshSchedule> {
        let tokens = self.tokens.as_ref()?;
        Some(RefreshSchedule {
            refresh_at: tokens.refresh_at?,
            retry_policy: tokens.retry.map_or(RetryPolicy::DEFAULT, RetryPolicy::from),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The item round-trips, schedule included, and a foreign payload is refused.
    #[test]
    fn payload_round_trips_and_rejects_garbage() {
        let payload = SessionPayload {
            device: DeviceKind::DesktopWin,
            mid: Mid::parse(&format!("u{:032x}", 1)).unwrap(),
            certificate: Some(Redacted::new("synthetic-cert".into())),
            tokens: Some(SessionTokens {
                access_token: Redacted::new("synthetic-access".into()),
                refresh_token: Redacted::new("synthetic-refresh".into()),
                refresh_at: Some(Timestamp::from_millis(1_000)),
                retry: Some(RetryPolicy::DEFAULT.into()),
            }),
        };
        let decoded = SessionPayload::decode(&payload.encode()).unwrap();
        assert_eq!(decoded, payload);
        assert_eq!(
            decoded.schedule(),
            Some(RefreshSchedule {
                refresh_at: Timestamp::from_millis(1_000),
                retry_policy: RetryPolicy::DEFAULT,
            })
        );
        assert!(SessionPayload::decode(&Secret::new(br#"{"surface":"demo"}"#.to_vec())).is_err());
    }
}
