# Web content and webviews

This page answers two questions for line4linux-rs:

- **(A)** Does a LINE client need a browser engine at all, and for which features?
- **(B)** If it does, how can a gpui-ce application on Linux (Wayland and X11) show web
  content?

**Short answer.** The messenger MVP (QR + PIN login, receive, send, history, read receipts,
E2EE, media, stickers, Flex/rich messages, link previews) needs **no** browser engine. Every one
of those features is Thrift or REST plus native rendering. The one feature that really needs a
browser is **LIFF**: LINE Front-end Framework web apps that official accounts send as
`https://liff.line.me/{liffId}` links. LINE Login consent pages also need a browser, but they
can be avoided. (On the Chrome gateway surface, `ltsm.wasm` needs a WebAssembly runtime, which
is not the same thing as a browser.) gpui-ce 0.3.0 has no API for embedding a native child
view. Embedding WebKitGTK inside the GPUI window works only on X11/XWayland.

> **Owner decision (2026-12-03): no in-app browser in the MVP.** Every link, including
> `liff.line.me` links, opens in the system browser (§3.1). A separate `line-webview` helper
> process with its own WebKitGTK window (§3.3) is the **post-MVP** plan for LIFF. That design
> works natively on Wayland, keeps WebKit out of the GUI process, and is the design used by the
> most complete Linux LINE client found during this research. Other owner decisions that affect
> this page:
>
> - MVP login is QR + PIN only. The default device type is `DESKTOPWIN`, using the official
>   Windows client's identity values (see [line-api.md](./line-api.md)).
> - OpenChat (Square), calls and VOOM are out of MVP scope.
> - The owner runs NixOS with a **wlroots-style Wayland compositor** (Hyprland, Sway or niri),
>   not GNOME or KDE. Anything that depends on the desktop environment, such as portals, is
>   called out in §3.1 and §6.3.

> **Status / confidence** (observed 2026-12-03)
>
> - LINE-side facts come from linejs @ `d97c818`, CHRLINE @ `3ee3206`, CHRLINE-Thrift @
>   `49aed15`, OkLine @ `2e34379`, beeper/line @ `6ea0619`, and LINE Developers docs read on
>   2026-12-03. linejs's Agent I package was reverse-engineered from LINE Android 26.6.2.
> - The LIFF launch-URL and bridge details come from **novesce/line-linux** @ `78b1b34e`, a C
>   Linux LINE client with a WPE WebKit LIFF helper. The GitHub repository returned **HTTP
>   404 on 2026-12-03**. Those facts are cited through DeepWiki's index of that commit
>   (indexed 2026-11-20). Treat them as secondary sources: **medium confidence**.
> - Toolkit facts were checked in source: gpui-ce 0.3.0 (crates.io, 2026-10-20) and gpui-ce
>   main @ `150633a`; gpui_ce_linux 0.3.0; gpui-webview 0.12.0 / gpui-kit @ `2092e1c`; wry
>   0.58.2 @ `58793d6`; cef-rs / `cef` 158.0.0+158.0.6 @ `3210792`; WebKitGTK 2.54.3 in
>   nixpkgs. Portal facts come from xdg-desktop-portal @ `61d620f`, xdg-desktop-portal-wlr @
>   `8388b8a`, xdg-desktop-portal-hyprland @ `2dc24a6`, niri @ `0e0d706`, Hyprland @
>   `289e195`, sway @ `90ee352`, xdg-utils @ `e6236d6` and nixpkgs @ `9dd3c8f`.
> - Nothing on this page was tested by running code. Statements about runtime behaviour are
>   marked **[INFERENCE]** or **[UNVERIFIED]** unless a source states them.

Related pages: [line-api.md](./line-api.md) (Thrift services and login),
[line-protocol.md](./line-protocol.md) (transport),
[chrome-gateway.md](./chrome-gateway.md) (`ltsm.wasm`, X-Hmac), [e2ee.md](./e2ee.md),
[gpui-ce.md](./gpui-ce.md), [linux-platform.md](./linux-platform.md) (portals, keyring,
packaging), [prior-art.md](./prior-art.md), and [sources.md](./sources.md).

---

## 1. Answer to (A): web-dependent LINE features

### 1.1 Summary table

| Feature | What official LINE does | What existing clients do | Browser engine needed? | MVP? |
| --- | --- | --- | --- | --- |
| Login: QR + PIN (MVP); email/password (not MVP) | Native Thrift (secondary-device login) | Thrift. linejs shows the QR URL as a QR code and the PIN as text (§1.2) | **No** (render the QR natively) | **Yes** (QR + PIN only, `DESKTOPWIN`) |
| Login: "web-based" second factor / human verification | Thrift has hooks: `WebAuthDetails{baseUrl, token}`, `HUMAN_VERIFICATION_REQUIRED`, `SecondAuthMethod.WEB_BASED` | None of linejs, CHRLINE, OkLine or beeper implements it | Maybe, if the server ever asks (§1.2) | Fallback only |
| Chrome gateway X-Hmac (`ltsm.wasm`) | Chrome extension runs wasm in a sandboxed iframe | OkLine: Node.js + DOM shim. beeper: wasm → C → Go transpile | **No browser**. Needs a wasm runtime or a transpile (see [chrome-gateway.md](./chrome-gateway.md)) | Only if the Chrome gateway surface is chosen |
| LIFF apps (`liff.line.me/...`) | Opened in the "LIFF browser" (WKWebView / Android WebView) with a native JS bridge | linejs/CHRLINE call `issueLiffView` and use the token over HTTP with no UI. line-linux has a separate WPE WebKit helper window | **Yes**, to *display* a LIFF app inside the client | **No** (decided): system browser in the MVP; `line-webview` helper post-MVP |
| LIFF consent (`access.line.me`) | Consent web page | linejs/CHRLINE auto-POST the consent with no UI | No, if we show a native consent dialog and POST (§1.3.4) | With LIFF |
| Flex Messages (`ContentType.FLEX = 22`) | Rendered natively from JSON | beeper flattens them to text and links. line-linux has a native Pango/Cairo layout engine | **No** | Yes (basic rendering) |
| Rich/imagemap (`RICH = 17`), HTML (`HTML = 4`) | Native | line-linux parses `MARKUP_JSON` natively. beeper strips HTML to text | **No** | Fallback text |
| Rich menus (official accounts) | **Not shown on LINE for PC** | — | — | **No** |
| Link previews | Server-side `pageinfo` endpoint | beeper/OkLine: `GET <legy>/sc/api/v2/pageinfo/get` | **No** | Yes |
| VOOM / Notes / Albums / Keep | REST over LEGY | linejs/CHRLINE REST helpers | **No** | No (VOOM excluded by owner; the others later) |
| OpenChat (Square) LIFF context | `LiffSquareChatContext` | linejs picks it for non-`u`/`c`/`r` MIDs | — | **No** (OpenChat excluded by owner) |
| Sticker shop, gifts, LINE Pay | Web store / mobile purchase. LINE Pay JP ended 2025-04-30 | Not implemented | Use the **external browser** | No |
| Agent I / LINE AI | Android opens a WebView on `search.yahoo.co.jp/chat` | linejs `packages/agent` calls the SSE backend directly | No (REST/SSE), or external browser | No |
| Ordinary URLs in messages | "LINE's in-app browser" on mobile | Bridges hand them to the user's browser | **No**: use `xdg-open` / OpenURI portal | Yes |

Conclusion for (A): **an MVP needs a QR renderer, a native Flex/rich-message renderer and
`open_url`, but no webview.** A webview is needed only to *display* LIFF apps inside the
client. In the MVP, LIFF falls back to the system browser, with reduced function (§1.3.5).

### 1.2 Login does not need a browser

