//! Every user-visible string of the GUI. The UI is Japanese only and has no i18n layer.
//!
//! `gpui_component` ships no `ja` locale (gpui-ce.md §6), so components whose built-in labels
//! would show English get their labels from here, and `gpui_component::set_locale` is never
//! called.

/// User-visible application name (window title, title bar). Says line4linux, never LINE.
pub const APP_NAME: &str = "line4linux";

/// Sidebar heading above the chat list.
pub const CHATS: &str = "トーク";

/// Sidebar text when the daemon reported no chats.
pub const NO_CHATS: &str = "トークはありません";

/// Sidebar text while the first snapshot has not arrived.
pub const LOADING: &str = "読み込み中…";

/// Timeline placeholder when no chat is selected.
pub const SELECT_CHAT: &str = "トークを選択してください";

/// Timeline text while the first history page loads.
pub const LOADING_MESSAGES: &str = "メッセージを読み込み中…";

/// Timeline text for a chat without messages.
pub const NO_MESSAGES: &str = "メッセージはありません";

/// Timeline text when the daemon could not load the history.
pub const HISTORY_FAILED: &str = "メッセージを読み込めませんでした";

/// Timeline overlay while an older page loads.
pub const LOADING_OLDER: &str = "以前のメッセージを読み込み中…";

/// Sender label when the contact is not known yet.
pub const UNKNOWN_SENDER: &str = "不明なユーザー";

/// Mark on a message its sender unsent (the local copy is kept and stays visible).
pub const UNSENT: &str = "送信取消";

/// Body of a message that could not be decrypted.
pub const UNDECRYPTABLE: &str = "メッセージを復号できませんでした";

/// Why a message could not be decrypted: unknown key id (e2ee.md §16 D3).
pub const DECRYPT_UNKNOWN_KEY: &str = "不明な暗号鍵で暗号化されています";

/// Why a message could not be decrypted: the needed key is missing.
pub const DECRYPT_MISSING_KEY: &str = "復号に必要な暗号鍵を取得できませんでした";

/// Why a message could not be decrypted: the MAC or tag did not verify.
pub const DECRYPT_TAMPERED: &str = "改ざんされた可能性があるため表示しません";

/// Why a message could not be decrypted: malformed payload.
pub const DECRYPT_MALFORMED: &str = "メッセージの形式が正しくありません";

/// Why a message could not be decrypted: unsupported Letter Sealing version.
pub const DECRYPT_UNSUPPORTED: &str = "この暗号化方式には対応していません";

/// Mark on a message edited after sending.
pub const EDITED: &str = "編集済み";

/// Under our message once the peer read it (1:1).
pub const READ: &str = "既読";

/// Under our message in a group: how many members read it.
pub fn read_by(count: u32) -> String {
    format!("既読 {count}")
}

/// Quote of a reply whose target is not loaded.
pub const REPLY_NOT_LOADED: &str = "以前のメッセージへの返信";

/// A call record with its duration.
pub fn call_duration(duration: &str) -> String {
    format!("通話時間 {duration}")
}

/// Timeline notice: a peer's Letter Sealing key changed (e2ee.md §16 D5).
pub fn key_changed(name: &str) -> String {
    format!("{name}さんの暗号鍵が変更されました")
}

/// Second line of [`key_changed`]: our own fingerprint format, labelled as ours (D5).
pub fn fingerprint(fingerprint: &str) -> String {
    format!("line4linux fingerprint: {fingerprint}")
}

/// Timeline notice: a missed call and its time.
pub fn missed_call(name: &str, time: &str) -> String {
    format!("{name}さんからの不在着信（{time}）")
}

/// Timeline notice: a member joined.
pub fn member_joined(name: &str) -> String {
    format!("{name}さんが参加しました")
}

/// Timeline notice: a member left.
pub fn member_left(name: &str) -> String {
    format!("{name}さんが退出しました")
}

/// Timeline notice: someone was invited.
pub fn member_invited(name: &str) -> String {
    format!("{name}さんが招待されました")
}

/// Timeline notice: an invitation was cancelled.
pub fn invitation_cancelled(name: &str) -> String {
    format!("{name}さんへの招待が取り消されました")
}

/// Timeline notice: an invitation was declined.
pub fn invitation_rejected(name: &str) -> String {
    format!("{name}さんが招待を辞退しました")
}

/// Timeline notice: a member was removed by someone.
pub fn member_removed_by(name: &str, by: &str) -> String {
    format!("{by}さんが{name}さんを削除しました")
}

