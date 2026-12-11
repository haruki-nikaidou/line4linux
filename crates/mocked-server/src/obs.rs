//! A fake OBS (docs/src/prepare/line-protocol.md §7) and the public CDN (§7.6), served on the
//! same listener as the fake LEGY through prefix routes: [`MockServerBuilder::obs`] and
//! [`MockServerBuilder::cdn`].

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use aws_lc_rs::digest::{SHA256, digest};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use bytes::Bytes;
use hyper::header::{CONTENT_TYPE, HeaderName, HeaderValue};
use hyper::{Method, StatusCode};
use line_protocol::idl::Message;
use line_protocol::thrift::{Proto, decode_value};

use crate::fixtures;
use crate::headers::HeaderRules;
use crate::route::{MockRequest, MockResponse, PlainRoute};
use crate::server::MockServerBuilder;
use crate::tokens::TokenState;

/// Sids of E2EE media: downloads need `x-talk-meta`.
const E2EE_SIDS: [&str; 4] = ["emi", "emv", "ema", "emf"];

/// One upload as OBS received it.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredUpload {
    /// The path the body was stored under (`/r/<svc>/<sid>/<oid>`).
    pub path: String,
    /// The decoded `x-obs-params`.
    pub params_json: serde_json::Value,
    /// The `x-talk-meta` header, when sent.
    pub talk_meta: Option<String>,
}

#[derive(Debug, Clone)]
struct Object {
    content_type: String,
    data: Bytes,
    hash: String,
    name: Option<String>,
    media_type: Option<String>,
    expired: bool,
}

#[derive(Debug, Default)]
struct ObsState {
    objects: HashMap<String, Object>,
    uploads: Vec<StoredUpload>,
    require_obs_token: bool,
    next: u64,
}

/// Objects of the fake OBS. Cloning shares the state.
#[derive(Debug, Clone, Default)]
pub struct ObsStore {
    inner: Arc<Mutex<ObsState>>,
}

