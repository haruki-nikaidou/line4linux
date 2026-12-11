# First login

You need line4linux [installed](install.md), a working [keyring](desktop-setup.md#keyring-required),
and the LINE app on your phone. Use a test account if you can
([why](risks.md)).

1. **Open line4linux** from your launcher, or run `line-gui`. The daemon starts by itself.
2. **Read the notice** 「ご利用の前に」, tick 「上記の内容を理解しました」 and press 「同意して続ける」.
   It appears only once.
3. **Pick the device type** under 「接続する端末の種類」. Keep 「PC（Windows）」 unless you also use
   the official LINE for Windows or Mac: both share one login slot, so logging in here logs the
   official PC app out ([the login slot](risks.md#the-login-slot)). Then press
   「QR コードでログイン」.
4. **Scan the QR code** with the QR reader of the LINE app on your phone, and allow the login on
   the phone's confirmation screen.
5. **Enter the PIN** that line4linux shows into your phone within 3 minutes. Later logins with
   the same device type skip this step.

Your chats appear. Closing the window does not stop the daemon: notifications and the tray icon
keep working, and a click on either opens the window again.

line4linux never retries a login by itself. If a step fails or times out, the screen says why and
offers 「もう一度ログイン」; what the messages mean is in [Troubleshooting](troubleshooting.md).

Before the login screen, line4linux may show one of these instead:

- 「鍵リング（Secret Service）が見つかりません」: no keyring is running. Set one up
  ([Keyring](desktop-setup.md#keyring-required)) and restart the daemon.
- 「鍵リングがロックされています」: press 「ロックを解除」 and unlock the keyring in its own prompt.
