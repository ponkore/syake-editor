//! 端末に画像を出す（Markdown のプレビューの画像と mermaid の図。docs/concept-r4.md §5-9 の「画像と mermaid の図」）。
//!
//! - 出し方は、端末の環境変数で決める（問い合わせはしない。Windows では、セルの画素だけを尋ねる。[`ask_cell`]）。kitty graphics の Unicode の置き場の文字が使えるのは、
//!   Rex（`TERM_PROGRAM=rex`）と kitty。tmux の中では、tmux に外の端末（`client_termtype`）と
//!   `allow-passthrough` を尋ね、外が Rex か kitty で、パススルーが有効なときだけ使う
//! - 置き場の文字が使えず、kitty graphics で画像をその場に置けるのは WezTerm（tmux の外だけ。tmux は置いた画像を
//!   知らないので、書き直しで崩れる）
//! - 画像はバックエンドから受け取り（[`S2C::ImageData`]）、kitty graphics の `a=T,U=1` で端末に送る。
//!   置く場所は、バックエンドが描画の行に入れる置き場の文字（[`syake_protocol::image`]）が決める
//! - その場に置くとき（`direct`）は送るだけ（`a=t`）にし、描画の [`style::IMAGE_DIRECT`] の所に、
//!   画像のその行の帯（`x,y,w,h`）を 1 行に置いてから空白を書く。置き方の ID（`p=`）は画面の行ごと。
//!   WezTerm は、置き方の ID の付いた画像を、上に文字を書いても消さない（kitty の決まり）ので、行を書き直す前に、
//!   その行に置いたものを消す（`a=d,d=i,i=,p=`）
//! - 終わるときに、送った画像を端末から消す

use std::collections::{BTreeSet, HashMap};
use std::io::Write;
use std::process::Command;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use crossterm::event::{self, Event, KeyCode, KeyEventKind};
use syake_protocol::image::{decode_cells, kitty_command};
use syake_protocol::msg::ImageCaps;
#[cfg(doc)]
use syake_protocol::msg::{S2C, style};

/// 端末が答えたセルの画素（[`ask_cell`]）
static ASKED: OnceLock<(u16, u16)> = OnceLock::new();
/// 答えを待つ上限
const ASK_WAIT: Duration = Duration::from_millis(500);

/// セルの画素を端末に尋ねる（`CSI 16 t`）。Windows では、コンソールの API で画素が分からないため。答えが打ったキーに
/// 混ざらないように、キーを読むスレッドを動かす前に呼ぶ。答えると分かっている端末（画像を出せるもの）にだけ尋ねる
pub(crate) fn ask_cell() -> std::io::Result<()> {
    let caps = detect();
    if !(caps.placeholder || caps.direct) || caps.cell != (0, 0) {
        return Ok(());
    }
    let mut out = std::io::stdout();
    out.write_all(b"\x1b[16t")?;
    out.flush()?;
    let (end, mut got) = (Instant::now() + ASK_WAIT, String::new());
    while event::poll(end.saturating_duration_since(Instant::now()))? {
        // 答えは、文字のキーとして 1 つずつ届く
        if let Event::Key(k) = event::read()?
            && k.kind != KeyEventKind::Release
            && let KeyCode::Char(c) = k.code
        {
            got.push(c);
            if let Some(cell) = parse_cell(&got) {
                let _ = ASKED.set(cell);
                break;
            }
        }
    }
    Ok(())
}

/// `CSI 16 t` の答え（`[6;高さ;幅t`）で終わっていれば、セルの幅と高さ
fn parse_cell(s: &str) -> Option<(u16, u16)> {
    let body = s.strip_suffix('t')?;
    let mut f = body[body.rfind("[6;")? + 3..].split(';');
    let (h, w) = (f.next()?.parse().ok()?, f.next()?.parse().ok()?);
    (f.next().is_none() && w > 0 && h > 0).then_some((w, h))
}

