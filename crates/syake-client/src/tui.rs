//! 端末での表示と入力。バックエンドが作った画面の差分を書くだけにする（§4-3-1）。

use std::io::{self, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind};
use crossterm::style::{
    Attribute, Color, Print, ResetColor, SetAttribute, SetBackgroundColor, SetForegroundColor, SetUnderlineColor,
};
use crossterm::terminal::{self, ClearType};
use crossterm::{cursor, execute, queue};
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

use syake_protocol::endpoint::Endpoint;
use syake_protocol::frame::{read_msg, write_msg};
use syake_protocol::msg::{C2S, Frame, Key, KeyEv, MouseEv, MouseKind, Palette, Rgb, S2C, TermInfo, attr, face, style};
use syake_protocol::{APP_VERSION, PROTO_VERSION};

use crate::conn::{Conn, ConnectError, connect_or_spawn, shutdown_mismatched};
use crate::filer::{self, Gate};
use crate::image::{self, Images};

/// キーを読むスレッドとの取り決め
struct Reader {
    /// ファイラーが端末を使っている間、止める
    gate: Arc<Gate>,
    /// 読むスレッドが動いている（終わっていれば、止めるのを待たない）
    alive: Arc<AtomicBool>,
}

enum Input {
    Key(KeyEv),
    Mouse(MouseEv),
    Interrupt,
    Resize(u16, u16),
    /// 端末がフォーカスを得た（バックエンドが外部変更を確かめるきっかけ）
    Focus,
    Quit,
}

/// マウスの操作（ボタンを押さずに動かしたのと、横のホイールは送らない）
fn map_mouse(m: event::MouseEvent) -> Option<MouseEv> {
    let button = |b: MouseButton| match b {
        MouseButton::Left => 0,
        MouseButton::Middle => 1,
        MouseButton::Right => 2,
    };
    let (kind, button) = match m.kind {
        MouseEventKind::Down(b) => (MouseKind::Down, button(b)),
        MouseEventKind::Drag(b) => (MouseKind::Drag, button(b)),
        MouseEventKind::Up(b) => (MouseKind::Up, button(b)),
        MouseEventKind::ScrollUp => (MouseKind::WheelUp, 0),
        MouseEventKind::ScrollDown => (MouseKind::WheelDown, 0),
        _ => return None,
    };
    Some(MouseEv { kind, button, x: m.column, y: m.row })
}

fn map_key(k: KeyEvent) -> Option<KeyEv> {
    let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
    let alt = k.modifiers.contains(KeyModifiers::ALT);
    let key = match k.code {
        KeyCode::Char(c) => Key::Char(if ctrl { c.to_ascii_lowercase() } else { c }),
        KeyCode::Enter => Key::Enter,
        KeyCode::Backspace => Key::Backspace,
        KeyCode::Tab => Key::Tab,
        KeyCode::Left => Key::Left,
        KeyCode::Right => Key::Right,
        KeyCode::Up => Key::Up,
        KeyCode::Down => Key::Down,
        KeyCode::PageUp => Key::PageUp,
        KeyCode::PageDown => Key::PageDown,
        KeyCode::Home => Key::Home,
        KeyCode::End => Key::End,
        KeyCode::Esc => Key::Esc,
        KeyCode::Delete => Key::Delete,
        KeyCode::BackTab => Key::BackTab,
        _ => return None,
    };
    Some(KeyEv { key, ctrl, alt })
}

/// 構文の色（テーマ。バックエンドが [`Palette`] で送る。既定は端末の 16 色のうち、どの配色でも読みやすい通常の 8 色）
fn face_color(f: u8, pal: &Palette) -> Option<Color> {
    pal.faces.get(f as usize).copied().flatten().map(color)
}

/// 構文の色の飾り（太字、斜体など）
fn face_attribute(f: u8) -> Option<Attribute> {
    Some(match f {
        face::DIFF_HEADER | face::HEADING | face::STRONG => Attribute::Bold,
        face::EMPHASIS => Attribute::Italic,
        face::LINK => Attribute::Underlined,
        face::STRIKE => Attribute::CrossedOut,
        _ => return None,
    })
}

