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
use unicode_width::UnicodeWidthStr;

use syake_i18n::tr;
use syake_protocol::APP_VERSION;
use syake_protocol::endpoint::Endpoint;
use syake_protocol::frame::{read_msg, write_msg};
use syake_protocol::msg::{
    C2S, CursorLook, Frame, Key, KeyEv, KeyMode, Look, MouseEv, MouseKind, Palette, S2C, TermInfo, Wheel, attr, style,
};

use crate::color::{self, CursorColor, clash, color, knows_osc, screen_color};
use crate::conn::{Conn, ConnectError, connect_or_spawn, mismatch_text, shutdown_mismatched};
use crate::filer::{self, Gate};
use crate::image::{self, Images};

/// キーを読むスレッドとの取り決め
struct Reader {
    /// ファイラーが端末を使っている間、止める
    gate: Arc<Gate>,
    /// 読むスレッドが動いている（終わっていれば、止めるのを待たない）
    alive: Arc<AtomicBool>,
    /// すべてのキーを埋め込みの端末に送る（[`KeyMode::TermRaw`]。C-g と C-x C-c も、ただのキーとして送る）
    raw: Arc<AtomicBool>,
}

enum Input {
    /// キーと、文字ではないキーに Shift が付いていたか
    Key(KeyEv, bool),
    Paste(String),
    Mouse(MouseEv),
    Interrupt,
    Resize(u16, u16),
    /// 端末がフォーカスを得た（バックエンドが外部変更を確かめるきっかけ）
    Focus,
    Quit,
}

/// マウスの操作（ボタンを押さずに動かしたのは送らない）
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
        MouseEventKind::ScrollUp => (MouseKind::Wheel(Wheel::Up), 0),
        MouseEventKind::ScrollDown => (MouseKind::Wheel(Wheel::Down), 0),
        MouseEventKind::ScrollLeft => (MouseKind::Wheel(Wheel::Left), 0),
        MouseEventKind::ScrollRight => (MouseKind::Wheel(Wheel::Right), 0),
        MouseEventKind::Moved => return None,
    };
    let (ctrl, alt) = (m.modifiers.contains(KeyModifiers::CONTROL), m.modifiers.contains(KeyModifiers::ALT));
    Some(MouseEv { kind, button, x: m.column, y: m.row, ctrl, alt })
}

/// クライアントで処理する C-x C-c の、打ちかけの状態
#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum QuitKeys {
    #[default]
    None,
    /// C-x を打った
    Cx,
    /// 次のキーは、前のキーの続き（C-c C-x）か、そのまま入れる文字（C-q C-x）なので、C-x の打ち始めと数えない。
    /// M-x vterm では、どちらも中のアプリに C-x を送る。続けて C-c を打っても、終わってはいけない。
    /// 数え間違えて C-x C-c を見落としても、バックエンドが save-buffers-kill-terminal として終える
    Next,
}

impl QuitKeys {
    /// キーを 1 つ進める。C-x C-c がそろったら true
    fn push(&mut self, ev: &KeyEv) -> bool {
        let is = |c: char| ev.ctrl && !ev.alt && ev.key == Key::Char(c);
        let prev = *self;
        *self = match prev {
            QuitKeys::Cx if is('c') => return true,
            _ if is('q') => QuitKeys::Next,
            QuitKeys::Next => QuitKeys::None,
            _ if is('c') => QuitKeys::Next,
            _ if is('x') => QuitKeys::Cx,
            _ => QuitKeys::None,
        };
        false
    }
}

fn map_key(k: KeyEvent) -> Option<KeyEv> {
    let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
    let alt = k.modifiers.contains(KeyModifiers::ALT);
    let key = match k.code {
        // C-/ と C-_ を 0x1f で送る端末（Rex、SSH など）では、Windows はそれを Ctrl+Shift+- のキーに戻して渡す。
        // Unix では crossterm が C-7 にするので、バックエンドで C-/ と同じになる
        KeyCode::Char('-') if ctrl && k.modifiers.contains(KeyModifiers::SHIFT) => Key::Char('/'),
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
        KeyCode::Insert => Key::Insert,
        KeyCode::F(n) => Key::F(n),
        _ => return None,
    };
    Some(KeyEv { key, ctrl, alt })
}