/// Timeline notice: a member was removed.
pub fn member_removed(name: &str) -> String {
    format!("{name}さんが削除されました")
}

/// Message context menu: copy the text.
pub const COPY: &str = "コピー";

/// Message context menu: open a link in the system browser.
pub const OPEN_LINK: &str = "リンクを開く";

/// Message context menu: copy a link, for when the browser does not open (webview.md §3.1).
pub const COPY_LINK: &str = "リンクをコピー";

/// Header badge of a chat protected by Letter Sealing.
pub const ENCRYPTED: &str = "暗号化されています";

/// Banner while the daemon connection is down and the IPC thread retries.
pub const RECONNECTING: &str = "再接続中…";

/// Banner when the daemon speaks another IPC protocol version (gpui-ce.md §8.3).
pub const VERSION_MISMATCH: &str = "デーモンのバージョンが一致しません";

/// Detail under [`VERSION_MISMATCH`].
pub const VERSION_MISMATCH_HINT: &str =
    "line4linux のデーモンと GUI を同じバージョンに揃えてから再起動してください。";

/// Banner when our E2EE key was replaced on the phone (`DomainEvent::OwnKeyChanged`).
pub const OWN_KEY_CHANGED: &str = "スマートフォンで暗号化キーが変更されたため、新しいメッセージを復号できません。設定からログアウトし、もう一度ログインしてください。";

/// One-time notice when the system font "Noto Sans CJK JP" is missing (gpui-ce.md §4.2).
pub const FONT_MISSING: &str = "Noto Sans CJK JP が見つかりません";

/// Detail of [`FONT_MISSING`].
pub const FONT_MISSING_HINT: &str =
    "代わりのフォントで表示しています。漢字の字形が日本語と異なる場合があります。";

/// Title of the toast shown when `theme.toml` cannot be applied.
pub const THEME_ERROR: &str = "テーマを適用できませんでした";

/// Last line of the [`THEME_ERROR`] toast: the theme in use stays.
pub const THEME_KEPT: &str = "現在のテーマのまま表示しています。";

/// Title of the toast listing `theme.toml` warnings (the theme was applied).
pub const THEME_WARNING: &str = "テーマの警告";

/// `theme.toml` exists but cannot be read (permissions, not UTF-8, …).
pub const THEME_UNREADABLE: &str = "theme.toml を読み込めません";

/// `theme.toml` is not valid TOML.
pub fn theme_syntax(line: usize) -> String {
    format!("theme.toml {line}行目: TOML の書式が正しくありません")
}

/// A colour value that is neither `oklch(…)` nor `#RRGGBB[AA]` (ui-oklch.md §5.4).
pub fn theme_invalid_colour(line: usize, value: &str) -> String {
    format!("theme.toml {line}行目: \"{value}\" の形式が不正です")
}

/// A colour that is not a TOML string.
pub fn theme_not_a_string(line: usize, key: &str) -> String {
    format!("theme.toml {line}行目: {key} は文字列で指定してください")
}

/// `light` or `dark` that is not a table.
pub fn theme_not_a_table(line: usize, key: &str) -> String {
    format!("theme.toml {line}行目: [{key}] はテーブルで指定してください")
}

/// `mode`, which the settings screen's テーマ replaced; the key is skipped.
pub fn theme_mode_moved(line: usize) -> String {
    format!("theme.toml {line}行目: mode は使われなくなりました。テーマは設定画面で選んでください")
}

/// A `version` this build does not know.
pub fn theme_unsupported_version(line: usize) -> String {
    format!("theme.toml {line}行目: この version には対応していません（対応: 1）")
}

/// A key the theme file does not define; it is skipped.
pub fn theme_unknown_key(line: usize, key: &str) -> String {
    format!("theme.toml {line}行目: 不明なキー \"{key}\" を無視しました")
}

/// A token pair below its WCAG 2.2 contrast target (ui-oklch.md §5.3).
pub fn theme_low_contrast(dark: bool, fg: &str, bg: &str, ratio: f64, target: f64) -> String {
    let palette = if dark { "ダーク" } else { "ライト" };
    format!(
        "{palette}: {fg} と {bg} のコントラスト比 {ratio:.2}:1 が目標の {target}:1 を下回っています"
    )
}

/// Suffix for unread counts above the pill's limit, e.g. `999+`.
pub const UNREAD_OVERFLOW: &str = "+";

