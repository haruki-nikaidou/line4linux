# IPC protocol

`line-ipc` is the daemon ↔ GUI protocol. It defines the frames, the requests, responses
and events, the framing, the version handshake, the `SO_PEERCRED` check, and the tokio
server and client helpers. The design follows
[linux-platform.md §6.2](../prepare/linux-platform.md#62-decision-resolved-2026-12-03-uds--lengthdelimitedcodec--postcard-crate-line-ipc)
and [gpui-ce.md §8.3](../prepare/gpui-ce.md#83-threading-model-and-ipc-bridge).
The payload types come from [`line_core::app`](core.md#app-facing-view-types-line_coreapp),
so the daemon forwards engine results without translating them.

The protocol never carries tokens, private keys or media key material
(`ContentMetadata` drops key-material keys). The login QR URL and PIN do cross, inside
`Redacted`, and are never logged. There are no automation commands (hard rule 5).

## Socket and paths (`line_ipc::paths`)

Research: [linux-platform.md §9.2](../prepare/linux-platform.md#92-layout-proposal-xdg-subdirectory-name-line4linux-runtime-directory-named-after-the-app-id).

| Item | Value |
|---|---|
| `APP_ID` | `io.github.haruki_nikaidou.Line4Linux` (frozen) |
| `RuntimeDir::resolve()` | `$XDG_RUNTIME_DIR/<APP_ID>/` (`RuntimeDirSource::Xdg`). Without a runtime directory it falls back to `$XDG_CACHE_HOME/line4linux/run/` (`CacheFallback`; the daemon should log a warning). If neither is known it returns `NoRuntimeDir`. |
| `RuntimeDir::socket_path()` / `socket_path()` | `<dir>/daemon.sock` (`SOCKET_FILE`; must match the systemd `.socket` unit) |
| `RuntimeDir::lock_path()` | `<dir>/daemon.lock` (`LOCK_FILE`), the daemon's single-instance lock |
| `RuntimeDir::gui_lock_path()` | `<dir>/gui.lock` (`GUI_LOCK_FILE`), held by the running `line-gui`; a second GUI forwards `ActivateGui` and exits |
| `RuntimeDir::create()` | creates the directory with mode 0700 and resets an existing one to 0700 |

## Framing (`line_ipc::codec`)

Each frame is a big-endian `u32` payload length followed by `postcard(Frame)`.
`MAX_FRAME_LEN` is **16 MiB**, the one cap used on both ends; media never travels
inline. A larger outgoing frame fails with `CodecError::TooLarge` and leaves the buffer
unchanged. A larger incoming length header is a decode error that ends the connection.

- `framed(io)` returns a `Framed<_, FrameCodec>`. It is a `Stream` of `Frame` and a
  `Sink` of `Frame`, `&Frame` and `EncodedFrame`.
- `EncodedFrame::new(&frame)` encodes once, so one event can be written to many clients.

## Frames (`line_ipc::protocol`)

```text
Frame::Hello   { proto: u32, build: String }                       GUI → daemon, first frame
Frame::Welcome { proto: u32, build: String, error: Option<String> } daemon → GUI
Frame::Req     { id: u64, body: Request }                           GUI → daemon
Frame::Resp    { id: u64, body: Result<Response, AppError> }        daemon → GUI
Frame::Event   { seq: u64, body: Event }                            daemon → GUI
```

- **Frozen handshake.** Postcard is not self-describing, so `Hello` (variant 0) and
  `Welcome` (variant 1) must keep their position and fields forever. New variants go at
  the end. `PROTO_VERSION` (currently `5`) is bumped on **any** change to the encoded
  form of `Frame` or of a type it carries, including the `line-core` types.
- **Handshake.** The daemon waits up to `HANDSHAKE_TIMEOUT` (10 s) for `Hello`. If the
  versions differ, it replies `Welcome { error: Some(..) }` and closes. The client checks
  `Welcome.proto` itself as well, so either side detects a mismatch.
- **Requests** carry a per-connection `id`. Responses can arrive in any order; the daemon
  handles the requests of one connection concurrently.

| `Request` | `Response` |
|---|---|
| `ListChats` | `Chats(Vec<ChatListEntry>)` |
| `GetChat { chat }` | `Chat(Option<Chat>)` (`None` for 1:1) |
| `GetContacts { mids }` | `Contacts(Vec<Contact>)` |
| `LoadHistory(HistoryRequest)` | `History(HistoryPage)` |
| `Send(Outgoing)` | `Done`; progress arrives as `AppEvent::Outbox` |
| `RetrySend { client_msg_id }`, `DiscardSend { client_msg_id }` | `Done` |
| `MarkRead { chat, up_to }` | `Done` |
| `React { message, reaction }`, `Unreact { message }` | `Done` |
| `Unsend { message }` | `Done` |
| `FetchMedia(MediaRequest)` | `Media(MediaFile)`, a path in the daemon's cache |
| `Search(SearchQuery)` | `SearchHits(Vec<SearchHit>)` |
| `StartLogin`, `CancelLogin`, `Logout` | `Done`; steps arrive as `AppEvent::LoginStep` |
| `UnlockKeyring` | `Done` |
| `GetSettings` / `SetSettings(Settings)` | `Settings(Settings)` / `Done` |
| `SetPlaintextConsent { chat, consent }` | `Done` |
| `GetPicker` | `Picker(PickerCatalog)`: the sticker packages and emoji products the composer offers; their images come through `FetchMedia` |
| `ActivateGui { token, chat }` | `Done`; the daemon publishes `Event::Activate` to every connection (a second `line-gui` sends it, then exits) |
| `SetFocus { chat }` | `Done`; the chat the GUI shows in its active window (`None`: inactive window, settings or no chat). The daemon shows no notification for it, ignores it while no client is connected, and the GUI sends it again after every reconnect |

Errors are `AppError` from `line-core`.

## Events and sequence numbers

| `Event` | Meaning |
|---|---|
| `Snapshot(Box<Snapshot>)` | Full state. It is the first event of every connection; the GUI replaces everything with it. |
| `App(AppEvent)` | Engine events: messages, chat list rows, outbox, read markers and other domain events, login steps, session (including kicked and upgrade required), sync, keyring (`NoSecretService`, `NeedsUnlock`) and settings. |
| `Activate { token, chat }` | Raise the window, with an xdg-activation token when there is one. |
| `ResyncRequired` | This client may have missed events: its queue overflowed, or the daemon called `EventPublisher::resync_all`. A new `Snapshot` follows immediately. |
| `Quit` | The user picked 「終了」 in the tray: the daemon stops once its clients have disconnected (at most `QUIT_GRACE`, 2 s). The GUI quits and does not reconnect, which would start the daemon again through socket activation. |

`seq` rules:

- Every published event takes the next number from one daemon-wide counter.
- `Snapshot` and `ResyncRequired` carry the number of the last event already reflected
  and do not consume a number. They are never published through
  `EventPublisher::publish` (a debug assertion enforces this); each connection sends them
  itself.
- After a snapshot, a client receives consecutive numbers.
- Events published while a snapshot is being built may repeat state that the snapshot
  already has. They are idempotent upserts.

## Server (`line_ipc::server`)

The server is meant for `line-daemon`, which stays thin: it gets a `UnixListener` from
socket activation or binds one itself, then runs `Server::serve`.

```rust,ignore
pub trait Handler: Send + Sync + 'static {
    fn snapshot(&self) -> impl Future<Output = Snapshot> + Send;
    fn handle(&self, request: Request) -> impl Future<Output = Result<Response, AppError>> + Send;
}

let publisher = EventPublisher::new(DEFAULT_QUEUE_CAPACITY);   // 1024 events per client
let server = Server::new(Arc::new(handler), publisher.clone(), build);
tokio::spawn(async move { server.serve(listener).await });      // accept loop, runs until dropped
publisher.publish(Event::App(app_event))?;                     // -> seq; encoded once
publisher.resync_all();                                        // daemon lost engine events
```

For each connection the server does the following:

1. It runs `verify_same_uid`: the peer's `SO_PEERCRED` uid must equal our effective uid.
   Otherwise it returns `ServeError::Peer` and closes.
2. It runs the handshake. A version mismatch returns `ServeError::VersionMismatch`
   after the refusing `Welcome`.
3. It subscribes to the publisher, then sends `handler.snapshot()` as the first event.
4. It spawns each `Req` on a task and sends the `Resp` when that task finishes. A
   panicking handler answers `AppError::Internal`. Any frame other than `Req` is a
   protocol violation. Requests already received complete even if the client
   disconnects; only their responses are dropped. A send, read receipt or unsend is
   therefore not lost when the GUI closes its window.
5. It forwards published events. Each client has a bounded queue of the publisher's
   capacity, rounded up to a power of two. On overflow, the client's queue is dropped,
   and the client gets `ResyncRequired` and then a fresh snapshot.

`EventPublisher::resync_all()` is for the daemon itself falling behind, for example when it
lags on the engine's event stream. It queues a resync marker for every connected client,
after the events already queued, and returns the current counter value. When a
connection task reaches the marker, it sends `ResyncRequired` and then a fresh
`handler.snapshot()`. Both carry that counter value, and the next published event
continues with the following number.

The daemon also calls `resync_all` after every session state transition
(`AppEvent::Session`), because logging in or out changes the whole snapshot.

`Server::serve_connection(stream)` serves a single stream, for tests and custom accept
loops. `Server::serve` logs refused connections at `warn` and other connection errors at
`debug`. It logs no payloads.

## Client (`line_ipc::client`)

The client is for `line-gui`. Run it on a dedicated `std::thread` with a `current_thread`
tokio runtime.

- `connect(path, build)` connects and calls `handshake(stream, build, DEFAULT_EVENT_CAPACITY)`.
  `handshake` also checks the daemon's uid, then spawns the connection driver on the
  current runtime.
- `ConnectError::VersionMismatch { daemon_proto, daemon_build }` is distinct, and
  `is_version_mismatch()` tests for it. The GUI shows 「デーモンのバージョンが一致しません」
  and does not retry. The other variants are `Connect` (daemon not running), `Refused`,
  `Peer`, `Timeout`, `Protocol` and `Codec`.
- `Connection { client, events, daemon_build, driver }`:
  - `client: Client` is cheap to clone. `request(Request)` correlates by id. Typed
    helpers (`list_chats`, `load_history`, `send_message`, `mark_read`, `react`,
    `fetch_media`, `search`, `start_login`, `settings`, `set_plaintext_consent`, `picker`,
    `activate_gui`, `set_focus`, …) unwrap the expected `Response`. Requests fail with
    `RequestError::Daemon(AppError)`, `Disconnected` or `UnexpectedResponse`.
  - `events: mpsc::Receiver<EventFrame { seq, event }>` starts with the snapshot and
    closes when the connection ends.
  - `driver` is a `JoinHandle` that ends with `Ok(())` on a clean close, or with a
    `ConnectionError`.
- `Client::request` and the event receiver do not depend on a runtime, so gpui tasks can
  await them directly. When the GUI stops draining events, the driver stops reading the
  socket, and the daemon eventually sends `ResyncRequired`.

## Fakes (`line_ipc::fake`)

- `FnHandler::new(snapshot, |request| -> Result<Response, AppError>)` is a `Handler` that
  serves a fixed snapshot (replaceable with `set_snapshot`) and answers requests with a
  closure.
- `connect_in_memory(&server, build)` connects a client to a `Server` over
  `UnixStream::pair` and returns the `Connection` and the server task.

The tests in `crates/line-ipc/tests/ipc.rs` cover the handshake, the first snapshot and
one request, both directions of a version mismatch, queue overflow → `ResyncRequired` →
new snapshot, `resync_all` across two clients, disconnection, and the accept loop on a
bound socket. `codec` unit tests cover a round trip of every frame kind and the size cap.
