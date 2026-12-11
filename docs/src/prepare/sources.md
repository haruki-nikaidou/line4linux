# Sources

This page lists every source behind the research pages and how to get it. Each
page also has its own *Sources* section that explains what each source
contributed; this page is the central index.

> **Status:** compiled on **2026-12-03**. On that date I checked all 1,043
> commit-pinned GitHub permalinks in `docs/src/prepare/*.md`. For each one, the
> file exists at the pinned commit and any cited line range is inside the file.
> - 1,027 were checked against local checkouts made by the block below.
> - The 10 nixpkgs links were checked through raw.githubusercontent.com.
> - The 6 WebKit/nanoui links were checked over HTTP; they cite no line ranges.
>
> All 150 docs.rs crate-source links were checked against the published crate
> archives in the same way. Licences come from the GitHub and crates.io APIs;
> "see repo" means the API reported no SPDX identifier.

## 1. Fetch the reference code locally

The block below clones every pinned repository at its exact commit into
`reference/`. That directory is git-ignored, so search it with ignore rules
disabled. It also downloads the published gpui-ce 0.3.0 crates, whose source
commit is not on GitHub. Run it from the repository root with bash. It needs
`git`, `curl` and `tar`. On 2026-12-03 a full run took 47 s and used 686 MB.
Delete groups you do not need.

> **Rules for the fetched code:** it is read-only. Never copy files from
> `reference/` into the repository, except short MIT/BSD/Apache-2.0 excerpts with
> attribution ([prior-art.md §4.5](./prior-art.md)). Several of these repositories
> contain **LINE proprietary binaries**: `NiceDayZc/OkLine` and `2manslkh/line-api`
> ship `ltsm.wasm`/`lstm.wasm`, and `beeper/line` ships a Go translation of it in
> `pkg/ltsm/`. Never copy or commit those.

```bash
#!/usr/bin/env bash
# Fetch the reference sources cited in docs/src/prepare/ at their pinned commits.
# Run from the repository root. Destination: ./reference (git-ignored), override with REF_DIR.
set -euo pipefail
REF_DIR="${REF_DIR:-reference}"

ref() { # ref <owner>/<repo> <commit-sha>
  local dir="$REF_DIR/${1/\//__}"
  if [ ! -d "$dir/.git" ]; then
    git init -q "$dir"
    git -C "$dir" remote add origin "https://github.com/$1.git"
  fi
  git -C "$dir" fetch -q --depth 1 origin "$2"
  git -C "$dir" -c advice.detachedHead=false checkout -q FETCH_HEAD
  echo "$1 @ $(git -C "$dir" log -1 --format='%h %cs')"
}

crate() { # crate <name> <version>  (published crate source, e.g. gpui-ce 0.3.0)
  mkdir -p "$REF_DIR/crates"
  curl -sSfL "https://crates.io/api/v1/crates/$1/$2/download" | tar -xz -C "$REF_DIR/crates"
  echo "crate $1 $2"
}

# LINE protocol references (read these first)
ref evex-dev/linejs              d97c818462528db0cee6bd93997fcf519cedbf6c
ref softnetics/line-rs           884203cb747193d83b476460a7a3a5e611f197bb
ref DeachSword/CHRLINE           3ee320668e2da6fc04b50e2054b880e86d23434d
ref DeachSword/CHRLINE-Thrift    49aed159e08d8db368add63fddc6c63562187068
ref NiceDayZc/OkLine             2e3437977368802edcc2219798b9d5333665ebca
ref beeper/line                  6ea0619b1b51c8f613a2b450b583facc9ac8b5b7
ref nezumi0627/vyline            8b6b27e81b08609c8c6aa25b53f14e1188e8e921

# Secondary LINE references (2manslkh/line-api has NO licence: read only, never copy)
ref 2manslkh/line-api            1fd87589a1dcff179ca4944e97d3d9e20eccfb3f
ref WEDeach/CHRLINE-Patch        d1bc687374218b69b6314bc02ec6b071658dba63
ref MidnightTale/Line-GTK        4b85a0d75ca83338aa8022539a71b807f7eaf4db
ref softnetics/laab              99545804b665f414db5b4fc8d4b56b163b5b81ef
ref supersonictw/purple-line     be02ff6ab620fdc7520e081132574234367ad5ce
ref etnperlong/matrix-puppeteer-line d9c3b0f01b7dd48c40fd78a94dc77bded4b5e7aa

# GUI (gpui-ce 0.3.0 was published from a commit that is not on GitHub: use the crate sources)
ref gpui-ce/gpui-ce              150633ad50feab986d737c6b097c4aa2f8978fd6
ref gpui-ce/gpui-component       d248729826757c96133ab723da3fee1cd2ed0ad6
ref Riey/xim-rs                  9ec84062d5350b02937f3e02cb3c9588fad5dd3d
ref Myndex/apca-w3               6c5c066cf0c853507930a4239b129283b8e05353
ref hugeicons/hugeicons          d6da3bbb86dab22c2a6659430cce2782f699a115
for c in gpui-ce gpui_ce_linux gpui_ce_platform gpui_ce_elements gpui_ce_tokio gpui_ce_wgpu \
         gpui_ce_parley gpui_ce_components gpui_ce_components_base gpui_ce_components_assets; do
  crate "$c" 0.3.0
done
crate parley 0.11.1; crate fontique 0.11.1
crate palette 0.7.7; crate color 0.3.3; crate csscolorparser 0.9.2

# Webview research (post-MVP)
ref longbridge/gpui-kit          2092e1c24b8102203af92643f17c15a9798e2819
ref tauri-apps/wry               58793d6e882a848145e34e2c5612950f4c9de6c6
ref tauri-apps/cef-rs            32107920c9e9a4ffcd30a8a9bd7243f40d875122
ref sheprd-labs/sheprd           3b9800ff7cff98141f835fa57bd84b8ae579e156
ref Byron/open-rs                d203d51daaea7852760415c6b6869c8631e80394

# Linux platform crates
ref linux-credentials/oo7        ec19fbb4b31c6432b4c3a604258b7b8a6fa36eb1
ref open-source-cooperative/keyring-rs 6725f252d30289290d62f0db2f12b19d9dbfa2a2
ref transact-rs/sqlx             30f4eae0793ecaafbf6808623c84ff57e8001222
ref seanmonstar/reqwest          de55373434f07f42926599dbb5a88550d8e55112
ref aws/aws-lc-rs                5d496f88b40f327e28315deecc1a5a1fd1e81e95
ref z-galaxy/zbus                344a8963c84f12a28196531f15547aeed1f68008
ref iovxw/ksni                   334cc0571a2e705d5fc16cedb19226f583dfb0ec
ref hoodie/notify-rust           67a27808c2a6bd0e972529dc8ea162b271639c3f
crate libsqlite3-sys 0.40.0; crate dirs 7.0.0; crate ksni 0.3.8
crate reqwest 0.13.5; crate bincode 3.0.0

# Desktop integration (portals, wlroots-style compositors, notification daemons, tray hosts)
ref flatpak/xdg-desktop-portal   61d620f0728a8d77ae241d4c3c33213f1340b692
ref flatpak/xdg-desktop-portal-gtk 5409af76b4514e187bd2f29033fa0fadad54a5de
ref emersion/xdg-desktop-portal-wlr 8388b8a6214470462146840e92909aff5983eeac
ref hyprwm/xdg-desktop-portal-hyprland 2dc24a656d87d2ca3ec76bea96b8b2efe56f086b
ref swaywm/sway                  90ee352e5dc486269a4c60058ee3a562f7ecb01b
ref hyprwm/Hyprland              289e195da8428929037bb4de75e394ff3b2d7a4e
ref YaLTeR/niri                  0e0d706c3bb7efec978ae4d16190a1c85755dbea
ref emersion/mako                d87aa6fe266f76248784eb024db9ae8584ea4a86
ref dunst-project/dunst          ceab81e69be1201bc2e5ea20d494cd5287974f9d
ref ErikReider/SwayNotificationCenter 25044b7ba9880df4e443385516a7aabe8868e953
ref Alexays/Waybar               d1144f04c8663eb00443276a2de284f2bb3877d3

# Large repositories with only a few cited files: open the permalinks instead.
# ref sqlite/sqlite  e44b26c87933e6c0f2f7645c9d2f80c15e851613
# ref NixOS/nixpkgs  c0b91c9fc33f122500cca0cef9e7a795cfe3c5b0   # linux-platform.md
# ref NixOS/nixpkgs  9dd3c8fdbf2b732ff7fe3365985bd9c5fea69e9f   # webview.md
# ref googlefonts/noto-emoji 8998f5dd683424a73e2314a8c1f1e359c19e8742   # v2.051, gpui-ce.md
# ref systemd/systemd 63511d7283d7d0e2a2fc28075481afaf1a7be8f5   # v262.2, linux-platform.md
```

