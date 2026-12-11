# Desktop setup on NixOS

GNOME and KDE Plasma bring a keyring, portals, an input method and a tray. A Wayland compositor
on its own (Sway, Hyprland, niri and others) does not, and line4linux needs some of these
pieces. This page goes through them one by one for NixOS, then puts them
[together](#everything-together). On other distributions the same pieces exist under the same
names.

The page assumes you enable your compositor through its NixOS module (`programs.sway`,
`programs.hyprland` or `programs.niri`). Those modules already install
`xdg-desktop-portal-gtk`, turn on the GPU drivers and run XDG autostart entries. If you install
the compositor only through Home-Manager, you need the extra lines marked *Home-Manager-only
compositor* below. The facts behind this page, with sources, are in
[linux-platform.md §2.1](../prepare/linux-platform.md#21-wlroots-style-compositors-owners-target-hyprland--sway--niri-on-nixos),
[§3.9](../prepare/linux-platform.md#39-nixos-setup-notes-owners-machine) and
[gpui-ce.md §3.4](../prepare/gpui-ce.md#34-nixos-dev-shell).

## Keyring (required)

line4linux keeps your login, its encryption keys and the database key in a Secret Service
keyring. Without one, the daemon refuses to log in and shows
「鍵リング（Secret Service）が見つかりません」. GNOME Keyring is the tested choice, and it works
without GNOME:

```nix
services.gnome.gnome-keyring.enable = true;   # already on by default with programs.niri
```

This also unlocks the keyring when you log in, through PAM on the `login` service, which the text
console and greetd use. For it to unlock, the keyring's password must be your login password. A
keyring that PAM creates at your first login gets it automatically; if you made one earlier with
another password, change it with Seahorse (`pkgs.seahorse`). If your display manager has its own
PAM service and the keyring stays locked after login, enable the module there too, for example
`security.pam.services.sddm.enableGnomeKeyring = true;`.

With automatic login there is no password to unlock with. line4linux then shows
「鍵リングがロックされています」; press 「ロックを解除」 and type the keyring password into the
prompt that appears.

Alternatives: `services.oo7.enable = true;` (also unlocks through PAM), or KeePassXC with its
Secret Service integration turned on (no PAM unlock; KeePassXC must be running with its database
open). Run only one provider.

To check that one is running:

```sh
busctl --user status org.freedesktop.secrets
```

## Session environment

The daemon starts the window from notifications and the tray through systemd, and the keyring's
password prompt is started by D-Bus. Both only find your Wayland session if the compositor has
exported `WAYLAND_DISPLAY` to systemd and D-Bus at start-up:

| Compositor | What to do |
|---|---|
| Sway | Nothing with `programs.sway`: its `/etc/sway/config.d/nixos.conf` does it. Keep the line `include /etc/sway/config.d/*` (from the default config) in your own config. |
| Hyprland | Nothing: Hyprland does it itself. |
| niri | Nothing, as long as niri runs as a session (`niri-session`, or the niri entry of your display manager). |
| others | Run `dbus-update-activation-environment --systemd WAYLAND_DISPLAY XDG_CURRENT_DESKTOP` from the compositor's start-up commands. |

Check it in a terminal of your session:

```sh
systemctl --user show-environment | grep WAYLAND_DISPLAY
```

## Starting with the session

「ログイン時に起動」 starts the daemon with systemd's `graphical-session.target`. Sway, Hyprland and
niri reach that target only through their systemd integration:

- Sway: the same `config.d/nixos.conf` starts it.
- Hyprland: set `programs.hyprland.withUWSM = true;` and pick the UWSM entry for Hyprland in
  your display manager.
- niri: `niri-session` starts it.

Without it, the daemon still starts as soon as you open the window. The details are under
[Starting at login](settings.md#starting-at-login).

## Portals and the web browser

line4linux opens the file dialogs for 「ファイルを選択…」 and 「名前を付けて保存」, and reads whether
the system is in dark mode, through xdg-desktop-portal. The NixOS compositor modules set this up
with `xdg-desktop-portal-gtk` (niri: `xdg-desktop-portal-gnome` first, with Nautilus as the file
dialog).

*Home-Manager-only compositor:*

```nix
xdg.portal = {
  enable = true;
  extraPortals = [ pkgs.xdg-desktop-portal-gtk ];
  config.common.default = [ "gtk" ];
};
```

The gtk portal reports dark mode from a GNOME setting. To follow a dark system theme with
「テーマ」 → 「システムに合わせる」, set it once (or pick 「ダーク」 in line4linux instead):

```sh
gsettings set org.gnome.desktop.interface color-scheme prefer-dark
```

Links open in your default web browser. Set one for web links, here system-wide (Home-Manager:
`xdg.mimeApps.defaultApplications`):

```nix
xdg.mime.defaultApplications = {
  "text/html" = "firefox.desktop";
  "x-scheme-handler/http" = "firefox.desktop";
  "x-scheme-handler/https" = "firefox.desktop";
};
```

## Fonts

line4linux uses the system's **Noto Sans CJK JP** and bundles no font. It draws colour emoji
from fonts in the CBDT format, such as Noto Color Emoji; emoji fonts that only come in the newer
COLRv1 format are not drawn.

```nix
fonts.packages = with pkgs; [
  noto-fonts-cjk-sans      # Noto Sans CJK JP (required)
  noto-fonts-color-emoji   # Noto Color Emoji, CBDT
];
```

## Japanese input

line4linux takes input through the Wayland input-method protocol, so fcitx5 with its Wayland
frontend works without any `GTK_IM_MODULE` setting:

```nix
i18n.inputMethod = {
  enable = true;
  type = "fcitx5";
  fcitx5.waylandFrontend = true;           # do not export GTK_IM_MODULE / QT_IM_MODULE
  fcitx5.addons = [ pkgs.fcitx5-mozc ];
};
```

If fcitx5 is not running after login, start it from your compositor's start-up commands
(`fcitx5 -d`). line4linux leaves Ctrl+Space to the input method. Under X11, Japanese input has
[known issues](known-issues.md#japanese-input-under-x11).

## Bringing the window to the front

A click on a notification or the tray icon asks the compositor to focus the line4linux window.
Sway and Hyprland by default only mark the window as urgent; niri focuses it.

| Compositor | Setting | Home-Manager |
|---|---|---|
| Sway | `focus_on_window_activation focus` (or `smart`: only if the workspace is visible) | `wayland.windowManager.sway.extraConfig` |
| Hyprland | `misc { focus_on_activate = true }` | `wayland.windowManager.hyprland.settings.misc.focus_on_activate = true;` |
| niri | nothing to do | |

This needs the notification server to pass on its permission to focus a window: mako and swaync
do, dunst and Waybar's tray do not ([known issue](known-issues.md#no-focus-after-a-click-with-dunst-or-the-waybar-tray)).

## Notifications

Any notification server works. They differ in what they offer:

| Server | Opening the chat | 「既読にする」 | 「返信」 (inline reply) |
|---|---|---|---|
| mako | left click | no button; `makoctl invoke -n <id> mark-read` | no |
| swaync | click | button | yes, after setting `"notification-inline-replies": true` in its `config.json` |
| dunst | **middle** click (left click only closes) | in dunst's action menu, which runs `dmenu` | no |

mako or swaync is the better choice. Start the server with your session, for example through
Home-Manager (`services.mako.enable = true;` or `services.swaync.enable = true;`) or from the
compositor's start-up commands.

## Tray

The tray icon shows the unread count and has 「開く」, 「通知を一時停止」 and 「終了」. The compositor
does not draw a tray; your bar does. Waybar does with its `tray` module, which its shipped
configuration already lists:

```nix
programs.waybar.enable = true;   # runs Waybar with graphical-session.target
```

If you write your own Waybar configuration, add `"tray"` to one of its module lists. Sway's own
swaybar can also show tray icons (not yet tried with line4linux); with Waybar, remove the `bar`
block of the default Sway configuration so you do not get two bars. Without any tray,
line4linux works the same, but the only way to stop the daemon is
`systemctl --user stop io.github.haruki_nikaidou.Line4Linux.Daemon.{socket,service}`.

## Everything together

A complete NixOS configuration for Sway (swap `programs.sway` for `programs.hyprland`, with
`withUWSM = true`, or `programs.niri`):

```nix
{ pkgs, ... }:
{
  programs.sway.enable = true;

  # line4linux itself (see Installing)
  programs.line4linux.enable = true;

  # Keyring, unlocked at login
  services.gnome.gnome-keyring.enable = true;

  # Fonts
  fonts.packages = with pkgs; [ noto-fonts-cjk-sans noto-fonts-color-emoji ];

  # Japanese input
  i18n.inputMethod = {
    enable = true;
    type = "fcitx5";
    fcitx5.waylandFrontend = true;
    fcitx5.addons = [ pkgs.fcitx5-mozc ];
  };

  # Bar with a tray
  programs.waybar.enable = true;

  # Web browser for links
  xdg.mime.defaultApplications = {
    "text/html" = "firefox.desktop";
    "x-scheme-handler/http" = "firefox.desktop";
    "x-scheme-handler/https" = "firefox.desktop";
  };
}
```

And in the Sway configuration, next to `include /etc/sway/config.d/*`:

```text
focus_on_window_activation focus
exec mako
```

Add `pkgs.mako` to `environment.systemPackages` (or use Home-Manager's `services.mako`) for the
`exec mako` line.