/// Persistent badge of a chat without Letter Sealing (owner decision 2026-12-03).
pub const NOT_ENCRYPTED: &str = "暗号化されていません";

/// Chat-list search entry placeholder.
pub const SEARCH: &str = "検索";

/// Search results heading: chats whose name matches.
pub const SEARCH_CHATS: &str = "トーク";

/// Search results heading: messages that match.
pub const SEARCH_MESSAGES: &str = "メッセージ";

/// While the message search runs.
pub const SEARCHING: &str = "検索中…";

/// The daemon could not search.
pub const SEARCH_FAILED: &str = "メッセージを検索できませんでした";

/// No chat name matches.
pub const NO_CHAT_HITS: &str = "一致するトークはありません";

/// No message matches.
pub const NO_MESSAGE_HITS: &str = "一致するメッセージはありません";

/// A search hit in a chat the list does not have.
pub const UNKNOWN_CHAT: &str = "不明なトーク";

/// Tooltip of the sidebar menu button.
pub const MENU: &str = "メニュー";

/// Date separator for today.
pub const TODAY: &str = "今日";

/// Morning half of a 12-hour time label.
pub const AM: &str = "午前";

/// Afternoon half of a 12-hour time label.
pub const PM: &str = "午後";

/// Time label for yesterday.
pub const YESTERDAY: &str = "昨日";

/// Weekday names, Sunday first, for `M/d(曜)`.
pub const WEEKDAYS: [&str; 7] = ["日", "月", "火", "水", "木", "金", "土"];

/// Separator between the duration and the size of an audio or file attachment.
pub const DETAIL_SEPARATOR: &str = " ・ ";

/// Preview of a message its sender unsent (the local copy is kept).
pub const PREVIEW_UNSENT: &str = "メッセージの送信を取り消しました";

/// Preview of an image message.
pub const PREVIEW_IMAGE: &str = "写真";

/// Preview of a video message.
pub const PREVIEW_VIDEO: &str = "動画";

/// Preview of a voice or audio message.
pub const PREVIEW_AUDIO: &str = "ボイスメッセージ";

/// Preview of a sticker.
pub const PREVIEW_STICKER: &str = "スタンプ";

/// Preview of a file.
pub const PREVIEW_FILE: &str = "ファイル";

/// Preview of a shared location.
pub const PREVIEW_LOCATION: &str = "位置情報";

/// Preview of a shared contact.
pub const PREVIEW_CONTACT: &str = "連絡先";

/// Preview of a call record.
pub const PREVIEW_CALL: &str = "通話";

/// Preview of a message type this client cannot show (gpui-ce.md §8.3).
pub const PREVIEW_OTHER: &str = "このメッセージは表示できません";

/// Under a message this client cannot show, and its alternative text if any (webview.md §1.4).
pub const CHECK_IN_LINE_APP: &str = "LINEアプリで確認してください";

/// Preview and body of a system message (`CHATEVENT`) without text.
pub const PREVIEW_SYSTEM: &str = "システムメッセージ";

/// In place of a photo or sticker that could not be loaded; a click asks again.
pub const MEDIA_FAILED: &str = "読み込めませんでした";

/// In place of media gone from LINE's servers (its storage period ended).
pub const MEDIA_EXPIRED: &str = "保存期間が終了しました";

/// Bubble menu item and viewer button: open the file in the system application.
pub const OPEN: &str = "開く";

/// Bubble menu item and viewer button: save the file through the save dialog.
pub const SAVE_AS: &str = "名前を付けて保存";

/// Notice after a file was saved.
pub const SAVED: &str = "保存しました";

/// Notice when writing the saved file failed.
pub const SAVE_FAILED: &str = "保存できませんでした";

/// Notice when the save dialog could not be opened (no portal).
pub const SAVE_DIALOG_FAILED: &str = "保存先を選ぶ画面を開けませんでした";

/// Notice when the daemon could not get a file to open or save.
pub const MEDIA_UNAVAILABLE: &str = "ファイルを取得できませんでした";

/// Image viewer, while the original loads over the preview.
pub const ORIGINAL_LOADING: &str = "元の画像を読み込み中…";

/// Image viewer, when the original could not be loaded (the preview stays).
pub const ORIGINAL_FAILED: &str = "元の画像を読み込めませんでした";

/// Button that asks again for something that failed.
pub const RETRY: &str = "再試行";