/// 端末のクリップボードに書く OSC 52 の列（ESC ] 52 ; c ; <base64> BEL）
fn osc52(text: &str) -> String {
    format!("\x1b]52;c;{}\x07", crate::image::base64(text.as_bytes()))
}

/// 端末のリンク（OSC 8）を始める列。折り返した同じリンクが 1 つに見えるように、URL から決めた ID を付ける
fn osc8(url: &str) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::hash::DefaultHasher::new();
    url.hash(&mut h);
    format!("\x1b]8;id={:x};{url}\x1b\\", h.finish())
}

/// リンクの終わり
const OSC8_END: &str = "\x1b]8;;\x1b\\";

/// 色と飾りを端末に送る（`None` の色は変えない）。`swap` なら前景と背景を入れ替えて送る（反転の飾りの上に、
/// 見える文字の色を決めるため）
fn apply(out: &mut impl Write, l: &Look, swap: bool) -> io::Result<()> {
    let (fg, bg) = if swap { (l.bg, l.fg) } else { (l.fg, l.bg) };
    if let Some(c) = fg {
        queue!(out, SetForegroundColor(color(c)))?;
    }
    if let Some(c) = bg {
        queue!(out, SetBackgroundColor(color(c)))?;
    }
    if let Some(c) = l.underline {
        queue!(out, SetUnderlineColor(color(c)))?;
    }
    for (flag, at) in [
        (attr::BOLD, Attribute::Bold),
        (attr::ITALIC, Attribute::Italic),
        (attr::UNDERLINE, Attribute::Underlined),
        (attr::REVERSE, Attribute::Reverse),
        (attr::STRIKE, Attribute::CrossedOut),
        (attr::DIM, Attribute::Dim),
    ] {
        if l.flags & flag != 0 {
            queue!(out, SetAttribute(at))?;
        }
    }
    Ok(())
}

/// 文字の背景（テーマが決めていれば。画面の空いた所を消すときの色）
fn text_bg(out: &mut impl Write, pal: &Palette) -> io::Result<()> {
    if let Some(c) = pal.style(style::TEXT).bg {
        queue!(out, SetBackgroundColor(screen_color(c)))?;
    }
    Ok(())
}

/// 色の少ない端末で、文字の色が背景と同じになるなら、代わりの文字の色
fn hidden_text(sp: &syake_protocol::msg::Span, pal: &Palette) -> Option<Color> {
    if matches!(sp.style, style::IMAGE | style::IMAGE_DIRECT) {
        return None;
    }
    let (text, face, st) = (pal.style(style::TEXT), pal.face(sp.face), pal.style(sp.style));
    let own = sp.attr.unwrap_or_default();
    // 反転しているときは、端末が入れ替えるので触らない
    if (st.flags | own.flags) & attr::REVERSE != 0 {
        return None;
    }
    let st = if sp.style == style::TEXT { Look::default() } else { st };
    let fg = own.fg.and_then(|c| pal.resolve(c)).or(st.fg).or(face.fg).or(text.fg)?;
    let bg = own.bg.and_then(|c| pal.resolve(c)).or(st.bg).or(face.bg)?;
    clash(fg, bg)
}

/// 端末に伝えてある、カーソルの形とブラケットペースト
#[derive(Default)]
struct TermHint {
    look: CursorLook,
    paste: bool,
}