/// 差分を重ねる表示の背景の色（`added` なら加えた行、でなければ消した行）。端末が 24 ビットの色を使えなければ
/// （環境変数 `COLORTERM`）、256 色の近い色にする
fn diff_bg(added: bool) -> Color {
    match (truecolor(), added) {
        (true, true) => Color::Rgb { r: 0x1d, g: 0x3b, b: 0x24 },
        (true, false) => Color::Rgb { r: 0x4a, g: 0x1f, b: 0x24 },
        (false, true) => Color::AnsiValue(22),
        (false, false) => Color::AnsiValue(52),
    }
}

/// 24 ビットの色を使えるか（COLORTERM）
fn truecolor() -> bool {
    static TC: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *TC.get_or_init(|| std::env::var("COLORTERM").is_ok_and(|v| v == "truecolor" || v == "24bit"))
}

/// ガターの背景と行番号の文字（emacs の line-number に合わせる。24 ビットの色が使えなければ、256 色の近い色）
fn gutter_bg() -> Color {
    if truecolor() { Color::Rgb { r: 0x1e, g: 0x1e, b: 0x1e } } else { Color::AnsiValue(234) }
}

fn gutter_number_fg() -> Color {
    if truecolor() { Color::Rgb { r: 0x98, g: 0x98, b: 0x98 } } else { Color::AnsiValue(246) }
}

/// 端末のクリップボードに書く OSC 52 の列（ESC ] 52 ; c ; <base64> BEL）
fn osc52(text: &str) -> String {
    format!("\x1b]52;c;{}\x07", crate::image::base64(text.as_bytes()))
}

/// 設定の色（[`Palette`]）を端末の色にする（24 ビットの色が使えなければ、256 色の近い色）。0〜15 は端末の
/// 16 色の名前で出す（端末の配色に従う）
fn color(c: Rgb) -> Color {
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
    match c {
        Rgb::Rgb(r, g, b) if truecolor() => Color::Rgb { r, g, b },
        Rgb::Index(i) if i < 16 => NAMED[i as usize],
        _ => Color::AnsiValue(c.to_index()),
    }
}

