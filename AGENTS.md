# AGENTS.md

Guidance for AI coding agents (and humans) working on **line4linux-rs**, an
unofficial LINE messenger client for Linux written in Rust.

## Project in one paragraph

`line-daemon` runs as a systemd user service and owns everything sensitive: the
LINE session (Thrift over HTTPS to LINE's LEGY servers), the credentials (Secret
Service), and the message database (SQLite via sqlx, encrypted with SQLCipher).
`line-gui` is a thin [gpui-ce](https://github.com/gpui-ce/gpui-ce) client that
talks to the daemon over a Unix socket. Messages, notifications and the tray keep
working while the window is closed. The client targets Linux only (Wayland and
X11), and the UI is Japanese only. Status: the research is done
(`docs/src/prepare/`). Milestone M1 (issue #1) is done: every crate boundary has a
contract page in `docs/src/architecture/` and an in-memory fake, and `line-daemon --demo`
serves synthetic data to `line-gui`. Milestone M2 (issue #2) is done: every MVP user journey
of the UI works against `line-daemon --demo`. Milestone M3 (issue #3) is done: `line-daemon`
serves the real engine, proven end to end against `mocked-server`; M4 (live account) is next.

## Read before you write code

1. [`docs/src/prepare/README.md`](docs/src/prepare/README.md): index of the
   research, owner decisions, open questions and reading order.
2. The page for your task:

   | Task | Read |
   |---|---|
   | Thrift codecs, TMoreCompact, LEGY transport, push, long-poll, OBS media | [`line-protocol.md`](docs/src/prepare/line-protocol.md) |
   | Login flows, RPC names/paths/headers, device types, data model, error codes | [`line-api.md`](docs/src/prepare/line-api.md) |
   | Letter Sealing v1/v2, group keys, media encryption, login key hand-over, test vectors | [`e2ee.md`](docs/src/prepare/e2ee.md) |
   | GUI framework, IME, fonts, threading, components | [`gpui-ce.md`](docs/src/prepare/gpui-ce.md) |
   | Colours (OKLCH palette, theme file), typography | [`ui-oklch.md`](docs/src/prepare/ui-oklch.md) |
   | Keyring, SQLite/SQLCipher schema, daemon + IPC, notifications, tray, paths, build deps | [`linux-platform.md`](docs/src/prepare/linux-platform.md) |
   | Links, LIFF, rich messages (why there is no webview) | [`webview.md`](docs/src/prepare/webview.md) |
   | Who implemented what upstream, Terms of Use, ban risk, licences | [`prior-art.md`](docs/src/prepare/prior-art.md) |
   | Chrome-extension gateway (**reference only**, never a target) | [`chrome-gateway.md`](docs/src/prepare/chrome-gateway.md) |

3. Upstream code: every claim in those pages links to a permalink pinned to a
   commit. [`sources.md`](docs/src/prepare/sources.md) has commands that clone
   the reference repositories at those commits into `reference/`. That
   directory is git-ignored, so search it with ignore rules disabled. Treat it as
   read-only.
4. The contract of every crate you touch or call:
   [`docs/src/architecture/`](docs/src/architecture/README.md) (process model, crate graph,
   one page per crate boundary, error model, threat model, test strategy). Code and contract
   page change together: a public API change updates its page in the same commit.

## Owner decisions (2026-12-03, 2026-12-08): ask the owner before changing any of these

| Topic | Decision |
|---|---|
| Protocol surface | **Native Thrift surface only** (LEGY over HTTPS, device types such as DESKTOPWIN). There is no Chrome gateway, `X-Hmac` or `ltsm.wasm`: LINE for Chrome ends on 2027-01-26. |
| Device type and identity | **`DESKTOPWIN` by default**, configurable. Send the **same identity values as the official LINE for Windows client** (`x-line-application`, User-Agent, system name/version, the device name shown on the phone). Never claim a primary device type (`ANDROID`, `IOS`). The secondary types `IOSIPAD` and `ANDROIDSECONDARY` use separate login slots and remain configurable alternatives. DESKTOPWIN shares the login slot with official LINE for Windows/Mac, so logging in signs that session out. Say so in the UI before login. |
| Login | **QR code + PIN only** in the MVP. The saved certificate skips the PIN next time. There is no e-mail/password login and no password handling at all. |
| Plaintext fallback | When a peer or group cannot use Letter Sealing, **ask once per chat**, then show a persistent 「暗号化されていません」 badge. |
| MVP scope | 1:1 and group chats: text, stickers, emoji, images, video, audio, files, replies, mentions, reactions, read receipts, unsend, history, notifications. **Post-MVP:** OpenChat/Square, calls, an in-app LIFF browser, VOOM/Notes/Albums. Links open in the system browser. |
| Desktop | **Wayland first.** The owner runs a wlroots-style compositor (Hyprland/Sway/niri) on NixOS. X11 is best-effort. Do not assume GNOME or KDE: the tray, notification actions, badges and the keyring provider all vary. |
| Upstream code | linejs, softnetics/line-rs and the other clients are **references**. We write our own crates. Short copies from MIT/BSD/Apache-2.0 sources must keep attribution (see Hard rules). |
| Daemon ↔ GUI IPC | Unix domain socket in `$XDG_RUNTIME_DIR/io.github.haruki_nikaidou.Line4Linux/`, carrying postcard messages over a tokio-util `LengthDelimitedCodec`. Media crosses as file paths, not bytes. |
| Async traits | The `line-api` traits (`AuthApi`, `TalkApi`, `E2eeKeyApi`, `ReqSeqSource`) use the **`async_trait` macro**, not return-position `impl Future`, and so do their implementations. Other crates may use either. |
| Storage | SQLite via sqlx, **encrypted with SQLCipher from day one**. The raw 256-bit DB key lives in Secret Service. |
| Credentials | Secret Service via `oo7`: tokens, certificate, E2EE identity keys, DB key. They are never written to disk in plaintext and never logged. **A provider is required**: without one the daemon refuses to log in and explains how to set one up (no passphrase or plaintext file fallback). |
| App ID | `io.github.haruki_nikaidou.Line4Linux` (frozen: keyring items, units, `.desktop` file, notifications). |
| Platform | Linux only. No code paths for Windows or macOS. |
| Language | Japanese UI only. No i18n framework yet. |
| Colours | An OKLCH palette the owner can edit, from a theme file. |
| Icons | **Hugeicons free** (MIT, Stroke Rounded) everywhere, including gpui-component's built-in widgets. Never Hugeicons Pro: its licence forbids open-source repositories. The SVGs are vendored from a pinned upstream commit, with no icon crate (`gpui-hugeicons` targets Zed's gpui 0.2.2 and has a single maintainer) ([`gpui-ce.md` §6.1](docs/src/prepare/gpui-ce.md#61-icons)). |
| Branding | Nothing may suggest affiliation with LINE / LY Corporation: the accent is shifted away from LINE green `#06C755`, no LINE marks, user-visible names (keyring labels, unit descriptions, window titles) say line4linux. |
| Local behaviour | Wire behaviour copies the official client; local behaviour does not have to. Example: a message the sender unsent stays in the local database, marked 送信取消. |
| Notifications | The 「既読にする」 action is always offered when the notification server supports actions, and it sends a read receipt. |
| TLS | reqwest uses native-tls (OpenSSL). |
| Distribution | No release binaries. Source and the Nix flake only. |
| Sources | Pinned permalinks plus clone commands. Upstream IDLs are **not vendored**: the codegen input is our own curated, checked-in IDL subset (readable names from `chrline.thrift`, field ids from linejs `thrift.ts`, login structs from CHRLINE-Thrift) with a provenance comment per struct ([`line-api.md` §7.3](docs/src/prepare/line-api.md)). Copy an upstream file in only to start a rewrite from it or to carry a custom patch. |

Integrator defaults (from the research; changing them needs no owner approval, but update this file):
UI widgets come from `gpui_ce_components` 0.3.0, except the message bubble and composer, which
are our own views. Japanese text uses the system's Noto Sans CJK JP as an explicit family. The GUI
process exits when its last window closes, and the daemon's tray or a notification relaunches it. The tray
counts the unread messages of chats that are not muted; its 「通知を一時停止」 is the inverse of
`Settings::notifications`, and 「終了」 quits the daemon and the GUI (`Event::Quit`). The
palette is compiled in and overridden by `$XDG_CONFIG_HOME/line4linux/theme.toml` (hot-reloaded; all XDG
paths use the `line4linux` subdirectory, only the runtime directory is named after the App ID); the accent
sits at hue 160, and the 「暗号化されていません」 badge uses the warning tokens ([`ui-oklch.md` §5](docs/src/prepare/ui-oklch.md));
the login QR code is black on white in both themes (`qr_dark` / `qr_light`). The first-run Terms of Use notice is
accepted once and remembered in `$XDG_STATE_HOME/line4linux/terms-notice`.
Event sync starts with long-poll `/SYNC4`; HTTP/2 push comes later. A failed sync step backs off
1.5 s × 2ⁿ (at most 60 s, ±20 %), and a rate-limit signal pauses sync for 5 minutes (±20 %). The identity profile (device type,
app version, UA format) is a config value with a pinned default. `scripts/bump-identity` bumps the default
from LINE's `update_info.json` (the newest x64 entry for region `*`, since newer versions are sometimes
offered to one region first); the daemon never polls it. On a "must upgrade" error the daemon tells the
user and stops, with no automatic retry ([`line-api.md` §1.1.1](docs/src/prepare/line-api.md)).

## Workspace manifest status

The owner-approved changes below (2026-12-08, licence `AGPL-3.0-only`) are **applied** in the
workspace `Cargo.toml` (issue #5). `crates/line-service/tests/sqlcipher.rs` proves that SQLCipher is
linked, and reqwest builds with HTTP/2. Every crate inherits `version`, `edition`, `license`,
`rust-version` and `publish` from `[workspace.package]`; workspace crates are declared in
`[workspace.dependencies]` too.

| Change | Why | Source |
|---|---|---|
| reqwest: add `http2`, `json`, `stream` | `default-features = false` drops HTTP/2 entirely; push and media need streaming | [`linux-platform.md` §8.1](docs/src/prepare/linux-platform.md) |
| sqlx: `default-features = false`, `sqlite-bundled` instead of `sqlite`, drop `tls-native-tls`; add `libsqlite3-sys` with `bundled-sqlcipher` | SQLCipher (verified in this workspace by `crates/line-service/tests/sqlcipher.rs`) | [`linux-platform.md` §4.1, §4.8](docs/src/prepare/linux-platform.md) |
| add `gpui_ce_platform =0.3.0` (required) and `gpui_ce_components =0.3.0`; pin `gpui-ce =0.3.0` | gpui-ce has no platform backend without it | [`gpui-ce.md` §2, §8.1](docs/src/prepare/gpui-ce.md) |
| add `oo7`, `zbus` 6, `tokio-util` (codec), `postcard`, `serde`/`serde_json`, `sd-notify`, `tracing-journald`, `zeroize`, `base64`, `qrcode`, `toml`, `futures` | keyring, notifications, IPC, systemd, secrets, QR login, config | [`linux-platform.md` §11](docs/src/prepare/linux-platform.md), [`e2ee.md` §17](docs/src/prepare/e2ee.md), [`line-api.md` §8](docs/src/prepare/line-api.md) |
| `license = "AGPL-3"` → `AGPL-3.0-only` | not a valid SPDX identifier | [`linux-platform.md` §11](docs/src/prepare/linux-platform.md) |

## Architecture

```
            ┌───────────── line-gui (gpui-ce) ─────────────┐
            │ Japanese UI · OKLCH theme · line-ipc client   │
            └──────────────────────┬───────────────────────┘
                 Unix socket, length-delimited postcard frames
            ┌──────────────────────┴───────────────────────┐
            │ line-daemon (systemd --user, socket-activated) │
            │   line-ipc server · notifications · tray · badge│
            │   line-service: session, sync loop, send queue, │
            │     E2EE keys, SQLCipher (sqlx), Secret Service │
            │   line-api: typed RPCs, login, token refresh    │
            │   line-protocol: Thrift codecs, LEGY transport, │
            │     push, OBS media, Letter Sealing crypto      │
            └──────────────────────┬───────────────────────┘
                                   │ HTTPS / HTTP/2
                             LINE LEGY servers
```

| Crate | Kind | Responsibility |
|---|---|---|
| `crates/line-core` | lib | Shared domain types (ids/mids, `Chat`, `Message`, `Contact`, `Profile`, events) with serde, plus `Redacted<T>`. **No I/O, no crypto, no sqlx, no GPUI.** The GUI depends on it, so keep it light. |
| `crates/line-protocol` | lib | Wire level: Thrift codecs (binary, compact, TMoreCompact) and types generated from the IDL; LEGY HTTPS transport and headers; HTTP/2 push framing; OBS media HTTP. `line_protocol::e2ee` holds Letter Sealing, media crypto, the login key hand-over and the RSA credential encryption as pure functions. |
| `crates/line-api` | lib | Typed LINE service clients (TalkService, AuthService, …), login flows (QR + PIN first, then e-mail), token refresh, and mapping between Thrift types and line-core types. |
| `crates/line-service` | lib | Daemon engine: session lifecycle; sync loop behind one event-source trait (long-poll `/SYNC4` first, HTTP/2 push once it is proven against `mocked-server`, see `line-protocol.md` §9) that persists revisions; send queue and rate limiter; E2EE key management; SQLCipher storage and migrations; Secret Service; media cache. |
| `crates/line-ipc` | lib | The IPC protocol: request/response/event enums, framing, version handshake, `SO_PEERCRED` same-uid check, and client and server helpers. |
| `app/line-daemon` | bin | Process wiring: tracing (journald), socket activation and `sd_notify`, line-service ↔ IPC server, desktop notifications, `ksni` tray, unread badge, launching and raising the GUI. |
| `app/line-gui` | bin | The gpui-ce application. It talks **only** to `line-ipc`. |
| `crates/mocked-server` | bin | Fake LEGY for tests: Thrift endpoints, long-poll and push, OBS. Synthetic fixtures only. |

Dependency direction: `line-gui → line-ipc → line-core` and
`line-daemon → line-service → line-api → line-protocol`.
`line-gui` must never depend on `line-service`, `line-api`, `line-protocol`,
sqlx, oo7 or reqwest. A separate `line-webview` helper for LIFF is planned for
later ([`webview.md`](docs/src/prepare/webview.md)). Until then, open links in
the system browser.

## Hard rules

1. **No proprietary LINE artifacts in the repo.** That means APK/IPA/CRX files,
   `ltsm.wasm`/`lstm.wasm`/`ltsmSandbox.js`, decompiled sources, and anything
   derived from them (for example beeper's `pkg/ltsm/*`).
2. **Copy only from licensed sources, with attribution.** Do not copy code from
   repositories without a compatible licence: 2manslkh/line-api,
   clins1994's gist, Liney. MIT, BSD and Apache-2.0 snippets need a header
   comment naming the source permalink, the copyright holder and the licence.
   Licence table: [`prior-art.md` §4.5](docs/src/prepare/prior-art.md).
3. **No personal data in the repo.** That covers real tokens, mids, phone
   numbers, e-mail addresses, message contents and network captures, including
   in tests, fixtures, docs and commit messages. Fixtures are synthetic or fully
   redacted.
4. **Never log secrets or message bodies.** Wrap them in `Redacted<T>`. The
   login PIN may cross IPC so the GUI can show it, but it is never logged or
   persisted.
5. **Keep ban risk low** (details: [`prior-art.md` §4.4](docs/src/prepare/prior-art.md)):
   - never retry or loop a login automatically;
   - persist sync revisions exactly;
   - back off on rate-limit and congestion errors;
   - identify exactly like the official Windows client (no custom user agent);
   - build no automation features (bulk send, auto-reply, auto friend-add).
6. **E2EE behaviour** ([`e2ee.md`](docs/src/prepare/e2ee.md)):
   - verify the MAC or tag before trusting any plaintext;
   - reject unknown key ids;
   - this client never registers or rotates identity keys;
   - plaintext fallback is never silent: ask once per chat, then show the badge.
7. **No traffic to LINE's live servers from tests or CI.** Use
   `mocked-server`. Live checks are run manually by the owner on a test account.
8. **Facts about LINE need a source.** When you learn something new, or find a
   documented fact is wrong, update the relevant `docs/src/prepare/` page in the
   same change, with a pinned link or URL and the date. Mark guesses
   **[INFERENCE]** and unchecked claims **[UNVERIFIED]**.

## Coding conventions

- Rust 2024; the toolchain is pinned by `rust-toolchain.toml` (1.100). Declare
  third-party dependencies once in `[workspace.dependencies]` and use them with
  `dep.workspace = true`. Inherit package metadata from `[workspace.package]`.
- Errors: `thiserror` in library crates, `anyhow` only in `app/*` binaries.
- Async: tokio in the daemon and libraries. The GUI uses gpui's executors plus
  an IPC client thread ([`gpui-ce.md`](docs/src/prepare/gpui-ce.md)).
- Crypto: `aws-lc-rs` first. RustCrypto crates only for the gaps listed in
  `e2ee.md`. Keep secret material in zeroizing types.
- SQL: compile-time checked sqlx queries; migrations live with `line-service`;
  commit the offline query data (`.sqlx/`) and build with `SQLX_OFFLINE=true`.
- Text: user-facing text is Japanese, written as `const` strings in a `strings`
  module of the crate that shows it (`line-gui`, `line-daemon`). Logs, errors
  for developers, code comments and docs are English.
- Colours: never hard-code colours in components. Read them from the OKLCH
  theme ([`ui-oklch.md`](docs/src/prepare/ui-oklch.md)).
- Icons: Hugeicons free only. Add a row to `app/line-gui/assets/hugeicons.tsv`, then run
  `scripts/sync-hugeicons`; never register gpui-component's Lucide `Assets`
  ([`gpui-ce.md` §6.1](docs/src/prepare/gpui-ce.md#61-icons)).
- Logging: `tracing`. The daemon logs to journald when it runs under systemd.

## Checks

Everything runs inside the Nix dev shell (`flake.nix`: the toolchain from `rust-toolchain.toml`,
pkg-config, OpenSSL for native-tls and SQLCipher, gpui-ce's Wayland/X11/Vulkan/font libraries on
`LD_LIBRARY_PATH`, SQLite-only `sqlx-cli`, `dbus`, `gnome-keyring` for the keyring tests, `mdbook`).
With direnv, `direnv allow` once and `.envrc` loads the shell on `cd` (nix-direnv caches it in
`.direnv/`). `scripts/check.sh` runs all checks:

```sh
nix develop -c scripts/check.sh
```

It runs, in order:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
scripts/sqlx-prepare --check   # the committed .sqlx/ matches the queries
mdbook build docs        # fails on any WARN; new pages must be listed in docs/src/SUMMARY.md
```

After changing a `query!` or a migration, run `nix develop -c scripts/sqlx-prepare` and commit
`.sqlx/`. The script builds a throwaway database from `crates/line-service/migrations`; builds
use `SQLX_OFFLINE=true` and never need a database.

The native build dependencies are explained in
[`linux-platform.md` §8](docs/src/prepare/linux-platform.md) and
[`gpui-ce.md` §3.3–§3.4](docs/src/prepare/gpui-ce.md).

## Docs

- The mdbook lives in `docs/`. `docs/src/user/` is the user guide (install, desktop setup, usage,
  troubleshooting, known issues); a change to user-visible behaviour updates it in the same
  commit. `docs/src/prepare/` holds the research (facts with sources). `docs/src/architecture/`
  and `docs/src/design/` are for our own designs.
- `README.md` stays short: a brief introduction, the Nix flake and Home-Manager setup, and a link
  to the book. Everything else goes into the book.
- Diagrams in the book are inline SVG that draw with `currentColor` (and `var(--links)` for the
  accent), so they follow the book's light and dark themes; prefer them to ASCII art.
- Documentation is written in English.
- Commit subjects are short and imperative, in lower case (`add workspace dependencies and toolchain`).
