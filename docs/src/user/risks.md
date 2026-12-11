# Terms of Use, ban risk and the login slot

Read this page before you log in. It explains what using an unofficial client means for your LINE
account, and what the login slot is that line4linux takes.

## An unofficial client

LINE has no public API for personal accounts. line4linux speaks the private protocol of LINE's
own desktop apps, as other open-source projects have documented it. LY Corporation has not
written, reviewed or approved it.

The LY Corporation Common Terms of Use, which cover LINE, forbid among other things operating the
services "by using BOT, cheat tools or other technical means", reverse engineering "for
unjustifiable purposes or in a wrongful manner", and using LINE's software "by a method or in a
manner that we deem inappropriate". LY may suspend or delete an account without prior notice,
and **if you have registered several accounts, the measures may apply to all of them**. Using an
unofficial client plausibly falls under these clauses. The clauses and how they apply are
collected in [the research notes](../prepare/prior-art.md#42-ly-corporation-common-terms-of-use-clauses-that-apply-to-us).

line4linux shows this warning once, as 「ご利用の前に」, before the first login. You accept it with
「上記の内容を理解しました」 and 「同意して続ける」, and it is not shown again (the acceptance is stored
in `$XDG_STATE_HOME/line4linux/terms-notice`).

## What gets accounts into trouble

Public reports about other unofficial clients
([evidence](../prepare/prior-art.md#43-public-evidence-of-bans-warnings-and-kick-outs)):

- **Permanent bans** were reported in 2018 for accounts that used a third-party Pidgin plugin.
- **Temporary bans** (at least a day) followed a client bug that asked the server for new events
  in a fast loop.
- **Logging in many times** is named as a ban trigger by the maintainers of another client.
- **Rate-limit errors** ("too many requests") come before bans.
- **Being logged out** happens whenever another client takes the same login slot (below). That is
  not a ban.

We found no first-hand report of a ban caused only by a well-behaved client that a person drives
by hand. That is not proof that it is safe.

## What line4linux does to keep the risk low

- It logs in only when you press the button, and never retries a login by itself.
- It keeps the session in the keyring and renews it, so you rarely log in again. The saved
  certificate skips the PIN on later logins with the same device type.
- It stores its position in your message stream exactly, so it never re-reads everything in a
  loop.
- It slows down after errors and pauses for about five minutes when LINE signals a rate limit.
- It identifies itself exactly like the official LINE for Windows (version, user agent, system
  name). When LINE asks for a newer version it stops and tells you instead of retrying.
- It has no automation: no bulk sending, no auto-reply, no automatic friend adding. Everything is
  sent because you sent it.

What you can do: use a **test account** if you can, keep line4linux up to date, avoid logging in
and out repeatedly, and do not switch the device type back and forth.

## The login slot

<svg viewBox="0 0 760 250" width="100%" role="img" aria-label="Your phone is the primary device. Each secondary device type has its own login slot: PC, iPad and Android secondary. line4linux takes one of them; by default the PC slot, which it shares with the official LINE for Windows and Mac." font-family="sans-serif" font-size="13" fill="currentColor" stroke="currentColor">
<g fill="none" stroke-width="1.5">
<rect x="10" y="85" width="170" height="80" rx="8"/>
<rect x="260" y="10" width="490" height="64" rx="8" style="stroke:var(--links)" stroke-width="2"/>
<rect x="260" y="93" width="490" height="64" rx="8"/>
<rect x="260" y="176" width="490" height="64" rx="8"/>
<line x1="180" y1="125" x2="260" y2="42"/>
<line x1="180" y1="125" x2="260" y2="125"/>
<line x1="180" y1="125" x2="260" y2="208"/>
</g>
<g stroke="none">
<text x="95" y="117" text-anchor="middle" font-weight="bold" font-size="15">your phone</text>
<text x="95" y="137" text-anchor="middle" opacity="0.7">primary device</text>
<text x="95" y="155" text-anchor="middle" opacity="0.7">approves each login</text>
<text x="276" y="36" font-weight="bold">PC slot</text>
<text x="350" y="36" font-size="12" opacity="0.7">DESKTOPWIN · line4linux's default</text>
<text x="276" y="60" font-size="12">official LINE for Windows/Mac <tspan opacity="0.7">or</tspan> <tspan style="fill:var(--links)">line4linux 「PC（Windows）」</tspan></text>
<text x="276" y="119" font-weight="bold">iPad slot</text>
<text x="350" y="119" font-size="12" opacity="0.7">IOSIPAD</text>
<text x="276" y="143" font-size="12">LINE on an iPad <tspan opacity="0.7">or</tspan> line4linux 「iPad」</text>
<text x="276" y="202" font-weight="bold">Android secondary slot</text>
<text x="450" y="202" font-size="12" opacity="0.7">ANDROIDSECONDARY</text>
<text x="276" y="226" font-size="12">LINE on a second Android device <tspan opacity="0.7">or</tspan> line4linux 「Android（サブ端末）」</text>
</g>
</svg>

Your LINE account lives on your phone. Besides the phone, LINE lets a few **secondary devices**
log in, and each kind of secondary device has its own login slot. A slot holds one session at a
time: when a second device logs in to the same slot, the first one is logged out. line4linux
logs in to the slot you choose under 「接続する端末の種類」.

With the default 「PC（Windows）」, **logging in to line4linux logs the official PC app out**, and
logging in to the official PC app later logs line4linux out (line4linux then shows
「ログアウトされました」). The login screen warns about this with 「PC版LINEはログアウトされます」. To use
line4linux next to the official PC app, pick 「iPad」 or 「Android（サブ端末）」; an iPad or a second
Android device on the same account is then logged out instead.

On your phone, line4linux appears in 「ログイン中の端末」 like the official client of the chosen type,
with this computer's name. You can change that name under 「設定」 → 「アカウント」 → 「端末情報」.

line4linux never logs in as a phone (`ANDROID` or `IOS`), which would move the account off your
phone.

To change the device type later, open 「設定」 → 「アカウント」, pick the new type and confirm
「変更してログアウト」. That logs you out; the next login uses the new type and asks for the PIN
again, because the saved certificate belongs to the previous type.
