//! 端末の色: 色数に合わせた近い色、カーソルの色（OSC 12）、背景の色の問い合わせ（OSC 11。テーマの "auto"）。

use std::io::{self, Write};
use std::sync::OnceLock;

use crossterm::queue;
use crossterm::style::{Color, Print};
use syake_protocol::msg::{Key, KeyEv, Palette, Rgb, style};

/// 端末で使える色の数
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Depth {
    True,
    Index256,
    Named16,
}

/// 環境変数から決める。16 色だけとみなすのは、それと分かっている端末だけ（知らない端末は 256 色とみなす）
fn depth_of(term: &str, colorterm: &str) -> Depth {
    if matches!(colorterm, "truecolor" | "24bit") {
        return Depth::True;
    }
    let few = matches!(term, "linux" | "ansi" | "cygwin" | "xterm-color" | "xterm-16color" | "cons25" | "eterm-color")
        || term.starts_with("vt1")
        || term.starts_with("vt2")
        || term.ends_with("-16color")
        || term.ends_with("-8color");
    if few && colorterm.is_empty() { Depth::Named16 } else { Depth::Index256 }
}

fn depth() -> Depth {
    static D: OnceLock<Depth> = OnceLock::new();
    let var = |k: &str| std::env::var(k).unwrap_or_default();
    *D.get_or_init(|| depth_of(&var("TERM"), &var("COLORTERM")))
}

/// 端末の 16 色（番号の順）
const NAMED: [Color; 16] = [
    Color::Black,
    Color::DarkRed,
    Color::DarkGreen,
    Color::DarkYellow,
    Color::DarkBlue,
    Color::DarkMagenta,
    Color::DarkCyan,
    Color::Grey,
    Color::DarkGrey,
    Color::Red,
    Color::Green,
    Color::Yellow,
    Color::Blue,
    Color::Magenta,
    Color::Cyan,
    Color::White,
];

/// 16 色の、よくある値（xterm の既定）
const VALUES: [(u8, u8, u8); 16] = [
    (0, 0, 0),
    (205, 0, 0),
    (0, 205, 0),
    (205, 205, 0),
    (0, 0, 238),
    (205, 0, 205),
    (0, 205, 205),
    (229, 229, 229),
    (127, 127, 127),
    (255, 0, 0),
    (0, 255, 0),
    (255, 255, 0),
    (92, 92, 255),
    (255, 0, 255),
    (0, 255, 255),
    (255, 255, 255),
];

/// 色の成分
fn components(c: Rgb) -> (u8, u8, u8) {
    let level = |i: u8| if i == 0 { 0 } else { 55 + 40 * i };
    match c {
        Rgb::Rgb(r, g, b) => (r, g, b),
        Rgb::Index(i) if i < 16 => VALUES[i as usize],
        Rgb::Index(i) if i < 232 => (level((i - 16) / 36), level((i - 16) / 6 % 6), level((i - 16) % 6)),
        Rgb::Index(i) => (8 + 10 * (i - 232), 8 + 10 * (i - 232), 8 + 10 * (i - 232)),
        // テーマの色は、先に決めてある（[`Palette::resolve`]）
        Rgb::Face(_) | Rgb::Fg(_) | Rgb::Bg(_) => (0, 0, 0),
    }
}

/// 16 色のうちの近い色。色合いのあるものは、暗い色でも、その色合いにする（差分や検索の背景が、どれも黒に
/// ならないように）
fn to_named(c: Rgb) -> u8 {
    let (r, g, b) = components(c);
    if let Rgb::Index(i @ 0..16) = c {
        return i;
    }
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let spread = i32::from(max - min);
    if spread < 24 || spread * 10 < i32::from(max) * 3 {
        return match max {
            0..=39 => 0,
            40..=143 => 8,
            144..=235 => 7,
            _ => 15,
        };
    }
    // 成分が、大きいものの方に近ければ、その色を混ぜる
    let on = |v: u8| i32::from(v - min) * 2 > spread;
    let hue = u8::from(on(r)) | u8::from(on(g)) << 1 | u8::from(on(b)) << 2;
    hue + if max >= 224 { 8 } else { 0 }
}

/// 端末に送る色。`flat` は、塗る面の色（文字の背景。16 色の端末では、色合いを捨てて、黒か白にする。暗い青緑の
/// 背景のテーマで、画面が青緑一色にならないように）
fn color_at(c: Rgb, depth: Depth, flat: bool) -> Color {
    match (c, depth) {
        (Rgb::Index(i), _) if i < 16 => NAMED[i as usize],
        (Rgb::Rgb(r, g, b), Depth::True) => Color::Rgb { r, g, b },
        (_, Depth::Named16) if flat => {
            let (r, g, b) = components(c);
            if is_dark((r, g, b)) { NAMED[0] } else { NAMED[15] }
        }
        (_, Depth::Named16) => NAMED[to_named(c) as usize],
        _ => Color::AnsiValue(c.to_index()),
    }
}