- **QR login.** linejs `requestSQR()` calls `createSession` and then `createQrCode`, appends
  the E2EE secret to the returned URL, and emits it as `qrcall`. The caller turns that URL
  into a QR image. The PIN (`createPinCode`) is emitted as `pincall` for display. No web page
  is involved
  ([linejs login/mod.ts L216-L246](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/login/mod.ts#L216-L246)).
  The v3 "ForSecure" variant has the same shape: `callbackUrl`, poll limits and `nonce`
  ([L248-L263](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/login/mod.ts#L248-L263)).
  LINE 26+ requires the ForSecure flow
  ([linejs SKILL.md L82](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/skills/linejs/SKILL.md#L82)).
  The full flow is documented in [line-api.md](./line-api.md).
  → line4linux-rs needs a QR encoder (for example the `qrcode` crate 0.15.0, released
  2026-11-19). It is **not** in the workspace dependencies yet. **Decided:** the MVP logs in
  with QR + PIN only, as device type `DESKTOPWIN` using the official Windows client's identity
  values. Email/password login is not in the MVP.
- **Web-auth hooks exist in the schema** but no client exercises them:
  - `AuthException { 1: code, 2: alertMessage, 11: WebAuthDetails webAuthDetails }`, with
    `WebAuthDetails { 1: string baseUrl; 2: string token; }`
    ([line.thrift L3175-L3179](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/line.thrift#L3175-L3179),
    [L11345-L11353](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/line.thrift#L11345-L11353)).
  - Auth error code `HUMAN_VERIFICATION_REQUIRED = 5`
    ([line.thrift L2102-L2111](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/line.thrift#L2102-L2111);
    named `AuthErrorCode` in
    [CHRLINE-Thrift Types.thrift L375-L384](https://github.com/DeachSword/CHRLINE-Thrift/blob/49aed159e08d8db368add63fddc6c63562187068/subs/Types.thrift#L375-L384)).
  - Second-auth method enum `{ UNKNOWN=0, SKIP=1, WEB_BASED=2 }`, with
    `getSecondAuthMethod(authSessionId)` and
    `issueWebAuthDetailsForSecondAuth(authSessionId) -> { 1: WebAuthDetails }`
    ([line.thrift L2131-L2135](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/line.thrift#L2131-L2135),
    [L15103-L15110](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/line.thrift#L15103-L15110),
    [L15531-L15538](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/line.thrift#L15531-L15538)).

  **[INFERENCE]** These belong to the primary-device (phone number / EAP) registration flows
  that LINE Android uses. Desktop-type secondary login in linejs, CHRLINE, OkLine and beeper
  never meets them. **[UNVERIFIED]** what page `baseUrl` serves and how the `token` is
  handed to it. If the daemon ever receives a `WebAuthDetails`, the safe behaviour is to
  surface it to the user and open `baseUrl` in a browser (helper or system browser). It must
  not fail silently.
- **Chrome gateway surface.** The X-Hmac signer runs LINE's `ltsm.wasm`. OkLine does this in
  a persistent Node.js bridge with a minimal DOM shim
  ([okline/hmac_signer.py L1-L17](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/hmac_signer.py#L1-L17)).
  beeper ships a Go transpile ("Code generated by tools/c2go from wasm2c output")
  ([pkg/ltsm/wbc_generated.go L1-L11](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/ltsm/wbc_generated.go#L1-L11)).
  Neither needs a webview. Details are in [chrome-gateway.md](./chrome-gateway.md). (Never
  copy LINE's wasm into this repository.)

### 1.3 LIFF: the only feature that needs a browser engine

#### 1.3.1 What LIFF is (LINE docs)

- LIFF apps are web apps. When opened from LINE they run in the **LIFF browser**, which is
  WKWebView on iOS and Android WebView on Android. The LIFF browser gets the user's identity
  without a login prompt
  ([LIFF overview](https://developers.line.biz/en/docs/liff/overview/)).
- LIFF URLs have the form `https://liff.line.me/{liffId}` and
  `https://miniapp.line.me/{liffId}`. `https://line.me/R/app/{liffId}` and
  `line://app/{liffId}` are deprecated. Extra path, query and fragment after the ID are
  forwarded through `liff.state`
  ([Opening a LIFF app](https://developers.line.biz/en/docs/liff/opening-liff-app/)).
- Features that exist **only in the LIFF browser**: `liff.sendMessages()` (send to the
  current chat), share target picker, 2D code reader, LIFF-to-LIFF transitions, view size and
  the action button. "LINE's in-app browser" and external browsers count as `external`
  ([LIFF browser vs in-app browser](https://developers.line.biz/en/docs/liff/differences-between-liff-browser-and-line-in-app-browser/),
  [Tips 2026-08-06](https://developers.line.biz/en/tips/2026/08/06/between-liff-browser-and-external-browser/)).
- Outside the LIFF browser the app must call `liff.login()`, which runs LINE Login in the
  browser. **Auto login does not work on LINE for PC**
  ([LINE Login: auto login](https://developers.line.biz/en/docs/line-login/integrate-line-login/)).
  Since 2025-10-01, LINE MINI Apps can be used in external browsers
  ([MINI App in external browser](https://developers.line.biz/en/docs/line-mini-app/develop/external-browser/)).

#### 1.3.2 `issueLiffView` (Thrift, `LiffService`, path `/LIFF1`)

linejs sends `issueLiffView` to `requestPath = "/LIFF1"` with `protocolType = 4`
([liff/mod.ts L9-L18, L29-L68](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/service/liff/mod.ts#L9-L68)).
CHRLINE matches: `LINE_LIFF_ENDPOINT = "/LIFF1"`, `LIFF_REQ_TYPE = 4`
([LiffService.py L5-L33](https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/services/LiffService.py#L5-L33)).
(Protocol type 4 is the compact protocol; see [line-protocol.md](./line-protocol.md).)

```text
issueLiffView_args            { 1: LiffViewRequest request }
LiffViewRequest               { 1: string liffId
                                2: LiffContext context        // union, see below
                                3: string lang                // linejs default "ja_JP"
                                4: LiffDeviceSetting deviceSetting
                                5: string msit
                                6: bool subsequentLiff
                                7: string domain }
LiffContext (union)           { 1: none  2: LiffChatContext{1: chatMid}
                                3: LiffSquareChatContext{1: squareChatMid} }
issueLiffView_result          { 0: LiffViewResponse success }
LiffViewResponse              { 1: LiffView view   2: contextToken   3: accessToken
                                4: featureToken    5: list<i32> features
                                6: channelId       7: idToken        8: list<string> scopes
                                9: list<i32> launchOptions  11: SubLiffView subLiffView
                                13: i64 accessTokenExpiresIn  15: liffId  17: miniAppId ... }
LiffView                      { 1: type  2: url (endpoint)  4..10: title/progress colours
                                11: trustedDomain  18: moduleMode  22: appName ... }
LiffException                 { 1: code  2: message  3: payload (union) }
  code: INVALID_REQUEST=1 UNAUTHORIZED=2 CONSENT_REQUIRED=3 VERSION_UPDATE_REQUIRED=4
        COMPREHENSIVE_AGREEMENT_REQUIRED=5 SPLASH_SCREEN_REQUIRED=6
        PERMANENT_LINK_INVALID_REQUEST=7 NO_DESTINATION_URL=8
        SERVICE_ALREADY_TERMINATED=9 SERVER_ERROR=100
  payload.consentRequired         { 1: channelId  2: consentUrl }
  payload.permanentLinkInvalid    { 1: liffId     2: fallbackUrl }
```

Sources:
[line.thrift L7233-L7259](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/line.thrift#L7233-L7259)
(contexts, consent payloads),
[L7261-L7328](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/line.thrift#L7261-L7328)
(LiffView/Request/Response),
[L8910-L8914](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/line.thrift#L8910-L8914)
(context union),
[L1736-L1747](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/line.thrift#L1736-L1747)
(error codes),
[L3247-L3251](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/line.thrift#L3247-L3251)
(exception),
[L15467-L15472](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/line.thrift#L15467-L15472).
linejs picks the context field from the first character of the chat MID: `u`/`c`/`r` →
field 2 (chat), anything else → field 3 (square)
([liff/mod.ts L39-L50](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/service/liff/mod.ts#L39-L50)).
Related RPCs: `getLiffViewWithoutUserContext{1: liffId}` and `issueSubLiffView`, which takes
the same request type
([L69-L91](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/service/liff/mod.ts#L69-L91)).

#### 1.3.3 Building the launch URL and the JS bridge (line-linux, secondary source)

Per DeepWiki's index of line-linux `src/liff.c`, `src/ui_liff.c`, `src/liff_browser.c` and
`analysis/liff.md` @ `78b1b34e`
([LIFF service & URL handling](https://deepwiki.com/novesce/line-linux/6.2-liff-service-and-url-handling),
[browser process](https://deepwiki.com/novesce/line-linux/6.1-browser-process-and-sandbox)):

1. **Recognise the link.** Accepted forms are host `liff.line.me` or `miniapp.line.me`, and
   the schemes `line://` and `lineb://`. The LIFF ID is `<channelId>-<suffix>`. Everything
   after the ID is the deep-link remainder.
2. **Call `issueLiffView`** with `liffId`, a chat context if the link was opened from a chat
   (otherwise `none`), and `lang` taken from the locale (fallback `en_US`). For
   line4linux-rs, which is Japanese-only, use `ja_JP`, as linejs does by default.
3. **On `LiffException`**: for `CONSENT_REQUIRED` → `consentUrl`; for
   `PERMANENT_LINK_INVALID_REQUEST` → `fallbackUrl`. Accept these only if they start with
   `https://`. Map the other codes to user-facing refusal messages.
4. **Build the URL.** Start from `view.url` (must be HTTPS with a host). Append the
   remainder's relative path and its query (joined with `&`). Then set the **fragment** to
   the URI-escaped tokens from the response, followed by the original fragment:

   ```text
   https://<endpoint-host>/<endpoint-path>[/<rest-path>]?<endpoint-query>[&<rest-query>]
     #context_token=<f2>&feature_token=<f4>&access_token=<f3>&id_token=<f7>&client_id=<f6>[&<orig-fragment>]
   ```

   This matches the public shape LIFF apps see before `liff.init()` strips the fragment.
   Since LIFF v2.11.0 the SDK removes those values from the URL once `init` resolves
   ([Qiita, 2021-07-05](https://qiita.com/ppt_msdg_maas/items/869531a67f1e5fcac22b)).
5. **Load the URL in a browser that presents itself as the LIFF client.** line-liff sets a
   LINE/LIFF user agent and injects `window._liff` at document start. The bridge is
   `postMessage(action, featureToken, callbackId, json)` over a WebKit script message
   handler. `closeWindow` closes the window. `openWindow` loads the URL, or hands it to the
   desktop when it is marked external. **Every other action is answered with a `liffEvent`
   carrying `FORBIDDEN`**, so SDK promises reject instead of hanging.
   **[UNVERIFIED]** The exact UA string. For reference, CHRLINE sends
   `... Mobile Safari/537.36 Line/12.1.0-dev LIFF`
   ([timelineBiz.py L63-L71](https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/timelineBiz.py#L63-L71)).
   **[UNVERIFIED]** The full LIFF SDK ↔ native bridge contract (action names, payloads,
   `liffEvent` shape) beyond what is listed here. It has to be captured from the current
   `@line/liff` SDK before the bridge goes past the minimum above.
6. When sharing or copying the current page URL, **strip the fragment**, because it holds
   tokens (line-linux `shareable_uri()`).

#### 1.3.4 Consent without a webview

On `CONSENT_REQUIRED`, linejs approves silently over HTTP
([liff/mod.ts L95-L143](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/service/liff/mod.ts#L95-L143)):

- Desktop devices, or `toType == 4`: `GET consentUrl` with `X-Line-Access` and
  `X-Line-Application`. Scrape `__csrf` from the HTML and keep the cookies. Then
  `POST https://access.line.me/oauth2/v2.1/authorize/consent` with the form body
  `allPermission=P&allPermission=CM&allPermission=OC&approvedPermission=…&__WLS=&channelId=…&__csrf=…&allow=true`
  ([L218-L259](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/service/liff/mod.ts#L218-L259)).
- Otherwise: `POST https://access.line.me/dialog/api/permissions` with body
  `{"on":["P","CM"],"off":[]}` and headers `X-LINE-ChannelId`, `X-LINE-Access`,
  `X-Line-Application` and `X-Requested-With: XMLHttpRequest`
  ([L197-L216](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/service/liff/mod.ts#L197-L216);
  CHRLINE does the same in
  [helpers.py L30-L62](https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/helpers.py#L30-L62)).

**[INFERENCE]** A user-facing client must not consent silently. Show a native Japanese dialog
naming the channel and the permissions (`P` = profile, `CM` = chat_message.write, `OC` =
OpenChat **[UNVERIFIED]**), and POST only when the user accepts. line-linux takes the other
route and loads `consentUrl` in its helper browser. That only works if the helper's request
carries the user's session. **[UNVERIFIED]** how line-linux authenticates that page load.

#### 1.3.5 LIFF without a webview

- Opening `https://liff.line.me/{liffId}` in the **system browser** works for any LIFF app
  that supports external browsers. The user logs into LINE Login in the browser, with no auto
  login on PC. Chat-bound features (`sendMessages`, share target picker) are unavailable
  ([Tips 2026-08-06](https://developers.line.biz/en/tips/2026/08/06/between-liff-browser-and-external-browser/)).
  This is the MVP fallback.
- **Never put the token-bearing launch URL from §1.3.3 in the system browser.** It would
  leave the access token in the browser history and give it to third-party extensions, and
  **[UNVERIFIED]** whether the SDK would even accept it outside a LIFF-client UA.
- The client's *own* use of LIFF needs no UI. linejs `sendLiff` takes a LIFF `accessToken`
  and `POST`s `https://api.line.me/message/v3/share` with
  `Authorization: Bearer <token>` and `{"messages":[...]}`. Message types are text, sticker,
  image, flex and template
  ([liff/mod.ts L148-L195](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/service/liff/mod.ts#L148-L195),
  [client/features/liff.ts L4-L81](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/client/features/liff.ts#L4-L81)).
  **[INFERENCE]** The LIFF SDK's own `liff.sendMessages()` probably makes this same HTTP call
  from JavaScript, so a helper browser may not need to bridge it.
- CHRLINE also uses `issueLiffView` purely to mint an `idToken` (response field 7) for
  `timeline.line.biz`
  ([timelineBiz.py L19-L35](https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/timelineBiz.py#L19-L35)).

### 1.4 Flex Messages, rich messages and HTML messages are native

- `ContentType`: `HTML = 4`, `RICH = 17`, `FLEX = 22`, plus `LINK = 12`, `APPLINK = 11` and
  `PAYMENT = 20`
  ([line.thrift L384-L408](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/line.thrift#L384-L408)).
- **Flex** is JSON in `contentMetadata["FLEX_JSON"]`, with `ALT_TEXT` as the fallback.
  beeper parses it and flattens text, button labels and `uri` actions into lines. When it
  cannot parse the JSON it falls back to `ALT_TEXT`
  ([flex.go L101-L138](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/connector/handlers/flex.go#L101-L138)).
  The format has a container (bubble/carousel), blocks (header/hero/body/footer) and
  components. It is a layout spec, not HTML
  ([Flex Message elements](https://developers.line.biz/en/docs/messaging-api/flex-message-elements/)).
  line-linux draws it natively with Pango/Cairo. Its guard limits are 200 nodes, 48 children,
  depth 12, text ≤ 4096. It downloads images over HTTPS only, to public IPs only, on port 443
  only, with no cookies, proxy or redirects, and accepts only JPEG/PNG/WebP
  ([DeepWiki: rich content](https://deepwiki.com/novesce/line-linux/3.4-rich-content-rendering)).
  For gpui-ce this maps to `div()` flex layout plus `img()`. See [gpui-ce.md](./gpui-ce.md).
- **Actions** in Flex, quick replies and imagemaps are `postback`, `message`, `uri`,
  `datetimepicker`, `camera`, `cameraRoll`, `location`, `richmenuswitch` and `clipboard`
  ([Actions](https://developers.line.biz/en/docs/messaging-api/actions/)). Only `uri` can
  lead to web content. On mobile it opens LINE's in-app browser. Our client should route it:
  LIFF URL → LIFF path (§1.3); other `https://` → `open_url`; `tel:`, `line.me/R/...` →
  native handling or ignore. A `?openExternalBrowser=1` parameter tells LINE to use the
  external browser
  ([LINE URL scheme](https://developers.line.biz/en/docs/messaging-api/using-line-url-scheme/)).
  For us that is the default anyway.
- **Rich/imagemap** (`RICH = 17`) carries `MARKUP_JSON` (canvas, images, scenes, touch
  actions), `DOWNLOAD_URL` and `ALT_TEXT`, and is parsed natively (line-linux,
  DeepWiki 3.4).
- **HTML** (`HTML = 4`) carries `HTML_CONTENT`. beeper strips `<script|style|head>` and
  converts the rest to text
  ([flex.go L140-L153](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/connector/handlers/flex.go#L140-L153)).
  **Never** feed it to a JavaScript-capable engine. Text extraction is enough.
- Unknown content types should become a notice ("LINEアプリで確認してください") that shows
  `ALT_TEXT` if present, as beeper does
  ([flex.go L155-L172](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/connector/handlers/flex.go#L155-L172)).
- **Size limits** (checked 2026-12-09): "The maximum size of JSON data that defines a bubble
  is 30 KB" and "… a carousel is 50 KB"
  ([Messaging API reference, Flex Message](https://developers.line.biz/en/reference/messaging-api/nojs/#flex-message)).
  Our parser caps the source at 64 KiB, so every message LINE accepts fits
  ([service.md](../architecture/service.md#rich-content-line_servicerich)).
- **`altUri.desktop`** (checked 2026-12-09): a `uri` action may carry
  `altUri.desktop`, the "URI opened on LINE for macOS and Windows when the action is
  performed (Max character limit: 10,000)". "If the `altUri.desktop` property is set, the
  `uri` property is ignored on LINE for macOS and Windows", and it works in Flex Messages but
  not in quick replies ([Actions, URI action](https://developers.line.biz/en/docs/messaging-api/actions/#uri-action)).
  As a desktop client we open `altUri.desktop` when it is set.
- **`MARKUP_JSON` shape** (rich, `RICH = 17`): `canvas {width, height, initialScene}`,
  `images`, `actions` keyed by name (`type`, `text`, `params.linkUri`) and `scenes` keyed by
  name, each with `draws` and `listeners` (`type`, `params = [x, y, w, h]`, `action` naming
  an entry of `actions`). The image itself comes from `DOWNLOAD_URL`
  ([Vyline types.ts L84-L115](https://github.com/nezumi0627/vyline/blob/8b6b27e81b08609c8c6aa25b53f14e1188e8e921/Vyline/apps/desktop/src/lib/flex/types.ts#L84-L115),
  [rich-message.tsx L15-L71](https://github.com/nezumi0627/vyline/blob/8b6b27e81b08609c8c6aa25b53f14e1188e8e921/Vyline/apps/desktop/src/components/rich-message.tsx#L15-L71);
  [LAAB RichImage.tsx L4-L26](https://github.com/softnetics/laab/blob/99545804b665f414db5b4fc8d4b56b163b5b81ef/desktop/src/components/RichImage.tsx#L4-L26)).
  Vyline also notes that desktop `FLEX_JSON` / `MARKUP_JSON` values can arrive stringified
  twice and unwraps up to three levels
  ([parse.ts L20-L35](https://github.com/nezumi0627/vyline/blob/8b6b27e81b08609c8c6aa25b53f14e1188e8e921/Vyline/apps/desktop/src/lib/flex/parse.ts#L20-L35))
  **[UNVERIFIED]** for the native surface; we unwrap one level.

### 1.5 Rich menus: out of scope

"Rich menus aren't displayed on LINE for PC (macOS, Windows)"
([Rich menus overview](https://developers.line.biz/en/docs/messaging-api/rich-menus-overview/)).
The Thrift schema still carries `showRichMenu`, `richMenuRevision` and `richMenuId` on
buddy details, and `getRichMenuContents` exists but is marked not implemented in CHRLINE
([BuddyService.py L196-L204](https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/services/BuddyService.py#L196-L204)).
A desktop-class client can skip rich menus. The LINE URL scheme is likewise "not supported in
LINE for PC" ([LINE URL scheme](https://developers.line.biz/en/docs/messaging-api/using-line-url-scheme/)).

### 1.6 Link previews are fetched by LINE's server

```text
GET https://legy-jp.line-apps.com/sc/api/v2/pageinfo/get?url=<url>&caller=LINE_CHROME
  User-Agent: <client UA>
  x-line-access: <access token>
  Cookie: lct=<access token>
→ 200 {"code":0,"message":"","result":{"url","domain","title","summary","image","obs":{"cdn"}}}
image = GET <result.obs.cdn><result.image>   (OBS public resource)
```

Source:
[beeper client.go L1148-L1186](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/line/client.go#L1148-L1186),
[structs.go L329-L346](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/line/structs.go#L329-L346),
[text.go L26-L48](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/connector/handlers/text.go#L26-L48).
OkLine uses the same path, with an `Accept-Language` header
([obs.py L422-L438](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/obs.py#L422-L438),
[endpoints.py L162-L163](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/endpoints.py#L162-L163)).
**[INFERENCE]** LINE's server fetches the target page and re-hosts the OGP image on OBS, so
the client never contacts the third-party site. That is good for privacy and needs no
browser. **[UNVERIFIED]** whether the native Thrift surface uses the same host and which
`caller` value desktop clients send. Both known users are Chrome-gateway clients and send
`LINE_CHROME`.

### 1.7 VOOM, Notes, Albums and Keep are REST

All of these are JSON over LEGY, authenticated with a channel token. None needs a webview:

- linejs mints a timeline token with
  `approveChannelAndIssueChannelToken({channelId: "1341209850"})` and sends headers
  `x-line-channeltoken`, `x-line-mid`, `x-line-access`, `x-lal: ja_JP`, … to `/mh/api/v57/…`,
  `/sn/api/v57/…` and `/ext/note/nt/api/v57/…`
  ([timeline/mod.ts L21-L44, L178-L185](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/timeline/mod.ts#L21-L185)).
- CHRLINE: Albums `…/ext/album/api/v3/albums`, Keep `…/kp/api/v27/keep/{sync,fetch}.json`
  ([timeline.py L1186-L1199, L1529-L1560](https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/timeline.py#L1186-L1560)).
- OkLine (Chrome gateway): `api/timeline/homeId`, `getCover`, `updateCover`
  ([obs.py L394-L420](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/obs.py#L394-L420)).

None of these is an MVP feature. Details belong in [line-api.md](./line-api.md).

### 1.8 Shop, payments, gifts and AI

- **Sticker/emoji shop, gifts.** Buying happens on the LINE STORE website or in the mobile
  app **[UNVERIFIED for LINE PC]**. Sending owned stickers is native. The owned packages come
  from `/TSHOP4 getOwnedProductSummaries`, which linejs, CHRLINE, OkLine and beeper all use
  ([line-api.md §4.11](./line-api.md#411-sticker-and-emoji-packages-the-user-can-send-shopservice),
  researched 2026-12-11). A "ショップ" button can just `open_url("https://store.line.me/")`.
- **LINE Pay** ended in Japan on **2025-04-30**
  ([LY Corp release](https://www.lycorp.co.jp/en/news/release/008632)). Payment messages
  (`PAYMENT = 20`) only need a text fallback.
- **Agent I.** LINE Android 26.6.2 opens a **WebView** at
  `https://search.yahoo.co.jp/chat?fr=line_agenti_<source>&frtype=line_<source>[&q=…]`. The
  page streams from `https://search-agent.yahoo.co.jp/v2/chat` over SSE and needs Yahoo
  cookies (anonymous `B`/`XB` may be enough, linejs#152)
  ([agent/mod.ts L1-L34](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/agent/mod.ts#L1-L34),
  [agent/client.ts L14-L47](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/agent/client.ts#L14-L47),
  [SKILL.md L74, L85](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/skills/linejs/SKILL.md#L74-L85)).
  A separate native "LINE AI" REST/SSE API exists at `https://line-x-openai.line-apps.com`
  and uses a channel token for channel `2006890580`
  ([agent/line_ai.ts L1-L19](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/agent/line_ai.ts#L1-L19)).
  Neither belongs in the MVP. If it is ever added, the simplest correct implementation is
  `open_url` of the Agent I URL.

### 1.9 Auto-login "web login" RPCs (not needed)

`ChannelService` has `getReturnUrlWithRequestTokenForAutoLogin(WebLoginRequest)` and
`getWebLoginDisallowedUrl(WebLoginRequest)`. `WebLoginRequest` is
`{1: hookedFullUrl, 2: sessionString, 3: bool fromIAB, 4: sourceApplication}`, and the
response is `{returnUrl, optionalReturnUrl, redirectConfirmationPageUrl}`
([channel/mod.ts L68-L90](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/service/channel/mod.ts#L68-L90),
[line.thrift L11355-L11366](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/line.thrift#L11355-L11366)).
**[INFERENCE]** These let LINE's in-app browser (`fromIAB`) log the user into LINE Login web
pages automatically. A desktop client could use them later to make LIFF/LINE Login pages in
the helper browser work without a password. They are not needed for the MVP.

---

## 2. What gpui-ce gives us on Linux (verified in source)

| Capability | gpui-ce 0.3.0 / gpui_ce_linux 0.3.0 | Evidence |
| --- | --- | --- |
| Raw window handle | `Window: HasWindowHandle + HasDisplayHandle`. X11 returns `XcbWindowHandle`; Wayland returns `WaylandWindowHandle` (`wl_surface`) | [window.rs L9600-L9612 (0.3.0)](https://docs.rs/crate/gpui-ce/0.3.0/source/src/window.rs); gpui_ce_linux `x11/window.rs` L325/L346, `wayland/window.rs` L86 ([main @150633a x11](https://github.com/gpui-ce/gpui-ce/blob/150633ad50feab986d737c6b097c4aa2f8978fd6/crates/gpui_linux/src/linux/x11/window.rs#L312-L333), [wayland](https://github.com/gpui-ce/gpui-ce/blob/150633ad50feab986d737c6b097c4aa2f8978fd6/crates/gpui_linux/src/linux/wayland/window.rs#L82)) |
| Native child-view / subsurface embedding | **None.** No `wl_subsurface`, xdg-foreign, GTK or reparenting API in `gpui_linux` | grep of `crates/gpui_linux` @ `150633a` for `subsurface\|foreign\|reparent\|glib` (2026-12-03): no API hits |
| Force X11 under Wayland | `gpui_ce_linux::linux_platform(WindowingModes::X11)` or `Application::with_windowing` | [gpui_ce_linux 0.3.0 linux.rs L31-L50](https://docs.rs/crate/gpui_ce_linux/0.3.0/source/src/linux.rs); `WindowingModes { WAYLAND = 1<<0, X11 = 1<<1 }` (gpui-ce 0.3.0 `platform.rs` L365-L369) |
| Paint an external GPU texture | `SurfaceSource::Texture { texture: Arc<dyn Any> /* Arc<wgpu::Texture> */, size }` on Linux, painted with `surface()` / `Window::paint_surface` | [surface.rs L13-L49 (0.3.0)](https://docs.rs/crate/gpui-ce/0.3.0/source/src/elements/surface.rs); [main L11-L46](https://github.com/gpui-ce/gpui-ce/blob/150633ad50feab986d737c6b097c4aa2f8978fd6/crates/gpui/src/elements/surface.rs#L11-L46) |
| Share the renderer's GPU device | `Window::gpu_context() -> Option<Box<dyn Any>>` (device + queue) and `gpu_device_lost()` | gpui-ce 0.3.0 `window.rs` L8799-L8838 |
| GPU backend | `gpui_ce_wgpu` 0.3.0 → **wgpu ^29.0.3** | crates.io deps of `gpui_ce_wgpu` 0.3.0; [workspace Cargo.toml L183 @150633a](https://github.com/gpui-ce/gpui-ce/blob/150633ad50feab986d737c6b097c4aa2f8978fd6/Cargo.toml#L183) |
| CPU frames | `RenderImage::new(frames)` → `img()` (uploads to the atlas each time) | gpui-ce 0.3.0 `assets.rs` |
| Open URL | `cx.open_url(url)`: on Wayland, first obtains an **xdg-activation token**. Then tries `open::commands(uri)` (xdg-open and friends) with `XDG_ACTIVATION_TOKEN`, then falls back to the **OpenURI portal** via `ashpd` | [gpui_ce_linux 0.3.0 platform.rs L1189-L1248](https://docs.rs/crate/gpui_ce_linux/0.3.0/source/src/linux/platform.rs); [main platform.rs L757-L807](https://github.com/gpui-ce/gpui-ce/blob/150633ad50feab986d737c6b097c4aa2f8978fd6/crates/gpui_linux/src/linux/platform.rs#L757-L807); [wayland/client.rs L1184-L1200](https://github.com/gpui-ce/gpui-ce/blob/150633ad50feab986d737c6b097c4aa2f8978fd6/crates/gpui_linux/src/linux/wayland/client.rs#L1184-L1200) |
| IME (Japanese input) | Wayland `zwp_text_input_v3`; X11 XIM (`xim` crate) | gpui_ce_linux 0.3.0 `wayland/client.rs`, `x11/client.rs`, `x11/xim_handler.rs` |

Two consequences:

1. Any **in-window** native webview on Linux must be an X11 child window. That forces the
   whole GPUI app onto X11, which means XWayland on the owner's Wayland session.
2. gpui-ce *does* have a clean hook for **offscreen** rendering: a wgpu texture in a
   `surface()` element. The texture has to come from the same wgpu major version (29).

---

## 3. Answer to (B): options

### 3.1 Option S: system browser (`open_url`) — **the decided MVP path**

- **How:** `cx.open_url(url)`, as above. Code that runs outside the GUI and needs to open a
  URL (for example a notification action handled by `line-daemon`) can use the `open` crate
  (5.4.5, 2026-10-22) or `ashpd` 0.14.3 `OpenURIRequest` directly.
- **Order of attempts in gpui-ce** ([gpui_ce_linux 0.3.0 platform.rs L1189-L1248](https://docs.rs/crate/gpui_ce_linux/0.3.0/source/src/linux/platform.rs)):
  1. Wayland only: request an **xdg-activation-v1** token for the focused window, so the
     browser can take focus. All three candidate compositors implement the protocol:
     sway (`wlr_xdg_activation_v1_create`,
     [server.c L614](https://github.com/swaywm/sway/blob/90ee352e5dc486269a4c60058ee3a562f7ecb01b/sway/server.c#L614)),
     Hyprland (`CXDGActivationProtocol`,
     [ProtocolManager.cpp L190](https://github.com/hyprwm/Hyprland/blob/289e195da8428929037bb4de75e394ff3b2d7a4e/src/managers/ProtocolManager.cpp#L190))
     and niri (`impl XdgActivationHandler`,
     [handlers/mod.rs L743](https://github.com/YaLTeR/niri/blob/0e0d706c3bb7efec978ae4d16190a1c85755dbea/src/handlers/mod.rs#L743)).
     Whether each compositor then actually raises the browser window depends on its focus
     policy **[UNVERIFIED]**.
  2. Run `open::commands(uri)` in turn: `xdg-open`, `gio`, `gnome-open`, `kde-open*`
     ([open-rs unix.rs L57-L94](https://github.com/Byron/open-rs/blob/d203d51daaea7852760415c6b6869c8631e80394/src/unix.rs#L57-L94)).
  3. Only if all of those fail: call the **OpenURI portal** through `ashpd`.
- **`xdg-open` on wlroots compositors.** xdg-utils recognises only named desktops in
  `XDG_CURRENT_DESKTOP` (GNOME, KDE, XFCE, …; Hyprland, sway and niri are not in the list)
  ([xdg-utils-common.in L339-L405](https://gitlab.freedesktop.org/xdg/xdg-utils/-/blob/e6236d667c4fdbb5f86bb13feea2193e399448b9/scripts/xdg-utils-common.in#L339-L405)).
  On those compositors it therefore takes the generic path: first the
  `x-scheme-handler/https` entry in `mimeapps.list`, then `$BROWSER`, then a hard-coded list
  (`firefox`, `chromium`, …)
  ([xdg-open.in L785-L842](https://gitlab.freedesktop.org/xdg/xdg-utils/-/blob/e6236d667c4fdbb5f86bb13feea2193e399448b9/scripts/xdg-open.in#L785-L842)).
  **[INFERENCE]** So on the owner's setup, links work as long as a default browser is set
  (`xdg-mime default <browser>.desktop x-scheme-handler/https`, or the home-manager
  `xdg.mimeApps` equivalent) or `$BROWSER` is exported. No portal is needed for this path.
- **NixOS `xdg.portal.xdgOpenUsePortal = true`** sets `NIXOS_XDG_OPEN_USE_PORTAL=1`. nixpkgs
  patches `xdg-open` so it then always calls the OpenURI portal
  ([nixos portal.nix L58-L66](https://github.com/NixOS/nixpkgs/blob/9dd3c8fdbf2b732ff7fe3365985bd9c5fea69e9f/nixos/modules/config/xdg/portal.nix#L58-L66),
  [xdg-utils package.nix L74-L76](https://github.com/NixOS/nixpkgs/blob/9dd3c8fdbf2b732ff7fe3365985bd9c5fea69e9f/pkgs/by-name/xd/xdg-utils/package.nix#L74-L76)).
  In that case the portal backend matters, as described next.
- **The portal backend matters on wlroots.** The `OpenURI` portal is implemented by the
  xdg-desktop-portal frontend, but it is **exported only if some backend implements
  `org.freedesktop.impl.portal.AppChooser`**
  ([open-uri.c L1148-L1171](https://github.com/flatpak/xdg-desktop-portal/blob/61d620f0728a8d77ae241d4c3c33213f1340b692/desktop-portal/open-uri.c#L1148-L1171)).
  The compositor portals do not implement AppChooser:

  | Backend | Interfaces it implements | Source |
  | --- | --- | --- |
  | xdg-desktop-portal-wlr | Screenshot, ScreenCast | [wlr.portal](https://github.com/emersion/xdg-desktop-portal-wlr/blob/8388b8a6214470462146840e92909aff5983eeac/wlr.portal) |
  | xdg-desktop-portal-hyprland | Screenshot, ScreenCast, GlobalShortcuts, InputCapture, FileChooser | [hyprland.portal](https://github.com/hyprwm/xdg-desktop-portal-hyprland/blob/2dc24a656d87d2ca3ec76bea96b8b2efe56f086b/hyprland.portal) |
  | xdg-desktop-portal-gtk | FileChooser, **AppChooser** (when built with it), Print, Notification, Inhibit, Access, Account, Email, Settings, … | [gtk.portal.in](https://github.com/flatpak/xdg-desktop-portal-gtk/blob/5409af76b4514e187bd2f29033fa0fadad54a5de/data/gtk.portal.in) |

  So OpenURI on wlroots needs **xdg-desktop-portal-gtk** (or -gnome) installed as the
  fallback. The compositors' own `portals.conf` files already route to it: Hyprland ships
  `default=hyprland;gtk`
  ([hyprland-portals.conf](https://github.com/hyprwm/Hyprland/blob/289e195da8428929037bb4de75e394ff3b2d7a4e/assets/hyprland-portals.conf)),
  niri ships `default=gnome;gtk;`
  ([niri-portals.conf](https://github.com/YaLTeR/niri/blob/0e0d706c3bb7efec978ae4d16190a1c85755dbea/resources/niri-portals.conf)).
  For sway, the equivalent `default=wlr;gtk` is **[UNVERIFIED]** (no shipped file checked).
  The NixOS configuration is in §6.3.
- **Packaging / size / effort:** nothing to add to our build, since gpui_ce_linux already
  depends on `open` and `ashpd`. Effort is about an hour. The only system requirement is a
  default browser, plus a gtk portal if `xdgOpenUsePortal` is on.
- **Security:** best of all the options. The page runs in the user's browser sandbox and
  never touches our process or tokens.
- **Limits:** LIFF chat features are lost (§1.3.5). Users must log into LINE Login separately
  in the browser. Failures are silent: gpui-ce only writes a log line. **[INFERENCE]** The GUI
  should therefore also offer "copy link" (「リンクをコピー」) so the user can still open a
  link by hand when nothing happens.

### 3.2 Option C: in-window native child (wry `build_as_child`, gpui-webview)

- **wry** 0.58.2 (2026-11-26) uses WebKitGTK through `webkit2gtk` 3.x (WebKitGTK 4.1 API)
  and `gtk` 0.19
  ([wry Cargo.toml L5, L50-L57](https://github.com/tauri-apps/wry/blob/58793d6e882a848145e34e2c5612950f4c9de6c6/Cargo.toml#L50-L57)).
  `build_as_child` on Linux: "Only X11 is supported. This method won't work on Wayland." You
  also have to call `gtk::init` and pump `gtk::main_iteration_do` yourself
  ([lib.rs L1558-L1585](https://github.com/tauri-apps/wry/blob/58793d6e882a848145e34e2c5612950f4c9de6c6/src/lib.rs#L1558-L1585),
  [L150-L155](https://github.com/tauri-apps/wry/blob/58793d6e882a848145e34e2c5612950f4c9de6c6/src/lib.rs#L150-L155)).
  For Wayland, wry suggests `build_gtk` into a GTK container
  ([L113-L144](https://github.com/tauri-apps/wry/blob/58793d6e882a848145e34e2c5612950f4c9de6c6/src/lib.rs#L113-L144)).
  That needs a GTK-owned window, which GPUI does not have.
- **gpui-webview** 0.12.0 (crates.io 2026-11-30, Apache-2.0, labelled "[experimental]") is
  the most mature GPUI integration. **It is built on `gpui-kit`, which uses the
  `gpui-pre` (=0.3.15) or `gpui-fast` backends, not gpui-ce**
  ([webview Cargo.toml L32-L43](https://github.com/longbridge/gpui-kit/blob/2092e1c24b8102203af92643f17c15a9798e2819/crates/webview/Cargo.toml#L32-L43),
  [root Cargo.toml L69-L77](https://github.com/longbridge/gpui-kit/blob/2092e1c24b8102203af92643f17c15a9798e2819/Cargo.toml#L69-L77)).
  It cannot be used with gpui-ce as-is. Porting its ~525-line `linux.rs` would be needed.
  On Linux it does the following
  ([linux.rs L1-L82](https://github.com/longbridge/gpui-kit/blob/2092e1c24b8102203af92643f17c15a9798e2819/crates/webview/src/linux.rs#L1-L82),
  [lib.rs L165-L199](https://github.com/longbridge/gpui-kit/blob/2092e1c24b8102203af92643f17c15a9798e2819/crates/webview/src/lib.rs#L165-L199)):
  - `gdk::set_allowed_backends("x11")`, then `gtk::init()`, then a GPUI task runs
    `while gtk::events_pending() { gtk::main_iteration_do(false) }` every **16 ms**.
  - Converts GPUI's `XcbWindowHandle` to the `XlibWindowHandle` that wry wants (same window
    id), then calls `build_as_child`.
  - On a Wayland window it returns an error telling you to start with `WindowingModes::X11`.
  - Forwards clicks to GPUI, hands the X keyboard focus back when GPUI focus leaves, and sets
    page zoom = GPUI scale / GDK integer scale.
  - Its docs say the native view covers every GPUI popover, menu or tooltip in its rectangle
    and **cannot be clipped** except with the `gpui-fast` composition path. "Linux (Wayland):
    Not supported. Run the application on X11 through XWayland instead"
    ([gpui-kit WebView guide](https://gpui-kit.com/docs/webview/)).
- **Field reports:** Cydonia (GPUI) tried the same four steps (GTK pump every 8 ms, Xcb→Xlib,
  reparent, give up on Wayland). "Even on X11 it never came together: in the Linux build,
  pages never showed". bezel 0.2.4 dropped the Linux backend
  ([Cydonia blog](https://cydonia.sh/blog/a-browser-inside-a-gpui-app)). sheprd's Linux plan
  makes the **system browser phase 1** and X11 embedding phase 2, and leaves Wayland
  (WPE/WebKitGTK offscreen or CEF OSR) to "investigate before committing"
  ([sheprd linux-browser-plan.md](https://github.com/sheprd-labs/sheprd/blob/3b9800ff7cff98141f835fa57bd84b8ae579e156/docs/linux-browser-plan.md)).
- **Assessment for us:** the owner runs NixOS on Wayland, so this option would force the
  *whole* GUI onto XWayland. Fractional scaling would be softer, IME would go through XIM
  instead of text-input-v3, and GTK3 would load into the GUI process. The integration would
  also be gpui-ce-specific code nobody else maintains. **Reject.**

### 3.3 Option H: helper process with its own top-level browser window — **post-MVP plan**

A small separate binary, `line-webview`, owns a GTK window that contains a WebKit view.
`line-gui` starts it on demand and drives it over a Unix socket. Per the owner's decision this
is **not built for the MVP**. The analysis below is kept as the plan for later.

- **Prior art:** line-linux's `line-liff` is a separate **WPE WebKit** program. The client
  creates a `SOCK_SEQPACKET` socketpair, passes it as **fd 3** with the parent PID in
  `argv[1]`, supervises the child with a pidfd, and uses tab-separated packets such as
  `L full <url>`. The helper sets `PR_SET_PDEATHSIG(SIGTERM)`, `oom_score_adj=500` and 1 ms
  timer slack. It joins a systemd transient scope `app-line_linux-liff-<pid>.scope` with
  `MemoryHigh=768M`, `CPUWeight=50` and `IOWeight=50`. It accepts only `https://` URLs, sizes
  its window from the LIFF view type (compact 420×480, tall 420×740, full 420×860, web
  960×820), and falls back to the system browser if the helper fails to start
  ([DeepWiki 6, 6.1, 6.2](https://deepwiki.com/novesce/line-linux/6-liff-in-app-browser)).
  Keeping WebKit out of the client was a stated goal: "the main client does not map WebKit".
- **Engine choices for the helper:**

  | Helper stack | Crates (2026-12) | Wayland | Sandbox | Notes |
  | --- | --- | --- | --- | --- |
  | GTK 4 + **WebKitGTK 6.0** | `gtk4` 0.11.5, `webkit6` 0.6.1 (2026-03) | native | **web process always in bubblewrap** (2022 GLib API; `setSandboxEnabled(true)`) | GTK 4 only. Aborts if `bwrap` cannot run (e.g. AppArmor userns restriction) ([WebKitWebContext.cpp](https://github.com/WebKit/WebKit/blob/71208076dbfd6935ce01a2d2dec9b1249df146fe/Source/WebKit/UIProcess/API/glib/WebKitWebContext.cpp), [bug 220117](https://bugs.webkit.org/show_bug.cgi?id=220117), [nanoui notes](https://github.com/justrach/nanoui/blob/af7f6ff5b27add0b065ef26740bfd00d2c2e3d12/docs/linux-pages.md)) |
  | GTK 3 + WebKitGTK 4.1 via **wry `build_gtk`** + `tao` | `wry` 0.58.2, `tao` 0.38.0, `gtk` 0.19.0 (gtk3-rs revived 2026-09-08 after 0.18.2 was marked UNMAINTAINED) | native (GTK owns the window) | 4.1 sandbox is **opt-in**. wry's `src/webkitgtk` never mentions sandbox, so **[INFERENCE]** it runs unsandboxed unless we enable it through `webkit2gtk` | Highest-level API (IPC handler, init scripts, navigation/new-window/download handlers) |
  | **WPE WebKit** (WPE Platform) | `wpe-webkit` 2.54.3 (bindings from kumo) | native | as WebKit | Used by line-linux. kumo needs a WebKit fork ([kumo](https://git.sr.ht/~undeadleech/kumo)). **No `wpewebkit` package in nixpkgs @ `9dd3c8f`** (only `libwpe`) |

- **Wayland:** yes, natively. Limitation: gpui-ce exposes no xdg-foreign handle, so the
  helper window cannot be made transient or modal to the GPUI window. It is an independent
  top-level window, as the LIFF browser is on PC anyway. On tiling compositors (Hyprland,
  sway, niri) it is therefore tiled like any other window unless the user adds a window rule.
  **[INFERENCE]** Give it a stable app-id (e.g. `jp.line4linux.webview`) so the owner can
  write float/size rules for it. GTK 4 runs natively on these compositors; it does not need
  GNOME **[INFERENCE]**.
- **NixOS:** `webkitgtk_6_0` / `webkitgtk_4_1` 2.54.3 are in nixpkgs. Measured on
  2026-12-03 against cache.nixos.org (system flake registry):

  | Package | NAR size | Closure size |
  | --- | --- | --- |
  | `webkitgtk_4_1` 2.54.3 | 180 MB | 874 MB |
  | `webkitgtk_6_0` 2.54.3 | 178 MB | 1.18 GB |
  | `gtk3` 3.24.52 | 44 MB | 307 MB |
  | `gtk4` 4.24.1 | 33 MB | 919 MB |

  **[INFERENCE]** On a GNOME desktop most of this closure is already installed. On a
  wlroots-compositor setup, WebKitGTK and GTK 4 may be the only consumers, so the helper can
  add close to the full closure to the system (still only a few MB of our own Rust code).
  Another reason to keep the helper optional and post-MVP. WebKitGTK 6.0 needs unprivileged
  user namespaces for `bwrap`. **[UNVERIFIED]** that NixOS's defaults allow them (the Ubuntu
  AppArmor restriction does not apply there).
- **Security:** best among the embedded options. A separate address space keeps LINE's
  primary access token out of WebKit (the helper only ever sees LIFF-scoped tokens). WebKit's
  own bubblewrap sandbox applies with WebKitGTK 6.0. We can add resource limits, as
  line-linux does.
- **Effort:** medium, about 1–2 weeks for a minimal LIFF browser (window, title bar colours
  from `LiffView`, `_liff` bridge with `closeWindow`/`openWindow`, FORBIDDEN for the rest,
  external-link hand-off).

### 3.4 Option O: offscreen rendering into a GPUI texture

This is the only option that keeps web content *inside* the GPUI window on Wayland, as
Cydonia's post-mortem points out ("a webview that renders offscreen into a texture GPUI can
paint").

| Engine | Maturity / version | Wayland | How frames reach GPUI | Packaging / size | Main costs |
| --- | --- | --- | --- | --- | --- |
| **CEF OSR** via `cef` (tauri-apps/cef-rs) 158.0.0+158.0.6 (2026-11-27) | Mature engine (Chromium). Rust bindings very active | yes (offscreen) | `on_paint` (CPU BGRA → `RenderImage`) or the `accelerated_osr` feature, which imports **DMA-BUF via Vulkan external memory into a `wgpu::Texture`** ([osr_texture_import/mod.rs L1-L40](https://github.com/tauri-apps/cef-rs/blob/32107920c9e9a4ffcd30a8a9bd7243f40d875122/cef/src/osr_texture_import/mod.rs#L1-L40)) → `SurfaceSource::Texture` | `NIX_CEF_BINARY=1` uses nixpkgs `cef-binary`, but nixpkgs has **151.3.16** while `cef` 158 expects CEF 158 ([cef-rs README](https://github.com/tauri-apps/cef-rs)). `cef-binary` NAR 575 MB | cef-rs uses **wgpu 30** ([Cargo.toml L61](https://github.com/tauri-apps/cef-rs/blob/32107920c9e9a4ffcd30a8a9bd7243f40d875122/Cargo.toml#L61)), gpui-ce uses wgpu 29, so the GPU path needs matching versions or a CPU copy. We must forward mouse/keyboard/**IME** ourselves. Multi-process helper bundle. Chromium security updates track CEF releases |
| **WPE WebKit** (WPE Platform / libwpe) | Engine mature; Rust bindings niche (kumo) | yes | DMA-BUF/EGL export → wgpu import (custom) **[UNVERIFIED]** in Rust | not packaged in nixpkgs | Write our own exporter and input bridge. kumo uses a WebKit fork |
| **Servo** `servo` 0.8.0 (2026-11-07; 0.1.0 first published 2026-04) | Young embedding API (`WebViewBuilder`, `RenderingContext`, `OffscreenRenderingContext`, `SoftwareRenderingContext`) ([doc.servo.org](https://doc.servo.org/servo/)) | yes (offscreen GL) | GL texture/readback → GPUI | Large build (SpiderMonkey). docs.rs build of 0.8.0 failed | Web compatibility with real LIFF apps is unknown **[UNVERIFIED]** |
| **Blitz** `blitz` 0.3.0-beta.6 (2026-11-27) | Beta. "renders HTML and CSS"; **no JavaScript** ([Blitz README](https://github.com/DioxusLabs/blitz)) | n/a (vello/wgpu) | wgpu texture example exists | Pure Rust | Cannot run LIFF (needs JS). Could render `HTML = 4` messages safely, but text extraction is enough (§1.4) |

**Assessment:** too much effort and risk for the value. LIFF is optional, and the real
problems (input, IME for Japanese, accessibility, popups, file chooser, wgpu version lock)
all fall on us. Revisit only if in-window LIFF becomes a hard requirement.

### 3.5 Comparison

| | S: system browser | C: X11 child (wry/gpui-webview port) | H: helper process (GTK4+WebKitGTK 6) | O: offscreen (CEF OSR) |
| --- | --- | --- | --- | --- |
| Native Wayland | ✅ | ❌ (whole app on XWayland) | ✅ (separate window) | ✅ |
| In-window | ❌ | ✅ (overlays broken) | ❌ | ✅ |
| LIFF chat features | ❌ | ✅ (with bridge) | ✅ (with bridge) | ✅ (with bridge) |
| Keeps WebKit/Chromium out of GUI process | ✅ | ❌ | ✅ | partly (CEF is multi-process, but `libcef` is loaded in the GUI) |
| Engine sandbox | browser's | WebKitGTK 4.1: opt-in | ✅ bwrap | Chromium sandbox (`sandbox` feature) |
| NixOS packaging | none | webkitgtk_4_1 + gtk3 | webkitgtk_6_0 + gtk4 | cef-binary version pin pain |
| Extra disk | 0 | ~180 MB NAR (often shared) | ~180 MB NAR (often shared) | ~575 MB NAR |
| Works with gpui-ce today | ✅ (`open_url`) | needs port of gpui-kit code | ✅ (independent of GPUI) | needs wgpu 29↔30 alignment |
| Effort | hours | 1–3 weeks + ongoing breakage | 1–2 weeks | 4+ weeks |
| Field evidence | sheprd phase 1 | Cydonia failed; gpui-webview experimental | line-linux shipped it | none in GPUI on Linux found |

---

## 4. Security policy for any web content (all options)

These rules are drawn from gpui-kit's guidance, sheprd's plan and line-linux. They are
**[INFERENCE]** as applied to us.

1. Treat every page as hostile. Only `https://` may be loaded (line-linux). A loopback
   exception is allowed only in debug builds.
2. Navigation policy: LIFF endpoint origin plus LINE/LIFF hosts stay in the helper.
   Everything else goes to `open_url` (`openWindow` with external flag, `window.open`,
   `target=_blank`). Deny downloads by default. wry's default download handler *allows*
   downloads ([gpui-kit WebView guide](https://gpui-kit.com/docs/webview/)).
3. The helper never receives the primary `X-Line-Access` token, only the LIFF-scoped
   `access_token`/`id_token` in the URL fragment. **Never log URLs** in LIFF mode
   (line-linux's debug mode omits the page address for that reason).
4. Bridge messages are allow-listed and size-bounded. Unknown actions → `FORBIDDEN`. Anything
   that sends a message or posts to a chat needs a native confirmation dialog in the GUI.
5. Flex/rich-message images: HTTPS only, public addresses only, no cookies, bounded size,
   image magic check (line-linux `flex_asset.c`). Fetch through the daemon's `reqwest`
   client, never a browser.
6. `HTML = 4` content is never executed. It is converted to text only.

---

## 5. Recommendation (for line4linux-rs)

**Recommendation** (items 1 and 2 match the owner's 2026-12-03 decisions):

1. **MVP: no webview (decided).** Implement:
   - QR + PIN login only, as `DESKTOPWIN`: render the QR code (QR encoder) and show the PIN.
     No web login.
   - Native Flex/rich/HTML-fallback rendering in gpui-ce (`div()` + `img()`).
   - Server-side link previews (`pageinfo`).
   - `cx.open_url()` for every `https://` link, including **LIFF URLs in their plain
     `https://liff.line.me/{liffId}` form**, with a Japanese toast such as
     「LIFFアプリはブラウザで開きました（トーク連携機能は使えません）」. Also offer
     「リンクをコピー」, because `open_url` fails silently when no browser or portal is
     configured (§3.1).
   - Detect `WebAuthDetails` / `HUMAN_VERIFICATION_REQUIRED` in the service and surface them
     to the GUI; never ignore them.
   - Skip everything Square/OpenChat-, call- or VOOM-related (out of scope).
2. **Post-MVP LIFF: Option H (planned, not scheduled)** — a separate `line-webview` helper
   binary built on **GTK 4 + WebKitGTK 6.0** (`gtk4` + `webkit6` crates). It runs natively on
   Wayland (including wlroots compositors) and X11, its web process is in bubblewrap, and
   nixpkgs has `webkitgtk_6_0`. The GUI keeps running on native Wayland. Copy line-linux's
   process contract: socketpair on fd 3, parent PID, `PDEATHSIG`, transient systemd scope,
   HTTPS-only, a minimal `_liff` bridge, and fallback to the system browser when the helper
   is missing or `bwrap` fails. Fall back to wry + tao (`build_gtk`, WebKitGTK 4.1) only if
   `webkit6` bindings prove insufficient, and then enable the WebKit sandbox explicitly.
3. **Do not** attempt an in-window X11 child webview (Option C) or an offscreen engine
   (Option O) unless the owner makes in-window LIFF a hard requirement. If that happens,
   prefer CEF OSR with `accelerated_osr` once cef-rs and gpui-ce agree on a wgpu major
   version, and budget for IME/input forwarding.

---

## 6. Implementation notes for line4linux-rs

### 6.1 Crate mapping (canonical crate map)

Crate roles, as fixed by the owner: `line-core` = shared types only; `line-protocol` =
codecs, transport and crypto; `line-api` = typed RPCs and login; `line-service` = engine,
storage and keyring; `line-ipc` = Unix socket + postcard; `line-daemon` = notifications and
tray; `line-gui` = gpui-ce thin client; `line-webview` (future) = separate helper binary.

| Concern | Crate | MVP? | Notes |
| --- | --- | --- | --- |
| Shared types: `ContentType` (4/17/22 …), the parsed Flex/rich-message tree, `LinkPreview{title, summary, image}`, `LiffLaunch{url, view_type, colors}` | `line-core` | Yes (LIFF types post-MVP) | Types only, `serde`-derived so they can cross `line-ipc`. No logic |
| Thrift codecs for `LiffViewRequest/Response`, `LiffException`, `AuthException.webAuthDetails` | `line-protocol` | Yes for `AuthException`; LIFF post-MVP | Structs from §1.2 and §1.3.2. Compact protocol for `/LIFF1` |
| Typed RPCs: `issueLiffView`, `getLiffViewWithoutUserContext`, `issueSubLiffView`; LIFF consent POSTs; `api.line.me/message/v3/share`; `pageinfo/get` | `line-api` | `pageinfo` yes; LIFF post-MVP | `reqwest`. Model `CONSENT_REQUIRED` / `PERMANENT_LINK_INVALID_REQUEST` payloads. Square chat context not needed (OpenChat out of scope) |
| QR + PIN login (`DESKTOPWIN`), surfacing `WebAuthDetails` / `HUMAN_VERIFICATION_REQUIRED` | `line-api` | Yes | Emits "QR URL", "PIN" and "web verification required (baseUrl)" events up to the service |
| Flex/rich JSON → `line-core` tree; link-preview cache (SQLite); SSRF-safe image fetch (§4.5); LIFF link recognition and launch-URL builder (§1.3.3) | `line-service` | Flex/preview yes; LIFF post-MVP | The engine. The launch URL is built here because only the service holds tokens. It must never be logged |
| GUI ↔ service messages: `OpenLink{url, chat_mid}` → `OpenExternally{url}` (MVP), later `LiffLaunch{…}` / `LiffConsentNeeded{channel_id, permissions}`; `LoginQr{url}`, `LoginPin{pin}`, `WebVerificationRequired{base_url}` | `line-ipc` | Yes | postcard over a Unix socket. The GUI never sees the primary access token |
| Notification-click → open link or focus chat | `line-daemon` | Optional | If it opens URLs itself: `open` / `ashpd` (no GPUI there). Same wlroots caveats as §3.1 |
| Flex / rich / HTML-fallback rendering, QR rendering, URI-action routing, `cx.open_url`, 「リンクをコピー」 | `line-gui` | Yes | gpui-ce already handles activation tokens and the portal fallback |
| LIFF helper browser | `line-webview` (separate binary, location deferred) | **No** (post-MVP) | GTK4 + `webkit6`. Spawned by `line-gui`, which forwards a `LiffLaunch` from the service over a socketpair |
| Mocked LIFF / pageinfo for tests | `crates/mocked-server` | pageinfo yes | Serve `pageinfo` JSON, and later a local HTTPS page plus `LiffViewResponse` fixtures |

Rust-flavoured sketch of the launch-URL builder (from §1.3.3; post-MVP, lives in
`line-service`):

```rust
fn liff_launch_url(endpoint: &Url, rest: &LiffRest, r: &LiffViewResponse) -> Result<Url> {
    ensure!(endpoint.scheme() == "https" && endpoint.host().is_some());
    let mut u = endpoint.clone();
    if let Some(p) = rest.relative_path() { u.path_segments_mut()?.pop_if_empty().extend(p.split('/')); }
    if let Some(q) = rest.query() { /* append with '&' after endpoint query */ }
    let mut frag = Vec::new();
    for (k, v) in [("context_token", &r.context_token), ("feature_token", &r.feature_token),
                   ("access_token", &r.access_token), ("id_token", &r.id_token),
                   ("client_id", &r.channel_id)] {
        if !v.is_empty() { frag.push(format!("{k}={}", pct_encode(v))); }
    }
    if let Some(f) = rest.fragment() { frag.push(f.to_owned()); }
    u.set_fragment(Some(&frag.join("&")));
    Ok(u) // never log `u`
}
```

### 6.2 Dependencies to add or check (flags for the integrator)

| Dependency | Why | Status in workspace |
| --- | --- | --- |
| `gpui_ce_platform` 0.3.0 (package for `gpui_platform::application()`) | gpui-ce 0.3.0 has no platform backend of its own. The Linux backend (`gpui_ce_linux`, which contains `open_url`) comes through it ([gpui-ce README](https://docs.rs/crate/gpui-ce/0.3.0)) | **missing** (see [gpui-ce.md](./gpui-ce.md)) |
| `qrcode` 0.15 | QR login rendering (`line-gui`) | **missing** |
| `serde` / `serde_json` | Flex JSON, `pageinfo`, LIFF share bodies; serde derives for postcard IPC types | **missing** (also: `reqwest` has no `json` feature) |
| `url` | Link parsing / LIFF launch-URL building (`line-service`) | **missing** (re-exported by reqwest, but declare it explicitly) |
| `open` 5 / `ashpd` 0.14 | Opening URLs from `line-daemon` (non-GUI), only if notification actions open links | missing; optional |
| `gtk4` 0.11 + `webkit6` 0.6 | Post-MVP `line-webview` only. **Never a dependency of `line-gui`**, so the GUI never links GTK | not needed for MVP |
| `wry` / `gpui-webview` / `cef` | Not recommended (§3) | — |

### 6.3 NixOS / packaging notes

- MVP: no new system libraries for web content. Runtime requirements on the owner's
  wlroots-style setup (Hyprland/sway/niri, not GNOME/KDE):
  - A default browser for `x-scheme-handler/http(s)` (`mimeapps.list`, e.g. through
    home-manager `xdg.mimeApps`), or `$BROWSER`. This is what `xdg-open` uses on these
    compositors (§3.1).
  - If `xdg.portal.xdgOpenUsePortal = true`, or for gpui-ce's portal fallback: a portal setup
    that includes an **AppChooser** backend. Sketch **[UNVERIFIED as a tested config]**:

    ```nix
    xdg.portal = {
      enable = true;
      # Hyprland: xdg-desktop-portal-hyprland; sway: xdg-desktop-portal-wlr;
      # niri: xdg-desktop-portal-gnome. Plus gtk for AppChooser/OpenURI.
      extraPortals = [ pkgs.xdg-desktop-portal-hyprland pkgs.xdg-desktop-portal-gtk ];
      config.common.default = [ "hyprland" "gtk" ];
    };
    ```

    Hyprland and niri ship equivalent `portals.conf` defaults (§3.1). The NixOS options
    `programs.hyprland.enable` / `programs.sway.enable` / `programs.niri.enable` already add
    `xdg-desktop-portal-gtk` and route to it (checked at nixpkgs `c0b91c9` on 2026-12-11:
    [linux-platform.md §2.1](linux-platform.md#21-wlroots-style-compositors-owners-target-hyprland--sway--niri-on-nixos)),
    so the block above is only needed for a compositor installed without its NixOS module.
- Post-MVP helper: `buildInputs = [ gtk4 webkitgtk_6_0 glib-networking ]`.
  **[INFERENCE]** `glib-networking` is needed for TLS in libsoup. The helper must also be
  able to run `bwrap`; on NixOS it comes through WebKitGTK's runtime dependencies
  **[UNVERIFIED]**. Ship `line-webview` next to `line-gui` (line-linux looks beside the
  executable first, then `../lib/<app>/`).
- Desktop entry: optionally register `x-scheme-handler/line` later. The LINE URL scheme is
  unsupported on LINE for PC anyway, so this is low priority.

---

## 7. Open questions / risks

1. ~~Owner decision: is LIFF-in-client wanted?~~ **Resolved 2026-12-03:** not in the MVP.
   Every link opens in the system browser; the `line-webview` helper is post-MVP.
2. **Deferred (post-MVP):** where `line-webview` lives (`app/line-webview` crate vs. a
   feature-gated `[[bin]]`). It must be a separate binary either way, so the GUI never links
   GTK/WebKit.
3. **[UNVERIFIED]** The LIFF native-bridge contract (`window._liff`, action list, `liffEvent`
   payload) beyond `closeWindow`/`openWindow`. It needs capture from the current `@line/liff`
   SDK. The only Linux prior art (line-linux) is **no longer publicly accessible** (GitHub
   404 on 2026-12-03); DeepWiki is the remaining record.
4. **[UNVERIFIED]** The UA string that makes the LIFF SDK treat a page as the LIFF browser,
   and whether LINE validates it server-side.
5. **[UNVERIFIED]** Whether DESKTOPWIN/DESKTOPMAC/CHROMEOS sessions may call
   `issueLiffView` with a chat context, and what LINE for PC itself does with LIFF URLs
   (LIFF browser or external browser).
6. **[UNVERIFIED]** The meaning of the permission codes `P`/`CM`/`OC` and whether
   auto-consent is acceptable under LINE's terms. Show a native consent dialog regardless.
7. `WebAuthDetails` / `HUMAN_VERIFICATION_REQUIRED` handling is unknown. If LINE starts
   requiring web verification for desktop login, a browser (helper or system) becomes
   **MVP-critical**. Keep the hook.
8. WebKitGTK 6.0 **aborts the process** when `bwrap` cannot run (nanoui notes). The helper
   must detect this (exit within N seconds) and fall back to the system browser, as
   line-linux does.
9. gpui-ce gives the helper window no xdg-foreign parenting, so it is a free-floating
   top-level window on Wayland. On tiling compositors it is tiled unless the user adds a
   window rule. This is a UX risk only (post-MVP).
10. Version churn: gpui-webview released 7 versions in 6 weeks, the gpui-ce main API is ahead
    of the 0.3.0 release, and cef-rs follows Chromium monthly. Pin exact versions if Option C
    or Option O is ever chosen.
11. **wlroots portal gap:** without xdg-desktop-portal-gtk (or -gnome), there is no OpenURI
    portal. With `xdgOpenUsePortal = true`, or with no default browser set, links silently
    fail to open (gpui-ce only logs). Mitigated by 「リンクをコピー」 and by documenting the
    NixOS config in §6.3.

---

## 8. Sources

LINE-protocol code (pinned):

- evex-dev/linejs @ `d97c818` (MIT):
  - `base/service/liff/mod.ts`: LIFF RPC, consent, share API.
  - `client/features/liff.ts`: message shapes.
  - `resources/line/line.thrift`: LIFF, Auth/WebAuth, WebLogin and ContentType schema.
  - `base/login/mod.ts`: QR/PIN login with no web step.
  - `base/timeline/mod.ts`: VOOM/notes REST.
  - `base/service/channel/mod.ts`: WebLogin RPCs.
  - `packages/agent/*`: Agent I WebView URL, SSE, LINE AI.
  - `skills/linejs/SKILL.md`: Agent I and ForSecure constraints.
- DeachSword/CHRLINE @ `3ee3206` (BSD-3):
  - `services/LiffService.py`: `/LIFF1`, compact protocol.
  - `helpers.py`: sendLiff and consent.
  - `timelineBiz.py`: LIFF idToken use and the LIFF UA.
  - `timeline.py`: Albums/Keep REST.
  - `services/BuddyService.py`: rich menu RPC stub.
- DeachSword/CHRLINE-Thrift @ `49aed15` (Apache-2.0): `subs/Types.thrift` (AuthErrorCode and
  related enums).
- NiceDayZc/OkLine @ `2e34379` (MIT):
  - `okline/obs.py`, `okline/endpoints.py`: pageinfo, timeline.
  - `okline/hmac_signer.py`: ltsm via Node, no browser.
- beeper/line @ `6ea0619` (MIT):
  - `pkg/line/client.go`, `pkg/line/structs.go`: pageinfo.
  - `pkg/connector/handlers/{text,flex}.go`: link preview, Flex, HTML and unsupported-type
    handling.
  - `pkg/connector/consts.go`: content types.
  - `pkg/ltsm/wbc_generated.go`: transpiled wasm.
- novesce/line-linux @ `78b1b34e` (repository 404 on 2026-12-03), via DeepWiki pages
  [6](https://deepwiki.com/novesce/line-linux/6-liff-in-app-browser),
  [6.1](https://deepwiki.com/novesce/line-linux/6.1-browser-process-and-sandbox),
  [6.2](https://deepwiki.com/novesce/line-linux/6.2-liff-service-and-url-handling) and
  [3.4](https://deepwiki.com/novesce/line-linux/3.4-rich-content-rendering): LIFF helper
  process, launch URL, bridge, Flex/rich native rendering, SSRF-safe image fetch.

LINE documentation (read 2026-12-03):

- [LIFF overview](https://developers.line.biz/en/docs/liff/overview/): LIFF browser engines,
  sizes, action button.
- [Opening a LIFF app](https://developers.line.biz/en/docs/liff/opening-liff-app/): URL forms,
  redirects, `liff.state`.
- [LIFF browser vs LINE in-app browser](https://developers.line.biz/en/docs/liff/differences-between-liff-browser-and-line-in-app-browser/):
  feature matrix.
- [LIFF browser vs external browser](https://developers.line.biz/en/docs/liff/differences-between-liff-browser-and-external-browser/).
- [Tips 2026-08-06: execution environments](https://developers.line.biz/en/tips/2026/08/06/between-liff-browser-and-external-browser/):
  login and `sendMessages` limits.
- [LIFF API reference](https://developers.line.biz/en/reference/liff/): external-browser
  caveats.
- [LINE Login integration](https://developers.line.biz/en/docs/line-login/integrate-line-login/):
  no auto login on LINE for PC.
- [MINI App in external browser](https://developers.line.biz/en/docs/line-mini-app/develop/external-browser/).
- [Flex Message elements](https://developers.line.biz/en/docs/messaging-api/flex-message-elements/),
  [Actions](https://developers.line.biz/en/docs/messaging-api/actions/).
- [Rich menus overview](https://developers.line.biz/en/docs/messaging-api/rich-menus-overview/):
  unavailable on PC.
- [Using LINE URL scheme](https://developers.line.biz/en/docs/messaging-api/using-line-url-scheme/):
  unsupported on PC, `openExternalBrowser=1`.
- [LY Corp: LINE Pay JP termination](https://www.lycorp.co.jp/en/news/release/008632).
- [Qiita: liff.init fragment tokens (2021)](https://qiita.com/ppt_msdg_maas/items/869531a67f1e5fcac22b).

Toolkits and engines:

- gpui-ce 0.3.0 and gpui_ce_linux 0.3.0 crate sources (docs.rs), plus gpui-ce main @
  [`150633a`](https://github.com/gpui-ce/gpui-ce/tree/150633ad50feab986d737c6b097c4aa2f8978fd6):
  window handles, `SurfaceSource::Texture`, `gpu_context`, `WindowingModes`, `open_url` /
  portal, IME.
- longbridge/gpui-kit @ [`2092e1c`](https://github.com/longbridge/gpui-kit/tree/2092e1c24b8102203af92643f17c15a9798e2819)
  (`crates/webview`) and the [gpui-kit WebView guide](https://gpui-kit.com/docs/webview/);
  [crates.io gpui-webview](https://crates.io/crates/gpui-webview) 0.12.0: X11-only child
  view, GTK pump, gpui-kit backend dependency.
- tauri-apps/wry @ [`58793d6`](https://github.com/tauri-apps/wry/tree/58793d6e882a848145e34e2c5612950f4c9de6c6)
  (0.58.2): `build_as_child` X11-only, `build_gtk`, GTK loop requirement.
- [Cydonia: a browser inside a GPUI app](https://cydonia.sh/blog/a-browser-inside-a-gpui-app),
  bezel @ `3a4f243`: failed Linux embedding.
- [sheprd linux-browser-plan.md @ `3b9800f`](https://github.com/sheprd-labs/sheprd/blob/3b9800ff7cff98141f835fa57bd84b8ae579e156/docs/linux-browser-plan.md):
  phased Linux plan.
- tauri-apps/cef-rs @ [`3210792`](https://github.com/tauri-apps/cef-rs/tree/32107920c9e9a4ffcd30a8a9bd7243f40d875122)
  (`cef` 158.0.0+158.0.6): OSR DMA-BUF → wgpu import, Nix notes, wgpu 30.
- [Servo crate docs](https://doc.servo.org/servo/), [crates.io servo](https://crates.io/crates/servo)
  0.8.0: offscreen embedding API.
- [DioxusLabs/blitz](https://github.com/DioxusLabs/blitz) (0.3.0-beta.6): no-JS HTML/CSS
  engine.
- [kumo](https://git.sr.ht/~undeadleech/kumo) / `wpe-webkit` 2.54.3: Rust WPE bindings, fork
  requirement.
- [WebKit WebKitWebContext.cpp](https://github.com/WebKit/WebKit/blob/71208076dbfd6935ce01a2d2dec9b1249df146fe/Source/WebKit/UIProcess/API/glib/WebKitWebContext.cpp),
  [WebKit bug 220117](https://bugs.webkit.org/show_bug.cgi?id=220117),
  [nanoui linux-pages.md](https://github.com/justrach/nanoui/blob/af7f6ff5b27add0b065ef26740bfd00d2c2e3d12/docs/linux-pages.md):
  WebKitGTK 6.0 always-on bubblewrap sandbox and its failure mode.
- nixpkgs @ `9dd3c8f` (`webkitgtk_6_0` 2.54.3, `webkitgtk_4_1` override, `cef-binary`
  151.3.16, no `wpewebkit`; `nixos/modules/config/xdg/portal.nix` `xdgOpenUsePortal`;
  `pkgs/by-name/xd/xdg-utils/package.nix` portal patch). Closure sizes measured with
  `nix path-info -S --store https://cache.nixos.org` on 2026-12-03.

Desktop integration on wlroots-style compositors (added 2026-12-03):

- [flatpak/xdg-desktop-portal @ `61d620f`](https://github.com/flatpak/xdg-desktop-portal/blob/61d620f0728a8d77ae241d4c3c33213f1340b692/desktop-portal/open-uri.c#L1148-L1171):
  OpenURI is exported only when an AppChooser backend exists.
- [xdg-desktop-portal-wlr @ `8388b8a`](https://github.com/emersion/xdg-desktop-portal-wlr/blob/8388b8a6214470462146840e92909aff5983eeac/wlr.portal),
  [xdg-desktop-portal-hyprland @ `2dc24a6`](https://github.com/hyprwm/xdg-desktop-portal-hyprland/blob/2dc24a656d87d2ca3ec76bea96b8b2efe56f086b/hyprland.portal),
  [xdg-desktop-portal-gtk @ `5409af7`](https://github.com/flatpak/xdg-desktop-portal-gtk/blob/5409af76b4514e187bd2f29033fa0fadad54a5de/data/gtk.portal.in):
  the interfaces each backend implements.
- [Hyprland @ `289e195`](https://github.com/hyprwm/Hyprland/tree/289e195da8428929037bb4de75e394ff3b2d7a4e)
  (`assets/hyprland-portals.conf`, xdg-activation in `ProtocolManager.cpp`),
  [niri @ `0e0d706`](https://github.com/YaLTeR/niri/tree/0e0d706c3bb7efec978ae4d16190a1c85755dbea)
  (`resources/niri-portals.conf`, `src/handlers/mod.rs`),
  [sway @ `90ee352`](https://github.com/swaywm/sway/blob/90ee352e5dc486269a4c60058ee3a562f7ecb01b/sway/server.c#L614):
  portal defaults and xdg-activation support.
- [xdg-utils @ `e6236d6`](https://gitlab.freedesktop.org/xdg/xdg-utils/-/tree/e6236d667c4fdbb5f86bb13feea2193e399448b9/scripts)
  (`xdg-open.in`, `xdg-utils-common.in`): desktop detection and the generic open path.
- [Byron/open-rs @ `d203d51`](https://github.com/Byron/open-rs/blob/d203d51daaea7852760415c6b6869c8631e80394/src/unix.rs#L57-L94):
  the launcher order gpui-ce tries.
- crates.io API (2026-12-03): versions and dates of `gpui-ce`, `gpui_ce_platform`,
  `gpui_ce_linux`, `gpui_ce_wgpu`, `gpui-webview`, `gpui-kit`, `wry`, `tao`, `gtk`, `gtk4`,
  `webkit6`, `webkit2gtk`, `cef`, `servo`, `blitz`, `wpe-webkit`, `ashpd`, `open`, `qrcode`.
