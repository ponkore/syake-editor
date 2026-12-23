//! 埋め込みの端末（M-x vterm）の裏側: コマンドを PTY（Windows は ConPTY）で動かし、画面を libghostty-vt で作る
//! （docs/concept-r4.md §5-23）。
//!
//! M-x shell（[`crate::comint`]）との違いは、**画面のすべて**（代替画面、カーソルの形、マウスの報告なども）を扱い、
//! キーを 1 つずつアプリに送ること。
//!
//! - PTY の読みのスレッドが、出力を [`Vt`] に渡し、画面から押し出された行を写し取る（スクロールバックは、エディタの
//!   バッファが持つ）
//! - 編集スレッドは、起こされたら [`Vt::snapshot`] で、写し取った行と、いまの画面を受け取る。画面は libghostty-vt の
//!   render state で、変わった行だけ読む
//! - 同期出力（DEC 2026）の間は、画面を渡さない（描きかけを見せない）
//!
//! ロックの順番は comint と同じ: 端末（`vt`）→ 知らせ（`info`）。

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use syake_protocol::msg::{Attr, CursorLook, KeyEv, Rgb, attr};
use syake_pty::{ExitStatus, Pty, PtyOptions};
use syake_vt::{
    CellSemantic, CursorShape, Effects, KeyEncoder, Mode, Mods, MouseAction, MouseButton, MouseEncoder, MouseGeometry,
    RenderState, RowPrompt, Terminal, TrackedRef, Wide,
};

use crate::comint::{Row, SpawnReq, Wake, WriterSlot, read_row, style_attr};

/// 端末に一度に渡すバイト数（そのたびに、押し出された行を写す）
const FEED_CHUNK: usize = 1024;
/// libghostty-vt のスクロールバックの上限（バイト）。写すまでの間だけ持てばよい
const SCROLLBACK_BYTES: usize = 4 * 1024 * 1024;
/// 改行の無い行が、画面のこの行数を超えたら、論理行を切る
const LONG_LINE: usize = 500;
/// 同期出力（DEC 2026）を待つ上限
const HOLD_MAX: Duration = Duration::from_millis(150);
/// アプリに伝えるセルの大きさ（画素。マウスの位置の計算にも使う）
const CELL: (u32, u32) = (8, 16);

/// 端末の状態
pub struct Vt {
    term: Terminal,
    render: RenderState,
    keys: KeyEncoder,
    mouse: MouseEncoder,
    /// まだ写していない最初の行（画面の座標で追跡する）と、前に見たときの位置
    next: Option<TrackedRef>,
    next_y: u32,
    /// 写し取ったが、まだ渡していない行。`limit` を超えたら古いものから捨てる
    committed: VecDeque<Row>,
    limit: usize,
    /// 写した行のうち、論理行がまだ続いている（折り返している）、末尾の行の数
    open: usize,
    /// 前に渡した、続いている行を写し直す（大きさが変わって、折り返しの位置が変わった）
    reopen: bool,
    /// アプリがスクロールバックを消した（`clear` など）か、渡す前に古い行を捨てた。前に渡した行はもう要らない
    cleared: bool,
    /// いまの画面の行（変わった行だけ読み直す）
    screen: Vec<Row>,
    /// 次は画面のすべての行を読む
    full: bool,
    rows: u16,
    dirty: bool,
}

// TrackedRef は生ポインタを持つので Send ではない。Vt は Mutex の中でだけ使う
unsafe impl Send for Vt {}

/// 編集スレッドに渡すもの
#[derive(Debug, Default)]
pub struct Snapshot {
    /// 前に渡した行は、もう要らない（スクロールバックが消された）。`committed` より先に当てはめる
    pub cleared: bool,
    /// 前に渡した行のうち、論理行が続いている末尾の行は、`committed` で渡し直す
    pub reopen: bool,
    /// 前の snapshot の後に、画面から押し出された行
    pub committed: Vec<Row>,
    /// 画面のすべての行
    pub screen: Vec<Row>,
    /// 画面の先頭の、もう写した行の数（幅を広げて折り返しが減ると、写した行が画面に戻ることがある）
    pub skip: usize,
    /// カーソル（桁、行）と、その見せ方
    pub cursor: (u16, u16),
    pub look: CursorLook,
    pub alternate: bool,
    /// アプリがマウスの報告を使っている
    pub mouse: bool,
    /// 代替画面でのホイールを、矢印のキーとして送る（DEC 1007）
    pub alt_scroll: bool,
    /// カーソルがプロンプトの行にある（シェル統合のあるシェルが、入力を待っている）
    pub at_prompt: bool,
}

