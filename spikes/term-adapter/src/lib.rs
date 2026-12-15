//! ターミナルアダプタのスパイク（構想書 §5-5、§9 の 4）。
//!
//! - `adapter`: アダプタの共通インターフェースと機能フラグ
//! - `cli`: 外部コマンド（wezterm cli / tmux / rex）の呼び出しと所要時間の記録
//! - `wezterm` / `tmux` / `rex`: 各端末の実装
//! - `detect`: 環境変数から、どの端末の中にいるかを判定する
//! - `send`: 送り先ごとの送り方（ブラケットペースト、1 行ずつ、終端など）

pub mod adapter;
pub mod cli;
pub mod detect;
pub mod rex;
pub mod send;
pub mod tmux;
pub mod wezterm;

/// 制御文字を見える形にする（結果の表示用）。
pub fn escape(bytes: &[u8], max: usize) -> String {
    let s = String::from_utf8_lossy(bytes);
    let mut out = String::new();
    for (n, c) in s.chars().enumerate() {
        if n >= max {
            out.push_str("…");
            break;
        }
        match c {
            '\x1b' => out.push_str("\\e"),
            '\r' => out.push_str("\\r"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || c == '\x7f' => out.push_str(&format!("\\x{:02x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}
