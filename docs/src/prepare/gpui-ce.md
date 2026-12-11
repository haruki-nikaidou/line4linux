# gpui-ce: building the line4linux GUI

**Summary.** `gpui-ce` is the community fork of Zed's GPUI. Our workspace pins
**0.3.0**, which is also the newest non-yanked release on crates.io. On Linux it
runs on Wayland (preferred) or X11 and renders through **wgpu 29** using Vulkan,
with OpenGL as the fallback. It shapes text with **Parley** and rasterizes glyphs
with **Swash**. Wayland IME goes through `text-input-v3` and X11 IME through XIM.
Its desktop services cover XDG portals, freedesktop notifications and Secret
Service. The rest of what we need is spread across sibling crates:

- `gpui_ce_platform` provides the platform entry point.
- `gpui_ce_elements` provides IME-capable `text_input`/`text_area`.
- `gpui_ce_tokio` bridges tokio.
- `gpui_ce_components` 0.3.0 is the gpui-ce fork of Longbridge's
  gpui-component. It is pinned to `gpui-ce =0.3.0` and includes a chat
  `MessageScroller`, `Bubble`, `Message`, `Avatar`, `Badge` and `Popover`.

The workspace currently declares only `gpui-ce`. We need
at least `gpui_ce_platform`, and we should add `gpui_ce_elements` or
`gpui_ce_components`. Main gaps for a Japanese LINE client:

- XIM bugs on X11 (startup race and duplicated preedit).
- No locale-aware CJK fallback by default.
- APNG is not animated by `img`.
- `img` URL loading has no auth headers.
- Notification clicks carry no activation token.

All of these have workarounds, listed below.