/// Cancel button.
pub const CANCEL: &str = "キャンセル";

/// Title of the first-run notice (prior-art.md §4.4 item 7).
pub const TERMS_TITLE: &str = "ご利用の前に";

/// The first-run notice about LINE's Terms of Use and the ban risk.
pub const TERMS_BODY: [&str; 4] = [
    "line4linux は、LINEヤフー株式会社が提供・承認したものではない非公式のクライアントです。",
    "非公式のクライアントで LINE を使うことは LINE の利用規約に反するおそれがあり、アカウントの利用停止などの措置を受ける可能性があります。ご利用は自己責任でお願いします。",
    "ログインやメッセージの送信は、必ずあなた自身の操作でだけ行われます。自動送信や自動応答などの機能はありません。",
    "ログイン情報は OS の鍵リング（Secret Service）に、メッセージはこの PC の暗号化されたデータベースに保存されます。",
];

/// Checkbox under [`TERMS_BODY`].
pub const TERMS_CHECK: &str = "上記の内容を理解しました";

/// Button that accepts [`TERMS_BODY`].
pub const TERMS_ACCEPT: &str = "同意して続ける";

/// The accepted notice could not be saved; it shows again next time.
pub const TERMS_NOT_SAVED: &str = "同意を保存できませんでした。次回も同じ案内が表示されます。";

/// Login screen title.
pub const LOGIN_TITLE: &str = "LINE アカウントでログイン";

/// Login screen introduction (QR + PIN only, no password: owner decision).
pub const LOGIN_INTRO: &str = "スマートフォンの LINE で QR コードを読み取ってログインします。メールアドレスとパスワードは使いません。";

/// Login button.
pub const LOGIN: &str = "QR コードでログイン";

/// Login button after a failed attempt or a logout from elsewhere.
pub const LOGIN_AGAIN: &str = "もう一度ログイン";

/// Heading of the device type choice.
pub const DEVICE_HEADING: &str = "接続する端末の種類";

/// Device type `DESKTOPWIN`.
pub const DEVICE_DESKTOPWIN: &str = "PC（Windows）";

/// Device type `IOSIPAD`.
pub const DEVICE_IOSIPAD: &str = "iPad";

/// Device type `ANDROIDSECONDARY`.
pub const DEVICE_ANDROIDSECONDARY: &str = "Android（サブ端末）";

/// Explanation of `DESKTOPWIN` (line-api.md §3.9).
pub const DEVICE_DESKTOPWIN_HINT: &str =
    "公式の PC 版 LINE（Windows）と同じ種類の端末として接続します（推奨）。";

/// Explanation of `IOSIPAD` (line-api.md §3.9).
pub const DEVICE_IOSIPAD_HINT: &str = "iPad 版 LINE として接続します。公式の PC 版 LINE と同時に使えますが、このアカウントで iPad にログインしている場合は、そちらがログアウトされる可能性があります。";

/// Explanation of `ANDROIDSECONDARY` (line-api.md §3.9).
pub const DEVICE_ANDROIDSECONDARY_HINT: &str = "Android のサブ端末として接続します。公式の PC 版 LINE と同時に使えますが、このアカウントでサブ端末の Android にログインしている場合は、そちらがログアウトされる可能性があります。";

/// Warning before a login that takes the PC login slot (owner decision, line-api.md §1.1).
pub const PC_SLOT_WARNING: &str = "PC版LINEはログアウトされます";

/// Detail of [`PC_SLOT_WARNING`].
pub const PC_SLOT_WARNING_DETAIL: &str = "公式の PC 版 LINE（Windows/Mac）とログイン枠を共有するため、ログインすると公式の PC 版 LINE はログアウトされます。あとで公式の PC 版 LINE にログインすると、line4linux がログアウトされます。";

/// A settings change failed.
pub const SETTINGS_FAILED: &str = "設定を変更できませんでした";

/// The daemon refused a setting value (an identity value no official client sends).
pub const SETTINGS_INVALID: &str = "入力された値の形式が正しくありません";

/// Account menu item, settings screen title, and the login screen's settings button.
pub const SETTINGS: &str = "設定";

/// Button that leaves the settings screen.
pub const BACK: &str = "戻る";

/// Settings section: device type, identity and logout.
pub const SETTINGS_ACCOUNT: &str = "アカウント";

/// Settings section: desktop notifications.
pub const SETTINGS_NOTIFICATIONS: &str = "通知";

