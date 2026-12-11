# Overview and process model

line4linux runs as two processes of the same user: `line-daemon`, which owns everything
sensitive, and `line-gui`, a thin window that only renders daemon state. This chapter fixes the
interfaces between the crates so milestones M2 (UI on mocked data) and M3 (engine against
`mocked-server`) can be built in parallel. Facts about LINE and the Linux desktop live in the
[research chapter](../prepare/README.md); the pages here link to the section each decision
rests on.

```text
┌───────────────── line-gui (gpui-ce) ─────────────────┐
│ renders daemon state; no network, DB or keyring      │
│ IPC thread: line-ipc client (tokio current_thread)   │
└───────────────────────────┬──────────────────────────┘
                            │ Unix socket (0600), length-delimited
                            │ postcard frames, SO_PEERCRED uid check;
                            │ first connect starts the daemon
┌───────────────────────────┴──────────────────────────┐
│ line-daemon (systemd --user, Type=notify)            │
│   line-ipc server ── Backend (line-service):         │
│     session · sync loop · send queue · E2EE keys     │
│   notifications · tray · badge · GUI launch          │
└───────┬───────────────────┬──────────────────┬───────┘
        │ oo7 (D-Bus)       │ sqlx             │ HTTPS, HTTP/2
 ┌──────┴───────┐    ┌──────┴───────┐   ┌──────┴───────┐
 │Secret Service│    │ SQLCipher DB │   │  LINE LEGY   │
 └──────────────┘    └──────────────┘   │   servers    │
                                        └──────────────┘
```

Both processes run in the user's login session (`systemd --user`, D-Bus session bus,
Wayland or X11). The socket is
`$XDG_RUNTIME_DIR/io.github.haruki_nikaidou.Line4Linux/daemon.sock`; the database lives in
`$XDG_DATA_HOME/line4linux/`.

