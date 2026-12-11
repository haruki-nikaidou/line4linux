# Troubleshooting

## Logs

The daemon runs as `io.github.haruki_nikaidou.Line4Linux.Daemon.service`:

```sh
systemctl --user restart io.github.haruki_nikaidou.Line4Linux.Daemon.service
journalctl --user -u io.github.haruki_nikaidou.Line4Linux.Daemon.service
```

Outside systemd it writes daily log files to `$XDG_STATE_HOME/line4linux/logs/`. Logs never
contain message text or credentials. `RUST_LOG=debug` makes them more detailed.

## Messages

| Message | What to do |
|---|---|
| 「鍵リング（Secret Service）が見つかりません」 | Set up a keyring ([Keyring](desktop-setup.md#keyring-required)) and restart the daemon. `busctl --user status org.freedesktop.secrets` shows whether one is running. |
| 「鍵リングがロックされています」 | Press 「ロックを解除」 and unlock the keyring in its own prompt. If no prompt appears, the prompt cannot find your session: see [Session environment](desktop-setup.md#session-environment). |
| 「スマートフォンの LINE でログインが許可されていません」 | Turn on 「ログイン許可」 in the LINE settings on your phone, then log in again. |
| 「LINEのバージョン設定を更新してください」 | LINE wants a newer client version. Update line4linux, or enter the current version under 「設定」 → 「アカウント」 → 「端末情報」, then restart the daemon. line4linux does not retry by itself. |
| 「ログアウトされました」 | Another client took the login slot, for example the official PC app. Log in again, or switch to another device type ([the login slot](risks.md#the-login-slot)). |
| 「デーモンのバージョンが一致しません」 | The window and the daemon come from different versions, typically after an update. Restart the daemon. |
| 「Noto Sans CJK JP が見つかりません」 | Install the font ([Fonts](desktop-setup.md#fonts)). |
| 「再接続中…」 | The window lost the daemon. It reconnects by itself; if it does not, look at the daemon's log. |

## Problems without a message

| Problem | Cause and fix |
|---|---|
| A notification click or the tray does not open the window | The daemon cannot reach your Wayland session: [Session environment](desktop-setup.md#session-environment). |
| The window opens but does not come to the front | Your compositor only marks it as urgent: [Bringing the window to the front](desktop-setup.md#bringing-the-window-to-the-front). With dunst or Waybar's tray see the [known issue](known-issues.md#no-focus-after-a-click-with-dunst-or-the-waybar-tray). |
| No notifications | No notification server is running, notifications are off under 「設定」 → 「通知」 or paused in the tray, or the chat is muted. |
| No tray icon | Your bar has no tray: [Tray](desktop-setup.md#tray). |
| 「ファイルを選択…」 or 「名前を付けて保存」 does nothing | No portal with a file dialog: [Portals](desktop-setup.md#portals-and-the-web-browser). |
| Links do not open | No default web browser: [Portals and the web browser](desktop-setup.md#portals-and-the-web-browser). |
| 「システムに合わせる」 stays light | The portal reports no dark preference: [Portals](desktop-setup.md#portals-and-the-web-browser). |
| Japanese input does not work | [Japanese input](desktop-setup.md#japanese-input); under X11 see the [known issues](known-issues.md#japanese-input-under-x11). |
| 「ログイン時に起動」 has no effect | Your session never reaches `graphical-session.target`: [Starting with the session](desktop-setup.md#starting-with-the-session). |
| The demo or a second daemon exits at once | Only one daemon runs per user. Stop the other one first. |