/// Settings section: theme and font size.
pub const SETTINGS_DISPLAY: &str = "表示";

/// Settings section: the composer.
pub const SETTINGS_INPUT: &str = "入力";

/// Settings section: starting with the desktop session.
pub const SETTINGS_STARTUP: &str = "起動";

/// Under the device types while logged in: changing it needs a new login.
pub const DEVICE_CHANGE_HINT: &str =
    "端末の種類を変えるとログアウトし、次のログインから新しい種類で接続します。";

/// Title of the device type change confirmation.
pub const DEVICE_CHANGE_TITLE: &str = "端末の種類を変更しますか？";

/// Body of the device type change confirmation.
pub const DEVICE_CHANGE_DESCRIPTION: &str = "変更するとログアウトします。もう一度使うには、スマートフォンで QR コードを読み取ってログインし直してください。";

/// Confirmation button of the device type change.
pub const DEVICE_CHANGE_CONFIRM: &str = "変更してログアウト";

/// Heading of the identity override fields (line-api.md §1.1.1).
pub const IDENTITY_HEADING: &str = "端末情報";

/// Explanation of the identity override fields.
pub const IDENTITY_HINT: &str = "LINE のサーバーに送る端末情報です。空欄の項目には既定値（公式の LINE と同じ値、またはこのコンピューターの名前）を使います。サーバーが新しいバージョンを求めたときなどに変更してください。";

/// Identity field: app version.
pub const IDENTITY_APP_VERSION: &str = "アプリのバージョン";

/// Identity field: system version.
pub const IDENTITY_SYSTEM_VERSION: &str = "OS のバージョン";

/// Identity field: login `systemName`.
pub const IDENTITY_HOSTNAME: &str = "端末名（スマートフォンの「ログイン中の端末」に表示）";

/// Identity field: login `modelName`.
pub const IDENTITY_MODEL: &str = "機種名";

/// Placeholder of an empty identity field.
pub const IDENTITY_DEFAULT: &str = "既定値";

/// Saves the identity fields.
pub const IDENTITY_SAVE: &str = "保存";

/// Clears every identity override.
pub const IDENTITY_RESET: &str = "既定値に戻す";

/// Notifications on (off mutes every notification).
pub const NOTIFICATIONS_ON: &str = "新着メッセージを通知する";

/// Under [`NOTIFICATIONS_ON`].
pub const NOTIFICATIONS_ON_HINT: &str = "オフにすると、すべての通知をミュートします。";

/// Heading of the notification content choice.
pub const NOTIFICATION_PREVIEW_HEADING: &str = "通知に表示する内容";

/// Notification content: sender and text.
pub const NOTIFICATION_PREVIEW_FULL: &str = "送信者とメッセージ本文";

/// Notification content: sender only (linux-platform.md §7.3).
pub const NOTIFICATION_PREVIEW_SENDER_ONLY: &str = "送信者のみ（通知に本文を表示しない）";

/// Notification content: neither.
pub const NOTIFICATION_PREVIEW_HIDDEN: &str = "新着メッセージがあることのみ";

/// Why the content can be hidden (linux-platform.md §7.3).
pub const NOTIFICATION_PRIVACY_HINT: &str = "通知の内容は、ロック画面や、セッションバスを監視している他のアプリからも見えることがあります。";

/// Heading of the colour scheme choice.
pub const THEME: &str = "テーマ";

/// Colour scheme: follow the desktop.
pub const THEME_SYSTEM: &str = "システムに合わせる";

/// Colour scheme: light.
pub const THEME_LIGHT: &str = "ライト";

/// Colour scheme: dark.
pub const THEME_DARK: &str = "ダーク";

/// Heading of the font size choice.
pub const FONT_SIZE: &str = "文字サイズ";

/// Under [`FONT_SIZE`]: the default size.
pub fn font_size_hint(default: u8) -> String {
    format!("標準は {default} です。")
}

/// Under [`ENTER_SENDS`] in the settings.
pub const ENTER_SENDS_HINT: &str = "オフにすると Enter キーで改行し、Ctrl+Enter キーで送信します。";

/// Start the daemon with the desktop session (linux-platform.md §5.4).
pub const AUTOSTART: &str = "ログイン時に起動";

/// Under [`AUTOSTART`].
pub const AUTOSTART_HINT: &str = "デスクトップにログインしたときにバックグラウンドで起動し、ウィンドウを閉じていても通知を受け取ります。";

