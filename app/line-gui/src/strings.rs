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

/// Sender label of our own messages.
pub const ME: &str = "自分";

/// Sender label when the contact is not known yet.
pub const UNKNOWN_SENDER: &str = "不明なユーザー";

/// Body of a message its sender unsent (the local copy is kept, marked like this).
pub const UNSENT: &str = "送信取消";

/// Body of a text message that could not be decrypted.
pub const UNDECRYPTABLE: &str = "メッセージを復号できませんでした";

/// Header badge of a chat protected by Letter Sealing.
pub const ENCRYPTED: &str = "暗号化されています";

/// Banner while the daemon connection is down and the IPC thread retries.
pub const RECONNECTING: &str = "再接続中…";

/// Banner when the daemon speaks another IPC protocol version (gpui-ce.md §8.3).
pub const VERSION_MISMATCH: &str = "デーモンのバージョンが一致しません";

/// Detail under [`VERSION_MISMATCH`].
pub const VERSION_MISMATCH_HINT: &str =
    "line4linux のデーモンと GUI を同じバージョンに揃えてから再起動してください。";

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

/// A colour or `mode` that is not a TOML string.
pub fn theme_not_a_string(line: usize, key: &str) -> String {
    format!("theme.toml {line}行目: {key} は文字列で指定してください")
}

/// `light` or `dark` that is not a table.
pub fn theme_not_a_table(line: usize, key: &str) -> String {
    format!("theme.toml {line}行目: [{key}] はテーブルで指定してください")
}

/// A `mode` other than system, light or dark.
pub fn theme_invalid_mode(line: usize) -> String {
    format!("theme.toml {line}行目: mode は \"system\"、\"light\"、\"dark\" のいずれかです")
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

/// Morning half of a 12-hour time label.
pub const AM: &str = "午前";

/// Afternoon half of a 12-hour time label.
pub const PM: &str = "午後";

/// Time label for yesterday.
pub const YESTERDAY: &str = "昨日";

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