/// [`Vt::snapshot`] の結果
#[derive(Debug)]
pub enum Taken {
    /// 変わっていない
    Same,
    /// アプリが描いている途中（同期出力）。この時間が経ったら、もう一度見る
    Hold(Duration),
    New(Box<Snapshot>),
}

/// 特殊なキー（文字と、Shift ＋ TAB でないもの）
fn special(key: syake_protocol::msg::Key) -> Option<syake_vt::Key> {
    use syake_protocol::msg::Key as K;
    use syake_vt::Key as V;
    Some(match key {
        K::Char(_) => return None,
        K::Enter => V::Enter,
        K::Backspace => V::Backspace,
        K::Tab | K::BackTab => V::Tab,
        K::Left => V::Left,
        K::Right => V::Right,
        K::Up => V::Up,
        K::Down => V::Down,
        K::PageUp => V::PageUp,
        K::PageDown => V::PageDown,
        K::Home => V::Home,
        K::End => V::End,
        K::Esc => V::Escape,
        K::Delete => V::Delete,
        K::Insert => V::Insert,
        K::F(n) => V::F(n),
    })
}

/// 文字のキーのバイト列。`kitty` は、アプリが有効にした kitty keyboard protocol のフラグ
fn encode_char(c: char, ctrl: bool, alt: bool, kitty: u8) -> Vec<u8> {
    let plain = !ctrl && !alt;
    // 1: 区別できないキー（修飾キー付きの文字）を CSI u で。8: すべてのキーを CSI u で
    if (kitty & 1 != 0 && !plain) || kitty & 8 != 0 {
        let lower = c.to_lowercase().next().unwrap_or(c);
        let mods = 1 + u32::from(lower != c) + 2 * u32::from(alt) + 4 * u32::from(ctrl);
        let text = if plain && kitty & 16 != 0 { format!(";{}", c as u32) } else { String::new() };
        return match (mods, text.is_empty()) {
            (1, true) => format!("\x1b[{}u", lower as u32),
            _ => format!("\x1b[{};{mods}{text}u", lower as u32),
        }
        .into_bytes();
    }
    let mut out = Vec::new();
    if alt {
        out.push(0x1b);
    }
    let control = match c.to_ascii_lowercase() {
        _ if !ctrl => None,
        c @ 'a'..='z' => Some(c as u8 - b'a' + 1),
        ' ' | '@' | '2' => Some(0),
        '[' | '3' => Some(0x1b),
        '\\' | '4' => Some(0x1c),
        ']' | '5' => Some(0x1d),
        '^' | '6' => Some(0x1e),
        '/' | '_' | '7' => Some(0x1f),
        '?' | '8' => Some(0x7f),
        _ => None,
    };
    match control {
        Some(b) => out.push(b),
        None => out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes()),
    }
    out
}

/// render state の行を写す。行末の、見た目の無い空白は落とす（折り返している行は残す）
fn screen_row(rows: &mut syake_vt::Rows<'_>, palette: &[syake_vt::Rgb; 256], wraps: bool) -> Row {
    let mut text = String::new();
    let mut colors: Vec<(std::ops::Range<usize>, Attr)> = Vec::new();
    let mut keep = 0;
    let mut chars = Vec::new();
    let mut cells = rows.cells();
    while cells.next_cell() {
        // 2 桁の文字の右半分と、右端に入らなかった 2 桁の文字の空きは、文字ではない
        if matches!(cells.wide(), Wide::SpacerTail | Wide::SpacerHead) {
            continue;
        }
        let style = cells.style();
        let mut a = style_attr(&style);
        let start = text.len();
        cells.graphemes(&mut chars);
        let hidden = style.flags & syake_vt::ffi::GHOSTTY_STYLE_FLAG_INVISIBLE != 0;
        if chars.is_empty() || hidden {
            text.push(' ');
            // 背景だけのセルは、色をスタイルではなくセルに持つ
            if a.is_none()
                && let Some(bg) = cells.bg()
            {
                let i = palette.iter().position(|p| *p == bg);
                a = Some(Attr {
                    bg: Some(i.map_or(Rgb::Rgb(bg.r, bg.g, bg.b), |i| Rgb::Index(i as u8))),
                    ..Attr::default()
                });
            }
        } else {
            text.extend(chars.iter());
        }
        let end = text.len();
        let seen = a.is_some_and(|a| a.bg.is_some() || a.flags & (attr::REVERSE | attr::UNDERLINE | attr::STRIKE) != 0);
        if &text[start..end] != " " || seen {
            keep = end;
        }
        if let Some(a) = a {
            match colors.last_mut() {
                Some((r, prev)) if *prev == a && r.end == start => r.end = end,
                _ => colors.push((start..end, a)),
            }
        }
    }
    if !wraps {
        text.truncate(keep);
        colors.retain_mut(|(r, _)| {
            r.end = r.end.min(keep);
            r.start < r.end
        });
    }
    Row { text, wraps, prompt_cols: 0, prompt_start: false, colors }
}

