# Transport, identity and OBS

Everything in `line-protocol` that talks HTTP to LINE is a trait plus an in-process fake, so
`line-api` and `line-service` can be built and tested before the real HTTPS clients exist.
Code: `crates/line-protocol/src/{transport,identity,obs}` and their `fake` submodules; the
HTTPS transport is `transport/legy.rs`.

Research this page is based on:
[line-protocol.md §0.1](../prepare/line-protocol.md#01-path--protocol-table),
[§3](../prepare/line-protocol.md#3-http-transport),
[§7](../prepare/line-protocol.md#7-obs-object-storage-media-transport),
[§9.3](../prepare/line-protocol.md#93-concurrency-design-line-service-engine-inside-line-daemon);
[line-api.md §1](../prepare/line-api.md#1-client-identity) and
[§2](../prepare/line-api.md#2-hosts-and-service-endpoints).

## Endpoints

`line_protocol::endpoint::Endpoint` names the eight MVP Thrift endpoints (`/S4`, `/SYNC4`,
`/acct/lgn/sq/v1`, `/acct/lp/lgn/sq/v1`, `/EXT/auth/tokenrefresh/v1`, `/AS4`, `/RS4`, `/TSHOP4`), with
`path()`, `proto()` (all compact) and `from_path()`. The declared exception per endpoint is
part of the [Thrift contract](./thrift.md). Hosts: `LEGY_HOST` (`legy.line-apps.com`) with
failover to `LEGY_BACKUP_HOST` ([`LegyTransport`](#legytransport-https)); no `/enc`.

## `RpcTransport` (`line_protocol::transport`)

Byte level: the caller encodes the Thrift message, the transport moves it.

```rust
pub trait RpcTransport: Send + Sync {
    fn call(&self, request: RpcRequest)
        -> impl Future<Output = Result<RpcResponse, TransportError>> + Send;
}

pub struct RpcRequest {
    pub endpoint: Endpoint,                   // path; proto() = endpoint.proto()
    pub access: Option<Redacted<String>>,     // x-line-access: token, or QR session id
    pub body: Bytes,                          // encoded Thrift message
    pub long_poll: Option<Duration>,          // x-lst server hold (sent in ms)
}

pub struct RpcResponse {
    pub status: u16,                          // effective status (x-lc wins)
    pub body: Bytes,
    pub next_access: Option<Redacted<String>>, // x-line-next-access
}
```

It is implemented for `&T` and `Arc<T>` too. Builders: `RpcRequest::new(endpoint, body)`,
`with_access`, `with_long_poll`; `RpcResponse::ok(body)`, `with_status(code)`,
`with_next_access(token)`.

Invariants every implementation keeps:

- **Status wrapping.** Requests carry `x-lpv: 1`, so LEGY answers `200` and puts the real
  status in `x-lc`. `effective_status(http_status, x_lc)` is the one place that rule lives;
  an `x-lc` that is not a status code is `Unparsable`.
- **`Ok` for every answer.** A response LEGY answered is `Ok`, whatever its status, so the
  rotated token is never lost: any response on any path may carry `x-line-next-access`, and
  the caller stores it before it looks at the status. `RpcResponse::error_for_status()` then
  turns a non-200 into `TransportError::Status`. An error raised after the response head
  arrived (`Timeout`, `Unparsable`, `GatewayRejected`, `ResponseTooLarge`) carries that
  head's token; `TransportError::next_access()` returns it, and the caller stores it too.
- **Timeouts** come from the request (`RpcRequest::timeout()`): `x-lst` hold + 5 s
  (`LONG_POLL_GRACE`) for long-polls that send `x-lst`, 180 s (`SYNC_TIMEOUT`) for `/SYNC4`,
  which sends none, and 30 s (`RPC_TIMEOUT`) otherwise.
- **Body size limit.** A response body is at most `MAX_RESPONSE_BODY` (16 MiB) bytes.
  Implementations stop reading at the limit (or refuse a larger `content-length`) and return
  `ResponseTooLarge`; `FakeTransport` enforces the same limit on scripted and handler
  responses. The size is **[INFERENCE]**: no source gives one; it is far above any MVP reply
  and bounds what a broken or hostile peer can make the daemon buffer.
- **No retries, no token logic.** A request that may have reached a server is never sent
  again: callers (`line-api`, `line-service`) own retries, backoff and refresh on 119. The
  one exception is host failover in `LegyTransport`, for a connection that could not be
  established. Dropping the future cancels the call (§9.3: long-polls stop this way).
- **Never logged:** `x-line-access`, `x-line-next-access`, bodies. `Debug` of `RpcRequest` and
  `RpcResponse` is written by hand: it prints the endpoint or status, `body_len` and tokens as
  `<redacted>`, never body bytes (they carry message text, tokens and certificates). Error
  messages carry statuses only. On the OBS side the only body-carrying type, `ObsDownload`,
  prints its metadata only, and `TalkMeta` prints `<redacted>`.

Error classes (`TransportError`, `Clone + PartialEq`):

| Variant | When |
|---|---|
| `Status { status }` | non-200 effective status, from `error_for_status()`. `is_idle_long_poll()` is `410` (idle `/SYNC4`: poll again); `is_unauthorized()` is `400/401/403` (logged out) |
| `Timeout { after, next_access }` | no complete response within `timeout()` |
| `Connection(String)` | DNS, TCP, TLS or HTTP failure before a response head |
| `Unparsable { status, next_access }` | not a LEGY Thrift response: an HTML error page, a bad `x-lc`, a truncated body |
| `GatewayRejected { status, next_access }` | the gateway refused the request before a service saw it (the empty-body `404` from `server: legy`) |
| `ResponseTooLarge { limit, next_access }` | the body exceeded `MAX_RESPONSE_BODY` |

`next_access` is the `x-line-next-access` of the response head, `None` when the head never
arrived or carried none. Display messages carry statuses and limits only; `Debug` prints the
token as `<redacted>`.

Header names live in `transport::header` (lowercase): request headers, `x-line-next-access`,
`x-lc` and the OBS headers.

## `LegyTransport` (HTTPS)

`line_protocol::transport::LegyTransport` is the real `RpcTransport`: plain Thrift over TLS,
`POST https://<active host><endpoint path>`, with the headers `render_headers` gives for the
profile ([below](#identity-and-headers-line_protocolidentity)).

```rust
let transport = LegyTransport::builder(profile)   // IdentityProfile, checked with validate()
    .hosts(["legy.line-apps.com", "legy-backup.line-apps.com"]) // the default; host[:port]
    .trust_only(ca_pem)                            // tests: trust only mocked-server's CA
    .build()?;                                     // LegyBuildError
transport.active_host();                           // primary, or the host it failed over to
```

- **HTTP stack.** reqwest with native-tls, HTTP/1.1 only, one keep-alive pool for every
  call, as linejs and line-rs do for RPC
  ([§3.4](../prepare/line-protocol.md#34-http-version-and-connection-reuse)). The pool opens a
  new connection whenever every pooled one is busy, so a pending `/SYNC4` never holds up an
  RPC (§9.3: at least two connections per host). reqwest adds `accept-encoding` and
  decompresses ([§3.7](../prepare/line-protocol.md#37-compression)).
- **Deadline.** One deadline per call, `RpcRequest::timeout()` from the start, covers
  connecting, every host tried and reading the body. Opening a connection to one host is
  limited to `CONNECT_TIMEOUT` (10 s, **[INFERENCE]**: no reference gives a value).
- **Failover.** When the connection to the active host cannot be established (DNS, TCP or
  TLS failure, connect timeout), the call goes to the next host, which stays active for later
  calls; after the last host it wraps around to the primary. The request never reached a
  server, so this is not a retry. Every other failure is returned as it is. LINE's embedded
  conn-info says `failover_threshold: 3` **[UNVERIFIED]**
  ([line-protocol.md §0](../prepare/line-protocol.md#0-map-of-the-surface)); one failed
  connection is enough here.
- **Classification.** With `x-lpv: 1` LEGY's services answer `200` and the real status in
  `x-lc`; an unwrapped status comes from in front of them:

  | Response | Result |
  |---|---|
  | `x-lc` present | `Ok` with that status, or `Unparsable` when it is not a status code |
  | `200` without `x-lc` | `Ok(200)` |
  | empty-body `404` with `server: legy` | `GatewayRejected` |
  | any other empty-body status | `Ok` with that status (e.g. a bare `403` or `502`) |
  | any other status with a body (the 503 HTML page) | `Unparsable` |
  | body cut short (connection reset, broken encoding) | `Unparsable` with the HTTP status |

- **Secrets.** `x-line-access` is a sensitive header value, so the HTTP stack neither prints
  nor HPACK-indexes it. `Connection` messages are built from the error's causes without the
  URL; no header or body ever reaches a message or a log. `Debug` of the transport shows the
  device type and hosts only.

## Identity and headers (`line_protocol::identity`)

`IdentityProfile` is a config value (serde) stored with the credentials and reused for every
login. Only the values an official client update changes are fields; `systemName` and the
`user-agent` shape follow from the device type, so a profile cannot mix two clients' values.

| Field | Meaning |
|---|---|
| `device_type: DeviceType` | `DESKTOPWIN` (default), `IOSIPAD`, `ANDROIDSECONDARY` |
| `app_version` | `x-line-application`, `user-agent` |
| `system_version` | 4th field of `x-line-application` (and of `user-agent` on Windows) |
| `hostname` | login `systemName` shown on the phone (`/proc/sys/kernel/hostname`) |
| `model` | login `modelName` (`/sys/class/dmi/id/product_name`) |

Pinned values per device type (`IdentityProfile::desktop_win`, `ios_ipad`,
`android_secondary`, or `for_device(DeviceType, DeviceNames)`):

| Device type | `app_version` | `systemName` | `system_version` | `user-agent` | Source |
|---|---|---|---|---|---|
| `DESKTOPWIN` | `26.6.0.4004` | `WINDOWS` | `10.0.26100-11NT` | `DESKTOP:WINDOWS:<systemVersion>(<appVersion>)` | Profile C of [line-api.md §1.1.1](../prepare/line-api.md#111-which-desktopwin-version-to-send): newest LINE for Windows on 2026-12-03 and the values recorded from it |
| `IOSIPAD` | `26.19.0` | `iOS` | `18.0` | `Line/<appVersion>` | Version: LINE for iOS on 2026-12-03 ([§1.1](../prepare/line-api.md#11-device-types)); the rest are linejs values. **[UNVERIFIED]** against an official iPad |
| `ANDROIDSECONDARY` | `26.6.2` | `Android OS` | `16` | `Line/<appVersion>` | linejs values ([§1.1](../prepare/line-api.md#11-device-types)); no official Android version observed. **[UNVERIFIED]** |

The login names an official iPad or Android sub device sends are not researched; those
profiles send the machine's names **[UNVERIFIED]**. `scripts/bump-identity` bumps
`DESKTOPWIN_APP_VERSION`
([below](#keeping-the-pinned-version-current-scriptsbump-identity)). `DeviceType` has no
primary variants (and no `DESKTOPMAC`), so a config naming `ANDROID`, `IOS` or `DESKTOPMAC`
does not deserialize; `From<line_core::DeviceKind>` maps the user's setting.
`DeviceType::shares_pc_login_slot()` tells the UI to warn that the official PC session will
be logged out.

`with_override(&line_core::IdentityOverride)` replaces the fields the user's settings set
(`app_version`, `system_version`, `hostname`, `model`); the result is checked with
`validate()` like any profile.

`validate()` rejects a profile no official client would send, with `IdentityError`:

- `AppVersion`: not the device type's shape (four dot-separated numbers for `DESKTOPWIN`,
  three for the others), e.g. a Windows version on `IOSIPAD`;
- `SystemVersion`: not `10.0.<build>-<n>NT` for `DESKTOPWIN`, not one to three dot-separated
  numbers for the others;
- `InvalidField`: an empty `hostname`/`model` or one with a control character.

Not sourced, marked in the code: `GENERIC_DEVICE_NAME` (`PC`), used when the hostname or DMI
model is missing or a firmware placeholder (placeholder list after line-rs, MIT).

Header rendering is a pure function:

```rust
pub fn render_headers(profile: &IdentityProfile, access: Option<&Redacted<String>>,
                      kind: RequestKind) -> Vec<Header>;

pub enum RequestKind { Thrift { long_poll: Option<Duration> }, Obs { method: LogicalMethod } }
pub struct Header { pub name: &'static str, pub value: HeaderValue }
pub enum HeaderValue { Public(String), Secret(Redacted<String>) }
```

| Header | Thrift | OBS |
|---|---|---|
| `user-agent` | from the profile | same |
| `x-line-application` | `<DEVICE>\t<appVersion>\t<systemName>\t<systemVersion>` | same |
| `x-lal` | `ja_JP` | same |
| `x-lpv` | `1` | same |
| `x-lhm` | `POST` | `GET` or `POST` |
| `content-type`, `accept` | `application/x-thrift` | set by the OBS client |
| `x-lst` | hold in ms, long-polls only | — |
| `x-line-access` | when `access` is `Some`, as `HeaderValue::Secret` | same |

`Host` and `accept-encoding` are left to the HTTP client, so reqwest keeps transparent
decompression ([§3.7](../prepare/line-protocol.md#37-compression)).

Open: the recorded official Windows request
([line-api.md §1.1.1](../prepare/line-api.md#111-which-desktopwin-version-to-send), row B)
also shows `x-lap: 5` and no `accept` or `x-lhm`, while
[line-api.md §1.3](../prepare/line-api.md#13-request-headers-native-surface) lists `x-lap`
as a `/enc` header and `accept`/`x-lhm` as required. The rendering follows §1.3 until the
research settles which set the official client sends on plain `/S4`.

### Keeping the pinned version current: `scripts/bump-identity`

`scripts/bump-identity [--manifest FILE] [--date YYYY-MM-DD]` (dev shell; a maintainer
action, never the daemon) fetches LINE's public `update_info.json`, or reads a saved copy with
`--manifest`, and runs the `bump_identity` example. The example takes the highest
`infos[].version` of the x64 entries (`systemType` null or absent) for region `*`, `ja-jp` or
none ([line-api.md §1.1.1](../prepare/line-api.md#111-which-desktopwin-version-to-send)), and
when it is newer than `DESKTOPWIN_APP_VERSION` rewrites that constant and every LINE for
Windows version row with the date: line-api.md §1.1, §1.1.1 profile C and §10, and the
`DESKTOPWIN` row above. Each of those lines must appear exactly once with the old version, or
nothing is written. The script reads only the JSON and never downloads `LINE.zip` or
`lib.zip` (hard rule 1). Exit status: 0 bumped or already current, 2 error (including a
manifest whose newest version is older than the pinned one). The example's tests (`cargo
test -p line-protocol --example bump_identity`, part of `cargo test`) run it offline on a
synthetic manifest and on the current files, so a reworded row fails the check instead of
the next bump.

## OBS (`line_protocol::obs`)

```rust
pub trait ObsClient: Send + Sync {
    fn upload<S>(&self, access: Redacted<String>, params: UploadParams, body: S)
        -> impl Future<Output = Result<UploadResult, ObsError>> + Send
    where S: Stream<Item = io::Result<Bytes>> + Send + 'static;
    fn download(&self, access: Redacted<String>, request: DownloadRequest)
        -> impl Future<Output = Result<ObsDownload, ObsError>> + Send;
    fn object_info(&self, access: Redacted<String>, path: ObjectPath)
        -> impl Future<Output = Result<ObjectInfo, ObsError>> + Send;
}
```

- `ObjectPath { service, sid, oid }` is `/r/<service>/<sid>/<oid>`; `url_path(variant)` adds
  `preview`, `object_info.obs` or a size. Host: `OBS_HOST` (`obs.line-apps.com`).
- `UploadParams { target, media_type, name, content_type, len, cat, duration_ms, talk_meta }`.
  `UploadTarget::Send { reqseq, to }` is upload-and-send to `/r/talk/m/reqseq`;
  `UploadTarget::Object(path)` covers message-first uploads and E2EE `reqid-<uuid>`,
  `__ud-preview`, `__ud-hash` uploads. `x_obs_params()` renders the base64 JSON header
  (`ver` `2.0`, string values, linejs key order). `len` is the exact body length, sent as
  `Content-Length`.
- `UploadResult { oid, hash, created, gid }`: `x-obs-oid`, `x-obs-hash` (optional), `201`
  vs. `200` (deduplicated), and `x-line-message-gid` (optional): the group id OBS assigns to a
  grouped-image upload sent with `GID` `"0"`.
- `DownloadRequest { path, variant, talk_meta }`; `TalkMeta::for_e2ee_download(message_id)`
  builds the `X-Talk-Meta` an E2EE download needs, and
  `TalkMeta::for_grouped_image(gid, seq, total)` the one of each image of an album:
  `base64(JSON{"message": base64(TBinary Message {18: contentMetadata = {GID, GSEQ, GTOTAL}})})`
  ([line-protocol.md §7.5](../prepare/line-protocol.md#75-x-talk-meta-for-grouped-images)).
  `ObsDownload { content_type, len, body }` streams the body (`ByteStream`).
- `ObjectInfo` parses `object_info.obs`; every field is optional, `size` accepts a number or
  a string.
- `ObsError`: `Status` (`404` = missing or expired), `Timeout`, `Connection`, `Unparsable`,
  `Body` (the upload stream failed), `BodyLength`. No URL, token or body in any message.

Bodies are ciphertext for E2EE media; crypto stays in `line_protocol::e2ee`. Which token OBS
wants (plain access token first, encrypted OBS token on 401/403) is the caller's choice:
`line_api::ObsSession` makes it ([api.md](api.md#obssession-line_apiobs)).

### `HttpObsClient` (HTTPS)

```rust
let obs = HttpObsClient::builder(profile)          // IdentityProfile
    .host("127.0.0.1:8443")                        // default OBS_HOST
    .trust_only(ca_pem)                            // tests: the mocked-server CA
    .build()?;                                     // Err(ObsBuildError::{Identity, Host, Certificate, Client})
```

- reqwest with native-tls, HTTP/1.1, `CONNECT_TIMEOUT` per connection and an idle timeout of
  `OBS_READ_TIMEOUT` (30 s, **[INFERENCE]**) per read; no whole-request deadline, so large
  bodies are not cut off. A download's or `object_info.obs`'s response head must arrive within
  `RPC_TIMEOUT`.
- Headers: `render_headers(profile, access, RequestKind::Obs { method })` (POST for uploads, GET
  otherwise), secrets marked sensitive; uploads add `content-type`, `content-length`,
  `x-obs-params` and `x-talk-meta` when given; downloads add `x-talk-meta` when given.
- Every status is read through `effective_status` (`x-lpv: 1` wraps it in `x-lc`); `200` and
  `201` succeed, anything else is `Status` and the body is dropped unread.
- The upload body streams through a length check: a body longer than `len` fails as soon as it
  passes `len`, a shorter one at its end, so OBS never sees a complete wrong-length body. On a
  failed send the cause is, first match: the source stream's own error (`Body`), a length
  mismatch (`BodyLength`), a timeout (`Timeout`), else `Connection`.
- `x-obs-oid` is required (`Unparsable`); `object_info.obs` is read up to 64 KiB.
- Nothing is resent, and no URL, token or body is logged.

### CDN URLs (`line_protocol::obs::cdn`)

`Cdn::default()` builds the public, unauthenticated URLs of
[line-protocol.md §7.6](../prepare/line-protocol.md#76-download-previews-metadata-cdn-patterns);
`Cdn::with_base(base)` puts both under one base (tests).

| Method | URL |
|---|---|
| `profile_picture(picture_path, PictureSize::{Original, Small})` | `https://profile.line-scdn.net<picturePath>[/small]` |
| `sticker(id, hash, line_core::StickerImage::{Still, Animation, Popup})` | `https://stickershop.line-scdn.net/stickershop/v1/sticker/<id>/android/sticker[_animation\|_popup].png`; with a `STKHASH`, `…/stickershop/v2/sticker/<id>/<hash>/android/…` (the hash percent-encoded as one segment). `StickerKind::image()` picks the image from `STKOPT` |
| `sticon(product_id, sticon_id)` | `https://stickershop.line-scdn.net/sticonshop/v1/sticon/<product_id>/android/<sticon_id>.png` |
| `sticon_meta(product_id)` | `https://stickershop.line-scdn.net/sticonshop/v1/product/<product_id>/android/meta.json`: the emoji product's `orders`, its emoji ids in display order ([line-api.md §4.11](../prepare/line-api.md#411-sticker-and-emoji-packages-the-user-can-send-shopservice)) |

### `CdnClient`: fetching CDN objects

```rust
pub trait CdnClient: Send + Sync {
    fn get(&self, url: &str) -> impl Future<Output = Result<Bytes, ObsError>> + Send;
}
```

`get` fetches one `Cdn` URL whole. `HttpObsClient` implements it on the same reqwest client
(native-tls, the `trust_only` certificates, `CONNECT_TIMEOUT`, `OBS_READ_TIMEOUT`): a plain
`GET` with no LINE headers and no token, because the CDN hosts are public
([line-protocol.md §7.6](../prepare/line-protocol.md#76-download-previews-metadata-cdn-patterns)).
The response head must arrive within `RPC_TIMEOUT`; any `2xx` succeeds, every other status is
`ObsError::Status`, and the body is read up to 16 MiB (**[INFERENCE]**: stickers, emoji and
profile pictures are a few MiB at most), beyond which it is `Unparsable`. No URL appears in an
error. Sending no identity headers to the CDN is **[INFERENCE]**: no reference shows what the
official client sends there.

## Fakes

`transport::FakeTransport` routes calls to in-process async handlers by `Endpoint`:

```rust
let fake = FakeTransport::new();
fake.route(Endpoint::Talk, |request| async move { Ok(RpcResponse::ok(reply(request.body))) });
fake.script(Endpoint::Sync, Ok(RpcResponse::with_status(410)));
fake.script(Endpoint::Talk, Ok(RpcResponse::ok(body).with_next_access(token)));
fake.script(Endpoint::Talk, Err(TransportError::Timeout { after: RPC_TIMEOUT, next_access: None }));
let seen: Vec<RpcRequest> = fake.take_calls();
```

Per call: record the request, return the oldest scripted outcome for its endpoint, else run
the handler, else answer an empty `404`. Handlers are async, so a long-poll handler can wait
for the test to release an event.

The acceptance test `transport::fake::tests::noop_through_the_fake_transport` drives both
sides with the generated types: the client encodes `NoopArgs::encode_call()`, the handler
decodes it with `thrift::decode_call` and answers `NoopArgs::encode_reply` (a void reply with
a rotated token, or a `TalkException` 119 for an unknown token), and the client decodes it
with `NoopArgs::decode_reply`.

`obs::FakeObs` stores objects in memory by path (clones share them). Uploads to `reqseq` or
`reqid-…` get a synthetic OID; other uploads keep theirs, except that `<OID>__ud-preview` and
`<OID>__ud-hash` companions answer `<OID>`, as OBS does; identical re-uploads report
`created: false`. Downloads stream in 64 KiB chunks; missing objects are `404`. `insert` seeds
objects and `insert_url` CDN objects (`CdnClient::get` of a missing URL is `404`), `fail_next`
queues errors for the next operation of any kind, and `take_uploads` / `take_downloads` /
`take_cdn_requests` return what was received.