impl TermHint {
    /// 変わっていれば端末に伝える。ブラケットペーストは、埋め込みの端末にキーを送る間だけ使う（Windows では、
    /// crossterm が貼り付けの印を読めないので使わない。貼り付けはキーとして届く）
    fn apply(&mut self, out: &mut impl Write, f: &Frame) -> io::Result<()> {
        // 隠すのは paint が受け持つ（形は変えない）
        if f.look != self.look && f.look != CursorLook::Hidden {
            self.look = f.look;
            queue!(
                out,
                match f.look {
                    CursorLook::Block => cursor::SetCursorStyle::SteadyBlock,
                    CursorLook::Bar => cursor::SetCursorStyle::SteadyBar,
                    CursorLook::Underline => cursor::SetCursorStyle::SteadyUnderScore,
                    CursorLook::Default | CursorLook::Hidden => cursor::SetCursorStyle::DefaultUserShape,
                }
            )?;
        }
        let paste = cfg!(unix) && f.keys != KeyMode::Editor;
        if paste != self.paste {
            self.paste = paste;
            if paste {
                queue!(out, event::EnableBracketedPaste)?;
            } else {
                queue!(out, event::DisableBracketedPaste)?;
            }
        }
        Ok(())
    }
}

/// 端末の幅 `cols` いっぱいに書いた行は、行の残りを消さない（端末によっては、右端の文字が消える）
fn fills(row: &[syake_protocol::msg::Span], cols: u16) -> bool {
    row.iter().map(|s| UnicodeWidthStr::width(s.text.as_str())).sum::<usize>() >= cols as usize
}

fn paint(out: &mut impl Write, f: &Frame, pal: &Palette, images: &mut Images, cols: u16) -> io::Result<()> {
    queue!(out, cursor::Hide)?;
    let text = pal.style(style::TEXT);
    if f.full {
        queue!(out, Print(images.clear_rows()))?;
        text_bg(out, pal)?;
        queue!(out, terminal::Clear(ClearType::All), ResetColor)?;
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
            // 文字の色、構文の色、スタイルの色の順に重ねる（リージョンは背景だけなので、構文の色が残る）
            apply(out, &Look { bg: None, ..text }, false)?;
            text_bg(out, pal)?;
            if sp.style == style::IMAGE {
                // 画像の置き場の文字: 文字の色の 256 色の番号で、画像の ID を伝える
                queue!(out, SetForegroundColor(Color::AnsiValue(sp.face)))?;
            } else {
                apply(out, &pal.face(sp.face), false)?;
                // 文字のスタイルの色は、下の色として先に付けた（ここで重ねると、構文の色を消してしまう）
                if sp.style != style::TEXT {
                    apply(out, &pal.style(sp.style), false)?;
                }
            }
            // 拡張が直に決めた色と飾り（モードラインなど）。反転しているとき（組み込みのモードライン）は、
            // 見える文字の色が fg になるように、端末に送る前景と背景を入れ替える
            if let Some(a) = &sp.attr {
                let reversed = (pal.style(sp.style).flags | a.flags) & attr::REVERSE != 0;
                let (fg, bg) = (a.fg.and_then(|c| pal.resolve(c)), a.bg.and_then(|c| pal.resolve(c)));
                apply(out, &Look { fg, bg, underline: None, flags: a.flags }, reversed)?;
            }
            if let Some(c) = hidden_text(sp, pal) {
                queue!(out, SetForegroundColor(c))?;
            }
            // 制御文字の入った行き先は出さない（端末への命令にならないように）
            let link = sp.link.as_deref().filter(|u| knows_osc() && u.bytes().all(|b| (0x21..0x7f).contains(&b)));
            if let Some(u) = link {
                queue!(out, Print(osc8(u)))?;
            }
            queue!(out, Print(&sp.text))?;
            if link.is_some() {
                queue!(out, Print(OSC8_END))?;
            }
            queue!(out, SetAttribute(Attribute::Reset), ResetColor)?;
        }
        if !fills(row, cols) {
            text_bg(out, pal)?;
            queue!(out, terminal::Clear(ClearType::UntilNewLine), ResetColor)?;
        }
    }
    queue!(out, cursor::MoveTo(f.cursor.0, f.cursor.1))?;
    if f.look != CursorLook::Hidden {
        queue!(out, cursor::Show)?;
    }
    out.flush()
}

