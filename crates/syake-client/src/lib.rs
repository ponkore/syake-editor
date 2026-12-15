//! 薄いクライアント（docs/concept-r4.md §4-2、§4-3-1）。
//!
//! 入力を送り、バックエンドが作った画面の差分を端末に書くだけにする。拡張言語、LSP、
//! バッファ層を載せない（**syake-buffer と syake-backend に依存しない**。`tests/deps.rs` で確かめる）。
//!
//! Phase 1 で `spikes/client-backend/` から移すもの: 接続（無ければバックエンドを起動）、
//! 版の確認、端末の情報の送信、描画、運用のコマンド（`list` / `kill` / `kill-all`）。

use std::io;
use std::path::PathBuf;

/// クライアントの起動の指定。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Options {
    /// 開くファイル。無ければカレントディレクトリのプロジェクトにつなぐ（§4-2）
    pub files: Vec<PathBuf>,
    /// `$EDITOR` として、編集が終わるまで待つ（§5-3）
    pub wait: bool,
}

fn not_yet(what: &str) -> io::Error {
    io::Error::other(format!("{what}はまだ実装していません"))
}

/// クライアントを動かす（`syake [ファイル...]`）。
pub fn run(opts: Options) -> io::Result<()> {
    let _ = opts;
    Err(not_yet("クライアント"))
}

/// 動いているバックエンドの一覧（`syake list`）。
pub fn list() -> io::Result<()> {
    Err(not_yet("list "))
}

/// このプロジェクトのバックエンド、または全部を止める（`syake kill` / `syake kill-all`）。
pub fn kill(all: bool) -> io::Result<()> {
    Err(not_yet(if all { "kill-all " } else { "kill " }))
}

/// 標準入出力の MCP サーバー（`syake mcp`。§5-4。Phase 3）。
pub fn mcp() -> io::Result<()> {
    Err(not_yet("mcp "))
}
