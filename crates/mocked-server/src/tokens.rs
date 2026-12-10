//! Synthetic access/refresh tokens: issue, expire, revoke, refresh and rotate through
//! `x-line-next-access` (docs/src/prepare/line-protocol.md §3.2, §10.3 "Auth";
//! docs/src/prepare/line-api.md §3.5, §3.6).

use std::collections::{HashMap, HashSet};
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

/// What a refresh hands out: the new access token and, when the refresh token rotated, its
/// replacement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refreshed {
    /// The new access token.
    pub access: String,
    /// The new refresh token; `None` when the old one stays valid.
    pub refresh: Option<String>,
}

#[derive(Debug, Default)]
struct Inner {
    next: u64,
    access: HashMap<String, TokenState>,
    /// refresh token → the access token it currently backs.
    refresh: HashMap<String, String>,
    rotate_pending: bool,
    rotate_refresh_pending: bool,
    obs: HashSet<String>,
    reported: Vec<String>,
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
    /// refresh token now backs the new one. The refresh token itself is replaced only when
    /// [`Self::rotate_refresh_on_next_refresh`] armed it. `None` when `refresh` is unknown.
    pub fn refresh(&self, refresh: &str) -> Option<Refreshed> {
        let mut inner = self.lock();
        let old = inner.refresh.get(refresh)?.clone();
        inner.next += 1;
        let n = inner.next;
        let access = fixtures::access_token(n);
        inner.access.remove(&old);
        inner.access.insert(access.clone(), TokenState::Valid);
        let rotated = if std::mem::take(&mut inner.rotate_refresh_pending) {
            inner.refresh.remove(refresh);
            let new = fixtures::refresh_token(n);
            inner.refresh.insert(new.clone(), access.clone());
            Some(new)
        } else {
            inner.refresh.insert(refresh.to_owned(), access.clone());
            None
        };
        Some(Refreshed {
            access,
            refresh: rotated,
        })
    }

    /// Makes the next successful [`Self::refresh`] also replace the refresh token (one-shot).
    pub fn rotate_refresh_on_next_refresh(&self) {
        self.lock().rotate_refresh_pending = true;
    }

    /// Ends the session of `access`, as `logoutV2`/`logoutZ` do: the access token and the
    /// refresh token backing it are both forgotten.
    pub fn logout(&self, access: &str) {
        let mut inner = self.lock();
        inner.access.remove(access);
        inner.refresh.retain(|_, backed| backed != access);
    }

    /// Issues an encrypted OBS access token (`acquireEncryptedAccessToken`).
    pub fn issue_obs_token(&self) -> String {
        let mut inner = self.lock();
        inner.next += 1;
        let token = fixtures::obs_token(inner.next);
        inner.obs.insert(token.clone());
        token
    }

    /// `true` when `token` came from [`Self::issue_obs_token`].
    pub fn is_obs_token(&self, token: &str) -> bool {
        self.lock().obs.contains(token)
    }

    /// Records a `reportRefreshedAccessToken` of `access`; `false` (nothing recorded) when
    /// `access` is not a valid token.
    pub fn report(&self, access: &str) -> bool {
        let mut inner = self.lock();
        if inner.access.get(access) != Some(&TokenState::Valid) {
            return false;
        }
        inner.reported.push(access.to_owned());
        true
    }

    /// Every access token reported so far, in order.
    pub fn reported(&self) -> Vec<String> {
        self.lock().reported.clone()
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
