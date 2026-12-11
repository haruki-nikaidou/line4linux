# line-api contract and errors

`line-api` is the typed LINE service surface the engine (`line-service`) consumes: login, token
refresh and logout, the TalkService/SyncService calls, and the E2EE key RPCs, plus `ApiError`, the
one error type they return. Code: `crates/line-api/src/`. The crate holds the contract, a
scripted fake, the [call layer](#call-layer-line_apicall) over the byte-level
[`RpcTransport`](transport.md) ([#34](https://github.com/haruki-nikaidou/line4linux/issues/34)),
and [`LineClient`](#lineclient-line_apiclient), the implementation of the three traits on it
(issues [#35](https://github.com/haruki-nikaidou/line4linux/issues/35)–[#37](https://github.com/haruki-nikaidou/line4linux/issues/37)),
with the [OBS token fallback](#obssession-line_apiobs) of
[#38](https://github.com/haruki-nikaidou/line4linux/issues/38).

Research this page is based on:
[line-api.md §1.4](../prepare/line-api.md#14-reqseq--seq),
[§3](../prepare/line-api.md#3-authentication-and-login),
[§4](../prepare/line-api.md#4-messenger-rpc-catalogue),
[§6](../prepare/line-api.md#6-errors-recovery-rate-limits) and
[§8](../prepare/line-api.md#8-implementation-notes-for-line4linux-rs);
[line-protocol.md §1.3](../prepare/line-protocol.md#13-results-and-service-exceptions) and
[§3.3](../prepare/line-protocol.md#33-status-wrapping-x-lpv-x-lc-and-http-statuses).

## Conventions

- **Async traits** use the `async_trait` macro (owner decision), and so do their implementations:
  `async fn` methods returning `Result<T, ApiError>`, boxed `Send` futures. Consumers are generic
  over them. `LineApi` is the blanket union of the three traits.
- **No token arguments on Talk/E2EE calls.** Implementations read the session's current access
  token from the [token store](#call-layer-line_apicall), which adopts `x-line-next-access`.
  Refresh and report take the token they act on.
- **Types.** Entities that map without engine state come back as `line-core` types (`Profile`,
  `Contact`, `Chat`, `ChatId`, `Mid`, `MessageId`). Messages, message boxes, read ranges, media
  flows, sync responses (raw `Operation`s) and E2EE keys stay generated
  [`line_protocol::idl`](thrift.md) types: turning a message into a `line_core::Message` needs
  the engine's keys (sealed `chunks`) and our mid (the chat-id rule), and `line-core` has no key
  types. Arguments use the `line-core` id types where they exist.
- **Secrets** (tokens, certificate, QR URL, PIN) are `Redacted<String>`; private keys are
  `line_protocol::e2ee::Secret32` (zeroized, redacting `Debug`). Generated types print their
  contents, so a `Message` is never logged.
- **No automatic retries** apart from the single replay after a token refresh (119) that the
  call layer does. Everything else is the caller's decision, guided by the `ApiError` class.

## Call layer (`line_api::call`)

```rust
pub fn request<A: Method>(args: &A) -> RpcRequest;            // no x-line-access yet
pub async fn send<A: Method, T: RpcTransport>(transport: &T, context: CallContext,
                                              request: RpcRequest) -> Sent<A::Success>;
pub struct Sent<S> { pub result: Result<S, ApiError>, pub next_access: Option<Redacted<String>> }

#[async_trait] pub trait TokenSink: Send + Sync {        // the engine: the keyring
    async fn persist(&self, access_token: &Redacted<String>);
}
#[async_trait] pub trait TokenRefresher: Send + Sync {   // #36: `refresh` on the refresh path
    async fn refresh(&self) -> Result<Redacted<String>, ApiError>;
}
pub struct TokenStore;   // new(token, sink), current() -> Arc<Redacted<String>>, replace(token).await
pub struct RpcClient<T, R>;   // new(transport, Arc<TokenStore>, refresher), tokens()
impl RpcClient<T: RpcTransport, R: TokenRefresher> {
    pub async fn call<A: Method>(&self, context: CallContext, args: &A) -> Result<A::Success, ApiError>;
}
```

**`send`** is one request without token logic: login (the QR session id as `x-line-access`,
long-poll holds) and the refresh RPC use it. It decodes the `<method>_result` struct
([line-protocol.md §1.3](../prepare/line-protocol.md#13-results-and-service-exceptions)):

- field 0 → the return value; an empty struct → `()` for `void` methods and
  `Protocol(DecodeError::MissingResult)` for any other, never a default value;
- field 1 → the exception the request's **endpoint** declares
  ([table](thrift.md#declared-exception-per-endpoint)), classified in `context`;
- a non-200 status, a transport error or an undecodable body → classified in `context`.

`next_access` is the response's `x-line-next-access`, also when the call failed after the
response head arrived (`TransportError::next_access()`).

**`TokenStore`** holds the session's access token in an `ArcSwap`: reads are lock-free.
`replace` persists the token through the `TokenSink` and installs it afterwards, one change at a
time, so no request carries a token that is not stored yet. A token equal to the current one is
ignored. When responses rotate the token concurrently, the one that arrives last wins
(linejs and CHRLINE adopt the header the same way,
[line-api.md §9 item 4](../prepare/line-api.md#9-open-questions--risks)). A failing sink cannot
stop the change: the server may already have revoked the old token.

**`RpcClient::call`** is a session call; `context` is `Session` for `getProfile` and logout,
`Talk` otherwise:

1. Send with the current token. A rotated token is persisted and installed before `call`
   returns, whatever the outcome (any response may carry it, a fault too).
2. On `Retryable(RefreshToken)` (119, or HTTP 400/401/403): refresh through the
   `TokenRefresher` under the store's lock, unless the token already changed since the request
   was sent (concurrent refusals of one token refresh once). The new token is persisted and
   installed like a rotated one.
3. Replay the same encoded request **once** with the new token and return its result as it is,
   a second `Retryable(RefreshToken)` included.

A failed refresh is returned instead and nothing is replayed: a refused refresh (`1000`, or
400/401/403 on the refresh path) is `LoggedOut`; a transient failure (`Transport`,
`Retryable(BackOff)`) keeps the old token
([§3.6](../prepare/line-api.md#36-refresh-accesstokenrefreshservice)). The refresher runs while
the store is locked, so it issues its RPC with `send`, never with `RpcClient::call`. Every other
class is returned without a retry; `NOT_AUTHORIZED_DEVICE` (8) is `LoggedOut` at once.

`tests/call.rs` runs these rules over `LegyTransport` against `mocked-server`, whose
`services::token_refresh()` serves `refresh` from its token registry: 119 → refresh → one
replay, a refused replay, concurrent refusals, a revoked refresh token, a rotated token
persisted before the next request (also from a failed call), 8, each rate-limit signal (4, 35,
58, 101, HTTP 429 and 5xx) and must-upgrade by context.

## `AuthApi` (`line_api::auth`)

```rust
#[async_trait]
pub trait AuthApi: Send + Sync {
    type LoginSession: Send + 'static;
    async fn begin_login(&self, certificate: Option<Redacted<String>>)
        -> Result<LoginProgress<Self::LoginSession>, ApiError>;
    async fn continue_login(&self, session: Self::LoginSession)
        -> Result<LoginProgress<Self::LoginSession>, ApiError>;
    async fn refresh(&self, refresh_token: &Redacted<String>) -> Result<Tokens, ApiError>;
    async fn report_refreshed_token(&self, access_token: &Redacted<String>) -> Result<(), ApiError>;
    async fn logout(&self) -> Result<(), ApiError>;   // logoutV2, else logoutZ
}

pub enum LoginProgress<S> {
    ShowQr { url: Redacted<String>, session: S },
    Waiting { session: S },
    ShowPin { pin: Redacted<String>, session: S },
    Persist { credentials: Box<LoginCredentials>, session: S },
    Done { profile: Profile },
}
pub struct LoginCredentials { pub mid: Mid, pub certificate: Redacted<String>, pub tokens: Tokens,
                              pub key_chain: Option<line_protocol::e2ee::KeyChain> }
pub struct Tokens { pub access_token: Redacted<String>, pub refresh_token: Option<Redacted<String>>,
                    pub refresh_at: Option<Timestamp>, pub retry_policy: Option<RetryPolicy> }
pub struct RetryPolicy { pub initial_delay: Duration, pub max_delay: Duration,
                         pub multiplier: f64, pub jitter_rate: f64 }
impl RetryPolicy {
    pub const DEFAULT: RetryPolicy;                       // 1 s, max 60 s, ×1.5, jitter 0.1
    pub fn delay(&self, attempt: u32, unit: f64) -> Duration;
    pub fn jittered(&self, attempt: u32) -> Duration;     // delay with a random unit
}
```

`KeyChain` is the [E2EE contract](e2ee.md#login-key-hand-over-qr--pin)'s type (`Clone`; private
keys are `Secret32`). `RetryPolicy::DEFAULT` is line-rs's default
([`request/mod.rs` L654-L660](https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/src/request/mod.rs#L654-L660))
and applies when the server sends no usable policy; `delay(attempt, unit)` is
`min(initial × multiplier^attempt, max) × (1 + jitter_rate × unit)` with `unit` in `[-1, 1]`;
`jittered(attempt)` draws `unit` at random (the proactive refresh and the
[sync loop](service.md#syncloop-the-sync-task) back off with it).

Login is QR + PIN only (owner decision; no password handling). The engine drives it one step at
a time ([line-api.md §3.2](../prepare/line-api.md#32-qr-login-forsecure-current-needed-for-line-26)):

| Call | RPCs | Returns |
|---|---|---|
| `begin_login(saved certificate)` | `createSession`, `createQrCodeForSecure`; QR URL with our ephemeral `secret` (steps 1–3) | `ShowQr` → engine emits `LoginStep::Qr` |
| `continue_login` after `ShowQr` | one `checkQrCodeVerified` long-poll; then `verifyCertificate` (always, with the saved certificate or none) and `qrCodeLoginV2ForSecure`, or `createPinCode` (steps 4–6, 8–10) | `Waiting`, `Persist` (certificate accepted), or `ShowPin` → `LoginStep::Pin` |
| `continue_login` after `ShowPin` | one `checkPinCodeVerified` long-poll, then `qrCodeLoginV2ForSecure` and the keychain hand-over (steps 7–10) | `Waiting` or `Persist` |
| `continue_login` after `Persist` | install the token, `getProfile`, compare our key with `getE2EEPublicKeys` (step 11, [e2ee contract](e2ee.md#login-key-hand-over-qr--pin)) | `Done` → `LoginStep::Done` |

Invariants:

- **Persist before profile.** The engine stores `LoginCredentials` in the keyring when it gets
  `Persist`, before the next step calls `getProfile`, so a failure there keeps them (§3.2 step 11).
- **No retry.** Any `Err` ends the attempt and drops the session; the user starts a new login.
  `Waiting` (a long-poll window ended: timeout, 408, 410) is not a retry: the engine keeps showing
  the QR code or PIN and continues. After `longPollingMaxCount` windows the step fails with
  `LoginExpired`. Dropping the session abandons the attempt.
- **No new identity key.** `key_chain` is `None` when `metaData` carried no keychain; the session
  then runs without E2EE and the user is told. `registerE2EEPublicKey` is never called.
- `Tokens.refresh_token` is always set after login; after `refresh` it is set only when the
  server rotated it, and must then be stored ([§3.6](../prepare/line-api.md#36-refresh-accesstokenrefreshservice)).
  `refresh_at` is `tokenIssueTimeEpochSec + durationUntilRefreshInSec`, for the engine's proactive
  refresh.

## `TalkApi` (`line_api::talk`)

| Method | RPC ([§4](../prepare/line-api.md#4-messenger-rpc-catalogue)) | Returns |
|---|---|---|
| `get_profile()` | `getProfile` | `line_core::Profile` |
| `get_all_contact_ids()` | `getAllContactIds` | `Vec<Mid>` |
| `get_contacts(&[Mid])` | `getContactsV2`, chunked at 100 | `Vec<line_core::Contact>` |
| `get_all_chat_mids()` | `getAllChatMids` | `ChatMids { member, invited }` |
| `get_chats(&[ChatId])` | `getChats`, chunked at 100 | `Vec<line_core::Chat>` |
| `get_message_boxes(idl::MessageBoxListRequest)` | `getMessageBoxes` | `idl::MessageBoxList` |
| `get_recent_messages(&ChatId, count: u16)` | `getRecentMessagesV2` | `Vec<idl::Message>` |
| `get_previous_messages(&ChatId, MessageAnchor, count)` | `getPreviousMessagesV2WithRequest` | `Vec<idl::Message>` |
| `send_message(ReqSeq, idl::Message)` | `sendMessage` | server copy, `idl::Message` |
| `unsend_message(ReqSeq, MessageId)` | `unsendMessage` | `()` |
| `react(ReqSeq, MessageId, PredefinedReaction)` / `cancel_reaction(ReqSeq, MessageId)` | `react` / `cancelReaction` | `()` |
| `send_chat_checked(ReqSeq, &ChatId, last: MessageId)` | `sendChatChecked` (chat = group mid or peer mid) | `()` |
| `get_read_ranges(&[ChatId])` | `getMessageReadRange` | `Vec<idl::TMessageReadRange>` |
| `determine_media_flow(&ChatId)` | `determineMediaMessageFlow` | `idl::DetermineMediaMessageFlowResponse` |
| `get_last_op_revision()` | `getLastOpRevision` | `i64` |
| `sync(idl::SyncRequest)` | one `/SYNC4` long-poll | `Option<idl::SyncResponse>`; `None` = idle `410`, poll again at once |

`MessageAnchor { delivered_at: Timestamp, id: MessageId }` is `MessageBoxV2MessageId`. Dropping
a `sync` future cancels the poll. Persisting revisions is the engine's job
([line-protocol.md §5.3](../prepare/line-protocol.md#53-revision-bookkeeping)). `Arc<T>`
implements `TalkApi` for every `T: TalkApi`, so one client serves the sync loop and every other
caller.

## `E2eeKeyApi` (`line_api::e2ee`)

`get_own_public_keys`, `get_public_key(&Mid, key_version, key_id)`, `negotiate_public_key(&Mid)`,
`get_last_public_keys(&ChatId) -> BTreeMap<Mid, idl::E2EEPublicKey>`,
`get_group_shared_key(&ChatId, key_version, group_key_id)`,
`get_last_group_shared_key(&ChatId, key_version)` and
`register_group_key(GroupKeyRegistration { key_version, chat, members, key_ids, encrypted_shared_keys })`
([§4.6](../prepare/line-api.md#46-e2ee-key-rpcs-names-and-purpose-only)). There is no
`registerE2EEPublicKey`: this client never registers or rotates identity keys (hard rule 6).
`Arc<T>` implements `E2eeKeyApi` for every `T: E2eeKeyApi`, like `TalkApi`.

## Request sequence numbers (`line_api::req_seq`)

```rust
#[async_trait]
pub trait ReqSeqSource: Send + Sync {          // implemented by the engine
    type Error: std::error::Error + Send + Sync + 'static;
    async fn issue(&self) -> Result<i32, Self::Error>;
}
pub struct ReqSeq(/* private */);              // Copy; ReqSeq::next(&source).await?, get()
pub struct MemoryReqSeqSource;                 // in-memory, tests only; ReqSeqExhausted at i32::MAX
```

`ReqSeq` can only come from a source, and every mutating `TalkApi` method takes one. A source
persists each value before returning it, issues strictly increasing values and fails instead of
wrapping ([§1.4](../prepare/line-api.md#14-reqseq--seq)). Take a fresh `ReqSeq` per request; the
only reuse is resending the same message (the 119 replay, or re-encrypting after an E2EE key
error, [§4.4](../prepare/line-api.md#44-messages)).

## Owned sticker and emoji products (`line_api::shop`)

ShopService `getOwnedProductSummaries` (`/TSHOP4`) lists what the user owns, per shop:
`STICKER_SHOP` (`"stickershop"`) or `STICON_SHOP` (`"sticonshop"`)
([line-api.md §4.11](../prepare/line-api.md#411-sticker-and-emoji-packages-the-user-can-send-shopservice)).
`ShopApi` is the call; `LineClient` implements it (session call in `CallContext::Talk`, so
`ShopException`s follow `classify_shop`), `Arc<T>` delegates, and `FakeLineApi` scripts it
(`Script::owned_products`, `ApiCall::GetOwnedProducts { shop, offset, country }`):

```rust
pub const OWNED_PAGE_SIZE: i32 = 1000;
#[async_trait]
pub trait ShopApi: Send + Sync {
    /// getOwnedProductSummaries(shop, offset, OWNED_PAGE_SIZE, Locale { "ja", country })
    async fn get_owned_products(&self, shop: &str, offset: i32, country: Option<&str>)
        -> Result<idl::ProductSummaryList, ApiError>;
}
```

`country` is the profile's `regionCode` (`Profile::region_code`), left out when unknown. The
mapping from the summaries to the picker's `line-core` types is pure:

```rust
pub fn sticker_package(product: &idl::ProductSummary, now: Timestamp) -> Option<StickerPackage>;
pub fn emoji_package(product: &idl::ProductSummary, emojis: Vec<String>, now: Timestamp)
    -> Option<EmojiPackage>;
```

- `sticker_package` expands `stickerIdRanges` in order (at most `MAX_STICKERS_PER_PACKAGE`,
  1000), takes `STKVER` from `latestVersion`, `STKHASH` from `stickerHash` and the
  `StickerKind` (`STKOPT`) from `stickerResourceType`. It returns `None` for a product that is
  not a sticker package, expired (`validUntil` at or before `now`; `-1` never expires), of type
  `NAME_TEXT` or `PER_STICKER_TEXT` (their stickers need per-user text this client does not
  send), of an unknown type, or with missing or malformed ranges.
- `emoji_package` takes the emoji ids from the product's CDN `meta.json` `orders`, because the
  summary lists none.

## `ApiError` and classification (`line_api::error`)

```rust
pub enum ApiError {
    LoggedOut { reason: LogoutReason }, MustUpgrade, NotCapable, RateLimited(RateLimit),
    E2ee { code: ErrorCode }, Retryable(Retry), InvalidRequest { code: Option<ErrorCode> },
    NotFound { code: ErrorCode }, LoginRejected { code: Option<SecondaryQrCodeErrorCode> },
    LoginExpired, Transport(TransportError), Protocol(DecodeError),
    KeyHandOver(KeyHandOverFailure),
}
pub enum KeyHandOverFailure { KeyGeneration, Keychain, Mismatch }
pub enum RateLimit { Code(ErrorCode), Http { status: u16 } }
pub enum Retry { RefreshToken, RefreshMediaFlow, Once, BackOff, PollAgain, Later }
pub enum CallContext { Login, TokenRefresh, Session, Talk }
pub enum CallFailure { Transport(TransportError), Decode(DecodeError), Exception(ServiceException) }
pub fn classify(context: CallContext, failure: CallFailure) -> ApiError;
```

`classify` is pure. `CallContext::Session` covers `getProfile` (also the one right after login)
and logout; `Talk` every other TalkService, SyncService or ShopService call. Messages never
contain the server's free-text `reason`. Rules, first match wins
([§6.2](../prepare/line-api.md#62-common-errorcode-values-and-what-to-do)–[§6.5](../prepare/line-api.md#65-rate-limits-and-ban-risk),
[§3.6](../prepare/line-api.md#36-refresh-accesstokenrefreshservice),
[§4.10](../prepare/line-api.md#410-device-gating-api-method-not-capable),
[§4.11](../prepare/line-api.md#411-sticker-and-emoji-packages-the-user-can-send-shopservice)):

| Input | Context | `ApiError` |
|---|---|---|
| `TransportError::Status` 408, 410 | any | `Retryable(PollAgain)` |
| status 429, 500–599 | any | `RateLimited(Http)` |
| status 400, 401, 403 | `Session`, `Talk` | `Retryable(RefreshToken)` |
| status 400, 401, 403 | `TokenRefresh` | `LoggedOut(Unauthorized)` |
| any other transport failure (timeout, connection, unparsable, gateway, `ResponseTooLarge`, other status) | any | `Transport` |
| `DecodeError` (incl. `TooLarge` and `TApplicationException`) | any | `Protocol` |
| `TalkException` code name or `reason` exactly `NOT_AUTHORIZED_DEVICE` (8), `AUTHENTICATION_DIVESTED_BY_OTHER_DEVICE`, `V3_TOKEN_CLIENT_LOGGED_OUT`, `DEVICE_LOSE`, `IDENTIFY_MODIFIED`, `DELETED_ACCOUNT`; `reason` starting with `suspended` | any | `LoggedOut` |
| `reason` `EXPIRED`, `LOG_OUT`, `REVOKE` | `Session`, `TokenRefresh` | `LoggedOut` |
| code 1 `AUTHENTICATION_FAILED` | any | `LoggedOut(AuthenticationFailed)` |
| code 7 `NOT_AVAILABLE_USER` | `Session`, `TokenRefresh` | `LoggedOut(NotAvailableUser)` |
| `reason` contains "API method not capable" (any case) | any | `NotCapable` |
| 119 `MUST_REFRESH_V3_TOKEN` | any | `Retryable(RefreshToken)` |
| 122 `REFRESH_MEDIA_FLOW` / 115 `SHOULD_RETRY` | any | `Retryable(RefreshMediaFlow)` / `Retryable(Once)` |
| 11 `INCOMPATIBLE_APP_VERSION`, 50 `MUST_UPGRADE` | `Login`, `Session` | `MustUpgrade` |
| 11, 50 | `Talk` | `NotCapable` (11 also answers Flex sends) |
| 117 `NOT_AVAILABLE_API` **[INFERENCE from the name]** | any | `NotCapable` |
| 4, 35, 58, 101 (`EXCESSIVE_ACCESS`, `ABUSE_BLOCK`, `CONGESTION_CONTROL`, `SERVER_BUSY`) | any | `RateLimited(Code)` |
| 5, 25, 26, 64, and 7 outside session calls | any | `NotFound` |
| any `E2EE_*` code (81–92, 94, 97–100) | any | `E2ee` |
| any other code / no code | any | `InvalidRequest { code }` |
| `SecondaryQrCodeException` 101 `APP_UPGRADE_REQUIRED` | any | `MustUpgrade` |
| other `SecondaryQrCodeException` (e.g. 3 `NOT_ALLOWED_QR_CODE_LOGIN`) | any | `LoginRejected { code }` |
| `AccessTokenRefreshException` 1000 `INVALID_REQUEST` / 1001 `RETRY_REQUIRED` / other | any | `LoggedOut(RefreshRejected)` / `Retryable(BackOff)` / `InvalidRequest { code: None }` |
| `ShopException` whose `reason` contains "API method not capable" (any case) | any | `NotCapable` |
| `ShopException` 16897 `AUTHENTICATION_FAILED` **[INFERENCE: an expired token]** | any | `Retryable(RefreshToken)` |
| `ShopException` 20737 `INTERNAL_SERVER_ERROR`, 20738 `SERVICE_IN_MAINTENANCE_MODE`, 20739 `SERVICE_UNAVAILABLE` | any | `Retryable(Later)` |
| other `ShopException` | any | `InvalidRequest { code: None }` |

`LogoutReason::kick_reason()` gives the `line_core::KickReason`: `DivestedByOtherDevice` →
`OtherDevice`; `NotAuthorizedDevice`, `TokenLoggedOut`, `DeviceLose`, `Expired`, `LogOut`,
`Revoke`, `RefreshRejected` → `Revoked`; `AuthenticationFailed`, `NotAvailableUser` →
`Other { code: Some(1 | 7) }`; the rest (including `NoSession`) → `Other { code: None }`.
`LogoutReason::NoSession` is never classified from a server answer: `LineClient` returns it for
a call without an installed session.

### `ApiError` → user-visible state

What the engine does with each class, and what the GUI then shows. The `AppError` column is
`impl From<ApiError> for AppError`; the last column is `ApiError::login_failure() ->
LoginFailure` (every row without an entry there is `Network`); the other columns are engine
behaviour ([service.md](service.md#engine-line_serviceengine)).

| `ApiError` | Engine action | `SessionState` | Request fails with `AppError` | During login: `LoginStep::Error(..)` |
|---|---|---|---|---|
| `LoggedOut { reason }` | stop sync and sends, drop the tokens, keep the database | `Kicked { reason: reason.kick_reason() }` | `NotLoggedIn` | — |
| `MustUpgrade` | tell the user and stop; no automatic retry (§8.3) | `UpgradeRequired` | `UpgradeRequired` | `UpgradeRequired` |
| `NotCapable` | hide the feature | unchanged | `Unsupported` | — |
| `RateLimited(_)` | back off for minutes; stop sending after `ABUSE_BLOCK`; sync shows `SyncState::Offline` | unchanged | `RateLimited`; outbox `SendFailure::RateLimited` | `Network` |
| `E2ee { code }` | E2EE send policy: re-negotiate/re-encrypt with the same `ReqSeq`, or ask for plaintext consent once per chat | unchanged | `Server { code }`; outbox `AwaitingConsent` or `Rejected { code }` | — |
| `Retryable(RefreshToken)` | the call layer refreshes and replays once; a refused refresh is `LoggedOut` | unchanged | `Network` if it still fails | — |
| `Retryable(RefreshMediaFlow \| Once)` | retry once | unchanged | `Network` if it still fails | — |
| `Retryable(BackOff)` | retry the refresh with `RetryPolicy`, keep the old token | unchanged | — | — |
| `Retryable(PollAgain)` | poll again at once (long-polls only) | unchanged | — | (`Waiting`) |
| `Retryable(Later)` | keep the cached products; call again at the next trigger (login, `NOTIFIED_UPDATE_PURCHASES`, the user) | unchanged | `Network` | — |
| `InvalidRequest { code }` | drop the request | unchanged | `Server { code }`, or `Invalid` without a code; outbox `Rejected { code }` | `Rejected { code }` |
| `NotFound { .. }` | drop the request | unchanged | `NotFound` | — |
| `LoginRejected { code }` | end the attempt | `LoggedOut` | `QrLoginRejected { code }`, or `Invalid` without a code | `QrRejected { code }`, or `Network` without a code |
| `LoginExpired` | end the attempt | `LoggedOut` | `LoginState` | `Timeout` |
| `KeyHandOver(_)` | end the attempt; register no key | `LoggedOut` | `Internal` | `Network` |
| `Transport(_)`, `Protocol(_)` | back off; sync shows `SyncState::Offline` | unchanged | `Network`; outbox `SendFailure::Network` | `Network` |

## `LineClient` (`line_api::client`)

```rust
pub struct LineClient<T>;   // T: RpcTransport + Clone, e.g. Arc<LegyTransport>
impl<T: RpcTransport + Clone + 'static> LineClient<T> {
    pub fn new(transport: T, profile: &IdentityProfile, sink: Arc<dyn SessionSink>) -> Self;
    pub fn resume(&self, access_token: Redacted<String>, refresh_token: Redacted<String>,
                  schedule: Option<RefreshSchedule>);   // a stored session, replacing any
    pub fn end_session(&self);                          // clears the slot, no RPC
    pub fn access_token(&self) -> Result<Arc<Redacted<String>>, ApiError>;
    pub async fn run_proactive_refresh(&self) -> ApiError;
}
// AuthApi (LoginSession = QrLoginSession), TalkApi, E2eeKeyApi, ObsTokenSource

#[async_trait] pub trait SessionSink: TokenSink {      // line_api::token
    async fn refreshed(&self, tokens: &Tokens);        // before the new token is persisted
}
pub struct RefreshSchedule { pub refresh_at: Timestamp, pub retry_policy: RetryPolicy }
impl RefreshSchedule { pub fn from_tokens(tokens: &Tokens) -> Option<Self>; }
```

**Session slot.** `LineClient` holds at most one session: an `RpcClient` over a `TokenStore`
(persisting through the `SessionSink`) and a refresher holding the refresh token. Login installs
it at the step after `Persist`; `resume` installs stored credentials. Without a session every
`TalkApi`/`E2eeKeyApi` call is `LoggedOut { reason: NoSession }`. `getProfile` runs in
`CallContext::Session`, every other Talk, Sync and key RPC in `Talk`. The login sends the
profile's `hostname` as `systemName` and `model` as `modelName`.

**Login steps.** Every login RPC goes through `call::send` in `CallContext::Login`; only the
long-polls carry the auth session id as `x-line-access` and `longPollingIntervalSec` as `x-lst`.

- `begin_login`: `createSession`, `createQrCodeForSecure` (budget `longPollingMaxCount`, default
  12; interval default 30 s, linejs's defaults), a fresh `LoginKeyPair` (a failure is
  `KeyHandOver(KeyGeneration)`), `ShowQr` with the callback URL plus `?secret=…&e2eeVersion=1`.
- Each long-poll window that ends with a timeout, 408 or 410 uses one poll of the budget and
  answers `Waiting`; the last one is `LoginExpired`. The PIN wait gets a fresh budget.
- Once the QR code is scanned, `verifyCertificate` is always asked, with the saved certificate
  or without one: LINE issues a PIN only after it failed (`INVALID_CONTEXT` otherwise). Only
  `LoginRejected` falls back to `createPinCode`; any other error ends the attempt.
- `qrCodeLoginV2ForSecure` requires `certificate`, `tokenV3IssueResult.accessToken` and
  `.refreshToken` (`Protocol(MissingField)`) and a valid `mid` (`Protocol(InvalidField)`). Its
  `metaData` goes through `parse_login_metadata`: no keychain → `key_chain: None`; a keychain
  that does not parse, decrypt or validate → `KeyHandOver(Keychain)`.
- After `Persist`: install the session, `getProfile` (an error is returned and the session
  stays, so the stored credentials keep working), then compare our current key with
  `getE2EEPublicKeys`. Equal key data, no key with that id, or a failed call (other than
  `LoggedOut`/`MustUpgrade`, which are returned) → `Done`, as linejs proceeds
  ([`e2ee/mod.ts` L145-L179](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/mod.ts#L145-L179));
  different key data under our id → `end_session()` and `KeyHandOver(Mismatch)`.

**Refresh.** `refresh(rt)` is the raw RPC with no session change. The session's refresher, used
by the call layer on 119/400/401/403 and by the proactive loop, does in order: `refresh` with the
stored refresh token; `SessionSink::refreshed(tokens)` (store a rotated refresh token,
`refresh_at`, `retry_policy`); keep a rotated refresh token for the next refresh; publish
`RefreshSchedule::from_tokens` (also `None`, so a stale due time never fires); report the new
token with `reportRefreshedAccessToken`, best effort; hand the access token to the `TokenStore`,
which persists it through `TokenSink::persist` and installs it.

**Proactive refresh.** `run_proactive_refresh` waits until the published `refresh_at`, then
refreshes under the store's lock (skipped when the token changed meanwhile). Transient failures
(`Retryable`, `Transport`, `Protocol`, `RateLimited`) back off with the schedule's
`retry_policy.delay(attempt, random)` and retry; any other failure is returned (e.g.
`LoggedOut(RefreshRejected)`). It returns `LoggedOut(NoSession)` when the session it started
with is ended or replaced; the engine starts one loop per session.

**Logout** follows line-rs
([`service/auth.rs` L30-L48](https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/src/service/auth.rs#L30-L48)):
no session → `Ok`; `logoutV2` on `/AS4`, where `Ok` or `LoggedOut` (the server already ended
it) is `Ok`; any other error falls back to `logoutZ` on `/RS4` with the same rule. The slot is
cleared in every case.

**Mapping.** `idl::Profile` needs a valid `mid`; contacts and chats without a valid mid are left
out; invalid member or invitee mids are skipped; `displayNameOverridden` counts when non-empty,
`favoriteTime > 0` is a favourite, times ≤ 0 are `None`. `get_contacts` and `get_chats` send 100
ids per call (none for an empty list); `get_chats` asks for members and invitees.

`tests/login.rs`, `tests/tokens.rs`, `tests/talk.rs` and `tests/obs.rs` run `LineClient` over
`LegyTransport` against `mocked-server`'s synthetic account and phone
([testing](testing.md#mocked-server-world)); `tests/token_lifecycle.rs` runs the proactive
refresh on tokio's paused clock over `FakeTransport`.

## `ObsSession` (`line_api::obs`)

```rust
#[async_trait] pub trait ObsTokenSource: Send + Sync {      // LineClient, FakeLineApi, &S, Arc<S>
    async fn access_token(&self) -> Result<Redacted<String>, ApiError>;
    async fn acquire_obs_token(&self) -> Result<Redacted<String>, ApiError>;
}
pub struct ObsSession<O, S>;   // new(obs: O: ObsClient, source: S)
impl ObsSession<O, S> {
    pub async fn upload<B, F: Fn() -> B>(&self, params: UploadParams, body: F)
        -> Result<UploadResult, MediaError>;
    pub async fn download(&self, request: DownloadRequest) -> Result<ObsDownload, MediaError>;
    pub async fn object_info(&self, path: ObjectPath) -> Result<ObjectInfo, MediaError>;
}
pub enum MediaError { Obs(ObsError), Api(ApiError) }
```

The [OBS client](transport.md#obs-line_protocolobs) takes whatever token its caller passes;
`ObsSession` chooses it. An operation uses the cached OBS token, else the session's access token.
On `ObsError::Status { 401 | 403 }` it calls `acquireEncryptedAccessToken(OBS_GENERAL)`, caches
the token (the second `\x1e`-separated part of the result, cut at `\x1f`) and replays the request
once; a second 401/403 clears the cache and is returned. An upload opens its body anew from the
factory for the replay and keeps its `reqseq`: the refused request did not take effect.

## Fake (`line_api::fake`)

`FakeLineApi` implements the three traits, `ShopApi` and `ObsTokenSource` in memory. Clones
share one script and one call log.

```rust
let fake = FakeLineApi::new();
fake.script_qr_pin_login(url, pin, credentials, profile);    // ShowQr, ShowPin, Persist, Done
fake.script_certificate_login(url, credentials, profile);    // ShowQr, Persist, Done
fake.script(|s| {
    s.send_message.push_back(Err(classify(CallContext::Talk, exception.into())));  // inject
    s.send_message.push_back(Ok(server_copy));
    s.login.push_back(Ok(FakeLoginStep::Waiting));
});
let calls: Vec<ApiCall> = fake.take_calls();                 // e.g. ApiCall::SendMessage { seq, message }
```

- `Script` has one `VecDeque<Result<T, ApiError>>` per method; `login` serves `begin_login` and
  `continue_login` as `FakeLoginStep`s (`ShowQr`, `Waiting`, `ShowPin`, `Persist`, `Done`).
- Every call is recorded as an `ApiCall` with its arguments (`method()` gives its name), then
  answered with the oldest scripted outcome. An unscripted call fails with
  `ApiError::Transport(Connection("FakeLineApi: nothing scripted for <method>"))`.
- Only the newest login attempt can continue; an older session, or one whose attempt ended,
  fails with `LoginExpired`.

`tests/fake_engine.rs` is the reference use: a small engine drives a scripted QR → PIN → persist
→ done login, a send with an injected 119 (refresh, replay with the same `ReqSeq`), a rate limit
that is not retried, a refused refresh that kicks the session, certificate reuse, and a login
error that ends the attempt without a retry.

## Open

- `NOT_AVAILABLE_USER` (7) outside session calls and `NOT_AVAILABLE_API` (117) are classified
  from their names; settle against live checks (M4).
- `sendChatChecked` omits `sessionId`, and only `getChats` sends a `syncReason` (`INTERNAL`, as
  linejs does) **[INFERENCE]**; change the argument literals if a live check needs a value.