fn paint(out: &mut impl Write, f: &Frame, pal: &Palette, images: &mut Images) -> io::Result<()> {
    queue!(out, cursor::Hide)?;
    if f.full {
        queue!(out, Print(images.clear_rows()), terminal::Clear(ClearType::All))?;
    }
    for (y, row) in &f.rows {
        // その場に置いた画像は、上に文字を書いても消えないので、先に消す
        queue!(out, Print(images.clear_row(*y)))?;
        queue!(out, cursor::MoveTo(0, *y))?;
        for sp in row {
            // 画像をその場に置く所（空白を書いてから、画像のその行の帯を置く）
            if sp.style == style::IMAGE_DIRECT {
                queue!(out, Print(images.place(sp.face, &sp.text, *y)))?;
                continue;
            }
            // 構文の色を付けてから、スタイルの色で上書きする（リージョンは背景だけなので、構文の色が残る）
            if let Some(c) = face_color(sp.face, pal) {
                queue!(out, SetForegroundColor(c))?;
            }
            if let Some(a) = face_attribute(sp.face) {
                queue!(out, SetAttribute(a))?;
            }
            match sp.style {
                style::MODE_LINE => queue!(out, SetAttribute(Attribute::Reverse))?,
                style::MODE_LINE_INACTIVE => {
                    queue!(out, SetBackgroundColor(Color::DarkGrey), SetForegroundColor(Color::Grey))?
                }
                style::ECHO => queue!(out, SetForegroundColor(Color::Cyan))?,
                style::DIM => queue!(out, SetForegroundColor(Color::DarkGrey))?,
                style::REGION => queue!(out, SetBackgroundColor(color(pal.region_bg)))?,
                style::PAREN_MATCH => queue!(out, SetBackgroundColor(color(pal.paren_match_bg)))?,
                style::PAREN_MISMATCH => {
                    queue!(out, SetBackgroundColor(color(pal.paren_mismatch_bg)), SetForegroundColor(Color::White))?
                }
                style::PROMPT => queue!(out, SetForegroundColor(Color::Cyan), SetAttribute(Attribute::Bold))?,
                style::MATCH => queue!(out, SetBackgroundColor(Color::Magenta), SetForegroundColor(Color::White))?,
                style::LAZY => queue!(out, SetBackgroundColor(Color::DarkCyan), SetForegroundColor(Color::Black))?,
                style::SELECTED => queue!(out, SetBackgroundColor(Color::DarkGrey))?,
                style::CAND_MATCH => queue!(out, SetForegroundColor(Color::Yellow), SetAttribute(Attribute::Bold))?,
                style::SELECTED_MATCH => queue!(
                    out,
                    SetBackgroundColor(Color::DarkGrey),
                    SetForegroundColor(Color::Yellow),
                    SetAttribute(Attribute::Bold)
                )?,
                style::FAIL => queue!(out, SetBackgroundColor(Color::DarkRed), SetForegroundColor(Color::White))?,
                // 差分を重ねる表示。背景を暗い緑と赤にする（24 ビットの色が使えなければ、256 色の近い色）
                style::ADDED_LINE => queue!(out, SetBackgroundColor(diff_bg(true)))?,
                // 診断の範囲は下線を引き、下線の色を診断の色にする（文字の色は構文の色のまま）
                style::UNDERLINE_ERROR | style::UNDERLINE_WARNING | style::UNDERLINE_INFO => {
                    let f = match sp.style {
                        style::UNDERLINE_ERROR => face::DIAG_ERROR,
                        style::UNDERLINE_WARNING => face::DIAG_WARNING,
                        _ => face::DIAG_INFO,
                    };
                    if let Some(c) = face_color(f, pal) {
                        queue!(out, SetUnderlineColor(c))?;
                    }
                    queue!(out, SetAttribute(Attribute::Underlined))?
                }
                style::REMOVED_LINE => queue!(out, SetBackgroundColor(diff_bg(false)))?,
                // 補完の小窓。既定は暗い灰色の背景に、選んでいる候補は青い背景（設定の colors.*）
                style::POPUP => queue!(out, SetBackgroundColor(color(pal.popup_bg)))?,
                style::POPUP_SELECTED => queue!(
                    out,
                    SetBackgroundColor(color(pal.popup_selected_bg)),
                    SetForegroundColor(color(pal.popup_selected_fg))
                )?,
                style::POPUP_ANNOT => queue!(
                    out,
                    SetBackgroundColor(color(pal.popup_bg)),
                    SetForegroundColor(color(pal.popup_annotation_fg))
                )?,
                style::POPUP_MATCH | style::POPUP_SELECTED_MATCH => {
                    let bg = if sp.style == style::POPUP_MATCH { pal.popup_bg } else { pal.popup_selected_bg };
                    queue!(
                        out,
                        SetBackgroundColor(color(bg)),
                        SetForegroundColor(color(pal.popup_match_fg)),
                        SetAttribute(Attribute::Bold)
                    )?
                }
                style::SNIPPET_FIELD => queue!(out, SetBackgroundColor(color(pal.snippet_field_bg)))?,
                // 画像の置き場の文字: 文字の色の 256 色の番号で、画像の ID を伝える
                style::IMAGE => queue!(out, SetForegroundColor(Color::AnsiValue(sp.face)))?,
                // ガター。印の色（構文の色の番号）は残し、背景だけを変える。ポイントの行の番号は端末の文字の色
                style::GUTTER | style::GUTTER_CURRENT => queue!(out, SetBackgroundColor(gutter_bg()))?,
                style::GUTTER_NUMBER => {
                    queue!(out, SetBackgroundColor(gutter_bg()), SetForegroundColor(gutter_number_fg()))?
                }
                _ => {}
            }
            // 拡張が直に決めた色と飾り（モードラインなど）。反転しているとき（組み込みのモードライン）は、
            // 見える文字の色が fg になるように、端末に送る前景と背景を入れ替える
            if let Some(a) = &sp.attr {
                let reversed = sp.style == style::MODE_LINE || a.flags & attr::REVERSE != 0;
                let (fg, bg) = if reversed { (a.bg, a.fg) } else { (a.fg, a.bg) };
                if let Some(c) = fg {
                    queue!(out, SetForegroundColor(color(c)))?;
                }
                if let Some(c) = bg {
                    queue!(out, SetBackgroundColor(color(c)))?;
                }
                for (flag, at) in [
                    (attr::BOLD, Attribute::Bold),
                    (attr::ITALIC, Attribute::Italic),
                    (attr::UNDERLINE, Attribute::Underlined),
                    (attr::REVERSE, Attribute::Reverse),
                ] {
                    if a.flags & flag != 0 {
                        queue!(out, SetAttribute(at))?;
                    }
                }
            }
            queue!(out, Print(&sp.text), SetAttribute(Attribute::Reset), ResetColor)?;
        }
        queue!(out, terminal::Clear(ClearType::UntilNewLine))?;
    }
    queue!(out, cursor::MoveTo(f.cursor.0, f.cursor.1), cursor::Show)?;
    out.flush()
}

