# Prior art: LINE client implementations, write-ups and papers

This page lists every public LINE messenger client implementation, protocol
write-up, official document and security paper we found that is useful to
`line4linux-rs`. For each one it says which files to read for which topic,
with permalinks pinned to the commits we checked. Start with the quick table in §1.
§2 has one entry per project, §3 the official documents and academic papers,
§4 the Terms of Use and ban-risk evidence, §5 how this maps onto our crates.

> **Status / confidence** (observed 2026-12-03)
>
> - Repository metadata (license, last push, stars) comes from the GitHub REST
>   API, crates.io, PyPI and npm on 2026-12-03. "Last activity" is the last
>   push or commit date reported there.
> - We read the code of the six reference clones listed in
>   [sources.md](./sources.md) at their pinned SHAs. We also cloned
>   `softnetics/line-rs` at `884203cb747193d83b476460a7a3a5e611f197bb`.
>   For every other project we read only the README, API metadata or
>   docs pages. Those entries are marked as README-level knowledge.
> - LINE moves fast. Two events in the last two weeks change the picture
>   (see §4.1). **The Chrome extension ("Chrome gateway surface") will be shut
>   down on 2027-01-26**, and **LINE's legacy LEGY encrypted gateway
>   `gf.line.naver.jp/enc` has failed intermittently since 2026-11-18**.
> - Version facts that matter: linejs 3.6.13 (npm, 2026-11-30); OkLine 2.9.2
>   in git (PyPI has 2.7.0); LINE Chrome extension 3.7.2; linejs/line-rs
>   default emulated app versions are DESKTOPWIN 9.7.0.3556, DESKTOPMAC
>   26.2.0 (linejs) / 26.5.0 (line-rs), ANDROID 26.6.2 and IOS/IOSIPAD 26.7.2.

Surface names used throughout (same as the rest of the
[prepare docs](./README.md)):

