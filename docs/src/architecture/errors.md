# Error model

Errors flow upwards through the layers. Each layer has one error type (`thiserror` in the
libraries, `anyhow` only in `app/*`) and turns the type below it into its own by **meaning**, not
by wrapping: the engine decides from an `ApiError` class, the GUI from an `AppError` variant.
Two rules hold in every layer:

- **No secrets or bodies in errors.** Messages name the failure (a status, a code, a variant);
  they never contain tokens, URLs with tokens, message text, or the server's free-text `reason`
  (AGENTS.md hard rule 4).
- **No automatic retry loops.** Logins are never retried; the only automatic replay is one
  request after a token refresh (119). Rate-limit and congestion signals back off for minutes
  (hard rule 5).

```text
 bytes ──► DecodeError ─┐
 HTTP  ──► TransportError ─┼─ classify(CallContext, CallFailure) ──► ApiError      line-api
 Thrift field 1 ──► ServiceException ─┘                                 │
 OBS   ──► ObsError                                                     ▼
 crypto ─► E2eeError (M3)      engine (line-service): state change + AppError / SendFailure /
 storage ► StoreError, SecretError                     LoginFailure / KickReason
                                                                        │
                               IPC (line-ipc): Result<Response, AppError> in Frame::Resp
                                                                        │
                               GUI: RequestError::Daemon(AppError) → Japanese text, state view
```

## Wire and transport (`line-protocol`)

