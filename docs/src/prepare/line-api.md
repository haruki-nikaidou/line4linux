# LINE native Thrift API: what to call

This document lists **what** a native LINE client calls on the **Native Thrift
surface**: which device identity to claim, which headers to send, which host and
path each Thrift service uses, the login, refresh and logout flows, the RPCs an
MVP messenger needs, the core data model (Message, Contact, Chat, Operation),
and the error codes. With it an implementer can write the login flow and an MVP
loop (receive, send, read receipts, history) without reverse-engineering LINE.

Other topics live in their own documents:

| Topic | Document |
|---|---|
| Thrift wire encodings (binary, compact, TMoreCompact), LEGY encryption (`/enc`, `x-le`, `x-lcs`), PUSH/HTTP2 framing, sync/fetchOps mechanics | [line-protocol.md](./line-protocol.md) |
| Letter Sealing / E2EE crypto: keychain decryption, message encryption, group keys, media keys | [e2ee.md](./e2ee.md) |
| Chrome gateway surface (`CHROMEOS`, `line-chrome-gw.line-apps.com`, X-Hmac, SSE) | [chrome-gateway.md](./chrome-gateway.md) |
| Other client implementations and their licenses | [prior-art.md](./prior-art.md) |
| Keyring, data directories, systemd, NixOS | [linux-platform.md](./linux-platform.md) |

> **Status / confidence (observed 2026-12-03).** Most of this document comes from
> reading [evex-dev/linejs @ d97c818][lj-tree] (package `@evex-dev/linejs`
> **3.6.13**, [package.json][lj-pkg]; committed 2026-12-02; its Thrift data was
> last synced from **LINE Android 26.14.0**, per [scripts/apk/README.md][lj-apk-readme]),
> plus [CHRLINE @ 3ee3206][ch-tree] (2023, older but still the source of many
> field ids), [CHRLINE-Thrift @ 49aed15][ct-tree], [beeper/line @ 6ea0619][bl-tree],
> [OkLine @ 2e34379][ok-tree], [softnetics/line-rs @ 884203c][lr-tree]
> (a Rust port of linejs; **reference only** for us, see §8.1),
> [nezumi0627/vyline @ 8b6b27e][vy-tree] (MIT; recorded real LINE for Windows
> headers and device-slot behaviour) and [linejs issue #280][lj-issue-280]
> (LEGY `/enc` outage). Nothing here was tested against the live server by
> this project. Claims are **[INFERENCE]** when we derived them from code
> behaviour or names, and **[UNVERIFIED]** when no source shows them working.
> LINE changes its protocol quickly. Check the app-version and login sections
> again before you implement them.

> **Owner decisions (2026-12-03).** (1) line4linux-rs implements the **native
> Thrift surface only**; there is no Chrome gateway backend (LINE for Chrome
> ends on 2027-01-26, [Impress][chrome-eol]). (2) The default device type is
> **`DESKTOPWIN`**, and it stays configurable. Logging in as `DESKTOPWIN`
> **logs out the user's official LINE for Windows/Mac session** (shared PC
> slot, §3.9); the owner accepts this. (3) softnetics/line-rs is a reference
> only: we write our own crates and may copy small pieces with MIT attribution.
>
> **Round 2 (2026-12-03).** (4) **Login in the MVP is QR code + PIN only**,
> reusing the saved certificate to skip the PIN. E-mail/password login (§3.4)
> is kept as reference only, and no password is ever handled. (5) **Device
> identity copies the official LINE for Windows client**: `x-line-application`,
> User-Agent, system name/version and the device/model names shown in the
> phone's 「ログイン中の端末」 list (§1.1.1, §3.2). The version is a configured
> value whose pinned default a maintainer bumps from `update_info.json` (the
> daemon never polls it). A main-device type (`ANDROID`/`IOS`) is never claimed.
> (6) When a peer or group cannot use Letter Sealing, ask once per chat, then
> show a persistent 「暗号化されていません」 badge (§4.4). (7) The MVP excludes
> OpenChat/Square, calls, an in-app LIFF browser and VOOM/Notes/Albums. Those
> sections stay as post-MVP reference, and links open in the system browser.
> Integrator default: events come from long-poll `/SYNC4` first; PUSH comes
> later (§4.7).

---

## Contents

