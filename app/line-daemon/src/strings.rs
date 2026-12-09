//! User-facing text (Japanese). The daemon prints these on the terminal; logs stay English.

/// `--help` layout: clap fills in the usage, the description and the option list.
pub const HELP_TEMPLATE: &str = "使い方: {usage}\n\n{about}\n\nオプション:\n{options}";

/// Usage line of `--help`.
pub const USAGE: &str = "line-daemon [オプション]";

/// Description in `--help`.
pub const ABOUT: &str = "\
line4linux のバックグラウンドサービスです。通常は systemd のユーザーユニット
(io.github.haruki_nikaidou.Line4Linux.Daemon.socket) から起動されます。";

/// `--demo` in `--help`.
pub const HELP_DEMO: &str = "合成データのデモバックエンドで起動します（LINE には接続しません）";

/// Placeholder of the `--demo-scenario` value in `--help` and usage errors.
pub const SCENARIO_VALUE: &str = "名前";

/// `--demo-scenario` in `--help`. Lists every `DemoScenario` (checked by a test).
pub const HELP_DEMO_SCENARIO: &str = "\
デモの開始状態を選びます（--demo を含みます）:
  logged-in          ログイン済み（既定）
  logged-out         未ログイン、ログインは成功します
  login-timeout      PIN コードの有効期限が切れます
  login-not-allowed  スマートフォンでログインが許可されていません
  login-upgrade      LINE のバージョン設定の更新が必要です
  login-error        ネットワークエラーでログインに失敗します
  login-rejected     サーバーがエラーコード付きでログインを拒否します
  no-keyring         鍵リング（Secret Service）がありません
  locked-keyring     鍵リングがロックされています
  unlock-dismissed   鍵リングがロックされ、最初のロック解除はキャンセルされます
  kicked             ログイン済み、20 秒後に別の PC でログインされます";

/// `--help` in `--help`.
pub const HELP_HELP: &str = "このヘルプを表示します";

/// `--version` in `--help`.
pub const HELP_VERSION: &str = "バージョンを表示します";

/// An argument the daemon does not know; followed by the argument.
pub const UNKNOWN_ARGUMENT: &str = "不明な引数です:";

/// An option without its value; followed by the option.
pub const MISSING_VALUE: &str = "値が指定されていません:";

/// A value the option does not accept.
pub fn invalid_value(value: &str, argument: &str) -> String {
    format!("使用できない値です: {value}（{argument}）")
}

/// Any other usage error.
pub const INVALID_ARGUMENTS: &str = "引数が正しくありません。";

/// Hint after a usage error.
pub const SEE_HELP: &str = "使い方は line-daemon --help を参照してください。";

/// Another daemon holds the single-instance lock.
pub const ALREADY_RUNNING: &str = "line-daemon はすでに起動しています。";

/// Another process listens on the daemon socket (typically the systemd socket unit).
pub const SOCKET_IN_USE: &str = "デーモンのソケットは別のプロセスが使用しています。\
systemd のソケットユニットが有効な場合は systemctl --user で起動してください。";

/// Started without `--demo` before the LINE engine exists (milestone M3).
pub const NO_ENGINE: &str = "LINE への接続機能はまだ実装されていません。\
現在は --demo（デモバックエンド）のみ使用できます。";

/// Any other start-up or runtime failure; followed by the (English) error chain.
pub const FAILED: &str = "line-daemon を実行できませんでした:";

/// `app_name` of desktop notifications, and their summary when they show nothing else.
pub const NOTIFICATION_APP_NAME: &str = "line4linux";

/// Label of the `default` action (a click on the notification): open the chat.
pub const ACTION_OPEN: &str = "開く";

/// Notification action that sends a read receipt (owner decision D2).
pub const ACTION_MARK_READ: &str = "既読にする";

/// Notification action that opens the inline reply field.
pub const ACTION_REPLY: &str = "返信";

/// Placeholder of the inline reply field.
pub const REPLY_PLACEHOLDER: &str = "返信…";

/// Notification body when it shows no message text.
pub const NEW_MESSAGE: &str = "新着メッセージがあります";

/// Notification body of a message that could not be decrypted.
pub const UNDECRYPTABLE: &str = "このメッセージは表示できません";

/// Notification body of a system message without text.
pub const SYSTEM_MESSAGE: &str = "システムメッセージ";

/// Notification body of a photo.
pub const SENT_IMAGE: &str = "写真を送信しました";

/// Notification body of a video.
pub const SENT_VIDEO: &str = "動画を送信しました";

/// Notification body of a voice message.
pub const SENT_AUDIO: &str = "ボイスメッセージを送信しました";

/// Notification body of a sticker.
pub const SENT_STICKER: &str = "スタンプを送信しました";

/// Notification body of a file.
pub const SENT_FILE: &str = "ファイルを送信しました";

/// Notification body of a location.
pub const SENT_LOCATION: &str = "位置情報を送信しました";

/// Notification body of a shared contact.
pub const SENT_CONTACT: &str = "連絡先を送信しました";

/// Notification body of a call record.
pub const CALL: &str = "通話";

/// The tray item's name, and its title while nothing is unread.
pub const TRAY_NAME: &str = "line4linux";

/// Tray menu: open the GUI.
pub const TRAY_OPEN: &str = "開く";

/// Tray menu checkmark: notifications are off (`Settings::notifications`).
pub const TRAY_PAUSE_NOTIFICATIONS: &str = "通知を一時停止";

/// Tray menu: quit the daemon and the GUI.
pub const TRAY_QUIT: &str = "終了";

/// `Name` of the XDG autostart entry (session managers list it among the startup programs).
pub const AUTOSTART_NAME: &str = "line4linux";

/// `Comment` of the XDG autostart entry.
pub const AUTOSTART_COMMENT: &str = "line4linux のバックグラウンドサービスをログイン時に起動します";

/// The unread total in the tray's tooltip.
pub fn unread(count: u64) -> String {
    if count == 0 {
        "未読メッセージはありません".to_owned()
    } else {
        format!("未読 {count}件")
    }
}

/// The tray item's title, with the unread total when there is one.
pub fn tray_title(unread: u64) -> String {
    if unread == 0 {
        TRAY_NAME.to_owned()
    } else {
        format!("{TRAY_NAME}（未読 {unread}件）")
    }
}