impl Vt {
    fn new(cols: u16, rows: u16, limit: usize, effects: Box<dyn Effects>) -> syake_vt::Result<Vt> {
        let mut term = Terminal::new(cols, rows, effects)?;
        term.set_scrollback_max_bytes(SCROLLBACK_BYTES)?;
        // 写した行を、画面に戻さない（広げたら下が空く）
        term.set_resize_pull_scrollback(false)?;
        // 画像は見せられないので、使えないと答える
        term.set_kitty_image_storage_limit(0)?;
        term.set_xtversion(&format!("syake {}", env!("CARGO_PKG_VERSION")))?;
        term.resize(cols, rows, CELL.0, CELL.1)?;
        Ok(Vt {
            term,
            render: RenderState::new()?,
            keys: KeyEncoder::new()?,
            mouse: MouseEncoder::new()?,
            next: None,
            next_y: 0,
            committed: VecDeque::new(),
            limit: limit.max(1),
            open: 0,
            reopen: false,
            cleared: false,
            screen: Vec::new(),
            full: true,
            rows,
            dirty: true,
        })
    }

    fn active_top(&self) -> u32 {
        (self.term.total_rows() as u32).saturating_sub(self.rows as u32)
    }

    fn feed(&mut self, data: &[u8]) {
        for piece in data.chunks(FEED_CHUNK) {
            self.term.vt_write(piece);
            if !self.term.is_alternate_screen() {
                self.commit();
            }
        }
        self.dirty = true;
    }

    /// まだ写していない最初の行の位置を求める。スクロールバックが消されていれば、写したものを捨てる
    fn sync_next(&mut self) -> u32 {
        let y = match &self.next {
            None => 0,
            Some(r) => r.screen_row(&self.term).unwrap_or(0),
        };
        // 上限で古い行が捨てられても、写していない行より前はなくならない。前にあったものが無ければ、消された
        if y == 0 && self.next_y > 0 {
            self.cleared = true;
            self.committed.clear();
            self.open = 0;
        }
        self.next_y = y;
        y
    }

    /// 画面から押し出された行を写す
    fn commit(&mut self) {
        let start = self.sync_next();
        let top = self.active_top();
        if start >= top {
            return;
        }
        for y in start..top {
            if self.committed.len() >= self.limit {
                self.committed.pop_front();
                self.cleared = true;
            }
            let mut row = read_row(&self.term, y, true);
            row.wraps &= self.open < LONG_LINE;
            self.open = if row.wraps { self.open + 1 } else { 0 };
            self.committed.push_back(row);
        }
        self.next = self.term.track(0, top).ok();
        self.next_y = top;
    }