1. [Client identity](#1-client-identity)
2. [Hosts and service endpoints](#2-hosts-and-service-endpoints)
3. [Authentication and login](#3-authentication-and-login)
4. [Messenger RPC catalogue](#4-messenger-rpc-catalogue)
5. [Core data model](#5-core-data-model)
6. [Errors, recovery, rate limits](#6-errors-recovery-rate-limits)
7. [IDL sourcing and codegen](#7-idl-sourcing-and-codegen)
8. [Implementation notes for line4linux-rs](#8-implementation-notes-for-line4linux-rs)
9. [Open questions / risks](#9-open-questions--risks)
10. [Sources](#10-sources)

Notation:

- `S.f(1: T a, 2: U b) -> R` means the RPC `f` on service `S`. Its argument struct
  has field id 1 of type `T` named `a`, and so on. These are the Thrift
  *argument struct* field ids that go on the wire.
- Protocol ids follow linejs and CHRLINE: **3** = TBinaryProtocol, **4** =
  TCompactProtocol, **5** = TMoreCompact (CHRLINE only). See
  [linejs `Protocols`][lj-protocols] and [CHRLINE `postPackDataAndGetUnpackRespData`][ch-models-proto].

---

## 1. Client identity

### 1.1 Device types

Every request claims one *device type*. The server uses it to decide the login
flows, the token type, the session slot (§3.9) and the APIs that are allowed
(§4.10). linejs's [`devices.ts`][lj-devices] is the reference for current
values.

| Device type | linejs default `appVersion` | linejs `systemName` / `systemVersion` | v3 token flow in linejs (`isV3Support`) | Role | Notes |
|---|---|---|---|---|---|
| `DESKTOPWIN` | `9.7.0.3556` | `WINDOWS` / `10.0.0-NT-x64` | yes | sub device (PC) | **line4linux-rs default (owner decision).** Shares the PC slot with official LINE for Windows/Mac (§3.9). Version to send: §1.1.1. linejs and line-rs default; CHRLINE 2023 used `7.16.1.3000` ([config.py][ch-config-dev]) |
| `DESKTOPMAC` | `26.2.0` | `MAC` / `13.0.0` | yes | sub device (PC) | line-rs uses `26.5.0`, taken from LINE for macOS 26.5.0 ([device.rs][lr-device]) |
| `ANDROID` | `26.6.2` | `Android OS` / `16` | yes | **main device** | Do not use: this is the main-device flow (§3.9) |
| `ANDROIDSECONDARY` | `26.6.2` | `Android OS` / `16` | yes | sub device (Android) | Has APIs that DESKTOPWIN lacks (§4.10) |
| `IOS` | `26.7.2` | `iOS` / `18.0` | yes | **main device** | Do not use |
| `IOSIPAD` | `26.7.2` | `iOS` / `18.0` | **no** (v1 by default) | sub device (iPad) | linejs docs use it in their examples ([auth.md][lj-docs-auth]) |
| `WATCHOS` | `26.7.2` | `Watch OS` / `11.0` | no | [UNVERIFIED] | |
| `WEAROS` | `13.4.1` | `Wear OS` / `3.0` | no | [UNVERIFIED] | |
| `CHROMEOS` | (commented out in linejs) | `Chrome_OS` / `1` (CHRLINE) | CHRLINE: yes | sub device (Chrome) | Chrome gateway surface only; **not used by line4linux-rs**. LINE for Chrome ends **2027-01-26**; the remaining official sub-device apps are Android phone, PC (Windows/Mac) and tablet (iPad/Android) ([Impress 2026-11-24][chrome-eol]) |

> **Consequence of the default.** `DESKTOPWIN` (and `DESKTOPMAC`) use the same
> login slot as the official desktop app. When line4linux-rs logs in, an
> official LINE for Windows or Mac session of the same account is logged out,
> and logging in on the official desktop app later logs line4linux-rs out
> ([Vyline dual-login-desktop.md][vy-dual]; §3.9). The UI must say so before
> login (Japanese text, e.g. 「PC版LINEはログアウトされます」).

Official versions we observed on 2026-12-03 (use them to judge how stale the
defaults are):

| Official client | Version | Evidence |
|---|---|---|
| LINE for macOS (Mac App Store, JP) | **26.6.0** (released 2026-11-04) | iTunes lookup API `id=539883307` ([lookup][itunes-mac]) |
| LINE for iOS (App Store, JP) | **26.19.0** (released 2026-11-25) | iTunes lookup API `id=443904275` ([lookup][itunes-ios]) |
| LINE desktop (Windows + macOS) | 26.6.0 and later | LY press release of 2026-11-17 ([linecorp PR][lycorp-pr-1117]) |
| LINE for Windows | **26.6.0.4004** (newest x64 `infos[].version` for region `*` on 2026-12-03) | LINE's public desktop update manifest [`update_info.json`][win-update-info] (metadata JSON only) |

The linejs `DESKTOPWIN` default (`9.7.0.3556`) predates the switch to the `26.x`
desktop numbering. If the server rejects a version it raises
`INCOMPATIBLE_APP_VERSION` (11) or `MUST_UPGRADE` (50)
([ErrorCode][lj-th-errorcode]). Make the version configurable.

#### 1.1.1 Which `DESKTOPWIN` version to send

| Candidate | `x-line-application` | `user-agent` | Evidence |
|---|---|---|---|
| A. linejs / line-rs default | `DESKTOPWIN\t9.7.0.3556\tWINDOWS\t10.0.0-NT-x64` | `Line/9.7.0.3556` | Accepted at least until mid-November 2026: linejs users on `DESKTOPWIN` with V3 tokens and the default version were logged in when the `/enc` outage began. One of them reports that sending `26.5.0.3975` instead of `9.7.0.3556` "changed nothing", so the outage was not a version gate ([issue #280][lj-issue-280]). |
| B. Real LINE for Windows, as recorded by Vyline | `DESKTOPWIN\t26.3.0.3916\tWINDOWS\t10.0.26100-11NT` | `DESKTOP:WINDOWS:10.0.26100-11NT(26.3.0.3916)` | Read from the memory of a running `LINE.exe` 26.3.0.3916, together with `x-lap: 5`, `x-lpv: 1`, `x-lal: ja_JP` and `Host: legy-jp.line-apps.com` ([Vyline login-flow.md L73-L99][vy-headers]). Vyline says its `User-Agent` and `X-Line-Application` must match the installed LINE Desktop exactly or requests are rejected ("不一致だと弾かれる"), and it re-reads the profile whenever LINE Desktop updates (26.4.2.3954 in its logs) ([development.md L96-L112][vy-profile]). |
| C. B's format with today's version | `DESKTOPWIN\t26.6.0.4004\tWINDOWS\t<systemVersion>` | `DESKTOP:WINDOWS:<systemVersion>(26.6.0.4004)` | Current official version from [`update_info.json`][win-update-info] |

Answer to "which one does the server accept or expect": **both A and B were
accepted in 2026**, and no source shows the server *requiring* the newest
version. Vyline's "mismatch is rejected" note is about its setup, where it
shares state with the official app on the same PC. We cannot tell from it
whether a mismatch alone is rejected **[UNVERIFIED]**.

Live test, 2026-12-11 ([issue #50][live-50]; `createSession` on `/acct/lgn/sq/v1` with the
official header shape, only `appVersion` varied, no account involved): `26.6.0.4004`,
`9.7.0.3556`, `9.0.0.0000`, `8.7.0.0000`, `8.5.0.0000`, `8.4.9.9999` and `8.4.0.0000` were
accepted; `8.3.0.0000`, `8.0.0.0000`, `7.0.0.0000` and `5.0.0.0000` were refused. The QR login
with `26.6.0.4004` went through to the end. The refusal is **not** an exception code: LEGY
answers HTTP `403` with an empty body, `server: legy`, `x-lcr` and `x-line-http` and no `x-lc`,
before any service sees the request. Today's floor is therefore far below the current
version. The table below lists the codes the references document. None of them was seen, and
an outdated version at login surfaces as a plain `403`.

Decision (owner, 2026-12-03): **copy the official client**, i.e. profile C.

- Send the official header shape with the current official version. Every
  desktop flow we use (QR ForSecure, `/S4`, `/SYNC4`) is what Vyline runs with
  that shape.
- Profile A (linejs) is documented for reference only. It is not a fallback,
  because sending it would no longer copy the official client.
- `systemVersion` in the official shape is `10.0.<build>-<n>NT`. The meaning of
  the suffix (`-11NT`) is **[UNVERIFIED]**, so copy the recorded value
  `10.0.26100-11NT` unless the user overrides it.
- The device and model names shown in 「ログイン中の端末」 also copy the official
  client (§3.2, "systemName / modelName").
- Store the profile (device type, appVersion, systemVersion, UA format, device
  names) and log in again with the same device type. Tokens are probably bound
  to the device type **[INFERENCE]**.

Keeping the version current (integrator default, 2026-12-03: the daemon makes
no scheduled requests that a normal session would not make, and every login
attempt is user-initiated):

1. The identity profile (device type, appVersion, systemVersion, UA format)
   is a **config value with a pinned build-time default**. The user can
   override it in settings. The daemon does **not** poll the manifest.
2. A **maintainer script**, `scripts/bump-identity` (dev tooling, not daemon
   code), reads LINE's public manifest
   `https://desktop.line-scdn.net/win/v2/real/update_info.json` and bumps the
   pinned default and the LINE for Windows rows of §1.1, §1.1.1 and §10. It
   takes the highest `infos[].version` whose `systemType` is null or absent
   (x64) and whose `region` is `*`, `ja-jp` or absent
   ([Vyline vyline-search.md L75-L78][vy-update] documents how the official
   updater resolves entries). It reads only this JSON. **It never downloads
   `LINE.zip` or `lib.zip`** (project rule: no LINE binaries).

   The region filter matters: on 2026-12-10 the manifest
   ([`update_info.json`][win-update-info]) offered `26.7.0.4037` only to
   `"region": "ko-kr"`, while every x64 entry for `"region": "*"` was still
   `26.6.0.4004`. Entries without `systemType` are x64; the others say
   `"systemType": "x86"`. That `region` restricts an entry to clients of that
   locale, so a Japanese client stays on the `*` entry, is **[INFERENCE]**;
   accepting `ja-jp` is too, as no such entry has been seen.
3. A changed version applies on the next request or login. The official client
   updates itself without a re-login, so a version bump inside a session is
   probably fine **[INFERENCE]**.

"Must upgrade" signals to handle. Show 「LINEのバージョン設定を更新してください」 and
stop, with no automatic retry. The user updates the setting or the app. A version below the
floor got an empty-body `403` from the gateway instead (live 2026-12-11, above), which reads as
an ordinary login failure.

| Where | Value | Source |
|---|---|---|
| `TalkException.code` | `INCOMPATIBLE_APP_VERSION = 11`, `MUST_UPGRADE = 50` | [thrift.ts ErrorCode][lj-th-errorcode] |
| `SecondaryQrCodeException.code` (QR login) | `APP_UPGRADE_REQUIRED = 101` | [thrift.ts L2516-L2525][lj-th-sqrexc] |
| `getProfile` returns nothing right after login | CHRLINE: "Can't get user profile, maybe the device version … is too old" | [CHRLINE client.py L131-L140][ch-client-initall] |
| Chrome gateway envelope `10006 REQUEST_MUST_UPGRADE` | not our surface | [OkLine errors.md][ok-errors-gw] |

Note that `11` is also returned for Flex sends from personal accounts (§6.2),
so only treat it as "upgrade" when it comes from login or `getProfile`
**[INFERENCE]**.

`isV3Support(device)` in linejs returns true for `DESKTOPWIN`, `DESKTOPMAC`,
`IOS`, `ANDROID` and `ANDROIDSECONDARY` ([devices.ts L18-L22][lj-devices-v3]).
It only picks the *default* login path in linejs:

- true: QR login runs the **ForSecure** flow and email login calls `loginV2`.
  Both return a `TokenV3IssueResult` (access token **plus refresh token**,
  §3.5).
- false: legacy `createQrCode` / `qrCodeLogin` and `loginZ`, which return one
  opaque v1 token that cannot be refreshed.

The caller can override it with `{ v3: true|false }`
([login/mod.ts L196-L214][lj-login-withqr], [L320-L363][lj-login-withpw]).
CHRLINE's equivalent list was `TOKEN_V3_SUPPORT = ["DESKTOPWIN", "DESKTOPMAC", "CHROMEOS"]`
([config.py L133][ch-config-v3]). LINE 26+ needs ForSecure for QR login
(§3.2), so in practice a non-v3 device can only use email login.

### 1.2 `X-Line-Application` and `User-Agent`

```
x-line-application: <DEVICE>\t<appVersion>\t<systemName>\t<systemVersion>
user-agent:         Line/<appVersion>
```

- The separator is a literal TAB (`\t`). linejs builds the value in
  [`RequestClient` constructor L47-L53][lj-req-ctor]. CHRLINE uses the same
  format and appends `;SECONDARY` when `isSecondary` is set (no current device
  type sets it) ([config.py L213-L230][ch-config-appname]).
- Example (linejs): `DESKTOPWIN\t9.7.0.3556\tWINDOWS\t10.0.0-NT-x64`.
- linejs and CHRLINE send `User-Agent: Line/<appVersion>` for every device type
  ([config.py L211][ch-config-ua]). The **official LINE for Windows** sends
  `User-Agent: DESKTOP:WINDOWS:<systemVersion>(<appVersion>)` and
  `x-line-application: DESKTOPWIN\t26.3.0.3916\tWINDOWS\t10.0.26100-11NT`
  (recorded at 26.3.0.3916, [Vyline login-flow.md L73-L99][vy-headers]). See
  §1.1.1 for which shape to send.

### 1.3 Request headers (native surface)

From linejs [`getHeader()` L268-L286][lj-req-headers], CHRLINE
[`API.__init__` headers L77-L92][ch-api-headers] and the call sites cited in
the table:

| Header | Value | Required | Notes |
|---|---|---|---|
| `x-line-application` | §1.2 | **yes** | |
| `user-agent` | `Line/<appVersion>` | **yes** | |
| `x-line-access` | access token (v1 or v3), **or** the login session id or verifier during login | after login | During QR long-polls it carries `authSessionId` ([L675-L707][lj-login-checkqr]). During the PIN wait of email login it carries `verifier` ([L449-L483][lj-login-email]). |
| `content-type` | `application/x-thrift` | yes for Thrift | CHRLINE adds `; protocol=TBINARY` or `; protocol=TCOMPACT` ([models.py L417-L421][ch-models-ctype]). linejs omits it. |
| `accept` | `application/x-thrift` | yes | |
| `x-lal` | locale, e.g. `ja_JP` | yes (both libraries always send it) | Server-generated text (system messages, errors) uses this language ([line-rs Config L83-L86][lr-config]). Use **`ja_JP`**. |
| `x-lpv` | `1` | yes | protocol version **[INFERENCE]** |
| `x-lhm` | `POST` or `GET` | yes | The *logical* HTTP method. It matters when requests are wrapped in LEGY `/enc` (the outer request is always POST). See [line-protocol.md](./line-protocol.md). |
| `accept-encoding` | `gzip` | optional | |
| `x-lst` | long-poll hold time in **ms** | long-polls | QR/PIN polls: `longPollingIntervalSec*1000` (linejs) or `150000` (CHRLINE, [api.py L415-L441][ch-api-checkqr]) |
| `x-las` | `F` (foreground) / `B` (background) | optional | CHRLINE sends it on `fetchOps` ([TalkService.py L1781-L1829][ch-talk-fetchops]) |
| `x-lam` | `w` / `m` | optional | Same place. Probably wifi/mobile **[INFERENCE]** |
| `x-lac` | carrier code (CHRLINE uses `46692`) | optional | Same place. Do not send it from a desktop client **[INFERENCE]** |
| `x-lai` | request id = `reqSeq` | `/CA5`, `/ECA5` only | Compact-message endpoints ([talk/mod.ts L228-L250][lj-talk-compactreq]) |
| `x-le`, `x-lap`, `x-lcs`, `x-lpqs`, `x-lt` | LEGY encryption | only through `/enc` | See [line-protocol.md](./line-protocol.md) and [legy.ts L104-L119][lj-legy-headers]. **Conflict (noted 2026-12-08):** the plain-HTTPS request of the real LINE for Windows recorded by Vyline (§1.1.1, profile B) carries `x-lap: 5` and no `accept` or `x-lhm`, which contradicts this table for the official client. The M1 header contract follows this table until a live check decides **[UNVERIFIED]**. |

Response headers to handle:

| Header | Meaning | Action |
|---|---|---|
| `x-line-next-access` | The server rotated the access token | Store the new token and use it from now on. linejs and CHRLINE both do this ([request/mod.ts L159-L162][lj-req-nextaccess], [CHRLINE models.py L100-L106][ch-models-nexttoken]). line-rs makes it optional and off by default ([Config L70-L74][lr-config]); see §9. |
| `x-lc` | Inner status code inside LEGY-encrypted responses | Treat it as the HTTP status ([legy.ts L86-L101][lj-legy-fetch]) |

### 1.4 `reqSeq` / `seq`

Mutating Talk RPCs take an `i32` sequence number (`seq` or `reqSeq`). Examples:
`sendMessage(1: i32 seq, …)`, `ReactRequest.reqSeq`, `CreateChatRequest.reqSeq`.

- linejs keeps a persistent **monotonic counter per name** (`"talk"`) in storage
  ([core/mod.ts L231-L254][lj-core-reqseq]). A comment in `react()` says that
  reusing a constant value makes every request look to the server like a retry
  of the same request ([talk/mod.ts L808-L832][lj-talk-react]).
- The server echoes `reqSeq` in our own `SEND_MESSAGE` (25) operation. beeper
  uses it to drop echoes of messages it sent itself ([sync.go L2253-L2262][bl-sync-dedupe]).
- Persist the counter (SQLite) and never reuse a value.

---

## 2. Hosts and service endpoints

### 2.1 Hosts

| Host | Status (Dec 2026) | Used for | Evidence |
|---|---|---|---|
| `legy.line-apps.com` | **current**, default | All Thrift paths (§2.2) and `/PUSH` | linejs default endpoint ([core/mod.ts L180][lj-core-endpoint]); line-rs `LEGY_HOST` ([session.rs L8-L17][lr-session-hosts]) |
| `legy-backup.line-apps.com` | current (failover) | Same as above | Listed as priority-2 host in LINE's embedded conn-info ([line-rs session.rs L11-L17][lr-session-hosts]; OkLine [endpoints.py L24-L26][ok-endpoints]) |
| `legy-jp.line-apps.com` | current | Host used by the official LINE for Windows ([Vyline][vy-headers]) and the Chrome client; a few REST helpers | OkLine [endpoints.py L24-L26][ok-endpoints] |
| `gf.line.naver.jp/enc` | **unreliable since 2026-11-18** | LEGY **encrypted** wrapper endpoint | linejs `LEGY_ENDPOINT` ([legy.ts L17][lj-legy-const]); CHRLINE `LINE_GF_HOST_DOMAIN` ([config.py L9][ch-config-hosts]). Since 2026-11-18 it answers most requests with an empty-body `404` (`server: legy`), on every address and also on `legy.line-apps.com/enc`. Plain `/S4` and `/SYNC4` keep working with the same V3 tokens. linejs maintainers say the fault is on LINE's side and recommend `legy: { encrypted: false }` ([issue #280][lj-issue-280]) |
| `obs.line-apps.com` | current | Media upload/download (OBS) | linejs [obs/mod.ts L51][lj-obs-prefix] |
| `obs.line-scdn.net`, `profile.line-scdn.net`, `stickershop.line-scdn.net` | current | CDNs: profile pictures, sticker images | OkLine [endpoints.py L31-L47][ok-endpoints]; linejs sticker URLs ([talk.ts L174-L184][lj-msg-sticker]) |
| `gwz.line.naver.jp` | legacy (CHRLINE's unencrypted host) | Thrift | CHRLINE `LINE_GW_HOST_DOMAIN` ([config.py L8][ch-config-hosts]). **[UNVERIFIED]** whether it still works |
| `ga2.line.naver.jp`, `legy-jp.line.naver.jp`, `gd2{,k,s,g,u,v,i,w}.line.naver.jp` | legacy | Thrift (2015–2023 era) | CHRLINE [config.py L6-L17][ch-config-hosts]. Do not use. |
| `legy-beta.line-apps-beta.com`, `legy-rc.line-apps-rc.com` | LINE internal test environments | — | CHRLINE [config.py][ch-config-hosts]. **Never use.** |
| `line-chrome-gw.line-apps.com` | current (Chrome gateway surface) | JSON gateway | see [chrome-gateway.md](./chrome-gateway.md) |

The task brief mentioned a host named `legy-jp-addr…`. We found no such host.
The closest name is `legy-sg-addr.line-apps.com`, which a commenter on
[issue #280][lj-issue-280] found resolving to the same addresses as
`legy.line-apps.com`, so it is a regional alias **[INFERENCE]**.

How linejs picks a transport ([request/mod.ts L292-L316][lj-req-legy]): with
`legy.encrypted = "auto"` (the default), a request goes through the LEGY
encrypted wrapper (`gf.line.naver.jp/enc`) **only when** both are true:

1. the path is one of `/S3 /S4 /V4 /SYNC3 /SYNC4 /P4 /P5 /NP4 /NP5 /C5 /CA5 /ECA5`;
2. the token is a JWT (v3), a "primary" token or an auth key
   ([auth_token.ts L62-L71][lj-authtoken-legy]).

Every other request goes in plain form to `https://legy.line-apps.com<path>`.
Details are in [line-protocol.md](./line-protocol.md).

**Recommendation:** send everything as **plain Thrift over HTTPS** to
`legy*.line-apps.com` and do not use `/enc` (see the outage above). line-rs
also uses plain HTTPS with failover to `legy-backup` ([session.rs][lr-session-hosts]).
Keep LEGY encryption as an optional, default-off transport in case LINE
restores it.

### 2.2 Service → path → protocol

Ground truth is linejs's generated manifest [scripts/services/endpoints.json][lj-endpoints]
(every entry there is `protocolType: 4`, i.e. compact) plus the hand-written
request code. CHRLINE paths are listed where they differ or add something.
Everything is `POST https://legy.line-apps.com<path>` unless marked otherwise.

**Core messaging**

| Service | Path | Proto | Exception struct | Evidence | Notes |
|---|---|---|---|---|---|
| TalkService | **`/S4`** | compact | `TalkException` | [endpoints.json L284-L287][lj-endpoints-talk], [talk/mod.ts L22-L26][lj-talk-class] | Main RPC endpoint |
| TalkService (legacy) | `/S3` | binary | `TalkException` | CHRLINE `LINE_NORMAL_ENDPOINT` ([config.py L105][ch-config-paths]) | CHRLINE moved `/S3` calls to `/S4` compact after binary requests started timing out (2023-07-21, [models.py L424-L440][ch-models-s3]) |
| TalkService (TMoreCompact) | `/S5` | TMoreCompact (5) | `TalkException` | CHRLINE `forceTMCP` ([models.py L424-L440][ch-models-s3]) | Optional; compact is enough |
| SyncService `sync` | **`/SYNC4`** | compact | `TalkException` | linejs [talk/mod.ts L42-L75][lj-talk-sync] | `/SYNC3` binary and `/SYNC5` TMoreCompact also exist ([CHRLINE sync L2681-L2730][ch-talk-sync]) |
| TalkService `fetchOps` (long-poll) | `/P5` (CHRLINE), `/P4`, `/NP4`, `/NP5` | TMoreCompact (CHRLINE) | `TalkException` | [CHRLINE fetchOps L1781-L1829][ch-talk-fetchops]; linejs lists the paths in [isLegyTalkPath][lj-req-legy] | Older receive path; see §4.7 |
| PUSH (HTTP/2 stream) | `/PUSH/1/subs?m=<mask>` | custom framing over h2 | — | linejs [connManager.ts L155-L171][lj-push-init] | linejs's current receive path; see [line-protocol.md](./line-protocol.md) |
| Compact message send | `/C5`, `/CA5` (plain), `/ECA5` (E2EE) | custom compact frames | numeric code | CHRLINE [config.py L84-L86][ch-config-paths]; linejs [talk/mod.ts L183-L288][lj-talk-compact] | Optional fast path for text only |
| ChannelService | `/CH4` (`/CH3` binary) | compact | `ChannelException` | [endpoints.json L35-L38][lj-endpoints-channel], [EXCEPTION_TYPES][lj-req-exc] | Channel tokens (VOOM, LIFF) |
| CallService | `/V4` (`/V3`) | compact | `TalkException` | [endpoints.json L31-L34][lj-endpoints-call] | |
| RelationService | `/RE4` | compact | — | [endpoints.json L201-L204][lj-endpoints-relation] | `getContactsV3`, `addFriendByMid` |
| SettingsService | `/US4` | compact | — | [endpoints.json L215-L219][lj-endpoints-settings] | `bulkGetSetting`, `bulkSetSetting` |
| MultiProfileService | `/PFS4` | compact | — | [endpoints.json L79-L91][lj-endpoints] | |
| BuddyService | `/BUDDY4` | compact | — | [endpoints.json L21-L30][lj-endpoints] | Official accounts |
| E2EEKeyBackupService | `/EKBS4` | compact | — | [endpoints.json L65-L69][lj-endpoints] | |
| LiffService | `/LIFF1` | compact | `LiffException` | [endpoints.json L75-L78][lj-endpoints] | |
| SquareService (OpenChat) | `/SQ1` | compact | `SquareException` | [endpoints.json L280-L283][lj-endpoints-square] | |
| SquareLiveTalkService | `/SQLV1` | compact | `SquareException` | [endpoints.json L276-L279][lj-endpoints] | |
| SquareBotService | `/BP1` | compact | — | [endpoints.json L271-L275][lj-endpoints] | |
| ShopService | `/TSHOP4` (CHRLINE also `/SHOP3`) | compact (CHRLINE sends binary, [ShopService.py L62-L72][ch-shop-owned]) | `ShopException` | [endpoints.json L236-L270][lj-endpoints] | Owned sticker and emoji products (§4.11) |
| ShopAuthService | `/SHOPA` | compact | — | [endpoints.json L220-L224][lj-endpoints] | |

**Authentication**

| Service / RPC | Path | Proto | Evidence | Notes |
|---|---|---|---|---|
| SecondaryQrCodeLoginService (`createSession`, `createQrCode[ForSecure]`, `verifyCertificate`, `createPinCode`, `qrCodeLogin[V2][ForSecure]`) | **`/acct/lgn/sq/v1`** | compact (linejs). CHRLINE sends the non-ForSecure ones as binary. | linejs [login/mod.ts L661-L881][lj-login-sqr-rpcs]; CHRLINE [api.py L405-L457][ch-api-sqr] | |
| SecondaryQrCodeLoginPermitNoticeService (`checkQrCodeVerified`, `checkPinCodeVerified`) | **`/acct/lp/lgn/sq/v1`** (long-poll) | compact | linejs [L675-L768][lj-login-checkqr] | Needs `x-lst` and `x-line-access: <authSessionId>` |
| AuthService (`loginZ`, `loginV2`, `confirmE2EELogin`, `issueV3TokenForPrimary`) | **`/api/v3p/rs`** (binary), or `/api/v4p/rs` (compact) for `ANDROID`/`ANDROIDSECONDARY` | 3 / 4 | linejs [`registrationAuthEndpoint` L22-L28][lj-login-regendpoint]; CHRLINE [api.py L567-L631][ch-api-loginv2] | "rs" path family |
| TalkService `getRSAKeyInfo` | **`/api/v3/TalkService.do`** | binary | linejs [L609-L617][lj-login-rsa]; CHRLINE [api.py L553-L565][ch-api-rsa] | |
| PIN wait, E2EE (LSON) | **`GET /LF1`** | JSON response | linejs [L449][lj-login-email]; CHRLINE `SECONDARY_DEVICE_LOGIN_VERIFY_PIN_WITH_E2EE` ([config.py L107][ch-config-paths]) | `x-line-access: <verifier>`, `x-lhm: GET` |
| PIN wait, no E2EE (LSOFF) | **`GET /Q`** | JSON response | linejs [L483][lj-login-email]; CHRLINE `SECONDARY_DEVICE_LOGIN_VERIFY_PIN` ([config.py L108][ch-config-paths]) | The Chrome gateway calls this `JQ` ([beeper client.go L243-L307][bl-client-jq]). Whether `/JQ` also exists on the native host is **[UNVERIFIED]**. |
| AuthService (`logoutV2`, `openAuthSession`, `getAuthRSAKey`, `updatePassword`, …) | `/AS4` (linejs, line-rs) or `/RS4` (CHRLINE `LINE_AUTH_ENDPOINT_V4`) | compact | [endpoints.json L12-L15][lj-endpoints-auth]; [line-rs service/mod.rs L143][lr-service-mod]; CHRLINE [AuthService.py L12][ch-auth-init] | |
| AuthService `logoutZ` | **`/RS4`** | compact | linejs [auth/mod.ts L247-L317][lj-auth-logoutz]; line-rs [auth.rs L13][lr-auth] | |
| AccessTokenRefreshService (`refresh`, `reportRefreshedAccessToken`) | **`/EXT/auth/tokenrefresh/v1`** | compact (linejs). CHRLINE used binary. | [endpoints.json L2-L6][lj-endpoints-atr]; CHRLINE [L9-L28][ch-atr] | linejs's `AuthService.reportRefreshedAccessToken` posts to `/AS4` instead ([auth/mod.ts L55-L65][lj-auth-report]); the manifest says `/EXT/auth/tokenrefresh/v1` |
| SecondaryPwlessLoginService | `/acct/lgn/secpwless/v1` (long-poll `/acct/lp/lgn/secpwless/v1`) | compact | [endpoints.json L205-L209][lj-endpoints]; CHRLINE [config.py L100-L101][ch-config-paths] | Phone + biometric login; not needed for the MVP |
| SecondarySeamlessLoginService / PrimarySeamlessLoginService | `/ext/auth/feature-guest/api/secondary/login/seamless`, `/EXT/auth/feature-user/api/secondary/login/seamless` | compact | [endpoints.json L191-L214][lj-endpoints] | Not documented by any library **[UNVERIFIED]** |

**Paths that are not Thrift**

| Path | Use | Evidence |
|---|---|---|
| `https://obs.line-apps.com/r/talk/m/<messageId>[/preview]` | Download plain media | [obs/mod.ts L79-L85][lj-obs-urls] |
| `https://obs.line-apps.com/r/talk/m/<messageId>/object_info.obs` | Media metadata JSON | same |
| `POST https://obs.line-apps.com/r/talk/m/reqseq` (or `/r/talk/m/<oid>`) with `X-Obs-Params` | Upload plain media | [obs/mod.ts L157-L268][lj-obs-upload] |
| `POST https://obs.line-apps.com/r/talk/{emi,emv,ema,emf}/<tempId>` | Upload E2EE media | [obs/mod.ts L295-L453][lj-obs-e2ee] |

`RequestClient.EXCEPTION_TYPES` maps each path to the struct that decodes
result field 1 ([request/mod.ts L33-L45][lj-req-exc]): `/S3 /S4 /SYNC3 /SYNC4
/api/v3p/rs /api/v4p/rs /api/v3/TalkService.do` → `TalkException`; `/CH3 /CH4`
→ `ChannelException`; `/SQ1` → `SquareException`; `/LIFF1` → `LiffException`.
Login-session RPCs on `/acct/lgn/sq/v1` throw `SecondaryQrCodeException`
([CHRLINE-Thrift SecondaryQrCodeLoginService.thrift][ct-sqr-service]).

---

## 3. Authentication and login

### 3.1 Overview

**MVP scope (owner decision 2026-12-03):** only the QR branch below (§3.2), with
certificate reuse to skip the PIN. The e-mail branch (§3.4) is reference only.

```
            ┌──────────────── QR (ForSecure, v3) ────────────────┐
 secondary  │ createSession → createQrCodeForSecure → show QR    │
 device     │ → long-poll checkQrCodeVerified                    │
 (us)       │ → verifyCertificate(cert)  ──ok──┐                 │
            │      └─fail→ createPinCode → show PIN              │
            │             → long-poll checkPinCodeVerified       │
            │ → qrCodeLoginV2ForSecure(nonce) ◄┘                 │
            │ → cert + TokenV3IssueResult + mid + E2EE keychain  │
            └────────────────────────────────────────────────────┘
            ┌──────────────── email + password ──────────────────┐
            │ getRSAKeyInfo → RSA(sessionKey,email,pw)           │
            │ → loginV2 / loginZ (type 2 = with E2EE secret)     │
            │    ├─ authToken present (cert reused) → done       │
            │    └─ verifier + PIN → show PIN                    │
            │        LSON:  GET /LF1 → keychain → confirmE2EELogin│
            │               → loginV2(type 1, verifier') → done  │
            │        LSOFF: code 89 → retry type 0 → GET /Q      │
            │               → loginV2(type 1, verifier) → done   │
            └────────────────────────────────────────────────────┘
 afterwards: getProfile (validates token) → verify E2EE key → start receiving
```

### 3.2 QR login, "ForSecure" (current; needed for LINE 26+)

linejs: "LINE 26+ requires the ForSecure QR login … legacy `createQrCode` is
silently expired by the server" ([SKILL.md L80-L87][lj-skill-constraints]). The
same comment is on [`createQrCodeForSecure` L818-L841][lj-login-qrsecure]. All
steps below use `/acct/lgn/sq/v1` (compact) unless marked otherwise. Reference
implementation: linejs [`requestSQR2` L248-L310][lj-login-sqr2]. The older
CHRLINE variant is [`requestSQR3` L361-L403][ch-api-sqr3].

| # | RPC (path) | Args (field ids) | Result (field ids) | Notes |
|---|---|---|---|---|
| 1 | `createSession()` | none | `1: string authSessionId` | No `x-line-access` ([L661-L663][lj-login-createsession]) |
| 2 | `createQrCodeForSecure(1: Req{1: authSessionId})` | | `CreateQrCodeForSecureResponse{1: string callbackUrl, 2: i32 longPollingMaxCount, 3: i32 longPollingIntervalSec, 4: string nonce}` | [CHRLINE-Thrift ttypes L1-L6][ct-sqr-ttypes]. linejs falls back to 12 polls × 30 s when 2/3 are missing. |
| 3 | client side | — | — | Create an X25519 (NaCl `box`) key pair. Append `?secret=<urlencode(base64(pub))>&e2eeVersion=1` to `callbackUrl` and render the result as a QR code ([e2ee/mod.ts L1195-L1204][lj-e2ee-sqrsecret]). Keep the private key for step 8. Crypto: [e2ee.md](./e2ee.md). |
| 4 | `checkQrCodeVerified(1: Req{1: authSessionId})` on **`/acct/lp/lgn/sq/v1`** | | void | Long-poll. Headers: `x-line-access: <authSessionId>`, `x-lst: <intervalSec*1000>`. Client timeout = interval + 5 s. A timeout or HTTP **408/410** means "not scanned yet": poll again, up to `longPollingMaxCount` times. Any other error is fatal ([L675-L707][lj-login-checkqr]). Live 2026-12-11 ([#50][live-50]): `createQrCodeForSecure` announced `longPollingMaxCount = 2` and `longPollingIntervalSec = 150`, and the call returned as soon as the phone scanned. |
| 5 | `verifyCertificate(1: Req{1: authSessionId, 2: string certificate})` | | void or exception | **Always call it**, with the certificate saved from an earlier login or with field 2 left out. Success skips the PIN ([L709-L726][lj-login-verifycert]). Without a certificate it answers `SecondaryQrCodeException` code `2` `VERIFICATION_FAILED` (live 2026-12-11). linejs calls it unconditionally and treats any error as "ask for a PIN" ([L276-L282][lj-login-sqr2-verify]). |
| 6 | `createPinCode(1: Req{1: authSessionId})` | | `1: string pinCode` | Only when step 5 failed. Show the 6-digit PIN; the user types it on the phone ([L728-L736][lj-login-createpin]). Called **without** step 5 first, it answers `SecondaryQrCodeException` code `100` `INVALID_CONTEXT`. The phone then reports a failed login on an "unknown" device (live 2026-12-11). An APK analysis reads `INVALID_CONTEXT` here as "not scanned yet" and says the app retries ([Tsubaki 2026-06-02][tsubaki-qr]); live, the scan had already been confirmed. |
| 7 | `checkPinCodeVerified(1: Req{1: authSessionId})` on `/acct/lp/lgn/sq/v1` | | void | Same long-poll rules as step 4 ([L738-L768][lj-login-checkpin]). LINE's help page says the PIN must be entered **within 3 minutes** ([help 50001182][help-pc-login]). |
| 8 | `qrCodeLoginV2ForSecure(1: Req{1: authSessionId, 2: string systemName, 3: string modelName, 4: bool autoLoginIsRequired, 5: string nonce})` | | `QrCodeLoginV2Response{1: string certificate, 2: string accessTokenV2, 3: TokenV3IssueResult tokenV3IssueResult, 4: string mid, 9: i64 lastBindTimestamp, 10: map<string,string> metaData}` | Request ids from linejs [L842-L881][lj-login-qrsecure-v2] and CHRLINE [LoginService.py L35-L54][ch-loginservice]. Response ids from [CHRLINE-Thrift ttypes L24-L31][ct-sqr-ttypes]. `nonce` comes from step 2. Live 2026-12-11 on `DESKTOPWIN`: the response held fields 1, 3, 4, 9 (`0`) and 10 only, with no 2, 5 or 6. The phone listed the session under the machine's hostname (`systemName`). |
| 9 | client side | — | — | Save `certificate` (it skips the PIN next time). Access token = `tokenV3IssueResult.1`, refresh token = `.2`. linejs stores `expire = durationUntilRefreshInSec (3) + tokenIssueTimeEpochSec (6)` ([L299-L307][lj-login-sqr2]). |
| 10 | E2EE hand-over | — | — | `metaData` (field 10) contains `encryptedKeyChain`, `publicKey`, `keyId`, `e2eeVersion` (and `hashKeyChain`). Decrypt it with the step-3 private key to get our Letter Sealing key pair ([CHRLINE `decodeE2EEKeyV1` L810-L829][ch-models-decodee2ee]; linejs [`decodeE2EEKeyV1` L495-L539][lj-e2ee-decode]). If `metaData` has no keychain (e.g. Letter Sealing is off), linejs registers a new key pair with `registerE2EEPublicKey` ([L1206-L1236][lj-e2ee-register]). Details: [e2ee.md](./e2ee.md). |
| 11 | `getProfile()` on `/S4` | | `Profile` | Validates the token and gives `mid`/displayName ([`ready()` L130-L140][lj-login-ready]). linejs then checks the stored key against `getE2EEPublicKeys()` and refuses to rotate keys on mismatch ([`verifyLoginKey` L168-L179][lj-e2ee-verify]). **Persist the token, refresh token, certificate and keys *before* this call.** During the `/enc` outage, linejs users whose `getProfile` failed after a successful QR login lost both the new session and the old one (`V3_TOKEN_CLIENT_LOGGED_OUT`) ([issue #280][lj-issue-280]). |

Field-id conflict on `QrCodeLoginV2Response`: linejs's comment says
`5: lastBindTimestamp, 6: metaData`, but its code reads `response[10] ??
metaData["e2eeInfo"]` ([L285-L298][lj-login-sqr2]). CHRLINE reads field 10 as
the metadata map, and CHRLINE-Thrift declares `9`/`10`. **Settled live on 2026-12-11:
`9: i64 lastBindTimestamp`, `10: map<string,string> metaData`** with the keys
`encryptedKeyChain`, `hashKeyChain`, `keyId`, `publicKey` and `e2eeVersion` (no `e2eeInfo`).
The keychain decrypted to three key pairs, and the current one matched `getE2EEPublicKeys`.

`systemName` / `modelName` values:

| Client | `2: systemName` | `3: modelName` | Source |
|---|---|---|---|
| **Official LINE for Windows** | PC hostname | PC model from WMI (Win32 computer model) | Vyline, which copies it ([login-flow.md L90-L99][vy-headers]; [analysis/login-qr.md L5-L11][vy-loginqr]) |
| linejs | `"linejs-v2"` | `"evex-device"` | [L842-L881][lj-login-qrsecure-v2] |
| CHRLINE | `APP_TYPE` | `SYSTEM_NAME` | [LoginService.py][ch-loginservice] |
| line-rs | machine model (DMI product name on Linux) for both; adds `keepLoggedIn` | | [line-rs README L117-L120][lr-readme-login] |

Decision (owner, 2026-12-03): **copy the official client.**

- `systemName` is the machine's hostname (`/etc/hostname` / `gethostname`).
- `modelName` is the Linux equivalent of the WMI model: `/sys/class/dmi/id/product_name`.
  Firmware placeholders such as `System Product Name` (line-rs
  [device.rs L97-L112][lr-device-model]) or a missing DMI should fall back to
  a generic PC name **[INFERENCE]**.
- These values are what the phone's 「ログイン中の端末」 list shows **[INFERENCE]**.
- Trade-off: the user cannot tell this session apart from a real LINE for
  Windows session in that list.

Errors: `SecondaryQrCodeException{1: code, 2: alertMessage}`. Code values
([thrift.ts `q80_EnumC33651c` L2516-L2525][lj-th-sqrexc]): `INTERNAL_ERROR=0,
ILLEGAL_ARGUMENT=1, VERIFICATION_FAILED=2, NOT_ALLOWED_QR_CODE_LOGIN=3,
VERIFICATION_NOTICE_FAILED=4, RETRY_LATER=5, INVALID_CONTEXT=100,
APP_UPGRADE_REQUIRED=101`. `NOT_ALLOWED_QR_CODE_LOGIN` probably means "Allow
login" is off on the main device ([help 20000132][help-main-sub]) **[INFERENCE]**.

### 3.3 Legacy QR flows (do not implement)

| Flow | RPCs | Result | Status |
|---|---|---|---|
| SQR v1 | `createQrCode(1:{1: authSessionId})` → … → `qrCodeLogin(1:{1: authSessionId, 2: systemName/device, 3: bool autoLoginIsRequired})` | `{1: certificate, 2: v1 authToken, 4: e2eeInfo, 5: mid}` | linejs [L216-L246][lj-login-sqr1]. The server expires these sessions on LINE 26+ ([SKILL.md L82][lj-skill-constraints]). |
| SQR v2 | `createQrCode` → … → `qrCodeLoginV2(1:{1,2: systemName,3: modelName,4: autoLogin})` | same shape as ForSecure | CHRLINE [requestSQR2 L320-L359][ch-api-sqr2]; it is the step-8 RPC without `nonce` |

### 3.4 Email + password login (reference only; not in the MVP)

> The owner excluded e-mail/password login from the MVP (2026-12-03). No
> password is handled. This section is kept so a later version can implement
> it; the RSA credential encryption below is not needed for the MVP.

Main devices can register an email and password; sub devices can use them to
log in ([help 50001182][help-pc-login]). beeper notes that accounts without an
email (e.g. phone- or Google-only sign-up) cannot use this path
([README L319-L329][bl-readme-login]).

**Step 1. RSA key.** `TalkService.getRSAKeyInfo(2: IdentityProvider provider)`
on `/api/v3/TalkService.do` (binary) returns
`RSAKey{1: keynm, 2: nvalue (hex), 3: evalue (hex), 4: sessionKey}`
([thrift.ts RSAKey][lj-th-rsakey]; IDL [chrline.thrift L7670][lj-chrline-talk]).
`IdentityProvider`: `UNKNOWN=0, LINE=1, NAVER_KR=2, LINE_PHONE=3`
([thrift.ts L418-L423][lj-th-idp]). Send **`2: LINE (1)`** as CHRLINE does
([api.py L553-L565][ch-api-rsa]). linejs sends `[[12,1,[[8,2,0]]]]`, a struct
in field 1 with provider 0, which does not match the IDL
([L609-L617][lj-login-rsa]). That it works anyway is **[UNVERIFIED]**.

**Step 2. Credentials.**

```
msg = chr(len(sessionKey)) + sessionKey + chr(len(email)) + email + chr(len(password)) + password
encData = hex( RSA_PKCS1_v1_5_encrypt(pub = (n = nvalue, e = evalue), utf8(msg)) )
```

Sources: linejs [L525-L541][lj-login-emailv2] with [rsa-verify.ts][lj-rsa]
(the commented-out reference implementation names `RSA_PKCS1_PADDING`), and
CHRLINE [api.py L162-L190][ch-api-email] (`rsa.encrypt`, PKCS#1 v1.5). Length
prefixes are one char each, so each field must be shorter than 256
**[INFERENCE]**.

**Step 3. E2EE secret (LSON accounts).** Create an X25519 key pair. Then
`secret = AES-256-ECB(key = SHA256(pinCode), plaintext = base64-decoded publicKey)`.
`pinCode` is a 6-digit PIN that the **client chooses** (linejs default
`"114514"`). The user types this PIN on the phone, and linejs emits it as the
PIN to show ([L536-L541][lj-login-emailv2]). Crypto: [e2ee.md](./e2ee.md).

**Step 4. `loginV2` (v3 token) or `loginZ` (v1 token)** on `/api/v3p/rs`
(binary; `/api/v4p/rs` compact on Android types). Signature:
`AuthService.loginZ(2: LoginRequest loginRequest) -> LoginResult`
([chrline.thrift L5391-L5392][lj-chrline-auth]). `loginV2` uses the same
argument struct (linejs [`loginV2()` L619-L659][lj-login-loginv2]).

`LoginRequest` ([chrline.thrift L2095-L2107][lj-chrline-loginreq]):

| id | type | name | value sent |
|---|---|---|---|
| 1 | i32 | `type` (`LoginType`: `ID_CREDENTIAL=0, QRCODE=1, ID_CREDENTIAL_WITH_E2EE=2`, [L265-L269][lj-chrline-logintype]) | 2 with an E2EE secret, 0 without, 1 when sending a `verifier` |
| 2 | i32 | `identityProvider` | 1 (LINE) |
| 3 | string | `identifier` | `keynm` |
| 4 | string | `password` | `encData` (hex) |
| 5 | bool | `keepLoggedIn` | linejs/CHRLINE send `false`; line-rs sends `true` |
| 6 | string | `accessLocation` | `""` |
| 7 | string | `systemName` | linejs: device type string. CHRLINE: `SYSTEM_NAME` |
| 8 | string | `certificate` | saved cert for this email, if any (skips the PIN) |
| 9 | string | `verifier` | step 6 only |
| 10 | string(binary) | `secret` | step 3 output (types 2 and 1) |
| 11 | i32 | `e2eeVersion` | 1 |
| 12 | string | (not in IDL) | linejs/CHRLINE send `"System Product Name"`. line-rs reports this is the ASUS firmware placeholder and sends the real model ([device.rs L97-L99][lr-device-model]) **[INFERENCE: modelName]** |

`LoginResult` ([thrift.ts L38986-L39037][lj-th-loginresult]):
`1: authToken, 2: certificate, 3: verifier, 4: pinCode, 5: LoginResultType type
(SUCCESS=1, REQUIRE_QRCODE=2, REQUIRE_DEVICE_CONFIRM=3, REQUIRE_SMS_CONFIRM=4),
6: i64 lastPrimaryBindTime, 7: displayMessage, 8: sessionForSMSConfirm,
9: TokenV3IssueResult tokenV3IssueResult, 10: mid`.

**Step 5. Branches.**

| Case | Detection | Next |
|---|---|---|
| Certificate accepted | `loginV2`: field 9 present. `loginZ`: field 1 present. | Done. Store the token(s) and the new certificate (field 2). |
| PIN needed, **LSON** (Letter Sealing ON) | no token, `3: verifier` present (CHRLINE logs "need device confirm" when `type == 3`) | Show the PIN (our own `pinCode` from step 3). `GET https://legy.line-apps.com/LF1` with `x-line-access: <verifier>` and `x-lhm: GET` blocks until the phone confirms. It returns JSON `{"result": {"metadata": {"encryptedKeyChain", "publicKey", "keyId", "e2eeVersion", …}}}`. Decrypt the keychain (§3.2 step 10). Compute `deviceSecret = encryptDeviceSecret(publicKey, ourPriv, encryptedKeyChain)` ([e2ee.md](./e2ee.md)). Call `confirmE2EELogin(1: string verifier, 2: binary deviceSecret) -> string` on `/api/v3p/rs` ([chrline.thrift L5385-L5387][lj-chrline-auth]); it returns a new verifier. Call `loginV2` again with `type=1`, `9: newVerifier`. (linejs [L556-L600][lj-login-emailv2]; beeper [LETTER_SEALING.md L40-L46][bl-ls-login]) |
| PIN needed, **LSOFF** | `loginV2(type 2)` throws **code 89** (`E2EE_SENDER_NOT_ALLOWED`, "not supported") | Get a **fresh** RSA key (LINE invalidates the old one after the failed attempt) and retry with `type 0`, no secret. Show the server-sent `4: pinCode`. `GET /Q` with `x-line-access: <verifier>` returns `{"result": {"verifier": …, "authPhase": "QRCODE_VERIFIED"}}`. Call `loginV2/loginZ(type 1, 9: result.verifier)`. (beeper [L47-L53][bl-ls-login]; CHRLINE [`if e.code == 89` L197][ch-api-email], [L283][ch-api-emailv2]; linejs [L469-L503][lj-login-email]) |
| `loginV2` fails with code 20 or 89 after `confirmE2EELogin` | CHRLINE falls back to `loginZ` (v1) | CHRLINE [api.py L279-L289][ch-api-emailv2] |

Long-poll timeouts: beeper holds `JQ` with `X-LST: 180000` and `LF1` with
`X-LST: 110000` (Chrome gateway, [client.go L243-L343][bl-client-jq]). Use
similar values on native. OkLine reports that **HTTP 410** during a PIN or QR
wait means the PIN timed out: restart the whole flow and do not poll again
([errors.md L98][ok-errors-http]).

Certificate reuse: linejs stores `cert:<email>` after email login and `qrCert`
after QR login ([login/mod.ts L91-L120][lj-login-cert]). Sending them back
(`LoginRequest.8`, `verifyCertificate`) skips the PIN step. This matches the
help-center statement that the verification number appears "on first login or
after reinstall" ([help 50001182][help-pc-login]).

### 3.5 Token types

| Kind | How you get it | Shape | Refreshable | Evidence |
|---|---|---|---|---|
| **v3 access token** | `TokenV3IssueResult.accessToken` (QR ForSecure, `loginV2`) | JWT (3 base64url parts; claims such as `ver`, `scp`, `exp`, `iat`) | yes, with `refreshToken` | linejs `isJwt` ([auth_token.ts][lj-authtoken]) |
| v3 refresh token | `TokenV3IssueResult.refreshToken` / `RefreshAccessTokenResponse.refreshToken` | opaque or JWT | — | [thrift.ts TokenV3IssueResult L25042-L25073][lj-th-tokenv3] |
| v1 auth token | `loginZ.authToken`, `qrCodeLogin.2` | opaque string | no | linejs `requestEmailLogin` / `requestSQR` |
| "primary" token | Main devices (Android/iOS) | `<mid>:<base64("iat: <sec*60>\n")>.<HMAC-SHA1>` from an auth key | n/a | [auth_token.ts L110-L119][lj-authtoken-primary]. Not relevant for us. |

`TokenV3IssueResult` = `{1: accessToken, 2: refreshToken, 3: i64
durationUntilRefreshInSec, 4: RefreshApiRetryPolicy{1: initialDelayInMillis,
2: maxDelayInMillis, 3: double multiplier, 4: double jitterRate}, 5:
loginSessionId, 6: i64 tokenIssueTimeEpochSec}` ([thrift.ts L25042-L25073][lj-th-tokenv3],
[L19001-L19022][lj-th-retrypolicy]).

Values seen live on 2026-12-11 (QR login, `DESKTOPWIN`): `durationUntilRefreshInSec =
395295` (about 4.6 days), and `RefreshApiRetryPolicy` = 200 ms initial delay, 104 857 600 ms
(about 29 h) maximum delay, multiplier 2.0, jitter 0.3. The access token was 547 bytes and
the refresh token 488 bytes long.

### 3.6 Refresh (`AccessTokenRefreshService`)

`refresh(1: RefreshAccessTokenRequest{1: refreshToken}) ->
RefreshAccessTokenResponse{1: accessToken, 2: i64 durationUntilRefreshInSec,
3: RetryPolicy retryPolicy, 4: i64 tokenIssueTimeEpochSec, 5: refreshToken}`
on `/EXT/auth/tokenrefresh/v1` (compact). It throws
`AccessTokenRefreshException{1: errorCode, 2: i64 reasonCode}`, where
`errorCode` is `INVALID_REQUEST=1000` or `RETRY_REQUIRED=1001`
([thrift.ts L18967-L19000][lj-th-refresh], [L2805-L2816][lj-th-refreshexc],
[L943-L946][lj-th-p70g]).

When to refresh:

- **Reactive** (linejs, CHRLINE). When any call returns
  `TalkException.code == MUST_REFRESH_V3_TOKEN (119)` and a refresh token is
  stored, call `refresh`, store the new access token, **store the rotated
  refresh token if present**, then replay the request once
  ([request/mod.ts L222-L260][lj-req-refresh], [auth/mod.ts L21-L41][lj-auth-tryrefresh];
  CHRLINE [models.py L650-L654][ch-models-119]). CHRLINE did not store the
  rotated refresh token ([models.py L108-L120][ch-models-refresh]). linejs's
  comment says that leads to failure on the next refresh.
- **Proactive** (line-rs). Refresh in the background once `now >
  tokenIssueTimeEpochSec + durationUntilRefreshInSec`. Use the server's retry
  policy for backoff. Afterwards call
  `reportRefreshedAccessToken(1: ReportRefreshedAccessTokenRequest{1: accessToken})`
  as a best effort ([line-rs README L171-L178][lr-readme-diff], [Config L56-L69][lr-config]).
  OkLine also advises proactive renewal ([errors.md L92-L93][ok-errors-refresh]).
  `reportRefreshedAccessToken` probably tells the server that the new token is
  in use **[INFERENCE]**. CHRLINE puts the *refresh* token into field 1, which
  looks like a bug ([AccessTokenRefreshService.py L19-L28][ch-atr]).

Recommendation: do both. Schedule a refresh at `expire` (from SQLite/keyring)
and handle 119 as a fallback.

| Refresh outcome | Action |
|---|---|
| `INVALID_REQUEST (1000)` | The session was revoked (logged out elsewhere, slot taken). **Re-login.** (OkLine maps the gateway code 10201 the same way, [errors.md L92][ok-errors-refresh]; line-rs treats it as auth-dead, [README L134][lr-readme-errors]) |
| `RETRY_REQUIRED (1001)` | Back off using `RefreshApiRetryPolicy` (initial/max delay, multiplier, jitter) and retry **[INFERENCE from field names]** |
| network error | retry with backoff; keep the old token until it fails |

### 3.7 Logout

| RPC | Path | Body | Notes |
|---|---|---|---|
| `AuthService.logoutV2()` | `/AS4` compact | no args | line-rs prefers it and falls back to `logoutZ` ([auth.rs L22-L48][lr-auth]) |
| `AuthService.logoutZ()` | `/RS4` compact | empty compact call: `82 21 00 07 "logoutZ" 00` | linejs hard-codes these bytes ([auth/mod.ts L247-L317][lj-auth-logoutz]); CHRLINE [AuthService.py L182-L186][ch-auth-logoutz] |
| `TalkService.logout` | — | — | CHRLINE marks it as not implemented ([TalkService.py L4450][ch-talk-logout]) |

After logout, drop the token, delete keyring secrets, stop the receive loop, and
keep the E2EE keys only if the user asked for that.

### 3.8 What to persist for re-login

| Item | Source | Store in | Why |
|---|---|---|---|
| access token | `TokenV3IssueResult.1`, `refresh().1`, `x-line-next-access` | **keyring** | Every request |
| refresh token | `TokenV3IssueResult.2`, `refresh().5` (rotates) | **keyring** | Silent renewal |
| expiry (`issue + duration`) and retry policy | `TokenV3IssueResult.3/4/6` | SQLite | Refresh scheduling |
| login certificate (per email and for QR) | `LoginResult.2`, `QrCodeLoginV2Response.1` | **keyring** | Skips the PIN on the next login ([L91-L120][lj-login-cert]) |
| E2EE private keys (all key ids from the keychain) | §3.2 step 10 / §3.4 | **keyring** (or encrypted blob) | Without them old and new sealed messages cannot be decrypted. linejs keeps every generation under `e2eeKeys:<keyId>` ([decodeE2EEKeyV1][lj-e2ee-decode], [kvTypes.ts][lj-kvtypes]) |
| own `mid`, profile | `QrCodeLoginV2Response.4`, `getProfile` | SQLite | Identity, "is this message mine" |
| device type, app version, systemName/modelName used at login | config | SQLite | Tokens are probably bound to the device type **[INFERENCE]**; a changed `x-line-application` may be rejected |
| `reqSeq` counters | §1.4 | SQLite | Must stay monotonic |
| sync cursors (`revision`, `globalRev`, `individualRev`) | §4.7 | SQLite | Resume receiving without a full sync |
| peer public keys, group shared keys | E2EE RPCs | SQLite (cache) | Can be fetched again |

linejs's `FileStorage` writes all of this to plaintext JSON, and its docs warn
about that ([auth.md L100-L117][lj-docs-auth]). We must not. See
[linux-platform.md](./linux-platform.md).

### 3.9 Device slots: what happens to the user's other sessions

LINE has one **main device** (the phone that created the account, iPhone or
Android) and several **sub devices**. The official compatibility matrix
([help 20000132][help-main-sub]) is:

| Device | Main | Sub |
|---|---|---|
| iPhone | yes | **no** |
| Android phone | yes | yes |
| iPad | yes | yes |
| Android tablet | yes | yes |
| Windows / macOS / Chrome | no | yes |

The main device must have **"ログイン許可" (Allow login)** turned on.

The help center lists these reasons why a sub device gets logged out
automatically ([help 50001462][help-sub-logout]): **logging in on another sub
device**, changing the email, password or phone number, a forced logout from the
main device's "logged-in devices" screen, account deletion or transfer, turning
off biometric login, network failures, and **"一定時間操作が確認されなかった場合"
(no activity for a certain time)**.

| Our device type | Slot we occupy | Effect on the user's existing official session | Evidence / confidence |
|---|---|---|---|
| `DESKTOPWIN` / `DESKTOPMAC` (**line4linux-rs default**) | "PC" (shared with official LINE for Windows **and** Mac) | **The user's official LINE for Windows/Mac session is logged out**, and logging in on the official app later logs us out. Only one PC at a time. | Vyline: "`DESKTOPWIN` / `DESKTOPMAC` (same slot as the official Desktop → kicks it)" ([dual-login-desktop.md L5-L22][vy-dual]; [openchat-square.en.md L174][vy-openchat]). Consistent with the third-party guides: appllio ("each type 1 unit: Android 1, PC 1, iPad 1; a 2nd PC logs out the 1st", tested on Mac 9.6.1, [appllio][appllio-multi]); Tanweb ([tanweb][tanweb-multi]). **Accepted by the owner (2026-12-03).** |
| `CHROMEOS` (gateway) | "Chrome" | Only one Chrome extension session can be active; the newer one wins | beeper README ([L25-L32][bl-readme-chrome]). Not used by line4linux-rs; the official Chrome app ends 2027-01-26 ([Impress][chrome-eol]) |
| `IOSIPAD` | "iPad" | Coexists with the official desktop app; Vyline uses it by default for exactly this reason ([dual-login-desktop.md][vy-dual]). It probably logs out a real iPad session **[INFERENCE from per-type rule]**, and Vyline warns that older sessions may expire ([selfhosting.md L156][vy-selfhost]) | appllio; Vyline |
| `ANDROIDSECONDARY` | "Android sub device" | The user's Android sub device (tablet or second phone) is logged out **[INFERENCE]** | appllio |
| `ANDROID` / `IOS` | **main device** | Logging in as the main device **moves the account** from the user's phone, with possible history loss | help 20000132; appllio ("forcing an iPhone as a sub device transfers the account") — **never do this** |
| `WATCHOS` / `WEAROS` | watch | **[UNVERIFIED]** | — |

The PC-slot row now has a direct observation (Vyline). The other rows rest on
official help pages and third-party consumer guides, because LINE does not
publish exact slot rules.

### 3.10 Approving another device (optional)

When the user logs in on another sub device, the primary device (and, for E2EE,
any keychain holder) can answer with
`AuthService.respondE2EELoginRequest(1: string verifier, 2: E2EEPublicKey publicKey,
3: binary encryptedKeyChain, 4: binary hashKeyChain, 5: ErrorCode errorCode)`
([chrline.thrift L5378-L5383][lj-chrline-auth]; linejs [L915-L946][lj-login-respond]
posts it to `/S4`). linejs sends `errorCode` 0 for accept; CHRLINE sends 95
(`SUCCESS`) ([AuthService.py L217-L232][ch-auth-respond]). A sub device like
ours does not need this for the MVP.

---

## 4. Messenger RPC catalogue

Conventions:

- Unless noted, the service is **TalkService on `/S4` (compact)**, exceptions are
  `TalkException`, and every call needs `x-line-access`.
- Argument ids come from linejs's APK-synced [packages/types/thrift.ts][lj-thrift-ts]
  (shortened to *thrift.ts*) or the hand-written IDL
  [resources/line/chrline.thrift][lj-chrline-talk] (*chrline.thrift*).
- `syncReason` is `Pb1_V7`/`TalkSyncReason`: `UNSPECIFIED=0, UNKNOWN=1,
  INITIALIZATION=2, OPERATION=3, FULL_SYNC=4, AUTO_REPAIR=5, MANUAL_REPAIR=6,
  INTERNAL=7, USER_INITIATED=8, PREMIUM_BACKUP_RESTORE=9`
  ([thrift.ts L1389-L1400][lj-th-v7]). linejs sends `INTERNAL` (7) for `getChats`.

### 4.1 Profile and settings

| RPC | Args | Returns | Notes |
|---|---|---|---|
| `getProfile(1: syncReason)` | | `Profile` (§5.5) | [thrift.ts L33858-L33864][lj-th-getprofile] |
| `getSettings(1: syncReason)` | | `Settings` | [thrift.ts L34710-L34716][lj-th-getsettings] |
| `updateProfileAttributes(1: i32 reqSeq, 2: UpdateProfileAttributesRequest)` | | void | display name / status message |
| `getServerTime()` | | i64 ms | [talk/mod.ts L1615-L1625][lj-talk-servertime] |
| `noop()` | | void | keep-alive or token check |
| `SettingsService.bulkGetSetting/bulkSetSetting` (`/US4`) | | | [endpoints.json L215-L219][lj-endpoints-settings] |

### 4.2 Contacts / friends

| RPC | Args (ids) | Returns | Notes |
|---|---|---|---|
| `getAllContactIds(1: syncReason)` | | `list<string>` mids | friends list ([thrift.ts L30860-L30866][lj-th-getallcontactids]) |
| `getContact(2: string id)` | | `Contact` | linejs [L1627-L1636][lj-talk-getcontact] |
| `getContacts(2: list<string> ids)` | | `list<Contact>` | linejs [L1640-L1652][lj-talk-getcontacts]. OkLine reports more than **100 mids** per call fails with `INVALID_LENGTH (6)`; chunk at 100 ([errors.md L46][ok-errors-codes]) |
| `getContactsV2(1: GetContactsV2Request{1: list<string> targetUserMids, 2: set<ContactCalendarEventType> neededContactCalendarEvents, 3: bool withUserStatus}, 2: syncReason)` | | `GetContactsV2Response{1: map<mid, ContactEntry{1: userStatus, 2: snapshotTimeMillis, 3: Contact contact, 4: calendarEvents}>}` | [chrline.thrift L7157-L7161][lj-chrline-getcontactsv2req], [thrift.ts L38950-L38979][lj-th-contactsv2]; linejs [L1653-L1665][lj-talk-getcontactsv2] |
| `RelationService.getContactsV3` (`/RE4`) | `1: GetContactsV3Request` | `GetContactsV3Response` | **Not available on DESKTOPWIN** ([SKILL.md L86][lj-skill-constraints]) |
| `findAndAddContactsByMid(1: i32 reqSeq, 2: string mid, 3: ContactType type, 4: string reference)` | | `map<mid, Contact>` | add a friend ([chrline.thrift L7662][lj-chrline-talk]) |
| `RelationService.addFriendByMid(1: AddFriendByMidRequest{1: reqSeq, 2: userMid, 3: tracking})` | | | newer add-friend ([thrift.ts L3715-L3731][lj-th-addfriend]) |
| `findContactByUserid(2: string searchId)` | | `Contact` | search by LINE ID ([thrift.ts L30662-L30668][lj-th-findbyuserid]) |
| `findContactByUserTicket(2: string ticketIdWithTag)` | | `Contact` | QR or invite ticket |
| `getBlockedContactIds()`, `blockContact`, `unblockContact` | | | |
| `updateContactSetting(1: reqSeq, 2: mid, 3: ContactSetting flag, 4: value)` | | | mute, rename, favorite |

### 4.3 Chats and groups

linejs calls group and room objects "chats". Mid prefix `c` = group, `r` =
legacy room (§5.1).

| RPC | Args | Returns | Notes |
|---|---|---|---|
| `getAllChatMids(1: GetAllChatMidsRequest{1: bool withMemberChats, 2: bool withInvitedChats}, 2: syncReason)` | | `{1: set<string> memberChatMids, 2: set<string> invitedChatMids}` | [thrift.ts L8925-L8948][lj-th-getallchatmids] |
| `getChats(1: GetChatsRequest{1: list<string> chatMids, 2: bool withMembers, 3: bool withInvitees}, 2: syncReason)` | | `{1: list<Chat> chats}` | linejs [L1534-L1553][lj-talk-getchats]. Chunk at 100 ([OkLine][ok-errors-codes]) |
| `createChat(1: CreateChatRequest{1: reqSeq, 2: Pb1_Z2 type, 3: name, 4: set<string> targetUserMids, 5: picturePath})` | | `{1: Chat}` | [thrift.ts L7239-L7265][lj-th-createchat] |
| `acceptChatInvitation(1: {1: reqSeq, 2: chatMid})` | | | [thrift.ts L3519-L3530][lj-th-acceptinv] |
| `rejectChatInvitation(1: {1: reqSeq, 2: chatMid})` | | | [L19188-L19199][lj-th-rejectinv] |
| `inviteIntoChat(1: {1: reqSeq, 2: chatMid, 3: set<string> targetUserMids})` | | | [L12773-L12789][lj-th-invite] |
| `cancelChatInvitation(1: {1: reqSeq, 2: chatMid, 3: set targetUserMids})` | | | [L5698-L5714][lj-th-cancelinv] |
| `deleteSelfFromChat(1: {1: reqSeq, 2: chatMid, 3: i64 lastSeenMessageDeliveredTime, 4: lastSeenMessageId, 5: i64 lastMessageDeliveredTime, 6: lastMessageId})` | | | leave group ([L7603-L7634][lj-th-deleteself]) |
| `deleteOtherFromChat(1: {1: reqSeq, 2: chatMid, 3: set targetUserMids})` | | | kick ([L7579-L7595][lj-th-deleteother]) |
| `updateChat(1: {1: reqSeq, 2: Chat chat, 3: Pb1_O2 updatedAttribute})` | | | `updatedAttribute` is a bit mask: `NAME=1, PICTURE_STATUS=2, PREVENTED_JOIN_BY_TICKET=4, NOTIFICATION_SETTING=8, INVITATION_TICKET=16, FAVORITE_TIMESTAMP=32, CHAT_TYPE=64, PENALTY=128` ([L25230-L25246][lj-th-updatechat], [L1333-L1342][lj-th-o2]) |
| `findChatByTicket`, `acceptChatInvitationByTicket`, `reissueChatTicket` | `1: request` | | join by link |
| `getChatRoomAnnouncements(2: string chatRoomMid)` | | announcements | [thrift.ts L31648-L31654][lj-th-announcements] |
| `setChatHiddenStatus`, `sendChatRemoved(1: seq, 2: chatMid, 3: lastMessageId, 4: byte sessionId)` | | | hide or delete a chat locally ([L37455-L37476][lj-th-sendchatremoved]) |
| `getRoomsV2(2: list<string> roomIds)` | | `list<Room>` | legacy `r` rooms |

### 4.4 Messages

| RPC | Args | Returns | Notes |
|---|---|---|---|
| **`sendMessage(1: i32 seq, 2: Message message)`** | | `Message` (server copy with `id`, `createdTime`) | [thrift.ts L37508-L37519][lj-th-sendmessage]; linejs [L92-L181][lj-talk-send]; CHRLINE [L24-L106][ch-talk-send] |
| `unsendMessage(1: i32 seq, 2: string messageId)` | | void | own messages only (`NOT_YOUR_MESSAGE` 28) ([L38090-L38101][lj-th-unsend]) |
| **`sendChatChecked(1: i32 seq, 2: string chatMid, 3: string lastMessageId, 4: byte sessionId)`** | | void | Read receipt: marks everything up to `lastMessageId` as read. `chatMid` is the **chat**: the group mid, or the **peer's mid** in a 1:1 chat. linejs fixed a bug where it passed the sender ([talk.ts L97-L136][lj-msg-read]; [thrift.ts L37426-L37447][lj-th-chatchecked]) |
| `getMessageReadRange(2: list<string> chatIds, 3: syncReason)` | | `list<TMessageReadRange{1: chatId, 2: map<mid, list<TMessageReadRangeEntry{1: i64 startMessageId, 2: i64 endMessageId, 3: i64 startTime, 4: i64 endTime}>>}>` | Who read up to where; use it to show 既読 counts. Entry struct from [chrline.thrift L2599-L2609][lj-chrline-readrange]; thrift.ts has an unresolved `th` reference here (§7.3) |
| **`getMessageBoxes(2: MessageBoxListRequest{1: minChatId, 2: maxChatId, 3: bool activeOnly, 4: i32 messageBoxCountLimit, 5: bool withUnreadCount, 6: i32 lastMessagesPerMessageBoxCount, 7: bool unreadOnly, 8: i64 lastOpRevision}, 3: syncReason)`** | | `MessageBoxList{1: list<ExtendedMessageBox>, 2: bool hasNext}` | Chat list with unread counts and last messages. Page with `minChatId`/`hasNext` **[INFERENCE]**. ([thrift.ts L15229-L15282][lj-th-messagebox], [L32941-L32952][lj-th-getmessageboxes]) |
| **`getRecentMessagesV2(2: string messageBoxId, 3: i32 messagesCount)`** | | `list<Message>` | Last N messages of a chat ([thrift.ts L33670-L33681][lj-th-recent]; linejs [L1600-L1610][lj-talk-recent]) |
| **`getPreviousMessagesV2WithRequest(2: GetPreviousMessagesV2Request{1: messageBoxId, 2: MessageBoxV2MessageId endMessageId{1: i64 deliveredTime, 2: i64 messageId}, 3: i32 messagesCount, 4: bool withReadCount, 5: bool receivedOnly, 6: i64 lastOpRevision}, 3: syncReason)`** | | `list<Message>` | Scroll back. linejs starts from `box.lastDeliveredMessageId` ([chat/mod.ts L158-L180][lj-chat-fetch]; [thrift.ts L10843-L10874][lj-th-prevreq]) |
| `react(1: ReactRequest{1: i32 reqSeq, 2: i64 messageId, 3: ReactionType{1: MessageReactionType predefinedReactionType}})` | | void | `MessageReactionType`: `ALL=0, UNDO=1, NICE=2, LOVE=3, FUN=4, AMAZING=5, SAD=6, OMG=7` ([thrift.ts L18863-L18942][lj-th-react], [L2094-L2103][lj-th-reactiontype]). `messageId` is i64: parse the string id. |
| `cancelReaction(1: CancelReactionRequest{1: reqSeq, 2: i64 messageId})` | | void | [L5736-L5747][lj-th-cancelreaction] |
| `determineMediaMessageFlow(1: {1: chatMid})` | | flow | Decides between E2EE and plain media for a chat ([L7719-L7725][lj-th-mediaflow]); `REFRESH_MEDIA_FLOW` (122) means call it again |
| `sendPostback(2: SendPostbackRequest)` | | | Bot buttons |
| `createChatRoomAnnouncement`, `removeChatRoomAnnouncement` | | | pin a message (linejs [talk.ts L141-L159][lj-msg-announce]) |
| `editMessage` (OpType 158 `EDIT_MESSAGE` exists) | | | Not in linejs IDL. line-rs added it from LINE macOS 26.5 RE, unverified live ([README L207-L214][lr-readme-re]) **[UNVERIFIED]** |

**Building `Message` for `sendMessage`** (fields in §5.2):

| Case | Set |
|---|---|
| Text | `2: to` (user, group or room mid), `10: text`, `15: contentType = NONE (0)`, `18: contentMetadata = {}`. linejs also sends `5: createdTime=0, 6: deliveredTime=0, 14: hasContent=false, 19: sessionId=0` ([L130-L157][lj-talk-send]) |
| Reply | `21: relatedMessageId = <target id>`, `22: messageRelationType = REPLY (3)`, `24: relatedMessageServiceCode = TALK (1)` (SQUARE=2 for OpenChat) ([L150-L156][lj-talk-send]; enums [L1048-L1053][lj-th-reltype], [L1000-L1004][lj-th-svccode]) |
| Mention | text contains the visible `@name`. `contentMetadata["MENTION"] = '{"MENTIONEES":[{"S":"<start>","E":"<end>","M":"<mid>"}]}'`. Use `"A":"1"` instead of `M` for @all. S and E are offsets into `text` given as **strings** ([utils.ts L54-L81][lj-msg-mention]; CHRLINE [helpers.py L336-L375][ch-helpers-mention]). They are **UTF-16 code-unit** offsets: linejs computes them with JS `String.length`, and on 2026-12-11 a mention placed right after 😀 (a surrogate pair) lined up both ways between the official phone app and our client ([#50][live-50]). |
| Emoji (sticon) in text | `contentMetadata["REPLACE"] = {"sticon":{"resources":[{S,E,productId,sticonId,version,resourceType}]}}` and `STICON_OWNERSHIP = ["<productId>",…]` ([utils.ts L1-L103][lj-msg-mention]). linejs puts any text at `S..E` (default `(linejs)`). LINE's Messaging API marks each LINE emoji with a `$` in `text` ([Messaging API reference, text message](https://developers.line.biz/en/reference/messaging-api/#text-message), checked 2026-12-09); line4linux sends `$` the same way **[INFERENCE: the Talk wire accepts it like the official clients]**. |
| Sticker | `contentType = STICKER (7)`, `contentMetadata = {STKPKGID, STKID, STKVER, STKTXT?, STKOPT?}` ([internal-types.ts][lj-msg-types]); beeper also sends `STKHASH` = the package's `stickerHash` ([send_message.go L305-L318][bl-stk-send]). `STKOPT` follows the package's resource type: none (static), `A` (animated), `S` (sound), `AS`, `P` (popup), `PS`; received messages also carry `T` and `CT` (name and custom-text stickers) ([sticker.go L23-L60][bl-stk-recv]). Image URLs: [line-protocol.md §7.6](./line-protocol.md#76-download-previews-metadata-cdn-patterns). Which packages the user can send from: §4.11. Whether an account can send stickers it does not own is **[UNVERIFIED]** (`USER_NOT_STICKER_OWNER` = 32 exists). |
| Location | `contentType = LOCATION (15)`, `11: Location{1: title, 2: address, 3: double latitude, 4: double longitude, 5: phone, 6: categoryId, 7: provider, 8: accuracy, 9: altitudeMeters}` ([thrift.ts L14776-L14822][lj-th-location]; CHRLINE [L145-L147][ch-talk-sendlocation]) |
| Contact card | `contentType = CONTACT (13)`, `contentMetadata = {mid, displayName}` ([CHRLINE L136-L143][ch-talk-sendcontact]) |
| E2EE text/location | `20: chunks` (5 entries), `contentMetadata += {e2eeVersion: "2", contentType: "<n>", e2eeMark: "2"}`, no `text` ([L104-L127][lj-talk-send]; CHRLINE [L165-L175][ch-talk-sende2ee]). Chunk format: [e2ee.md](./e2ee.md) |
| Flex | **Don't**: personal accounts get `INCOMPATIBLE_APP_VERSION (11)` ([OkLine errors.md L74][ok-errors-codes]) |

**Plain or sealed?** linejs sends plain first. On an `E2EE*` error code it
retries once encrypted ([L158-L180][lj-talk-send]). CHRLINE switches to E2EE on
`82` or `99` ([L100-L103][ch-talk-send]). beeper checks the peer or group key
first and uses plain only when the peer has none, caching the result for 1 h
([LETTER_SEALING.md L55-L66][bl-ls-send]). line-rs encrypts first when the chat
uses Letter Sealing and retries up to 3× **with the same reqSeq**, applying the
fix the error code asks for ([README L197-L203][lr-readme-diff]).

Recommended: the beeper/line-rs approach (probe, then encrypt first). Owner
decision (2026-12-03) for the plaintext case:

1. When the probe shows that the peer or group cannot use Letter Sealing (no
   peer key, no group key, `E2EE_RECEIVER_DISABLED` 88 and similar), ask the
   user **once per chat** before the first plain send.
2. Store that consent per chat.
3. Show a persistent 「暗号化されていません」 badge on the chat from then on.

Never fall back to plain silently. A plain send into a sealed chat is refused
with 82 (§6.2).

### 4.5 Media (OBS), summary

The upload and download protocol (`X-Obs-Params`, object ids) comes from linejs
[obs/mod.ts][lj-obs-e2ee]. E2EE crypto is in [e2ee.md](./e2ee.md).

| Direction | Plain chat | Letter-Sealed chat |
|---|---|---|
| Send | Two variants exist. (a) linejs: `POST /r/talk/m/reqseq` with `X-Obs-Params = base64(JSON{ver:"2.0", name, type, oid:"reqseq", reqseq, tomid, cat?, duration?})`; the server creates the message ([L157-L214][lj-obs-upload]). (b) beeper: `sendMessage` first, then upload to `/r/talk/m/<serverMessageId>` ([LETTER_SEALING.md L60-L66][bl-ls-send]). | Encrypt with a fresh key material. Upload to `/r/talk/<emi\|emv\|ema\|emf>/reqid-<uuid>`; the object id comes back in `x-obs-oid`. Upload previews as `<oid>__ud-preview` and video hashes as `__ud-hash`. Then `sendMessage` with `chunks` and `contentMetadata{SID: emi…, OID, FILE_SIZE, e2eeVersion:"2", MEDIA_CONTENT_INFO|DURATION}` ([L295-L453][lj-obs-e2ee]) |
| Receive | `GET /r/talk/m/<messageId>` (`/preview` for the thumbnail) with `x-line-access` and `x-line-application`. Metadata: `/object_info.obs` ([L79-L152][lj-obs-urls]). `contentMetadata.DOWNLOAD_URL`/`PREVIEW_URL` override this when present ([talk.ts L359-L385][lj-msg-getdata]) | `GET /r/talk/<SID>/<OID>` with an `X-Talk-Meta` header (base64 JSON containing a binary-Thrift `{4: id, 27: []}` message), then decrypt with the key material from `chunks` ([L455-L493][lj-obs-download]) |
| Content types | IMAGE=1, VIDEO=2, AUDIO=3, FILE=14 | same |
| File metadata keys | `FILE_NAME`, `FILE_SIZE`, `FILE_EXPIRE_TIMESTAMP` (seconds) ([internal-types.ts][lj-msg-types]) | |

### 4.6 E2EE key RPCs (names and purpose only)

All are on TalkService `/S4`. Crypto and the order of calls are in [e2ee.md](./e2ee.md).

| RPC | Args | Purpose |
|---|---|---|
| `getE2EEPublicKeys()` | — | Our own registered public keys; check the stored key after login ([chrline.thrift L4923][lj-chrline-e2eekeys]) |
| `registerE2EEPublicKey(1: i32 reqSeq, 2: E2EEPublicKey{1: version, 2: keyId, 4: binary keyData, 5: i64 createdTime})` | | Register a new key pair when no keychain was handed over. The server assigns `keyId`. ([chrline.thrift L7675][lj-chrline-talk], [L1347-L1352][lj-chrline-e2eepk]) |
| `negotiateE2EEPublicKey(2: string mid)` | | Peer's current public key and whether E2EE is allowed ([thrift.ts L35761-L35767][lj-th-negotiate]) |
| `getE2EEPublicKey(2: string mid, 3: i32 keyVersion, 4: i32 keyId)` | | A peer's specific key, by the id found in message chunks ([L32195-L32211][lj-th-gete2eepk]) |
| `getLastE2EEPublicKeys(2: string chatMid)` | | Members' keys for a group ([L32773-L32779][lj-th-lastpks]) |
| `registerE2EEGroupKey(2: i32 keyVersion, 3: chatMid, 4: list<mid> members, 5: list<i32> keyIds, 6: list<binary> encryptedSharedKeys)` | | Create or rotate a group shared key (error 99 `E2EE_RECREATE_GROUP_KEY`) ([L36449-L36476][lj-th-reggroupkey]) |
| `getE2EEGroupSharedKey(2: keyVersion, 3: chatMid, 4: i32 groupKeyId)` / `getLastE2EEGroupSharedKey(2: keyVersion, 3: chatMid)` | | Fetch the group key that our key encrypts ([L32128-L32144][lj-th-groupkey], [L32749-L32760][lj-th-lastgroupkey]) |
| `requestE2EEKeyExchange`, `respondE2EEKeyExchange`, `getE2EEPublicKeysEx` | | Key exchange / resend helpers (CHRLINE) |
| `E2EEKeyBackupService.getE2EEKeyBackupCertificates/Info` (`/EKBS4`) | | Key backup; not needed for the MVP |

### 4.7 Receiving events (names only; mechanics in line-protocol.md)

| Mechanism | RPC / path | Used by | Notes |
|---|---|---|---|
| **PUSH** (HTTP/2 long-lived stream) | `/PUSH/1/subs?m=<services>`, carrying `sync` (service 8) and Square `fetchMyEvents` (service 3) | linejs current (`listenTalkEvents`) ([polling/mod.ts L158-L228][lj-poll-push]) | Needs HTTP/2 |
| **sync** | `SyncService.sync(1: SyncRequest{1: i64 lastRevision, 2: i32 count, 3: i64 lastGlobalRevision, 4: i64 lastIndividualRevision, 5: fullSyncRequestReason, 6: map<i32,i64> lastPartialFullSyncs})` on `/SYNC4` | linejs (polling path marked deprecated, [L91-L145][lj-poll-sync]); CHRLINE for IOS/IOSIPAD/ANDROID/CHROMEOS ([poll.py L12-L16][ch-poll]) | Returns `{1: OperationResponse{1: list<Operation>, 2: bool hasMoreOps, 3: TGlobalEvents{2: lastRevision}, 4: TIndividualEvents{2: lastRevision}}, 2: FullSyncResponse{1: set<i32> reasons, 2: i64 nextRevision}, 3: PartialFullSyncResponse}` ([thrift.ts L24529-L24561][lj-th-syncreq], [L17172-L17188][lj-th-x7], [L16388-L16409][lj-th-opresp]) |
| **fetchOps** | `fetchOps(2: i64 localRev, 3: i32 count, 4: i64 globalRev, 5: i64 individualRev) -> list<Operation>` on `/P5` (TMoreCompact), long-poll about 110 s | CHRLINE for other devices ([L1781-L1829][ch-talk-fetchops]; [chrline.thrift L7689][lj-chrline-talk]) | An `END_OF_OPERATION (0)` op carries the new cursors: `param1` = individualRev, `param2` = globalRev (each split on `\x1e`) |
| `getLastOpRevision()` | — | — | Initial cursor ([chrline.thrift L7708][lj-chrline-talk]) |
| Square `fetchMyEvents` | `/SQ1` | OpenChat | |

Which mechanism works on `DESKTOPWIN`: during the `/enc` outage, linejs users on
`DESKTOPWIN` and `ANDROIDSECONDARY` reported that plain `/SYNC4` returned `200`,
with an occasional idle `410` as the long-poll window closed, on an HTTP/1.1
connection ([issue #280][lj-issue-280]). CHRLINE's 2023 rule "sync only on
IOS/IOSIPAD/ANDROID/CHROMEOS" therefore looks outdated **[INFERENCE]**.
Integrator default: **long-poll `/SYNC4` first, PUSH later.** linejs's
maintained path is PUSH.

### 4.8 OpenChat / Square (post-MVP, reference only)

> Outside the MVP (owner decision 2026-12-03), like calls (§4.9), the in-app
> LIFF browser (`LiffService`, `/LIFF1`) and VOOM/Notes/Albums (channel tokens
> via `ChannelService`). Links in messages open in the system browser.

`SquareService` on `/SQ1` (compact, `SquareException`), message RPCs:
`getJoinedSquares`, `getJoinedSquareChats`, `getSquare`, `getSquareChat`,
`getSquareChatMembers`, `fetchMyEvents`, `fetchSquareChatEvents`,
`sendMessage` (wrapped: `1: {1: reqSeq, 2: squareChatMid, 3: {1: Message}}`,
[CHRLINE L80-L91][ch-talk-send]), `unsendMessage`, `reactToMessage`,
`markAsRead`, `joinSquare`, `joinSquareChat`, `leaveSquareChat`,
`searchSquares`. All 113 `SquareService_*_args` structs are in thrift.ts and
use canonical, unobfuscated names ([scripts/apk/README.md L56][lj-apk-readme]).
Mid prefixes: `s` square, `m` square chat, `p` square member, `t` thread.

### 4.9 Calls (post-MVP, reference only)

linejs has a call stack (`client/features/call/*`: SIP, SRTP, ICE, Opus,
"planet/cassini" transport). `CallService` lives on `/V4`. Out of scope for the
MVP. Incoming calls arrive as `NOTIFIED_RECEIVED_CALL` (50) and `CANCEL_CALL`
(51) operations (linejs reads `param1` = call or caller mid, `param2` =
token/from, `param3` = JSON or kind, [call/mod.ts L383-L394][lj-call-ops]). Show
these as "missed call" items only.

### 4.10 Device gating ("API method not capable")

- linejs: `DESKTOPWIN` lacks APIs that `ANDROID` has, e.g. `getContactsV3` and
  `getContactCalendarEvents`. Such calls fail with *"API method not capable"*;
  switch device type or use a legacy fallback ([SKILL.md L80-L87][lj-skill-constraints]).
- VOOM channel tokens (post-MVP): `DESKTOPWIN` cannot get them;
  `ANDROIDSECONDARY` can ([SKILL.md L76][lj-skill-roadmap]).
- CHRLINE: `sync` only on `IOS, IOSIPAD, ANDROID, CHROMEOS`, `fetchOps` elsewhere
  ([config.py L134][ch-config-v3]) (2023).
- Plan: wrap every RPC so it returns a typed `NotCapable` error and the UI hides
  the feature.

### 4.11 Sticker and emoji packages the user can send (`ShopService`)

Researched 2026-12-11 (issue #48). Every reference that lists the user's sticker
packages uses one RPC on `ShopService` (`/TSHOP4`):

```text
getOwnedProductSummaries(2: string shopId, 3: i32 offset, 4: i32 limit,
                         5: Locale{1: string language, 2: string country})
    -> ProductSummaryList   throws(1: ShopException)
```

`shopId` is `"stickershop"` for sticker packages and `"sticonshop"` for LINE emoji
(sticon) products.

| Source | Surface | What it shows |
|---|---|---|
| linejs | native, `/TSHOP4`, compact | Wrapper ([shop/mod.ts L12-L19, L57-L67][lj-shop-mod]); args 2–5 ([line.thrift L14670-L14680][lj-th-owned-args]). The generated entry is damaged: it adds `1: LiffViewWithoutUserContextRequest`, and the result is the unresolved `YN0_Ob1_N0` with LIFF/Channel exceptions ([thrift.ts L33324-L33367][lj-ts-owned]), apparently merged with another method of the same name **[INFERENCE]**. linejs's client layer never calls it. Take the args from linejs and the result from CHRLINE-Thrift. |
| CHRLINE | native, `/TSHOP4`, binary | Hand-encoded args 2–5 with `Locale{1, 2}` ([ShopService.py L62-L72][ch-shop-owned]; path [config.py L98][ch-config-paths]) |
| CHRLINE-Thrift, linejs `chrline.thrift` | IDL | `ProductSummaryList getOwnedProductSummaries() throws(1: ShopException e)` ([ShopService.thrift L18][ct-shop-service], [chrline.thrift L10351][lj-chrline-shop]); structs ([ttypes.thrift L406-L463][ct-shop-ttypes]) |
| OkLine | Chrome gateway (reference only) | Positional args `["stickershop", 0, 1000, {"language": "ja", "country": "JP"}]`; pages of 1000 until `totalSize` ([ENDPOINTS.md L789-L798][ok-shop-owned]; [channel_shop.py L32-L66][ok-shop-py]) |
| beeper | Chrome gateway (reference only) | The whole pipeline: pages of 1000, `country` = the profile's `regionCode`, sticker ids from `stickerIdRanges`, `STKOPT` from the resource type, emoji ids from the CDN `meta.json` ([stickers.go L9-L76][bl-stk-owned]; [imagepack.go L79-L254][bl-stk-pack]) |

The DeepWiki claim this issue started from is therefore backed by four independent
clients, two of them on the native surface. No source shows a **`DESKTOPWIN`** session
calling it, and none reports "API method not capable" for it (§4.10): **[UNVERIFIED for
`DESKTOPWIN`]**, to settle in the owner's live test.

**Response.** CHRLINE-Thrift ([ttypes.thrift L406-L463][ct-shop-ttypes]) and linejs
([line.thrift L8650-L8683][lj-th-productsummary]) agree on the field ids:

| Struct | Fields |
|---|---|
| `ProductSummaryList` | `1: list<ProductSummary> productList, 2: i32 offset, 3: i32 totalSize` |
| `ProductSummary` | `1: string id, 11: string name, 21: i64 latestVersion, 25: ApplicationVersionRange, 32: bool grantedByDefault, 92: map<string,string> attributes, 93: ProductTypeSummary productTypeSummary, 94: i64 validUntil, 95: i32 validFor, 96: i64 installedTime, 97: ProductAvailability availability (PURCHASE_ONLY=0, PURCHASE_OR_SUBSCRIPTION=1, SUBSCRIPTION_ONLY=2), 98: string authorId, 99: bool canAutoDownload, 100: PromotionInfo` |
| `ProductTypeSummary` (`Ob1_P0` in linejs, [L8020-L8024][lj-th-producttypesummary]) | `1: StickerSummary stickerSummary, 2: ThemeSummary themeSummary, 3: SticonSummary sticonSummary`; one is set per product |
| `StickerSummary` | `1: list<StickerIdRange{1: i64 start, 2: i32 size}> stickerIdRanges, 2: i64 suggestVersion, 3: string stickerHash, 4: bool defaultDisplayOnKeyboard, 5: StickerResourceType stickerResourceType, 6: ImageTextProperty nameTextProperty, 7: bool availableForPhotoEdit, 8: PopupLayer (FOREGROUND=0, BACKGROUND=1), 9: StickerSize (NORMAL=0, BIG=1), 10: bool availableForCombinationSticker` ([L10562-L10630][lj-th-stickersummary]) |
| `StickerResourceType` | `STATIC=1, ANIMATION=2, SOUND=3, ANIMATION_SOUND=4, POPUP=5, POPUP_SOUND=6` ([line.thrift L2045-L2052][lj-th-stickerrestype]); the APK-synced thrift.ts adds `NAME_TEXT=7, PER_STICKER_TEXT=8` ([thrift.ts L1831-L1840][lj-ts-stickerrestype]; also CHRLINE-Thrift) |
| `SticonSummary` | `1: i64 suggestVersion, 2: bool availableForPhotoEdit, 3: SticonResourceType (STATIC=1, ANIMATION=2)` |
| `ShopException` | `1: code, 2: string reason, 3: map<string,string> parameterMap`; codes `NOT_FOUND=16642`, `NOT_AVAILABLE=16643`, `ALREADY_EXPIRED=16654`, `AUTHENTICATION_FAILED=16897`, `INTERNAL_SERVER_ERROR=20737`, `SERVICE_IN_MAINTENANCE_MODE=20738`, `SERVICE_UNAVAILABLE=20739`, … ([L796-L820][lj-th-shopcodes], [L3334-L3338][lj-th-shopexception]) |

**From a summary to a picker package** (beeper `productVersion`, `productStickers`,
`productSticons`, [imagepack.go L142-L219][bl-stk-pack]):

- `STKPKGID` = `id`, `STKVER` = `latestVersion`; the display name is `name`, localised by
  `Locale`.
- Sticker ids: each range gives `start, start+1, …, start+size-1`, in order. No CDN
  metadata is needed for stickers.
- `STKOPT` from `stickerResourceType`: 1 → none, 2 → `A`, 3 → `S`, 4 → `AS`, 5 → `P`,
  6 → `PS`. beeper also sends `STKHASH` = `stickerHash` and `STKTXT` = the package name
  ([send_message.go L305-L318][bl-stk-send]). beeper rejects types 7 and 8; their stickers
  carry per-user text (`STKOPT` `T` and `CT` on receive), so line4linux leaves them out of the
  picker **[INFERENCE]**. line4linux sends `STKHASH` but leaves `STKTXT` unset; what the
  official client puts there, and whether peers need it, is **[UNVERIFIED]**.
- `validUntil == -1` means no expiry; beeper skips products whose `validUntil` has passed.
- Emoji products carry no ids in the summary. beeper fetches
  `https://stickershop.line-scdn.net/sticonshop/v1/product/<id>/android/meta.json` and reads
  `orders` (ids in display order) and `altTexts`. `sticonResourceType == 2` means animated.
- Image URLs: [line-protocol.md §7.6](./line-protocol.md#76-download-previews-metadata-cdn-patterns).

**Recently used and recently received.** No reference has an RPC for either, and no
settings attribute or `OpType` names one. The official apps keep these lists on the device
**[INFERENCE]**. line4linux keeps recently used stickers locally (updated on each send) and
derives recently received ones from the `STICKER` messages in its database. Neither needs
a network call.

**When to call it.** OkLine and beeper call it once per shop, with no polling. A page of
1000 covers a typical account in one call per shop. Refresh after login, on
`NOTIFIED_UPDATE_PURCHASES` (OpType 47, [line.thrift L1025][lj-th-op47]; its meaning comes
from the name only, **[INFERENCE]**), and on the user's request. `Locale`: OkLine sends
`ja`/`JP`, beeper `en` and the profile's `regionCode`. line4linux sends `ja` and the
profile's `regionCode` **[INFERENCE]**.

Open (§9 #15): whether `DESKTOPWIN` may call it, whether default packages
(`grantedByDefault`) and LINEスタンプ プレミアム subscription packages are listed, and
whether a PC can send subscription stickers (the codes `PRODUCT_IS_NOT_PREMIUM` and
`PRODUCT_IS_NOT_AVAILABLE_FOR_USER` exist, [line.thrift L837-L839][lj-th-shopcodes]).

---

## 5. Core data model

Field ids come from linejs `packages/types/thrift.ts` (APK-synced) unless
noted.

### 5.1 MIDs

| Prefix | `MIDType` value | Meaning |
|---|---|---|
| `u` | USER = 0 | user |
| `r` | ROOM = 1 | legacy multi-user room |
| `c` | GROUP = 2 | group ("chat") |
| `s` | SQUARE = 3 | OpenChat community |
| `m` | SQUARE_CHAT = 4 | OpenChat room |
| `p` | SQUARE_MEMBER = 5 | OpenChat member |
| `v` | BOT = 6 | bot |
| `t` | SQUARE_THREAD = 7 | OpenChat thread |

Sources: [thrift.ts MIDType L437-L446][lj-th-midtype], [`getToType` L216-L228][lj-core-totype].
A mid is a prefix plus 32 hex chars ([auth_token.ts `looksLikeAuthKey`][lj-authtoken];
linejs log redaction uses the regex `[ucrpmst][0-9a-f]{32}`).

### 5.2 `Message`

([thrift.ts L15120-L15228][lj-th-message]; the older [line.thrift L7604-L7625][lj-linethrift-message]
does not have field 28.)

| id | type | name | Notes |
|---|---|---|---|
| 1 | string | `from` | sender mid (`_from` in Python) |
| 2 | string | `to` | recipient: peer mid (1:1), group or room mid |
| 3 | MIDType | `toType` | |
| 4 | string | `id` | decimal i64 as a string |
| 5 | i64 | `createdTime` | ms |
| 6 | i64 | `deliveredTime` | ms |
| 10 | string | `text` | absent when E2EE |
| 11 | Location | `location` | |
| 14 | bool | `hasContent` | media attached |
| 15 | ContentType | `contentType` | §5.3 |
| 17 | string | `contentPreview` | |
| 18 | map<string,string> | `contentMetadata` | §5.4 |
| 19 | byte | `sessionId` | |
| 20 | `list<binary>` | `chunks` | E2EE ciphertext parts. chunks[3]/[4] hold sender and receiver key ids ([OkLine ENDPOINTS.md][ok-endpoints-md]) |
| 21 | string | `relatedMessageId` | reply or forward target |
| 22 | enum | `messageRelationType` | `FORWARD=0, AUTO_REPLY=1, SUBORDINATE=2, REPLY=3` |
| 23 | i32 | `readCount` | group read count |
| 24 | enum | `relatedMessageServiceCode` | `UNKNOWN=0, TALK=1, SQUARE=2` |
| 25 | enum | `appExtensionType` | |
| 27 | `list<Reaction>` | `reactions` | `Reaction{1: fromUserMid, 2: i64 atMillis, 3: ReactionType}` ([L18919-L18935][lj-th-reaction]) |
| 28 | i64 | `updatedTime` | edited time (newer builds) |

Which chat a message belongs to: for a group or room it is `to`. For a 1:1 chat
it is `to` if `from == me`, else `from` ([talk.ts L97-L103][lj-msg-chatmid]).
Edited messages carry `contentMetadata.EDITED = "true"` and/or `UPDATED_TIME`
([talk.ts L409-L430][lj-msg-edited]).

### 5.3 `ContentType`

`NONE=0` (text), `IMAGE=1`, `VIDEO=2`, `AUDIO=3`, `HTML=4`, `PDF=5`,
`CALL=6`, `STICKER=7`, `PRESENCE=8`, `GIFT=9`, `GROUPBOARD=10`, `APPLINK=11`,
`LINK=12`, `CONTACT=13`, `FILE=14`, `LOCATION=15`, `POSTNOTIFICATION=16`,
`RICH=17`, `CHATEVENT=18` (system message), `MUSIC=19`, `PAYMENT=20`,
`EXTIMAGE=21`, `FLEX=22` ([thrift.ts L232-L256][lj-th-contenttype]).

### 5.4 Common `contentMetadata` keys

| Key(s) | Used with | Meaning | Source |
|---|---|---|---|
| `MENTION` | text | JSON `{"MENTIONEES":[{S,E,M\|A}]}` | [utils.ts][lj-msg-mention] |
| `REPLACE`, `STICON_OWNERSHIP` | text | inline LINE emoji | same |
| `STKPKGID`, `STKID`, `STKVER`, `STKTXT`, `STKOPT` | STICKER | sticker package, id, version, alt text, `A` = animated | [internal-types.ts][lj-msg-types] |
| `mid`, `displayName` | CONTACT | shared contact | same; [CHRLINE][ch-talk-sendcontact] |
| `FILE_NAME`, `FILE_SIZE`, `FILE_EXPIRE_TIMESTAMP` | FILE | file info | [internal-types.ts][lj-msg-types] |
| `OID`, `SID`, `MEDIA_CONTENT_INFO`, `DURATION`, `DOWNLOAD_URL`, `PREVIEW_URL` | media | OBS object id, namespace, media info | [obs/mod.ts L428-L452][lj-obs-e2ee], [talk.ts L359-L385][lj-msg-getdata] |
| `e2eeVersion`, `contentType`, `e2eeMark` | any E2EE message | sealed-message markers | [talk/mod.ts L117-L123][lj-talk-send] |
| `FLEX_VER`, `FLEX_JSON`, `ALT_TEXT`, `EFFECT_TAG` | FLEX | flex message (receive only) | [internal-types.ts][lj-msg-types] |
| `EDITED`, `UPDATED_TIME` | any | edited marker | [talk.ts L409-L430][lj-msg-edited] |
| `MSGTPL`, `PRDTYPE`, `STKPKGID`/`PRDID` | GIFT | gift message | CHRLINE [L153-L163][ch-talk-sendgift] |

### 5.5 `Contact` and `Profile`

`Contact` ([thrift.ts L6886-L7048][lj-th-contact]): `1: mid, 2: i64 createdTime,
10: ContactType type, 11: ContactStatus status (UNSPECIFIED=0, FRIEND=1,
FRIEND_BLOCKED=2, RECOMMEND=3, RECOMMEND_BLOCKED=4, DELETED=5,
DELETED_BLOCKED=6), 21: relation (ONEWAY=0, BOTH=1, NOT_REGISTERED=2),
22: displayName, 23: phoneticName, 24: pictureStatus, 25: thumbnailUrl,
26: statusMessage, 27: displayNameOverridden, 28: i64 favoriteTime,
31-34: capable{VoiceCall,VideoCall,Myhome,Buddy}, 35: i32 attributes,
36: i64 settings, 37: picturePath, 39: friendRequestStatus, 40: musicProfile,
42: videoProfile, 43: statusMessageContentMetadata, 44: avatarProfile,
47: nftProfile, 48: pictureSource, 49: profileId, 50: premiumBlocked,
51: hiddenFromList`.

`Profile` ([L18035-L18147][lj-th-profile]): `1: mid, 3: userid, 10: phone,
11: email, 12: regionCode, 20: displayName, 21: phoneticName,
22: pictureStatus, 23: thumbnailUrl, 24: statusMessage, 31/32:
allowSearchBy{Userid,Email}, 33: picturePath, … 40: profileId, 41: profileType,
42: createdTimeMillis`.

Profile image URL: `https://profile.line-scdn.net` + `picturePath`
([OkLine endpoints.py L36][ok-endpoints]) **[INFERENCE for exact concatenation]**.

### 5.6 `Chat`

`Chat` ([thrift.ts L6034-L6075][lj-th-chat]): `1: Pb1_Z2 type (GROUP=0, ROOM=1,
PEER=2), 2: chatMid, 3: i64 createdTime, 4: bool notificationDisabled,
5: i64 favoriteTimestamp, 6: chatName, 7: picturePath, 8: extra{1: GroupExtra
groupExtra, 2: peerExtra}`.

`GroupExtra` ([L12352-L12400][lj-th-groupextra]): `1: creator,
2: preventedJoinByTicket, 3: invitationTicket, 4: map<mid, i64 joinTime>
memberMids, 5: map<mid, i64> inviteeMids, 6: addFriendDisabled,
7: ticketDisabled, 8: autoName, 9: penalized`.

1:1 conversations are not `Chat` objects. Their "chat id" (message box id) is
the peer's mid **[INFERENCE from `sendChatChecked` / message-box usage]**.

### 5.7 `Operation` and `OpType`

`Operation` (`Pb1_C13154r6` in thrift.ts [L16865-L16916][lj-th-operation];
named `Operation` in [chrline.thrift L2207-L2218][lj-chrline-operation]):
`1: i64 revision, 2: i64 createdTime, 3: OpType type, 4: i32 reqSeq,
5: checksum, 7: OpStatus status (NORMAL=0, ALERT_DISABLED=1, ALWAYS=2),
10: param1, 11: param2, 12: param3, 20: Message message`.

OpType values relevant to a client ([thrift.ts L786-L942][lj-th-optype]; 155
values in total, the newest being `NOTIFIED_GCS_CONSUMABLE_BADGE=170`). The
`param` columns come from beeper's handler ([sync.go L2264-L2505][bl-sync-ops],
[consts.go][bl-consts]). beeper observed them on the **Chrome gateway**. The
Operation struct is the same on native, so we assume the same meaning
**[INFERENCE]**.

| Value | Name | param1 | param2 | param3 | Client action |
|---|---|---|---|---|---|
| 0 | `END_OF_OPERATION` | individualRev (`\x1e`-separated) | globalRev | | update sync cursors ([CHRLINE L1810-L1822][ch-talk-fetchops]) |
| 2 | `NOTIFIED_UPDATE_PROFILE` | mid | | | refresh contact |
| 4 / 5 | `ADD_CONTACT` / `NOTIFIED_ADD_CONTACT` | mid | | | |
| 6 / 7 | `BLOCK_CONTACT` / `UNBLOCK_CONTACT` | mid | `RECOMMEND` (sometimes) | | |
| **25** | `SEND_MESSAGE` | | | | our own message (maybe sent from another device). `message` set. Drop it if `reqSeq` is one we sent. |
| **26** | `RECEIVE_MESSAGE` | | | | incoming message, `message` set |
| 40 | `SEND_CHAT_CHECKED` | chatMid | lastMessageId | | we read the chat (on another device) |
| 41 | `SEND_CHAT_REMOVED` | chatMid | lastMessageId | | chat deleted locally elsewhere |
| 47 | `NOTIFIED_UPDATE_PURCHASES` | | | | re-fetch owned sticker and emoji products (§4.11) **[INFERENCE: from the name; params unknown]** |
| 49 | `UPDATE_CONTACT` | mid | | | refresh contact |
| 50 / 51 | `NOTIFIED_RECEIVED_CALL` / `CANCEL_CALL` | caller mid, or call id | token, or caller mid | JSON or kind | §4.9. linejs reads 50 both ways: its audio-call parser takes `param1` as the caller (a user mid that is not ours) and `param2` as a token ([incoming.ts L59-L74][lj-call-audio]); its generic parser takes `param1` as the call id and `param2` as the caller ([call/mod.ts L380-L395][lj-call-ops]) **[UNVERIFIED]** (2026-12-11) |
| 54 | `FAILED_SEND_MESSAGE` | | | | mark as failed **[INFERENCE]** |
| **55** | `NOTIFIED_READ_MESSAGE` | chatMid | reader mid | messageId | read receipt from someone else |
| 60 / 61 | `NOTIFIED_JOIN_CHAT` / `NOTIFIED_LEAVE_CHAT` | chatMid (61: either order, check the prefix) | member mid | | membership |
| 62 | `NOTIFIED_TYPING` | | | | typing indicator **[UNVERIFIED params]** |
| **64 / 65** | `DESTROY_MESSAGE` / `NOTIFIED_DESTROY_MESSAGE` (unsend) | chatMid | messageId | | mark the message as unsent (送信取消); line4linux keeps the local copy (owner decision 2026-12-08) |
| 73–77 | `NOTIFIED_E2EE_KEY_EXCHANGE_REQ/RESP`, `…_MESSAGE_RESEND_REQ/RESP`, `NOTIFIED_E2EE_KEY_UPDATE` | | | | see e2ee.md |
| 121 / 122 | `UPDATE_CHAT` / `NOTIFIED_UPDATE_CHAT` | chatMid | | | re-fetch the chat |
| 120 | `CREATE_CHAT` | chatMid | | | |
| 123 / 124 | `INVITE_INTO_CHAT` / `NOTIFIED_INVITE_INTO_CHAT` | chatMid | inviter **[UNVERIFIED]** | invitees, `\x1e`-separated **[UNVERIFIED]** | pending invitation. line-rs reads `param2`/`param3` from LINE macOS RE ([listen.rs L198-L335][lr-listen], 2026-12-11) |
| 125 / 126 | `CANCEL_CHAT_INVITATION` / `NOTIFIED_…` | chatMid | | invitee | |
| 127 / 128 | `DELETE_SELF_FROM_CHAT` / `NOTIFIED_…` | chatMid | 128: who left **[UNVERIFIED]** | | we (or someone) left. line-rs reads `param2` of 128 as the member ([listen.rs][lr-listen]) |
| 129 / 130 | `ACCEPT_CHAT_INVITATION` / `NOTIFIED_…` | chatMid | 130: who joined **[UNVERIFIED]** | | line-rs reads `param2` of 130 as the member ([listen.rs][lr-listen]) |
| 131 | `REJECT_CHAT_INVITATION` | chatMid | | | |
| 132 / 133 | `DELETE_OTHER_FROM_CHAT` / `NOTIFIED_…` | chatMid | actor | removed mid(s) | kick. line-rs splits `param3` of 133 on `\x1e` ([listen.rs][lr-listen]); beeper takes the removed member of 132 from `param2` ([sync.go][bl-sync-ops]) **[UNVERIFIED]** |
| **139 / 140** | `SEND_REACTION` / `NOTIFIED_SEND_REACTION` | messageId | JSON `{"chatMid", "curr": {"predefinedReactionType": n} \| {"paidReactionType": {...}} \| null}` | actor mid (140) | `curr == null` means the reaction was removed ([beeper reaction.go L18-L62][bl-reaction]). 139 is always our own; a 140 without `param3` is attributed to `chatMid` only when that is a user ([sync.go L1624-L1641][bl-reaction-sender]) |
| 158 / 159 | `EDIT_MESSAGE` / `NOTIFIED_EDIT_MESSAGE` | | | | message edited; `message` is set, with `EDITED`/`UPDATED_TIME` metadata, and is decrypted like a received one ([client.ts L183-L197][lj-client-edit], [talk.ts L409-L430][lj-msg-edited]) **[UNVERIFIED params]** |

---

## 6. Errors, recovery, rate limits

### 6.1 How errors arrive

A Thrift result struct has `0: success` and `1: <Exception>`. If field 0 is
missing and other fields are present, the call failed. A `void` method answers
with an **empty** struct, and that is a success ([request/mod.ts L186-L191][lj-req-exc-detect]).
`TalkException{1: ErrorCode code, 2: string reason, 3: map<string,string>
parameterMap}` ([thrift.ts L3333-L3350][lj-th-talkexc]). Read **both** `code`
and `reason`: logout reasons arrive in `reason` (§6.3).

### 6.2 Common `ErrorCode` values and what to do

Full enum: [thrift.ts L268-L399][lj-th-errorcode] (values 0–135).

| Code | Name | Meaning / when seen | Recovery |
|---|---|---|---|
| 0 | `ILLEGAL_ARGUMENT` | malformed request | Fix the call; don't retry |
| 1 | `AUTHENTICATION_FAILED` | Dead session. On sub devices this is a forced logout; `reason` often carries a logout reason. | **Re-login** ([OkLine errors.md L66][ok-errors-codes]; [line-rs session.rs L38-L43][lr-session-reasons]) |
| 4 | `EXCESSIVE_ACCESS` | rate limit / ban signal | **Stop**, back off for minutes ([OkLine L69][ok-errors-codes]) |
| 5 | `NOT_FOUND` | | |
| 6 | `INVALID_LENGTH` | more than 100 ids in `getContacts`/`getChats` | chunk at 100 |
| 7 | `NOT_AVAILABLE_USER` | account deleted or suspended | stop; tell the user |
| 8 | `NOT_AUTHORIZED_DEVICE` | Device revoked (logged out from the phone, slot taken) | **Re-login**. linejs drops the token and emits `end` ([request/mod.ts L236-L239][lj-req-notauth]) |
| 9 / 10 / 36 | `INVALID_MID` / `NOT_A_MEMBER` / `NOT_FRIEND` | bad target | don't retry |
| 11 | `INCOMPATIBLE_APP_VERSION` | Old app version. Also returned for Flex from personal accounts. | update `appVersion` |
| 20 | `INTERNAL_ERROR` | also seen on `loginV2` fallback | CHRLINE falls back to `loginZ` |
| 25 / 26 | `NO_SUCH_MESSAGE_BOX` / `NOT_AVAILABLE_MESSAGE_BOX` | | |
| 28 | `NOT_YOUR_MESSAGE` | unsend of another user's message | |
| 35 | `ABUSE_BLOCK` | abuse block | stop sending entirely; tell the user |
| 50 | `MUST_UPGRADE` | | update `appVersion` |
| 58 | `CONGESTION_CONTROL` | overload / anti-abuse | back off |
| 64 | `MESSAGE_NOT_FOUND` | react/unsend target gone | drop |
| 82 | `E2EE_RETRY_ENCRYPT` | plain send into a sealed chat | encrypt and resend ([CHRLINE L100-L103][ch-talk-send]) |
| 83 / 84 | `E2EE_UPDATE_SENDER_KEY` / `E2EE_UPDATE_RECEIVER_KEY` | stale key | re-negotiate, re-encrypt, retry with the same reqSeq |
| 86 | `E2EE_INVALID_VERSION` | e.g. `"not allowed contentType"` when `contentType` is missing ([talk/mod.ts L100-L108][lj-talk-send]) | fix the message |
| 87 / 88 | `E2EE_SENDER_DISABLED` / `E2EE_RECEIVER_DISABLED` | Letter Sealing off on one side | send plain |
| **89** | `E2EE_SENDER_NOT_ALLOWED` | During login: the account is LSOFF, so the E2EE login is "not supported" | §3.4 LSOFF branch |
| 90 | `E2EE_RECEIVER_NOT_ALLOWED` | | tell the user |
| 99 | `E2EE_RECREATE_GROUP_KEY` | | `registerE2EEGroupKey`, retry |
| 101 | `SERVER_BUSY` | | back off |
| 115 | `SHOULD_RETRY` | transient | retry once |
| **119** | `MUST_REFRESH_V3_TOKEN` | access token expired | `refresh()`, replay **once** (§3.6) |
| 120 | `ALREADY_EXPIRED` | | |
| 122 | `REFRESH_MEDIA_FLOW` | stale media flow | call `determineMediaMessageFlow` again, retry once |
| 127 / 128 | `MESSAGE_NOT_EDITABLE[_TIMELIMIT]` | edit rejected | |

The task brief also listed **10051**. That is a Chrome-gateway *envelope* code
(`RESPONSE_ERROR`, wrapping an inner TalkException), not a native ErrorCode
([OkLine errors.md L80-L95][ok-errors-gw]). See [chrome-gateway.md](./chrome-gateway.md).

### 6.3 Logout reasons (session is gone, re-login)

These strings show up in `TalkException.code` or `reason`:

`NOT_AUTHORIZED_DEVICE`, `AUTHENTICATION_DIVESTED_BY_OTHER_DEVICE`, `EXPIRED`,
`LOG_OUT`, `REVOKE`, `DEVICE_LOSE`, `IDENTIFY_MODIFIED`,
`V3_TOKEN_CLIENT_LOGGED_OUT`, `DELETED_ACCOUNT`, and anything starting with
`suspended`.

Sources: CHRLINE `logOutList` ([models.py L635-L649][ch-models-logout]) and
line-rs `LogoutReason` ([session.rs L19-L47][lr-session-reasons], names taken
from LINE macOS 26.5 by static RE). line-rs warns that `EXPIRED`, `LOG_OUT` and
`REVOKE` are too generic to match on their own (an expired *invitation ticket*
also says EXPIRED), so it only accepts them in auth contexts
([L90-L98][lr-session-reasons]).

### 6.4 HTTP status

| Status | Meaning | Source |
|---|---|---|
| 200 with an exception in the body | Thrift error (§6.1) | |
| 400 / 401 / 403 | not logged in or token rejected; try refresh, else re-login | CHRLINE sets `is_login = False` ([models.py L661-L662][ch-models-http]); OkLine ([errors.md L96-L100][ok-errors-http]) |
| 408 | long-poll window elapsed (normal) | linejs `checkQrCodeVerified` |
| 410 | During login polls: QR/PIN expired, restart the flow. CHRLINE treats it as "no result" elsewhere. | [OkLine L98][ok-errors-http]; [CHRLINE L663-L664][ch-models-http] |
| 429 / 5xx | rate-limited / server error, back off | [line-rs README L137-L138][lr-readme-errors] |

### 6.5 Rate limits and ban risk

- LINE publishes no limits for this surface. Observed signals are
  `EXCESSIVE_ACCESS (4)`, `ABUSE_BLOCK (35)`, `CONGESTION_CONTROL (58)` and HTTP
  429.
- OkLine recommends a token bucket of **about 3 requests/s sustained, 5 at
  most**, and stopping for minutes on 4, 35 or 58 ([errors.md L111-L125][ok-errors-ratelimit]).
  These numbers are its recommendation, not measured limits.
- linejs: *"There is a possibility to banned your account if you tried login
  many times, so you should use authToken"* ([auth.md L60][lj-docs-auth-ban]).
  It also says not to loop password logins on errors ([L117][lj-docs-auth]).
- line-rs README: LINE "can restrict or ban the account" ([README L14][lr-readme-tos]).
- Behaviours to avoid: repeated logins (store and reuse tokens and certificates);
  tight send loops; bulk `findAndAddContacts*` or invites; fetching every chat's
  history at start-up (fetch lazily, page by page); reusing `reqSeq`; claiming a
  main-device type.
- Using an unofficial client probably violates LINE's terms of service
  **[INFERENCE; see prior-art.md for the ToS discussion]**.

---

## 7. IDL sourcing and codegen

### 7.1 The IDL candidates

| Source | Format | Coverage / freshness | Field names | License | Notes |
|---|---|---|---|---|---|
| linejs `packages/types/thrift.ts` | TS object: `{fid, name, type\|struct\|list\|map\|set}` per field, enums as maps | **2,843 types**. Synced from **LINE Android APK** (last report: 26.14.0) | R8-obfuscated names where no canonical name exists (`Pb1_C13154r6` = Operation, `Pb1_X7` = SyncResponse, `Pb1_Z2` = ChatType …) | MIT | **Most current**, but not an IDL. Has gaps (`getContactsV2_args`, `GetContactsV2Request`, `getE2EEPublicKeys_args`, login structs missing) and artifacts (e.g. `registerE2EEPublicKey_args` lists fields `1: uh e, 2: publicKey, 0: success` ([L36508-L36524][lj-th-regpk]); `TMessageReadRange.ranges` points to the unresolved type `th`) |
| linejs `resources/line/line.thrift` | Thrift IDL, **structs and enums only, no `service` blocks** | 17,173 lines; older jadx extraction (`scripts/thrift/java2thrift.ts`) that seeded thrift.ts ([tool.ts L32-L46][lj-thrift-tool]) | same obfuscated names | MIT | Stale: e.g. `Message` lacks field 28 `updatedTime`, `OpType` stops at 152 |
| linejs `resources/line/chrline.thrift` | Thrift IDL **with services** (TalkService, AuthService, SyncService, SecondaryQrCodeLoginService, Square…) | 10,482 lines; CHRLINE-era hand-written names | **readable** (`Operation`, `LoginRequest`, `E2EEPublicKey`, `TalkSyncReason`) | BSD-3 origin, inside an MIT repo | Some methods have empty arg lists (`registerE2EEGroupKey()`, `cancelReaction()`) |
| DeachSword/CHRLINE-Thrift | Thrift IDL split per service (`subs/*/…thrift`) | 2023 | readable | Apache-2.0 | Has `CreateQrCodeForSecureResponse`, `QrCodeLoginV2Response`, `TokenV3IssueResult` |
| softnetics/line-rs `resources/line.thrift` | IDL with methods appended from LINE macOS 26.5 RE | Nov 2026 | readable | MIT | Extra methods (`editMessage`, `getMessagesByIds`, `logoutV2`, …) are not checked against the live server ([README L207-L214][lr-readme-re]) |

### 7.2 How linejs keeps it current

1. `scripts/fetch_line_apk.py` downloads the newest LINE Android APK bundle from
   APKMirror ([scripts/apk/README.md L18-L35][lj-apk-readme]). **We must not
   download or commit LINE binaries.** Only consume the MIT-licensed output.
2. `scripts/apk/sync_from_apk.ts` runs: apktool baksmali → recover `(name,
   ttype, fid)` triples from `<clinit>` field descriptors (these are wire
   invariants, so R8 shading does not matter) → diff against `thrift.ts` →
   apply additive changes by confidence tier (A: canonical name, B: wire RPC
   string, C: field-name overlap) → regenerate `line_types.ts` → type-check
   ([README L37-L109][lj-apk-readme]).
3. `scripts/thrift/sync_thrift.ts` merges an external IDL (e.g. CHRLINE-Thrift)
   into `thrift.ts`, additive only ([sync_thrift.ts L1-L35][lj-thrift-sync]).
4. `scripts/apk/extract_services.ts` recovers RPC catalogues only for the Square
   family. `TalkService.Client` is fully shaded ([README L118][lj-apk-readme]).
   So **TalkService method argument ids** still come from hand-written wrappers
   and chrline.thrift.

### 7.3 Recommendation for Rust codegen (line-protocol crate)

**Decided (owner, 2026-12-08).** Do not generate the whole 2,843-type schema. Use a
**curated, checked-in IDL subset** with readable names. It is our own file; upstream IDL
files are not vendored wholesale, except to start a rewrite from one or to carry a custom
patch:

1. Start from `chrline.thrift`'s readable names and service signatures
   (TalkService, AuthService, SyncService, SecondaryQrCodeLoginService,
   AccessTokenRefreshService).
2. Overwrite every struct and enum used by the MVP with field ids and types from
   **`packages/types/thrift.ts`**, which is APK-synced. This adds, for example,
   `Message.28 updatedTime`, `Contact.50/51`, `GroupExtra.9` and `OpType` up to
   170.
3. Add the login structs that neither file has completely (`LoginRequest` from
   chrline.thrift, `QrCodeLoginV2Response`/`CreateQrCodeForSecureResponse` from
   CHRLINE-Thrift, `QrCodeLoginV2ForSecureRequest` from the linejs comments,
   §3.2).
4. Keep a provenance comment per struct (source file + SHA), so agents can check
   it again.
5. Decoders must **skip unknown fields** and accept unknown enum values (store
   them as `Unknown(i32)`). LINE adds fields all the time (the APK-sync README
   says diffs are "purely additive in the common case").
6. Write a small script (not shipped) that diffs our IDL against a newer linejs
   `thrift.ts` to catch new fields.

How to write the IDL: hand-written Rust types, or a build-time generator from
the curated `.thrift`. That choice belongs to [line-protocol.md](./line-protocol.md).

---

## 8. Implementation notes for line4linux-rs

### 8.1 Crate mapping

The crate split follows the integrator's canonical map for all prepare docs.
The right column says what this document adds to each crate.

| Crate | Kind | Canonical responsibility | From this document |
|---|---|---|---|
| `line-core` | lib | Shared domain types (ids/mids, Chat, Message, Contact, Profile, events) with serde. No I/O, crypto, sqlx or GPUI. | Mid parsing and `MIDType` (§5.1); Message, ContentType and `contentMetadata` keys (§5.2–5.4); Contact, Profile, Chat (§5.5–5.6); typed events for the OpTypes in §5.7; pure builders/parsers for MENTION, sticker and reaction-`param2` JSON (§4.4, §5.7) |
| `line-protocol` | lib | Wire level: Thrift codecs (binary, compact, TMoreCompact), Rust types generated from the IDL, LEGY HTTPS transport and headers, HTTP/2 push framing, OBS media HTTP, and E2EE crypto as pure functions in `line_protocol::e2ee` | Device profile copying the official Windows client and header builder (§1.1–1.3, profile C, `x-line-next-access` surfaced to the caller); host list with `legy-backup` failover, plain HTTPS by default and `/enc` optional/off (§2.1); result/exception decoding (§6.1); OBS paths (§4.5); QR login E2EE secret and keychain hand-over crypto (§3.2 steps 3 and 10). RSA credential encryption (§3.4) is post-MVP. TMoreCompact is only needed for `/P5`, `/S5`, `/SYNC5` |
| `line-api` | lib | Typed service clients, login flows (QR ForSecure + PIN, e-mail), token refresh, Thrift ↔ line-core mapping | Service table (§2.2: path + protocol + exception per RPC); RPC wrappers (§4; Square, Call, LIFF and VOOM clients are post-MVP); QR login state machine as resumable steps that emit "show QR" / "show PIN", with certificate reuse (§3.2). E-mail login (§3.4) is post-MVP by owner decision. Refresh, `reportRefreshedAccessToken`, logout (§3.6–3.7); error classifier incl. logout reasons and must-upgrade signals (§1.1.1, §6) |
| `line-service` | lib | Daemon engine: session lifecycle, sync loop (long-poll `/SYNC4` first, push later) persisting revisions, send queue and rate limiter, E2EE key management and caches, SQLCipher storage via sqlx, Secret Service via oo7, media cache | Persist credentials before the first `getProfile` (§3.2 step 11). What to store where (§3.8): tokens, refresh token, certificates and E2EE private keys in oo7; cursors, `reqSeq` counters, profile, key caches and per-chat plaintext consent in SQLCipher. Proactive refresh scheduler. Identity profile read from config with a pinned default; no runtime `update_info.json` polling (§1.1.1). Rate limiter ≤ 3 req/s, stopping on 4/35/58 (§6.5). E2EE send-retry policy reusing the same `reqSeq` (§4.4). The MVP sync loop is long-poll `/SYNC4` first, with PUSH added later (§4.7) |
| `line-ipc` | lib | Daemon↔GUI protocol (postcard, Unix socket, handshake) | Login events (`LoginQr{url}`, `LoginPin{pin}`, `LoginDone`), `SessionKicked{reason}`, `NotCapable{feature}`, `UpgradeRequired`, device-type setting with the "this logs out PC版LINE" confirmation |
| `line-daemon` | bin | systemd user service; wires line-service to the IPC server; notifications, tray, unread badge | Notify on `SessionKicked` (e.g. the official desktop app took the PC slot back) |
| `line-gui` | bin | gpui-ce app, Japanese UI, OKLCH theme; IPC client only | Render the QR (needs a QR crate), show the PIN, device-type setting, slot warning before login (§1.1, §3.9), the once-per-chat plaintext prompt and the 「暗号化されていません」 badge (§4.4); links open in the system browser |
| `mocked-server` | bin | Fake LEGY for tests with synthetic fixtures | MVP: `/acct/lgn/sq/v1`, `/acct/lp/lgn/sq/v1`, `/S4`, long-poll `/SYNC4` (with idle `410`), `/EXT/auth/tokenrefresh/v1`, OBS. Later: `/PUSH`, `/api/v3p/rs` (e-mail). Scenarios: 119 → refresh → replay, refresh `1000` → kicked out, `NOT_AUTHORIZED_DEVICE`, must-upgrade codes, certificate reuse skipping the PIN |

Concern (one line): the device profile and its version check sit in
line-protocol/line-service as above; if the version manifest fetch should not
live in the daemon, line-api must at least expose the "upgrade required" signal.

**softnetics/line-rs** ([@884203c][lr-tree], MIT) is a reference only (owner
decision 2026-12-03). Our crates are written from scratch on our own stack
(native-tls via reqwest, aws-lc-rs, sqlx, Thrift types generated from the IDL).
Small pieces may be copied with MIT attribution (a comment naming the source
file and SHA, plus the license notice).

### 8.2 Dependencies: missing or misconfigured

| Need | Current workspace | Issue / suggestion |
|---|---|---|
| HTTP/2 (PUSH stream; LEGY hosts announce `http2` in conn-info) | `reqwest 0.13`, `default-features = false`, features `native-tls,gzip,brotli,zstd,deflate` | **The `http2` feature is not enabled.** With `default-features = false`, reqwest speaks HTTP/1.1 only. The MVP's long-poll `/SYNC4` works over HTTP/1.1 ([issue #280][lj-issue-280]). Add `http2` when PUSH is implemented; linejs says "Node PUSH requires HTTP/2" ([core/mod.ts][lj-core-fetchpush]). |
| JSON (`X-Obs-Params`, MENTION metadata, reaction `param2`, QR `metaData` keychain fields, `update_info.json`) | `sqlx` has a `json` feature, but there is no `serde`/`serde_json` | **Add `serde` (derive) and `serde_json`**; optionally the reqwest `json` feature |
| base64 / base64url (keys, JWT detection, QR `secret`, `X-Obs-Params`) | — | **Add `base64`** |
| percent-encoding (QR `secret` param) | — | add `percent-encoding` (or `url`) |
| hex / RSA PKCS#1 v1.5 (e-mail login only) | `aws-lc-rs 1` | **Not needed for the MVP** (no e-mail login). Later: `aws_lc_rs::rsa::Pkcs1PublicEncryptingKey` ([docs.rs][awslc-rsa]) with a DER `SubjectPublicKeyInfo` built from the hex `n`/`e` **[INFERENCE]** |
| SHA-256, AES-ECB/CBC/GCM, X25519, HMAC | `aws-lc-rs` | Covered except perhaps raw AES-ECB. See [e2ee.md](./e2ee.md). |
| Thrift codec | — | No crate chosen. The Apache `thrift` crate is sync and old **[INFERENCE]**; a small hand-written compact/binary codec is common (line-rs has its own `thrift` module). Decision in line-protocol.md. |
| Secret storage (Secret Service) | — | Canonical map: **oo7** in line-service. See [linux-platform.md](./linux-platform.md). |
| QR rendering | — | e.g. the `qrcode` crate, for the GUI |
| Random (reqSeq is not random; nonces/keys are) | `aws-lc-rs::rand` | OK |

### 8.3 Behavioural defaults we recommend

1. **Surface and device type (decided 2026-12-03)**: native Thrift only.
   Default `DESKTOPWIN`, configurable in settings (`DESKTOPMAC`, `IOSIPAD`,
   `ANDROIDSECONDARY`). Before the first login, and whenever the type changes,
   tell the user which official session will be logged out (PC for
   `DESKTOPWIN`/`DESKTOPMAC`, §3.9).
2. **App version and identity (decided 2026-12-03)**: copy the official LINE for
   Windows client: header shape, version, system version, hostname as
   `systemName` and DMI model as `modelName` (§1.1.1, §3.2). These come from a
   configured identity profile whose pinned default a maintainer script bumps
   from `update_info.json`. On 11/50/`APP_UPGRADE_REQUIRED` during login, show
   the update message and stop; do not retry automatically.
3. **Transport**: plain HTTPS to `legy.line-apps.com` with failover to
   `legy-backup.line-apps.com`. No `/enc` (§2.1).
4. **Login (decided 2026-12-03)**: QR ForSecure + PIN only, reusing the saved
   certificate to skip the PIN. No e-mail/password in the MVP. Never retry
   logins automatically. Persist the credentials before the first `getProfile`
   (§3.2 step 11).
5. **Tokens**: v3 only. Refresh proactively at `expire`, reactively on 119, and
   persist the rotated refresh token. Adopt `x-line-next-access` (see the open
   question in §9).
6. **Receive**: long-poll `/SYNC4` first (integrator default), PUSH later.
   Persist cursors after every batch; deduplicate echoes by `reqSeq` and by
   message `id`.
7. **Send**: decide E2EE per chat (peer/group key probe, cached about 1 h, as
   beeper does), keep the same `reqSeq` on E2EE retries, rate-limit. If the
   chat cannot be sealed, ask once per chat and show 「暗号化されていません」
   (owner decision, §4.4).
8. **History**: `getMessageBoxes` for the chat list, `getRecentMessagesV2` for
   the first page, `getPreviousMessagesV2WithRequest` when scrolling back.
   Decrypt sealed messages with the stored keys.
9. **Read receipts**: `sendChatChecked(seq, chatMid, lastMessageId)` when a chat
   is open and focused. Apply ops 55 and 40 to the UI.
10. `x-lal: ja_JP`, so server-generated system text is in Japanese (the UI is
    Japanese-only).

---

## 9. Open questions / risks

| # | Question / risk | Why it matters | How to settle it |
|---|---|---|---|
| 1 | ~~Which device type to claim~~ **Resolved 2026-12-03:** `DESKTOPWIN` by default, configurable. Shares the PC slot with official LINE for Windows/Mac; the owner accepts that it logs that session out (§3.9). | — | Show a warning in the UI before login |
| 2 | Which `appVersion` strings the server accepts today. **Resolved 2026-12-03** as policy: copy the official client's current version. **Answered live 2026-12-11:** `26.6.0.4004` logs in. `createSession` accepts every version from `8.4.0.0000` up, and older ones get an empty-body HTTP `403` from the gateway, not 11/50/101 (§1.1.1). | A version under the floor reads as an ordinary login failure | Re-check the floor if logins start failing with `403` |
| 2a | ~~Chrome gateway backend~~ **Resolved 2026-12-03:** not implemented (native only; LINE for Chrome ends 2027-01-26) | — | — |
| 3 | ~~`systemName`/`modelName` shown on the phone's device list~~ **Resolved 2026-12-03:** copy the official client (hostname / DMI model, §3.2). Trade-off: harder for the user to tell this session apart. | — | — |
| 4 | `x-line-next-access`: linejs/CHRLINE adopt it, line-rs ignores it by default. We adopt it and log each adoption at debug level. **Live 2026-12-11:** no response carried it in the first 96 RPCs (about 35 minutes, `DESKTOPWIN`). | Ignoring it may leave us on a token the server considers stale; adopting it when line-rs does not suggests some risk **[UNVERIFIED]** | Watch the daemon's debug log over days |
| 5 | ~~`QrCodeLoginV2Response` field ids (5/6 vs 9/10)~~ **Resolved live 2026-12-11:** 9/10 (§3.2) | — | — |
| 6 | ~~Native `/JQ` vs `/Q` for LSOFF email login~~ **Resolved 2026-12-03:** moot for the MVP (no e-mail login); stays open for a later e-mail implementation | — | Live test if e-mail login is added |
| 7 | ~~`getRSAKeyInfo` argument encoding~~ **Resolved 2026-12-03:** moot for the MVP (no e-mail login) | — | Use the IDL form if e-mail login is added |
| 8 | `sync` vs `fetchOps` vs PUSH on desktop types. **Partly answered:** plain `/SYNC4` works on `DESKTOPWIN` (§4.7; again live on 2026-12-11, with the revision rules of [line-protocol.md §5.3](./line-protocol.md#53-revision-bookkeeping)). MVP uses long-poll `/SYNC4`. | PUSH design later | Live test PUSH when implemented; see line-protocol.md |
| 9 | Inactivity logout ("一定時間操作が確認されなかった場合") — how long? Still open: a one-session test cannot settle it. The access token asks for a refresh after about 4.6 days (§3.5). | The daemon may need periodic activity (`noop`?) **[INFERENCE]** | Keep a session running for days; `sync stopped: logged out` in the log shows the reason |
| 10 | ToS / account-ban risk | Users' real accounts | Show a clear warning in the UI; rate-limit; never auto-loop logins |
| 11 | IDL drift (new LINE releases) | Decoding failures | Skip unknown fields; periodic diff against linejs thrift.ts (§7.3) |
| 12 | ~~Reaction label mismatch~~ **Resolved live 2026-12-11:** the IDL names `NICE/LOVE/FUN/AMAZING/SAD/OMG`; beeper labels 2–7 as 👍❤️😆😮😢😡 ([reaction.go L105-L123][bl-reaction]). The official phone app offers five standard icons, sent as `2..6`: a face with a thumbs-up (`NICE`), a face with heart eyes (`LOVE`), a laughing face (`FUN`), a face with hands in front of it (`AMAZING`) and a face like 🥹 (`SAD`). `OMG = 7` is not offered. Paid and emoji-product reactions sit in further rows and arrive as `paidReactionType`. | — | line4linux shows 👍😍😆😲🥹 and offers only these five |
| 13 | ~~Mention `S`/`E` units~~ **Resolved live 2026-12-11:** UTF-16 code units, checked with 😀 right before the mention in both directions (§4.4) | — | — |
| 14 | LEGY `/enc` outage since 2026-11-18 ([issue #280][lj-issue-280]) | Encrypted transport fails at random; a login that fails at `getProfile` can kill both the new and the old session | Use plain HTTPS (§2.1); persist credentials before `getProfile` |
| 15 | Owned sticker list on `DESKTOPWIN` (§4.11): is `getOwnedProductSummaries` allowed, are default and subscription packages listed, can a PC send subscription stickers? **Partly answered live 2026-12-11:** allowed on `/TSHOP4` for `DESKTOPWIN`; it listed 7 sticker packages and 1 emoji package. | The sticker picker's only data source | Live test with a test account that owns a free package |

---

## 10. Sources

All repository links are pinned to the commits listed in the status note.

| Source | Contributed |
|---|---|
| [evex-dev/linejs @ d97c818][lj-tree] (MIT) — `packages/linejs/base/{core,request,login,service,polling,push,obs,e2ee,storage}`, `client/features/{message,chat}`, `scripts/{services,apk,thrift}`, `docs/docs/auth.md`, `skills/linejs/SKILL.md` | Device types and versions, headers, endpoint manifest, login/refresh/logout flows, RPC wrappers, OBS paths, storage keys, IDL pipeline |
| [linejs packages/types/thrift.ts][lj-thrift-ts] (MIT) | Field ids and enums (APK-synced): Message, Operation, OpType, ErrorCode, Contact, Chat, request structs, TokenV3IssueResult, LoginResult |
| [linejs resources/line/chrline.thrift][lj-chrline-talk] / [line.thrift][lj-linethrift-message] (MIT repo; CHRLINE origin) | Service signatures (TalkService, AuthService, SyncService), LoginRequest, Operation, E2EEPublicKey, TMessageReadRange |
| [DeachSword/CHRLINE @ 3ee3206][ch-tree] (BSD-3) — `config.py`, `api.py`, `models.py`, `services/*.py`, `helpers.py`, `poll.py` | Legacy hosts and path constants, x-las/x-lam/x-lac, fetchOps on /P5 (TMoreCompact), email-login code-89 fallback, `/LF1` and `/Q`, logout reason list, mention format |
| [DeachSword/CHRLINE-Thrift @ 49aed15][ct-tree] (Apache-2.0) | `CreateQrCodeForSecureResponse`, `QrCodeLoginV2Response`, `TokenV3IssueResult` field ids; `ShopService` and `ProductSummary` structs (§4.11) |
| [beeper/line @ 6ea0619][bl-tree] (MIT) — `readme/LETTER_SEALING.md`, `README.md`, `pkg/line/{client,reaction,stickers}.go`, `pkg/connector/{sync,consts,imagepack,send_message}.go`, `pkg/connector/handlers/sticker.go` | LSON/LSOFF login branches, JQ/LF1 long-polls, one-Chrome-session rule, Operation param semantics, reaction payload, owned-sticker pipeline and `STKOPT`/`STKHASH` |
| [NiceDayZc/OkLine @ 2e34379][ok-tree] (MIT) — `.claude/skills/okline/references/errors.md`, `okline/endpoints.py`, `okline/services/channel_shop.py`, `docs/ENDPOINTS.md` | Error-code recovery table, rate-limit recommendation, gateway envelope codes, LEGY/CDN hosts, `getOwnedProductSummaries` args and paging |
| [softnetics/line-rs @ 884203c][lr-tree] (MIT; reference only) — `README.md`, `src/{device.rs,base/session.rs,base/mod.rs,service/auth.rs,service/mod.rs}` | Proactive refresh and reportRefreshedAccessToken, logout reasons from macOS RE, legy-backup host, logoutV2 on /AS4, honest device naming |
| [nezumi0627/vyline @ 8b6b27e][vy-tree] (MIT) — `docs/login-flow.md`, `docs/analysis/dual-login-desktop.md`, `docs/development.md`, `docs/tools/vyline-search.md`, `docs/openchat-square.en.md`, `docs/selfhosting.md` | Real LINE for Windows 26.3.0.3916 headers (UA format, `x-lap`, `legy-jp` host); DESKTOPWIN/DESKTOPMAC share the official desktop slot while IOSIPAD coexists; version tracking and the `update_info.json` manifest |
| [evex-dev/linejs issue #280][lj-issue-280] | LEGY `/enc` empty-404 outage since 2026-11-18; plain transport works; 9.7.0.3556 vs 26.5.0.3975 made no difference; QR re-login risk |
| [Live test on a throwaway account, issue #50][live-50] (owner-run, 2026-12-11, `DESKTOPWIN` 26.6.0.4004) | `appVersion` floor and the gateway's `403`; `verifyCertificate` before `createPinCode`; `QrCodeLoginV2Response` and `TokenV3IssueResult` values; reaction icons; mention offsets; no `x-line-next-access` in the first 96 RPCs |
| [Tsubaki, "Reverse Engineering LINE's QR Login Protocol" (2026-06-02)][tsubaki-qr] | APK view of the seven QR login stages and `INVALID_CONTEXT` on `createPinCode` |
| [Impress ケータイ Watch 2026-11-24][chrome-eol] | LINE for Chrome ends 2027-01-26; remaining official sub-device apps |
| [LINE Help: main and sub devices][help-main-sub] | Official main/sub device matrix, "Allow login" |
| [LINE Help: sub-device login/logout problems][help-sub-logout] | Official auto-logout reasons (another sub device, inactivity, …) |
| [LINE Help: PC login][help-pc-login] | QR / biometric / email login on PC; PIN within 3 minutes |
| [appllio: 複数端末で使う方法 (2025-04-03)][appllio-multi], [Tanweb (2024-10-25)][tanweb-multi] | Third-party: one sub device per type; a second PC logs out the first |
| [iTunes lookup: LINE for Mac][itunes-mac], [iTunes lookup: LINE for iOS][itunes-ios] | Current official app versions (2026-12-03) |
| [LY Corp PR 2026-11-17][lycorp-pr-1117] | Desktop 26.6.0 exists (Windows + macOS) |
| [LINE desktop `update_info.json`][win-update-info] | Current LINE for Windows version 26.6.0.4004 (2026-12-03); entries limited to one `region` (§1.1.1) |
| [docs.rs aws-lc-rs::rsa][awslc-rsa] | `Pkcs1PublicEncryptingKey` availability |

<!-- link definitions -->

[lj-tree]: https://github.com/evex-dev/linejs/tree/d97c818462528db0cee6bd93997fcf519cedbf6c
[lj-pkg]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/package.json#L3
[lj-apk-readme]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/scripts/apk/README.md#L1-L131
[lj-protocols]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/thrift/readwrite/declares.ts#L26-L30
[lj-devices]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/core/utils/devices.ts#L1-L81
[lj-devices-v3]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/core/utils/devices.ts#L18-L22
[lj-docs-auth]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/docs/docs/auth.md#L1-L121
[lj-docs-auth-ban]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/docs/docs/auth.md#L60
[lj-th-errorcode]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L268-L399
[lj-login-withqr]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/login/mod.ts#L196-L214
[lj-login-withpw]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/login/mod.ts#L320-L363
[lj-req-ctor]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/request/mod.ts#L47-L53
[lj-req-headers]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/request/mod.ts#L268-L286
[lj-req-nextaccess]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/request/mod.ts#L159-L162
[lj-req-refresh]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/request/mod.ts#L222-L260
[lj-req-notauth]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/request/mod.ts#L236-L239
[lj-req-exc]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/request/mod.ts#L33-L45
[lj-req-exc-detect]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/request/mod.ts#L186-L191
[lj-req-legy]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/request/mod.ts#L292-L316
[lj-legy-const]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/request/legy.ts#L17-L30
[lj-legy-fetch]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/request/legy.ts#L86-L101
[lj-legy-headers]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/request/legy.ts#L104-L119
[lj-authtoken]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/request/auth_token.ts#L1-L146
[lj-authtoken-legy]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/request/auth_token.ts#L62-L71
[lj-authtoken-primary]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/request/auth_token.ts#L110-L119
[lj-core-endpoint]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/core/mod.ts#L180
[lj-core-totype]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/core/mod.ts#L216-L228
[lj-core-reqseq]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/core/mod.ts#L231-L254
[lj-core-fetchpush]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/core/mod.ts#L268-L273
[lj-endpoints]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/scripts/services/endpoints.json#L1-L288
[lj-endpoints-atr]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/scripts/services/endpoints.json#L2-L6
[lj-endpoints-auth]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/scripts/services/endpoints.json#L12-L15
[lj-endpoints-call]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/scripts/services/endpoints.json#L31-L34
[lj-endpoints-channel]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/scripts/services/endpoints.json#L35-L38
[lj-endpoints-relation]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/scripts/services/endpoints.json#L201-L204
[lj-endpoints-settings]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/scripts/services/endpoints.json#L215-L219
[lj-endpoints-square]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/scripts/services/endpoints.json#L280-L283
[lj-endpoints-talk]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/scripts/services/endpoints.json#L284-L287
[lj-talk-class]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/service/talk/mod.ts#L22-L26
[lj-talk-sync]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/service/talk/mod.ts#L42-L75
[lj-talk-send]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/service/talk/mod.ts#L92-L181
[lj-talk-compact]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/service/talk/mod.ts#L183-L288
[lj-talk-compactreq]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/service/talk/mod.ts#L228-L250
[lj-talk-react]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/service/talk/mod.ts#L808-L832
[lj-talk-getchats]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/service/talk/mod.ts#L1534-L1553
[lj-talk-recent]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/service/talk/mod.ts#L1600-L1610
[lj-talk-servertime]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/service/talk/mod.ts#L1615-L1625
[lj-talk-getcontact]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/service/talk/mod.ts#L1627-L1636
[lj-talk-getcontacts]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/service/talk/mod.ts#L1640-L1652
[lj-talk-getcontactsv2]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/service/talk/mod.ts#L1653-L1665
[lj-auth-tryrefresh]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/service/auth/mod.ts#L21-L41
[lj-auth-report]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/service/auth/mod.ts#L55-L65
[lj-auth-logoutz]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/service/auth/mod.ts#L247-L317
[lj-login-regendpoint]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/login/mod.ts#L22-L28
[lj-login-cert]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/login/mod.ts#L91-L120
[lj-login-ready]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/login/mod.ts#L130-L140
[lj-login-sqr1]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/login/mod.ts#L216-L246
[lj-login-sqr2]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/login/mod.ts#L248-L310
[lj-login-sqr2-verify]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/login/mod.ts#L276-L282
[lj-login-email]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/login/mod.ts#L379-L504
[lj-login-emailv2]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/login/mod.ts#L506-L600
[lj-login-rsa]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/login/mod.ts#L609-L617
[lj-login-loginv2]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/login/mod.ts#L619-L659
[lj-login-createsession]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/login/mod.ts#L661-L663
[lj-login-sqr-rpcs]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/login/mod.ts#L661-L881
[lj-login-checkqr]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/login/mod.ts#L675-L707
[lj-login-verifycert]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/login/mod.ts#L709-L726
[lj-login-createpin]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/login/mod.ts#L728-L736
[lj-login-checkpin]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/login/mod.ts#L738-L768
[lj-login-qrsecure]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/login/mod.ts#L818-L841
[lj-login-qrsecure-v2]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/login/mod.ts#L842-L881
[lj-login-respond]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/login/mod.ts#L915-L946
[lj-rsa]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/login/rsa-verify.ts#L1-L72
[lj-e2ee-verify]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/mod.ts#L168-L179
[lj-e2ee-decode]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/mod.ts#L495-L539
[lj-e2ee-sqrsecret]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/mod.ts#L1195-L1204
[lj-e2ee-register]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/mod.ts#L1206-L1236
[lj-kvtypes]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/storage/kvTypes.ts#L1-L13
[lj-poll-sync]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/polling/mod.ts#L91-L145
[lj-poll-push]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/polling/mod.ts#L158-L228
[lj-push-init]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/push/connManager.ts#L155-L171
[lj-obs-prefix]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/obs/mod.ts#L51
[lj-obs-urls]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/obs/mod.ts#L79-L152
[lj-obs-upload]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/obs/mod.ts#L157-L268
[lj-obs-e2ee]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/obs/mod.ts#L295-L453
[lj-obs-download]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/obs/mod.ts#L455-L493
[lj-msg-chatmid]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/client/features/message/talk.ts#L97-L103
[lj-msg-read]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/client/features/message/talk.ts#L97-L136
[lj-msg-announce]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/client/features/message/talk.ts#L141-L159
[lj-msg-sticker]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/client/features/message/talk.ts#L174-L184
[lj-msg-getdata]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/client/features/message/talk.ts#L359-L385
[lj-msg-edited]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/client/features/message/talk.ts#L409-L430
[lj-msg-mention]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/client/features/message/utils.ts#L1-L102
[lj-msg-types]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/client/features/message/internal-types.ts#L1-L47
[lj-chat-fetch]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/client/features/chat/mod.ts#L158-L180
[lj-call-ops]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/client/features/call/mod.ts#L380-L395
[lj-call-audio]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/client/features/call/incoming.ts#L59-L74
[lj-client-edit]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/client/client.ts#L183-L197
[lj-skill-roadmap]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/skills/linejs/SKILL.md#L60-L78
[lj-skill-constraints]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/skills/linejs/SKILL.md#L80-L87
[lj-thrift-ts]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts
[lj-thrift-tool]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/scripts/thrift/tool.ts#L32-L46
[lj-thrift-sync]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/scripts/thrift/sync_thrift.ts#L1-L35
[lj-th-contenttype]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L232-L256
[lj-th-idp]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L418-L423
[lj-th-midtype]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L437-L446
[lj-th-optype]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L786-L942
[lj-th-p70g]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L943-L946
[lj-th-svccode]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L1000-L1004
[lj-th-reltype]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L1048-L1053
[lj-th-o2]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L1333-L1342
[lj-th-v7]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L1389-L1400
[lj-th-reactiontype]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L2094-L2103
[lj-th-sqrexc]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L2516-L2525
[lj-th-refreshexc]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L2805-L2816
[lj-th-talkexc]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L3333-L3350
[lj-th-acceptinv]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L3519-L3530
[lj-th-addfriend]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L3715-L3731
[lj-th-cancelinv]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L5698-L5714
[lj-th-cancelreaction]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L5736-L5747
[lj-th-chat]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L6034-L6075
[lj-th-contact]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L6886-L7048
[lj-th-createchat]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L7239-L7265
[lj-th-deleteother]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L7579-L7595
[lj-th-deleteself]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L7603-L7634
[lj-th-mediaflow]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L7719-L7725
[lj-th-getallchatmids]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L8925-L8948
[lj-th-prevreq]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L10843-L10874
[lj-th-groupextra]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L12352-L12400
[lj-th-invite]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L12773-L12789
[lj-th-location]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L14776-L14822
[lj-th-message]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L15120-L15228
[lj-th-messagebox]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L15229-L15282
[lj-th-opresp]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L16388-L16409
[lj-th-operation]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L16865-L16916
[lj-th-x7]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L17172-L17188
[lj-th-profile]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L18035-L18147
[lj-th-rsakey]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L18841-L18862
[lj-th-react]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L18863-L18942
[lj-th-reaction]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L18919-L18935
[lj-th-refresh]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L18967-L19000
[lj-th-retrypolicy]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L19001-L19022
[lj-th-rejectinv]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L19188-L19199
[lj-th-syncreq]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L24529-L24561
[lj-th-tokenv3]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L25042-L25073
[lj-th-updatechat]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L25230-L25246
[lj-th-findbyuserid]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L30662-L30668
[lj-th-getallcontactids]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L30860-L30866
[lj-th-announcements]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L31648-L31654
[lj-th-groupkey]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L32128-L32144
[lj-th-gete2eepk]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L32195-L32211
[lj-th-lastgroupkey]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L32749-L32760
[lj-th-lastpks]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L32773-L32779
[lj-th-getmessageboxes]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L32941-L32952
[lj-th-recent]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L33670-L33681
[lj-th-getprofile]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L33858-L33864
[lj-th-getsettings]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L34710-L34716
[lj-th-negotiate]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L35761-L35767
[lj-th-reggroupkey]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L36449-L36476
[lj-th-regpk]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L36508-L36524
[lj-th-chatchecked]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L37426-L37447
[lj-th-sendchatremoved]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L37455-L37476
[lj-th-sendmessage]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L37508-L37519
[lj-th-unsend]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L38090-L38101
[lj-th-contactsv2]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L38950-L38979
[lj-th-loginresult]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L38980-L39037
[lj-chrline-logintype]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/chrline.thrift#L265-L269
[lj-chrline-e2eepk]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/chrline.thrift#L1347-L1352
[lj-chrline-loginreq]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/chrline.thrift#L2095-L2107
[lj-chrline-operation]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/chrline.thrift#L2207-L2218
[lj-chrline-readrange]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/chrline.thrift#L2599-L2609
[lj-chrline-e2eekeys]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/chrline.thrift#L4923
[lj-chrline-auth]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/chrline.thrift#L5371-L5408
[lj-chrline-getcontactsv2req]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/chrline.thrift#L7157-L7161
[lj-chrline-talk]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/chrline.thrift#L7652-L7762
[lj-linethrift-message]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/line.thrift#L7604-L7625

[ch-tree]: https://github.com/DeachSword/CHRLINE/tree/3ee320668e2da6fc04b50e2054b880e86d23434d
[ch-config-hosts]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/config.py#L6-L45
[ch-config-paths]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/config.py#L69-L109
[ch-config-v3]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/config.py#L133-L134
[ch-config-dev]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/config.py#L136-L211
[ch-config-ua]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/config.py#L211
[ch-config-appname]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/config.py#L213-L230
[ch-api-headers]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/api.py#L77-L92
[ch-api-email]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/api.py#L162-L228
[ch-api-emailv2]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/api.py#L230-L293
[ch-api-sqr2]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/api.py#L320-L359
[ch-api-sqr3]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/api.py#L361-L403
[ch-api-sqr]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/api.py#L405-L457
[ch-api-checkqr]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/api.py#L415-L441
[ch-api-rsa]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/api.py#L553-L565
[ch-api-loginv2]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/api.py#L567-L631
[ch-models-nexttoken]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/models.py#L100-L106
[ch-models-refresh]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/models.py#L108-L120
[ch-models-ctype]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/models.py#L417-L421
[ch-models-s3]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/models.py#L424-L440
[ch-models-proto]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/models.py#L586-L605
[ch-models-logout]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/models.py#L630-L649
[ch-models-119]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/models.py#L650-L654
[ch-models-http]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/models.py#L661-L664
[ch-models-decodee2ee]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/models.py#L810-L829
[ch-auth-init]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/services/AuthService.py#L9-L12
[ch-auth-logoutz]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/services/AuthService.py#L182-L186
[ch-auth-respond]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/services/AuthService.py#L217-L232
[ch-atr]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/services/AccessTokenRefreshService.py#L9-L27
[ch-loginservice]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/services/LoginService.py#L35-L54
[ch-talk-send]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/services/TalkService.py#L24-L106
[ch-talk-sendcontact]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/services/TalkService.py#L136-L143
[ch-talk-sendlocation]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/services/TalkService.py#L145-L147
[ch-talk-sendgift]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/services/TalkService.py#L153-L163
[ch-talk-sende2ee]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/services/TalkService.py#L165-L175
[ch-talk-fetchops]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/services/TalkService.py#L1781-L1829
[ch-talk-sync]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/services/TalkService.py#L2681-L2730
[ch-talk-logout]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/services/TalkService.py#L4450-L4463
[ch-helpers-mention]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/helpers.py#L336-L375
[ch-poll]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/poll.py#L12-L16

[ct-tree]: https://github.com/DeachSword/CHRLINE-Thrift/tree/49aed159e08d8db368add63fddc6c63562187068
[ct-sqr-service]: https://github.com/DeachSword/CHRLINE-Thrift/blob/49aed159e08d8db368add63fddc6c63562187068/subs/SecondaryQrCodeLoginService/SecondaryQrCodeLoginService.thrift#L1-L9
[ct-sqr-ttypes]: https://github.com/DeachSword/CHRLINE-Thrift/blob/49aed159e08d8db368add63fddc6c63562187068/subs/SecondaryQrCodeLoginService/ttypes.thrift#L1-L31

[bl-tree]: https://github.com/beeper/line/tree/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7
[bl-readme-chrome]: https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/README.md#L25-L32
[bl-readme-login]: https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/README.md#L284-L338
[bl-ls-login]: https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/readme/LETTER_SEALING.md#L36-L53
[bl-ls-send]: https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/readme/LETTER_SEALING.md#L55-L72
[bl-client-jq]: https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/line/client.go#L243-L343
[bl-consts]: https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/connector/consts.go#L6-L38
[bl-sync-dedupe]: https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/connector/sync.go#L2253-L2262
[bl-sync-ops]: https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/connector/sync.go#L2264-L2505
[bl-reaction]: https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/line/reaction.go#L18-L123
[bl-reaction-sender]: https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/connector/sync.go#L1624-L1641

[ok-tree]: https://github.com/NiceDayZc/OkLine/tree/2e3437977368802edcc2219798b9d5333665ebca
[ok-endpoints]: https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/endpoints.py#L21-L47
[ok-endpoints-md]: https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/docs/ENDPOINTS.md
[ok-errors-codes]: https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/.claude/skills/okline/references/errors.md#L40-L77
[ok-errors-gw]: https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/.claude/skills/okline/references/errors.md#L80-L95
[ok-errors-refresh]: https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/.claude/skills/okline/references/errors.md#L92-L93
[ok-errors-http]: https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/.claude/skills/okline/references/errors.md#L96-L101
[ok-errors-ratelimit]: https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/.claude/skills/okline/references/errors.md#L111-L125

[lr-tree]: https://github.com/softnetics/line-rs/tree/884203cb747193d83b476460a7a3a5e611f197bb
[lr-readme-tos]: https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/README.md#L12-L16
[lr-readme-login]: https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/README.md#L107-L125
[lr-readme-errors]: https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/README.md#L127-L159
[lr-readme-diff]: https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/README.md#L166-L205
[lr-readme-re]: https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/README.md#L207-L218
[lr-device]: https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/src/device.rs#L35-L68
[lr-device-model]: https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/src/device.rs#L97-L112
[lr-session-hosts]: https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/src/base/session.rs#L8-L17
[lr-session-reasons]: https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/src/base/session.rs#L19-L113
[lr-config]: https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/src/base/mod.rs#L47-L103
[lr-auth]: https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/src/service/auth.rs#L13-L136
[lr-service-mod]: https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/src/service/mod.rs#L143
[lr-listen]: https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/src/client/listen.rs#L198-L335

[help-main-sub]: https://help.line.me/line/smartphone?contentId=20000132&lang=en
[help-sub-logout]: https://help.line.me/line/smartphone/sp?contentId=50001462&lang=ja
[help-pc-login]: https://help.line.me/line/desktop?contentId=50001182&lang=ja
[appllio-multi]: https://appllio.com/line-multiple-devices-login
[tanweb-multi]: https://tanweb.net/2024/10/25/2584
[itunes-mac]: https://itunes.apple.com/lookup?id=539883307&country=jp
[itunes-ios]: https://itunes.apple.com/lookup?id=443904275&country=jp
[lycorp-pr-1117]: https://www.linecorp.com/pr/news/2026/1117
[awslc-rsa]: https://docs.rs/aws-lc-rs/latest/aws_lc_rs/rsa/index.html

[vy-tree]: https://github.com/nezumi0627/vyline/tree/8b6b27e81b08609c8c6aa25b53f14e1188e8e921
[vy-dual]: https://github.com/nezumi0627/vyline/blob/8b6b27e81b08609c8c6aa25b53f14e1188e8e921/docs/analysis/dual-login-desktop.md#L5-L22
[vy-headers]: https://github.com/nezumi0627/vyline/blob/8b6b27e81b08609c8c6aa25b53f14e1188e8e921/docs/login-flow.md#L73-L99
[vy-profile]: https://github.com/nezumi0627/vyline/blob/8b6b27e81b08609c8c6aa25b53f14e1188e8e921/docs/development.md#L96-L112
[vy-update]: https://github.com/nezumi0627/vyline/blob/8b6b27e81b08609c8c6aa25b53f14e1188e8e921/docs/tools/vyline-search.md#L75-L78
[vy-openchat]: https://github.com/nezumi0627/vyline/blob/8b6b27e81b08609c8c6aa25b53f14e1188e8e921/docs/openchat-square.en.md#L174
[vy-selfhost]: https://github.com/nezumi0627/vyline/blob/8b6b27e81b08609c8c6aa25b53f14e1188e8e921/docs/selfhosting.md#L156
[lj-issue-280]: https://github.com/evex-dev/linejs/issues/280
[live-50]: https://github.com/haruki-nikaidou/line4linux/issues/50
[tsubaki-qr]: https://tsubaki.dev/blog/line-reverse-engineering
[chrome-eol]: https://k-tai.watch.impress.co.jp/docs/news/2158838.html
[win-update-info]: https://desktop.line-scdn.net/win/v2/real/update_info.json
[ch-client-initall]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/client.py#L131-L140

[vy-loginqr]: https://github.com/nezumi0627/vyline/blob/8b6b27e81b08609c8c6aa25b53f14e1188e8e921/docs/analysis/login-qr.md#L5-L11
[lj-shop-mod]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/service/shop/mod.ts#L12-L67
[lj-th-owned-args]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/line.thrift#L14670-L14680
[lj-ts-owned]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L33324-L33367
[lj-chrline-shop]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/chrline.thrift#L10351
[lj-th-productsummary]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/line.thrift#L8650-L8683
[lj-th-producttypesummary]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/line.thrift#L8020-L8024
[lj-th-stickersummary]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/line.thrift#L10562-L10630
[lj-th-stickerrestype]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/line.thrift#L2045-L2052
[lj-th-shopcodes]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/line.thrift#L796-L839
[lj-th-shopexception]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/line.thrift#L3334-L3338
[lj-th-op47]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/line.thrift#L1025
[ch-shop-owned]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/services/ShopService.py#L62-L72
[ct-shop-service]: https://github.com/DeachSword/CHRLINE-Thrift/blob/49aed159e08d8db368add63fddc6c63562187068/subs/ShopService/ShopService.thrift#L18
[ct-shop-ttypes]: https://github.com/DeachSword/CHRLINE-Thrift/blob/49aed159e08d8db368add63fddc6c63562187068/subs/ShopService/ttypes.thrift#L406-L463
[ok-shop-owned]: https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/docs/ENDPOINTS.md#L789-L798
[ok-shop-py]: https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/services/channel_shop.py#L32-L66
[bl-stk-owned]: https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/line/stickers.go#L9-L76
[bl-stk-pack]: https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/connector/imagepack.go#L79-L254
[bl-stk-send]: https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/connector/send_message.go#L305-L318
[bl-stk-recv]: https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/connector/handlers/sticker.go#L23-L60
[lj-ts-stickerrestype]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L1831-L1840