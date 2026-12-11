//! The session slot the engine shares with the token lifecycle, and [`KeyringSessionSink`],
//! which writes every token change to the `session` keyring item.

use std::sync::Arc;

use async_trait::async_trait;
use line_api::{SessionSink, TokenSink, Tokens};
use line_core::Redacted;
use tracing::warn;

use crate::secret::{
    AccountId, KeyringSecretStore, SecretError, SecretKind, SecretStore, SessionPayload,
    SessionTokens,
};

/// The local account and what its `session` item holds, as last written.
#[derive(Debug, Default)]
pub(crate) struct SessionSlot {
    pub(crate) account: Option<AccountId>,
    pub(crate) payload: Option<SessionPayload>,
}

/// The slot, shared by the engine and the sink of the running client.
pub(crate) type Slot = Arc<tokio::sync::Mutex<SessionSlot>>;

impl SessionSlot {
    /// Writes the payload to the keyring; nothing without an account and a payload.
    pub(crate) async fn store(&self, secrets: &KeyringSecretStore) -> Result<(), SecretError> {
        match (&self.account, &self.payload) {
            (Some(account), Some(payload)) => {
                secrets
                    .put(account, SecretKind::Session, payload.encode())
                    .await
            }
            _ => Ok(()),
        }
    }

    /// Forgets the tokens (the session ended) and writes the item; the certificate stays.
    /// Nothing when there are no tokens.
    pub(crate) async fn clear_tokens(&mut self, secrets: &KeyringSecretStore) {
        let Some(payload) = self.payload.as_mut().filter(|p| p.tokens.is_some()) else {
            return;
        };
        payload.tokens = None;
        if let Err(error) = self.store(secrets).await {
            warn!(%error, "forgetting the ended session's tokens failed");
        }
    }
}

/// The [`SessionSink`] of the engine's client: each token change goes into the slot and
/// the `session` item, written while the slot is locked. An empty slot or a payload without
/// tokens (the session ended) takes nothing. A failed write is logged: the session uses the
/// new token either way.
pub(crate) struct KeyringSessionSink {
    pub(crate) secrets: KeyringSecretStore,
    pub(crate) slot: Slot,
}

impl KeyringSessionSink {
    async fn update(&self, change: impl FnOnce(&mut SessionTokens) + Send) {
        let mut slot = self.slot.lock().await;
        let Some(tokens) = slot.payload.as_mut().and_then(|p| p.tokens.as_mut()) else {
            return;
        };
        change(tokens);
        if let Err(error) = slot.store(&self.secrets).await {
            warn!(%error, "storing the session's new tokens failed");
        }
    }
}

#[async_trait]
impl TokenSink for KeyringSessionSink {
    async fn persist(&self, access_token: &Redacted<String>) {
        let access_token = access_token.clone();
        self.update(|tokens| tokens.access_token = access_token)
            .await;
    }
}

#[async_trait]
impl SessionSink for KeyringSessionSink {
    async fn refreshed(&self, refreshed: &Tokens) {
        let refreshed = refreshed.clone();
        self.update(move |tokens| {
            tokens.access_token = refreshed.access_token;
            if let Some(refresh_token) = refreshed.refresh_token {
                tokens.refresh_token = refresh_token;
            }
            tokens.refresh_at = refreshed.refresh_at;
            tokens.retry = refreshed.retry_policy.map(Into::into);
        })
        .await;
    }
}
