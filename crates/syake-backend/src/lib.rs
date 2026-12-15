//! プロジェクト単位で常駐するバックエンド（docs/concept-r4.md §4-1〜§4-3-1）。
//!
//! Phase 1 で `spikes/client-backend/` から移すもの:
//! - 接続口での待ち受け、二重起動の防止、本人だけが使える権限（§4-2、§7-2）
//! - 編集スレッド（コマンドを直列に実行する。Phase 3 で Steel を載せる。§4-3）と C-g の中断フラグ
//! - 画面の組み立てと差分の転送（§4-3-1）
//!
//! このクレートはクライアントから使われない（クライアントを軽く保つため）。

use std::io;
use std::path::Path;

/// バックエンドを動かす（`syake backend --project DIR`。クライアントが起動する）。
pub fn run(project: &Path) -> io::Result<()> {
    Err(io::Error::other(format!("バックエンドはまだ実装していません（プロジェクト: {}）", project.display())))
}