    /// 前の snapshot の後に変わっていれば、渡すものを作る
    pub fn snapshot(&mut self) -> Taken {
        if !self.dirty {
            return Taken::Same;
        }
        if let Some(d) = self.term.render_hold(HOLD_MAX) {
            return Taken::Hold(d);
        }
        self.dirty = false;
        // 同期出力の始まりで写した render state があれば、変わった行の印はそちらが持っているので、乗り換える
        if let Some(r) = self.term.take_held_render_state() {
            self.render = r;
            self.full = true;
        }
        let _ = self.render.update(&self.term);
        let (cols, rows) = self.render.size();
        let full = std::mem::take(&mut self.full)
            || self.render.dirty() == syake_vt::Dirty::Full
            || self.screen.len() != rows as usize;
        self.screen.resize(rows as usize, Row::default());
        let palette = self.render.colors().palette;
        let top = self.active_top();
        let term = &self.term;
        let mut it = if full { self.render.all_rows() } else { self.render.dirty_rows() };
        while let Some(y) = if full { it.next_row() } else { it.next_dirty() } {
            let at = top + y as u32;
            let mut row = screen_row(&mut it, &palette, term.row_wraps(at));
            let prompt = term.row_prompt(at);
            if prompt != RowPrompt::None {
                row.prompt_start = prompt == RowPrompt::Prompt;
                row.prompt_cols =
                    (0..cols).rev().find(|&x| term.cell_semantic(x, at) == CellSemantic::Prompt).map_or(0, |x| x + 1);
            }
            if let Some(slot) = self.screen.get_mut(y as usize) {
                *slot = row;
            }
        }
        self.render.clean();
        let c = self.render.cursor();
        let cursor = c.pos.unwrap_or_else(|| self.term.cursor());
        let look = match c.shape {
            _ if !c.visible => CursorLook::Hidden,
            CursorShape::Bar => CursorLook::Bar,
            CursorShape::Underline => CursorLook::Underline,
            _ => CursorLook::Block,
        };
        let alternate = self.term.is_alternate_screen();
        let skip = if alternate { 0 } else { self.sync_next().saturating_sub(top) as usize };
        Taken::New(Box::new(Snapshot {
            cleared: std::mem::take(&mut self.cleared),
            reopen: std::mem::take(&mut self.reopen),
            committed: std::mem::take(&mut self.committed).into(),
            screen: self.screen.clone(),
            skip,
            cursor,
            look,
            alternate,
            mouse: self.term.mouse_tracking(),
            alt_scroll: self.term.mode(Mode::MOUSE_ALTERNATE_SCROLL),
            at_prompt: !alternate && self.term.row_prompt(top + cursor.1 as u32) != RowPrompt::None,
        }))
    }

    fn resize(&mut self, cols: u16, rows: u16) {
        // 折り返しの途中まで写していれば、その論理行の始めから写し直す（折り返しの位置が変わるため）
        if self.open > 0 && !self.term.is_alternate_screen() {
            let start = self.sync_next().saturating_sub(self.open as u32);
            self.next = self.term.track(0, start).ok();
            for _ in 0..std::mem::take(&mut self.open) {
                // 渡していない分は取り消し、渡した分は捨ててもらう
                self.reopen |= self.committed.pop_back().is_none();
            }
        }
        if self.term.resize(cols, rows, CELL.0, CELL.1).is_ok() {
            self.rows = rows;
            self.full = true;
            self.dirty = true;
            if !self.term.is_alternate_screen() {
                // 折り返しが変わると、位置も変わる（消されたのではない）
                self.next_y = 0;
                self.commit();
            }
        }
    }

    /// キーを送る列にする（端末のモードに従う）
    fn encode_key(&mut self, ev: KeyEv, shift: bool) -> Vec<u8> {
        use syake_protocol::msg::Key;
        if let Key::Char(c) = ev.key {
            return encode_char(c, ev.ctrl, ev.alt, self.term.kitty_keyboard_flags());
        }
        let Some(k) = special(ev.key) else { return Vec::new() };
        let mods = Mods { shift: shift || ev.key == Key::BackTab, ctrl: ev.ctrl, alt: ev.alt };
        self.keys.encode(&self.term, k, mods)
    }
}

/// 端末からの知らせ
#[derive(Debug, Default)]
pub struct Info {
    /// カレントディレクトリ（OSC 7。URI のまま）
    pub pwd: Option<String>,
    /// タイトル（OSC 0 / 2）
    pub title: Option<String>,
    /// アプリがクリップボードに書こうとしたもの（OSC 52）
    pub clipboard: Vec<String>,
    /// 通知（OSC 9 / 777。題と本文）
    pub notes: Vec<(String, String)>,
    /// 子プロセスが終わった
    pub exited: Option<ExitStatus>,
    /// テスト: PTY を使わないときに書いたもの
    pub sent: Vec<u8>,
}

struct Fx {
    slot: Arc<Mutex<WriterSlot>>,
    info: Arc<Mutex<Info>>,
}

/// 溜める通知とクリップボードの数の上限（アプリが出し続けても増えないように）
const NOTES_MAX: usize = 16;

impl Effects for Fx {
    fn write_pty(&mut self, data: &[u8]) {
        self.slot.lock().expect("毒されない").write(data);
    }
    fn pwd_changed(&mut self, pwd: &str) {
        self.info.lock().expect("毒されない").pwd = Some(pwd.to_string());
    }
    fn title_changed(&mut self, title: &str) {
        self.info.lock().expect("毒されない").title = Some(title.to_string());
    }
    fn clipboard_write(&mut self, text: &str) -> bool {
        let mut i = self.info.lock().expect("毒されない");
        if i.clipboard.len() < NOTES_MAX {
            i.clipboard.push(text.to_string());
        }
        true
    }
    fn desktop_notification(&mut self, title: &str, body: &str) {
        let mut i = self.info.lock().expect("毒されない");
        if i.notes.len() < NOTES_MAX {
            i.notes.push((title.to_string(), body.to_string()));
        }
    }
}

