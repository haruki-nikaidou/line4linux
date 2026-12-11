# Linux platform stack (keyring, SQLite, daemon, IPC, desktop integration, build deps)

This page covers the Linux-side plumbing line4linux-rs needs around the LINE protocol:
where credentials live (Secret Service), how messages are stored (SQLite through sqlx 0.9),
how `line-daemon` runs (systemd user service plus socket activation), how `line-gui` talks to
it (IPC), how we show notifications, the tray icon and unread badges, and which build
dependencies reqwest, native-tls and aws-lc-rs pull in on NixOS. Each section ends with a
concrete recommendation. Sections 11–12 map the findings onto our crates and list the
owner decisions (resolved and still open).

> **Owner decisions (2026-12-03, resolved):**
> 1. **App ID** is `io.github.haruki_nikaidou.Line4Linux`. It is used for the unit names,
>    the runtime socket directory, keyring attributes and labels, the `.desktop` file, the
>    LauncherEntry `application://` URI and the notification `desktop-entry` hint.
> 2. **Database encryption**: SQLCipher from day one, with a raw 256-bit key stored in the
>    Secret Service (§4.8 is the plan of record).
> 3. **Daemon↔GUI IPC**: Unix domain socket + `LengthDelimitedCodec` + postcard (§6.2).
> 4. **Default device type**: `DESKTOPWIN` on the Native Thrift surface only (see
>    [line-api.md](line-api.md)); the Chrome gateway surface is not a target.
> 5. **Target desktop**: a wlroots-style Wayland compositor (Hyprland, Sway or niri) on
>    NixOS, without GNOME or KDE. Wayland is primary; X11 is best-effort (§2.1).
> 6. **Login**: QR + PIN only in the MVP; no password is ever stored (§3.5).
> 7. **MVP scope** excludes OpenChat (Square), calls, LIFF and VOOM.

Related pages: [prior-art.md](prior-art.md), [line-api.md](line-api.md),
[line-protocol.md](line-protocol.md), [chrome-gateway.md](chrome-gateway.md),
[e2ee.md](e2ee.md), [gpui-ce.md](gpui-ce.md), [ui-oklch.md](ui-oklch.md),
[webview.md](webview.md), [sources.md](sources.md).