/// 端末でクライアントを動かす。`file` は絶対パス。
pub async fn interactive(ep: &Endpoint, exe: &Path, files: &[String], wait: bool, preview: bool) -> io::Result<()> {
    let mut conn = connect_with_restart(ep, exe).await?;

    if cfg!(windows) {
        terminal::enable_raw_mode()?;
        let asked = image::ask_cell();
        terminal::disable_raw_mode()?;
        asked?;
    }

    let (tx, mut rx) = unbounded_channel::<Input>();
    let reader =
        Reader { gate: Arc::new(Gate::default()), alive: Arc::new(AtomicBool::new(true)), raw: Arc::default() };
    let (gate, alive, raw) = (reader.gate.clone(), reader.alive.clone(), reader.raw.clone());
    let waiting = wait;
    std::thread::spawn(move || {
        let mut quit = QuitKeys::default();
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
                    let shift = !matches!(kev.key, Key::Char(_)) && k.modifiers.contains(KeyModifiers::SHIFT);
                    if raw.load(Ordering::SeqCst) {
                        quit = QuitKeys::default();
                        if tx.send(Input::Key(kev, shift)).is_err() {
                            break;
                        }
                        continue;
                    }
                    let is = |c: char| kev.ctrl && kev.key == Key::Char(c);
                    // C-x C-c はクライアントで処理する（バックエンドが止まっていても終われるように）。
                    // --wait では、編集を取りやめるかをバックエンドが尋ねるので、そのまま送る
                    if quit.push(&kev) && !waiting {
                        let _ = tx.send(Input::Quit);
                        break;
                    }
                    if is('g') { Input::Interrupt } else { Input::Key(kev, shift) }
                }
                Event::Resize(c, r) => Input::Resize(c, r),
                Event::FocusGained => Input::Focus,
                Event::Paste(s) => Input::Paste(s),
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
    let mut color = CursorColor::default();
    let result =
        run_session(ep, exe, &mut conn, &mut rx, &reader, &mut out, files, wait, preview, &mut images, &mut color)
            .await;
    color.reset(&mut out)?;
    let rest = images.delete_all();
    if !rest.is_empty() {
        let _ = out.write_all(rest.as_bytes());
        let _ = out.flush();
    }
    // 埋め込みの端末のために変えたもの（カーソルの形、ブラケットペースト）を戻す
    if cfg!(unix) {
        execute!(out, event::DisableBracketedPaste)?;
    }
    execute!(out, cursor::SetCursorStyle::DefaultUserShape, cursor::Show)?;
    // マウスの報告は、使っていなくても止める（止めるだけなら害は無い）
    execute!(out, event::DisableMouseCapture, event::DisableFocusChange, terminal::LeaveAlternateScreen)?;
    terminal::disable_raw_mode()?;
    match result? {
        End::Stopped => {
            eprintln!("{}", tr!("Exited because the backend was stopped (unsaved changes were auto-saved)"))
        }
        End::WaitDone { aborted: true } => return Err(io::Error::other(tr!("Editing was aborted"))),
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
            eprintln!("{}", mismatch_text(backend_proto));
            eprintln!(
                "{}",
                tr!(
                    "When stopped, the backend writes out unsaved changes (you are asked about recovering them when you open the files again)."
                )
            );
            eprintln!("{}", tr!("An old backend without auto-save loses unsaved changes."));
            eprint!("{}", tr!("Stop the backend and start it again? [y/N] "));
            let mut s = String::new();
            io::stdin().read_line(&mut s)?;
            if !s.trim().eq_ignore_ascii_case("y") {
                return Err(io::Error::other(tr!("Canceled")));
            }
            shutdown_mismatched(ep, stream).await?;
            Ok(connect_or_spawn(ep, Some(exe)).await?)
        }
        Err(ConnectError::Io(e)) => Err(e),
    }
}