## 2. Pinned repositories

"Cited in" uses page names without `.md`.

### 2.1 LINE clients and protocol references

| Repository | Commit (date) | Licence | Read it for | Cited in |
|---|---|---|---|---|
| [evex-dev/linejs](https://github.com/evex-dev/linejs/tree/d97c818462528db0cee6bd93997fcf519cedbf6c) | `d97c818` (2026-12-02) | MIT | The most current native-Thrift client (TypeScript): login, E2EE, push, polling, OBS, IDL (`resources/line/*.thrift`, `packages/types`), APK → IDL tooling | all LINE pages |
| [softnetics/line-rs](https://github.com/softnetics/line-rs/tree/884203cb747193d83b476460a7a3a5e611f197bb) | `884203c` (2026-11-23) | MIT | Rust port of linejs: Thrift wire codec, TMoreCompact, push, Letter Sealing, login, error handling | prior-art, line-api, line-protocol, e2ee |
| [DeachSword/CHRLINE](https://github.com/DeachSword/CHRLINE/tree/3ee320668e2da6fc04b50e2054b880e86d23434d) | `3ee3206` (2023-09-25, archived) | BSD-3-Clause | Older Python client: service wrappers, `e2ee.py`, `dyher` push, notes `TMoreCompact.md`, `X-LS.md`, `DummyProtocol.md` | all LINE pages |
| [DeachSword/CHRLINE-Thrift](https://github.com/DeachSword/CHRLINE-Thrift/tree/49aed159e08d8db368add63fddc6c63562187068) | `49aed15` (2026-05-18) | Apache-2.0 | Thrift IDL with readable names and service signatures | prior-art, line-api, line-protocol, e2ee, webview |
| [NiceDayZc/OkLine](https://github.com/NiceDayZc/OkLine/tree/2e3437977368802edcc2219798b9d5333665ebca) | `2e34379` (2026-09-13) | MIT (own code) | Chrome-gateway client (Python): endpoint registry, `X-Hmac` via `ltsm.wasm`, SSE, E2EE framing, OBS | chrome-gateway, e2ee, line-api, line-protocol, prior-art, webview |
| [beeper/line](https://github.com/beeper/line/tree/6ea0619b1b51c8f613a2b450b583facc9ac8b5b7) | `6ea0619` (2026-12-02) | MIT (own code; `pkg/ltsm` is derived from LINE's wasm: never copy) | Matrix bridge on the Chrome gateway: real-world edge cases for sync/backfill, read state, reactions, media, LSON/LSOFF | chrome-gateway, e2ee, line-api, line-protocol, prior-art, webview |
| [nezumi0627/vyline](https://github.com/nezumi0627/vyline/tree/8b6b27e81b08609c8c6aa25b53f14e1188e8e921) | `8b6b27e` (2026-12-03) | MIT | Captured headers of the official LINE for Windows client 26.3.0.3916; device-slot analysis | line-api, prior-art |
| [2manslkh/line-api](https://github.com/2manslkh/line-api/tree/1fd87589a1dcff179ca4944e97d3d9e20eccfb3f) | `1fd8758` (2026-02-27) | **none (cite only)** | Chrome-gateway experiments, `X-Hmac` brute-force notes | chrome-gateway, prior-art |
| [WEDeach/CHRLINE-Patch](https://github.com/WEDeach/CHRLINE-Patch/tree/d1bc687374218b69b6314bc02ec6b071658dba63) | `d1bc687` (2026-02-26) | BSD-3-Clause | CHRLINE successor; ban/risk notes | prior-art |
| [MidnightTale/Line-GTK](https://github.com/MidnightTale/Line-GTK/tree/4b85a0d75ca83338aa8022539a71b807f7eaf4db) | `4b85a0d` (2026-08-02) | GPL-3.0 | Rust/GTK4 Linux client on a linejs sidecar | prior-art |
| [softnetics/laab](https://github.com/softnetics/laab/tree/99545804b665f414db5b4fc8d4b56b163b5b81ef) | `9954580` (2026-11-23) | GPL-3.0 | Rust/Tauri desktop client on line-rs (product decisions) | prior-art |
| [supersonictw/purple-line](https://github.com/supersonictw/purple-line/tree/be02ff6ab620fdc7520e081132574234367ad5ce) | `be02ff6` (2019-10-10) | MIT | Historical Pidgin plugin; 2018 ban reports | prior-art |
| [etnperlong/matrix-puppeteer-line](https://github.com/etnperlong/matrix-puppeteer-line/tree/d9c3b0f01b7dd48c40fd78a94dc77bded4b5e7aa) | `d9c3b0f` (2022-03-29) | AGPL-3.0 | Historical bridge that drives the real Chrome extension | prior-art |
| [clins1994 gist](https://gist.github.com/clins1994/d7af75d96695d21db31532631fe5aa59/23885239baa25ea82475d51ba7f00d313d677175) | rev `2388523` | **none (cite only)** | Captured Chrome-extension network export: login flow and headers | chrome-gateway, prior-art |

### 2.2 GUI and colour

| Repository | Commit (date) | Licence | Read it for | Cited in |
|---|---|---|---|---|
| [gpui-ce/gpui-ce](https://github.com/gpui-ce/gpui-ce/tree/150633ad50feab986d737c6b097c4aa2f8978fd6) | `150633a` (2026-12-02; `main` is 0.4.0, unreleased) | Apache-2.0 | Repo-level files (CHANGELOG, SETUP, flake, README). For 0.3.0 *code*, read the crate sources (§3) | gpui-ce, linux-platform, webview |
| [gpui-ce/gpui-component](https://github.com/gpui-ce/gpui-component/tree/d248729826757c96133ab723da3fee1cd2ed0ad6) | `d248729` (2026-10-27) | Apache-2.0 | Repo of `gpui_ce_components`. Its manifest still says 0.2.0, so read the 0.3.0 crate instead | gpui-ce |
| [Riey/xim-rs](https://github.com/Riey/xim-rs/tree/9ec84062d5350b02937f3e02cb3c9588fad5dd3d) | `9ec8406` (2025-10-17) | MIT | `xim-ctext` fix for doubled Japanese preedit on X11 | gpui-ce |
| [Myndex/apca-w3](https://github.com/Myndex/apca-w3/tree/6c5c066cf0c853507930a4239b129283b8e05353) | `6c5c066` (2026-05-06) | see repo | APCA contrast algorithm | ui-oklch |
| [hugeicons/hugeicons](https://github.com/hugeicons/hugeicons/tree/d6da3bbb86dab22c2a6659430cce2782f699a115) | `d6da3bb` (2026-12-01) | MIT (free icons) | The free icon set we vendor, its licence and the Lucide name map | gpui-ce |
| [googlefonts/noto-emoji](https://github.com/googlefonts/noto-emoji/tree/8998f5dd683424a73e2314a8c1f1e359c19e8742) | `8998f5d` (v2.051) | OFL-1.1 (font), Apache-2.0 (tools) | `NotoColorEmoji.ttf` is a CBDT font | gpui-ce |

### 2.3 Webview research (post-MVP)

| Repository | Commit (date) | Licence | Read it for | Cited in |
|---|---|---|---|---|
| [longbridge/gpui-kit](https://github.com/longbridge/gpui-kit/tree/2092e1c24b8102203af92643f17c15a9798e2819) | `2092e1c` (2026-12-03) | Apache-2.0 | `gpui-webview` (wry) and the upstream gpui-component (not compatible with gpui-ce) | gpui-ce, webview |
| [tauri-apps/wry](https://github.com/tauri-apps/wry/tree/58793d6e882a848145e34e2c5612950f4c9de6c6) | `58793d6` (2026-12-01) | Apache-2.0 OR MIT | WebKitGTK embedding; `build_as_child` is X11-only | webview |
| [tauri-apps/cef-rs](https://github.com/tauri-apps/cef-rs/tree/32107920c9e9a4ffcd30a8a9bd7243f40d875122) | `3210792` (2026-11-27) | Apache-2.0 OR MIT | CEF off-screen rendering into wgpu | webview |
| [sheprd-labs/sheprd](https://github.com/sheprd-labs/sheprd/tree/3b9800ff7cff98141f835fa57bd84b8ae579e156) | `3b9800f` (2026-11-03) | Apache-2.0 | `docs/linux-browser-plan.md`: browser views next to GPUI on Linux | webview |
| [Byron/open-rs](https://github.com/Byron/open-rs/tree/d203d51daaea7852760415c6b6869c8631e80394) | `d203d51` (2026-10-30) | see repo | How the `open` crate launches the browser | webview |
| [WebKit/WebKit](https://github.com/WebKit/WebKit/blob/71208076dbfd6935ce01a2d2dec9b1249df146fe/Source/WebKit/UIProcess/API/glib/WebKitWebContext.cpp) | `7120807` (one file) | see repo | WebKitGTK 6.0 sandbox behaviour | webview |
| [justrach/nanoui](https://github.com/justrach/nanoui/blob/af7f6ff5b27add0b065ef26740bfd00d2c2e3d12/docs/linux-pages.md) | `af7f6ff` (one file) | see repo | WebKitGTK/bubblewrap failure notes | webview |

### 2.4 Linux platform and desktop integration

| Repository | Commit (date) | Licence | Read it for | Cited in |
|---|---|---|---|---|
| [linux-credentials/oo7](https://github.com/linux-credentials/oo7/tree/ec19fbb4b31c6432b4c3a604258b7b8a6fa36eb1) | `ec19fbb` (2026-12-01) | MIT | Secret Service client (and oo7-daemon) | linux-platform |
| [open-source-cooperative/keyring-rs](https://github.com/open-source-cooperative/keyring-rs/tree/6725f252d30289290d62f0db2f12b19d9dbfa2a2) | `6725f25` (2026-11-30) | MIT OR Apache-2.0 | keyring v4 / keyring-core split | linux-platform |
| [transact-rs/sqlx](https://github.com/transact-rs/sqlx/tree/30f4eae0793ecaafbf6808623c84ff57e8001222) | `30f4eae` (2026-11-17) | MIT OR Apache-2.0 | 0.9 feature flags, SQLite options and pragma ordering (SQLCipher `key`) | linux-platform |
| [seanmonstar/reqwest](https://github.com/seanmonstar/reqwest/tree/de55373434f07f42926599dbb5a88550d8e55112) | `de55373` (2026-09-08) | MIT OR Apache-2.0 | 0.13 features (`http2`, `native-tls`, `stream`, `json`) and changelog | linux-platform |
| [aws/aws-lc-rs](https://github.com/aws/aws-lc-rs/tree/5d496f88b40f327e28315deecc1a5a1fd1e81e95) | `5d496f8` (2026-10-28) | ISC AND (Apache-2.0 OR ISC) | Build requirements on Linux | linux-platform |
| [z-galaxy/zbus](https://github.com/z-galaxy/zbus/tree/344a8963c84f12a28196531f15547aeed1f68008) | `344a896` (2026-12-02) | MIT | zbus 6 (Tokio, no blocking API) | linux-platform |
| [iovxw/ksni](https://github.com/iovxw/ksni/tree/334cc0571a2e705d5fc16cedb19226f583dfb0ec) | `334cc05` (2026-11-25) | Unlicense | StatusNotifierItem tray (zbus 5) | linux-platform |
| [hoodie/notify-rust](https://github.com/hoodie/notify-rust/tree/67a27808c2a6bd0e972529dc8ea162b271639c3f) | `67a2780` (2026-11-08) | MIT OR Apache-2.0 | What it does not support (activation token, inline reply) | linux-platform |
| [flatpak/xdg-desktop-portal](https://github.com/flatpak/xdg-desktop-portal/tree/61d620f0728a8d77ae241d4c3c33213f1340b692) | `61d620f` (2026-12-02) | see repo (LGPL) | Portal interfaces (Notification, Secret, OpenURI) | linux-platform |
| [flatpak/xdg-desktop-portal-gtk](https://github.com/flatpak/xdg-desktop-portal-gtk/tree/5409af76b4514e187bd2f29033fa0fadad54a5de) | `5409af7` (2026-09-01) | LGPL-2.1 | AppChooser backend that OpenURI needs on wlroots; where its Settings backend reads the color scheme | webview, gpui-ce |
| [emersion/xdg-desktop-portal-wlr](https://github.com/emersion/xdg-desktop-portal-wlr/tree/8388b8a6214470462146840e92909aff5983eeac) | `8388b8a` (2026-11-12) | MIT | Interfaces the wlr portal does (not) provide | webview |
| [hyprwm/xdg-desktop-portal-hyprland](https://github.com/hyprwm/xdg-desktop-portal-hyprland/tree/2dc24a656d87d2ca3ec76bea96b8b2efe56f086b) | `2dc24a6` (2026-11-30) | BSD-3-Clause | Same, for Hyprland | webview |
| [swaywm/sway](https://github.com/swaywm/sway/tree/90ee352e5dc486269a4c60058ee3a562f7ecb01b) | `90ee352` (2026-12-03) | MIT | xdg-activation behaviour (urgent vs focus) | linux-platform |
| [hyprwm/Hyprland](https://github.com/hyprwm/Hyprland/tree/289e195da8428929037bb4de75e394ff3b2d7a4e) | `289e195` (2026-12-01) | BSD-3-Clause | xdg-activation behaviour; session environment and `hyprland-session.target`; portals.conf | linux-platform |
| [YaLTeR/niri](https://github.com/YaLTeR/niri/tree/0e0d706c3bb7efec978ae4d16190a1c85755dbea) | `0e0d706` (2026-11-28) | see repo | xdg-activation behaviour; session environment import | linux-platform |
| [emersion/mako](https://github.com/emersion/mako/tree/d87aa6fe266f76248784eb024db9ae8584ea4a86) | `d87aa6f` (2026-10-25) | MIT | Notification actions and activation token | linux-platform |
| [dunst-project/dunst](https://github.com/dunst-project/dunst/tree/ceab81e69be1201bc2e5ea20d494cd5287974f9d) | `ceab81e` (2026-10-25) | see repo | Notification actions (no activation token) | linux-platform |
| [ErikReider/SwayNotificationCenter](https://github.com/ErikReider/SwayNotificationCenter/tree/25044b7ba9880df4e443385516a7aabe8868e953) | `25044b7` (2026-11-30) | GPL-3.0 | Inline reply support | linux-platform |
| [Alexays/Waybar](https://github.com/Alexays/Waybar/tree/d1144f04c8663eb00443276a2de284f2bb3877d3) | `d1144f0` (2026-12-02) | MIT | SNI tray host; shipped config | linux-platform |
| [sqlite/sqlite](https://github.com/sqlite/sqlite/tree/e44b26c87933e6c0f2f7645c9d2f80c15e851613) | `e44b26c` (2026-12-02) | public domain | WAL/journal file permissions (`os_unix.c`) | linux-platform |
| [NixOS/nixpkgs](https://github.com/NixOS/nixpkgs/tree/c0b91c9fc33f122500cca0cef9e7a795cfe3c5b0) | `c0b91c9` | MIT | NixOS modules: sway, hyprland, niri, wayland-session, waybar, gnome-keyring, oo7, PAM, greetd, fcitx5, graphics; `noto-fonts-color-emoji` | linux-platform, gpui-ce, webview |
| [NixOS/nixpkgs](https://github.com/NixOS/nixpkgs/tree/9dd3c8fdbf2b732ff7fe3365985bd9c5fea69e9f) | `9dd3c8f` | MIT | `xdg.portal`, xdg-utils, WebKitGTK/CEF packages | webview |
| [systemd/systemd](https://github.com/systemd/systemd/tree/63511d7283d7d0e2a2fc28075481afaf1a7be8f5) | `63511d7` (v262.2) | LGPL-2.1-or-later | `EnableUnitFiles` on linked unit files, `.wants` loading | linux-platform |

Pinned non-GitHub sources:
- GNOME Shell [`notificationDaemon.js` @ e793471](https://gitlab.gnome.org/GNOME/gnome-shell/-/blob/e79347180b3b4643e7d633ef0cc7fa5452d4e502/js/ui/notificationDaemon.js) (linux-platform).
- KDE [`knotifications` @ a99b23e](https://invent.kde.org/frameworks/knotifications/-/blob/a99b23e6820140f211a921e0ed89adfe72f7e161/src/notifybypopup.cpp) (linux-platform).
- [`xdg-desktop-portal-kde` @ 8cdc9bd](https://invent.kde.org/plasma/xdg-desktop-portal-kde/-/tree/8cdc9bd171703cf4f5aced20ff96208e8f65967e) (linux-platform).
- [`xdg-utils` @ e6236d6](https://gitlab.freedesktop.org/xdg/xdg-utils/-/blob/e6236d667c4fdbb5f86bb13feea2193e399448b9/scripts/xdg-open.in) (webview).

## 3. Published crate sources (docs.rs)

These crates were read at the listed version, through docs.rs's source view
(`https://docs.rs/crate/<name>/<version>/source/`) or the downloaded `.crate`
archive. The gpui-ce 0.3.0 family must be read this way, because its source
commit (`58ff7977…`) is not on GitHub.

| Crate(s) | Version | Licence | Cited in |
|---|---|---|---|
| `gpui-ce` (lib `gpui`), `gpui_ce_linux`, `gpui_ce_platform`, `gpui_ce_elements`, `gpui_ce_tokio`, `gpui_ce_wgpu`, `gpui_ce_parley` | 0.3.0 | Apache-2.0 | gpui-ce, ui-oklch, webview |
| `gpui_ce_components` (lib `gpui_component`), `gpui_ce_components_base` (lib `gpui_base`), `gpui_ce_components_assets` (lib `gpui_component_assets`) | 0.3.0 | Apache-2.0 (Lucide icons: ISC/MIT) | gpui-ce, ui-oklch |
| `parley`, `fontique` | 0.11.1 | see crate | gpui-ce |
| `palette` 0.7.7, `color` 0.3.3, `csscolorparser` 0.9.2 | — | see crate | ui-oklch |
| `libsqlite3-sys` (`bundled-sqlcipher`, FTS5) | 0.40.0 | MIT | linux-platform |
| `sqlx-sqlite` ([docs](https://docs.rs/sqlx-sqlite/0.9.1/sqlx_sqlite/struct.SqliteConnectOptions.html)) | 0.9.1 | MIT OR Apache-2.0 | linux-platform |
| `reqwest` | 0.13.5 | MIT OR Apache-2.0 | line-protocol, linux-platform |
| `aws-lc-rs` ([docs](https://docs.rs/aws-lc-rs/1.19.0/aws_lc_rs/)) | 1.19.0 | ISC AND (Apache-2.0 OR ISC) | e2ee, line-api, line-protocol |
| `x25519-dalek` 3.0.0, `curve25519-dalek` 5.1.0, `aes-gcm` 0.11.1 | — | see crate | e2ee |
| `oo7` ([docs](https://docs.rs/oo7/0.7.3/oo7/)) | 0.7.3 | MIT | e2ee, linux-platform |
| `keyring` 4.2.0, `keyring-core` 1.1.0, `zbus-secret-service-keyring-store` 1.0.1 | — | MIT OR Apache-2.0 | linux-platform |
| `sd-notify` 0.5.0, `tracing-journald` 0.3.2, `zlink` 0.9.1, `dirs` 7.0.0 | — | see crate | linux-platform |
| `bincode` 3.0.0 (a `compile_error!` tombstone: do not use) | 3.0.0 | — | linux-platform |
| `ksni` | 0.3.8 | Unlicense | gpui-ce, linux-platform |
| `thrift` 0.17.0, `pilota` 0.13.1 | — | see crate | line-protocol |
| `tokio`, `tokio-util` (`codec::length_delimited`) | latest | MIT | gpui-ce |

## 4. LINE / LY Corporation official material

| Source | What it is | Cited in |
|---|---|---|
| [LINE Encryption Overview v2.2](https://www.lycorp.co.jp/en/privacy-security/line-encryption-whitepaper-ver2.2.pdf) | Technical whitepaper (Dec 2025): Letter Sealing, media E2EE, transport | e2ee, line-protocol, prior-art |
| Earlier whitepapers: [v2.1](https://web.archive.org/web/20251213053154/https://scdn.line-apps.com/stf/linecorp/en/csr/line-encryption-whitepaper-ver2.1.pdf), [v2.0](https://web.archive.org/web/20240331220126/https://scdn.line-apps.com/stf/linecorp/en/csr/line-encryption-whitepaper-ver2.0.pdf), [v1.0](https://web.archive.org/web/20260203131504/https://scdn.line-apps.com/stf/linecorp/en/csr/line-encryption-whitepaper-ver1.0.pdf) (Wayback; the originals return 403) | Older protocol descriptions (LEGY handshake, Letter Sealing v1) | e2ee, line-protocol, prior-art |
| [LINE Encryption Report 2025](https://www.lycorp.co.jp/en/privacy-security/security/transparency/encryption-report/2025/), [2024](https://www.lycorp.co.jp/en/privacy-security/security/transparency/encryption-report/2024/) | Which features are E2EE, and their scope (groups ≤ 50) | e2ee, prior-art |
| [LY Corporation Common Terms of Use](https://terms.line.me/line_terms?lang=en) ([JA](https://www.lycorp.co.jp/ja/company/terms)); revision notice [016710](https://www.lycorp.co.jp/ja/news/announcements/016710); [020049](https://www.lycorp.co.jp/ja/privacy-security/announcement/020049) | Clauses on bots, reverse engineering and suspensions | prior-art |
| [LINE Help: end of LINE for Chrome/Whale (2027-01-26)](https://help.line.me/line/smartphone/sp?contentId=200001456&lang=ja) | The Chrome gateway's end of service; the remaining secondary devices | chrome-gateway, prior-art |
| LINE Help: [logging in on PC](https://help.line.me/line/smartphone?contentId=20000132&lang=en), [50001462](https://help.line.me/line/smartphone/sp?contentId=50001462&lang=ja), [desktop 50001182](https://help.line.me/line/desktop?contentId=50001182&lang=ja), [10009687](https://help.line.me/line/smartphone?contentId=200001456&contentid=10009687&lang=en) | Login, device slots, inactivity logout | line-api, chrome-gateway, prior-art |
| [LINE for Windows `update_info.json`](https://desktop.line-scdn.net/win/v2/real/update_info.json) | The current official Windows version (for identity copying) | line-api |
| App Store lookups: [LINE](https://itunes.apple.com/lookup?id=443904275&country=jp), [LINE for iPad / 539883307](https://itunes.apple.com/lookup?id=539883307&country=jp) | Current iOS/iPad app versions | line-api |
| LY/LINE news: [LINE Pay end (008632)](https://www.lycorp.co.jp/en/news/release/008632), [2026-11-17 release](https://www.linecorp.com/pr/news/2026/1117) | Service changes | webview, line-api |
| LINE Engineering blog: [Letter Sealing (2015)](https://engineering.linecorp.com/en/blog/new-generation-of-safe-messaging-letter-sealing/), [Letter Sealing next step](https://engineering.linecorp.com/en/blog/the-next-step-for-even-safer-messaging-letter-sealing), [SPDY part 1](https://engineering.linecorp.com/en/blog/adopting-spdy-in-line-part-1-overview), [SPDY part 2](https://engineering.linecorp.com/en/blog/adopting-spdy-in-line-part-2-the-details), [LINT HTTP/2 + TLS (ko)](https://engineering.linecorp.com/ko/blog/LINT-newtork-modernization-http2-tls) | LEGY, push and E2EE design background | line-protocol, prior-art |
| LINE DEVELOPER DAY talks: [LINT 2019](https://speakerdeck.com/line_devday2019/lint-line-improvement-for-next-ten-years), [messaging microservices 2019](https://speakerdeck.com/line_devday2019/long-road-to-microservices-architecture-at-line-messaging-platform), [HTTP/2 and TLS 2021](https://speakerdeck.com/line_devday2021/2-and-tls), [UC Berkeley campus talk](https://speakerdeck.com/line_developers/line-campus-talk-in-uc-berkeley-by-yuto-kawamura); interviews [axzz8i1vrd](https://revent.8card.net/columns/axzz8i1vrd), [k72pd8omtn](https://revent.8card.net/columns/k72pd8omtn) | Server-side architecture of LEGY/push | line-protocol, prior-art |
| LINE Developers: [LIFF overview](https://developers.line.biz/en/docs/liff/overview/), [opening LIFF apps](https://developers.line.biz/en/docs/liff/opening-liff-app/), [LIFF vs in-app browser](https://developers.line.biz/en/docs/liff/differences-between-liff-browser-and-line-in-app-browser/), [LIFF vs external browser](https://developers.line.biz/en/docs/liff/differences-between-liff-browser-and-external-browser/), [2026-08 tip](https://developers.line.biz/en/tips/2026/08/06/between-liff-browser-and-external-browser/), [LIFF API reference](https://developers.line.biz/en/reference/liff/), [LINE Login](https://developers.line.biz/en/docs/line-login/integrate-line-login/), [mini-app external browser](https://developers.line.biz/en/docs/line-mini-app/develop/external-browser/), [Flex elements](https://developers.line.biz/en/docs/messaging-api/flex-message-elements/), [actions](https://developers.line.biz/en/docs/messaging-api/actions/), [rich menus](https://developers.line.biz/en/docs/messaging-api/rich-menus-overview/), [URL scheme](https://developers.line.biz/en/docs/messaging-api/using-line-url-scheme/) | LIFF behaviour, Flex rendering, URL schemes | webview |
| [LINE colour guide](https://designsystem.line.me/LDSM/foundation/color/line-color-guide-ex-en), [LINE trademark guide (PDF)](https://vos.line-scdn.net/lbstw-static/images/uploads/download_files/feb27312b2deaea19feaa468ab151088/25_1001_LINE%E5%95%86%E6%A8%99guide_external_ver5.pdf), [LINE Seed font](https://seed.line.me/) | Brand colour (`#06C755`), brand-use limits, font | ui-oklch, gpui-ce |
| Chrome extension listings: [Chrome Web Store](https://chromewebstore.google.com/detail/line/ophjlpahpchlmihnnnihgmmeilfjmjjc), [chrome-stats](https://chrome-stats.com/d/ophjlpahpchlmihnnnihgmmeilfjmjjc/download), [crx4chrome](https://www.crx4chrome.com/crx/77589/) | Extension version history (3.7.2 current) | chrome-gateway |

## 5. Papers and security talks

| Source | Topic | Cited in |
|---|---|---|
| Isobe & Minematsu, "Breaking Message Integrity of an End-to-End Encryption Scheme of LINE", ESORICS 2018: [ePrint 2018/668](https://eprint.iacr.org/2018/668), [LNCS volume](https://link.springer.com/book/10.1007/978-3-319-98989-1), [press release (JA)](https://www.hyogo-c.ed.jp/~board-bo/kisya30/3008/300830daigaku.pdf) | Attacks on Letter Sealing v1 (the motivation for v2) | e2ee, prior-art |
| "Drawing the LINE": [arXiv 2602.18370](https://arxiv.org/abs/2602.18370) ([HTML](https://arxiv.org/html/2602.18370)) | v2 lacks forward secrecy, post-compromise security and replay protection | e2ee, prior-art |
| "LINE-Break: Cryptanalysis and Reverse Engineering of Letter Sealing", ACM AsiaCCS 2026: [DOI](https://dl.acm.org/doi/10.1145/3779208.3805983), [ePrint 2026/2649](https://eprint.iacr.org/2026/2649), [linebreak.info](https://linebreak.info/) ([full paper](https://linebreak.info/full-paper.pdf), [white paper](https://linebreak.info/white-paper.pdf)), [Black Hat EU 2025 slides](https://i.blackhat.com/BH-EU-25/BHEU25-Mogensen-LINE-Break-Cryptanalysis-And-Reverse-Engineering-Of-Letter-Sealing-Final.pdf), [talk page](https://dfaranha.github.io/talk/line-break-cryptanalysis-and-reverse-engineering-of-letter-sealing), [ISC 2026 keynote](https://isc2026.github.io/papers/diego_isc26_keynote.pdf) | Replay, reordering, impersonation, plaintext leaks via stickers/URL previews | e2ee, prior-art |
| [IEICE Trans. 2018FOP0001](https://globals.ieice.org/en_transactions/information/10.1587/transinf.2018FOP0001/_p), [IPSJ JIP vol. 31 p. 523](https://www.jstage.jst.go.jp/article/ipsjjip/31/0/31_523/_pdf), [Osaka Univ. publications](https://www.crypt-sec.ist.osaka-u.ac.jp/en/publication) | Further academic analyses | prior-art |
| [lutwidse/Extract-Protocol-From-LINE-Write-up](https://github.com/lutwidse/Extract-Protocol-From-LINE-Write-up), [HEXA 2013 protocol analysis](https://hexa-unist.github.io/2013/09/05/LINE-protocol-analysis), [hackercat: LEGY and Letter Sealing](https://hackercat.org/technical/line-security-legy-and-letter-sealing), [Dark Reading](https://www.darkreading.com/application-security/line-messaging-bugs-asian-cyber-espionage) | Reverse-engineering write-ups and coverage | e2ee, prior-art |

## 6. Specifications and technical references

| Area | Sources |
|---|---|
| Thrift | [Compact protocol spec](https://github.com/apache/thrift/blob/v0.21.0/doc/specs/thrift-compact-protocol.md), [binary protocol spec](https://github.com/apache/thrift/blob/v0.21.0/doc/specs/thrift-binary-protocol.md) (Apache Thrift v0.21.0) |
| Secret Service | [Spec](https://specifications.freedesktop.org/secret-service/latest/) (chapters: [lookup attributes](https://specifications.freedesktop.org/secret-service/latest/lookup-attributes.html), [unlocking](https://specifications.freedesktop.org/secret-service/latest/unlocking.html), [prompts](https://specifications.freedesktop.org/secret-service/latest/prompts.html), [transfer](https://specifications.freedesktop.org/secret-service/latest/transfer-secrets.html), [aliases](https://specifications.freedesktop.org/secret-service/latest/aliases.html), [D-Bus API](https://specifications.freedesktop.org/secret-service/latest/ref-dbus-api.html)); [NixOS wiki: Secret Service](https://wiki.nixos.org/wiki/Secret_Service) |
| Notifications and D-Bus | [Desktop Notifications protocol](https://specifications.freedesktop.org/notification/latest/protocol.html), [hints](https://specifications.freedesktop.org/notification/latest/hints.html), [D-Bus specification](https://dbus.freedesktop.org/doc/dbus-specification.html) |
| Portals | [Notification](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Notification.html), [Secret](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Secret.html), [Background](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Background.html) |
| systemd | [systemd.exec](https://www.freedesktop.org/software/systemd/man/latest/systemd.exec.html), [systemd-xdg-autostart-generator](https://www.freedesktop.org/software/systemd/man/latest/systemd-xdg-autostart-generator.html) |
| SQLite / SQLCipher | [FTS5 (trigram)](https://www.sqlite.org/fts5.html), [PRAGMA](https://www.sqlite.org/pragma.html), [WAL](https://www.sqlite.org/wal.html), [3.34 release log](https://www.sqlite.org/releaselog/3_34_0.html), [SQLCipher API](https://www.zetetic.net/sqlcipher/sqlcipher-api/) |
| Colour and typography | [CSS Color 4](https://www.w3.org/TR/css-color-4/), [WCAG 2.2](https://www.w3.org/TR/WCAG22/), [JLREQ](https://www.w3.org/TR/jlreq/), [Oklab](https://bottosson.github.io/posts/oklab/), [gamut clipping](https://bottosson.github.io/posts/gamutclipping/) |

## 7. Issues and discussions

| Issue | Why it matters | Cited in |
|---|---|---|
| [evex-dev/linejs#280](https://github.com/evex-dev/linejs/issues/280) | `gf.line.naver.jp/enc` returns empty 404s since 2026-11-18; logout reports | line-api, line-protocol, prior-art |
| [DeachSword/CHRLINE#1](https://github.com/DeachSword/CHRLINE/issues/1), [#69](https://github.com/DeachSword/CHRLINE/issues/69) | Ban caused by fast `fetchOps`; the "must upgrade" error | prior-art |
| [Cytech-Team/Liney#17](https://github.com/Cytech-Team/Liney/issues/17) | Push health versus the first sync | prior-art |
| [gpui-ce#305](https://github.com/gpui-ce/gpui-ce/issues/305), [#373](https://github.com/gpui-ce/gpui-ce/issues/373), [#398](https://github.com/gpui-ce/gpui-ce/issues/398), [#429](https://github.com/gpui-ce/gpui-ce/issues/429) | Backend features, X11 XIM race, IME newline commits | gpui-ce |
| [zed#43895](https://github.com/zed-industries/zed/issues/43895), [#60578](https://github.com/zed-industries/zed/issues/60578), [#65302](https://github.com/zed-industries/zed/issues/65302), [#66087](https://github.com/zed-industries/zed/issues/66087) | Upstream GPUI colour, IME and XIM bugs | gpui-ce, ui-oklch |
| [nixpkgs#357201](https://github.com/NixOS/nixpkgs/issues/357201), [#570938](https://github.com/NixOS/nixpkgs/issues/570938) | NixOS keyring and aws-lc packaging | linux-platform |
| [WebKit bug 220117](https://bugs.webkit.org/show_bug.cgi?id=220117) | WebKitGTK sandbox | webview |
| [gnome-build-meta work item 1253](https://gitlab.gnome.org/GNOME/gnome-build-meta/-/work_items/1253), [Fedora change: oo7 Secret Service provider](https://fedoraproject.org/wiki/Changes/oo7_Secrets_Service_Provider) | Secret Service providers are changing | linux-platform |

## 8. Other write-ups, indexes and news

| Source | What it is | Cited in |
|---|---|---|
| [ケータイ Watch, 2026-11-24](https://k-tai.watch.impress.co.jp/docs/news/2158838.html) | News report of the LINE for Chrome end of service | chrome-gateway, line-api, line-protocol, prior-art |
| [DeepWiki: evex-dev/linejs](https://deepwiki.com/evex-dev/linejs) and [novesce/line-linux](https://deepwiki.com/novesce/line-linux) (pages: [transport](https://deepwiki.com/novesce/line-linux/2.1-transport-and-thrift-encoding), [auth](https://deepwiki.com/novesce/line-linux/2.2-authentication-pairing-and-session-state), [rich content](https://deepwiki.com/novesce/line-linux/3.4-rich-content-rendering), [LIFF](https://deepwiki.com/novesce/line-linux/6-liff-in-app-browser), [browser process](https://deepwiki.com/novesce/line-linux/6.1-browser-process-and-sandbox), [LIFF URLs](https://deepwiki.com/novesce/line-linux/6.2-liff-service-and-url-handling)) | AI-generated code indexes. `novesce/line-linux` (a C Linux client) returns 404 on GitHub, so this is its only record. Medium confidence | prior-art, webview |
| [Cydonia: a browser inside a GPUI app](https://cydonia.sh/blog/a-browser-inside-a-gpui-app), [GPUI Kit WebView guide](https://gpui-kit.com/docs/webview/), [gpui-webview crate](https://crates.io/crates/gpui-webview) | Attempts to embed browsers in GPUI | webview |
| [gpui-ce website](https://gpui-ce.github.io/), [gpui-archipelago manifest](https://gpui-archipelago.github.io/manifest), [distribution news](https://gpui-archipelago.github.io/news/gpui-distribution/) | GPUI fork landscape | gpui-ce |
| [KWallet/Secret Service/oo7 status (Planet KDE)](https://planet.kde.org/marco-martin-2026-01-30-kwallet-secretservice-oo7-the-story-so-far/), [KDE badge post](https://reionwong.github.io/posts/kde/kde-badge), [AppIndicator extension](https://github.com/ubuntu/gnome-shell-extension-appindicator), [NixOS wiki: GNOME](https://wiki.nixos.org/wiki/GNOME) | Desktop-specific behaviour | linux-platform |
| Other projects (README-level): [Liney](https://github.com/Cytech-Team/Liney), [line-rust](https://crates.io/crates/line-rust) ([tangled](https://tangled.org/ryyr.net/line-rust)), [vyline-api](https://github.com/nezumi0627/vyline-api), [vyline-search](https://github.com/nezumi0627/vyline-search), [linepy](https://github.com/fadhiilrachman/line-py), [carpedm20/LINE](https://github.com/carpedm20/LINE), [mvirkkunen/purple-line](https://github.com/mvirkkunen/purple-line), [mvirkkunen/line-protocol](https://github.com/mvirkkunen/line-protocol), [node-linejs](https://github.com/chanios/node-linejs), [matrix-puppeteer-line (origin)](https://src.miscworks.net/fair/matrix-puppeteer-line), [Matrix LINE bridges](https://matrix.org/ecosystem/bridges/line), [line-wine](https://github.com/PawsHaKo/line-wine), [line-linux-helper](https://github.com/Namnarak/line-linux-helper), [AUR line-gtk](https://aur.archlinux.org/packages/line-gtk), [linejs docs](https://linejs.evex.land/), [OkLine docs](https://nicedayzc.github.io/OkLine) | Survey entries, with details in prior-art §2 | prior-art |
| Community articles: [Qiita (Bottles)](https://qiita.com/SUKEsann2000/items/690b9f08e5ec631659b5), [Qiita (LIFF)](https://qiita.com/ppt_msdg_maas/items/869531a67f1e5fcac22b), [Zenn (snacy)](https://zenn.dev/snacy/articles/1d78d767a13d3a), [Zenn (nezum1n1um)](https://zenn.dev/nezum1n1um/articles/4cc6d2ab3d22d8), [ivonblog](https://ivonblog.com/posts/linux-bottles-install-line), [holey.cc](https://blog.holey.cc/2026/04/03/linux-install-line-by-bottles/), [bureau-mikami](https://www.bureau-mikami.jp/ubuntu-2204-line-flatpak-bottle-install/), [tanweb](https://tanweb.net/2024/10/25/2584), [appllio](https://appllio.com/line-multiple-devices-login), [jo-sys](https://jo-sys.net/chrome-line/) | Running LINE on Linux today; device-slot behaviour; Chrome extension notes | prior-art, line-api, chrome-gateway, webview |

LINE service hosts that appear in the pages (`legy.line-apps.com`,
`obs.line-apps.com`, `line-chrome-gw.line-apps.com`, `stickershop.line-scdn.net`
and so on) are **endpoints documented by the pages, not sources**.
