//! User-facing text (Japanese). The daemon prints these on the terminal; logs stay English.

/// `line-daemon --help`.
pub const USAGE: &str = "\
使い方: line-daemon [オプション]

line4linux のバックグラウンドサービスです。通常は systemd のユーザーユニット
(io.github.haruki_nikaidou.Line4Linux.Daemon.socket) から起動されます。

オプション:
  --demo                   合成データのデモバックエンドで起動します（LINE には接続しません）
  --demo-scenario <名前>   デモの開始状態を選びます（--demo を含みます）:
                             logged-in          ログイン済み（既定）
                             logged-out         未ログイン、ログインは成功します
                             login-timeout      PIN コードの有効期限が切れます
                             login-not-allowed  スマートフォンでログインが許可されていません
                             login-upgrade      LINE のバージョン設定の更新が必要です
                             login-error        ネットワークエラーでログインに失敗します
                             no-keyring         鍵リング（Secret Service）がありません
                             locked-keyring     鍵リングがロックされています
                             kicked             ログイン済み、20 秒後に別の PC でログインされます
  -h, --help               このヘルプを表示します
  -V, --version            バージョンを表示します";

/// An argument the daemon does not know; followed by the argument.
pub const UNKNOWN_ARGUMENT: &str = "不明な引数です:";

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