| Name | Device type | Wire format | Host | Detailed doc |
|---|---|---|---|---|
| **Native Thrift surface** | DESKTOPWIN, DESKTOPMAC, IOSIPAD, ANDROIDSECONDARY, … | Thrift binary / compact / TMoreCompact over HTTPS (+ LEGY HTTP/2 push) | `legy.line-apps.com`, `legy-jp…`, `gf.line.naver.jp/enc` (legacy) | [line-protocol.md](./line-protocol.md) |
| **Chrome gateway surface** | CHROMEOS (extension 3.7.2) | JSON arrays of Thrift args over HTTPS, mandatory `X-Hmac` from `ltsm.wasm`, SSE receive | `line-chrome-gw.line-apps.com` | [chrome-gateway.md](./chrome-gateway.md) |
| Puppeteer / extension-driving | CHROMEOS (real extension) | DOM scraping of the real extension in headless Chrome | n/a | §2.5 |
| Official app under Wine | DESKTOPWIN (real app) | n/a (runs LINE's own binary) | n/a | §2.7, [linux-platform.md](./linux-platform.md) |

---

## 1. Quick table: read X for topic Y

Permalink bases used below (pinned SHAs):

- `LJ` = <https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c>
- `LR` = <https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb>
- `CH` = <https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d>
- `CT` = <https://github.com/DeachSword/CHRLINE-Thrift/blob/49aed159e08d8db368add63fddc6c63562187068>
- `OK` = <https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca>
- `BL` = <https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7>
- `MA` = <https://github.com/2manslkh/line-api/blob/1fd87589a1dcff179ca4944e97d3d9e20eccfb3f> (no license: read and cite only)
- `VY` = <https://github.com/nezumi0627/vyline/blob/8b6b27e81b08609c8c6aa25b53f14e1188e8e921>

Links in the table are written out in full so they work when copied.

| Topic | Native Thrift surface (primary) | Chrome gateway surface (secondary) |
|---|---|---|
| Device types, `x-line-application`, default app versions | [linejs `devices.ts` L1-L81](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/core/utils/devices.ts#L1-L81); [line-rs `device.rs` L9-L68](https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/src/device.rs#L9-L68); historical list [CHRLINE `config.py` L117-L230](https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/config.py#L117-L230) | [OkLine `transport.py` L77-L101](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/transport.py#L77-L101); [beeper `client.go` L26-L36](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/line/client.go#L26-L36) |
| Common request headers (`x-lal`, `x-lpv`, `x-lhm`, `x-line-access`) | [linejs `request/mod.ts` L268-L298](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/request/mod.ts#L268-L298); `x-ls` / `x-lc` semantics: [CHRLINE `X-LS.md`](https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/X-LS.md) | [clins1994 gist L24-L49](https://gist.github.com/clins1994/d7af75d96695d21db31532631fe5aa59/23885239baa25ea82475d51ba7f00d313d677175) |
| Coexisting with the official desktop app (session slots) | [Vyline `dual-login-desktop.md` L5-L24](https://github.com/nezumi0627/vyline/blob/8b6b27e81b08609c8c6aa25b53f14e1188e8e921/docs/analysis/dual-login-desktop.md#L5-L24) | [beeper README L24-L32](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/README.md#L24-L32) (one Chrome session only) |
| Service → endpoint path map | [linejs `scripts/services/endpoints.json`](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/scripts/services/endpoints.json); older map [CHRLINE `config.py` L69-L109](https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/config.py#L69-L109) | [OkLine `endpoints.py` L22-L177](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/endpoints.py#L22-L177); [OkLine `docs/ENDPOINTS.md`](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/docs/ENDPOINTS.md) |
| Thrift IDL (structs, enums, services) | [linejs `resources/line/line.thrift`](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/line.thrift) (17,173 lines); [CHRLINE-Thrift `subs/`](https://github.com/DeachSword/CHRLINE-Thrift/tree/49aed159e08d8db368add63fddc6c63562187068/subs); line-rs extended IDL [`resources/line.thrift`](https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/resources/line.thrift) | same struct names, but JSON with camelCase field names: [OkLine `docs/architecture.md`](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/docs/architecture.md) |
| Thrift binary/compact codec | [line-rs `thrift/wire.rs` L139-L480](https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/src/thrift/wire.rs#L139-L480); [CHRLINE `thrift.py` L17-L581](https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/thrift.py#L17-L581) | n/a (JSON) |
| TMoreCompact (LINE-custom Thrift) | [linejs `tmc.ts` L22-L449](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/thrift/readwrite/tmc.ts#L22-L449); [line-rs `push/tmc.rs` L46-L270](https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/src/push/tmc.rs#L46-L270); background [CHRLINE `TMoreCompact.md`](https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/TMoreCompact.md) | n/a |
| LEGY encrypted transport (`/enc`, legacy) | [linejs `request/legy.ts` L17-L150](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/request/legy.ts#L17-L150); outage report [linejs#280](https://github.com/evex-dev/linejs/issues/280) | n/a |
| QR login (secondary device) + E2EE key-chain hand-off | [linejs `login/mod.ts` L196-L319](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/login/mod.ts#L196-L319) and [L833-L947](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/login/mod.ts#L833-L947); [line-rs `login/mod.rs` L190-L520](https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/src/login/mod.rs#L190-L520); older [CHRLINE `api.py` L295-L548](https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/api.py#L295-L548) | [beeper `qr.go` L27-L251](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/line/qr.go#L27-L251); [OkLine `auth.py` L822-L1000](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/auth.py#L822-L1000); state machine [2manslkh `SKILL.md` L79-L87](https://github.com/2manslkh/line-api/blob/1fd87589a1dcff179ca4944e97d3d9e20eccfb3f/SKILL.md#L79-L87) |
| E-mail / password login (+ PIN, LSON vs LSOFF) | [linejs `login/mod.ts` L320-L608](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/login/mod.ts#L320-L608); [CHRLINE `api.py` L162-L294](https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/api.py#L162-L294) | [beeper `LETTER_SEALING.md` L36-L54](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/readme/LETTER_SEALING.md#L36-L54); [beeper `client.go` L108-L401](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/line/client.go#L108-L401); captured flow: [clins1994 gist](https://gist.github.com/clins1994/d7af75d96695d21db31532631fe5aa59/23885239baa25ea82475d51ba7f00d313d677175) |
| Token refresh (v3 tokens) | [line-rs `request/mod.rs` L508-L640](https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/src/request/mod.rs#L508-L640) (`/EXT/auth/tokenrefresh/v1`) | [OkLine `auth.py` L1000-L1100](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/auth.py#L1000-L1100); [beeper `client.go` L611-L655](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/line/client.go#L611-L655) |
| Receive: push (LEGY HTTP/2 full duplex) | [linejs `push/connManager.ts` L155-L574](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/push/connManager.ts#L155-L574) + [`push/conn.ts` L109-L296](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/push/conn.ts#L109-L296); [line-rs `push/manager.rs`](https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/src/push/manager.rs) + [`push/conn.rs` L22-L250](https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/src/push/conn.rs#L22-L250); origin [CHRLINE `dyher/connManager.py`](https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/dyher/connManager.py#L9-L382) | SSE: [OkLine `operations.py` L199-L570](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/operations.py#L199-L570); [beeper `sse.go` L58-L169](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/line/sse.go#L58-L169) |
| Receive: polling (`sync` / `fetchOps` / Square `fetchMyEvents`) | [linejs `polling/mod.ts` L19-L229](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/polling/mod.ts#L19-L229); `sync` RPC [linejs `service/talk/mod.ts` L42-L91](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/service/talk/mod.ts#L42-L91) | long-poll `LF1`/`JQ`: [OkLine `operations.py` L535-L570](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/operations.py#L535-L570) |
| Send text / reply / mention | [linejs `service/talk/mod.ts` L92-L313](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/service/talk/mod.ts#L92-L313) | [beeper `send_message.go`](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/connector/send_message.go) |
| Read receipts (`sendChatChecked`, `getMessageReadRange`) | [linejs `talk.ts` L128-L136](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/client/features/message/talk.ts#L128-L136); [linejs `service/talk/mod.ts` L314-L325, L936](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/service/talk/mod.ts#L314-L325) | [beeper `read_state.go` L17-L164](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/connector/read_state.go#L17-L164) |
| History / backfill (`getMessageBoxes`, `getPreviousMessagesV2WithRequest`) | [linejs `service/talk/mod.ts` L496, L1580-L1620](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/service/talk/mod.ts#L1580-L1620) | [beeper `sync.go` L667-L933](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/connector/sync.go#L667-L933) (backfill with real-world edge cases) |
| E2EE (Letter Sealing) 1:1 + group, V1/V2 | [linejs `e2ee/mod.ts` L224-L430, L639-L1194](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/mod.ts#L639-L1194); [line-rs `e2ee/crypto.rs`](https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/src/e2ee/crypto.rs) + [`e2ee/message.rs`](https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/src/e2ee/message.rs); older [CHRLINE `e2ee.py`](https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/e2ee.py#L19-L408) | [OkLine `e2ee.py` L82-L753](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/e2ee.py#L82-L753) (WASM-backed); [beeper `e2ee/manager.go`](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/e2ee/manager.go); mixed LSON/LSOFF behaviour: [beeper `LETTER_SEALING.md` L17-L72](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/readme/LETTER_SEALING.md#L17-L72) |
| E2EE media (keyMaterial, HKDF, AES-CTR, chunk HMAC) | [linejs `obs/mod.ts` L330-L494](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/obs/mod.ts#L330-L494); [line-rs `e2ee/crypto.rs` L326-L390](https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/src/e2ee/crypto.rs#L326-L390) | [OkLine `e2ee_crypto.py` L218-L289](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/e2ee_crypto.py#L218-L289); [beeper `media.go` L263-L560](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/connector/media.go#L263-L560) |
| Media upload/download (OBS) | [linejs `obs/mod.ts` L49-L330](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/obs/mod.ts#L49-L330); [line-rs `src/obs/`](https://github.com/softnetics/line-rs/tree/884203cb747193d83b476460a7a3a5e611f197bb/src/obs); [CHRLINE `object.py` L197-L360](https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/object.py#L197-L360) | [beeper `client.go` L656-L1146](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/line/client.go#L656-L1146); [OkLine `obs.py` L107-L464](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/obs.py#L107-L464) |
| Stickers / emoji URLs | [linejs `talk.ts` L174-L210](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/client/features/message/talk.ts#L174-L210) | [beeper `stickers.go` L9-L76](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/line/stickers.go#L9-L76); [beeper `handlers/sticker.go`](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/connector/handlers/sticker.go) |
| LIFF in-app browser, Flex message rendering | [linejs `client/features/liff.ts`](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/client/features/liff.ts); LIFF service `/LIFF1` `issueLiffView` | n/a. Native-client design (separate WPE WebKit helper, native Flex layout): [DeepWiki novesce/line-linux §6](https://deepwiki.com/novesce/line-linux/6-liff-in-app-browser), [§3.4](https://deepwiki.com/novesce/line-linux/3.4-rich-content-rendering) (repo now 404, see §2.6) |
| Square / OpenChat | [linejs `service/square/mod.ts` L40-L160](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/service/square/mod.ts#L40-L160) | not supported by the Chrome extension [UNVERIFIED] |
| Calls (VoIP) | [linejs `client/features/call/`](https://github.com/evex-dev/linejs/tree/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/client/features/call) (PLANET, SRTP, Opus) | call *notifications* only: [beeper `handlers/call.go`](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/connector/handlers/call.go) |
| `X-Hmac` signing (`ltsm.wasm`) | n/a | [OkLine `hmac_signer.py` L38-L336](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/hmac_signer.py#L38-L336); [beeper `ltsm/runtime.go` L103-L200](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/ltsm/runtime.go#L103-L200); [beeper `client.go` L533-L574](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/line/client.go#L533-L574) |
| Error codes / retry policy | [line-rs README "Errors"](https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/README.md#L127-L165) | [OkLine `transport.py` L97-L104](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/transport.py#L97-L104); [OkLine FAQ L197-L225](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/docs/faq.md#L197-L225) |
| Keeping the IDL / endpoints current | [linejs `scripts/apk/README.md`](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/scripts/apk/README.md) | [OkLine `scripts/check_extension_update.py` L1-L58](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/scripts/check_extension_update.py#L1-L58) |
| Capturing real traffic | n/a (TLS pinning on mobile, see LINE-Break §3.3) | [beeper `scripts/`](https://github.com/beeper/line/tree/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/scripts) |
| Rust reference architecture | [line-rs README L61-L258](https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/README.md#L61-L258) | n/a |
| Desktop-client product decisions (local DB, cache, keychain) | [LAAB README](https://github.com/softnetics/laab/blob/99545804b665f414db5b4fc8d4b56b163b5b81ef/README.md) (Rust/Tauri on line-rs); [Line-GTK README](https://github.com/MidnightTale/Line-GTK/blob/4b85a0d75ca83338aa8022539a71b807f7eaf4db/README.md) (Rust/GTK4 + linejs sidecar) | n/a |
| Cryptographic spec of Letter Sealing | [Whitepaper v2.2](https://www.lycorp.co.jp/en/privacy-security/line-encryption-whitepaper-ver2.2.pdf) | same |
| Known E2EE weaknesses | [LINE-Break (ePrint 2026/2649)](https://eprint.iacr.org/2026/2649), [Drawing the LINE (arXiv 2602.18370)](https://arxiv.org/abs/2602.18370), [Isobe-Minematsu (ePrint 2018/668)](https://eprint.iacr.org/2018/668) | same |

**Recommended reading order for an agent starting on `line4linux-rs`:**
(1) line-rs README (Rust shape of everything), (2) linejs `login/mod.ts` and
`e2ee/mod.ts`, (3) linejs `push/*`, (4) Whitepaper v2.2, (5) beeper
`LETTER_SEALING.md` + `sync.go` for real-world edge cases, (6) §4 of this page.

---

## 2. Detailed entries

Field legend: **Surface**, **Implements** (login types / E2EE / media / push /
Square / calls), **Status** and **Read**.

### 2.1 Native Thrift libraries (current)

#### evex-dev/linejs (+ CHRLINE-Patch lineage)

| Field | Value |
|---|---|
| URL | <https://github.com/evex-dev/linejs> · docs <https://linejs.evex.land> · npm `@evex-dev/linejs`, JSR `@evex/linejs` |
| Language / license | TypeScript (Node 22.18+/24.11+, Bun, Deno) / **MIT** ([LICENSE](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/LICENSE)) |
| Last activity | push 2026-12-01 (pinned commit `d97c818`, 2026-12-02 JST); npm 3.6.13 published 2026-11-30 |
| Surface | **Native Thrift surface**. CHROMEOS is commented out in the device list ([devices.ts L4, L39-L45](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/core/utils/devices.ts#L1-L45)) |
| Login | QR (SQR v1 `requestSQR`, "ForSecure" v2 `requestSQR2`), e-mail+password with PIN (v1 `loginZ`, v3 `loginV2`), auth token; E2EE key chain received at login ([login/mod.ts](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/login/mod.ts#L170-L947)) |
| E2EE | Letter Sealing V1+V2, 1:1 + group, text/location/data, group key registration, E2EE media ([e2ee/mod.ts](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/mod.ts)) |
| Media | OBS upload/download, plain and E2EE ([obs/mod.ts](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/obs/mod.ts)) |
| Push / receive | LEGY HTTP/2 push (`push/`), polling (`polling/`), Square events |
| Square / OpenChat | Yes (`service/square`, `client/features/square`) |
| Calls | Yes: 1:1 audio, PLANET/Cassini transport, SRTP, Opus, ICE/STUN ([call/](https://github.com/evex-dev/linejs/tree/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/client/features/call)) |
| Other | ~40 Thrift services, CLI + MCP server (`packages/cli`), timeline/VOOM, LIFF, AI agent package |
| Status | **Most active and complete open implementation.** Used as the backend by Line-GTK and Liney (and by Vyline before it switched to its own protocol package). |
| Lineage | README credits [DeachSword/CHRLINE](https://github.com/DeachSword/CHRLINE), [CHRLINE-Thrift](https://github.com/DeachSword/CHRLINE-Thrift) and [WEDeach/CHRLINE-Patch](https://github.com/WEDeach/CHRLINE-Patch) ([README L124-L130](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/README.md#L124-L130)). The repo still ships `resources/line/chrline.thrift` next to `line.thrift`. |

Read for:

- **Device + headers:** `devices.ts` L1-L81 (defaults DESKTOPWIN
  `9.7.0.3556`/`WINDOWS`/`10.0.0-NT-x64`, IOSIPAD `26.7.2`/`iOS`/`18.0`, …);
  `request/mod.ts` L268-L298 (`x-line-application`, `x-lal: ja_JP`,
  `x-lpv: 1`, `x-lhm`, `x-line-access`, `content-type: application/x-thrift`).
  The default host is `legy.line-apps.com` ([core/mod.ts L180](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/core/mod.ts#L180)).
- **Next access token:** the `x-line-next-access` response header
  ([request/mod.ts L157-L180](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/request/mod.ts#L157-L180)).
- **Legacy LEGY encryption:** `legy.ts` L17-L150 (endpoint
  `https://gf.line.naver.jp/enc`, `x-le: 7`, `x-lap: 5`, RSA-OAEP key wrap,
  AES-128-CBC, xxHash32-based MAC). See [linejs#280](https://github.com/evex-dev/linejs/issues/280)
  for the November 2026 outage.
- **Login:** `login/mod.ts` L196-L319 (QR), L320-L608 (password), L833-L948
  (`createQrCodeForSecure`, `confirmE2EELogin`).
- **E2EE:** `e2ee/mod.ts` L224-L430 (key lookup, group key registration),
  L495-L610 (key chain decryption), L639-L814 (encrypt), L815-L1194 (decrypt),
  L1195-L1300 (SQR secret, key-pair registration).
- **Push:** `push/connManager.ts` (sign-on requests, service types 3/5/8/…,
  ping handling) and `push/conn.ts` (frame parser); Node needs
  [`example/node/allow_h2_for_push.ts`](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/example/node/allow_h2_for_push.ts).
- **Messaging RPCs:** `service/talk/mod.ts`: `sync` L42, `sendMessage` L92,
  `sendChatChecked` L314, `unsendMessage` L326, `getMessageBoxes` L496,
  `getE2EEPublicKeys` L717, `getLastE2EEGroupSharedKey` L763,
  `negotiateE2EEPublicKey` L787, `react` L808, `getMessageReadRange` L936,
  `getPreviousMessagesV2WithRequest` L1580, `getRecentMessagesV2` L1600.
- **Docs:** [`docs/docs/auth.md`](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/docs/docs/auth.md)
  (login + ban warning L60, "do not loop password logins" L117).

#### softnetics/line-rs (Rust port of linejs)

| Field | Value |
|---|---|
| URL | <https://github.com/softnetics/line-rs> (not on crates.io; git dependency) |
| Language / license | Rust (edition 2024, MSRV 1.88) / **MIT** |
| Last activity | push 2026-11-23 (cloned at `884203cb747193d83b476460a7a3a5e611f197bb`); created 2026-10-30 |
| Surface | **Native Thrift surface** (DESKTOPWIN, DESKTOPMAC, ANDROID, ANDROIDSECONDARY, IOS, IOSIPAD, WATCHOS, WEAROS) |
| Login | QR (SQR v1 + ForSecure v2), e-mail/password (`loginZ`, `loginV2`), **phone number + password**, auth token; checks the key chain against `hashKeyChain` ([README L107-L126](https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/README.md#L107-L126)) |
| E2EE | Letter Sealing text/location/data, E2EE media v2 with HMAC over 128 KiB chunks, retry with the same `reqSeq` on `E2EE_*` errors ([README L166-L233](https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/README.md#L166-L233)) |
| Media / push | OBS plain + E2EE; LEGY HTTP/2 push using the `h2` crate with `tokio-rustls`; polling fallback; failover to the `legy-backup` host |
| Square / calls | Square yes; **VoIP not ported** ([README L251-L258](https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/README.md#L251-L258)) |
| Notable | Dynamic Thrift (IDL parsed at runtime), byte-identical to linejs (golden vectors), storage format compatible with linejs, typed `ErrorCode` + `is_auth_dead()` / `is_rate_limited()` helpers. It also adds methods reverse engineered from LINE for macOS 26.5 (`editMessage`, pins, `logoutV2`, …) that the README marks as **not yet checked against the live server**. |
| Deps (relevant to us) | `reqwest 0.13` with **rustls** and `http2`, `h2 0.4`, `tokio-rustls` (ring), `x25519-dalek`, `aes-gcm`, `aes-gcm-siv`, `rsa`, `hkdf`, `hmac` ([Cargo.toml](https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/Cargo.toml)) |
| Status | Active, but young (one month old). Backend of LAAB (§2.6). **This is the closest prior art to our stack.** Owner decision 2026-12-03: **reference only**. We write our own crates and may copy small pieces with MIT attribution (§6 Q3). |

Read for: [`src/device.rs`](https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/src/device.rs#L9-L68)
(default versions; DESKTOPMAC 26.5.0 is "derived from static RE … unverified"),
[`src/request/mod.rs`](https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/src/request/mod.rs#L103-L130)
(headers), [`src/request/legy.rs` L18-L25](https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/src/request/legy.rs#L18-L25)
(legacy `/enc` constants, kept behind `LegyMode::Always` because "LINE no longer serves it"),
`src/push/{conn,manager,tmc,frame}.rs`, `src/e2ee/*`, `src/obs/*`, `src/thrift/{wire,schema,value}.rs`,
and [`tests/LIVE_TESTING.md`](https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/tests/LIVE_TESTING.md)
(the list of unverified guesses).

#### line-rust (crates.io) by ryyr.net

| Field | Value |
|---|---|
| URL | <https://crates.io/crates/line-rust> · source <https://tangled.org/ryyr.net/line-rust> (Tangled, not GitHub) |
| Language / license | Rust / **MIT** (+ NOTICE crediting linejs) |
| Last activity | 0.1.0 published 2026-11-25; 3 commits |
| Surface | Native Thrift surface |
| Implements (per README, unverified by us) | QR v2/v3, e-mail/password (`/LF1` E2EE + `confirmE2EELogin`, `/Q`), E2EE V1/V2, "E2EE Next" media, LEGY `/enc`, HTTP/2 push, PLANET/SRTP VoIP, CLI, MCP server; `xtask apk-sync` ported from linejs; 2,522 generated structs and 38 services |
| Status | Brand-new single-author rewrite. **README-level knowledge only; we did not read the code.** |

#### DeachSword/CHRLINE

| Field | Value |
|---|---|
| URL | <https://github.com/DeachSword/CHRLINE> · PyPI `CHRLINE` |
| Language / license | Python / **BSD-3-Clause** |
| Last activity | **Archived**; last push 2023-11-12 (pinned commit `3ee3206`, 2023-09-25). Repo `__version__` is 2.5.24; PyPI latest is 2.5.14 (2023-04-24) |
| Surface | Mostly **native Thrift** (hand-built "DummyProtocol" requests). It also has a "CHROMEOS" device profile that sends Thrift to LEGY hosts (`APP_TYPE = "CHROMEOS"`, `APP_VER 3.0.3`), which is *not* today's JSON Chrome gateway ([config.py L120-L150](https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/config.py#L120-L150)) |
| Login | E2EE SQR (QR) v1/v2/v3, e-mail (E2EE + legacy), `loginZ`, `loginV2`, password-less ([api.py](https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/api.py#L126-L655)) |
| E2EE | V1/V2 text + location ([e2ee.py](https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/e2ee.py#L19-L408)) |
| Media / push | OBS ([object.py](https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/object.py)); LEGY HTTP/2 push ("dyher") ([dyher/connManager.py](https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/dyher/connManager.py#L9-L382)); `fetchOps` polling ([poll.py](https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/poll.py)) |
| Square / calls | Square yes (SquareService, LiveTalk); calls: service stubs only |
| Status | Historical but foundational. linejs and line-rs push code descends from it. Old host names (`*.line.naver.jp`) and versions (DESKTOPWIN 7.16.1) are stale. |

Read for: protocol *explanations* that the newer projects don't write down.
[`TMoreCompact.md`](https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/TMoreCompact.md)
(why LINE invented it; used on `/P5`, `/C5`),
[`X-LS.md`](https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/X-LS.md)
(`x-ls` session header; with `x-lpv: 1` the HTTP status is always 200 and the real status is in `x-lc`),
[`DummyProtocol.md`](https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/DummyProtocol.md)
(how `(name, ttype, fid)` are read from decompiled code), and
[`config.py` L69-L109](https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/config.py#L69-L109)
(endpoint path catalogue, e.g. `/S3`, `/S4`, `/SQ1`, `/RS3`, `/ACCT/authfactor/eap/v1`, `/EKBS4`, `/LF1`, `/Q`).

#### WEDeach/CHRLINE-Patch

| Field | Value |
|---|---|
| URL | <https://github.com/WEDeach/CHRLINE-Patch> (fork of CHRLINE) |
| Language / license | Python / **BSD-3-Clause** |
| Last activity | last commit 2026-02-26 (`d1bc687`); GitHub `pushed_at` 2026-05-16 |
| Surface | Native Thrift ("Self-host api gateway client") |
| Status | The CHRLINE author's continuation after CHRLINE stopped updating on 2023-09-19 (archived 2023-11-20). Since v2.6.0 **all LINE domains were removed** from the code. The README warns that any third-party API carries a **ban risk**, and says `config.py` will no longer get app-version updates ([README](https://github.com/WEDeach/CHRLINE-Patch/blob/d1bc687374218b69b6314bc02ec6b071658dba63/README.md)). Cited by linejs as a reference. |

#### DeachSword/CHRLINE-Thrift

| Field | Value |
|---|---|
| URL | <https://github.com/DeachSword/CHRLINE-Thrift> |
| Language / license | Thrift IDL / **Apache-2.0** |
| Last activity | 2026-05-18 (pinned `49aed15`: "Add new fields and enum values for TalkService") |
| Surface | Native Thrift (IDL only) |
| Content | `subs/TalkService/{TalkService,ttypes}.thrift` (89 + 744 lines), `subs/SquareService/ttypes.thrift` (1,037), `subs/Types.thrift` (1,194), `subs/Exceptions.thrift` (169), plus Calendar, Shop, Relation, SecondaryQrCodeLogin, DeviceAttestation, E2EEKeyBackup, LiveTalk, … |
| Status | Maintained occasionally. It is a cleaner per-service split than linejs's single 17k-line file. **Apache-2.0 is compatible with AGPL-3** (one-way), so its IDL files are the easiest to copy in with attribution (§5). The repo itself stays a pinned link + clone command in [sources.md](./sources.md), not vendored. |

#### fadhiilrachman/line-py (LINEPY) and derivatives

| Field | Value |
|---|---|
| URL | <https://github.com/fadhiilrachman/line-py> · PyPI `linepy` |
| Language / license | Python / **BSD-3-Clause** |
| Last activity | last push 2021-04-30; PyPI 3.0.8 **2018-01-15** |
| Surface | Native Thrift ("akad" generated Thrift bindings, pre-Letter-Sealing-v2) |
| Implements | e-mail/password and QR login (both now broken per [OkLine comparison](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/docs/comparison.md)), `fetchOps` polling, timeline, no E2EE (sending to sealed chats fails with TalkException code 82) |
| Status | **Abandoned.** Many forks keep the "selfbot" ecosystem alive: e.g. [crash-override404/linepy-modified](https://github.com/crash-override404/linepy-modified) (BSD-3, last push 2021-04-02) and [LRTT/linepy](https://github.com/LRTT/linepy). Historical interest only. |

#### chanios/node-linejs (historical, unrelated to evex linejs)

<https://github.com/chanios/node-linejs>: JavaScript, **no SPDX license**
(README mentions CC BY-NC 3.0), last push 2024-09-19. Thrift selfbot library.
Do not copy; mentioned only to avoid confusion with evex-dev/linejs.

### 2.2 Chrome gateway surface libraries

All of these emulate the LINE Chrome extension
(`chrome-extension://ophjlpahpchlmihnnnihgmmeilfjmjjc`, version 3.7.2). **LINE
will shut that client down on 2027-01-26** (§4.1). After that date these
projects will stop working unless LINE keeps the gateway up for other clients
[UNVERIFIED].

#### NiceDayZc/OkLine

| Field | Value |
|---|---|
| URL | <https://github.com/NiceDayZc/OkLine> · docs <https://nicedayzc.github.io/OkLine> · PyPI `okline` |
| Language / license | Python (+ Node.js subprocess for WASM) / **MIT** (LICENSE file; GitHub shows NOASSERTION) |
| Last activity | push 2026-09-13; git version 2.9.2 ("Verified against LINE Chrome extension 3.7.2 — September 2026", [README L10](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/README.md#L10)); PyPI latest 2.7.0 (2026-06-23) |
| Surface | **Chrome gateway surface** (`CHROMEOS\t3.7.2\tChrome_OS\t`) |
| Login | QR (`createSession` → `createQrCode` → `checkQrCodeVerified` → `verifyCertificate` → PIN → `qrCodeLoginV2`), e-mail "ladder" (E2EE `LF1` and plain `JQ` confirmation) ([auth.py](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/auth.py)) |
| E2EE | Send + decrypt, 1:1 + group, V1/V2, HMAC-verified media. Crypto runs **inside LINE's `ltsm.wasm`** through a Node bridge; only the framing is pure Python ([e2ee_crypto.py](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/e2ee_crypto.py)) |
| Receive | SSE `GET /api/operation/receive` + long-poll `LF1`/`JQ` ([operations.py](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/operations.py#L199-L570)) |
| Media | OBS + gateway `/api/obs/*` ([obs.py](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/obs.py)) |
| Square / calls | No / no |
| Status | Active, well documented, 700+ offline tests. **Redistributes LINE's `ltsm.wasm` + `ltsmSandbox.js`** in `okline/ltsm/`. We must not copy those (project rule). |

Read for: [`docs/architecture.md`](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/docs/architecture.md)
(best one-page description of the gateway: `POST /api/talk/thrift/<Ns>/<Service>/<method>`,
JSON positional args, `{"message":"OK","data":…}` envelope, `X-Hmac`
formula, error `REQUEST_INVALID_HMAC` 10005),
[`docs/ENDPOINTS.md`](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/docs/ENDPOINTS.md)
(77 endpoints with arguments), `endpoints.py`, `transport.py` (error codes
10006 must-upgrade, 10051 response error, 10201/10202 refresh), `hmac_signer.py`
(WASM command protocol), [`docs/faq.md` L197-L225](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/docs/faq.md#L197-L225)
(ban risk, rate limits, `EXCESSIVE_ACCESS`(4), `ABUSE_BLOCK`(35),
`CONGESTION_CONTROL`(58)).

#### beeper/line (formerly highesttt/matrix-line-messenger)

| Field | Value |
|---|---|
| URL | <https://github.com/beeper/line>. `github.com/highesttt/matrix-line-messenger` and `beeper/matrix-line-messenger` both **redirect here** (HTTP 301, checked 2026-12-03); Wayback copy of the old URL: [2026-01-07](http://web.archive.org/web/20260107200615/https://github.com/highesttt/matrix-line-messenger) |
| Language / license | Go (mautrix-go bridgev2) / **MIT** (© 2024 Tulir Asokan, from the mautrix-twilio template) |
| Last activity | push 2026-12-02 (pinned `6ea0619`); first commit 2024-07-06; repo moved to `beeper/` 2025-12-11; ~480 commits, top contributors highesttt, clins1994, iFixRobots, tulir |
| Surface | **Chrome gateway surface** (extension 3.7.2, `x-line-chrome-version`, `X-Hmac`) |
| Login | QR + PIN, e-mail/password (LSON: `loginV2 type 2` + `LF1` + `confirmE2EELogin`; LSOFF: code 89 → fresh RSA key → `type 0` + `JQ`) ([LETTER_SEALING.md L36-L54](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/readme/LETTER_SEALING.md#L36-L54)) |
| E2EE | Full: 1:1 + group, V1 + V2, falls back to plain text for LSOFF peers/mixed groups, E2EE media. Crypto uses **LINE's `ltsm.wasm` transpiled to Go** (`pkg/ltsm/wbc_generated.go`, "generated by tools/c2go from wasm2c output") plus pure-Go Curve25519 |
| Media / stickers | Images, video, files, voice, GIFs, HEIC→JPEG conversion, thumbnails; sticker retrieval; owned sticker products |
| Receive / history | SSE + prefetch/backfill (`sync.go`); read receipts (`read_state.go`); reactions (send limited to ~120 emoji); replies; unsend |
| Square / calls | No / call notifications only |
| Status | **Most battle-tested Chrome-gateway client** (Beeper ships it as `sh-line`; Matrix.org lists it as the recommended LINE bridge). It will be hit by the 2027-01-26 shutdown. Its README notes that LINE allows **only one active Chrome extension session** ([README L24-L32](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/README.md#L24-L32)). |
| License caveat | The MIT license covers beeper's code. The transpiled `pkg/ltsm` and `pkg/ltsm/data/mem_init_0_4m.bin` are derived from LINE's proprietary wasm, so do not copy them **[INFERENCE]**. |

Read for: [`readme/LETTER_SEALING.md`](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/readme/LETTER_SEALING.md)
(behaviour matrix for LSON/LSOFF and media flows `r/talk/emi/{id}` vs
`r/talk/m/{serverMessageId}`), [`UNSENDING.md`](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/UNSENDING.md),
[`AGENTS.md`](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/AGENTS.md)
(architecture, token expiry codes 119 and 10051), `pkg/line/*` (HTTP client),
`pkg/e2ee/manager.go`, `pkg/connector/{sync,read_state,media,reaction}.go`,
`pkg/connector/handlers/*` (one file per content type: sticker, flex, location,
contact, call, post_notification).

#### 2manslkh/line-api

| Field | Value |
|---|---|
| URL | <https://github.com/2manslkh/line-api> |
| Language / license | Python + Node.js / **no license** (all rights reserved). **Cite only, never copy** |
| Last activity | 2026-02-27 (pinned `1fd8758`) |
| Surface | **Chrome gateway surface** (`src/chrome_client.py`); also an older native Thrift login attempt (`login_thrift.py`) |
| Login | QR + PIN (7-step state machine, [SKILL.md L79-L87](https://github.com/2manslkh/line-api/blob/1fd87589a1dcff179ca4944e97d3d9e20eccfb3f/SKILL.md#L79-L87)); tokens last ~7 days |
| E2EE | Reading returns encrypted chunks; **sending to E2EE chats not implemented** (fails with code 82, [SKILL.md L45-L56](https://github.com/2manslkh/line-api/blob/1fd87589a1dcff179ca4944e97d3d9e20eccfb3f/SKILL.md#L45-L56)) |
| Other | Node HTTP signer for `X-Hmac` (`src/hmac/signer.js`); WASM experiments (`examples/bruteforce_kdf_v2.py`, `extract_hmac.py`); commits `lstm.wasm`/`lstm.wat`/`lstmSandbox.js` (LINE proprietary) |
| Status | Small, early-2026 snapshot. Its [`SECURITY_AUDIT.md` L49-L56](https://github.com/2manslkh/line-api/blob/1fd87589a1dcff179ca4944e97d3d9e20eccfb3f/SECURITY_AUDIT.md#L49-L56) itself warns that redistributing the WASM "may violate LINE's terms of service". |

#### clins1994 gist: "LINE Chrome Net-Export Report"

| Field | Value |
|---|---|
| URL | <https://gist.github.com/clins1994/d7af75d96695d21db31532631fe5aa59> (revision `23885239baa25ea82475d51ba7f00d313d677175`) |
| Author / license | clins1994 (beeper/line contributor) / no license stated |
| Date | created and updated 2026-03-16 |
| Surface | Chrome gateway surface (Chrome net-export captures; request bodies recovered from HTTP/2 DATA frames) |
| Content | Header set (`origin: chrome-extension://ophjlpahpchlmihnnnihgmmeilfjmjjc`, `x-lal`, `x-line-chrome-version: 3.7.2`, `x-hmac`; QR polls add `x-line-session-id` + `x-lst`; authenticated calls add `x-line-access` + `cookie: lct=<jwt>`). Step-by-step `loginV2` for a Letter-Sealing-OFF account (`type 2` → code 89 "not supported" → `type 0` → verifier + PIN → `GET /api/talk/long-polling/JQ` with `x-lst: 180000` → `type 1` with verifier → `tokenV3IssueResult`). Also a QR login, `sendMessage` JSON bodies, LSON→LSOFF fallback, group key lookup failing with "not found / member settings off", `/api/operation/receive` events, logout. |
| Use | The best **observed-traffic** ground truth for the gateway. Lines 24-49 (headers), 51-230 (password login), 485-978 (QR + mixed E2EE). |

### 2.3 DeepWiki (AI-generated)

<https://deepwiki.com/evex-dev/linejs>, last indexed **2026-10-23 at linejs
`4fc512ab`** (older than our pin). It has 50 pages: core architecture, request
pipeline, auth, Thrift layer, LEGY push, polling/sync, E2EE, OBS, storage,
VoIP (PLANET/Cassini), APK tooling, glossary. Good for orientation and
navigation. **Treat it as unverified.** Its own citations point to linejs
lines, so re-check them against our pinned source before relying on anything.

### 2.4 Related tooling

| Tool | Where | What it does | Use for us |
|---|---|---|---|
| APK → Thrift IDL sync | [linejs `scripts/apk/`](https://github.com/evex-dev/linejs/tree/d97c818462528db0cee6bd93997fcf519cedbf6c/scripts/apk) ([README](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/scripts/apk/README.md)) | apktool → smali; finds Thrift structs by the R8-proof constructor signature `<init>(Ljava/lang/String;BS)V` and enums by `<init>(Ljava/lang/String;II)V`; matches classes in three tiers (canonical name / RPC string / field overlap) with gated auto-apply; writes `extract_report.json`. Unit tested against LINE Android 26.14.0 pairings. | Re-deriving IDL changes without trusting third parties. **Run locally; never commit the APK or decompiled output.** |
| APK fetcher | [linejs `scripts/fetch_line_apk.py`](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/scripts/fetch_line_apk.py#L1-L28) | Downloads LINE Android bundles from APKMirror (`--version 26.6.2`). | Same caveat: local research only. |
| Latest app version scraper | [linejs `scripts/device/latest_device.ts`](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/scripts/device/latest_device.ts) | Reads the latest iOS and macOS LINE versions from the App Store pages. | Idea for a "check app version" maintenance script ([line-protocol.md](./line-protocol.md)). |
| Service catalogue | [linejs `scripts/services/endpoints.json`](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/scripts/services/endpoints.json) + [`scripts/function/*.txt`](https://github.com/evex-dev/linejs/tree/d97c818462528db0cee6bd93997fcf519cedbf6c/scripts/function) | Service → endpoint path → method list (e.g. `AuthService` `/AS4`, `CallService` `/V4`, token refresh `/EXT/auth/tokenrefresh/v1`). | Endpoint table for `line-protocol`. |
| Thrift code generators | [linejs `scripts/thrift/`](https://github.com/evex-dev/linejs/tree/d97c818462528db0cee6bd93997fcf519cedbf6c/scripts/thrift) (`java2thrift.ts`, `gen_struct.ts`, `gen_typedef.ts`) | IDL ↔ TS generation. | Pattern for a Rust `build.rs`/xtask codegen. |
| CHRLINE-Thrift | §2.1 | Per-service IDL. | Vendorable IDL (Apache-2.0). |
| Chrome traffic capture | [beeper `scripts/line-chrome-capture.sh`](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/scripts/line-chrome-capture.sh), [`line-cdp-capture.py`](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/scripts/line-cdp-capture.py), [`parse-line-traffic.py`](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/scripts/parse-line-traffic.py), [`redact-line-capture.py`](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/scripts/redact-line-capture.py) | Runs Chrome with a separate profile and `--remote-debugging-port`, records SSE bodies and Thrift RPC bodies over CDP, parses net-log/CDP into JSON, and redacts tokens, cookies and e-mails. | Ground-truth capture for gateway behaviour (only until 2027-01-26). The redaction script fits our "never commit credentials" rule. |
| Extension drift checker | [OkLine `scripts/check_extension_update.py`](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/scripts/check_extension_update.py#L1-L58) | Downloads the CRX from the Chrome Web Store (`clients2.google.com/service/update2/crx`, id `ophjlpahpchlmihnnnihgmmeilfjmjjc`), unzips it (CRX3 = protobuf header + zip), diffs the manifest version, MD5s of `ltsm.wasm`/`ltsmSandbox.js`, and every `<ns>/thrift/...` path in `static/js/main.js`. Exit 2 = drift. | Model for a "did LINE change?" CI canary. Do not store the CRX. |
| Vyline research tools | [nezumi0627/vyline-search](https://github.com/nezumi0627/vyline-search) (linked from [Vyline `links/README.md`](https://github.com/nezumi0627/vyline/blob/8b6b27e81b08609c8c6aa25b53f14e1188e8e921/links/README.md)) | Unpacking and native symbol search of LINE for Windows. | README-level knowledge only. |

### 2.5 Puppeteer / extension-driving bridges (historical)

#### matrix-puppeteer-line (Beeper / Andrew Ferrazzutti, "fair")

| Field | Value |
|---|---|
| URL | <https://src.miscworks.net/fair/matrix-puppeteer-line> (Forgejo/Gitea; returned HTTP 502 on 2026-12-03; [Wayback 2026-08-10](http://web.archive.org/web/20260810192942/https://src.miscworks.net/fair/matrix-puppeteer-line)). GitHub mirror: <https://github.com/etnperlong/matrix-puppeteer-line>. `github.com/beeper/matrix-puppeteer-line` **does not exist** (404). |
| Language / license | Python (mautrix-python) + Node (Puppeteer) / **AGPL-3.0** (mirror) |
| Last activity | last mirrored commit 2022-03-29 ("Auto-login after auto-logout"); mirror push 2022-07-27; ~193 commits upstream |
| Surface | **Puppeteer driving the real LINE Chrome extension** (fork of mautrix-amp) |
| Implements | Text, images, read receipts (own), contacts listing. Limits come from "LINE on Chrome" itself: no typing, edits, formatting, replies (shown as plain messages), mentions (plain text), audio/location *sending*, limited history, calls ([LIMITATIONS.md](https://github.com/etnperlong/matrix-puppeteer-line/blob/d9c3b0f01b7dd48c40fd78a94dc77bded4b5e7aa/LIMITATIONS.md)) |
| Status | **Dead.** Replaced in practice by beeper/line. Mentioned in This Week in Matrix [2021-06-18](https://matrix.org/blog/2021/06/18/this-week-in-matrix-2021-06-18) and [2021-07-23](https://matrix.org/blog/2021/07/23/this-week-in-matrix-2021-07-23/). Shows why we should not embed the extension (§[webview.md](./webview.md)). |

### 2.6 End-user desktop clients built on the above (2026)

| Project | URL / license | Last activity | Stack | Surface | Notes |
|---|---|---|---|---|---|
| **LAAB** | <https://github.com/softnetics/laab> / **GPL-3.0** | push 2026-11-29 (`9954580`) | Rust + Tauri (React), macOS (Apple silicon) only | Native Thrift via line-rs | QR, e-mail or phone login. `laab.sqlite` is encrypted with **SQLCipher**, key in the macOS Keychain. Media cache also encrypted, capped at 2 GB with LRU eviction (thumbnails kept). Stickers cached unencrypted. Thai UI. Warns about ToS ([README](https://github.com/softnetics/laab/blob/99545804b665f414db5b4fc8d4b56b163b5b81ef/README.md)). **Closest product analogue to ours.** |
| **Line-GTK** | <https://github.com/MidnightTale/Line-GTK> / **GPL-3.0**; AUR `line-gtk` 0.1.2, `line-gtk-git`; Flatpak bundle (not on Flathub) | push 2026-08-01 (`4b85a0d`) | Rust + GTK4/libadwaita UI, **Deno sidecar running linejs** | Native Thrift via linejs | QR login (additional device), chats, stickers, media, tray, Thai/English, themes. Voice call WIP. Tested on Wayland + X11 ([README](https://github.com/MidnightTale/Line-GTK/blob/4b85a0d75ca83338aa8022539a71b807f7eaf4db/README.md)). The only Rust-GUI Linux LINE client we found. |
| **Liney** | <https://github.com/Cytech-Team/Liney> / **TLL-1.0 (source-available, not OSI)** | push 2026-12-02 (`114475a`) | Electron + React UI, Bun/TypeScript engine sidecar, SQLite, linejs | Native Thrift via linejs | AppImage/DEB/RPM/Flatpak builds, no relay server. Issue [#17](https://github.com/Cytech-Team/Liney/issues/17) (2026-11) documents a push-readiness bug fixed by waiting for the first Talk sync and falling back to polling. **Do not copy code (license).** |
| **Vyline** | <https://github.com/nezumi0627/vyline> / **MIT** | push 2026-12-02 (`8b6b27e`); stable v1.2.3 | Bun + Hono backend, React/Vite, SQLite; Web/Win/macOS/Linux | Native Thrift via own `@vyline/protocol` ([vyline-api](https://github.com/nezumi0627/vyline-api)); earlier versions used linejs and Go/Wails | Very useful **runtime-verified headers from LINE Desktop for Windows 26.3.0.3916** (`user-agent: DESKTOP:WINDOWS:10.0.26100-11NT(26.3.0.3916)`, `x-line-application: DESKTOPWIN\t26.3.0.3916\tWINDOWS\t10.0.26100-11NT`) ([login-flow.md L73-L80](https://github.com/nezumi0627/vyline/blob/8b6b27e81b08609c8c6aa25b53f14e1188e8e921/docs/login-flow.md#L73-L80)). **Device-slot finding:** DESKTOPWIN/DESKTOPMAC share the official desktop's slot and kick it; IOSIPAD is a separate slot and is Vyline's default; ANDROIDSECONDARY is the alternative ([dual-login-desktop.md L5-L24](https://github.com/nezumi0627/vyline/blob/8b6b27e81b08609c8c6aa25b53f14e1188e8e921/docs/analysis/dual-login-desktop.md#L5-L24)). Also has `docs/analysis/{e2ee-send,e2ee-decrypt,calls}.md`. |
| **novesce/line-linux** ("LINE for GNU/Linux") | `https://github.com/novesce/line-linux`: **HTTP 404 on 2026-12-03** (no Wayback snapshot). Known only via [DeepWiki](https://deepwiki.com/novesce/line-linux), indexed 2026-11-20 at commit `78b1b34e`. License **GPL-3.0** per DeepWiki (bundled `analysis/*-LICENSE` files are MIT notices for beeper/line, linejs, and a linejs/Softnetics "protocol reference") | ≥ 2026-11-20 (index date); deleted or private by 2026-12-03 | **C**: SDL window (Vulkan or SDL surface; Wayland default, `SDL_VIDEODRIVER=x11`), Cairo + Pango drawing, libcurl (HTTP/2), OpenSSL. UI process + worker process + optional `line-liff` browser process | Native Thrift: compact Thrift to `legy.line-apps.com` (`/S4`, `/SYNC4` long-poll `sync`, `getLastOpRevision` fallback), Thrift binary for auth (`/api/v3/TalkService.do`, `/api/v3p/rs`) | **Medium confidence: AI-generated summary of code we cannot see.** Per DeepWiki: QR "ForSecure" pairing on `/acct/lgn/sq/v1` + `/acct/lp/lgn/sq/v1` (X25519 secret in the QR URL, `e2eeVersion=1`, optional PIN, device name "LINE for Linux"); e-mail login with RSA PKCS#1 v1.5 over length-prefixed session/email/password; `x-line-next-access` token rotation; session in `$XDG_STATE_HOME/line-linux/session.json` (0600, `flock`, atomic rename, `reqSeq` reserved in batches of 32); Letter Sealing; media/OBS; calls; **native Flex renderer** (node/depth limits, HTTPS-only asset fetch with private-IP blocking); **LIFF in a separate sandboxed WPE WebKit process** (`SOCK_SEQPACKET` IPC, `window._liff` bridge, systemd scope) ([LIFF page](https://deepwiki.com/novesce/line-linux/6-liff-in-app-browser), [rich content](https://deepwiki.com/novesce/line-linux/3.4-rich-content-rendering), [auth](https://deepwiki.com/novesce/line-linux/2.2-authentication-pairing-and-session-state), [transport](https://deepwiki.com/novesce/line-linux/2.1-transport-and-thrift-encoding)). Closest **architectural** match to ours (native Linux GUI + worker + isolated web helper); see [webview.md](./webview.md). Cannot be re-checked against source. |

### 2.7 Running the official client on Linux

| Approach | References | Notes |
|---|---|---|
| Wine / Bottles with official LINE for Windows | [Ivon's blog (Bottles, LINE 26.0.2.3828: works except Wayland screenshots)](https://ivonblog.com/posts/linux-bottles-install-line); [Holey's blog 2026-04-03](https://blog.holey.cc/2026/04/03/linux-install-line-by-bottles/); [Qiita 2026-03-25](https://qiita.com/SUKEsann2000/items/690b9f08e5ec631659b5); [Qiita (Bottles)](https://qiita.com/H-goto16/items/c2dcb4a48df64c2c4992); [bureau-mikami 2025-11 (Ubuntu + Flatpak Bottles)](https://www.bureau-mikami.jp/ubuntu-2204-line-flatpak-bottle-install/); [zenn: LINE on Hyprland 2026-09-20](https://zenn.dev/snacy/articles/1d78d767a13d3a?locale=en) | Most common path today. Calls reportedly work under Bottles (per Ivon). It occupies the DESKTOPWIN slot. |
| Helper scripts | [Namnarak/line-linux-helper](https://github.com/Namnarak/line-linux-helper) (Shell, **MIT**, push 2026-12-01; downloads LINE from the official CDN into Wine); [PawsHaKo/line-wine](https://github.com/PawsHaKo/line-wine) (Shell, **MIT**, 2026-11-13; Omarchy/Hyprland window rules) | Namnarak also maintains Liney. |
| Chrome extension in Chromium | LINE Help (below) | **Ends 2027-01-26.** Until then: one session at a time. |
| Flatpak / Flathub | Flathub search for "LINE messenger" on 2026-12-03 returned no LINE app; [ivanp/line-flatpak](https://github.com/ivanp/line-flatpak) is an empty repo (2026-08-28) | No packaged official LINE for Linux exists. |

### 2.8 Historical implementations (pre-2019)

| Project | URL / license | Last activity | Surface | Notes |
|---|---|---|---|---|
| mvirkkunen/purple-line | <https://github.com/mvirkkunen/purple-line> (stub README: "moved to altrepo.eu"); altrepo returned HTTP 400 on 2026-12-03, [Wayback 2024-11-14](http://web.archive.org/web/20241114141923/https://altrepo.eu/git/purple-line.git/); full-history mirror <https://github.com/supersonictw/purple-line> (C++, **MIT**) | GitHub stub 2014-06-05; mirror 2019-10-09 | Native Thrift (C++ libthrift, libgcrypt), libpurple (Pidgin/Finch) | Upstream commit `1a07012f75` (Matti Virkkunen, **2018-07-18**) "Add a warning about bans and **break the build on purpose**". README: "multiple reports of accounts being **permanently banned** for using 3rd party clients such as Pidgin" ([mirror README L5-L12](https://github.com/supersonictw/purple-line/blob/be02ff6ab620fdc7520e081132574234367ad5ce/README.md#L5-L12)). Other forks: [coolshou/purple-line](https://github.com/coolshou/purple-line) (MIT, 2015), [devunt/purple-line](https://github.com/devunt/purple-line) (2014, KR-only). |
| mvirkkunen/line-protocol | <https://github.com/mvirkkunen/line-protocol> (stub; moved to altrepo.eu, [Wayback 2024-11-14](http://web.archive.org/web/20241114150710/https://altrepo.eu/git/line-protocol.git/)) / no license | 2014-05-19 | Native Thrift | Early community protocol notes and IDL. Historical only. |
| carpedm20/LINE | <https://github.com/carpedm20/LINE> · PyPI `line` 0.8.2 (2016-11-21) / BSD-style text (GitHub: NOASSERTION) | push 2018-03-28; updates stop 2015 | Native Thrift (2014 desktop protocol) | README: "**2014.08.08** Some codes are removed because of the request of LINE corporation. You can use library only with `authToken` login." The earliest public evidence of LINE asking for a takedown. Companion write-up: [HeXA "LINE protocol analysis" (2013-09-05)](https://hexa-unist.github.io/2013/09/05/LINE-protocol-analysis). |
| fadhiilrachman/line-py | §2.1 | 2018 release | Native Thrift | Abandoned. |

---

## 3. Official documents and academic papers

### 3.1 LY Corporation / LINE official material

| Document | URL | Date | Contribution |
|---|---|---|---|
| **LINE Encryption Overview v2.2** (Technical Whitepaper) | <https://www.lycorp.co.jp/en/privacy-security/line-encryption-whitepaper-ver2.2.pdf> | 2025-12-16 ("Update for Media E2EE") | Authoritative description of Letter Sealing v1/v2: ECDH over Curve25519; v1 AES-256-CBC + "AES-ECB with SHA-256 MAC"; v2 AES-256-GCM with `nonce[12] = per_chat_counter[8] ‖ random(4)` and metadata in AAD; group key distribution; 1:1 VoIP; **media E2EE (key generation/exchange, image/audio/file, video)**. Also says transport moved from SPDY 2.0 to HTTP/2 with TLS 1.2/1.3. Scope: Android/iOS ("other platforms may differ"). See [e2ee.md](./e2ee.md). |
| v2.1 | was <https://scdn.line-apps.com/stf/linecorp/en/csr/line-encryption-whitepaper-ver2.1.pdf> (HTTP 403 on 2026-12-03); [Wayback 2025-12-13](http://web.archive.org/web/20251213053154/https://scdn.line-apps.com/stf/linecorp/en/csr/line-encryption-whitepaper-ver2.1.pdf) | 2021-11-29 | Pre-media-E2EE baseline. |
| v2.0 | was `…/line-encryption-whitepaper-ver2.0.pdf` (403); [Wayback 2024-03-31](http://web.archive.org/web/20240331220126/https://scdn.line-apps.com/stf/linecorp/en/csr/line-encryption-whitepaper-ver2.0.pdf) | 2019-10-28 | Introduces Letter Sealing v2 (response to Isobe-Minematsu). |
| v1.0 | was `…/line-encryption-whitepaper-ver1.0.pdf` (403); [Wayback 2026-02-03](http://web.archive.org/web/20260203131504/https://scdn.line-apps.com/stf/linecorp/en/csr/line-encryption-whitepaper-ver1.0.pdf) | 2016-09-29 | Original Letter Sealing v1 and legacy LEGY transport encryption. |
| **LINE Encryption Report (2025)** | <https://www.lycorp.co.jp/en/privacy-security/security/transparency/encryption-report/2025/> (JA announcement [020049](https://www.lycorp.co.jp/ja/privacy-security/announcement/020049)) | published 2026-01-28 | Deployment matrix. Letter Sealing covers text, location, **image/voice/video/file** (media E2EE rolled out Nov 2023–Nov 2024; minimum client versions include **Chrome extension 3.0.0** and Mac/Windows 7.17.0), and 1:1 calls, in 1:1 chats and groups **≤ 50 members**. *Not* E2EE: stickers, reactions, read receipts, announcements, Flex/template messages, OpenChat, OA chat, group calls, album media. Defines **LEGY = "LINE Event-delivery GatewaY"**, legacy LEGY encryption being replaced by TLS. "Letter Sealing … cannot be manually turned off since 2021". LS v2 minimum versions: iOS 8.15.0, Android 8.17.0, Mac/Win 5.12.0, Chrome 2.2.0. E2EE key backup (PIN + SGX), LY Premium Backup (June 2025). |
| LINE Encryption Report (2024) / index | <https://www.lycorp.co.jp/en/privacy-security/security/transparency/encryption-report/2024/>, <https://www.lycorp.co.jp/en/privacy-security/security/transparency/encryption-report> | 2024 | Earlier years of the same matrix. |
| LINE Engineering: "New generation of safe messaging: Letter Sealing" | <https://engineering.linecorp.com/en/blog/new-generation-of-safe-messaging-letter-sealing/> | 2015-10-12 | Original design rationale for v1. |
| LINE Engineering: "The next step for even safer messaging: Letter Sealing" | <https://engineering.linecorp.com/en/blog/the-next-step-for-even-safer-messaging-letter-sealing> | ~2016 [UNVERIFIED date] | Letter Sealing on by default. |
| LINE Engineering: "Adopting SPDY in LINE – Part 1" | <https://engineering.linecorp.com/en/blog/adopting-spdy-in-line-part-1-overview> | 2013-01-10 | Origin of the LEGY gateway / SPDY push design. |
| LINE DEVDAY 2019: "LINT (LINE Improvement for Next Ten years)" | <https://speakerdeck.com/line_devday2019/lint-line-improvement-for-next-ten-years> | 2019 | LEGY (front-end) ↔ talk-server; the **Operation** event model (per-account revision, fetchOps per device). Background for `sync`/`fetchOps` semantics. |
| LINE DEVDAY 2021: "LINT: Journey to Network Modernization with HTTP/2 and TLS" | <https://speakerdeck.com/line_devday2021/2-and-tls>; blog (KO) <https://engineering.linecorp.com/ko/blog/LINT-newtork-modernization-http2-tls> (2022-07-19); JA report <https://revent.8card.net/columns/axzz8i1vrd> | 2021–2022 | Migration to HTTP/2, **streaming push**, TLS ticket resumption. Background for the LEGY HTTP/2 push connection. |
| LINE DEVDAY 2019: "Long road to microservices architecture at LINE messaging platform" | <https://speakerdeck.com/line_devday2019/long-road-to-microservices-architecture-at-line-messaging-platform> | 2019 | LEGY routing across data centres. |
| LINE Campus Talk (UC Berkeley), Yuto Kawamura | <https://speakerdeck.com/line_developers/line-campus-talk-in-uc-berkeley-by-yuto-kawamura> | 2019-02-19 | Messaging server architecture overview. |
| LINE DEVELOPER DAY 2015 "LINE Platform Development Chronicle" (report) | <https://dev.classmethod.jp/articles/linedevday2015-a4> | 2015-04-28 | History: long polling → push. |
| LINE Help: end of LINE for Chrome / Whale | JA <https://help.line.me/line/smartphone/sp?contentId=200001456&lang=ja>, EN <http://help.line.me/line/smartphone?contentId=200001456&contentid=10009687&lang=en> | updated **2026-11-24** | Chrome and Whale versions end on **2027-01-26 (Tue)**. Users are told to use Android, PC (Windows/Mac) or tablet (iPad/Android) as the sub-device ("サブ端末"). Press: [k-tai Watch](https://k-tai.watch.impress.co.jp/docs/news/2158838.html). |

Third-party explainer (Chinese): [HackerCat "LINE安全機制：LEGY與Letter Sealing" (2022-02-06)](https://hackercat.org/technical/line-security-legy-and-letter-sealing).

### 3.2 Academic papers and security talks

| Work | Venue / URL | Date | Findings relevant to us |
|---|---|---|---|
| Isobe & Minematsu, **"Breaking Message Integrity of an End-to-End Encryption Scheme of LINE"** | ESORICS 2018 (LNCS 11099) · [ePrint 2018/668](https://eprint.iacr.org/2018/668) · [Springer volume](https://link.springer.com/book/10.1007/978-3-319-98989-1) · JA press release [Univ. of Hyogo](https://www.hyogo-c.ed.jp/~board-bo/kisya30/3008/300830daigaku.pdf) | 2018 | Forgery and impersonation attacks on Letter Sealing **v1** (1:1 and group), caused by the AES-CBC + "AES-ECB-of-SHA256" MAC design and the group key handling. Reported via LINE's bug bounty; LINE designed **v2 (AES-GCM) with the authors** (Encryption Report 2025). Explains why our client must prefer v2 and treat v1 as receive/compat only. |
| Isobe & Minematsu, "Security Analysis and Countermeasures of an End-to-End Encryption Scheme of LINE" | IEICE Trans. Fundamentals E103-A(9), 2020 ([list](https://www.crypt-sec.ist.osaka-u.ac.jp/en/publication)) | 2020 | Journal version with countermeasures. |
| Shi & Yoneyama, "Verification of LINE Encryption Version 1.0 Using ProVerif" | IEICE Trans. Inf. & Syst. E102-D(8), 2019 · <https://globals.ieice.org/en_transactions/information/10.1587/transinf.2018FOP0001/_p> (IWSEC 2018 short version) | 2018–2019 | Formal model of v1 (incl. the transport layer). |
| Isobe & Ito, "Cryptanalysis on End-to-End Encryption Schemes of Communication Tools and Its Research Trend" | J. Information Processing 31, 523–536 · <https://www.jstage.jst.go.jp/article/ipsjjip/31/0/31_523/_pdf> | 2023-09 | Survey that puts the LINE attacks next to those on other messengers. |
| Dowling, Gope, Nisa & Wimalasiri, **"Drawing the LINE: Cryptographic Analysis and Security Improvements for the LINE E2EE Protocol"** | [arXiv 2602.18370](https://arxiv.org/abs/2602.18370) (CC BY 4.0) | 2026-02-20 | First provable-security analysis of **LINEv2** 1:1 messaging (modified MSKE model). Key indistinguishability and message authentication hold. **No forward secrecy and no post-compromise security.** Proposes an FS/PCS extension (not deployed by LINE). |
| Aranha, Blatchley Hansen & Mogensen, **"LINE-Break: Cryptanalysis and Reverse Engineering of Letter Sealing"** | ACM AsiaCCS 2026, doi [10.1145/3779208.3805983](https://dl.acm.org/doi/10.1145/3779208.3805983) · [ePrint 2026/2649](https://eprint.iacr.org/2026/2649) · project <https://linebreak.info/> ([white paper](https://linebreak.info/white-paper.pdf)) · [Black Hat Europe 2025 slides](https://i.blackhat.com/BH-EU-25/BHEU25-Mogensen-LINE-Break-Cryptanalysis-And-Reverse-Engineering-Of-Letter-Sealing-Final.pdf) · [talk page](https://dfaranha.github.io/talk/line-break-cryptanalysis-and-reverse-engineering-of-letter-sealing) · [ISC 2026 keynote slides](https://isc2026.github.io/papers/diego_isc26_keynote.pdf) · [GitHub org](https://github.com/line-break-attack/line-break-attack.github.io) | BH EU Dec 2025; AsiaCCS 2026; ePrint Oct 2026 | Against Letter Sealing **v2**: a TLS-MitM or malicious server can **replay, reorder and block** messages without notifying the user (stateless design). There is **no origin authentication**, so colluding users can forge authorship in 1:1/group chats. **Stickers and URL previews leak plaintext.** Verified by MitM of an iOS device and **an independent implementation** of the protocol. Their reverse engineering is a second, independent description of the wire format. Press: [Dark Reading 2025-11-21](http://www.darkreading.com/application-security/line-messaging-bugs-asian-cyber-espionage). |

Takeaways for our design (details in [e2ee.md](./e2ee.md)):

- Letter Sealing v2 gives confidentiality and integrity per message only.
  Do **not** show a "verified/secure" badge that implies FS, ordering or
  sender authenticity. **[INFERENCE]** from LINE-Break and Drawing the LINE.
- Our client can cheaply detect a replayed message (duplicate message id or
  `per_chat_counter`) and warn. LINE's apps don't. **[INFERENCE]**, needs
  checking against LINE-Break §replay.
- Keep URL previews off by default and render them from our own fetch, or not
  at all: the server-side Pagepoker preview sends URLs to LINE (Encryption
  Report 2025 "Letter Sealing Exception").

---

## 4. Legal / Terms of Use and ban risk

### 4.1 What changed recently (time-critical)

| Date | Event | Impact on us |
|---|---|---|
| **2026-11-24** | LY announces the **end of LINE for Chrome and Whale on 2027-01-26** ([LINE Help](https://help.line.me/line/smartphone/sp?contentId=200001456&lang=ja)) | Every Chrome-gateway client (OkLine, beeper/line, 2manslkh, puppeteer bridges) loses its official counterpart. Whether `line-chrome-gw.line-apps.com` stops answering on that day is **[UNVERIFIED]**, but we must assume it will. **The Chrome gateway surface is not a viable primary transport for a client that ships in 2027.** |
| **2026-11-18 →** | `gf.line.naver.jp/enc` (legacy LEGY encrypted transport) returns intermittent **empty HTTP 404** to linejs clients across devices/regions ([linejs#280](https://github.com/evex-dev/linejs/issues/280), still open). line-rs README already says LINE "no longer serves" `/enc` and talks plain Thrift over HTTPS to the LEGY host "like the Android app" ([README L61-L77](https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/README.md#L61-L77)) | Do not build on `/enc`. Use TLS to `legy*.line-apps.com` directly. Details: [line-protocol.md](./line-protocol.md). |
| 2025-08 (reported) | LY first announced a Chrome-version end date of 2025-09-22, then postponed it to H1 2026 ([bureau-mikami, 2025-11](https://www.bureau-mikami.jp/ubuntu-2204-line-flatpak-bottle-install/)) | Signals a long-term intent to drop the browser client. [UNVERIFIED primary source for the 2025 notices] |

### 4.2 LY Corporation Common Terms of Use (clauses that apply to us)

Source: <https://terms.line.me/line_terms?lang=en> as served on 2026-12-03
(JA: <https://www.lycorp.co.jp/ja/company/terms>). The latest revision notice
we found is effective **2025-02-03**; it was introduced "to clarify the
prohibition of fraudulent use of our services"
([announcement 2024-12-25](https://www.lycorp.co.jp/ja/news/announcements/016710)). A later
revision may exist [UNVERIFIED].

| Clause | Text (short excerpt) | Relevance |
|---|---|---|
| Ch.1 §15(5) | "act of destroying or obstructing the functions of our server or network, act of **wrongfully operating the Services by using BOT, cheat tools or other technical means**…" | An interactive client that a human drives is arguably not a "BOT", but the clause is broad. Never automate sending. **[INFERENCE]** |
| Ch.1 §15(6) | "act of performing **reverse engineering**, disassembly, or decoding of the source code by any other means **for unjustifiable purposes or in a wrongful manner**" | Our docs depend on third-party RE. The qualifier ("unjustifiable/wrongful") is the only wiggle room. **Legal interpretation is the owner's call.** |
| Ch.1 §15(9) | spam / mass messaging / indiscriminate friend adds | Never ship broadcast features. |
| Ch.1 §15(12),(14) | using another user's account; acquiring or disclosing accounts/passwords | Single-user, local-only client; credentials stay in Secret Service ([linux-platform.md](./linux-platform.md)). |
| Ch.1 §15(17) | "any act that is reasonably deemed inappropriate by us" | Catch-all. |
| Ch.1 §17.1 | LY may "without prior notice … prohibit the use of all or part of the Services, or delete User's accounts", and **"if you have registered multiple accounts, measures may be taken on all of those accounts"** | A ban can cascade to all of a user's accounts. |
| Ch.2 §3(1),(5),(6) (Software Guidelines) | no reverse engineering for wrongful purposes; no use "in excess of a reasonably necessary amount" or "not … in compliance with the instructions"; no use "by a method or in a manner that we deem inappropriate" | Using an unofficial client is plausibly "a method … we deem inappropriate". **[INFERENCE]** |
| Ch.2 §4 | "All rights related to the software, executable files … belong to us or our affiliates" | Basis for **never redistributing** LINE's APK, CRX, `ltsm.wasm`, or code derived from them (our repo rule). |

Every unofficial project above shows a ToS warning: linejs
([auth.md L60](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/docs/docs/auth.md#L60)),
line-rs, LAAB, Liney, Vyline, OkLine
([faq.md L197-L210](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/docs/faq.md#L197-L210)),
and CHRLINE-Patch.

### 4.3 Public evidence of bans, warnings and kick-outs

| Date | Evidence | Kind |
|---|---|---|
| 2014-08-08 | carpedm20/LINE removed code "because of the request of LINE corporation" ([README](https://github.com/carpedm20/LINE)) | Takedown request (code), not an account ban |
| ≤ 2018-07-18 | purple-line: "multiple reports of accounts being **permanently banned** for using 3rd party clients such as Pidgin"; build broken on purpose (commit `1a07012f75`) ([README L5-L12](https://github.com/supersonictw/purple-line/blob/be02ff6ab620fdc7520e081132574234367ad5ce/README.md#L5-L12)) | Permanent bans (second-hand reports) |
| 2021-01-15 | CHRLINE#1 "fetchOps ban": wrong `globalRev`/`individualRev` caused fast `fetchOps` loops and "the account to be banned for at least one day" ([issue](https://github.com/DeachSword/CHRLINE/issues/1)) | **Temporary ban from request rate** (concrete trigger) |
| 2023-09-19 / 11-20 | CHRLINE stopped and archived after users asked about "risk control and API service restrictions" ([CHRLINE-Patch README](https://github.com/WEDeach/CHRLINE-Patch/blob/d1bc687374218b69b6314bc02ec6b071658dba63/README.md)) | Maintainer exit |
| 2026 (docs) | linejs: "possibility to banned your account if you tried login many times, so you should use authToken" ([auth.md L60](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/docs/docs/auth.md#L60)); "Do not automatically loop password logins on every error" ([L117](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/docs/docs/auth.md#L117)) | **Login churn** as a trigger |
| 2026 (docs) | OkLine: server codes `EXCESSIVE_ACCESS`(4), `ABUSE_BLOCK`(35), `CONGESTION_CONTROL`(58) mean "sending too fast"; ships a 5 req/s token bucket ([faq.md L211-L225](https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/docs/faq.md#L211-L225)) | Rate-limit signals before bans |
| 2026 | beeper/line: one Chrome session only; logging in elsewhere invalidates the bridge ([README L24-L32](https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/README.md#L24-L32)) | Session kick (not a ban) |
| 2026-08-24 | Vyline: DESKTOPWIN/DESKTOPMAC kick the official desktop app; IOSIPAD does not ([dual-login-desktop.md](https://github.com/nezumi0627/vyline/blob/8b6b27e81b08609c8c6aa25b53f14e1188e8e921/docs/analysis/dual-login-desktop.md#L5-L24)) | Session kick |
| 2026-11-18 | linejs#280 comment: a user "also get logout" on the latest linejs and switched to IOSIPAD ([issue](https://github.com/evex-dev/linejs/issues/280)) | Forced logout (anecdotal) |

We found **no** first-hand public report of a permanent ban caused *only* by
using a well-behaved interactive unofficial client in 2024–2026. That absence
is not evidence of safety: such reports mostly live in Discord servers (linejs,
CHRLINE) that we did not search. **[UNVERIFIED]**

### 4.4 Risk-reduction rules derived from the evidence

These are our inferences, not LINE policy. Mirror them in
[line-api.md](./line-api.md) and [line-protocol.md](./line-protocol.md).

1. **Log in rarely.** Persist the session (auth token + refresh token +
   certificate + E2EE keys) and refresh proactively. Reuse the stored
   certificate on re-login so the PIN step is skipped. Never retry QR login
   automatically (linejs, OkLine). MVP login is **QR + PIN only**; there is no
   e-mail/password login and no password handling (owner decision 2026-12-03).
2. **Correct revisions.** Persist `sync`/`fetchOps` revision and
   `syncToken` exactly. Never start from 0 in a loop (CHRLINE#1).
3. **Back off** on `EXCESSIVE_ACCESS`, `ABUSE_BLOCK`, `CONGESTION_CONTROL`,
   HTTP 429 and 5xx (line-rs `is_rate_limited()`); cap outgoing sends.
4. **Device type: DESKTOPWIN by default, configurable** (owner decision
   2026-12-03). DESKTOPWIN (like DESKTOPMAC) shares the PC login slot with
   official LINE for Windows/Mac, so **logging in kicks out that session and
   vice versa**. The owner accepts this consequence, which is documented by the
   Vyline finding ([dual-login-desktop.md L5-L24](https://github.com/nezumi0627/vyline/blob/8b6b27e81b08609c8c6aa25b53f14e1188e8e921/docs/analysis/dual-login-desktop.md#L5-L24)).
   Separate slots exist for the other *secondary* device types: **IOSIPAD**
   (Vyline's default) and **ANDROIDSECONDARY**. They stay available as
   configurable alternatives when the user also needs official LINE for PC.
   The "never ANDROID/IOS" rule (item 5) covers only the *primary* device
   types `ANDROID` and `IOS`, which would move the account off the phone.
   LINE itself lists the iPad and an Android phone as remaining
   secondary-device options
   ([LINE Help](https://help.line.me/line/smartphone/sp?contentId=200001456&lang=ja),
   [ケータイ Watch 2026-11-24](https://k-tai.watch.impress.co.jp/docs/news/2158838.html)).
   Show the active device type in the UI and warn about the kick before the
   first login.
5. **Device identity copies official LINE for Windows** (owner decision
   2026-12-03, replaces the earlier "honest device name" rule). Send the same
   `x-line-application`, User-Agent, system name/version, and device name (as
   shown in the phone's 「ログイン中の端末」 list) as the current official
   Windows client, and track its version. Never claim ANDROID/IOS. Reference
   values: Vyline's runtime-captured 26.3.0.3916 headers ([login-flow.md L73-L80](https://github.com/nezumi0627/vyline/blob/8b6b27e81b08609c8c6aa25b53f14e1188e8e921/docs/login-flow.md#L73-L80)).
   Trade-off: blending in with the official client lowers detection risk and
   "must upgrade" errors, but the user can no longer tell this session apart
   from a real Windows PC in 「ログイン中の端末」.
6. **No automation features** (broadcast, auto-reply, friend adding) in the
   GUI or daemon IPC.
7. Present a Japanese ToS-risk notice before the first login (like Liney's and
   LAAB's).

### 4.5 Licensing of prior art for an AGPL-3.0 project

| Source | License | May we copy code into `line4linux-rs`? |
|---|---|---|
| linejs, line-rs, line-rust, OkLine (own code), beeper/line (own code), Vyline, linepy, purple-line mirror | MIT / BSD-3 | Yes, with copyright + license notice kept (MIT/BSD are AGPL-compatible). |
| CHRLINE, CHRLINE-Patch | BSD-3 | Yes, with notice. |
| CHRLINE-Thrift | Apache-2.0 | Yes (Apache-2.0 → GPLv3/AGPLv3 is compatible), keep NOTICE/attribution. |
| LAAB, Line-GTK, novesce/line-linux (source currently unavailable) | GPL-3.0 | Combinable with AGPL-3.0 under GPLv3 §13 / AGPLv3 §13. Prefer reading over copying **[INFERENCE: owner/lawyer to confirm]**. |
| matrix-puppeteer-line | AGPL-3.0 | Compatible, but irrelevant (puppeteer). |
| Liney | TLL-1.0 source-available | **No.** |
| 2manslkh/line-api, mvirkkunen/line-protocol, clins1994 gist, chanios/node-linejs | none / NC | **No; cite only.** |
| `ltsm.wasm`, `lstm.wasm`, `ltsmSandbox.js`, beeper `pkg/ltsm/*`, `mem_init_0_4m.bin`, APK/CRX, decompiled output | LINE proprietary | **Never** (repo rule; ToS Ch.2 §4). |

---

## 5. Implementation notes for line4linux-rs

Architecture decided by the owner on 2026-12-03 (see §6). The crate split
follows the canonical map shared by all prepare docs:

```
line-gui (gpui-ce, bin) ──line-ipc: postcard over LengthDelimitedCodec,──► line-daemon (bin, systemd user service)
  depends on line-core      Unix socket in $XDG_RUNTIME_DIR,                 │  notifications, tray (ksni), unread badge
  no network/keyring/DB     handshake + SO_PEERCRED; media as file paths     │
                                                                              └─ line-service (lib): session, sync loop,
                                                                                   send queue + rate limiter, E2EE key mgmt,
                                                                                   SQLCipher via sqlx, Secret Service via oo7,
                                                                                   media cache
                                                                                   └─ line-api (lib): typed service clients,
                                                                                        login, token refresh, Thrift ↔ line-core
                                                                                        └─ line-protocol (lib): Thrift codecs + IDL
                                                                                             types, LEGY transport, push framing,
                                                                                             OBS HTTP, line_protocol::e2ee
line-core (lib): shared serde domain types, no I/O / crypto / sqlx / GPUI
mocked-server (bin): fake LEGY (Thrift, long-poll/push, OBS), synthetic fixtures only
future (not MVP): line-webview helper for LIFF (see webview.md)
```

Fixed facts: native Thrift surface only (no Chrome gateway backend); default
device DESKTOPWIN (configurable); app ID `io.github.haruki_nikaidou.Line4Linux`;
line-rs and the other repos are references only, listed as pinned links plus
clone commands in [sources.md](./sources.md), never vendored. Upstream Thrift IDLs
are not vendored either (owner decision 2026-12-08): the codegen input is our own
curated IDL subset with per-struct provenance ([line-api.md §7.3](./line-api.md)).

| Our crate | Kind | Prior art to model it on | Notes |
|---|---|---|---|
| `line-core` | lib | linejs `client/features/{message,chat,user}` (high-level types); beeper `pkg/line/structs.go` | Shared serde domain types only (mids, Chat, Message, Contact, Profile, events). No I/O, crypto, sqlx or GPUI, because the GUI depends on it. |
| `line-protocol` | lib | line-rs `src/thrift/{wire,schema,value}.rs`, `src/push/{conn,frame,tmc}.rs`, `src/request/*`, `src/obs/*`, `src/e2ee/crypto.rs`; linejs `thrift/readwrite/*`, `request/mod.ts`, `push/conn.ts`, `e2ee/mod.ts` (crypto parts) | Our own implementation (line-rs is reference only; small pieces may be copied with MIT attribution). Rust types generated statically from the IDL, instead of line-rs's runtime IDL parsing. LEGY HTTPS + headers, HTTP/2 push framing, OBS HTTP. Letter Sealing, media crypto and login key hand-over as pure functions in `line_protocol::e2ee` (aws-lc-rs, RustCrypto only for gaps such as unclamped X25519 / raw AES-ECB if aws-lc-rs lacks them). Golden vectors: generate locally with linejs (as line-rs did) and commit only synthetic fixtures. |
| `line-api` | lib | linejs `base/service/*`, `base/login/*`; line-rs `src/service/*`, `src/login/*`, `request/mod.rs` token refresh | Native Thrift surface only. **Device DESKTOPWIN by default, configurable**, with identity values copied from the current official LINE for Windows (§4.4 rule 5); never ANDROID/IOS. It shares the PC login slot with official LINE for Windows/Mac, so logging in kicks that session out (accepted by the owner; Vyline finding, §4.4 rule 4). **MVP login: QR-v2 ("ForSecure") + PIN only**, reusing the stored certificate to skip the PIN; no e-mail/password. Maps Thrift types ↔ line-core types. |
| `line-service` | lib | linejs `polling/mod.ts` and `service/talk` `sync`; line-rs `push/manager.rs` (sign-on, ping, failover to `legy-backup`) for later; linejs `e2ee/mod.ts` (key lookup/caching); beeper `sync.go` (backfill), `read_state.go`, `e2ee_keys.go`, `LETTER_SEALING.md` (LSON/LSOFF fallback); LAAB data layout (SQLCipher DB, encrypted media cache); Liney#17 lesson (wait for the first Talk sync before declaring push healthy) | Receive via **long-poll `/SYNC4` first**, HTTP/2 push later (integrator default). Persist revision/syncToken on every batch (§4.4 rule 2); rate limiter and backoff (§4.4 rule 3). SQLCipher storage via sqlx with migrations; key and credentials in Secret Service via oo7. **Plaintext fallback:** when a peer or group can't use Letter Sealing, ask once per chat, then mark the chat with a persistent 「暗号化されていません」 badge (owner decision). |
| `line-ipc` | lib | none in LINE prior art (beeper/line uses Matrix; Line-GTK and Liney use a sidecar RPC) | postcard over tokio-util `LengthDelimitedCodec` on a Unix socket in `$XDG_RUNTIME_DIR`; version handshake + `SO_PEERCRED`; media as file paths. No automation commands (§4.4 rule 6). |
| `line-daemon` | bin | Line-GTK (tray), Liney (engine/UI split) | systemd user service (socket activation, `Type=notify`); notifications, ksni tray, unread badge; launches/raises the GUI. |
| `line-gui` | bin | Line-GTK (Rust-native GUI on Linux, Wayland+X11), LAAB UX (search, cache, keychain prompt) | Talks only through the line-ipc client. **Wayland primary** (owner uses Hyprland/Sway/niri on NixOS), X11 best-effort. gpui_ce_components for overlays and widgets, with our own message bubble and composer; system Noto Sans CJK JP; the GUI exits when its last window closes (the daemon keeps running). MVP excludes OpenChat/Square, calls, the LIFF browser and VOOM/Notes/Albums. [gpui-ce.md](./gpui-ce.md), [ui-oklch.md](./ui-oklch.md). |
| `mocked-server` | bin | beeper capture + redaction scripts; line-rs `tests/` golden vectors | Fake LEGY (Thrift endpoints, long-poll/push, OBS). Fixtures must be synthetic (repo rule). |
| `line-webview` (future, not MVP) | bin | novesce/line-linux `line-liff` (separate WPE WebKit process, per DeepWiki) | See [webview.md](./webview.md). |

Workspace dependency gaps found by comparing with line-rs's `Cargo.toml`
(verify in the respective docs before changing Cargo files; the integrator
owns them):

| Need | line-rs uses | Our workspace | Flag |
|---|---|---|---|
| HTTP/2 for LEGY push (long-lived, full duplex) | `h2 0.4` + `tokio-rustls` directly; `reqwest` with `http2` | `reqwest` with `default-features=false`, features `native-tls,gzip,brotli,zstd,deflate`: **no `http2` feature** | **Missing.** Add `http2` (and `native-tls-alpn` so ALPN can negotiate h2 with native-tls), or add `h2` directly for the push stream. **[INFERENCE: check reqwest 0.13 feature names]** |
| Streaming request/response bodies | reqwest `stream` | not enabled | Probably needed for push and media. |
| JSON / serialization | `serde`, `serde_json` | not listed (only sqlx `json`) | **Missing**: `serde` (line-core types), `serde_json` (storage/config), `postcard` + `tokio-util` (`codec`) for line-ipc. |
| X25519, AES-GCM, AES-CBC/ECB/CTR, HKDF, HMAC-SHA256, SHA-256, RSA-OAEP / PKCS#1 v1.5 | RustCrypto crates (`x25519-dalek`, `aes-gcm`, `aes-gcm-siv`, `cbc`, `ecb`, `ctr`, `hkdf`, `hmac`, `rsa`) | `aws-lc-rs 1` | aws-lc-rs covers X25519 agreement, AES-GCM, AES-GCM-SIV, HKDF, HMAC, SHA-256, RSA encryption, and AES cipher modes. Confirm **unpadded AES-ECB** and **X25519 with unclamped/raw private-key import** (linejs needs `x25519Unclamped` for group keys, [e2ee/mod.ts L42-L126](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/mod.ts#L42-L126)). **[UNVERIFIED for aws-lc-rs]**; see [e2ee.md](./e2ee.md). |
| xxHash32 | hand-written in line-rs | none | Needed only for legacy `/enc`. Skip. |
| QR rendering for login | `qrcode` (dev-dep) | none | **Missing** (`qrcode` or similar) for the GUI. |
| Secret Service | n/a (LAAB uses macOS Keychain) | none (`dirs` only) | **Missing**: `oo7` (chosen in the crate map). Holds credentials and the SQLCipher key. See [linux-platform.md](./linux-platform.md). |
| SQLCipher | n/a (LAAB uses SQLCipher via its own stack) | `sqlx` `sqlite` feature (plain SQLite) | **Check**: sqlx must link against SQLCipher (e.g. a `libsqlite3-sys` SQLCipher feature or system SQLCipher) and set the key with `PRAGMA key` on connect. **[UNVERIFIED for sqlx 0.9]** |
| TLS stack | rustls + ring | native-tls (OpenSSL on Linux) | A valid choice, but it differs from the reference. Make sure the HTTP/2 ALPN path works with native-tls. |

---

## 6. Open questions / risks

1. ~~**Surface choice.**~~ **Resolved (owner, 2026-12-03):** native Thrift
   surface only, no Chrome gateway backend (it ends 2027-01-26).
   [chrome-gateway.md](./chrome-gateway.md) stays as reference only.
2. ~~**Device type.**~~ **Resolved (owner, 2026-12-03):** DESKTOPWIN by
   default, configurable, with identity values copied from the current
   official LINE for Windows; never ANDROID/IOS. Logging in kicks out official
   LINE for Windows/Mac (shared PC slot, Vyline finding), which the owner
   accepts. IOSIPAD and ANDROIDSECONDARY (separate secondary slots) remain
   configurable alternatives; only the primary types ANDROID/IOS are
   excluded. Remaining risk: the app version must track the official
   desktop release, or LINE returns "must upgrade" (CHRLINE#69, OkLine code
   10006).
3. ~~**Depend on line-rs or reimplement?**~~ **Resolved (owner, 2026-12-03):**
   line-rs is a reference only. We write our own crates (native-tls +
   aws-lc-rs) and may copy small pieces with MIT attribution. It stays a pinned
   link + clone command in [sources.md](./sources.md), not vendored.
4. **Letter Sealing "cannot be turned off since 2021"** (Encryption Report),
   yet beeper/line and the clins1994 gist observe LSOFF accounts and code 89.
   Fallback-to-plaintext paths must exist. Who still has LSOFF accounts is
   unknown. **[UNVERIFIED]** The UX side is decided (ask once per chat, then
   show a persistent 「暗号化されていません」 badge); the protocol fallback still
   needs live verification.
5. **`/enc` vs plain TLS.** linejs#280 is unresolved. Does every device type
   accept plain TLS Thrift on `legy.line-apps.com` today? line-rs claims yes.
   Verify with a live test account before committing.
6. ~~**ToS exposure.**~~ **Resolved (owner, 2026-12-08):** no release binaries are
   published; the project ships source and a Nix flake only. Users still see the
   ToS-risk notice before the first login (§4.4 rule 7).
7. ~~**E2EE security UX.**~~ **Resolved (owner, 2026-12-03):** chats that
   fall back to plaintext ask once, then show a persistent
   「暗号化されていません」 badge. Remaining (optional, post-MVP): replay/reorder
   detection beyond LINE's behaviour, given LINE-Break.
8. ~~**MVP scope.**~~ **Resolved (owner, 2026-12-03):** OpenChat/Square,
   calls, the in-app LIFF browser and VOOM/Notes/Albums are post-MVP. MVP login
   is QR + PIN only (no e-mail/password).
9. **Discord-only knowledge.** The linejs and CHRLINE communities share ban
   reports and protocol changes on Discord. We did not search it (not
   citable).

---

## Sources

Every source used on this page and what it contributed. Pinned SHAs are as in §1.

**Local reference clones (code read):**

- evex-dev/linejs @ `d97c818462528db0cee6bd93997fcf519cedbf6c`: <https://github.com/evex-dev/linejs/tree/d97c818462528db0cee6bd93997fcf519cedbf6c> (device list, headers, LEGY, login, E2EE, push, polling, OBS, TMC, APK/IDL tooling, ban notes).
- DeachSword/CHRLINE @ `3ee320668e2da6fc04b50e2054b880e86d23434d`: <https://github.com/DeachSword/CHRLINE/tree/3ee320668e2da6fc04b50e2054b880e86d23434d> (historic endpoints, device profiles, X-LS/TMoreCompact/DummyProtocol notes, push origin).
- DeachSword/CHRLINE-Thrift @ `49aed159e08d8db368add63fddc6c63562187068`: <https://github.com/DeachSword/CHRLINE-Thrift/tree/49aed159e08d8db368add63fddc6c63562187068> (IDL inventory).
- NiceDayZc/OkLine @ `2e3437977368802edcc2219798b9d5333665ebca`: <https://github.com/NiceDayZc/OkLine/tree/2e3437977368802edcc2219798b9d5333665ebca> (gateway protocol, X-Hmac, SSE, E2EE via WASM, drift checker, ToS FAQ, rate-limit codes, linepy comparison).
- beeper/line @ `6ea0619b1b51c8f613a2b450b583facc9ac8b5b7`: <https://github.com/beeper/line/tree/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7> (gateway client, LSON/LSOFF matrix, transpiled LTSM, capture scripts, one-session limit).
- 2manslkh/line-api @ `1fd87589a1dcff179ca4944e97d3d9e20eccfb3f`: <https://github.com/2manslkh/line-api/tree/1fd87589a1dcff179ca4944e97d3d9e20eccfb3f> (QR state machine, E2EE limitation, WASM-redistribution self-audit; cite only).
- softnetics/line-rs @ `884203cb747193d83b476460a7a3a5e611f197bb` (cloned by us): <https://github.com/softnetics/line-rs/tree/884203cb747193d83b476460a7a3a5e611f197bb> (Rust port, deps, unverified-feature list, `/enc` status).

**Other repositories / packages (README, API metadata or docs only):**

- line-rust crate: <https://crates.io/crates/line-rust>, <https://tangled.org/ryyr.net/line-rust> (feature claims).
- WEDeach/CHRLINE-Patch @ `d1bc687374218b69b6314bc02ec6b071658dba63`: <https://github.com/WEDeach/CHRLINE-Patch> (lineage, ban warning, domain removal).
- softnetics/laab @ `99545804b665f414db5b4fc8d4b56b163b5b81ef`: <https://github.com/softnetics/laab> (desktop client design).
- MidnightTale/Line-GTK @ `4b85a0d75ca83338aa8022539a71b807f7eaf4db`: <https://github.com/MidnightTale/Line-GTK>; AUR <https://aur.archlinux.org/packages/line-gtk> (Rust/GTK Linux client on linejs).
- Cytech-Team/Liney @ `114475aa5ded3d98392272eac43677f5e2b72b57`: <https://github.com/Cytech-Team/Liney>, issue <https://github.com/Cytech-Team/Liney/issues/17> (Electron Linux client; push-readiness lesson).
- nezumi0627/vyline @ `8b6b27e81b08609c8c6aa25b53f14e1188e8e921`: <https://github.com/nezumi0627/vyline> (`docs/login-flow.md`, `docs/analysis/dual-login-desktop.md`, `links/README.md`: desktop headers, device slots); article <https://zenn.dev/nezum1n1um/articles/4cc6d2ab3d22d8>.
- novesce/line-linux (repo 404 on 2026-12-03): DeepWiki index <https://deepwiki.com/novesce/line-linux> at commit `78b1b34e` (2026-11-20), pages 2.1 transport, 2.2 auth/session, 3.4 rich content, 6 LIFF (C native Linux client; WPE LIFF helper; Flex renderer). Lead from the Webview agent.
- clins1994 gist rev `23885239baa25ea82475d51ba7f00d313d677175`: <https://gist.github.com/clins1994/d7af75d96695d21db31532631fe5aa59> (observed gateway traffic).
- DeepWiki: <https://deepwiki.com/evex-dev/linejs> (AI-generated orientation; indexed at linejs `4fc512ab`).
- highesttt/matrix-line-messenger → redirect to beeper/line; Wayback <http://web.archive.org/web/20260107200615/https://github.com/highesttt/matrix-line-messenger>.
- matrix-puppeteer-line: <https://src.miscworks.net/fair/matrix-puppeteer-line>, mirror <https://github.com/etnperlong/matrix-puppeteer-line> (LIMITATIONS.md @ `d9c3b0f01b7dd48c40fd78a94dc77bded4b5e7aa`), TWIM <https://matrix.org/blog/2021/06/18/this-week-in-matrix-2021-06-18>, <https://matrix.org/blog/2021/07/23/this-week-in-matrix-2021-07-23/>, Matrix bridges list <http://matrix.org/ecosystem/bridges/line>.
- mvirkkunen/purple-line <https://github.com/mvirkkunen/purple-line>; mirror <https://github.com/supersonictw/purple-line> @ `be02ff6ab620fdc7520e081132574234367ad5ce` (ban warning, commit `1a07012f75`); forks <https://github.com/coolshou/purple-line>, <https://github.com/devunt/purple-line>; Wayback of altrepo.
- mvirkkunen/line-protocol: <https://github.com/mvirkkunen/line-protocol>.
- carpedm20/LINE: <https://github.com/carpedm20/LINE>, <https://pypi.org/project/line/> (2014 takedown note).
- fadhiilrachman/line-py: <https://github.com/fadhiilrachman/line-py>, <https://pypi.org/project/linepy/>; forks <https://github.com/crash-override404/linepy-modified>, <https://github.com/LRTT/linepy>.
- chanios/node-linejs: <https://github.com/chanios/node-linejs>.
- Wine helpers: <https://github.com/Namnarak/line-linux-helper>, <https://github.com/PawsHaKo/line-wine>, <https://github.com/ivanp/line-flatpak>.
- Issues: <https://github.com/evex-dev/linejs/issues/280> (`/enc` outage), <https://github.com/DeachSword/CHRLINE/issues/1> (fetchOps ban), <https://github.com/DeachSword/CHRLINE/issues/69> (must upgrade).
- Registries: npm `@evex-dev/linejs` (3.6.13), PyPI `okline`/`linepy`/`line`/`CHRLINE`, crates.io search (only `line-rust` matched).

**Linux how-tos:** <https://ivonblog.com/posts/linux-bottles-install-line>, <https://blog.holey.cc/2026/04/03/linux-install-line-by-bottles/>, <https://qiita.com/SUKEsann2000/items/690b9f08e5ec631659b5>, <https://qiita.com/H-goto16/items/c2dcb4a48df64c2c4992>, <https://www.bureau-mikami.jp/ubuntu-2204-line-flatpak-bottle-install/>, <https://zenn.dev/snacy/articles/1d78d767a13d3a?locale=en>.

**Official LY / LINE:** whitepaper v2.2 <https://www.lycorp.co.jp/en/privacy-security/line-encryption-whitepaper-ver2.2.pdf> and Wayback copies of v1.0/v2.0/v2.1 (links in §3.1); Encryption Report 2025/2024/index (§3.1); LINE Help Chrome/Whale end <https://help.line.me/line/smartphone/sp?contentId=200001456&lang=ja>; k-tai Watch <https://k-tai.watch.impress.co.jp/docs/news/2158838.html>; Terms of Use <https://terms.line.me/line_terms?lang=en>, <https://www.lycorp.co.jp/ja/company/terms>, revision notice <https://www.lycorp.co.jp/ja/news/announcements/016710>; engineering blog and DEVDAY decks (§3.1).

**Academic / talks:** <https://eprint.iacr.org/2018/668>, <https://link.springer.com/book/10.1007/978-3-319-98989-1>, <https://www.hyogo-c.ed.jp/~board-bo/kisya30/3008/300830daigaku.pdf>, <https://www.crypt-sec.ist.osaka-u.ac.jp/en/publication>, <https://globals.ieice.org/en_transactions/information/10.1587/transinf.2018FOP0001/_p>, <https://www.jstage.jst.go.jp/article/ipsjjip/31/0/31_523/_pdf>, <https://arxiv.org/abs/2602.18370>, <https://dl.acm.org/doi/10.1145/3779208.3805983>, <https://eprint.iacr.org/2026/2649>, <https://linebreak.info/>, <https://linebreak.info/white-paper.pdf>, <https://i.blackhat.com/BH-EU-25/BHEU25-Mogensen-LINE-Break-Cryptanalysis-And-Reverse-Engineering-Of-Letter-Sealing-Final.pdf>, <https://dfaranha.github.io/talk/line-break-cryptanalysis-and-reverse-engineering-of-letter-sealing>, <https://isc2026.github.io/papers/diego_isc26_keynote.pdf>, <http://www.darkreading.com/application-security/line-messaging-bugs-asian-cyber-espionage>, <https://hexa-unist.github.io/2013/09/05/LINE-protocol-analysis>, <https://hackercat.org/technical/line-security-legy-and-letter-sealing>.
