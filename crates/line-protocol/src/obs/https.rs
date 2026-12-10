//! The HTTPS [`ObsClient`]: OBS media over TLS with the official client's headers
//! (docs/src/prepare/line-protocol.md §7; contract: docs/src/architecture/transport.md).
//!
//! - reqwest with native-tls, HTTP/1.1 only, like [`crate::transport::LegyTransport`].
//! - Requests send `x-lpv: 1`, so every status is read through [`effective_status`].
//! - Uploads stream with an exact `content-length`; downloads stream to the caller. No
//!   whole-request deadline: a large body would outlast it. A read that stalls for
//!   [`OBS_READ_TIMEOUT`] fails instead.
//! - Nothing is resent here: which token to use, and whether to retry with another one, is the
//!   caller's choice.

use std::fmt;
use std::io;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::{Context, Poll, ready};
use std::time::Duration;

use bytes::{Bytes, BytesMut};
use futures::{Stream, StreamExt};
use line_core::Redacted;
use reqwest::header::{CONTENT_LENGTH, HeaderMap, HeaderName, HeaderValue};
use reqwest::{Body, Certificate, Client};
use tokio::time::timeout;

use super::cdn::CdnClient;
use super::{
    DownloadRequest, OBS_HOST, ObjectInfo, ObjectPath, ObsClient, ObsDownload, ObsError, TalkMeta,
    UploadParams, UploadResult,
};
use crate::identity::{IdentityError, IdentityProfile, LogicalMethod, RequestKind, render_headers};
use crate::transport::legy::{CONNECT_TIMEOUT, describe, header_map, is_authority};
use crate::transport::{RPC_TIMEOUT, effective_status, header};

/// Longest wait for the next chunk of a request or response body. **[INFERENCE]**: no
/// reference gives a value; an idle timeout per read, because large bodies rule out a
/// whole-request deadline.
pub const OBS_READ_TIMEOUT: Duration = Duration::from_secs(30);

/// Largest `object_info.obs` body read, in bytes. **[INFERENCE]**: the JSON is a few hundred
/// bytes; the cap bounds what a broken peer can make the client buffer.
const MAX_OBJECT_INFO: usize = 64 * 1024;

/// Largest CDN body read, in bytes. **[INFERENCE]**: stickers, emoji and profile pictures are
/// images of at most a few MiB; the cap bounds what a broken peer can make the client buffer.
const MAX_CDN_BODY: usize = 16 * 1024 * 1024;

/// [`ObsClient`] over HTTPS.
///
/// Uploads are `POST https://<host>/r/<service>/<sid>/<oid>`; downloads and `object_info.obs`
/// are `GET`s of the same paths. Cheap to share behind an `Arc`.
pub struct HttpObsClient {
    client: Client,
    profile: IdentityProfile,
    host: String,
}

impl fmt::Debug for HttpObsClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpObsClient")
            .field("device_type", &self.profile.device_type)
            .field("host", &self.host)
            .finish_non_exhaustive()
    }
}

/// Configures an [`HttpObsClient`]. Get one from [`HttpObsClient::builder`].
#[derive(Debug)]
pub struct HttpObsClientBuilder {
    profile: IdentityProfile,
    host: String,
    trust_only: Option<Vec<u8>>,
}

/// Why an [`HttpObsClient`] could not be built. Messages carry no secrets.
#[derive(Debug, thiserror::Error)]
pub enum ObsBuildError {
    /// The identity profile is not one an official client sends.
    #[error("identity profile: {0}")]
    Identity(#[from] IdentityError),
    /// The host is not a bare `host[:port]` authority.
    #[error("not a host[:port]: {0:?}")]
    Host(String),
    /// The trusted certificate is not valid PEM.
    #[error("trusted certificate is not a valid PEM certificate")]
    Certificate,
    /// reqwest refused the client configuration.
    #[error("HTTP client: {0}")]
    Client(String),
}

impl HttpObsClientBuilder {
    /// Host to call, as `host[:port]`. Default: [`OBS_HOST`].
    pub fn host(mut self, host: impl Into<String>) -> Self {
        self.host = host.into();
        self
    }

    /// Trusts only the certificate(s) in `pem` instead of the system roots: for
    /// `mocked-server` and its generated test CA.
    pub fn trust_only(mut self, pem: impl Into<Vec<u8>>) -> Self {
        self.trust_only = Some(pem.into());
        self
    }