> **Status / confidence** (observed 2026-12-03)
> - Version checked: **gpui-ce 0.3.0** (crates.io, published 2026-10-20) and its siblings
>   `gpui_ce_linux`/`gpui_ce_platform`/`gpui_ce_elements`/`gpui_ce_tokio`/`gpui_ce_parley`/`gpui_ce_wgpu` 0.3.0,
>   plus `gpui_ce_components`/`gpui_ce_components_base`/`gpui_ce_kit` 0.3.0 (published 2026-11-05).
> - The 0.3.0 `.crate` records VCS commit `58ff79777198b35e78467795eb50eb258d640eb9`. That commit is **not
>   reachable on GitHub** (HTTP 404), so source citations for 0.3.0 point at the **docs.rs source view of the
>   published crate** (`https://docs.rs/crate/<crate>/0.3.0/source/<path>#<from>-<to>`). Repo-level files
>   (CHANGELOG, SETUP, flake) are cited at `main` =
>   [`150633ad50feab986d737c6b097c4aa2f8978fd6`](https://github.com/gpui-ce/gpui-ce/commit/150633ad50feab986d737c6b097c4aa2f8978fd6)
>   (2026-12-02), where `main` already says 0.4.0 (unreleased).
> - All API names below were checked by reading the 0.3.0 crate sources/docs. Nothing was compiled
>   (no cargo builds in this task). Run-time behaviour claims are marked **[INFERENCE]** or **[UNVERIFIED]**.
> - The fork moves quickly (100+ commits in November 2026). Re-check before bumping past 0.3.0.

---

## 1. What gpui-ce is

### 1.1 Identity, names, versions

| Item | Value | Source |
|---|---|---|
| Upstream | GPUI from the Zed monorepo (`zed-industries/zed/crates/gpui`) | [README L9-L11](https://github.com/gpui-ce/gpui-ce/blob/150633ad50feab986d737c6b097c4aa2f8978fd6/README.md#L9-L11) |
| Repo / site / API docs | <https://github.com/gpui-ce/gpui-ce>, <https://gpui-ce.github.io/>, <https://docs.rs/gpui-ce/0.3.0/gpui/> | crates.io metadata |
| Package name vs lib name | package **`gpui-ce`**, `[lib] name = "gpui"`, so code writes `use gpui::...` and needs no rename | [Cargo.toml L12-L16, L95-L98](https://docs.rs/crate/gpui-ce/0.3.0/source/Cargo.toml#12-98) |
| Sibling lib names | `gpui_ce_platform` → lib `gpui_ce_platform`; `gpui_ce_elements` → `gpui_ce_elements`; `gpui_ce_tokio` → `gpui_ce_tokio`; `gpui_ce_components` → lib **`gpui_component`**; `gpui_ce_components_base` → **`gpui_base`**; `gpui_ce_kit` → **`gpui_kit`** | each crate's `Cargo.toml` `[lib]` |
| crates.io versions | `0.2.2` (2026-08-28), **`0.3.0` (2026-10-20, current max)**. `0.3.2`/`0.3.3` (2025-12-27) are **yanked** leftovers of an older publish branch | crates.io API `/api/v1/crates/gpui-ce/versions` (queried 2026-12-03) |
| `main` | version 0.4.0, unreleased | [CHANGELOG L9-L53](https://github.com/gpui-ce/gpui-ce/blob/150633ad50feab986d737c6b097c4aa2f8978fd6/CHANGELOG.md#L9-L53) |
| MSRV | **1.95** (`rust-version = "1.95"`). Our toolchain 1.100 is fine | [Cargo.toml L14](https://docs.rs/crate/gpui-ce/0.3.0/source/Cargo.toml#14); [CHANGELOG L57-L59](https://github.com/gpui-ce/gpui-ce/blob/150633ad50feab986d737c6b097c4aa2f8978fd6/CHANGELOG.md#L55-L59) |
| License | **Apache-2.0** in `Cargo.toml` and `LICENSE.md`. The website says "MIT OR Apache-2.0", which does **not** match the files, so trust the files. Apache-2.0 can be combined into our AGPL-3 work | [LICENSE.md](https://github.com/gpui-ce/gpui-ce/blob/150633ad50feab986d737c6b097c4aa2f8978fd6/LICENSE.md), <https://gpui-ce.github.io/> |
| Activity | 1.7k stars, 179 forks, ≥100 commits since 2026-11-01. No GitHub Releases are published; releases happen through release PRs and crates.io | GitHub API (queried 2026-12-03); [MAINTENANCE.md L13-L23](https://github.com/gpui-ce/gpui-ce/blob/150633ad50feab986d737c6b097c4aa2f8978fd6/MAINTENANCE.md#L13-L23) |
| Governance | "Vouch" system: issues and PRs from non-vouched accounts are **auto-closed**, and bugs must be reported in GitHub Discussions → "Issue Triage". GenAI-written prose is not allowed, and other AI use must be disclosed | [README L128-L139](https://github.com/gpui-ce/gpui-ce/blob/150633ad50feab986d737c6b097c4aa2f8978fd6/README.md#L128-L139); issue [#398](https://github.com/gpui-ce/gpui-ce/issues/398) (closed by the vouch bot) |

**What this means for us.** If we hit a bug, file it in Discussions,
not Issues, and keep a local `[patch.crates-io]` fork ready (see §8.6). Never let an AI agent open issues/PRs
upstream on the owner's behalf without disclosure.

### 1.2 0.3.0 changelog highlights that matter to us

Source: [CHANGELOG 0.3.0 section, L55-L291](https://github.com/gpui-ce/gpui-ce/blob/150633ad50feab986d737c6b097c4aa2f8978fd6/CHANGELOG.md#L55-L291).

- **Text system switched to Parley** (#267). Text layout now differs slightly from upstream GPUI, and bidi/RTL is supported.
- **`AppContext` split into traits**: `cx.notify()`/`cx.emit()` are trait methods, so `use gpui::prelude::*`.
- **`Window::activate_window()` renamed to `Window::activate()`**. New `Window::activate_with_token(&str)` for Wayland xdg-activation (#272).
- **`WindowOptions` is now a builder** (#299/#301). The window background moved to `linux_window_background`.
- **`EditableText`** (single and multi-line text fields) with caret options (#218, #86). It lives in `gpui_ce_elements`.
- **`image-default-formats`** feature (on by default) enables all `image` codecs. Without it, only `png`/`gif`/`webp` are on (#331).
- **Window icon on Wayland** (#133), `Window::set_visible` (#239), `Window::show_character_palette` on Linux (#308).
- **Declarative transitions** (`.transitions(..)`), squircle corners (`rounded_smoothing`), ring/focus-ring API (`ring`, `ring_color`).
- **Deprecations**: the `hover()`/`focus()`/`active()` style methods became `hover_style()` etc. (#339). `on_drop` became `on_drop_alt` (#227).
- `impl Lerp` for `palette::Oklab`/`Oklaba`, so OKLab color interpolation is native (see [ui-oklch.md](ui-oklch.md)).

Unreleased on `main` (0.4.0) at the time of writing: Parley 0.12, `ParleyTextSystem` constructor changes, and
**Linux builds with only x11 or only wayland** (#379; in 0.3.0 both backends are always compiled, see
[#373](https://github.com/gpui-ce/gpui-ce/issues/373)), plus ashpd 0.14/zbus 6
([CHANGELOG L9-L53](https://github.com/gpui-ce/gpui-ce/blob/150633ad50feab986d737c6b097c4aa2f8978fd6/CHANGELOG.md#L9-L53)).

### 1.3 Relation to upstream and other forks

gpui-ce shares GPUI's entity/context/element model, but "dependency names, text behavior, and available
features can differ, so we're not *exactly* a drop-in". It merges upstream with `scripts/sync-upstream`
([docs/upstream.md L3-L9, L92-L98](https://docs.rs/crate/gpui-ce/0.3.0/source/docs/upstream.md#3-98)).
What gpui-ce adds over upstream ([upstream.md L52-L90](https://docs.rs/crate/gpui-ce/0.3.0/source/docs/upstream.md#52-90)):
Parley text everywhere, `gpui_ce_elements` editable text with IME, transitions, squircles, character
palettes on Linux, AccessKit APIs, hot patching, `Window::set_visible`.

The GPUI ecosystem is fragmented, and **crates built on different GPUI forks cannot be mixed** in one binary.
Two copies of `gpui` lead to `expected gpui::X, found gpui::X` errors
([gpui-archipelago, "The GPUI Distribution Problem"](https://gpui-archipelago.github.io/news/gpui-distribution/)).
The archipelago manifest lists the forks:

| Fork / distribution | crates.io (2026-12-03) | Compatible with our gpui-ce 0.3.0? |
|---|---|---|
| `gpui` (Zed official) | 0.2.2, described as "outdated" | No (different crate) |
| `gpui-unofficial` (automated Zed mirror) | 1.30.2 | No |
| `gpui-pre` (Longbridge snapshot of Zed) | 0.3.15 | No. This is what **longbridge/gpui-kit 0.12** uses |
| `gpui-fast` (Longbridge perf fork) | 0.1.20 | No |
| Kael, WGPUI, bite-gpui, GPUI Box | various | No |
| **`gpui-ce`** | **0.3.0** | **Yes** |

Source: [archipelago manifest](https://gpui-archipelago.github.io/manifest) and crates.io API.

---

## 2. Crates to depend on (0.3.0 family)

```toml
# Proposed additions to [workspace.dependencies]. Pin exactly, because 0.x and fork churn mean
# every gpui-ce crate must stay on the same version.
gpui-ce            = "=0.3.0"                    # lib `gpui`
gpui_platform      = { package = "gpui_ce_platform", version = "=0.3.0" }   # REQUIRED: gpui_platform::application()
gpui_ce_elements   = "=0.3.0"                    # text_input / text_area with IME (if not using components)
gpui_ce_tokio      = "=0.3.0"                    # optional tokio bridge (see §6.6)
gpui_component     = { package = "gpui_ce_components", version = "=0.3.0" }  # optional widget kit (§7)
```

- **`gpui_ce_platform` is mandatory.** `gpui_platform::application()` is the documented way to get an
  `Application` for the host OS
  ([gpui_platform.rs L50-L72](https://docs.rs/crate/gpui_ce_platform/0.3.0/source/src/gpui_platform.rs#50-72);
  [start-a-project.md L18-L31](https://docs.rs/crate/gpui-ce/0.3.0/source/docs/guides/start-a-project.md#18-31)).
  The workspace currently lacks it.
- The guides' TOML snippets still say `version = "0.2"` / `"0.1"`. Ignore those and use `=0.3.0` everywhere
  ([start-a-project.md L22-L31](https://docs.rs/crate/gpui-ce/0.3.0/source/docs/guides/start-a-project.md#22-31)).
- `gpui-ce` default features: `font-kit`, `wayland`, `x11`, `windows-manifest`, `image-default-formats`. Optional
  features: `inspector`, `hot-patching`, `test-support`, `embedded-assets`, `leak-detection`, `profiler`
  ([Cargo.toml L52-L93](https://docs.rs/crate/gpui-ce/0.3.0/source/Cargo.toml#52-93)).
- `gpui` (gpui-ce) already pulls in `palette 0.7.6`, `image 0.25`, `resvg/usvg 0.48`, `taffy =0.14.0`,
  `async-channel`, `futures`, `smol` (dev), `chrono`, `uuid`. The Linux crate pulls in `ashpd 0.13`, `notify-rust 4`,
  `oo7 0.6`, `x11rb 0.13`, `wayland-* 0.31/0.32`, `zed-xim 0.4.0-zed`, `calloop 0.14`
  ([gpui_ce_linux Cargo.toml L80-L298](https://docs.rs/crate/gpui_ce_linux/0.3.0/source/Cargo.toml#80-298)).

---

## 3. Linux platform

### 3.1 Backend selection and renderer

| Aspect | 0.3.0 behaviour | Source |
|---|---|---|
| Backend choice | Wayland if `WAYLAND_DISPLAY` is set, otherwise X11 if `DISPLAY` is set. The backend must be compiled in | [platforms.md L40-L51](https://docs.rs/crate/gpui-ce/0.3.0/source/docs/platforms.md#40-51) |
| Compiled backends | `gpui_ce_linux` defaults to `["wayland","x11"]`. In 0.3.0 downstream crates **cannot** disable either one (fixed on main by #379) | [gpui_ce_linux Cargo.toml L30-L73](https://docs.rs/crate/gpui_ce_linux/0.3.0/source/Cargo.toml#30-73); [#373](https://github.com/gpui-ce/gpui-ce/issues/373) |
| Renderer | `gpui_ce_wgpu` on **wgpu 29.0.3** using **Vulkan or OpenGL**. Glyphs are rasterized by **Swash** | [platforms.md L13-L19](https://docs.rs/crate/gpui-ce/0.3.0/source/docs/platforms.md#13-19); [gpui_ce_wgpu Cargo.toml L114-L115](https://docs.rs/crate/gpui_ce_wgpu/0.3.0/source/Cargo.toml#114-115) |
| Event loop | `calloop` main loop with a thread-pool dispatcher for background work | [platform.rs L118-L153](https://docs.rs/crate/gpui_ce_linux/0.3.0/source/src/linux/platform.rs#118-153) |
| Force X11 for testing | Unset `WAYLAND_DISPLAY` (e.g. `env -u WAYLAND_DISPLAY cargo run`), which falls back to `DISPLAY` | **[INFERENCE]** from the selection rule above |

The `blade` renderer used by older Zed/GPUI is **gone** in gpui-ce 0.3.0. Its renderer shaders are unified WGSL
([CHANGELOG L113-L114, L229-L231](https://github.com/gpui-ce/gpui-ce/blob/150633ad50feab986d737c6b097c4aa2f8978fd6/CHANGELOG.md#L113-L114)).

### 3.2 Wayland protocols used (0.3.0)

From the imports in [`wayland/client.rs` L32-L58](https://docs.rs/crate/gpui_ce_linux/0.3.0/source/src/linux/wayland/client.rs#32-58)
and [`wayland/window.rs` L27-L34](https://docs.rs/crate/gpui_ce_linux/0.3.0/source/src/linux/wayland/window.rs#27-34):

| Protocol | Use |
|---|---|
| `xdg_shell`, `zxdg_decoration_manager_v1` | windows; server-side vs client-side decoration negotiation |
| `wp_fractional_scale_v1` + `wp_viewporter` | fractional scaling ([window.rs L865-L919, L1281-L1282](https://docs.rs/crate/gpui_ce_linux/0.3.0/source/src/linux/wayland/window.rs#865-919)) |
| `zwp_text_input_v3` | IME (see §4.1) |
| `xdg_activation_v1` | focus stealing prevention, startup token, raise from tray/notification (see §3.5) |
| `wl_data_device`, `zwp_primary_selection_v1` | clipboard, primary selection, drag and drop (incl. dragging out: `start_external_drag`) |
| `xdg-toplevel-icon` | window icon (`WindowOptions::icon`, an RGBA image) ([platform.rs L3759-L3761](https://docs.rs/crate/gpui-ce/0.3.0/source/src/platform.rs#3759-3761)) |
| wlr/plasma protocols, layer-shell | `WindowKind::LayerShell`, KDE blur (not needed by us) |

### 3.3 Required system libraries

Debian/Ubuntu build dependencies per upstream CI
([SETUP.md L28-L41](https://github.com/gpui-ce/gpui-ce/blob/150633ad50feab986d737c6b097c4aa2f8978fd6/SETUP.md#L28-L41)):
`build-essential pkg-config libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libx11-dev libxcb-shape0-dev
libxcb-xfixes0-dev libxcb-randr0-dev libxcb-xinput-dev libegl1-mesa-dev libgles2-mesa-dev libglib2.0-dev
libfontconfig-dev`. At run time you also need a Vulkan or GL driver
([platforms.md L48-L51](https://docs.rs/crate/gpui-ce/0.3.0/source/docs/platforms.md#48-51)).

Several of these libraries are **`dlopen`ed at run time**, so linking does not prove they will be found:
`wayland-backend` uses the `dlopen` feature
([gpui_ce_linux Cargo.toml L231-L238](https://docs.rs/crate/gpui_ce_linux/0.3.0/source/Cargo.toml#231-238)),
and wgpu loads `libvulkan.so.1`/`libEGL.so.1` dynamically **[INFERENCE: standard wgpu behaviour]**. Fontique
uses libfontconfig, possibly via `fontconfig-dlopen`
([fontique 0.11.1 backend/fontconfig.rs L17-L30](https://docs.rs/crate/fontique/0.11.1/source/src/backend/fontconfig.rs#17-30)).

### 3.4 NixOS dev shell

gpui-ce's own flake sets `LD_LIBRARY_PATH` to
`alsa-lib libdrm mesa libxkbcommon libva vulkan-loader wayland xorg.libX11 xorg.libxcb` and adds
`fontconfig freetype openssl zlib cmake pkg-config` as build inputs
([flake.nix L52-L62, L64-L93, L147](https://github.com/gpui-ce/gpui-ce/blob/150633ad50feab986d737c6b097c4aa2f8978fd6/flake.nix#L52-L93)).
A shell for line4linux, adapted from that flake (untested here):

```nix
# flake.nix devShells.default (sketch, untested)
pkgs.mkShell rec {
  nativeBuildInputs = with pkgs; [ pkg-config cmake rustPlatform.bindgenHook ];
  buildInputs = with pkgs; [
    fontconfig freetype openssl zlib            # openssl: reqwest native-tls in the daemon
    wayland libxkbcommon xorg.libX11 xorg.libxcb xorg.libXcursor xorg.libXi xorg.libXrandr
    vulkan-loader libGL mesa libdrm
  ];
  LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath buildInputs;   # dlopen'ed libs (wayland, vulkan, EGL, xkbcommon)
}
```

NixOS host requirements (option names checked against nixpkgs @ `c0b91c9` on 2026-12-11; the user-facing
setup is in the [user guide](../user/desktop-setup.md)):
- `hardware.graphics.enable = true` puts the GPU drivers in `/run/opengl-driver`
  ([graphics.nix L53-L66](https://github.com/NixOS/nixpkgs/blob/c0b91c9fc33f122500cca0cef9e7a795cfe3c5b0/nixos/modules/hardware/graphics.nix#L53-L66)).
  The NixOS `programs.sway`/`hyprland`/`niri` modules already turn it on by default
  ([linux-platform.md §2.1](linux-platform.md#21-wlroots-style-compositors-owners-target-hyprland--sway--niri-on-nixos)).
- `xdg.portal.enable = true` plus a backend is needed for file pickers and the color scheme. The same compositor
  modules add `xdg-desktop-portal-gtk` and route FileChooser and Settings to it (niri: to `gnome` first, with
  Nautilus as the file chooser); see linux-platform.md §2.1. The gtk backend reads the color scheme from the
  GSettings key `org.gnome.desktop.interface color-scheme`
  ([settings.c L96-L102](https://github.com/flatpak/xdg-desktop-portal-gtk/blob/5409af76b4514e187bd2f29033fa0fadad54a5de/src/settings.c#L96-L102)).
- `fonts.packages = [ noto-fonts-cjk-sans noto-fonts-color-emoji ]` is **required**: the GUI uses the system's
  Noto Sans CJK JP as its explicit family and bundles no font (see §4.2). nixpkgs builds
  `noto-fonts-color-emoji` as the CBDT `NotoColorEmoji.ttf`
  ([package.nix L59-L64](https://github.com/NixOS/nixpkgs/blob/c0b91c9fc33f122500cca0cef9e7a795cfe3c5b0/pkgs/by-name/no/noto-fonts-color-emoji/package.nix#L59-L64);
  noto-emoji v2.051 [Makefile L213-L216](https://github.com/googlefonts/noto-emoji/blob/8998f5dd683424a73e2314a8c1f1e359c19e8742/Makefile#L213-L216),
  [emoji_builder.py L554-L555](https://github.com/googlefonts/noto-emoji/blob/8998f5dd683424a73e2314a8c1f1e359c19e8742/third_party/color_emoji/emoji_builder.py#L554-L555)).
- `i18n.inputMethod = { enable = true; type = "fcitx5"; fcitx5.addons = [ fcitx5-mozc ]; fcitx5.waylandFrontend = true; }`
  sets up the IME. `waylandFrontend` only stops the module from exporting `GTK_IM_MODULE`/`QT_IM_MODULE`;
  `XMODIFIERS=@im=fcitx` is still set for X11 clients
  ([fcitx5.nix L34-L41, L154-L161](https://github.com/NixOS/nixpkgs/blob/c0b91c9fc33f122500cca0cef9e7a795cfe3c5b0/nixos/modules/i18n/input-method/fcitx5.nix#L34-L161)).

For a `nix build` package, wrap the binary with `--prefix LD_LIBRARY_PATH` (or add RPATHs) for the
dlopen'ed libraries. `autoPatchelfHook` cannot see dlopen calls **[INFERENCE]**. The flake package
adds them to `line-gui`'s RUNPATH ([linux-platform.md §9.4](linux-platform.md#94-packaging)).

### 3.5 Desktop services and known Linux issues

| Topic | 0.3.0 status | Source / note |
|---|---|---|
| Fractional scaling | Wayland: `wp_fractional_scale_v1` + viewporter. X11: scale factor computed per output with a fallback | Wayland [window.rs L918-L919, L1281](https://docs.rs/crate/gpui_ce_linux/0.3.0/source/src/linux/wayland/window.rs#918-919); X11 [client.rs L2716-L2836](https://docs.rs/crate/gpui_ce_linux/0.3.0/source/src/linux/x11/client.rs#2716-2836) (exact X11 source of the DPI value **[UNVERIFIED]**) |
| Decorations | `WindowOptions::window_decorations: Option<WindowDecorations>` and `Window::request_decorations()` (Wayland). With client-side decorations (CSD) **the app draws the title bar**, using `Window::start_window_move`, `start_window_resize(edge)`, `show_window_menu(pos)`, `set_client_inset`, `window_decorations()`, `window_controls()` | [platform.rs L3753-L3757](https://docs.rs/crate/gpui-ce/0.3.0/source/src/platform.rs#3753-3757); [window.rs L3226-L3256, L3851-L3901](https://docs.rs/crate/gpui-ce/0.3.0/source/src/window.rs#3226-3901). Whether a compositor grants server-side decorations through `zxdg_decoration_manager_v1` varies between Hyprland, Sway and niri, and tiling setups often hide title bars entirely **[UNVERIFIED per compositor]**. Request SSD, then honour `window_decorations()` and draw CSD only when told to. `gpui_component::TitleBar` + `window_border()` implement CSD chrome |
| Dark mode | Read from the XDG portal `org.freedesktop.appearance color-scheme`, with live updates. `NoPreference` maps to Light | [xdg_desktop_portal.rs L119-L123, L186-L190](https://docs.rs/crate/gpui_ce_linux/0.3.0/source/src/linux/xdg_desktop_portal.rs#119-190) |
| Clipboard | Text and image entries (`ClipboardItem`, `ClipboardEntry::Image`). Wayland primary selection is supported | [platforms.md L55-L57](https://docs.rs/crate/gpui-ce/0.3.0/source/docs/platforms.md#55-57); [platform.rs L4550-L4554](https://docs.rs/crate/gpui-ce/0.3.0/source/src/platform.rs#4550-4554) |
| Drag & drop | Files dropped from outside arrive as `ExternalPaths(SmallVec<[PathBuf;2]>)`. Use the drop API `on_drop`/`on_drop_alt`, `on_drag_over` | [interactive.rs L840](https://docs.rs/crate/gpui-ce/0.3.0/source/src/interactive.rs#840); CHANGELOG #227 |
| File dialogs | `App::prompt_for_paths` / `prompt_for_new_path` go through the **XDG desktop portal** (ashpd FileChooser) and fail if no portal is running | [platform-services.md L144-L192](https://docs.rs/crate/gpui-ce/0.3.0/source/docs/guides/platform-services.md#144-192) |
| Notifications | `App::show_system_notification` uses `notify-rust` over `org.freedesktop.Notifications`. Responses only carry `tag` + `action_id`, **with no activation token** | [system_notifications.rs L1-L16](https://docs.rs/crate/gpui_ce_linux/0.3.0/source/src/linux/system_notifications.rs#1-16); [platform.rs L848-L855](https://docs.rs/crate/gpui-ce/0.3.0/source/src/platform.rs#848-855) |
| Credentials | `App::write_credentials`/`read_credentials` use Secret Service via `oo7` | [platforms.md L59-L63](https://docs.rs/crate/gpui-ce/0.3.0/source/docs/platforms.md#59-63). Our **daemon** owns credentials, so the GUI should not use this |
| App menus | Linux has no app menu bar or dock menu, so build in-window menus | [platforms.md L64-L66](https://docs.rs/crate/gpui-ce/0.3.0/source/docs/platforms.md#64-66) |
| Multi-seat | A second `wl_seat` steals input (open bug) | [#305](https://github.com/gpui-ce/gpui-ce/issues/305) |
| Screen capture | None on Linux | [platforms.md L69-L71](https://docs.rs/crate/gpui-ce/0.3.0/source/docs/platforms.md#69-71) |

**Raising the window (xdg-activation).** The relevant APIs:

- `Window::activate()` sends `_NET_ACTIVE_WINDOW` on X11
  ([x11/window.rs L1555-L1577](https://docs.rs/crate/gpui_ce_linux/0.3.0/source/src/linux/x11/window.rs#1555-1577)).
  On Wayland it only *requests* a token for itself, which compositors usually deny. On KWin and Mutter the window
  is then marked "demands attention"
  ([wayland/window.rs L2018-L2047](https://docs.rs/crate/gpui_ce_linux/0.3.0/source/src/linux/wayland/window.rs#2018-2047)).
  Behaviour on Hyprland, Sway and niri (focus, urgency hint or nothing) is covered in [linux-platform.md](linux-platform.md),
  where it is **[UNVERIFIED here]**.
- `Window::activate_with_token(token) -> bool` calls `xdg_activation_v1.activate(token, surface)` on Wayland.
  On X11 it returns `false`, so fall back to `activate()`. Tokens are single-use
  ([window.rs L8453-L8470](https://docs.rs/crate/gpui-ce/0.3.0/source/src/window.rs#8453-8470)).
- At startup the platform consumes `$XDG_ACTIVATION_TOKEN`, removes it from the environment, and activates the
  first window with it ([wayland/client.rs L208-L216, L575-L583](https://docs.rs/crate/gpui_ce_linux/0.3.0/source/src/linux/wayland/client.rs#208-216);
  [platform.rs L239-L252](https://docs.rs/crate/gpui-ce/0.3.0/source/src/platform.rs#239-252)).
- **Getting tokens.** The tray (`ksni` 0.3.8) exposes `ksni::current_xdg_activation_token()` inside
  `activate`/menu callbacks ([ksni lib.rs L49-L68](https://docs.rs/crate/ksni/0.3.8/source/src/lib.rs#49-68)).
  Freedesktop notifications emit an `ActivationToken(id, token)` signal before `ActionInvoked`
  ([Notification spec §9.2.3](https://specifications.freedesktop.org/notification-spec/latest/protocol.html)).
  `notify-rust` 4.19 does not surface it, because a grep for "activation" finds nothing, so the daemon
  must listen with `zbus` itself.

Flow we should implement (details in [linux-platform.md](linux-platform.md)):

```
daemon (tray/notification owner)                    GUI (gpui)
 ksni activate()  -> token = current_xdg_activation_token()
 Notifications.ActivationToken(id, tok) ---------+
                                                 v
 GUI running?  yes: IPC Activate{token} ------> window.set_visible(true);
                                                 if !window.activate_with_token(&tok) { window.activate() }
               no:  spawn GUI with env XDG_ACTIVATION_TOKEN=tok  (gpui-ce consumes it at startup)
```

---

## 4. Japanese text

### 4.1 IME (fcitx5 / ibus)

**Architecture.** A focused element registers an input handler during paint
(`window.handle_input(&focus, ElementInputHandler::new(bounds, entity), cx)`). The platform then calls
`EntityInputHandler` methods. All ranges are **UTF-16 offsets** and the model is UTF-8, so convert with
`utf8_to_utf16_offset`/`utf16_to_utf8_offset`
([text-input.md L232-L256](https://docs.rs/crate/gpui-ce/0.3.0/source/docs/guides/text-input.md#232-256)).
`gpui_ce_elements::editable_text::EditableTextState` implements this, including marked (preedit) text. Composition
can emit several `TextChanged` events before commit
([text-input.md L216-L226](https://docs.rs/crate/gpui-ce/0.3.0/source/docs/guides/text-input.md#216-226);
[state.rs L1024](https://docs.rs/crate/gpui_ce_elements/0.3.0/source/src/editable_text/state.rs#1024)).
`gpui_component::input` builds on `gpui_base::InputBaseState`, which implements it too
([gpui_ce_components_base input/base/state.rs L3856](https://docs.rs/crate/gpui_ce_components_base/0.3.0/source/src/input/base/state.rs#3856)).

**Wayland, `zwp_text_input_v3`** (this is the path fcitx5 and ibus use on Wayland compositors):
- `enable_ime` calls `enable()`, then `set_content_type(None, Normal)`, then `set_cursor_rectangle(area)`, then `commit()`.
  `update_ime_position(bounds)` re-sends the cursor rectangle when it changes, but **not while preedit text is
  present** ([client.rs L741-L793](https://docs.rs/crate/gpui_ce_linux/0.3.0/source/src/linux/wayland/client.rs#741-793),
  [L149-L202](https://docs.rs/crate/gpui_ce_linux/0.3.0/source/src/linux/wayland/client.rs#149-202)).
  So **candidate-window positioning is supported**: the IME places its popup at the caret rectangle that
  `EntityInputHandler::bounds_for_range` reports.
- Known gaps:
  - Preedit styling only underlines the whole preedit, so the active conversion segment is not distinguished
    (Zed [#65302](https://github.com/zed-industries/zed/issues/65302), same code).
  - Tab/Enter committed by fcitx5 arrive as text `"\t"`/`"\n"` rather than key events
    ([gpui-ce #429](https://github.com/gpui-ce/gpui-ce/issues/429), closed unfixed by the vouch bot). Our composer must treat a
    committed `"\n"` like Enter.

**X11, XIM** (`zed-xim 0.4.0-zed`, used by fcitx5 `XMODIFIERS=@im=fcitx` and ibus):
- Input style `PREEDIT_CALLBACKS` (on-the-spot). The candidate window is positioned via `SpotLocation`, set to the
  bottom-right of the IME area ([x11/client.rs L278-L320, L828-L858](https://docs.rs/crate/gpui_ce_linux/0.3.0/source/src/linux/x11/client.rs#278-320)).
- **Bug 1 (startup race):** `update_ime_position` can send `XIM_SET_IC_VALUES` with id 0 before the IM is open.
  fcitx5 then replies with an `XIM_ERROR`, and XIM is dropped for the rest of the session ("4 of 5 launches"). This
  was reported against gpui-ce 0.3.0 in [#398](https://github.com/gpui-ce/gpui-ce/issues/398) (closed by the vouch bot,
  **not fixed**: `main` still lacks the guard, see
  [main x11/client.rs L261-L303](https://github.com/gpui-ce/gpui-ce/blob/150633ad50feab986d737c6b097c4aa2f8978fd6/crates/gpui_linux/src/linux/x11/client.rs#L261-L303)).
  Upstream Zed has the related bug [#60578](https://github.com/zed-industries/zed/issues/60578) (no reconnect after `XIMClientError`).
- **Bug 2 (Japanese preedit duplicated):** `zed-xim` depends on `xim-ctext ^0.3.0`. The 0.3.0 COMPOUND_TEXT decoder
  turns `にほんご` into `にほんにほんご` while typing (the committed text is correct). The fix is in xim-ctext ≥0.4.1, but the
  `^0.3.0` requirement keeps it out (Zed [#66087](https://github.com/zed-industries/zed/issues/66087); our
  0.3.0 lockfile has `xim-ctext 0.3.0`, [gpui_ce_linux Cargo.lock L5737-L5744](https://docs.rs/crate/gpui_ce_linux/0.3.0/source/Cargo.lock#5737-5744)).

**Recommendation.** Treat **Wayland + text-input-v3 as the supported Japanese input path** (owner decision
2026-12-03: Wayland primary). **X11 is best-effort, with no XIM patches for now.** Document the two XIM bugs as
known issues. The `[patch.crates-io]` fix (a `gpui_ce_linux` with the #398 guard, and a `xim-ctext` 0.3.x backport of
[xim-rs@9ec8406](https://github.com/Riey/xim-rs/commit/9ec84062d5350b02937f3e02cb3c9588fad5dd3d)) stays on record
in §8.6 in case that decision changes.
`Window::show_character_palette()` (Ctrl-Space in the default bindings) launches the desktop emoji/character picker
([text-input.md L228-L230](https://docs.rs/crate/gpui-ce/0.3.0/source/docs/guides/text-input.md#228-230);
[wayland/client.rs L722-L739](https://docs.rs/crate/gpui_ce_linux/0.3.0/source/src/linux/wayland/client.rs#722-739)).
Ctrl-Space often toggles fcitx5 too, so consider unbinding it.

### 4.2 Fonts and CJK fallback

- On Linux, `.SystemUIFont` resolves to **"IBM Plex Sans"**. The extra fallbacks are
  `Lilex, Ubuntu, Cantarell, Noto Sans, DejaVu Sans, Arial`, and **no CJK or emoji family is listed**
  ([gpui_ce_linux platform.rs L128-L142](https://docs.rs/crate/gpui_ce_linux/0.3.0/source/src/linux/platform.rs#128-142)).
  The default `TextStyle` uses `.SystemUIFont`, 1 rem (16 px), and line-height φ≈1.618
  ([style.rs L751-L755](https://docs.rs/crate/gpui-ce/0.3.0/source/src/style.rs#751-755)).
- Lookup order: the requested family, then that `Font`'s `fallbacks` (`FontFallbacks`), then the system fallback list
  ([gpui_ce_parley text_system.rs L1459-L1490](https://docs.rs/crate/gpui_ce_parley/0.3.0/source/src/text_system.rs#1459-1490);
  [font_fallbacks.rs L6-L39](https://docs.rs/crate/gpui-ce/0.3.0/source/src/text_system/font_fallbacks.rs#6-39)).
  After that, Parley asks fontique for a **per-script** fallback with `FallbackKey::new(script, locale)`
  ([parley 0.11.1 shape/mod.rs L559](https://docs.rs/crate/parley/0.11.1/source/src/shape/mod.rs#559)).
  However, **gpui-ce never sets a locale**, because a grep for "locale" in `gpui_ce_parley` and `text_system/font.rs` finds nothing.
  **[INFERENCE]** Han ideographs can then be drawn from whatever CJK face fontconfig ranks first for the Han script,
  which may be the **SC/TC variant** and gives the wrong Japanese glyph shapes (e.g. 直, 骨, 写).
- **Fix (integrator default 2026-12-03):** set the **system** `"Noto Sans CJK JP"` as the explicit primary family at
  the root, with `Font::fallbacks = ["Noto Sans CJK JP", "Noto Sans JP", "Noto Color Emoji"]`. **No font is bundled**,
  and LINE Seed JP is not used. The NixOS host must therefore install `noto-fonts-cjk-sans` (§3.4). At startup, check
  that the family is in `cx.text_system().all_font_names()`. If it is missing, log a warning and show a one-time
  Japanese notice (「Noto Sans CJK JP が見つかりません」). Bundling via `add_fonts(..)` before the first layout
  ([text.md L223-L251](https://docs.rs/crate/gpui-ce/0.3.0/source/docs/guides/text.md#223-251)) stays available
  as a fallback option. See typography notes in [ui-oklch.md §6](ui-oklch.md#6-japanese-ui-typography).
- **Color emoji:** Linux uses Swash. CBDT bitmap emoji (Noto Color Emoji as packaged by most distros) work, and 0.3.x/main
  carry CBDT fixes. **COLRv1 is not rasterized** ([platforms.md L97-L99](https://docs.rs/crate/gpui-ce/0.3.0/source/docs/platforms.md#97-99);
  [CHANGELOG L35-L45](https://github.com/gpui-ce/gpui-ce/blob/150633ad50feab986d737c6b097c4aa2f8978fd6/CHANGELOG.md#L35-L45)),
  so do not pick a COLRv1-only emoji font.

### 4.3 Line breaking

Parley 0.11.1 breaks lines with ICU4X `LineSegmenter::new_dictionary` (UAX #14). The `WordBreak` style selects
`LineBreakWordOption::{Normal, BreakAll, KeepAll}`, and the default is Normal
([parley analysis/mod.rs L57-L109](https://docs.rs/crate/parley/0.11.1/source/src/analysis/mod.rs#57-109)).
UAX #14 already forbids a line starting with closing punctuation (`。、」`) and a line ending with opening brackets
(`「`). The *strictness* (CSS `line-break: strict|normal|loose`, which decides whether small kana and `ー` may start a
line) is left at ICU4X's default and is **not exposed by gpui-ce** **[UNVERIFIED which default applies]**. For chat
bubbles this is acceptable. Long URLs need `overflow-wrap`-like behaviour, so test it.

### 4.4 Selection and copy of message text

Plain `div().child(text)` is not selectable. The options are:
1. `gpui_base::SelectableText` (a window-scoped selection across several runs). It needs one `TextSelectionLayer`
   above the content and `gpui_base::init`
   ([selectable_text.rs L11-L27](https://docs.rs/crate/gpui_ce_components_base/0.3.0/source/src/selectable_text.rs#11-27)).
2. A read-only `text_area` (`accepts_input(false)`), which remains focusable, selectable and copyable
   ([text-input.md L199-L202](https://docs.rs/crate/gpui-ce/0.3.0/source/docs/guides/text-input.md#199-202)).
   This is heavier per row, so use it only in a "select text" dialog.
3. A context-menu "コピー" action that writes the whole message: `cx.write_to_clipboard(ClipboardItem::new_string(s))`.

Recommended for MVP: option 3, then option 1.

How line-gui does option 1 (issue #54, checked 2026-12-10 against the 0.3.0 sources):
- The kit's `Root` already mounts the `TextSelectionLayer` and copies the window selection on its `Copy` action
  (Ctrl+C in the `Root` context) ([root.rs L264-L294](https://docs.rs/crate/gpui_ce_components_base/0.3.0/source/src/root.rs#264-294)).
  A focused input (the composer, the search entry) takes Ctrl+C first and copies its own, possibly empty,
  selection, so the main view copies a non-empty window selection in the capture phase.
- `SelectableText` lays out `StyledText::new(text)` with no highlights
  ([selectable_text.rs L44-L53](https://docs.rs/crate/gpui_ce_components_base/0.3.0/source/src/selectable_text.rs#44-53)),
  so links and mentions need an element of our own that registers through the same public
  `TextSelectionHandle` / `TextSelectionRegistration` / `TextSelectionRun` API.
- A `StyledText` laid out inside gpui's inline layout (a paragraph of inline pieces) skips its own prepaint and
  paint, so it has no bounds to project a selection onto
  ([text.rs L1195-L1222](https://docs.rs/crate/gpui-ce/0.3.0/source/src/elements/text.rs#1195-1222)). Inline emoji
  therefore stay in the one `StyledText`: the placeholder run is transparent and widened with
  `TextRun::letter_spacing` ([text_run.rs L50-L51](https://docs.rs/crate/gpui-ce/0.3.0/source/src/text_system/text_run.rs#50-51)),
  and the image is painted over it.
- Copies of several participants are joined with `\n` in document order
  ([text_selection.rs L623-L635](https://docs.rs/crate/gpui_ce_components_base/0.3.0/source/src/text_selection.rs#623-635)).

---

## 5. Programming model (0.3.0) in one page

The concept docs live inside the crate under `docs/concepts/*` and `docs/guides/*` (rendered at
<https://docs.rs/gpui-ce/0.3.0/gpui/_documentation/>).

| Concept | 0.3.0 API (verified names) |
|---|---|
| Start | `gpui_platform::application().with_assets(registry).with_http_client(client).with_quit_mode(QuitMode::LastWindowClosed).run(\|cx: &mut App\| { ... })` ([start-a-project.md L68-L90](https://docs.rs/crate/gpui-ce/0.3.0/source/docs/guides/start-a-project.md#68-90); [app.rs L285](https://docs.rs/crate/gpui-ce/0.3.0/source/src/app.rs#285)) |
| Window | `cx.open_window(WindowOptions::default().app_id(..).window_decorations(..).window_min_size(..), \|window, cx\| cx.new(\|cx\| Root::new(..)))`. `WindowOptions` is a `derive_setters` builder ([platform.rs L3671-L3761](https://docs.rs/crate/gpui-ce/0.3.0/source/src/platform.rs#3671-3761)) |
| State | `Entity<T>` (strong), `WeakEntity<T>`. `cx.new(\|cx\| T)`, `entity.read(cx)`, `entity.update(cx, \|t, cx\| ..)`, `cx.notify()` |
| Views | `impl Render for T { fn render(&mut self, &mut Window, &mut Context<Self>) -> impl IntoElement }`. Stateless components use `#[derive(IntoElement)] struct X; impl RenderOnce for X` ([element.rs L391, L463](https://docs.rs/crate/gpui-ce/0.3.0/source/src/element.rs#391-463)) |
| Events | `impl EventEmitter<E> for T`, `cx.emit(e)`, `cx.subscribe(&entity, \|this, src, e, cx\| ..)`, `cx.observe(&entity, ..)`. Keep the returned `Subscription` alive |
| Globals | `impl Global for G`, `cx.set_global(g)`, `cx.update_global`, `cx.observe_global::<G>(..)`, `cx.refresh_windows()` ([app.rs L1529, L3011, L3066](https://docs.rs/crate/gpui-ce/0.3.0/source/src/app.rs#1529-3066)) |
| Styling | Tailwind-like `Styled` methods: `.flex().gap_2().px_3().rounded_lg().bg(c).text_color(c)`. `bg` takes `Into<Fill>` and `text_color` takes `impl IntoColor<Hsla>` (palette trait), so `Rgba`, `Hsla` and `palette::Oklcha` all work ([styled.rs L875-L931](https://docs.rs/crate/gpui-ce/0.3.0/source/src/styled.rs#875-931); [color.rs L621-L630](https://docs.rs/crate/gpui-ce/0.3.0/source/src/color.rs#621-630)) |
| Interaction | `.id("x")` makes an element stateful (needed for `on_click`, scrolling, animation state). `.on_click(cx.listener(\|this, ev, window, cx\| ..))`, `.on_mouse_down(MouseButton::Right, ..)`, `.hover_style(\|s\| ..)` |
| Actions / keys | `actions!(line, [Send, NextChat])`, `cx.bind_keys([KeyBinding::new("ctrl-enter", Send, Some("Composer"))])`, `.key_context("Composer").on_action(cx.listener(Self::send))` ([README L52-L80](https://github.com/gpui-ce/gpui-ce/blob/150633ad50feab986d737c6b097c4aa2f8978fd6/README.md#L52-L80); [troubleshooting.md L91-L115](https://docs.rs/crate/gpui-ce/0.3.0/source/docs/guides/troubleshooting.md#91-115)) |
| Focus | `FocusHandle` from `cx.focus_handle()`, `impl Focusable`, `.track_focus(&h)`, `window.focus(&h, cx)`. Bindings resolve along the focus path, and the deepest context wins |
| Overlays | `deferred(child)` (paint later, on top) + `anchored()` (position relative to a point/corner, fits the viewport) ([deferred.rs L40](https://docs.rs/crate/gpui-ce/0.3.0/source/src/elements/deferred.rs#40); [anchored.rs L105](https://docs.rs/crate/gpui-ce/0.3.0/source/src/elements/anchored.rs#105)). Context menus / popovers / dialogs come from `gpui_component` (§7) |
| Custom draw | `canvas(prepaint, paint)` or `impl Element`. `window.paint_quad(PaintQuad::new(bounds)...)` |
| Pitfalls | Updating an entity from within its own update panics ("already being updated"), so use `cx.defer` ([troubleshooting.md L40-L69](https://docs.rs/crate/gpui-ce/0.3.0/source/docs/guides/troubleshooting.md#40-69)). Scroll containers need `.id()` + `overflow_y_scroll()` + a bounded height, and flex children need `min_h_0`/`min_w_0` ([L117-L159](https://docs.rs/crate/gpui-ce/0.3.0/source/docs/guides/troubleshooting.md#117-159)). Use `+ use<>` on `impl IntoElement` helpers that take `cx` (Rust 2024 capture rules) ([L283-L308](https://docs.rs/crate/gpui-ce/0.3.0/source/docs/guides/troubleshooting.md#283-308)) |

### 5.1 Async: executors, tasks, tokio

The two executors are described in
[concepts/executors.md L40-L47](https://docs.rs/crate/gpui-ce/0.3.0/source/docs/concepts/executors.md#40-47):

| | Foreground | Background |
|---|---|---|
| Thread | main (calloop) | worker pool |
| Bounds | `'static` | `Send + 'static` |
| Can touch entities/windows | yes, via `AsyncApp`/`AsyncWindowContext` | no |
| Spawn | `cx.spawn(async move \|weak_this, cx\| ..)`, `cx.spawn_in(window, ..)` | `cx.background_spawn(fut)` |

- A `Task<T>` is **cancelled when dropped**. Store it in a field, `.await` it, or `.detach()`/`.detach_and_log_err(cx)`
  ([async-work.md L69-L103](https://docs.rs/crate/gpui-ce/0.3.0/source/docs/guides/async-work.md#69-103)).
- Use `cx.background_executor().timer(d)` for timers and `fut.with_timeout(d, executor)` for timeouts.
- **tokio bridge (`gpui_ce_tokio` 0.3.0).** `gpui_ce_tokio::init(cx)` creates its own runtime with 2 worker
  threads. `init_from_handle(cx, handle)` reuses ours. `Tokio::spawn(cx, fut) -> Task<Result<R, JoinError>>` and
  `Tokio::spawn_result`, where dropping the gpui `Task` aborts the tokio task, and `Tokio::handle(cx)`
  ([gpui_tokio.rs L8-L99](https://docs.rs/crate/gpui_ce_tokio/0.3.0/source/src/gpui_tokio.rs#8-99);
  [async-work.md L269-L288](https://docs.rs/crate/gpui-ce/0.3.0/source/docs/guides/async-work.md#269-288)).
  Its tokio dependency is `tokio = "1"` with `rt-multi-thread`, which is compatible with our 1.54.
- **`tokio::sync` channels are runtime-agnostic.** A gpui foreground task can `.await` a
  `tokio::sync::mpsc::Receiver` without being inside a tokio runtime. Only `*_timeout` methods need the runtime
  ([tokio 1.54.1 sync docs, "Runtime compatibility"](https://docs.rs/tokio/latest/tokio/sync/index.html#runtime-compatibility)).
  This is the pattern we use for daemon events (§8.2).

```rust
// Sketch (gpui-ce 0.3.0 API): pump daemon events into an entity on the main thread.
let store = cx.new(|_| Store::default());
let mut rx: tokio::sync::mpsc::Receiver<DaemonEvent> = ipc.subscribe();
let weak = store.downgrade();
cx.spawn(async move |cx| {
    while let Some(ev) = rx.recv().await {           // runtime-agnostic recv
        if weak.update(cx, |s, cx| { s.apply(ev); cx.notify(); }).is_err() { break }
    }
}).detach();
```

### 5.2 Images, avatars, stickers

- `img(source)` takes these sources:
  - URL string: uses the app `HttpClient`.
  - Other string: an `AssetRegistry` key.
  - `PathBuf`/`&Path`: a file.
  - `Arc<Image>`: encoded bytes.
  - `Arc<RenderImage>`: decoded frames, **in BGRA**.

  Loading and decoding start during layout and run in the background.
  `with_loading`/`with_fallback`, `object_fit(ObjectFit::Cover)`, `.rounded_full()` and `grayscale(true)` are available
  ([images-and-assets.md L8-L126](https://docs.rs/crate/gpui-ce/0.3.0/source/docs/guides/images-and-assets.md#8-126)).
- **The `HttpClient` trait is GET-only, with no request headers**, and returns `{status, body}`
  ([http_client.rs L15-L38](https://docs.rs/crate/gpui-ce/0.3.0/source/src/http_client.rs#15-38)). The default is
  `NullHttpClient`, which fails. LINE media (OBS) needs auth headers [see line-api.md](line-api.md), so **the
  daemon must download media to the cache directory and the GUI renders `img(PathBuf)`**. This also keeps tokens out of
  the GUI.
- **Caching.** A request is cached app-wide **including failures**. Evict with `ImageSource::remove_asset`, or scope a
  cache with `image_cache(retain_all("chat-<id>"))` so it is freed when the subtree disappears
  ([images-and-assets.md L210-L242](https://docs.rs/crate/gpui-ce/0.3.0/source/docs/guides/images-and-assets.md#210-242)).
- **Animation.**
  - GIF and animated WebP loaded from URL, path or asset play in a loop.
  - Animated WebP passed as `Image` bytes shows only the first frame.
  - Playback pauses while the window is inactive or `reduce_motion` is set
    ([images-and-assets.md L244-L251](https://docs.rs/crate/gpui-ce/0.3.0/source/docs/guides/images-and-assets.md#244-251)).
  - Frame advance keeps its state in element state, so give animated `img` elements an `.id()`. Without a global id
    the state is `None`, the image stays on frame 0 and no animation frame is requested
    ([img.rs L433-L531](https://docs.rs/crate/gpui-ce/0.3.0/source/src/elements/img.rs#433-531)). Checked on
    2026-12-09 (issue #22): an APNG sticker with an id animates in the active window and stops while the window is
    inactive.
- **APNG is not animated.** The decoder only builds frame lists for GIF and WebP
  ([img.rs L825-L870](https://docs.rs/crate/gpui-ce/0.3.0/source/src/elements/img.rs#825-870)). LINE animated stickers are
  APNG (**[UNVERIFIED here]**, see [line-api.md](line-api.md)). Workaround: decode APNG ourselves with
  `image::codecs::png::PngDecoder::apng()` on a background executor. Convert RGBA to BGRA (as gpui does), build
  `RenderImage::new(frames)` and pass `img(Arc<RenderImage>)`. The animation loop accepts any multi-frame
  `RenderImage` ([img.rs L459-L489](https://docs.rs/crate/gpui-ce/0.3.0/source/src/elements/img.rs#459-489)). Cache the
  decoded `Arc` per sticker id, since frames are large.
- **Own image caches.** An `img` can take its decoded image from any `ImageCache` (`Img::image_cache`); the cache's
  `load` gets the resource, decodes it however it likes and notifies the view that asked
  ([image_cache.rs L214-L231](https://docs.rs/crate/gpui-ce/0.3.0/source/src/elements/image_cache.rs#214-231)).
  Evicting an image must remove its textures from the windows with `App::drop_image`
  ([app.rs L3803-L3818](https://docs.rs/crate/gpui-ce/0.3.0/source/src/app.rs#3803-3818)). line-gui decodes APNG this
  way, so `img(path)` stays the API for stickers.

### 5.3 Long chat histories: `list` + `ListState`

Use **`list`** (variable height) for the timeline. `uniform_list` only fits equal-height rows (chat list sidebar)
([lists-and-scrolling.md L86-L149](https://docs.rs/crate/gpui-ce/0.3.0/source/docs/guides/lists-and-scrolling.md#86-149)).

| Need | API |
|---|---|
| Create | `ListState::new(count, ListAlignment::Bottom, px(400.))` (overdraw band) ([list.rs L405](https://docs.rs/crate/gpui-ce/0.3.0/source/src/elements/list.rs#405)) |
| Stick to newest | `set_follow_mode(FollowMode::Tail)`, which "keeps the end in view, and resumes doing so when the user scrolls back to the end" ([list.rs L179-L189](https://docs.rs/crate/gpui-ce/0.3.0/source/src/elements/list.rs#179-189)) |
| New message | `splice(n..n, 1)` then `cx.notify()` |
| Older page loaded | `splice(0..0, k)`. Rows after the range keep their measurements ([list.rs L636-L655](https://docs.rs/crate/gpui-ce/0.3.0/source/src/elements/list.rs#636-655)) |
| Edited / image loaded (height changed) | `remeasure_items(ix..ix+1)` |
| Font size change | `remeasure()` |
| Jump | `scroll_to_reveal_item(ix)`, `scroll_to_end()`, `logical_scroll_top()` |
| Load-more trigger | `set_scroll_handler(\|ev, window, cx\| ev.visible_range ..)` |

Unmeasured rows count as 0 px until rendered, so the scrollbar thumb may jump. `with_uniform_item_height(px(56.))`
gives an estimate ([lists-and-scrolling.md L252-L265](https://docs.rs/crate/gpui-ce/0.3.0/source/docs/guides/lists-and-scrolling.md#252-265)).
`gpui_component::MessageScroller` wraps exactly this pattern: Tail follow, `append`, `prepend` (anchor-preserving),
jump-to-latest button, bottom fade
([message_scroller.rs L21-L162](https://docs.rs/crate/gpui_ce_components/0.3.0/source/src/message_scroller.rs#21-162)).

Details that matter for a chat timeline (read in list.rs, 2026-12-09):

- `splice` shifts the scroll anchor (`ListOffset { item_ix, offset_in_item }`) by the inserted count when the range
  lies above the top row, so a prepended page keeps the visible rows in place; a range that *contains* the top row
  snaps the view to the range start ([list.rs L653-L710](https://docs.rs/crate/gpui-ce/0.3.0/source/src/elements/list.rs#653-710)).
  Keep rows whose content depends on their neighbours (date headers, sender names) inside those rows, so loading
  older history is a pure insertion and only the old first row needs `remeasure_items`.
- The scroll handler fires for wheel and touchpad scrolls only, not for `scroll_to*` or scrollbar drags, and runs
  while the list state is borrowed: defer any `ListState` calls
  ([list.rs L1261-L1275](https://docs.rs/crate/gpui-ce/0.3.0/source/src/elements/list.rs#1261-1275)).
  `item_is_above_viewport(0)` / `item_is_below_viewport(count - 1)` after a frame tell whether the oldest / newest
  row is visible ([list.rs L1126-L1160](https://docs.rs/crate/gpui-ce/0.3.0/source/src/elements/list.rs#1126-1160)).

### 5.4 Text input (composer)

`gpui_ce_elements::editable_text::{EditableTextState, StringStorage, text_input, text_area, TextChanged}`:
- Create the state **once** (`cx.new(|cx| EditableTextState::new(StringStorage::default(), cx))`) and pass
  `.state(entity.downgrade())`.
- Install editing keys once: `cx.bind_keys(default_bindings().as_keybindings(Some(DEFAULT_INPUT_CONTEXT)))`.
  **Without this, Backspace and undo do nothing.**
- `emplace("")` clears (it is undoable). A single-line Enter propagates, so bind Enter in the parent context to send.
  `text_area` inserts a newline on Enter.

Sources: [text-input.md L3-L214](https://docs.rs/crate/gpui-ce/0.3.0/source/docs/guides/text-input.md#3-214) and
the `examples/text_input.rs` example in the crate.

For LINE-like behaviour, use a `text_area` with `min_h`/`max_h` + `overflow_y_scroll()`. Bind **Enter = send,
Shift+Enter = newline** in our `"Composer"` context, and make it configurable. Do not send while IME composition is
active: committed `"\n"` from fcitx5 (§4.1) and `marked_text_range().is_some()` need care **[INFERENCE]**.

**What the composer (issue #21) uses instead, checked 2026-12-09 against the 0.3.0 sources.** The component kit's
`gpui_component::input::{Textarea, TextareaState}` (an `InputBaseState<TextareaMode>`) covers more of the composer
than `text_area`:
- `TextareaState::new(window, cx).auto_grow(min_rows, max_rows)` grows with the content
  ([state.rs L9979](https://docs.rs/crate/gpui_ce_components_base/0.3.0/source/src/input/base/state.rs#9979)).
- Enter, Shift+Enter and Ctrl+Enter are one action, `input::Enter { secondary, shift }`, bound in the `"Input"` key
  context ([state.rs L49-L68, L144-L170](https://docs.rs/crate/gpui_ce_components_base/0.3.0/source/src/input/base/state.rs#49-68)).
  A multi-line state inserts a newline unless `submit_on_enter(true)` is set, and then emits
  `InputEvent::PressEnter { secondary, shift }`
  ([L1932-L2047](https://docs.rs/crate/gpui_ce_components_base/0.3.0/source/src/input/base/state.rs#1932-2047)).
  A parent's `capture_action::<Enter>` listener runs before the input's (gpui dispatches actions capture-first,
  [window.rs L8355-L8376](https://docs.rs/crate/gpui-ce/0.3.0/source/src/window.rs#8355-8376)), so the composer
  decides send/newline itself and can check `marked_text_range` (the state implements `EntityInputHandler`).
- **Atomic inline tokens**: `replace_with_token` / `replace_range_with_token` put an `InlineToken { id, text,
  label }` over a byte range; `content()` returns the text with every token's current range, and
  `set_value(InputContent)` restores both. Edits before a token shift it; an edit that touches a token is widened
  to the whole token, so a token is never split; token edits are refused during an IME composition
  ([inline_tokens.rs L253-L425](https://docs.rs/crate/gpui_ce_components_base/0.3.0/source/src/input/base/inline_tokens.rs#253-425)).
  `Textarea::token(..)` renders each token (we draw LINE emoji as their image).
- `Textarea::on_paste(..)` sees the `ClipboardItem` before text insertion and can consume image and file pastes
  ([textarea.rs L144-L159](https://docs.rs/crate/gpui_ce_components/0.3.0/source/src/input/textarea.rs#144-159)).
  On Wayland gpui reads the text MIME types first and an image only when there is no text, and it never reads
  `text/uri-list` from other programs
  ([wayland/clipboard.rs L98-L136, L193-L211](https://docs.rs/crate/gpui_ce_linux/0.3.0/source/src/linux/wayland/clipboard.rs#98-136)),
  so copied files arrive as text and screenshots as images.
- `cx.prompt_for_paths` opens the xdg-desktop-portal FileChooser through ashpd on Linux
  ([platform.rs L826-L880](https://docs.rs/crate/gpui_ce_linux/0.3.0/source/src/linux/platform.rs#826-880)).

### 5.5 Testing and dev tools

- `TestApp` / `#[gpui::test]` with simulated input and clock (`simulate_input`, `simulate_keystrokes`,
  `run_until_parked`, `advance_clock`).
- Feature `inspector` for the element inspector, `hot-patching` (subsecond) for live render-code patching, and
  `leak-detection`.

Sources: [async-work.md L290-L295](https://docs.rs/crate/gpui-ce/0.3.0/source/docs/guides/async-work.md#290-295);
[CHANGELOG L201](https://github.com/gpui-ce/gpui-ce/blob/150633ad50feab986d737c6b097c4aa2f8978fd6/CHANGELOG.md#L201).

---

## 6. Component libraries

| Library | Version (2026-12-03) | GPUI it builds on | Usable with our gpui-ce 0.3.0? | License |
|---|---|---|---|---|
| **gpui-ce/gpui-component** (`gpui_ce_components`, `gpui_ce_components_base`, `gpui_ce_kit`) | **0.3.0** on crates.io (2026-11-05) | `gpui-ce =0.3.0`, `gpui_ce_platform =0.3.0` ([Cargo.toml L277-L279](https://docs.rs/crate/gpui_ce_components/0.3.0/source/Cargo.toml#277-279)) | **Yes** | Apache-2.0 |
| longbridge/gpui-kit (`gpui-component`, `gpui-base`, `gpui-kit`) | 0.12.0 (2026-11-30) | `gpui-pre =0.3.15` (Zed snapshot), with `gpui-fast` optional | **No** | Apache-2.0 (+ CC BY 4.0 docs) |
| gpuikit (iamnbutler), adabraka-ui, Bezel, guise, Base GPUI | various | upstream/gpui-unofficial | No | various |

Sources: crates.io dependency API; longbridge Cargo.toml at
[`2092e1c`](https://github.com/longbridge/gpui-kit/blob/2092e1c24b8102203af92643f17c15a9798e2819/Cargo.toml);
[archipelago manifest](https://gpui-archipelago.github.io/manifest).

Notes on the gpui-ce fork:

- **Version skew.** The GitHub repo `gpui-ce/gpui-component` default branch is at
  [`d248729`](https://github.com/gpui-ce/gpui-component/tree/d248729826757c96133ab723da3fee1cd2ed0ad6) (2026-10-27) and its
  manifest still says 0.2.0. The 0.3.0 crates record VCS sha `8c9a74b5d0179abacb0c40f769a59e6bc87b7a64` (not on a public
  branch at the time of checking). **Read the crate sources on docs.rs, not the repo.**
- **Lib names.** `gpui_component`, `gpui_base`, `gpui_kit`. Call `gpui_component::init(cx)` at startup
  ([lib.rs L122-L147](https://docs.rs/crate/gpui_ce_components/0.3.0/source/src/lib.rs#122-147)). `gpui_kit::open_window`
  mounts the required `Root` ([README L153-L166](https://docs.rs/crate/gpui_ce_components/0.3.0/source/README.md#153-166)).
- **Widgets we need.** The `gpui_component` modules cover:

  | Need | Modules |
  |---|---|
  | Text input with IME | `input` (Input/TextArea) |
  | Lists | `list` (List + delegate), `VirtualList` |
  | Chat | **`message`, `bubble`, `message_scroller`, `attachment`** |
  | Badges, avatars | `avatar` (+ group), `badge` |
  | Overlays | `popover`, `menu::{context_menu, popup_menu, dropdown_menu}`, `dialog`, `sheet` |
  | Chrome | `scroll` (scrollbar), `tabs` (base), `sidebar`, `title_bar` + `window_border` (CSD) |
  | Feedback | `notification` (in-app toasts), `tooltip`, `skeleton`, `spinner` |
  | Rich text | `text` (markdown/html `TextView`) |

  Module list: [gpui_ce_components 0.3.0 src/](https://docs.rs/crate/gpui_ce_components/0.3.0/source/src/).
- **Theming.** `Theme { colors: ThemeColor, mode, font_family, font_size, .. }` is a global. `ThemeColor` is a
  flat struct of `Hsla` fields: `background, foreground, primary, primary_foreground, muted, muted_foreground, border,
  ring, selection, danger, warning, success, popover, sidebar, list_active, input, caret, …`
  ([theme/mod.rs L146-L167](https://docs.rs/crate/gpui_ce_components/0.3.0/source/src/theme/mod.rs#146-167);
  [theme_color.rs L61-L347](https://docs.rs/crate/gpui_ce_components/0.3.0/source/src/theme/theme_color.rs#61-347)).
  - Theme JSON files accept only `#RRGGBB[AA]` or Tailwind names, **not `oklch()` strings**
    ([theme/color.rs L702-L779](https://docs.rs/crate/gpui_ce_components/0.3.0/source/src/theme/color.rs#702-779)).
  - The crate has an `oklch(l, c, h) -> Hsla` helper with **per-channel clipping**
    ([theme/color.rs L140-L154](https://docs.rs/crate/gpui_ce_components/0.3.0/source/src/theme/color.rs#140-154)).
  - `ThemeRegistry::watch_dir` hot-reloads a JSON theme directory via `notify`
    ([registry.rs L98-L110, L186-L220](https://docs.rs/crate/gpui_ce_components/0.3.0/source/src/theme/registry.rs#98-220)).
  - We will map our OKLCH tokens onto `Theme::global_mut(cx).colors` ourselves (see [ui-oklch.md §5.6](ui-oklch.md#56-applying-the-palette-in-gpui-ce)).
- **i18n.** It uses `rust_i18n` with `en`, `zh-*` and `it` strings, and **no `ja`** ([locales/ui.yml](https://docs.rs/crate/gpui_ce_components/0.3.0/source/locales/ui.yml#1-12)).
  A few built-in labels (dialog OK/Cancel, date-picker month names, "Remove/Retry" on attachments) would show English.
  Always pass our own Japanese labels. Calling `set_locale("ja")` falls back to `en`.
- **Weight.** It pulls in `ropey`, `markdown`, `notify`, `rust-i18n`, `resvg`, `chrono`, and optional tree-sitter.
  Expect a noticeably longer clean build.

**Recommendation (integrator default 2026-12-03).** Use **`gpui_ce_components` 0.3.0** for overlays, menus,
dialogs, scrollbars, the CSD title bar, avatars and badges, and possibly `MessageScroller`. The message bubble and
composer are our own views, so the LINE-specific layout (read receipts "既読", timestamps, sticker sizing,
the 「暗号化されていません」 badge) stays under our control. If the dependency weight or fork lag becomes a problem,
fall back to `gpui_ce_elements` + `gpui_base` only.

### 6.1 Icons

**Owner decision (2026-12-08): Hugeicons free everywhere**, including the built-in widgets of
`gpui_ce_components`. No Hugeicons Pro and no icon crate.

How the kit draws icons:

- `gpui_component::IconName` resolves to an asset path `icons/<lucide-name>.svg`
  ([icon.rs L13-L38](https://docs.rs/crate/gpui_ce_components/0.3.0/source/src/icon.rs#13-38)). The 104 paths are
  listed in `gpui_ce_components_assets`
  ([default-icons.txt L1-L104](https://docs.rs/crate/gpui_ce_components_assets/0.3.0/source/default-icons.txt#1-104)),
  a hard dependency of `gpui_ce_components`
  ([Cargo.toml L289-L291](https://docs.rs/crate/gpui_ce_components/0.3.0/source/Cargo.toml#289-291)) that bundles
  Lucide 1.43.0 (ISC; the Feather-derived icons MIT)
  ([README L51-L53, L110-L113](https://docs.rs/crate/gpui_ce_components_assets/0.3.0/source/README.md#51-113)).
- The application chooses the files: it registers an `AssetSource`, and the kit's Lucide `Assets` is only one
  option ([README L55-L69](https://docs.rs/crate/gpui_ce_components_assets/0.3.0/source/README.md#55-69)).
- gpui renders an SVG as an alpha mask and tints it with the element's text colour
  ([svg_renderer.rs L278-L299](https://docs.rs/crate/gpui-ce/0.3.0/source/src/svg_renderer.rs#278-299)). The stroke
  colour inside a file does not matter, and icons take their colour from the OKLCH tokens.

Hugeicons (checked 2026-12-08):

- The free set is 6,143 Stroke Rounded SVGs in `icons/` of
  [hugeicons/hugeicons @ `d6da3bb`](https://github.com/hugeicons/hugeicons/tree/d6da3bbb86dab22c2a6659430cce2782f699a115/icons)
  (2026-12-01), under MIT
  ([LICENSE.md](https://github.com/hugeicons/hugeicons/blob/d6da3bbb86dab22c2a6659430cce2782f699a115/LICENSE.md);
  [README L192-L196](https://github.com/hugeicons/hugeicons/blob/d6da3bbb86dab22c2a6659430cce2782f699a115/README.md#L192-L196)).
- Pro icons are a separate product. Their licence forbids putting them in an open-source repository, and every
  developer who touches them needs a seat ([licensing FAQ](https://hugeicons.com/faq/general/license),
  [licence agreement](https://hugeicons.com/license-agreement)).
- Since `@hugeicons/core-free-icons` 4.3 the free set also carries Lucide-compatible names. Hugeicons documents how
  to resolve a Lucide name (same name, Lucide's alias, the `-01` variant, a curated table)
  ([from-lucide.md L3-L5, L70-L128](https://github.com/hugeicons/hugeicons/blob/d6da3bbb86dab22c2a6659430cce2782f699a115/skills/hugeicons-migrate/references/from-lucide.md#L3-L128)).
- Rust crates (crates.io search, 2026-12-08): [`gpui-hugeicons`](https://crates.io/crates/gpui-hugeicons) 0.1.0
  (2026-08-07) depends on Zed's `gpui ^0.2.2`, not gpui-ce, so its `AssetSource` and `Icon` do not fit our
  application, and it would compile a second GPUI. It bundles an older catalogue (Hugeicons 1.1.9, 4,497 SVGs) and
  has one maintainer and a single-commit repository. The other crates target egui
  (`shadcn-egui-icons-hugeicons`), Iced (`softfern-icons`) or Native Shell (`supernsh-icons-hugeicons`).

As built in `app/line-gui`:

- `assets/hugeicons.tsv` maps each asset path to a Hugeicons name. It covers every path in `default-icons.txt`, so
  the built-in widgets draw Hugeicons too. Names follow Hugeicons' rules above, except where the shape differed;
  gpui-kit's own icons (`close`, `dash`, `window-*`, `resize-corner`, `sort-*`) are matched by shape. The free set
  has no filled star, so `star-fill` is the outline star with a fill added.
- `scripts/sync-hugeicons` downloads the listed SVGs unchanged from the pinned commit into `assets/icons/` and
  upstream's `LICENSE.md` into `assets/LICENSE-HUGEICONS.md`; `--check` compares without writing.
- `line-gui` registers only its own `assets::Assets` (rust-embed). A unit test fails when a gpui-component bump
  adds an icon path that the map does not cover.
- Icons for our own views get a row in the map like any other.

---

## 7. Example apps worth reading

| App | Why | GPUI flavour (API differs!) |
|---|---|---|
| gpui-ce `examples/` in the 0.3.0 crate: `text_input.rs`, `list.rs`, `images.rs`, `notifications.rs`, `windows.rs`, `tasks.rs`, `keyboard.rs` | Exact 0.3.0 API | gpui-ce 0.3.0 |
| `gpui_ce_components` story / `message_scroller.rs`, `bubble.rs`, `message.rs` | Chat building blocks on our exact version | gpui-ce 0.3.0 |
| [lumehq/coop](https://github.com/lumehq/coop) @ `bb455871e536273d3366ce2ac9578cdcb65aab85` | A **Nostr chat client** (chat list, timeline, composer) using `gpui_tokio` | upstream Zed git (not gpui-ce) |
| [l0ng-ai/tty7](https://github.com/l0ng-ai/tty7) @ `5cc39fd486becd36425691184f98beb56ec4d8a2` | **Daemon-backed GUI**: a persistent daemon owns sessions and the GPUI app is a client. It is the same split as ours, including a tray | Zed gpui + longbridge gpui-component |
| [hummingbird](https://github.com/hummingbird-player/hummingbird), [Loungy](https://github.com/MatthiasGrandl/Loungy) | Media lists, image grids, launcher-style keyboard navigation | upstream |

Only read the upstream-based apps for their architecture. Their API calls (e.g. `cx.notify()` imports, `on_drop`, window
options) differ from gpui-ce 0.3.0 in places (§1.2).

---

## 8. Implementation notes for line4linux-rs

### 8.1 Dependency / workspace fixes

| Item | Status | Action |
|---|---|---|
| `gpui-ce = "0.3.0"` | OK (caret 0.3.x; yanked 0.3.2/0.3.3 are not selected) | Prefer `=0.3.0` to match `gpui_ce_components`' exact pin |
| `gpui_ce_platform` | **missing** | add `=0.3.0` (needed for `application()`) |
| `gpui_ce_elements` or `gpui_ce_components` | **missing** | add one (IME-capable input) |
| `gpui_ce_tokio` | missing (optional) | add if the GUI uses tokio-only libraries. Otherwise the IPC thread owns tokio |
| `palette 0.7` | in the tree via gpui-ce | add as a direct dependency to name `palette::Oklch` etc. (see [ui-oklch.md](ui-oklch.md)) |
| `image` with `png` | in the tree (`image-default-formats` default) | add directly for APNG decoding |
| `toml` | declared (workspace) | `line-gui` reads the theme file with `toml::de::DeTable` for line numbers; no `serde` derive ([ui-oklch.md §7](ui-oklch.md#7-implementation-notes-for-line4linux-rs)) |
| `ksni 0.3` | present | the tray should live in the **daemon** (§8.3). 0.3.8 provides activation tokens |
| `reqwest` | present | GUI does **not** need it (daemon downloads media) |
| `tokio-util` (`codec`) + `postcard` (`use-std`) + `serde` | **missing** | needed by `line-ipc` for the owner-mandated framing (§8.3). Both GUI and daemon depend on it |
| `futures` (`SinkExt`/`StreamExt`) | missing (already in the tree via gpui) | add directly to drive `Framed` in `line-ipc` |
| `line-core`, `line-ipc` | workspace crates | the **only** workspace crates `line-gui` may depend on. `line-core` holds the serde domain types (no I/O, no GPUI), and `line-ipc` holds the client helper. Never depend on `line-service`/`line-api`/`line-protocol` from the GUI |

### 8.2 `app/line-gui` structure (proposal)

Owner decisions (2026-12-03) that shape this section:

- **The daemon owns everything.** `line-daemon` holds the credentials, the LINE network connection and the SQLite
  database. `line-gui` is a thin client with no network access, DB or keyring.
- **IPC** runs over a Unix domain socket in `$XDG_RUNTIME_DIR`, using **length-delimited postcard frames**
  (`tokio-util` codec). It is implemented in `crates/line-ipc`. **Media is passed as file paths, not bytes.**
- **App ID** is `io.github.haruki_nikaidou.Line4Linux`. It is used as the `.desktop` file name, the Wayland
  `app_id`, and the xdg-activation / notification `desktop-entry` hint.
- **The UI is Japanese only.** Strings are plain `const &str`, with no i18n layer.

```
app/line-gui/src/
  main.rs          # logging; spawn IPC thread (ipc.rs); gpui_platform::application()
                   #   .with_assets(..).with_quit_mode(LastWindowClosed).run(app::init)
  app.rs           # init: check system font "Noto Sans CJK JP" (no bundled font), theme load + watcher,
                   #   gpui_component::init, keymap, open main window with
                   #   WindowOptions::default().app_id(Some(APP_ID.to_owned()))
  ipc.rs           # IPC thread: tokio current_thread rt + line_ipc::Client; exposes
                   #   cmd_tx: UnboundedSender<Command>, ev_rx: Receiver<Event>
  store/           # gpui Entities (main-thread state, no I/O):
    session.rs     #   login state, profile, daemon connection state
    chats.rs       #   chat list (ordered, unread counts)
    timeline.rs    #   per-chat messages + ListState; paging cursors
    media.rs       #   sticker/image cache: id -> Arc<RenderImage> / PathBuf from daemon
  views/
    root.rs        # CSD title bar + sidebar/timeline split; "再接続中…" banner
    login.rs       # QR / PIN display (data from daemon)
    chat_list.rs   # uniform_list rows (avatar, name, last msg, badge)
    timeline.rs    # list/MessageScroller; bubble.rs; sticker.rs
    composer.rs    # text_area + send/attach/sticker buttons
    settings.rs    # theme selection, font size (rem), Enter behaviour
  theme/           # OKLCH tokens, loader, gamut mapping (see ui-oklch.md)
  strings.rs       # Japanese UI literals: pub const SEND: &str = "送信"; (no i18n)
  actions.rs       # actions!(line, [...]) + default keymap
```

`APP_ID` should be a single `pub const APP_ID: &str = "io.github.haruki_nikaidou.Line4Linux";` in `line-ipc`, which
both binaries already depend on. On Wayland, the compositor matches `app_id` to
`io.github.haruki_nikaidou.Line4Linux.desktop`, which gives the correct icon/name and activation grouping.
`WindowOptions::app_id` is `Option<String>` and is honoured on Linux only
([platform.rs L3744-L3747](https://docs.rs/crate/gpui-ce/0.3.0/source/src/platform.rs#3744-3747)).

### 8.3 Threading model and IPC bridge

```
            ┌──────────────────────────── line-gui process ────────────────────────────┐
 UDS        │ "line-ipc" std::thread                  │ main thread (gpui calloop)      │
 $XDG_RUN-  │  tokio current_thread runtime           │  Store entities, views          │
 TIME_DIR/  │  Framed<UnixStream, LengthDelimitedCodec>│                                 │
 io.github… │   read frame → postcard::from_bytes      │                                 │
 ◄────────► │     → ev_tx.send(Event).await ───────────┼─► cx.spawn loop: ev_rx.recv()   │
 line-daemon│   cmd_rx.recv() → postcard::to_allocvec  │     batch-apply, cx.notify()    │
            │     → framed.send(bytes) ◄───────────────┼── cmd_tx.send(Command) (sync)   │
            │  reconnect loop with backoff              │                                 │
            │ gpui background pool: APNG/WebP decode, thumbnailing (reads media paths)   │
            └────────────────────────────────────────────────────────────────────────────┘
 line-daemon (bin, systemd user service): wires line-service (session, sync loop, E2EE, SQLCipher via sqlx,
   Secret Service via oo7, media cache) to the line-ipc server; desktop notifications (zbus, ActivationToken),
   tray + unread badge (ksni); launches/raises line-gui.
```

**Recommendation: own the tokio runtime on a dedicated thread, and do not use `gpui_ce_tokio`.** The GUI needs tokio only
for the socket, so a single `current_thread` runtime on one `std::thread` is enough. It keeps the gpui
foreground executor free of tokio and avoids the 2 extra workers that `gpui_ce_tokio::init` creates
([gpui_tokio.rs L8-L25](https://docs.rs/crate/gpui_ce_tokio/0.3.0/source/src/gpui_tokio.rs#8-25)). The bridge
uses two `tokio::sync::mpsc` channels:

- **Events (daemon → GUI).** A bounded `mpsc::channel::<Event>(256)` carries events. The **receiver is awaited
  inside a gpui foreground task**. That is allowed because `tokio::sync` primitives are runtime-agnostic
  ([tokio::sync "Runtime compatibility"](https://docs.rs/tokio/latest/tokio/sync/index.html#runtime-compatibility)).
  The bound applies back-pressure toward the socket if the UI stalls.
- **Commands (GUI → daemon).** An `mpsc::unbounded_channel::<Command>()` carries commands. `UnboundedSender::send`
  is synchronous and non-blocking, so view actions call it directly from `&mut Context`. Commands are small and
  user-driven, so unboundedness is acceptable.

```rust
// line-ipc (shared lib): enums, framing, handshake, SO_PEERCRED check, client/server helpers.
// Sketch only: ChatId/MessageId/Message/MediaId come from line-core; exact variants belong to the line-ipc design.
pub const APP_ID: &str = "io.github.haruki_nikaidou.Line4Linux";
pub fn socket_path() -> PathBuf {   // $XDG_RUNTIME_DIR/<APP_ID>/daemon.sock (proposal; must match the systemd .socket unit)
    dirs::runtime_dir().expect("XDG_RUNTIME_DIR").join(APP_ID).join("daemon.sock")
}
pub fn framed(s: UnixStream) -> Framed<UnixStream, LengthDelimitedCodec> {
    LengthDelimitedCodec::builder().length_field_type::<u32>()   // big-endian u32 prefix (default)
        .max_frame_length(16 << 20).new_framed(s)                // explicit 16 MiB cap; media never inline
}
#[derive(Serialize, Deserialize)] pub enum Command { SendText { chat: ChatId, text: String, client_id: Uuid },
    LoadOlder { chat: ChatId, before: MessageId }, MarkRead { chat: ChatId, upto: MessageId }, /* … */ }
#[derive(Serialize, Deserialize)] pub enum Event { Snapshot(..), Messages { chat: ChatId, msgs: Vec<Message> },
    MediaReady { media: MediaId, path: PathBuf }, Connection(ConnState), /* … */ }

// line-gui/src/ipc.rs
pub struct IpcHandles { pub cmd_tx: UnboundedSender<Command>, pub ev_rx: Receiver<Event> }
pub fn spawn_ipc_thread() -> IpcHandles {
    let (cmd_tx, mut cmd_rx) = tokio::sync::mpsc::unbounded_channel();
    let (ev_tx, ev_rx) = tokio::sync::mpsc::channel(256);
    std::thread::Builder::new().name("line-ipc".into()).spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async move {
            loop {                                       // reconnect loop
                let Ok(stream) = UnixStream::connect(line_ipc::socket_path()).await else {
                    let _ = ev_tx.send(Event::Connection(ConnState::DaemonDown)).await;
                    tokio::time::sleep(backoff.next()).await; continue;
                };
                let mut io = line_ipc::framed(stream);
                loop { tokio::select! {
                    f = io.next() => match f {
                        Some(Ok(bytes)) => { let ev = postcard::from_bytes(&bytes)?; if ev_tx.send(ev).await.is_err() { return } }
                        _ => break,                      // EOF / error → reconnect
                    },
                    c = cmd_rx.recv() => match c {
                        Some(cmd) => io.send(postcard::to_allocvec(&cmd)?.into()).await?,
                        None => return,                  // GUI dropped cmd_tx → exit thread
                    },
                }}
            }
        })
    }).unwrap();
    IpcHandles { cmd_tx, ev_rx }
}

// line-gui/src/app.rs — inside Application::run(|cx| { … })
let IpcHandles { cmd_tx, mut ev_rx } = ipc;
let store = cx.new(|_| Store::new(cmd_tx));          // views call store.cmd_tx.send(..)
let weak = store.downgrade();
cx.spawn(async move |cx| {
    while let Some(first) = ev_rx.recv().await {     // runtime-agnostic await on the gpui main thread
        let mut batch = vec![first];
        while let Ok(ev) = ev_rx.try_recv() { batch.push(ev); if batch.len() == 512 { break } }
        if weak.update(cx, |s, cx| { for ev in batch { s.apply(ev, cx) } cx.notify(); }).is_err() { break }
    }
}).detach();
```

`Store::apply` updates child entities (`chats`, `timeline`) through their own `update` calls, so each notifies only
its observers. It also adjusts `ListState` (`splice`/`remeasure_items`) **in the same update** as the data change
(§5.3).

Rules:
- **No network, DB or keyring in the GUI.** The GUI is a pure view of daemon state plus local UI state (selection,
  scroll, drafts). On connect, the daemon should send a `Snapshot` (chat list and session state) so the GUI can
  restart at any time.
- **Media paths.** The media cache is owned by `line-service`, and `line-daemon` reports files through
  `line-ipc`. gpui caches `img(PathBuf)` per path **including failures** (§5.2), so the media cache must:
  - write files atomically (temp file + `rename`) **before** the `MediaReady{path}` event is emitted;
  - use content-addressed or versioned file names, and never rewrite a path in place;
  - keep files readable by the same user only (cache dir mode 0700).

  The GUI renders `img(path)` and decodes APNG from the path on the background executor.
- **Liveness.** `line-daemon` is a systemd user service with socket activation, so connecting to the socket starts
  it. On EOF the IPC thread emits `Connection(DaemonDown)` and reconnects with backoff. The UI shows `再接続中…`
  and disables the composer. Unit details are in [linux-platform.md](linux-platform.md).
- **Postcard is not self-describing.** The version handshake and the `SO_PEERCRED` check are `line-ipc`'s job. The
  GUI client must surface a version mismatch as a clear Japanese error ("デーモンのバージョンが一致しません")
  rather than retrying forever.
- **Framing details.** `LengthDelimitedCodec` defaults to a big-endian `u32` length header
  ([module docs](https://docs.rs/tokio-util/latest/tokio_util/codec/length_delimited/index.html)) and a max frame
  length of 8 MiB ([`Builder::max_frame_length`](https://docs.rs/tokio-util/latest/tokio_util/codec/length_delimited/struct.Builder.html#method.max_frame_length)).
  `line-ipc` sets the cap explicitly to **16 MiB** on both ends, the value in
  [linux-platform.md §6.2](linux-platform.md#62-decision-resolved-2026-12-03-uds--lengthdelimitedcodec--postcard-crate-line-ipc);
  media never travels inline.
- **Paging.**
  1. `views/timeline` sees the top of the list via `set_scroll_handler`.
  2. It sends `Command::LoadOlder{chat, before}`.
  3. The daemon answers with `Event::Messages{..}`.
  4. The store calls `ListState::splice(0..0, k)`.
- **Read receipts.** Send `MarkRead{chat, upto}` when the newest row is visible **and** the window is active
  (`window.is_window_active()`) ([window.rs L3827](https://docs.rs/crate/gpui-ce/0.3.0/source/src/window.rs#3827)).
- **Activation.**
  - The daemon receives xdg-activation tokens from ksni and from the notification `ActivationToken` signal (§3.5).
  - If the GUI is connected, the daemon forwards the token as `Event::Activate{token}`. The GUI then calls
    `window.activate_with_token(&token)`, falling back to `window.activate()`.
  - Otherwise the daemon launches the GUI with `XDG_ACTIVATION_TOKEN=<token>`, which gpui consumes at startup.
  - A second `line-gui` (one that cannot take `gui.lock`) sends its own `XDG_ACTIVATION_TOKEN` to the daemon
    as `ActivateGui` and exits before gpui starts, so the running GUI raises itself with that token.
  - The daemon sets the notification hint `desktop-entry = "io.github.haruki_nikaidou.Line4Linux"`.
  - On wlroots-style setups, the tray needs an SNI host (e.g. the waybar tray). Whether a token arrives at all
    depends on the notification daemon (mako, dunst, swaync) and the SNI host
    (see [linux-platform.md](linux-platform.md)), so always handle "no token" gracefully.
- **GUI lifetime (resolved 2026-12-03, integrator default).** `QuitMode::LastWindowClosed` exits the GUI process
  while the daemon keeps running. The tray or a notification relaunches the GUI, passing a token when one is
  available.
- **Links** in messages open in the **system browser** via `cx.open_url(url)`. There is no in-app LIFF/webview in
  the MVP.
- **Post-MVP features are not in the GUI scope:** OpenChat/Square, calls, the LIFF browser, and VOOM/Notes/Albums.
  Render unsupported message types as a placeholder row (「このメッセージは表示できません」).
- **Japanese-only UI.** All labels live in `strings.rs` as constants. Do not call `gpui_component::set_locale`, and
  always pass explicit labels to components whose defaults are English (§6).

### 8.4 Fonts, theme, IME settings at startup

1. Font check: confirm "Noto Sans CJK JP" via `cx.text_system().all_font_names()` (system font; nothing is bundled).
2. Root `div().font_family("Noto Sans CJK JP")` with `Font::fallbacks` = `["Noto Sans CJK JP", "Noto Sans JP", "Noto Color Emoji"]`.
3. Load the OKLCH theme ([ui-oklch.md](ui-oklch.md)), `cx.set_global(theme)`, and map it into
   `gpui_component::Theme::global_mut(cx).colors`. Observe `window.observe_window_appearance` for the system dark mode.
4. Bind keys: editable-text defaults, plus our `Composer` Enter/Shift+Enter, plus `ctrl-k` (chat search) etc.
   Consider removing Ctrl-Space (character palette), which conflicts with the fcitx5 toggle.

### 8.5 Risks specific to the GUI

- **Fork churn.** 0.4.0 (unreleased) already breaks `ParleyTextSystem` constructors and swaps Parley 0.12. Pin `=0.3.0`
  and upgrade deliberately, together with `gpui_ce_components`, which must release a matching version.
- **Unreachable source SHA.** The published 0.3.0 does not correspond to a public commit. Keep using docs.rs/crate
  sources for audits, or vendor `cargo vendor` output for reproducibility.
- **X11 IME bugs** (§4.1). Wayland is the primary target and X11 is best-effort (owner decision 2026-12-03).
- **Upstream bug reporting is gated** (vouch). Expect to carry patches.

### 8.6 Carrying patches

Not planned for the MVP: X11 is best-effort and there are no XIM patches (owner decision 2026-12-03). This is kept
for reference in case the decision changes.

```toml
# workspace Cargo.toml (only if needed)
[patch.crates-io]
gpui_ce_linux = { path = "vendor/gpui_ce_linux" }   # e.g. #398 XIM guard
xim-ctext     = { path = "vendor/xim-ctext-0.3" }    # backport of xim-rs@9ec8406
```

---

## 9. Open questions / risks

1. ~~**Component kit or own widgets?**~~ **Resolved 2026-12-03 (integrator default, changeable):** use
   `gpui_ce_components` 0.3.0 for overlays, menus, dialogs, scrollbars, the CSD title bar, avatars and badges.
   The bubble and composer are our own views (§6). Remaining risks: the kit is heavy, has no `ja` locale, and its
   repo and crate versions are skewed.
2. ~~**X11 support level.**~~ **Resolved 2026-12-03 (owner):** Wayland on a wlroots-style compositor is the primary
   target. X11 is best-effort, with no XIM patches for now (§4.1, §8.6).
3. ~~**Bundled font.**~~ **Resolved 2026-12-03 (integrator default):** use the system's Noto Sans CJK JP as the
   explicit family. LINE Seed JP is not bundled (§4.2).
4. ~~**GUI process lifetime.**~~ **Resolved 2026-12-03 (integrator default):** the GUI exits when its last window
   closes, the daemon keeps running, and the tray or a notification relaunches the GUI (§8.3).
5. **Fallback locale.** **[UNVERIFIED]** whether fontique/fontconfig picks JP glyphs without an explicit family on a
   JP-locale NixOS system. This is less important now that the family is set explicitly, but still check that
   直/骨/写 render as JP glyphs.
6. **Line-break strictness.** ICU4X default strictness for small kana is not configurable via gpui-ce
   **[UNVERIFIED]**.
7. ~~**APNG decode cost.**~~ **Resolved 2026-12-09 (issue #22):** media images go through line-gui's own
   `ImageCache` (§5.2), which keeps about 64 MiB of decoded frames and evicts the least recently drawn images,
   dropping their textures. A `list` lays out only the rows in view, so off-screen animations do not run.
8. ~~**`img` animation needs `.id()`**~~ **Resolved 2026-12-09:** confirmed in the source and on screen (§5.2).
9. **Decorations on Hyprland, Sway and niri** **[UNVERIFIED]**: whether each grants server-side decorations. Honour
   `window_decorations()` and keep a CSD path.
10. **Activation on wlroots compositors.** Without a token from the SNI host or notification daemon, `activate()`
    may do nothing. Verify the relaunch and raise flow on the owner's compositor
    (see [linux-platform.md](linux-platform.md)).

---

## Sources

| Source | Contributed |
|---|---|
| gpui-ce 0.3.0 crate source + bundled docs, <https://docs.rs/crate/gpui-ce/0.3.0/source/> (docs, `src/color.rs`, `styled.rs`, `platform.rs`, `window.rs`, `elements/img.rs`, `elements/list.rs`, `http_client.rs`, `style.rs`, `Cargo.toml`) | API names, features, platform matrix, guides (async, lists, images, text, text input, services, troubleshooting) |
| gpui_ce_linux 0.3.0, <https://docs.rs/crate/gpui_ce_linux/0.3.0/source/> | Wayland/X11 protocols, IME code, activation, notifications, fonts fallback list, Cargo.lock (xim-ctext 0.3.0) |
| gpui_ce_platform / gpui_ce_tokio / gpui_ce_elements / gpui_ce_parley / gpui_ce_wgpu 0.3.0 (docs.rs crate sources) | entry point, tokio bridge, editable text IME, fallback chain, wgpu 29 |
| gpui_ce_components / gpui_ce_components_base / gpui_ce_kit 0.3.0 (docs.rs crate sources) | component inventory, theme model, oklch helper, MessageScroller, i18n, SelectableText |
| gpui-ce repo @ [`150633a`](https://github.com/gpui-ce/gpui-ce/tree/150633ad50feab986d737c6b097c4aa2f8978fd6): README, CHANGELOG, SETUP.md, flake.nix, MAINTENANCE.md, LICENSE.md, `crates/gpui_linux/src/linux/x11/client.rs` | changelog, system packages, Nix shell, governance, license, unfixed XIM bug on main |
| gpui-ce issues [#398](https://github.com/gpui-ce/gpui-ce/issues/398), [#429](https://github.com/gpui-ce/gpui-ce/issues/429), [#305](https://github.com/gpui-ce/gpui-ce/issues/305), [#373](https://github.com/gpui-ce/gpui-ce/issues/373) | XIM race, IME Tab/Enter, multi-seat, backend features |
| Zed issues [#66087](https://github.com/zed-industries/zed/issues/66087), [#60578](https://github.com/zed-industries/zed/issues/60578), [#65302](https://github.com/zed-industries/zed/issues/65302) | Japanese preedit duplication (xim-ctext), XIM no-reconnect, preedit segment styling |
| crates.io API (gpui-ce, gpui_ce_*, gpui-component, gpui-pre, gpui-fast, gpui, gpui-unofficial, zed-xim, xim-ctext), queried 2026-12-03 | versions, dates, yanks, dependency pins, licenses |
| parley 0.11.1 / fontique 0.11.1 crate sources on docs.rs | line breaking (ICU4X), script+locale fallback query, fontconfig backend |
| ksni 0.3.8 crate source; notify-rust 4.19.0 crate source | tray activation token; lack of ActivationToken support |
| [Desktop Notifications Spec, D-Bus protocol](https://specifications.freedesktop.org/notification-spec/latest/protocol.html) | `ActivationToken` signal |
| [tokio::sync docs (1.54.1)](https://docs.rs/tokio/latest/tokio/sync/index.html#runtime-compatibility) | runtime-agnostic channels |
| [gpui-archipelago news](https://gpui-archipelago.github.io/news/gpui-distribution/), [manifest](https://gpui-archipelago.github.io/manifest) | fork landscape, example apps |
| [gpui-ce website](https://gpui-ce.github.io/) | project positioning (license statement conflicts with repo) |
| longbridge/gpui-kit @ [`2092e1c`](https://github.com/longbridge/gpui-kit/tree/2092e1c24b8102203af92643f17c15a9798e2819); gpui-ce/gpui-component @ [`d248729`](https://github.com/gpui-ce/gpui-component/tree/d248729826757c96133ab723da3fee1cd2ed0ad6) | incompatibility (gpui-pre) and fork status |
| lumehq/coop @ `bb455871`, l0ng-ai/tty7 @ `5cc39fd4` (GitHub API) | example apps (chat client; daemon-backed GUI) |
| [LINE Seed](https://seed.line.me/) | OFL Japanese font option |