/// 端末でクライアントを動かす。`file` は絶対パス。
pub async fn interactive(ep: &Endpoint, exe: &Path, files: &[String], wait: bool) -> io::Result<()> {
    let mut conn = connect_with_restart(ep, exe).await?;

    let (tx, mut rx) = unbounded_channel::<Input>();
    let reader = Reader { gate: Arc::new(Gate::default()), alive: Arc::new(AtomicBool::new(true)) };
    let (gate, alive) = (reader.gate.clone(), reader.alive.clone());
    let waiting = wait;
    std::thread::spawn(move || {
        let mut prev_cx = false;
        let mut last_key = Instant::now();
        loop {
            // ファイラーが端末を使う間は読まない。待つ時間を区切って、止めてほしいと言われたかを確かめる
            gate.checkpoint();
            let wait = if last_key.elapsed() < filer::FAST_WINDOW { filer::POLL_FAST } else { filer::POLL_SLOW };
            match event::poll(wait) {
                Ok(true) => {}
                Ok(false) => continue,
                Err(_) => break,
            }
            let Ok(ev) = event::read() else { break };
            last_key = Instant::now();
            let msg = match ev {
                Event::Key(k) if k.kind != KeyEventKind::Release => {
                    let Some(kev) = map_key(k) else { continue };
                    let is = |c: char| kev.ctrl && kev.key == Key::Char(c);
                    // C-x C-c はクライアントで処理する（バックエンドが止まっていても終われるように）。
                    // --wait では、編集を取りやめるかをバックエンドが尋ねるので、そのまま送る
                    if prev_cx && is('c') && !waiting {
                        let _ = tx.send(Input::Quit);
                        break;
                    }
                    prev_cx = is('x');
                    if is('g') { Input::Interrupt } else { Input::Key(kev) }
                }
                Event::Resize(c, r) => Input::Resize(c, r),
                Event::FocusGained => Input::Focus,
                Event::Mouse(m) => match map_mouse(m) {
                    Some(ev) => Input::Mouse(ev),
                    None => continue,
                },
                _ => continue,
            };
            if tx.send(msg).is_err() {
                break;
            }
        }
        alive.store(false, Ordering::SeqCst);
    });

    terminal::enable_raw_mode()?;
    let mut out = io::stdout();
    // フォーカスの通知は、対応していない端末では何も起きない
    execute!(out, terminal::EnterAlternateScreen, event::EnableFocusChange)?;
    // 端末に送った画像（終わるときに消す）
    let mut images = Images::new();
    let result = run_session(ep, exe, &mut conn, &mut rx, &reader, &mut out, files, wait, &mut images).await;
    let rest = images.delete_all();
    if !rest.is_empty() {
        let _ = out.write_all(rest.as_bytes());
        let _ = out.flush();
    }
    // マウスの報告は、使っていなくても止める（止めるだけなら害は無い）
    execute!(out, event::DisableMouseCapture, event::DisableFocusChange, terminal::LeaveAlternateScreen)?;
    terminal::disable_raw_mode()?;
    match result? {
        End::Stopped => eprintln!("バックエンドが止められたので終了した（未保存の変更は自動保存した）"),
        End::WaitDone { aborted: true } => return Err(io::Error::other("編集を取りやめた")),
        End::Quit | End::WaitDone { aborted: false } => {}
    }
    Ok(())
}

