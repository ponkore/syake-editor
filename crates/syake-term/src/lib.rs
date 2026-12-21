//! ターミナルアダプタ（docs/concept-r4.md §5-5）。`spikes/term-adapter/` から移した。
//!
//! 各端末の CLI（`wezterm cli`、`tmux`、`rex`）を外部コマンドとして呼び、ペインの一覧、
//! テキストの送信、フォーカスの移動などを同じインターフェース（[`TermAdapter`]）で扱う。
//! ライブラリは使わないので、端末のライセンスの影響を受けない。
//!
//! - [`adapter`] … 共通のインターフェースと機能フラグ
//! - [`cli`] … 外部コマンドの呼び出し（テキストは標準入力で渡す）
//! - [`detect`] … 環境変数から、どの端末の中にいるかを判定する
//! - [`send`] … 送り先ごとの送り方（貼り付け、待つ、Enter）
//! - `wezterm` / `tmux` / `rex` … 各端末の実装
//!
//! バックエンドは端末を持たないので、端末の環境変数はクライアントから受け取ったもの（[`Env`]）を使う。
//! 呼び出しは同期（1 回 10〜42 ms）。バックエンドは編集スレッドとは別のスレッドで呼ぶ。

pub mod adapter;
pub mod cli;
pub mod detect;
mod rex;
pub mod send;
mod tmux;
mod wezterm;

use std::collections::BTreeMap;

pub use adapter::{Caps, Delivery, Dir, Lines, PaneInfo, SplitReq, TermAdapter};
pub use cli::{CliError, Result, sh_quote};
pub use detect::{Candidate, Kind};

/// 端末の環境変数（クライアントのもの。`syake_protocol::msg::TERM_ENV_VARS` のうち、設定されているもの）
pub type Env = BTreeMap<String, String>;
