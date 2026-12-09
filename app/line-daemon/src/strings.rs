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
  no-keyring         鍵リング（Secret Service）がありません
  locked-keyring     鍵リングがロックされています
  kicked             ログイン済み、20 秒後に別の PC でログインされます";

/// `--help` in `--help`.
pub const HELP_HELP: &str = "このヘルプを表示します";

/// `--version` in `--help`.
pub const HELP_VERSION: &str = "バージョンを表示します";

/// An argument the daemon does not know; followed by the argument.
pub const UNKNOWN_ARGUMENT: &str = "不明な引数です:";

/// An option without its value; followed by the option.
pub const MISSING_VALUE: &str = "値が指定されていません:";

/// A value the option does not accept; followed by the value and the option.
pub const INVALID_VALUE: &str = "使用できない値です:";

/// Any other usage error.
pub const INVALID_ARGUMENTS: &str = "引数が正しくありません。";

/// Hint after a usage error.
pub const SEE_HELP: &str = "使い方は line-daemon --help を参照してください。";

/// Another daemon holds the single-instance lock.
pub const ALREADY_RUNNING: &str = "line-daemon はすでに起動しています。";

/// Another process listens on the daemon socket (typically the systemd socket unit).
pub const SOCKET_IN_USE: &str = "デーモンのソケットは別のプロセスが使用しています。\
systemd のソケットユニットが有効な場合は systemctl --user で起動してください。";

/// Started without `--demo` before the LINE engine exists (milestone M1).
pub const NO_ENGINE: &str = "LINE への接続機能はまだ実装されていません。\
現在は --demo（デモバックエンド）のみ使用できます。";

/// Any other start-up or runtime failure; followed by the (English) error chain.
pub const FAILED: &str = "line-daemon を実行できませんでした:";