/// While the QR code is being prepared.
pub const LOGIN_PREPARING: &str = "QR コードを準備しています…";

/// QR step title.
pub const QR_TITLE: &str = "スマートフォンの LINE で QR コードを読み取ってください";

/// QR step instructions.
pub const QR_STEPS: [&str; 3] = [
    "スマートフォンで LINE アプリを開きます。",
    "LINE アプリの QR コードリーダーで、この QR コードを読み取ります。",
    "スマートフォンに表示される確認画面で、ログインを許可します。",
];

/// The QR code could not be drawn.
pub const QR_UNAVAILABLE: &str = "QR コードを表示できませんでした";

/// PIN step title.
pub const PIN_TITLE: &str = "スマートフォンに PIN コードを入力してください";

/// PIN step instructions.
pub const PIN_HINT: &str =
    "スマートフォンの LINE に表示された入力欄に、この PIN コードを入力してください。";

/// PIN time limit (LINE help, line-api.md §3.2 step 7).
pub const PIN_TIME_LIMIT: &str = "PIN コードは 3 分以内に入力してください。";

/// Logged in; the chat list follows.
pub const LOGIN_DONE: &str = "ログインしました";

/// Login failure: the QR code or PIN expired.
pub const LOGIN_EXPIRED: &str = "QR コードまたは PIN コードの有効期限が切れました";

/// Login failure: "Allow login" is off on the phone (QR-login code 3).
pub const LOGIN_NOT_ALLOWED: &str = "スマートフォンの LINE でログインが許可されていません";

/// What to do about [`LOGIN_NOT_ALLOWED`].
pub const LOGIN_NOT_ALLOWED_HINT: &str = "スマートフォンの LINE の設定で「ログイン許可」をオンにしてから、もう一度ログインしてください。";

/// Login failure: no network.
pub const LOGIN_NETWORK: &str = "ネットワークに接続できないため、ログインできませんでした";

/// Login failure: the credentials could not be stored.
pub const LOGIN_KEYRING: &str = "ログイン情報を鍵リングに保存できませんでした";

/// Login failure without a known cause.
pub const LOGIN_FAILED: &str = "ログインできませんでした";

/// Login failure with the server's code.
pub fn login_rejected(code: i32) -> String {
    format!("ログインできませんでした（エラーコード {code}）")
}

/// After a login failure: logins are never retried automatically (hard rule 5).
pub const LOGIN_RETRY_HINT: &str = "もう一度ログインするには、下のボタンを押してください。";

/// The server requires a newer client (line-api.md §1.1.1).
pub const UPGRADE_REQUIRED: &str = "LINEのバージョン設定を更新してください";

/// Detail of [`UPGRADE_REQUIRED`]: the daemon stopped and does not retry.
pub const UPGRADE_REQUIRED_HINT: &str = "LINE のサーバーが新しいバージョンのクライアントを求めています。line4linux を更新するか、設定の「端末情報」でアプリのバージョンを更新してから、line-daemon を再起動してください。";

/// No Secret Service provider (owner decision, linux-platform.md §3.8).
pub const NO_KEYRING: &str = "鍵リング（Secret Service）が見つかりません";

/// Setup instructions for [`NO_KEYRING`].
pub const NO_KEYRING_BODY: [&str; 2] = [
    "line4linux はログイン情報を OS の鍵リングにだけ保存します。鍵リングがないとログインできません。",
    "GNOME Keyring、oo7、KeePassXC（Secret Service 連携を有効にしたもの）など、Secret Service に対応したサービスを設定してください。NixOS では次のどちらかを設定に追加します。",
];

/// NixOS options that provide a Secret Service (linux-platform.md §3.9).
pub const NO_KEYRING_NIXOS: &str =
    "services.gnome.gnome-keyring.enable = true;\nservices.oo7.enable = true;";

/// After setting up a provider.
pub const NO_KEYRING_RESTART: &str = "設定したら line-daemon を再起動してください。鍵リングが動いているかは busctl --user status org.freedesktop.secrets で確認できます。";

/// Command that restarts the daemon.
pub const RESTART_DAEMON_COMMAND: &str =
    "systemctl --user restart io.github.haruki_nikaidou.Line4Linux.Daemon.service";

/// The keyring is locked (linux-platform.md §3.7).
pub const KEYRING_LOCKED: &str = "鍵リングがロックされています";