/// 設定の色（[`Palette`]）を端末の色にする。0〜15 は端末の 16 色の名前で出す（端末の配色に従う）
pub(crate) fn color(c: Rgb) -> Color {
    color_at(c, depth(), false)
}

/// 画面を塗る色
pub(crate) fn screen_color(c: Rgb) -> Color {
    color_at(c, depth(), true)
}

/// 前景と背景が、同じ色になってしまうか（色の少ない端末で。もとから同じものは除く）
pub(crate) fn clash(fg: Rgb, bg: Rgb) -> Option<Color> {
    (depth() == Depth::Named16).then(|| clash_at(fg, bg)).flatten()
}

fn clash_at(fg: Rgb, bg: Rgb) -> Option<Color> {
    let same = fg != bg && to_named(fg) == to_named(bg);
    same.then(|| if is_dark(components(bg)) { NAMED[15] } else { NAMED[0] })
}

fn is_dark((r, g, b): (u8, u8, u8)) -> bool {
    299 * u32::from(r) + 587 * u32::from(g) + 114 * u32::from(b) < 128_000
}

/// OSC を知らずに、列をそのまま出してしまう端末ではないか（Linux のコンソールなど）
pub(crate) fn knows_osc() -> bool {
    static OK: OnceLock<bool> = OnceLock::new();
    *OK.get_or_init(|| !std::env::var("TERM").is_ok_and(|t| t == "linux" || t == "dumb"))
}

/// カーソルの色（テーマの `cursor`）
#[derive(Default)]
pub(crate) struct CursorColor(Option<Rgb>);

impl CursorColor {
    /// テーマの色に合わせる
    pub fn set(&mut self, out: &mut impl Write, pal: &Palette) -> io::Result<()> {
        let c = pal.style(style::POINT).fg;
        if c == self.0 || !knows_osc() {
            return Ok(());
        }
        self.0 = c;
        match c {
            Some(c) => {
                let (r, g, b) = components(c);
                queue!(out, Print(format!("\x1b]12;#{r:02x}{g:02x}{b:02x}\x07")))
            }
            None => queue!(out, Print(RESET)),
        }
    }

    /// 端末の色に戻す（終わるときと、端末をファイラーに明け渡す前）
    pub fn reset(&mut self, out: &mut impl Write) -> io::Result<()> {
        if self.0.take().is_some() {
            queue!(out, Print(RESET))?;
        }
        Ok(())
    }
}

/// カーソルの色を、端末の設定に戻す列
const RESET: &str = "\x1b]112\x07";

/// 端末の背景の色を尋ねる列。どの端末も答える DA1 を続けて送り、その答えが来たら、OSC 11 の答えは無いとみなす
const ASK: &str = "\x1b]11;?\x1b\\\x1b[c";

/// 答えを待つ上限
const ASK_WAIT: std::time::Duration = std::time::Duration::from_millis(1000);

/// 端末の背景の色と、待っている間に打たれたキー。キーを読むスレッドを止めてから呼ぶ
pub(crate) fn ask_background() -> (Option<(u8, u8, u8)>, Vec<KeyEv>) {
    static SILENT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    use std::sync::atomic::Ordering::Relaxed;
    let fallback = || std::env::var("COLORFGBG").ok().and_then(|s| colorfgbg(&s));
    // 前に答えなかった端末には、尋ね直さない
    if !knows_osc() || SILENT.load(Relaxed) {
        return (fallback(), Vec::new());
    }
    let (got, rest) = split_answer(&read_answer().unwrap_or_default());
    SILENT.store(got.is_none(), Relaxed);
    (got.or_else(fallback), keys(&rest))
}

/// 環境変数 `COLORFGBG`（`15;0` など。終わりが背景の番号）
fn colorfgbg(s: &str) -> Option<(u8, u8, u8)> {
    let i: usize = s.rsplit(';').next()?.trim().parse().ok()?;
    VALUES.get(i).copied()
}

/// DA1 の答え（`CSI ? … c`）の範囲
fn da1(s: &[u8]) -> Option<std::ops::Range<usize>> {
    let from = s.windows(3).position(|w| w == b"\x1b[?")?;
    let n = s[from + 3..].iter().position(|b| !(b.is_ascii_digit() || *b == b';'))?;
    (s[from + 3 + n] == b'c').then_some(from..from + 4 + n)
}