    /// Checks the profile and the host and builds the HTTP client.
    pub fn build(self) -> Result<HttpObsClient, ObsBuildError> {
        self.profile.validate()?;
        if !is_authority(&self.host) {
            return Err(ObsBuildError::Host(self.host));
        }
        let mut builder = Client::builder()
            .tls_backend_native()
            .http1_only()
            .connect_timeout(CONNECT_TIMEOUT)
            .read_timeout(OBS_READ_TIMEOUT);
        if let Some(pem) = &self.trust_only {
            let certs =
                Certificate::from_pem_bundle(pem).map_err(|_| ObsBuildError::Certificate)?;
            if certs.is_empty() {
                return Err(ObsBuildError::Certificate);
            }
            builder = builder.tls_certs_only(certs);
        }
        let client = builder
            .build()
            .map_err(|err| ObsBuildError::Client(describe(&err)))?;
        Ok(HttpObsClient {
            client,
            profile: self.profile,
            host: self.host,
        })
    }
}

impl HttpObsClient {
    /// A builder for `profile` with [`OBS_HOST`] and the system trust roots.
    pub fn builder(profile: IdentityProfile) -> HttpObsClientBuilder {
        HttpObsClientBuilder {
            profile,
            host: OBS_HOST.to_owned(),
            trust_only: None,
        }
    }

    fn url(&self, path: &ObjectPath, variant: Option<&str>) -> String {
        format!("https://{}{}", self.host, path.url_path(variant))
    }

    /// The identity headers of one OBS request, tokens marked sensitive.
    fn headers(
        &self,
        access: &Redacted<String>,
        method: LogicalMethod,
    ) -> Result<HeaderMap, ObsError> {
        header_map(render_headers(
            &self.profile,
            Some(access),
            RequestKind::Obs { method },
        ))
        .map_err(invalid_header)
    }

    /// Sends a `GET` and waits for a successful response head, at most [`RPC_TIMEOUT`].
    async fn get(
        &self,
        access: &Redacted<String>,
        path: &ObjectPath,
        variant: Option<&str>,
        talk_meta: Option<&TalkMeta>,
    ) -> Result<reqwest::Response, ObsError> {
        let mut headers = self.headers(access, LogicalMethod::Get)?;
        if let Some(meta) = talk_meta {
            insert(&mut headers, header::X_TALK_META, meta.as_str())?;
        }
        let send = self
            .client
            .get(self.url(path, variant))
            .headers(headers)
            .send();
        let response = timeout(RPC_TIMEOUT, send)
            .await
            .map_err(|_| ObsError::Timeout)?
            .map_err(request_error)?;
        check_status(&response)?;
        Ok(response)
    }
}

impl ObsClient for HttpObsClient {
    async fn upload<S>(
        &self,
        access: Redacted<String>,
        params: UploadParams,
        body: S,
    ) -> Result<UploadResult, ObsError>
    where
        S: Stream<Item = io::Result<Bytes>> + Send + 'static,
    {
        let path = params.target.path();
        let mut headers = self.headers(&access, LogicalMethod::Post)?;
        insert(&mut headers, header::CONTENT_TYPE, &params.content_type)?;
        headers.insert(CONTENT_LENGTH, HeaderValue::from(params.len));
        insert(&mut headers, header::X_OBS_PARAMS, &params.x_obs_params())?;
        if let Some(meta) = &params.talk_meta {
            insert(&mut headers, header::X_TALK_META, meta.as_str())?;
        }
        let state = Arc::new(Mutex::new(BodyState::default()));
        let checked = LengthChecked {
            inner: Box::pin(body),
            declared: params.len,
            state: state.clone(),
            done: false,
        };
        let sent = self
            .client
            .post(self.url(&path, None))
            .headers(headers)
            .body(Body::wrap_stream(checked))
            .send()
            .await;
        let response = match sent {
            Ok(response) => response,
            Err(err) => {
                let mut state = lock(&state);
                return Err(if let Some(source) = state.source.take() {
                    ObsError::Body(source)
                } else if state.length_mismatch {
                    ObsError::BodyLength {
                        declared: params.len,
                        actual: state.sent,
                    }
                } else {
                    request_error(err)
                });
            }
        };
        let status = check_status(&response)?;
        let oid = text(&response, header::X_OBS_OID)
            .ok_or_else(|| ObsError::Unparsable("x-obs-oid missing".to_owned()))?;
        Ok(UploadResult {
            oid,
            hash: text(&response, header::X_OBS_HASH),
            gid: text(&response, header::X_LINE_MESSAGE_GID),
            created: status == 201,
        })
    }

    async fn download(
        &self,
        access: Redacted<String>,
        request: DownloadRequest,
    ) -> Result<ObsDownload, ObsError> {
        let response = self
            .get(
                &access,
                &request.path,
                request.variant.as_deref(),
                request.talk_meta.as_ref(),
            )
            .await?;
        let content_type = text(&response, reqwest::header::CONTENT_TYPE.as_str());
        let len = response.content_length();
        let body = response
            .bytes_stream()
            .map(|chunk| chunk.map_err(request_error));
        Ok(ObsDownload {
            content_type,
            len,
            body: Box::pin(body),
        })
    }

