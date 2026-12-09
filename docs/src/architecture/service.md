# line-service engine contracts

`line-service` is the daemon engine. Until M3 it holds the engine's contracts, an in-memory
fake for each of them, and `DemoBackend`, a synthetic engine that lets `line-daemon --demo`
and `line-gui` run end to end before the real engine exists. The real implementations
(sqlx/SQLCipher storage, the oo7 keyring, the `/SYNC4` long-poll) come in later
milestones behind the same traits.

Dependencies: `line-core` (all view and domain types), [`line-api`](api.md) (`ApiError`,
`ReqSeqSource`, `TalkApi::sync`), `line-protocol` (the generated sync types in
`line_protocol::idl`), tokio. `line-service` does **not** depend on `line-ipc`: the daemon
adapts `Backend` to the IPC `Handler`. All async traits use return-position
`impl Future<Output = …> + Send` and take `&self` (or `&mut self` for the single-owner
`EventSource`). Until M3 no non-test code uses sqlx, so `sqlx` and `libsqlite3-sys` are
dev-dependencies that only keep `tests/sqlcipher.rs` building.

## `Backend` (`line_service::backend`)

What `line-daemon` serves. One method per [`line_ipc::Request`](ipc.md#frames-line_ipcprotocol)
variant that reaches the engine, plus the snapshot and the event stream. `ActivateGui` and
`SetFocus` are handled by the daemon itself.

```rust,ignore
pub const EVENT_CHANNEL_CAPACITY: usize = 1024;

pub trait Backend: Send + Sync + 'static {
    fn snapshot(&self) -> impl Future<Output = Snapshot> + Send;
    fn subscribe(&self) -> tokio::sync::broadcast::Receiver<AppEvent>;
    fn list_chats(&self) -> impl Future<Output = Result<Vec<ChatListEntry>, AppError>> + Send;
    fn get_chat(&self, chat: ChatId) -> … Result<Option<Chat>, AppError>;
    fn get_contacts(&self, mids: Vec<Mid>) -> … Result<Vec<Contact>, AppError>;
    fn load_history(&self, request: HistoryRequest) -> … Result<HistoryPage, AppError>;
    fn send(&self, outgoing: Outgoing) -> … Result<(), AppError>;
    fn retry_send(&self, client_msg_id: ClientMsgId) -> … Result<(), AppError>;
    fn discard_send(&self, client_msg_id: ClientMsgId) -> … Result<(), AppError>;
    fn mark_read(&self, chat: ChatId, up_to: MessageId) -> … Result<(), AppError>;
    fn react(&self, message: MessageId, reaction: PredefinedReaction) -> … Result<(), AppError>;
    fn unreact(&self, message: MessageId) -> … Result<(), AppError>;
    fn unsend(&self, message: MessageId) -> … Result<(), AppError>;
    fn fetch_media(&self, request: MediaRequest) -> … Result<MediaFile, AppError>;
    fn search(&self, query: SearchQuery) -> … Result<Vec<SearchHit>, AppError>;
    fn start_login(&self) -> … Result<(), AppError>;
    fn cancel_login(&self) -> … Result<(), AppError>;
    fn logout(&self) -> … Result<(), AppError>;
    fn unlock_keyring(&self) -> … Result<(), AppError>;
    fn settings(&self) -> … Result<Settings, AppError>;
    fn set_settings(&self, settings: Settings) -> … Result<(), AppError>;
    fn set_plaintext_consent(&self, chat: ChatId, consent: PlaintextConsent) -> … Result<(), AppError>;
    fn picker(&self) -> … Result<PickerCatalog, AppError>;
}
```

Every type comes from [`line_core::app`](core.md#app-facing-view-types-line_coreapp), so a
`Request` maps to one call and the result to one `Response` (`Ok(())` → `Response::Done`).

- **Events.** Every state change is published as an `AppEvent` on a `broadcast` channel.
  Any number of subscribers (each IPC client, notifications, the tray) receive every event
  emitted after they subscribed, in order. Domain changes are persisted before they are
  emitted.
- **Snapshot consistency.** Subscribe first, then take the snapshot. The snapshot
  reflects at least every event emitted before it was taken, and events are idempotent
  upserts, so an event the snapshot already reflects is harmless. A subscriber that gets
  `RecvError::Lagged` takes a new snapshot (the daemon then sends `ResyncRequired`). A
  `Session` event need not be followed by per-row events for the chat list and outbox it
  replaces: the daemon resyncs every client (`ResyncRequired` and a fresh snapshot) after
  each one.
- **Commands** return once accepted or queued; effects arrive as events. `send` emits
  `Outbox` for each state (`Queued` → `Sending` → `Sent`), then `MessageUpserted` with
  `client_msg_id` set, then `OutboxRemoved`. A repeated `client_msg_id` still in the
  outbox is ignored. A send to a chat that cannot be sealed waits in `AwaitingConsent`
  until `set_plaintext_consent`, and fails with `PlaintextRefused` if the answer is no
  (owner decision: ask once per chat). `mark_read` emits `Read` and the updated
  `ChatListUpdated`; `react`/`unreact` emit `ReactionChanged`; `unsend` emits
  `MessageUnsent` (the local copy is kept, marked 送信取消).
- **Login** is QR + PIN only and never retried automatically: `start_login` emits
  `Session(LoggingIn)`, then `LoginStep::Qr`, `LoginStep::Pin`, and `LoginStep::Done` with
  `Session(LoggedIn)`, or `LoginStep::Error`. It fails with `NoSecretService` or
  `KeyringLocked` when credentials could not be stored, and with `LoginState` while a
  login runs or a session exists.
- **Errors** are `AppError`: `NotLoggedIn` for session-bound requests without a session,
  `NotFound` for unknown chats, messages and outbox entries, `Invalid` for requests that
  are not allowed (unsending someone else's message, retrying an entry that did not fail),
  `Unsupported` for what an implementation cannot do.
- `fetch_media` returns an absolute path to a complete file that is never rewritten in
  place (media crosses IPC as paths).
- `picker` lists the sticker packages and emoji products the user can send from (a real data
  source is issue #48); their images come through `fetch_media` (`MediaSource::Sticker`,
  `MediaSource::Sticon`).
- `set_settings` first runs `validate_settings`: `font_size` must lie in `FONT_SIZES`
  (14–20), and the device type's pinned identity profile with `identity` applied
  (`IdentityProfile::with_override`) must pass `IdentityProfile::validate`, so the client
  never claims values no official client sends. Otherwise it fails with `Invalid` and stores
  nothing. The stored settings outlive GUI connections and sessions. A real engine applies
  `device` at the next login and `identity` from the next request or login; the daemon, not
  the Backend, applies `autostart` to the daemon unit or the XDG autostart entry
  ([linux-platform.md §5.4](../prepare/linux-platform.md#54-autostart)).

## `SecretStore` (`line_service::secret`)

Credentials live in the Secret Service, one item per account and kind
([linux-platform.md §3.5](../prepare/linux-platform.md#35-what-goes-into-the-keyring-vs-sqlite),
[§3.6](../prepare/linux-platform.md#36-attribute-schema-proposal)).

```rust,ignore
pub struct AccountId(Uuid);                 // random v4, never the mid; Display = hyphenated
pub enum SecretKind { Session, DbKey, E2eeSelf }   // attribute(): "session" | "db-key" | "e2ee-self"
pub struct Secret(Redacted<Zeroizing<Vec<u8>>>);   // Debug prints Secret(<redacted>); zeroed on drop
pub fn attributes(account: &AccountId, kind: SecretKind) -> [(&'static str, String); 5];
pub enum SecretError { NoProvider, Locked, Dismissed, Backend(String) }   // → AppError

pub trait SecretStore: Send + Sync {
    fn state(&self) -> … KeyringState;                       // NoSecretService | NeedsUnlock | Ready
    fn unlock(&self) -> … Result<(), SecretError>;
    fn get(&self, account: &AccountId, kind: SecretKind) -> … Result<Option<Secret>, SecretError>;
    fn put(&self, account: &AccountId, kind: SecretKind, secret: Secret) -> … Result<(), SecretError>;
    fn delete(&self, account: &AccountId, kind: SecretKind) -> … Result<(), SecretError>;
}
```

| Attribute | Value |
|---|---|
| `xdg:schema` | `SECRET_SCHEMA` = `io.github.haruki_nikaidou.Line4Linux.Secret` |
| `application` | `SECRET_APPLICATION` = `io.github.haruki_nikaidou.Line4Linux` |
| `account` | the `AccountId` |
| `kind` | `SecretKind::attribute()` |
| `version` | `SECRET_PAYLOAD_VERSION` = `1` |

Invariants:

- Without a provider every operation fails with `NoProvider`; the daemon stays in
  `NoSecretService` and refuses to log in (owner decision,
  [§3.8](../prepare/linux-platform.md#38-no-provider-headless-bare-wm-ci)). There is no
  fallback file.
- While the collection is locked, `get`/`put`/`delete` fail with `Locked` and never
  prompt. Only `unlock` prompts (the provider shows its own dialog); a dismissed prompt is
  `Dismissed` and the state stays `NeedsUnlock`
  ([§3.7](../prepare/linux-platform.md#37-locked-collection-daemon-flow)).
- `put` replaces the item of the same (account, kind); `delete` of a missing item
  succeeds. Payloads never reach logs or disk outside the provider.

`SecretError` maps to `AppError::NoSecretService`, `KeyringLocked` (locked or dismissed)
and `Internal`.

## Storage repositories (`line_service::store`)

The repositories follow the schema sketch in
[linux-platform.md §4.6](../prepare/linux-platform.md#46-schema-sketch-migration-0001_initsql-proposal).
A store value is bound to one local account; each method is atomic and may run
concurrently with the others. `Store` is implemented for every type that implements all
six traits.

| Trait | Methods |
|---|---|
| `AccountRepo` | `profile`, `set_profile` (its mid is "me"), `settings` (default until set), `set_settings` |
| `ContactRepo` | `upsert_contact → Upsert`, `contacts(&[Mid])` (order asked, unknown left out) |
| `ChatRepo` | `upsert_chat`, `chat`, `remove_chat`, `set_sealable`, `plaintext_consent` (default `NotAsked`), `set_plaintext_consent`, `list_entry`, `list_entries` |
| `MessageRepo` | `upsert_message → Upsert`, `message`, `history`, `mark_unsent`, `set_reaction`, `set_read_marker`, `read_marker`, `search` |
| `OutboxRepo` | `enqueue → Upsert`, `set_outbox_state`, `outbox_entry`, `remove_outbox`, `outbox` (queue order) |
| `SyncRepo` | `cursor`, `apply_sync(Vec<SyncChange>, SyncCursor)`, `next_req_seq(counter) → i32` |

`Upsert` is `Inserted | Updated | Unchanged`. `StoreError` is `NotFound`,
`ReqSeqExhausted(counter)` or `Backend(String)`; it maps to `AppError::NotFound` or
`Internal`.

Invariants:

- **The chat list is derived**, never written: a chat is listed when it has group or room
  details or at least one message. The row takes its name from the details or the peer's
  contact, the last message by `(created_at, id)` (preview text cut to 100 characters: the
  message text, or `ALT_TEXT` for Flex, rich and HTML messages),
  the unread count (messages from others after our read marker), the badge from
  `set_sealable` plus the stored consent (`Unknown` until probed, `Sealed`, or
  `NotSealed(consent)`), mute and favourite from the details or the contact. Rows sort by
  last activity, newest first, then by chat id.
- **Messages** are keyed by server id and replaced by an upsert, except that an unsent
  message stays unsent and a copy without reactions keeps the stored reactions.
- **Read counts are derived** from read markers: on our own messages, the number of other
  readers whose marker is at or after the message; `None` on others' messages. Read
  markers only move forward.
- **History** pages are oldest first, strictly before the cursor by `(created_at, id)`;
  `limit == 0` means `HISTORY_PAGE_SIZE`; `older` is the first message's cursor while
  older messages exist.
- **Search** is a substring match, ASCII-case-insensitive, so Japanese needs no tokenizer
  (the SQL implementation will use FTS5 `trigram` with a `LIKE` fallback,
  [§4.5](../prepare/linux-platform.md#45-full-text-search-for-japanese-fts5-trigram)).
  Unsent and undecryptable messages are skipped; hits are newest first with a snippet of
  up to 20 characters on each side of the first match and byte ranges of every match in
  it.
- **Outbox** entries are unique by `client_msg_id`; enqueueing a known one is `Unchanged`.
- **`apply_sync`** applies the changes of one sync batch and stores the cursor in one
  transaction ([line-protocol.md §5.4](../prepare/line-protocol.md#54-what-to-persist-sqlite-same-transaction-as-the-applied-ops)).
  A `SyncChange` is a `DomainEvent` with `at` (the operation's `createdTime`, used for
  reaction and membership times). Applying is idempotent; it returns the events that
  changed stored state, so a replayed operation is not notified twice. `MissedCall` has
  no stored state and is always returned; `KeyChanged` stores the peer's latest
  fingerprint; `Membership` updates members and invitees.
- **`next_req_seq`** hands out 0, 1, 2, … per named counter (e.g. `"talk"`). Allocation is
  serialized and persisted before it returns, so a value is never reused, even when the
  request that used it fails; at `i32::MAX` the counter is exhausted rather than wrapping
  ([line-protocol.md §9.3](../prepare/line-protocol.md#93-concurrency-design-line-service-engine-inside-line-daemon),
  [line-api.md §1.4](../prepare/line-api.md#14-reqseq--seq)).

### `StoreReqSeq`: `reqSeq` for `line-api`

Every mutating `TalkApi` call takes a [`line_api::ReqSeq`](api.md#request-sequence-numbers-line_apireq_seq),
which only a `ReqSeqSource` can issue. `StoreReqSeq<S: SyncRepo>` is that source for the
engine:

```rust,ignore
pub const TALK_REQ_SEQ_COUNTER: &str = "talk";
pub struct StoreReqSeq<S> { /* store, counter */ }
impl<S: SyncRepo> StoreReqSeq<S> {
    pub fn new(store: S, counter: impl Into<String>) -> Self;
    pub fn talk(store: S) -> Self;                        // TALK_REQ_SEQ_COUNTER
}
impl<S: SyncRepo> line_api::ReqSeqSource for StoreReqSeq<S> { type Error = StoreError; /* issue = next_req_seq */ }

let seq = ReqSeq::next(&StoreReqSeq::talk(store.clone())).await?;
api.send_message(seq, message).await?;
```

Each value comes from `next_req_seq`, so it is persisted before `line-api` sees it and
never issued twice; values allocated before a restart are skipped. A test drives it with
`FakeStore` (values continue from the store's counter, counters are independent,
exhaustion surfaces as `StoreError::ReqSeqExhausted`).

## `EventSource` (`line_service::sync`)

The sync loop reads operations from one source per account. `LongPollSource` (long-poll
`/SYNC4` over `TalkApi::sync`) is the first implementation; HTTP/2 push fits the same trait
later. Research:
[line-protocol.md §5.3](../prepare/line-protocol.md#53-revision-bookkeeping),
[§9.3](../prepare/line-protocol.md#93-concurrency-design-line-service-engine-inside-line-daemon).
Operations are the generated [`line_protocol::idl`](thrift.md#generated-types-line_protocolidl)
types.

```rust,ignore
pub const SYNC_BATCH_COUNT: i32 = 100;      // SyncRequest.count

pub struct SyncCursor {                     // all zero for a fresh account
    pub revision: i64, pub global_revision: i64, pub individual_revision: i64,
    pub partial_full_syncs: BTreeMap<i32, i64>,
}
impl SyncCursor { pub fn to_request(&self, count: i32) -> idl::SyncRequest; }

pub struct SyncBatch {
    pub operations: Vec<idl::Operation>,    // server order; empty after an idle poll
    pub cursor: SyncCursor,                 // persist with the applied operations
    pub has_more: bool,                     // ask again without delay
    pub resync: Option<Resync>,             // Full { reasons } | Partial { categories }
}
impl SyncBatch { pub fn from_response(previous: &SyncCursor, response: idl::SyncResponse) -> SyncBatch; }

pub trait EventSource: Send {
    fn next_batch(&mut self, cursor: &SyncCursor) -> impl Future<Output = Result<SyncBatch, line_api::ApiError>> + Send;
}

pub struct LongPollSource<T> { /* api */ }
impl<T: TalkApi> LongPollSource<T> { pub fn new(api: T) -> Self; }
impl<T: TalkApi> EventSource for LongPollSource<T> { /* see below */ }
```

`SyncBatch::from_response` applies the §5.3 rules: `revision = max(revision,
op.revision)`; `globalEvents.lastRevision` and `individualEvents.lastRevision` replace
theirs; a full sync sets `revision = nextRevision - 1` (the safe side of the divergence
note, harmless because applying is idempotent); a partial full sync merges
`targetCategories` into `partial_full_syncs`; missing or non-positive revisions never move
the cursor.

`LongPollSource::next_batch` sends `cursor.to_request(SYNC_BATCH_COUNT)` through
`TalkApi::sync`. `Ok(Some(response))` becomes `SyncBatch::from_response(cursor, response)`;
`Ok(None)` (idle 410) and `Err(Retryable(PollAgain))` (408) become an empty batch with the
same cursor; every other error is returned unchanged.

**Errors are `line_api::ApiError`, not a sync-specific type.** `ApiError` already carries
what the sync loop acts on: the `LogoutReason` (→ `SessionState::Kicked` via
`kick_reason()`), the rate-limit signal, `MustUpgrade`, the retry class, and the transport
or decode cause. A separate enum would either copy it or lose detail (a `LoggedOut { code }`
cannot produce the kick reason). With `ApiError`, the sync loop uses the same
error-handling table as every other call ([api.md](api.md#apierror--user-visible-state)):

| `ApiError` from `next_batch` | Sync loop |
|---|---|
| `LoggedOut { reason }` | stop; `SessionState::Kicked { reason: reason.kick_reason() }` |
| `MustUpgrade` | stop; `SessionState::UpgradeRequired`, no retry |
| `Retryable(RefreshToken)` | refresh the token, poll again; a failed refresh is `LoggedOut` |
| `Retryable(Once \| BackOff \| RefreshMediaFlow)`, `RateLimited(_)`, `Transport(_)`, `Protocol(_)` | `SyncState::Offline`, exponential backoff with jitter ([§5.6](../prepare/line-protocol.md#56-intervals-and-backoff)), then poll again |
| `NotCapable`, `InvalidRequest`, `NotFound`, `E2ee`, `LoginRejected`, `LoginExpired` | not expected from `sync`; treated like a transport error (back off) |

Contract: the source never persists anything. The task that owns it is the only writer of
the cursor: it applies the batch and stores `SyncBatch::cursor` with `apply_sync`, then
passes that cursor to the next call. Dropping a pending `next_batch` loses nothing. The
source never retries (hard rule 5); the caller decides by the error class.

## Rich content (`line_service::rich`)

Flex, rich (imagemap) and HTML messages are drawn natively from a
[`RichContent`](core.md#rich-content-line_coreobjectsrich) tree, never by a web engine
([webview.md §1.4](../prepare/webview.md#14-flex-messages-rich-messages-and-html-messages-are-native),
[§4](../prepare/webview.md#4-security-policy-for-any-web-content-all-options)). The engine
builds the tree when a message enters it and stores it on `Message::rich`; the GUI only
draws it.

```rust,ignore
pub const MAX_SOURCE_BYTES: usize = 64 * 1024;  // FLEX_JSON / MARKUP_JSON / HTML_CONTENT
pub const MAX_NODES: usize = 512;               // bubbles, components and spans
pub const MAX_DEPTH: usize = 12;                // the bubble is depth 1
pub const MAX_CHILDREN: usize = 48;             // per box, carousel, text or scene
pub const MAX_TEXT_CHARS: usize = 4096;         // per text, label or HTML body
pub enum RichError { NotRich, Missing, TooLarge, Malformed, Empty }

pub fn parse(content_type: ContentType, metadata: &ContentMetadata) -> Result<RichContent, RichError>;
pub fn parse_flex(source: &str) -> Result<RichContent, RichError>;
pub fn parse_markup(source: &str, alt: Option<&str>) -> Result<RichContent, RichError>;
pub fn parse_html(source: &str) -> Result<RichContent, RichError>;
```

`parse` picks the source by content type: `FLEX_JSON` for `Flex`, `MARKUP_JSON` (with
`ALT_TEXT`) for `Rich`, `HTML_CONTENT` for `Html`; any other type is `NotRich`. A source over
a limit is `TooLarge`, a JSON shape it does not expect is `Malformed`, a tree with nothing to
show is `Empty`. On any error `Message::rich` stays `None` and the GUI shows `ALT_TEXT`.

- **Flex.** A bubble's blocks in order (header, hero, body, footer), carousel bubbles one
  after another with a separator between. `box` keeps its direction (`horizontal` and
  `baseline` become `Horizontal`); a box with one child is that child. `text` (its `span`
  contents joined when present) keeps `weight: bold`; `button` keeps its action's `label`;
  `separator` stays. Images are not fetched: a tappable `image`, `video`, `box` or bubble
  becomes a button. `filler`, `spacer`, `icon` and unknown component types show nothing.
  JSON that was stringified twice is unwrapped once.
- **Rich.** The image is not fetched either: `ALT_TEXT`, then one button per distinct web
  link of the initial scene's listeners (`canvas.initialScene`, default `scene1`), or of
  every action when the scene has no listeners. The label is the action's `text`.
- **HTML.** Text only, in one linear pass without a DOM: tags are dropped, block tags and
  `<br>` break lines, comments and the content of `script`, `style`, `head`, `title`,
  `template`, `noscript`, `iframe`, `object`, `svg` and `math` are skipped, numeric and the
  common named character references are decoded, whitespace collapses. There are no links.
- **Links.** Only a `uri` action links, through `WebLink::parse` (`https://` only). On
  desktop `altUri.desktop` replaces `uri` when it is set, as in the official clients. Other
  actions (`postback`, `message`, `datetimepicker`, …) keep their label and do nothing: the
  client builds no automation (hard rule 5). No link preview is requested
  ([e2ee.md §16](../prepare/e2ee.md) D11).
- Texts are trimmed; control characters other than line breaks are dropped (tabs become
  spaces).

## Fakes

| Fake | Behaviour |
|---|---|
| `FakeSecretStore` | In-memory keyring with a scripted state: `new(state)`, `set_state` (provider appears, collection re-locks; items survive), `dismiss_unlock(bool)`, `item_count()`. `unlock` moves `NeedsUnlock` to `Ready`. Clones share the keyring. |
| `FakeStore` | Implements all six repositories with the invariants above; one lock per call, so `apply_sync` is trivially atomic. Clones share data. |
| `FakeEventSource` | `FakeEventSource::new() -> (source, FakeEventFeed)`. The feed `push`es answers (`Result<SyncBatch, ApiError>`); `next_batch` waits for the next one, records the cursor it was asked with (`requested_cursors()`), and returns `feed_dropped()` (an `ApiError::Transport` connection error, like `FakeLineApi`'s unscripted calls) once the feed is dropped and drained. |

`LongPollSource` needs no fake of its own: its test runs it over `line_api::fake::FakeLineApi`.

Unit tests next to each fake cover: keyring isolation per (account, kind), replacement,
the no-provider and locked/dismissed flows and the attribute schema; history paging with
equal timestamps, the derived chat list (names, unread, badge, consent, sort), derived
read counts and forward-only markers, sticky unsent and reactions, search with Japanese
and ASCII text and snippet boundaries, outbox idempotency, `apply_sync` replays,
`reqSeq` per counter up to exhaustion and `StoreReqSeq` issuing `line_api::ReqSeq` values
from the store; `SyncBatch::from_response` for operations, replays, idle polls, full and
partial resyncs; and `LongPollSource` over a scripted `FakeLineApi` (idle 410 and 408 as
empty batches, the advanced cursor in the next request, `RateLimited` and `LoggedOut`
passed through unchanged).

## `DemoBackend` (feature `demo`)

```rust,ignore
pub struct DemoConfig {
    pub seed: u64,
    pub cache_dir: PathBuf,                    // media fetches write here
    pub incoming_interval: Option<Duration>,   // incoming script period; None = off
    pub step_delay: Duration,                  // login steps (×3) and send states
    pub start_logged_in: bool,                 // only honoured when keyring is Ready
    pub keyring: KeyringState,                 // to show NoSecretService / NeedsUnlock
    pub dismiss_first_unlock: bool,            // the first unlock_keyring is dismissed
    pub login_failure: Option<LoginFailure>,   // how the scripted login ends; None = logged in
    pub kick_after: Option<Duration>,          // every session is kicked after this long
}
DemoConfig::new(seed, cache_dir)               // logged in, Ready, every 30 s, 800 ms steps,
                                               // logins succeed, never kicked
DemoBackend::new(config).await                 // inside a tokio runtime; implements Backend
Fixtures::generate(seed) -> Fixtures           // pure; same seed → equal fixtures
pub const FAIL_TRIGGER: &str = "送信失敗";
```

`DemoBackend` loads `Fixtures::generate(seed)` into a `FakeStore`, keeps its session
secret in a `FakeSecretStore`, and reports `DaemonState { demo: true, .. }`.

**Fixtures.** A small PRNG (SplitMix64) drives everything, so the same seed gives
identical fixtures and different seeds give different mids, names, texts and timelines
(tested). The shape is fixed: our profile 「デモユーザー」, eight contacts with invented
nicknames, five 1:1 chats, two groups (one muted, one with an invitee) and one room. The
history ends shortly before 2026-12-01 00:00 JST. It contains:

- every MVP content kind: text, sticker (static and animated), inline emoji (`REPLACE`
  sticons), image, video, audio, file, a reply, mentions of us and of everyone, reactions;
- older photos and files whose `FILE_EXPIRE_TIMESTAMP` has passed (their objects are gone);
- a sticker-heavy room (60 messages, mostly animated stickers), to scroll through many
  animations;
- an edited message (`EDITED`, `UPDATED_TIME`), a call record (`CALL` with `DURATION`) and a
  system message (`CHATEVENT` with its text);
- receive-only content in the second group, from the synthetic sources of
  `line_service::rich` with their `ALT_TEXT`: a Flex bubble, a Flex carousel, a rich message
  (`MARKUP_JSON`), an HTML message, a Flex message whose `FLEX_JSON` is cut off (it falls back
  to `ALT_TEXT`) and a payment message the GUI cannot show (`ALT_TEXT` only);
- unsent messages from us and from a peer;
- E2EE states: sealed (v2 and some v1), plain chats with the 「暗号化されていません」 badge
  (one not asked yet, one granted), undecryptable messages (missing key, unknown key id);
- read markers giving unread counts and read counts, including our messages a peer has not
  read;
- an outbox with one failed send and one send waiting for plaintext consent;
- a first chat with 122 messages (three history pages) ending with one message of each kind;
- a picker catalogue: three sticker packages of eight stickers (the last one animated) and two
  emoji products of sixteen emoji, with invented names.

Names and texts are invented; mids, ids and object ids are random hex (hard rule 3).

**Behaviour.** Everything in `Backend` works in memory:

- Sends go through the outbox state machine with `step_delay` between states, honour the
  chat's badge and consent, and build the server copy (sealed, or plain where consent was
  granted) with the mention, sticon (`REPLACE`, `STICON_OWNERSHIP`) and sticker metadata of
  the request. Media sends check that the local file is readable, else `MediaUnreadable`. A
  text containing `FAIL_TRIGGER` fails with `Network` on its first attempt; a retry
  succeeds.
- `unsend` refuses our messages older than 24 hours with `AppError::Server { code: 71 }`,
  the unsend window seen on the Chrome surface ([chrome-gateway.md](../prepare/chrome-gateway.md),
  **[UNVERIFIED]** for the native one). Every fixture message is older, so unsending one shows
  the failure; a message sent in the demo can be unsent. Reactions work on any message.
- Outbox transitions are serialized per `client_msg_id`: a delivery claims its entry from
  the moment the send (or retry) hands it over until the entry is sent or has failed, and
  releases it before publishing that final state. While an entry is claimed,
  `discard_send` and `retry_send` fail with `AppError::Invalid` (the message is being
  sent), and a consent answer does not start a second delivery. So a discarded message is
  never sent, and concurrent retries deliver it once.
- The login is scripted: a fake QR URL under `https://line4linux.invalid/`, then a
  six-digit PIN, then `Done`, `step_delay × 3` apart; it can be cancelled. With
  `login_failure` set the attempt ends with `LoginStep::Error` instead: after the QR step,
  or after the PIN step for `Timeout` (the PIN expired). `UpgradeRequired` also moves the
  session to `SessionState::UpgradeRequired`, after which `start_login` fails with
  `AppError::UpgradeRequired`. Nothing retries a login. With `dismiss_first_unlock` set, the
  first `unlock_keyring` fails with `AppError::KeyringLocked` (the prompt was dismissed) and
  the next one unlocks. With `kick_after` set, every session (the start-up one and each later
  login) ends `kick_after` after it began with
  `SessionState::Kicked { reason: OtherDevice }` and the session secret is deleted. Logging
  out deletes the session secret; session-bound requests then return `NotLoggedIn` and the
  snapshot has no chats.
- Every `incoming_interval` while logged in, the next step of a seeded script runs through
  `apply_sync`: an incoming 1:1 text, a group message (sometimes mentioning us), a peer
  read receipt (with republished read counts), a peer reaction to our message, an incoming
  sticker, a peer key change (`KeyChanged` with a fingerprint), a group image, a peer
  unsending a message, and a missed call (`MissedCall`). The daemon drives notifications
  from the incoming `MessageUpserted` events.
- `fetch_media` writes a small synthetic file into `cache_dir` once (written to a
  temporary name, then renamed) and returns its absolute path: an uncompressed PNG for
  images, profile pictures and video thumbnails, a round character as a still PNG for
  stickers and emoji and as an animated PNG (APNG, 12 frames a second) for animated
  stickers, a one-second WAV tone for audio, a short text file for files. A video's full
  file is `Unsupported`; the files of an expired message are `NotFound`, as OBS answers
  404 ([line-protocol.md §7.6](../prepare/line-protocol.md#76-download-previews-metadata-cdn-patterns)).
- Settings are validated and kept in the `FakeStore` for the daemon's lifetime, so they
  survive GUI restarts. The demo touches no systemd units itself; the daemon applies
  `autostart` for it as for a real engine.
