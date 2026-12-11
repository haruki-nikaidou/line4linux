# Test strategy

Tests climb three layers. Each layer runs offline and deterministically except the last, which
only the owner runs.

```text
 1. in-memory fakes          every trait boundary; unit and engine tests      CI
 2. mocked-server            fake LEGY over real TLS/HTTP; integration tests   CI
 3. live checks              a throwaway test account, run by hand            owner only
```

**No traffic to LINE's live servers from tests or CI** (hard rule 7). Live checks are run
manually by the owner on a test account, never by an agent and never in CI
([#50](https://github.com/haruki-nikaidou/line4linux/issues/50)). All fixtures are synthetic
and deterministic: synthetic mids are `u`/`c`/`r` + 32 lowercase hex, and nothing in the repo
comes from a real account (hard rule 3).

## Layer 1: in-memory fakes

Every trait boundary ships a fake next to the trait, so the layer above is built and tested
before the real implementation exists. Contract pages document the fakes in detail.

| Crate | Fake | Stands in for | Used by |
|---|---|---|---|
| `line-protocol` | `FakeTransport`: routes `RpcTransport` requests to in-process handlers | LEGY HTTPS transport | `line-api` tests ([transport.md](transport.md)) |
| `line-protocol` | `FakeObs`: in-memory object store | OBS media client | `line-api` / `line-service` media tests ([transport.md](transport.md)) |
| `line-api` | `FakeLineApi`: scripted, in-memory, with error injection | the typed TalkService/AuthService traits | engine tests in `line-service` ([api.md](api.md)) |
| `line-service` | in-memory `SecretStore` (with "no provider" and "locked" states), storage repositories, `EventSource` | Secret Service, SQLCipher, the sync loop | engine tests ([service.md](service.md)) |
| `line-service` | `DemoBackend` (feature `demo`): seeded synthetic chats, messages, E2EE states and a scripted login | the whole engine behind `Backend` | `line-daemon --demo`, GUI work in M2, daemon tests |
| `line-ipc` | `UnixStream::pair()` connections | the daemon socket | codec round trip, handshake version check, queue overflow → `ResyncRequired` ([ipc.md](ipc.md)) |

`line_protocol::e2ee` needs no fake: it is pure and deterministic apart from the CSPRNG, so
callers use the real functions with synthetic keys ([E2EE contract](e2ee.md#tests-and-fakes)).

Unit tests at this layer also cover the research's golden data
([line-protocol.md §10.1](../prepare/line-protocol.md#101-unit-tests-no-network)): Thrift binary
and compact vectors, property tests that round-trip random `Value`s, decoder robustness (unknown
fields, truncated input ⇒ error, never a panic), and the E2EE known-answer vectors of
[e2ee.md §15](../prepare/e2ee.md#15-test-vectors).

## Layer 2: `mocked-server`

`crates/mocked-server` is a fake LEGY, usable in-process from `#[tokio::test]` and as a binary for
manual GUI runs. It reuses the `line-protocol` codecs and generated types (server-side helpers)
and `line_protocol::e2ee` with synthetic keys, and emulates
([line-protocol.md §10.3](../prepare/line-protocol.md#103-what-mocked-server-must-emulate)):

- TLS with a generated test CA that only test builds trust, over HTTP/1.1 and h2;
- Thrift endpoints by path and method, declared exceptions, `TApplicationException` for unknown
  methods; header checks (`x-line-application`, `x-line-access`) and `x-lc` wrapping;
- token issue and rotation, QR login long-poll, `/SYNC4` long-poll with revisions, push, OBS;
- fault injection: rate-limit and logout codes, latency, resets mid-body, 503 HTML pages, empty
  `404 server: legy`. A pending token rotation also applies to fault answers (not to the
  gateway pages), so tests can check that a broken response keeps its rotated token;
- a request log with the client address of each request's connection, so tests can tell
  keep-alive reuse from separate connections.

Fixtures (`mocked_server::fixtures`) are deterministic builders of synthetic values: profiles,
contacts, groups, messages, and the owned sticker and emoji products that `services::shop()`
serves.

The engine's end-to-end tests (`app/line-daemon/tests/engine.rs`,
[#49](https://github.com/haruki-nikaidou/line4linux/issues/49)) run `line_daemon::serve` over
the real `Engine` (`line-service` → `line-api` → `line-protocol`) against it, with
gnome-keyring on a private session bus (as for the keyring tests below), the database and cache
in a temporary directory, `Network::Custom` pointing at the server and its test CA, and an IPC
client. One test per journey: QR + PIN login with the keyring items and the first sync, a forced
logout and the certificate login that skips the PIN, a refused refresh, a refreshed and
persisted token, a restart that resumes the session and the stored cursor, sealed 1:1 and group
texts both ways, a reply with a mention, the picker's owned packages and recent stickers, sealed
image, video and file round trips, reactions, read receipts and unsends both ways, history
paging back to the first message, must-upgrade at login and mid-session, and rate limits on
sends and on `/SYNC4`. `app/line-daemon/tests/daemon.rs` also runs the binary without `--demo`
and without a Secret Service (`NoSecretService`, login refused). `LegyTransport` is tested
against it in `crates/line-protocol/tests/legy.rs`
([#28](https://github.com/haruki-nikaidou/line4linux/issues/28)), `HttpObsClient` and the CDN
URLs in `crates/line-protocol/tests/obs.rs`, the `line-api` call layer (refresh and replay, token
rotation, error classes) in `crates/line-api/tests/call.rs`
([#34](https://github.com/haruki-nikaidou/line4linux/issues/34)), and `LineClient` (login,
tokens, every Talk and key RPC, the OBS token fallback) in
`crates/line-api/tests/{login,tokens,talk,obs}.rs`
([#35](https://github.com/haruki-nikaidou/line4linux/issues/35)–[#38](https://github.com/haruki-nikaidou/line4linux/issues/38)),
over the [`mocked-server` world](#mocked-server-world).

Desktop integration tests that touch D-Bus run on a private session bus, never the user's. The
notification tests (`app/line-daemon/tests/notifications.rs`) start their own `dbus-daemon`
(from the dev shell) with a configuration that activates no services, which is what
`dbus-run-session` does, and register a fake `org.freedesktop.Notifications` server on it that
records `Notify` and `CloseNotification` calls and emits `ActivationToken`, `ActionInvoked`,
`NotificationReplied` and `NotificationClosed`. The daemon's own integration tests remove
`DBUS_SESSION_BUS_ADDRESS`, so a demo daemon under test never notifies the desktop. The keyring
tests (`crates/line-service/tests/keyring.rs`) start `gnome-keyring-daemon --unlock` (from the dev
shell) on such a bus, with `HOME` and every XDG directory inside the test's temporary directory,
so its login keyring is created and unlocked with a synthetic password; the bus without it is the
`ServiceUnknown` case. Storage tests use temporary SQLCipher databases: the repository contract
runs against `SqlStore` as against `FakeStore`, and `crates/line-service/tests/storage.rs` applies
every migration to an empty database
([linux-platform.md §10](../prepare/linux-platform.md#10-testing-hooks-linux-specific)).

### `mocked-server` world

The ready-made pieces the `LineClient` tests build on. Every value comes from
`mocked_server::fixtures` (deterministic, synthetic):

| Piece | What it serves |
|---|---|
| `Account::synthetic(n)` | our profile, three friends, a member group and an invitation, two message boxes of five messages, identity keys of two generations, one key per friend, a group key, the media flow, an operation log (`push_operation`, or `deliver(message)`, which also adds the message to its box and returns the new revision; last op revision 100, older revisions forgotten); records sends, unsends, reactions, read marks, group-key registrations and every `SyncRequest` (`sync_requests()`); `publish_foreign_key()` makes the published key differ from the handed-over one; `forget_operations_through(rev)` drops older operations; `set_sync_hold(d)` sets how long an idle `/SYNC4` poll is held (`DEFAULT_SYNC_HOLD`, 30 s) |
| `Account::synthetic_sized(n, friends, groups)` | `synthetic(n)` with friends `n+1..=n+friends` (one key each), `groups` more member groups with one message each, and a 1:1 box of three messages for up to `groups` more friends (`3 <= friends <= 1000`, `groups <= 200`) |
| `Account` E2EE and read-state knobs | the seeded group key is a real wrapped key (`group_private_key(chat, id)` returns its private key, to seal group messages as a member); `rotate_peer_key(friend)` adds a key generation; `set_media_flow(type, flow)`; message boxes report `lastSeenMessageId` and `unreadCount` (messages from others after it), moved by `sendChatChecked` or `set_last_seen(chat, id)` |
| `Phone::new(&account)` | the primary device of a QR login: `scan(url)`, `enter_pin(pin)`, the keychain hand-over encrypted for the QR key; knobs `disallow_login`, `require_upgrade`, `withhold_keychain`, `set_long_polling`; `logins()`, `issued_certificates()` |
| `services::{secondary_qr_login, secondary_qr_login_permit_notice}(&phone)` | the login RPCs; a long-poll without news ends at once with `410` |
| `services::{talk, sync}(&account)` | every MVP TalkService RPC (`INVALID_LENGTH` above 100 ids, `NOT_FOUND`, `MESSAGE_NOT_FOUND`, `NOT_YOUR_MESSAGE`), `acquireEncryptedAccessToken`, and `/SYNC4`: the operations after `lastRevision` (at most `count`, `hasMoreOps`, global and individual revisions), a full sync (`REVISION_GAP_TOO_LARGE_SERVER`) for a cursor older than the log, and otherwise a poll held until an operation arrives or the hold ends with `410` |
| `services::{token_refresh, logout_v2, logout_z}()` | refresh (rotating the refresh token when `TokenStore::rotate_refresh_on_next_refresh` armed it), `reportRefreshedAccessToken` (`TokenStore::reported`), and logout (`TokenStore::logout`); issued and refreshed tokens carry the wall clock as `tokenIssueTimeEpochSec`, so the proactive refresh is due a day later |
| `services::shop()` | `getOwnedProductSummaries` on `/TSHOP4` ([line-api.md §4.11](../prepare/line-api.md#411-sticker-and-emoji-packages-the-user-can-send-shopservice)): `fixtures::owned_products(shop)`, one sticker package of each sendable type plus one `NAME_TEXT` package the picker leaves out, and two emoji products, paged by `offset` and `limit`; an unknown shop or a limit below 1 answers `ShopException` `ILLEGAL_ARGUMENT` |
| `MockServerBuilder::obs(&ObsStore)` | OBS under `/r/`: upload-and-send, `reqid-` and `__ud-*` companions, dedup (`200`/`201`), `x-line-message-gid` for a grouped image with `GID` `"0"`, `object_info.obs`, expiry, `x-talk-meta` required for E2EE sids, `require_obs_token()` |
| `MockServerBuilder::cdn()` | the sticker (v1, and v2 with a package hash; still, animation and popup), emoji and profile picture CDN layouts, each `fixtures::cdn_image(path)`; and the emoji products' `meta.json` (`/sticonshop/v1/product/<id>/android/meta.json`, `orders` `"001"`–`"008"` for the owned products, `404` for any other id) |

Underneath: `MockServerBuilder::prefix_route` matches a path prefix when no exact path matches
(the longest prefix wins; fault rules stay exact-path), and `ThriftService::method_or_status`
lets a handler answer a bare status, as a long-poll window does.

Timing rules (the proactive token refresh, the sync back-off) run on tokio's paused clock
(`#[tokio::test(start_paused = true)]`, the `test-util` feature in the dev-dependencies of
`line-api` and `line-service`) over in-memory fakes, so an hour-long schedule takes no real
time (`crates/line-api/tests/token_lifecycle.rs`, `line_service::sync` unit tests). The sync
loop runs end to end against `mocked-server` in `crates/line-service/tests/sync.rs`
([#41](https://github.com/haruki-nikaidou/line4linux/issues/41)).

## Manual desktop checks

What depends on the user's notification server, tray host and compositor is checked by hand
against `line-daemon --demo`:

| Check | Result |
|---|---|
| Desktop notifications ([#25](https://github.com/haruki-nikaidou/line4linux/issues/25)) with mako, dunst and swaync | Work (owner, 2026-12-10). The servers differ as described in [linux-platform.md §2.1](../prepare/linux-platform.md#21-wlroots-style-compositors-owners-target-hyprland--sway--niri-on-nixos): dunst invokes `default` with the middle button and sends no activation token, and of the three only swaync offers inline replies. |
| Tray icon and unread state ([#26](https://github.com/haruki-nikaidou/line4linux/issues/26)) with the Waybar 0.16 tray in headless Sway | `NeedsAttention` and 「未読 N件」 follow the demo's unread count; without a tray host the daemon keeps serving, and the icon appears once a host starts (2026-12-09). |

## Layer 3: live checks (owner only)

The owner settles the open protocol questions on a throwaway account
([#50](https://github.com/haruki-nikaidou/line4linux/issues/50)): the QR login response and
keychain hand-over on DESKTOPWIN, accepted app versions, `sync` revisions, decrypting one real v2
1:1 message, one group message and one E2EE image against the
[§15.3 vectors](../prepare/e2ee.md#153-known-answer-vectors-computed-for-this-page), the OBS token
type and token rotation. Results go back into `docs/src/prepare/` with a source and date (hard
rule 8). Recorded traffic, if any, is
scrubbed before commit: tokens and cookies dropped, mids mapped to deterministic fakes, text and
names replaced, E2EE chunks dropped or replaced with synthetic ones
([line-protocol.md §10.2](../prepare/line-protocol.md#102-recorded-fixtures)).

## Running the checks

The dev shell provides the toolchain, native libraries (OpenSSL for native-tls and SQLCipher,
gpui-ce's Wayland/X11/Vulkan/font libraries), `sqlx-cli`, `dbus`, `gnome-keyring` and `mdbook`.
Run everything inside it:

```sh
nix develop -c scripts/check.sh
```

`scripts/check.sh` runs, and stops at the first failure:

1. `cargo fmt --all --check`
2. `cargo clippy --workspace --all-targets -- -D warnings`
3. `cargo test --workspace`
4. `scripts/sqlx-prepare --check`: the committed `.sqlx/` matches the queries (after changing a
   query or a migration, run `scripts/sqlx-prepare` and commit `.sqlx/`)
5. `mdbook build docs`, failing if it prints any `WARN` line

While working on one crate, check only that crate:

```sh
nix develop -c cargo clippy -p <crate> --all-targets -- -D warnings
nix develop -c cargo test -p <crate>
nix develop -c mdbook build docs
```