> **Status / confidence (observed 2026-12-03).** I checked crate versions and feature names
> against the crates.io API on 2026-12-03 and against the crate sources (the local cargo
> registry or shallow clones pinned to the SHAs listed under [Sources](#14-sources)). I
> checked the desktop protocol details (Secret Service, Desktop Notifications, portals,
> systemd) against the current upstream specs and sources. Confidence is high for crate
> APIs and feature flags, which I read from source, and medium for desktop-environment
> behaviour (GNOME and KDE change every six months). I have not tested anything on a real
> desktop. Statements I inferred are marked **[INFERENCE]**; statements I could not confirm
> are marked **[UNVERIFIED]**.

---

## 1. Version matrix (verified 2026-12-03)

| Crate | Latest on crates.io | Our workspace pin | Notes |
|---|---|---|---|
| `sqlx` | 0.9.1 (2026-11-18), MSRV 1.94 | `0.9` | `sqlite` feature = bundled + extras (§4.1). |
| `libsqlite3-sys` | 0.40.0, bundles **SQLite 3.54.1** | (transitive) | sqlx-sqlite 0.9.1 accepts `>=0.30.1, <0.41.0`. |
| `reqwest` | 0.13.5 (2026-09-08) | `0.13`, `default-features=false` | Our feature set **drops HTTP/2** (§8.1). |
| `native-tls` | 0.2.18 | `0.2` | Uses OpenSSL on Linux. |
| `aws-lc-rs` / `aws-lc-sys` | 1.19.0 / 0.47.0 | `1` | Non-FIPS build needs only a C compiler (§8.3). |
| `tokio` | 1.54.1 | `1.54` (`full`) | — |
| `dirs` | **7.0.0** (2026-09-05) | `7` | Exists. On Linux the API is the same as v6 (§9.1). |
| `oo7` | 0.7.3 (2026-11-21), MSRV 1.95, MIT | — (missing) | **Recommended** Secret Service client (§3.4). |
| `secret-service` | 6.0.0 (2026-11-22), async, zbus 6 | — | Alternative. |
| `keyring` | 4.2.0; `keyring-core` 1.1.0 | — | v4 = thin wrapper over `keyring-core` plus store crates; synchronous API. |
| `zbus` | 6.6.0 (2026-11-30) | — (missing) | 6.0 removed the blocking API and made Tokio integration seamless (§6). |
| `ksni` | 0.3.8 (2026-11-26) | `0.3` | Still on **zbus 5** (two zbus majors in the tree). |
| `notify-rust` | 4.19.0 (zbus 6) | — | No `ActivationToken` or inline-reply support (§7.4). |
| `ashpd` | 0.14.3 (zbus 6) | — | Portals (Flatpak only). |
| `sd-notify` | 0.5.0 | — (missing) | `notify()`, `listen_fds()`, watchdog. |
| `tracing-journald` | 0.3.2 | — (missing) | Native journald layer. |
| `postcard` | 1.2.0 (2.0.0-rc.2 exists) | — | IPC encoding candidate. |
| `bincode` | 3.0.0 = **`compile_error!` tombstone** | — | Do not use (§6.1). |
| `zlink` (Varlink) | 0.9.1 | — | Alternative IPC (§6.1). |
| `gpui-ce` | 0.3.0 | `0.3.0` | Has `Window::activate_with_token` in the 0.3.0 release too (§7.6). |

Sources: the crates.io API (`/api/v1/crates/<name>`, queried 2026-12-03), plus the
per-section citations below. `bincode` 3.0.0's whole `lib.rs` is
`compile_error!("https://xkcd.com/2347/");`
([docs.rs source](https://docs.rs/crate/bincode/3.0.0/source/src/lib.rs)).

---

## 2. Big picture

```
        login session (systemd --user, D-Bus session bus, Wayland/X11)
 ┌──────────────────────────────────────────────────────────────────────┐
 │  io.github.haruki_nikaidou.Line4Linux.Daemon.socket                  │
 │    ($XDG_RUNTIME_DIR/io.github.haruki_nikaidou.Line4Linux/daemon.sock)│
 │            │ socket activation (first connect starts the daemon)      │
 │            ▼                                                         │
 │  ┌──────────────── line-daemon (Type=notify) ─────────────────┐      │
 │  │ tokio runtime                                              │      │
 │  │  ├─ LINE sync loop (line-api / line-protocol, reqwest)     │      │
 │  │  ├─ storage: sqlx SqlitePool ─► $XDG_DATA_HOME/line4linux/  │      │
 │  │  ├─ secrets: oo7 ─► org.freedesktop.secrets (Secret Svc)   │      │
 │  │  ├─ notifications: zbus ─► org.freedesktop.Notifications   │      │
 │  │  ├─ badge: zbus signal com.canonical.Unity.LauncherEntry   │      │
 │  │  ├─ tray: ksni ─► org.kde.StatusNotifierWatcher            │      │
 │  │  └─ IPC server (UDS, length-delimited postcard frames)     │      │
 │  └────────────────────────────▲───────────────────────────────┘      │
 │                               │ UDS (SO_PEERCRED uid check)          │
 │  ┌────────────── line-gui (gpui-ce) ───────────────┐                 │
 │  │ renders state; never talks to LINE or the DB    │                 │
 │  └─────────────────────────────────────────────────┘                 │
 └──────────────────────────────────────────────────────────────────────┘
```

Design rule (proposal): **the daemon is the only process that holds LINE credentials,
talks to LINE, and opens the database.** The GUI is a thin client. With this rule,
notifications keep working while no window is open, and secrets stay in a single process.

### 2.1 wlroots-style compositors (owner's target: Hyprland / Sway / niri on NixOS)

GNOME and KDE details elsewhere on this page remain as compatibility notes. On the owner's
desktop the relevant behaviour is the following (sources read 2026-12-03).

**Tray (StatusNotifierItem host).** None of the three compositors draws a tray itself; the
host is the bar. Sway's own `swaybar` is one when sway is built with its `tray` feature
([meson_options.txt L7](https://github.com/swaywm/sway/blob/90ee352e5dc486269a4c60058ee3a562f7ecb01b/meson_options.txt#L7)),
which nixpkgs enables whenever systemd is available
([sway-unwrapped package.nix L32-L34, L122](https://github.com/NixOS/nixpkgs/blob/c0b91c9fc33f122500cca0cef9e7a795cfe3c5b0/pkgs/by-name/sw/sway-unwrapped/package.nix#L32-L122);
checked 2026-12-11, not yet tried with line4linux). Waybar's `tray` module runs its own `org.kde.StatusNotifierWatcher` and
registers `/StatusNotifierHost`
([watcher.cpp L17-L71](https://github.com/Alexays/Waybar/blob/d1144f04c8663eb00443276a2de284f2bb3877d3/src/modules/sni/watcher.cpp#L17-L71)).
It styles `.needs-attention` items, so ksni's `Status::NeedsAttention` is visible
([waybar-tray(5) L93-L98](https://github.com/Alexays/Waybar/blob/d1144f04c8663eb00443276a2de284f2bb3877d3/man/waybar-tray.5.scd#L93-L98)).
The module is still marked beta (same man page, L9). Waybar's shipped config lists `tray` in
`modules-right`
([config.jsonc L18-L35](https://github.com/Alexays/Waybar/blob/d1144f04c8663eb00443276a2de284f2bb3877d3/resources/config.jsonc#L18-L35)),
and NixOS `programs.waybar.enable = true` runs Waybar as a user service wanted by
`graphical-session.target`
([waybar.nix L19-L34](https://github.com/NixOS/nixpkgs/blob/c0b91c9fc33f122500cca0cef9e7a795cfe3c5b0/nixos/modules/programs/wayland/waybar.nix#L19-L34),
checked 2026-12-11). Other SNI hosts (ironbar, eww, AGS,
quickshell, …) exist **[UNVERIFIED: not checked]**. With no bar or no `tray` module there
is no watcher. Spawn ksni with `assume_sni_available(true)` and treat "no tray" as normal
(§7.4).

**Notification daemons** (none of them is the compositor; the user picks one):

| | mako @ `d87aa6f` | dunst @ `ceab81e` | swaync @ `25044b7` |
|---|---|---|---|
| `actions` capability | yes if `actions=1` (default `true`) ([xdg.c L46-L51](https://github.com/emersion/mako/blob/d87aa6fe266f76248784eb024db9ae8584ea4a86/dbus/xdg.c#L46-L51), [config.c L110](https://github.com/emersion/mako/blob/d87aa6fe266f76248784eb024db9ae8584ea4a86/config.c#L110)) | yes ([dbus.c L701-L714](https://github.com/dunst-project/dunst/blob/ceab81e69be1201bc2e5ea20d494cd5287974f9d/src/dbus.c#L701-L714)) | yes ([notiDaemon.vala L146-L156](https://github.com/ErikReider/SwayNotificationCenter/blob/25044b7ba9880df4e443385516a7aabe8868e953/src/notiDaemon/notiDaemon.vala#L146-L156)) |
| Default click | left button invokes `default` ([config.c L132-L135](https://github.com/emersion/mako/blob/d87aa6fe266f76248784eb024db9ae8584ea4a86/config.c#L132-L135)) | left = `close_current`; **middle** = `do_action` ([dunstrc L334-L335](https://github.com/dunst-project/dunst/blob/ceab81e69be1201bc2e5ea20d494cd5287974f9d/dunstrc#L334-L335)) | click invokes `default` |
| `ActivationToken` signal | yes on pointer click, from an xdg-activation token for its surface ([notification.c L370-L373](https://github.com/emersion/mako/blob/d87aa6fe266f76248784eb024db9ae8584ea4a86/notification.c#L370-L373), [xdg.c L492-L508](https://github.com/emersion/mako/blob/d87aa6fe266f76248784eb024db9ae8584ea4a86/dbus/xdg.c#L492-L508)); **not** for `makoctl invoke` ([mako.c L109](https://github.com/emersion/mako/blob/d87aa6fe266f76248784eb024db9ae8584ea4a86/dbus/mako.c#L109)) | **no** (no occurrence in `src/`) | yes, before `ActionInvoked` ([notification.vala L470-L477](https://github.com/ErikReider/SwayNotificationCenter/blob/25044b7ba9880df4e443385516a7aabe8868e953/src/notification/notification.vala#L470-L477)) |
| Inline reply | no | no | **yes**: `inline-reply` capability, action key `inline-reply`, hint `x-kde-reply-placeholder-text`, signal `NotificationReplied(u, s)`, i.e. the KDE convention ([notiModel.vala L354-L358, L402-L407](https://github.com/ErikReider/SwayNotificationCenter/blob/25044b7ba9880df4e443385516a7aabe8868e953/src/notiModel/notiModel.vala#L354-L407), [notification.vala L249-L257](https://github.com/ErikReider/SwayNotificationCenter/blob/25044b7ba9880df4e443385516a7aabe8868e953/src/notification/notification.vala#L249-L257)) |
| `persistence` | no | no | yes |

The capability-driven plan in §7.1 covers all three without special cases.

**xdg-activation-v1 (raising the GUI).** All three compositors implement it, but their
**defaults usually only mark the window urgent**:

| Compositor | Token validity | Default on a valid activate | Setting that makes it focus |
|---|---|---|---|
| Sway @ `90ee352` | token from a client with a focused surface may activate; otherwise urgent-only ([xdg_activation_v1.c L40-L52](https://github.com/swaywm/sway/blob/90ee352e5dc486269a4c60058ee3a562f7ecb01b/sway/xdg_activation_v1.c#L40-L52)) | `focus_on_window_activation urgent`, i.e. **urgent only** ([sway.5.scd L736-L741](https://github.com/swaywm/sway/blob/90ee352e5dc486269a4c60058ee3a562f7ecb01b/sway/sway.5.scd#L736-L741), [view.c L476-L506](https://github.com/swaywm/sway/blob/90ee352e5dc486269a4c60058ee3a562f7ecb01b/sway/tree/view.c#L476-L506)) | `focus_on_window_activation focus` (or `smart`: focus if the workspace is visible) |
| Hyprland @ `289e195` | needs a valid seat serial, else urgent-only ([XDGActivation.cpp L59-L69, L109-L112](https://github.com/hyprwm/Hyprland/blob/289e195da8428929037bb4de75e394ff3b2d7a4e/src/protocols/XDGActivation.cpp#L59-L112)) | `misc:focus_on_activate = false`, i.e. **urgent only** ([ConfigValues.cpp L597](https://github.com/hyprwm/Hyprland/blob/289e195da8428929037bb4de75e394ff3b2d7a4e/src/config/values/ConfigValues.cpp#L597), [Window.cpp L814-L834](https://github.com/hyprwm/Hyprland/blob/289e195da8428929037bb4de75e394ff3b2d7a4e/src/desktop/view/window/Window.cpp#L814-L834)) | `misc:focus_on_activate = true`, or the `focus_on_activate` window rule |
| niri @ `0e0d706` | serial must be no older than the last keyboard/pointer enter; no serial = urgent-only; tokens expire after 10 s ([handlers/mod.rs L748-L792, L800-L823](https://github.com/YaLTeR/niri/blob/0e0d706c3bb7efec978ae4d16190a1c85755dbea/src/handlers/mod.rs#L748-L823)) | **focus** | already focuses; per-window `on-xdg-activate` rule ([Window Rules doc](https://github.com/YaLTeR/niri/blob/0e0d706c3bb7efec978ae4d16190a1c85755dbea/docs/wiki/Configuration:-Window-Rules.md)) |

Consequences:
- Forward the notification daemon's token (mako and swaync send one) unchanged and
  quickly (niri: 10 s). Never mint our own token in the GUI for this path; it has no valid
  serial, so it only marks the window urgent.
- With dunst there is no token. The GUI can only become urgent or start a new window. A
  newly mapped window normally gets focus anyway **[INFERENCE]**.
- Document the Sway/Hyprland settings in user docs; we cannot override them.

**Unread badge.** No wlroots bar or notification daemon we checked consumes
`com.canonical.Unity.LauncherEntry` (no occurrence in Waybar, mako or swaync sources at the
SHAs above). Treat the badge as **invisible on the owner's desktop**. Show unread state
through the tray icon (`NeedsAttention` plus a count in the tooltip/title) and keep the
LauncherEntry signal only as a cheap extra (§7.5). Docks such as nwg-dock may support it
**[UNVERIFIED]**.

**Session/systemd integration.** `graphical-session.target` is only reached when the
compositor is started through systemd:
- niri's own `niri.service` `BindsTo=graphical-session.target`
  ([niri.service L1-L6](https://github.com/YaLTeR/niri/blob/0e0d706c3bb7efec978ae4d16190a1c85755dbea/resources/niri.service#L1-L6)).
- NixOS `programs.sway` ships `/etc/sway/config.d/nixos.conf`, which imports
  `WAYLAND_DISPLAY`/`DISPLAY` and starts `sway-session.target` (bound to
  `graphical-session.target`). It only takes effect if the user's sway config includes
  `config.d` ([sway.nix L159-L179](https://github.com/NixOS/nixpkgs/blob/c0b91c9fc33f122500cca0cef9e7a795cfe3c5b0/nixos/modules/programs/wayland/sway.nix#L159-L179)).
- NixOS `programs.hyprland.withUWSM = true` starts `graphical-session.target` via UWSM
  ([hyprland.nix L55-L60](https://github.com/NixOS/nixpkgs/blob/c0b91c9fc33f122500cca0cef9e7a795cfe3c5b0/nixos/modules/programs/wayland/hyprland.nix#L55-L60)).
  Without UWSM, Hyprland itself runs `systemctl --user start hyprland-session.target` when
  systemd did not start it (no `MANAGERPID`, no `HYPRLAND_NO_SD_TARGET`)
  ([Compositor.cpp L817-L836](https://github.com/hyprwm/Hyprland/blob/289e195da8428929037bb4de75e394ff3b2d7a4e/src/Compositor.cpp#L817-L836)),
  and that target `BindsTo=graphical-session.target`
  ([hyprland-session.target L1-L6](https://github.com/hyprwm/Hyprland/blob/289e195da8428929037bb4de75e394ff3b2d7a4e/systemd/hyprland-session.target#L1-L6)).
  The package installs the target under `lib/systemd/user`, and the NixOS module does not add
  the package to `systemd.packages`, so whether the user manager finds it on NixOS is
  **[UNVERIFIED]** (checked 2026-12-11; this replaces the earlier inference that Hyprland never
  reaches the target without UWSM).

**Session environment.** A process that systemd starts (a socket-activated daemon, the GUI the
daemon launches through `systemd-run`, a D-Bus-activated keyring prompter) only sees
`WAYLAND_DISPLAY` once the compositor has imported it into the systemd and D-Bus activation
environments. Checked 2026-12-11:
- Sway: only through the NixOS `config.d/nixos.conf` above
  (`dbus-update-activation-environment --systemd DISPLAY WAYLAND_DISPLAY SWAYSOCK XDG_CURRENT_DESKTOP`,
  [sway.nix L159-L171](https://github.com/NixOS/nixpkgs/blob/c0b91c9fc33f122500cca0cef9e7a795cfe3c5b0/nixos/modules/programs/wayland/sway.nix#L159-L171)).
- Hyprland imports `WAYLAND_DISPLAY`, `XDG_CURRENT_DESKTOP` and others itself at start-up, unless
  `HYPRLAND_NO_SD_VARS` is set
  ([Compositor.cpp L190-L196, L817-L829](https://github.com/hyprwm/Hyprland/blob/289e195da8428929037bb4de75e394ff3b2d7a4e/src/Compositor.cpp#L190-L829)).
- niri started as a session (`niri --session`, which `niri-session` and `niri.service` use)
  imports `WAYLAND_DISPLAY`, `DISPLAY`, `XDG_CURRENT_DESKTOP` and `XDG_SESSION_TYPE`
  ([main.rs L224-L226, L285-L334](https://github.com/YaLTeR/niri/blob/0e0d706c3bb7efec978ae4d16190a1c85755dbea/src/main.rs#L224-L334));
  `niri-session` first imports the whole login environment
  ([niri-session L49-L62](https://github.com/YaLTeR/niri/blob/0e0d706c3bb7efec978ae4d16190a1c85755dbea/resources/niri-session#L49-L62)).

**NixOS compositor modules** (nixpkgs @ `c0b91c9`, read 2026-12-11). `programs.sway`,
`programs.hyprland` and `programs.niri` all import `wayland-session.nix`, which adds
`xdg-desktop-portal-gtk`, enables `services.graphical-desktop` (and with it
`hardware.graphics.enable` by default) and runs XDG autostart entries in window-manager sessions
([wayland-session.nix L20-L29](https://github.com/NixOS/nixpkgs/blob/c0b91c9fc33f122500cca0cef9e7a795cfe3c5b0/nixos/modules/programs/wayland/wayland-session.nix#L20-L29),
[graphical-desktop.nix L50](https://github.com/NixOS/nixpkgs/blob/c0b91c9fc33f122500cca0cef9e7a795cfe3c5b0/nixos/modules/services/misc/graphical-desktop.nix#L50)).
Portal routing per compositor: Sway uses `gtk` for every interface except ScreenCast and
Screenshot (`wlr`)
([sway.nix L187-L197](https://github.com/NixOS/nixpkgs/blob/c0b91c9fc33f122500cca0cef9e7a795cfe3c5b0/nixos/modules/programs/wayland/sway.nix#L187-L197));
Hyprland adds its own portal and its `hyprland-portals.conf` (`default=hyprland;gtk`)
([hyprland.nix L94-L98](https://github.com/NixOS/nixpkgs/blob/c0b91c9fc33f122500cca0cef9e7a795cfe3c5b0/nixos/modules/programs/wayland/hyprland.nix#L94-L98),
[hyprland-portals.conf](https://github.com/hyprwm/Hyprland/blob/289e195da8428929037bb4de75e394ff3b2d7a4e/assets/hyprland-portals.conf#L1-L2));
niri routes to `gnome` then `gtk`, with Nautilus serving the FileChooser by default, and also
turns on gnome-keyring by default
([niri.nix L44-L80](https://github.com/NixOS/nixpkgs/blob/c0b91c9fc33f122500cca0cef9e7a795cfe3c5b0/nixos/modules/programs/wayland/niri.nix#L44-L80)).
A compositor installed only through Home-Manager gets none of this.

**Secret Service without a DE (NixOS, nixpkgs @ `c0b91c9`):**

| Provider | NixOS setup | Unlock at login | Prompts on wlroots |
|---|---|---|---|
| gnome-keyring | `services.gnome.gnome-keyring.enable = true;` works without GNOME. It adds gnome-keyring + `gcr_3` D-Bus services, the portal, `security.pam.services.login.enableGnomeKeyring = true` and a `cap_ipc_lock` wrapper ([gnome-keyring.nix L28-L45](https://github.com/NixOS/nixpkgs/blob/c0b91c9fc33f122500cca0cef9e7a795cfe3c5b0/nixos/modules/services/desktops/gnome/gnome-keyring.nix#L28-L45)) | `pam_gnome_keyring` on `login`. If keyring and login passwords differ it "will prompt separately after login" ([pam.nix L676-L685](https://github.com/NixOS/nixpkgs/blob/c0b91c9fc33f122500cca0cef9e7a795cfe3c5b0/nixos/modules/security/pam.nix#L676-L685)) | gcr's system prompter (GTK) works on Wayland **[INFERENCE]**. Needs `WAYLAND_DISPLAY` in the D-Bus activation environment ([NixOS wiki](https://wiki.nixos.org/wiki/Secret_Service)) |
| oo7-daemon | packaged: `oo7` 0.7.3 (CLI) and `oo7-server` (daemon + `oo7-daemon.service`). `services.oo7.enable = true;` installs both, enables the user unit (`wantedBy default.target`), `pam.services.login.oo7.enable`, a `cap_ipc_lock` wrapper and `oo7-portal` ([oo7.nix L17-L37](https://github.com/NixOS/nixpkgs/blob/c0b91c9fc33f122500cca0cef9e7a795cfe3c5b0/nixos/modules/services/desktops/oo7.nix#L17-L37), [oo7-server](https://github.com/NixOS/nixpkgs/blob/c0b91c9fc33f122500cca0cef9e7a795cfe3c5b0/pkgs/by-name/oo/oo7-server/package.nix)) | `pam_oo7` unlocks the default keyring; otherwise "oo7 will prompt separately after login" ([pam.nix L687-L692](https://github.com/NixOS/nixpkgs/blob/c0b91c9fc33f122500cca0cef9e7a795cfe3c5b0/nixos/modules/security/pam.nix#L687-L692)) | For graphical callers it uses the GNOME prompter interface (`org.gnome.keyring.SystemPrompter`, i.e. gcr); otherwise a CLI prompter ([service/mod.rs L454-L475](https://github.com/linux-credentials/oo7/blob/ec19fbb4b31c6432b4c3a604258b7b8a6fa36eb1/server/src/service/mod.rs#L454-L475)). Our daemon is a systemd user service, not in a logind session. On oo7 main the session type then falls back to the user manager's exported `WAYLAND_DISPLAY` ([session.rs L52-L116](https://github.com/linux-credentials/oo7/blob/ec19fbb4b31c6432b4c3a604258b7b8a6fa36eb1/server/src/session.rs#L52-L116)), so the compositor **must** import it. The NixOS module does not add gcr's D-Bus service, so add `services.dbus.packages = [ pkgs.gcr ];` **[INFERENCE]**. Whether 0.7.3 already has the fallback is **[UNVERIFIED]** |
| KeePassXC | `programs.keepassxc` (Home-Manager) with `FdoSecrets.Enabled = true`, plus a database group exposed to Secret Service ([NixOS wiki](https://wiki.nixos.org/wiki/Secret_Service)). Conflicts with any other provider owning `org.freedesktop.secrets` | **no PAM unlock**: the database has its own password | KeePassXC must be running and its DB unlocked. Behaviour on `Unlock()` (own unlock dialog) is **[UNVERIFIED]** |

Display managers: NixOS `greetd` now substacks the `login` PAM service for
auth/account/password/session
([greetd.nix L79-L110](https://github.com/NixOS/nixpkgs/blob/c0b91c9fc33f122500cca0cef9e7a795cfe3c5b0/nixos/modules/services/display-managers/greetd.nix#L79-L110)),
so `login`-level keyring PAM options also apply to greetd logins
([nixpkgs#357201](https://github.com/NixOS/nixpkgs/issues/357201), closed). Autologin
supplies no password, so PAM cannot unlock anything; expect a prompt **[INFERENCE]**.

**Recommendation for the owner's machine:** gnome-keyring
(`services.gnome.gnome-keyring.enable = true`) as the proven default, or `services.oo7.enable
= true` plus gcr if you want the Rust provider. Either way, make sure the compositor runs
`dbus-update-activation-environment --systemd WAYLAND_DISPLAY XDG_CURRENT_DESKTOP` (the
NixOS sway snippet does this). Our client code (oo7 crate) is the same for all providers.

---

## 3. Credentials: the Secret Service

### 3.1 Protocol essentials (Secret Service API 0.2 draft)

| Item | Value | Source |
|---|---|---|
| Bus / well-known name | `org.freedesktop.secrets` on the **session** bus | [spec](https://specifications.freedesktop.org/secret-service/latest/) |
| Interfaces | `org.freedesktop.Secret.{Service,Collection,Item,Session,Prompt}` | [ref-dbus-api](https://specifications.freedesktop.org/secret-service/latest/ref-dbus-api.html) |
| Default collection | alias `default`, at `/org/freedesktop/secrets/aliases/default`; apps "without special requirements should store in the default collection" | [ch. 3](https://specifications.freedesktop.org/secret-service/latest/ch03.html), [aliases](https://specifications.freedesktop.org/secret-service/latest/aliases.html) |
| Lookup | attributes are `string → string`, matched by case-sensitive equality; **attributes are stored unencrypted** by services | [lookup-attributes](https://specifications.freedesktop.org/secret-service/latest/lookup-attributes.html) |
| Locking | locked items cannot be read or modified; the service may lock at any time ("timeouts… computer sleeping"); clients "must not assume that an item is already unlocked" | [unlocking](https://specifications.freedesktop.org/secret-service/latest/unlocking.html) |
| Prompts | `Unlock()`/`CreateItem()`/`Delete()` may return a Prompt object; client calls `Prompt(window-id)` and waits for `Completed(dismissed, result)`; prompts die when the client disconnects | [prompts](https://specifications.freedesktop.org/secret-service/latest/prompts.html) |
| Transfer | `OpenSession` with `plain` or `dh-ietf1024-sha256-aes128-cbc-pkcs7`; the encryption only protects against swap/memory copies, not active attackers | [transfer-secrets](https://specifications.freedesktop.org/secret-service/latest/transfer-secrets.html) |
| Access control | **not specified**: "This specification does not mandate any form of access control". Any process of the same user can read unlocked items. | [ch. 10](https://specifications.freedesktop.org/secret-service/latest/ch10.html) |

Consequences for us:
- Never put personal data (phone, email, LINE `mid`) into attributes. Use an opaque local
  account UUID instead (§3.6).
- The keyring protects data **at rest** (encrypted with the login password). It does not
  protect against other processes running as the same user. The same is true of every
  Linux messenger.

### 3.2 Providers users will have (Dec 2026)

| Provider | Typical desktop | Notes |
|---|---|---|
| **gnome-keyring** | GNOME, many WMs | Still the GNOME default. NixOS: `services.gnome.gnome-keyring.enable = true;` (also sets up PAM auto-unlock and the session D-Bus service). Has a non-persistent `session` collection. ([NixOS wiki](https://wiki.nixos.org/wiki/Secret_Service)) |
| **KWallet 6 / ksecretd** | KDE Plasma 6 | The old `kwalletd` became **`ksecretd`**, which exposes only the Secret Service API. The KWallet D-Bus API is now a translation layer, and Plasma can be pointed at another provider (gnome-keyring, KeePassXC, oo7). ([Marco Martin, 2026-01-30](https://planet.kde.org/marco-martin-2026-01-30-kwallet-secretservice-oo7-the-story-so-far/), [kwallet README](https://invent.kde.org/frameworks/kwallet/-/tree/master)). NixOS PAM unlock: `security.pam.services.<svc>.kwallet.enable`. |
| **oo7-daemon** | Fedora 45 default (proposed), Plasma 6.6 integration | Rust Secret Service provider from the same project as the `oo7` client crate. The Fedora change "Switch the default Secrets Service provider … to oo7" targets F45 ([Fedora wiki](https://fedoraproject.org/wiki/Changes/oo7_Secrets_Service_Provider)). GNOME has an open proposal to replace gnome-keyring with it ([gnome-build-meta#1253](https://gitlab.gnome.org/GNOME/gnome-build-meta/-/work_items/1253)). The 0.7.0 release added PAM, KWallet migration and a Plasma prompter ([release 0.7.0](https://github.com/linux-credentials/oo7/releases/tag/0.7.0)). |
| **KeePassXC** | anywhere | Optional "Secret Service Integration" (`FdoSecrets.Enabled`). The user must choose a group to expose. Refuses to start if another provider owns the name ([NixOS wiki](https://wiki.nixos.org/wiki/Secret_Service)). A locked database means a locked collection, so we must handle prompts. |
| pass-secret-service | power users | `services.passSecretService.enable` (NixOS). |
| *none* | headless boxes, bare WMs, CI | `org.freedesktop.secrets` is not activatable, so calls fail with `org.freedesktop.DBus.Error.ServiceUnknown`. |

KWallet caveat: the keyring store docs say KWallet "is limited to reading and writing UTF-8
data", so binary secrets must be encoded first (e.g. base64)
([zbus-secret-service-keyring-store docs](https://docs.rs/zbus-secret-service-keyring-store/1.0.1/zbus_secret_service_keyring_store/)).
Whether `ksecretd` still has this limit is **[UNVERIFIED]**. We avoid the question by always
storing UTF-8 JSON (§3.6).

### 3.3 Rust client crates compared

| | `oo7` 0.7.3 | `secret-service` 6.0.0 | `keyring` 4.2 / `keyring-core` 1.1 + `zbus-secret-service-keyring-store` 1.0.1 |
|---|---|---|---|
| API style | async only | async | **sync** (`Entry::get_password`/`set_secret`) |
| Runtime | `tokio` feature (**default**) or `async-std` | `rt-tokio` / `rt-default` | blocking; store needs one of `rt-{tokio,async-io}-crypto-{rust,openssl}` |
| zbus major | 6 | 6 | **5** (store depends on `secret-service ^5`, `zbus ^5`) |
| Crypto | `native_crypto` (RustCrypto, default) or `openssl_crypto` | `crypto-rust` / `crypto-openssl` | via secret-service |
| Flatpak / portal | **yes**: `Keyring::new()` uses an encrypted file backend keyed by `org.freedesktop.portal.Secret` when sandboxed, falling back to D-Bus if the portal is missing | no | no |
| Arbitrary attributes | yes (`create_item(label, attrs, secret, replace)`) | yes | fixed `service`/`username`/`target` plus extras |
| Unlock / prompt | `Keyring::unlock()`, `is_locked()`; D-Bus prompt handled internally | yes | implicit |
| License / MSRV | MIT / 1.95 | MIT OR Apache-2.0 / 1.89 | MIT OR Apache-2.0 / 1.85–1.88 |
| Extras | file backend usable on the host with a caller-supplied secret; `migrate()` host→sandbox; `schema` feature for typed attributes | — | multi-platform abstraction (we are Linux-only) |

Evidence:
- oo7 backend auto-selection:
  [`client/src/keyring.rs` L10-L75](https://github.com/linux-credentials/oo7/blob/ec19fbb4b31c6432b4c3a604258b7b8a6fa36eb1/client/src/keyring.rs#L10-L75)
  and lock handling
  [L192-L236](https://github.com/linux-credentials/oo7/blob/ec19fbb4b31c6432b4c3a604258b7b8a6fa36eb1/client/src/keyring.rs#L192-L236).
  oo7 features and docs: [docs.rs oo7 0.7.3](https://docs.rs/oo7/0.7.3/oo7/).
- The keyring v4 split: the README says apps that want control "should take dependencies on
  the keyring-core crate and the specific credential stores they want to use"
  ([keyring-rs README L8-L16](https://github.com/open-source-cooperative/keyring-rs/blob/6725f252d30289290d62f0db2f12b19d9dbfa2a2/README.md#L8-L16)).
  The default `v1` feature pulls `zbus-secret-service-keyring-store` with `crypto-rust`
  ([Cargo.toml L17-L31, L80-L81](https://github.com/open-source-cooperative/keyring-rs/blob/6725f252d30289290d62f0db2f12b19d9dbfa2a2/Cargo.toml#L17-L81)).
  The keyring-core API is synchronous ([docs.rs keyring-core 1.1.0](https://docs.rs/keyring-core/1.1.0/keyring_core/)).
- Note: the oo7 README says `secret-service` "does provide a sync only API". That is
  out of date. 6.0.0 is async on zbus 6.

### 3.4 Recommendation: `oo7 = "0.7"` (default features)

1. It is async and Tokio-native, so the daemon needs no `spawn_blocking` wrappers.
2. It uses the same zbus major (6) as the notification and badge code we write ourselves
   (§7), so there is one session-bus connection stack.
3. It handles Flatpak through the portal, so we would not need a rewrite if we ship a
   Flatpak later.
4. Its host-side file backend (`file::UnlockedKeyring::load(path, secret)`) could serve as
   a no-provider fallback, but the owner chose to require a provider instead (§3.8).
5. The same project's `oo7-daemon` is becoming the default provider on Fedora and is
   integrating with Plasma, so the client and provider are maintained together.

Cargo (add to `[workspace.dependencies]`):

```toml
oo7 = "0.7"   # default = ["tokio", "native_crypto"]; MSRV 1.95 ≤ our 1.100
```

### 3.5 What goes into the keyring vs SQLite

What linejs persists in its key-value `storage`, and therefore what a native client needs
to keep:
- `refreshToken`, `expire`, `cert:<email>`, `qrCert`. The MVP only has QR + PIN login, so
  only `qrCert` applies; `cert:<email>` belongs to the e-mail/password flow, which is not
  implemented, and **no password is ever stored**
  ([login/mod.ts L91-L111, L175-L184](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/login/mod.ts#L91-L184)).
- E2EE self keys `e2eeKeys:<keyId>` / `e2eeKeys:<mid>`
  ([e2ee/mod.ts L211-L223](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/mod.ts#L211-L223)).
- Peer public keys `e2eePublicKeys:<mid>:<keyId>` ([L252](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/mod.ts#L252)).
- Decrypted **group private keys** `e2eeGroupKeys:<mid>:<groupKeyId>` ([L382-L385](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/e2ee/mod.ts#L382-L385)).
- Sync cursors `revision/globalRev/individualRev` (the square `syncToken` is OpenChat,
  out of MVP scope)
  ([polling/mod.ts L4-L20](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/polling/mod.ts#L4-L20)).
- `reqseq` ([core/mod.ts L245](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/core/mod.ts#L245)).
- The access token itself is emitted as `update:authtoken` for the app to persist
  ([login/mod.ts L177](https://github.com/evex-dev/linejs/blob/d97c818462528db0cee6bd93997fcf519cedbf6c/packages/linejs/base/login/mod.ts#L177)).

Proposed split. "Root secrets" go to the keyring. Bulk or derived secrets go into the
encrypted database (§4.8):

| Data | Where | Why |
|---|---|---|
| Access token (Native Thrift `X-Line-Access` / Chrome gateway token, see [line-api.md](line-api.md), [chrome-gateway.md](chrome-gateway.md)) | **keyring**, item `session` | Grants full account access. |
| Refresh token + expiry | **keyring**, same item | Same. |
| QR login certificate (`qrCert`), which lets a re-login skip PIN entry | **keyring**, same item | Long-lived account credential. (No password: the MVP is QR + PIN only.) |
| **DB encryption key** (32 random bytes, hex) | **keyring**, item `db-key` | Unlocks everything else. |
| E2EE **self** key pairs (Curve25519 private keys per keyId) | **keyring**, item `e2ee-self` (JSON `{current_key_id, keys: [{key_id, public, private}]}`, keys in standard base64; [service.md](../architecture/service.md#e2ee-key-store-and-receive-pipeline-line_servicee2ee)) | Losing them means losing the ability to decrypt history (see [e2ee.md](e2ee.md)). The set is small and changes rarely. |
| E2EE group private keys, peer public keys | SQLite (encrypted DB) | Many entries; group keys are re-fetchable from the server, so losing them is recoverable. |
| Sync revisions, reqSeq, message history, media index | SQLite | Bulk, non-credential data. |
| Device ID / UUIDs, settings | SQLite | Not secret. |

### 3.6 Attribute schema proposal

One item per (account, kind). The secret payload is UTF-8 JSON (`content-type:
text/plain`), which sidesteps the KWallet UTF-8 limit.

| Attribute | Value | Note |
|---|---|---|
| `xdg:schema` | `io.github.haruki_nikaidou.Line4Linux.Secret` | `oo7::XDG_SCHEMA_ATTRIBUTE`; libsecret tools display it. Derived from the App ID (resolved, §12). |
| `application` | `io.github.haruki_nikaidou.Line4Linux` | Lets users search in Seahorse or KeepSecret. |
| `account` | local account UUID (v4, hyphenated) | **Not** the LINE `mid`, email or phone number, because attributes are stored in plaintext (§3.1). |
| `kind` | `session` \| `db-key` \| `e2ee-self` | — |
| `version` | `1` | Lets us migrate the payload schema later. |

Label (shown in keyring UIs; the UI is Japanese-only; no wording that suggests affiliation
with LINE, owner decision 2026-12-08):
`line4linux (<表示名>) – <kind> [io.github.haruki_nikaidou.Line4Linux]`.
Example payload for `kind=session` (illustrative, no real values):

```json
{"surface":"native","device_type":"DESKTOPWIN","access_token":"…","refresh_token":"…",
 "expire_ms":0,"qr_cert":"…"}
```

Lookup is `search_items({application, account, kind})`. Write with `create_item(...,
replace = true)` so each (account, kind) has exactly one item.

### 3.7 Locked collection: daemon flow

```
startup / before every secret read:
  kr = oo7::Keyring::new().await?             // D-Bus (host) or file (sandbox)
  if kr.is_locked().await? {
      notify GUI "鍵リングのロック解除が必要です" (if a GUI is connected)
      kr.unlock().await                       // provider shows ITS OWN prompt
        Ok           -> continue
        Err(dismissed / timeout) -> stay in state NeedsKeyringUnlock;
                                    retry on: GUI "再試行" button, or
                                    org.freedesktop.Secret.Collection
                                    PropertiesChanged(Locked=false)
  }
  items = kr.search_items(attrs).await?
```

- Prompts are bound to the caller's D-Bus connection
  ([prompts](https://specifications.freedesktop.org/secret-service/latest/prompts.html)).
  The daemon therefore triggers the unlock itself. The GUI only tells the user that it is
  happening.
- The Secret Service `window-id` argument cannot sensibly point to a GUI window owned by a
  different process. Expect an unparented prompt **[INFERENCE]**.
- When PAM unlock is configured (§3.9), the login keyring is already unlocked at login, so
  in practice no prompt appears.
- After the token is read, keep it in memory for the session. Re-read from the keyring
  only after a token refresh writes a new one, which avoids prompt storms when the provider
  re-locks.

### 3.8 No provider (headless, bare WM, CI)

Symptoms: `ServiceUnknown` when connecting, or no `default` alias (seen on WSL, per the
keyring store docs:
[docs](https://docs.rs/zbus-secret-service-keyring-store/1.0.1/zbus_secret_service_keyring_store/)).
Options:

| Option | Security | UX |
|---|---|---|
| A. Fail closed, keep credentials **in memory only** (re-login every daemon start) | best | poor |
| B. oo7 **file backend on the host** at `$XDG_DATA_HOME/line4linux/secrets.keyring`, encrypted with a user-chosen passphrase that is asked for at each daemon start (the GUI passes it over IPC) | good | acceptable |
| C. Plaintext file, 0600 | weak | best |

**Decision (owner, 2026-12-08): require a provider.** Without one the daemon stays in a
`NoSecretService` state, refuses to log in, and the GUI explains how to set up a provider
(§2.1, §3.9). Options B and C are not implemented. Tests and CI should run
`dbus-run-session` with an unlocked gnome-keyring or oo7-daemon, as the keyring store docs
suggest for headless use.

### 3.9 NixOS setup notes (owner's machine)

The owner's desktop is a wlroots-style compositor without a DE; the provider table and the
recommendation are in §2.1. Minimal configs:

```nix
# Option 1: gnome-keyring (works without GNOME)
services.gnome.gnome-keyring.enable = true;   # D-Bus services (incl. gcr_3 prompter), PAM on `login`
# Option 2: oo7
services.oo7.enable = true;                    # oo7-daemon user unit, pam_oo7 on `login`
services.dbus.packages = [ pkgs.gcr ];         # GUI prompter for oo7 [INFERENCE]
# Display manager: greetd substacks `login`, so the PAM options above apply to it.
# Compositor config must export WAYLAND_DISPLAY to systemd/D-Bus, e.g. in sway/Hyprland:
#   exec dbus-update-activation-environment --systemd WAYLAND_DISPLAY XDG_CURRENT_DESKTOP
```

Sources: [NixOS wiki: Secret Service](https://wiki.nixos.org/wiki/Secret_Service) and the
pinned nixpkgs modules in §2.1. Debug with `busctl --user status org.freedesktop.secrets`.

### 3.10 Size limits

- The spec defines **no** per-item size limit.
- D-Bus caps a message at 2^27 bytes (128 MiB)
  ([D-Bus spec, message format](https://dbus.freedesktop.org/doc/dbus-specification.html#message-protocol-messages)).
- Providers load and decrypt whole collections, so keep items small. Our payloads are
  well under 16 KiB **[INFERENCE: practical guidance, not a spec limit]**.
- This is another reason to keep group keys and history out of the keyring.

---

## 4. SQLite with sqlx 0.9

### 4.1 Feature flags (verified at sqlx v0.9.1)

From [`Cargo.toml` L64-L150](https://github.com/transact-rs/sqlx/blob/30f4eae0793ecaafbf6808623c84ff57e8001222/Cargo.toml#L64-L150):

```
default        = ["any", "macros", "migrate", "json"]
sqlite         = ["sqlite-bundled", "sqlite-deserialize", "sqlite-load-extension", "sqlite-unlock-notify"]
sqlite-bundled = ["_sqlite", "sqlx-sqlite/bundled", "sqlx-macros?/sqlite"]      # libsqlite3-sys/bundled
sqlite-unbundled = ["_sqlite", "sqlx-sqlite/unbundled", ...]                     # links system libsqlite3 (bindgen at build)
tls-native-tls = ["sqlx-core/_tls-native-tls", "sqlx-macros?/_tls-native-tls"]
macros         = ["derive", "sqlx-macros/macros", "sqlx-core/offline", ...]
sqlx-toml      = [...]   # per-crate sqlx.toml config, OFF by default in the library
```

What this means for our current workspace entry:
- `"sqlite"` = **bundled** SQLite plus three optional APIs that 0.9.0 added as opt-in
  (`serialize/deserialize`, `extension()`, unlock-notify). The changelog says these are
  "**non-default** features corresponding to conditionally compiled SQLite APIs", and that
  extension loading is now `unsafe`
  ([CHANGELOG L261-L271](https://github.com/transact-rs/sqlx/blob/30f4eae0793ecaafbf6808623c84ff57e8001222/CHANGELOG.md#L261-L271)).
  We need none of them, so **use `sqlite-bundled`** for a smaller API surface. (The
  bundled C library is always compiled with `SQLITE_ENABLE_LOAD_EXTENSION=1` either way.)
- `"tls-native-tls"` matters only for Postgres and MySQL. With SQLite alone it just adds a
  `native-tls` dependency to sqlx-core. **Remove it** (or use the explicit `tls-none`).
- `"migrate"` is already on through sqlx's default features, because we do not set
  `default-features = false`.
- `"macros"` turns on offline-mode support (`sqlx-core/offline`).
- Since 0.9.0, all `query*()` functions take `impl SqlSafeStr`. This is implemented for
  `&'static str` and `AssertSqlSafe(..)`; wrap any dynamic SQL in `AssertSqlSafe`
  ([CHANGELOG L232-L239](https://github.com/transact-rs/sqlx/blob/30f4eae0793ecaafbf6808623c84ff57e8001222/CHANGELOG.md#L232-L239)).
- MSRV is 1.94 ([CHANGELOG L191-L192](https://github.com/transact-rs/sqlx/blob/30f4eae0793ecaafbf6808623c84ff57e8001222/CHANGELOG.md#L191-L192)). The repository moved to
  `transact-rs/sqlx` ([L169-L171](https://github.com/transact-rs/sqlx/blob/30f4eae0793ecaafbf6808623c84ff57e8001222/CHANGELOG.md#L169-L171)).

Bundled SQLite: `libsqlite3-sys` 0.40.0 ships **SQLite 3.54.1** (`sqlite3/sqlite3.h`,
`SQLITE_VERSION "3.54.1"`) and compiles it with `-DSQLITE_ENABLE_FTS5`,
`-DSQLITE_ENABLE_JSON1`, `-DSQLITE_DEFAULT_FOREIGN_KEYS=1`, `-DSQLITE_THREADSAFE=1`,
`-DSQLITE_ENABLE_LOAD_EXTENSION=1` and others
([build.rs L168-L188](https://docs.rs/crate/libsqlite3-sys/0.40.0/source/build.rs#168)).
**FTS5 (and therefore the trigram tokenizer, added in 3.34.0) is available** in the
bundled build ([3.34.0 release notes](https://www.sqlite.org/releaselog/3_34_0.html)).
`sqlite-unbundled` would depend on the distro's SQLite build flags. Avoid it.

Recommended workspace entry:

```toml
sqlx = { version = "0.9", default-features = false, features = [
    "runtime-tokio", "sqlite-bundled", "macros", "migrate", "derive",
    "chrono", "uuid", "json",
] }
# SQLCipher (decided, §4.8), in the crate that owns the DB:
libsqlite3-sys = { version = ">=0.30.1, <0.41.0", features = ["bundled-sqlcipher"] }
```

### 4.2 Compile-time checked queries and offline mode

- `sqlx::query!` / `query_as!` connect to `DATABASE_URL` at **build time**, e.g.
  `DATABASE_URL=sqlite:target/dev.db`, created by `sqlx db create && sqlx migrate run`.
- `cargo sqlx prepare --workspace` writes a single `.sqlx/` directory at the workspace
  root. Commit it. `cargo sqlx prepare --check --workspace` is the CI gate. Setting
  `SQLX_OFFLINE=true` stops an accidental `DATABASE_URL` or `.env` from being used during
  `cargo build`
  ([sqlx-cli README L119-L167](https://github.com/transact-rs/sqlx/blob/30f4eae0793ecaafbf6808623c84ff57e8001222/sqlx-cli/README.md#L119-L167)).
- `sqlx-cli` default features include postgres, mysql and native-tls. Install a lean build
  with `cargo install sqlx-cli --no-default-features --features sqlite,completions`
  ([sqlx-cli Cargo.toml L55-L74](https://github.com/transact-rs/sqlx/blob/30f4eae0793ecaafbf6808623c84ff57e8001222/sqlx-cli/Cargo.toml#L55-L74)).
  0.9 no longer supports `cargo install --locked sqlx-cli`
  ([CHANGELOG L177-L187](https://github.com/transact-rs/sqlx/blob/30f4eae0793ecaafbf6808623c84ff57e8001222/CHANGELOG.md#L177-L187)).
- Nix builds have no database, so the derivation must set `SQLX_OFFLINE=true` and include
  `.sqlx/`.
- **Observed 2026-12-10** in the dev shell (nixpkgs `sqlx-cli` built with `sqlite`): the
  `cargo-sqlx` binary fails every database command with `no driver found for URL scheme
  "sqlite"`, while the `sqlx` binary of the same package works. `prepare` only needs the
  `CARGO` variable that `cargo` sets, so `scripts/sqlx-prepare` runs
  `CARGO=$(command -v cargo) sqlx prepare --workspace` against a throwaway unencrypted
  database built from the migrations. The cause in the nixpkgs build is **[UNVERIFIED]**.
- Use the runtime `sqlx::query_as::<_, T>(...)` for **FTS5 `MATCH` queries** and other
  virtual-table queries. The macro's type inference for virtual tables is unreliable
  **[INFERENCE]**.

### 4.3 Migrations

```rust
static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations"); // embeds files
MIGRATOR.run(&write_pool).await?;   // at daemon start, before READY=1
```

`migrate!()` embeds the files at compile time. Adding a file does not always trigger a
rebuild, so add a `build.rs` that prints `cargo:rerun-if-changed=migrations`
([src/macros/mod.rs L771-L860](https://github.com/transact-rs/sqlx/blob/30f4eae0793ecaafbf6808623c84ff57e8001222/src/macros/mod.rs#L771-L860)).
Use forward-only `NNNN_name.sql` files. Never edit an applied migration: the checksum
check fails at startup.

### 4.4 Connection options and pools for a desktop daemon

sqlx-sqlite defaults
([options/mod.rs L127-L204](https://github.com/transact-rs/sqlx/blob/30f4eae0793ecaafbf6808623c84ff57e8001222/sqlx-sqlite/src/options/mod.rs#L127-L204)):
- `foreign_keys = ON`, `busy_timeout = 5 s`, `statement_cache_capacity = 100`.
- **`create_if_missing = false`**.
- `journal_mode` and `synchronous` are left unset (SQLite default `synchronous=FULL`).
- SQLCipher's `key` pragma is always issued first.

SQLite guidance: "WAL mode is safe from corruption with synchronous=NORMAL", at the cost of
possibly losing the last transactions on power loss
([pragma synchronous](https://www.sqlite.org/pragma.html#pragma_synchronous),
[WAL](https://www.sqlite.org/wal.html)). That is acceptable for us, because messages can be
re-synced from the server.

Recommended setup: **one writer pool plus one reader pool** **[INFERENCE: standard
WAL pattern; avoids `SQLITE_BUSY` on read→write lock upgrades]**:

```rust
let base = SqliteConnectOptions::new()
    .filename(data_dir.join("line4linux.db"))
    .create_if_missing(true)
    .journal_mode(SqliteJournalMode::Wal)
    .synchronous(SqliteSynchronous::Normal)
    .foreign_keys(true)
    .busy_timeout(Duration::from_secs(5))
    .pragma("temp_store", "MEMORY")
    .optimize_on_close(true, None)
    .pragma("key", format!("\"x'{hex}'\""));   // SQLCipher raw key from the keyring (§4.8)

let writer = SqlitePoolOptions::new().max_connections(1).connect_with(base.clone()).await?;
let reader = SqlitePoolOptions::new().max_connections(4)
    .connect_with(base.read_only(true)).await?;
// write transactions: writer.begin_with("BEGIN IMMEDIATE").await?
```

`Pool::begin_with` exists in 0.9.1
([pool/mod.rs L391](https://github.com/transact-rs/sqlx/blob/30f4eae0793ecaafbf6808623c84ff57e8001222/sqlx-core/src/pool/mod.rs#L391)).
Run `PRAGMA wal_checkpoint(TRUNCATE)` occasionally, for example when idle, so the `-wal`
file does not grow without bound.

### 4.5 Full-text search for Japanese: FTS5 `trigram`

Japanese has no spaces, so `unicode61` tokenization is useless. The **trigram** tokenizer
matches arbitrary substrings
([FTS5 §4.3.4](https://www.sqlite.org/fts5.html#the_trigram_tokenizer)):
- Options are `case_sensitive 0|1` and `remove_diacritics 0|1`. With `remove_diacritics=1`,
  LIKE/GLOB acceleration is lost.
- **Substrings shorter than 3 Unicode characters match nothing** in `MATCH`. Common
  2-character Japanese words (東京, 会議) therefore need a fallback: `LIKE '%東京%'` on the
  FTS table, which FTS5 can serve only when the pattern has 3 or more consecutive
  characters. Otherwise it is a linear scan.
- `detail=none|column` shrinks the index, but then `MATCH` tokens may be at most 3
  characters long.

Proposed query strategy: if the query is ≥ 3 characters, use
`message_fts MATCH '"<escaped>"'` ordered by `rank` or time. If it is shorter, run `LIKE`
on `message.text` limited to the current chat or a recent time window. An MVP can live with
the linear scan **[INFERENCE]**.

### 4.6 Schema sketch (migration `0001_init.sql`, proposal)

LINE identifiers are opaque strings. `mid` prefixes `u…`/`c…`/`r…` mean user, group and
room (see [line-protocol.md](line-protocol.md)). Store message IDs as `TEXT` and order by
`created_time` (ms).

```sql
CREATE TABLE account (
  id            INTEGER PRIMARY KEY,
  local_uuid    TEXT NOT NULL UNIQUE,            -- keyring attribute `account`
  surface       TEXT NOT NULL CHECK (surface IN ('native','chrome_gw')),
  device_type   TEXT NOT NULL,                   -- DESKTOPWIN / CHROMEOS / ...
  mid           TEXT UNIQUE,
  display_name  TEXT,
  created_at    INTEGER NOT NULL,                -- unix ms
  last_login_at INTEGER
) STRICT;

CREATE TABLE sync_state (                        -- linejs polling/mod.ts SyncData
  account_id     INTEGER PRIMARY KEY REFERENCES account(id) ON DELETE CASCADE,
  talk_revision  INTEGER NOT NULL DEFAULT 0,
  global_rev     INTEGER NOT NULL DEFAULT 0,
  individual_rev INTEGER NOT NULL DEFAULT 0,
  -- square (OpenChat) sync token omitted: OpenChat is out of MVP scope
  next_req_seq   INTEGER NOT NULL DEFAULT 0,
  updated_at     INTEGER NOT NULL
) STRICT;

CREATE TABLE contact (
  account_id INTEGER NOT NULL REFERENCES account(id) ON DELETE CASCADE,
  mid TEXT NOT NULL,
  display_name TEXT, display_name_override TEXT, status_message TEXT,
  picture_status TEXT,                              -- OBS path/hash for avatar
  relation INTEGER, is_favorite INTEGER NOT NULL DEFAULT 0, is_blocked INTEGER NOT NULL DEFAULT 0,
  updated_at INTEGER NOT NULL,
  PRIMARY KEY (account_id, mid)
) STRICT;

CREATE TABLE chat (
  account_id INTEGER NOT NULL REFERENCES account(id) ON DELETE CASCADE,
  chat_mid   TEXT NOT NULL,
  kind       TEXT NOT NULL CHECK (kind IN ('user','group','room')),  -- no 'square' in MVP
  name TEXT, picture_status TEXT,
  e2ee       INTEGER NOT NULL DEFAULT 0,
  muted_until INTEGER, pinned INTEGER NOT NULL DEFAULT 0,
  last_message_rowid INTEGER, last_activity_at INTEGER,
  unread_count INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (account_id, chat_mid)
) STRICT;

CREATE TABLE chat_member (
  account_id INTEGER NOT NULL, chat_mid TEXT NOT NULL, member_mid TEXT NOT NULL,
  state TEXT NOT NULL CHECK (state IN ('joined','invited')), joined_at INTEGER,
  PRIMARY KEY (account_id, chat_mid, member_mid),
  FOREIGN KEY (account_id, chat_mid) REFERENCES chat(account_id, chat_mid) ON DELETE CASCADE
) STRICT;

CREATE TABLE message (
  id            INTEGER PRIMARY KEY,             -- rowid: needed by FTS external content
  account_id    INTEGER NOT NULL REFERENCES account(id) ON DELETE CASCADE,
  chat_mid      TEXT NOT NULL,
  server_id     TEXT,                            -- LINE message id; NULL while sending
  from_mid      TEXT NOT NULL,
  to_type       INTEGER NOT NULL,
  content_type  INTEGER NOT NULL,                -- LINE ContentType enum
  text          TEXT,                            -- plaintext (after E2EE decrypt)
  content_metadata TEXT,                         -- JSON map (STKID, STKPKGID, ...)
  related_server_id TEXT,                        -- reply / quote target
  created_time  INTEGER NOT NULL,                -- server ms
  e2ee_state    TEXT NOT NULL DEFAULT 'plain'
                CHECK (e2ee_state IN ('plain','decrypted','pending','failed')),
  send_state    TEXT NOT NULL DEFAULT 'sent'
                CHECK (send_state IN ('sending','sent','failed')),
  req_seq       INTEGER,
  unsent_at     INTEGER,                         -- sender unsent (送信取消)
  UNIQUE (account_id, server_id)
) STRICT;
CREATE INDEX message_by_chat_time ON message(account_id, chat_mid, created_time DESC);
CREATE INDEX message_stickers ON message(account_id, created_time DESC)
  WHERE content_type = 7;                        -- recently received stickers (line-api.md §4.11)

CREATE VIRTUAL TABLE message_fts USING fts5(
  text, content='message', content_rowid='id', tokenize='trigram'
);
CREATE TRIGGER message_ai AFTER INSERT ON message BEGIN
  INSERT INTO message_fts(rowid, text) VALUES (new.id, new.text); END;
CREATE TRIGGER message_ad AFTER DELETE ON message BEGIN
  INSERT INTO message_fts(message_fts, rowid, text) VALUES ('delete', old.id, old.text); END;
CREATE TRIGGER message_au AFTER UPDATE OF text ON message BEGIN
  INSERT INTO message_fts(message_fts, rowid, text) VALUES ('delete', old.id, old.text);
  INSERT INTO message_fts(rowid, text) VALUES (new.id, new.text); END;

CREATE TABLE attachment (
  id INTEGER PRIMARY KEY,
  message_id INTEGER NOT NULL REFERENCES message(id) ON DELETE CASCADE,
  kind TEXT NOT NULL CHECK (kind IN ('image','video','audio','file','sticker')),
  obs_oid TEXT, obs_service TEXT,                -- see line-api.md (OBS)
  mime TEXT, size INTEGER, width INTEGER, height INTEGER, duration_ms INTEGER,
  file_name TEXT, sha256 BLOB,
  e2ee_key_material BLOB,                        -- secret: E2EE media key (encrypted DB)
  local_path TEXT,                               -- relative to cache/data root
  thumb_path TEXT,
  state TEXT NOT NULL DEFAULT 'remote' CHECK (state IN ('remote','downloading','local','failed'))
) STRICT;

CREATE TABLE reaction (
  message_id INTEGER NOT NULL REFERENCES message(id) ON DELETE CASCADE,
  reactor_mid TEXT NOT NULL,
  reaction TEXT NOT NULL,                        -- JSON: predefined type or paid emoji
  created_time INTEGER NOT NULL,
  PRIMARY KEY (message_id, reactor_mid)
) STRICT;

CREATE TABLE read_marker (                       -- 既読: per member, per chat
  account_id INTEGER NOT NULL, chat_mid TEXT NOT NULL, member_mid TEXT NOT NULL,
  last_read_server_id TEXT, last_read_time INTEGER,
  PRIMARY KEY (account_id, chat_mid, member_mid)
) STRICT;

CREATE TABLE e2ee_peer_key (
  account_id INTEGER NOT NULL, mid TEXT NOT NULL, key_id INTEGER NOT NULL,
  public_key BLOB NOT NULL, fetched_at INTEGER NOT NULL,
  PRIMARY KEY (account_id, mid, key_id)
) STRICT;
CREATE TABLE e2ee_group_key (
  account_id INTEGER NOT NULL, chat_mid TEXT NOT NULL, group_key_id INTEGER NOT NULL,
  private_key BLOB NOT NULL, fetched_at INTEGER NOT NULL,
  PRIMARY KEY (account_id, chat_mid, group_key_id)
) STRICT;

CREATE TABLE media_cache (                       -- LRU index for $XDG_CACHE_HOME files
  path TEXT PRIMARY KEY, kind TEXT NOT NULL, bytes INTEGER NOT NULL,
  last_access INTEGER NOT NULL, pinned INTEGER NOT NULL DEFAULT 0
) STRICT;
CREATE TABLE sticker_package (                   -- owned sticker packages (line-api.md §4.11)
  package_id TEXT PRIMARY KEY, version TEXT, name TEXT NOT NULL,
  kind TEXT NOT NULL,                            -- StickerKind: the STKOPT it sends
  hash TEXT,                                     -- STKHASH
  stickers TEXT NOT NULL,                        -- JSON array of STKIDs, in display order
  position INTEGER NOT NULL, valid_until INTEGER, fetched_at INTEGER NOT NULL
) STRICT;
CREATE TABLE emoji_package (                     -- owned LINE emoji products
  product_id TEXT PRIMARY KEY, version INTEGER, name TEXT NOT NULL,
  emojis TEXT NOT NULL,                          -- JSON meta.json `orders`
  position INTEGER NOT NULL, valid_until INTEGER, fetched_at INTEGER NOT NULL
) STRICT;
CREATE TABLE recent_sticker (                    -- 最近使ったスタンプ, local only
  package_id TEXT NOT NULL, sticker_id TEXT NOT NULL,
  sticker TEXT NOT NULL,                         -- JSON line_core::Sticker as last sent
  used_at INTEGER NOT NULL,
  PRIMARY KEY (package_id, sticker_id)
) STRICT;
CREATE INDEX recent_sticker_by_time ON recent_sticker(used_at DESC);
CREATE TABLE kv (key TEXT PRIMARY KEY, value TEXT NOT NULL) STRICT;  -- settings
```

Notes:
- `STRICT` tables require SQLite 3.37 or later. The bundled 3.54.1 qualifies.
- Map timestamps as `i64` ms in Rust. sqlx's `chrono` support encodes `DateTime` as TEXT,
  which is fine for display-only columns but slower to index **[INFERENCE]**.
- The exact enum values (`content_type`, `to_type`, operation types for read receipts) are
  in [line-protocol.md](line-protocol.md) and [e2ee.md](e2ee.md).
- Stickers (updated 2026-12-11, issue #48; as applied by migration `0003_owned_stickers.sql`):
  `sticker_package` and `emoji_package` cache the picker-ready products of
  `getOwnedProductSummaries` (`line_api::shop`) and are replaced as a whole on each refresh
  (after login, on `NOTIFIED_UPDATE_PURCHASES`, on request); `valid_until` lets the picker drop
  products that expired since. Recently received stickers need no table: they are the newest
  `content_type = 7` messages from others (`message_stickers`). Recently used ones are local
  only, as no RPC syncs them **[INFERENCE]**.

### 4.7 Location and permissions

- DB at `$XDG_DATA_HOME/line4linux/line4linux.db`, i.e. `dirs::data_dir()` (§9.1). Create
  the directory with mode **0700** and the database file with **0600** *before* sqlx opens
  it. Do not rely on umask (user units inherit 0022 by default;
  [systemd.exec UMask=](https://www.freedesktop.org/software/systemd/man/latest/systemd.exec.html)).
- SQLite creates `-wal` and `-journal` files "using the same permissions as the associated
  database file"
  ([os_unix.c `findCreateFileMode`](https://github.com/sqlite/sqlite/blob/e44b26c87933e6c0f2f7645c9d2f80c15e851613/src/os_unix.c#L6433-L6453)),
  so a 0600 main file is enough.

### 4.8 Encryption at rest (SQLCipher) — plan of record

**Decided 2026-12-03:** the database is SQLCipher-encrypted from the first release. The key
is 32 random bytes generated on first run and stored hex-encoded in the Secret Service item
`kind=db-key` (§3.5, §3.6). Every pooled connection opens it with the raw-key form below.

How it works with our stack:
- `libsqlite3-sys` has `bundled-sqlcipher`, which builds SQLCipher from the
  `sqlcipher-src` crate with `-DSQLITE_HAS_CODEC`. On Linux it links the system **OpenSSL
  `libcrypto`** (headers from `OPENSSL_INCLUDE_DIR`/`OPENSSL_DIR` or the default include
  path). There is also `bundled-sqlcipher-vendored-openssl`
  ([build.rs L190-L273](https://docs.rs/crate/libsqlite3-sys/0.40.0/source/build.rs#190)).
  Cargo feature unification applies it to sqlx's `libsqlite3-sys`. The same FTS5 and JSON
  compile flags apply.
- sqlx always sends `key` first and has ordering slots for the other `cipher_*` pragmas
  ([options/mod.rs L127-L164](https://github.com/transact-rs/sqlx/blob/30f4eae0793ecaafbf6808623c84ff57e8001222/sqlx-sqlite/src/options/mod.rs#L127-L164)).
  Use a **raw 256-bit key**, `PRAGMA key = "x'<64 hex chars>'"`, to skip PBKDF2 on every
  pooled connection. The key is random and lives in the keyring item `db-key` (§3.5).
- **Verified 2026-12-03 with a throwaway probe build** (`sqlx 0.9` with `default-features =
  false` and `runtime-tokio, sqlite-bundled, migrate, macros`, plus `libsqlite3-sys` with
  `bundled-sqlcipher`, built inside `nix-shell -p pkg-config openssl`):
  - `PRAGMA cipher_version` returns `4.20.0 community` on SQLite `3.54.1`.
  - `SqliteConnectOptions::pragma("key", "\"x'<64 hex>'\"")` opens and creates the database.
  - The file has no `SQLite format 3` header.
  - Opening it without the key fails at the first query with `(code: 26) file is not a
    database`.
  - Reopening with the key returns the rows.
  - FTS5 `tokenize = 'trigram'` matches Japanese text (`MATCH '東京タワ'`).
  - **Caveat (resolved 2026-12-08):** this was a dev-only probe in a throwaway project under `/tmp`.
    The workspace manifest changes in §11 are now applied (issue #5), and
    `crates/line-service/tests/sqlcipher.rs` repeats the check in the workspace: a keyed
    database answers `PRAGMA cipher_version`, has no `SQLite format 3` header and cannot be
    read without the key.

Trade-offs considered (for the record):

| | Plain SQLite (0600) | SQLCipher (key in keyring) |
|---|---|---|
| Protects against stolen disk, backups, other-user reads | only with full-disk encryption | yes |
| Protects against same-user malware | no | no (it can query the keyring) |
| FTS index of decrypted E2EE text | plaintext on disk | encrypted (shadow tables are in the same file) |
| Cost | none | OpenSSL link (already present via native-tls); ~5–15 % I/O overhead **[UNVERIFIED]**; `sqlx prepare` still works on an unencrypted dev DB **[INFERENCE]** |
| Retrofit later | needs a `sqlcipher_export()` migration | — |

**Decision rationale:** LINE E2EE exists so that plaintext is not stored on servers. A
desktop client that wrote decrypted Letter Sealing messages and their trigram index to disk
in plaintext would weaken that, and retrofitting encryption is harder than starting with it.

Operational consequences:
- The daemon cannot open the DB until the keyring is unlocked (§3.7). It reports
  `NeedsKeyringUnlock` over IPC and only then runs migrations and sends `READY=1`.
- Losing the `db-key` item makes the local history unreadable. Recovery is a fresh login
  and re-sync from the server (no history beyond what LINE re-delivers).
- Development: `cargo sqlx prepare` runs against an unencrypted dev DB built from the same
  migrations **[INFERENCE]**; Nix builds use `SQLX_OFFLINE=true` (§4.2).

---

## 5. Daemon process model and systemd

### 5.1 Units (proposal)

`io.github.haruki_nikaidou.Line4Linux.Daemon.socket`:

```ini
[Unit]
Description=line4linux daemon socket

[Socket]
ListenStream=%t/io.github.haruki_nikaidou.Line4Linux/daemon.sock
SocketMode=0600
DirectoryMode=0700
RemoveOnStop=yes

[Install]
WantedBy=sockets.target
```

`io.github.haruki_nikaidou.Line4Linux.Daemon.service` (same base name as the socket, so
socket activation finds it without `Service=`):

```ini
[Unit]
Description=line4linux background service
Requires=io.github.haruki_nikaidou.Line4Linux.Daemon.socket
After=io.github.haruki_nikaidou.Line4Linux.Daemon.socket graphical-session.target
PartOf=graphical-session.target
StartLimitIntervalSec=60
StartLimitBurst=5

[Service]
Type=notify
NotifyAccess=main
ExecStart=%h/.nix-profile/bin/line-daemon   # packaging fills the real path
Restart=on-failure
RestartSec=3s
TimeoutStopSec=10s
# --- hardening that works in user units without user namespaces ---
NoNewPrivileges=yes
LockPersonality=yes
RestrictRealtime=yes
RestrictSUIDSGID=yes
SystemCallArchitectures=native
SystemCallFilter=@system-service
SystemCallErrorNumber=EPERM
RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6 AF_NETLINK
# MemoryDenyWriteExecute=yes  -> see note (inherited by children)
# --- namespace-based options: implicitly enable PrivateUsers= in user units ---
# ProtectSystem=strict / ProtectHome=read-only + ReadWritePaths=%h/.local/share/line4linux ...
# PrivateTmp=yes

[Install]
WantedBy=graphical-session.target
```

Notes and evidence:
- **`Type=notify`.** Send `READY=1` (`sd_notify::notify(&[NotifyState::Ready])`) after
  migrations have run and the IPC listener is accepted. `sd-notify` 0.5 also exposes
  `listen_fds()` for socket activation and watchdog helpers
  ([docs.rs sd-notify 0.5.0](https://docs.rs/sd-notify/0.5.0/sd_notify/)).
- **Mount and namespace sandboxing in user units.** Many options (`RootDirectory=`,
  `ProtectSystem=`, `PrivateTmp=` and others) implicitly enable `PrivateUsers=`, which
  "requires unprivileged user namespaces support to be enabled in the kernel"
  ([systemd.exec, systemd 262 man page](https://www.freedesktop.org/software/systemd/man/latest/systemd.exec.html)).
  NixOS allows unprivileged user namespaces by default **[UNVERIFIED for every kernel
  config]**. Treat these options as optional and test them.
- **`AF_NETLINK`.** glibc `getaddrinfo` (with `AI_ADDRCONFIG`) uses netlink, so dropping
  it can break DNS **[INFERENCE]**.
- **`MemoryDenyWriteExecute`.** The GUI, if spawned *as a child* of the daemon, inherits
  seccomp, `NoNewPrivileges` and MDWE. MDWE can break JIT-using GPU/software renderers
  (llvmpipe) **[INFERENCE]**. This is one reason to launch the GUI through systemd rather
  than `fork` (§7.7).
- **Environment.** User services get `DBUS_SESSION_BUS_ADDRESS` from the user manager.
  `WAYLAND_DISPLAY`/`DISPLAY` exist only if the compositor imported them. On wlroots
  compositors this is the user's job (NixOS sway snippet, UWSM, or niri's own unit; §2.1).
  The daemon itself needs no display variables, but the GUI it launches (§7.6) and the
  keyring prompter (§2.1) do.

### 5.2 Why socket activation (and not `Type=dbus` + D-Bus activation)

| Mechanism | Single instance | On-demand start | Fits our IPC |
|---|---|---|---|
| **Socket activation** (`.socket` + `listen_fds()`) | yes: systemd owns the socket, one service instance | yes, the first GUI `connect()` starts the daemon; no race | yes (UDS, §6) |
| D-Bus activation (`Type=dbus`, `BusName=`, `~/.local/share/dbus-1/services/<name>.service` with `SystemdService=`) | yes, via name ownership | yes | only if IPC is D-Bus |
| XDG autostart only | no (needs a lock) | no | — |

D-Bus service file, if we ever expose a D-Bus API:

```ini
[D-BUS Service]
Name=io.github.haruki_nikaidou.Line4Linux.Daemon
Exec=/path/to/line-daemon
SystemdService=io.github.haruki_nikaidou.Line4Linux.Daemon.service
```

### 5.3 Single-instance guarantees (belt and braces)

1. Under systemd: the socket unit ensures there is one listener and one service.
2. Always, including non-systemd setups and manual `line-daemon` runs: take
   `flock(LOCK_EX|LOCK_NB)` on `$XDG_RUNTIME_DIR/io.github.haruki_nikaidou.Line4Linux/daemon.lock`. If the lock is
   held, exit with a clear message. Also open the DB only after taking the lock.
3. Without systemd, when `connect()` fails with `ENOENT`/`ECONNREFUSED`, the GUI spawns
   `line-daemon --spawned-by-gui` detached (`setsid`) and retries with backoff. The daemon
   then `bind`s the socket itself.
4. Single GUI instance: the first `line-gui` holds `flock(LOCK_EX|LOCK_NB)` on
   `$XDG_RUNTIME_DIR/io.github.haruki_nikaidou.Line4Linux/gui.lock` while it runs. A second
   `line-gui` cannot take it, so it connects to the daemon, sends
   `ActivateGui { token, chat }` (its `XDG_ACTIVATION_TOKEN` and `--open-chat`) and exits. The
   daemon forwards it to the GUI connections as `Event::Activate`. The lock is needed: the
   daemon's client count alone cannot decide, because two GUIs started together (a double
   click on a launcher) would each see the other connected and both exit (as built, 2026-12-10).

### 5.4 Autostart

- **Primary (systemd):** `WantedBy=graphical-session.target` plus `PartOf=`, so the daemon
  starts at login and stops at logout. The 「ログイン時に起動」 setting maps to
  `systemctl --user enable/disable io.github.haruki_nikaidou.Line4Linux.Daemon.service`, called over D-Bus with
  `org.freedesktop.systemd1.Manager.EnableUnitFiles`/`DisableUnitFiles` through zbus.
  `graphical-session.target` is reached on Sway/Hyprland/niri only with systemd
  integration (NixOS `programs.sway` config.d snippet, `programs.hyprland.withUWSM`, or
  `niri.service`; §2.1). Otherwise use the fallback below.
- **Fallback (no systemd / no graphical-session.target):** write
  `$XDG_CONFIG_HOME/autostart/io.github.haruki_nikaidou.Line4Linux.Daemon.desktop` with `Exec=line-daemon`. The flock handles
  duplicates. On systemd desktops, `systemd-xdg-autostart-generator` turns such files into
  `app-…@autostart.service` units
  ([man page](https://www.freedesktop.org/software/systemd/man/latest/systemd-xdg-autostart-generator.html)).
  **Do not install both**, or the second start becomes a no-op that logs an error.
- **Flatpak:** use `org.freedesktop.portal.Background.RequestBackground` with
  `autostart=true` ([portal doc](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Background.html)).

As built in `app/line-daemon/src/autostart.rs` (2026-12-10). The daemon applies
`Settings::autostart` at start-up and whenever it changes:

- It asks the user manager on the session bus for `GetUnitFileState` of the service unit. If
  that answers, it calls `EnableUnitFiles([unit], runtime=false, force=false)` or
  `DisableUnitFiles([unit], false)` when the state differs, then `Reload` when the call reports
  changes (what `systemctl --user enable` does), and removes an XDG entry an earlier run wrote.
- No session bus, no `org.freedesktop.systemd1` on it (`ServiceUnknown`), or a unit file systemd
  does not have (`org.freedesktop.DBus.Error.FileNotFound`, "No such file or directory": observed
  with `dbus-send` against systemd 262.2 on NixOS, 2026-12-10) means the XDG entry instead. Its
  `Exec=line-daemon` relies on `PATH`, because a Nix store path changes with every upgrade.
  `desktop-file-validate` (desktop-file-utils) accepts the entry.
- The method signatures match systemd 262.2's introspection data: `GetUnitFileState(s) → s`,
  `EnableUnitFiles(asbb) → ba(sss)`, `DisableUnitFiles(asb) → a(sss)`, `Reload()`.
- **Units installed by Nix are "linked" unit files to `EnableUnitFiles`.** systemd classifies a
  unit file in the search path that is a symlink leading out of the search path as linked
  ([`unit_file_load_or_readlink`](https://github.com/systemd/systemd/blob/63511d7283d7d0e2a2fc28075481afaf1a7be8f5/src/shared/install.c#L1506-L1537)),
  follows it to the final target, and, because that target is outside the search path, links
  the unit itself into the config directory as well
  ([`install_info_symlink_link`](https://github.com/systemd/systemd/blob/63511d7283d7d0e2a2fc28075481afaf1a7be8f5/src/shared/install.c#L2137-L2164)).
  NixOS (`/etc/systemd/user/<unit>`) and Home-Manager (`~/.local/share/systemd/user/<unit>`)
  both install units as symlinks into `/nix/store`. Observed 2026-12-11 in a NixOS VM test
  (systemd 262.2, both modules of §9.4): enabling created
  `~/.config/systemd/user/graphical-session.target.wants/<unit>` **and**
  `~/.config/systemd/user/<unit>`, both pointing at the package's store path. The second link
  outranks the installed unit (on NixOS `FragmentPath` became that link), so after an upgrade
  the service would keep starting the old package, and after a garbage collection it would
  dangle. The daemon therefore removes a same-name link that its `EnableUnitFiles` call reports
  creating. The unit stays enabled: systemd adds `.wants` dependencies by the link's name and
  never opens its target
  ([`process_deps`](https://github.com/systemd/systemd/blob/63511d7283d7d0e2a2fc28075481afaf1a7be8f5/src/core/load-dropin.c#L27-L107)),
  and `GetUnitFileState` and `DisableUnitFiles` match the link by the target's file name
  ([`find_symlinks_in_directory`](https://github.com/systemd/systemd/blob/63511d7283d7d0e2a2fc28075481afaf1a7be8f5/src/shared/install.c#L871-L959)),
  so a `.wants` link to an old store path still counts as enabled and is still removed.
- The demo daemon applies the setting too (owner decision, 2026-12-10), so a first
  `line-daemon --demo` run turns autostart on (the default).

---

## 6. IPC between `line-daemon` and `line-gui`

### 6.1 Options

| | **zbus 6 on the session bus** | **UDS + length-delimited serde frames** | **Varlink (`zlink` 0.9)** |
|---|---|---|---|
| Transport | dbus-broker/dbus-daemon relays every message | direct socket, no broker | direct UDS |
| Signals / pub-sub | native (signals, match rules) | own `Event` frames | `more` replies (streaming) |
| Large payloads (history pages, thumbnails) | ok up to 128 MiB/message, but copied through the broker and marshalled as D-Bus types | best; or pass file paths or fds (`SCM_RIGHTS`) | JSON; fd passing supported |
| Who can see traffic | **any same-user process can monitor the session bus** (`busctl --user monitor`) and see decrypted message text | only the peers on the socket | same as UDS |
| Peer auth | the bus knows sender credentials (`GetConnectionCredentials`) | `SO_PEERCRED` (`tokio::net::UnixStream::peer_cred()` → uid/gid/pid) | same as UDS |
| Activation / single instance | D-Bus activation | systemd socket activation | systemd socket activation |
| Maturity | zbus 6.6 (6.0 shipped 2026-10-16) | tokio + tokio-util 0.7 + postcard 1.2: all stable | 0.x (0.7 → 0.9 in about 3 months) |
| Debugging | `busctl`, d-spy | needs our own `line-daemon ctl` tool | `varlinkctl` |
| Tokio fit | built on a Tokio runtime when the `tokio` feature is on ([connection.md L128-L159](https://github.com/z-galaxy/zbus/blob/344a8963c84f12a28196531f15547aeed1f68008/book/src/connection.md#L128-L159)) | native | `tokio` feature |

zbus 6 notes, for the D-Bus clients we keep anyway (notifications, keyring, systemd,
badge):
- 6.0 **removed the blocking API** and replaced `async-io` with `default-rt` (zruntime)
  ([CHANGELOG L249-L270](https://github.com/z-galaxy/zbus/blob/344a8963c84f12a28196531f15547aeed1f68008/zbus/CHANGELOG.md#L249-L270)).
- With both `tokio` and `default-rt` enabled, a connection built inside a Tokio runtime
  runs on Tokio, so feature unification no longer panics as it did in zbus 5.
- The `tokio` feature no longer enables Tokio's `fs`, `io-util`, `process` or
  `rt-multi-thread` features
  ([upgrading-to-6.md L70-L72](https://github.com/z-galaxy/zbus/blob/344a8963c84f12a28196531f15547aeed1f68008/book/src/upgrading-to-6.md#L70-L72)).
  We use `tokio/full`, so this does not affect us.

Encoding choice for the UDS option:

| Encoding | Notes |
|---|---|
| `postcard` 1.2 | compact, fast, serde. Not self-describing, so **both binaries must share the exact `line-ipc` version**; check it in the handshake. 2.0 is at rc. |
| JSON (`serde_json`) | debuggable, about 3–5× larger **[INFERENCE]**. Good for a `--debug-ipc` mode. |
| `bincode` 3.0.0 | **unusable** (`compile_error!` tombstone, §1). |

### 6.2 Decision (resolved 2026-12-03): UDS + `LengthDelimitedCodec` + postcard (crate `line-ipc`)

Reasons:
- Decrypted E2EE plaintext never crosses the shared session bus.
- No broker hop for history pages and thumbnails.
- It matches systemd socket activation.
- Every piece is stable (tokio, tokio-util, postcard 1.x).
- We still use zbus 6 for the *outward* desktop APIs (notifications, keyring through oo7,
  systemd, badge).

Protocol sketch:

```
socket: $XDG_RUNTIME_DIR/io.github.haruki_nikaidou.Line4Linux/daemon.sock   (dir 0700, socket 0600)
frame:  u32 big-endian length | postcard(Frame)    (tokio_util::codec::LengthDelimitedCodec,
                                                     max_frame_length = 16 MiB)
accept: peer_cred().uid() == getuid()  else close

enum Frame {
  Hello   { proto: u32, build: String, client: ClientKind },     // GUI -> D; must be first
  Welcome { proto: u32, daemon_state: DaemonState, snapshot_seq: u64 }, // D -> GUI
  Req     { id: u64, body: Request },                            // GUI -> D
  Resp    { id: u64, body: Result<Response, IpcError> },         // D -> GUI
  Event   { seq: u64, body: Event },                             // D -> GUI (push)
}
Request  = ListChats | LoadHistory{chat, before: Option<Cursor>, limit: u16}
         | Send{chat, client_msg_id: Uuid, content} | MarkRead{chat, upto}
         | FetchMedia{attachment_id, variant: Thumb|Full} | Search{query, chat?}
         | Login{..} | Logout | ActivateGui{token} | UnlockKeyring | ...
Event    = MessageUpserted{..} | ChatUpdated{..} | ReadMarker{..} | SyncState{..}
         | LoginStep{..} | NeedsKeyringUnlock | Activate{token, chat?} | ResyncRequired
```

- **Handshake:** if `proto` differs, the daemon replies `Welcome` with an error and closes.
  The GUI tells the user to restart (an update installed only one binary).
- **History streaming:** cursor-based pages of 50 messages (`before = (created_time,
  rowid)`). Large lists use multiple `Resp` frames with `more: bool` in the response
  **[proposal]**.
- **Media:** the daemon downloads (and E2EE-decrypts) into the cache dir and returns a
  *path*. GUI and daemon run as the same uid, so the GUI reads the file directly. This
  avoids pushing megabytes through IPC. If we later need sandbox separation, switch to fd
  passing (`SCM_RIGHTS`).
- **Backpressure:** each GUI connection gets a bounded `tokio::sync::mpsc` (e.g. 1024
  events). On overflow, drop the queue, send `ResyncRequired`, and let the GUI reload the
  visible state with `Req`s. Requests are bounded by `limit` and by the GUI awaiting
  responses. Events carry `seq` so the GUI can detect gaps.
- **Auth beyond uid:** none. Same-uid processes are inside the trust boundary, just as
  with the keyring (§3.1).
- **Should the GUI read SQLite directly?** That would make scrolling faster, but it would
  need the DB key, would couple the schema to two binaries, and would introduce WAL reader
  issues. Do not do it in the MVP. It can be revisited with a read-only connection if IPC
  paging is too slow **[INFERENCE]**.

---

## 7. Notifications, tray, unread badge, raising the GUI

### 7.1 `org.freedesktop.Notifications` (spec 1.3, 2024-08-18)

- **Methods:** `GetCapabilities() → as`,
  `Notify(app_name s, replaces_id u, app_icon s, summary s, body s, actions as, hints a{sv}, expire_timeout i) → u`,
  `CloseNotification(u)`, `GetServerInformation()`.
- **Signals:** `NotificationClosed(id u, reason u)` (1 expired, 2 dismissed, 3 closed by
  call, 4 undefined), `ActionInvoked(id u, action_key s)`, and
  **`ActivationToken(id u, token s)`**, which is "emitted before a ActionInvoked signal"
  and carries an X11 startup ID or a Wayland xdg-activation token. Clients must not rely on
  it ([protocol](https://specifications.freedesktop.org/notification/latest/protocol.html)).
- **Hints we use:**
  - `desktop-entry` = `io.github.haruki_nikaidou.Line4Linux` (the `.desktop` file name without the suffix)
  - `category` = `im.received`
  - `urgency` (byte)
  - `image-data`/`image-path` for avatars
  - `sound-name` = `message-new-instant`
  - `x-gnome-privacy-scope`?, `resident`, `transient`

  ([hints](https://specifications.freedesktop.org/notification/latest/hints.html)).
- **Action key `default`** means a click on the notification body.

Server behaviour (sources read 2026-12-03):

| | GNOME Shell (main `e793471`) | KDE Plasma (KNotifications `a99b23e`, plasma notification server) |
|---|---|---|
| Capabilities | `actions`, `body`, `body-markup`, `icon-static`, `persistence`, `sound` ([notificationDaemon.js L282-L293](https://gitlab.gnome.org/GNOME/gnome-shell/-/blob/e79347180b3b4643e7d633ef0cc7fa5452d4e502/js/ui/notificationDaemon.js#L282-293)) | standard set plus **`inline-reply`** |
| `ActivationToken` | emitted ([L318-L322](https://gitlab.gnome.org/GNOME/gnome-shell/-/blob/e79347180b3b4643e7d633ef0cc7fa5452d4e502/js/ui/notificationDaemon.js#L318-322)) | emitted (KNotifications consumes it: [notifybypopup.cpp L33](https://invent.kde.org/frameworks/knotifications/-/blob/a99b23e6820140f211a921e0ed89adfe72f7e161/src/notifybypopup.cpp#L33)) |
| Inline reply | **not supported** over the fdo API | action key `inline-reply` + hints `x-kde-reply-placeholder-text`, `x-kde-reply-submit-button-text`, `x-kde-reply-submit-button-icon-name`; reply arrives as signal **`NotificationReplied(id u, text s)`** ([notifybypopup.cpp L37, L153, L240-L254](https://invent.kde.org/frameworks/knotifications/-/blob/a99b23e6820140f211a921e0ed89adfe72f7e161/src/notifybypopup.cpp#L240-254)) |

Plan:
- Call `GetCapabilities()` once and cache the result.
- If it contains `inline-reply` (KDE Plasma, and **swaync** on the owner's wlroots
  setup; §2.1), add the `inline-reply` action with
  `x-kde-reply-placeholder-text = "返信…"` and handle `NotificationReplied` as a `Send`.
- If it contains `actions` (mako, dunst, swaync, GNOME, KDE), offer `default` (open the
  chat) and `mark-read` (「既読にする」). LINE shows the sender "既読" for it; the owner
  decided on 2026-12-08 to always offer it.
- With dunst, users trigger actions with the middle click by default (§2.1); the body
  must make sense without any action.
- Replace per-chat notifications with `replaces_id` to avoid floods.

### 7.2 Flatpak: `org.freedesktop.portal.Notification` v2

- `AddNotification(id s, a{sv})` with `category = "im.received"` and buttons with
  `purpose = "im.reply-with-text"`.
- The reply text comes as the extra parameter of the exported action or of `ActionInvoked`.
- The portal passes an `activation-token` when it activates actions.

([portal doc](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Notification.html);
frontend constant at
[xdg-desktop-portal `61d620f`](https://github.com/flatpak/xdg-desktop-portal/tree/61d620f0728a8d77ae241d4c3c33213f1340b692)).
`xdg-desktop-portal-kde` (master `8cdc9bd`) contains no notification backend or
`reply-with-text` handling, and GNOME Shell's daemon has no reply code. Whether any desktop
renders `im.reply-with-text` today is therefore **[UNVERIFIED]**. This only matters if we
ship a Flatpak.

### 7.3 Crate choice: our own zbus 6 proxy, not `notify-rust`

`notify-rust` 4.19 only listens for `ActionInvoked` and `NotificationClosed`, and
`unwrap()`s the session connection
([zbus_rs.rs L117-L176](https://github.com/hoodie/notify-rust/blob/67a27808c2a6bd0e972529dc8ea162b271639c3f/src/xdg/zbus_rs.rs#L117-L176)).
It has no `ActivationToken` and no `NotificationReplied`. We need both. A hand-written
zbus 6 proxy is about 60 lines:

```rust
#[zbus::proxy(interface = "org.freedesktop.Notifications",
              default_service = "org.freedesktop.Notifications",
              default_path = "/org/freedesktop/Notifications")]
trait Notifications {
    fn get_capabilities(&self) -> zbus::Result<Vec<String>>;
    fn notify(&self, app_name: &str, replaces_id: u32, app_icon: &str, summary: &str,
              body: &str, actions: &[&str],
              hints: std::collections::HashMap<&str, zbus::zvariant::Variant<'_>>,
              expire_timeout: i32) -> zbus::Result<u32>;
    fn close_notification(&self, id: u32) -> zbus::Result<()>;
    #[zbus(signal)] fn action_invoked(&self, id: u32, action_key: String) -> zbus::Result<()>;
    #[zbus(signal)] fn activation_token(&self, id: u32, activation_token: String) -> zbus::Result<()>;
    #[zbus(signal)] fn notification_closed(&self, id: u32, reason: u32) -> zbus::Result<()>;
    #[zbus(signal)] fn notification_replied(&self, id: u32, text: String) -> zbus::Result<()>; // KDE
}
```

(zbus 6 renamed `Value` to `Variant`
([CHANGELOG L281](https://github.com/z-galaxy/zbus/blob/344a8963c84f12a28196531f15547aeed1f68008/zbus/CHANGELOG.md#L281)).
Check the exact type paths against zbus 6.6 docs when implementing.) Signals go to the
connection that called `Notify`, so the **daemon** must own the notifications. They then
keep working while the GUI is closed.

Privacy: the notification body is visible to anything that monitors the session bus, and
it appears on the lock screen. Add a setting 「通知に本文を表示しない」 that sends only the
sender name.

### 7.4 Tray: `ksni` 0.3 (StatusNotifierItem)

- Implement `ksni::Tray`: `id`, `title`, `icon_name`/`icon_pixmap`, `status()`
  (`Active` or `NeedsAttention` for unread), `tool_tip`, `activate()` (left click → open
  GUI), and `menu()` (開く / 通知を一時停止 / 終了). The full trait list is in
  [src/lib.rs L93-L344](https://github.com/iovxw/ksni/blob/334cc0571a2e705d5fc16cedb19226f583dfb0ec/src/lib.rs#L93-L344).
  Usage is `tray.spawn().await` → `Handle::update(|t| …)`
  ([README L10-L117](https://github.com/iovxw/ksni/blob/334cc0571a2e705d5fc16cedb19226f583dfb0ec/README.md#L10-L117)).
- **Owner's desktop (wlroots):** the tray appears only if the bar hosts one (Waybar
  `tray` module; §2.1). **GNOME** has no SNI host either and needs the AppIndicator
  extension (`environment.systemPackages = [ pkgs.gnomeExtensions.appindicator ];`,
  [NixOS wiki: GNOME](https://wiki.nixos.org/wiki/GNOME);
  [extension](https://github.com/ubuntu/gnome-shell-extension-appindicator)). Without a
  host, `spawn()` fails because there is no `org.kde.StatusNotifierWatcher`.
  `assume_sni_available(true)` routes that to `Tray::watcher_offline()` instead
  ([lib.rs L236-L253, L497-L513](https://github.com/iovxw/ksni/blob/334cc0571a2e705d5fc16cedb19226f583dfb0ec/src/lib.rs#L236-L513)).
  It also lets the tray appear when Waybar starts after the daemon. **The daemon must work
  without a tray** and should not be quit-only-from-tray.
- Because the LauncherEntry badge is invisible on wlroots (§2.1), the tray is the unread
  indicator: `status()` = `NeedsAttention` when unread > 0, and the count in
  `title()`/`tool_tip()` (e.g. 「未読 12件」).
- **zbus 5 vs 6:** ksni 0.3.8 depends on **zbus 5** with its `tokio` feature, while oo7 and
  our own code use zbus 6. Both compile; they are separate crates and connections. The
  zbus 5 Tokio-unification panic described in ksni's README only applies if another crate
  in the tree uses *zbus 5* without `tokio` and runs its own executor
  ([README L136-L150](https://github.com/iovxw/ksni/blob/334cc0571a2e705d5fc16cedb19226f583dfb0ec/README.md#L136-L150)).
  The `keyring` v1 store would introduce exactly that (zbus 5 `default-rt` path), which is
  one more reason to prefer oo7.
- Flatpak: `disable_dbus_name(true)`, because the sandbox cannot own
  `org.kde.StatusNotifierItem-PID-ID`
  ([lib.rs L466-L474](https://github.com/iovxw/ksni/blob/334cc0571a2e705d5fc16cedb19226f583dfb0ec/src/lib.rs#L466-L474)),
  plus `--talk-name=org.kde.StatusNotifierWatcher`.
- **Checked against Waybar (2026-12-10).** nixpkgs Waybar 0.16.0 with its shipped `style.css` and a
  `tray` module, under headless Sway 1.12 on a private session bus, with `line-daemon --demo`
  ([architecture overview](../architecture/README.md#as-built-appline-daemon)). Observed: the item
  registers and shows the pixmap; `NeedsAttention` gets the red background of the shipped
  `#tray > .needs-attention` rule; title and tooltip follow the unread total as messages arrive and
  chats are read; a left click calls `Activate`, the right-click menu is drawn from dbusmenu and its
  checkmark follows `toggle-state`. Waybar sent **no** `ProvideXdgActivationToken`, so a tray click
  carries no token there (the GUI starts or is raised without one, as with dunst in §7.6). With no
  bar running, ksni reports the missing watcher to `watcher_offline` and the daemon serves on; a
  Waybar started later picks the item up.

### 7.5 Unread badge: `com.canonical.Unity.LauncherEntry`

Emit a signal (no name ownership needed):

```
path      /com/canonical/unity/launcherentry/<any stable number>
interface com.canonical.Unity.LauncherEntry
member    Update(s app_uri, a{sv} properties)
app_uri   "application://io.github.haruki_nikaidou.Line4Linux.desktop"
props     "count" → int64, "count-visible" → bool  (also "progress" d, "progress-visible" b, "urgent" b)
```

Observed from Telegram Desktop, and consumed by Plasma's task manager
(`SmartLauncherBackend::setupUnity`)
([Reion Wong, 2023](https://reionwong.github.io/posts/kde/kde-badge)). It is also shown by
Ubuntu Dock and Dash-to-Dock. Vanilla GNOME Shell shows nothing **[INFERENCE]**, and on the
owner's wlroots desktop nothing consumes it (§2.1), so the tray carries the unread state
(§7.4). The signal is cheap, so emit it anyway. The `app_uri` must match the installed
`.desktop` file name (`share/applications/io.github.haruki_nikaidou.Line4Linux.desktop`).
The daemon emits it on every unread-total change. Send `count-visible=false`
at 0.

### 7.6 Raising the GUI from a notification click

```
user clicks notification
  └─ server → daemon: ActivationToken(id, TOKEN)   (mako, swaync, GNOME, KDE; not dunst)
  └─ server → daemon: ActionInvoked(id, "default")
daemon:
  if a GUI is connected:  send Event::Activate{ token: TOKEN, chat }      (IPC)
      GUI: window.activate_with_token(TOKEN)  → xdg_activation_v1.activate(token, surface)
  else:  start GUI with XDG_ACTIVATION_TOKEN=TOKEN (and --open-chat <id>)
      via systemd transient unit (StartTransientUnit / `systemd-run --user --collect
      --unit=app-io.github.haruki_nikaidou.Line4Linux-<rand>.service --setenv=XDG_ACTIVATION_TOKEN=… line-gui`)
      GUI (gpui-ce) consumes XDG_ACTIVATION_TOKEN at startup and activates its first window
```

On wlroots the compositor decides what happens with the token. Sway and Hyprland by default
only mark the window urgent; niri focuses it (§2.1). On X11 (best-effort) the token is a
startup ID and focus is not guaranteed.

- gpui-ce **main** has `Window::activate_with_token(&str) -> bool`
  ([window.rs L6783-L6796](https://github.com/gpui-ce/gpui-ce/blob/150633ad50feab986d737c6b097c4aa2f8978fd6/crates/gpui/src/window.rs#L6783-L6796)).
  It also reads `XDG_ACTIVATION_TOKEN` from the environment at Wayland startup, removes it
  from the environment, and activates the first surface
  ([client.rs L204-L214, L442-L450](https://github.com/gpui-ce/gpui-ce/blob/150633ad50feab986d737c6b097c4aa2f8978fd6/crates/gpui_linux/src/linux/wayland/client.rs#L204-L450)).
  The **0.3.0 release** has both as well: `activate_with_token` in
  [window.rs L8461-L8470](https://docs.rs/crate/gpui-ce/0.3.0/source/src/window.rs#8461-8470) and the
  start-up token in
  [gpui_ce_linux wayland/client.rs L208-L216](https://docs.rs/crate/gpui_ce_linux/0.3.0/source/src/linux/wayland/client.rs#208-216)
  (checked 2026-12-09; `line-gui` builds against it and calls `activate_with_token`; see also
  [gpui-ce.md](gpui-ce.md)). Re-checked 2026-12-10 under headless Sway 1.12 with mako: with no GUI,
  a click started `line-gui --open-chat` on the clicked chat; with a GUI connected, a click and a
  second `line-gui --open-chat <chat>` (with an `XDG_ACTIVATION_TOKEN`) switched the running
  window to the chat, and the second process exited after forwarding (§5.3).
- Launching through a transient systemd **service** (not `--scope`) means the GUI is forked
  by systemd. It does not inherit the daemon's seccomp, MDWE or NoNewPrivileges, and it
  gets the manager's imported `WAYLAND_DISPLAY` **[INFERENCE]**. On X11 the token is a
  startup ID (`DESKTOP_STARTUP_ID`). Window focus there is best-effort.

### 7.7 Checked against mako, dunst and swaync (2026-12-09)

The daemon's notifications (as built: [architecture overview](../architecture/README.md#as-built-appline-daemon))
were run against each server with its built-in default configuration, under headless Sway 1.12 on a
private session bus, with `line-daemon --demo` and `dbus-monitor` (nixpkgs builds of mako 1.11.0,
dunst 1.13.2 and SwayNotificationCenter 0.12.6). Observed:

| | mako 1.11.0 | dunst 1.13.2 | swaync 0.12.6 |
|---|---|---|---|
| `GetCapabilities` | `body`, `body-markup`, `actions`, `icon-static`, `x-canonical-private-synchronous`, `x-dunst-stack-tag` | `actions`, `body`, `body-hyperlinks`, `icon-static`, `synchronous`, `private-synchronous`, `x-canonical-private-synchronous`, `x-dunst-stack-tag`: **no `body-markup`**, so the body is sent unescaped | `actions`, `body`, `body-markup`, `body-images`, `persistence`, `synchronous`, `private-synchronous`, `x-canonical-private-synchronous`, `inline-reply` |
| Popup | summary and body; actions are listed by `makoctl list` | `(A)` before the summary marks actions | 「既読にする」 button; the reply field (placeholder 「返信…」) appears only with `"notification-inline-replies": true` in its `config.json` (the shipped default is `false`) |
| Click on the body | left click: `ActivationToken`, `ActionInvoked(default)`, `NotificationClosed(reason 2)` | **middle** click: `ActionInvoked(default)` without a token; left click only closes | `ActivationToken`, `ActionInvoked(default)` |
| 「既読にする」 | `makoctl invoke -n <id> mark-read` (no token, as §2.1 says) | not exercised (dunst's action menu runs `dmenu`) | the button; swaync also sends an `ActivationToken` first |
| Inline reply | — | — | `NotificationReplied(id, text)`, then `NotificationClosed` |
| Expiry | none | 10 s | `timeout` from its config |

Results: with no GUI running, a click started `line-gui --open-chat` on the clicked chat (mako);
with a GUI connected, a click raised it and switched to the chat (all three); 「既読にする」 sent the
read receipt and the daemon then closed the notification (mako, swaync); the inline reply arrived
in the chat as our message (swaync); a new message in the muted demo group showed nothing; the GUI
reported its focus whenever its window became active or inactive. Whether the compositor focuses
the window for the token depends on the settings in §2.1 and was not judged in the headless session;
on the owner's niri desktop a notification click focuses the window (owner check, 2026-12-09).

---

## 8. Networking and crypto build dependencies

### 8.1 reqwest 0.13 (verified at v0.13.5)

[`Cargo.toml` L39-L77](https://github.com/seanmonstar/reqwest/blob/de55373434f07f42926599dbb5a88550d8e55112/Cargo.toml#L39-L77):

```
default      = ["default-tls", "charset", "http2", "system-proxy"]
default-tls  = ["rustls"]                      # 0.13: rustls (aws-lc) is the default TLS
http2        = ["dep:h2", "hyper/http2", "hyper-util/http2", "hyper-rustls?/http2"]
native-tls   = ["__native-tls", "__native-tls-alpn"]   # ALPN now included
gzip/brotli/zstd/deflate = tower-http decompression-*
json         = ["dep:serde", "dep:serde_json"]
stream       = ["tokio/fs", "dep:futures-util", "dep:tokio-util", ...]
query / form = serde_urlencoded               # now opt-in
```

0.13.0 breaking changes:
- rustls is the default.
- `rustls-tls` was renamed to `rustls`.
- `native-tls` includes ALPN.
- `query` and `form` became opt-in.

0.13.2 fixed the HTTP/2 + native-tls ALPN combinations, and 0.13.4 added TLS 1.3 for
native-tls
([CHANGELOG L1-L51](https://github.com/seanmonstar/reqwest/blob/de55373434f07f42926599dbb5a88550d8e55112/CHANGELOG.md#L1-L51)).

Our entry (`default-features = false`, `native-tls`, `gzip`, `brotli`, `zstd`, `deflate`)
therefore has these gaps:

| Missing | Effect | Needed? |
|---|---|---|
| **`http2`** | client speaks **HTTP/1.1 only**, even though ALPN is compiled in | **Yes, add it.** CHRLINE uses HTTP/2 clients for API calls, OBS and sync ([api.py L77](https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/api.py#L77), [object.py L24](https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/object.py#L24), [TalkService.py L21](https://github.com/DeachSword/CHRLINE/blob/3ee320668e2da6fc04b50e2054b880e86d23434d/CHRLINE/services/TalkService.py#L21)). Whether LEGY *requires* h2 for long-polling is in [line-api.md](line-api.md). |
| `json` | no `.json()` helpers | **Yes** for the Chrome gateway surface ([chrome-gateway.md](chrome-gateway.md)) |
| `stream` | no `Response::bytes_stream()` / `Body::wrap_stream` | **Yes**: SSE receive (Chrome gateway) and streaming media up/download |
| `charset` | `.text()` assumes UTF-8 | no |
| `system-proxy` | system proxy auto-detection off | optional. Exact Linux behaviour without it is **[UNVERIFIED]** (check `HTTP(S)_PROXY` handling before release) |
| `cookies` | no cookie jar | only if the Chrome gateway needs it (see that doc) |

Recommended:

```toml
reqwest = { version = "0.13", default-features = false, features = [
    "native-tls", "http2", "gzip", "brotli", "zstd", "deflate", "json", "stream",
] }
```

### 8.2 native-tls on Linux = OpenSSL

`native-tls` 0.2.18 depends on `openssl`/`openssl-sys` plus `openssl-probe` on
non-Apple/non-Windows targets (crates.io dependency list for 0.2.18). Build needs
`pkg-config` and OpenSSL headers. In a NixOS dev shell:

```nix
nativeBuildInputs = [ pkgs.pkg-config ];
buildInputs       = [ pkgs.openssl ];    # also satisfies SQLCipher's libcrypto (§4.8)
```

At runtime, NixOS provides `/etc/ssl/certs/ca-certificates.crt`, and `openssl-probe`
finds it or uses `SSL_CERT_FILE` **[INFERENCE]**. If we wanted to drop OpenSSL, the
alternative is reqwest `rustls` (aws-lc provider). Since we already depend on aws-lc-rs,
that would remove the OpenSSL dependency (except for SQLCipher). That is an owner
decision; the workspace currently chose native-tls (see §12).

### 8.3 aws-lc-rs 1.19 / aws-lc-sys 0.47 build requirements

- A **non-FIPS** build on Linux needs a **C/C++ compiler only**. "CMake: Never required",
  "Bindgen: Never required", "Go: Never required"
  ([book requirements/linux.md L1-L39](https://github.com/aws/aws-lc-rs/blob/5d496f88b40f327e28315deecc1a5a1fd1e81e95/book/src/requirements/linux.md#L1-L39),
  [overview L8-L21](https://github.com/aws/aws-lc-rs/blob/5d496f88b40f327e28315deecc1a5a1fd1e81e95/book/src/requirements/README.md#L8-L21)).
  `fips` needs CMake + Go. We do not need FIPS.
- aws-lc-sys **auto-detects a system AWS-LC** (`AWS_LC_SYS_USE_SYSTEM=0|1`,
  `AWS_LC_SYS_SYSTEM_DIR`) and otherwise builds the vendored sources
  ([builder/main.rs L719-L760](https://github.com/aws/aws-lc-rs/blob/5d496f88b40f327e28315deecc1a5a1fd1e81e95/aws-lc-sys/builder/main.rs#L719-L760)).
  Other knobs: `AWS_LC_SYS_CMAKE_BUILDER`, `AWS_LC_SYS_NO_ASM`, `AWS_LC_SYS_CFLAGS`, …
  ([resources.md](https://github.com/aws/aws-lc-rs/blob/5d496f88b40f327e28315deecc1a5a1fd1e81e95/book/src/resources.md)).
- NixOS: inside `nix develop` with `stdenv` the vendored build just works (`cc` from
  stdenv) **[INFERENCE]**. nixpkgs is moving packaged Rust apps away from vendored aws-lc
  copies (tracking issue [nixpkgs#570938](https://github.com/NixOS/nixpkgs/issues/570938),
  opened 2026-10-06, after nixpkgs PR #537108). This reaches our own flake package too:
  nixpkgs' `cargoSetupHook` exports `AWS_LC_SYS_USE_SYSTEM=1` and, among others,
  `LIBSQLITE3_SYS_USE_PKG_CONFIG=1` unless the derivation sets `dontCargoUseSystemLibs`
  ([cargo-setup-hook.sh L94-L163](https://github.com/NixOS/nixpkgs/blob/c555305170f8bdcc9d420912c04cdf3d6d61d08c/pkgs/build-support/rust/hooks/cargo-setup-hook.sh#L94-L163),
  observed 2026-12-11: the build stopped at aws-lc-sys, "AWS_LC_SYS_USE_SYSTEM=1 requires a
  system-installed AWS-LC"). The second variable would swap the bundled SQLCipher for the
  system SQLite, so `nix/package.nix` sets `dontCargoUseSystemLibs = true` (§9.4).
- Symbol clash with OpenSSL: aws-lc-sys symbols are prefixed by default
  (`AWS_LC_SYS_NO_PREFIX` exists to turn this off), so linking both OpenSSL (native-tls)
  and AWS-LC is fine **[INFERENCE from the option's existence]**.

### 8.4 Tokio and gpui

- The daemon is pure Tokio.
- The GUI runs gpui's own executor. Its IPC client should run on a small dedicated Tokio
  runtime thread (or use runtime-agnostic I/O), with results forwarded into gpui. The
  details and the `gpui-ce` executor API are in [gpui-ce.md](gpui-ce.md).
- None of the D-Bus pieces need to live in the GUI under the architecture in §2.

---

## 9. Paths, logging, packaging

### 9.1 `dirs` 7.0.0

It exists (2026-09-05). The only v7 breaking change is Windows-only (`preference_dir` now
`RoamingAppData`) ([README changelog](https://codeberg.org/dirs/dirs-rs)). The Linux
implementation (`dirs-7.0.0/src/lin.rs`, docs.rs source:
[lin.rs](https://docs.rs/crate/dirs/7.0.0/source/src/lin.rs)):

| fn | Linux result |
|---|---|
| `data_dir()` / `data_local_dir()` | `$XDG_DATA_HOME` (if absolute) or `~/.local/share` |
| `config_dir()` | `$XDG_CONFIG_HOME` or `~/.config` |
| `cache_dir()` | `$XDG_CACHE_HOME` or `~/.cache` |
| `state_dir()` | `$XDG_STATE_HOME` or `~/.local/state` |
| `runtime_dir()` | `$XDG_RUNTIME_DIR` only, **else `None`** |
| `executable_dir()` | `$XDG_BIN_HOME` or `~/.local/bin` |

All return `Option<PathBuf>`. There are no app-specific helpers (those are in
`directories` 6.0, which we do not need).

### 9.2 Layout (proposal; XDG subdirectory name `line4linux`, runtime directory named after the App ID)

| Path | Content | Mode |
|---|---|---|
| `$XDG_DATA_HOME/line4linux/line4linux.db` (+ `-wal`, `-shm`) | messages, contacts, keys cache | dir 0700, files 0600 |
| `$XDG_DATA_HOME/line4linux/media/` | user-saved or pinned media, e.g. 「保存」 | 0700 |
| `$XDG_CACHE_HOME/line4linux/{thumbs,media,stickers,avatars}/` | evictable cache, indexed by `media_cache` | 0700 |
| `$XDG_CONFIG_HOME/line4linux/theme.toml` | GUI OKLCH palette and light/dark mode, hot-reloaded ([ui-oklch.md §5.4](ui-oklch.md#54-editable-file-format-toml)); other UI prefs get their own file when they exist | written by the user; the GUI only reads it |
| `$XDG_STATE_HOME/line4linux/logs/` | rolling file logs when not under journald | 0700 |
| `$XDG_RUNTIME_DIR/io.github.haruki_nikaidou.Line4Linux/daemon.sock`, `daemon.lock` | IPC + single instance | dir 0700 |

Cached E2EE media is decrypted plaintext on disk. Since the DB is SQLCipher (§4.8), either keep the
cache small, wipe it on logout, or store decrypted media encrypted under a key in the DB
**[proposal; owner decision]**. If `runtime_dir()` is `None` (no logind), fall back to
`$XDG_CACHE_HOME/line4linux/run/` with mode 0700 and log a warning **[INFERENCE]**.

### 9.3 Logging

- Use `tracing-subscriber` (already pinned: `env-filter`, `fmt`, `registry`) plus
  **`tracing-journald` 0.3.2** (`tracing_journald::layer()?`), which keeps fields as
  structured journal fields
  ([docs.rs](https://docs.rs/tracing-journald/0.3.2/tracing_journald/)).
- Detect the journal via `$JOURNAL_STREAM`. systemd sets it to the `dev:inode` of
  stdout/stderr, and the docs say to compare it with `fstat` of fd 1/2 rather than only
  checking that the variable is set
  ([systemd.exec "$JOURNAL_STREAM"](https://www.freedesktop.org/software/systemd/man/latest/systemd.exec.html)).
- When not under journald, write a rolling file in `$XDG_STATE_HOME/line4linux/logs/`.
- **Never log tokens, message bodies, phone numbers or E2EE material.** Add a
  `Redacted<T>` wrapper type in `line-core`.

### 9.4 Packaging

| Target | Notes |
|---|---|
| **Nix flake (primary; owner runs NixOS)** | `packages.default` via `rustPlatform.buildRustPackage` (or crane); `nativeBuildInputs = [ pkg-config ]`, `buildInputs = [ openssl ]` (native-tls and SQLCipher's libcrypto) plus gpui-ce's Wayland/X11/Vulkan/font deps ([gpui-ce.md](gpui-ce.md)); `SQLX_OFFLINE = "true"`; install `lib/systemd/user/io.github.haruki_nikaidou.Line4Linux.Daemon.{socket,service}`, `share/applications/io.github.haruki_nikaidou.Line4Linux.desktop`, icons. NixOS module: `systemd.packages = [ pkg ]` + `systemd.user.sockets."io.github.haruki_nikaidou.Line4Linux.Daemon".wantedBy = [ "sockets.target" ]`; Home-Manager alternative: `systemd.user.services`. `devShells.default` adds `sqlx-cli` and `dbus` (for `dbus-run-session` tests). |
| Flatpak (later) | keyring: oo7 picks the file backend + Secret portal automatically (§3.3); notifications: portal v2; tray: `--talk-name=org.kde.StatusNotifierWatcher` + `disable_dbus_name`; no systemd units, so the daemon is started by the GUI and Background portal autostart; socket in `$XDG_RUNTIME_DIR/app/$FLATPAK_ID/`. |
| AppImage (low priority) | must bundle or statically link OpenSSL (`native-tls-vendored` or `bundled-sqlcipher-vendored-openssl`) and cannot install systemd units; the XDG autostart fallback applies. |

As built (2026-12-11, [issue #53](https://github.com/haruki-nikaidou/line4linux/issues/53)):
`nix/package.nix`, exposed as `packages.default`, `nixosModules.default` and
`homeManagerModules.default` (both `programs.line4linux.enable`).

- `rustPlatform.buildRustPackage` with the `rust-toolchain.toml` channel (minimal profile)
  through `makeRustPlatform`, `cargoLock.lockFile` (no hash to update) and only
  `line-daemon` and `line-gui` built. The version comes from `Cargo.lock`: `Cargo.toml` uses
  TOML 1.1 multi-line inline tables, which Nix's `fromTOML` rejects.
- `dontCargoUseSystemLibs = true` keeps the bundled SQLCipher and the vendored, prefixed
  AWS-LC (§8.3). `doCheck = false`: the tests need a session bus and a keyring, and
  `scripts/check.sh` runs them.
- The dlopen'ed GUI libraries go into `line-gui`'s RUNPATH (`patchelf --add-rpath` in
  `postFixup`, after the fixup phase's shrink-rpath would have removed them), not into an
  `LD_LIBRARY_PATH` wrapper that the browser started by `xdg-open` would inherit.
- The units are installed to `lib/systemd/user` (read by NixOS `systemd.packages`) with
  `ExecStart` rewritten to the store path. nixpkgs' fixup hook moves them to
  `share/systemd/user` (read by Home-Manager `systemd.user.packages`) and leaves a symlink
  ([move-systemd-user-units.sh](https://github.com/NixOS/nixpkgs/blob/c555305170f8bdcc9d420912c04cdf3d6d61d08c/pkgs/build-support/setup-hooks/move-systemd-user-units.sh)).
- The modules enable only the socket (`sockets.target`). The service's
  `WantedBy=graphical-session.target` stays with the 「ログイン時に起動」 setting (§5.4): a
  module-made link under `/etc` could not be removed by `DisableUnitFiles`.
- Checked 2026-12-11 in a throw-away NixOS VM test (`pkgs.testers.runNixOSTest`, one node per
  module, a lingering user): the socket is listening after login, the service is not running
  until the first `connect()`, which starts it with the store `ExecStart` and gets `READY=1`, and
  the daemon then enables its own unit (「ログイン時に起動」 defaults to on). That test found the
  linked-unit link of §5.4.

---

## 10. Testing hooks (Linux-specific)

- Run keyring, notification and tray tests inside `dbus-run-session`. ksni's own tests use
  this ([README L163-L171](https://github.com/iovxw/ksni/blob/334cc0571a2e705d5fc16cedb19226f583dfb0ec/README.md#L163-L171)).
- For the keyring, start `gnome-keyring-daemon --unlock` with a known password inside the
  session, or use oo7's file backend with `Secret::random()` (the oo7 docs mention
  isolated tests). **Verified 2026-12-10** with gnome-keyring 50.0 (nixpkgs) on a private
  `dbus-daemon` (`crates/line-service/tests/keyring.rs`):
  - `gnome-keyring-daemon --foreground --components=secrets --unlock --control-directory=…`,
    with the password on stdin and `HOME`/`XDG_DATA_HOME`/`XDG_RUNTIME_DIR` in a temporary
    directory, creates the `login` collection unlocked and points the `default` alias at it.
  - Without the provider, calls to `org.freedesktop.secrets` fail with
    `org.freedesktop.DBus.Error.ServiceUnknown` (§3.8).
  - `Collection.Lock` needs no prompt; it emits `PropertiesChanged(Locked = true)` on the
    collection and `CollectionChanged` on the service.
  - `Unlock` of a locked collection without a prompter on the bus
    (`org.gnome.keyring.SystemPrompter` is not activatable) completes the prompt as dismissed.
  - gnome-keyring's `org.gnome.keyring.InternalUnsupportedGuiltRiddenInterface.UnlockWithMasterPassword`
    unlocks without a prompt, which lets a test unlock "from elsewhere".
- For the DB, use temporary SQLCipher databases with the same pragmas. Keep a migration test
  that applies all migrations to an empty DB. Close the pools before the test binary exits:
  a binary that exited with SQLCipher connections still open on sqlx's worker threads aborted
  in `free()` (2026-12-10) **[INFERENCE: OpenSSL exit handlers racing the open connections]**.
- For IPC, connect a `UnixStream::pair()` and run the codec round-trip and the handshake
  version check.
- `crates/mocked-server` stands in for LINE (see [line-api.md](line-api.md)).

---

## 11. Implementation notes for line4linux-rs

Crate map (canonical, from the integrator). The right-hand column lists what this page adds
to each crate.

| Crate | Kind | Responsibility (canonical) | Linux-platform items from this page |
|---|---|---|---|
| `line-core` | lib | Shared domain types (ids/mids, Chat, Message, Contact, Profile, events) with serde. No I/O, no crypto, no sqlx, no GPUI; dependency-light because the GUI depends on it. | `Redacted<T>` wrapper for logging (§9.3); plain types only |
| `line-protocol` | lib | Wire level: Thrift codecs, IDL types, LEGY HTTPS transport/headers, HTTP/2 push framing, OBS media HTTP; `line_protocol::e2ee` pure crypto (aws-lc-rs). | reqwest feature set incl. **`http2`** (§8.1); native-tls/OpenSSL and aws-lc-sys build deps (§8.2–8.3) |
| `line-api` | lib | Typed LINE service clients, login flows (QR ForSecure + PIN, e-mail), token refresh, Thrift ↔ line-core mapping. | — (hands tokens/certs to line-service for keyring storage, §3.5) |
| `line-service` | lib | Daemon engine: session lifecycle, sync loop persisting revisions, send queue/rate limiter, E2EE key management, SQLCipher storage via sqlx (migrations), Secret Service via oo7, media cache. | oo7 attribute schema and lock handling (§3.6–3.8); SQLCipher pools, pragmas, `migrations/`, `.sqlx/`, FTS5 trigram helper (§4); XDG path resolution via `dirs` (§9.1–9.2) |
| `line-ipc` | lib | Daemon↔GUI protocol: request/response/event enums, postcard over `LengthDelimitedCodec` on a Unix socket in `$XDG_RUNTIME_DIR`, version handshake, SO_PEERCRED check, client/server helpers; media as file paths. | `Frame` sketch, `PROTO_VERSION`, 16 MiB frame cap, bounded event queue + `ResyncRequired` (§6.2) |
| `line-daemon` | bin | systemd user service (socket activation, `Type=notify`); wires line-service to the line-ipc server; desktop notifications, tray (ksni), unread badge; launches/raises the GUI. | units and lock file (§5); `sd-notify`, `tracing-journald` (§9.3); zbus 6 notification proxy incl. `ActivationToken`/`NotificationReplied` (§7.1–7.3); LauncherEntry signal (§7.5); ksni tray (§7.4); GUI launch via transient systemd unit (§7.6); autostart toggling (§5.4) |
| `line-gui` | bin | gpui-ce app, Japanese-only, OKLCH theme; talks only through the line-ipc client; never touches network, keyring or DB. | IPC client on a side Tokio runtime (§8.4); `activate_with_token` / `XDG_ACTIVATION_TOKEN` (§7.6); reads media files by path from the daemon |
| `mocked-server` | bin | Fake LEGY for tests: Thrift endpoints, long-poll/push, OBS; synthetic fixtures only. | run with `dbus-run-session` + unlocked test keyring for daemon integration tests (§10) |

Future (not MVP): a separate `line-webview` helper binary for LIFF ([webview.md](webview.md)).

Note (concern, map kept): `line-gui` reads `$XDG_CONFIG_HOME/line4linux/config.toml` (OKLCH
palette, §9.2) directly or receives it over IPC; the map should say which, since the GUI
otherwise has no filesystem access besides daemon-provided media paths.

Workspace dependency changes (`Cargo.toml` is owned by the integrator; these are
recommendations):

| Dep | Current | Recommended | Why |
|---|---|---|---|
| `reqwest` | `native-tls, gzip, brotli, zstd, deflate` | **+ `http2`, `json`, `stream`** | §8.1: currently HTTP/1.1 only; `stream` for streaming OBS media up/download; `json` only if a JSON endpoint is needed (Chrome gateway is not a target) |
| `sqlx` | `runtime-tokio, tls-native-tls, chrono, sqlite, derive, macros, uuid, json` (defaults on) | `default-features=false`; **`sqlite-bundled`** instead of `sqlite`; **drop `tls-native-tls`**; keep `macros, migrate, derive, chrono, uuid, json` | §4.1 |
| `libsqlite3-sys` | — | **add** `>=0.30.1, <0.41.0`, `features=["bundled-sqlcipher"]` (SQLCipher decided) | §4.8 |
| `oo7` | — | **add** `0.7` | §3.4 |
| `zbus` | — | **add** `6` (default features; plus `tokio`) | notifications, badge, systemd Manager calls |
| `tokio-util` | — | **add** `0.7` with `codec` | IPC framing |
| `postcard` | — | **add** `1` with `use-std` | IPC encoding |
| `serde` | — | **add** `1` with `derive` | IPC and DB JSON |
| `sd-notify` | — | **add** `0.5` | `READY=1`, `listen_fds()` |
| `tracing-journald` | — | **add** `0.3` | journald output |
| `ksni` | `0.3` | keep (0.3.8). Note: zbus 5 | tray |
| `native-tls` | `0.2` | keep only if code uses it directly (reqwest already enables it) | hygiene |
| `aws-lc-rs` | `1` | keep (C compiler only) | E2EE crypto ([e2ee.md](e2ee.md)) |
| `dirs` | `7` | keep | §9.1 |
| `license` | `AGPL-3` | `AGPL-3.0-only` (owner decision 2026-12-08) | crates.io and cargo-deny want SPDX |

All MSRVs above (sqlx 1.94, oo7 1.95, zbus 6 1.89) are at or below our toolchain 1.100.

---

## 12. Open questions / risks

Resolved by the owner on 2026-12-03:

- ~~App ID~~ → **`io.github.haruki_nikaidou.Line4Linux`** (units, socket dir, keyring
  `xdg:schema`/`application`/labels, `.desktop`, LauncherEntry URI, `desktop-entry` hint).
  Renaming it later would lose keyring items and badges, so treat it as frozen.
- ~~SQLCipher vs plain SQLite~~ → **SQLCipher from day one**, raw key in Secret Service (§4.8).
- ~~Daemon↔GUI IPC~~ → **UDS + `LengthDelimitedCodec` + postcard** (§6.2).
- Default device type → **`DESKTOPWIN`, Native Thrift surface only** (owned by
  [line-api.md](line-api.md); noted here because it fixes the `device_type` in keyring
  payloads and the `account` table).
- Target desktop → **wlroots-style compositor (Hyprland / Sway / niri) on NixOS, no
  GNOME/KDE**; Wayland primary, X11 best-effort (§2.1).
- Login → **QR + PIN only**; no password storage (§3.5).
- MVP scope → **no OpenChat, calls, LIFF or VOOM** (schema has no Square columns, §4.6).

Resolved by the owner on 2026-12-08:

- ~~TLS backend~~ → **keep native-tls/OpenSSL** for reqwest.
- ~~Read receipts from notification actions~~ → **always offer** 「既読にする」 (§7.1).
- ~~No-provider fallback~~ → **require a Secret Service provider** (§3.8).
- Branding → user-visible names say line4linux, not "LINE for Linux" (§3.6, §5.1).

Still open:

1. ~~gpui-ce 0.3.0 vs main~~: `activate_with_token` and the start-up `XDG_ACTIVATION_TOKEN` are
   in the 0.3.0 release (§7.6, checked 2026-12-09; `line-gui` built against 0.3.0 raises its
   window through both paths, 2026-12-10).
2. **Two zbus majors** (ksni on zbus 5): extra compile time and binary size; watch for a
   ksni release on zbus 6.
3. **systemd hardening on user units**: namespace options need unprivileged user
   namespaces. Test on NixOS before enabling them.

Risks (no decision needed):

- **Desktop variance**: on the owner's wlroots desktop the tray needs a bar with an SNI
  host, the LauncherEntry badge is invisible, inline reply works only with swaync, dunst
  sends no activation token, and Sway/Hyprland only mark windows urgent by default (§2.1).
  GNOME needs the AppIndicator extension; inline reply also works on KDE. The UI must not
  depend on any of these.
- **X11** is best-effort only: no xdg-activation, and startup-ID focus is not guaranteed.
- **Same-user threat model**: keyring, socket and DB key are all reachable by same-uid
  malware. That is accepted by design and should be stated in user docs.

---

## 13. Quick reference: verified API facts

- oo7: `Keyring::new().await` (auto backend), `create_item(label, &attrs, secret, replace)`,
  `search_items(&attrs)`, `delete(&attrs)`, `unlock()`, `lock()`, `is_locked()`;
  `XDG_SCHEMA_ATTRIBUTE`; `migrate(...)`.
- sqlx-sqlite 0.9.1 `SqliteConnectOptions`: `filename`, `create_if_missing`,
  `journal_mode`, `synchronous`, `foreign_keys`, `busy_timeout`, `pragma`, `read_only`,
  `optimize_on_close`, `analysis_limit`, `unsafe extension(...)`, `with_regexp`
  ([options/mod.rs](https://github.com/transact-rs/sqlx/blob/30f4eae0793ecaafbf6808623c84ff57e8001222/sqlx-sqlite/src/options/mod.rs)).
- sd-notify 0.5: `notify`, `listen_fds`, `listen_fds_with_names`, `watchdog_enabled`.
- ksni 0.3: `Tray` trait, `TrayMethods::{spawn, disable_dbus_name, assume_sni_available}`,
  `Handle::update`.
- gpui-ce 0.3.0: `Window::activate_with_token(&str) -> bool`.

---

## 14. Sources

Pinned clones (cloned 2026-12-03 under `/tmp/l4l-research/LinuxPlatform/`, except the
first one):

| Repo @ SHA | Used for |
|---|---|
| [evex-dev/linejs @ d97c818](https://github.com/evex-dev/linejs/tree/d97c818462528db0cee6bd93997fcf519cedbf6c) | what a client persists (tokens, certs, E2EE keys, sync revisions) |
| [DeachSword/CHRLINE @ 3ee3206](https://github.com/DeachSword/CHRLINE/tree/3ee320668e2da6fc04b50e2054b880e86d23434d) | HTTP/2 usage (api.py, object.py, TalkService.py) |
| [linux-credentials/oo7 @ ec19fbb](https://github.com/linux-credentials/oo7/tree/ec19fbb4b31c6432b4c3a604258b7b8a6fa36eb1) | keyring backend selection and lock API |
| [open-source-cooperative/keyring-rs @ 6725f25](https://github.com/open-source-cooperative/keyring-rs/tree/6725f252d30289290d62f0db2f12b19d9dbfa2a2) | v4 / keyring-core split, v1 feature wiring |
| [transact-rs/sqlx @ 30f4eae (v0.9.1)](https://github.com/transact-rs/sqlx/tree/30f4eae0793ecaafbf6808623c84ff57e8001222) | features, changelog, options, migrate!, sqlx-cli |
| [seanmonstar/reqwest @ de55373 (v0.13.5)](https://github.com/seanmonstar/reqwest/tree/de55373434f07f42926599dbb5a88550d8e55112) | features and 0.13 breaking changes |
| [aws/aws-lc-rs @ 5d496f8 (v1.19.0)](https://github.com/aws/aws-lc-rs/tree/5d496f88b40f327e28315deecc1a5a1fd1e81e95) | build requirements, system-lib detection |
| [z-galaxy/zbus @ 344a896](https://github.com/z-galaxy/zbus/tree/344a8963c84f12a28196531f15547aeed1f68008) | zbus 6 changes, Tokio runtime selection |
| [iovxw/ksni @ 334cc05](https://github.com/iovxw/ksni/tree/334cc0571a2e705d5fc16cedb19226f583dfb0ec) | Tray API, GNOME caveat, zbus 5 + Tokio note, Flatpak name |
| [hoodie/notify-rust @ 67a2780](https://github.com/hoodie/notify-rust/tree/67a27808c2a6bd0e972529dc8ea162b271639c3f) | missing ActivationToken / reply support |
| [gpui-ce/gpui-ce @ 150633a](https://github.com/gpui-ce/gpui-ce/tree/150633ad50feab986d737c6b097c4aa2f8978fd6) | xdg-activation support |
| [flatpak/xdg-desktop-portal @ 61d620f](https://github.com/flatpak/xdg-desktop-portal/tree/61d620f0728a8d77ae241d4c3c33213f1340b692) | `im.reply-with-text` in the frontend |
| [KDE xdg-desktop-portal-kde @ 8cdc9bd](https://invent.kde.org/plasma/xdg-desktop-portal-kde/-/tree/8cdc9bd171703cf4f5aced20ff96208e8f65967e) | no notification/reply backend found |
| [KDE knotifications @ a99b23e](https://invent.kde.org/frameworks/knotifications/-/blob/a99b23e6820140f211a921e0ed89adfe72f7e161/src/notifybypopup.cpp) | inline-reply hints, NotificationReplied, ActivationToken |
| [GNOME gnome-shell @ e793471](https://gitlab.gnome.org/GNOME/gnome-shell/-/blob/e79347180b3b4643e7d633ef0cc7fa5452d4e502/js/ui/notificationDaemon.js) | GNOME capabilities, ActivationToken |
| [emersion/mako @ d87aa6f](https://github.com/emersion/mako/tree/d87aa6fe266f76248784eb024db9ae8584ea4a86) | capabilities, default click binding, ActivationToken |
| [dunst-project/dunst @ ceab81e](https://github.com/dunst-project/dunst/tree/ceab81e69be1201bc2e5ea20d494cd5287974f9d) | capabilities, default mouse actions, no ActivationToken |
| [ErikReider/SwayNotificationCenter @ 25044b7](https://github.com/ErikReider/SwayNotificationCenter/tree/25044b7ba9880df4e443385516a7aabe8868e953) | capabilities, inline reply, ActivationToken |
| [Alexays/Waybar @ d1144f0](https://github.com/Alexays/Waybar/tree/d1144f04c8663eb00443276a2de284f2bb3877d3) | SNI watcher/host in the tray module |
| [swaywm/sway @ 90ee352](https://github.com/swaywm/sway/tree/90ee352e5dc486269a4c60058ee3a562f7ecb01b) | xdg-activation handling, `focus_on_window_activation` default |
| [hyprwm/Hyprland @ 289e195](https://github.com/hyprwm/Hyprland/tree/289e195da8428929037bb4de75e394ff3b2d7a4e) | xdg-activation handling, `misc:focus_on_activate` default |
| [YaLTeR/niri @ 0e0d706](https://github.com/YaLTeR/niri/tree/0e0d706c3bb7efec978ae4d16190a1c85755dbea) | xdg-activation handling, `niri.service` |
| [NixOS/nixpkgs @ c0b91c9](https://github.com/NixOS/nixpkgs/tree/c0b91c9fc33f122500cca0cef9e7a795cfe3c5b0) | `services.oo7`, `oo7`/`oo7-server` packages, gnome-keyring and greetd modules, PAM options, sway/hyprland systemd integration |
| [sqlite/sqlite @ e44b26c](https://github.com/sqlite/sqlite/blob/e44b26c87933e6c0f2f7645c9d2f80c15e851613/src/os_unix.c#L6433-L6453) | WAL/journal file permissions |

Crate sources and docs (version-pinned):
- crates.io API (`https://crates.io/api/v1/crates/<name>[/<version>[/dependencies]]`),
  queried 2026-12-03: versions, features and dependencies for every crate in §1.
- [libsqlite3-sys 0.40.0 build.rs](https://docs.rs/crate/libsqlite3-sys/0.40.0/source/build.rs):
  compile flags, SQLCipher linking. Bundled `sqlite3.h` gives version 3.54.1.
- [sqlx-sqlite 0.9.1 options](https://docs.rs/sqlx-sqlite/0.9.1/sqlx_sqlite/struct.SqliteConnectOptions.html).
- [dirs 7.0.0 source](https://docs.rs/crate/dirs/7.0.0/source/src/lin.rs),
  [dirs-rs](https://codeberg.org/dirs/dirs-rs): Linux paths, v7 changelog.
- [oo7 0.7.3 docs](https://docs.rs/oo7/0.7.3/oo7/),
  [oo7 0.7.0 release](https://github.com/linux-credentials/oo7/releases/tag/0.7.0).
- [keyring 4.2.0](https://docs.rs/keyring/4.2.0/keyring/),
  [keyring-core 1.1.0](https://docs.rs/keyring-core/1.1.0/keyring_core/),
  [zbus-secret-service-keyring-store 1.0.1](https://docs.rs/zbus-secret-service-keyring-store/1.0.1/zbus_secret_service_keyring_store/)
  (headless, WSL and KWallet UTF-8 notes).
- [sd-notify 0.5.0](https://docs.rs/sd-notify/0.5.0/sd_notify/),
  [tracing-journald 0.3.2](https://docs.rs/tracing-journald/0.3.2/tracing_journald/),
  [zlink 0.9.1](https://docs.rs/zlink/0.9.1/zlink/),
  [bincode 3.0.0 source](https://docs.rs/crate/bincode/3.0.0/source/src/lib.rs).

Specs and platform docs:
- [Secret Service API 0.2 draft](https://specifications.freedesktop.org/secret-service/latest/):
  collections, aliases, attributes, locking, prompts, sessions, access control.
- [Desktop Notifications 1.3](https://specifications.freedesktop.org/notification/latest/):
  [protocol](https://specifications.freedesktop.org/notification/latest/protocol.html),
  [hints](https://specifications.freedesktop.org/notification/latest/hints.html).
- [D-Bus specification](https://dbus.freedesktop.org/doc/dbus-specification.html):
  message size limit.
- XDG portals:
  [Notification v2](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Notification.html),
  [Secret](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Secret.html),
  [Background](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Background.html).
- systemd (man pages, v262):
  [systemd.exec](https://www.freedesktop.org/software/systemd/man/latest/systemd.exec.html)
  (user-unit sandboxing, UMask, `$JOURNAL_STREAM`),
  [systemd-xdg-autostart-generator](https://www.freedesktop.org/software/systemd/man/latest/systemd-xdg-autostart-generator.html).
- SQLite:
  [FTS5 trigram](https://www.sqlite.org/fts5.html#the_trigram_tokenizer),
  [3.34.0 release log](https://www.sqlite.org/releaselog/3_34_0.html),
  [pragma synchronous](https://www.sqlite.org/pragma.html#pragma_synchronous),
  [WAL](https://www.sqlite.org/wal.html).
- NixOS:
  [wiki: Secret Service](https://wiki.nixos.org/wiki/Secret_Service),
  [wiki: GNOME](https://wiki.nixos.org/wiki/GNOME),
  [nixpkgs#570938](https://github.com/NixOS/nixpkgs/issues/570938),
  [nixpkgs#357201](https://github.com/NixOS/nixpkgs/issues/357201).
- Desktop ecosystem:
  [Planet KDE: KWallet, SecretService, oo7 (2026-01-30)](https://planet.kde.org/marco-martin-2026-01-30-kwallet-secretservice-oo7-the-story-so-far/),
  [KDE kwallet repo](https://invent.kde.org/frameworks/kwallet/-/tree/master),
  [Fedora change: oo7 provider](https://fedoraproject.org/wiki/Changes/oo7_Secrets_Service_Provider),
  [gnome-build-meta#1253](https://gitlab.gnome.org/GNOME/gnome-build-meta/-/work_items/1253),
  [Reion Wong: KDE badge counts](https://reionwong.github.io/posts/kde/kde-badge),
  [gnome-shell-extension-appindicator](https://github.com/ubuntu/gnome-shell-extension-appindicator).
