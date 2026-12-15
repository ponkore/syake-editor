//! アダプタの共通インターフェース（構想書 §5-5）。

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

pub use crate::cli::{CliError, Result};

/// 端末ごとにできることを表す。足りない機能は呼び出し側で代用するか、使えなくする。
#[derive(Debug, Clone, Copy, Default)]
pub struct Caps {
    pub can_split: bool,
    pub can_send_text: bool,
    /// アプリがブラケットペーストのモードを有効にしているかを、
    /// 端末側で見て（またはアダプタが問い合わせて）囲めるか。
    pub can_paste: bool,
    pub can_read_output: bool,
    pub can_focus: bool,
    pub can_list_panes: bool,
}

#[derive(Debug, Clone, Default)]
pub struct PaneInfo {
    pub id: String,
    pub title: Option<String>,
    pub cwd: Option<String>,
    pub is_active: Option<bool>,
    /// (cols, rows)
    pub size: Option<(u32, u32)>,
    /// 端末固有の補足（tmux の現在のコマンドなど）
    pub extra: Option<String>,
}

#[derive(Debug, Clone, Copy)]
pub enum Dir {
    Right,
    Below,
}

pub struct SplitReq<'a> {
    pub from: &'a str,
    pub dir: Dir,
    pub percent: u8,
    pub cwd: Option<&'a Path>,
    pub prog: &'a [String],
    /// false なら、分割した後も元のペインにフォーカスを残す
    pub focus: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delivery {
    /// 貼り付けとして送る。アプリがブラケットペーストを有効にしていれば囲まれる
    Paste,
    /// キー入力としてそのまま送る
    Raw,
}

#[derive(Debug, Clone, Copy)]
pub enum Lines {
    /// 画面に見えている部分
    Screen,
    /// スクロールバックを含め、最後の n 行以上
    Last(u32),
}

pub trait TermAdapter {
    fn name(&self) -> &'static str;
    fn version(&self) -> Option<String>;
    fn caps(&self) -> Caps;
    /// 自分のペイン（環境変数から）
    fn self_pane(&self) -> Option<String>;
    fn list_panes(&self) -> Result<Vec<PaneInfo>>;
    /// 新しいペインの ID を返す
    fn split(&self, req: &SplitReq) -> Result<String>;
    fn send(&self, pane: &str, text: &str, how: Delivery) -> Result<()>;
    fn get_text(&self, pane: &str, lines: Lines) -> Result<String>;
    fn focus(&self, pane: &str) -> Result<()>;
    fn kill(&self, pane: &str) -> Result<()>;
    /// 外部コマンドの所要時間（操作名ごと）
    fn times(&self) -> BTreeMap<String, Vec<Duration>>;
    fn clear_times(&self);
    /// 実装の中で起きた補足（分割でフォーカスが移ったので戻した、など）
    fn take_notes(&self) -> Vec<String>;
}

pub const PASTE_START: &str = "\x1b[200~";
pub const PASTE_END: &str = "\x1b[201~";