/// 動いている端末 1 つ
pub struct Session {
    pub vt: Arc<Mutex<Vt>>,
    pub info: Arc<Mutex<Info>>,
    pty: Option<Pty>,
    size: (u16, u16),
}

fn vt_error(e: syake_vt::Error) -> std::io::Error {
    std::io::Error::other(format!("端末を作れない: {e:?}"))
}

impl Session {
    /// コマンドを PTY で起動する。`limit` は、渡すまでに溜める行の上限
    pub fn spawn(req: SpawnReq, limit: usize, wake: Wake) -> std::io::Result<Session> {
        let info = Arc::new(Mutex::new(Info::default()));
        let slot = Arc::new(Mutex::new(WriterSlot::default()));
        let fx = Fx { slot: slot.clone(), info: info.clone() };
        let vt = Arc::new(Mutex::new(Vt::new(req.cols, req.rows, limit, Box::new(fx)).map_err(vt_error)?));
        let opts = PtyOptions {
            argv: req.argv,
            cwd: Some(req.cwd),
            env: req.env,
            cols: req.cols,
            rows: req.rows,
            conpty_search: syake_pty::default_conpty_search(None),
            flags: 0,
        };
        let (v, w) = (vt.clone(), wake.clone());
        let (i, w2) = (info.clone(), wake);
        let pty = Pty::spawn(
            &opts,
            move |data| {
                v.lock().expect("毒されない").feed(data);
                w();
            },
            move |status| {
                i.lock().expect("毒されない").exited = Some(status);
                w2();
            },
        )?;
        slot.lock().expect("毒されない").connect(pty.writer());
        for warning in pty.warnings() {
            log!("vterm: {warning}");
        }
        Ok(Session { vt, info, pty: Some(pty), size: (req.cols, req.rows) })
    }

    /// テスト: PTY を使わない（[`Session::feed`] で出力を渡し、書いたものは [`Info::sent`] に溜まる）
    #[cfg(test)]
    pub fn detached(cols: u16, rows: u16, limit: usize) -> Session {
        let info = Arc::new(Mutex::new(Info::default()));
        let fx = Fx { slot: Arc::default(), info: info.clone() };
        let vt = Arc::new(Mutex::new(Vt::new(cols, rows, limit, Box::new(fx)).unwrap()));
        Session { vt, info, pty: None, size: (cols, rows) }
    }

    #[cfg(test)]
    pub fn feed(&self, data: &[u8]) {
        self.vt.lock().expect("毒されない").feed(data);
    }

    pub fn write(&self, data: &[u8]) {
        match &self.pty {
            Some(p) => {
                p.write(data);
            }
            None => self.info.lock().expect("毒されない").sent.extend_from_slice(data),
        }
    }

    pub fn key(&self, ev: KeyEv, shift: bool) {
        let bytes = self.vt.lock().expect("毒されない").encode_key(ev, shift);
        self.write(&bytes);
    }

    /// 文字列を貼り付ける。アプリがブラケットペーストを使っていれば、印で囲む（中の終わりの印は除く。貼り付けた
    /// ものの続きを、打ったキーに見せないため）
    pub fn paste(&self, text: &str) {
        let bracketed = self.vt.lock().expect("毒されない").term.mode(Mode::BRACKETED_PASTE);
        let text = text.replace("\r\n", "\n").replace('\n', "\r");
        if bracketed {
            let body = text.replace("\x1b[201~", "").replace('\x1b', "");
            self.write(format!("\x1b[200~{body}\x1b[201~").as_bytes());
        } else {
            self.write(text.as_bytes());
        }
    }

    /// マウスの操作を送る。`at` は端末の中の (桁, 行)
    pub fn mouse(&self, action: MouseAction, button: MouseButton, at: (u16, u16)) {
        let bytes = {
            let mut vt = self.vt.lock().expect("毒されない");
            let g = MouseGeometry {
                screen_width: self.size.0 as u32 * CELL.0,
                screen_height: self.size.1 as u32 * CELL.1,
                cell_width: CELL.0,
                cell_height: CELL.1,
                padding: 0,
            };
            let pos = ((at.0 as u32 * CELL.0 + CELL.0 / 2) as f32, (at.1 as u32 * CELL.1 + CELL.1 / 2) as f32);
            let Vt { mouse, term, .. } = &mut *vt;
            mouse.encode(term, g, action, Some(button), action != MouseAction::Release, pos, Mods::default())
        };
        self.write(&bytes);
    }

