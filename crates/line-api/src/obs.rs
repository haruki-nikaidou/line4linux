//! OBS media with the token fallback of issue #38: [`ObsSession`] calls an
//! [`ObsClient`] with the session's plain access token, and when OBS refuses it (`401`/`403`)
//! acquires an encrypted OBS token (`acquireEncryptedAccessToken(OBS_GENERAL)`) and replays the
//! request once with it.
//!
//! Research: docs/src/prepare/line-protocol.md §7.1 (OBS tokens). Contract:
//! docs/src/architecture/api.md ("ObsSession").

use std::io;
use std::sync::{Arc, Mutex, MutexGuard};

use async_trait::async_trait;
use bytes::Bytes;
use futures::Stream;
use line_core::Redacted;
use line_protocol::obs::{
    DownloadRequest, ObjectInfo, ObjectPath, ObsClient, ObsDownload, ObsError, UploadParams,
    UploadResult,
};

use crate::error::ApiError;

/// Where [`ObsSession`] gets its tokens.
#[async_trait]
pub trait ObsTokenSource: Send + Sync {
    /// The session's plain access token.
    async fn access_token(&self) -> Result<Redacted<String>, ApiError>;

    /// A new encrypted OBS token: `acquireEncryptedAccessToken(OBS_GENERAL)`, parsed with the
    /// rule of [`parse_obs_token`].
    async fn acquire_obs_token(&self) -> Result<Redacted<String>, ApiError>;
}

#[async_trait]
impl<S: ObsTokenSource + ?Sized> ObsTokenSource for &S {
    async fn access_token(&self) -> Result<Redacted<String>, ApiError> {
        (**self).access_token().await
    }

    async fn acquire_obs_token(&self) -> Result<Redacted<String>, ApiError> {
        (**self).acquire_obs_token().await
    }
}

#[async_trait]
impl<S: ObsTokenSource + ?Sized> ObsTokenSource for Arc<S> {
    async fn access_token(&self) -> Result<Redacted<String>, ApiError> {
        (**self).access_token().await
    }

    async fn acquire_obs_token(&self) -> Result<Redacted<String>, ApiError> {
        (**self).acquire_obs_token().await
    }
}

/// The token of an `acquireEncryptedAccessToken` result `"<ttlSec>\x1e<token>"`: the second
/// `\x1e`-separated part, cut at the first `\x1f` and trimmed. `None` when it is empty.
/// line-rs reads the same shape (`obs/token.rs` L50-L64,
/// <https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/src/obs/token.rs#L50-L64>).
pub(crate) fn parse_obs_token(raw: &str) -> Option<&str> {
    let token = raw.split('\u{1e}').nth(1)?;
    let token = token.split('\u{1f}').next()?.trim();
    (!token.is_empty()).then_some(token)
}

/// Why an [`ObsSession`] operation failed.
#[derive(Debug, thiserror::Error)]
pub enum MediaError {
    /// OBS refused or failed the request.
    #[error(transparent)]
    Obs(#[from] ObsError),
    /// No token could be had.
    #[error(transparent)]
    Api(#[from] ApiError),
}

/// OBS requests of one session with the token fallback.
///
/// Each operation uses the cached OBS token when there is one, else the plain access token.
/// On `401`/`403` it acquires an OBS token, caches it and replays the request once with it; a
/// second `401`/`403` clears the cache and is returned. At most one acquire and one replay per
/// operation, no other retries. A replayed upload-and-send keeps its `reqseq`: a refused
/// request did not take effect.
pub struct ObsSession<O, S> {
    obs: O,
    source: S,
    obs_token: Mutex<Option<Redacted<String>>>,
}

impl<O, S> std::fmt::Debug for ObsSession<O, S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ObsSession")
            .field("obs_token", &*self.cached())
            .finish_non_exhaustive()
    }
}

fn refused(error: &ObsError) -> bool {
    matches!(error, ObsError::Status { status: 401 | 403 })
}

impl<O, S> ObsSession<O, S> {
    /// A session over `obs`, with tokens from `source`.
    pub fn new(obs: O, source: S) -> Self {
        ObsSession {
            obs,
            source,
            obs_token: Mutex::new(None),
        }
    }

    fn cached(&self) -> MutexGuard<'_, Option<Redacted<String>>> {
        self.obs_token.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl<O: ObsClient, S: ObsTokenSource> ObsSession<O, S> {
    /// Runs `op` with the cached OBS token or the access token, and once more with a freshly
    /// acquired OBS token when the first attempt is refused.
    async fn with_fallback<R, F, Fut>(&self, op: F) -> Result<R, MediaError>
    where
        F: Fn(Redacted<String>) -> Fut,
        Fut: Future<Output = Result<R, ObsError>>,
    {
        let cached = self.cached().clone();
        let first = match cached {
            Some(token) => token,
            None => self.source.access_token().await?,
        };
        match op(first).await {
            Err(error) if refused(&error) => {}
            other => return Ok(other?),
        }
        let token = self.source.acquire_obs_token().await?;
        *self.cached() = Some(token.clone());
        match op(token).await {
            Err(error) if refused(&error) => {
                *self.cached() = None;
                Err(error.into())
            }
            other => Ok(other?),
        }
    }

    /// Uploads the body `body` opens; each attempt opens it anew.
    pub async fn upload<B, F>(
        &self,
        params: UploadParams,
        body: F,
    ) -> Result<UploadResult, MediaError>
    where
        F: Fn() -> B + Send + Sync,
        B: Stream<Item = io::Result<Bytes>> + Send + 'static,
    {
        self.with_fallback(|token| self.obs.upload(token, params.clone(), body()))
            .await
    }

    /// Downloads an object.
    pub async fn download(&self, request: DownloadRequest) -> Result<ObsDownload, MediaError> {
        self.with_fallback(|token| self.obs.download(token, request.clone()))
            .await
    }

    /// Reads an object's `object_info.obs`.
    pub async fn object_info(&self, path: ObjectPath) -> Result<ObjectInfo, MediaError> {
        self.with_fallback(|token| self.obs.object_info(token, path.clone()))
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn obs_tokens_are_the_second_record() {
        assert_eq!(parse_obs_token("3600\u{1e}tok"), Some("tok"));
        assert_eq!(parse_obs_token("\u{1e}tok\u{1f}x"), Some("tok"));
        assert_eq!(parse_obs_token("3600\u{1e} tok \u{1e}rest"), Some("tok"));
        assert_eq!(parse_obs_token("tok"), None);
        assert_eq!(parse_obs_token("3600\u{1e}\u{1f}x"), None);
    }
}
