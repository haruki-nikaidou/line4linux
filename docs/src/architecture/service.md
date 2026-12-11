# line-service engine contracts

`line-service` is the daemon engine. It holds the engine's contracts, an in-memory fake for
each of them, the real implementations (the SQLCipher store
[`SqlStore`](#sqlstore-the-sqlcipher-store), the Secret Service store
[`KeyringSecretStore`](#keyringsecretstore-oo7), the `/SYNC4` long-poll and the
[`SyncLoop`](#syncloop-the-sync-task) that drives it, the key store, the send queue, media,
history and the [picker](#picker-service-line_servicepicker)), the [`Engine`](#engine-line_serviceengine)
that composes them into the daemon's `Backend`, and `DemoBackend`, a synthetic engine for
`line-daemon --demo`.

Dependencies: `line-core` (all view and domain types), [`line-api`](api.md) (`ApiError`,
`ReqSeqSource`, `TalkApi::sync` and `get_last_op_revision`, `RetryPolicy`), `line-protocol`
(the generated sync types in `line_protocol::idl`), tokio, sqlx with SQLCipher
(`libsqlite3-sys` feature `bundled-sqlcipher`), oo7 and zbus, aws-lc-rs (the database key).
`line-service` does **not** depend on `line-ipc`: the daemon adapts `Backend` to the IPC
`Handler`. All async traits use return-position `impl Future<Output = …> + Send` and take
`&self` (or `&mut self` for the single-owner `EventSource` and `SyncHandler`).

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
- `picker` lists the sticker packages and emoji products the user can send from, plus
  `recent_used` (stickers we sent, newest first) and `recent_received` (stickers of the newest
  sticker messages from others, distinct), each at most `RECENT_STICKERS` (24); their images
  come through `fetch_media` (`MediaSource::Sticker`, `MediaSource::Sticon`). The data source
  is ShopService `getOwnedProductSummaries`, mapped by
  [`line_api::shop`](api.md#owned-sticker-and-emoji-products-line_apishop), cached by
  [`StickerRepo`](#storage-repositories-line_servicestore) (migration
  `0003_owned_stickers.sql`: `sticker_package` with `kind`, `hash` and `valid_until`,
  `emoji_package`, `recent_sticker`, and the `message_stickers` index) and refreshed by the
  [picker service](#picker-service-line_servicepicker). `AppEvent::PickerUpdated` tells a shown
  picker to ask again (after a refresh, and after a sticker was sent).
- `set_settings` first runs `validate_settings`: `font_size` must lie in `FONT_SIZES`
  (14–20), and the device type's pinned identity profile with `identity` applied
  (`IdentityProfile::with_override`) must pass `IdentityProfile::validate`, so the client
  never claims values no official client sends. Otherwise it fails with `Invalid` and stores
  nothing. The stored settings outlive GUI connections and sessions. The engine applies
  `device` and `identity` at the next login; a resumed session keeps the device type it logged
  in as (stored in the `session` item) with the current identity override. The daemon, not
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
pub fn label(display_name: &str, kind: SecretKind) -> String;
pub async fn delete_account(secrets: &impl SecretStore, account: &AccountId) -> Result<(), SecretError>;
pub enum SecretError { NoProvider, Locked, Dismissed, Backend(String) }   // → AppError

pub trait SecretStore: Send + Sync {
    fn state(&self) -> … KeyringState;                       // NoSecretService | NeedsUnlock | Ready
    fn unlock(&self) -> … Result<(), SecretError>;
    fn wait_unlocked(&self) -> … Result<(), SecretError>;
    fn get(&self, account: &AccountId, kind: SecretKind) -> … Result<Option<Secret>, SecretError>;
    fn put(&self, account: &AccountId, kind: SecretKind, secret: Secret) -> … Result<(), SecretError>;
    fn delete(&self, account: &AccountId, kind: SecretKind) -> … Result<(), SecretError>;
    fn accounts(&self, kind: SecretKind) -> … Result<Vec<AccountId>, SecretError>;   // sorted
    fn set_display_name(&self, account: &AccountId, display_name: &str) -> … Result<(), SecretError>;
}
```

| Attribute | Value |
|---|---|
| `xdg:schema` | `SECRET_SCHEMA` = `io.github.haruki_nikaidou.Line4Linux.Secret` |
| `application` | `SECRET_APPLICATION` = `io.github.haruki_nikaidou.Line4Linux` |
| `account` | the `AccountId` |
| `kind` | `SecretKind::attribute()` |
| `version` | `SECRET_PAYLOAD_VERSION` = `1` |

The label (`label`) is `line4linux (<表示名>) – <kind> [io.github.haruki_nikaidou.Line4Linux]`;
until `set_display_name` names the account, `<表示名>` is the account id. Payloads are UTF-8
JSON. The `db-key` payload is `{"key":"<64 hex>"}` ([`DbKey`](#sqlstore-the-sqlcipher-store)),
the `e2ee-self` payload is the keychain JSON of the
[E2EE key store](#e2ee-key-store-and-receive-pipeline-line_servicee2ee); the `session` payload
is [`SessionPayload`](#engine-line_serviceengine).

**Finding the account at start-up.** The database is encrypted with the account's `db-key`,
so the account id cannot be read from it. The keyring is the only record of it:
`accounts(SecretKind::DbKey)` searches by `xdg:schema`, `application`, `kind = db-key` and
`version` (the attributes without `account`) and returns the `account` attribute of each hit.
There is no cycle: the lookup needs only the unlocked keyring, then
`DbKey::load_or_create(account)` and `SqlStore::open` follow. An empty list means first run
(a fresh `AccountId::new_random()`); choosing among several accounts belongs to the session
lifecycle.

Invariants:

- Without a provider every operation fails with `NoProvider`; the daemon stays in
  `NoSecretService` and refuses to log in (owner decision,
  [§3.8](../prepare/linux-platform.md#38-no-provider-headless-bare-wm-ci)). There is no
  fallback file.
- While the collection is locked, `get`/`put`/`delete`/`accounts`/`set_display_name` fail with
  `Locked` and never prompt. Only `unlock` prompts (the provider shows its own dialog); a
  dismissed prompt is `Dismissed` and the state stays `NeedsUnlock`
  ([§3.7](../prepare/linux-platform.md#37-locked-collection-daemon-flow)). `wait_unlocked`
  resolves once the collection is unlocked by anyone, so the daemon retries on the user's
  request (`unlock`) or on the provider's signal.
- `put` replaces the item of the same (account, kind); `delete` of a missing item
  succeeds. Payloads never reach logs or disk outside the provider.
- A store may answer `get` from an in-memory copy of an item it read or wrote before, also
  while the collection is locked again, so a re-locking provider causes no prompt storms;
  `delete` (logout) forgets that copy.
- `set_display_name` keeps the name for later `put`s even when relabelling the stored items
  fails.

`SecretError` maps to `AppError::NoSecretService`, `KeyringLocked` (locked or dismissed)
and `Internal`.

### `KeyringSecretStore` (oo7)

```rust,ignore
impl KeyringSecretStore {
    pub fn new() -> Self;                                 // the session bus
    pub fn with_address(address: impl Into<String>) -> Self;   // e.g. a private test bus
}
impl SecretStore for KeyringSecretStore { /* … */ }
```

Items live in the provider's default collection (alias `default`), with the attributes
above and content type `text/plain`.

- **No provider.** A missing session bus, or `ServiceUnknown` / `NameHasNoOwner` for
  `org.freedesktop.secrets`, is `NoProvider`, and `state()` is `NoSecretService`. `state()`
  logs any other provider failure and also reports `NoSecretService`.
- **Locked.** Item operations check the default collection first and answer `Locked`
  rather than let the provider prompt; a missing default collection counts as locked.
  `unlock` creates the default collection when there is none and unlocks it from the
  daemon's own connection (prompts are bound to the caller's connection). `wait_unlocked`
  subscribes to every signal of the provider (the collection's `PropertiesChanged`,
  `CollectionChanged`, …) and to its `NameOwnerChanged`, and re-checks on each.
- **Memory.** Every item read or written stays in zeroizing memory for the process; `get`
  answers from there first; `delete` forgets it.
- **Reconnects.** The connection is opened on first use and dropped after any failure
  other than `Locked` or `Dismissed`, so a provider that restarted or appeared later is
  picked up by the next call.

## Storage repositories (`line_service::store`)

The repositories follow the schema sketch in
[linux-platform.md §4.6](../prepare/linux-platform.md#46-schema-sketch-migration-0001_initsql-proposal).
A store value is bound to one local account; each method is atomic and may run
concurrently with the others. `Store` is implemented for every type that implements all
ten traits.

| Trait | Methods |
|---|---|
| `AccountRepo` | `profile`, `set_profile` (its mid is "me"), `settings` (default until set), `set_settings` |
| `ContactRepo` | `upsert_contact → Upsert`, `contacts(&[Mid])` (order asked, unknown left out) |
| `ChatRepo` | `upsert_chat`, `chat`, `remove_chat`, `set_sealable`, `plaintext_consent` (default `NotAsked`), `set_plaintext_consent`, `list_entry`, `list_entries` |
| `MessageRepo` | `upsert_message → Upsert`, `message`, `history`, `mark_unsent`, `set_reaction`, `set_read_marker`, `read_marker`, `search` |
| `OutboxRepo` | `enqueue → Upsert`, `set_outbox_state`, `outbox_entry`, `remove_outbox`, `outbox` (queue order) |
| `SyncRepo` | `cursor`, `apply_sync(Vec<SyncChange>, SyncCursor)`, `next_req_seq(counter) → i32` |
| `MediaKeyRepo` | `put_media_key(MessageId, &Secret32)` (replaces an earlier key), `media_key(MessageId) → Option<Secret32>` |
| `E2eeRepo` | `peer_key`, `put_peer_key`, `tofu_key`, `record_key_change`, `group_key`, `put_group_key`, `next_nonce`, `check_replay → ReplayCheck`, `prune_replay` (see [E2EE key store](#e2ee-key-store-and-receive-pipeline-line_servicee2ee)) |
| `MediaRepo` | `attachment`, `upsert_attachment`, `touch_cache`, `cache_total`, `oldest_cache_entry`, `remove_cache_entry` (see [Media pipeline](#media-pipeline-and-cache-line_servicemedia)) |
| `StickerRepo` | `replace_sticker_packages(Vec<(StickerPackage, Option<Timestamp>)>, at)`, `replace_emoji_packages`, `record_sticker_use(&Sticker, at)`, `picker(now) → PickerCatalog` |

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
- **Search** is a substring match, ASCII-case-insensitive, so Japanese needs no tokenizer.
  Unsent and undecryptable messages are skipped; hits are newest first with a snippet of
  up to 20 characters on each side of the first match and byte ranges of every match in
  it.
- **Outbox** entries are unique by `client_msg_id`; enqueueing a known one is `Unchanged`.
- **`apply_sync`** applies the changes of one sync batch and stores the cursor in one
  transaction ([line-protocol.md §5.4](../prepare/line-protocol.md#54-what-to-persist-sqlite-same-transaction-as-the-applied-ops)).
  A `SyncChange` is a `DomainEvent` with `at` (the operation's `createdTime`, used for
  reaction and membership times). Applying is idempotent; it returns the events that
  changed stored state, so a replayed operation is not notified twice. `MissedCall` and
  `OwnKeyChanged` have no stored state and are always returned; `KeyChanged` stores the
  peer's latest fingerprint; `Membership` updates members and invitees.
- **`next_req_seq`** hands out 0, 1, 2, … per named counter (e.g. `"talk"`). Allocation is
  serialized and persisted before it returns, so a value is never reused, even when the
  request that used it fails; at `i32::MAX` the counter is exhausted rather than wrapping
  ([line-protocol.md §9.3](../prepare/line-protocol.md#93-concurrency-design-line-service-engine-inside-line-daemon),
  [line-api.md §1.4](../prepare/line-api.md#14-reqseq--seq)).
- **Media keys** (`e2ee_media_key`, migration 0002) hold the `keyMaterial` of sealed media
  messages by message id, written when such a message is opened or sent and read when its
  media is fetched ([e2ee.md §10](../prepare/e2ee.md)). They have no foreign key, because the
  receive pipeline writes one before the message row exists, and `remove_chat` leaves them.
- **Owned products and recent stickers.** A replace keeps the given order and drops the
  packages not given; `picker(now)` leaves out packages whose `valid_until` is at or before
  `now` (`None` never expires). `record_sticker_use` keeps one entry per package and sticker
  id, the newest use first, at most `RECENT_STICKERS`. `recent_received` takes the stickers of
  the newest 200 sticker messages (content type 7) from others that are not unsent, distinct,
  newest first, at most `RECENT_STICKERS`; it is empty while no profile is stored. The
  contract tests (`contract_sticker`, both stores) cover order, expiry, replacement, a reused
  sticker moving to the front, the received-sticker filter and both limits.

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
each store (values continue from the store's counter, counters are independent,
exhaustion surfaces as `StoreError::ReqSeqExhausted`).

### `SqlStore`: the SQLCipher store

```rust,ignore
pub const DB_FILE_NAME: &str = "line4linux.db";       // in $XDG_DATA_HOME/line4linux/
pub static MIGRATOR: sqlx::migrate::Migrator;          // crates/line-service/migrations

pub struct DbKey(Zeroizing<[u8; 32]>);                 // Debug prints DbKey(<redacted>)
impl DbKey {
    pub fn generate() -> Self;                         // aws-lc-rs CSPRNG
    pub async fn load_or_create(secrets: &impl SecretStore, account: &AccountId) -> Result<DbKey, SecretError>;
    pub fn to_secret(&self) -> Secret;                 // {"key":"<64 hex>"}
    pub fn from_secret(secret: &Secret) -> Result<DbKey, SecretError>;
}

pub enum OpenError { Io(String), NotADatabase, OtherAccount, Migration(String), Database(String) }

impl SqlStore {                                        // Clone shares the pools
    pub async fn open(path: &Path, key: &DbKey, account: &AccountId) -> Result<SqlStore, OpenError>;
    pub async fn close(&self);
    pub async fn destroy(self) -> std::io::Result<()>;   // close, delete the files (logout)
    pub fn remove_files(path: &Path) -> std::io::Result<()>;   // a database no store has open
}
impl AccountRepo + ContactRepo + ChatRepo + MessageRepo + OutboxRepo + SyncRepo for SqlStore
```

One database belongs to one local account
([linux-platform.md §4](../prepare/linux-platform.md#4-sqlite-with-sqlx-09)): SQLCipher
opens it with the raw 256-bit key of that account's `db-key` item
(`PRAGMA key = "x'<64 hex>'"`, no PBKDF2), which `DbKey::load_or_create` generates and stores
on first run. The `account` table records the account; opening it for another account is
`OtherAccount`, and a key that does not decrypt it is `NotADatabase` (SQLite code 26). Losing
the `db-key` item outside a logout makes the history unreadable; recovery is a fresh login
and re-sync.

- **Files.** `open` creates the parent directory with mode 0700 and the file with 0600
  before sqlx touches it, and restricts both if they exist
  ([§4.7](../prepare/linux-platform.md#47-location-and-permissions)); `-wal` and `-shm`
  inherit the file's mode.
- **Pools.** A writer pool of one connection (WAL, `synchronous = NORMAL`, foreign keys, a
  5 s busy timeout, `PRAGMA optimize` on close) and a read-only reader pool of four. Every
  write runs in a `BEGIN IMMEDIATE` transaction on the writer; reads that take several
  statements run in one read transaction, so they see one snapshot. After 30 s without
  writes, `PRAGMA wal_checkpoint(TRUNCATE)` keeps the `-wal` file small.
- **Migrations.** `open` runs every pending migration before it returns
  ([§4.3](../prepare/linux-platform.md#43-migrations)). `0001_init.sql` is the
  [§4.6](../prepare/linux-platform.md#46-schema-sketch-migration-0001_initsql-proposal) sketch
  for one account, plus the tables later issues fill: TOFU first-seen keys
  (`e2ee_peer_key.first_seen_at`, `e2ee_tofu_key`), the per-chat v2 nonce counter
  (`e2ee_nonce_counter`, never removed with its chat), per-chat capability and plaintext
  consent (`chat_e2ee`), the replay set (`e2ee_replay`), sticker packages and settings
  (`kv`). Unsent messages keep their row with `unsent_at`. `0004_profile_region.sql` adds
  `profile.region_code`. Applied migrations are never edited.
- **Queries** are compile-time checked (`query!`), with the offline data committed in
  `.sqlx/`; `scripts/sqlx-prepare` regenerates it from a throwaway unencrypted database
  built from the migrations, and `scripts/sqlx-prepare --check` verifies it. The two search
  queries over the FTS5 table run at run time.
- **Search** uses the FTS5 `trigram` index (`MATCH` on the quoted query) for queries of three
  or more characters and `LIKE` (with `%`, `_` and `\` escaped) for shorter ones, which
  the trigram index cannot answer
  ([§4.5](../prepare/linux-platform.md#45-full-text-search-for-japanese-fts5-trigram)).
  Both only propose candidates; the match itself, the snippet and the ranges are computed as
  in `FakeStore`, so both stores answer the same.
- **Shutdown.** Call `close` before the process exits: a test binary that exited with open
  connections aborted in `free()` (2026-12-10), consistent with OpenSSL's exit handlers
  freeing state the SQLCipher connections still use **[INFERENCE]**.
- **Logout** forgets the account: `destroy` closes the store and deletes the database with its
  `-wal`, `-shm` and `-journal` files, then `delete_account` deletes the `session`,
  `e2ee-self` and `db-key` items, in that order. Deleting the files first matters: the next
  login finds no `db-key` (`accounts(DbKey)` is empty), starts a new account with a new key,
  and must not meet a file that key cannot open. If deleting an item fails (a locked
  keyring), calling `delete_account` again finishes the job; a leftover `db-key` only means
  the next login reuses that account id and key on a fresh database.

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

| `ApiError` from the loop's calls | Sync loop |
|---|---|
| `LoggedOut { reason }` | stop: `SyncExit::LoggedOut(reason)` → `SessionState::Kicked { reason: reason.kick_reason() }` (`NoSession` after the engine ended the session itself) |
| `MustUpgrade` | stop: `SyncExit::MustUpgrade` → `SessionState::UpgradeRequired`, no retry |
| `RateLimited(_)` | `SyncState::Offline`, pause for `RATE_LIMIT_PAUSE` (5 min ± 20 %), then poll again |
| `Retryable(_)`, `Transport(_)`, `Protocol(_)` | `SyncState::Offline`, back off by `SYNC_BACKOFF` ([§5.6](../prepare/line-protocol.md#56-intervals-and-backoff)), then poll again. `Retryable(RefreshToken)` means `line-api` already refreshed and replayed once; the next poll refreshes again |
| `NotCapable`, `InvalidRequest`, `NotFound`, `E2ee`, `LoginRejected`, `LoginExpired`, `KeyHandOver` | not expected from `sync`; treated like a transport error (back off) |

Contract: the source never persists anything. The task that owns it is the only writer of
the cursor: it applies the batch and stores `SyncBatch::cursor` with `apply_sync`, then
passes that cursor to the next call. Dropping a pending `next_batch` loses nothing. The
source never retries (hard rule 5); the caller decides by the error class.

### `SyncLoop`: the sync task

```rust,ignore
pub enum Resync { Initial, Full { reasons }, Partial { categories } }   // Initial: fresh account
pub enum SyncError { Api(line_api::ApiError), Store(StoreError) }

pub trait SyncHandler: Send {                       // implemented by the engine
    fn decode(&mut self, operations: Vec<idl::Operation>) -> impl Future<Output = Result<Vec<SyncChange>, SyncError>> + Send;
    fn resync(&mut self, resync: &Resync) -> impl Future<Output = Result<(), SyncError>> + Send;
    fn publish(&mut self, events: Vec<DomainEvent>) -> impl Future<Output = ()> + Send;
    fn set_state(&mut self, state: SyncState);
}

pub const SYNC_BACKOFF: RetryPolicy;                // 1.5 s × 2ⁿ, max 60 s, jitter 0.2
pub const RATE_LIMIT_PAUSE: RetryPolicy;            // 5 min, jitter 0.2
pub enum SyncExit { Shutdown, LoggedOut(LogoutReason), MustUpgrade }

impl<E: EventSource, S: SyncRepo, H: SyncHandler, A: TalkApi> SyncLoop<E, S, H, A> {
    pub fn new(source: E, store: S, handler: H, api: A) -> Self;   // api: getLastOpRevision
    pub async fn run(self, shutdown: watch::Receiver<bool>) -> SyncExit;
}
```

One `SyncLoop` per account runs as its own task
([§9.3](../prepare/line-protocol.md#93-concurrency-design-line-service-engine-inside-line-daemon)).
The engine implements `SyncHandler`: `decode` runs the
[`OperationDecoder`](#operationdecoder-optype-to-domain-changes) (the `OpType` mapping and,
through it, the E2EE receive pipeline), `resync` rebuilds local state, `publish` emits the
events (and the chat-list rows they touch) on the `Backend` channel, `set_state` emits
`AppEvent::Sync`. Each step:

1. Resume from the stored cursor (read again after every error, so nothing unstored is
   skipped). With an all-zero cursor (a fresh account), bootstrap first: `getLastOpRevision`,
   then `resync(Resync::Initial)`, then store that revision, in this order, so operations
   between the two are replayed rather than lost
   ([§5.3](../prepare/line-protocol.md#53-revision-bookkeeping)). A non-positive revision is
   ignored: the loop polls from zero and the server's full sync sets the cursor.
2. `next_batch(&cursor)`. A requested resync runs before anything is stored.
3. `decode` the operations, then `apply_sync(changes, batch.cursor)`: changes and cursor in one
   transaction. An idle batch stores nothing. Replayed operations (the `nextRevision - 1`
   overlap, or a batch polled again after a failure) change nothing, because applying is
   idempotent, and are not published twice.
4. `publish` what changed; poll again at once, both after an idle poll and with `has_more`.

Partial full syncs are part of the stored cursor, so they go back to the server in every later
`SyncRequest` (`lastPartialFullSyncs`). Failures follow the table above: the back-off counts
failed steps and resets after the next successful one, so an error storm waits 1.5 s, 3 s, 6 s,
… up to 60 s between polls and never loops hot. A failed `decode` or `resync` stores nothing;
the same cursor is polled again after the back-off.

States: `Connecting` until the first answer, `CatchingUp` during a resync and while
`has_more`, `Live` otherwise, `Offline { retry_in_secs }` while waiting, `Idle` when `run`
returns; each change is reported once. `shutdown` turning `true` (logout, daemon exit) or its
sender being dropped ends the loop at once with `SyncExit::Shutdown`: the pending poll or
back-off is dropped, which loses nothing because the cursor only moves inside `apply_sync`.

The loop never shares a connection with RPCs while it polls: `LegyTransport` opens another
pooled connection whenever every pooled one is busy, so a held `/SYNC4` request never delays a
send ([transport.md](transport.md)).

### `OperationDecoder`: `OpType` to domain changes

```rust,ignore
pub struct Opened { pub e2ee: E2eeState, pub text: Option<Redacted<String>>, pub metadata: ContentMetadata }
pub trait ReceivePipeline: Send {                   // E2EE receive pipeline (e2ee.md §18)
    fn open(&mut self, message: &idl::Message) -> impl Future<Output = Result<Option<Opened>, SyncError>> + Send;
}
pub fn is_sealed(message: &idl::Message) -> bool;   // five or more `chunks`

pub struct SentEchoes { /* reqSeq → chat; Clone shares */ }
impl SentEchoes {
    pub fn new() -> Self;
    pub fn expect(&self, seq: ReqSeq, chat: ChatId); // before our sendMessage goes out
    pub fn forget(&self, seq: ReqSeq);               // the send was given up
}

impl<A: TalkApi, S: MessageRepo, P: ReceivePipeline> OperationDecoder<A, S, P> {
    pub fn new(me: Mid, api: A, store: S, pipeline: P, echoes: SentEchoes) -> Self;
    pub async fn decode(&mut self, operations: Vec<idl::Operation>) -> Result<Vec<SyncChange>, SyncError>;
}
```

`decode` maps each operation of a batch, in server order, to `SyncChange`s with `at` = its
`createdTime` ([line-api.md §5.7](../prepare/line-api.md#57-operation-and-optype)). Params
that do not parse (a missing or invalid mid or message id, reaction JSON that does not
decode, an OpenChat mid) skip the operation; unknown and unhandled types are skipped too.
Only the type is logged, never a param or a message.

| OpType | Change |
|---|---|
| 25 `SEND_MESSAGE`, 26 `RECEIVE_MESSAGE` | `MessageUpserted`, in the chat given by the chat-id rule. A 25 whose `reqSeq` and `to` match a `SentEchoes` entry is dropped (once): the send pipeline stores that message itself. A missing `from` on 25 is our mid |
| 158 `EDIT_MESSAGE`, 159 `NOTIFIED_EDIT_MESSAGE` | `MessageUpserted` of the operation's `message` (its `EDITED` / `UPDATED_TIME` metadata included), replacing the stored copy |
| 40 `SEND_CHAT_CHECKED` | `Read` with our mid as reader (`param1` chat, `param2` message) |
| 55 `NOTIFIED_READ_MESSAGE` | `Read` (`param2` reader, `param3` message); a 1:1 chat is the reader's, whichever mid `param1` holds |
| 64 `DESTROY_MESSAGE`, 65 `NOTIFIED_DESTROY_MESSAGE` | `MessageUnsent` (`param2` message); the local copy is kept, marked 送信取消 |
| 139 `SEND_REACTION`, 140 `NOTIFIED_SEND_REACTION` | `ReactionChanged` (`param1` message, `param2` JSON, `curr: null` = `None`). The actor is us on 139, `param3` on 140; a 140 without `param3` is the peer's only when `chatMid` is a user |
| 60 `NOTIFIED_JOIN_CHAT`, 130 `NOTIFIED_ACCEPT_CHAT_INVITATION` | `Membership { Joined }` for `param2` |
| 61 `NOTIFIED_LEAVE_CHAT`, 128 `NOTIFIED_DELETE_SELF_FROM_CHAT` | `Membership { Left }`; on 61 chat and member come in either order |
| 123 `INVITE_INTO_CHAT`, 124 `NOTIFIED_INVITE_INTO_CHAT` | `Membership { Invited }` for each mid of `param3`; the chat is re-fetched when there is none or one is ours |
| 125 / 126 `(NOTIFIED_)CANCEL_CHAT_INVITATION` | `Membership { InvitationCancelled }` for `param3` |
| 127 `DELETE_SELF_FROM_CHAT`, 131 `REJECT_CHAT_INVITATION` | `Membership { Left }` / `{ InvitationRejected }` for us |
| 129 `ACCEPT_CHAT_INVITATION` | `Membership { Joined }` for us, and the chat is re-fetched |
| 132 `DELETE_OTHER_FROM_CHAT` | `Membership { Removed { by: us } }` for `param3`, or `param2` when `param3` is empty |
| 133 `NOTIFIED_DELETE_OTHER_FROM_CHAT` | `Membership { Removed { by: param2 } }` for `param3` |
| 120 `CREATE_CHAT`, 121 `UPDATE_CHAT`, 122 `NOTIFIED_UPDATE_CHAT` | the chat is re-fetched (`ChatUpdated`) |
| 41 `SEND_CHAT_REMOVED` | `ChatRemoved` |
| 2, 4, 5, 6, 7, 49 (contact ops) | the contact (`param1`) is re-fetched (`ContactUpdated`); our own mid re-fetches our profile |
| 1 `UPDATE_PROFILE` | our profile is re-fetched (`ProfileUpdated`) |
| 50 `NOTIFIED_RECEIVED_CALL` | `MissedCall` from the first user mid of `param1`/`param2` that is not ours: this client cannot answer calls ([line-api.md §4.9](../prepare/line-api.md#49-calls-post-mvp-reference-only)) |
| 51 `CANCEL_CALL` | nothing (the call is already a missed call) |
| 72 `REGISTER_E2EE_PUBLICKEY`, 77 `NOTIFIED_E2EE_KEY_UPDATE` | `OwnKeyChanged` when a param is our mid (re-login notice); a peer's new key is left to the receive pipeline's TOFU check |
| anything else (0, 54, 62, 73–76, …) | nothing |

Membership params are lists separated by `\x1e`; mids other than users and bots are ignored.
Where an operation names no member, the chat is re-fetched instead.

- **Sealed messages.** A message with five or more `chunks` goes to the `ReceivePipeline`
  before it is stored. Its `Opened` gives the E2EE state and text and adds the payload's
  metadata over the envelope's. A message that cannot be opened is still stored, as
  `CannotDecrypt { reason }`; an `Err` (a key fetch that may work later) fails the batch.
  `Ok(None)` drops the message (a possible replay, [e2ee.md §16](../prepare/e2ee.md) D6): it
  is neither stored nor shown. Plain messages are `E2eeState::Plain` with their `text` (text
  content only). The same conversion (`wire_message`) stores messages fetched outside sync
  (initial sync, history).
- **Chats of unsends and reactions** come from the message itself when it is known (decoded
  earlier in the batch, or stored), else from the operation's params; our own mid is never a
  chat.
- **Re-fetches** are collected over the batch: one `getProfile`, one `getContacts` and one
  `getChats` at most, whose results are appended after the other changes, so a membership
  change of the same batch is still reported. A refusal that will not change on a retry
  (`NotFound`, `InvalidRequest`, `NotCapable`) skips the re-fetch; any other error fails the
  batch, which the sync loop polls again after its back-off.
- **`SentEchoes`** is in memory only: the send pipeline adds each `sendMessage` before it goes
  out and forgets it when the send is given up. An echo matches only when its `to` is the chat
  we sent to, since another device numbers its requests on its own. After a restart an echo is
  stored like a message sent from another device.

The unit tests (`sync::decode`) cover each operation type above with synthetic operations over
`FakeLineApi`, `FakeStore` and a scripted pipeline, plus the echo dedupe, a reused `reqSeq`
from another device, a pipeline error, one re-fetch per batch and a refused or failed re-fetch.

## Rate limiter (`line_service::limit`)

```rust,ignore
pub const TOKENS_PER_SECOND: f64 = 3.0;
pub const BURST: u32 = 5;
pub enum LimiterState { Open, Paused { until: tokio::time::Instant, signal: RateLimit }, Blocked }

pub struct RateLimiter { /* Clone shares the bucket and the state */ }
impl RateLimiter {
    pub fn new() -> Self;                                        // full bucket
    pub async fn acquire(&self) -> Result<(), ApiError>;          // one token
    pub async fn wait_ready(&self) -> Result<(), ApiError>;       // until a pause ends
    pub fn observe<T>(&self, result: &Result<T, ApiError>);       // rate-limit signals
    pub fn state(&self) -> LimiterState;
    pub fn subscribe(&self) -> watch::Receiver<LimiterState>;
}

pub struct Limited<A> { /* api + limiter */ }
impl<A> Limited<A> {
    pub fn new(api: A, limiter: RateLimiter) -> Self;
    pub fn limiter(&self) -> &RateLimiter;
    pub fn inner(&self) -> &A;
}
// TalkApi, E2eeKeyApi and ObsTokenSource for Limited<A> where A implements them.
```

The client-side request budget of one session
([line-api.md §6.5](../prepare/line-api.md)). The engine wraps its `LineClient` in `Limited`
once and hands clones to every part that calls LINE, so they share one budget.

- **Bucket.** `BURST` (5) tokens, refilled at `TOKENS_PER_SECOND` (3 per second) on the tokio
  clock. `acquire` takes a token, waiting for the next one when the bucket is empty; waiting
  callers reserve their tokens, so they are served in call order.
- **Pause.** `observe` of `Err(ApiError::RateLimited(signal))` pauses the limiter for
  `RATE_LIMIT_PAUSE` (5 minutes ±20 %); a newer pause replaces an older one only when it ends
  later. While paused, `acquire` fails at once with `RateLimited(signal)`, also for a caller
  that was waiting for a token. `wait_ready` sleeps until the pause ends.
- **Block.** `RateLimited(Code(ABUSE_BLOCK))` blocks the limiter for the life of the process:
  `acquire` and `wait_ready` fail with that error, nothing reaches LINE.
- **`Limited`.** Every call takes a token first and reports its result to `observe`. `sync`
  and `get_last_op_revision` take no token, since the long-poll loop has its own back-off,
  but their signals still pause the limiter. `ObsTokenSource::access_token` is a local read
  and passes straight through; `acquire_obs_token` takes a token.
- **State.** `state()` and `subscribe()` report `Open`, `Paused` or `Blocked`, so the engine
  can surface them. An expired pause is published as `Open` when a call or `state()` notices
  it.

The unit tests (`limit`) run on a paused clock: a burst of 5 and a sixth call a third of a
second later, a pause that fails calls until it ends, a permanent block, and the long-poll
passing while paused.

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
| `FakeSecretStore` | In-memory keyring with a scripted state: `new(state)`, `set_state` (provider appears, collection re-locks; items survive), `dismiss_unlock(bool)`, `item_count()`, `display_name(account)`. `unlock` moves `NeedsUnlock` to `Ready` and wakes `wait_unlocked`. It keeps no in-memory copies, so a locked keyring refuses every `get`. Clones share the keyring. |
| `FakeStore` | Implements all six repositories with the invariants above; one lock per call, so `apply_sync` is trivially atomic. Clones share data. |
| `FakeEventSource` | `FakeEventSource::new() -> (source, FakeEventFeed)`. The feed `push`es answers (`Result<SyncBatch, ApiError>`); `next_batch` waits for the next one, records the cursor it was asked with (`requested_cursors()`), and returns `feed_dropped()` (an `ApiError::Transport` connection error, like `FakeLineApi`'s unscripted calls) once the feed is dropped and drained. |
| `FakeSyncHandler` | `new()` (decodes every operation into nothing) or `with_decoder(fn(&Operation) -> Option<SyncChange>)`. Records a `SyncLog` (`decoded` operations, `resyncs`, `published` events, `states`; `log()`), and `wait_until(|log| …)` waits for a condition on it. `fail_decode(err)` / `fail_resync(err)` queue one failure per call. Clones share the log. |

`LongPollSource` needs no fake of its own: its test runs it over `line_api::fake::FakeLineApi`.

Unit tests next to each fake cover: keyring isolation per (account, kind), replacement,
the no-provider and locked/dismissed flows and the attribute schema; `SyncBatch::from_response`
for operations, replays, idle polls, full and partial resyncs; and `LongPollSource` over a
scripted `FakeLineApi` (idle 410 and 408 as empty batches, the advanced cursor in the next
request, `RateLimited` and `LoggedOut` passed through unchanged). `SyncLoop`'s unit tests run
it over `FakeEventSource`, `FakeStore` and `FakeSyncHandler`: the bootstrap, a replayed
operation stored and published once, the restart from the stored cursor, a failed resync or
decode that stores nothing, partial full syncs kept in the cursor, the exits on `LoggedOut`
and `MustUpgrade`, shutdown during a poll and during a back-off, and on tokio's paused clock
an error storm whose polls are spaced by `SYNC_BACKOFF` (reset by a success) and a rate limit
that pauses for minutes.

The storage contract is one set of tests (`store::contract`, `store_contract_tests!`) run
against both `FakeStore` and `SqlStore`: history paging with equal timestamps, the derived
chat list (names, unread, badge, consent, sort), derived read counts and forward-only
markers, sticky unsent and reactions, what each upsert reports, search with Japanese (2 and
5 characters) and ASCII text, snippet boundaries, search after edits and removals, outbox
order and idempotency, `apply_sync` replays and membership changes, `reqSeq` per counter up
to exhaustion and `StoreReqSeq` issuing `line_api::ReqSeq` values from the store.
Integration tests run the real stores: `tests/storage.rs` migrates an empty database
(modes 0700/0600, every migration recorded, the key read back from the `db-key` item) and
shows that a wrong or missing key fails with SQLite code 26; `tests/keyring.rs` runs
`KeyringSecretStore` against gnome-keyring on a private session bus (schema, label,
replacement, deletion, the `ServiceUnknown` path, a locked collection, a dismissed prompt and
`wait_unlocked` waking on an unlock by someone else); `tests/sync.rs` runs `SyncLoop` with
`LongPollSource` over `LineClient` against `mocked-server` into a `SqlStore`: restarts that
resume from the stored cursor with no lost or repeated operation (catching up with
`hasMoreOps`, then live through held polls), a forgotten cursor answered by a full resync, an
RPC that is not held up by a held poll and runs on another connection, and a kicked session
that ends the loop by itself (`SyncExit::LoggedOut`).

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
  out deletes every keyring item of the account (`delete_account`; the fixtures stay in
  memory); session-bound requests then return `NotLoggedIn` and the snapshot has no chats.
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

## Initial sync and history (`line_service::resync`, `line_service::history`)

```rust,ignore
pub const FETCH_CHUNK: usize = 100;      // mids or chats per getContactsV2 / getChats
pub const MESSAGE_BOX_PAGE: i32 = 100;   // boxes per getMessageBoxes page

pub struct Resyncer<A, S, P> { /* me, api, store, Mutex<pipeline> */ }
impl<A: TalkApi, S: Store, P: ReceivePipeline> Resyncer<A, S, P> {
    pub fn new(me: Mid, api: A, store: S, pipeline: P) -> Self;
    pub async fn run(&self, resync: &Resync) -> Result<Vec<DomainEvent>, SyncError>;
}

pub struct HistoryLoader<A, S, P> { /* me, api, store, Mutex<pipeline>, per-chat state */ }
impl<A: TalkApi, S: Store, P: ReceivePipeline> HistoryLoader<A, S, P> {
    pub fn new(me: Mid, api: A, store: S, pipeline: P) -> Self;
    pub async fn load(&self, request: HistoryRequest) -> Result<HistoryPage, AppError>;
}
```

`Resyncer` is what the engine's `SyncHandler::resync` runs
([line-protocol.md §5.3](../prepare/line-protocol.md)). It returns the events of what changed,
in order, and the caller publishes them. Pass it the rate-limited api (`Limited`), so every
chunk call takes one token.

- **Steps.** `Initial`, `Full` and `Partial` with `SyncCategories::ALL` run every step, in
  this order. Any other `Partial` runs only the steps of its categories (`PROFILE` → 1,
  `CONTACT` → 2, `GROUP` → 3, `MESSAGE` → 4) and ignores the rest.
  1. Profile: `get_profile` → `set_profile`, with `ProfileUpdated` when it differs from the
     stored one. It runs first because the store counts unread messages against our mid.
  2. Contacts: `get_all_contact_ids`, then one `get_contacts` call per 100 mids →
     `upsert_contact`, with `ContactUpdated` when the upsert changed something.
  3. Chats: `get_all_chat_mids` (member, then invited), then one `get_chats` call per 100 →
     `upsert_chat`, with `ChatUpdated` when changed.
  4. Message boxes: `get_message_boxes` pages of 100 (`activeOnly`, `withUnreadCount`, one
     last message each), each page starting after the last box id of the previous one, until
     `hasNext` is not true or a page does not move the start. Per box with a valid chat id:
     the last message is decoded (`wire_message`; sealed ones go through the pipeline) and
     upserted (`MessageUpserted` when changed); `lastSeenMessageId > 0` becomes our read
     marker (`Read` when it moved); with more than one unread message, the newest
     `min(unread, HISTORY_PAGE_SIZE)` messages are fetched with `get_recent_messages`.
     Our own messages between the unread ones can push some off that page, so older pages
     of the same size follow (`get_previous_messages`) until that many messages from others
     after `lastSeenMessageId` are stored, LINE returns a short page, the last read message
     is reached, or 4 pages were read. The chat list's unread count then equals LINE's, up
     to 50.
- **Errors.** A call refused with `NotFound`, `InvalidRequest` or `NotCapable` is skipped
  with a warning (a chunk, a box's messages, or the rest of a step). Any other API or store
  error ends the run with `Err`; the sync loop runs the whole resync again, and every step
  is idempotent.
- **Local data survives.** Contacts and chats the server no longer lists are kept, upserts
  never clear `unsent`, and consent and TOFU state live in other tables.

`HistoryLoader` serves `Backend::load_history`. Let `limit` be `request.limit`, or
`HISTORY_PAGE_SIZE` when it is 0.

1. **Newest page.** The first `before: None` request of a chat (per process) calls
   `get_recent_messages(chat, limit)` and stores the result.
2. **Local page.** `store.history(&request)`.
3. **Backfill.** A page shorter than `limit` while LINE may have more calls
   `get_previous_messages` before the oldest message of the page (else before
   `request.before`; with neither, nothing is fetched), stores the result and reads the page
   again. The anchor's `deliveredTime` is the message's `createdTime` **[INFERENCE]**:
   stored messages carry no delivery time, and mocked-server pages by message id.
4. **Older cursor.** While LINE may have more, a page without a local `older` cursor gets
   one before its first message.

LINE has no more for a chat (kept in memory) once a fetch returns fewer than `limit`
messages or `NotFound`. Fetched messages emit no events, so old messages never notify.
Concurrent loads of one chat may fetch twice, which the idempotent upserts make harmless.
API errors map to `AppError` as everywhere else.

The unit tests (`resync`, `history`, on `FakeLineApi` and `FakeStore`) cover the contact
chunks (250 ids → 100/100/50) and that a contact-only partial sync makes no other call,
skipped refusals and failing transient errors, message-box paging by `minChatId` with the
exact request, an unread count of 7 fetching 7 messages and showing 7 with the read marker
stored, older pages when our own messages hide unread ones, a locally unsent message staying
unsent, the step order of an initial sync, and history paging: recent once, previous before
the oldest message, `older` gone after a short page, and no LINE call after that.
`tests/resync.rs` runs an initial sync of `Account::synthetic_sized(1, 300, 40)` over
`LineClient` into a SQLCipher store: 300 contacts stored with exactly three
`getContactsV2` requests, and a chat list with every group and 1:1 box at the mock's unread
counts.

## E2EE key store and receive pipeline (`line_service::e2ee`)

```rust,ignore
// Keychain payload of the keyring item `e2ee-self`.
pub fn encode_keychain(chain: &KeyChain) -> Secret;
pub fn decode_keychain(secret: &Secret) -> Result<KeyChain, KeychainPayloadError>;
pub enum KeychainPayloadError { Json, InvalidKey(KeyId), DuplicateKeyId(KeyId), PublicKeyMismatch(KeyId), CurrentKeyMissing(KeyId) }

pub const FINGERPRINT_LABEL: &str = "line4linux fingerprint";
pub fn fingerprint(public: &[u8; 32]) -> KeyFingerprint;   // "6668 7aad … 2925"

pub const NEGOTIATION_TTL: Duration = 3600 s;
pub const REPLAY_RETENTION: Duration = 90 days;
pub const MAX_GROUP_KEY_MEMBERS: usize = 50;

pub struct KeyStore<A, S> { /* Clone shares everything */ }
impl<A: E2eeKeyApi, S: Store> KeyStore<A, S> {
    pub fn new(me: Mid, chain: Option<KeyChain>, api: A, store: S, events: broadcast::Sender<AppEvent>) -> Self;
    pub async fn load<R: SecretStore>(me: Mid, account: &AccountId, secrets: &R, api: A, store: S,
        events: broadcast::Sender<AppEvent>) -> Result<Self, KeyError>;
    pub fn pipeline(&self) -> KeyPipeline<A, S>;
}
impl<A: E2eeKeyApi, S: Store> SealKeys for KeyStore<A, S>;
pub struct KeyPipeline<A, S> { /* Clone */ }
impl<A: E2eeKeyApi, S: Store> ReceivePipeline for KeyPipeline<A, S>;

// store::E2eeRepo, part of `Store`
pub enum ReplayCheck { New, Same, Replay }
pub trait E2eeRepo: Send + Sync {
    fn peer_key(&self, mid: &Mid, key_id: KeyId) -> impl Future<Output = Result<Option<[u8; 32]>, StoreError>> + Send;
    fn put_peer_key(&self, mid: &Mid, key_id: KeyId, public: &[u8; 32], at: Timestamp) -> …;
    fn tofu_key(&self, mid: &Mid) -> … Option<(KeyId, [u8; 32])> …;
    fn record_key_change(&self, mid: &Mid, key_id: KeyId, public: &[u8; 32], fingerprint: &KeyFingerprint, at: Timestamp) -> …;
    fn group_key(&self, chat: &ChatId, group_key_id: KeyId) -> … Option<Secret32> …;
    fn put_group_key(&self, chat: &ChatId, group_key_id: KeyId, key: &Secret32, at: Timestamp) -> …;
    fn next_nonce(&self, chat: &ChatId) -> … u64 …;
    fn check_replay(&self, chat: &ChatId, from: &Mid, salt: &[u8], message: MessageId, at: Timestamp) -> … ReplayCheck …;
    fn prune_replay(&self, before: Timestamp) -> …;
}
```

The engine's Letter Sealing state ([e2ee.md §18](../prepare/e2ee.md#18-implementation-notes-for-line4linux-rs)):
our keychain, peer and group keys, TOFU and replay records, the receive pipeline and the
send-side key plan. The crypto is `line_protocol::e2ee`.

**Keychain payload.** `e2ee-self` holds UTF-8 JSON
`{"current_key_id": i32, "keys": [{"key_id": i32, "public": "<base64>", "private": "<base64>"}]}`
(standard base64 with padding), written through zeroizing buffers. `decode_keychain` rejects
keys that are not 32 bytes, duplicate ids, a public key that is not its private key's (every
generation is checked, not only the current one) and a missing current id; there is no
fallback to another key. `load` reads it (no item: the session runs without Letter Sealing,
[e2ee.md §4.4](../prepare/e2ee.md#44-rotation-and-what-a-secondary-device-must-not-do)); a
malformed item fails with `SecretError::Backend`. `load` also prunes replay records older than
`REPLAY_RETENTION`.

**Storage (`E2eeRepo`, tables of migrations 0001 and 0002).**

- Peer keys are keyed by the exact `(mid, keyId)` (another peer's key 5 is a different key);
  storing one again keeps `first_seen_at` and updates `fetched_at`.
- `record_key_change` replaces the peer's TOFU row and its `key_fingerprint` (the state
  `apply_sync` compares `KeyChanged` with) in one transaction.
- Group keys are keyed by generation `(chat, groupKeyId)`, never by chat alone.
- `next_nonce` hands out 1, 2, 3, … per chat, persisted before it returns; never reset, not
  even by `remove_chat`.
- `check_replay` records `(chat, from, salt)` with the message id: `New` the first time,
  `Same` for the same message fetched again (history, a resync), `Replay` for another
  message. `prune_replay` forgets records seen before a time.

**Receive (`KeyPipeline::open`, [e2ee.md §7.4](../prepare/e2ee.md#74-decryption-key-selection)).**

1. The first five `chunks`, the salt (`chunks[0]`) and `detect_version(e2eeVersion, …)`.
   An unknown version, or one that disagrees with the salt length, is `UnsupportedVersion`.
   A missing `from` is our mid (the server leaves it out of our own messages).
2. 1:1 keys from `(senderKeyId, receiverKeyId)`: a received message uses our key
   `receiverKeyId` and the sender's `senderKeyId`; our own (another device, history) uses our
   `senderKeyId` and the peer's `receiverKeyId`. Peer keys come from the store, else
   `getE2EEPublicKey(mid, 1, keyId)`, whose answer must carry that id and 32 bytes.
3. Groups and rooms: group key `(to, receiverKeyId)` from the store, else
   `getE2EEGroupSharedKey(chat, 2, id)`, unwrapped with our key `receiverKeyId` and the
   creator's key `creatorKeyId`, then stored. The secret is tried unclamped first (legacy
   keys, [e2ee.md §4.5](../prepare/e2ee.md#45-clamping)), then clamped, with the sender's key
   `(from, senderKeyId)` (ours when we sent it).
4. Failures are distinct `CannotDecrypt` reasons, and the message is still stored:
   `UnknownKeyId` (a key id of ours not in the keychain), `MissingKey` (no keychain, or a peer
   or group key the server answers `NOT_FOUND` for), `AuthenticationFailed` (MAC or GCM tag),
   `Malformed` (chunks, ids, payload JSON, a wrong-length key), `UnsupportedVersion`. A key id
   of ours newer than the current one means the phone replaced our key: `OwnKeyChanged` is
   sent once per process (re-login notice). Any other API or store error is `Err`: the sync
   batch is retried.
5. `open_v2` (envelope with the numeric `contentType`) or `open_v1`, then the payload: text
   gives `text` and `REPLACE`; media stores its `keyMaterial` with `put_media_key` and gives
   `FILE_NAME`; a location gives nothing beyond its content type, like a plain one (the domain
   message keeps no `Message.location`).
6. Replay, only after a successful open: `Replay` logs `dropping a possible replay` (chat and
   message id only) and returns `Ok(None)`, so the message is neither stored nor shown.
7. TOFU for the peer's key (the sender's, or for our own 1:1 message the recipient's): the
   first key seen is trusted silently; a higher key id, or other bytes under the same id,
   replaces it and emits `AppEvent::Domain(KeyChanged { mid, fingerprint })`. A lower id (a
   message sealed before a rotation) changes nothing.

**Send plan (`SealKeys`).**

- No keychain → `NotSealable(NoKeychain)`; a chat passed to `mark_not_allowed` →
  `NotSealable(NotAllowed)` until restart.
- 1:1: `negotiateE2EEPublicKey`, reused for `NEGOTIATION_TTL` on the tokio clock. No key,
  `NOT_FOUND` or `specVersion` ≤ 0 → `PeerDisabled`; `specVersion` 1 is v1, 2 or more v2
  (**[INFERENCE]**: no version above 2 is documented). A fresh answer goes through TOFU and
  is stored as a peer key. The secret is `X25519(our current key, peer key)`.
- Groups and rooms: the latest group key is cached in memory. On a miss,
  `getLastE2EEGroupSharedKey(chat, 2)` is unwrapped and stored; on `NOT_FOUND`, or after
  `invalidate(chat, GroupKey)`, a new key is registered
  ([e2ee.md §9.1](../prepare/e2ee.md#91-creating-and-registering-a-group-key)):
  `getLastE2EEPublicKeys` plus our current key (the server may leave us out; any entry for us
  is replaced by it); a joined member of the stored chat without a key → `MemberWithoutKey`;
  more than `MAX_GROUP_KEY_MEMBERS` keys → `TooManyMembers`; otherwise a fresh clamped key is
  wrapped with our current key for each member and sent with `registerE2EEGroupKey` (key
  version 1, parallel lists). The answer must unwrap to the key we generated. Fetches and
  registrations of group keys are serialized, so concurrent sends register at most one key.
  The secret is `X25519(group key, our current public key)`, unclamped like the official
  apps for a legacy unclamped key.
- `version` and `allowed_types` come from the negotiation or the group key (`specVersion`
  missing on a group key: v2). `invalidate(chat, Negotiation)` drops the peer's negotiation;
  `next_nonce` is `E2eeRepo::next_nonce`.

The unit tests (`e2ee::`) use `FakeLineApi`, `FakeStore` and real crypto with synthetic keys:
1:1 (v2 with `REPLACE`, our own v1 message under an older key of ours) and group round trips
sealed with `seal` as the peer; every failure state, including a tampered tag; the
`(mid, keyId)` cache with two peers sharing a key id; group keys per generation; the re-login
notice once; a replayed salt that `wire_message` does not store while the same message
re-fetched opens; one `KeyChanged` with a 16 × 4 hex fingerprint on rotation; sealed media
keys; the negotiation TTL on a paused clock; registration on `NOT_FOUND` with ourselves added
(each member unwraps the same key); `MemberWithoutKey`, `TooManyMembers`, `NotAllowed`,
`PeerDisabled`, `NoKeychain`; and keychain payload round trips and rejects (the linejs
keychain cases). The store contract (`store::contract_e2ee`, both stores) covers peer keys,
TOFU, group key generations, nonces and replay records, and `SqlStore` keeps nonces and replay
records across a reopen. `tests/e2ee.rs` runs against mocked-server over `LineClient`: a
peer-sealed 1:1 message and a member's group message under the seeded group key open after
`getRecentMessagesV2`, the seeded key plans a send, and a group without a key gets one
registered.

## Send pipeline (`line_service::send`)

```rust,ignore
pub const MAX_RETRIES: u32 = 3;                     // per attempt, all with the same reqSeq

pub struct SendQueue<A, S, K, M> { /* Clone shares the queue */ }
impl<A: TalkApi + 'static, S: Store + Clone + 'static, K: SealKeys + 'static, M: MediaSend + 'static>
    SendQueue<A, S, K, M>
{
    pub fn new(me: Mid, api: A, store: S, keys: K, media: M, limiter: RateLimiter,
               echoes: SentEchoes, events: broadcast::Sender<AppEvent>) -> Self;
    pub async fn start(&self) -> Result<(), AppError>;      // recovery, then the workers
    pub async fn send(&self, outgoing: Outgoing) -> Result<(), AppError>;
    pub async fn retry(&self, id: ClientMsgId) -> Result<(), AppError>;
    pub async fn discard(&self, id: ClientMsgId) -> Result<(), AppError>;
    pub async fn set_consent(&self, chat: ChatId, consent: PlaintextConsent) -> Result<(), AppError>;
    pub async fn shutdown(&self);
}
```

The outbox state machine behind `Backend::send`, `retry_send`, `discard_send` and
`set_plaintext_consent`. The engine passes its `Limited` client as `api` with the same
`RateLimiter`, the key store as `keys` and the media service as `media`
([e2ee.md §18](../prepare/e2ee.md#18-implementation-notes-for-line4linux-rs),
[line-api.md §4.4](../prepare/line-api.md#44-messages)).

- **Commands.** `send` rejects an empty text (`Invalid`) and a group or room the store does
  not know (`NotFound`); a peer chat is always accepted. A `client_msg_id` still in the outbox
  is accepted again without effect. Otherwise the entry is stored `Queued`, published
  (`AppEvent::Outbox`) and its chat's worker is woken. `retry` queues a `Failed` entry again
  (`Invalid` otherwise); `discard` removes any entry that is not `Sending` (`OutboxRemoved`).
  `set_consent` stores the answer and publishes the chat's row: `Granted` queues the chat's
  `AwaitingConsent` entries again, `Refused` fails them with `PlaintextRefused`. These state
  changes and the workers' are serialized, so a discarded entry is never sent and a consent
  answer is never missed.
- **`start`** runs once, before the first command: an entry still `Sending` becomes
  `Failed { Network }` (it may or may not have reached LINE, so resending is the user's call),
  `Queued` entries are sent, `AwaitingConsent` and `Failed` entries stay, and an entry left
  `Sent` (stored, not yet removed) is removed.
- **Workers.** One task per chat with pending entries; it ends when none is left. It takes the
  chat's entries in outbox order, stops at an `AwaitingConsent` entry (later ones wait behind
  it) and passes over failed ones. Before each entry it waits for `RateLimiter::wait_ready`, so
  after a rate-limit signal the next entry goes out once the pause is over; when the limiter
  is blocked (`ABUSE_BLOCK`) every queued entry of the chat fails with `RateLimited`.
  `shutdown` lets each worker finish its current entry (a worker waiting for a pause stops at
  once) and waits for them; `Queued` entries go out after the next `start`.
- **Route.** Text is `NONE` (0), a sticker `STICKER` (7), image, video, audio and file 1, 2, 3
  and 14, a location `LOCATION` (15). A type outside `SEALABLE_CONTENT_TYPES` (the sticker) is
  always sent plain, without consent ([e2ee.md §11](../prepare/e2ee.md#11-other-content-types-what-is-and-is-not-sealed)).
  Otherwise `SealKeys::seal_plan` decides, and for media `MediaSend::flow` too (asked only
  when the plan would seal the type): the message is sealed iff the plan is `Sealed`, its
  `allowed_types` holds the type and media takes the `Sealed` flow. `set_sealable(chat, plan is
  Sealed)` stores the badge. A message that is not sealed takes the consent path: `Granted`
  sends plain, `Refused` fails (`PlaintextRefused`), `NotAsked` parks the entry in
  `AwaitingConsent`, which is the GUI's cue to ask once for the chat. Plaintext is never
  automatic.
- **Attempt.** The entry becomes `Sending`; a fresh `reqSeq` comes from
  `StoreReqSeq::talk` and goes to `SentEchoes::expect` before the request. `sendMessage`
  carries `to`, `contentType` and `contentMetadata`; a reply sets `relatedMessageId`,
  `messageRelationType = REPLY` and `relatedMessageServiceCode = TALK`; mentions (`MENTION`)
  and sticker keys are plaintext metadata in both modes.
  - *Plain:* `from` = us, `text` for text, `REPLACE` and `STICON_OWNERSHIP` for inline emoji,
    `location` with degrees = micro-degrees / 10⁶.
  - *Sealed:* no `from`, `text` or `location`; the payload is the text with its `REPLACE`
    object, the location, or (media) the key material and file name of
    `MediaSend::upload_sealed`, whose `SID`/`OID`/… metadata is merged. `STICON_OWNERSHIP`
    stays plaintext, as OkLine's port of the extension's `EL` leaves it
    ([e2ee.md §11](../prepare/e2ee.md#11-other-content-types-what-is-and-is-not-sealed)).
    `seal` uses `SealKeys::next_nonce` for v2 (v1 has no counter); `contentMetadata` gains
    `e2eeVersion` (`"1"`/`"2"`) and `contentType` (decimal)
    ([e2ee.md §8.3](../prepare/e2ee.md#83-contentmetadata-flags)).
  - *Plain media:* `MediaSend::plain_metadata` before `sendMessage`, `upload_plain(server id)`
    after it, tried once more on failure; a second failure fails the entry (`Network`, logged;
    the server message exists without its file).
- **Success.** The local copy is built from the outgoing message (text, metadata including
  `REPLACE` and, for sealed media, `FILE_NAME`, the reply, `e2ee` = `Sealed(V1|V2)` or `Plain`,
  `client_msg_id`) with the server's `id` and `createdTime` (now when absent). For sealed media
  `put_media_key(id, key material)` runs first, then `upsert_message`. Events, in order:
  `Outbox(Sent { id })`, `Domain(MessageUpserted)`, `OutboxRemoved`, `ChatListUpdated`.
- **Errors.** At most `MAX_RETRIES` (3) retries per attempt, all with the same `reqSeq`.
  [line-api.md §6.2](../prepare/line-api.md#62-common-errorcode-values-and-what-to-do) and
  [e2ee.md §4.3](../prepare/e2ee.md#43-relevant-enums) disagree on some E2EE codes; this table
  decides:

  | Error | Action |
  |---|---|
  | `E2ee` 82 `E2EE_RETRY_ENCRYPT` | seal again with a fresh nonce and resend; a plain send drops the negotiation and plans again, and fails (`Rejected { 82 }`) if the chat still cannot be sealed |
  | `E2ee` 83, 84, 86, 87, 88, 90 | `invalidate(chat, Negotiation)`, plan again: sealed → seal and resend; not sealable → the consent path |
  | `E2ee` 89, 98, 100 | `mark_not_allowed(chat)`, `set_sealable(chat, false)`, then the consent path (never silent plaintext) |
  | `E2ee` 99 `E2EE_RECREATE_GROUP_KEY` | `invalidate(chat, GroupKey)`, plan again (the key store registers a new group key), seal and resend |
  | `Retryable(RefreshMediaFlow)` (122) | `refresh_flow(chat)`, plan and upload again, resend |
  | `RateLimited(_)` | `Failed { RateLimited }`; `Limited` has already paused the limiter |
  | `Transport`, `Protocol`, `Retryable(Once / RefreshToken / BackOff / PollAgain)` | `Failed { Network }`, resend is manual |
  | `InvalidRequest { code }`, `NotFound { code }`, other `E2ee` codes, `NotCapable` | `Failed { Rejected { code or 0 } }` |
  | `LoggedOut`, `MustUpgrade` | `Failed { Network }`, then the queue stops |
  | a retry beyond the third | `Failed { Rejected { code } }` |

  E2EE codes on a type that is never sealed are `Rejected { code }`. The same mapping applies
  when the key plan, the media flow or the nonce fails (without retries); a key store failure
  that is not an RPC error fails the entry with `Network`. An attempt that ends without
  success calls `SentEchoes::forget(seq)`; an entry released from `AwaitingConsent` later, or
  retried, starts a new attempt with a new `reqSeq`.

The unit tests (`send::policy`, `send::queue`) run the queue over `Limited<FakeLineApi>`,
`FakeStore` and scripted `SealKeys` and `MediaSend` fakes on tokio's paused clock: the retry
table, the same `reqSeq` across retries with a fresh nonce for 82, renegotiation (84), a new
group key (99), the media step redone (122), 98 parking for consent and a new `reqSeq` once
granted, the end after three retries, the queue stopping on `LoggedOut`; a rate-limit answer
failing its entry while the next one waits for the 5-minute (±20 %) pause; `ABUSE_BLOCK`
failing the rest; consent asked once per chat (`Granted` releases in order, `Refused` fails);
a sealed text whose `REPLACE` is inside the ciphertext, opened with the peer's key; a sticker
sent plain without consent; plain media uploaded after the message with one more try;
idempotent `send`; restart recovery; and per-chat order past a failed entry.
`tests/send.rs` sends a sealed 1:1 text through `LineClient` to `mocked-server` with real
synthetic keys and opens the recorded chunks with the peer's key.

## Media pipeline and cache (`line_service::media`)

```rust,ignore
pub const MAX_UPLOAD_BYTES: u64 = 100 * 1024 * 1024;  // larger files: MediaUnreadable
pub const MAX_DOWNLOAD_BYTES: u64 = 1 << 30;          // largest body read before verifying
pub const CACHE_BUDGET_BYTES: u64 = 1 << 30;          // LRU budget of the cache
pub const DEFAULT_FLOW_TTL: Duration;                 // 1 h

pub struct MediaService<A, O, S, C> { /* Clone shares the caches and the OBS token */ }
impl<A: TalkApi + ObsTokenSource + Clone, O: ObsClient, S: Store, C: CdnClient> MediaService<A, O, S, C> {
    pub fn new(api: A, obs: O, cdn_client: C, cdn: Cdn, store: S, limiter: RateLimiter,
        cache_root: PathBuf) -> Self;
    pub async fn fetch(&self, request: MediaRequest) -> Result<MediaFile, AppError>;
    pub async fn wipe(&self) -> std::io::Result<()>;      // logout
}
impl MediaSend for MediaService<A, O, S, C>;             // flow, refresh_flow, upload_sealed,
                                                         // plain_metadata, upload_plain

// line_service::store
pub enum AttachmentKind { Image, Video, Audio, File }
pub struct AttachmentRecord { pub message: MessageId, pub kind: AttachmentKind,
    pub obs_oid: Option<String>, pub obs_service: Option<String>, pub size: Option<u64>,
    pub file_name: Option<Redacted<String>>, pub local_path: Option<String>, pub thumb_path: Option<String> }
pub enum CacheKind { Media, Thumb, Sticker, Avatar }    // media/, thumbs/, stickers/, avatars/
pub trait MediaRepo: Send + Sync {
    fn attachment(&self, message: MessageId) -> impl Future<Output = Result<Option<AttachmentRecord>, StoreError>> + Send;
    fn upsert_attachment(&self, record: AttachmentRecord) -> impl Future<Output = Result<(), StoreError>> + Send;
    fn touch_cache(&self, path: &str, kind: CacheKind, bytes: u64, at: Timestamp) -> impl Future<Output = Result<(), StoreError>> + Send;
    fn cache_total(&self) -> impl Future<Output = Result<u64, StoreError>> + Send;
    fn oldest_cache_entry(&self) -> impl Future<Output = Result<Option<(String, u64)>, StoreError>> + Send;
    fn remove_cache_entry(&self, path: &str) -> impl Future<Output = Result<(), StoreError>> + Send;
}
```

`MediaService` is the engine's media side: it serves `Backend::fetch_media` and is the
`MediaSend` the send queue calls. OBS requests go through `ObsSession::new(obs, api)` (the
plain access token, an encrypted OBS token after a `401`/`403`,
[api.md](api.md#obssession-line_apiobs)); CDN objects through `CdnClient`
([transport.md](transport.md#cdnclient-fetching-cdn-objects)). Every OBS upload or download
and every CDN `GET` takes a `RateLimiter` token first, and `determineMediaMessageFlow` goes
through `api`, which the engine passes as `Limited`, so media shares the session's budget.

- **Flow.** `flow(chat, content_type)` caches the `flowMap` of `determineMediaMessageFlow`
  per chat for its `cacheTtlMillis` on the tokio clock; a missing or non-positive TTL means
  `DEFAULT_FLOW_TTL` (**[INFERENCE]**: no reference names a default). `V2` is `Sealed`; `V1`,
  another value or a content type missing from the map is `Plain`. `refresh_flow(chat)`
  forgets the chat's answer (error 122 `REFRESH_MEDIA_FLOW`,
  [e2ee.md §10.1](../prepare/e2ee.md#101-flow-selection)).
- **Sealed upload** ([e2ee.md §10.3](../prepare/e2ee.md#103-upload-obs-and-message),
  [line-protocol.md §7.4](../prepare/line-protocol.md#74-e2ee-media-at-the-transport-level-linejs-uploadmediabye2ee)).
  `upload_sealed` reads the file (unreadable, or larger than `MAX_UPLOAD_BYTES`:
  `SendFailure::MediaUnreadable`), draws fresh key material and encrypts it, chunk-tagged
  for video. The blob goes to `talk/<emi|emv|ema|emf>/reqid-<uuid>` with `type: file`, the
  file name, `cat: original` for a `.gif`, and `application/octet-stream`, except that a
  video is sent with its MIME type (`video/mp4` unless the extension says otherwise). Then
  an image uploads the same blob as `<OID>__ud-preview` (no thumbnail is generated) and a
  non-empty video its hash list as `<OID>__ud-hash` (named `hash`); each must answer the
  main OID, else `Network`. The metadata is `SID`, `OID`, `FILE_SIZE` (a video's
  ciphertext without the tag, the whole blob otherwise), `MEDIA_CONTENT_INFO` for images
  (`category`, `fileSize`, `extension`, `animated`) and `e2eeMark: "2"` for videos; the send
  queue adds `e2eeVersion` and `contentType`. `DURATION` is never sent, because nothing
  probes the media: mocked-server accepts that, but linejs notes that LINE then shows a
  video as 0:00 (**[INFERENCE]**, unverified live). The `SealedUpload` carries the key
  material and the file name for the sealed payload. OBS and token failures are `Network`,
  a limiter or token rate limit is `RateLimited`.
- **Plain flow** (message first, [line-protocol.md §7.3](../prepare/line-protocol.md#73-upload)).
  `plain_metadata` gives `FILE_SIZE`, plus `FILE_NAME` for files, for `sendMessage`;
  `upload_plain(id)` then posts the file to `talk/m/<id>` with the kind's `type`,
  `cat: original` for images and the MIME type of the extension (`jpg`/`jpeg`, `png`, `gif`,
  `mp4`, `m4a`; else `application/octet-stream`).
- **Fetching message media.** In order: the message (`NotFound`), an image, video, audio or
  file content type (`Invalid`), the cache (a hit makes no request), `FILE_EXPIRE_TIMESTAMP`
  in seconds ([line-api.md §5.4](../prepare/line-api.md)): past it is `NotFound` with no
  request. A plain message downloads `talk/m/<id>` (`/preview` for `Thumbnail`). Any other
  message needs its key from `MediaKeyRepo` (`NotFound` without, so an undecryptable message
  has no media) and downloads `talk/<SID>/<OID>` with `X-Talk-Meta`
  ([line-protocol.md §7.4](../prepare/line-protocol.md#74-e2ee-media-at-the-transport-level-linejs-uploadmediabye2ee)):
  `Thumbnail` is `<OID>__ud-preview`, a full video also fetches `<OID>__ud-hash` and opens
  through `ChunkedMediaDecryptor` (the tag over the hash list first, then each 128 KiB chunk
  against its hash, and the list must cover the ciphertext exactly), anything else verifies
  the tag over the whole blob before decrypting. A body is read up to
  `MAX_DOWNLOAD_BYTES` (**[INFERENCE]**). OBS `404` is `NotFound` (expired or missing), other
  OBS failures `Network`, token failures map like `ApiError`, a paused limiter is
  `RateLimited`, and media that does not verify is `Internal("media did not verify")` with
  nothing written.
- **Fetching CDN objects.** `Sticker` is `sticker.png` or `sticker_animation.png`, `Sticon` its
  emoji image, `Picture(mid)` the `picturePath` of our profile, a contact, or a group or room
  (`NotFound` when none has one), `/small` for `Thumbnail`. A group's picture on the profile
  CDN host is **[INFERENCE]**.
- **Cache layout.** Under `cache_root`: `media/`, `thumbs/`, `stickers/`, `avatars/`, created
  with mode 0700. Message media is named by the lowercase hex SHA-256 of its plaintext plus
  the extension of `FILE_NAME` (ASCII letters and digits, at most 8, lowercased) or
  `jpg`/`mp4`/`m4a`/`bin` by kind (`jpg` for the previews of non-images); CDN objects by the
  SHA-256 of their URL plus `.png` (stickers, emoji) or `.jpg` (pictures), since a CDN URL is
  immutable ([line-protocol.md §7.6](../prepare/line-protocol.md#76-download-previews-metadata-cdn-patterns)).
  A file is written as `.tmp-<uuid>` (mode 0600) in its directory, synced, then renamed; when
  the name exists already the temporary file is deleted instead, so a file is never
  rewritten and is complete whenever its path is returned. Returned paths are absolute.
- **Index.** A downloaded message file upserts its `attachment` row (`local_path` or
  `thumb_path` relative to the root, the OBS sid and oid, the plaintext size of the
  original, `FILE_NAME`; the key stays in `e2ee_media_key`), and every file touches its
  `media_cache` entry. A hit is a stored (messages) or computed (CDN) path whose file
  exists; it moves the entry's last access. Access times are the wall clock made strictly
  increasing, so the LRU order is total.
- **Eviction.** After each new file, while the index holds more than `CACHE_BUDGET_BYTES`,
  the least recently used unpinned file is deleted with its entry, which also clears the
  attachment paths on it. The new file is never evicted, even when it alone is over budget.
- **Concurrency.** Two fetches of one object may both download; the rename rule keeps one
  file. `wipe` deletes everything under the root; index rows left behind point at missing
  files and count as misses.

`MediaRepo` invariants (`FakeStore` and `SqlStore`, tables `attachment` and `media_cache` of
`0001_init.sql`): one attachment per message; `upsert_attachment` replaces it and is
`NotFound` without the message row; it goes with its message when the chat is removed.
`oldest_cache_entry` is the unpinned entry with the smallest last access, then path;
`remove_cache_entry` also clears every `local_path` / `thumb_path` equal to the path (the row
turns `remote` once both are clear).

Tests: the store contract (`contract_media`, both stores) covers attachments needing their
message, replacement and removal with the chat, cache totals and LRU order, and clearing
attachment paths. The unit tests (`media`) cover the flow cache's TTL, default TTL and
refresh on a paused clock; LRU eviction order, a file over budget staying, and a cached
name never rewritten with the 0700/0600 modes; an expired file making no request (the
timestamp read as seconds); a sealed file opened once and then served from the cache; a
file that does not verify writing nothing; and `wipe`. `tests/media.rs` runs against
mocked-server over TLS: sealed image, video, audio and file round trips are byte-equal (the
`__ud-preview` and `__ud-hash` uploads present, `FILE_SIZE` per kind), an expired object is
`NotFound`, a sticker and a picture come from the CDN once each, and the plain flow
(`flow` is `Plain` after `set_media_flow(IMAGE, V1)`) uploads to `talk/m/<id>` and fetches
back the same bytes.

## Picker service (`line_service::picker`)

```rust,ignore
pub const PICKER_REFRESH_INTERVAL: Duration = Duration::from_secs(3600);
impl<A: ShopApi, C: CdnClient, S: Store + Clone> PickerService<A, C, S> {   // Clone shares it
    pub fn new(api: A, cdn_client: C, cdn: Cdn, store: S, limiter: RateLimiter,
               events: broadcast::Sender<AppEvent>, fatal: mpsc::UnboundedSender<ApiError>) -> Self;
    pub async fn catalog(&self) -> Result<PickerCatalog, AppError>;   // StickerRepo::picker(now)
    pub fn refresh(&self);                                           // background refresh unless one runs
    pub async fn refresh_now(&self);                                 // the refresh itself
    pub fn stop(&self);                                              // aborts a background refresh
}
```

- **When.** After a login (not after a resume), on `NOTIFIED_UPDATE_PURCHASES` (47), and when
  `catalog` (every `GetPicker`) finds that no refresh runs and the last one began
  `PICKER_REFRESH_INTERVAL` ago or never (tokio clock). At most one refresh runs.
- **Owned products.** For `stickershop`, then `sticonshop`: `getOwnedProductSummaries` pages
  from offset 0 by the page length until a page is empty, `totalSize` is reached or missing,
  in the profile's `regionCode` (`Locale { "ja", country }`). Each page takes a limiter token.
  A failed page keeps that shop's stored products; `LoggedOut` (not `NoSession`) and
  `MustUpgrade` also go to `fatal`, which ends the session. `Retryable(Later)` and
  `NotCapable` are logged at info level, other errors as warnings, never with values.
- **Mapping.** Sticker summaries through `line_api::shop::sticker_package` (`validUntil` `-1`
  is `None`). Each emoji product's ids are the `orders` of its CDN `meta.json`
  (`Cdn::sticon_meta`, one limiter token each); a product whose `meta.json` fails or does not
  parse is left out. Whatever was replaced emits `AppEvent::PickerUpdated`.

Tests (`picker::tests`, `Limited<FakeLineApi>`, `FakeStore`, `FakeObs` as the CDN): 1001
packages come in two pages in the profile's country; `Retryable(Later)` from the emoji shop
keeps the stored emoji and still replaces the stickers; emoji ids come from `meta.json` and a
failing product is left out; `catalog` twice within an hour refreshes once (paused clock).

## Engine (`line_service::engine`)

`Engine` is the real `Backend`: `line-daemon` serves it unless it runs with `--demo`.

```rust,ignore
pub enum Network { Line, Custom { host: String, ca_pem: String } }   // Custom: one host for LEGY, OBS, CDN
pub struct EngineConfig {
    pub data_dir: PathBuf,        // $XDG_DATA_HOME/line4linux; the database is data_dir/line4linux.db
    pub cache_dir: PathBuf,       // $XDG_CACHE_HOME/line4linux: the media cache
    pub network: Network,
    pub secrets: KeyringSecretStore,
    pub device_names: DeviceNames,
}
impl EngineConfig { pub fn new(data_dir: PathBuf, cache_dir: PathBuf) -> Self; }   // Line, session bus, detected names
impl Engine {                                            // Clone shares it
    pub async fn start(config: EngineConfig) -> Engine;  // never fails; problems are logged and shown as state
    pub async fn shutdown(&self);                        // stops login and session, closes the database
}
impl Backend for Engine { /* … */ }

pub struct SessionPayload {                     // the `session` keyring item, UTF-8 JSON
    pub device: DeviceKind,                     // the device type the session logged in as
    pub mid: Mid,
    pub certificate: Option<Redacted<String>>,  // qrCert: skips the PIN at the next login
    pub tokens: Option<SessionTokens>,          // None once the session ended
}
pub struct SessionTokens { pub access_token, pub refresh_token: Redacted<String>,
                           pub refresh_at: Option<Timestamp>, pub retry: Option<StoredRetryPolicy> }
```

**Account and start-up.** The local account is the first `db-key` item
(`accounts(SecretKind::DbKey)`; more than one is logged). With a ready keyring `start` loads it
at once: `DbKey::load_or_create`, `SqlStore::open`, the settings, the `session` item. With
tokens and a stored profile the session resumes (`LoggedIn`, sync from the stored cursor);
otherwise the state is `LoggedOut`. Without a ready keyring a watcher waits for
`wait_unlocked` (no provider: it stops), and `unlock_keyring` or `start_login` load the
account once the keyring is ready, emitting `Keyring(Ready)` and a resumed `Session`. A
database that does not open is logged; the engine stays `LoggedOut`. Settings live in memory
until a database is open, then in it; a new database gets the in-memory settings.

**Login** (`start_login`) checks the keyring (`NoSecretService`, `KeyringLocked`) and the
session (`LoginState`, `UpgradeRequired`), builds a client for the settings' device type and
identity, and runs `LineClient`'s QR + PIN steps as `LoginStep` events, with the stored
certificate when its device type matches (the PIN is then skipped). At `Persist`, before the
login continues: the open account is reused when its stored mid is unset or the same;
otherwise the old database and keyring items are deleted and a new account (`AccountId`,
`db-key`, database) is created. Then the `session` item and `e2ee-self` (the handed-over
keychain, or deleted without one) are written; a keyring failure ends the login as
`NoSecretService`, `KeyringLocked` or `Network`. A login without a refresh token stores no
tokens (the session ends with the daemon). At `Done` the profile is stored, the keyring items
are relabelled with the display name, the session's runtime starts, `LoginStep::Done` and
`Session(LoggedIn)` are emitted and the picker refreshes. An error ends the attempt with
`ApiError::login_failure` (`UpgradeRequired` makes the session `UpgradeRequired`), after
forgetting tokens stored by that attempt; `cancel_login` forgets them too. Steps of a
cancelled attempt are dropped.

**Runtime.** One per session: a `RateLimiter` with `Limited<Arc<LineClient>>`, the key store
(handed-over keychain, or `KeyStore::load` from `e2ee-self` on resume), media, the send queue
(started, so the outbox recovers), history, the picker and the sync loop (`LongPollSource`)
with the engine's `SyncHandler`. The handler refreshes the picker on 47, decodes through
`OperationDecoder`, runs resyncs through `Resyncer`, and publishes stored events as
`AppEvent::Domain` followed by the `ChatListUpdated` rows they touch (distinct, first-seen
order); `ProfileUpdated` also replaces `me` in the session state. A supervisor ends the
session on the first of: the sync loop stopping with a logout other than `NoSession`
(`Kicked { reason.kick_reason() }`) or `MustUpgrade` (`UpgradeRequired`); the proactive token
refresh stopping the same way; a session-ending `ApiError` of a command or the picker.
Token changes reach the `session` item through the client's `SessionSink`, written while the
session slot is locked.

**Session end** (`Kicked`, `UpgradeRequired`): the runtime stops (sync loop awaited, send queue
stopped, client session cleared), the tokens are removed from the `session` item (the
certificate stays), and `Session(..)` then `Sync(Idle)` are emitted. The database stays open.

**Commands.**

| Command | Engine |
|---|---|
| `snapshot` | session, keyring state, sync state, `demo: false`, the last login step, settings; chat list and outbox while logged in |
| `list_chats`, `get_contacts`, `search` | the store (`NotLoggedIn` without a session) |
| `get_chat` | the stored group or room; `Ok(None)` for a known 1:1 chat, else `NotFound` |
| `load_history` | known chat, then `HistoryLoader::load` |
| `send`, `retry_send`, `discard_send`, `set_plaintext_consent` | the send queue |
| `mark_read` | the message must be in the chat; no RPC when our marker is already there; else `sendChatChecked` with a fresh `reqSeq`, the marker, `Read` and the chat row |
| `react`, `unreact` | `react` / `cancelReaction`, then the stored reaction and `ReactionChanged` |
| `unsend` | our own message only (`Invalid`), a no-op when unsent; `unsendMessage`, then `mark_unsent`, `MessageUnsent` and the row |
| `fetch_media` | `MediaService::fetch` |
| `picker` | `PickerService::catalog` |
| `logout` | needs a ready keyring (checked first); stops the runtime, `logoutV2` / `logoutZ` (errors logged), wipes the media cache, destroys the database, deletes the keyring items, then `Session(LoggedOut)` and `Sync(Idle)` |
| `unlock_keyring` | `unlock`; `Keyring(..)` when the state changed, and the account loads once ready |
| `settings`, `set_settings` | memory, and the database when one is open; `Settings(..)` |

Login finish, session end, logout, keyring-ready and shutdown are serialized. Tests: the
daemon's end-to-end tests ([testing.md](testing.md#layer-2-mocked-server)).