async fn hello(conn: &mut Conn, files: &[String], wait: bool, preview: bool) -> io::Result<()> {
    let (cols, rows) = terminal::size()?;
    let mut term = TermInfo::from_env(cols, rows);
    term.image = image::detect();
    write_msg(&mut conn.wr, &C2S::Hello { version: APP_VERSION.into(), pid: std::process::id(), term }).await?;
    for f in files {
        write_msg(&mut conn.wr, &C2S::Open { path: f.clone(), wait, preview }).await?;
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
    preview: bool,
    images: &mut Images,
    cursor_color: &mut CursorColor,
) -> io::Result<End> {
    hello(conn, files, wait, preview).await?;
    let mut seq = 0u64;
    // 描く色（設定で変えていれば、バックエンドが最初の描画の前に送ってくる）
    let mut palette = Palette::default();
    // マウスの報告（バックエンドが使うと言ったら有効にする）
    let mut mouse = false;
    // 埋め込みの端末のための、カーソルの形とブラケットペースト
    let mut hint = TermHint::default();
    loop {
        tokio::select! {
            m = read_msg::<_, S2C>(&mut conn.rd) => match m {
                Ok((S2C::Frame(f), _)) => {
                    reader.raw.store(f.keys == KeyMode::TermRaw, Ordering::SeqCst);
                    hint.apply(out, &f)?;
                    paint(out, &f, &palette, images, terminal::size().map_or(u16::MAX, |s| s.0))?
                }
                Ok((S2C::Palette(p), _)) => {
                    cursor_color.set(out, &p)?;
                    palette = p;
                }
                Ok((S2C::AskBackground, _)) => {
                    // 答えがキーとして読まれないように、読むスレッドを止めて尋ねる
                    reader.gate.pause(reader.alive.load(Ordering::SeqCst));
                    let (color, keys) = color::ask_background();
                    reader.gate.resume();
                    write_msg(&mut conn.wr, &C2S::Background { color }).await?;
                    // 待っている間に打たれたもの
                    for ev in keys {
                        seq += 1;
                        write_msg(&mut conn.wr, &C2S::Key { seq, ev, shift: false }).await?;
                    }
                }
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
                    cursor_color.reset(out)?;
                    let (paths, error) = match run_filer(out, reader, &program, &start, &env, mouse)? {
                        Ok(p) => (p, None),
                        Err(e) => (Vec::new(), Some(e)),
                    };
                    cursor_color.set(out, &palette)?;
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
                        Print(tr!("Lost the connection to the backend. Starting it again…")))?;
                    *conn = connect_or_spawn(ep, Some(exe)).await?;
                    hello(conn, files, wait, preview).await?;
                }
            },
            i = rx.recv() => match i {
                Some(Input::Key(ev, shift)) => { seq += 1; write_msg(&mut conn.wr, &C2S::Key { seq, ev, shift }).await?; }
                Some(Input::Paste(text)) => { seq += 1; write_msg(&mut conn.wr, &C2S::Paste { seq, text }).await?; }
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
    use syake_protocol::msg::Rgb;

    #[test]
    fn キーの変換() {
        let k = |code, m| map_key(KeyEvent::new(code, m));
        assert_eq!(k(KeyCode::Char('G'), KeyModifiers::CONTROL), Some(KeyEv::ctrl('g')));
        assert_eq!(k(KeyCode::Char('<'), KeyModifiers::ALT), Some(KeyEv::alt('<')));
        assert_eq!(k(KeyCode::Char('日'), KeyModifiers::NONE), Some(KeyEv::ch('日')));
        assert_eq!(k(KeyCode::F(1), KeyModifiers::NONE), Some(KeyEv::plain(Key::F(1))));
        // Windows が 0x1f を戻した形は C-/。Shift の無い C-- は変えない
        assert_eq!(k(KeyCode::Char('-'), KeyModifiers::CONTROL | KeyModifiers::SHIFT), Some(KeyEv::ctrl('/')));
        assert_eq!(k(KeyCode::Char('-'), KeyModifiers::CONTROL), Some(KeyEv::ctrl('-')));
        assert_eq!(k(KeyCode::CapsLock, KeyModifiers::NONE), None);
        assert_eq!(k(KeyCode::BackTab, KeyModifiers::SHIFT), Some(KeyEv::plain(Key::BackTab)));
    }

    #[test]
    fn c_x_c_c_で終えるのは_c_x_が打ち始めのときだけ() {
        // 終える所までのキーの数（終えなければ None）
        let quit = |keys: &str| {
            let mut q = QuitKeys::default();
            keys.chars().position(|c| q.push(&if c == '.' { KeyEv::ch('a') } else { KeyEv::ctrl(c) })).map(|i| i + 1)
        };
        assert_eq!(quit("xc"), Some(2));
        assert_eq!(quit(".xc"), Some(3));
        assert_eq!(quit("x.c"), None);
        // C-c C-c の後の C-x C-c
        assert_eq!(quit("ccxc"), Some(4));
        // C-g で取りやめた後
        assert_eq!(quit("cgxc"), Some(4));
        // C-c C-x C-c C-c と C-c C-q C-x C-c C-c は、中のアプリに C-x C-c を送る
        assert_eq!(quit("cxcc"), None);
        assert_eq!(quit("cqxcc"), None);
        assert_eq!(quit("qxc"), None);
    }

    /// 文字の前の、最後の前景の色の列
    fn last_fg_before(out: &str, text: &str) -> String {
        let i = out.find(text).expect("書いた");
        let head = &out[..i];
        let j = head.rfind("\x1b[3").expect("前景の色を付けた");
        head[j..].split('m').next().unwrap().to_string()
    }

    #[test]
    fn 文字の色の上に構文の色とスタイルの色を重ねる() {
        use syake_protocol::msg::{Span, face};
        let mut pal = Palette::default();
        pal.styles[style::TEXT as usize] = Look::fg(Rgb::Index(7)).with_bg(Rgb::Index(0));
        pal.faces[face::KEYWORD as usize] = Look::fg(Rgb::Index(5));
        pal.styles[style::REGION as usize] = Look::bg(Rgb::Index(4));
        let row = vec![
            Span::with_face("kw", style::TEXT, face::KEYWORD),
            Span::new("plain", style::TEXT),
            Span::with_face("sel", style::REGION, face::KEYWORD),
        ];
        let f = Frame {
            ack: 0,
            full: false,
            cursor: (0, 0),
            look: CursorLook::Default,
            keys: KeyMode::Editor,
            rows: vec![(0, row)],
        };
        let mut out = Vec::new();
        paint(&mut out, &f, &pal, &mut Images::default(), 80).unwrap();
        let out = String::from_utf8(out).unwrap();
        assert_eq!(last_fg_before(&out, "kw"), "\x1b[38;5;5", "構文の色が勝つ: {out:?}");
        assert_eq!(last_fg_before(&out, "plain"), "\x1b[38;5;7", "構文の色が無ければ文字の色: {out:?}");
        assert_eq!(last_fg_before(&out, "sel"), "\x1b[38;5;5", "リージョンは背景だけを変える: {out:?}");
    }

    #[test]
    fn リンクを端末に伝える() {
        use syake_protocol::msg::Span;
        let link = |t: &str, u: &str| Span { link: Some(u.into()), ..Span::new(t, style::TEXT) };
        let row = vec![link("ab", "https://a.b/"), Span::new("cd", style::TEXT), link("ef", "https://x\x1b\\y")];
        let f = Frame {
            ack: 0,
            full: false,
            cursor: (0, 0),
            look: CursorLook::Default,
            keys: KeyMode::Editor,
            rows: vec![(0, row)],
        };
        let mut out = Vec::new();
        paint(&mut out, &f, &Palette::default(), &mut Images::default(), 80).unwrap();
        let out = String::from_utf8(out).unwrap();
        assert!(out.contains(";https://a.b/\x1b\\ab\x1b]8;;\x1b\\"), "{out:?}");
        assert_eq!(out.matches("\x1b]8;").count(), 2, "制御文字の入った行き先は出さない: {out:?}");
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