    async fn object_info(
        &self,
        access: Redacted<String>,
        path: ObjectPath,
    ) -> Result<ObjectInfo, ObsError> {
        let response = self
            .get(&access, &path, Some("object_info.obs"), None)
            .await?;
        let body = read_capped(response, MAX_OBJECT_INFO, "object_info.obs").await?;
        serde_json::from_slice(&body).map_err(|_| {
            ObsError::Unparsable("object_info.obs is not the expected JSON".to_owned())
        })
    }
}

impl CdnClient for HttpObsClient {
    /// A plain `GET` on the same client (TLS trust, timeouts) without LINE headers: the CDN
    /// hosts are public (docs/src/prepare/line-protocol.md §7.6).
    async fn get(&self, url: &str) -> Result<Bytes, ObsError> {
        let response = timeout(RPC_TIMEOUT, self.client.get(url).send())
            .await
            .map_err(|_| ObsError::Timeout)?
            .map_err(request_error)?;
        let status = response.status();
        if !status.is_success() {
            return Err(ObsError::Status {
                status: status.as_u16(),
            });
        }
        read_capped(response, MAX_CDN_BODY, "CDN body").await
    }
}

/// The whole body of `response`, failing as `Unparsable` once it passes `max` bytes.
async fn read_capped(
    mut response: reqwest::Response,
    max: usize,
    what: &str,
) -> Result<Bytes, ObsError> {
    let too_large = || ObsError::Unparsable(format!("{what} too large"));
    if response
        .content_length()
        .is_some_and(|len| len > max as u64)
    {
        return Err(too_large());
    }
    let mut body = BytesMut::new();
    while let Some(chunk) = response.chunk().await.map_err(request_error)? {
        if body.len() + chunk.len() > max {
            return Err(too_large());
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body.freeze())
}

fn invalid_header(name: &'static str) -> ObsError {
    // The name is a constant; the value (possibly a token) is never printed.
    ObsError::Connection(format!("{name} is not a valid header value"))
}

fn insert(headers: &mut HeaderMap, name: &'static str, value: &str) -> Result<(), ObsError> {
    let value = HeaderValue::from_str(value).map_err(|_| invalid_header(name))?;
    headers.insert(HeaderName::from_static(name), value);
    Ok(())
}

/// A failed request or body read, without its URL.
fn request_error(err: reqwest::Error) -> ObsError {
    if err.is_timeout() {
        ObsError::Timeout
    } else {
        ObsError::Connection(describe(&err))
    }
}

/// The effective status of a response, `Ok` for `200` and `201`. Other statuses drop the
/// body unread: OBS error bodies can embed signed URLs.
fn check_status(response: &reqwest::Response) -> Result<u16, ObsError> {
    let unparsable = || ObsError::Unparsable("x-lc is not a status".to_owned());
    let x_lc = match response.headers().get(header::X_LC) {
        Some(value) => Some(value.to_str().map_err(|_| unparsable())?),
        None => None,
    };
    match effective_status(response.status().as_u16(), x_lc).map_err(|_| unparsable())? {
        status @ (200 | 201) => Ok(status),
        status => Err(ObsError::Status { status }),
    }
}

/// A non-empty response header as text.
fn text(response: &reqwest::Response, name: &str) -> Option<String> {
    response
        .headers()
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

/// What the upload body stream did, read after a failed send to name the cause.
#[derive(Default)]
struct BodyState {
    /// Bytes the source produced.
    sent: u64,
    /// The source's own error; the HTTP stack gets a generic one.
    source: Option<io::Error>,
    /// The source produced more or fewer bytes than declared.
    length_mismatch: bool,
}

fn lock(state: &Mutex<BodyState>) -> MutexGuard<'_, BodyState> {
    state.lock().unwrap_or_else(|e| e.into_inner())
}

/// Passes the upload body through, failing as soon as it is longer than declared, or at its
/// end when it is shorter, so a wrong `content-length` never reaches OBS as a complete body.
struct LengthChecked<S> {
    inner: Pin<Box<S>>,
    declared: u64,
    state: Arc<Mutex<BodyState>>,
    done: bool,
}

impl<S: Stream<Item = io::Result<Bytes>>> Stream for LengthChecked<S> {
    type Item = io::Result<Bytes>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = &mut *self;
        if this.done {
            return Poll::Ready(None);
        }
        let item = ready!(this.inner.as_mut().poll_next(cx));
        let mut state = lock(&this.state);
        let failure = match item {
            Some(Ok(chunk)) => {
                state.sent += chunk.len() as u64;
                if state.sent <= this.declared {
                    return Poll::Ready(Some(Ok(chunk)));
                }
                state.length_mismatch = true;
                "upload body longer than declared"
            }
            Some(Err(err)) => {
                state.source = Some(err);
                "upload body stream failed"
            }
            None if state.sent < this.declared => {
                state.length_mismatch = true;
                "upload body shorter than declared"
            }
            None => {
                this.done = true;
                return Poll::Ready(None);
            }
        };
        drop(state);
        this.done = true;
        Poll::Ready(Some(Err(io::Error::other(failure))))
    }
}
