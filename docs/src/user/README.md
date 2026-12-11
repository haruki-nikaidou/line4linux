# line4linux

line4linux is an unofficial [LINE](https://line.me/) messenger client for Linux, written in Rust.
It logs in to your LINE account as a secondary device, the way the official LINE for Windows does,
and shows your chats in a native window with a Japanese UI.

> **Warning:** line4linux is **not affiliated with or endorsed by LY Corporation**. There is no
> public API for personal LINE accounts: this client speaks the private protocol of LINE's own
> desktop apps, as documented by third-party projects. Using an unofficial client breaks the LY
> Corporation Terms of Use and can get an account suspended. **Use it at your own risk**, ideally
> with a test account. Read [Terms of Use, ban risk and the login slot](risks.md) before you log
> in.

**Status:** pre-alpha. The whole UI works, and the engine is tested end to end against a fake LINE
server. It has not been checked against a live account yet.

## What it does

- 1:1 and group chats: text, stickers, LINE emoji, photos, videos, voice messages and files,
  replies, mentions, reactions, read receipts, unsending, search and history.
- Desktop notifications with 「開く」, 「既読にする」 and, where the notification server supports it,
  an inline reply; a tray icon with the unread count.
- Letter Sealing (LINE's end-to-end encryption) whenever the chat supports it, and a visible
  「暗号化されていません」 badge when it does not.

Not supported: OpenChat, voice and video calls, LIFF apps and the other in-app web pages, VOOM,
Notes and Albums. Links open in your web browser. Message types line4linux cannot show say
「LINEアプリで確認してください」.

## How it works

<svg viewBox="0 0 760 296" width="100%" role="img" aria-label="line-gui talks to line-daemon over a Unix socket; line-daemon talks to LINE's servers, the Secret Service keyring, the encrypted database, the notification server and the tray host" font-family="sans-serif" font-size="13" fill="currentColor" stroke="currentColor">
<defs><marker id="intro-arrow" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto-start-reverse"><path d="M0 0L10 5L0 10z" stroke="none"/></marker></defs>
<g fill="none" stroke-width="1.5">
<rect x="10" y="115" width="170" height="70" rx="8"/>
<rect x="270" y="60" width="210" height="180" rx="8" style="stroke:var(--links)" stroke-width="2"/>
<rect x="570" y="10" width="180" height="44" rx="6"/>
<rect x="570" y="68" width="180" height="44" rx="6"/>
<rect x="570" y="126" width="180" height="44" rx="6"/>
<rect x="570" y="184" width="180" height="44" rx="6"/>
<rect x="570" y="242" width="180" height="44" rx="6"/>
<line x1="182" y1="150" x2="268" y2="150" marker-start="url(#intro-arrow)" marker-end="url(#intro-arrow)"/>
<line x1="480" y1="85" x2="568" y2="32" marker-end="url(#intro-arrow)"/>
<line x1="480" y1="118" x2="568" y2="90" marker-end="url(#intro-arrow)"/>
<line x1="480" y1="150" x2="568" y2="148" marker-end="url(#intro-arrow)"/>
<line x1="480" y1="182" x2="568" y2="206" marker-end="url(#intro-arrow)"/>
<line x1="480" y1="215" x2="568" y2="264" marker-end="url(#intro-arrow)"/>
</g>
<g stroke="none" text-anchor="middle">
<text x="95" y="145" font-weight="bold" font-size="15">line-gui</text>
<text x="95" y="165" opacity="0.7">the window</text>
<text x="225" y="140" font-size="12" opacity="0.7">Unix socket</text>
<text x="375" y="88" font-weight="bold" font-size="15" style="fill:var(--links)">line-daemon</text>
<text x="375" y="108" opacity="0.7">systemd user service</text>
<text x="375" y="142">LINE session and sync</text>
<text x="375" y="164">end-to-end encryption</text>
<text x="375" y="186">message storage</text>
<text x="375" y="208">notifications and tray</text>
<text x="660" y="30">LINE's servers</text>
<text x="660" y="46" font-size="11" opacity="0.7">HTTPS</text>
<text x="660" y="88">Secret Service keyring</text>
<text x="660" y="104" font-size="11" opacity="0.7">tokens, keys, database key</text>
<text x="660" y="146">SQLCipher database</text>
<text x="660" y="162" font-size="11" opacity="0.7">your messages, encrypted</text>
<text x="660" y="204">notification server</text>
<text x="660" y="220" font-size="11" opacity="0.7">mako, swaync, dunst, …</text>
<text x="660" y="262">tray host</text>
<text x="660" y="278" font-size="11" opacity="0.7">for example Waybar</text>
</g>
</svg>

line4linux runs as two programs of your user:

- **`line-daemon`** is a systemd user service. It owns everything sensitive: the LINE session,
  your credentials and the message database. It also shows the notifications and the tray icon,
  so messages keep arriving while the window is closed. The first start of the window starts
  it; 「ログイン時に起動」 starts it with your desktop session.
- **`line-gui`** is the window. It only shows what the daemon tells it and never talks to LINE
  itself. Closing the window leaves the daemon running; a click on a notification or the tray
  icon opens the window again.

Linux only: Wayland first (Sway, Hyprland, niri and other compositors), X11 best-effort.

Your data stays private by default: login tokens, the end-to-end encryption keys and the
database key live in your desktop's Secret Service keyring, the messages in a database encrypted
with SQLCipher, and the logs never contain message text or credentials.

## Where to go next

| To… | Read |
|---|---|
| understand what logging in with an unofficial client means | [Terms of Use, ban risk and the login slot](risks.md) |
| install it | [Installing](install.md) |
| prepare a NixOS desktop without GNOME or KDE (keyring, portals, fonts, input method, tray) | [Desktop setup on NixOS](desktop-setup.md) |
| log in | [First login](first-login.md) |
| learn the chat window, notifications and tray | [Using line4linux](usage.md) |
| change the settings or the colours | [Settings and colours](settings.md) |
| fix a problem | [Troubleshooting](troubleshooting.md) and [Known issues](known-issues.md) |
| build it or try the demo backend | [Building from source](building.md) |

The rest of this book is for developers: the [architecture](../architecture/README.md) and
the [research](../prepare/README.md) behind it, where every fact about LINE links to a source.

line4linux is free software under the [AGPL-3.0](https://github.com/haruki-nikaidou/line4linux/blob/main/LICENSE).