    /// 本文の色をアプリに伝える（色の問い合わせに答えるため。テーマが決めているときだけ）
    pub fn set_colors(&self, fg: Option<Rgb>, bg: Option<Rgb>) {
        let (Some(Rgb::Rgb(r, g, b)), Some(Rgb::Rgb(x, y, z))) = (fg, bg) else { return };
        let mut vt = self.vt.lock().expect("毒されない");
        let _ = vt.term.set_default_colors(syake_vt::Rgb { r, g, b }, syake_vt::Rgb { r: x, g: y, b: z }, None);
        vt.term.set_dark(x as u32 + y as u32 + (z as u32) < 384);
    }

    /// スクロールバックを消し、画面はアプリに描き直してもらう（C-l）
    pub fn clear(&self) {
        {
            let mut vt = self.vt.lock().expect("毒されない");
            vt.feed(b"\x1b[3J");
            vt.committed.clear();
            vt.cleared = true;
            vt.open = 0;
        }
        self.write(b"\x0c");
    }

    pub fn size(&self) -> (u16, u16) {
        self.size
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        if self.size == (cols, rows) {
            return;
        }
        self.size = (cols, rows);
        if let Some(p) = &self.pty {
            let _ = p.resize(cols, rows);
        }
        self.vt.lock().expect("毒されない").resize(cols, rows);
    }

    /// 閉じる（子と子孫を止めるまで待つことがあるので、別のスレッドで）。閉じ終わったら値を送る
    pub fn close(mut self) -> std::sync::mpsc::Receiver<()> {
        let (tx, rx) = std::sync::mpsc::channel();
        match self.pty.take() {
            Some(mut p) => {
                std::thread::spawn(move || {
                    p.close(Duration::from_millis(500));
                    let _ = tx.send(());
                });
            }
            None => {
                let _ = tx.send(());
            }
        }
        rx
    }
}

/// コマンドの行を、プログラムと引数に分ける。空白で区切り、`"` で囲んだ中の空白は残す（`\` は Windows のパスの
/// 区切りなので、逃がしとして扱わない）。全体が 1 つのファイルのパスなら、分けない
pub fn split_command(line: &str) -> Vec<String> {
    let line = line.trim();
    if line.contains(' ') && std::path::Path::new(line).is_file() {
        return vec![line.to_string()];
    }
    let mut out = Vec::new();
    let (mut cur, mut quoted, mut any) = (String::new(), false, false);
    for c in line.chars() {
        match c {
            '"' => (quoted, any) = (!quoted, true),
            c if c.is_whitespace() && !quoted => {
                if any {
                    out.push(std::mem::take(&mut cur));
                }
                any = false;
            }
            c => {
                cur.push(c);
                any = true;
            }
        }
    }
    if any {
        out.push(cur);
    }
    out
}

