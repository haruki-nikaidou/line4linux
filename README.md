<img src="app/line-gui/assets/io.github.haruki_nikaidou.Line4Linux.svg" alt="line4linux logo" width="96">

# line4linux-rs

An unofficial [LINE](https://line.me/) messenger client for Linux, written in Rust. A background
daemon keeps your session, notifications and tray icon running, and a Wayland-first window with a
Japanese UI shows your chats. Messages are end-to-end encrypted with Letter Sealing, credentials
live in the Secret Service keyring and the local database is encrypted. Pre-alpha.

> [!WARNING]
> This project is **not affiliated with or endorsed by LY Corporation**. Using an unofficial
> client breaks the LY Corporation Terms of Use and can get an account suspended. **Use it at your
> own risk**, ideally with a test account
> ([details](docs/src/user/risks.md)).

## Install with Nix

Add the flake input:

```nix
# flake.nix
inputs.line4linux.url = "github:haruki-nikaidou/line4linux";
```

Then enable the Home-Manager module (in `homeManagerConfiguration { modules = [ … ]; }` or
`home-manager.users.<name>`):

```nix
imports = [ inputs.line4linux.homeManagerModules.default ];
programs.line4linux.enable = true;
```

Switch to the new configuration, log out and back in, and open line4linux from your launcher.
You also need a Secret Service keyring and the Noto Sans CJK JP font:
[Desktop setup on NixOS](docs/src/user/desktop-setup.md). The NixOS module
(`nixosModules.default`) and other distributions are covered in
[Installing](docs/src/user/install.md).

## Documentation

Everything else (first login, usage, troubleshooting, known issues, building, architecture and
research) is in the mdbook under [`docs/`](docs/src/SUMMARY.md). Start with
[`docs/src/user/README.md`](docs/src/user/README.md), or run `mdbook serve docs --open`.