/// 答えから、背景の色と、残り（打たれたキー）を取り出す
fn split_answer(s: &[u8]) -> (Option<(u8, u8, u8)>, Vec<u8>) {
    let mut rest = s.to_vec();
    if let Some(r) = da1(&rest) {
        rest.drain(r);
    }
    let Some(from) = rest.windows(5).position(|w| w == b"\x1b]11;") else { return (None, rest) };
    let body = &rest[from + 5..];
    let Some(n) = body.iter().position(|b| matches!(b, 0x07 | 0x1b)) else { return (None, rest) };
    let end = from + 5 + n + if body[n] == 0x1b { 2 } else { 1 };
    let color = std::str::from_utf8(&body[..n]).ok().and_then(parse_color);
    rest.drain(from..end.min(rest.len()));
    (color, rest)
}

/// `rgb:1e1e/1e1e/1e1e`（桁の数は端末による）か `#1e1e1e`
fn parse_color(s: &str) -> Option<(u8, u8, u8)> {
    if let Some(Rgb::Rgb(r, g, b)) = Rgb::parse(s) {
        return Some((r, g, b));
    }
    let mut it = s.strip_prefix("rgb:").or_else(|| s.strip_prefix("rgba:"))?.split('/').map(|h| {
        let max = 16u32.checked_pow(h.len() as u32).filter(|_| (1..=4).contains(&h.len()))? - 1;
        Some((u32::from_str_radix(h, 16).ok()? * 255 / max) as u8)
    });
    Some((it.next()??, it.next()??, it.next()??))
}

/// 待っている間に打たれたバイトを、キーにする（文字と Ctrl の付いたキーだけ。矢印などの列は捨てる）
fn keys(s: &[u8]) -> Vec<KeyEv> {
    let text = String::from_utf8_lossy(s);
    let mut out = Vec::new();
    let mut it = text.chars().peekable();
    while let Some(c) = it.next() {
        let plain = |key| KeyEv { key, ctrl: false, alt: false };
        out.push(match c {
            '\x1b' if it.next_if(|c| matches!(c, '[' | 'O')).is_some() => {
                while it.next().is_some_and(|c| !('@'..='~').contains(&c)) {}
                continue;
            }
            '\x1b' => match it.next() {
                Some(c) => KeyEv { key: Key::Char(c), ctrl: false, alt: true },
                None => plain(Key::Esc),
            },
            '\r' => plain(Key::Enter),
            '\t' => plain(Key::Tab),
            '\x7f' => plain(Key::Backspace),
            '\0' => KeyEv { key: Key::Char(' '), ctrl: true, alt: false },
            c if c < ' ' => KeyEv { key: Key::Char((c as u8 | 0x60) as char), ctrl: true, alt: false },
            c => plain(Key::Char(c)),
        });
    }
    out
}