/// What to do about [`KEYRING_LOCKED`].
pub const KEYRING_LOCKED_HINT: &str =
    "ログイン情報を読み書きするには、鍵リングのロックを解除してください。";

/// While the provider's own unlock prompt is open.
pub const KEYRING_UNLOCKING: &str =
    "鍵リングのロック解除ダイアログが表示されています。パスワードを入力してください。";

/// Unlock button.
pub const KEYRING_UNLOCK: &str = "ロックを解除";

/// The unlock was dismissed or failed.
pub const KEYRING_UNLOCK_FAILED: &str = "ロックを解除できませんでした";

/// What to do about [`KEYRING_UNLOCK_FAILED`].
pub const KEYRING_UNLOCK_FAILED_HINT: &str =
    "ダイアログが閉じられた可能性があります。もう一度お試しください。";

/// The session was ended remotely.
pub const KICKED: &str = "ログアウトされました";

/// Kicked: another client took the login slot.
pub const KICKED_OTHER_DEVICE: &str = "別の端末（公式の PC 版 LINE など）で同じアカウントにログインしたため、line4linux はログアウトされました。";

/// Kicked: logged out from the phone or the server.
pub const KICKED_REVOKED: &str = "スマートフォンまたはサーバーからログアウトされました。";

/// Kicked for another reason.
pub const KICKED_OTHER: &str = "サーバーによってログアウトされました。";

/// Kicked with the server's code.
pub fn kicked_code(code: i32) -> String {
    format!("サーバーによってログアウトされました（エラーコード {code}）。")
}

/// Logout menu item and confirmation button.
pub const LOGOUT: &str = "ログアウト";

/// Logout confirmation title.
pub const LOGOUT_TITLE: &str = "ログアウトしますか？";

/// Logout confirmation text.
pub const LOGOUT_DESCRIPTION: &str =
    "もう一度使うには、スマートフォンで QR コードを読み取ってログインし直す必要があります。";

/// The logout request failed.
pub const LOGOUT_FAILED: &str = "ログアウトできませんでした";

/// Message context menu: reply to the message.
pub const REPLY: &str = "返信";

/// Placeholder of the composer's text area.
pub const COMPOSER_PLACEHOLDER: &str = "メッセージを入力";

/// Send button tooltip.
pub const SEND: &str = "送信";

/// Tooltip of the composer's attachment menu button.
pub const ATTACH: &str = "ファイルを添付";

/// Attachment menu: open the file picker.
pub const ATTACH_FILE: &str = "ファイルを選択…";

/// Title of the portal file picker.
pub const FILE_PICKER_TITLE: &str = "送信するファイルを選択";

/// The portal file picker could not be opened (no xdg-desktop-portal FileChooser).
pub const FILE_PICKER_FAILED: &str = "ファイル選択ダイアログを開けませんでした";

/// Attachment menu: Enter sends (unchecked: Enter inserts a newline, Ctrl+Enter sends).
pub const ENTER_SENDS: &str = "Enter キーで送信";

/// Button and tooltip of the emoji and sticker panel.
pub const PICKER: &str = "絵文字・スタンプ";

/// Stickers tab of the panel.
pub const STICKERS: &str = "スタンプ";

/// Emoji tab of the panel, and the label of an emoji whose image is not loaded.
pub const EMOJI: &str = "絵文字";

/// The stickers tab's first section: stickers we sent lately.
pub const RECENT_USED_STICKERS: &str = "最近使ったスタンプ";

/// The stickers tab's section of stickers others sent us lately.
pub const RECENT_RECEIVED_STICKERS: &str = "最近受け取ったスタンプ";

/// The daemon could not list stickers and emoji.
pub const PICKER_FAILED: &str = "スタンプと絵文字を読み込めませんでした";

/// No sticker package to send from.
pub const NO_STICKERS: &str = "使えるスタンプはありません";

/// No emoji product to type from.
pub const NO_EMOJI: &str = "使える絵文字はありません";

/// Tray label of an image pasted into the composer.
pub const PASTED_IMAGE: &str = "貼り付けた画像";

/// Mention candidate for everyone in the chat.
pub const MENTION_ALL: &str = "全員";

/// Heading of the reply bar above the composer.
pub fn reply_to(name: &str) -> String {
    format!("{name}さんへの返信")
}

/// Tooltip of the button that closes the reply bar.
pub const CANCEL_REPLY: &str = "返信をやめる";

/// Tooltip of the button that takes a file out of the composer tray.
pub const REMOVE_ATTACHMENT: &str = "添付をやめる";

