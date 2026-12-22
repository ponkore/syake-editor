//! 端末に画像を出す（Markdown のプレビューの画像と mermaid の図。docs/concept-r4.md §5-9 の「画像と mermaid の図」）。
//!
//! - 出し方は、端末の環境変数で決める（問い合わせはしない）。kitty graphics の Unicode の置き場の文字が使えるのは、
//!   Rex（`TERM_PROGRAM=rex`）と kitty。tmux の中では、tmux に外の端末（`client_termtype`）と
//!   `allow-passthrough` を尋ね、外が Rex か kitty で、パススルーが有効なときだけ使う
//! - 画像はバックエンドから受け取り（[`S2C::ImageData`]）、kitty graphics の `a=T,U=1` で端末に送る。
//!   置く場所は、バックエンドが描画の行に入れる置き場の文字（[`syake_protocol::image`]）が決める
//! - 終わるときに、送った画像を端末から消す

use std::collections::BTreeSet;
use std::process::Command;

use syake_protocol::image::kitty_command;
use syake_protocol::msg::ImageCaps;

/// 端末の画像の出し方を調べる
pub(crate) fn detect() -> ImageCaps {
    let var = |k: &str| std::env::var(k).ok().filter(|s| !s.is_empty());
    let mut cell = (0, 0);
    let placeholder = if var("TMUX").is_some() {
        // 外の端末（XTVERSION の答え）、パススルー、セルの画素を tmux に尋ねる
        match tmux_info() {
            Some((termtype, pass, w, h)) => {
                cell = (w, h);
                supports_placeholder(&termtype) && (pass == "on" || pass == "all")
            }
            None => false,
        }
    } else {
        let program = var("TERM_PROGRAM").unwrap_or_default();
        supports_placeholder(&program)
            || var("TERM").is_some_and(|t| t == "xterm-kitty")
            || var("KITTY_WINDOW_ID").is_some()
    };
    if cell == (0, 0)
        && let Ok(ws) = crossterm::terminal::window_size()
        && ws.columns > 0
        && ws.rows > 0
        && ws.width > 0
    {
        cell = (ws.width / ws.columns, ws.height / ws.rows);
    }
    ImageCaps { placeholder, cell }
}

/// 端末の名前（`TERM_PROGRAM` か XTVERSION の答え）から、置き場の文字が使えるか
fn supports_placeholder(name: &str) -> bool {
    let n = name.trim().to_ascii_lowercase();
    n == "rex" || n.starts_with("rex ") || n == "kitty" || n.starts_with("kitty ") || n.starts_with("kitty(")
}

/// tmux の外の端末、allow-passthrough、セルの画素の幅と高さ
fn tmux_info() -> Option<(String, String, u16, u16)> {
    let out = Command::new("tmux")
        .args([
            "display-message",
            "-p",
            "#{client_termtype}\t#{allow-passthrough}\t#{client_cell_width}\t#{client_cell_height}",
        ])
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    let s = String::from_utf8_lossy(&out.stdout);
    let mut f = s.trim_end().split('\t');
    let termtype = f.next()?.to_string();
    let pass = f.next().unwrap_or("").to_string();
    let w = f.next().and_then(|x| x.parse().ok()).unwrap_or(0);
    let h = f.next().and_then(|x| x.parse().ok()).unwrap_or(0);
    Some((termtype, pass, w, h))
}

/// 端末に送った画像
#[derive(Default)]
pub(crate) struct Images {
    sent: BTreeSet<u8>,
    tmux: bool,
}

impl Images {
    pub(crate) fn new() -> Self {
        Self { sent: BTreeSet::new(), tmux: std::env::var_os("TMUX").is_some_and(|v| !v.is_empty()) }
    }

    /// 画像を送る列（置き場の文字で置く。`q=2` で端末の返事を止める）
    pub(crate) fn data(&mut self, id: u8, png: &[u8], cols: u16, rows: u16) -> String {
        self.sent.insert(id);
        kitty_command(&format!("a=T,U=1,f=100,i={id},c={cols},r={rows},q=2"), &base64(png), self.tmux)
    }

    /// 画像を消す列
    pub(crate) fn delete(&mut self, id: u8) -> String {
        self.sent.remove(&id);
        kitty_command(&format!("a=d,d=I,i={id},q=2"), "", self.tmux)
    }

    /// 送った画像をすべて消す列（終わるとき）
    pub(crate) fn delete_all(&mut self) -> String {
        let ids: Vec<u8> = self.sent.iter().copied().collect();
        ids.into_iter().map(|id| self.delete(id)).collect()
    }
}

/// base64（RFC 4648。改行なし）
pub(crate) fn base64(b: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(b.len().div_ceil(3) * 4);
    for c in b.chunks(3) {
        let n =
            (u32::from(c[0]) << 16) | (u32::from(*c.get(1).unwrap_or(&0)) << 8) | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= c.len() {
                s.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                s.push('=');
            }
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 置き場の文字が使える端末() {
        assert!(supports_placeholder("rex"));
        assert!(supports_placeholder("rex 1.0.1"));
        assert!(supports_placeholder("kitty(0.40.0)"));
        assert!(!supports_placeholder("WezTerm"));
        assert!(!supports_placeholder("WezTerm 20260917-114457-b09b56c2"));
        assert!(!supports_placeholder(""));
    }

    #[test]
    fn 画像を送って消す() {
        let mut im = Images { sent: BTreeSet::new(), tmux: false };
        assert_eq!(im.data(7, b"abc", 4, 2), "\x1b_Ga=T,U=1,f=100,i=7,c=4,r=2,q=2,m=0;YWJj\x1b\\");
        assert_eq!(im.delete_all(), "\x1b_Ga=d,d=I,i=7,q=2,m=0;\x1b\\");
        assert_eq!(im.delete_all(), "");
        assert_eq!(base64(b"fo"), "Zm8=");
    }
}
