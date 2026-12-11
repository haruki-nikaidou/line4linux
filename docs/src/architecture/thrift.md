# Thrift value model and generated types

Every LEGY RPC body is one Thrift message. `line-protocol` owns the codecs
(`line_protocol::thrift`) and the typed structs generated from our curated IDL
(`line_protocol::idl`). Both are pure: no I/O, no async. `line-api` composes typed calls on top
of the byte-level [transport](./transport.md); `mocked-server` uses the server-side helpers on
the same types.

Code: `crates/line-protocol/src/thrift/`, `src/idl.rs`, `build.rs`, `build/idl.rs`,
`idl/`. Research this page is based on:
[line-protocol.md §1](../prepare/line-protocol.md#1-thrift-framing),
[§9.1](../prepare/line-protocol.md#91-thrift-codegen-and-codec-options),
[§10.1](../prepare/line-protocol.md#101-unit-tests-no-network);
[line-api.md §2.2](../prepare/line-api.md#22-service--path--protocol),
[§4](../prepare/line-api.md#4-messenger-rpc-catalogue),
[§5](../prepare/line-api.md#5-core-data-model) and
[§7.3](../prepare/line-api.md#73-recommendation-for-rust-codegen-line-protocol-crate).

## Value model (`line_protocol::thrift`)

```rust
pub enum Proto { Binary, Compact }        // TMoreCompact (decode-only) is not part of M1
pub enum TType { Bool, I8, Double, I16, I32, I64, Binary, Struct, Map, Set, List }

pub enum Value {
    Bool(bool), I8(i8), I16(i16), I32(i32), I64(i64), Double(f64),
    Binary(Bytes),                    // string or binary; as_str() checks UTF-8 lazily
    Struct(BTreeMap<i16, Value>),     // fields by id
    List(ListValue), Set(ListValue),  // element type + elements
    Map(MapValue),                    // key type + value type + entries in wire order
}
```

- `ListValue::new(elem, items)` and `MapValue::new(key, value, entries)` reject elements of
  another wire type (`TypeMismatch`), so every `Value` encodes back to the wire types it came
  from. Accessors: `ttype()`, `as_str()`, `as_bytes()`, `as_bool()`, `as_i32()`, `as_i64()`,
  `as_struct()`, `field(id)`.
- Two empty maps are equal whatever their declared types: TCompactProtocol does not encode
  them.
- `Debug` of a `Value` or of a generated struct prints contents. Never log one that may hold a
  token or a message body; wrap it in `Redacted`.

## Codecs

```rust
pub trait ProtoReader { /* read_message_begin, read_struct_begin/end, read_field_begin,
                           read_bool..read_double, read_binary, read_string, list/set/map
                           begin/end, skip(ttype), charge(bytes) for the memory budget */ }
pub trait ProtoWriter { /* the mirror image, plus into_bytes() -> Bytes */ }

pub struct BinaryReader<'a>;  pub struct BinaryWriter;   // strict version 1, big-endian
pub struct CompactReader<'a>; pub struct CompactWriter;

pub trait ThriftType { const TTYPE: TType; }              // every type except Value
pub trait ThriftRead: Sized {
    fn accepts(ttype: TType) -> bool;
    fn read<R: ProtoReader>(reader: &mut R, ttype: TType) -> Result<Self, DecodeError>;
    fn from_value(value: &Value) -> Result<Self, DecodeError>;   // TMC path, field 1 of results
}
pub trait ThriftWrite {
    fn ttype(&self) -> TType;
    fn write<W: ProtoWriter>(&self, writer: &mut W);
}
pub fn encode_value<T: ThriftWrite + ?Sized>(proto: Proto, value: &T) -> Bytes;
pub fn decode_value<T: ThriftRead + ThriftType>(proto: Proto, bytes: &[u8]) -> Result<T, DecodeError>;
```

`ThriftRead`/`ThriftWrite` are implemented for `bool`, `i8`, `i16`, `i32`, `i64`, `f64`,
`String`, `Bytes`, `Vec<T>` (list), `BTreeSet<T>` (set), `BTreeMap<K, V>` (map), `Value` and
`()` (the success type of `void` methods), and by every generated struct and enum.

Behaviour, including the quirks the references show
([§1.2](../prepare/line-protocol.md#12-tcompactprotocol),
[§1.4](../prepare/line-protocol.md#14-encoder-quirks-seen-in-the-references-do-not-copy-blindly)):

| Rule | Detail |
|---|---|
| One STOP | Writers emit exactly one STOP after a struct (linejs appends a second one); `decode_call` ignores trailing bytes. |
| Compact booleans in containers | Read `1` as true and anything else (`0`, `2`) as false; written as `1`/`2`. |
| Compact message name | The name length is a varint (linejs writes one byte, valid below 128 only). |
| Unknown fields | Skipped. A known field id with an unexpected wire type is skipped too. Unknown *type codes* cannot be skipped and are an error. |
| Duplicate field ids | The later one wins. |
| Strings | `string` fields decode into `String` and fail with `InvalidUtf8`; fields that may hold bytes are `binary` in the IDL (E2EE `chunks`, key material, `contentPreview`). `Value` keeps raw bytes. |
| Depth limit | Structs and containers nest at most `MAX_DEPTH` (64) levels: `DecodeError::DepthLimit`. |
| Lengths | A string, binary or container length larger than the remaining input is `Eof`. Varints longer than 10 bytes or out of range are `BadVarint`. Containers reserve at most 1024 elements up front and grow as elements arrive. |
| Memory budget | Each reader may allocate at most `DECODE_MEMORY_BASE` (4 MiB) + `DECODE_MEMORY_PER_BYTE` (64) bytes per input byte. Before allocating, readers charge string bytes, container slots (`len × size_of::<T>()`, plus B-tree overhead for sets and maps) and every struct field of a `Value`. Going over the budget returns `DecodeError::TooLarge`. Without it, a list of one-byte empty structs read as typed `Message`s would take hundreds of bytes of memory per wire byte. The typed structs themselves are stored inline in their parent or container slot, so charging the containers bounds them too. |
| No panics | Truncated or garbage input returns a `DecodeError`. Encoding panics only for a length above `i32::MAX`. |
| Binary headers | Strict headers (`0x8001_0000` with the message type in the low byte) are written; the old non-strict form is accepted when reading. |

`DecodeError` variants: `Eof`, `UnknownType(u8)`, `BadHeader`, `UnknownMessageType(u8)`,
`UnexpectedMessageType`, `NegativeLength`, `BadVarint`, `BadFieldId`, `DepthLimit`,
`TooLarge`, `InvalidUtf8`, `TypeMismatch`, `Application(ApplicationException)`,
`UnexpectedResultField { id, ttype }`, and `MissingResult`, which `decode_reply` never returns:
the `line-api` call layer reports it for an empty result struct of a non-`void` method.
`Display` prints no payload data: for `Application`
it prints the exception kind and the length of the server's message, while the text stays
in `ApplicationException::message`. `Debug` shows that text, so log errors with `Display`.

## Messages: client and server side

```rust
pub enum Reply<R, E> { Void, Success(R), Exception(E) }

// client
pub fn encode_call<A: ThriftWrite + ?Sized>(proto: Proto, method: &str, args: &A) -> Bytes;  // seq_id 0
pub fn decode_reply<R: ThriftRead, E: ThriftRead>(proto: Proto, body: &[u8])
    -> Result<Reply<R, E>, DecodeError>;

// server (mocked-server)
pub struct Call { pub name: String, pub kind: MessageType, pub seq_id: i32, pub args: Value }
impl Call { pub fn decode_args<A: ThriftRead>(&self) -> Result<A, DecodeError>; }
pub fn decode_call(proto: Proto, body: &[u8]) -> Result<Call, DecodeError>;   // CALL or ONEWAY
pub fn encode_reply<R: ThriftWrite, E: ThriftWrite>(proto: Proto, method: &str, seq_id: i32,
                                                    reply: &Reply<R, E>) -> Bytes;
pub fn encode_application_exception(proto: Proto, method: &str, seq_id: i32,
                                    exception: &ApplicationException) -> Bytes;
pub fn encode_message<B: ThriftWrite + ?Sized>(proto: Proto, name: &str, kind: MessageType,
                                               seq_id: i32, body: &B) -> Bytes;

pub struct ApplicationException { pub message: Option<String>, pub kind: ApplicationExceptionType }
// ApplicationExceptionType(i32): UNKNOWN, UNKNOWN_METHOD, …, PROTOCOL_ERROR;
// ApplicationException::unknown_method(name)
```

`decode_reply` applies the result rules of
[§1.3](../prepare/line-protocol.md#13-results-and-service-exceptions):

- field 0 present → `Success` (`false`, `0` and `""` are valid results);
- field 1 present → it is decoded generically as a `Value` first, then converted with
  `E::from_value`; a field 1 that is not an `E` (a bare scalar) is
  `UnexpectedResultField { id: 1, .. }`;
- only other fields → `UnexpectedResultField`; no fields → `Void`;
- a message of type EXCEPTION (`TApplicationException`) → `DecodeError::Application`, a
  protocol error, never a service exception.

Golden vectors from the research are unit tests (`tests/thrift_codec.rs`,
`tests/idl_types.rs`): the binary `noop` call and void reply, the compact `sync` call, the
compact `TalkException` 119 reply and the i64 `618946633287860670`. Property tests round-trip
random `Value` trees and messages in both protocols and feed random and corrupted bytes to
every decoder.

## Generated types (`line_protocol::idl`)

Input (owner decision 2026-12-08, [line-api.md §7.3](../prepare/line-api.md#73-recommendation-for-rust-codegen-line-protocol-crate)):

| File | Content |
|---|---|
| `idl/types.thrift` | Our curated structs, exceptions and enums. Field ids and types from linejs `packages/types/thrift.ts` (APK-synced), readable names from `chrline.thrift`, login structs from CHRLINE-Thrift, line-rs and linejs's login code. Each definition has a provenance comment with a pinned permalink. |
| `idl/services.thrift` | The MVP service methods, each with its source. |
| `idl/allowlist.txt` | `method Service.name Endpoint` rows and extra roots (`type E2EEKeyChain`). |
| `idl/renames.txt` | linejs obfuscated name → our name (`Pb1_C13154r6 Operation`, `Pb1_X7 SyncResponse`, …). |
| `idl/NOTICE` | Licence notices of the excerpted sources (MIT, BSD-3-Clause, Apache-2.0). |

`build.rs` parses every `idl/*.thrift` with the lenient parser in `build/idl.rs` (a later
definition of a name wins, `_any` becomes `Value`, `required`/`optional`, annotations,
`include`, `namespace` and `const` are ignored), applies the rename map, and generates the
reachable closure of the allow-list into `$OUT_DIR/idl.rs`:

| IDL | Rust |
|---|---|
| `struct`, `exception`, `union` | `pub struct Name { pub field_name: Option<T>, … }` (snake_case fields, keywords as `r#type`), `Debug + Clone + PartialEq + Default` (`Eq` without doubles), `ThriftType + ThriftRead + ThriftWrite` |
| `enum` | `#[repr(transparent)] pub struct Name(pub i32)` with associated consts (`ErrorCode::MUST_REFRESH_V3_TOKEN`), `name()`, a `Debug` that prints `ErrorCode::NOT_FOUND` or `ErrorCode(9999)`; unknown values decode unchanged |
| `string` / `binary` | `String` / `bytes::Bytes` |
| `list<T>` / `set<T>` / `map<K, V>` | `Vec<T>` / `BTreeSet<T>` / `BTreeMap<K, V>` (set elements and map keys must be ordered scalars or enums) |
| `_any` | `Value` (not allowed inside containers) |
| service method `m` | in `idl::<service_snake>`: `MArgs` (implements `Method`) and `MResult { success, e }` |

```rust
pub trait Method: ThriftRead + ThriftWrite + Default {     // implemented by every *Args
    const SERVICE: &'static str;    // "TalkService"
    const NAME: &'static str;       // "sendMessage"
    const ENDPOINT: Endpoint;       // path, proto() and exception()
    type Success: ThriftRead + ThriftWrite;     // () for void
    type Exception: ThriftRead + ThriftWrite;   // TalkException, …
    fn encode_call(&self) -> Bytes;
    fn decode_reply(body: &[u8]) -> Result<Reply<Self::Success, Self::Exception>, DecodeError>;
    fn encode_reply(seq_id: i32, reply: &Reply<Self::Success, Self::Exception>) -> Bytes;
}

pub struct MethodInfo { pub service: &'static str, pub name: &'static str,
                        pub endpoint: Endpoint, pub exception: DeclaredException }
pub const METHODS: &[MethodInfo];                              // allow-list order
pub fn find_method(endpoint: Endpoint, name: &str) -> Option<&'static MethodInfo>;
pub fn call(endpoint: Endpoint, method: &str, args: &BTreeMap<i16, Value>) -> Bytes;  // escape hatch
pub enum ServiceException { Talk(TalkException), SecondaryQrCode(…), AccessTokenRefresh(…), Shop(ShopException) }
impl ServiceException { pub fn from_value(kind: DeclaredException, v: &Value) -> Result<Self, DecodeError>; }
```

A typed call: `SyncArgs { request: Some(req) }.encode_call()`, then
`SyncArgs::decode_reply(&body)`. A method outside the allow-list:
`idl::call(Endpoint::Talk, "getSettings", &args)`, then `decode_reply::<Value, Value>` and
`ServiceException::from_value(endpoint.exception(), &v)` for field 1.

### Declared exception per endpoint

`Endpoint::exception() -> DeclaredException` (in `line_protocol::endpoint`;
[line-api.md §2.2](../prepare/line-api.md#22-service--path--protocol)):

| Endpoint | Path | Exception |
|---|---|---|
| `Talk`, `Sync` | `/S4`, `/SYNC4` | `TalkException` |
| `Auth`, `AuthRs` | `/AS4`, `/RS4` (`logoutV2`, `logoutZ`) | `TalkException` |
| `SecondaryQrLogin`, `SecondaryQrLoginPermitNotice` | `/acct/lgn/sq/v1`, `/acct/lp/lgn/sq/v1` | `SecondaryQrCodeException` |
| `TokenRefresh` | `/EXT/auth/tokenrefresh/v1` | `AccessTokenRefreshException` |
| `Shop` | `/TSHOP4` | `ShopException` |

A test checks that every row of `METHODS` declares its endpoint's exception.

### MVP allow-list

- TalkService (`/S4`): `noop`, `getProfile`, `getAllContactIds`, `getContact`,
  `getContacts`, `getContactsV2`, `getAllChatMids`, `getChats`, `getMessageBoxes`,
  `getRecentMessagesV2`, `getPreviousMessagesV2WithRequest`, `sendMessage`,
  `sendChatChecked`, `unsendMessage`, `react`, `cancelReaction`, `getMessageReadRange`,
  `determineMediaMessageFlow`, `getE2EEPublicKeys`, `registerE2EEPublicKey`,
  `negotiateE2EEPublicKey`, `getE2EEPublicKey`, `getLastE2EEPublicKeys`,
  `registerE2EEGroupKey`, `getE2EEGroupSharedKey`, `getLastE2EEGroupSharedKey`,
  `getLastOpRevision`.
- SyncService (`/SYNC4`): `sync`.
- SecondaryQrCodeLoginService: `createSession`, `createQrCodeForSecure`,
  `verifyCertificate`, `createPinCode`, `qrCodeLoginV2ForSecure`; its PermitNotice service:
  `checkQrCodeVerified`, `checkPinCodeVerified`.
- AccessTokenRefreshService: `refresh`, `reportRefreshedAccessToken`.
- AuthService: `logoutV2` (`/AS4`), `logoutZ` (`/RS4`).
- ShopService (`/TSHOP4`): `getOwnedProductSummaries`
  ([line-api.md §4.11](../prepare/line-api.md#411-sticker-and-emoji-packages-the-user-can-send-shopservice)).
- Extra type: `E2EEKeyChain` (decoded from the decrypted QR-login key chain).

Choices where the sources disagree, recorded in the IDL comments: `QrCodeLoginV2Response`
field 10 is `metaData` ([line-api.md §3.2](../prepare/line-api.md#32-qr-login-forsecure-current-needed-for-line-26));
`createSession` takes no arguments (linejs and CHRLINE send none); `registerE2EEPublicKey`
uses chrline.thrift's `1: reqSeq, 2: publicKey` instead of thrift.ts's artefact;
`TMessageReadRange.ranges` is `map<string, list<TMessageReadRangeEntry>>` from chrline.thrift;
some `set<i32>` / `map<i32, …>` fields use chrline.thrift's enum types (same wire type);
`getOwnedProductSummaries` takes linejs's argument ids 2–5 without its stray `1:
LiffViewWithoutUserContextRequest`, and its result (`ProductSummaryList`) and exception from
CHRLINE-Thrift, because linejs's are unresolved. `ProductSummary`, `ProductTypeSummary` and
`StickerSummary` leave out the fields nothing reads (promotion, theme, name-text and popup-layer
details); the decoder skips them. Names without a readable upstream name are ours:
`FullSyncRequestReason`, `ProfileType`, `ReportRefreshedAccessTokenResponse`,
`CreateQrSessionResponse`.

## Keeping the IDL current: `scripts/idl-diff`

`scripts/idl-diff [path/to/thrift.ts]` (dev shell; default
`reference/evex-dev__linejs/packages/types/thrift.ts`) runs the `idl_diff` example. It maps
our names to linejs names through `renames.txt` and lists new fields, wire-type changes of
existing fields, new enum values, and the definitions it could not compare. Exit status 1
means differences were listed. Against the pinned linejs it reports two known artefacts:
thrift.ts's `createSession_args` belongs to another service, and its `registerE2EEPublicKey_args`
lists a stray field 0.

## Fakes

The codec has no I/O to fake. Tests and `mocked-server` build bodies with the server-side
helpers (`decode_call`, `Method::encode_reply`, `encode_application_exception`) and feed them
to the transport fakes described in [Transport](./transport.md).
