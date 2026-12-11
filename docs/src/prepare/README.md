# Preparation: research notes

These pages record what line4linux-rs needs to know about LINE and about the
Linux/GPUI stack, so that nobody on the project has to reverse-engineer the
official client. Each fact links to its source: either a permalink pinned to a
commit, or a dated URL. [sources.md](./sources.md) lists every source and gives
commands to fetch the reference code locally.

> **Status:** observed on **2026-12-03**. LINE changes app versions every few
> weeks and its protocol several times a year (two breaking events happened in
> the two weeks before this date, see below). Facts marked
> **[UNVERIFIED]** or **[INFERENCE]** need checking before you rely on them.
> When you confirm or refute one, update the page with the source and the date.

## The short version

| Question | Answer | Details |
|---|---|---|
| Is there an official API for personal accounts? | **No.** LINE's public Messaging API serves bots and official accounts only. Personal accounts speak LINE's private protocol, which third-party clients have documented. | [prior-art.md](./prior-art.md) |
| What does the protocol look like? | **Apache Thrift** (binary or compact) sent as HTTPS POST bodies to the **LEGY** gateway (`legy.line-apps.com`, paths such as `/S4` and `/SYNC4`). Events arrive by long-poll or HTTP/2 push. Media goes through the **OBS** object storage servers. | [line-protocol.md](./line-protocol.md), [line-api.md](./line-api.md) |
| Custom protocol pieces | <ul><li>**TMoreCompact**, a LINE-only response encoding (Huffman-coded type stream plus a table of mids).</li><li>The **`/PUSH/1/subs`** HTTP/2 frame protocol.</li><li>`x-lpv`/`x-lc` status wrapping.</li><li>Token rotation via `x-line-next-access`.</li></ul>The legacy encrypted gateway `gf.line.naver.jp/enc` has failed intermittently since 2026-11-18. We don't need it: plain TLS works. | [line-protocol.md §2–§6](./line-protocol.md) |
| How does login work? | <ul><li>QR login ("ForSecure" RPCs) plus a PIN shown on the phone.</li><li>The QR URL carries our X25519 `secret`, which lets the phone hand over the Letter Sealing key chain.</li><li>A saved certificate skips the PIN next time.</li><li>v3 access and refresh tokens, refreshed on error 119 and on a schedule.</li></ul> | [line-api.md §3](./line-api.md), [e2ee.md §5](./e2ee.md) |
| Is there E2EE? | **Yes: Letter Sealing.**<ul><li>v1: AES-256-CBC with a custom MAC.</li><li>v2: AES-256-GCM with an 82-byte AAD.</li><li>Both use X25519 key agreement.</li><li>Group keys are wrapped once per member.</li><li>Media is encrypted with HKDF-SHA256 → AES-256-CTR + HMAC-SHA256.</li></ul>Text, location and media are sealed in 1:1 chats and groups of ≤ 50 members. Stickers, reactions, read receipts and OpenChat are protected by TLS only. Everything is implementable with aws-lc-rs. Test vectors are included. | [e2ee.md](./e2ee.md) |
| Does the client need a webview? | **Not for the MVP.** Only LIFF mini-apps need a browser engine, and gpui-ce cannot embed native views on Wayland. Links open in the system browser. A separate WebKitGTK helper process is the plan for later. | [webview.md](./webview.md) |
| What about the Chrome extension API? | **Reference only.** LINE for Chrome ends on **2027-01-26**, and every request there needs an `X-Hmac` computed by LINE's proprietary `ltsm.wasm`. | [chrome-gateway.md](./chrome-gateway.md) |
| GUI toolkit | gpui-ce **0.3.0**: the package is `gpui-ce`, but the library is imported as `gpui`.<ul><li>It also needs the `gpui_ce_platform` crate.</li><li>Wayland IME (text-input-v3) works; X11 XIM has known bugs.</li><li>A CJK font must be set explicitly.</li><li>APNG stickers have to be decoded by us.</li></ul> | [gpui-ce.md](./gpui-ce.md) |
| Colours | OKLCH tokens in a TOML theme, converted in-house with CSS Color 4 gamut mapping (gpui clamps colours instead of mapping them). LINE green `#06C755` is `oklch(0.7245 0.2053 148.63)`. | [ui-oklch.md](./ui-oklch.md) |
| Linux plumbing | <ul><li>`oo7` for Secret Service.</li><li>sqlx 0.9 with **SQLCipher**, verified by a probe build.</li><li>A systemd user socket plus a `Type=notify` daemon.</li><li>A Unix socket with postcard frames for IPC.</li><li>zbus for notifications, `ksni` for the tray.</li></ul> | [linux-platform.md](./linux-platform.md) |
| Risk | Unofficial clients break the LY Corporation Terms of Use. Observed triggers for bans or forced logouts: repeated logins, fast polling with wrong revisions, and request bursts. | [prior-art.md §4](./prior-art.md) |