#[cfg(unix)]
fn read_answer() -> io::Result<Vec<u8>> {
    use std::io::Read;
    use std::os::fd::AsRawFd;
    let mut tty = std::fs::File::options().read(true).write(true).open("/dev/tty")?;
    tty.write_all(ASK.as_bytes())?;
    let end = std::time::Instant::now() + ASK_WAIT;
    let mut got = Vec::new();
    while da1(&got).is_none() {
        let left = end.saturating_duration_since(std::time::Instant::now()).as_millis() as i32;
        let mut p = libc::pollfd { fd: tty.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: 開いているファイルの、1 つの pollfd を渡している
        if left == 0 || unsafe { libc::poll(&mut p, 1, left) } <= 0 {
            break;
        }
        let mut b = [0u8; 256];
        match tty.read(&mut b)? {
            0 => break,
            n => got.extend_from_slice(&b[..n]),
        }
    }
    Ok(got)
}

/// Windows では、答えが文字のキーとして 1 つずつ届く。先頭の ESC はキーの番号が無く、crossterm はそれを捨てるので、
/// コンソールの記録を直接読む
#[cfg(windows)]
fn read_answer() -> io::Result<Vec<u8>> {
    use windows::Win32::Foundation::WAIT_OBJECT_0;
    use windows::Win32::System::Console::{
        GetStdHandle, INPUT_RECORD, KEY_EVENT, LEFT_ALT_PRESSED, LEFT_CTRL_PRESSED, RIGHT_ALT_PRESSED,
        RIGHT_CTRL_PRESSED, ReadConsoleInputW, STD_INPUT_HANDLE, WINDOW_BUFFER_SIZE_EVENT, WriteConsoleInputW,
    };
    use windows::Win32::System::Threading::WaitForSingleObject;
    let mut out = io::stdout();
    out.write_all(ASK.as_bytes())?;
    out.flush()?;
    // SAFETY: 引数は定数だけ
    let input = unsafe { GetStdHandle(STD_INPUT_HANDLE) }?;
    let end = std::time::Instant::now() + ASK_WAIT;
    let mut got: Vec<u16> = Vec::new();
    let mut resized = Vec::new();
    while da1(String::from_utf16_lossy(&got).as_bytes()).is_none() {
        let left = end.saturating_duration_since(std::time::Instant::now()).as_millis() as u32;
        // SAFETY: 標準入力のハンドルは、プロセスの終わりまで有効
        if left == 0 || unsafe { WaitForSingleObject(input, left) } != WAIT_OBJECT_0 {
            break;
        }
        let mut b = [INPUT_RECORD::default(); 64];
        let mut n = 0;
        // SAFETY: 書き込まれる先は、長さを知らせた配列
        unsafe { ReadConsoleInputW(input, &mut b, &mut n) }?;
        for r in &b[..n as usize] {
            if u32::from(r.EventType) == WINDOW_BUFFER_SIZE_EVENT {
                resized.push(*r);
            }
            if u32::from(r.EventType) != KEY_EVENT {
                continue;
            }
            // SAFETY: 種類が KEY_EVENT なので KeyEvent が、文字はどの値も u16 として読める
            let (k, c) = unsafe { (r.Event.KeyEvent, r.Event.KeyEvent.uChar.UnicodeChar) };
            // 文字の無いもの（修飾キーや矢印）は捨てる
            if !k.bKeyDown.as_bool() || c == 0 {
                continue;
            }
            let on = |bits: u32| k.dwControlKeyState & bits != 0;
            // AltGr（Ctrl も付く）で打った文字は、そのままの文字
            if on(LEFT_ALT_PRESSED | RIGHT_ALT_PRESSED) && !on(LEFT_CTRL_PRESSED | RIGHT_CTRL_PRESSED) {
                got.push(0x1b);
            }
            got.push(c);
        }
    }
    // 大きさの変化は、キーを読むスレッドに渡す
    if !resized.is_empty() {
        let mut n = 0;
        // SAFETY: 読んだ記録をそのまま戻す
        unsafe { WriteConsoleInputW(input, &resized, &mut n) }?;
    }
    Ok(String::from_utf16_lossy(&got).into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 色の数を環境変数から決める() {
        assert_eq!(depth_of("xterm-256color", "truecolor"), Depth::True);
        assert_eq!(depth_of("xterm-256color", ""), Depth::Index256);
        assert_eq!(depth_of("xterm", ""), Depth::Index256, "docker などの xterm は、ほとんどが 256 色");
        assert_eq!(depth_of("linux", ""), Depth::Named16);
        assert_eq!(depth_of("screen-16color", ""), Depth::Named16);
    }

    #[test]
    fn 十六色の近い色を選ぶ() {
        let f = |s: &str| to_named(Rgb::parse(s).unwrap());
        // 暗い緑と赤の背景（差分）は、緑と赤に
        assert_eq!((f("#1d3b24"), f("#4a1f24"), f("#264f78")), (2, 1, 4));
        assert_eq!((f("#cb4b16"), f("#b58900"), f("#d33682"), f("#50fa7b")), (1, 3, 1, 10));
        assert_eq!((f("#303030"), f("#586e75"), f("#93a1a1"), f("#fdf6e3"), f("#101010")), (8, 8, 7, 15, 0));
        assert_eq!((f("3"), f("16"), f("231"), f("196")), (3, 0, 15, 9));
        // 画面を塗る色は、黒か白
        let screen = |s: &str| color_at(Rgb::parse(s).unwrap(), Depth::Named16, true);
        assert_eq!((screen("#002b36"), screen("#fdf6e3")), (Color::Black, Color::White));
        let (a, b) = (Rgb::Rgb(0x30, 0x30, 0x30), Rgb::Rgb(0x58, 0x6e, 0x75));
        assert_eq!((clash_at(b, a), clash_at(a, a)), (Some(Color::White), None));
    }

    #[test]
    fn 背景の色の答えを読む() {
        let (c, rest) = split_answer(b"a\x1b]11;rgb:1e1e/2020/ffff\x1b\\\x1b[?62;4cb");
        assert_eq!((c, rest.as_slice()), (Some((0x1e, 0x20, 0xff)), &b"ab"[..]));
        assert_eq!(split_answer(b"\x1b]11;rgb:f/0/8\x07\x1b[?6c"), (Some((255, 0, 136)), vec![]));
        assert_eq!(split_answer(b"\x1b[?1;2c"), (None, vec![]));
        assert!(da1(b"\x1b[?1;2").is_none(), "答えの途中");
        assert_eq!(colorfgbg("0;default;15"), Some((255, 255, 255)));
        assert_eq!(colorfgbg("15;default"), None);
        let k = |key, ctrl, alt| KeyEv { key, ctrl, alt };
        assert_eq!(
            keys("あ\x18\x1bx\r\x1b[A\x1b[I".as_bytes()),
            [
                k(Key::Char('あ'), false, false),
                k(Key::Char('x'), true, false),
                k(Key::Char('x'), false, true),
                k(Key::Enter, false, false)
            ]
        );
    }
}
