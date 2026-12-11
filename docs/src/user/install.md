# Installing

There are no release binaries; everything builds from source. On NixOS or with Home-Manager the
flake does that for you.

## NixOS

Add the flake input and the NixOS module:

```nix
# flake.nix
inputs.line4linux.url = "github:haruki-nikaidou/line4linux";

# in nixosSystem { modules = [ … ]; }
line4linux.nixosModules.default
{ programs.line4linux.enable = true; }
```

Run `nixos-rebuild switch`, then log out and back in so your user's systemd starts the daemon
socket. The module installs `line-daemon`, `line-gui`, the desktop entry, the icon and the systemd
user units, and enables the daemon socket for every user, so the first start of the window starts
the daemon. `programs.line4linux.package` replaces the package.

`nix build github:haruki-nikaidou/line4linux` builds the package alone.

## Home-Manager

The Home-Manager module has the same options and does the same for one user:

```nix
# in homeManagerConfiguration { modules = [ … ]; } or home-manager.users.<name>
imports = [ inputs.line4linux.homeManagerModules.default ];
programs.line4linux.enable = true;
```

Enable one of the two modules, not both.

## Other distributions

Install the build dependencies listed in [Building from source](building.md#without-nix), then,
from a checkout:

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
yourself before the window: the window waits for the daemon and connects when it appears.

## What the desktop must provide

| | Needed for | Without it |
|---|---|---|
| A **Secret Service provider** (GNOME Keyring, oo7-daemon, KeePassXC) | storing the login and the database key | **required**: the daemon refuses to log in and shows 「鍵リング（Secret Service）が見つかりません」 |
| The **Noto Sans CJK JP** font | Japanese text with Japanese glyph shapes | the window shows 「Noto Sans CJK JP が見つかりません」, and kanji may be drawn in Chinese shapes or not at all |
| A colour emoji font in CBDT format (Noto Color Emoji) | emoji in messages | emoji are drawn without colour or not at all |
| An **input method** with a Wayland frontend (fcitx5 or IBus) | typing Japanese | only direct keyboard input |
| An **xdg-desktop-portal** with a FileChooser and a Settings backend | 「ファイルを選択…」, 「名前を付けて保存」, following the system's dark mode | attaching works only by drag and drop or paste, saving fails, and 「テーマ」 → 「システムに合わせる」 stays light |
| A **default web browser** | opening links | links do not open |
| A **notification server** (mako, swaync, dunst, …) | notifications | none, messages still arrive |
| A **tray host** (for example Waybar's `tray` module) | the tray icon and its unread count | no tray icon; the daemon keeps running |
| systemd integration of the compositor (`graphical-session.target`) | 「ログイン時に起動」 | the daemon starts when you open the window |

GNOME and KDE Plasma provide most of this out of the box. A bare Wayland compositor such as Sway,
Hyprland or niri does not: [Desktop setup on NixOS](desktop-setup.md) shows the configuration for
each item.

## Updating

After an update, restart the daemon so it runs the same version as the window; otherwise the
window shows 「デーモンのバージョンが一致しません」:

```sh
systemctl --user restart io.github.haruki_nikaidou.Line4Linux.Daemon.service
```

## Uninstalling

Remove the module (or the installed files), then delete your data if you want: the locations are
listed under [Where data lives](settings.md#where-data-lives). The keyring items are labelled
line4linux; delete them with your keyring's manager (for example Seahorse).