Sources: [linux-platform.md §2](../prepare/linux-platform.md#2-big-picture),
[§6.2](../prepare/linux-platform.md#62-decision-resolved-2026-12-03-uds--lengthdelimitedcodec--postcard-crate-line-ipc),
[gpui-ce.md §8.3](../prepare/gpui-ce.md#83-threading-model-and-ipc-bridge).

## Who owns what

| Resource | Owner | Never in |
|---|---|---|
| LINE network (LEGY Thrift RPCs, long-poll, push, OBS media) | `line-daemon` via `line-service` → `line-api` → `line-protocol` | `line-gui` |
| Credentials: access/refresh token, QR certificate, E2EE identity keychain, DB key | `line-daemon`, stored in Secret Service through `oo7` ([linux-platform.md §3.5](../prepare/linux-platform.md#35-what-goes-into-the-keyring-vs-sqlite)) | `line-gui`, IPC, logs, plaintext files |
| Message database (SQLite via sqlx, SQLCipher-encrypted) | `line-daemon` via `line-service` ([linux-platform.md §4.8](../prepare/linux-platform.md#48-encryption-at-rest-sqlcipher--plan-of-record)) | `line-gui` |
| Media cache (downloaded and decrypted files) | `line-service`; files handed to the GUI as paths | IPC frames (no inline bytes) |
| Notifications, tray (`ksni`), unread badge, GUI launch | `line-daemon` | `line-gui` |
| Windows, IME, theme, local UI state (selection, scroll, drafts) | `line-gui` | `line-daemon` |

The rule behind the table: the daemon is the only process that holds LINE credentials, talks to
LINE and opens the database. Notifications therefore keep working while no window is open, and
secrets stay in one process ([linux-platform.md §2](../prepare/linux-platform.md#2-big-picture)).
The trust boundary this implies is described in the [threat model](threat-model.md).

## `line-daemon`

A systemd **user** service started by socket activation, with `Type=notify`
([linux-platform.md §5.1](../prepare/linux-platform.md#51-units-proposal)). The units are named
after the App ID: `io.github.haruki_nikaidou.Line4Linux.Daemon.{socket,service}`. The socket unit
creates the runtime directory with mode 0700 and the socket with 0600; the first `connect()` from
a GUI starts the service. At login it is started by `WantedBy=graphical-session.target`; without
systemd an XDG autostart entry starts it instead
([§5.4](../prepare/linux-platform.md#54-autostart)).

### Lifecycle

```text
systemd --user           line-daemon                                   line-gui
      │                       │                                           │
      ├──────── start ───────►│                                           │
      │                       │ tracing: journald or rolling file         │
      │                       │ runtime dir 0700, flock(daemon.lock)      │
      │                       │ listener: listen_fds() or bind()          │
      │                       │ build Backend (engine or DemoBackend)     │
      │                       │ backend in a servable state               │
      │◄────── READY=1 ───────┤                                           │
      │                       │                                           │
      │                       │◄────────── Hello{proto, build} ───────────┤
      │                       ├────── Welcome, then Snapshot event ──────►│
      │                       │                                           │
      ├─────── SIGTERM ──────►│                                           │
      │                       │ stop accepting, close clients,            │
      │                       │ finish DB transactions, exit              │
```

1. **Logging.** `tracing` to journald when `$JOURNAL_STREAM` matches the `dev:inode` of stdout or
   stderr, otherwise a rolling file in `$XDG_STATE_HOME/line4linux/logs/`
   ([linux-platform.md §9.3](../prepare/linux-platform.md#93-logging)).
2. **Single instance.** The daemon takes `flock(LOCK_EX|LOCK_NB)` on
   `$XDG_RUNTIME_DIR/io.github.haruki_nikaidou.Line4Linux/daemon.lock` before it opens the
   database; if the lock is held it exits with a clear message. Under systemd the socket unit
   already guarantees one instance; the lock also covers manual runs
   ([§5.3](../prepare/linux-platform.md#53-single-instance-guarantees-belt-and-braces)).
3. **Socket.** Use the socket-activated listener from `listen_fds()`; without one (manual run,
   no systemd) bind `daemon.sock` itself.
4. **Backend.** The real engine resolves the keyring, opens the SQLCipher database with the key
   from Secret Service and runs migrations
   ([§4.8](../prepare/linux-platform.md#48-encryption-at-rest-sqlcipher--plan-of-record)).
5. **`READY=1`** is sent once the backend has reached a state it can serve. A locked keyring
   (`KeyringState::NeedsUnlock`) or a missing provider (`KeyringState::NoSecretService`) is such a state: the daemon
   reports it to the GUI over IPC instead of blocking start-up on a user prompt, which would
   otherwise run into systemd's start timeout. The database is opened and migrated only after
   the keyring is unlocked ([§3.7](../prepare/linux-platform.md#37-locked-collection-daemon-flow),
   [§3.8](../prepare/linux-platform.md#38-no-provider-headless-bare-wm-ci)).
6. **SIGTERM.** Stop accepting connections, end client sessions, let in-flight database
   transactions finish, and exit within the unit's `TimeoutStopSec`.

The daemon is wired generically: it serves any implementation of the `line-service` `Backend`
trait through the `line-ipc` server helper (see [line-service contracts](service.md) and
[IPC protocol](ipc.md)). It has no crypto of its own.

### Demo backend

`line-daemon --demo` serves `DemoBackend` (from `line-service`, behind its `demo` feature) instead
of the real engine. It has the same lifecycle (lock, socket, `READY=1`, SIGTERM), but it never
touches the network, the keyring or a database: it produces deterministic synthetic chats,
messages, E2EE states and a scripted login from a seed, plus periodic incoming messages that
drive notifications. All data is synthetic (hard rule 3). This is what milestone M1 runs end to
end, and what M2 builds the UI against. Because it takes the same lock and socket, a demo daemon
cannot run next to a real daemon in the same runtime directory.

`--demo-scenario NAME` (implies `--demo`) picks where the demo starts, so every login and session
screen of the GUI can be reached: `logged-in` (the default), `logged-out`, `login-timeout` (the PIN
expires), `login-not-allowed` (QR-login code 3), `login-upgrade`, `login-error` (network),
`login-rejected` (`TalkException` code 20), `no-keyring`, `locked-keyring`, `unlock-dismissed`
(the first unlock prompt is dismissed, the next one unlocks), and `kicked` (another PC client
takes the login slot 20 s after each login). The scenarios only set `DemoConfig` fields
([line-service contracts](service.md)).

### As built (`app/line-daemon`)

Details the steps above leave open:

- **Backend.** Without `--demo` the daemon serves `line_service::Engine`
  ([service.md](service.md#engine-line_serviceengine)) with the database in
  `$XDG_DATA_HOME/line4linux/`, the media cache in `$XDG_CACHE_HOME/line4linux/` (created 0700),
  LINE's servers and the session bus's Secret Service. `serve` takes the desktop it talks to as
  `DesktopEnv { session_bus, config_dir }` (`DesktopEnv::detect()` in the binary), so tests can
  serve without a session bus. On shutdown the engine stops its session tasks and closes the
  database after the server stopped.
- **Logging.** Outside journald the daemon writes daily files `line-daemon.YYYY-MM-DD.log`
  (seven kept) in the 0700 log directory and also logs to stderr. `RUST_LOG` sets the filter
  (default `info`).
- **Socket.** A self-bound socket is created with mode 0600 inside the 0700 runtime directory.
  If `daemon.sock` already exists, the daemon probes it: a refused connection means a stale file,
  which it replaces; an accepted one (typically the systemd socket unit during a manual run)
  makes it exit. On shutdown it removes a socket it bound itself and leaves a socket-activated
  one to systemd.
- **Events.** The daemon subscribes to the Backend's events before it accepts connections and
  republishes each one as `Event::App`. After an `AppEvent::Session` (login, logout, kick), and
  whenever it falls behind the Backend's channel, it calls `EventPublisher::resync_all`, so
  every client gets `ResyncRequired` followed by a fresh `Snapshot`: a session change replaces
  the chat list and outbox without per-row events. `ActivateGui` and `SetFocus` never reach the
  Backend: the daemon answers them itself (below).
- **Notifications** (`notifications/`). On the D-Bus session bus, through our own zbus proxy
  for `org.freedesktop.Notifications` ([linux-platform.md §7.1–§7.3](../prepare/linux-platform.md#71-orgfreedesktopnotifications-spec-13-2024-08-18)).
  The notifier follows the chat list: a row whose unread count grew with a new last message from
  someone else shows one notification per chat (`replaces_id`), unless notifications are off,
  the chat is muted, or the GUI reports it as focused (`SetFocus`, ignored while no GUI is
  connected). A row without unread messages, a muted or removed chat closes it; a snapshot (start,
  session change, lag) notifies nothing. Summary and body follow `notification_preview`: the chat
  name and the text (`送信者: 本文` in groups), the sender only, or 「新着メッセージがあります」 under
  the app name. Hints: `desktop-entry` = App ID, `category` = `im.received`,
  `sound-name` = `message-new-instant`, normal urgency. `GetCapabilities` is asked once and cached
  until the server's name changes owner: with `actions` the notification offers `default` (open
  the chat) and 「既読にする」 (a read receipt up to the message it shows), with `inline-reply`
  a reply field whose `NotificationReplied` text is sent to the chat, with `body-markup` the body
  is escaped. All signals come through one match-rule stream, so an `ActivationToken` is seen
  before its `ActionInvoked`. Without a session bus or server the daemon runs without
  notifications.
- **Raising the GUI** (`gui.rs`). `ActivateGui` and a notification click publish
  `Event::Activate { token, chat }` while a GUI is connected. Otherwise the daemon starts
  `line-gui --open-chat <chat>` (the binary next to `line-daemon`, else from `PATH`) with
  `XDG_ACTIVATION_TOKEN`: through `systemd-run --user --collect` as
  `app-<APP_ID>-<random>.service` when it runs under systemd (`INVOCATION_ID` set), so the GUI does
  not inherit the daemon's sandbox, and as a detached child otherwise or when `systemd-run` fails.
- **Autostart** (`autostart.rs`). `Settings::autostart` is applied at start-up and on every change,
  the demo included: when the systemd user manager on the session bus has the service unit, it is
  enabled or disabled (`EnableUnitFiles`/`DisableUnitFiles`, then `Reload`) and an XDG entry is
  removed; otherwise (no session bus, no systemd, unit not installed) the daemon writes or removes
  `$XDG_CONFIG_HOME/autostart/<APP_ID>.Daemon.desktop` (`Exec=line-daemon`). Never both. When enabling
  also links the unit itself into `~/.config/systemd/user` (units installed by Nix lead into
  `/nix/store`), that link is removed, so an upgrade of the installed unit takes effect. A failure
  is logged and retried at the next change ([linux-platform.md §5.4](../prepare/linux-platform.md#54-autostart)).
- **Tray and badge** (`tray/`). A StatusNotifierItem through `ksni`
  ([linux-platform.md §7.4](../prepare/linux-platform.md#74-tray-ksni-03-statusnotifieritem)), spawned with
  `assume_sni_available(true)`: without a tray host it waits and appears when one starts (Waybar's `tray`
  module, for example), and without a session bus there is none; the daemon serves either way. It follows
  the chat list: the unread total of the chats that are not muted sets `NeedsAttention` (above 0) or
  `Active`, and 「未読 N件」 in the title and tooltip. The icon is the logo, sent as ARGB pixmaps because no
  icon theme has it before a package installs it. A click and 「開く」 raise or start the GUI like a
  notification click, with the host's xdg-activation token when it sends one; 「通知を一時停止」 is a
  checkmark that turns `Settings::notifications` off and on (the same value as the GUI's switch);
  「終了」 quits (below). The same total goes out as the `com.canonical.Unity.LauncherEntry` `Update`
  signal for `application://<APP_ID>.desktop`, with `count-visible = false` at 0
  ([§7.5](../prepare/linux-platform.md#75-unread-badge-comcanonicalunitylauncherentry)).
- **Shutdown.** SIGTERM and SIGINT send `STOPPING=1`, close every client connection, drop the
  Backend and release the lock. The tray's 「終了」 first publishes `Event::Quit` and waits up to
  2 s for the GUIs to disconnect, then stops the same way with exit status 0, so systemd does not
  restart the service; the socket unit starts it again when a GUI next connects.
- **Exit codes.** 64: usage error. 75:
  another instance holds the lock or the socket. The service unit lists both in
  `RestartPreventExitStatus=`.
  Messages for these cases are Japanese (`strings.rs`); the log line is English.
- **Units.** `app/line-daemon/systemd/` contains the units from
  [linux-platform.md §5.1](../prepare/linux-platform.md#51-units-proposal). They keep only the
  hardening options that do not need user namespaces; the service file explains why the
  others are left out.

## `line-gui`

A thin [gpui-ce](../prepare/gpui-ce.md) client. It depends only on `line-ipc` and `line-core`
([crate graph](crates.md)) and never touches the network, the keyring or the database
([gpui-ce.md §8.3](../prepare/gpui-ce.md#83-threading-model-and-ipc-bridge)).

- **IPC thread.** A dedicated `std::thread` runs a tokio `current_thread` runtime with the
  `line-ipc` client; events reach the gpui main thread through a bounded channel, commands go back
  through an unbounded one.
- **Connecting starts the daemon.** Because the socket is socket-activated, the GUI just
  connects. On EOF it shows 「再接続中…」, disables the composer and reconnects with backoff. On
  connect the daemon sends a snapshot, so the GUI can restart at any time.
- **Lifetime.** The GUI uses `QuitMode::LastWindowClosed`: closing the last window exits the GUI
  process while the daemon keeps running. A notification click relaunches it with
  `XDG_ACTIVATION_TOKEN` and `--open-chat <chat>`, which selects the chat as soon as the snapshot
  lists it; if a GUI is already connected the daemon forwards the token as an `Activate` event
  instead ([linux-platform.md §7.6](../prepare/linux-platform.md#76-raising-the-gui-from-a-notification-click)).
  `Event::Quit` (the tray's 「終了」) quits the GUI, and its IPC thread does not reconnect.
- **Focus.** The root view sends `SetFocus` with the selected chat while the window is active,
  logged in and not showing the settings, `None` otherwise, on every change and after every
  reconnect, so the daemon shows no notification for the chat the user is reading.
- **Single instance.** The first `line-gui` holds `flock` on `gui.lock` in the runtime directory
  for its lifetime. A second one, which cannot take it, sends `ActivateGui { token, chat }` (its
  `XDG_ACTIVATION_TOKEN` and `--open-chat`) to the daemon, which forwards it to the running GUI as
  `Event::Activate`, and exits before opening a window
  ([§5.3](../prepare/linux-platform.md#53-single-instance-guarantees-belt-and-braces)).
- **Media** arrives as file paths in the daemon's cache directory (same uid, mode 0700); the GUI
  reads and decodes them itself. `system/media.rs` asks for each path once per connection
  (`FetchMedia`) and remembers it for every view; an object gone from LINE's servers
  (`AppError::NotFound`) is shown as expired and never asked for again. Photos, video
  thumbnails and stickers are decoded by `system/images.rs`, a gpui `ImageCache` on the
  background executor that keeps every frame of an APNG (LINE's animated stickers), GIF or
  animated WebP and evicts the least recently drawn images beyond 64 MiB of decoded frames,
  dropping their textures from the window ([gpui-ce.md §5.2](../prepare/gpui-ce.md#52-images-avatars-stickers)).
  Rows outside the timeline's view are not laid out, so their animations pause.
- **Theme.** Colours come only from the OKLCH tokens in `app/line-gui/src/theme/`: compiled-in light and dark
  palettes, overridden by `$XDG_CONFIG_HOME/line4linux/theme.toml` and hot-reloaded by mtime polling. A file that
  does not parse keeps the theme in use and shows a toast. Which palette is in use, and the rem size, come from the
  daemon's `Settings` (`color_scheme`, `font_size`); `ColorScheme::System` follows the portal's colour scheme
  ([ui-oklch.md §5.4–§5.6, §6](../prepare/ui-oklch.md#54-editable-file-format-toml)). `app/line-gui/clippy.toml`
  forbids hand-typed colour constructors.
- **Icons.** Hugeicons free (MIT), vendored in `app/line-gui/assets/icons/` under the paths gpui-component's
  `IconName` asks for, so built-in widgets and our views draw the same set; the kit's Lucide bundle is never
  registered ([gpui-ce.md §6.1](../prepare/gpui-ce.md#61-icons)).
- **Source layout.** `app/line-gui/src/views/` is laid out like routes: `auth/` holds the screens
  without a session, `home/` the sidebar and the open chat (`home/chat/`), `settings/` the
  settings screen. A directory's `mod.rs` holds only the view of that route; the pieces only it
  uses sit beside it as `name.rs` or `name_component/`. Components used by several views
  (avatar, badge, device types, empty state) are in `app/line-gui/src/components/`.
- **Login and onboarding** (`views/auth/login/`). Without a session the window shows one screen chosen
  from the snapshot's session, keyring and latest login step: the first-run notice about LINE's Terms
  of Use and the ban risk (accepted once, remembered in `$XDG_STATE_HOME/line4linux/terms-notice`),
  keyring setup or unlock, the device type with the 「PC版LINEはログアウトされます」 warning, the QR
  code and PIN steps, the reason the last attempt failed, the kicked and upgrade-required states.
  Every login starts from a button; nothing retries one. Logout is confirmed in a dialog.
- **Chat list** (`views/home/chat_list_component/`). A `uniform_list`, pinned chats first, then by last
  activity. The search entry filters chat names at once and sends `Request::Search` after a short
  pause; a message hit selects its chat and scrolls the timeline to it. Up/Down move the selection
  in the list or the search entry, Alt+Up/Down and Ctrl+K work anywhere in the main window.
- **Timeline** (`views/home/chat/timeline_component/`). Rows are built from the store and applied to a bottom-aligned
  `ListState` with one `splice` per change, so loading an older page (when the oldest row is
  visible) keeps the view in place ([gpui-ce.md §5.3](../prepare/gpui-ce.md#53-long-chat-histories-list--liststate)).
  Missed calls, key changes and membership changes are local notice rows. `MarkRead` is sent when
  the newest row is visible in the active window. Our unsent messages (the snapshot's outbox and
  `AppEvent::Outbox`) are rows below the messages with their state; a failed one offers 「再送」
  and 「削除」, and nothing is resent automatically. Message texts join the window's text
  selection (`gpui_base`'s layer, mounted by the kit's `Root`): a drag selects across lines, links,
  mentions and inline emoji, painted with the `selection` token, and Ctrl+C copies it even while
  an input has the focus; a click on a link that selected nothing opens it
  ([gpui-ce.md §4.4](../prepare/gpui-ce.md#44-selection-and-copy-of-message-text)). A right click
  on a bubble, or the 「…」 of the action bar that hovering it shows beside it (返信,
  リアクション, コピー, 「…」; none on call records, only コピー on unsent messages), offers
  返信, the five predefined reactions the official app offers (choosing ours again removes it), コピー of the whole
  text, the link and media actions, and 送信取消 on our own messages after a confirmation; a
  refused reaction or unsend is a toast, never retried.
  Stickers (animated when they are), photos and videos stand without a bubble; inline LINE
  emoji sit in the text. A photo shows its thumbnail and opens a viewer with the original over
  it; videos, voice messages and files show their duration and size and open in the system
  application (`xdg-open`). 「名前を付けて保存」 copies the original where the portal's save
  dialog says. Each image has a loading, failed (a click asks again) and expired state.
- **Composer** (`views/home/chat/composer_component/`). The kit's `Textarea` (1–6 rows) with atomic tokens for
  mentions and LINE emoji ([gpui-ce.md §5.4](../prepare/gpui-ce.md#54-text-input-composer)).
  Enter sends and Shift+Enter inserts a newline; with `Settings::enter_key = Newline` Enter
  inserts a newline and Ctrl+Enter sends. Nothing is sent while the input method composes, and a
  `"\n"` that fcitx5 commits for Enter counts as Enter ([§4.1](../prepare/gpui-ce.md#41-ime-fcitx5--ibus)).
  `@` in a group or room lists its members (`GetChat`); mentions and emoji are sent as UTF-16
  ranges built through `line-core`. One button opens the emoji and sticker panel (after Telegram
  Desktop): a 絵文字 and a スタンプ tab, each one scrolling list of its packages from
  `Request::GetPicker` with a nav row of package thumbnails at the bottom that jumps to a package
  and marks the one in view; images are fetched for the packages in view. A sticker is sent at
  once; an emoji goes into the text. Files come from the portal file picker, a drop on the timeline or a
  paste and wait in a tray; a pasted image is written to `$XDG_RUNTIME_DIR/<APP_ID>/outgoing/`
  (0700, tmpfs) because media crosses IPC as paths, and removed once its outbox entry is gone.
  Text and attachments are sent one request after the other to keep their order. Drafts stay
  per chat while the GUI runs. When a send of the shown chat waits in `AwaitingConsent`, a dialog
  asks once per chat whether to send without encryption (`SetPlaintextConsent`); the chat keeps
  its 「暗号化されていません」 badge. The composer is disabled while the daemon is unreachable.
- **Settings** (`views/settings/`). Opened from the account menu, Ctrl+, or the gear on the login
  screens (also from the upgrade-required card); Escape or 「戻る」 closes it, and the end of a
  session does too. Every value lives in the daemon's `Settings` and comes back in each
  snapshot, so it survives GUI restarts; a control sends `SetSettings` with that one value
  changed and shows the new value when `AppEvent::Settings` arrives (`system/settings.rs`; a
  refusal is a toast). Sections: the device type (with the 「PC版LINEはログアウトされます」
  warning; with a session the change is confirmed and followed by a logout, because it applies
  from the next login) and the identity override fields (empty means the pinned default; the
  daemon refuses values no official client sends), logout; notifications on/off and how much
  they show (「通知に本文を表示しない」); colour scheme and font size (14–20 px rem, applied
  through the kit theme's `font_size`, which its `Root` turns into `set_rem_size`; the timeline
  and the picker remeasure their lists); the composer's Enter key; autostart.

## Contract pages

| Page | Contract |
|---|---|
| [Crate graph](crates.md) | dependency rules and which crate owns which page |
| [line-core domain model](core.md) | shared view types and `Redacted<T>` |
| [IPC protocol](ipc.md) | frames, requests, events, handshake, peer check |
| [Thrift value model and generated types](thrift.md) | codecs, `Value`, generated structs |
| [Transport, identity and OBS](transport.md) | byte-level RPC and media transport traits |
| [E2EE function contract](e2ee.md) | `line_protocol::e2ee` pure crypto (implemented in M3) |
| [line-api contract](api.md) | typed service traits, `ApiError` |
| [line-service engine contracts](service.md) | `Backend`, `SecretStore`, storage, `EventSource` |
| [Error model](errors.md) | error classes and the user-visible states they map to |
| [Threat model](threat-model.md) | trust boundary, secrets, logging, ban-risk rules |
| [Test strategy](testing.md) | fakes → `mocked-server` → owner-run live checks |