/// 端末をファイラーに明け渡して動かし、終わったら戻す。外側の `Err` は端末を戻せなかったとき
fn run_filer(
    out: &mut io::Stdout,
    reader: &Reader,
    program: &str,
    start: &str,
    env: &[(String, String)],
    mouse: bool,
) -> io::Result<Result<Vec<String>, String>> {
    reader.gate.pause(reader.alive.load(Ordering::SeqCst));
    execute!(out, event::DisableMouseCapture, event::DisableFocusChange, terminal::LeaveAlternateScreen, cursor::Show)?;
    terminal::disable_raw_mode()?;
    let result = filer::choose_files(program, start, env);
    terminal::enable_raw_mode()?;
    execute!(out, terminal::EnterAlternateScreen, event::EnableFocusChange, terminal::Clear(ClearType::All))?;
    if mouse {
        execute!(out, event::EnableMouseCapture)?;
    }
    reader.gate.resume();
    Ok(result)
}

/// 接続する。版が違えば、止めて起動し直すかを尋ねる。
async fn connect_with_restart(ep: &Endpoint, exe: &Path) -> io::Result<Conn> {
    match connect_or_spawn(ep, Some(exe)).await {
        Ok(c) => Ok(c),
        Err(ConnectError::Mismatch { backend_proto, stream }) => {
            eprintln!(
                "バックエンドの版が違う（バックエンドはプロトコル {backend_proto}、クライアントは {PROTO_VERSION}）。"
            );
            eprintln!(
                "止めるとき、自動保存に対応したバックエンドなら未保存の変更を書き出す（開き直すと復元するか尋ねる）。"
            );
            eprintln!("対応していない古いバックエンドなら、未保存の変更は失われる。");
            eprint!("バックエンドを止めて起動し直しますか？ [y/N] ");
            let mut s = String::new();
            io::stdin().read_line(&mut s)?;
            if !s.trim().eq_ignore_ascii_case("y") {
                return Err(io::Error::other("中止した"));
            }
            shutdown_mismatched(ep, stream).await?;
            Ok(connect_or_spawn(ep, Some(exe)).await?)
        }
        Err(ConnectError::Io(e)) => Err(e),
    }
}

async fn hello(conn: &mut Conn, files: &[String], wait: bool) -> io::Result<()> {
    let (cols, rows) = terminal::size()?;
    let mut term = TermInfo::from_env(cols, rows);
    term.image = image::detect();
    write_msg(&mut conn.wr, &C2S::Hello { version: APP_VERSION.into(), pid: std::process::id(), term }).await?;
    for f in files {
        write_msg(&mut conn.wr, &C2S::Open { path: f.clone(), wait }).await?;
    }
    Ok(())
}

/// セッションの終わり方
enum End {
    /// C-x C-c
    Quit,
    /// バックエンドが止められた（`syake kill` など）
    Stopped,
    /// `--wait` で開いたファイルの編集が終わった（C-x #）か、取りやめた
    WaitDone { aborted: bool },
}

