<img src="app/line-gui/assets/io.github.haruki_nikaidou.Line4Linux.svg" alt="line4linux logo" width="96">

# line4linux-rs

An unofficial [LINE](https://line.me/) messenger client for Linux, written in Rust.

> [!WARNING]
> This project is **not affiliated with or endorsed by LY Corporation**. There is
> no public API for personal LINE accounts. This client speaks the private protocol
> of LINE's own desktop apps, as documented by third-party projects. Using an
> unofficial client breaks the LY Corporation Terms of Use and can get an account
> suspended. **Use it at your own risk**, ideally with a test account
> ([details](docs/src/prepare/prior-art.md)).

**Status:** pre-alpha. The research phase is complete
([`docs/src/prepare/`](docs/src/prepare/README.md)). Milestone M1 is done: every crate
boundary has a documented contract ([`docs/src/architecture/`](docs/src/architecture/README.md))
and an in-memory fake, and `line-daemon --demo` serves synthetic chats to `line-gui`.
Milestone M2 is done: the whole UI works against that demo backend. Milestone M3 is done:
`line-daemon` serves the real LINE engine, tested end to end against a fake LINE server; it has
not been checked against a live account yet (milestone M4).

## Quick start

You need NixOS (or Nix with Home-Manager), a Secret Service keyring such as GNOME Keyring or
oo7, and the LINE app on your phone. Use a test account if you can (see the warning above).

1. **Install** with the NixOS module (Home-Manager and other distributions:
   [Installing](#installing)):

   ```nix
   # flake.nix
   inputs.line4linux.url = "github:haruki-nikaidou/line4linux";

   # in nixosSystem { modules = [ … ]; }
   line4linux.nixosModules.default
   { programs.line4linux.enable = true; }
   ```

   Run `nixos-rebuild switch`, then log out and back in so your user's systemd picks up the
   daemon socket.
2. **Open line4linux** from your launcher, or run `line-gui`. The background daemon starts by
   itself.
3. **Read the notice** 「ご利用の前に」, tick 「上記の内容を理解しました」 and press
   「同意して続ける」. It appears only once.
4. **Pick the device type** under 「接続する端末の種類」. Keep 「PC（Windows）」 unless you also use
   the official LINE for Windows/Mac: both share one login slot, so logging in here signs the
   official PC app out ([Device types](#device-types)). Then press 「QR コードでログイン」.
5. **Scan the QR code** with the QR reader of the LINE app on your phone, and allow the login on
   the phone's confirmation screen.
6. **Enter the PIN** that line4linux shows into your phone within 3 minutes. Later logins with
   the same device type skip this step.

Your chats appear. Closing the window does not stop the daemon: notifications and the tray icon
keep working, and a click on either opens the window again.

## Key ideas

- **Linux only.** Wayland first, X11 best-effort. Windows and macOS are deliberately
  out of scope.
- **Daemon + GUI.**
  - `line-daemon` runs as a systemd user service. It owns the LINE session,
    credentials, message database, notifications and tray icon, so messages keep
    arriving while the window is closed.
  - `line-gui` is a thin [gpui-ce](https://github.com/gpui-ce/gpui-ce) client that
    talks to the daemon over a Unix socket.
- **Native protocol.** Thrift over HTTPS to LINE's LEGY servers, logged in as a
  secondary PC device (`DESKTOPWIN`) by QR code + PIN. That device type shares a
  login slot with official LINE for Windows/Mac, so logging in here signs that
  session out. The device type is configurable: `IOSIPAD` uses a separate slot.
- **Letter Sealing E2EE in pure Rust** (aws-lc-rs).
- **Private by default.**
  - Tokens and E2EE keys live in the Secret Service keyring.
  - The message database is SQLite encrypted with SQLCipher.
  - Plaintext fallback is never silent.
- **Japanese UI** with an editable **OKLCH** colour palette.

## Architecture

```
line-gui (gpui-ce) ──Unix socket, postcard frames──► line-daemon (systemd --user)
                                                       ├─ line-service   sync loop, send queue, E2EE keys,
                                                       │                 SQLCipher (sqlx), Secret Service (oo7)
                                                       ├─ line-api       typed LINE RPCs, QR login, token refresh
                                                       └─ line-protocol  Thrift codecs, LEGY transport, push,
                                                                         OBS media, Letter Sealing crypto
```

| Crate | Role |
|---|---|
| `app/line-daemon` | Background service: notifications, tray, IPC server |
| `app/line-gui` | gpui-ce desktop UI (Japanese, OKLCH theme) |
| `crates/line-core` | Shared domain types (no I/O) |
| `crates/line-protocol` | Wire formats, transport and E2EE primitives |
| `crates/line-api` | LINE services and login flows |
| `crates/line-service` | Daemon engine: sync, storage, keys |
| `crates/line-ipc` | Daemon ↔ GUI protocol |
| `crates/mocked-server` | Fake LINE server for tests |

Details, decisions and rules are in [`AGENTS.md`](AGENTS.md).

## Installing

There are no release binaries; everything builds from source.

### NixOS

Add the flake input and the module as in the [Quick start](#quick-start). The module installs
`line-daemon`, `line-gui`, the desktop entry, the icon and the systemd user units, and enables the
daemon's socket for every user, so the first start of the GUI starts the daemon.
`nix build github:haruki-nikaidou/line4linux` builds the package alone.

### Home-Manager

The Home-Manager module has the same option and does the same for one user:

```nix
# in homeManagerConfiguration { modules = [ … ]; } or home-manager.users.<name>
imports = [ inputs.line4linux.homeManagerModules.default ];
programs.line4linux.enable = true;
```

Enable one of the two modules, not both.

### Other distributions

Install the build dependencies listed under [Building](#building), then, from a checkout:

```sh
SQLX_OFFLINE=true cargo install --locked --path app/line-daemon
SQLX_OFFLINE=true cargo install --locked --path app/line-gui
install -Dm644 -t ~/.local/share/systemd/user \
  app/line-daemon/systemd/io.github.haruki_nikaidou.Line4Linux.Daemon.{socket,service}
install -Dm644 -t ~/.local/share/applications \
  app/line-gui/assets/io.github.haruki_nikaidou.Line4Linux.desktop
install -Dm644 -t ~/.local/share/icons/hicolor/scalable/apps \
  app/line-gui/assets/io.github.haruki_nikaidou.Line4Linux.svg
systemctl --user daemon-reload
systemctl --user enable --now io.github.haruki_nikaidou.Line4Linux.Daemon.socket
```

The service unit runs `~/.cargo/bin/line-daemon`; if `CARGO_HOME` points elsewhere, edit its
`ExecStart`. The desktop entry runs `line-gui` from `PATH`. Without systemd, start `line-daemon`
yourself before the GUI: the GUI waits for the daemon and connects when it appears.

### Run-time requirements

- A **Secret Service provider**: GNOME Keyring, oo7-daemon or KeePassXC with Secret Service
  integration. The daemon refuses to log in without one. On NixOS, add
  `services.gnome.gnome-keyring.enable = true;` or `services.oo7.enable = true;`.
- **Noto Sans CJK JP** for the GUI (NixOS: `fonts.packages = [ pkgs.noto-fonts-cjk-sans ];`).
- Optional:
  - a notification server (mako, dunst, swaync, …);
  - a StatusNotifierItem host for the tray icon, for example Waybar's `tray` module;
  - xdg-desktop-portal with a FileChooser backend, for attaching files through a dialog and for
    「名前を付けて保存」;
  - systemd integration of your compositor (`graphical-session.target`), for
    「ログイン時に起動」 ([Starting at login](#starting-at-login)).

## Usage

The UI is in Japanese. The labels below are quoted as they appear on screen.

### Device types

line4linux logs in as a secondary device of your LINE account, by QR code and PIN only (no
e-mail or password). It identifies itself exactly like the chosen official client.

| 「接続する端末の種類」 | Sent as | Shares its login slot with |
|---|---|---|
| 「PC（Windows）」 (default) | `DESKTOPWIN` | the official LINE for Windows/Mac: logging in on either signs the other out |
| 「iPad」 | `IOSIPAD` | LINE on an iPad logged into the same account |
| 「Android（サブ端末）」 | `ANDROIDSECONDARY` | LINE on a secondary Android device of the same account |

To use line4linux next to the official PC app, pick 「iPad」 or 「Android（サブ端末）」. You can
change the type later in 「設定」 → 「アカウント」; that logs you out, and the next login uses the new
type.

### Chats

- **Finding a chat:** click it in the list, or use Alt+↑ / Alt+↓. Ctrl+K opens the search, with
  tabs for chat names (「トーク」) and message text (「メッセージ」).
- **Writing:** Enter sends. With 「Enter キーで送信」 turned off (in the attachment menu or under
  「設定」 → 「入力」), Enter starts a new line and Ctrl+Enter sends. Type `@` in a group to mention
  someone, or 「全員」 for everyone.
- **Files and images:** use the paperclip button (「ファイルを選択…」), drop files on the chat, or
  paste an image or files. They wait above the composer until you send.
- **Stickers and emoji:** the 「絵文字・スタンプ」 button opens your sticker packages, recently
  used and received stickers, and your emoji.
- **Message actions:** right-click a message, or hover it and use the action bar: 「返信」,
  「リアクション」, 「コピー」, link actions, 「開く」 and 「名前を付けて保存」 for media, and 「送信取消」
  for your own messages up to 24 hours old. An unsent message disappears for everyone else; your
  copy stays, marked 「送信取消」.
- **Encryption:** messages use Letter Sealing (end-to-end encryption) whenever the chat supports
  it. If it does not, line4linux asks once per chat 「暗号化せずに送信しますか？」, and from then on
  the chat shows 「暗号化されていません」.
- **Failed sends** stay in the chat with 「再送」 and 「削除」. line4linux never resends on its own.
- Some message types cannot be shown yet; they say 「LINEアプリで確認してください」.

### Notifications and the tray

The daemon shows notifications even while the window is closed: one per chat, not for muted
chats, and not for the chat you are looking at. Their actions are 「開く」 (open the chat),
「既読にする」 (send a read receipt) and, where the notification server supports inline replies,
「返信」. 「設定」 → 「通知」 chooses whether they show the sender and text, the sender only, or
nothing but 「新着メッセージがあります」.

The tray icon shows the number of unread messages in chats that are not muted. Its menu has
「開く」, 「通知を一時停止」 and 「終了」. 「終了」 stops the daemon and the GUI; closing the window or
pressing Ctrl+Q closes only the GUI.

### Settings

Open them with Ctrl+, or through the menu next to the chat list (「設定」); Esc goes back. The same
menu has 「ログアウト」.

| Section | Contents |
|---|---|
| 「アカウント」 | device type, 「端末情報」 (the app version and device name sent to LINE; leave empty for the defaults), 「ログアウト」 |
| 「通知」 | notifications on or off, what they show |
| 「表示」 | 「テーマ」 (follow the system, light or dark), 「文字サイズ」 |
| 「入力」 | 「Enter キーで送信」 |
| 「起動」 | 「ログイン時に起動」 |

### Colours

The palette can be changed in `$XDG_CONFIG_HOME/line4linux/theme.toml` (usually
`~/.config/line4linux/theme.toml`). List only the colours you want to change, as OKLCH or hex;
the open window picks up every save, and deleting the file restores the defaults:

```toml
version = 1

[light]
accent        = "oklch(0.62 0.14 250)"
accent_strong = "oklch(0.5 0.14 250)"

[dark]
bubble_self   = "#1E4A7A"
```

Mistakes are reported in the window and the previous theme stays. The colour names and the
defaults are in [`docs/src/prepare/ui-oklch.md` §5](docs/src/prepare/ui-oklch.md).

### Starting at login

「ログイン時に起動」 is on by default. With systemd, it enables the daemon's user service, which
starts with `graphical-session.target`. On Sway, Hyprland or niri that target is reached only
with the compositor's systemd integration (NixOS `programs.sway`, `programs.hyprland.withUWSM`, or
niri's own unit). Without systemd, the daemon writes an XDG autostart entry instead. While the
daemon socket is enabled (both Nix modules enable it), opening the GUI also starts a stopped
daemon.

### Where data lives

| What | Where |
|---|---|
| Login tokens, certificate, E2EE keys, database key | the Secret Service keyring |
| Messages (SQLCipher-encrypted) | `$XDG_DATA_HOME/line4linux/` |
| Media cache | `$XDG_CACHE_HOME/line4linux/` |
| Colours | `$XDG_CONFIG_HOME/line4linux/theme.toml` |
| Logs outside systemd, the accepted notice | `$XDG_STATE_HOME/line4linux/` |
| Daemon socket | `$XDG_RUNTIME_DIR/io.github.haruki_nikaidou.Line4Linux/` |

### Troubleshooting

The daemon runs as `io.github.haruki_nikaidou.Line4Linux.Daemon.service`:

```sh
systemctl --user restart io.github.haruki_nikaidou.Line4Linux.Daemon.service
journalctl --user -u io.github.haruki_nikaidou.Line4Linux.Daemon.service
```

Logs never contain message text or credentials. `RUST_LOG=debug` makes them more detailed.

| Message | What to do |
|---|---|
| 「鍵リング（Secret Service）が見つかりません」 | Set up a provider ([Run-time requirements](#run-time-requirements)) and restart the daemon. `busctl --user status org.freedesktop.secrets` shows whether one is running. |
| 「鍵リングがロックされています」 | Press 「ロックを解除」 and unlock the keyring in its own dialog. |
| 「スマートフォンの LINE でログインが許可されていません」 | Turn on 「ログイン許可」 in the LINE settings on your phone, then log in again. |
| 「LINEのバージョン設定を更新してください」 | LINE wants a newer client version. Update line4linux, or enter the current version under 「設定」 → 「アカウント」 → 「端末情報」, then restart the daemon. line4linux does not retry by itself. |
| 「ログアウトされました」 | Another client took the login slot, for example the official PC app. Log in again, or switch to another [device type](#device-types). |
| 「デーモンのバージョンが一致しません」 | The GUI and the daemon come from different versions, typically after an upgrade. Restart the daemon. |
| 「Noto Sans CJK JP が見つかりません」 | Install the font ([Run-time requirements](#run-time-requirements)). |

## Building

The Nix flake's dev shell has everything (toolchain, pkg-config, OpenSSL, gpui-ce's
Wayland/X11/Vulkan/font libraries, `sqlx-cli`, `mdbook`):

```sh
nix develop
cargo build --workspace
scripts/check.sh                       # fmt, clippy, tests, docs
cargo run -p line-daemon -- --demo     # demo backend with synthetic data
cargo run -p line-gui                  # in a second terminal
mdbook serve docs --open               # documentation
```

The demo backend never connects to LINE; `line-daemon --help` lists its
`--demo-scenario` starting points (logged out, locked keyring, …). It uses the same socket as the
real daemon, so stop the installed one first
(`systemctl --user stop io.github.haruki_nikaidou.Line4Linux.Daemon.{socket,service}`). It also
applies 「ログイン時に起動」.

Without Nix you need:
- Rust 1.100 (pinned in `rust-toolchain.toml`).
- A C compiler, `pkg-config` and OpenSSL headers (for native-tls, aws-lc-rs and
  SQLCipher).
- gpui-ce's Wayland/X11/Vulkan/fontconfig libraries. The full list is in
  [`docs/src/prepare/gpui-ce.md`](docs/src/prepare/gpui-ce.md)
  and [`docs/src/prepare/linux-platform.md`](docs/src/prepare/linux-platform.md).
- `SQLX_OFFLINE=true` in the environment (the dev shell sets it): the build checks the SQL
  queries against the committed `.sqlx/` instead of a database.

## Documentation

The book in [`docs/`](docs/) is built with mdbook.
[`docs/src/prepare/`](docs/src/prepare/README.md) collects everything known about
LINE's API, wire protocol, E2EE, the Chrome gateway, webviews, gpui-ce, OKLCH
theming and the Linux platform stack. Every fact links to a source pinned to a
commit, and [`sources.md`](docs/src/prepare/sources.md) explains how to fetch
the reference code locally.

## Licence

[AGPL-3.0](LICENSE).
