# Building from source

## With Nix

The flake's dev shell has everything: the Rust toolchain, pkg-config, OpenSSL, gpui-ce's
Wayland/X11/Vulkan/font libraries, `sqlx-cli` and `mdbook`. With direnv, `direnv allow` loads it
whenever you enter the checkout.

```sh
nix develop
cargo build --workspace
scripts/check.sh                       # fmt, clippy, tests, sqlx data, docs
cargo run -p line-daemon -- --demo     # demo backend with synthetic data
cargo run -p line-gui                  # in a second terminal
mdbook serve docs --open               # this book
```

## The demo backend

`line-daemon --demo` serves synthetic chats and never connects to LINE, the keyring or a
database. `line-daemon --help` lists its `--demo-scenario` starting points (logged out, locked
keyring, …). It uses the same socket as the real daemon, so stop the installed one first:

```sh
systemctl --user stop io.github.haruki_nikaidou.Line4Linux.Daemon.{socket,service}
```

The demo also applies 「ログイン時に起動」 like the real daemon.

## Without Nix

You need:

- Rust 1.100 (pinned in `rust-toolchain.toml`).
- A C compiler, `cmake`, `pkg-config` and the OpenSSL headers (for native-tls, aws-lc-rs and
  SQLCipher).
- gpui-ce's Wayland, X11, Vulkan/EGL, xkbcommon and fontconfig libraries. On Debian or Ubuntu:
  `build-essential pkg-config libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libx11-dev
  libxcb-shape0-dev libxcb-xfixes0-dev libxcb-randr0-dev libxcb-xinput-dev libegl1-mesa-dev
  libgles2-mesa-dev libglib2.0-dev libfontconfig-dev`. The full list, and which libraries are
  loaded only at run time, is in [gpui-ce.md §3.3](../prepare/gpui-ce.md#33-required-system-libraries)
  and [linux-platform.md §8](../prepare/linux-platform.md#8-networking-and-crypto-build-dependencies).
- `SQLX_OFFLINE=true` in the environment (the dev shell sets it): the build checks the SQL
  queries against the committed `.sqlx/` instead of a database.

Then install it as described under [Other distributions](install.md#other-distributions).

Contributors: read [`AGENTS.md`](https://github.com/haruki-nikaidou/line4linux/blob/main/AGENTS.md)
for the project's rules, and the [architecture](../architecture/README.md) chapter for the
design.