/// PATH にあるシェル（設定に候補が無いとき）。先頭は、既定のシェル
pub fn installed_shells() -> Vec<String> {
    let names: &[&str] = if cfg!(windows) {
        &["pwsh.exe", "powershell.exe", "cmd.exe", "nyagos.exe", "nu.exe"]
    } else {
        &["zsh", "bash", "fish", "nu", "sh"]
    };
    // 同じ名前（$SHELL の /bin/zsh と、PATH の zsh）は 1 つにする
    let base = |s: &str| s.rsplit(['/', '\\']).next().unwrap_or(s).to_lowercase();
    let mut out = vec![crate::comint::default_program()];
    for n in names {
        if crate::comint::find_in_path(n).is_some() && !out.iter().any(|o| base(o) == base(n)) {
            out.push(n.to_string());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snap(s: &Session) -> Snapshot {
        match s.vt.lock().unwrap().snapshot() {
            Taken::New(x) => *x,
            t => panic!("渡すものが無い: {t:?}"),
        }
    }

    fn texts(rows: &[Row]) -> Vec<&str> {
        rows.iter().map(|r| r.text.as_str()).collect()
    }

    #[test]
    fn 画面と_押し出された行() {
        let s = Session::detached(10, 3, 100);
        s.feed("l1\r\nl2\r\n日本語日本語\r\nl4\r\nab".as_bytes());
        let x = snap(&s);
        assert_eq!(texts(&x.committed), ["l1", "l2", "日本語日本"]);
        assert!(x.committed[2].wraps);
        assert_eq!(texts(&x.screen), ["語", "l4", "ab"]);
        assert_eq!((x.cursor, x.skip, x.cleared), ((2, 2), 0, false));
        assert!(matches!(s.vt.lock().unwrap().snapshot(), Taken::Same));
        // 変わった行だけ読んでも、画面はそろう
        s.feed(b"\x1b[1;1HXY");
        let x = snap(&s);
        assert_eq!(texts(&x.screen), ["XY", "l4", "ab"]);
        assert!(x.committed.is_empty());
    }

    #[test]
    fn 右端に入らない_2_桁の文字の空きは文字にしない() {
        let s = Session::detached(5, 2, 100);
        s.feed("あいうえお\r\nx\r\ny".as_bytes());
        let x = snap(&s);
        assert_eq!(texts(&x.committed), ["あい", "うえ", "お"]);
        assert!(x.committed[0].wraps && x.committed[1].wraps);
    }

    #[test]
    fn 代替画面から戻ると_元の画面() {
        let s = Session::detached(10, 3, 100);
        s.feed(b"a\r\nb\r\nc\r\nd\x1b[?1049h\x1b[H\x1b[2Jfull\x1b[?25l\x1b[?1000h");
        let x = snap(&s);
        assert!(x.alternate && x.mouse);
        assert_eq!(texts(&x.screen), ["full", "", ""]);
        assert_eq!(x.look, CursorLook::Hidden);
        s.feed(b"\x1b[?1000l\x1b[?25h\x1b[?1049l");
        let x = snap(&s);
        assert!(!x.alternate && !x.mouse);
        assert_eq!(texts(&x.screen), ["b", "c", "d"]);
        assert_eq!(texts(&x.committed), ["a"], "代替画面に移る前に押し出された行は、戻ったときに写す");
    }

    #[test]
    fn clear_でスクロールバックを消す() {
        let s = Session::detached(10, 3, 100);
        s.feed(b"1\r\n2\r\n3\r\n4\r\n5\r\n6");
        assert_eq!(texts(&snap(&s).committed), ["1", "2", "3"]);
        s.feed(b"\x1b[H\x1b[2J\x1b[3J$ ");
        let x = snap(&s);
        assert!(x.cleared);
        assert!(x.committed.is_empty(), "{x:?}");
        assert_eq!(texts(&x.screen)[0].trim_end(), "$");
        // その後の行は、ふつうに写す
        s.feed(b"a\r\nb\r\nc\r\nd");
        let x = snap(&s);
        assert!(!x.cleared);
        assert_eq!(texts(&x.committed), ["$ a"]);
    }

    #[test]
    fn 大きさを変えても_行を失わず_重ねない() {
        let mut s = Session::detached(10, 4, 100);
        s.feed(b"1\r\n2\r\n3\r\n4\r\nabcdefghijKLM\r\n$ ");
        let mut all: Vec<Row> = snap(&s).committed;
        let mut last = Vec::new();
        for (c, r) in [(10, 2), (10, 6), (20, 6), (6, 3), (30, 5)] {
            s.resize(c, r);
            let x = snap(&s);
            assert!(!x.cleared, "{c}x{r}");
            if x.reopen {
                let keep = all.iter().rposition(|r| !r.wraps).map_or(0, |i| i + 1);
                all.truncate(keep);
            }
            all.extend(x.committed);
            last = x.screen[x.skip..].to_vec();
        }
        let mut t = String::new();
        for r in all.iter().chain(&last) {
            t.push_str(&r.text);
            if !r.wraps {
                t.push('\n');
            }
        }
        assert_eq!(t.trim_end(), "1\n2\n3\n4\nabcdefghijKLM\n$");
    }

    #[test]
    fn 色と背景だけのセル() {
        let s = Session::detached(12, 2, 100);
        s.feed(b"\x1b[7;31mr\x1b[0m\x1b[2md\x1b[0m \x1b[44m\x1b[K\x1b[0m\r\n\x1b[8mpw\x1b[0m");
        let x = snap(&s);
        let r = &x.screen[0];
        assert_eq!(r.text.len(), 12, "背景の色の付いた空白は残す: {r:?}");
        // 反転: 見える背景が赤
        assert_eq!(r.colors[0].1, Attr { fg: None, bg: Some(Rgb::Index(1)), flags: attr::REVERSE });
        assert_eq!(r.colors[1].1, Attr { fg: None, bg: None, flags: attr::DIM });
        assert_eq!(r.colors[2], (3..12, Attr { fg: None, bg: Some(Rgb::Index(4)), flags: 0 }));
        assert_eq!(x.screen[1].text, "", "隠した文字は出さない");
    }

    #[test]
    fn 同期出力の間は渡さない() {
        let s = Session::detached(10, 2, 100);
        s.feed(b"a");
        snap(&s);
        s.feed(b"\x1b[?2026h\x1b[Hb");
        assert!(matches!(s.vt.lock().unwrap().snapshot(), Taken::Hold(_)));
        s.feed(b"\x1b[2;1Hc\x1b[?2026l");
        assert_eq!(texts(&snap(&s).screen), ["b", "c"]);
        // その後の差分も取りこぼさない
        s.feed(b"\x1b[1;1Hz");
        assert_eq!(texts(&snap(&s).screen), ["z", "c"]);
    }

    #[test]
    fn カーソルの形() {
        let s = Session::detached(10, 2, 100);
        for (seq, look) in
            [("\x1b[6 q", CursorLook::Bar), ("\x1b[4 q", CursorLook::Underline), ("\x1b[2 q", CursorLook::Block)]
        {
            s.feed(seq.as_bytes());
            assert_eq!(snap(&s).look, look);
        }
    }

    #[test]
    fn キーと貼り付けを送る() {
        use syake_protocol::msg::Key;
        let s = Session::detached(10, 3, 100);
        let sent = || String::from_utf8(std::mem::take(&mut s.info.lock().unwrap().sent)).unwrap();
        for (ev, shift, want) in [
            (KeyEv::ch('日'), false, "日"),
            (KeyEv::ctrl('c'), false, "\x03"),
            (KeyEv::ctrl(' '), false, "\0"),
            (KeyEv::ctrl('/'), false, "\x1f"),
            (KeyEv::alt('x'), false, "\x1bx"),
            (KeyEv { key: Key::Char('a'), ctrl: true, alt: true }, false, "\x1b\x01"),
            (KeyEv::plain(Key::Enter), false, "\r"),
            (KeyEv { key: Key::Enter, ctrl: false, alt: true }, false, "\x1b\r"),
            (KeyEv::plain(Key::Backspace), false, "\x7f"),
            (KeyEv::plain(Key::Esc), false, "\x1b"),
            (KeyEv::plain(Key::Up), false, "\x1b[A"),
            (KeyEv::plain(Key::Up), true, "\x1b[1;2A"),
            (KeyEv { key: Key::Right, ctrl: true, alt: false }, false, "\x1b[1;5C"),
            (KeyEv::plain(Key::BackTab), false, "\x1b[Z"),
            (KeyEv::plain(Key::F(5)), false, "\x1b[15~"),
        ] {
            s.key(ev, shift);
            assert_eq!(sent(), want, "{ev:?}");
        }
        // アプリケーションカーソルキー
        s.feed(b"\x1b[?1h");
        s.key(KeyEv::plain(Key::Up), false);
        assert_eq!(sent(), "\x1bOA");
        // kitty keyboard protocol
        s.feed(b"\x1b[>1u");
        s.key(KeyEv::ctrl('c'), false);
        assert_eq!(sent(), "\x1b[99;5u");
        s.key(KeyEv::ch('A'), false);
        assert_eq!(sent(), "A");
        // 貼り付け
        s.paste("a\r\nb\n");
        assert_eq!(sent(), "a\rb\r");
        s.feed(b"\x1b[?2004h");
        s.paste("a\nb\x1b[201~c");
        assert_eq!(sent(), "\x1b[200~a\rbc\x1b[201~");
        // 端末への問い合わせの答えは、PTY に返る（ここでは繋いでいないので溜まるだけ）
        s.feed(b"\x1b[?1000h\x1b[?1006h");
        s.mouse(MouseAction::Press, MouseButton::Left, (3, 1));
        assert_eq!(sent(), "\x1b[<0;4;2M");
    }

    #[test]
    fn コマンドの行を分ける() {
        assert_eq!(split_command(" zsh  -l "), ["zsh", "-l"]);
        assert_eq!(
            split_command(r#""C:\Program Files\PowerShell\7\pwsh.exe" -NoLogo"#),
            [r"C:\Program Files\PowerShell\7\pwsh.exe", "-NoLogo"]
        );
        assert!(split_command("  ").is_empty());
        assert!(!installed_shells().is_empty());
    }
}
