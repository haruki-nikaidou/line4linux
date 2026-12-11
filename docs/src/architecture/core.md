# line-core domain model

`line-core` holds the shared, I/O-free types that the GUI, the IPC protocol, the engine
(`line-service`) and the API layer (`line-api`) all speak. Its only dependencies are
`serde`, `serde_json`, `thiserror` and `uuid`: no tokio, reqwest, sqlx, crypto or GPUI.
Everything that crosses IPC derives `Serialize`/`Deserialize` and avoids serde features
that postcard cannot encode (no untagged or flattened types).

There is no trait boundary in this crate, so it has no fake. Tests build values directly
from synthetic mids (`u` + 32 hex digits).

Data is split by mutability. `line_core::objects` holds **value objects**: immutable data
without an identity of its own, equal when their fields are equal, replaced as a whole.
`line_core::entities` holds **entities**: mutable data with an identity (`Message` by
`MessageId`, `Contact` and `Profile` by mid, `Chat` by `ChatId`) whose fields change over
time; the latest copy with the same id replaces the earlier one. Every type is also
re-exported at the crate root.

## Identifiers (`line_core::objects::id`)

Research: [line-api.md §5.1](../prepare/line-api.md#51-mids),
[§5.2](../prepare/line-api.md#52-message) and
[line-protocol.md §1.4](../prepare/line-protocol.md#14-encoder-quirks-seen-in-the-references-do-not-copy-blindly).

| Type | Contract |
|---|---|
| `Mid` | One prefix letter plus 32 **lowercase** hex digits. `Mid::parse`, `FromStr`, `TryFrom<String>` and deserialization reject everything else with `MidError` (`Length`, `UnknownPrefix`, `NotLowerHex`); errors never echo the input. `kind()` gives the `MidType`. |
| `MidType` | `User` (`u`), `Room` (`r`), `Group` (`c`), `Square` (`s`), `SquareChat` (`m`), `SquareMember` (`p`), `Bot` (`v`), `SquareThread` (`t`), with `prefix`, `from_prefix`, `to_i32`, `from_i32` (IDL `MIDType` values 0–7). |
| `ChatId` | A mid that names a conversation: user or bot (`ChatKind::Peer`), group (`Group`) or room (`Room`). OpenChat mids are rejected (`ChatIdError::NotAChat`). |
| `ChatId::for_message(from, to, me)` | The chat-id rule: `to` for a group or room; for 1:1, `to` when `from == me` (our message, possibly from another device), else `from`. A 1:1 chat id is always the **peer's** mid. |
| `MessageId` | A positive `i64`. `FromStr`/`Display` are the canonical decimal wire string (no sign, no leading zero); serde uses the `i64`. |
| `ClientMsgId` | A uuid chosen by the GUI for an outgoing message (`new_random()` is v4). It is the idempotency key across retries and comes back on the server copy (`Message::client_msg_id`). |
| `Timestamp` | Milliseconds since the Unix epoch, as LINE sends `createdTime`. |

## Content (`line_core::objects::content`)

Research: [line-api.md §4.4](../prepare/line-api.md#44-messages) and
[§5.4](../prepare/line-api.md#54-common-contentmetadata-keys).

- `ContentType` mirrors the IDL enum (`Text = 0` … `Flex = 22`). Values this build does
  not know become `ContentType::Unknown(n)` and serialize back to `n`. `Unknown` is
  never constructed for a known value when it comes from `from_i32` or serde. The same
  open-enum pattern is used for `RelationType`, `ContactStatus`, `ContactRelation` and
  `PredefinedReaction`.
- `ContentMetadata` is the `contentMetadata` string map. **Invariant:** it never
  contains media key material. `keys::KEY_MATERIAL` (`keyMaterial`, `ENC_KM`) is dropped
  on every insert and on deserialization, so key material cannot reach IPC
  ([e2ee.md §18](../prepare/e2ee.md#18-implementation-notes-for-line4linux-rs)). `Debug`
  prints only the keys. `keys` lists the well-known key names, including `ALT_TEXT`,
  `FLEX_JSON`, `MARKUP_JSON` and `HTML_CONTENT`.
- Typed accessors (absent key → empty or `None`; malformed value → `MetadataError`):

  | Accessor | Key(s) | Result |
  |---|---|---|
  | `mentions()` / `set_mentions()` | `MENTION` | `Vec<Mention>` |
  | `sticker()` / `set_sticker()` | `STKPKGID`, `STKID`, `STKVER`, `STKTXT`, `STKOPT`, `STKHASH` | `Option<Sticker>`; `Sticker::kind()` reads `STKOPT` as a `StickerKind`: `Static` (none), `Animated` (`A`), `Sound` (`S`), `AnimatedSound` (`AS`), `Popup` (`P`), `PopupSound` (`PS`); other values (`T`, `CT`) count as `Static`. `StickerKind::image()` is the CDN image that shows it: `StickerImage::Still`, `Animation` or `Popup` ([line-api.md §4.11](../prepare/line-api.md#411-sticker-and-emoji-packages-the-user-can-send-shopservice)) |
  | `sticons()` | `REPLACE` (`sticon.resources`) | `Vec<Sticon>` |
  | `media()` | `OID`, `SID`, `DURATION`, `FILE_NAME`, `FILE_SIZE`, `FILE_EXPIRE_TIMESTAMP` | `MediaInfo` |
  | `edit()` | `EDITED`, `UPDATED_TIME` | `EditInfo` |

- `Mention { start, end, target }` uses **UTF-16 code-unit** offsets, as the official
  clients compute them. `target` is `MentionTarget::User(Mid)` (`"M"`) or `All`
  (`"A": "1"`). `byte_range(text)` and `Mention::from_byte_range(text, range, target)`
  convert to and from Rust byte offsets. They return `None` for offsets past the end or
  inside a surrogate pair. The free functions `utf16_to_byte` and `byte_to_utf16` do the
  same for one offset. `parse_mentions` accepts `S`/`E` as decimal strings or numbers;
  `encode_mentions` writes strings, as linejs does.
- `Sticon { start, end, product_id, sticon_id, version, resource_type }` (one inline LINE
  emoji) uses UTF-16 offsets too; `Sticon::byte_range(text)` converts them like
  `Mention::byte_range`.

## Rich content (`line_core::objects::rich`)

Research: [webview.md §1.4](../prepare/webview.md#14-flex-messages-rich-messages-and-html-messages-are-native)
and [§4](../prepare/webview.md#4-security-policy-for-any-web-content-all-options).

A Flex, rich (imagemap) or HTML message reduced to what the GUI draws natively, with no
web engine. `line-service` builds it ([`line_service::rich`](service.md#rich-content-line_servicerich));
the GUI only draws it.

- `RichContent { blocks: Vec<RichNode> }`: the top-level nodes, top to bottom; never empty.
  `text()` flattens it for 「コピー」 (every text and button label on its own line, the
  children of a horizontal box on one line separated by spaces); `links()` lists the
  distinct links in document order.
- `RichNode` is `Box { layout: RichLayout, children }` (`Vertical` or `Horizontal`),
  `Text { text, bold, link: Option<WebLink> }`, `Button { label, link: Option<WebLink> }`
  (an empty label for a tappable image or box; without a link it does nothing) or
  `Separator`.
- `WebLink` is an `https://` URL that the GUI opens in the system browser. `WebLink::parse`
  (and deserialization) rejects every other scheme, an empty host, user info (`user@`), any
  whitespace, control or invisible formatting character (bidi overrides, zero-width
  characters), and more than `WebLink::MAX_LEN` (10 000) bytes. `Debug` prints
  `WebLink(<redacted>)`.

## Reactions (`line_core::objects::reaction`)

Research: [line-api.md §4.4](../prepare/line-api.md#44-messages) and
[§5.7](../prepare/line-api.md#57-operation-and-optype).

- `PredefinedReaction`: `Nice = 2`, `Love = 3`, `Fun = 4`, `Amazing = 5`, `Sad = 6`,
  `Omg = 7`. Anything else is kept as `Unknown`.
- `ReactionKind`: `Predefined(PredefinedReaction)` or `Paid(PaidReaction)`.
- `Reaction { from, at, kind }` is one entry of `Message.reactions`.
- `ReactionChange::parse(param2)` decodes the JSON of OpType 139/140:
  `{"chatMid": …, "curr": {"predefinedReactionType": n} | {"paidReactionType": {…}} | null}`.
  `current == None` means the reaction was removed (`curr` is `null` or absent).
  `predefinedReactionType` may be a number or a decimal string. A `curr` with neither type
  is an error.

## Other value objects (`line_core::objects::{message, contact, e2ee, send}`)

Research: [line-api.md §5](../prepare/line-api.md#5-core-data-model) and
[e2ee.md §18](../prepare/e2ee.md#18-implementation-notes-for-line4linux-rs).

- `objects::message`: `RelatedMessage { id, relation: RelationType }` (reply/forward
  target) and `ReadMarker { chat, reader, up_to }`. For our own reads
  (`SEND_CHAT_CHECKED`), `reader` is our mid.
- `objects::contact`: `ContactStatus` and `ContactRelation`.
- `objects::e2ee`: `E2eeState` is `Plain`, `Sealed(SealVersion::{V1, V2})`, or
  `CannotDecrypt { reason: DecryptFailure }`, where `DecryptFailure` is one of
  `UnknownKeyId`, `MissingKey`, `AuthenticationFailed`, `Malformed` or
  `UnsupportedVersion`. `KeyFingerprint` is a display string for "key changed".
  `PlaintextConsent` (`NotAsked`, `Granted`, `Refused`) records the owner decision to ask
  once per chat ([line-api.md §4.4](../prepare/line-api.md#44-messages)).
- `objects::send`: `SendState` tracks the send queue: `Queued`, `AwaitingConsent`,
  `Sending`, `Sent { id }`, or `Failed { reason: SendFailure }`.

## Entities (`line_core::entities`)

Research: [line-api.md §5](../prepare/line-api.md#5-core-data-model).

- `entities::message::Message` holds `id`, `chat`, `from`, `to`, `created_at`,
  `content_type`, `text: Option<Redacted<String>>`, `metadata`,
  `rich: Option<Redacted<RichContent>>`, `related: Option<RelatedMessage>` (reply/forward),
  `reactions`, `read_count`, `e2ee`, `unsent` and `client_msg_id`. Invariants:
  - `chat` follows the chat-id rule.
  - `text` is plaintext, already opened if it was sealed. It is `None` for non-text
    content and for messages that could not be decrypted.
  - `rich` is set only on `Flex`, `Rich` and `Html` messages whose source parsed within the
    engine's limits; otherwise the GUI shows `ALT_TEXT`.
  - An unsent message (送信取消) stays, with `unsent = true`.
- `entities::contact::Contact` is a display subset: no phone numbers or e-mail addresses.
  `name()` prefers our override.
- `entities::profile::Profile` is our own profile: `mid`, `display_name`, `status_message`,
  `picture_path` and `region_code` (`regionCode`, e.g. `"JP"`, the country of the ShopService
  `Locale`; `None` when the server sends none).
- `entities::chat::{Chat, GroupExtra}` are the group/room subset; 1:1 chats have no
  `Chat`.

## Domain events (`line_core::event`)

`DomainEvent` lists what changed in LINE's state, decoded from sync operations
([line-api.md §5.7](../prepare/line-api.md#57-operation-and-optype)). The engine
persists each change before it emits the event.

| Variant | Meaning |
|---|---|
| `MessageUpserted(Message)` | received, sent (also from another device), edited, or reactions/read count changed |
| `MessageUnsent { chat, message }` | unsent by the sender; the local copy is kept |
| `ReactionChanged { chat, message, actor, reaction }` | `reaction == None` means the reaction was removed |
| `Read(ReadMarker)` | someone (or we) read up to a message |
| `Membership { chat, member, change: MembershipChange }` | `Joined`, `Left`, `Invited`, `InvitationCancelled`, `InvitationRejected`, `Removed { by }` |
| `ContactUpdated`, `ProfileUpdated`, `ChatUpdated`, `ChatRemoved` | entity changes |
| `KeyChanged { mid, fingerprint }` | a peer's E2EE key changed |
| `MissedCall { chat, caller, at }` | a call we did not answer |
| `OwnKeyChanged` | our own E2EE key was replaced on another device; the user must log in again to open messages sealed to the new key ([e2ee.md §4.4](../prepare/e2ee.md#44-rotation-and-what-a-secondary-device-must-not-do)). The GUI shows a banner until the session ends |

## App-facing view types (`line_core::app`)

The engine `Backend` (`line-service`) and the IPC protocol (`line-ipc`) share these types,
so `line-daemon` forwards engine results and events without translating them
([linux-platform.md §6.2](../prepare/linux-platform.md#62-decision-resolved-2026-12-03-uds--lengthdelimitedcodec--postcard-crate-line-ipc),
[gpui-ce.md §8.3](../prepare/gpui-ce.md#83-threading-model-and-ipc-bridge)).

| Type | Contract |
|---|---|
| `ChatListEntry` | One chat-list row: `chat`, `name`, `has_picture`, `last_message: Option<MessagePreview>`, `unread`, `encryption: ChatEncryption`, `muted`, `favorite`, `last_activity` (sort key, newest first). |
| `ChatEncryption` | `Unknown`, `Sealed`, or `NotSealed(PlaintextConsent)`. The GUI shows the persistent 「暗号化されていません」 badge for `NotSealed`. |
| `HistoryRequest { chat, before, limit }` / `HistoryPage { chat, messages, older }` | Cursor paging. `messages` is ascending by `(created_at, id)`. `older` is the cursor for the next older page; `None` means the start of the chat was reached. `HistoryCursor::before(&message)` builds a cursor. Default page size: `HISTORY_PAGE_SIZE = 50`. |
| `Outgoing { client_msg_id, chat, content, reply_to }` | A send. `OutgoingContent` is `Text { text, mentions, sticons }`, `Sticker`, `Image`/`Video`/`Audio`/`File { path }`, or `Location(Redacted<LocationShare>)` (`LocationShare { title, address, latitude_e6, longitude_e6 }`, coordinates in millionths of a degree so the type stays `Eq`). Mentions and sticons (inline LINE emoji, `REPLACE`) carry UTF-16 offsets into `text`; `ContentMetadata::set_sticons` writes `REPLACE` and `STICON_OWNERSHIP`. Media is a local path that the daemon reads. |
| `OutboxEntry { outgoing, queued_at, state: SendState }` | The send queue as the GUI sees it. A plain send into an unsealable chat waits in `AwaitingConsent` until the user answers. |
| `MediaRequest { source, variant }` → `MediaFile { path }` | `MediaSource` is `Message(id)`, `Sticker { sticker_id, hash, image }` (`hash` is `STKHASH`, which selects the `stickershop/v2` URLs; `image` a `StickerImage`), `Picture(mid)` or `Sticon { product_id, sticon_id }`. `MediaVariant` is `Thumbnail` or `Full`. The file is written atomically, never rewritten in place, and readable by the same user only. |
| `PickerCatalog { stickers, emojis, recent_used, recent_received }` | What the composer's pickers offer, in display order: `StickerPackage { package_id, version, name, kind, hash, stickers }` (`sticker(id)` builds the `Sticker` to send with `STKOPT = kind.option()` and `STKHASH = hash`; `still_image(id)` is the picker's `MediaSource`) and `EmojiPackage { product_id, version, name, emojis }`; then the stickers we sent (`recent_used`) and those others sent us (`recent_received`), each newest first and at most `RECENT_STICKERS` (24). |
| `SearchQuery { text, chat, limit }` → `SearchHit { chat, message, from, at, snippet, matches }` | Local search. `matches` are byte ranges in `snippet`. |
| `LoginStep` | `Qr { url }`, `Pin { pin }`, `Done { me }` or `Error(LoginFailure)`. The URL and PIN are `Redacted` and are never logged or persisted. A login is never retried automatically. `LoginFailure` is `Timeout`, `Cancelled`, `NoSecretService`, `KeyringLocked`, `UpgradeRequired`, `Network`, `Rejected { code }` or `QrRejected { code }`. The two codes are separate namespaces: `Rejected` carries only `TalkException.code` (`ErrorCode`), and `QrRejected` carries only `SecondaryQrCodeException.code` from the QR-login service ([line-api.md §3.2](../prepare/line-api.md#32-qr-login-forsecure-current-needed-for-line-26)). For example, QR code 3 is `NOT_ALLOWED_QR_CODE_LOGIN`, which is not `ErrorCode` 3. |
| `KeyringState` | `NoSecretService`, `NeedsUnlock` or `Ready`. |
| `SyncState` | `Idle`, `Connecting`, `CatchingUp`, `Live` or `Offline { retry_in_secs }`. |
| `SessionState` | `LoggedOut`, `LoggingIn`, `LoggedIn { me }`, `Kicked { reason: KickReason }` or `UpgradeRequired`. |
| `DaemonState { session, keyring, sync, demo }` | Overall state. `demo` is set by `line-daemon --demo`. |
| `Settings { notifications, notification_preview, device, identity, enter_key, font_size, color_scheme, autostart }` | Settings owned by the daemon, so they survive GUI restarts. `Settings::default()` has notifications on, `NotificationPreview::Full`, `DesktopWin`, no identity override, `EnterKey::Send`, `DEFAULT_FONT_SIZE` (16), `ColorScheme::System` and autostart on. `notifications = false` mutes every notification; `notification_preview` is `Full`, `SenderOnly` (「通知に本文を表示しない」) or `Hidden`. `device: DeviceKind` (`DesktopWin` by default, `IosIpad`, `AndroidSecondary`) takes effect at the next login. `DeviceKind::shares_pc_login_slot()` is true for `DesktopWin`: logging in signs out official LINE for Windows/Mac, so the GUI warns before login. `identity: IdentityOverride { app_version, system_version, hostname, model }` replaces those values of the identity profile when `Some`. `Settings::with_device(device)` also drops the two version overrides, whose shape depends on the device type. `enter_key: EnterKey` is what Enter does in the composer: `Send` (default; Shift+Enter inserts a newline) or `Newline` (Ctrl+Enter sends). `font_size` is the GUI's rem size in pixels, within `FONT_SIZES` (14–20). `color_scheme: ColorScheme` is `System`, `Light` or `Dark`. `autostart` starts the daemon with the graphical session. |
| `Snapshot { state, login, settings, chats, outbox }` | The full state, pushed first on every connection and after a resync. The GUI replaces all of its state with it. |
| `AppEvent` | Everything after the snapshot: `Domain(DomainEvent)`, `ChatListUpdated`, `Outbox`, `OutboxRemoved`, `LoginStep`, `Session` (also carries session kicked and upgrade required), `Sync`, `Keyring`, `Settings`, `PickerUpdated` (the picker's catalogue changed: the owned products were refreshed or a sticker was sent; a shown picker asks `GetPicker` again). Events are idempotent upserts. |
| `AppError` | Request failures shared by `Backend` and IPC: `NotLoggedIn`, `NoSecretService`, `KeyringLocked`, `LoginState`, `NotFound`, `Invalid(String)`, `RateLimited`, `Network`, `UpgradeRequired`, `Server { code }` (only `TalkException.code`), `QrLoginRejected { code }` (only `SecondaryQrCodeException.code`), `Unsupported`, `Internal(String)`. The messages are English, for developers; the GUI maps variants to Japanese text. |

## `Redacted<T>`

Research: [linux-platform.md §9.3](../prepare/linux-platform.md#93-logging).

`Redacted<T>` wraps secrets and message bodies. `Debug` and `Display` print
`<redacted>`. The value is reachable only through `expose()` and `into_inner()`, so those
call sites are the ones to audit. Serde is transparent: a `Redacted<String>` crosses IPC
like a `String`. Message text, previews, search text, snippets, the login QR URL and the
PIN are all `Redacted`.