| Type | Where | Classes | Page |
|---|---|---|---|
| `thrift::DecodeError` | codec, `decode_reply` | truncated or malformed bytes, depth limit, invalid UTF-8, `TypeMismatch`, `UnexpectedResultField`, `TooLarge` (the decode would exceed the reader's memory budget of 4 MiB + 64 bytes per input byte), and `Application(ApplicationException)` for a `TApplicationException` reply. `MissingField(name)` / `InvalidField(name)` are raised by `line-api` when a decoded struct lacks a field it needs or carries an unusable value (named by its IDL name; the value is never printed). `Display` prints no payload data. `Application` keeps the server's free-text `TApplicationException` message in `ApplicationException::message`; `Display` prints only its kind and length, and `Debug` shows the text, so log with `Display`. | [Thrift](thrift.md) |
| `idl::ServiceException` | result field 1 | the endpoint's declared exception: `Talk(TalkException { code, reason, parameter_map })`, `SecondaryQrCode(..)`, `AccessTokenRefresh(..)`, `Shop(ShopException { code, reason, parameter_map })`. A successful decode, not an error of the codec. | [Thrift](thrift.md#declared-exception-per-endpoint) |
| `transport::TransportError` | `RpcTransport::call` | `Status { status }` (non-200 effective status, via `error_for_status`), `Timeout`, `Connection`, `Unparsable`, `GatewayRejected`, `ResponseTooLarge { limit }` (body above `MAX_RESPONSE_BODY`, 16 MiB). A response LEGY answered is `Ok` whatever its status, and an error after the response head carries its token (`next_access()`), so `x-line-next-access` is never lost. | [Transport](transport.md) |
| `obs::ObsError` | `ObsClient` | `Status` (404 = missing or expired), `Timeout`, `Connection`, `Unparsable`, `Body`, `BodyLength`. Handled by the engine's media pipeline; `line_api::ObsSession` wraps it in `MediaError::Obs` after its one token fallback. | [Transport](transport.md#obs-line_protocolobs) |
| `e2ee::E2eeError` | `line_protocol::e2ee` (contract, M3) | malformed chunks, invalid keys or mids, `AuthenticationFailed`, keychain validation. The engine maps it to `line_core::DecryptFailure`. | [E2EE](e2ee.md#errors) |

## API (`line-api`)

Every `line-api` call returns `ApiError`. `classify(context, failure)` builds it from a
`TransportError`, a `DecodeError` or a `ServiceException`; the context (`Login`, `TokenRefresh`,
`Session`, `Talk`) matters for generic logout reasons (`EXPIRED`, `LOG_OUT`, `REVOKE`, only
believed from session and refresh calls) and for must-upgrade codes (11, 50: only from login and
`getProfile`). The classes:

| `ApiError` | Means | Caller does |
|---|---|---|
| `LoggedOut { reason: LogoutReason }` | the session is gone (`NoSession`: no session is installed in the client) | stop; the user logs in again |
| `MustUpgrade` | client too old | tell the user, stop, never retry |
| `NotCapable` | the device type lacks the method | hide the feature |
| `RateLimited(RateLimit)` | 4, 35, 58, 101, HTTP 429/5xx | back off for minutes |
| `E2ee { code }` | a Letter Sealing code | the E2EE send policy |
| `Retryable(Retry)` | refresh token / media flow, retry once, back off, poll again, the shop is down (`Later`) | that action, once; `Later` waits for the next trigger |
| `InvalidRequest { code }` | refused as sent | drop it |
| `NotFound { code }` | target missing | drop it |
| `LoginRejected { code }`, `LoginExpired` | the QR login ended | end the attempt |
| `KeyHandOver(KeyHandOverFailure)` | the Letter Sealing keys handed over at login are unusable (`KeyGeneration`, `Keychain`, `Mismatch` with the published key) | end the attempt; register no key |
| `Transport(TransportError)`, `Protocol(DecodeError)` | no usable reply | back off |

The full rule table, the `LogoutReason` → `KickReason` mapping and the table of what each class
leads to for the user are on the [line-api contract](api.md#apierror-and-classification-line_apierror)
page. Research: [line-api.md §6](../prepare/line-api.md#6-errors-recovery-rate-limits),
[line-protocol.md §1.3](../prepare/line-protocol.md#13-results-and-service-exceptions).

## Engine (`line-service`)

The engine is where errors become state ([line-service contracts](service.md)):

- **Session effects.** `ApiError::LoggedOut` → `SessionState::Kicked { reason }`;
  `MustUpgrade` → `SessionState::UpgradeRequired` (the daemon stops talking to LINE). Both are
  pushed as `AppEvent::Session`.
- **Login.** A failed step ends the attempt with `AppEvent::LoginStep(LoginStep::Error(LoginFailure))`:
  `UpgradeRequired`, `Timeout` (QR/PIN expired), `QrRejected { code }` (a
  `SecondaryQrCodeException` code), `Rejected { code }` (a `TalkException` code), `Network`, or the keyring
  failures `NoSecretService` / `KeyringLocked`.
- **Sends.** Outbox entries end in `SendState::Failed { reason: SendFailure }`
  (`RateLimited`, `Network`, `Rejected { code }`, `PlaintextRefused`, `MediaUnreadable`) or wait
  in `AwaitingConsent`.
- **Sync.** Transport and rate-limit failures show as `SyncState::Offline { retry_in_secs }`;
  the event source reports them as `SyncError`.
- **Local failures.** `StoreError` and `SecretError` convert into `AppError` (`NotFound`,
  `NoSecretService`, `KeyringLocked`, `Internal`).
- **Requests** from the GUI fail with `line_core::AppError`; `impl From<ApiError> for AppError`
  gives the request-error column of the api.md table.

## IPC (`line-ipc`) and the GUI

[IPC protocol](ipc.md):

- A response is `Frame::Resp { id, body: Result<Response, AppError> }`; a panicking handler
  answers `AppError::Internal`.
- `AppError` variants: `NotLoggedIn`, `NoSecretService`, `KeyringLocked`, `LoginState`,
  `NotFound`, `Invalid(String)`, `RateLimited`, `Network`, `UpgradeRequired`, `Server { code }`
  (a `TalkException` code), `QrLoginRejected { code }` (a `SecondaryQrCodeException` code),
  `Unsupported`, `Internal(String)`. Their messages are English, for developers.
- On the client, a request fails with `RequestError::Daemon(AppError)`, `Disconnected` or
  `UnexpectedResponse`; connecting fails with `ConnectError` (`VersionMismatch` is not retried);
  the connection driver ends with `ConnectionError`; framing fails with `CodecError`; the server
  side reports `ServeError` and `PeerError`.

What the user sees: `line-gui` maps each `AppError` variant and each `SessionState`,
`LoginStep::Error`, `SendFailure` and `SyncState` to Japanese text from its `strings` module.
Session states (kicked, upgrade required) and login failures arrive as events and replace the
current view; request errors are shown next to the action that failed.