fn sha256_hex(data: &[u8]) -> String {
    digest(&SHA256, data)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// `/r/<svc>/<sid>/<oid>` split into its three parts.
fn split_object(path: &str) -> Option<(&str, &str, &str)> {
    let mut parts = path.strip_prefix("/r/")?.splitn(3, '/');
    let svc = parts.next().filter(|s| !s.is_empty())?;
    let sid = parts.next().filter(|s| !s.is_empty())?;
    let oid = parts.next().filter(|s| !s.is_empty())?;
    Some((svc, sid, oid))
}

impl ObsStore {
    /// An empty store.
    pub fn new() -> ObsStore {
        ObsStore::default()
    }

    fn lock(&self) -> MutexGuard<'_, ObsState> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Stores `data` at request path `path` (e.g. `/r/talk/m/<id>` or `…/preview`).
    pub fn insert(&self, path: &str, content_type: &str, data: Bytes) {
        let hash = sha256_hex(&data);
        self.lock().objects.insert(
            path.to_owned(),
            Object {
                content_type: content_type.to_owned(),
                data,
                hash,
                name: None,
                media_type: None,
                expired: false,
            },
        );
    }

    /// The bytes stored at `path`, expired or not.
    pub fn object(&self, path: &str) -> Option<Bytes> {
        self.lock().objects.get(path).map(|o| o.data.clone())
    }

    /// Makes `path` answer `404`, as past `FILE_EXPIRE_TIMESTAMP`.
    pub fn expire(&self, path: &str) {
        if let Some(object) = self.lock().objects.get_mut(path) {
            object.expired = true;
        }
    }

    /// Accepts only encrypted OBS tokens
    /// ([`TokenStore::issue_obs_token`](crate::TokenStore::issue_obs_token)) from now on; the
    /// plain access token gets `403`.
    pub fn require_obs_token(&self) {
        self.lock().require_obs_token = true;
    }

    /// Every successful upload, in order.
    pub fn uploads(&self) -> Vec<StoredUpload> {
        self.lock().uploads.clone()
    }

    /// `None` when the request's token is accepted, else the status to answer.
    fn refuse(&self, request: &MockRequest) -> Option<StatusCode> {
        let token = request.access_token();
        if self.lock().require_obs_token {
            return (!token.is_some_and(|t| request.tokens().is_obs_token(t)))
                .then_some(StatusCode::FORBIDDEN);
        }
        match token.and_then(|t| request.tokens().state(t)) {
            Some(TokenState::Valid) => None,
            Some(TokenState::Expired) => Some(StatusCode::UNAUTHORIZED),
            None => Some(StatusCode::FORBIDDEN),
        }
    }

    fn upload(&self, request: &MockRequest) -> MockResponse {
        let Some((svc, sid, oid)) = split_object(&request.path) else {
            return MockResponse::empty(StatusCode::NOT_FOUND);
        };
        let Some(params) = request
            .header("x-obs-params")
            .and_then(|v| STANDARD.decode(v).ok())
            .and_then(|json| serde_json::from_slice::<serde_json::Value>(&json).ok())
            .filter(|json| json["ver"] == "2.0")
        else {
            return MockResponse::empty(StatusCode::BAD_REQUEST);
        };
        let talk_meta = request.header("x-talk-meta").map(str::to_owned);
        let mut state = self.lock();

        let companion = ["__ud-preview", "__ud-hash"]
            .iter()
            .find_map(|suffix| oid.strip_suffix(suffix));
        let (path, answered_oid) = if oid == "reqseq" || oid.starts_with("reqid-") {
            state.next += 1;
            let new = fixtures::obs_object_id(state.next);
            (format!("/r/{svc}/{sid}/{new}"), new)
        } else if let Some(base) = companion {
            if !state
                .objects
                .contains_key(&format!("/r/{svc}/{sid}/{base}"))
            {
                return MockResponse::empty(StatusCode::NOT_FOUND);
            }
            (request.path.clone(), base.to_owned())
        } else {
            (request.path.clone(), oid.to_owned())
        };

        let hash = sha256_hex(&request.body);
        let created = state
            .objects
            .get(&path)
            .is_none_or(|old| old.data != request.body);
        state.objects.insert(
            path.clone(),
            Object {
                content_type: request
                    .header("content-type")
                    .unwrap_or("application/octet-stream")
                    .to_owned(),
                data: request.body.clone(),
                hash: hash.clone(),
                name: params["name"].as_str().map(str::to_owned),
                media_type: params["type"].as_str().map(str::to_owned),
                expired: false,
            },
        );
        let gid = talk_meta.as_deref().is_some_and(starts_group).then(|| {
            state.next += 1;
            fixtures::obs_object_id(state.next)
        });
        state.uploads.push(StoredUpload {
            path,
            params_json: params,
            talk_meta,
        });
        drop(state);

        let status = if created {
            StatusCode::CREATED
        } else {
            StatusCode::OK
        };
        let mut response = MockResponse::empty(status)
            .header(header("x-obs-oid"), text(&answered_oid))
            .header(header("x-obs-hash"), text(&hash));
        if let Some(gid) = gid {
            response = response.header(header("x-line-message-gid"), text(&gid));
        }
        response
    }

    fn download(&self, request: &MockRequest) -> MockResponse {
        let info = request.path.strip_suffix("/object_info.obs");
        let path = info.unwrap_or(&request.path);
        let Some((svc, sid, oid)) = split_object(path) else {
            return MockResponse::empty(StatusCode::NOT_FOUND);
        };
        if info.is_none() && E2EE_SIDS.contains(&sid) && request.header("x-talk-meta").is_none() {
            return MockResponse::empty(StatusCode::BAD_REQUEST);
        }
        let state = self.lock();
        let Some(object) = state.objects.get(path).filter(|o| !o.expired) else {
            return MockResponse::empty(StatusCode::NOT_FOUND);
        };
        if info.is_some() {
            return MockResponse::json(&serde_json::json!({
                "name": object.name,
                "mime": object.content_type,
                "type": object.media_type,
                "hash": object.hash,
                "size": object.data.len(),
                "svc": svc,
                "sid": sid,
                "oid": oid,
            }));
        }
        MockResponse::empty(StatusCode::OK)
            .header(CONTENT_TYPE, text(&object.content_type))
            .with_body(object.data.clone())
    }
}

/// `true` when `x-talk-meta` is grouped-image metadata with `GID` `"0"` (§7.5).
fn starts_group(talk_meta: &str) -> bool {
    let message = STANDARD
        .decode(talk_meta)
        .ok()
        .and_then(|json| serde_json::from_slice::<serde_json::Value>(&json).ok())
        .and_then(|json| json["message"].as_str().map(str::to_owned))
        .and_then(|b64| STANDARD.decode(b64).ok())
        .and_then(|bytes| decode_value::<Message>(Proto::Binary, &bytes).ok());
    message
        .and_then(|m| m.content_metadata)
        .is_some_and(|meta| meta.get("GID").map(String::as_str) == Some("0"))
}

fn header(name: &'static str) -> HeaderName {
    HeaderName::from_static(name)
}

fn text(value: &str) -> HeaderValue {
    HeaderValue::from_str(value).unwrap_or_else(|_| HeaderValue::from_static("invalid"))
}

/// The CDN answer for `path`: [`fixtures::cdn_image`] for the sticker, emoji and profile
/// picture layouts of §7.6, the `meta.json` of an owned emoji product
/// ([`fixtures::sticon_orders`]), `404` for anything else.
fn cdn(path: &str) -> MockResponse {
    if let Some(rest) = path.strip_prefix("/sticonshop/v1/product/") {
        let orders = rest
            .strip_suffix("/android/meta.json")
            .and_then(|id| Some((id, fixtures::sticon_orders(id)?)));
        return match orders {
            Some((id, orders)) => MockResponse::json(&serde_json::json!({
                "productId": id,
                "orders": orders,
            })),
            None => MockResponse::empty(StatusCode::NOT_FOUND),
        };
    }
    let sticker_file = |file: &str| {
        matches!(
            file,
            "sticker.png" | "sticker_animation.png" | "sticker_popup.png"
        )
    };
    let v1 = path
        .strip_prefix("/stickershop/v1/sticker/")
        .and_then(|rest| rest.split_once("/android/"))
        .is_some_and(|(id, file)| !id.is_empty() && sticker_file(file));
    let v2 = path
        .strip_prefix("/stickershop/v2/sticker/")
        .and_then(|rest| rest.split_once("/android/"))
        .and_then(|(id_hash, file)| Some((id_hash.split_once('/')?, file)))
        .is_some_and(|((id, hash), file)| {
            !id.is_empty() && !hash.is_empty() && !hash.contains('/') && sticker_file(file)
        });
    let sticker = v1 || v2;
    let sticon = path
        .strip_prefix("/sticonshop/v1/sticon/")
        .and_then(|rest| rest.split_once("/android/"))
        .is_some_and(|(product, file)| {
            !product.is_empty() && file.strip_suffix(".png").is_some_and(|id| !id.is_empty())
        });
    let picture = path.strip_prefix("/0h").is_some_and(|rest| {
        let hash = rest.strip_suffix("/small").unwrap_or(rest);
        !hash.is_empty() && hash.bytes().all(|b| b.is_ascii_hexdigit())
    });
    if sticker || sticon || picture {
        MockResponse::bytes("image/png", fixtures::cdn_image(path))
    } else {
        MockResponse::empty(StatusCode::NOT_FOUND)
    }
}

impl MockServerBuilder {
    /// Serves `store` as OBS: `POST` and `GET` under `/r/`, needing `x-line-application` and
    /// an accepted token (`401` for an expired access token, `403` otherwise).
    ///
    /// - Upload: `x-obs-params` must be base64 JSON with `ver` `2.0` (else `400`). An oid of
    ///   `reqseq` or `reqid-…` gets a new object id; `<OID>__ud-preview` / `<OID>__ud-hash`
    ///   need `<OID>` and answer it as `x-obs-oid`. New or changed content answers `201`,
    ///   identical content `200`, with `x-obs-oid` and `x-obs-hash` (hex SHA-256). Grouped-image
    ///   metadata with `GID` `"0"` also gets `x-line-message-gid`.
    /// - Download: the object at the path (a variant is its own path), or the `object_info.obs`
    ///   JSON of the object; `404` when missing or [expired](ObsStore::expire); `400` for an
    ///   E2EE sid (`emi`, `emv`, `ema`, `emf`) without `x-talk-meta`.
    pub fn obs(self, store: &ObsStore) -> MockServerBuilder {
        let (up, down) = (store.clone(), store.clone());
        self.prefix_route(
            Method::POST,
            "/r/",
            PlainRoute::new(move |request: MockRequest| {
                let response = match up.refuse(&request) {
                    Some(status) => MockResponse::empty(status),
                    None => up.upload(&request),
                };
                std::future::ready(response)
            })
            .headers(HeaderRules::APPLICATION),
        )
        .prefix_route(
            Method::GET,
            "/r/",
            PlainRoute::new(move |request: MockRequest| {
                let response = match down.refuse(&request) {
                    Some(status) => MockResponse::empty(status),
                    None => down.download(&request),
                };
                std::future::ready(response)
            })
            .headers(HeaderRules::APPLICATION),
        )
    }

    /// Serves the public CDN layouts of §7.6 without authentication: sticker images under
    /// `/stickershop/v1/sticker/` and, with a package hash, `/stickershop/v2/sticker/`, emoji
    /// under `/sticonshop/v1/sticon/` and profile pictures under `/0h…` (with an optional
    /// `/small`), each [`fixtures::cdn_image`] of its path; and the emoji products' `meta.json`
    /// under `/sticonshop/v1/product/<id>/android/meta.json` ([`fixtures::sticon_orders`]).
    pub fn cdn(self) -> MockServerBuilder {
        let route =
            || PlainRoute::new(|request: MockRequest| std::future::ready(cdn(&request.path)));
        self.prefix_route(Method::GET, "/stickershop/v1/sticker/", route())
            .prefix_route(Method::GET, "/stickershop/v2/sticker/", route())
            .prefix_route(Method::GET, "/sticonshop/v1/sticon/", route())
            .prefix_route(Method::GET, "/sticonshop/v1/product/", route())
            .prefix_route(Method::GET, "/0h", route())
    }
}