#[allow(clippy::too_many_arguments)]
async fn run_session(
    ep: &Endpoint,
    exe: &Path,
    conn: &mut Conn,
    rx: &mut UnboundedReceiver<Input>,
    reader: &Reader,
    out: &mut io::Stdout,
    files: &[String],
    wait: bool,
    images: &mut Images,
) -> io::Result<End> {
    hello(conn, files, wait).await?;
    let mut seq = 0u64;
    // 描く色（設定で変えていれば、バックエンドが最初の描画の前に送ってくる）
    let mut palette = Palette::default();
    // マウスの報告（バックエンドが使うと言ったら有効にする）
    let mut mouse = false;
    loop {
        tokio::select! {
            m = read_msg::<_, S2C>(&mut conn.rd) => match m {
                Ok((S2C::Frame(f), _)) => paint(out, &f, &palette, images)?,
                Ok((S2C::Palette(p), _)) => palette = p,
                Ok((S2C::Mouse { enabled }, _)) => {
                    if enabled {
                        execute!(out, event::EnableMouseCapture)?;
                    } else if mouse {
                        execute!(out, event::DisableMouseCapture)?;
                    }
                    mouse = enabled;
                }
                Ok((S2C::SetClipboard { text }, _)) => {
                    out.write_all(osc52(&text).as_bytes())?;
                    out.flush()?;
                }
                Ok((S2C::ImageData { id, png, cols, rows, direct }, _)) => {
                    out.write_all(images.data(id, &png, cols, rows, direct).as_bytes())?;
                    out.flush()?;
                }
                Ok((S2C::ImageDelete { id }, _)) => {
                    out.write_all(images.delete(id).as_bytes())?;
                    out.flush()?;
                }
                Ok((S2C::Bye, _)) => return Ok(End::Stopped),
                Ok((S2C::WaitDone { aborted }, _)) => {
                    let _ = write_msg(&mut conn.wr, &C2S::Detach).await;
                    return Ok(End::WaitDone { aborted });
                }
                Ok((S2C::RunFiler { program, start, env }, _)) => {
                    let (paths, error) = match run_filer(out, reader, &program, &start, &env, mouse)? {
                        Ok(p) => (p, None),
                        Err(e) => (Vec::new(), Some(e)),
                    };
                    write_msg(&mut conn.wr, &C2S::FilerDone { paths, error }).await?;
                    // 画面をすべて描き直してもらう（ファイラーの間に大きさが変わったかもしれない）
                    let (cols, rows) = terminal::size()?;
                    write_msg(&mut conn.wr, &C2S::Resize { cols, rows }).await?;
                }
                Ok(_) => {}
                Err(_) => {
                    // バックエンドが落ちた。起動し直してつなぎ直す。開き直したファイルに自動保存が残っていれば、
                    // バックエンドが復元するか尋ねる（§5-14）
                    execute!(out, cursor::MoveTo(0, 0), terminal::Clear(ClearType::All),
                        Print("バックエンドとの接続が切れた。起動し直しています…"))?;
                    *conn = connect_or_spawn(ep, Some(exe)).await?;
                    hello(conn, files, wait).await?;
                }
            },
            i = rx.recv() => match i {
                Some(Input::Key(ev)) => { seq += 1; write_msg(&mut conn.wr, &C2S::Key { seq, ev }).await?; }
                Some(Input::Mouse(ev)) if mouse => { seq += 1; write_msg(&mut conn.wr, &C2S::Mouse { seq, ev }).await?; }
                Some(Input::Mouse(_)) => {}
                Some(Input::Interrupt) => { seq += 1; write_msg(&mut conn.wr, &C2S::Interrupt { seq }).await?; }
                Some(Input::Resize(cols, rows)) => { write_msg(&mut conn.wr, &C2S::Resize { cols, rows }).await?; }
                Some(Input::Focus) => { write_msg(&mut conn.wr, &C2S::Focus).await?; }
                Some(Input::Quit) | None => { let _ = write_msg(&mut conn.wr, &C2S::Detach).await; return Ok(End::Quit); }
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn キーの変換() {
        let k = |code, m| map_key(KeyEvent::new(code, m));
        assert_eq!(k(KeyCode::Char('G'), KeyModifiers::CONTROL), Some(KeyEv::ctrl('g')));
        assert_eq!(k(KeyCode::Char('<'), KeyModifiers::ALT), Some(KeyEv::alt('<')));
        assert_eq!(k(KeyCode::Char('日'), KeyModifiers::NONE), Some(KeyEv::ch('日')));
        assert_eq!(k(KeyCode::F(1), KeyModifiers::NONE), None);
        assert_eq!(k(KeyCode::BackTab, KeyModifiers::SHIFT), Some(KeyEv::plain(Key::BackTab)));
    }
}

#[cfg(test)]
mod osc52_tests {
    use super::osc52;

    #[test]
    fn base64_で包む() {
        assert_eq!(osc52(""), "\x1b]52;c;\x07");
        assert_eq!(osc52("f"), "\x1b]52;c;Zg==\x07");
        assert_eq!(osc52("fo"), "\x1b]52;c;Zm8=\x07");
        assert_eq!(osc52("foo"), "\x1b]52;c;Zm9v\x07");
        assert_eq!(osc52("日本"), "\x1b]52;c;5pel5pys\x07");
    }
}
