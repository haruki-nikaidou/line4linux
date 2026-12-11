# Using line4linux

The UI is in Japanese. Labels are quoted here as they appear on screen.

## Chats

- **Finding a chat:** click it in the list, or use the [shortcuts](#keyboard-shortcuts). The
  search has tabs for chat names (「トーク」) and message text (「メッセージ」).
- **Writing:** 「Enter キーで送信」 (in the attachment menu or under 「設定」 → 「入力」) decides whether
  Enter sends or starts a new line. Type `@` in a group to mention someone, or 「全員」 for
  everyone.
- **Files and images:** use the paperclip button (「ファイルを選択…」), drop files on the chat, or
  paste an image or files. They wait above the composer until you send.
- **Stickers and emoji:** the 「絵文字・スタンプ」 button opens your sticker packages, recently
  used and received stickers, and your emoji.
- **Message actions:** right-click a message, or hover it and use the action bar: 「返信」,
  「リアクション」, 「コピー」, link actions, 「開く」 and 「名前を付けて保存」 for media, and 「送信取消」
  for your own messages up to 24 hours old. An unsent message disappears for everyone else; your
  copy stays, marked 「送信取消」.
- **Selecting text:** drag across messages to select text and press Ctrl+C to copy it.
- **Media:** a photo opens in a viewer inside the window; videos, voice messages and files open
  in the application your desktop uses for them.
- **Encryption:** messages use Letter Sealing (end-to-end encryption) whenever the chat supports
  it. If it does not, line4linux asks once per chat 「暗号化せずに送信しますか？」, and from then on
  the chat shows 「暗号化されていません」.
- **Failed sends** stay in the chat with 「再送」 and 「削除」. line4linux never resends on its own.
- Some message types cannot be shown yet; they say 「LINEアプリで確認してください」.

## Keyboard shortcuts

| Keys | Action |
|---|---|
| Alt+↑ / Alt+↓ | previous / next chat |
| Ctrl+K | search |
| Enter | send; with 「Enter キーで送信」 off, a new line |
| Shift+Enter | new line, with 「Enter キーで送信」 on |
| Ctrl+Enter | send, with 「Enter キーで送信」 off |
| Ctrl+, | settings |
| Esc | leave the settings |
| Ctrl+Q | close the window (the daemon keeps running) |

## Notifications and the tray

The daemon shows notifications even while the window is closed: one per chat, not for muted
chats, and not for the chat you are looking at. Their actions are 「開く」 (open the chat),
「既読にする」 (send a read receipt) and, where the notification server supports inline replies,
「返信」. Which of these your notification server offers is listed under
[Notifications](desktop-setup.md#notifications). 「設定」 → 「通知」 chooses whether notifications
show the sender and text, the sender only, or nothing but 「新着メッセージがあります」.

The tray icon shows the number of unread messages in chats that are not muted, and is
highlighted while there are any. Its menu has 「開く」, 「通知を一時停止」 and 「終了」. 「終了」 stops
the daemon and the window; closing the window or pressing Ctrl+Q closes only the window.