## Owner decisions (2026-12-03, 2026-12-08)

[`AGENTS.md`](https://github.com/haruki-nikaidou/line4linux-rs/blob/main/AGENTS.md)
repeats this list for coding agents. Keep the two in sync.

| Topic | Decision |
|---|---|
| Protocol surface | Native Thrift surface only. The Chrome gateway is kept as reference. |
| Device type and identity | `DESKTOPWIN` by default, configurable. Identity values are copied from the current official LINE for Windows client. Never claim the primary types `ANDROID`/`IOS`; `IOSIPAD`/`ANDROIDSECONDARY` remain alternatives. |
| Login | QR code + PIN only. No e-mail/password handling. |
| Plaintext fallback | Ask once per chat, then show a persistent 「暗号化されていません」 badge. |
| MVP scope | 1:1 and group chats. OpenChat, calls, an in-app LIFF browser and VOOM/Notes/Albums come after the MVP. |
| Upstream code | Reference only. We write our own crates and attribute short copies. |
| Daemon ↔ GUI | Unix socket in `$XDG_RUNTIME_DIR`, with length-delimited postcard frames. |
| Storage | SQLite + SQLCipher; the DB key lives in Secret Service. |
| App ID | `io.github.haruki_nikaidou.Line4Linux` |
| Desktop | Wayland first (the owner runs a wlroots-style compositor on NixOS). X11 is best-effort. |
| Sources | Pinned links plus clone commands. Upstream IDLs are not vendored (2026-12-08): the codegen input is our own curated, checked-in IDL subset with a provenance comment per struct. An upstream file is copied in only to start a rewrite from it or to carry a custom patch. |
| Workspace manifest | The recommended dependency changes are approved (2026-12-08). Licence: `AGPL-3.0-only`. |
| Notification 「既読にする」 | Always offered when the notification server supports actions; it sends a read receipt (2026-12-08). |
| No Secret Service provider | Require one: the daemon refuses to log in and tells the user how to set one up. No passphrase file, no plaintext file (2026-12-08). |
| TLS backend | Keep native-tls (OpenSSL) for reqwest (2026-12-08). |
| Branding | Avoid anything that suggests affiliation with LINE / LY Corporation: shift the accent away from LINE green, no LINE marks, user-visible names say line4linux (2026-12-08). |
| Icons | Hugeicons free (MIT) everywhere, including gpui-component's built-in widgets; vendored from a pinned upstream commit. No Hugeicons Pro, no icon crate (2026-12-08). See [gpui-ce.md §6.1](./gpui-ce.md#61-icons). |
| Release binaries | Never published. Source and the Nix flake only (2026-12-08). |
| Local behaviour | Local behaviour need not copy the official client, e.g. a message the sender unsent stays in the local database, marked 送信取消 (2026-12-08). Wire behaviour still copies the official client. |

## Pages

| Page | What it answers |
|---|---|
| [prior-art.md](./prior-art.md) | Every public LINE client, write-up and paper, plus what to read for each topic. Also covers the Terms of Use, ban evidence and the licence of each source. |
| [line-api.md](./line-api.md) | **What to call.** Device identity and headers, hosts and endpoint paths, login and token flows, the RPC catalogue, the data model (`Message`, `Operation`, `ContentType`), error codes and IDL sourcing. |
| [line-protocol.md](./line-protocol.md) | **How bytes move.** Thrift framing, TMoreCompact, HTTP transport, the legacy `/enc`, sync and revision bookkeeping, HTTP/2 push frames, OBS media and codegen options. Also the test plan for `mocked-server`. |
| [e2ee.md](./e2ee.md) | **Cryptography.** The key model, login key hand-over, Letter Sealing v1/v2, group keys, media encryption, key backup, the security papers, the Rust crate mapping and test vectors. |
| [chrome-gateway.md](./chrome-gateway.md) | The `CHROMEOS` JSON gateway, `X-Hmac`/`ltsm.wasm`, SSE events, and a comparison with the native surface. Reference only. |
| [webview.md](./webview.md) | Which LINE features need web content (only LIFF), and the options for showing it from gpui-ce on Linux. |
| [gpui-ce.md](./gpui-ce.md) | gpui-ce 0.3.0 on Linux: backends, system libraries, NixOS, Japanese IME and fonts, the programming model, component libraries and the proposed `line-gui` structure. |
| [ui-oklch.md](./ui-oklch.md) | OKLCH maths, gamut mapping, a proposed light/dark semantic palette with contrast checks, the theme file format, and Japanese typography. |
| [linux-platform.md](./linux-platform.md) | Secret Service, the sqlx/SQLCipher schema sketch, the systemd units, IPC, notifications, tray and badges, build dependencies, paths and packaging. |
| [sources.md](./sources.md) | Every source: pinned repositories, official documents, papers and crate docs, plus how to clone the references. |

## Reading order by task

| Task | Read, in order |
|---|---|
| Thrift codec and generated types | line-protocol §1–§2 and §9 → line-api §7 |
| Login (QR + PIN) | line-api §1–§3 → e2ee §5 → linux-platform §3 (what goes in the keyring) |
| Receiving messages | line-protocol §5 (sync, revisions) → line-api §4–§5 (operations, data model) → e2ee §6–§9 (decrypt) |
| Sending messages | line-api §4 → e2ee §6–§8 (encrypt; the payload per content type) → e2ee §9 (groups) |
| Media | line-protocol §7 (OBS) → e2ee §10 |
| Storage and search | linux-platform §4 (schema, SQLCipher, FTS5 trigram) |
| Daemon, IPC and notifications | linux-platform §2 and §5–§7 → gpui-ce §8.3 (the GUI side of IPC) |
| GUI | gpui-ce §4–§6 and §8 → ui-oklch §5–§7 |
| Test doubles | line-protocol §10 → linux-platform §10 |

## Open questions

### Need an owner decision

| # | Question | Page |
|---|---|---|
| 1 | Is LIFF wanted in the client at all after the MVP, and should it be a separate `line-webview` crate or a second binary? | [webview.md §7](./webview.md) |

Resolved on 2026-12-08 (recorded in the table above): the 「既読にする」 action, the
no-provider fallback, the TLS backend, the IDL source, branding and release binaries.

### Need one live test on a throwaway account (run manually by the owner)

Settled by the live test of 2026-12-11
([issue #50](https://github.com/haruki-nikaidou/line4linux/issues/50), `DESKTOPWIN`):

- The QR login: `verifyCertificate` must come before `createPinCode`. The response uses
  `9`/`10`, and the keychain hand-over works ([line-api.md §3.2](./line-api.md),
  [e2ee.md §5.1](./e2ee.md)).
- `appVersion`: 26.6.0.4004 logs in. Versions below 8.4 get an empty-body `403` from the
  gateway, not a "must upgrade" code ([line-api.md §1.1.1](./line-api.md)).
- `/SYNC4` works. Resume at `nextRevision`. An idle poll is held for 110 s
  ([line-protocol.md §3.6, §5.3](./line-protocol.md)).
- Real v2 1:1, group and E2EE image messages decrypt ([e2ee.md §15.3](./e2ee.md)).
- OBS downloads take the plain access token ([line-protocol.md §7.1](./line-protocol.md)).
- Mention offsets are UTF-16. The five standard reaction icons map to `NICE..SAD`
  ([line-api.md §9](./line-api.md)).

Still open:

- `x-line-next-access` (none in the first 96 RPCs) and how long LINE waits before an
  inactivity logout: they need a session that runs for days ([line-api.md §9](./line-api.md)).
- `fetchOps` and push on desktop types, the TMoreCompact prefix bytes and the push status
  frames ([line-protocol.md](./line-protocol.md)), once push is implemented.
- A live v1 message, OBS uploads with the plain token.

### Watch

- **Upstream churn:** gpui-ce `main` is already 0.4.0 with breaking changes. The
  LINE app version and IDL drift every release. linejs issue #280 (the `/enc`
  outage) was still open on this date.
- **gpui-ce 0.3.0** was published from a commit that is not on GitHub. Audit it
  through the docs.rs crate sources.
- **E2EE design limits** that we must reproduce for interop: no forward secrecy,
  any group member can forge another member's group messages, and the media
  preview keystream is reused ([e2ee.md §16](./e2ee.md)).

## Conventions used in these pages

- **Native Thrift surface** means device types such as `DESKTOPWIN` speaking
  Thrift to LEGY. **Chrome gateway surface** means `CHROMEOS` JSON to
  `line-chrome-gw.line-apps.com`.
- **[INFERENCE]** marks a conclusion drawn by the author. **[UNVERIFIED]** marks
  a claim that could not be confirmed.
- Permalinks are pinned to the commits listed in [sources.md](./sources.md).
  Excerpts come only from MIT, BSD or Apache-2.0 sources, with attribution.
- Proprietary LINE artifacts (APK, CRX, `ltsm.wasm`, decompiled code) are never
  copied into this repository. Pages describe them and link to where they live.
