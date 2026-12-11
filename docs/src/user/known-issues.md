# Known issues

These are limits of the desktop stack line4linux runs on, not of your setup. Each one links to
the research behind it.

## Japanese input under X11

X11 is supported on a best-effort basis. Japanese input there goes through XIM, which has two
bugs in the GUI toolkit (gpui-ce 0.3.0) that line4linux uses:

- **The input method stops working for the whole session.** At start-up the window can talk to
  fcitx5 or IBus before the connection is ready; the input method then drops it and never
  reconnects. This was reported to happen in 4 of 5 launches. Restart line4linux to try again.
- **Text being composed is shown doubled**, for example 「にほんにほんご」 while you type
  「にほんご」. The text you commit is correct.

Neither is fixed upstream. Use a Wayland session, where input goes through the Wayland
input-method protocol instead ([Japanese input](desktop-setup.md#japanese-input)). Details:
[gpui-ce.md §4.1](../prepare/gpui-ce.md#41-ime-fcitx5--ibus).

## Conversion segments are not highlighted

On Wayland the whole text being composed is underlined the same way, so you cannot see which
segment the input method is converting. The candidate window shows it.
([gpui-ce.md §4.1](../prepare/gpui-ce.md#41-ime-fcitx5--ibus))

## No unread badge on Sway, Hyprland or niri

line4linux announces the unread count as a launcher badge (`com.canonical.Unity.LauncherEntry`),
which KDE Plasma's task manager and Ubuntu's dock show. No bar or notification server for
wlroots-style compositors that we checked shows it, so the badge is invisible there. Use the tray
icon, which carries the same count.
([linux-platform.md §7.5](../prepare/linux-platform.md#75-unread-badge-comcanonicalunitylauncherentry))

## No focus after a click with dunst or the Waybar tray

To bring a running window to the front on Wayland, the compositor needs a token from the program
you clicked. mako and swaync pass one on; **dunst** and **Waybar's tray** do not. A click there
still switches line4linux to the chat, but the compositor may only mark the window as urgent
instead of focusing it. A window that line4linux newly opens is usually focused anyway. With
dunst, also note that the left click only closes a notification: the middle click opens the chat.
Use mako or swaync if this matters to you.
([linux-platform.md §2.1](../prepare/linux-platform.md#21-wlroots-style-compositors-owners-target-hyprland--sway--niri-on-nixos),
[§7.7](../prepare/linux-platform.md#77-checked-against-mako-dunst-and-swaync-2026-12-09))

## Inline replies only with swaync

Of the notification servers for wlroots-style compositors, only swaync supports inline replies,
and only after `"notification-inline-replies": true` in its `config.json`. With mako and dunst,
reply in the window.

## COLRv1 emoji fonts are not drawn

The GUI toolkit draws colour emoji from CBDT bitmap fonts but not from COLRv1 fonts. Install Noto
Color Emoji as packaged by your distribution ([Fonts](desktop-setup.md#fonts)).
([gpui-ce.md §4.2](../prepare/gpui-ce.md#42-fonts-and-cjk-fallback))

## Not supported yet

OpenChat, calls, LIFF apps and other in-app web pages, VOOM, Notes and Albums are not supported.
Messages of a type line4linux cannot show say 「LINEアプリで確認してください」.
