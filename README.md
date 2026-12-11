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

Without Nix you need:
- Rust 1.100 (pinned in `rust-toolchain.toml`).
- A C compiler, `pkg-config` and OpenSSL headers (for native-tls, aws-lc-rs and
  SQLCipher).
- gpui-ce's Wayland/X11/Vulkan/fontconfig libraries. The full list is in
  [`docs/src/prepare/gpui-ce.md`](docs/src/prepare/gpui-ce.md)
  and [`docs/src/prepare/linux-platform.md`](docs/src/prepare/linux-platform.md).
- At run time:
  - a Secret Service provider for the daemon (gnome-keyring, KeePassXC or oo7-daemon);
  - a StatusNotifierItem host for the tray icon, for example the Waybar tray on
    wlroots compositors (optional);
  - a Japanese font such as Noto Sans CJK JP for the GUI.

## Installing on NixOS

There are no release binaries; the flake builds from source. Add it as an input and enable
the NixOS module (or `homeManagerModules.default` with the same option in Home-Manager):

```nix
# flake.nix
inputs.line4linux.url = "github:haruki-nikaidou/line4linux";

# in nixosSystem { modules = [ … ]; }
line4linux.nixosModules.default
{ programs.line4linux.enable = true; }
```

This installs `line-gui` with its desktop entry and enables the daemon's socket, so the first
start of the GUI starts the daemon. `nix build github:haruki-nikaidou/line4linux` builds the
package alone. The run-time requirements above still apply.

## Documentation

The book in [`docs/`](docs/) is built with mdbook.
[`docs/src/prepare/`](docs/src/prepare/README.md) collects everything known about
LINE's API, wire protocol, E2EE, the Chrome gateway, webviews, gpui-ce, OKLCH
theming and the Linux platform stack. Every fact links to a source pinned to a
commit, and [`sources.md`](docs/src/prepare/sources.md) explains how to fetch
the reference code locally.

## Licence

[AGPL-3.0](LICENSE).
