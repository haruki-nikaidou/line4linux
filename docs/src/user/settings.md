# Settings and colours

## Settings

Open them with Ctrl+, or through the menu next to the chat list (「設定」); Esc goes back. The same
menu has 「ログアウト」.

| Section | Contents |
|---|---|
| 「アカウント」 | device type ([the login slot](risks.md#the-login-slot)), 「端末情報」 (the app version and device name sent to LINE; leave empty for the defaults), 「ログアウト」 |
| 「通知」 | notifications on or off, what they show |
| 「表示」 | 「テーマ」 (「システムに合わせる」, 「ライト」 or 「ダーク」), 「文字サイズ」 |
| 「入力」 | 「Enter キーで送信」 |
| 「起動」 | 「ログイン時に起動」 |

The settings belong to the daemon, so they apply to every window and stay when the window
closes.

## Colours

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
defaults are in [ui-oklch.md §5](../prepare/ui-oklch.md#5-semantic-palette-as-built).

## Starting at login

「ログイン時に起動」 is on by default. With systemd, it enables the daemon's user service, which
starts with `graphical-session.target`. On Sway, Hyprland or niri that target is reached only
with the compositor's systemd integration
([Starting with the session](desktop-setup.md#starting-with-the-session)). Without systemd, the
daemon writes an XDG autostart entry instead. While the daemon socket is enabled (both Nix
modules enable it), opening the window also starts a stopped daemon.

## Where data lives

| What | Where |
|---|---|
| Login tokens, certificate, encryption keys, database key | the Secret Service keyring |
| Messages (SQLCipher-encrypted) | `$XDG_DATA_HOME/line4linux/` |
| Media cache | `$XDG_CACHE_HOME/line4linux/` |
| Colours | `$XDG_CONFIG_HOME/line4linux/theme.toml` |
| Logs outside systemd, the accepted notice | `$XDG_STATE_HOME/line4linux/` |
| Daemon socket | `$XDG_RUNTIME_DIR/io.github.haruki_nikaidou.Line4Linux/` |