/// A send request did not reach the daemon's queue.
pub const SEND_FAILED: &str = "メッセージを送信できませんでした";

/// A pasted image could not be saved for sending.
pub const PASTE_FAILED: &str = "貼り付けた画像を送信用に保存できませんでした";

/// Title of the once-per-chat plaintext question (owner decision 2026-12-03).
pub const CONSENT_TITLE: &str = "暗号化せずに送信しますか？";

/// Body of the plaintext question.
pub const CONSENT_BODY: &str = "このトークでは相手が Letter Sealing（エンドツーエンド暗号化）を使えないため、メッセージは暗号化されずに送信されます。この確認はトークごとに一度だけ表示され、このトークにはこの後も「暗号化されていません」と表示されます。";

/// Plaintext question: send without encryption.
pub const CONSENT_SEND: &str = "暗号化せずに送信";

/// Plaintext question: do not send.
pub const CONSENT_REFUSE: &str = "送信しない";

/// The plaintext answer could not be saved; the question comes again.
pub const CONSENT_FAILED: &str = "回答を保存できませんでした";

/// Outbox row: waiting in the queue.
pub const OUTBOX_QUEUED: &str = "送信待ち";

/// Outbox row: being sent.
pub const OUTBOX_SENDING: &str = "送信中…";

/// Outbox row: waiting for the plaintext answer.
pub const OUTBOX_AWAITING_CONSENT: &str = "暗号化せずに送るかの確認待ち";

/// Outbox row: the send failed (manual resend only).
pub const OUTBOX_FAILED: &str = "送信できませんでした";

/// Why a send failed: plaintext refused for this chat.
pub const SEND_FAILURE_PLAINTEXT: &str = "暗号化できないトークのため送信しませんでした";

/// Why a send failed: rate limited.
pub const SEND_FAILURE_RATE_LIMITED: &str =
    "送信が制限されています。しばらく待ってから再送してください";

/// Why a send failed: no network.
pub const SEND_FAILURE_NETWORK: &str = "ネットワークに接続できませんでした";

/// Why a send failed: the local file could not be read.
pub const SEND_FAILURE_MEDIA: &str = "ファイルを読み込めませんでした";

/// Why a send failed: the server refused it with a code.
pub fn send_rejected(code: i32) -> String {
    format!("サーバーに拒否されました（エラーコード {code}）")
}

/// Outbox row button: send a failed message again.
pub const RESEND: &str = "再送";

/// Outbox row button: drop an unsent message.
pub const DISCARD: &str = "削除";

/// A resend or discard request failed.
pub const OUTBOX_ACTION_FAILED: &str = "操作できませんでした";

/// Message context menu and action bar: react to the message.
pub const REACTION: &str = "リアクション";

/// Action bar: the button that opens the message menu.
pub const MORE: &str = "その他";

/// The names of LINE's predefined reactions, in `PredefinedReaction` order (NICE, LOVE, FUN,
/// AMAZING, SAD, OMG).
pub const REACTION_NAMES: [&str; 6] =
    ["いいね", "ハート", "笑い", "びっくり", "悲しい", "ショック"];

/// A reaction or its removal failed.
pub const REACT_FAILED: &str = "リアクションできませんでした";

/// Message context menu: unsend our message.
pub const UNSEND: &str = "送信取消";

/// Unsend confirmation title.
pub const UNSEND_TITLE: &str = "送信を取り消しますか？";

/// Unsend confirmation text: the message goes for everyone; our copy stays, marked (owner
/// decision 2026-12-08).
pub const UNSEND_DESCRIPTION: &str = "このメッセージはトークの全員の画面から削除されます。この端末では「送信取消」の印を付けて残ります。";

/// The unsend failed for another reason.
pub const UNSEND_FAILED: &str = "送信取消できませんでした";

/// The unsend failed: the message is not ours (`NOT_YOUR_MESSAGE`, 28).
pub const UNSEND_NOT_YOURS: &str = "自分が送信したメッセージ以外は送信取消できません";

/// The unsend failed: the message is gone (`MESSAGE_NOT_FOUND`, 64).
pub const UNSEND_NOT_FOUND: &str = "メッセージが見つからないため送信取消できませんでした";

/// The unsend failed: the unsend window is over (code 71, 24 hours).
pub const UNSEND_TOO_OLD: &str = "送信から24時間を過ぎたメッセージは送信取消できません";
