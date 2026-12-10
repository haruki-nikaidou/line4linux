//! Synthetic access/refresh tokens: issue, expire, revoke, refresh and rotate through
//! `x-line-next-access` (docs/src/prepare/line-protocol.md §3.2, §10.3 "Auth";
//! docs/src/prepare/line-api.md §3.5, §3.6).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use crate::fixtures;

/// State of an access token the server knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenState {
    /// Accepted.
    Valid,
    /// Known but expired: Thrift endpoints answer `MUST_REFRESH_V3_TOKEN` (119) until the
    /// client refreshes it (docs/src/prepare/line-api.md §6.2).
    Expired,
}

/// An access token and the refresh token that renews it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenPair {
    /// Goes into `x-line-access`.
    pub access: String,
    /// Exchanged for a new access token on `/EXT/auth/tokenrefresh/v1`.
    pub refresh: String,
}

#[derive(Debug, Default)]
struct Inner {
    next: u64,
    access: HashMap<String, TokenState>,
    /// refresh token → the access token it currently backs.
    refresh: HashMap<String, String>,
    rotate_pending: bool,
}

/// Shared, cloneable token registry of one server. Tokens are deterministic: the n-th token
/// issued by a fresh store is always the same string ([`fixtures::access_token`]).
#[derive(Debug, Clone, Default)]
pub struct TokenStore {
    inner: Arc<Mutex<Inner>>,
}

impl TokenStore {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        // A panic while holding the lock leaves the map consistent (single inserts/removes).
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Issues a new valid access token with its refresh token.
    pub fn issue(&self) -> TokenPair {
        let mut inner = self.lock();
        inner.next += 1;
        let n = inner.next;
        let pair = TokenPair {
            access: fixtures::access_token(n),
            refresh: fixtures::refresh_token(n),
        };
        inner.access.insert(pair.access.clone(), TokenState::Valid);
        inner
            .refresh
            .insert(pair.refresh.clone(), pair.access.clone());
        pair
    }

    /// State of `access`, or `None` when the server never issued it or revoked it.
    pub fn state(&self, access: &str) -> Option<TokenState> {
        self.lock().access.get(access).copied()
    }

    /// Marks `access` as expired. Returns `false` when the token is unknown.
    pub fn expire(&self, access: &str) -> bool {
        match self.lock().access.get_mut(access) {
            Some(state) => {
                *state = TokenState::Expired;
                true
            }
            None => false,
        }
    }

    /// Forgets `access`; later requests carrying it are rejected as unauthenticated.
    pub fn revoke(&self, access: &str) {
        self.lock().access.remove(access);
    }

    /// Exchanges `refresh` for a new access token: the old access token is revoked and the
    /// refresh token now backs the new one. `None` when `refresh` is unknown.
    pub fn refresh(&self, refresh: &str) -> Option<String> {
        let mut inner = self.lock();
        let old = inner.refresh.get(refresh)?.clone();
        inner.next += 1;
        let access = fixtures::access_token(inner.next);
        inner.access.remove(&old);
        inner.access.insert(access.clone(), TokenState::Valid);
        inner.refresh.insert(refresh.to_owned(), access.clone());
        Some(access)
    }

    /// Forgets `refresh`: a later refresh with it is refused, as after a logout elsewhere
    /// (`INVALID_REQUEST`, docs/src/prepare/line-api.md §3.6). The access token it backs keeps
    /// its state.
    pub fn revoke_refresh(&self, refresh: &str) {
        self.lock().refresh.remove(refresh);
    }

    /// Replaces `old` with a freshly issued valid token (the refresh token follows it) and
    /// returns the new token. The caller sends it as `x-line-next-access`.
    pub fn rotate(&self, old: &str) -> String {
        let mut inner = self.lock();
        inner.next += 1;
        let access = fixtures::access_token(inner.next);
        inner.access.remove(old);
        inner.access.insert(access.clone(), TokenState::Valid);
        for backed in inner.refresh.values_mut() {
            if backed == old {
                backed.clone_from(&access);
            }
        }
        access
    }

    /// Makes the next response to a request carrying a valid token rotate that token: the
    /// response carries `x-line-next-access` with the new token and the old one is revoked.
    /// Fault answers rotate too, except the gateway pages (503 HTML, empty 404).
    pub fn rotate_on_next_response(&self) {
        self.lock().rotate_pending = true;
    }

    /// Consumes a pending rotation request.
    pub(crate) fn take_pending_rotation(&self) -> bool {
        std::mem::take(&mut self.lock().rotate_pending)
    }
}
