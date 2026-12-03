# Chrome gateway surface (`CHROMEOS`)

> [!WARNING]
> **LINE for Chrome is being discontinued on 2027-01-26 (Tue).** LY Corporation
> announced on 2026-11-24 that it will stop providing LINE for Chrome and LINE
> for Whale on that date
> ([LINE Help 200001456, updated 2026-11-24](https://help.line.me/line/smartphone/sp?contentId=200001456&lang=ja);
> [ケータイ Watch, 2026-11-24](https://k-tai.watch.impress.co.jp/docs/news/2158838.html)).
> The end of support was originally planned for 2025-09-22 and had been
> postponed to the first half of 2026. For continued use as a sub device,
> LINE now points to Android smartphones, PC (Windows/Mac) and tablets
> (iPad/Android tablet) only.
>
> **Treat the `CHROMEOS` surface as historical and reference-only. It is not a
> viable target for line4linux-rs.** This page is kept because most of what it
> documents also applies to the Native Thrift surface:
> - shared Thrift semantics (struct and field names, enums, i64 handling, TalkException codes, OpTypes);
> - login flows (SecondaryQrCodeLogin, PIN, certificate, LSON/LSOFF, token V3 refresh);
> - the E2EE recipes (§5);
> - OBS media details (§6).
>
> **[INFERENCE]** After that date the gateway (`line-chrome-gw.line-apps.com`)
> will presumably be shut down or reject the `CHROMEOS` client.

This page covers the **Chrome gateway surface**: the JSON-over-HTTPS API at
`line-chrome-gw.line-apps.com` that the official LINE Chrome extension uses.
It explains the wire format, the mandatory `X-Hmac` signature (computed by
LINE's proprietary `ltsm.wasm`), login, receiving events over SSE, Letter
Sealing (E2EE) and media on this surface. It ends with a side-by-side
comparison against the **Native Thrift surface** and a recommendation on
which one line4linux-rs should speak.

Related pages: [prior-art.md](prior-art.md) (project survey),
[line-protocol.md](line-protocol.md) (Thrift and LEGY on the native surface),
[line-api.md](line-api.md) (RPC catalogue), [e2ee.md](e2ee.md)
(Letter Sealing algorithms), [linux-platform.md](linux-platform.md)
(keyring, daemon), [webview.md](webview.md) (embedding a browser).

> **Status / confidence (observed 2026-12-03).**
> - Current extension: **LINE 3.7.2**, id `ophjlpahpchlmihnnnihgmmeilfjmjjc`,
>   updated **2026-02-25** ([Chrome Web Store](https://chromewebstore.google.com/detail/line/ophjlpahpchlmihnnnihgmmeilfjmjjc)).
>   No newer build has shipped in the nine months since then.
> - Prior art used: OkLine 2.9.2 (2026-09-13, live-verified against 3.7.2),
>   beeper/line @ `6ea0619` (2026-12-02, ExtensionVersion 3.7.2), the
>   2manslkh/line-api snapshot (2026-02-27, built against 3.7.1; cited only,
>   never copied), and a Chrome net-export report from 2026-03-16 (clins1994 gist).
> - Everything below comes from those sources and from reading the copies of
>   `ltsmSandbox.js` and `ltsm.wasm` that ship inside the OkLine repository.
>   Nothing was tested against the live service for this page.
>   **[INFERENCE]** and **[UNVERIFIED]** mark the claims that are not directly
>   backed by a source.

---

## 1. Gateway basics

### 1.1 Hosts

| Role | Base URL | Source |
|---|---|---|
| Gateway for Thrift-over-JSON, SSE, long-polls, token refresh and gateway OBS helpers | `https://line-chrome-gw.line-apps.com` | [OkLine architecture.md L15-L28](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/docs/architecture.md#L15-L28) |
| Object storage (media) | `https://obs.line-apps.com` | [OkLine endpoints.py L28-L29](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/endpoints.py#L28-L29) |
| CDNs (public media, stickers, profile pictures) | `obs.line-scdn.net`, `profile.line-scdn.net`, `stickershop.line-scdn.net`, `shop.line-scdn.net` | [OkLine endpoints.py L31-L47](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/endpoints.py#L31-L47) |
| LEGY page-info (link previews) | `https://legy-jp.line-apps.com/sc/api/v2/pageinfo/get?url=…&caller=LINE_CHROME` | [beeper client.go L1148-L1186](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/line/client.go#L1148-L1186) |

The extension's built-in connection-info defaults list the same hosts, plus
`settings.polling_timeout: "140000"`. That default is visible in the bundled
`ltsmSandbox.js` at [OkLine ltsmSandbox.js L2](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/ltsm/ltsmSandbox.js#L2)
(minified, search for `chrome_gw:`).

### 1.2 RPC path scheme

```
POST /api/<ns>/thrift/<Namespace>/<Service>/<method>
  ns        = "talk" | "shop"
  Namespace = Talk | LoginQrCode | Relation | ShopService
```

Examples (the full registry is in
[OkLine endpoints.py L51-L141](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/endpoints.py#L51-L141)):

- `/api/talk/thrift/Talk/TalkService/sendMessage`
- `/api/talk/thrift/Talk/AuthService/loginV2`
- `/api/talk/thrift/LoginQrCode/SecondaryQrCodeLoginService/createSession`
- `/api/talk/thrift/Relation/RelationService/addFriendByMid`
- `/api/shop/thrift/ShopService/ShopService/getOwnedProductSummaries`

The extension registers **77 Thrift endpoints**. They were extracted from
`static/js/main.js` and are re-checked against the live CRX by
`scripts/check_extension_update.py`
([OkLine CHANGELOG L264-L277](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/CHANGELOG.md#L264-L277)).
OkLine's `ENDPOINTS.md` prints some profile and settings paths as
`/api//api/talk/...`. That is a documentation artefact: the registry and a
real capture both use `/api/talk/thrift/Talk/TalkService/getProfile`
([gist, step 0 of the second trace](https://gist.github.com/clins1994/d7af75d96695d21db31532631fe5aa59)).

Non-Thrift ("special") endpoints
([OkLine endpoints.py L144-L164](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/endpoints.py#L144-L164)):

| Path | Method | Purpose |
|---|---|---|
| `/api/operation/receive` | GET (SSE) | operation stream, see §4 |
| `/api/talk/long-polling/LF1` | GET | e-mail login device-confirm poll, LSON (E2EE) branch |
| `/api/talk/long-polling/JQ` | GET | e-mail login device-confirm poll, LSOFF branch |
| `/api/auth/tokenRefresh` | POST, body is a plain object (not an array) | token refresh, see §3.5 |
| `/api/obs/uploadProfile?mid=` | POST, raw bytes | profile or group picture upload |
| `/api/obs/copyForMessage` | POST, plain object | re-use an uploaded object (forwarding) |
| `/api/timeline/homeId`, `/getCover`, `/updateCover` | GET/POST | timeline cover; needs `X-Line-ChannelToken` |
| `/api/lan/notice?lang=&country=&nextSeq=&includeBody=true` | GET | service notices |

### 1.3 JSON argument encoding

The gateway translates JSON into Thrift on the server side. The client never
writes Thrift bytes, with one exception: the `X-Talk-Meta` header (§6.3).

| Thrift type | JSON encoding | Evidence |
|---|---|---|
| Argument list | **positional JSON array**, `[]` when there are no arguments | [OkLine architecture.md L17-L22](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/docs/architecture.md#L17-L22); `logoutV2` body is `[]` ([gist](https://gist.github.com/clins1994/d7af75d96695d21db31532631fe5aa59)) |
| struct | JSON object with **named camelCase fields** taken from the IDL (e.g. `toType`, `contentMetadata`, `relatedMessageId`). Spelling is exact: `chatMID` and `originMID` in `sendPostback` are uppercase. | [ENDPOINTS.md L160-L184](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/docs/ENDPOINTS.md#L160-L184), [L250-L260](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/docs/ENDPOINTS.md#L250-L260) |
| union | object with exactly one key, e.g. `"reactionType":{"predefinedReactionType":3}` | [ENDPOINTS.md L229-L238](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/docs/ENDPOINTS.md#L229-L238) |
| i32, i16, i8, enum | JSON number (`toType`, `contentType`, `syncReason`, `reqSeq`) | same |
| **i64** | **decimal string** in responses (`"createdTime":"1773625305497"`, `"revision":"947934"`, `"id":"605311889450205372"`). The real extension also sends i64 values as strings in requests (`"createdTime":"1773625306000"`). OkLine's examples show numbers. | [gist](https://gist.github.com/clins1994/d7af75d96695d21db31532631fe5aa59); beeper uses `json.Number` for these fields ([structs.go L75-L115](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/line/structs.go#L75-L115)) |
| binary | standard base64 with padding: `keyData`, `encryptedSharedKey`, `chunks[]`, `wrappedNonce` | [ENDPOINTS.md L712-L776](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/docs/ENDPOINTS.md#L712-L776) |
| map\<string,…\> | JSON object | `contentMetadata` |
| map with an enum or int key | JSON object with **decimal-string keys**, e.g. `{"profileAttributes":{"2":{"value":"…","meta":{}}}}` | [ENDPOINTS.md L639-L647](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/docs/ENDPOINTS.md#L639-L647) |
| list, set | JSON array. The server sometimes returns a set as an object of `mid → true`. | beeper `FlexibleMidMap` ([structs.go L5-L31](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/line/structs.go#L5-L31)) |
| optional / unset | **omit the key**. Sending `null` can fail: a sealed message with `"text":null` or `"from":"…"` is rejected with 500/99999, so those keys must be absent. | [OkLine CHANGELOG L409-L412](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/CHANGELOG.md#L409-L412) |

Recommendations for the encoder:

- Send i64 values as strings, exactly like the extension.
- Accept both numbers and strings when decoding i64.
- Never emit `null` for unset fields; omit them.

`sendMessage` as captured from the real extension (values redacted;
[gist](https://gist.github.com/clins1994/d7af75d96695d21db31532631fe5aa59)):

```json
[662642008,
 {"from":"<my mid>","to":"<group mid>","toType":2,"id":"local-662642008",
  "createdTime":"1773625306000","sessionId":0,"text":"テスト","contentType":0,
  "contentMetadata":{},"hasContent":false}]
```

The response holds the server-assigned `id` but **not the text**. The text
comes back through the SSE stream as a type-25 `SEND_MESSAGE` operation.

### 1.4 Response and error envelopes

The success envelope is `{"code":0,"message":"OK","data":<result>}`. Void
methods omit `data`. The extension's interceptor accepts a response only when
`message === "OK"`
([OkLine transport.py L747-L762](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/transport.py#L747-L762)).

An error usually arrives as **HTTP 400** with an outer gateway code. For
Thrift exceptions the code is 10051 and the TalkException is nested in `data`
([beeper errors_test.go](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/line/errors_test.go#L16-L31),
[gist](https://gist.github.com/clins1994/d7af75d96695d21db31532631fe5aa59)):

```json
{"code":10051,"message":"RESPONSE_ERROR",
 "data":{"name":"TalkException","message":"TalkException","code":5,
         "reason":"not found","parameterMap":null}}
```

The outer code enum (`qU`) below was extracted from the minified bundle
`ltsmSandbox.js` (search `REQUEST_INVALID_HMAC`); OkLine mirrors part of it in
[transport.py L92-L118](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/transport.py#L92-L118).

| Code | Name | Meaning and handling |
|---|---|---|
| 0 | OK | |
| 10001 | REQUEST_NOT_FOUND | unknown path |
| 10002 | REQUEST_INVALID_JSON | body is not valid JSON |
| 10003 | REQUEST_INVALID_PARAM | schema validation failed (e.g. `includeBody=True` instead of `true`, [CHANGELOG L25-L27](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/CHANGELOG.md#L25-L27)) |
| 10004 | REQUEST_NEED_LOGIN | no or invalid access token; `tokenRefresh` returns it when `X-Line-Access` is missing ([CHANGELOG L12-L18](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/CHANGELOG.md#L12-L18)) |
| **10005** | **REQUEST_INVALID_HMAC** | `X-Hmac` missing or wrong ([architecture.md L46-L49](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/docs/architecture.md#L46-L49)) |
| 10006 | REQUEST_MUST_UPGRADE | the server rejects this client version, the only "upgrade" trigger ([CHANGELOG L216-L218](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/CHANGELOG.md#L216-L218)) |
| **10051** | RESPONSE_ERROR | backend threw; `data` is a TalkException (`name`, `code`, `reason`, `parameterMap`) |
| 10052 | RESPONSE_HTTP_ERROR | backend HTTP error; `data.statusCode` (410 = PIN/QR poll expired) and `data.rejectionReason` |
| 10101 / 10102 / 10104 / 10105 | THRIFT_INVALID_METHOD / _ARGUMENT / _REQUEST / THRIFT_NO_AUTH_SESSION_ID | malformed Thrift call |
| **10201** | AUTH_INVALID_REQUEST | `tokenRefresh` rejected: hard kick-out, log in again |
| **10202** | AUTH_RETRY_REQUIRED | `tokenRefresh`: retry using `refreshApiRetryPolicy` |
| 10301 / 10302 | UPLOAD_INVALID_FILE / UPLOAD_TOO_LARGE | gateway uploads |
| 99999 | UNKNOWN_ERROR | retryable |

Important nested TalkException codes on this surface (the full list is in
[line-protocol.md](line-protocol.md)):

| Code | Meaning | Source |
|---|---|---|
| 1 | AUTHENTICATION_FAILED | — |
| 7, 8 | NOT_AVAILABLE_USER, NOT_AUTHORIZED_DEVICE: forced logout. `V3_TOKEN_CLIENT_LOGGED_OUT` arrives as code 8, which is what you see when another Chrome session takes the slot. | [beeper errors.go L194-L200](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/line/errors.go#L194-L200), [L326-L329](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/line/errors.go#L326-L329) |
| 115 | SHOULD_RETRY | — |
| 119 | MUST_REFRESH_V3_TOKEN: refresh the token and replay the request | — |
| 71 | unsend window (24 h) exceeded | [beeper UNSENDING.md L10-L21](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/UNSENDING.md#L10-L21) |
| 82 | "can not send using plain mode": chat requires E2EE | — |
| 84, 86, 87, 88, 90, 99, 122 | E2EE key and spec errors (re-negotiate, re-register group key, refresh media flow) | [OkLine e2ee.md L85-L96](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/docs/e2ee.md#L85-L96) |
| 89 | "not supported": the account is LSOFF, fall back from E2EE login | — |
| 5 | not found, e.g. no group key yet | — |
| 98 | "member settings off": mixed LSON/LSOFF group | [gist](https://gist.github.com/clins1994/d7af75d96695d21db31532631fe5aa59) |
| 11 | "Incompatible app version": FLEX send from CHROMEOS | [CHANGELOG L34-L36](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/CHANGELOG.md#L34-L36) |

Codes listed with "—" in the Source column come from
[OkLine transport.py L97-L118](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/transport.py#L97-L118)
and [exceptions/enums](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/enums.py).

The extension scopes its auth classification by path. Inner codes 1, 7 and 8
mean "kick out" and 119 means "renew and replay", but only for URLs under
`/api/talk/thrift/Talk*`, excluding `Talk/ChannelService` and
`Talk/E2EEKeyBackupService`
([transport.py L106-L118](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/transport.py#L106-L118)).

### 1.5 Headers

The real extension's headers come from a Chrome net-export
([gist, "Common Header Patterns"](https://gist.github.com/clins1994/d7af75d96695d21db31532631fe5aa59)):

```http
POST /api/talk/thrift/Talk/TalkService/sendMessage HTTP/2
:authority: line-chrome-gw.line-apps.com
accept: application/json, text/plain, */*
accept-language: en-US
content-type: application/json
origin: chrome-extension://ophjlpahpchlmihnnnihgmmeilfjmjjc
user-agent: Mozilla/5.0 (...) Chrome/146.0.0.0 Safari/537.36
x-lal: en_US
x-line-chrome-version: 3.7.2
x-hmac: <base64>
x-line-access: <access token (JWT)>        # authenticated calls only
cookie: lct=<same access token>            # set by loginV2 via Set-Cookie
x-line-session-id: <authSessionId|verifier> # login polls only
x-lst: <poll timeout ms>                   # login polls only
```

| Header | Rule |
|---|---|
| `X-Line-Chrome-Version` | the extension version (`3.7.2`); also an input of `X-Hmac` |
| `X-Line-Access` | access token; omit before login |
| `X-Hmac` | every gateway request with a JSON body, and every bodyless GET; see §2 |
| `X-LAL` | gateway only: the locale in underscore form (`ja_JP`, `en_US`) |
| `X-Line-Application` | the extension sends `CHROMEOS\t3.7.2\tChrome_OS\t` (trailing tab) **only on private OBS requests**, never to the gateway ([OkLine architecture.md L24](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/docs/architecture.md#L24), [transport.py L318-L369](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/transport.py#L318-L369)). beeper sends it on every gateway call, without the trailing tab, and works ([client.go L454-L462](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/line/client.go#L454-L462)). So the server tolerates it, but it is a client-distinguishing signal **[INFERENCE]**. |
| `X-Line-ChannelToken` | only on gateway `/api/timeline/*` and OBS `/r/myhome/` / album URLs |
| `X-Legy-Host` | optional; only when the connection info supplies a `legyHost` |
| `Origin` | sent by Chrome automatically. OkLine and beeper omit it and still work, so the server does not require it. Its absence is another distinguishing signal **[INFERENCE]**. |
| `Cookie: lct=` | the extension relies on it for the SSE `EventSource` (which cannot set headers). Header auth works as a replacement (§4). |

The User-Agent is whatever Chrome sends; the extension never sets one. Both
ports use a synthetic Chrome UA
([transport.py L82-L90](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/transport.py#L82-L90),
[beeper client.go L26-L36](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/line/client.go#L26-L36)).

### 1.6 Extension version and update cadence

Release dates from [chrome-stats.com](https://chrome-stats.com/d/ophjlpahpchlmihnnnihgmmeilfjmjjc/download):

| Year | Releases |
|---|---|
| 2023 | 3.0.0 (06-11), 3.0.1, 3.0.2, 3.0.3, 3.1.0, 3.1.1, 3.1.2 (08-26) — 7 releases |
| 2024 | 3.2.0 (01-16) … 3.6.1 (12-10) — 11 releases |
| 2025 | 3.7.0 (05-15), 3.7.1 (08-07) |
| 2026 | 3.7.2 (02-25), still current on 2026-12-03 |

Two observations matter for the version-bump cost:

- The version string feeds three places: `X-Line-Chrome-Version`, the SSE
  `?version=` parameter, and the `X-Hmac` key derivation (`SHA256("3.7.2")`,
  §2).
- **`ltsm.wasm` did not change between 3.7.1 and 3.7.2.** The copy in
  2manslkh/line-api (its sandbox is stamped `line-chrome@3.7.1`) and OkLine's
  copy (stamped `line-chrome@3.7.2`) are byte-identical: 2,254,973 bytes,
  SHA-256 `58bb4e189ab9bbd7d72ed415258da36afd50e306cb019bab75329d4f5f1b65b3`
  (computed locally on 2026-12-03). The per-origin token is also the same in
  both
  ([2manslkh signer.js L17-L21](https://github.com/2manslkh/line-api/blob/1fd87589a1dcff179ca4944e97d3d9e20eccfb3f/src/hmac/signer.js#L17-L21),
  [beeper runner.go L106-L113](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/runner.go#L106-L113)).
  So the 3.7.1 → 3.7.2 bump only needed a constant change. Older wasm
  revisions were not compared **[UNVERIFIED]**.

Whether the server keeps accepting an old version after a bump, and for how
long, is **[UNVERIFIED]**. The server can force upgrades with outer code
10006. A client should make the version a runtime setting and detect drift
(§2.6).

---

## 2. `X-Hmac`

### 2.1 Exact derivation

This is the sandbox code for the `get_hmac` command in `ltsmSandbox.js` 3.7.2
([OkLine ltsmSandbox.js L2](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/ltsm/ltsmSandbox.js#L2),
search `GET_HMAC`), restated as pseudocode:

```text
// once, at sandbox init (function dS in the bundle)
origin      = window.origin                       // "chrome-extension://ophjl…mjjc"
originToken = TOKENS[origin]                      // 64-char constant per extension origin
sk          = LTSM.SecureKey.loadToken(originToken) // inside ltsm.wasm
verHash     = SHA256(utf8("3.7.2"))               // WebCrypto, outside the wasm

// per request (interceptor in the gateway axios client)
path = axios.getUri(config) minus baseURL         // "/api/…", includes "?query" for GETs
body = JSON.stringify(config.data)                // undefined → ""
dk   = sk.deriveKey(verHash, SHA256(utf8(accessToken)))   // in wasm; accessToken "" before login
mac  = new LTSM.Hmac(dk).digest(utf8(path + body))         // in wasm
X-Hmac = base64(mac)                              // standard alphabet, padded; 44 chars
```

Corroborating sources:

- [OkLine hmac_signer.py L1-L17](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/hmac_signer.py#L1-L17)
- [OkLine ltsm_bridge.js L1-L16](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/ltsm/ltsm_bridge.js#L1-L16)
- beeper `Runtime.Sign`, which spells out `loadToken → deriveKey → Hmac.new → Hmac.digest → base64` ([runtime.go L538-L569](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/ltsm/runtime.go#L538-L569))
- beeper signing cache ([runner.go L401-L442](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/runner.go#L401-L442))

The 44-character length matches a 32-byte MAC
([2manslkh bruteforce_kdf_v2.py L17](https://github.com/2manslkh/line-api/blob/1fd87589a1dcff179ca4944e97d3d9e20eccfb3f/examples/bruteforce_kdf_v2.py#L11-L19)).

Rules that follow from the interceptor code:

1. **The MAC covers the exact transmitted bytes.** Byte-for-byte equality with
   JavaScript's `JSON.stringify` is not required: beeper signs Go
   `json.Marshal` output (which escapes `<`, `>` and `&` as `\u003c` and so on)
   and is accepted ([client.go L435-L473](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/line/client.go#L435-L473)).
   **[INFERENCE]** The server recomputes the MAC over the raw body it receives.
2. **GET requests** are signed over `path?query` with `body = ""`
   ([OkLine transport.py L604-L612](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/transport.py#L604-L612),
   [beeper client.go L257-L267](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/line/client.go#L257-L267)).
3. **Bodies that are neither an array nor a plain object are not signed.**
   The interceptor returns early for `data && !Array.isArray(data) && !isPlainObject(data)`.
   That covers Blob uploads such as `/api/obs/uploadProfile`; beeper sends
   that call unsigned ([client.go L575-L609](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/line/client.go#L575-L609)).
   `tokenRefresh` has a plain-object body, so it **is** signed.
4. **Before login** the token is the empty string. The QR and e-mail login
   calls are signed with `SHA256("")` as the token hash
   ([beeper qr.go L213](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/line/qr.go#L179-L217)).
5. **SSE needs no `X-Hmac`.** The extension opens `/api/operation/receive`
   with an `EventSource`, which cannot set custom headers
   ([OkLine operations.py L51-L58](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/operations.py#L51-L58)).
   beeper sends no `X-Hmac` on SSE either
   ([sse.go L67-L79](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/line/sse.go#L57-L94)).
6. **OBS requests** (`obs.line-apps.com`) are not signed. They authenticate
   with a separate encrypted token (§6).

### 2.2 What lives inside `ltsm.wasm`

`ltsm.wasm` is an Emscripten/embind build of a C++ library under the
namespace `LTSM::`. The module facts below were obtained by parsing the
section headers of OkLine's copy locally on 2026-12-03:

- 678 defined functions, 40 imports.
- Code section about 0.8 MB; data section about 1.45 MB (the white-box tables).
- **Fixed memory of 256 pages (16 MiB, min = max).**
- Import names are minified (`a.a` … `a.N`). Their meaning is only
  recoverable from the matching JavaScript glue.

The embind surface was recovered from strings in the wasm, the sandbox
command table, and beeper's typed wrappers
([runtime.go L101-L534](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/ltsm/runtime.go#L101-L534)):

| Class | Methods (static ones marked `static`) | Used for |
|---|---|---|
| `SecureKey` | `static loadToken(string)`, `deriveKey(bytes, bytes)`, `exportKey()`, `static loadKey(bytes)`, `static unwrapKeyFromEncryptedIdentityV3Response(nonce, kdf1, kdf2)` | the `X-Hmac` key chain; the local storage key |
| `Hmac` | `new Hmac(SecureKey)`, `digest(bytes)` | `X-Hmac` |
| `AesKey` | `new AesKey(SecureKey)`, `static loadKey`, `encrypt`, `decrypt` | at-rest storage encryption inside the extension (`storage_key_init`) |
| `Curve25519Key` | `static generate()`, `getPublicKey()`, `createChannel(peerPub)` | login key for QR and E2EE e-mail login |
| `E2EEKey` (derived from `Curve25519Key`) | `static loadKey(bytes)`, `exportKey()`, `getKeyId()`, `getVersion()`, `getPublicKey()`, `createChannel()` | Letter Sealing identity keys |
| `E2EEChannel` | `unwrapE2EEKeyChain`, `unwrapGroupSharedKey`, `wrapGroupSharedKey`, `generateHashKeyChainToConfirmE2EE`, `encryptV1`, `decryptV1`, `encryptV2`, `decryptV2` | Letter Sealing operations |
| `E2EEKeychain` (`std::vector<E2EEKey>`) | `size()`, `get(i)` | unwrapped keychain |
| (module) | `isAvailable()` | readiness check |

Error strings found in the binary include `ERROR_INVALID_EXPORT_KEY`,
`ERROR_INVALID_EXPORT_KEY_VERSION` and `ERROR_KEY_CACHE_FAILED`.

The sandbox exposes these classes through a `postMessage` command protocol
([OkLine ltsm_bridge.js L208-L315](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/ltsm/ltsm_bridge.js#L208-L315)).
The commands are:

```
init, storage_key_init, storage_key_deinit, encrypt_with_storage_key,
decrypt_with_storage_key, e2ee_reset, curvekey_generate, e2eekey_load_key,
e2eekey_get_public_key, e2eekey_create_channel, e2eekey_get_version,
e2eekey_get_key_id, e2eekey_export_key, e2eechannel_unwrap_e2ee_key_chain,
e2eechannel_unwrap_group_shared_key, e2eechannel_wrap_group_shared_key,
e2eechannel_generate_hash_key_chain_to_confirm_e2ee,
e2eechannel_encrypt_v1/_decrypt_v1/_encrypt_v2/_decrypt_v2, get_hmac
```

### 2.3 The per-extension origin token

The sandbox holds a two-entry map from **extension origin** to a 64-character
token:

- `chrome-extension://ophjlpahpchlmihnnnihgmmeilfjmjjc` (the Chrome Web Store build)
- `chrome-extension://jeafcjlknhfnfkfeliiolabnpjahldie`. **[INFERENCE]** This is
  the Naver Whale store build. LINE confirms that a separate "Whale版LINE" exists
  ([LINE Help 200001456](https://help.line.me/line/smartphone/sp?contentId=200001456&lang=ja)),
  and `loginV2.systemName` is `"Whale"` or `"Chrome"` depending on the browser
  ([ENDPOINTS.md L34](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/docs/ENDPOINTS.md#L34)).

Any other origin throws `Invalid origin`.

The wasm also imports `_emscripten_get_origin`. beeper's host implementation
of that import returns the Chrome extension origin
([embind.go L590-L594](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/ltsm/embind.go#L590-L594)).
**[INFERENCE]** `loadToken` checks the token against the origin inside the
wasm, so a host must fake the origin as well as supply the token.

The token is a public constant inside LINE's published extension. Every
open-source port hard-codes it (beeper reads it from env `SECURE_KEY` with a
default value). This document does not reproduce it. Fetch it from the CRX at
runtime instead (§2.5).

### 2.4 Known ways to compute `X-Hmac` outside Chrome

| Approach | Who | How | Notes |
|---|---|---|---|
| **Run the wasm under Node with a DOM shim** | OkLine ([ltsm_bridge.js](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/ltsm/ltsm_bridge.js#L18-L193)); 2manslkh ([signer.js](https://github.com/2manslkh/line-api/blob/1fd87589a1dcff179ca4944e97d3d9e20eccfb3f/src/hmac/signer.js#L27-L80), cite only) | `require()` the extension's own `ltsmSandbox.js` with fake `window` / `document` / `location.origin` / `fetch` / `XMLHttpRequest`, then drive it through the `postMessage` command protocol over JSON-lines stdio. 2manslkh instead cuts the Emscripten module (webpack id `75511`) out of the bundle. | Needs Node 18+ and ships both proprietary files (`ltsm.wasm` and the 2.4 MB `ltsmSandbox.js`). Latency: about 13 ms per signature in 2manslkh's server mode ([README L265-L271](https://github.com/2manslkh/line-api/blob/1fd87589a1dcff179ca4944e97d3d9e20eccfb3f/README.md#L265-L271)). |
| **Transpile wasm → C → Go** | beeper ([pkg/ltsm](https://github.com/beeper/line/tree/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/ltsm)) | `wbc_generated.go`: "Code generated by tools/c2go from wasm2c output" ([L1-L17](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/ltsm/wbc_generated.go#L1-L17)). About 5.5 MB and 431 k lines of Go, with a `Module` that has a 16 MiB `mem []byte`, global `g0` and a `ModuleImports` interface mapping `Import_a…` to emscripten/embind names. | No wasm runtime and no Node, but it **embeds LINE's code and data**. |
| Port of the embind host | beeper [`embind.go`](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/ltsm/embind.go) (1,086 lines) | Records `_embind_register_class` / `_function` / `_class_function` during `fT()` (embind init, after `fP()` = `__wasm_call_ctors`, see [runtime.go L23-L38](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/ltsm/runtime.go#L23-L38)). Implements an emval handle table, `std::string` marshalling, and `/dev/urandom` emulation via `__syscall_openat` + `fd_read`. Calls methods through `callIndirect(invokerIdx, …)` and fakes the origin. | Readable MIT reference for any embind host, including a Rust one. |
| Memory snapshot | beeper [`mem.go`](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/ltsm/mem.go#L8-L22) + `data/mem_init_0_4m.bin` | A 4 MiB snapshot of linear memory right after instantiation, embedded so that hand-ported functions can read the constant tables by offset. | This snapshot *is* LINE's white-box data. |
| Partial hand port | beeper [`mix.go`](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/ltsm/mix.go#L5-L35) | `Mix66` ports wasm `func156`: it mixes two 66-digit base-8 arrays through an S-box at memory offset 2458096 and a constant block at 365824. It is described as "an internal building block for re-implementing SecureKey.deriveKey … Hmac.digest". | Evidence that the KDF and MAC are custom white-box arithmetic, not HMAC-SHA256. |
| Direct native calls | beeper [`group_key.go`](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/ltsm/group_key.go#L5-L84) | Calls transpiled internals (`f137`, `f206`, …) with magic algorithm ids to unwrap group keys, bypassing a broken embind path. | Fragile: tied to one build's function numbering. |
| Brute-forcing standard KDFs | 2manslkh [`bruteforce_kdf_v2.py`](https://github.com/2manslkh/line-api/blob/1fd87589a1dcff179ca4944e97d3d9e20eccfb3f/examples/bruteforce_kdf_v2.py#L87-L141) (cite only) | Tried HMAC/SHA-256/HKDF combinations of the version hash, token hash and origin token. | **No match.** The script ends with "Next step: decompile the .wasm binary." |
| Public white-box analysis | — | None found (searched GitHub and the web on 2026-12-03). | Nothing beyond beeper's partial `Mix66` port. |

### 2.5 Options for Rust

Each option below still needs the rest of the protocol (§3–§6), which is
plain Rust in every case.

| Option | Description | Effort | Legal / redistribution | Update fragility |
|---|---|---|---|---|
| **A. Embed `ltsm.wasm` with `wasmtime` (or wasmer) plus a Rust embind shim; fetch the CRX at runtime** | On first run (and when drift is detected), download the CRX from the Chrome Web Store update endpoint `https://clients2.google.com/service/update2/crx?response=redirect&prodversion=<chrome ver>&acceptformat=crx2,crx3&x=id%3Dophjlpahpchlmihnnnihgmmeilfjmjjc%26uc` ([check_extension_update.py L44-L57](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/scripts/check_extension_update.py#L44-L57)). CRX3 is `Cr24`, a u32 version, a u32 header length, then a zip ([L100-L116](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/scripts/check_extension_update.py#L100-L116)). Extract `static/js/ltsm.wasm`, recover the origin token and the version from `static/js/ltsmSandbox.js` / `main.js`, and cache them under `$XDG_CACHE_HOME`. Instantiate with `wasmtime` and implement the 40 imports (embind registry, emval table, std::string, urandom, origin, abort/throw), porting beeper's `embind.go` (MIT, keep attribution). | Medium: roughly 1.5–2.5 k lines of Rust **[INFERENCE]**. The minified import letters must be mapped per build by parsing the glue JS. | Best available. The project ships no LINE code; the user's machine downloads LINE's public extension from Google, much like installing the extension. This is still ToS-violating use **[UNVERIFIED legal opinion; not legal advice]**. | A changed wasm only requires re-deriving the import map. A changed embind API means code changes. A version bump costs nothing when the wasm is unchanged (as in 3.7.1 → 3.7.2). |
| B. `wasm2c` / `w2c2` → C → `cc` crate | Translate at build time and link statically. | Medium, plus a C toolchain in the Nix build. | **Bad**: the binary we distribute contains a translation of LINE's proprietary code. An AGPL project cannot license that, and it is likely infringing. | Rebuild and release on every wasm change. |
| C. Port beeper's transpiled Go to Rust | Machine-translate `wbc_generated.go` plus the memory snapshot. | High (5.5 MB of generated code). | **Bad**, for the same reason as B: beeper's MIT label cannot relicense LINE's code. | Re-port on every wasm change. |
| D. Pure re-implementation | Recover the white-box `deriveKey`/`Hmac` maths (`Mix66`-style table lookups) and re-express it. | Very high and open-ended; no public analysis exists. | Still needs LINE's tables or the extracted secret, so it is also a derivative **[INFERENCE]**. | Breaks silently when LINE regenerates the white box. |
| E. Node subprocess (the OkLine model) | Spawn `node ltsm_bridge.js` with runtime-fetched files. | Low. | Same as A. | Same as A, plus Node becomes a runtime dependency. |
| F. Real Chromium | Load the official extension in a headless or embedded Chromium and proxy through it (see [webview.md](webview.md)). | High, and heavy at runtime. | Cleanest: unmodified LINE code in a real browser. | Low protocol fragility, high operational weight. |

Only **A** (or E as a prototype) is compatible with an AGPL-3 codebase that
never ships LINE binaries.

### 2.6 Drift detection

OkLine's `check_extension_update.py` compares four things against the live
CRX and exits with 2 on drift
([L146-L195](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/scripts/check_extension_update.py#L146-L195)):

- the manifest version,
- the MD5 of `ltsm.wasm` and of `ltsmSandbox.js`,
- the `CHROMEOS\t<ver>\tChrome_OS\t` string in `main.js`,
- the set of `…/thrift/<Ns>/<Svc>/<method>` paths.

In OkLine's own history, only one extension build (3.7.2) was live from June
to December 2026, and the 2.7.1 re-audit found **no drift**
([CHANGELOG L272-L277](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/CHANGELOG.md#L272-L277)).

---

## 3. Login on the Chrome surface

All login calls are unauthenticated: there is no `X-Line-Access`, and
`X-Hmac` is computed with an empty token (§2.1 rule 4).

### 3.1 QR login (recommended UX)

Sources:
[OkLine auth.py L32-L43](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/auth.py#L32-L43),
[beeper qr.go L27-L83](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/line/qr.go#L27-L83),
[login_qr.go L71-L161](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/connector/login_qr.go#L71-L161),
[gist](https://gist.github.com/clins1994/d7af75d96695d21db31532631fe5aa59).
All paths are under `/api/talk/thrift/LoginQrCode/`.

```
0. loginKey = Curve25519 keypair     (extension: wasm curvekey_generate;
                                      may be generated in Rust, see §5)
1. SecondaryQrCodeLoginService/createSession   body [{}]
       -> {authSessionId}
2. SecondaryQrCodeLoginService/createQrCode    body [{"authSessionId":S}]
       -> {callbackUrl:"https://line.me/R/au/lgn/sq/<S>",
           longPollingIntervalSec:150, longPollingMaxCount:2}
3. show QR of  callbackUrl + "?secret=" + b64(loginPub32) + "&e2eeVersion=1"
       (mandatory: without it the phone shows "an error occurred")
4. SecondaryQrCodeLoginPermitNoticeService/checkQrCodeVerified
       body [{"authSessionId":S}]
       headers X-Line-Session-ID: S, X-LST: longPollingIntervalSec*1000
       -> {} once scanned; HTTP 410 / outer 10052 status 410 = timeout
          -> retry, at most longPollingMaxCount times
5. SecondaryQrCodeLoginService/verifyCertificate
       body [{"authSessionId":S,"certificate":<saved cert or "">}]
       -> OK: device already trusted, skip to 8
       -> HTTP 400: continue with PIN
6. SecondaryQrCodeLoginService/createPinCode   -> {pinCode}  (show it to the user)
7. SecondaryQrCodeLoginPermitNoticeService/checkPinCodeVerified
       X-Line-Session-ID: S, X-LST: 110000 (fixed)
8. SecondaryQrCodeLoginService/qrCodeLoginV2
       body [{"authSessionId":S,"systemName":"CHROMEOS","modelName":"CHROME",
              "autoLoginIsRequired":false}]
       -> {certificate, lastBindTimestamp, mid?,
           tokenV3IssueResult{…},
           metaData{errorCode, keyId, publicKey, encryptedKeyChain}}
9. channel = ECDH(loginKey, metaData.publicKey)
   keys    = unwrapE2EEKeyChain(channel, encryptedKeyChain)   (§5)
```

Notes:

- **Call `verifyCertificate` even when it will fail.** It is a required
  state transition before `createPinCode`
  ([2manslkh README L79-L86](https://github.com/2manslkh/line-api/blob/1fd87589a1dcff179ca4944e97d3d9e20eccfb3f/README.md#L79-L86),
  cite only).
- The PIN must reach the user quickly; one report puts the window at about
  60 s **[UNVERIFIED]**.
- beeper treats "no keychain" as a QR login failure, so QR login requires a
  Letter Sealing keychain
  ([README L284-L298](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/README.md#L284-L298)).
- If `qrCodeLoginV2` answers `V3_TOKEN_CLIENT_LOGGED_OUT`, beeper falls back to
  e-mail login
  ([login_qr.go L163-L181](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/connector/login_qr.go#L163-L181)).

### 3.2 E-mail / password login

> **Owner decision (2026-12-03):** the line4linux-rs MVP supports **QR code +
> PIN login only**. There is no e-mail/password login and no password storage.
> This section is kept as protocol reference.

`getRSAKeyInfo` takes `[1]` (IdentityProvider LINE) and returns
`{keynm, nvalue, evalue, sessionKey}`
([ENDPOINTS.md L59-L65](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/docs/ENDPOINTS.md#L59-L65)).

The `password` field is RSA-encrypted
([beeper password.go L12-L48](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/line/password/password.go#L12-L48)):

```
password = hex( RSA_PKCS1v15_encrypt( n=nvalue(hex), e=evalue(hex),
             u8(len sk)||sk || u8(len email)||email || u8(len pw)||pw ) )
```

For the E2EE tier, the client also sends a `secret`
([beeper runner.go L1397-L1410](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/runner.go#L1397-L1410),
[OkLine auth.py L8-L17](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/auth.py#L8-L17)):

```
pin    = random 6 digits (shown to the user)
secret = b64( AES-256-ECB_noPad(key = SHA256(pin), loginPub[0..16]) ||
              AES-256-ECB_noPad(key = SHA256(pin), loginPub[16..32]) )
```

`AuthService/loginV2` takes a single `LoginRequest` struct
([ENDPOINTS.md L23-L41](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/docs/ENDPOINTS.md#L23-L41)).
The real extension's field order, as captured in the
[gist](https://gist.github.com/clins1994/d7af75d96695d21db31532631fe5aa59):

```json
[{"type":2,"identityProvider":1,"identifier":"<keynm>","password":"<hex>",
  "keepLoggedIn":false,"accessLocation":"","systemName":"Chrome",
  "certificate":"<saved or empty>","verifier":"","secret":"<b64 or empty>",
  "e2eeVersion":1,"modelName":""}]
```

The values used in the login flows:

- `type`: `0` ID_CREDENTIAL, `1` QRCODE (finalise with a verifier), `2` ID_CREDENTIAL_WITH_E2EE.
- LoginResult `type`: `1` SUCCESS, `2` REQUIRE_QRCODE, `3` REQUIRE_DEVICE_CONFIRM, `4` REQUIRE_SMS_CONFIRM.

The branch is chosen by whether the account has Letter Sealing on (LSON) or
off (LSOFF)
([beeper LETTER_SEALING.md L36-L53](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/readme/LETTER_SEALING.md#L36-L53),
[client.go L112-L400](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/line/client.go#L112-L400),
[gist](https://gist.github.com/clins1994/d7af75d96695d21db31532631fe5aa59)):

```
                 ┌── loginV2(type 2, secret) ───────────────┐
                 │                                          │
      LSON: {type 3, verifier, pinCode}        LSOFF: 10051 / TalkException 89 "not supported"
                 │                                          │
   GET /api/talk/long-polling/LF1              getRSAKeyInfo again (old key is burnt)
     X-Line-Session-ID: verifier               loginV2(type 0, no secret)
     X-LST: 110000                               -> {type 3, verifier, pinCode}
   -> {code:0,data:{result:{metadata:            GET /api/talk/long-polling/JQ
        {publicKey, encryptedKeyChain,             X-Line-Session-ID: verifier, X-LST: 180000
         keyId, e2eeVersion, errorCode}}}}       -> {data:{result:{verifier,
   confirmE2EELogin([verifier,                          authPhase:"QRCODE_VERIFIED"}}}
     b64(hashKeyChain(channel, encKeyChain))])          │
     -> data: newVerifier                               │
                 │                                      │
                 └──── loginV2(type 1, verifier=…) ─────┘
                       -> {certificate, tokenV3IssueResult, mid}
                          + Set-Cookie: lct=<access token>
```

Details:

- With a saved certificate the PIN step is skipped: `loginV2` returns `type 1`
  with tokens directly. The extension runs a three-tier ladder: certificate
  login, then E2EE login, then plain login. TalkException codes 89, 94 and 97
  drop from E2EE to plain
  ([OkLine auth.py L95-L108](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/auth.py#L95-L108)).
- HTTP 410 (outer 10052, `statusCode` 410) on LF1 or JQ is a terminal
  PIN timeout; do not retry it
  ([CHANGELOG L205-L213](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/CHANGELOG.md#L205-L213)).
- `pinCode` from the server is shown on the PC; the user confirms it on the
  phone. On the E2EE tier, the local 6-digit `pin` is the one used for
  `secret`.
- beeper stores the **plaintext password** so it can log back in
  automatically ([connector/client.go L981-L1047](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/connector/client.go#L981-L1047)).
  line4linux-rs will not do this: per the owner decision above, the MVP
  stores no password. Re-login is QR + PIN, with the saved certificate
  skipping the PIN where possible.

### 3.3 Tokens

`tokenV3IssueResult`
([beeper structs.go L154-L168](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/line/structs.go#L154-L168)):

```
accessToken, refreshToken, loginSessionId,
durationUntilRefreshInSec: i64-string, tokenIssueTimeEpochSec: i64-string,
refreshApiRetryPolicy { initialDelayInMillis: i64-string, maxDelayInMillis: i64-string,
                        multiplier: double, jitterRate: double }
```

- The access token is a JWT. One 2manslkh report says tokens "expire in ~7
  days" ([README L43](https://github.com/2manslkh/line-api/blob/1fd87589a1dcff179ca4944e97d3d9e20eccfb3f/README.md#L43)) **[UNVERIFIED]**.
- Persist: access token, refresh token, certificate, mid, the renewal schedule,
  and the exported E2EE keys. All of them are credentials (§7).

### 3.4 Single active Chrome session

**LINE allows only one active Chrome-extension session per account.** Logging
into the official extension invalidates the bridge, and the reverse is also
true ([beeper README L24-L32](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/README.md#L24-L32),
[AGENTS.md L9](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/AGENTS.md#L7-L9)).
The displaced client sees TalkException 8 `V3_TOKEN_CLIENT_LOGGED_OUT` (or
code 1) on its next call or SSE event.

The Chrome slot is separate from the Windows/macOS desktop slot: the same
account can be open in LINE for Windows and LINE for Chrome at once
([jo-sys.net FAQ](https://jo-sys.net/chrome-line/)). LINE's help pages list
"Chrome browser" as its own sub-device type
([LINE Help 20000132](https://help.line.me/line/smartphone?contentId=20000132&lang=en)).

> **Consequence for line4linux-rs.** On Linux the official extension is the
> *only* official LINE client. A Linux user who also uses LINE in Chrome would
> be kicked back and forth if line4linux-rs took the `CHROMEOS` slot. The
> desktop slot (`DESKTOPWIN` / `DESKTOPMAC`) is normally unused on a Linux-only
> machine because the desktop app is Windows/macOS-only **[INFERENCE]**.

### 3.5 Token refresh

`POST /api/auth/tokenRefresh`. The body is `{"refreshToken":"…"}` (beeper
also sends `"retryCount":0`). The request **must** carry the current,
possibly expired, `X-Line-Access` (otherwise it gets 10004 forever) and is
signed with `X-Hmac`
([OkLine CHANGELOG L12-L20](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/CHANGELOG.md#L12-L20),
[beeper client.go L611-L654](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/line/client.go#L611-L654)).

The response is a partial `tokenV3IssueResult`, in `data` or at the top level.
**The refresh token rotates**: persist both tokens atomically.

The extension's `tT` class drives the schedule
([OkLine architecture.md L121-L136](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/docs/architecture.md#L121-L136),
[authentication.md L185-L220](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/docs/authentication.md#L185-L220),
[CHANGELOG L66-L110](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/CHANGELOG.md#L66-L110)):

```
on every token issuance:
    fire_at = (tokenIssueTimeEpochSec + durationUntilRefreshInSec) * 1000
              - serverAlignedNow()                 // getServerTime used for clock alignment
    setTimeout(renewToken, fire_at - jitter(≤1 s))

renewToken():
    loop attempt n:
        r = POST /api/auth/tokenRefresh
        if outer == 10202: sleep(min(initialDelay * multiplier^n, maxDelay) ± jitterRate); continue
        if outer == 10201: kickout -> forget tokens, require login
        else: store new pair, re-arm the timer, reconnect SSE if open
reactive path: inner TalkException 119 (scoped to /api/talk/thrift/Talk*) or HTTP 401
               -> renewToken once, replay the request once (never for tokenRefresh itself)
```

Use a single-flight lock: concurrent 119s must not trigger two refreshes.

Rotating the access token invalidates the cached OBS encrypted token
([beeper connector/client.go L358-L389](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/connector/client.go#L358-L389)).

### 3.6 Logout

`AuthService/logoutV2` takes `[]` and returns `{code:0,message:"OK"}` plus
`Set-Cookie: lct=` (expired)
([gist](https://gist.github.com/clins1994/d7af75d96695d21db31532631fe5aa59)).

---

## 4. Receiving events

### 4.1 SSE: `GET /api/operation/receive`

The request, as sent by the extension
([gist](https://gist.github.com/clins1994/d7af75d96695d21db31532631fe5aa59),
[OkLine operations.py L1-L18](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/operations.py#L1-L18),
[ENDPOINTS.md L816-L827](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/docs/ENDPOINTS.md#L816-L827)):

```http
GET /api/operation/receive?localRev=947933&version=3.7.2&lastPartialFullSyncs=%7B%7D&language=en_US
Accept: text/event-stream
Cookie: lct=<access token>          # the extension (EventSource, withCredentials)
# alternative that works: X-Line-Access: <token> (beeper: no X-Hmac; OkLine: + X-Hmac)
```

Query parameters:

| Parameter | Meaning |
|---|---|
| `localRev` | resume cursor; seed it from `TalkService/getLastOpRevision` `[]` (returns an i64-string) |
| `version` | extension version |
| `lastPartialFullSyncs` | JSON map category → timestamp, `{}` initially |
| `language` | X-LAL form of the locale (`ja_JP`) |
| `fullSyncRequestReason` | only on a connect that requests a full sync |
| `legyHost` | optional |

The stream format, observed with redacted values
([gist](https://gist.github.com/clins1994/d7af75d96695d21db31532631fe5aa59)):

```text
event: ping
data: null

event: connInfoRevision
data: 396

id: 947934
data: {"revision":"947934","createdTime":"1773625292915","type":40,"reqSeq":65421321,"param1":"<chat mid>","param2":"<message id>","param3":"0"}

id: 947935
data: {"revision":"947935","createdTime":"…","type":25,"reqSeq":-1,"param1":"0","message":{"from":"<me>","to":"<chat>","toType":2,"id":"…","createdTime":"…","text":"…","hasContent":false,"contentType":0,"contentMetadata":{},"sessionId":0,"reactions":[]}}
```

| `event:` | `data:` | Action |
|---|---|---|
| *(none / default)* | one `Operation` JSON object, with the SSE `id:` equal to its `revision`. OkLine's docstring says "batches", so accept both an object and an array **[UNVERIFIED]**. | handle it; `localRev = max(localRev, revision)`; drop ops with `revision <= localRev` |
| `ping` | `null` | keepalive; reset the idle watchdog |
| `connInfoRevision` | a number | connection-info revision; nothing to do |
| `reconnect` | — | the server asks for a reconnect: close and reopen with the same `localRev` |
| `fullSync` | `{"reasons":[…],"nextRevision":"<i64>"}` | `localRev = nextRevision`, then resync chats, contacts and message boxes |
| `partialFullSync` | similar, per category | update `lastPartialFullSyncs` and `localRev` |
| `talkException` | TalkException JSON | auth codes mean log out or refresh; otherwise re-seed `localRev` from `getLastOpRevision` and reconnect |

Sources for the table:
[beeper sync.go L1989-L2073](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/connector/sync.go#L1989-L2073),
[OkLine receiving-events.md L80-L97](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/docs/receiving-events.md#L80-L97).

The `Operation` struct has the fields `revision` (i64-string), `createdTime`
(i64-string), `type` (OpType), `reqSeq`, `param1`, `param2`, `param3` and
`message` ([beeper structs.go L75-L84](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/line/structs.go#L75-L84)).

OpTypes an MVP must handle
([OkLine enums.py L740-L870](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/enums.py#L740-L870); the full list is in [line-protocol.md](line-protocol.md)):

| OpType | Name | Meaning |
|---|---|---|
| 25 | SEND_MESSAGE | own message echo; carries the text |
| 26 | RECEIVE_MESSAGE | incoming message |
| 40 | SEND_CHAT_CHECKED | own read marker (`param1` chat, `param2` message id) |
| 41 | SEND_CHAT_REMOVED | chat removed from the list |
| 55 | NOTIFIED_READ_MESSAGE | read receipt (`param1` chat, `param2` reader, `param3` message id) |
| 64, 65 | DESTROY_MESSAGE, NOTIFIED_DESTROY_MESSAGE | unsend |
| 73–77 | NOTIFIED_E2EE_KEY_EXCHANGE_REQ … NOTIFIED_E2EE_KEY_UPDATE | E2EE key events |
| 122 / 124 / 130 | NOTIFIED_UPDATE_CHAT / NOTIFIED_INVITE_INTO_CHAT / NOTIFIED_ACCEPT_CHAT_INVITATION | group changes |
| 140 | NOTIFIED_SEND_REACTION | reaction |

**Timing and reconnects:**

- **Keepalive watchdog.** The extension's `PingInterceptor` is configured with
  a 20 s interval plus a 10 s spare: if no event arrives within 30 s, it tears
  the connection down and reopens it
  ([OkLine operations.py L20-L37](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/operations.py#L20-L37)).
  beeper uses a 150 s idle timeout, based on the advertised 140 s
  `polling_timeout` ([sse.go L30-L34](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/line/sse.go#L30-L34)).
  The actual interval between server `ping`s is **[UNVERIFIED]**. A 30–60 s
  read timeout is a safe choice.
- **Reconnect backoff.** After failed connects, wait `min(2^n · 1 s, 600 s)`;
  the extension gives up after 144 consecutive failures. A stream that
  delivered at least one event reopens immediately
  ([OkLine operations.py L39-L49](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/operations.py#L39-L49)).
- **After a token renewal**, reconnect with the new token.
- **Persist `localRev`.** beeper resumes from a saved revision only if it is
  fresh; otherwise it re-seeds and resyncs, to avoid replaying a flood of ops
  ([sync.go L1910-L1937](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/connector/sync.go#L1910-L1937)).

### 4.2 Long-poll "fallbacks"

There is **no operation long-poll in the extension**. `LF1` and `JQ` are
login device-confirm polls only
([OkLine receiving-events.md L175-L180](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/docs/receiving-events.md#L175-L180)).
`fetchOps` is not among the 77 registered endpoints. 2manslkh calls
`TalkService/fetchOps` `[rev, count, 0, 0]` on the gateway
([chrome_client.py L407-L417](https://github.com/2manslkh/line-api/blob/1fd87589a1dcff179ca4944e97d3d9e20eccfb3f/src/chrome_client.py#L407-L417)),
but whether that works is **[UNVERIFIED]**. Treat SSE as the only receive
path.

For history and catch-up, use the RPCs instead
([ENDPOINTS.md L271-L341](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/docs/ENDPOINTS.md#L271-L341)):

- `getMessageBoxes` (paged chat list),
- `getMessageBoxesByIds`,
- `getRecentMessagesV2(chatMid, n)`,
- `getPreviousMessagesV2WithRequest({messageBoxId, endMessageId:{messageId, deliveredTime}, messagesCount}, syncReason)`,
- `getMessageReadRange(chatIds, syncReason)`.

---

## 5. E2EE (Letter Sealing) on this surface

The algorithms are documented in [e2ee.md](e2ee.md). This section covers
what is specific to the Chrome surface.

### 5.1 Where keys live

| Key | Location in the extension | Exportable? |
|---|---|---|
| X-Hmac `SecureKey` and derived key | inside the wasm white box | `exportKey` refuses unless an internal flag at `ptr+16` is set; beeper flips it in debug builds ([embind.go L986-L990](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/ltsm/embind.go#L986-L990), [runner.go L562-L586](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/runner.go#L562-L586)). Irrelevant to us. |
| Login `Curve25519Key` | wasm | not needed afterwards |
| Identity keys (`E2EEKey`, one per `keyId`) | wasm objects; the blobs from `E2EEKey.exportKey()` are kept in the extension's `exportedKeyMap` storage | yes, as a blob. OkLine persists these blobs and reloads them with `loadKey`; the wasm refuses to re-export a key that was imported ([OkLine e2ee.py L88-L91](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/e2ee.py#L88-L91), [L159-L167](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/e2ee.py#L159-L167)) |
| Group shared keys | wasm (`unwrapGroupSharedKey` returns a handle) | — |
| Local storage key | `SecureKey.unwrapKeyFromEncryptedIdentityV3Response(getEncryptedIdentityV3())`, then an `AesKey` that encrypts the extension's local storage | server-assisted at-rest key; not needed for a Linux client that uses Secret Service |

Is an export blob the raw 32-byte X25519 private key? **[UNVERIFIED]**; the
evidence conflicts:

- beeper's `keyLoad` treats a 32-byte export as a raw key ("same format stored
  by LINEJS clients") and then uses pure-Go crypto for it
  ([runner.go L777-L797](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/runner.go#L777-L797)).
- The same file says keychain-unwrapped keys "do NOT have raw private keys
  because of SKB (white-box crypto)"
  ([runner.go L42-L47](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/runner.go#L42-L47)).
- beeper also notes that V2 encrypt/decrypt "is broken in WASM due to SKB AAD
  failure", so it prefers the Go path
  ([runner.go L1007-L1044](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/runner.go#L1007-L1044)).

### 5.2 How beeper mixes Go and WASM

Source: [AGENTS.md L64-L74](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/AGENTS.md#L64-L74).

- **Pure Go** (`pkg/ltsm/crypto.go`) is used whenever a raw private key is
  available:
  - X25519 ECDH channels,
  - **V1** = AES-256-CBC + an AES-ECB-based MAC, with `salt(8) || ct || mac(16)`,
  - **V2** = AES-256-GCM with an 82-byte AAD (`to ‖ from ‖ BE32 senderKeyId ‖ BE32 receiverKeyId ‖ BE32 2 ‖ BE32 contentType`) and `salt(16) || nonce(12) || ct || tag`,
  - the login `secret`.

  See [crypto.go L38-L48](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/ltsm/crypto.go#L38-L48), [L126-L136](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/ltsm/crypto.go#L126-L136), [L266-L277](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/ltsm/crypto.go#L266-L277).
- **Transpiled WASM** is used for the operations that need white-boxed keys:
  - generating the login `Curve25519Key`,
  - `unwrapE2EEKeyChain` and `generateHashKeyChainToConfirmE2EE`,
  - `wrapGroupSharedKey` / `unwrapGroupSharedKey` (the latter through direct
    calls into internals),
  - every operation on keys that did not export as 32 bytes.

  See [runner.go L694-L762](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/runner.go#L694-L762), [L1190-L1221](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/runner.go#L1190-L1221), [group_key.go](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/ltsm/group_key.go#L20-L84).
- **Group key bootstrap**: when `getLastE2EEGroupSharedKey` returns code 5
  (no group key yet), beeper generates a curve key, wraps it for each member
  (`registerE2EEGroupKey`), then unwraps it. Codes 98, 1, and 100 with
  "exceed max member" mean "no E2EE for this group: send plain"
  ([errors.go L268-L317](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/line/errors.go#L268-L317)).
- **Peer without LS**: `negotiateE2EEPublicKey` returns `{"allowedTypes":[],"specVersion":-1}`, so send plain
  ([gist](https://gist.github.com/clins1994/d7af75d96695d21db31532631fe5aa59),
  [errors.go L253-L266](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/line/errors.go#L253-L266)).
- **Bounded heap**: the LTSM heap is a fixed 16 MiB, so beeper caps native
  objects at 4096 and runs channel operations on disposable runtime copies to
  survive leaks
  ([e2ee/manager.go L82-L83](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/e2ee/manager.go#L82-L83),
  [runtime.go L48-L99](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/ltsm/runtime.go#L48-L99)).

### 5.3 What pure-Rust E2EE needs on this surface

**[INFERENCE]** The wire-level E2EE on the Chrome surface appears to use the
same algorithms as the native surface. Three pieces of evidence:

1. The login `secret` is plain AES with `SHA256(pin)`; beeper does it in pure
   Go.
2. `generateHashKeyChainToConfirmE2EE` matches linejs's pure
   `encryptDeviceSecret`, which is
   `AES-256-ECB(SHA256(shared‖"Key"), xorfold(SHA256(encryptedKeyChain)))`
   ([linejs e2ee/mod.ts L597-L609](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/mod.ts#L597-L609)).
   Both endpoints take a confirm hash derived from the same `encryptedKeyChain`.
3. linejs decrypts the native keychain with pure AES-256-CBC
   (`key = SHA256(shared‖"Key")`, `iv = xorfold(SHA256(shared‖"IV"))`) into a
   Thrift list of `{keyId, pubKey, privKey}`
   ([linejs e2ee/mod.ts L559-L595](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/mod.ts#L559-L595)).

If line4linux-rs **generates the login X25519 key itself** (in `aws-lc-rs`)
instead of in the wasm, the shared secret with `metaData.publicKey` is
computable. If the Chrome keychain uses the same envelope, the user's raw
private keys come out in the clear, and V1/V2/group/media E2EE all run in pure
Rust exactly as on the native surface.

The white box would then be needed **only for `X-Hmac`**. This must be
confirmed with one live QR login: decrypt `encryptedKeyChain` with the linejs
recipe and check the keypairs (`verifyE2EEKeyPair`). It is the single most
valuable experiment for this surface.

---

## 6. Media on this surface

### 6.1 Tokens and headers for OBS

Private OBS requests do **not** use the gateway access token
([OkLine media.md L59-L74](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/docs/media.md#L59-L74),
[ENDPOINTS.md L74-L80](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/docs/ENDPOINTS.md#L74-L80),
[L875-L886](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/docs/ENDPOINTS.md#L875-L886)).

| OBS target | Authentication headers |
|---|---|
| private `/r/talk/…` (and others) | `X-Line-Access: <encrypted token>` + `X-Line-Application: CHROMEOS\t3.7.2\tChrome_OS\t`. The token comes from `TalkService/acquireEncryptedAccessToken [2]` (feature OBS_GENERAL=2; OBS_VIDEO=1). The result string is split on `\x1e` (rows) and `\x1f` (columns); the token is `rows[1][0]`. Cache it and drop it when the access token rotates. |
| `/r/myhome/…` (timeline covers), `/r/album/…` | `X-Line-ChannelToken: <channelAccessToken>` from `ChannelService/issueChannelToken ["1341209850"]`, cached until `expiration` |
| public objects (`DOWNLOAD_URL`, CDN) | no auth |

E2EE downloads also need `X-Talk-Meta`. It is a base64 JSON wrapper around a
base64 **Thrift-binary** `Message` that carries only field 4 (`id`) and an
empty field 27 list
([beeper client.go L1120-L1146](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/line/client.go#L1120-L1146)):

```
thrift = 0B 0004 <u32 len> <id utf8>  0F 001B 0C 00000000  00
X-Talk-Meta = b64( JSON {"message": b64(thrift)} )
```

### 6.2 Upload

Every upload starts with `determineMediaMessageFlow [{"chatMid":…}]`, which
returns `{flowMap:{"1":1|2,"2":…,"3":…,"14":…}, cacheTtlMillis}`. Value 1
means the V1 (plain) flow and 2 the V2 (sealed) flow
([ENDPOINTS.md L262-L269](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/docs/ENDPOINTS.md#L262-L269)).

| Flow | Steps |
|---|---|
| **V1 plain** | 1. `sendMessage` a placeholder (contentType IMAGE=1 / VIDEO=2 / AUDIO=3 / FILE=14) and get the server message id. 2. `POST https://obs.line-apps.com/r/talk/m/<messageId>` with the raw bytes, `Content-Type: application/octet-stream`, and `X-Obs-Params: b64({"ver":"2.0","name":"<ms>","type":"image\|video\|audio\|file"})` plus the OBS auth headers ([OkLine media.md L47-L57](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/docs/media.md#L47-L57), [beeper client.go L668-L711](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/line/client.go#L668-L711)). |
| **V2 sealed** | 1. Generate 32 random bytes `keyMaterial`. Derive `HKDF-SHA256(keyMaterial, salt=∅, info="FileEncryption")` → encKey(32), macKey(32), nonce(12). The blob is AES-CTR ciphertext followed by an HMAC-SHA256 tag ([beeper media.go L262-L271](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/connector/media.go#L262-L271), [OkLine e2ee.md L150-L166](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/docs/e2ee.md#L150-L166)). 2. `POST /r/talk/{emi\|emv\|ema\|emf}/reqid-<uuid>` with `X-Obs-Params` type `file`; the OID comes back in the `x-obs-oid` response header ([beeper client.go L719-L780](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/line/client.go#L719-L780)). 3. Send a sealed message whose plaintext carries `ENC_KM` and `FILE_NAME`; the OID goes in the metadata. |
| Preview / thumbnail (sealed) | thumbnail encrypted with the same `keyMaterial`, uploaded to `/r/talk/emi/<oid>__ud-preview`; dimensions go in `contentMetadata["MEDIA_THUMB_INFO"] = {"width","height"}`. Sealed video also uploads a chunk-hash list to `/r/talk/emv/<oid>__ud-hash` ([beeper send_message.go L423-L448](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/connector/send_message.go#L423-L448), [L605-L607](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/connector/send_message.go#L605-L607)) |
| Profile / group picture | gateway `POST /api/obs/uploadProfile?mid=<mid>` with the raw image and `Content-Type: <mime>`, `X-Line-Access` = normal token, **no `X-Hmac`** ([beeper client.go L575-L609](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/line/client.go#L575-L609)) |
| Forward | gateway `POST /api/obs/copyForMessage` `{srcPath:{service,sid,oid}, dstPath:{…}, toMid, isOriginal, reqSeq, talkMeta}` ([ENDPOINTS.md L867-L873](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/docs/ENDPOINTS.md#L867-L873)) |

### 6.3 Download

Source: [beeper client.go L962-L1104](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/line/client.go#L962-L1104).

```
GET https://obs.line-apps.com/r/<service>/<sid>/<oid>/object_info.obs[?p=<OBSPop>]
    headers: X-Line-Access <enc token>, X-Line-Application, X-Talk-Meta (E2EE)
    -> {"status":"exist"|"notexist","encodeStatus":"ing"|…}
       ("ing" means still encoding: retry about 5 times, 2 s apart)
GET https://obs.line-apps.com/r/<service>/<sid>/<oid>[/<tid e.g. "original">]
    200 = bytes, 202 = encoding incomplete, 404 = gone
```

- Video playback info: `GET <path>/playback.obs?modelName=CHROMEOS&networkType=WiFi&lang=ja`
  ([ENDPOINTS.md L896-L905](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/docs/ENDPOINTS.md#L896-L905)).
- Album previews: `GET /r/album/<sid>/<oid>/f482x482` with `X-Line-ChannelToken`, `X-Line-Mid: <chatId>` and `X-Line-Album`
  ([beeper client.go L908-L960](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/line/client.go#L908-L960)).
- Stickers: download from `stickershop.line-scdn.net`. The CDN path layout is in [line-api.md](line-api.md).

---

## 7. Feature coverage of the Chrome surface

"Gateway RPC" means the method is one of the 77 registered endpoints
([endpoints.py L51-L141](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/endpoints.py#L51-L141)).
The Native column summarises [line-api.md](line-api.md) and
[prior-art.md](prior-art.md); trust those pages for the details.

| Feature | Chrome gateway | Evidence | Native Thrift |
|---|---|---|---|
| QR login + PIN + certificate | ✅ | §3.1 | ✅ (SecondaryQrCodeLogin with `DESKTOPWIN` etc.) |
| E-mail/password login | ✅ (LSON and LSOFF) | §3.2 | ✅ |
| Token refresh (V3) | ✅ `/api/auth/tokenRefresh` | §3.5 | ✅ |
| Receive (push) | ✅ SSE | §4 | ✅ long-poll `fetchOps` / sync |
| Text send, reply, mention | ✅ `sendMessage` (`relatedMessageId`, `messageRelationType=3`, `MENTION` metadata) | [ENDPOINTS.md L160-L184](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/docs/ENDPOINTS.md#L160-L184) | ✅ |
| History, chat list | ✅ `getMessageBoxes`, `getRecentMessagesV2`, `getPreviousMessagesV2WithRequest` | §4.2 | ✅ |
| Read receipts | ✅ send `sendChatChecked`; receive op 55; `getMessageReadRange` | [ENDPOINTS.md L195-L204](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/docs/ENDPOINTS.md#L195-L204) | ✅ |
| E2EE text 1:1 and group | ✅ (white box, or pure Rust if §5.3 holds) | §5 | ✅ pure (linejs) |
| Media send/receive (image, video, audio, file), plain and sealed | ✅ | §6; [beeper LETTER_SEALING.md L106-L138](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/readme/LETTER_SEALING.md#L106-L138) | ✅ |
| Stickers: send owned packs | ✅ contentType 7 + `STKPKGID`/`STKID`/`STKVER`; owned list via `ShopService.getOwnedProductSummaries("stickershop",…)` | [CHANGELOG L28-L33](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/CHANGELOG.md#L28-L33), [ENDPOINTS.md L789-L798](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/docs/ENDPOINTS.md#L789-L798) | ✅ |
| Sticker shop / purchases | ❌ (purchases are main-device-only anyway, per [LINE Help](https://help.line.me/line/smartphone?contentId=20000132&lang=en)) | — | ❌ / limited |
| Emoji (sticon) in text | ✅ (`sticonshop`, `STICON_OWNERSHIP`); beeper implements it | [beeper sticon_send.go](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/connector/sticon_send.go) | ✅ |
| Reactions | ✅ `react` / `cancelReaction` (predefined 2–7; paid reactions limited) | [ENDPOINTS.md L229-L248](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/docs/ENDPOINTS.md#L229-L248); [beeper README L50](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/README.md#L49-L50) | ✅ |
| Unsend | ✅ `unsendMessage` (24 h limit, code 71) | [UNSENDING.md](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/UNSENDING.md#L10-L21) | ✅ |
| Location | ✅ send (OkLine, live) / receive | [CHANGELOG L21-L24](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/CHANGELOG.md#L21-L24) | ✅ |
| Contact card | ✅ contentType 13 | — | ✅ |
| FLEX send | ❌ code 11 "Incompatible app version"; receive and render only | [CHANGELOG L34-L36](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/CHANGELOG.md#L34-L36) | ❌ (bots only) |
| Groups: create, invite, kick, leave, accept, rename | ✅ `createChat` / `inviteIntoChat` / `deleteOtherFromChat` / `deleteSelfFromChat` / `acceptChatInvitation` / `updateChat` | [ENDPOINTS.md L492-L626](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/docs/ENDPOINTS.md#L492-L626) | ✅ |
| Contacts: add, block, search by ID or phone, favourites | ✅ | [ENDPOINTS.md L344-L487](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/docs/ENDPOINTS.md#L344-L487) | ✅ |
| Profile edits (name, status, picture) | ✅ `updateProfileAttributes`, `/api/obs/uploadProfile` | §6 | ✅ |
| Settings (notification-with-sub, E2EE flag, privacy) | ✅ partial (`get/updateSettingsAttributes2`) | [ENDPOINTS.md L649-L678](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/docs/ENDPOINTS.md#L649-L678) | ✅ fuller |
| **OpenChat / Square** | ❌ no SquareService on the gateway; CHRLINE: "default device CHROMEOS not support OpenChat" | [CHRLINE update_member.py L3-L4](https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/examples/sq/update_member.py#L3-L4) | ✅ (e.g. `IOSIPAD`) |
| **Voice/video calls** | ❌ the Chrome extension has no calls; only call-event notifications arrive as messages | [jo-sys.net](https://jo-sys.net/chrome-line/); [beeper handlers/call.go](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/connector/handlers/call.go) | ❌ (separate PLANET/VoIP stack, out of scope) |
| Keep memo | ❌ | [jo-sys.net](https://jo-sys.net/chrome-line/) | partial |
| Albums / notes / timeline (VOOM) | ⚠️ album previews and timeline covers only (`/api/timeline/*`, channel token); no album or note RPCs | [beeper client.go L908-L960](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/line/client.go#L908-L960) | ⚠️ via channel-token web APIs |
| Hide/remove chats, mute | ✅ `setChatHiddenStatus`, `sendChatRemoved`, `updateChat` NOTIFICATION_SETTING | — | ✅ |
| Phone notification suppression ("notify only on PC") | ✅ `updateSettingsAttributes2` NOTIFICATION_DISABLED_WITH_SUB=16 | [beeper structs.go L64-L73](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/line/structs.go#L64-L73) | ✅ |
| Link previews | ✅ LEGY `pageinfo` with `caller=LINE_CHROME` | §1.1 | ✅ |

---

## 8. Native Thrift vs Chrome gateway

> The Chrome gateway column is kept for reference only. **The service ends
> on 2027-01-26** (see the warning at the top), which by itself rules the
> surface out for line4linux-rs.

| Criterion | Native Thrift surface (`DESKTOPWIN` / `DESKTOPMAC` / `IOSIPAD` / …) | Chrome gateway surface (`CHROMEOS`) |
|---|---|---|
| **Service lifetime** | supported LINE sub-device types (PC Windows/Mac, iPad, Android tablet, Android) per [LINE Help 200001456](https://help.line.me/line/smartphone/sp?contentId=200001456&lang=ja) | **Discontinued on 2027-01-26** ([LINE Help 200001456](https://help.line.me/line/smartphone/sp?contentId=200001456&lang=ja)): not viable |
| Wire format | Thrift compact/binary over HTTPS to LEGY ([line-protocol.md](line-protocol.md)); we need a Thrift codec | JSON arrays and objects; the gateway does the Thrift. Simple codec, but i64 must be strings. |
| Login UX | QR + PIN, e-mail/password, certificate reuse | the same: QR + PIN, e-mail/password, certificate |
| **Proprietary binary dependency** | **None** known | **`ltsm.wasm` is mandatory** for `X-Hmac` on every RPC. Must be fetched at runtime and run under a wasm runtime with a custom embind shim. |
| E2EE in pure Rust | Yes: linejs implements keychain, V1/V2, group keys and media in plain TypeScript | Message crypto: likely yes, **[INFERENCE]** (§5.3), to be confirmed with one live test. Signing: no. |
| Session-slot conflict | Desktop slot: conflicts with LINE for Windows/macOS, which a Linux-only user normally does not run **[INFERENCE]**. `IOSIPAD` would conflict with a real iPad. | **Conflicts with the official LINE Chrome extension**, the *only* official LINE client on Linux. Login on either side logs the other out (§3.4). |
| Protocol stability | Desktop app versions change often; servers may reject old versions (see [line-protocol.md](line-protocol.md)) | Extension releases slowed to 1–2 per year and 3.7.2 has been current since 2026-02-25 (§1.6). This slowdown is consistent with the planned shutdown. |
| Update cost per LINE release | bump version strings; occasional IDL changes | bump the version; if the wasm changes, re-derive the import map, re-check embind, re-fetch the token |
| Feature coverage | broadest (OpenChat/Square, settings, etc.) | MVP-complete except OpenChat and calls; no FLEX send (§7) |
| Detection / ban-risk indicators | non-official client on an official device type; TLS and HTTP fingerprint differ from the real app **[UNVERIFIED]** | `X-Hmac` exists to authenticate the client. Running the real wasm passes it, but missing `Origin`, a non-Chrome TLS/HTTP2 fingerprint, header-auth SSE instead of the cookie, and extra `X-Line-Application` headers are all distinguishable **[INFERENCE]**. All of this is a ToS violation on either surface ([OkLine faq.md L197-L221](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/docs/faq.md#L197-L221)). |
| Legal / licensing for AGPL-3 | clean: only our own code | must never ship `ltsm.wasm`, `ltsmSandbox.js`, a transpilation or a memory snapshot. Runtime download is the only defensible option (§2.5). |
| Implementation effort (MVP) | Thrift codec + LEGY transport + pure E2EE: medium-high, with a full TypeScript reference (linejs) | JSON transport is low effort; wasm host + embind shim + CRX fetcher is medium; E2EE is the same as native if §5.3 holds; otherwise much higher (white box). |
| Maintenance burden | track the device version and IDL | track the extension version, the wasm and the minified glue; plus a wasm runtime dependency (`wasmtime` is large) |
| Prior-art maturity | **linejs**: actively maintained TypeScript (2026-12-02), MIT; CHRLINE: Python, unmaintained since 2023 | **beeper/line**: production Matrix bridge (Go, active 2026-12); **OkLine**: Python, 2026-09, Node bridge. Both depend on LINE's binary. |

### Recommendation

> **Recommendation: build line4linux-rs on the Native Thrift surface. Do not
> implement a Chrome gateway backend.** LINE for Chrome ends on 2027-01-26.
> The analysis above is kept only as reference material.

Reasons, in order of weight:

1. **End of service.** LY Corporation discontinues LINE for Chrome and LINE for
   Whale on 2027-01-26
   ([LINE Help 200001456](https://help.line.me/line/smartphone/sp?contentId=200001456&lang=ja),
   [ケータイ Watch](https://k-tai.watch.impress.co.jp/docs/news/2158838.html)).
   Any `CHROMEOS` backend would stop working weeks after it shipped.
2. **No proprietary code in the critical path.** Every Chrome-gateway request
   needs LINE's white-box `ltsm.wasm`. In an AGPL-3 project it could only be
   downloaded and executed at runtime, behind a non-trivial embind shim. The
   Native surface has no such dependency.
3. **E2EE and features.** Native E2EE is proven in pure code (linejs), and the
   native surface also covers OpenChat. It is also the basis of the most
   up-to-date reference client.
4. *(Moot after 2027-01-26)* The `CHROMEOS` slot would also have conflicted
   with the official Chrome extension, which is today the only official LINE
   client on Linux (§3.4).

What remains useful from this page for the native implementation:

- the JSON shapes of structs and arguments (they mirror the Thrift IDL field names);
- the error and TalkException codes;
- the login state machines (§3);
- the token V3 refresh schedule (§3.5);
- the OpType handling (§4.1);
- the E2EE recipes and the keychain check (§5.3, which applies directly to the native surface);
- the OBS upload/download, `X-Talk-Meta` and sealed-media details (§6).

Do not build the `chrome-gw` feature, the CRX fetcher or the wasm host.

**Owner decisions (2026-12-03)** that this page's analysis feeds into:

- Device identity: **native `DESKTOPWIN`**, copying the official LINE for
  Windows client's values (app version, system name/version; see
  [line-protocol.md](line-protocol.md)).
- Login: **QR code + PIN only** in the MVP. No e-mail/password login and no
  password storage.

---

## 9. Implementation notes for line4linux-rs

These notes are reference only: no Chrome backend will be built (the service
ends 2027-01-26). The table below maps what this page documents onto the
canonical crate layout for the **native `DESKTOPWIN`** backend.

| Crate | Role | What from this page lands there |
|---|---|---|
| `crates/line-core` | shared domain types only (no I/O) | `Mid`, `MessageId` (i64), `Revision`, `OpType`, `ContentType`, `ToType`, the TalkException code enum (§1.4), `Message`/`Operation` model types, `E2EEKeyId` |
| `crates/line-protocol` | codecs, transport, crypto | the Thrift codec (native; the JSON shapes in §1.3/ENDPOINTS mirror the IDL field names); the LEGY HTTP transport on `reqwest`; crypto on `aws-lc-rs`: X25519 login key, the keychain unwrap and confirm-hash recipes (§5.3), Letter Sealing V1/V2, HKDF `FileEncryption` media sealing (§6.2), and the `X-Talk-Meta` Thrift blob (§6.1) |
| `crates/line-api` | typed RPCs and login | the SecondaryQrCodeLogin state machine with PIN and certificate reuse (§3.1, QR only); token V3 refresh with the 10202-style retry policy and single-flight (§3.5); history and read-receipt RPCs (§4.2); OBS client: encrypted token, `object_info.obs` preflight, plain `/r/talk/m/<id>` vs sealed `emi/emv/ema/emf` uploads, `__ud-preview` (§6) |
| `crates/line-service` | engine, storage, keyring | receive loop with a persisted revision cursor, `fullSync` handling and re-seed on error (the §4.1 semantics, applied to native long-poll/sync); E2EE manager (peer/group key negotiation, LSOFF fallback to plain, group key bootstrap, §5.2); proactive token renewal; SQLite (revision cursor, message cache); Secret Service (access/refresh token, certificate, raw E2EE private keys). **No password is ever stored.** |
| `crates/line-ipc` | Unix socket + `postcard` | daemon ↔ GUI messages (login QR URL and PIN display, incoming ops, send requests); nothing gateway-specific |
| `app/line-daemon` | hosts `line-service` | owns the network session and the receive loop; reconnect backoff (§4.1 timing values as a starting point) |
| `app/line-gui` | thin client over `line-ipc` | renders the QR (`callbackUrl` + `?secret=…&e2eeVersion=1`, §3.1) and the PIN; no protocol logic |
| `crates/mocked-server` | test double | native-surface emulator. Reuse the error-injection ideas: auth kick-out (codes 1/7/8), 119 refresh-and-replay, 410 poll timeouts, `fullSync` |

Not carried over: the JSON gateway codec, `X-Hmac`, the wasm host, the CRX
fetcher, and SSE.

Dependency notes for the workspace `Cargo.toml` (as of 2026-12-03); these
apply to the native backend too:

- **reqwest 0.13**:
  - `default-features = false` drops **`http2`**. Whether LINE for Windows
    talks HTTP/2 to LEGY is covered in [line-protocol.md](line-protocol.md).
  - `query` and `form` became opt-in features in 0.13
    ([reqwest v0.13.0 release](https://github.com/seanmonstar/reqwest/releases/tag/v0.13.0)).
- **Missing crates**: `serde`/`serde_json` (still useful for OBS JSON and
  `X-Obs-Params`) and `base64`. `wasmtime` and `zip` are **not** needed.
- **aws-lc-rs** covers SHA-256, HMAC, HKDF, AES-GCM/CBC/CTR/ECB and X25519.
  RSA PKCS#1 v1.5 was only needed for e-mail login, which is out of the MVP.
- `uuid` (v4) is already present: use it for OBS `reqid-<uuid>`.
- `[workspace.package] license = "AGPL-3"` is not a valid SPDX id; it should
  be `"AGPL-3.0-only"` or `"AGPL-3.0-or-later"` (owner/integrator decision).

---

## 10. Open questions / risks

> All questions below are **reference-only**. The Chrome surface is out of
> scope (service ends 2027-01-26, native `DESKTOPWIN` chosen), so none of them
> block line4linux-rs. Q1 has a native counterpart: the same keychain recipe
> must be verified on a native `DESKTOPWIN` QR login (see [e2ee.md](e2ee.md)).
> The former question about e-mail login and password storage is resolved:
> QR + PIN only, no password storage.

1. **Keychain envelope (§5.3).** Does the Chrome-surface `encryptedKeyChain`
   decrypt with the linejs recipe when we supply our own X25519 login key? If
   yes, the only proprietary dependency is `X-Hmac`. If no, Chrome-surface
   E2EE needs the white box for every message.
2. **Export-blob format** of `E2EEKey.exportKey()` (raw 32 bytes or wrapped)
   **[UNVERIFIED]**.
3. **Minified import mapping.** Can it be derived automatically from each new
   `ltsmSandbox.js`? A changed wasm build could otherwise break the shim
   silently.
4. **Version tolerance.** How long the server accepts an older
   `X-Line-Chrome-Version` / HMAC version after a release **[UNVERIFIED]**.
5. **Fingerprinting.** Whether LINE flags non-Chrome TLS/HTTP2 fingerprints, a
   missing `Origin`, or header-auth SSE **[UNVERIFIED]**. There are no public
   reports of bans specific to OkLine or beeper.
6. **The SSE ping interval** and whether default events can carry operation
   arrays **[UNVERIFIED]**.
7. **Legal.** Even runtime download and execution of `ltsm.wasm` to
   impersonate the extension circumvents an authentication measure. The owner
   should judge the risk; this page is not legal advice.
8. **Slot semantics.** Whether a `CHROMEOS` login also displaces anything else
   (e.g. a second Chrome profile) is beyond what beeper's single-slot note
   states.

---

## Sources

| Source | Contribution |
|---|---|
| [NiceDayZc/OkLine @ 2e34379](https://github.com/NiceDayZc/OkLine/tree/2e3437977368802edcc2219798b9d5333665ebca) (MIT) — `docs/{architecture,ENDPOINTS,authentication,qr-login,e2ee,receiving-events,media,faq}.md`, `okline/{transport,hmac_signer,auth,operations,endpoints,e2ee,obs,enums}.py`, `okline/ltsm/{ltsm_bridge.js,ltsmSandbox.js,ltsm.wasm}`, `scripts/check_extension_update.py`, `CHANGELOG.md` | endpoint registry and argument shapes; envelope and error codes; header scoping; X-Hmac derivation; sandbox command protocol; login flows; token lifecycle; SSE parameters and events; OBS auth; sealed media; drift checker; version history. The bundled `ltsmSandbox.js` and `ltsm.wasm` were read locally (not copied) for the `qU` enum, the origin map and the embind names. |
| [beeper/line @ 6ea0619](https://github.com/beeper/line/tree/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7) (MIT) — `pkg/line/{client,sse,qr,structs,errors}.go`, `pkg/line/password/password.go`, `pkg/runner.go`, `pkg/ltsm/{runtime,embind,mem,mix,group_key,crypto,wbc_generated}.go`, `pkg/e2ee/manager.go`, `pkg/connector/{sync,client,login_qr,media,e2ee_keys,auth_recovery}.go`, `README.md`, `AGENTS.md`, `readme/LETTER_SEALING.md`, `UNSENDING.md`, `scripts/line-{cdp,chrome}-capture.*` | production behaviour: LSON/LSOFF login, LF1/JQ, confirmE2EELogin, token refresh, the single-Chrome-session warning, SSE handling, OBS upload/download and X-Talk-Meta, the wasm → C → Go transpilation approach, the embind host, the hybrid Go/WASM E2EE, error classifiers, capture tooling (CDP + net-log) |
| [2manslkh/line-api @ 1fd8758](https://github.com/2manslkh/line-api/tree/1fd87589a1dcff179ca4944e97d3d9e20eccfb3f) (no license, cited only) — `README.md`, `src/hmac/signer.js`, `src/chrome_client.py`, `examples/bruteforce_kdf_v2.py`, `lstm.wasm`, `lstmSandbox.js` | a 3.7.1-era build (same wasm and token as 3.7.2); the failed standard-KDF brute force; QR state-machine notes; token lifetime anecdote; fetchOps attempt |
| [clins1994 gist "LINE Chrome Net-Export Report" (2026-03-16)](https://gist.github.com/clins1994/d7af75d96695d21db31532631fe5aa59) | real extension 3.7.2 traffic: exact headers including `origin` and `cookie: lct`, i64-as-string requests, the full LSOFF login, QR createSession/createQrCode responses, SSE event samples, error bodies for codes 1/5/89/98, LSON → LSOFF send behaviour |
| [evex-dev/linejs @ d97c818](https://github.com/evex-dev/linejs/tree/d97c818462528db0cee6bd93997fcf519cedbf6c) (MIT) — `packages/linejs/base/e2ee/mod.ts`, `base/core/utils/devices.ts` | pure keychain decryption and device-secret recipe (the basis of §5.3); CHROMEOS commented out as a device type |
| [DeachSword/CHRLINE @ 3ee3206](https://github.com/DeachSword/CHRLINE/tree/3ee320668e2da6fc04b50e2054b880e86d23434d) (BSD-3) — `CHRLINE/config.py`, `examples/sq/update_member.py` | historic native-Thrift CHROMEOS use (app version 3.0.3); "CHROMEOS not support OpenChat" |
| [Chrome Web Store: LINE](https://chromewebstore.google.com/detail/line/ophjlpahpchlmihnnnihgmmeilfjmjjc) | current version 3.7.2, updated 2026-02-25, publisher LY Corporation |
| [chrome-stats.com version list](https://chrome-stats.com/d/ophjlpahpchlmihnnnihgmmeilfjmjjc/download), [crx4chrome](https://www.crx4chrome.com/crx/77589/) | release dates 2.3.9 → 3.7.2 (update cadence); extension permissions |
| [LINE Help: main and sub devices](https://help.line.me/line/smartphone?contentId=20000132&lang=en) | Chrome browser as its own sub-device type; sub-device limitations |
| [jo-sys.net: two LINE accounts on one PC](https://jo-sys.net/chrome-line/) | LINE for Windows and LINE for Chrome can be logged in at the same time; no calls or Keep in the Chrome version |
| [LINE Help 200001456 "【終了】Chrome版およびWhale版LINE" (updated 2026-11-24)](https://help.line.me/line/smartphone/sp?contentId=200001456&lang=ja) | official notice: LINE for Chrome and Whale end on 2027-01-26; remaining sub-device options; existence of the Whale build |
| [ケータイ Watch, 2026-11-24](https://k-tai.watch.impress.co.jp/docs/news/2158838.html) | press coverage of the announcement; original end date 2025-09-22, postponed to the first half of 2026 |
| [reqwest v0.13.0 release notes](https://github.com/seanmonstar/reqwest/releases/tag/v0.13.0) | `query`/`form` now opt-in; TLS defaults (dependency notes) |