/// 端末の画像の出し方を調べる
pub(crate) fn detect() -> ImageCaps {
    let var = |k: &str| std::env::var(k).ok().filter(|s| !s.is_empty());
    let mut cell = (0, 0);
    let tmux = var("TMUX").is_some();
    let direct = !tmux && var("TERM_PROGRAM").is_some_and(|p| supports_direct(&p));
    let placeholder = if tmux {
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
    if cell == (0, 0)
        && let Some(c) = ASKED.get()
    {
        cell = *c;
    }
    ImageCaps { placeholder, direct, cell }
}

/// 端末の名前から、kitty graphics で画像をその場に置けるか（置き場の文字が使えないもの）
fn supports_direct(name: &str) -> bool {
    name.trim().to_ascii_lowercase().starts_with("wezterm")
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
    /// その場に置く画像の、（画素の幅、高さ、桁、行）
    direct: HashMap<u8, (u32, u32, u16, u16)>,
    /// 画面の行 → その行に置いた（画像の ID、置き方の ID）
    placed: HashMap<u16, Vec<(u8, u32)>>,
    tmux: bool,
}

impl Images {
    pub(crate) fn new() -> Self {
        Self { tmux: std::env::var_os("TMUX").is_some_and(|v| !v.is_empty()), ..Self::default() }
    }

    /// 画像を送る列（置き場の文字で置くなら `a=T,U=1`、その場に置くなら送るだけ。`q=2` で端末の返事を止める）
    pub(crate) fn data(&mut self, id: u8, png: &[u8], cols: u16, rows: u16, direct: bool) -> String {
        self.sent.insert(id);
        if direct {
            if let Some((w, h)) = png_size(png) {
                self.direct.insert(id, (w, h, cols, rows));
            }
            kitty_command(&format!("a=t,f=100,i={id},q=2"), &base64(png), self.tmux)
        } else {
            self.direct.remove(&id);
            kitty_command(&format!("a=T,U=1,f=100,i={id},c={cols},r={rows},q=2"), &base64(png), self.tmux)
        }
    }

    /// その場に置く所（画面の `y` 行目。`cells` は置き場の文字の並び）に書く列。画像のその行の帯を置き
    /// （カーソルは動かさない）、空白を書く。画像が分からなければ空白だけ
    pub(crate) fn place(&mut self, id: u8, cells: &str, y: u16) -> String {
        let Some((row, col0, n)) = decode_cells(cells) else { return String::new() };
        let spaces = " ".repeat(n);
        let Some(&(w, h, cols, rows)) = self.direct.get(&id) else { return spaces };
        let (cols, rows) = (u32::from(cols.max(1)), u32::from(rows.max(1)));
        let (row, col0, n32) = (row as u32, col0 as u32, n as u32);
        if row >= rows || col0 >= cols || n == 0 {
            return spaces;
        }
        // 帯（バックエンドは 1 行と 1 桁の画素を整数にしてある）
        let c = n32.min(cols - col0);
        let (x0, x1) = (col0 * w / cols, (col0 + c) * w / cols);
        let (y0, y1) = (row * h / rows, (row + 1) * h / rows);
        // 同じ行に同じ画像を分けて置くとき（小窓や文字で途切れた所）は、置き方の ID も分ける
        let on_row = self.placed.entry(y).or_default();
        let nth = on_row.iter().filter(|e| e.0 == id).count() as u32;
        let p = u32::from(y) + 1 + (nth << 16);
        on_row.push((id, p));
        let mut s = kitty_command(
            &format!("a=p,i={id},p={p},x={x0},y={y0},w={},h={},c={c},r=1,C=1,q=2", x1 - x0, y1 - y0),
            "",
            self.tmux,
        );
        s.push_str(&spaces);
        s
    }

    /// 画面の `y` 行目に置いたものを消す列（行を書き直す前）
    pub(crate) fn clear_row(&mut self, y: u16) -> String {
        let Some(v) = self.placed.remove(&y) else { return String::new() };
        v.into_iter().map(|(id, p)| kitty_command(&format!("a=d,d=i,i={id},p={p},q=2"), "", self.tmux)).collect()
    }

    /// 画面に置いたものをすべて消す列（画面をすべて書き直す前）
    pub(crate) fn clear_rows(&mut self) -> String {
        let ys: Vec<u16> = self.placed.keys().copied().collect();
        ys.into_iter().map(|y| self.clear_row(y)).collect()
    }

    /// 画像を消す列
    pub(crate) fn delete(&mut self, id: u8) -> String {
        self.sent.remove(&id);
        self.direct.remove(&id);
        for v in self.placed.values_mut() {
            v.retain(|e| e.0 != id);
        }
        kitty_command(&format!("a=d,d=I,i={id},q=2"), "", self.tmux)
    }

    /// 送った画像をすべて消す列（終わるとき）
    pub(crate) fn delete_all(&mut self) -> String {
        let ids: Vec<u8> = self.sent.iter().copied().collect();
        ids.into_iter().map(|id| self.delete(id)).collect()
    }
}

/// PNG の画素の幅と高さ（IHDR）
fn png_size(png: &[u8]) -> Option<(u32, u32)> {
    (png.len() >= 24 && png.starts_with(b"\x89PNG\r\n\x1a\n")).then_some(())?;
    let be = |b: &[u8]| u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
    Some((be(&png[16..20]), be(&png[20..24])))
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
        assert!(supports_direct("WezTerm"));
        assert!(!supports_direct("rex"));
    }

    #[test]
    fn セルの画素の答えを読む() {
        assert_eq!(parse_cell("[6;34;16t"), Some((16, 34)));
        assert_eq!(parse_cell("x\u{1b}[6;20;9t"), Some((9, 20)), "先に打ったキーがあっても");
        for s in ["", "t", "[6;34;16", "[4;384;640t", "[6;34t", "[6;0;0t", "[6;1;2;3t"] {
            assert_eq!(parse_cell(s), None, "{s}");
        }
    }

    #[test]
    fn その場に置く画像は行の帯を置く() {
        let mut im = Images::default();
        // 80×64 画素、10 桁 × 4 行の画像（1 桁 8 画素、1 行 16 画素）
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        png.extend(80u32.to_be_bytes());
        png.extend(64u32.to_be_bytes());
        assert_eq!(im.data(3, &png, 10, 4, true).split(';').next(), Some("\x1b_Ga=t,f=100,i=3,q=2,m=0"));
        let cells = syake_protocol::image::placeholder_cells(2, 4, 6);
        assert_eq!(im.place(3, &cells, 9), "\x1b_Ga=p,i=3,p=10,x=32,y=32,w=48,h=16,c=6,r=1,C=1,q=2,m=0;\x1b\\      ");
        // 同じ行にもう 1 つ置けば、別の置き方の ID にする
        assert!(im.place(3, &cells, 9).contains(",p=65546,"));
        assert_eq!(im.clear_row(9).matches("a=d,d=i").count(), 2);
        im.place(3, &cells, 9);
        // 行を書き直す前に、置いたものを消す
        assert_eq!(im.clear_row(9), "\x1b_Ga=d,d=i,i=3,p=10,q=2,m=0;\x1b\\");
        assert_eq!(im.clear_row(9), "");
        im.place(3, &cells, 9);
        im.place(3, &cells, 11);
        assert_eq!(im.clear_rows().matches("a=d,d=i").count(), 2);
        // 知らない画像は空白だけ
        assert_eq!(im.place(4, &cells, 9), "      ");
        im.delete_all();
        assert_eq!(im.place(3, &cells, 9), "      ");
    }

    #[test]
    fn 画像を送って消す() {
        let mut im = Images::default();
        assert_eq!(im.data(7, b"abc", 4, 2, false), "\x1b_Ga=T,U=1,f=100,i=7,c=4,r=2,q=2,m=0;YWJj\x1b\\");
        assert_eq!(im.delete_all(), "\x1b_Ga=d,d=I,i=7,q=2,m=0;\x1b\\");
        assert_eq!(im.delete_all(), "");
        assert_eq!(base64(b"fo"), "Zm8=");
    }
}
