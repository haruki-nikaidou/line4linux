# LINE wire protocol: how bytes move (Native Thrift surface)

This document describes the **Native Thrift surface** (device types `DESKTOPWIN`,
`DESKTOPMAC`, `IOSIPAD`, `ANDROIDSECONDARY`, ...) at the byte level. It covers
Thrift framing (binary / compact / TMoreCompact), the HTTP transport and its
`x-l*` headers, LEGY transport encryption (`/enc`), event delivery (`sync` /
`fetchOps` long-poll, Square events), the HTTP/2 "streaming push" channel
(`/PUSH/1/subs`), OBS media transport, and the timeline REST gateway. It ends
with Rust implementation choices for `crates/line-protocol` and what
`crates/mocked-server` has to emulate.

Related documents:

- [line-api.md](./line-api.md): RPC semantics (which method, which struct, login flows, enums).
- [e2ee.md](./e2ee.md): Letter Sealing, media `keyMaterial` crypto, the whitepaper algorithms.
- [chrome-gateway.md](./chrome-gateway.md): the Chrome gateway surface (`CHROMEOS`, JSON + `X-Hmac`, SSE).
- [prior-art.md](./prior-art.md): what each reference project is and how far it can be trusted.

> **Status / confidence (observed 2026-12-03).**
> Primary sources are code that runs today: **linejs @ `d97c818`** (TypeScript, Dec 2026,
> default app versions DESKTOPWIN `9.7.0.3556`, DESKTOPMAC `26.2.0`, IOSIPAD `26.7.2`,
> ANDROID/ANDROIDSECONDARY `26.6.2`; its IDL is synced from the LINE Android APK, last
> extraction tested against `26.14.0`) and **CHRLINE @ `3ee3206`** (Python, 2023, LINE ~13.x era).
> LINE's own talks (LINE DEVELOPER DAY 2021) and the encryption whitepaper (v2.0 2019, v2.2
> Dec 2025) give the server-side picture. Byte layouts of standard Thrift are high confidence.
> TMoreCompact, the push frame protocol and LEGY `/enc` are reverse-engineered by third parties:
> decoder behaviour is high confidence (two independent implementations agree), the
> *meaning* of several header bytes is **[UNVERIFIED]**.
> **Live incident:** since 2026-11-18 LINE's `/enc` endpoint rejects linejs-style encrypted
> requests with an empty HTTP 404 (issue still open), while plain `/S4` and `/SYNC4` keep
> working with the same V3 tokens ([linejs#280][lj-issue-280]); the Rust port line-rs
> states LINE no longer serves `/enc` and sends plain Thrift to `legy*.line-apps.com` by
> default ([line-rs base/mod.rs L27-L44][lr-legymode]). Design for plain TLS only.
> A third Rust-relevant reference, **softnetics/line-rs @ `884203c`** (MIT, Rust 2024 port of
> linejs, Nov 2026), independently implements the same codecs, TMC reader and push client and
> is used here to cross-check (§9). **LINE for Chrome ends on 2027-01-26**
> ([ケータイ Watch, 2026-11-24][chrome-eol]), so this native surface is the only long-term target.

---

## 0. Map of the surface

```
                 +----------------------- legy.line-apps.com (LEGY = "LINE Event GatewaY") ---+
 line-daemon --->|  POST /S4 /SYNC4 /SQ1 /CH4 /AS4 /acct/... /EXT/...   Thrift over HTTPS      |
   (reqwest)     |  POST /CA5 /ECA5                                     "compact message" (!Thrift)
                 |  POST /PUSH/1/subs?m=<bitmask>   HTTP/2 long-lived stream, custom frames     |
                 |  POST /mh/api/v57/... /ext/note/... /hm/api/...       JSON (timeline/VOOM)   |
                 +-------------------------------------------------------------------------------+
                 +-- gf.line.naver.jp/enc (or <legy-host>/enc) --- LEGY-encrypted envelope -------+
                 +-- obs.line-apps.com  /r/<svc>/<sid>/<oid>[...]  media upload/download ---------+
                 +-- *.line-scdn.net  (profile., stickershop., obs.)  public CDN ------------------+
```

- LEGY ("LINE Event GatewaY") is the API gateway in front of talk-server and the other
  services; clients only talk to LEGY ([LINE DEVDAY 2021, part 1][lint-1]).
- linejs default host: `legy.line-apps.com` ([core/mod.ts L59-L63][lj-core-endpoint]).
  line-rs uses the same primary host and fails over to `legy-backup.line-apps.com`; its
  comment cites the conn-info JSON embedded in LINE for macOS 26.5 (priority 1
  `legy.line-apps.com:443`, priority 2 `legy-backup.line-apps.com:443`, both `http2` over TLS,
  `failover_threshold: 3`, static RE, **[UNVERIFIED]** live) ([line-rs session.rs L8-L17][lr-hosts]).
  CHRLINE uses older `*.line.naver.jp` hosts (`ga2`, `gwz`, `gf`, `legy-jp`, `gd2*`)
  ([config.py L6-L46][cl-config-hosts]). The client is supposed to discover servers via
  *conn-info* (`/R2` in CHRLINE's endpoint list, [config.py L86][cl-config-paths]); LINE
  describes conn-info as a per-country/per-client-version server list with an embedded
  default ([LINE DEVDAY 2021, part 1][lint-1]). **[UNVERIFIED]** wire format of `/R2`.
  Recommendation: hard-code `legy.line-apps.com` → `legy-backup.line-apps.com` failover.

### 0.1 Path → protocol table

The **trailing digit of the path selects the protocol** of the response body (and of the
request for 3/4). linejs sends `content-type: application/x-thrift` for every protocol
([request/mod.ts L268-L286][lj-getheader]); CHRLINE additionally appends `; protocol=TBINARY`
/ `TCOMPACT` ([models.py L418-L421][cl-ptype]). Because linejs never says which protocol it
uses, **[INFERENCE]** the server selects the codec by path, not by content-type.

| Path | Service / use | Request | Response | Declared exception | Source |
|---|---|---|---|---|---|
| `/S3` | TalkService | binary | binary | `TalkException` | [lj EXCEPTION_TYPES][lj-exc-types], [cl config][cl-config-paths] |
| `/S4` | TalkService (linejs default) | compact | compact | `TalkException` | [talk/mod.ts L22-L25][lj-talk-path] |
| `/S5` | TalkService | compact | **TMoreCompact** | `TalkException` | [models.py L425-L429][cl-ptype] |
| `/SYNC3` | `sync` | binary | binary | `TalkException` | [legypolling.js L13-L28][lj-legypolling] |
| `/SYNC4` | `sync` (linejs default) | compact | compact | `TalkException` | [talk/mod.ts L42-L75][lj-sync] |
| `/SYNC5` | `sync` | compact | **TMoreCompact** | `TalkException` | [TalkService.py L2716-L2724][cl-sync] |
| `/P5` | `fetchOps` (legacy long-poll) | compact | **TMoreCompact** | `TalkException` | [TalkService.py L1781-L1808][cl-fetchops] |
| `/P4`, `/NP4`, `/NP5` | polling variants | ? | ? | ? | listed only in [isLegyTalkPath][lj-legy-paths] **[UNVERIFIED]** |
| `/C5` | compact message (old) | ? | ? | — | [TMoreCompact.md][cl-tmc-md], [config.py L84][cl-config-paths] |
| `/CA5`, `/ECA5` | compact plain / E2EE message send | custom | custom | int code | [compact.ts][lj-compact] (§2.8) |
| `/SQ1` | SquareService (OpenChat) | compact | compact | `SquareException` | [square/mod.ts L10-L11][lj-square] |
| `/SQLV1` | SquareLiveTalkService | compact | compact | `SquareException`? | [lj EXCEPTION_TYPES][lj-exc-types] |
| `/CH3`, `/CH4` | ChannelService | binary / compact | same | `ChannelException` | [lj EXCEPTION_TYPES][lj-exc-types] |
| `/AS4`, `/RS4`, `/US4`, `/PFS4`, `/BUDDY4`, `/V4`, `/RE4`, `/EKBS4`, `/TSHOP4`, `/COIN4`, `/LIFF1`, `/CAPP1`, `/BP1`, `/SHOPA` | other services | compact | compact | per service | [service/*/mod.ts][lj-services] |
| `/acct/lgn/sq/v1`, `/acct/lp/lgn/sq/v1` | QR login (secondary) | compact (linejs) / binary (CHRLINE) | same | — | [login/mod.ts L665-L707][lj-login-lst], [api.py L405-L441][cl-api-qr] |
| `/api/v3p/rs`, `/api/v4p/rs` | registration/auth | v3p binary, v4p compact | same | `TalkException` | [login/mod.ts L22-L27][lj-login-rs] |
| `/EXT/...`, `/ext/...`, `/ACCT/...` | newer feature services | compact | compact | per service | [service/*/mod.ts][lj-services] |
| `/LF1`, `/Q` | login PIN long-poll (GET, JSON) | — | JSON | — | [login/mod.ts L437-L486][lj-login-lf1] |
| `/CP4` | "cancel long polling" | ? | ? | ? | [config.py L77][cl-config-paths] **[UNVERIFIED]** |

---

## 1. Thrift framing

LINE uses stock Apache Thrift message framing **without** a transport frame: the HTTP body
*is* one Thrift message (no 4-byte `TFramedTransport` length prefix on the wire; linejs only
uses `TFramedTransport` as an in-memory reader, [read.ts L114-L126][lj-read-msg]).

### 1.1 TBinaryProtocol (strict, version 1)

Spec: [thrift-binary-protocol.md][thrift-binary-spec]. All integers big-endian.

```
message  := i32(0x8001_0000 | msg_type) i32(name_len) name[name_len] i32(seq_id) struct
struct   := (u8 field_type  i16 field_id  value)*  u8(0x00 = STOP)
value    := bool:u8(0/1) | byte:i8 | i16 | i32 | i64 | double:8 bytes BE
          | binary/string: i32 len + bytes
          | list/set: u8 elem_type, i32 count, elems | map: u8 ktype, u8 vtype, i32 count, (k v)*
msg_type := 1 CALL | 2 REPLY | 3 EXCEPTION | 4 ONEWAY
TType    := 2 BOOL, 3 BYTE, 4 DOUBLE, 6 I16, 8 I32, 10 I64, 11 STRING, 12 STRUCT, 13 MAP, 14 SET, 15 LIST
```

linejs writes the header as `80 01 00 01 | 00 00 00 <len:u8> | name | 00 00 00 00`
(`seq_id` always 0) ([declares.ts L6-L15][lj-genheader]); CHRLINE does the same
([DummyProtocol.py L49-L62][cl-dummy-ser]). Worked example, `noop()` call and void reply:

```
CALL : 80 01 00 01  00 00 00 04  6e 6f 6f 70  00 00 00 00  00
       ^ver|CALL    ^name len    "noop"       ^seq_id=0    ^STOP (empty noop_args)
REPLY: 80 01 00 02  00 00 00 04  6e 6f 6f 70  00 00 00 00  00
                                                           ^STOP (noop_result: no field 0 = void)
```

Field example from linejs's tests: I64 field id 1 = `0a 00 01` + 8 BE bytes, then `00`
([write.test.ts L29-L35][lj-write-test]).

### 1.2 TCompactProtocol

Spec: [thrift-compact-protocol.md][thrift-compact-spec]. Key points:

```
message := u8 0x82 (protocol id)  u8 (msg_type << 5 | 0x01)  varint seq_id  varint name_len  name  struct
field   := u8 (delta<<4 | ctype)                     if 1 <= delta <= 15 (delta from previous fid in this struct)
         | u8 ctype, zigzag-varint i16 field_id      otherwise
ctype   := 1 BOOL_TRUE, 2 BOOL_FALSE, 3 I8, 4 I16, 5 I32, 6 I64, 7 DOUBLE, 8 BINARY, 9 LIST, 10 SET, 11 MAP, 12 STRUCT
ints    := zigzag + ULEB128 varint (i16/i32/i64); i8 = 1 raw byte; double = 8 bytes LITTLE-endian
bool    := encoded in the field header (no value byte); inside collections 1 byte
list/set:= u8 (count<<4 | ctype) if count <= 14, else u8 (0xF0 | ctype) + varint count
map     := u8 0x00 if empty, else varint count + u8 (kctype<<4 | vctype) + (k v)*
```

So CALL is `82 21 00 ...`, REPLY `82 41 00 ...`, EXCEPTION `82 61 00 ...`. linejs writes the
compact header as `82 21 00 <len:u8> name` ([declares.ts L16-L23][lj-genheader]), which is only
a valid varint for names < 128 bytes; CHRLINE writes the length as a proper varint
([DummyProtocol.py L56-L59][cl-dummy-ser]).

Worked example — `sync(SyncRequest{lastRevision=5, count=100, lastGlobalRevision=0,
lastIndividualRevision=0})` on `/SYNC4` (struct ids from
[line.thrift L10755-L10762][lj-idl-syncreq] and [L16618-L16625][lj-idl-sync-args]):

```
82 21 00 04 73 79 6e 63      header: CALL, seq 0, name "sync"
1c                           sync_args.1 (delta 1, STRUCT)  -> SyncRequest
   16 0a                     .1 lastRevision        I64  zigzag(5)   = 10
   15 c8 01                  .2 count               I32  zigzag(100) = 200
   16 00                     .3 lastGlobalRevision  I64  0
   16 00                     .4 lastIndividualRev.  I64  0
   00                        STOP SyncRequest
00                           STOP sync_args
```

Booleans inside collections: the spec says element `1`/`0`, but CHRLINE writes `0x01`/`0x02`
for collection booleans ([models.py L347-L352][cl-gen-field]) and linejs's custom compact
reader expects `1`=true/`2`=false ([compact.ts L218-L223][lj-compact-reader]). **Decoders must
accept 1 as true and both 0 and 2 as false.**

### 1.3 Results and service exceptions

Every RPC result is the standard Thrift `<method>_result` struct:

| Field | Meaning |
|---|---|
| 0 | `success` (absent for `void` methods) |
| 1 | the declared exception (`TalkException`, `SquareException`, `ChannelException`, ...) |
| other | any further declared exceptions **[UNVERIFIED]** (none seen in LINE's IDL) |

Declared exception structs ([line.thrift L3340-L3356][lj-idl-exc]):

```
exception TalkException   { 1: ErrorCode code (i32 enum); 2: string reason; 3: map<string,string> parameterMap }
exception SquareException { 1: SquareErrorCode errorCode; 2: ErrorExtraInfo errorExtraInfo; 3: string reason }
```

Compact exception reply (`MUST_REFRESH_V3_TOKEN` = 119, enum value from
[thrift.ts L268-L382][lj-errorcode]):

```
82 41 00 04 73 79 6e 63    REPLY "sync"
1c                         sync_result.1 (STRUCT) = TalkException
   15 ee 01                .1 code   I32 zigzag(119) = 238
   18 01 78                .2 reason BINARY "x"
   1b 00                   .3 parameterMap MAP (empty)
   00                      STOP TalkException
00                         STOP sync_result
```

Rules the reference clients apply (and we should copy):

- "Field 0 missing but other fields present" ⇒ error; "no fields" ⇒ void success; `false`,
  `0`, `""` in field 0 are valid results ([request/mod.ts L184-L189][lj-field0];
  tests [mod.test.ts][lj-request-test]).
- The exception struct type is chosen **by path** (`/S*`, `/SYNC*`, `/api/v3p/rs` →
  TalkException; `/CH*` → ChannelException; `/SQ1` → SquareException; `/LIFF1` →
  LiffException) ([request/mod.ts L33-L45][lj-exc-types]). CHRLINE generalises to
  `code=fid1, message=fid2, metadata=fid3` with per-service overrides
  ([thrift.py L8-L12, L110-L135][cl-thrift-binary-x]).
- A message of type `EXCEPTION` (3) carries a `TApplicationException {1: string message,
  2: i32 type}`; neither client special-cases it — it shows up as "no field 0" and is treated
  as an error. **[INFERENCE]** treat it as a transport-level protocol error.
- Some endpoints put a bare scalar into field 1 (CHRLINE raises if field 1 is an I32 in
  compact / STRING in binary, [thrift.py L472-L483][cl-thrift-compact-x]). Decode field 1
  generically before interpreting it.
- `MUST_REFRESH_V3_TOKEN` (119) ⇒ refresh the V3 token and retry once
  ([request/mod.ts L222-L258][lj-refresh]; CHRLINE uses code 119 too, [models.py L650-L655][cl-errors]).
  `NOT_AUTHORIZED_DEVICE` (8) ⇒ logged out ([request/mod.ts L235-L239][lj-refresh]).
  CHRLINE also treats reasons `EXPIRED`, `REVOKE`, `LOG_OUT`,
  `AUTHENTICATION_DIVESTED_BY_OTHER_DEVICE`, `DEVICE_LOSE`, `IDENTIFY_MODIFIED`,
  `V3_TOKEN_CLIENT_LOGGED_OUT`, `DELETED_ACCOUNT`, `suspended*` as logout
  ([models.py L632-L657][cl-errors]). Error-code semantics live in [line-api.md](./line-api.md).

### 1.4 Encoder quirks seen in the references (do not copy blindly)

| Quirk | Where | Consequence for us |
|---|---|---|
| linejs appends one extra `0x00` after the args struct's STOP | [write.ts L9-L37][lj-writethrift] (`_writeStruct` already wrote STOP, L35 adds another) | LEGY tolerates a trailing byte **[INFERENCE]**; we emit exactly one STOP (as CHRLINE does, [DummyProtocol.py L60][cl-dummy-ser]). |
| Strings that are not valid UTF-8 are returned as raw bytes | [read.ts L57-L63][lj-read-msg], [tmc.ts L272-L286][lj-tmc-readstring] | Decode `string` as bytes; validate UTF-8 lazily (E2EE `chunks` are binary in a `list<string>`). |
| Message ids are `string` in the IDL (`Message.4: string id`) but numeric | [line.thrift L7604-L7625][lj-idl-message] | Keep ids as decimal strings or `i64` newtype with string wire form; TMoreCompact encodes them as numeric deltas (§2.4). |
| I64 above 2^53 corrupted by a JS library bug (fixed) | [write.ts L137-L158][lj-writethrift], [write.test.ts][lj-write-test] | Irrelevant in Rust, but keep the test vector `618946633287860670` → `08 96 f0 af 04 0c 01 be`. |
| Unknown TTypes 16/17 accepted by the linejs generic reader | [read.ts L102-L107][lj-read-msg] | Only TMoreCompact produces them (§2). Standard decoders must `skip()` unknown fields, never fail. |

---

## 2. TMoreCompact ("TMC") and the compact message endpoints

### 2.1 What, where, and can we avoid it?

- TMoreCompact is a LINE-specific **response** encoding that replaces per-field type
  bytes with a Huffman-coded type stream, replaces field-id deltas with presence bitmaps,
  deduplicates MIDs through a string table and delta-encodes numeric string ids
  ([CHRLINE TMoreCompact.md][cl-tmc-md]).
- CHRLINE (2023, Android 11.2.2 era): "used in `/P5` and `/C5` for two functions,
  **fetchOps** and **sendMessage**" ([TMoreCompact.md L8-L10][cl-tmc-md]); CHRLINE also reads
  TMC from `/SYNC5` and `/S5` ([TalkService.py L2716-L2724][cl-sync], [models.py L425-L429][cl-ptype]).
- **Requests are plain TCompact.** CHRLINE's serializer emits `82 21 00 <name>` for protocol
  "5" as well ([DummyProtocol.py L56-L59][cl-dummy-ser]). Neither linejs nor CHRLINE has a
  TMC encoder.
- Push channel: sign-on responses for Talk `sync` (push service 5/8) are parsed as TMC first
  by linejs and as TMC unconditionally by CHRLINE ([connManager.ts L299-L326][lj-cm-signon];
  [connManager.py L254-L256][cl-cm-signon]).
- **Avoidable for RPC**: use `/S4` and `/SYNC4` (linejs's defaults, working as of
  2026-11-18 per [linejs#280][lj-issue-280]). **Not avoidable if we use push for Talk events**
  — so the decoder is required for the push path. linejs falls back to plain compact when TMC
  parsing fails ([connManager.ts L318-L325][lj-cm-signon]).

### 2.2 Byte layout

```
offset 0      3 bytes   prefix — skipped by both decoders. Meaning [UNVERIFIED]
                        (hypothesis: compact-style protocol id / version+type / seq id).
                        A 4-byte body is rejected as "Invalid data ... (code: 20)".
offset 3      varint H  length of the type-stream header in bytes
              H bytes   Huffman-coded type stream (MSB-first bit order)
              varint N  number of string-table entries
              N × 17    entry = 1 ASCII byte (MID type letter, e.g. 'u','c','r')
                                + 16 raw bytes rendered as 32 lowercase hex chars
                        → 33-char MID string such as "u0123...ef"
              varint B  top-level field bitmap of the *_result struct:
                        1 → field 0 (success), 2 → field 1 (exception); anything else = error
              value     the field's value, type taken from the type stream
```

Sources: [tmc.ts L288-L337][lj-tmc-header] (header), [L231-L243][lj-tmc-strtab] (string table),
[L85-L114][lj-tmc-body] (body); identical logic in CHRLINE
[thrift.py L804-L835, L769-L777, L641-L677][cl-tmc].

### 2.3 The type stream

The type stream is a pre-order list of the TType of **every value that is not a list/set
element or map key/value**: each struct field consumes the next type; the top-level result
field consumes the first one ([tmc.ts L340-L344][lj-tmc-nexttype]). Prefix code
([tmc.ts L379-L396][lj-tmc-huffman], [thrift.py L867-L882][cl-tmc]):

| Code (bits, MSB first) | TType | Meaning |
|---|---|---|
| `00` | 10 | I64 |
| `01` | 8 | I32 |
| `100` | 17 | string → index into string table (MID) |
| `111` | 16 | string → zigzag delta of a numeric id |
| `1011` | 2 | BOOL |
| `1100` | 15 | LIST |
| `1101` | 12 | STRUCT |
| `10100` | 11 | STRING / BINARY |
| `1010101` | 14 | SET |
| `1010110` | 13 | MAP |
| `1010111` | 6 | I16 (code exists; neither decoder implements an I16 value → treat as compact zigzag varint **[INFERENCE]**) |
| `10101000` | 4 | DOUBLE |
| `10101001` | 3 | BYTE |

The code is complete and prefix-free. Decoding walks a 512-slot binary tree where bit 0 →
`2n+1`, bit 1 → `2n+2`; a non-zero slot emits a type and resets to the root. Trailing padding
bits in the last byte may decode to spurious types that are never consumed (padding value
**[UNVERIFIED]**; our worked example uses zero bits).

### 2.4 Value encodings

| TType | Encoding | Source |
|---|---|---|
| 2 BOOL | varint, non-zero = true | [tmc.ts L129-L132][lj-tmc-values] |
| 3 BYTE | 1 raw byte | L133-L137 |
| 4 DOUBLE | 8 bytes little-endian | L138-L141 |
| 8 I32, 10 I64 | zigzag varint | L142-L149 |
| 11 STRING | varint length + bytes | L150-L152 |
| 12 STRUCT | varint **bitmap** (bit *i* set ⇒ field id *i* present, ascending), then each present field's value with the next type from the stream. No STOP byte. | L153-L163, [L246-L261][lj-tmc-bitmap] |
| 13 MAP | varint size; if size > 0: 1 byte `kctype<<4 \| vctype` (compact type ids), then k/v pairs decoded with those types | L164-L181 |
| 14 SET / 15 LIST | standard compact collection header (`count<<4 \| ctype`, `0xF_` + varint count); elements decoded with the header's type | L182-L201 |
| 16 | zigzag varint delta; `value = previous + delta` (accumulator starts at 0 per message), rendered as decimal string | L202-L209 |
| 17 | varint index into the string table | L210-L218 |

Compact→TType mapping for map/list headers: `1,2→BOOL, 3→BYTE, 4→I16, 5→I32, 6→I64,
7→DOUBLE, 8→STRING, 9→LIST, 10→SET, 11→MAP, 12→STRUCT` ([tmc.ts L420-L434][lj-tmc-ctype]).

Consequences (all **[INFERENCE]** from the decoders):

- Collection elements never use types 16/17, so `list<string>` of MIDs is sent as plain
  strings; only struct *fields* get MID/ID compression.
- Structs nested in lists still consume the type stream for their fields.
- The bitmap is a varint, so field ids ≥ 32 are possible; linejs computes `1 << bit` in 32-bit
  JS integers ([tmc.ts L246-L261][lj-tmc-bitmap]) and would break for ids ≥ 31. Use `u64`
  (or `u128` if a struct has field id ≥ 64; the largest field id in `Operation` is 20 and in
  `Message` 27, [line.thrift L8293-L8304][lj-idl-op], [L7604-L7625][lj-idl-message]).
- The top-level bitmap value `1` (field 0) and `2` (field 1) are accepted; linejs has a dead
  branch for field 5 ([tmc.ts L85-L114][lj-tmc-body]).

### 2.5 Decoder (Rust-flavoured pseudocode)

```rust
struct Tmc<'a> { buf: &'a [u8], pos: usize, types: Vec<u8>, ti: usize,
                 strtab: Vec<String>, last_id: i128 }

fn decode_result(buf: &[u8]) -> Result<Value> {
    if buf.len() == 4 { return Err(Invalid(20)) }
    let mut r = Tmc { buf, pos: 3, ..Default::default() };      // skip 3-byte prefix
    let h = r.varint()? as usize;
    r.types = huffman_decode(&buf[r.pos..r.pos + h]); r.pos += h; // §2.3
    for _ in 0..r.varint()? {                                     // string table
        let tag = buf[r.pos] as char;
        r.strtab.push(format!("{tag}{}", hex(&buf[r.pos + 1..r.pos + 17]))); r.pos += 17;
    }
    match r.varint()? {                                           // *_result bitmap
        0 => Ok(Value::Void),
        1 => { let t = r.next_type(); Ok(Value::Success(r.value(t)?)) }
        2 => { let t = r.next_type(); Ok(Value::Exception(r.value(t)?)) }
        b => Err(UnexpectedResultBitmap(b)),
    }
}

fn value(&mut self, t: u8) -> Result<Value> { Ok(match t {
    2  => Value::Bool(self.varint()? != 0),
    3  => Value::I8(self.byte()? as i8),
    4  => Value::F64(f64::from_le_bytes(self.take::<8>()?)),
    6 | 8 | 10 => Value::Int(unzigzag(self.varint()?)),
    11 => Value::Bytes(self.len_prefixed()?),
    12 => { let bm = self.varint()?; let mut s = Struct::new();
            for fid in (0..64).filter(|i| bm >> i & 1 == 1) {
                let ft = self.next_type(); s.insert(fid as i16, self.value(ft)?); }
            Value::Struct(s) }
    13 => { let n = self.varint()?; if n == 0 { Value::Map(vec![]) } else {
            let kv = self.byte()?; let (k, v) = (ctype(kv >> 4)?, ctype(kv & 15)?);
            Value::Map((0..n).map(|_| Ok((self.value(k)?, self.value(v)?))).collect::<Result<_>>()?) } }
    14 | 15 => { let h = self.byte()?; let mut n = (h >> 4) as u64;
            if n == 15 { n = self.varint()? } let et = ctype(h & 15)?;
            Value::List((0..n).map(|_| self.value(et)).collect::<Result<_>>()?) }
    16 => { self.last_id += unzigzag(self.varint()?) as i128; Value::Str(self.last_id.to_string()) }
    17 => { let i = self.varint()? as usize;
            Value::Str(self.strtab.get(i).cloned().ok_or(BadStrIndex(i))?) }
    _  => return Err(UnknownType(t)),
})}
```

The output is the same dynamic `Value` tree as the standard decoders produce, so typed
structs can be built from it with the same `FromValue` code (§9.1).

### 2.6 Worked example (verified by running a port of the decoder)

A reply whose `success` is a `Message {1: from = MID, 4: id = "1000", 5: createdTime =
1700000000000, 10: text = "hi"}`. Type stream (pre-order): `12, 17, 16, 10, 11`.

```
bits  : 1101 100 111 00 10100 | 0000000 (padding)  -> d9 ca 00
bytes : 00 00 00                     3-byte prefix (unknown meaning; zeros here)
        03                           H = 3
        d9 ca 00                     type stream: STRUCT, MID, ID-DELTA, I64, STRING, (pad)
        01                           N = 1 string-table entry
        75 00 01 02 03 04 05 06 07 08 09 0a 0b 0c 0d 0e 0f
                                     -> "u000102030405060708090a0b0c0d0e0f"
        01                           result bitmap: field 0 (success)
        b2 08                        struct bitmap 1074 = bits {1,4,5,10}
        00                           f1  type 17: string-table[0]
        d0 0f                        f4  type 16: zigzag 2000 -> +1000 -> "1000"
        80 a0 ab fe f9 62            f5  type 10: zigzag varint -> 1700000000000
        02 68 69                     f10 type 11: "hi"
decoded: {1: "u000102030405060708090a0b0c0d0e0f", 4: "1000", 5: 1700000000000, 10: "hi"}
```

### 2.7 TMC encoder

None exists in any reference. `mocked-server` needs one to emit realistic push/`/SYNC5`
responses (§10); it is the exact inverse of §2.5 (collect the type stream in pre-order while
writing values, then Huffman-encode it and prepend). Round-trip property tests
(`decode(encode(v)) == v`) are the only correctness check available, plus any recorded
real responses.

### 2.8 Compact message endpoints `/CA5` and `/ECA5` (not Thrift)

Fast-path message send used by linejs `sendCompactMessage` ([compact.ts][lj-compact],
[talk/mod.ts L183-L288][lj-compact-send]):

```
request body (POST /CA5 plain, /ECA5 E2EE), headers = normal headers + "x-lai: <seqId>"
  u8      msgType      2 = plain text, 5 / 6 = E2EE (Letter Sealing)
  u8      midType      'u'→0, 'r'→1, 'c'→2 (others unsupported)
  varint  zigzag(i32 seqId)          (same value as x-lai)
  16      raw MID bytes (hex part of the 33-char MID)
  plain:  varint len + text, text = UTF-8 with BOM EF BB BF, or UTF-16LE with BOM FF FE,
          whichever is shorter; then u8 suffix (0)
  E2EE :  u8 2 (E2EE version), then 3 × (varint len + bytes) = salt, ciphertext, nonce,
          then zigzag varint senderKeyId, zigzag varint receiverKeyId
response body
  u8 1 (true)  → zigzag i32 seqId, zigzag i64 messageId, zigzag i64 createdTime(ms)
  u8 2 (false) → zigzag i32 error code (82/99 ⇒ retry as E2EE; 119 ⇒ refresh token)
```

Test vectors ([compact.test.ts L26-L57][lj-compact-test]):
plain `"hi"` to `u000…00`, seq 0 = `02 00 00 <16×00> 05 ef bb bf 68 69 00`; E2EE example with
key ids 150 / −1 ends in `ac 02 01`. Chunk semantics belong to [e2ee.md](./e2ee.md).

---

## 3. HTTP transport

### 3.1 Request headers (plain RPC)

linejs's complete header set for every Thrift RPC ([request/mod.ts L268-L286][lj-getheader],
`x-line-application`/`user-agent` built at [L47-L53][lj-reqclient-ctor]):

| Header | Value | Notes |
|---|---|---|
| `Host` | endpoint host | |
| `accept` | `application/x-thrift` | REST endpoints reject this; use `application/json` there ([moa.md L90-L93][lj-moa-doc]) |
| `content-type` | `application/x-thrift` | CHRLINE: `application/x-thrift; protocol=TBINARY\|TCOMPACT` |
| `user-agent` | `Line/<appVersion>` | e.g. `Line/9.7.0.3556` (linejs default). line4linux-rs copies the **current official LINE for Windows** values, tracked via its `update_info.json` (owner decision 2026-12-03; details in [line-api.md](./line-api.md)) |
| `x-line-application` | `<DEVICE>\t<appVersion>\t<systemName>\t<systemVersion>` | TAB-separated, e.g. `DESKTOPWIN\t9.7.0.3556\tWINDOWS\t10.0.0-NT-x64` ([devices.ts L28-L65][lj-devices]). Ours: `DESKTOPWIN` + official Windows client version/system values; never a primary type (ANDROID/IOS) |
| `x-line-access` | access token | omitted before login; QR-login long-polls put the QR session id here ([login/mod.ts L683-L694][lj-login-lst]) |
| `x-lal` | `ja_JP` | language/locale. CHRLINE: `zh-Hant_TW` |
| `x-lpv` | `1` | "protocol version"; enables status wrapping (§3.3) |
| `x-lhm` | `POST` (or `GET`) | "HTTP method" hint; LEGY JSON GET endpoints are called with `x-lhm: GET` |
| `accept-encoding` | `gzip` | (`gzip, deflate` on `/enc`) |
| `x-lai` | seq id | only `/CA5`/`/ECA5` ([talk/mod.ts L245-L248][lj-compact-send]) |
| `x-lst` | long-poll server timeout in ms | e.g. `150000` on QR long-polls ([api.py L426-L428][cl-api-qr]); linejs uses `intervalMs` (default 30000) and a client timeout of `intervalMs + 5000` ([login/mod.ts L683-L694][lj-login-lst]) |
| `x-las` / `x-lam` / `x-lac` | `F`/`B` (foreground/background), `w`/`m` (wifi/mobile), carrier code | CHRLINE on `/P5` fetchOps only ([TalkService.py L1790-L1798][cl-fetchops]) — optional |

Request bodies are never compressed. Sequence numbers (`reqSeq`, `x-lai`) must be
**persisted and monotonically increasing per account** across restarts; linejs serialises and
persists them ([core/mod.ts L229-L254][lj-reqseq]), CHRLINE too ([models.py L669-L677][cl-reqid]).
(Semantics → [line-api.md](./line-api.md).)

### 3.2 Response headers worth handling

| Header | Meaning | Source |
|---|---|---|
| `x-line-next-access` | rotated access token; **replace the stored token immediately** (any response, any path) | [request/mod.ts L160-L163][lj-next-access], [models.py L534-L537][cl-resp-headers] |
| `x-lc` | real status code when `x-lpv: 1` (§3.3) | [X-LS.md L45-L56][cl-xls-md], [models.py L522-L527][cl-resp-headers] |
| `x-ls` | LEGY session/header-cache key (§3.5) | [X-LS.md][cl-xls-md] |
| `x-obs-oid`, `x-obs-hash`, `x-obs-content-type`, `x-obs-debug-*` | OBS upload results (§7) | [models.py L539-L552][cl-resp-headers] |
| `x-line-message-gid` | OBS multi-image group id | [object.py L285][cl-obs-multi] |
| `server: legy`, `x-lcr`, `x-line-http` (e.g. `P,LP,HC`), `x-lts`, `x-le` | gateway diagnostics, meaning **[UNVERIFIED]** | [linejs#280][lj-issue-280], [models.py L539-L552][cl-resp-headers] |

### 3.3 Status wrapping (`x-lpv`, `x-lc`) and HTTP statuses

- With `x-lpv: 1` LEGY "always answers 200 OK and puts the real status in `x-lc`"
  ([X-LS.md L45-L56][cl-xls-md]). CHRLINE rejects a 200 whose `x-lc` is not in the expected
  set ([models.py L522-L527][cl-resp-headers]); on `/enc` the inner `x-lc` replaces the HTTP
  status ([legy.ts L87-L101][lj-legy-fetch]).
- Plain HTTP statuses observed in the wild:
  - `200` + Thrift body: normal (exceptions are inside the body, §1.3).
  - `410 Gone` with empty body: **idle long-poll** on `/SYNC4` ("the usual idle 410",
    [linejs#280][lj-issue-280]); CHRLINE returns "no result" on 410
    ([models.py L663-L664][cl-errors]). Re-poll immediately.
  - `400/401/403`: CHRLINE treats as logged out ([models.py L661-L662][cl-errors]); an
    unauthenticated `/S4` returns `403` ([linejs#280][lj-issue-280]).
  - `404` empty body from `server: legy` on `/enc`: gateway rejection (incident since
    2026-11-18, [linejs#280][lj-issue-280]).
  - Non-Thrift error pages (e.g. 503 HTML): linejs reports "unparsable response" without
    logging headers/body because `x-line-next-access` would leak ([mod.test.ts][lj-request-test]).
    **Never log `x-line-access`, `x-line-next-access` or OBS URLs with tokens.**

### 3.4 HTTP version and connection reuse

- LINE's servers speak HTTP/1.1 and HTTP/2 (TLS, ALPN). LEGY moved from SPDY to HTTP/2; in
  2021 85 % of connections used HTTP/2 and 93 % TLS ([LINE DEVDAY 2021 part 1][lint-1],
  [part 2][lint-2]); whitepaper v2.2 states the main protocol is HTTP/2 and SPDY plus the old
  transport encryption are deprecated ([whitepaper v2.2, "Client-to-Server Transport
  Encryption"][wp-22]).
- linejs uses **HTTP/1.1 keep-alive** for ordinary RPC (undici `allowH2: false`) and an
  **HTTP/2** dispatcher only for push ([core/mod.ts L136-L137][lj-core-fetch],
  [node_fetch.ts L13-L41][lj-node-fetch]); CHRLINE uses httpx with `http2=True` for plain RPC
  and HTTP/1.1 for `/enc` ([api.py L74-L77][cl-api-headers], [server.py L60-L67][cl-server]).
  line-rs builds **two reqwest clients**: `http1_only()` for RPC/REST/OBS and a default
  (ALPN `h2`) client for push, because "LEGY answers some REST paths (e.g. `/kp`) differently
  over h2" ([line-rs base/mod.rs L182-L203][lr-clients]).
  Recommendation: follow linejs/line-rs — an HTTP/1.1 keep-alive pool for RPC, REST and OBS,
  and a separate HTTP/2 client used only for push (§6). HTTP/2 for Thrift RPC is possible
  (CHRLINE) but is not what the current references exercise.
- A pending long-poll occupies one HTTP/1.1 connection or one HTTP/2 stream; size pools so
  RPCs never queue behind `/SYNC4`.

### 3.5 `X-LS` (LEGY session / header cache)

CHRLINE documents `x-ls`: after one request with `X-Line-Access` on a connection the server
returns `x-ls: <id>`; later requests on the **same connection** may send `x-ls` instead of the
auth headers; a new connection invalidates it ([X-LS.md][cl-xls-md]). This is LEGY's SPDY-era
"header cache" ([SPDY in LINE part 2][spdy-2]). LINE says the HTTP/2 stack replaced it with
HPACK and no longer uses it ([LINE DEVDAY 2021 part 1][lint-1]). **Do not implement X-LS**; it
ties requests to a single connection and gains nothing over HPACK. CHRLINE ignores the header
([models.py L539-L552][cl-resp-headers]).

### 3.6 Long-poll timeouts

| Call | Client timeout | Server hint | Source |
|---|---|---|---|
| `sync` on `/SYNC4` | 180 s (`longTimeout`) | none sent; idle ⇒ 410, after 110 s (live 2026-12-11: 8 of 8 idle polls) | [core/mod.ts L181-L184][lj-core-timeouts], [talk/mod.ts L42-L75][lj-sync], [linejs#280][lj-issue-280], [live test][live-50] |
| `sync` on `/SYNC5` | 180 s | none | [TalkService.py L2717-L2724][cl-sync] |
| `fetchOps` on `/P5` | 110 s | `x-lst: 110000` (commented out) | [TalkService.py L1790-L1808][cl-fetchops] |
| QR / PIN verification long-poll | `x-lst` + 5 s | `x-lst: 150000` (CHRLINE) / 30000 (linejs) | [api.py L415-L441][cl-api-qr], [login/mod.ts L675-L707][lj-login-lst] |
| other RPC | 30 s | — | [core/mod.ts L181-L184][lj-core-timeouts] |

`/SYNC4` is a server-held long-poll (LINE describes `fetchOps` as LEGY-held long-polling that
is answered when talk-server publishes new operations, [LINE DEVDAY 2021 part 1][lint-1]).
The server holds an idle poll for 110 s and then answers `410` (live 2026-12-11,
`DESKTOPWIN`, [issue #50][live-50]). A new operation ends the hold at once.

### 3.7 Compression

Clients advertise `accept-encoding: gzip` ([request/mod.ts L278][lj-getheader]); responses
may be gzip-encoded. Our workspace reqwest already enables `gzip, brotli, zstd, deflate`; let
reqwest add `Accept-Encoding` itself (do not set it manually) so its transparent decompression
stays active. `crates/line-protocol/tests/legy.rs` checks that `LegyTransport` requests carry
an `accept-encoding` with `gzip` (2026-12-10); that reqwest decompresses a gzip response is
still **[INFERENCE: reqwest behaviour]**, not exercised by a test.

---

## 4. LEGY transport encryption (`/enc`)

### 4.1 What clients implement

Not the whitepaper's protocol (§4.6), but a simpler envelope that wraps one RPC in one
encrypted POST to `https://gf.line.naver.jp/enc` (or `<legy-host>/enc`)
([legy.ts L17-L31][lj-legy-consts]; CHRLINE [models.py L36-L49, L162-L235, L482-L517][cl-legy]):

```
Key setup (once per client instance):
  aes_key  = random 16 bytes
  x-lcs    = "0008" || base64( RSA-OAEP(SHA-1, MGF1-SHA-1)( LINE_RSA_PUB_0008, aes_key ) )
             ("0008" = server key version; CHRLINE also knows 0001 (RSA-1024, le=1),
              0004/0005/0007 with different public keys, models.py L162-L184)
  IV       = 4e 09 48 3e 38 f5 ff 72 80 12 7b 9e fb 5c 2d 33   (fixed, for every message)

Request:
  inner    = u16 total_len ‖ u16 count ‖ count × (u16 klen ‖ key ‖ u16 vlen ‖ value)
             with headers { "x-lt": <access token>, "x-lpqs": <path+query, e.g. "/S4"> }
             (total_len = length of everything after the first u16)
  plain    = [le as u8 if le & 4] ‖ inner ‖ thrift_request_body
  body     = AES-128-CBC-PKCS7(aes_key, IV, plain) ‖ [legy_mac(aes_key, ciphertext) if le & 2]
  POST /enc   headers: x-line-application, x-le: 7, x-lap: 5, x-lpv: 1, x-lcs,
              user-agent, content-type: application/x-thrift, x-lal, x-lhm: POST,
              accept, accept-encoding: gzip, deflate, connection: keep-alive
              (no x-line-access on the outer request: the token is inside, legy.test.ts L35-L49)

Response (non-empty body):
  plain    = AES-128-CBC decrypt (see trick below), strip PKCS7
  [skip 1 byte if le & 4] ‖ inner response headers (same TLV format; contains x-lc,
  possibly x-line-next-access, ...) ‖ thrift response body
  status   = inner x-lc if present and != "200", else outer status
```

Response decrypt trick used by both clients: append PKCS7 padding to the *ciphertext*,
decrypt without padding, drop the last 16 plaintext bytes, then PKCS7-unpad
([legy.ts L143-L149][lj-legy-crypto]; [models.py L228-L235][cl-legy]). This silently discards
a trailing 4-byte MAC when the body length is `16k + 4` (**[INFERENCE]**: responses carry the
same xxHash trailer; neither client verifies it).

`legy_mac` is an HMAC-shaped construction over **xxHash32** (seed 0), output big-endian:

```
ipad = key ^ 0x36 (16 bytes), opad = key ^ 0x5c
inner = xxh32(ipad ‖ ciphertext)            -> 4 bytes BE
mac   = xxh32(opad ‖ inner_be_bytes)        -> 4 bytes BE, appended to the body
```

([legy.ts L237-L251][lj-legy-mac]; CHRLINE computes the same via `xxhash.xxh32` with the
`^0x5c` / `^0x5c^0x6a` trick, [models.py L273-L288][cl-legy]; test vector:
`xxh32("") = 0x02cc5d05`, [legy.test.ts L12-L14][lj-legy-test]; a request body length is
`16k + 4`, [legy.test.ts L46-L48][lj-legy-test].)

`x-le` flag bits as used by clients: `4` = prefix `le` byte inside plaintext, `2` = append MAC;
`1` and `16` (CHRLINE default `le = "18"`) **[UNVERIFIED]**. `x-lap: 5` meaning **[UNVERIFIED]**.

### 4.2 When is it used / required?

- linejs `legy.encrypted: "auto"` (default) routes **Talk paths** (`/S3 /S4 /V4 /SYNC3 /SYNC4
  /P4 /P5 /NP4 /NP5 /C5 /CA5 /ECA5`) through `/enc` when the token is a JWT (V3 token),
  a "primary" token or an Android auth key; other paths and legacy opaque tokens go plain
  ([request/mod.ts L292-L316][lj-legy-paths], [auth_token.ts L50-L71][lj-auth-token]).
  Note: in `/enc` the `x-lt` value for an auth key is a derived "primary access token"
  (`mid:base64("iat: …\n").base64(HMAC-SHA1(authKey, …))`, [auth_token.ts L110-L119][lj-auth-token]);
  token semantics → [line-api.md](./line-api.md).
- **It is optional in practice and currently unusable**: during the `/enc` outage,
  `legy: { encrypted: false }` with the same DESKTOPWIN / ANDROIDSECONDARY V3 tokens worked
  for `/S4` (`getProfile`, E2EE `sendMessage`) and `/SYNC4` ([linejs#280, comments of
  2026-11-18][lj-issue-280]). The maintainers' advice is to disable it ([same issue,
  2026-11-22][lj-issue-280]); the issue is still open on 2026-12-03.
- line-rs (Nov 2026) makes plain TLS the default (`LegyMode::Auto` = `Never`) and keeps `/enc`
  only behind `LegyMode::Always`, documenting that "LINE stopped serving it in November 2026:
  every request answers 404. The Android app sends Thrift straight to the LEGY host over TLS"
  ([line-rs base/mod.rs L27-L44][lr-legymode]; its request path picks `/enc` only for
  `Always`, [request/mod.rs L416-L430][lr-request]). line-rs attributes the gateway to the old
  Chrome extension; linejs and CHRLINE used it for Android/desktop device types too, so treat
  that attribution as **[UNVERIFIED]**.
- **Status for line4linux-rs: not required; do not implement for the MVP.**
- Push (`/PUSH`), OBS and JSON REST endpoints never use `/enc` in any client.

### 4.3 Security note

The envelope uses one AES key per client instance, a **fixed public IV** and a
non-cryptographic MAC (xxHash32). It is weaker than TLS and adds nothing on top of TLS
(which `/enc` is carried over anyway). It is documented here only so the protocol can be
recognised in captures and re-added if LINE ever requires it; line4linux-rs does not implement it.

### 4.4 Whitepaper comparison (summary; crypto details → [e2ee.md](./e2ee.md))

| | Whitepaper v1.0/v2.0 "LEGY encryption" | What clients implement (`/enc`) |
|---|---|---|
| Transport | SPDY 2.0 frames over plain TCP | HTTPS POST (TLS) to `/enc` |
| Key exchange | 0-RTT-style handshake: client ephemeral secp256k1 ECDH against a static server key, server ephemeral key, ECDSA-signed state, HKDF ("legy temp key", "legy fs key") | client-chosen AES-128 key wrapped with RSA-OAEP to a static RSA key (`x-lcs`) |
| Cipher | AES-128-GCM, nonce = (marker ‖ seq) ⊕ iv | AES-128-CBC, fixed IV, xxHash32 MAC |
| Forward secrecy | yes (after server hello) | no |
| Scope | SPDY data frames only | body + sensitive headers moved inside (`x-lt`, `x-lpqs`) |

Sources: [whitepaper v2.0 §3][wp-20], [LINE DEVDAY 2021 part 1][lint-1] ("only the body and
some sensitive headers are encrypted; Wi-Fi clients usually use TLS, mobile-network clients
LEGY Encryption"), [whitepaper v2.2][wp-22] (SPDY and the old transport encryption are
deprecated; HTTP/2 + TLS 1.2/1.3). **[INFERENCE]** `/enc` is a compatibility path from the
HTTP/1.1 era; its long-term availability is uncertain (see the 2026-11-18 outage).

---

## 5. Event delivery: `sync`, `fetchOps`, Square events

### 5.1 `sync` (current Talk event feed)

IDL ([line.thrift L10755-L10797, L8076-L8124, L5237-L5240, L8463-L8467, L16618-L16625][lj-idl-syncreq];
obfuscated names from the APK: `Pb1_X7` = SyncResponse, `Pb1_C13154r6` = Operation,
`Pb1_J4` = SyncReason):

```
sync_args      { 1: SyncRequest request }
SyncRequest    { 1: i64 lastRevision; 2: i32 count; 3: i64 lastGlobalRevision;
                 4: i64 lastIndividualRevision; 5: SyncReason fullSyncRequestReason;
                 6: map<i32,i64> lastPartialFullSyncs }
SyncReason     { OTHER=0, INITIALIZATION=1, PERIODIC_SYNC=2, MANUAL_SYNC=3, LOCAL_DB_CORRUPTED=4 }
sync_result    { 0: SyncResponse success; 1: TalkException e }
SyncResponse   { 1: OperationResponse operationResponse;
                 2: FullSyncResponse fullSyncResponse;
                 3: PartialFullSyncResponse partialFullSyncResponse }     // union-like: one set
OperationResponse { 1: list<Operation> operations; 2: bool hasMoreOps;
                    3: TGlobalEvents globalEvents; 4: TIndividualEvents individualEvents }
TGlobalEvents     { 1: map<i32, GlobalEvent> events; 2: i64 lastRevision }
TIndividualEvents { 1: set<i32> events;              2: i64 lastRevision }
FullSyncResponse  { 1: set<i32> reasons; 2: i64 nextRevision }
PartialFullSyncResponse { 1: map<i32,i64> targetCategories }
Operation      { 1: i64 revision; 2: i64 createdTime; 3: OpType type; 4: i32 reqSeq;
                 5: string checksum; 7: OpStatus status; 10: string param1;
                 11: string param2; 12: string param3; 20: Message message }
```

Paths: `/SYNC4` (compact), `/SYNC3` (binary), `/SYNC5` (TMC response). CHRLINE only uses
`sync` for device types in `SYNC_SUPPORT = [IOS, IOSIPAD, ANDROID, CHROMEOS]` and `fetchOps`
otherwise ([config.py L133-L134][cl-config-sync], [poll.py L12-L23][cl-poll]); linejs uses
`sync` for every device including DESKTOPWIN ([talk/mod.ts L42-L75][lj-sync]) and it works
for DESKTOPWIN as of 2026-11 ([linejs#280][lj-issue-280]).

### 5.2 `fetchOps` (legacy)

`list<Operation> fetchOps(2: i64 localRev, 3: i32 count, 4: i64 globalRev, 5: i64 individualRev)`
([chrline.thrift L7689][lj-idl-fetchops], [CHRLINE-Thrift TalkService.thrift L41][ct-fetchops]),
sent to `/P5` with a TMC response, 110 s timeout ([TalkService.py L1781-L1829][cl-fetchops]).
Revisions for the global/individual streams arrive in an `END_OF_OPERATION` op (type 0):
`param1 = individualRev`, `param2 = globalRev`, each to be cut at the first `\x1e`
([TalkService.py L1811-L1823][cl-fetchops]). Prefer `sync`.

### 5.3 Revision bookkeeping

State per account (all `i64`): `revision` (a.k.a. localRev / lastRevision), `globalRev`,
`individualRev`, plus `lastPartialFullSyncs: map<i32,i64>` **[INFERENCE: needed only if
partial full syncs are handled]**.

```rust
loop {
    let resp = sync(SyncRequest { last_revision: st.revision, count: 100,
        last_global_revision: st.global_rev, last_individual_revision: st.individual_rev,
        full_sync_request_reason: st.pending_reason.take(),
        last_partial_full_syncs: st.partial.clone_nonempty() }).await;
    match resp {
        Err(Http410) => continue,                       // idle long-poll
        Err(e) => { backoff(e).await; continue }
        Ok(SyncResponse { operation_response: Some(o), .. }) => {
            let max_rev = o.operations.iter().map(|op| op.revision).max();
            db.tx(|tx| {                                 // apply + advance cursor atomically
                for op in &o.operations { apply(tx, op)?; }
                if let Some(r) = max_rev { st.revision = st.revision.max(r) }
                if let Some(g) = o.global_events.and_then(|g| g.last_revision) { st.global_rev = g }
                if let Some(i) = o.individual_events.and_then(|i| i.last_revision) { st.individual_rev = i }
                tx.save_sync_state(&st)
            })?;
            // hasMoreOps == true => poll again without delay [INFERENCE from the field name]
        }
        Ok(SyncResponse { full_sync_response: Some(f), .. }) => {
            full_resync_local_state(f.reasons).await?;   // contacts, chats, profile (line-api.md)
            st.revision = f.next_revision;               // see divergence note below
        }
        Ok(SyncResponse { partial_full_sync_response: Some(p), .. }) => {
            resync_categories(&p.target_categories).await?;
            st.partial.extend(p.target_categories);      // [INFERENCE]
        }
    }
}
```

Evidence: linejs sets `revision = fullSyncResponse.nextRevision`, takes
`globalEvents.lastRevision` / `individualEvents.lastRevision`, and sets `revision = op.revision`
for each op in order ([polling/mod.ts L91-L148][lj-poll-talk]; same in the push handler
[connManager.ts L331-L376][lj-cm-signon]). CHRLINE keeps `revision = max(revision, op.revision)`
([poll.py L42-L46][cl-poll]) and on `fullSyncResponse` re-syncs from `nextRevision - 1`
([TalkService.py L6666-L6671][cl-synchandler]). line-rs follows linejs (`nextRevision`, ignoring
zero values), stores `partialFullSyncResponse.targetCategories` as `lastPartialFullSyncs` and
sends that map (and a pending `fullSyncRequestReason`) in the next `SyncRequest`
([line-rs push/manager.rs L99-L122, L589-L644][lr-sync]) — the only reference that handles
partial full syncs, so the `st.partial` lines above follow it (still **[UNVERIFIED]** live).

> **Divergence, settled live on 2026-12-11** ([issue #50][live-50], `DESKTOPWIN`): use
> `nextRevision`, as linejs and line-rs do. `getLastOpRevision` answered `101`. A `sync` from
> revision `0` right after answered `fullSyncResponse{reasons: {FORCE_TRIGGERED (5)},
> nextRevision: 101}`, and `getLastOpRevision` still said `101`. Resuming at `101`, the next
> operation was `102`. So `nextRevision` is the revision of the last existing operation,
> `sync` returns operations *after* `lastRevision`, and CHRLINE's `- 1` would replay one
> operation. Ignore `0` revisions in responses (line-rs does), so a missing field never rewinds
> the cursor.

Bootstrap: a fresh account has no revision. Options: (a) call
`i64 getLastOpRevision()` ([chrline.thrift L4501][lj-idl-getlastop]) and start from it, the
Chrome client does this ([OkLine operations.py L10-L13][ok-ops]); (b) `sync` with revision 0,
which returns a `fullSyncResponse` with `nextRevision` equal to `getLastOpRevision` (live
2026-12-11, above). The first `sync` after (a) also carried `globalEvents` (59 entries) and
the global and individual `lastRevision`s.
Initial history then comes from message-box/history RPCs ([line-api.md](./line-api.md)).

### 5.4 What to persist (SQLite, same transaction as the applied ops)

| Item | Why |
|---|---|
| `revision`, `global_rev`, `individual_rev` | resume cursor; losing them forces a full sync |
| `last_partial_full_syncs` (JSON map) | resume partial full syncs **[INFERENCE]** |
| Square `syncToken` (global, from `fetchMyEvents`) and per-chat `syncToken` | resume OpenChat streams |
| Square `subscriptionId` + issue time | push subscription refresh (§6.5) |
| `reqSeq` counters (per name, e.g. `talk`) | idempotent sends, OBS `reqseq` |
| access token + refresh token (keyring, **not** SQLite) | `x-line-next-access` rotation |
| processed op revisions / message ids (unique index) | idempotent replay |

### 5.5 Recovery after an offline gap

Resume with the stored cursor; the server replays missed ops ("the messages missed since
06:50 UTC came back through SYNC, because it resumes from the stored revision",
[linejs#280][lj-issue-280]). If the gap is too long the server answers `fullSyncResponse`
(reasons in `set<i32>`, enum **[UNVERIFIED]**) and the client must rebuild contacts/chats and
fetch recent messages via history APIs. Missed E2EE messages may need key re-fetch
([e2ee.md](./e2ee.md)).

### 5.6 Intervals and backoff

- linejs's (deprecated) polling loop sleeps 100 ms between `sync` calls and swallows errors
  ([polling/mod.ts L91-L148][lj-poll-talk]); since the call itself blocks server-side that is
  fine for success, but errors need backoff (a hot loop was a real bug,
  [polling/mod.test.ts L6-L37][lj-poll-test]).
- Recommendation: no delay after a 200/410, exponential backoff with jitter on transport
  errors — line-rs uses 1.5 s × 2ⁿ capped at 60 s, ±20 % jitter, for push reconnects and
  polling errors ([line-rs push/backoff.rs L18-L37][lr-backoff]); the Chrome client uses
  `min(2^n s, 600 s)` ([OkLine operations.py L39-L49][ok-ops]) — immediate token refresh on
  119, stop on logout codes.

### 5.7 Square / OpenChat events (post-MVP, reference)

OpenChat/Square is **out of the MVP scope** (owner decision 2026-12-03); this section and the
push service 3 material in §6 are kept as reference.

IDL ([line.thrift L5050-L5101, L10700-L10703][lj-idl-fetchmyevents]):

```
FetchMyEventsRequest   { 1: i64 subscriptionId; 2: string syncToken; 3: i32 limit; 4: string continuationToken }
FetchMyEventsResponse  { 1: SubscriptionState subscription; 2: list<SquareEvent> events;
                         3: string syncToken; 4: string continuationToken }
FetchSquareChatEventsRequest { 1: i64 subscriptionId; 2: string squareChatMid; 3: string syncToken;
                         4: i32 limit; 5: FetchDirection direction; 6: BooleanState inclusive;
                         7: string continuationToken; 8: FetchType fetchType; 9: string threadMid }
FetchSquareChatEventsResponse { same shape as FetchMyEventsResponse }
SubscriptionState      { 1: i64 subscriptionId; 2: i64 ttlMillis }
```

- Both are ordinary (non-blocking) RPCs on `/SQ1` (compact, `SquareException`). linejs's
  (deprecated) loop calls `fetchMyEvents({syncToken, continuationToken, limit: 100})` every
  1000 ms and stores the returned `syncToken` ([polling/mod.ts L41-L76][lj-poll-square]).
- `fetchMyEvents` is the account-wide feed; `fetchSquareChatEvents` is per chat. linejs's
  example polls joined chats in batches of 3, `limit: 10`, `direction: FORWARD`, 30 s timeout,
  1.5 s between batches, deduplicating by `event.id:createdTime`
  ([pollingSquareChatEvents.ts L138-L218][lj-ex-square]). CHRLINE uses `fetchType = 1`
  (DEFAULT), `direction = 1`, `inclusive = 1` ([SquareService.py L89-L111][cl-square]).
- CHRLINE keeps the event `syncToken` as `max(int(old), int(new))` per event
  ([poll.py L25-L56][cl-poll]) — tokens are numeric strings **[INFERENCE]**.
- With push (§6), service 3 removes the need to poll `fetchMyEvents` on a timer.
- `refreshSubscriptions(request{2: list<i64> subscriptions})` keeps subscriptions alive;
  CHRLINE refreshes ids older than 3000 s ([SquareService.py L1079-L1096][cl-square],
  [connManager.py L353-L370][cl-cm-ping]). `SubscriptionState.ttlMillis` is the authoritative
  lifetime **[INFERENCE]**.

---

## 6. HTTP/2 streaming push (`/PUSH/1/subs`)

### 6.1 LINE's own description

LINE replaced SPDY push with "Streaming Push": the client opens one HTTP/2 stream to a
special path; LEGY answers `200` immediately and keeps the stream open; the client sends
"sign-on" data inside the request body to subscribe; LEGY sends unsolicited pushes inside
the response body; clients acknowledge pushes depending on the push type; long-polling
requests (fetchOps) can run inside the push session by re-sending a sign-on after every
result ([LINE DEVDAY 2021 part 2][lint-2]). This matches the reverse-engineered protocol below.

### 6.2 Opening the stream

```
:method POST   :scheme https   :authority <legy-host>   :path /PUSH/1/subs?m=<mask>
headers: x-line-application, x-line-access  (CHRLINE: only these two, connManager.py L37-L49)
         + linejs adds user-agent, x-lal, x-lpv: 1, x-lhm: POST, accept-encoding: gzip and
           content-type / accept: application/octet-stream (connManager.ts L155-L171)
request body: streamed, never ended (END_STREAM is not sent while the session lives)
```

- Host: linejs uses the RPC endpoint (`legy.line-apps.com`); CHRLINE `gw.line.naver.jp`.
- `m` = bitmask of push service types: `Σ 1 << (service - 1)` ([connManager.ts L28-L32][lj-cm-genm]).
  CHRLINE: `m=20` = services {3, 5}; linejs: `listenTarget = [3, 8]` ⇒ `m=132`
  ([polling/mod.ts L23][lj-poll-target], [L158-L190][lj-poll-pusher]).
- Requires HTTP/2 with ALPN `h2`: CHRLINE uses raw `h2` + `ssl` with `set_alpn_protocols(["h2"])`
  ([conn.py L27-L42][cl-conn-new]); linejs uses an `allowH2` undici agent and a
  `duplex: "half"` streaming body ([conn.ts L109-L150][lj-conn-new]). **[INFERENCE]** HTTP/1.1
  cannot carry it because the request body must stay open while the response streams.

### 6.3 Frame format

Inside both directions' DATA payloads, a byte stream of frames:

```
frame := u16 BE payload_len ‖ u8 frame_type ‖ payload[payload_len]
```

Frames may be split across DATA chunks and several frames may share one chunk; reassemble
with a buffer ([conn.ts L191-L212][lj-conn-frames], [conn.py L106-L131][cl-conn-frames]).

| Dir | Type | Payload | Meaning |
|---|---|---|---|
| C→S | 0 | `00 <flag=00> <pingInterval=30>` | status / session init, sent first ([connManager.ts L525-L534][lj-cm-init], [connManager.py L50-L58][cl-cm-init]). Byte 0 and flag semantics **[UNVERIFIED]**; interval presumably seconds **[INFERENCE]** |
| C→S | 2 | `u16 requestId ‖ u8 serviceType ‖ 00 ‖ u16 len ‖ <Thrift compact CALL, len bytes>` | sign-on request ([connManager.ts L183-L222][lj-cm-signon-req], [connManager.py L130-L176][cl-cm-signon-req]); 4th byte meaning **[UNVERIFIED]** |
| S→C | 3 | `u16 (FIN<<15 \| requestId)` ‖ chunk | sign-on response; concatenate chunks per requestId until FIN=1, then decode as Thrift REPLY (compact, or TMC for Talk sync) ([conn.ts L237-L266][lj-conn-packets], [conn.py L145-L164][cl-conn-frames]) |
| S→C | 1 | `u8 pingType ‖ u16 pingId` | ping; pingType 2 = ACK_REQUIRED ([connData.ts L1-L45][lj-conndata]) |
| C→S | 1 | `01 ‖ u16 pingId` | ping ack; on the wire `00 03 01 01 hh ll` ([conn.py L134-L143][cl-conn-frames]) |
| S→C | 4 | `u8 pushType ‖ u8 serviceType ‖ i32 BE pushId ‖ payload` | push; pushType 0 = NONE, 2 = ACK_REQUIRED ([conn.ts L267-L286][lj-conn-packets]) |
| C→S | 4 | `01 ‖ u8 serviceType ‖ i32 BE pushId` | push ack; on the wire `00 06 04 01 ss pp pp pp pp` ([connData.ts L61-L84][lj-conndata]) |

Other frame or ping/push types ⇒ both clients throw; we should log and ignore.

Request ids: CHRLINE/linejs allocate `id = number_of_requests_so_far + 1` (15-bit space)
([connManager.ts L190][lj-cm-signon-req]); reuse ids only after their FIN. The "Android uses
32768" comment refers to the FIN bit ([conn.py L147-L150][cl-conn-frames]).

### 6.4 Session flow

```
client                                               LEGY
  |--- HEADERS POST /PUSH/1/subs?m=132 (no END_STREAM) -->|
  |<-- HEADERS :status 200 ---------------------------------|
  |--- DATA [00 03 00 | 00 00 1e]  status frame ----------->|
  |--- DATA [len 02 | 0001 03 00 len | fetchMyEvents CALL] >|   service 3 subscribe (subscriptionId = now_ms)
  |--- DATA [len 02 | 0002 08 00 len | sync CALL] -------->|   service 8 long-poll
  |<-- DATA [len 03 | 8001 | fetchMyEvents REPLY] ----------|   events + syncToken + subscription
  |<-- DATA [len 01 | 02 | pingId] -------------------------|
  |--- DATA [00 03 01 | 01 | pingId] ---------------------->|
  |<-- DATA [len 03 | 8002 | sync REPLY (TMC)] ------------|   ops -> apply, then immediately:
  |--- DATA [len 02 | 0003 08 00 len | sync CALL] -------->|   next long-poll, new revision
  |<-- DATA [len 04 | 02 03 pushId | {1: subscriptionId}] -|   Square push (ACK_REQUIRED)
  |--- DATA [00 06 04 | 01 03 pushId] -------------------->|
  |=== then fetchMyEvents over normal HTTPS /SQ1 ==========>|
```

- Talk (service 5 or 8): each sign-on response carries one `sync` (or `fetchOps`) result;
  the client applies it and sends the next sign-on with the updated revisions
  ([connManager.ts L331-L376][lj-cm-signon]; [connManager.py L254-L322][cl-cm-signon]). CHRLINE
  sends `sync` for SYNC_SUPPORT devices and `fetchOps` (`[10,2,rev],[8,3,200],[10,4,g],[10,5,i]`)
  otherwise ([connManager.py L150-L157, L194-L206][cl-cm-signon-req]).
- Square (service 3): the first sign-on is `fetchMyEvents{subscriptionId: now_ms, syncToken,
  limit: 100}`; later pushes carry a compact struct whose field 1 is the subscriptionId, after
  which the client calls `fetchMyEvents` over plain HTTPS ([connManager.ts L438-L480][lj-cm-push];
  [connManager.py L328-L351][cl-cm-push]). A `SquareException` in the first response means
  "push not available for OpenChat" — fall back to polling.

### 6.5 Keep-alive, token rotation, reconnect

- Ack every ACK_REQUIRED ping. Every 3rd ping both clients call `noop()` over plain HTTPS,
  because `x-line-next-access` cannot be observed on the push stream; if the token changed,
  close and reopen the push stream with the new token ([connManager.ts L482-L523][lj-cm-ping];
  [connManager.py L353-L382][cl-cm-ping]).
- Refresh Square subscriptions older than 3000 s via `refreshSubscriptions`
  ([connManager.py L357-L370][cl-cm-ping]); linejs only logs ([connManager.ts L484-L495][lj-cm-ping]).
- On stream end/reset: linejs waits 4 s and reconnects ([polling/mod.ts L158-L190][lj-poll-pusher]).
  Use backoff and **resume from the persisted cursor**, so nothing is lost across reconnects.
- No ping for `2 × pingInterval` ⇒ consider the connection dead **[INFERENCE]**.

### 6.6 Push vs long-poll: recommendation

| | `/SYNC4` long-poll | `/PUSH` streaming push |
|---|---|---|
| Protocol needs | HTTP/1.1 or 2, compact Thrift | HTTP/2 duplex stream, frame codec, **TMC decoder**, ping/ack |
| OpenChat | must poll `fetchMyEvents` on a timer | pushed (service 3) |
| Token rotation | free (`x-line-next-access` on each response) | needs side-channel `noop()` |
| Reference stability | simple, used by linejs bots and in the 2026-11 incident | default listener in linejs (`listenTalkEvents()`) and line-rs (`Client::listen`, polling is opt-in, [line-rs README L98-L105][lr-readme]); kept working during the `/enc` outage ([linejs#280][lj-issue-280]) |

Recommendation (matches the integrator default "long-poll `/SYNC4` first, push later"):
**MVP uses `/SYNC4` long-poll** behind an `EventSource` trait, signing on to Talk only
(no `fetchMyEvents`: OpenChat is post-MVP). Add push as a second implementation once the TMC
decoder and frame codec are tested against `mocked-server`; make it the default when it
proves stable, keeping long-poll as fallback.

---

## 7. OBS (object storage) media transport

Crypto of E2EE media (keyMaterial, AES-CTR/HMAC, chunk digests) is in [e2ee.md](./e2ee.md);
message metadata keys (`OID`, `SID`, `FILE_SIZE`, `MEDIA_CONTENT_INFO`, ...) are in
[line-api.md](./line-api.md).

### 7.1 Hosts and authentication

| Host | Use | Source |
|---|---|---|
| `https://obs.line-apps.com` | upload/download, `object_info.obs` | [obs/mod.ts L49-L53][lj-obs-urls], [config.py L19][cl-config-hosts] |
| `https://<legy-host>/oa/r/...` | the same OBS paths proxied through LEGY (CHRLINE: `gwz.line.naver.jp/oa/r/...`, always POST, `x-lhm: GET` for downloads) | [object.py L534-L596, L598-L702][cl-obs] |
| `https://obs.line-scdn.net` | CDN for public objects | [config.py L21][cl-config-hosts], [OkLine endpoints.py L28-L47][ok-endpoints] |
| `https://profile.line-scdn.net` | profile pictures (public) | §7.6 |
| `https://stickershop.line-scdn.net` | stickers and sticons (public) | §7.6 |

Headers on OBS requests: the normal RPC headers (linejs uses `getHeader("POST"/"GET")`,
[obs/mod.ts L216-L268][lj-obs-upload]) i.e. `x-line-application`, `x-line-access`, `x-lal`,
`x-lpv: 1`, `x-lhm`. Token variants observed:

- linejs (DESKTOPWIN/IOSIPAD/ANDROID): the normal access token in `x-line-access`.
- CHRLINE (non-CHROMEOS): the second `\x1e`-separated part of
  `TalkService.acquireEncryptedAccessToken()` ([object.py L13-L24][cl-obs-headers]).
- beeper/line (CHROMEOS): also `acquireEncryptedAccessToken` ([client.go L668-L780][bl-obs]).
- line-rs asks for `acquireEncryptedAccessToken` with `featureType` `OBS_GENERAL` and reads the
  result as `"<ttlSec>\x1e<token>"`
  ([obs/token.rs L50-L64](https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/src/obs/token.rs#L50-L64),
  checked 2026-12-10).
- `myhome` / album services additionally need `X-Line-ChannelToken` (§8) and
  `X-Line-Mid` ([object.py L13-L24, L563-L573][cl-obs]).

The RPC is `string acquireEncryptedAccessToken(2: FeatureType featureType)` on TalkService
([chrline.thrift L7711](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/chrline.thrift#L7711)),
with `FeatureType { OBS_VIDEO = 1, OBS_GENERAL = 2 }`
([chrline.thrift L565-L568](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/chrline.thrift#L565-L568);
thrift.ts calls the enum `Pb1_EnumC13222w4`).

Start with the plain access token (what linejs does today) and fall back to the encrypted
OBS token on 401/403. `line_api::ObsSession` does this, with one acquire and one replay per
request. Live on 2026-12-11 ([issue #50][live-50], `DESKTOPWIN`), OBS accepted the plain
access token on the first try for every download of E2EE images in 1:1 chats, so the
fallback never ran. Uploads were not tried.

### 7.2 Path grammar

```
/r/<service>/<sid>/<oid>[/<variant>]
service : talk (1:1 and groups) | g2 (Square/OpenChat) | myhome (timeline/notes) | album | ...
sid     : m   = plain message media            (oid = message id, or "reqseq" for upload-and-send)
          emi / emv / ema / emf = E2EE image / video / audio / file   (oid = server-assigned)
          p   = profile image (oid = user mid)   vp = profile video   g = group image
          (g2) member/<mid>, group/<id>, chat/<id>
          (myhome) h = post media, c / vc = cover image / video, cmt = comment media
variant : preview | object_info.obs | <size e.g. f482x482, m800x1200, w800> | mp4 | __ud-preview | __ud-hash
```

Sources: [obs/mod.ts L79-L97, L157-L214, L295-L453][lj-obs-urls], [object.py L70-L157, L307-L352,
L534-L596][cl-obs], [beeper client.go L35, L656-L831][bl-obs], [OkLine media.md L217-L240][ok-media].

### 7.3 Upload

```
POST https://obs.line-apps.com/r/<service>/<sid>/<oid>
content-type: application/octet-stream   (videos: real MIME, e.g. video/mp4, for streaming)
X-Obs-Params: base64( JSON {
    "ver": "2.0", "type": "image|video|audio|file", "name": "<filename>",
    "oid": "reqseq" | "<oid>",        // plain talk upload-and-send uses "reqseq"
    "reqseq": "<reqSeq>", "tomid": "<chat mid>",   // only with oid=reqseq
    "cat": "original",                // images/GIFs; "vp.mp4" for profile videos
    "duration": "<ms>"                // audio/video; LINE displays it verbatim
} )
X-Talk-Meta: base64(JSON{"message": base64(TBinary Message struct)})   // optional, §7.5
body: whole file (no chunked/resumable protocol is used by any reference)
response: 201 Created (new) or 200 (deduplicated/cached), headers x-obs-oid, x-obs-hash
```

Sources: [obs/mod.ts L157-L268][lj-obs-upload], [object.py L598-L702][cl-obs] ("200: image
cache on obs server, 201: image created success"), [beeper client.go L670-L780][bl-obs].
CHRLINE's older `genOBSParams` adds `"range": "bytes 0-<n-1>/<n>"` and `ver 1.0`
([models.py L69-L87][cl-obs-params]) — the only hint of ranged upload; **[UNVERIFIED]** whether
LEGY supports resumable uploads. OkLine: "no chunked upload; keep files to tens of MB"
([OkLine media.md L41-L52][ok-media]).

Plain media send flows (semantics in [line-api.md](./line-api.md)):

1. **upload-and-send**: `POST /r/talk/m/reqseq` with `oid=reqseq, reqseq, tomid`; OBS creates
   the message (linejs `uploadObjTalk`, [obs/mod.ts L157-L214][lj-obs-upload]).
2. **message-first**: `sendMessage` with contentType IMAGE etc., then `POST /r/talk/m/<messageId>`
   (OkLine, [media.md L10-L31][ok-media]; beeper `UploadOBSPlain`, [client.go L668-L711][bl-obs]).

### 7.4 E2EE media at the transport level (linejs `uploadMediaByE2EE`)

```
1. encrypt file with keyMaterial (e2ee.md); videos use chunked HMAC
2. POST /r/talk/<ns>/reqid-<uuid>   ns = emi (image, gif) | emv (video) | ema (audio) | emf (file)
      X-Obs-Params {type:"file", ver:"2.0", name, cat:"original" (gif)}   -> x-obs-oid = OID
3. image/gif (and video with a thumbnail): POST /r/talk/<ns>/<OID>__ud-preview  (encrypted preview;
      response oid must equal OID)
4. video: POST /r/talk/emv/<OID>__ud-hash  body = concatenated SHA-256 of each 128 KiB ciphertext chunk
5. sendMessage(chunks = E2EE({keyMaterial, fileName}), contentMetadata {SID: ns, OID, FILE_SIZE,
      e2eeVersion: "2", ...})
```

([obs/mod.ts L295-L453][lj-obs-e2ee]; beeper uses the same `reqid-` and `emi/emv/ema/emf`
layout, [client.go L713-L780][bl-obs]).

Download of E2EE media: `GET /r/talk/<SID>/<OID>` with

```
X-Talk-Meta: base64( JSON { "message": base64( TBinary struct {
                 4: string id = <messageId>; 27: list<struct> reactions = [] ; STOP } ) } )
bytes: 0b 00 04 <i32 len> <id> 0f 00 1b 0c 00 00 00 00 00
```

([obs/mod.ts L455-L493][lj-obs-e2ee]; field 4 = `Message.id`, 27 = `Message.reactions`,
[line.thrift L7604-L7625][lj-idl-message]). Then decrypt with keyMaterial ([e2ee.md](./e2ee.md)).
A plain download does not need `X-Talk-Meta` (beeper's tests assert it is absent,
[obs_test.go L60-L75][bl-obs-test]); OkLine sends it anyway and calls it harmless
([media.md L56-L62][ok-media]).

### 7.5 `X-Talk-Meta` for grouped images

Multi-image albums in chat: each upload carries `X-Talk-Meta = base64(JSON{"message":
base64(<TBinary bytes>)})` where the bytes are `0d 00 12 0b 0b <i32 n> (k v)* 00`, i.e. a
struct with field 18 `contentMetadata: map<string,string>` = `{GID, GSEQ, GTOTAL}`; the first
upload uses `GID: "0"`, the response header `x-line-message-gid` gives the GID for the rest
([object.py L233-L305][cl-obs-multi]). Profile uploads use `X-Talk-Meta =
base64(JSON {"profileContext": {"storyShare": bool}})` ([object.py L70-L109][cl-obs]).

### 7.6 Download, previews, metadata, CDN patterns

| What | URL | Auth | Source |
|---|---|---|---|
| message media (1:1/group) | `https://obs.line-apps.com/r/talk/m/<messageId>` | token | [obs/mod.ts L79-L90][lj-obs-urls] |
| its preview / thumbnail | `.../r/talk/m/<messageId>/preview` | token | same |
| OpenChat media | `.../r/g2/m/<messageId>[/preview]` | token | same |
| metadata JSON | `.../r/<svc>/<sid>/<oid>/object_info.obs` → `{status, name, mime, type, hash, cksum, size, ctimeMillis, imageDetails{format,height,width,signature}, videoMp4Details{…, durationMillis}, audioM4aDetails{…}, svc, offset, ctime, oid, userid, sid}` | token | [obs/mod.ts L11-L47, L92-L155][lj-obs-urls] |
| sized variant | `.../r/<svc>/<sid>/<oid>/<size>` e.g. `f482x482`, `m800x1200`, `w800` | token | [object.py L545-L554][cl-obs], [beeper client.go L35][bl-obs] |
| profile picture | `https://profile.line-scdn.net<picturePath>` (+ `/small` thumbnail) | **none** | [OkLine media.md L140-L180][ok-media], [beeper userinfo.go L659][bl-avatar] |
| sticker (static) | `https://stickershop.line-scdn.net/stickershop/v1/sticker/<STKID>/android/sticker.png` | none | [talk.ts L174-L184][lj-sticker-url] |
| sticker (animated, `STKOPT=A` or `AS`) | `.../stickershop/v1/sticker/<STKID>/android/sticker_animation.png` | none | same; `AS` from [beeper sticker.go L33-L60][bl-stk-recv] |
| sticker (popup, `STKOPT=P` or `PS`) | `.../stickershop/v1/sticker/<STKID>/android/sticker_popup.png` | none | [beeper sticker.go L33-L60][bl-stk-recv] |
| sticker with `STKHASH` | `.../stickershop/v2/sticker/<STKID>/<STKHASH>/android/{sticker,sticker_animation,sticker_popup}.png` | none | [beeper sticker.go L171-L176][bl-stk-url], [imagepack.go L306-L325][bl-stk-asset] |
| sticker package archive | `.../stickershop/v1/product/<packageId>/iphone/stickers@2x.zip` | none | [LineStickersKit][stickerskit] **[UNVERIFIED by us]** |
| sticon / LINE emoji | `https://stickershop.line-scdn.net/sticonshop/v1/sticon/<productId>/android/<sticonId>.png` (`<sticonId>_animation.png` when animated) | none | [talk.ts L186-L205][lj-sticker-url]; animated: [imagepack.go L306-L325][bl-stk-asset] |
| sticon product metadata | `https://stickershop.line-scdn.net/sticonshop/v1/product/<productId>/android/meta.json` → `{orders, altTexts}` (emoji ids in display order) | none | [beeper imagepack.go L185-L245][bl-stk-meta] |

Expired objects (past `FILE_EXPIRE_TIMESTAMP`) answer `404` with an empty body; error bodies
can embed signed URLs, so do not log them ([obs/mod.ts L55-L71][lj-obs-urls],
[download_status.test.ts][lj-obs-dl-test]). Cache downloads on disk keyed by
`(svc, sid, oid, variant)`; CDN objects are immutable per URL **[INFERENCE]**.

---

## 8. Timeline / VOOM / Notes REST gateway and channel tokens (post-MVP, reference)

High-level only. VOOM / Notes / Albums are **out of the MVP scope** (owner decision
2026-12-03); links in messages open in the system browser, not an in-app LIFF view.

- Auth: `ChannelService.approveChannelAndIssueChannelToken(channelId)` → `channelAccessToken`
  sent as `x-line-channeltoken`. linejs uses channel id `1341209850`
  ([timeline/mod.ts L21-L44][lj-timeline]); CHRLINE uses `1341209950` for native devices and
  `1341209850` for CHROMEOS ([timeline.py L18-L43][cl-timeline]); albums (Moa) use `1375220249`
  ([linejs moa.md L79-L93][lj-moa-doc]).
- Headers (linejs): `x-line-bdbtemplateversion: v1`, `x-lsr: JP` (service region),
  `x-line-channeltoken`, `x-line-global-config: discover.enable=true; follow.enable=true;
  reboot.phase=scenario`, `x-line-mid`, `x-line-access`, `x-line-application`, `x-lal`,
  `x-lpv: 1`, `x-lhm: POST|GET`, `content-type: application/json; charset=UTF-8`.
- Endpoints (JSON over the LEGY host): `/mh/api/v57/post/{create,delete,get,list,update}.json`
  (`/sn/...` for Square homes, `homeId` starting with `s`),
  `/ext/note/nt/api/v57/{like,comment}/create.json`, `/mh/api/v57/post/sendPostToTalk.json`
  ([timeline/mod.ts L46-L515][lj-timeline]); CHRLINE's older `/hm/api/v1/home/{socialprofile/post,
  profile,cover}.json` on `ga2.line.naver.jp` ([timeline.py L84-L190][cl-timeline]). The task
  brief's `gw.line.naver.jp/mh/api/...` is the same gateway family under an older host name
  **[INFERENCE]**. Responses are `{code, message, result}` JSON.
- Note media upload: `POST https://obs.line-apps.com/myhome/h/upload.nhn` (or `myhome/cmt`)
  with channel-token headers, `x-obs-params`, expecting `201` ([timeline/mod.ts L518-L596][lj-timeline]).

---

## 9. Implementation notes for line4linux-rs

### 9.0 Owner decisions (2026-12-03)

| Decision | Consequence for this document |
|---|---|
| **Native Thrift surface only**; no Chrome gateway backend | everything in §§1–8 is in scope; [chrome-gateway.md](./chrome-gateway.md) is reference material only (LINE for Chrome ends 2027-01-26, [ケータイ Watch][chrome-eol]) |
| **Default device type `DESKTOPWIN`**, configurable | default paths `/S4` + `/SYNC4` (compact), `sync` not `fetchOps`; `x-line-application` / app version per [line-api.md](./line-api.md); `/enc` not used (§4.2) |
| **Own `line-protocol` crate on `native-tls` + `aws-lc-rs`, Thrift types generated from the IDL**; softnetics/line-rs is reference only, small pieces may be copied with MIT attribution | §9.1 / §9.2 below; line-rs is cited prior art, not a dependency |
| IDL source (owner, 2026-12-08): our own **curated, checked-in IDL subset** ([line-api.md §7.3](./line-api.md)) with a provenance comment per struct; upstream IDL files are **not vendored**, except to start a rewrite from one or to carry a custom patch | §9.1 generator input |
| Daemon↔GUI: Unix socket, length-delimited `postcard` frames; SQLite encrypted with SQLCipher, key in Secret Service; app id `io.github.haruki_nikaidou.Line4Linux` | not protocol topics; relevant here only in that the sync cursor and `reqSeq` (§5.4) live in that encrypted DB and tokens in Secret Service |
| Round 2: **MVP excludes** OpenChat/Square, calls, in-app LIFF, VOOM/Notes/Albums; **login = QR + PIN only** (certificate reuse skips the PIN), no e-mail/password; **device identity copies the official LINE for Windows client** (`update_info.json`), never ANDROID/IOS | §5.7, §8 and push service 3 are reference only; `/SQ1`, `/SQLV1`, `/LIFF1`, `/V4`, timeline paths are not in the MVP generator allow-list; header values in §3.1 come from line-api.md. Trade-off: the session looks like a real Windows PC in 「ログイン中の端末」, so the user can tell it apart less easily |
| Integrator default: event sync = long-poll `/SYNC4` first, push later | §6.6 recommendation |

### 9.1 Thrift: codegen and codec options

IDL facts: linejs's `resources/line/line.thrift` has 17,173 lines, 2,512 structs, 314 enums,
41 exceptions, **no `service` blocks**, 52 duplicated type names and 32 uses of a placeholder
type `_any`; `chrline.thrift` (10,483 lines) has 29 services but 144 duplicated names
(counted with a script over the files at the pinned SHA). line-rs's `resources/line.thrift` is
linejs's IDL plus methods recovered from LINE for macOS 26.5 / Android 26.x: 20,202 lines,
3,016 structs, 358 enums, 52 exceptions, still 52 duplicates and no services
([line-rs README L207-L258][lr-readme]). The runtime source of truth for
linejs is the generated `packages/types/thrift.ts` (39k lines, `{fid, name, type|struct|list|map,key}`
per field, e.g. [thrift.ts L24529-L24561][lj-thriftts-syncreq]), produced from the APK by
`scripts/apk` ([scripts/apk/README.md][lj-apk-readme]). The IDLs are therefore **not valid
input for a stock Thrift compiler** without cleanup, but a lenient parser handles them: line-rs
parses the whole file at runtime with a ~500-line hand-written parser that maps `_any` to an
inferred type and lets later duplicates override earlier ones
([line-rs thrift/schema.rs L1-L300][lr-schema]). linejs and line-rs are MIT, CHRLINE-Thrift is
Apache-2.0: copying IDL excerpts (with attribution) into this AGPL-3 repo is permitted.

| Option | Compact | Binary | TMC | Fits our transport | Cost / risk |
|---|---|---|---|---|---|
| Apache `thrift` crate 0.25.0 + `thrift --gen rs` | yes (`TCompactInputProtocol`) | yes | no | yes (works on in-memory `Read`/`Write`) | needs C++ compiler binary at build time (nixpkgs `thrift`), IDL cleanup, sync-only API, required/optional semantics must be forced to optional, giant generated file |
| CloudWeGo `pilota-build` 0.13 + `pilota` 0.13.1 | yes (`pilota::thrift::compact`) | yes | no | yes (encode/decode to `Bytes`; we do not need `volo-thrift`'s TCP transport) | pure-Rust `build.rs`, fast, but IDL cleanup still needed; enum representation and unknown-field handling must be verified; ties us to pilota's `FastStr`/`Bytes` types |
| **Own codec + `build.rs` generator from the IDL** | ours | ours | ours | yes | ~1.5–3 kLoC of generator + codec; full control: every field `Option`, enums as `i32` newtypes with known constants, unknown fields skipped, one `Value` model shared with TMC |
| Dynamic, schema at runtime (line-rs: embedded IDL + `Value`/`TValue`; CHRLINE `DummyProtocol`; linejs `NestedArray`) | ours | ours | ours | yes | proven by line-rs (byte-identical to linejs, golden tests), every IDL method callable; but results are untyped (`v["displayName"]`), field-name typos are runtime errors |

Sources for crate capabilities: [crates.io API (thrift 0.25.0, pilota 0.13.1, pilota-build 0.13.12,
volo-thrift 0.12.7)][crates-api], [pilota compact module docs][pilota-compact],
[thrift crate compact docs][thrift-rs-compact].

**Prior art in Rust: softnetics/line-rs @ `884203c`** (MIT, edition 2024, Nov 2026; reference
only per the owner decision). What it shows, and what we take from it:

| Area | line-rs | Our choice |
|---|---|---|
| Thrift model | wire `TValue` (typed values, like linejs `NestedArray`) + named `Value`; `write_message`/`read_message` for binary (3) and compact (4) ([wire.rs L1-L139][lr-wire]); schema-driven conversion ([codec.rs][lr-codec]) | same two-level model, but typed structs generated at build time from the IDL (owner decision) |
| Golden tests | compact/binary output byte-identical to linejs + node `thrift` ([tests/thrift_compat.rs][lr-thrift-tests], [README L234-L237][lr-readme]) | same idea: generate vectors with linejs, compare bytes |
| TMC | decoder only, `read_result(&[u8]) -> TValue`, `u64` varints and bitmaps ([push/tmc.rs][lr-tmc]); push falls back to compact on parse error ([push/manager.rs L321-L358][lr-push-tmc]) | same, plus a test-only encoder (§2.7) |
| HTTP | reqwest 0.13.5 with `rustls` (ring) + `http2`, `stream`, `json`; RPC client `http1_only()`, separate default client for push ([Cargo.toml][lr-cargo], [base/mod.rs L182-L203][lr-clients]) | reqwest with **native-tls** (+ `http2`, `stream`, `json`); same split |
| Push transport | plain reqwest POST with `Body::wrap_stream` fed by an `mpsc` channel, reading `Response::bytes_stream` ([push/conn.rs L152-L240][lr-push-conn]); frame decoder separate from IO ([push/frame.rs][lr-frame]) | same approach first (no raw `h2` needed), frame codec kept IO-free |
| Crypto | RustCrypto (`aes`, `cbc`, `ctr`, `aes-gcm`, `hmac`, `hkdf`, `rsa`, `x25519-dalek`) ([Cargo.toml][lr-cargo]) | `aws-lc-rs`, RustCrypto only for gaps ([e2ee.md](./e2ee.md)) |
| `/enc` | kept behind `LegyMode::Always`, default plain ([base/mod.rs L27-L44][lr-legymode]) | not implemented |
| Sync state | linejs semantics + partial full syncs ([push/manager.rs L99-L644][lr-sync]) | §5.3 |

**Recommendation: own codec + typed structs generated from the IDL, with the dynamic `Value`
tree as the common intermediate** (option 3; matches the owner decision).

- TMC (needed for push, §2) is supported by no codegen crate; we own a codec anyway.
- Generator input: our curated IDL subset (owner decision 2026-12-08, [line-api.md §7.3](./line-api.md)),
  checked in with per-struct provenance; no wholesale upstream IDL is vendored (§9.0).
  Parse with our own lenient parser in `build.rs` (duplicates: last definition wins, like
  line-rs; `_any` → `Value`).
- LINE's schema is extracted from obfuscated APKs (`Pb1_X7`, `Pb1_C13154r6`...), changes
  every release; the generator applies a rename map (`Pb1_X7 → SyncResponse`) and per-type
  overrides, and is re-run when the upstream IDL is refreshed.
- Every field `Option<T>`; enums as `#[repr(transparent)] struct OpType(i32)` with associated
  consts so unknown values never fail decoding; unknown fields are skipped.
- Generate only the reachable closure of an allow-list of MVP methods (sync, sendMessage,
  getProfile/contacts/chats, E2EE key RPCs, QR + PIN login with certificate reuse, token
  refresh, sendChatChecked, history; Square `fetchMyEvents`/`fetchSquareChatEvents` only
  post-MVP) — a few hundred types instead of ~3,400; keep a dynamic `call(method, Value)`
  escape hatch for everything else (as line-rs does).
- Codec API sketch (crate `line-protocol`):

```rust
pub enum Proto { Binary, Compact }                 // TMC is decode-only
pub trait ThriftWrite { fn write(&self, w: &mut impl ProtoWriter); }
pub trait ThriftRead: Sized { fn read(r: &mut impl ProtoReader) -> Result<Self, DecodeError>;
                              fn from_value(v: &Value) -> Result<Self, DecodeError>; } // for TMC
pub fn encode_call<A: ThriftWrite>(proto: Proto, method: &str, args: &A) -> Bytes;
pub fn decode_reply<R: ThriftRead, E: ThriftRead>(proto: Proto, body: &[u8])
    -> Result<Result<Option<R>, E>, DecodeError>;   // Ok(Ok(None)) = void
pub fn decode_tmc_reply<R: ThriftRead, E: ThriftRead>(body: &[u8]) -> Result<Result<Option<R>, E>, DecodeError>;
```

Fallback if the generator stalls: use the line-rs-style dynamic path (runtime schema + `Value`)
for methods not yet generated; it shares the same wire codec, so nothing is thrown away.

### 9.2 HTTP stack and dependency check

Workspace today: `reqwest = { version = "0.13", default-features = false, features =
["native-tls", "gzip", "brotli", "zstd", "deflate"] }` ([Cargo.toml][repo-cargo]).
reqwest 0.13.5 features ([Cargo.toml.orig][reqwest-features]):
`default = ["default-tls", "charset", "http2", "system-proxy"]`, `default-tls = ["rustls"]`,
`http2 = ["dep:h2", "hyper/http2", "hyper-util/http2", ...]`,
`native-tls = ["__native-tls", "__native-tls-alpn"]`, `stream = [...]`, `json = [...]`.

| Item | Status | Action |
|---|---|---|
| `http2` | **disabled** (not a default any more because `default-features = false`) | **must add `"http2"`**: without it reqwest is HTTP/1.1-only and `/PUSH` is impossible through reqwest |
| ALPN `h2` with native-tls | enabled via `native-tls` → `__native-tls-alpn` | ok (don't use `native-tls-no-alpn`) |
| `stream` | missing | **add**: push request/response streaming (`Body::wrap_stream`, `Response::bytes_stream`, as line-rs does) and streaming OBS downloads |
| `json` | missing | add (OBS `object_info.obs`, timeline, login `/LF1` `/Q`), or use `serde_json` directly |
| `serde`, `serde_json`, `base64`, `bytes`, `futures-util` | missing from workspace deps | add (X-Obs-Params, X-Talk-Meta, JSON endpoints, zero-copy buffers, stream adapters) |
| `h2` 0.4 (direct) | transitive only | not needed if reqwest streaming works for push (line-rs evidence); fallback only (would need `tokio-native-tls` with ALPN) |
| `xxhash-rust` (xxh32) | missing | not needed (`/enc` not implemented, §4.2) |
| `aws-lc-rs` | present | crypto in `line_protocol::e2ee` ([e2ee.md](./e2ee.md)); would also cover `/enc` (`rsa::OaepPublicEncryptingKey` + `OAEP_SHA1_MGF1SHA1`, `cipher::PaddedBlockEncryptingKey`, [aws-lc-rs rsa][awslc-rsa], [cipher][awslc-cipher]) if it were ever needed |

Duplex HTTP/2 through reqwest: line-rs opens `/PUSH/1/subs` as a reqwest POST whose body is
a channel-fed stream and reads `bytes_stream()` of the response while the body stays open
([line-rs push/conn.rs L152-L240][lr-push-conn]), i.e. hyper hands back the response once
headers arrive. That is line-rs's rustls build; with native-tls only the TLS/ALPN layer differs,
so cover it with a `mocked-server` h2 test **[INFERENCE: should behave the same]**.

### 9.3 Concurrency design (`line-service` engine inside `line-daemon`)

```
                      +--------------------+   ArcSwap<Credentials> (token, rotated on
                      |  TokenStore        |<-- x-line-next-access from ANY response)
                      +---------^----------+
                                |
 +-----------+   mpsc   +-------+--------+    reqwest::Client (HTTP/1.1 keep-alive pool)
 | GUI / IPC |--------->| RpcClient      |---------------------------------------------> LEGY
 +-----------+          | (encode, POST, |    per-call timeout 30 s; 119 -> refresh once
       ^                |  decode, retry)|
       |                +-------^--------+
       | broadcast              |
       | (domain events)        |  RPC pool for /SYNC4; separate h2 client for /PUSH
 +-----+---------+      +-------+--------+    /SYNC4 loop: 180 s timeout, 410 -> repoll
 | Store (sqlx,  |<-----| EventSource    |    or PushSession (h2 stream, frames, ping)
 | SQLCipher)    | tx   | (trait)        |
 +---------------+      +----------------+
 +----------------+  OBS downloads/uploads: bounded JoinSet (e.g. 4 concurrent), disk cache
 | MediaWorker    |
 +----------------+
```

- One `EventSource` task per account; it is the only writer of the sync cursor, and it writes
  ops + cursor in one SQLite transaction (§5.4).
- `tokio::select!` on a shutdown `watch` channel in every loop; long-polls are cancelled by
  dropping the future.
- Never share a single HTTP/1.1 connection between the long-poll and RPCs (pool size ≥ 2 per
  host; the RPC client is HTTP/1.1, §3.4).
- Serialize `reqSeq` allocation through the store (linejs needed a queue for exactly this,
  [core/mod.ts L229-L254][lj-reqseq]).

### 9.4 Mapping to crates

Canonical crate map (integrator, 2026-12-03) with what each crate owns from this document:

| Crate | Kind | Responsibility (canonical) | From this document |
|---|---|---|---|
| `line-core` | lib | Shared domain types (ids/mids, Chat, Message, Contact, Profile, events) with serde. No I/O, no crypto, no sqlx, no GPUI. | domain model independent of wire structs (MID strings, message ids as decimal strings, §1.4) |
| `line-protocol` | lib | Wire level: Thrift codecs (binary, compact, TMoreCompact) and Rust types generated from the IDL; LEGY HTTPS transport and headers, HTTP/2 push framing, OBS media HTTP; Letter Sealing / media / E2EE-login crypto as pure functions in `line_protocol::e2ee` | §1 codecs + `Value`, §2 TMC decoder (+ test-only encoder) and `/CA5` codec, §3 header builder (DESKTOPWIN default, configurable) and status handling, §6 push frame codec + `PushSession`, §7 OBS request builders (X-Obs-Params, X-Talk-Meta), §9.1 IDL parser + `build.rs` generator. No `/enc` (§4.2). |
| `line-api` | lib | Typed service clients, login flows, token refresh, Thrift ↔ line-core mapping | path + protocol + exception type per method (§0.1, §1.3), 119 refresh-and-retry, `x-line-next-access` rotation |
| `line-service` | lib | Daemon engine: session lifecycle, sync loop (push with long-poll fallback) persisting revisions, send queue, rate limiter, E2EE key management, SQLCipher storage, Secret Service, media cache | §5 sync state machine and cursor persistence, §6.5 push reconnect, §9.3 concurrency, OBS download cache; §5.7 Square loops post-MVP |
| `line-ipc` | lib | Daemon↔GUI protocol: postcard over LengthDelimitedCodec on a Unix socket | not a wire-protocol concern |
| `line-daemon` | bin | systemd user service wiring line-service to line-ipc, notifications, tray, badge | hosts the tasks in §9.3 |
| `line-gui` | bin | gpui-ce app; only talks to line-ipc | — |
| `mocked-server` | bin | Fake LEGY: Thrift endpoints, long-poll/push, OBS, synthetic fixtures only | §10.3 |

Note: the canonical map says "push with long-poll fallback"; per the integrator default
(2026-12-03) the MVP order is long-poll first, push later (§6.6). Both orders fit the same
`EventSource` trait, so this is a default, not a structural concern.

---

## 10. Test strategy and `mocked-server`

### 10.1 Unit tests (no network)

- Golden vectors from this document and from the references: binary/compact headers (§1),
  `618946633287860670` → `08 96 f0 af 04 0c 01 be` ([write.test.ts L29-L35][lj-write-test]),
  TMC example (§2.6), `/CA5` vectors ([compact.test.ts][lj-compact-test]), `xxh32("") =
  0x02cc5d05` and the `16k+4` body length ([legy.test.ts][lj-legy-test]).
- Property tests: compact/binary round-trip of random `Value`s; TMC `decode(encode(v)) == v`;
  push frame reassembly with the byte stream split at **every** offset (both references
  mishandle splits inside the 3-byte frame header; CHRLINE even drops DATA chunks < 4 bytes,
  [conn.py L74-L78][cl-conn-read]).
- Decoder robustness: unknown fields, unknown enum values, booleans encoded as 0/1/2 in
  collections, truncated input ⇒ error, never panic (fuzz with `cargo fuzz` later).

### 10.2 Recorded fixtures

- A dev-only recorder in `line-daemon` (behind a cargo feature) writes request/response pairs
  as `{path, request_hex, status, response_headers (allow-listed), response_hex}` JSON.
- **Scrub before commit**: drop `x-line-access`, `x-line-next-access`, `x-lcs`, cookies; map
  every MID to a deterministic fake (`u` + sha256(mid)[..16] hex), replace message text and
  display names, drop E2EE chunks or replace them with synthetic ones. Never commit real
  tokens, phone numbers or personal data (repo rule).
- Re-encode scrubbed fixtures through our encoder and compare structure (not bytes) so
  fixtures stay valid after scrubbing.

### 10.3 What `mocked-server` must emulate

| Area | Behaviour |
|---|---|
| TLS + ALPN | rustls/native-tls server with a test CA (client takes a custom root in tests), HTTP/1.1 and h2; optional h2c for fast tests |
| Thrift RPC | `POST /S3` (binary), `/S4`, `/SQ1`, `/AS4` etc. (compact): decode CALL, dispatch on method name, answer REPLY with success or service exception (`TalkException`/`SquareException`), `TApplicationException` for unknown methods |
| Headers | require `x-line-application`, `x-line-access`; optionally emit `x-line-next-access` (rotation), `x-lc` wrapping when `x-lpv: 1` |
| Auth | issue/rotate V3 tokens, raise `MUST_REFRESH_V3_TOKEN` (119), `NOT_AUTHORIZED_DEVICE` (8); QR login long-poll on `/acct/lp/lgn/sq/v1` honouring `x-lst` |
| `/SYNC4` | hold until an op is injected or a configurable idle timeout ⇒ `410`; operation log with revisions, `hasMoreOps`, `fullSyncResponse` when the client's revision is too old, global/individual revisions |
| `/SYNC5`, push sync | same data, TMC-encoded (test encoder §2.7) |
| `/CA5` / `/ECA5` | compact message codec, error codes 82/99/119 |
| `/PUSH/1/subs` | h2 stream: accept status frame, sign-on requests (services 3/5/8), send sign-on responses (optionally split into non-FIN chunks), pings with ACK_REQUIRED, push frames with ACK_REQUIRED; verify acks; kill the stream on demand |
| OBS | `POST /r/<svc>/<sid>/<oid>` storing blobs, `x-obs-oid`/`x-obs-hash`, `reqseq` upload-and-send creating a message op, `__ud-preview`/`__ud-hash` sidecars, `GET` with `/preview` and `object_info.obs`, `404` for expired objects; static CDN routes for stickers/profile images |
| `/enc` (optional) | RSA-OAEP private key of a **test** key pair (client gets the test public key via config), AES-CBC + xxHash MAC, inner `x-lc` |
| Fault injection | latency, connection reset mid-body, empty `404 server: legy`, 503 HTML pages, partial frames, slow reads, clock skew |

`mocked-server` should be usable both as an in-process library (`#[tokio::test]`) and as a
binary for manual GUI runs.

---

## Open questions / risks

1. **`/enc` future.** Resolved 2026-12-03: ship without `/enc`. Since 2026-11-18 LINE rejects
   linejs-style `/enc` requests ([linejs#280][lj-issue-280]); line-rs says LINE no longer
   serves it. Residual risk: if LINE ever *requires* encryption for V3 tokens we have no
   working reference implementation.
2. **Device type / identity.** Resolved 2026-12-03: `DESKTOPWIN`, with `x-line-application`,
   User-Agent, system name/version and device name copied from the current official LINE for
   Windows client (tracked via `update_info.json`); never a primary type. Residual risk: the
   version must be updatable without a rebuild; linejs's default `9.7.0.3556` is stale (an
   incident reporter saw no difference with `26.5.0.3975`, [linejs#280][lj-issue-280]).
3. **TMC unknowns:** meaning of the 3-byte prefix, padding bits, I16 encoding, whether request
   bodies on `/S5`/`/P5` may ever be TMC. Only matters for push and `*5` paths.
4. **Push protocol unknowns:** semantics of the status frame bytes, the 4th sign-on byte,
   service types 1/6/9/10, server behaviour when acks are missing. A wrong guess risks being
   disconnected, not account damage — but test against a throwaway account.
5. **Sync edge cases:** `partialFullSync` handling and the `FullSyncResponse.reasons` enum
   (seen live: `FORCE_TRIGGERED = 5` for a `sync` from revision 0). Settled on 2026-12-11:
   resume at `nextRevision`, and the server holds an idle poll for 110 s (§3.6, §5.3).
6. **OBS token type.** The plain access token works for downloads on `DESKTOPWIN` (live
   2026-12-11, §7.1). Uploads are untested, and the fallback stays in place.
7. **Account-safety risk:** LINE detects unofficial clients; the 2026-11 incident report also
   shows that QR re-login while the gateway misbehaves can log out the previous session
   ([linejs#280, @spinater][lj-issue-280]). Persist new tokens before any follow-up RPC.
8. **Schema drift:** obfuscated names in the APK-derived IDL change between releases; the
   generator's rename map needs maintenance (§9.1).
9. **reqwest + duplex HTTP/2 with native-tls** for push is proven only with rustls (line-rs);
   keep raw `h2` as a fallback.

---

## Sources

| Source | What it contributed |
|---|---|
| [evex-dev/linejs @ d97c818][lj-root] (MIT) | Thrift read/write (`declares.ts`, `write.ts`, `read.ts`, tests), TMoreCompact decoder (`tmc.ts`), request client + headers + exception mapping (`request/mod.ts`), LEGY `/enc` envelope (`legy.ts`, `auth_token.ts`, tests, `example/legy/*`), polling (`polling/mod.ts`, tests), push (`push/conn.ts`, `connData.ts`, `connManager.ts`, tests), compact message codec (`service/talk/compact.ts`, tests), OBS (`obs/mod.ts`, tests), timeline (`timeline/mod.ts`), IDL (`resources/line/*.thrift`, `packages/types/thrift.ts`), APK sync pipeline (`scripts/apk/README.md`), device defaults, Square polling example |
| [DeachSword/CHRLINE @ 3ee3206][cl-root] (BSD-3) | Independent binary/compact/TMC decoders (`thrift.py`), DummyProtocol serializer, request core with `encType`/`x-lc`/410 handling and LEGY envelope (`models.py`), headers (`api.py`), fetchOps/sync (`services/TalkService.py`), push client (`dyher/conn.py`, `dyher/connManager.py`), OBS (`object.py`), timeline headers (`timeline.py`), hosts/paths (`config.py`), notes `TMoreCompact.md`, `X-LS.md`, `DummyProtocol.md` |
| [DeachSword/CHRLINE-Thrift @ 49aed15][ct-root] (Apache-2.0) | `fetchOps`/`sync` service signatures, exception structs |
| [softnetics/line-rs @ 884203c][lr-root] (MIT) | Rust prior art (reference only): `LegyMode` and the statement that `/enc` is no longer served, HTTP/1.1 RPC + HTTP/2 push client split, reqwest-based duplex push stream, Rust TMC reader, IDL superset and runtime schema parser, golden-vector tests vs linejs, partial-full-sync handling, backoff policy, `legy-backup` failover host |
| [ケータイ Watch 2026-11-24][chrome-eol] | LINE for Chrome / Whale ends 2027-01-26; secondary devices must use PC, tablet or Android apps |
| [NiceDayZc/OkLine @ 2e34379][ok-root] (MIT) | Chrome-client behaviour used for comparison: revision seeding via `getLastOpRevision`, backoff, OBS hosts/CDN, profile picture URLs, media flows |
| [beeper/line @ 6ea0619][bl-root] (MIT) | OBS upload paths (`reqid-`, `emi/emv/ema/emf`, plain `m`), encrypted OBS token, preview size `f482x482`, X-Talk-Meta absence on plain downloads, profile CDN |
| [linejs issue #280][lj-issue-280] | 2026-11 `/enc` outage, plain `/S4` and `/SYNC4` working with V3 tokens, idle `410` on `/SYNC4`, gateway response headers, resume-from-revision behaviour |
| [Live test on a throwaway account, issue #50][live-50] (owner-run, 2026-12-11, `DESKTOPWIN`) | `nextRevision` = last operation revision, idle `/SYNC4` hold of 110 s, OBS downloads with the plain access token |
| [Apache Thrift binary spec][thrift-binary-spec], [compact spec][thrift-compact-spec] (v0.21.0) | standard byte layouts |
| [LINE DEVDAY 2021 "LINT" part 1][lint-1], [part 2][lint-2] (Japanese transcript) | LEGY role, fetchOps long-polling, LEGY Encryption scope, header cache → HPACK, conn-info, Streaming Push design (sign-on, unsolicited push, acks), HTTP/2 + TLS adoption numbers |
| [Adopting SPDY in LINE, part 2][spdy-2] | LEGY header cache (origin of `X-LS`), NOOP frame |
| [LINE Encryption whitepaper v2.0 (2019, archived)][wp-20] | original LEGY transport encryption handshake (secp256k1, HKDF, AES-GCM) |
| [LINE Encryption Overview v2.2 (Dec 2025)][wp-22] | SPDY and old transport encryption deprecated; HTTP/2 + TLS 1.2/1.3 |
| [reqwest 0.13.5 Cargo.toml][reqwest-features] | exact feature names (`http2`, `stream`, `json`, `native-tls` ALPN) |
| [crates.io API][crates-api], [pilota compact docs][pilota-compact], [thrift crate compact docs][thrift-rs-compact], [aws-lc-rs rsa][awslc-rsa] / [cipher][awslc-cipher] | Rust crate versions and capabilities |
| [tkgstrator/LineStickersKit][stickerskit] | sticker package archive URL pattern (third-party) |
| line4linux-rs [Cargo.toml][repo-cargo] | current workspace dependency configuration |

<!-- Link reference definitions (not rendered) -->
[lj-root]: https://github.com/evex-dev/linejs/tree/d97c818462528db0cee6bd93997fcf519cedbf6c
[lj-core-endpoint]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/core/mod.ts#L59-L63
[lj-core-fetch]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/core/mod.ts#L135-L138
[lj-core-timeouts]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/core/mod.ts#L96-L108
[lj-reqseq]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/core/mod.ts#L229-L254
[lj-node-fetch]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/core/node_fetch.ts#L13-L41
[lj-devices]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/core/utils/devices.ts#L23-L81
[lj-genheader]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/thrift/readwrite/declares.ts#L6-L30
[lj-writethrift]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/thrift/readwrite/write.ts#L9-L37
[lj-write-test]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/thrift/readwrite/write.test.ts#L16-L44
[lj-read-msg]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/thrift/readwrite/read.ts#L50-L126
[lj-tmc-body]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/thrift/readwrite/tmc.ts#L84-L114
[lj-tmc-values]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/thrift/readwrite/tmc.ts#L121-L228
[lj-tmc-strtab]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/thrift/readwrite/tmc.ts#L230-L243
[lj-tmc-bitmap]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/thrift/readwrite/tmc.ts#L245-L261
[lj-tmc-readstring]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/thrift/readwrite/tmc.ts#L271-L286
[lj-tmc-header]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/thrift/readwrite/tmc.ts#L287-L337
[lj-tmc-nexttype]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/thrift/readwrite/tmc.ts#L339-L344
[lj-tmc-huffman]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/thrift/readwrite/tmc.ts#L378-L412
[lj-tmc-ctype]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/thrift/readwrite/tmc.ts#L419-L434
[lj-exc-types]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/request/mod.ts#L33-L45
[lj-reqclient-ctor]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/request/mod.ts#L47-L53
[lj-next-access]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/request/mod.ts#L153-L163
[lj-field0]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/request/mod.ts#L171-L189
[lj-refresh]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/request/mod.ts#L222-L258
[lj-getheader]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/request/mod.ts#L268-L286
[lj-legy-paths]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/request/mod.ts#L292-L316
[lj-request-test]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/request/mod.test.ts#L21-L104
[lj-legy-consts]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/request/legy.ts#L17-L31
[lj-legy-fetch]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/request/legy.ts#L41-L119
[lj-legy-crypto]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/request/legy.ts#L121-L188
[lj-legy-mac]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/request/legy.ts#L190-L251
[lj-legy-test]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/request/legy.test.ts#L5-L49
[lj-auth-token]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/request/auth_token.ts#L50-L135
[lj-poll-target]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/polling/mod.ts#L19-L24
[lj-poll-square]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/polling/mod.ts#L41-L76
[lj-poll-talk]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/polling/mod.ts#L91-L148
[lj-poll-pusher]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/polling/mod.ts#L158-L190
[lj-poll-test]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/polling/mod.test.ts#L6-L37
[lj-conn-new]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/push/conn.ts#L109-L150
[lj-conn-frames]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/push/conn.ts#L191-L212
[lj-conn-packets]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/push/conn.ts#L214-L293
[lj-conndata]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/push/connData.ts#L1-L85
[lj-cm-genm]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/push/connManager.ts#L28-L32
[lj-cm-signon-req]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/push/connManager.ts#L155-L222
[lj-cm-signon]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/push/connManager.ts#L224-L436
[lj-cm-push]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/push/connManager.ts#L438-L480
[lj-cm-ping]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/push/connManager.ts#L482-L523
[lj-cm-init]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/push/connManager.ts#L525-L573
[lj-compact]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/service/talk/compact.ts#L1-L253
[lj-compact-reader]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/service/talk/compact.ts#L208-L253
[lj-compact-test]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/service/talk/compact.test.ts#L18-L76
[lj-compact-send]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/service/talk/mod.ts#L183-L288
[lj-talk-path]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/service/talk/mod.ts#L22-L29
[lj-sync]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/service/talk/mod.ts#L42-L75
[lj-square]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/service/square/mod.ts#L9-L130
[lj-services]: https://github.com/evex-dev/linejs/tree/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/service
[lj-login-rs]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/login/mod.ts#L22-L28
[lj-login-lf1]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/login/mod.ts#L435-L498
[lj-login-lst]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/login/mod.ts#L660-L707
[lj-obs-urls]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/obs/mod.ts#L11-L155
[lj-obs-upload]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/obs/mod.ts#L157-L293
[lj-obs-e2ee]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/obs/mod.ts#L295-L493
[lj-obs-dl-test]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/obs/download_status.test.ts#L42-L80
[lj-timeline]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/timeline/mod.ts#L13-L597
[lj-moa-doc]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/docs/docs/moa.md#L79-L93
[lj-legypolling]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/example/legy/legypolling.js#L1-L29
[lj-ex-square]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/example/square/pollingSquareChatEvents.ts#L135-L219
[lj-sticker-url]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/client/features/message/talk.ts#L170-L206
[lj-apk-readme]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/scripts/apk/README.md#L1-L131
[lj-thriftts-syncreq]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L24529-L24561
[lj-errorcode]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/types/thrift.ts#L268-L382
[lj-idl-exc]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/line.thrift#L3340-L3356
[lj-idl-fetchmyevents]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/line.thrift#L5050-L5101
[lj-idl-message]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/line.thrift#L7604-L7625
[lj-idl-op]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/line.thrift#L8293-L8304
[lj-idl-syncreq]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/line.thrift#L10755-L10797
[lj-idl-sync-args]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/line.thrift#L16618-L16625
[lj-idl-fetchops]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/chrline.thrift#L7689
[lj-idl-getlastop]: https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/resources/line/chrline.thrift#L4501
[lj-issue-280]: https://github.com/evex-dev/linejs/issues/280
[live-50]: https://github.com/haruki-nikaidou/line4linux/issues/50
[cl-root]: https://github.com/DeachSword/CHRLINE/tree/3ee320668e2da6fc04b50e2054b880e86d23434d
[cl-tmc-md]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/TMoreCompact.md#L1-L19
[cl-xls-md]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/X-LS.md#L1-L56
[cl-config-hosts]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/config.py#L6-L46
[cl-config-paths]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/config.py#L69-L109
[cl-config-sync]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/config.py#L133-L134
[cl-api-headers]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/api.py#L72-L92
[cl-api-qr]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/api.py#L405-L498
[cl-server]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/server.py#L10-L67
[cl-legy]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/models.py#L36-L297
[cl-obs-params]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/models.py#L69-L87
[cl-gen-field]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/models.py#L313-L395
[cl-ptype]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/models.py#L412-L439
[cl-resp-headers]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/models.py#L520-L557
[cl-errors]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/models.py#L632-L667
[cl-reqid]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/models.py#L669-L677
[cl-thrift-binary-x]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/thrift.py#L8-L135
[cl-thrift-compact-x]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/thrift.py#L361-L487
[cl-tmc]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/thrift.py#L582-L929
[cl-dummy-ser]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/serializers/DummyProtocol.py#L42-L62
[cl-fetchops]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/services/TalkService.py#L1781-L1829
[cl-sync]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/services/TalkService.py#L2681-L2730
[cl-synchandler]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/services/TalkService.py#L6604-L6673
[cl-square]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/services/SquareService.py#L72-L111
[cl-poll]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/poll.py#L12-L56
[cl-conn-new]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/dyher/conn.py#L27-L57
[cl-conn-read]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/dyher/conn.py#L59-L98
[cl-conn-frames]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/dyher/conn.py#L106-L191
[cl-cm-init]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/dyher/connManager.py#L35-L88
[cl-cm-signon-req]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/dyher/connManager.py#L126-L217
[cl-cm-signon]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/dyher/connManager.py#L219-L326
[cl-cm-push]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/dyher/connManager.py#L328-L351
[cl-cm-ping]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/dyher/connManager.py#L353-L382
[cl-obs-headers]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/object.py#L11-L24
[cl-obs-multi]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/object.py#L233-L305
[cl-obs]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/object.py#L11-L771
[cl-timeline]: https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/timeline.py#L18-L191
[ct-root]: https://github.com/DeachSword/CHRLINE-Thrift/tree/49aed159e08d8db368add63fddc6c63562187068
[ct-fetchops]: https://github.com/DeachSword/CHRLINE-Thrift/blob/49aed159e08d8db368add63fddc6c63562187068/subs/TalkService/TalkService.thrift#L41
[ok-root]: https://github.com/NiceDayZc/OkLine/tree/2e3437977368802edcc2219798b9d5333665ebca
[ok-ops]: https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/operations.py#L1-L66
[ok-endpoints]: https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/okline/endpoints.py#L21-L47
[ok-media]: https://github.com/NiceDayZc/OkLine/blob/2e3437977368802edcc2219798b9d5333665ebca/.claude/skills/okline/references/media.md#L1-L255
[bl-root]: https://github.com/beeper/line/tree/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7
[bl-obs]: https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/line/client.go#L656-L831
[bl-obs-test]: https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/line/obs_test.go#L55-L80
[bl-avatar]: https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/connector/userinfo.go#L655-L665
[bl-stk-recv]: https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/connector/handlers/sticker.go#L23-L60
[bl-stk-url]: https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/connector/handlers/sticker.go#L171-L176
[bl-stk-asset]: https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/connector/imagepack.go#L306-L325
[bl-stk-meta]: https://github.com/beeper/line/blob/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7/pkg/connector/imagepack.go#L185-L245
[thrift-binary-spec]: https://github.com/apache/thrift/blob/v0.21.0/doc/specs/thrift-binary-protocol.md
[thrift-compact-spec]: https://github.com/apache/thrift/blob/v0.21.0/doc/specs/thrift-compact-protocol.md
[lint-1]: https://revent.8card.net/columns/axzz8i1vrd
[lint-2]: https://revent.8card.net/columns/k72pd8omtn
[spdy-2]: https://engineering.linecorp.com/en/blog/adopting-spdy-in-line-part-2-the-details
[wp-20]: https://web.archive.org/web/20210317112534id_/https://scdn.line-apps.com/stf/linecorp/en/csr/line-encryption-whitepaper-ver2.0.pdf
[wp-22]: https://www.lycorp.co.jp/en/privacy-security/line-encryption-whitepaper-ver2.2.pdf
[reqwest-features]: https://docs.rs/crate/reqwest/0.13.5/source/Cargo.toml.orig
[crates-api]: https://crates.io/api/v1/crates/pilota-build
[pilota-compact]: https://docs.rs/pilota/0.13.1/pilota/thrift/compact/index.html
[thrift-rs-compact]: https://docs.rs/thrift/0.17.0/thrift/protocol/struct.TCompactInputProtocol.html
[awslc-rsa]: https://docs.rs/aws-lc-rs/latest/aws_lc_rs/rsa/index.html
[awslc-cipher]: https://docs.rs/aws-lc-rs/latest/aws_lc_rs/cipher/index.html
[stickerskit]: https://github.com/tkgstrator/LineStickersKit
[repo-cargo]: ../../../Cargo.toml
[lr-root]: https://github.com/softnetics/line-rs/tree/884203cb747193d83b476460a7a3a5e611f197bb
[lr-readme]: https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/README.md#L61-L258
[lr-cargo]: https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/Cargo.toml#L1-L45
[lr-legymode]: https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/src/base/mod.rs#L27-L44
[lr-clients]: https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/src/base/mod.rs#L182-L203
[lr-hosts]: https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/src/base/session.rs#L8-L17
[lr-request]: https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/src/request/mod.rs#L410-L440
[lr-schema]: https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/src/thrift/schema.rs#L1-L300
[lr-wire]: https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/src/thrift/wire.rs#L1-L139
[lr-codec]: https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/src/thrift/codec.rs#L1-L30
[lr-thrift-tests]: https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/tests/thrift_compat.rs#L1-L79
[lr-tmc]: https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/src/push/tmc.rs#L1-L60
[lr-push-tmc]: https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/src/push/manager.rs#L321-L358
[lr-push-conn]: https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/src/push/conn.rs#L152-L240
[lr-frame]: https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/src/push/frame.rs
[lr-sync]: https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/src/push/manager.rs#L99-L644
[lr-backoff]: https://github.com/softnetics/line-rs/blob/884203cb747193d83b476460a7a3a5e611f197bb/src/push/backoff.rs#L18-L37
[chrome-eol]: https://k-tai.watch.impress.co.jp/docs/news/2158838.html
