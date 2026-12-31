//! 埋め込みの端末（M-x vterm。docs/concept-r4.md §5-23）の、エディタの側。
//!
//! - コマンドは PTY で動かし、画面は libghostty-vt で作る（[`crate::vterm`]）
//! - バッファ（読み取り専用）は 2 つに分かれる:
//!   1. スクロールバック（画面から押し出された行。もう書き換わらない）。折り返した行は、1 つの論理行につなぐ
//!   2. いまの画面（`live_start`〜末尾。届くたびに作り直す）
//! - 端末にキーを送っている間（semi-char、char）は、バッファではなく端末の画面をそのまま描き、カーソルも端末の
//!   ものを出す。ポイントは、いつも端末のカーソルの位置に置く
//! - emacs モードは、出力を写し続けながら、ふつうのバッファとして読む。コピーモードは、写すのを止めて読む
//! - 色とプロンプトの印は、論理行ごとに持つ（[`LineMeta`]。バッファの行と 1 対 1）

use std::collections::{HashMap, VecDeque};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use syake_i18n::tr;

use steel::SteelVal;
use syake_buffer::{AnchorId, Buffer};
use syake_protocol::msg::{
    Attr, CursorLook, Key, KeyEv, KeyMode, MouseEv, MouseKind, Row as SpanRow, Span, Wheel, style,
};
use syake_vt::{MouseAction, MouseButton};

use super::Editor;
use super::keymap::{self, Cmd, Lookup};
use super::mouse::Drag;
use super::render::Top;
use crate::comint::{self, Row, SpawnReq};
use crate::vterm::{Session, Snapshot, Taken, byte_at_col};

type R = Result<(), String>;

/// 続けて届く出力を写す間隔（キーを打った直後は、待たずに写す）
const REDRAW: Duration = Duration::from_millis(16);
/// キーを打った後、エコーを待たずに写す時間
const ECHO: Duration = Duration::from_millis(60);
/// 起動してすぐに失敗したら、バッファを残す（エラーを読めるように）
const EARLY: Duration = Duration::from_secs(2);

/// キーの扱い
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mode {
    /// 決まったキー（terminal.editor_keys と C-c）のほかは、端末に送る
    Semi,
    /// すべてのキーを端末に送る（M-RET で戻る）
    Char,
    /// 送らない。出力は写し続ける
    Emacs,
    /// 送らない。写すのも止める。`auto` は、スクロールで入ったもの（末尾まで戻れば、端末に戻る）
    Copy { auto: bool },
}

impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Mode::Semi => "semi-char",
            Mode::Char => "char",
            Mode::Emacs => "emacs",
            Mode::Copy { .. } => "copy",
        }
    }

    pub fn by_name(s: &str) -> Option<Mode> {
        [Mode::Semi, Mode::Char, Mode::Emacs, Mode::Copy { auto: false }].into_iter().find(|m| m.name() == s)
    }

    /// 端末にキーを送る（画面をそのまま描く）
    fn live(self) -> bool {
        matches!(self, Mode::Semi | Mode::Char)
    }
}

/// 論理行 1 つに付くもの。位置は、行の中のバイト数
#[derive(Clone, Debug, Default, PartialEq)]
struct LineMeta {
    colors: Vec<(Range<usize>, Attr)>,
    /// アプリが付けたリンク（OSC 8）
    links: Vec<(Range<usize>, Arc<str>)>,
    /// プロンプトの終わり
    prompt: Option<usize>,
    /// プロンプトの最初の行
    prompt_start: bool,
}

/// 端末のバッファの状態
pub(super) struct TermBuf {
    /// 動いている端末（終わったら None）
    session: Option<Session>,
    /// 動かしているコマンド（見せる名前）
    command: String,
    /// 終了コード（終わっていれば Some）
    exit: Option<Option<u32>>,
    pub(super) mode: Mode,
    dir: PathBuf,
    title: String,
    /// 終わったらバッファを閉じるか（None なら設定に従う）
    kill: Option<bool>,
    started: Instant,
    /// スクロールバックの行に付くもの
    lines: VecDeque<LineMeta>,
    /// 画面の行に付くもの
    live: Vec<LineMeta>,
    /// 画面の始まり（バイト）
    live_start: usize,
    /// 押し出されたが、論理行が画面の行へ続いている（折り返している）行
    pending: Vec<Row>,
    /// 端末の画面（写したもの）
    snap: Snapshot,
    /// 画面の行それぞれの始まり（`live_start` からのバイト数）
    row_starts: Vec<usize>,
    /// 端末のカーソル（`live_start` からのバイト数）
    cursor: usize,
    /// 最後に書いた版（拡張などがバッファを変えたことに気付くため）
    version: syake_buffer::Version,
    /// アプリがカーソルの形を変えたことがある（なければ、端末の既定の形のまま見せる）
    shaped: bool,
    /// 次に写してよい時刻と、写す予定の時刻
    next_at: Instant,
    due: Option<Instant>,
    typed_at: Option<Instant>,
}

impl TermBuf {
    fn new(
        session: Session,
        command: String,
        dir: PathBuf,
        kill: Option<bool>,
        version: syake_buffer::Version,
    ) -> Self {
        let now = Instant::now();
        TermBuf {
            session: Some(session),
            command,
            exit: None,
            mode: Mode::Semi,
            dir,
            title: String::new(),
            kill,
            started: now,
            lines: VecDeque::new(),
            live: Vec::new(),
            live_start: 0,
            pending: Vec::new(),
            snap: Snapshot::default(),
            row_starts: Vec::new(),
            cursor: 0,
            version,
            shaped: false,
            next_at: now,
            due: None,
            typed_at: None,
        }
    }

    fn is_live(&self) -> bool {
        self.session.is_some() && self.mode.live()
    }

    fn meta(&self, line: usize) -> Option<&LineMeta> {
        self.lines.get(line).or_else(|| self.live.get(line.checked_sub(self.lines.len())?))
    }
}

/// 行をつないだもの
#[derive(Default)]
struct Joined {
    text: String,
    lines: Vec<LineMeta>,
    /// 渡した行それぞれの始まり（バイト）
    starts: Vec<usize>,
}

/// 折り返した行を、改行を入れずにつなぐ。`terminate` なら最後の行にも改行を付ける
fn join(rows: &[Row], terminate: bool) -> Joined {
    let mut j = Joined::default();
    let (mut begin, mut meta) = (0, LineMeta::default());
    for (i, r) in rows.iter().enumerate() {
        let at = j.text.len() - begin;
        j.starts.push(j.text.len());
        meta.prompt_start |= r.prompt_start;
        if r.prompt_cols > 0 {
            meta.prompt = Some(at + byte_at_col(&r.text, r.prompt_cols as usize));
        }
        meta.colors.extend(r.colors.iter().map(|(rg, a)| (at + rg.start..at + rg.end, *a)));
        for (rg, u) in &r.links {
            let rg = at + rg.start..at + rg.end;
            match meta.links.last_mut() {
                // 折り返した先へ続くリンク
                Some((l, lu)) if l.end == rg.start && lu == u => l.end = rg.end,
                _ => meta.links.push((rg, u.clone())),
            }
        }
        j.text.push_str(&r.text);
        let last = i + 1 == rows.len();
        if last || !r.wraps {
            if !last || terminate {
                j.text.push('\n');
            }
            j.lines.push(std::mem::take(&mut meta));
            begin = j.text.len();
        }
    }
    j
}

/// 共通の先頭（文字の境界まで）のバイト数
fn common_prefix(a: &str, b: &str) -> usize {
    let mut n = a.bytes().zip(b.bytes()).take_while(|(x, y)| x == y).count();
    while !a.is_char_boundary(n) || !b.is_char_boundary(n) {
        n -= 1;
    }
    n
}

/// 画像を置く所（画面の桁、桁の数、置き場の文字）
type Cells = (usize, usize, Span);

/// リンクのうち、外の端末に伝えてよいもの（http、https、mailto。書けない文字は `%XX`）
fn web_links(links: impl IntoIterator<Item = (Range<usize>, Arc<str>)>) -> Vec<(Range<usize>, String)> {
    links.into_iter().filter_map(|(r, u)| Some((r, super::links::check_url(&u).ok()?))).collect()
}

/// 端末の行を、画面の行にする（幅 `cols` まで）。`cells` は、文字の代わりに画像を置く所。`links` なら、リンクも伝える
fn paint_row(r: &Row, cols: usize, cells: Option<&Vec<Cells>>, links: bool) -> SpanRow {
    let urls = if links { web_links(r.links.iter().cloned()) } else { Vec::new() };
    let mut out: SpanRow = Vec::new();
    let (mut w, mut ci) = (0, 0);
    let mut cells = cells.into_iter().flatten().peekable();
    // 文字のある所より右の画像も置けるように、行の後ろに空白を補う
    let end = cells.clone().map(|c| c.0 + c.1).max().unwrap_or(0);
    let used: usize = r.text.chars().map(|c| syake_vt::codepoint_width(c) as usize).sum();
    let tail = std::iter::repeat_n((r.text.len(), ' '), end.saturating_sub(used));
    let mut chars: VecDeque<(usize, char)> = VecDeque::new();
    let mut rest = r.text.char_indices().chain(tail);
    // 画像を置いた所の終わり
    let mut covered = 0;
    while let Some((i, c)) = chars.pop_front().or_else(|| rest.next()) {
        let cw = syake_vt::codepoint_width(c) as usize;
        if w + cw > cols {
            break;
        }
        // 2 桁の文字の途中から（途中まで）が画像なら、文字の代わりに空白を置く
        if cw > 1 && (cells.peek().is_some_and(|c| c.0 > w && c.0 < w + cw) || (w < covered && covered < w + cw)) {
            chars.extend(std::iter::repeat_n((i, ' '), cw));
            continue;
        }
        if cells.peek().is_some_and(|c| c.0 <= w) {
            let (x, n, span) = cells.next().expect("ある");
            covered = x + n;
            out.push(span.clone());
        }
        w += cw;
        if w <= covered {
            continue;
        }
        while r.colors.get(ci).is_some_and(|(rg, _)| rg.end <= i) {
            ci += 1;
        }
        let a = r.colors.get(ci).filter(|(rg, _)| rg.contains(&i)).map(|x| x.1);
        let u = urls.iter().find(|(rg, _)| rg.contains(&i)).map(|x| &x.1);
        match out.last_mut() {
            Some(s) if s.attr == a && s.style == style::TEXT && s.link.as_ref() == u => s.text.push(c),
            _ => out.push(Span { attr: a, link: u.cloned(), ..Span::new(c, style::TEXT) }),
        }
    }
    out
}

impl Editor {
    // -----------------------------------------------------------------------
    // 開く、終わる
    // -----------------------------------------------------------------------

    /// この OS の、シェルの候補と既定のシェル（コマンドの行。設定の [terminal]）。既定のものは、候補の先頭にする
    pub(super) fn vterm_shells(&self) -> (Vec<String>, String) {
        let g = &self.global;
        let (default, list) = if cfg!(windows) {
            (&g.terminal_windows_shell, &g.terminal_windows_shells)
        } else if cfg!(target_os = "macos") {
            (&g.terminal_macos_shell, &g.terminal_macos_shells)
        } else {
            (&g.terminal_linux_shell, &g.terminal_linux_shells)
        };
        let list: Vec<String> = list.iter().filter(|s| !s.trim().is_empty()).cloned().collect();
        let mut list = if list.is_empty() { crate::vterm::installed_shells() } else { list };
        let default = if default.trim().is_empty() { list[0].clone() } else { default.clone() };
        list.retain(|s| *s != default);
        list.insert(0, default.clone());
        (list, default)
    }

    /// 新しい端末のバッファを作って、ビュー `id` に出す。`name` はバッファの名前（重なれば番号を付ける）、`kill` は
    /// 終わったら閉じるか（None なら設定に従う）
    pub(super) fn vterm_open(
        &mut self,
        id: u32,
        name: &str,
        argv: &[String],
        dir: Option<PathBuf>,
        kill: Option<bool>,
    ) -> Result<u32, String> {
        let program = argv.first().ok_or_else(|| tr!("The command to run is empty"))?.clone();
        let cwd = dir.unwrap_or_else(|| self.default_directory(id));
        let (argv_os, mut env) = comint::launch_terminal(argv, &self.comint_files).map_err(|e| {
            tr!(
                "Cannot write the shell integration files to {dir}: {error}",
                dir = self.comint_files.display(),
                error = e
            )
        })?;
        // バッファは起動した後に作るので、番号だけ先に決める
        let inside = self.inside_env(0);
        let token = self.inside.len() as u64;
        env.push(inside);
        env.extend(self.comint_env.iter().cloned());
        let (cols, rows) = self.vterm_size(id);
        let req = SpawnReq { argv: argv_os, env, cwd: cwd.clone(), cols, rows };
        let images = self.vterm_images(id);
        let session = Session::spawn(req, self.global.terminal_scrollback, images, self.comint_wake_fn())
            .map_err(|e| tr!("Cannot start {program}: {error}", program, error = e))?;
        self.log_message(&tr!(
            "Started {command} in a terminal ({dir})",
            command = argv.join(" "),
            dir = cwd.display()
        ));
        let b = self.vterm_attach(id, name, session, argv.join(" "), cwd, kill);
        self.inside.insert(token, b);
        Ok(b)
    }

    fn vterm_attach(
        &mut self,
        id: u32,
        name: &str,
        session: Session,
        command: String,
        dir: PathBuf,
        kill: Option<bool>,
    ) -> u32 {
        // テーマが本文の色を決めていれば、アプリに伝える（色の問い合わせ、背景の明るさ）
        if let Some(l) = self.views.get(&id).map(|v| v.palette.style(style::TEXT)) {
            session.set_colors(l.fg, l.bg);
        }
        let b = self.create_buffer(name, Buffer::new());
        let e = self.bufs.get_mut(&b).expect("作った");
        e.read_only = true;
        e.vterm = Some(TermBuf::new(session, command.clone(), dir, kill, e.buf.version()));
        self.vterm_refresh(b);
        self.switch_to(id, b);
        self.ext_hook(None, b, "terminal-start", vec![super::ext::buffer_value(b), SteelVal::StringV(command.into())]);
        b
    }

    /// テスト: PTY を使わない端末を作って表示する
    #[cfg(test)]
    pub(super) fn vterm_test_open(&mut self, id: u32, session: Session) -> u32 {
        let dir = self.default_dir.clone();
        self.vterm_attach(id, "*vterm*", session, "test".into(), dir, None)
    }

    /// テスト: シェルが次の入力を待っている（最後の行がプロンプト）
    #[cfg(all(test, unix))]
    pub(super) fn poll_ready_for_test(&self, b: u32) -> bool {
        self.bufs[&b].vterm.as_ref().is_some_and(|t| t.snap.at_prompt)
    }

    #[cfg(test)]
    pub(super) fn vterm_session(&self, b: u32) -> Option<&Session> {
        self.bufs[&b].vterm.as_ref()?.session.as_ref()
    }

    /// 終わった: バッファを閉じるか、終わったことを書いて残す
    fn vterm_exited(&mut self, b: u32, code: Option<u32>) {
        let default_kill = self.global.terminal_kill_buffer_on_exit;
        let e = self.bufs.get_mut(&b).expect("ある");
        let t = e.vterm.as_mut().expect("端末のバッファ");
        if let Some(s) = t.session.take() {
            let _ = s.close();
        }
        let copying = matches!(t.mode, Mode::Copy { .. });
        let failed = code != Some(0) && t.started.elapsed() < EARLY;
        let kill = t.kill.unwrap_or(default_kill) && !copying && !failed;
        t.exit = Some(code);
        t.mode = Mode::Emacs;
        let msg = super::shell::exited(&t.command, code);
        let name = e.name.clone();
        self.log_message(&format!("{name}: {msg}"));
        let c = code.map_or(SteelVal::BoolV(false), |n| SteelVal::IntV(n as isize));
        self.ext_hook(None, b, "terminal-exit", vec![super::ext::buffer_value(b), c]);
        if kill {
            // フックが、まだバッファを読めるうちに
            self.ext_flush();
            if self.bufs.contains_key(&b) {
                self.kill_buffer_now(b);
            }
            return;
        }
        let e = self.bufs.get_mut(&b).expect("ある");
        let t = e.vterm.as_mut().expect("ある");
        let end = e.buf.len_bytes();
        let sep = if end == 0 || e.buf.slice(e.buf.prev_char(end)..end) == "\n" { "" } else { "\n" };
        e.buf.edit(end..end, &format!("{sep}{msg}\n"));
        e.buf.clear_undo();
        e.buf.set_base();
        t.version = e.buf.version();
        let end = e.buf.len_bytes();
        let ids: Vec<u32> = self.views.keys().copied().collect();
        for id in ids {
            self.for_each_window(id, |ed, w| {
                if !copying && ed.views[&w].buf == b {
                    ed.set_point(w, end);
                    ed.recenter_if_needed(w, end);
                }
            });
        }
    }

    pub(super) fn vterm_running(&self, b: u32) -> bool {
        self.bufs[&b].vterm.as_ref().is_some_and(|t| t.session.is_some())
    }

    /// バッファを閉じるとき: 端末を止める（裏のスレッドで）
    pub(super) fn vterm_buffer_killed(&mut self, b: u32) {
        if let Some(s) = self.bufs.get_mut(&b).and_then(|e| e.vterm.as_mut()).and_then(|t| t.session.take()) {
            let _ = s.close();
        }
    }

    /// バックエンドを止めるとき: すべての端末を止める（少しだけ待つ）
    pub fn vterm_shutdown(&mut self) {
        let sessions: Vec<Session> =
            self.bufs.values_mut().filter_map(|e| e.vterm.as_mut().and_then(|t| t.session.take())).collect();
        let waits: Vec<_> = sessions.into_iter().map(Session::close).collect();
        let until = Instant::now() + Duration::from_secs(3);
        for w in waits {
            let _ = w.recv_timeout(until.saturating_duration_since(Instant::now()));
        }
    }

    // -----------------------------------------------------------------------
    // 出力を写す
    // -----------------------------------------------------------------------

    fn vterm_sessions(&self) -> Vec<u32> {
        self.bufs
            .iter()
            .filter(|(_, e)| e.vterm.as_ref().is_some_and(|t| t.session.is_some()))
            .map(|(b, _)| *b)
            .collect()
    }

    /// 端末から届いたものを、バッファに写す（lib.rs が、起こされたときに呼ぶ）。続けて届くときは、間を空ける
    pub fn poll_vterm(&mut self) {
        let now = Instant::now();
        for b in self.vterm_sessions() {
            let t = self.bufs.get_mut(&b).and_then(|e| e.vterm.as_mut()).expect("ある");
            if now >= t.next_at || t.typed_at.is_some_and(|at| now < at + ECHO) {
                self.vterm_refresh(b);
            } else {
                t.due = Some(t.due.map_or(t.next_at, |d| d.min(t.next_at)));
            }
        }
    }

    /// 端末の大きさをウィンドウに合わせ、写す予定の時刻が来たものを写す。次に呼んでほしい時刻を返す
    pub fn vterm_tick(&mut self, now: Instant) -> Option<Instant> {
        let bufs = self.vterm_sessions();
        if bufs.is_empty() {
            return None;
        }
        // いくつものウィンドウに出していれば、最近キーを打ったクライアントの、選んでいるウィンドウに合わせる。
        // ミニバッファの候補でウィンドウが低くなっている間は、変えない
        let mut ids: Vec<u32> = self.views.keys().copied().collect();
        ids.sort_by_key(|id| std::cmp::Reverse(self.views[id].last_input));
        let mut seen: Vec<u32> = Vec::new();
        for id in ids {
            let reading = self.views[&id].mini.is_some();
            self.for_each_window(id, |ed, w| {
                let b = ed.views[&w].buf;
                if !bufs.contains(&b) || seen.contains(&b) {
                    return;
                }
                seen.push(b);
                let ((cols, rows), images) = (ed.vterm_size(w), ed.vterm_images(w));
                let t = ed.bufs.get_mut(&b).and_then(|e| e.vterm.as_mut()).expect("ある");
                let s = t.session.as_mut().expect("動いている");
                if !reading && s.resize(cols, rows, images) {
                    t.due = Some(now);
                }
            });
        }
        let mut next: Option<Instant> = None;
        for b in bufs {
            let due = |ed: &Editor| ed.bufs.get(&b).and_then(|e| e.vterm.as_ref()).and_then(|t| t.due);
            if due(self).is_some_and(|d| d <= now) {
                self.vterm_refresh(b);
            }
            if let Some(d) = due(self) {
                next = Some(next.map_or(d, |n| n.min(d)));
            }
        }
        next
    }

    /// ウィンドウに合わせた端末の大きさ
    fn vterm_size(&self, id: u32) -> (u16, u16) {
        (self.term_cols(id).clamp(2, 1000) as u16, self.views[&id].text_rows().clamp(1, 500) as u16)
    }

    pub(super) fn vterm_refresh(&mut self, b: u32) {
        let now = Instant::now();
        let Some(t) = self.bufs.get_mut(&b).and_then(|e| e.vterm.as_mut()) else { return };
        t.due = None;
        t.next_at = now + REDRAW;
        let Some(s) = t.session.as_ref() else { return };
        // 終わったかを先に見る（終わりは、出力を読み終えてから知らされる）
        let (pwd, title, clipboard, notes, exited) = {
            let mut i = s.info.lock().expect("毒されない");
            (i.pwd.take(), i.title.take(), std::mem::take(&mut i.clipboard), std::mem::take(&mut i.notes), i.exited)
        };
        let frozen = matches!(t.mode, Mode::Copy { .. }) && exited.is_none();
        let taken = if frozen { Taken::Same } else { s.vt.lock().expect("毒されない").snapshot() };
        let mut hooks = Vec::new();
        if let Some(p) = pwd.and_then(|u| comint::pwd_path(&u)).filter(|p| *p != t.dir) {
            hooks.push(("terminal-directory", p.display().to_string()));
            t.dir = p;
        }
        if let Some(x) = title.filter(|x| *x != t.title) {
            hooks.push(("terminal-title", x.clone()));
            t.title = x;
        }
        match taken {
            Taken::Same => {}
            Taken::Hold(d) => t.due = Some(now + d.max(Duration::from_millis(1))),
            Taken::New(snap) => self.vterm_apply(b, *snap),
        }
        for (name, text) in hooks {
            self.ext_hook(None, b, name, vec![super::ext::buffer_value(b), SteelVal::StringV(text.into())]);
        }
        for text in clipboard {
            // 最近使っているクライアントの端末にも書く
            let view = self.views.iter().max_by_key(|(_, v)| v.last_input).map(|(id, _)| *id);
            self.kill_new(view, text);
        }
        for (title, body) in notes {
            let name = self.bufs[&b].name.clone();
            let sep = if title.is_empty() || body.is_empty() { "" } else { ": " };
            self.echo_all(format!("{name}: {title}{sep}{body}"));
        }
        if let Some(status) = exited {
            self.vterm_exited(b, status.code);
        }
    }

    /// 端末の行をバッファに写す
    fn vterm_apply(&mut self, b: u32, mut snap: Snapshot) {
        let limit = self.global.terminal_scrollback;
        // このバッファを指すポイント（表示していないビューのものも）とマーク
        let mut anchors: Vec<AnchorId> = Vec::new();
        let ids: Vec<u32> = self.views.keys().copied().collect();
        for &id in &ids {
            self.for_each_window(id, |ed, w| anchors.extend(ed.views[&w].points.get(&b)));
        }
        let e = self.bufs.get_mut(&b).expect("ある");
        let t = e.vterm.as_mut().expect("端末のバッファ");
        anchors.push(e.point);
        let mark_at = anchors.len();
        anchors.push(e.mark);

        // 拡張などがバッファを変えていたら、いまの中身はすべてスクロールバックとみなす（色は失う）
        if t.version != e.buf.version() {
            let end = e.buf.len_bytes();
            if end > 0 && e.buf.slice(e.buf.prev_char(end)..end) != "\n" {
                e.buf.edit(end..end, "\n");
            }
            t.live_start = e.buf.len_bytes();
            t.lines = vec![LineMeta::default(); e.buf.line_count() - 1].into();
            t.live.clear();
        }
        if snap.cleared {
            e.buf.edit(0..t.live_start, "");
            t.lines.clear();
            t.pending.clear();
            t.live_start = 0;
        }

        // 押し出された行のうち、論理行が終わっているものを、スクロールバックへ
        let mut rows = std::mem::take(&mut t.pending);
        if snap.reopen {
            rows.clear();
        }
        rows.append(&mut snap.committed);
        let done = rows.iter().rposition(|r| !r.wraps).map_or(0, |i| i + 1);
        t.pending = rows.split_off(done);
        let done = join(&rows, true);

        // いまの画面。カーソルより下の空の行は、バッファには入れない
        let cy = (snap.cursor.1 as usize).min(snap.screen.len().saturating_sub(1));
        // カーソルの行は、カーソルの桁まで空白で埋める（プロンプトの後ろの空白など）
        if let Some(r) = snap.screen.get_mut(cy) {
            comint::pad_to(&mut r.text, snap.cursor.0 as usize);
        }
        let used = snap.screen.iter().rposition(|r| !r.text.is_empty()).map_or(0, |i| i + 1).max(cy + 1);
        let mut live: Vec<Row> = if snap.alternate { Vec::new() } else { t.pending.clone() };
        let (before, skip) = (live.len(), snap.skip.min(cy));
        live.extend(snap.screen.iter().take(used).skip(skip).cloned());
        if snap.alternate {
            live.iter_mut().for_each(|r| r.wraps = false);
        }
        let live = join(&live, false);
        t.row_starts = vec![0; skip];
        t.row_starts.extend(live.starts.get(before..).unwrap_or_default());

        let ls = t.live_start;
        let old = e.buf.slice(ls..e.buf.len_bytes());
        let new = done.text.clone() + &live.text;
        let old_cursor = ls + t.cursor;
        t.cursor = match (t.row_starts.get(cy), snap.screen.get(cy)) {
            (Some(s), Some(r)) => s + byte_at_col(&r.text, snap.cursor.0 as usize),
            _ => live.text.len(),
        };
        let new_ls = ls + done.text.len();
        let new_cursor = new_ls + t.cursor;
        let offs: Vec<usize> = anchors.iter().map(|a| e.buf.anchor(Buffer::MARKS, *a)).collect();
        let p = common_prefix(&old, &new);
        if p < old.len() || p < new.len() {
            e.buf.edit(ls + p..ls + old.len(), &new[p..]);
        }
        let end = ls + new.len();
        for (i, (a, off)) in anchors.iter().zip(&offs).enumerate() {
            let to = if i != mark_at && (t.mode.live() || *off == old_cursor) {
                new_cursor
            } else {
                // 書き換えた所にあれば、同じ位置に戻す（文字の途中なら、その前）
                let mut o = (*off).min(end);
                while !e.buf.is_char_boundary(o) {
                    o -= 1;
                }
                o
            };
            e.buf.move_anchor(Buffer::MARKS, *a, to);
        }
        t.lines.extend(done.lines);
        t.live = live.lines;
        t.live_start = new_ls;

        // 上限を超えた古い行を捨てる（まとめて）
        let mut cut = 0;
        if t.lines.len() > limit + limit / 10 {
            cut = t.lines.len() - limit;
            let bytes = e.buf.line_start(cut);
            e.buf.edit(0..bytes, "");
            t.lines.drain(..cut);
            t.live_start -= bytes;
        }
        e.buf.clear_undo();
        e.buf.set_base();
        t.version = e.buf.version();
        t.shaped |= matches!(snap.look, CursorLook::Bar | CursorLook::Underline);
        t.snap = snap;
        if cut > 0 {
            for id in ids {
                self.for_each_window(id, |ed, w| {
                    let v = ed.views.get_mut(&w).expect("ある");
                    if v.buf == b {
                        v.top.line = v.top.line.saturating_sub(cut);
                    }
                });
            }
        }
    }

    // -----------------------------------------------------------------------
    // 描く
    // -----------------------------------------------------------------------

    /// バッファ `b` は、端末の画面をそのまま描くか（キーを端末に送っている間）
    pub(super) fn vterm_live(&self, b: u32) -> bool {
        self.bufs.get(&b).and_then(|e| e.vterm.as_ref()).is_some_and(TermBuf::is_live)
    }

    /// ウィンドウが端末より低いとき、描き始める画面の行（カーソルの行が入るように）
    fn vterm_first_row(&self, id: u32, t: &TermBuf) -> usize {
        (t.snap.cursor.1 as usize + 1).saturating_sub(self.views[&id].text_rows())
    }

    /// ウィンドウの表示の先頭とポイントを、端末の画面に合わせる（コピーモードに入っても、表示が動かないように）
    pub(super) fn vterm_align(&mut self, id: u32) {
        let Some(t) = self.cur(id).vterm.as_ref() else { return };
        let y0 = self.vterm_first_row(id, t);
        let (skip, cursor) = (t.snap.skip, t.live_start + t.cursor);
        let at = t.live_start + t.row_starts.get(y0).copied().unwrap_or(0);
        let (line, row, _) = self.screen_pos(id, at);
        let top = self.retreat(id, Top { line, row }, skip.saturating_sub(y0));
        self.views.get_mut(&id).expect("ある").top = top;
        if self.point(id) != cursor {
            self.set_point(id, cursor);
        }
    }

    /// このウィンドウの端末のアプリに、画像を使わせるか（使わせるなら、クライアントの端末のセルの画素）
    fn vterm_images(&self, id: u32) -> Option<(u16, u16)> {
        if !self.global.terminal_images {
            return None;
        }
        self.terminal_image_mode(id).map(|(_, cell)| cell)
    }

    /// 端末の画面に見えている画像の置き場（端末の画面の行 → 置く所）。まだ送っていない画像は、送る命令を溜める
    pub(super) fn vterm_image_cells(&mut self, id: u32) -> HashMap<usize, Vec<Cells>> {
        let mut map: HashMap<usize, Vec<Cells>> = HashMap::new();
        let Some((direct, _)) = self.terminal_image_mode(id).filter(|_| self.global.terminal_images) else {
            return map;
        };
        let cols = self.term_cols(id);
        let Some(t) = self.cur(id).vterm.as_ref().filter(|t| !t.snap.images.is_empty()) else { return map };
        let shown = t.snap.images.clone();
        let st = if direct { style::IMAGE_DIRECT } else { style::IMAGE };
        let slots = &mut self.views.get_mut(&id).expect("ある").imgs;
        slots.set_direct(direct);
        for im in shown {
            let slot = slots.slot_for_terminal(&im.png);
            for r in im.runs.iter().filter(|r| r.x < cols) {
                let n = r.n.min(cols - r.x);
                let text = syake_protocol::image::placeholder_cells(r.row, r.col, n);
                map.entry(r.y).or_default().push((r.x, n, Span::with_face(text, st, slot)));
            }
        }
        map.values_mut().for_each(|v| v.sort_by_key(|c| c.0));
        map
    }

    /// 端末の画面を描く（行と、カーソルの桁と行）。`cells` は [`Editor::vterm_image_cells`]
    pub(super) fn vterm_rows(&self, id: u32, cells: &HashMap<usize, Vec<Cells>>) -> (Vec<SpanRow>, (u16, u16)) {
        let t = self.cur(id).vterm.as_ref().expect("端末のバッファ");
        let (cols, h) = (self.term_cols(id), self.views[&id].text_rows());
        let y0 = self.vterm_first_row(id, t);
        let shown = t.snap.screen.iter().enumerate().skip(y0).take(h);
        let links = self.views[&id].settings.hyperlinks;
        let mut rows: Vec<SpanRow> = shown.map(|(y, r)| paint_row(r, cols, cells.get(&y), links)).collect();
        rows.resize(h, Vec::new());
        let (cx, cy) = t.snap.cursor;
        (rows, (cx.min(cols as u16 - 1), cy - y0 as u16))
    }

    /// 行の範囲 `lines` の、端末の出力の色（バイトの範囲と色）
    pub(super) fn vterm_colors(&self, b: u32, lines: Range<usize>) -> Vec<(Range<usize>, Attr)> {
        let e = &self.bufs[&b];
        let Some(t) = &e.vterm else { return Vec::new() };
        lines
            .filter_map(|l| Some((e.buf.line_start(l), t.meta(l)?)))
            .flat_map(|(at, m)| m.colors.iter().map(move |(r, a)| (at + r.start..at + r.end, *a)))
            .collect()
    }

    /// 行の範囲 `lines` の、アプリが付けたリンク（OSC 8。バイトの範囲と URI）
    pub(super) fn vterm_links(&self, b: u32, lines: Range<usize>) -> Vec<(Range<usize>, Arc<str>)> {
        let e = &self.bufs[&b];
        let Some(t) = &e.vterm else { return Vec::new() };
        lines
            .filter_map(|l| Some((e.buf.line_start(l), t.meta(l)?)))
            .flat_map(|(at, m)| m.links.iter().map(move |(r, u)| (at + r.start..at + r.end, u.clone())))
            .collect()
    }

    /// 行 `line` の、外の端末に伝えるリンク
    pub(super) fn vterm_web_links(&self, b: u32, line: usize) -> Vec<(Range<usize>, String)> {
        web_links(self.vterm_links(b, line..line + 1))
    }

    /// 端末のバッファ（コピーモードなどでは、端末と同じ幅で折り返す）
    pub(super) fn is_vterm(&self, b: u32) -> bool {
        self.bufs[&b].vterm.is_some()
    }

    /// カーソルの見せ方と、キーの行き先（クライアントに伝える）
    pub(super) fn vterm_frame(&self, id: u32) -> (CursorLook, KeyMode) {
        let v = &self.views[&id];
        let Some(t) = self.bufs[&v.buf].vterm.as_ref().filter(|t| t.session.is_some()) else {
            return Default::default();
        };
        if v.mini.is_some() || v.isearch.is_some() || v.replace.is_some() {
            return Default::default();
        }
        let look = match t.snap.look {
            _ if !t.mode.live() => CursorLook::Default,
            CursorLook::Block if !t.shaped => CursorLook::Default,
            l => l,
        };
        (look, if t.mode == Mode::Char { KeyMode::TermRaw } else { KeyMode::Term })
    }

    /// モードラインに出す状態
    pub(super) fn vterm_label(&self, b: u32) -> Option<String> {
        let t = self.bufs[&b].vterm.as_ref()?;
        let state = match (t.exit, t.mode) {
            (Some(Some(n)), _) => format!(":exit {n}"),
            (Some(None), _) => ":exit".into(),
            (None, Mode::Semi) => String::new(),
            (None, m) => format!(":{}", m.name()),
        };
        let title: String = t.title.chars().filter(|c| !c.is_control()).take(40).collect();
        let sep = if title.is_empty() { "" } else { " " };
        Some(format!("  (VTerm{state}{sep}{title})"))
    }

    // -----------------------------------------------------------------------
    // キー、貼り付け、マウス
    // -----------------------------------------------------------------------

    /// クライアントからのキー。`shift` は、文字ではないキーに Shift が付いていたか
    pub fn key_shift(&mut self, id: u32, seq: u64, ev: &KeyEv, shift: bool) {
        self.vterm_shift = shift;
        self.key(id, seq, ev);
    }

    /// 端末のバッファでのキー。端末に送ったら true（false なら、ふつうのキーとして扱う）。`raw` は、端末の違いを
    /// そろえる前のもの
    pub(super) fn vterm_key(&mut self, id: u32, raw: KeyEv, ev: KeyEv) -> bool {
        let shift = std::mem::take(&mut self.vterm_shift);
        self.vterm_last = (raw, shift);
        let v = &self.views[&id];
        let Some(t) = self.bufs[&v.buf].vterm.as_ref().filter(|t| t.session.is_some()) else { return false };
        if v.mini.is_some() || v.isearch.is_some() || v.replace.is_some() {
            return false;
        }
        let mode = t.mode;
        if v.quoted {
            self.views.get_mut(&id).expect("ある").quoted = false;
            self.vterm_send(id, raw, shift);
            return true;
        }
        if mode == Mode::Char {
            if ev == (KeyEv { key: Key::Enter, ctrl: false, alt: true }) {
                self.vterm_set_mode(id, Mode::Semi);
            } else {
                self.vterm_send(id, raw, shift);
            }
            return true;
        }
        // 打ちかけのキー（C-c、C-x、ESC、C-u の数字）の続きは、エディタが受ける
        if !v.keys.is_empty() || v.meta {
            return false;
        }
        let plain = matches!(ev, KeyEv { key: Key::Char(_), ctrl: false, alt: false });
        let digit = matches!(ev, KeyEv { key: Key::Char('0'..='9' | '-'), ctrl: false, .. });
        if v.arg.is_some() && digit {
            return false;
        }
        // 端末のバッファの（全体のものを除く）キーの割り当て
        let maps = self.active_keymaps(v.buf);
        let bound = super::lookup_in(&maps[..maps.len() - 1], &[ev]).1 != Lookup::None;
        match mode {
            Mode::Semi => {
                if shift {
                    match raw.key {
                        Key::Insert => {
                            self.run_with(id, Cmd::VtermYank, None);
                            return true;
                        }
                        Key::PageUp => {
                            self.run_with(id, Cmd::ScrollDown, None);
                            return true;
                        }
                        // 末尾にいるので、先へは動かない
                        Key::PageDown => return true,
                        _ => {}
                    }
                }
                let ours = |s: &String| keymap::parse_keys(s).is_ok_and(|k| k == [ev]);
                if bound || self.global.terminal_editor_keys.iter().any(ours) {
                    return false;
                }
                let v = self.views.get_mut(&id).expect("ある");
                if std::mem::take(&mut v.describing) {
                    self.echo(id, tr!("{key} is sent to the terminal", key = keymap::key_name(&ev)));
                    return true;
                }
                self.vterm_send(id, raw, shift);
                true
            }
            // コピーモードで文字を打ったら、端末に戻って送る
            Mode::Copy { .. } if plain && !bound && v.arg.is_none() && !v.describing => {
                self.vterm_set_mode(id, Mode::Semi);
                self.vterm_send(id, raw, shift);
                true
            }
            _ => false,
        }
    }

    /// 端末にキーを送る（打ちかけの数引数とエコー領域は消す）
    fn vterm_send(&mut self, id: u32, ev: KeyEv, shift: bool) {
        let v = self.views.get_mut(&id).expect("ある");
        v.arg = None;
        v.echo.clear();
        v.last_cmd = None;
        if let Some(t) = self.cur_mut(id).vterm.as_mut() {
            t.typed_at = Some(Instant::now());
            if let Some(s) = &t.session {
                s.key(ev, shift);
            }
        }
    }

    /// C-g を、端末に送ったら true（端末にキーを送っていて、エディタに取りやめるものが無いとき）
    pub(super) fn vterm_quit(&mut self, id: u32) -> bool {
        let Some(v) = self.views.get(&id) else { return false };
        let busy = v.mini.is_some()
            || v.isearch.is_some()
            || !v.keys.is_empty()
            || v.arg.is_some()
            || v.meta
            || v.describing
            || v.hover_popup.is_some();
        if busy || !self.vterm_live(v.buf) {
            return false;
        }
        self.views.get_mut(&id).expect("ある").quoted = false;
        self.vterm_send(id, KeyEv::ctrl('g'), false);
        true
    }

    /// クライアントからの貼り付け（ブラケットペースト）
    pub fn paste(&mut self, id: u32, seq: u64, text: &str) {
        let Some(v) = self.views.get(&id) else { return };
        let free = v.mini.is_none() && v.isearch.is_none() && v.replace.is_none();
        if free && self.vterm_running(v.buf) {
            self.ack(id, seq);
            self.tick += 1;
            self.views.get_mut(&id).expect("ある").last_input = self.tick;
            let _ = self.vterm_paste(id, text);
            return;
        }
        // 端末から離れた直後なら、打ったものとして扱う
        for c in text.replace("\r\n", "\n").chars() {
            let ev = match c {
                '\n' | '\r' => KeyEv::plain(Key::Enter),
                '\t' => KeyEv::plain(Key::Tab),
                c => KeyEv::ch(c),
            };
            self.key(id, seq, &ev);
        }
    }

    fn vterm_paste(&mut self, id: u32, text: &str) -> R {
        if !self.vterm_live(self.views[&id].buf) {
            self.vterm_set_mode(id, Mode::Semi);
        }
        let t = self.vterm_mut(id)?;
        t.typed_at = Some(Instant::now());
        t.session.as_ref().expect("動いている").paste(text);
        Ok(())
    }

    /// 端末のバッファでのマウス。端末に送った（か、端末の側で扱った）ら true。`at` は、選んでいるウィンドウの中の
    /// (桁, 行)
    pub(super) fn vterm_mouse(&mut self, id: u32, ev: &MouseEv, at: (usize, usize)) -> bool {
        let Some(t) = self.cur(id).vterm.as_ref().filter(|t| t.is_live()) else { return false };
        let s = t.session.as_ref().expect("動いている");
        let (cols, rows) = s.size();
        let y0 = self.vterm_first_row(id, t);
        let cell = ((at.0 as u16).min(cols - 1), ((at.1 + y0) as u16).min(rows - 1));
        let button = match ev.button {
            0 => MouseButton::Left,
            1 => MouseButton::Middle,
            _ => MouseButton::Right,
        };
        if t.snap.mouse {
            let (action, button) = match ev.kind {
                MouseKind::Down => (MouseAction::Press, button),
                MouseKind::Drag => (MouseAction::Motion, button),
                MouseKind::Up => (MouseAction::Release, button),
                MouseKind::Wheel(Wheel::Up) => (MouseAction::Press, MouseButton::WheelUp),
                MouseKind::Wheel(Wheel::Down) => (MouseAction::Press, MouseButton::WheelDown),
                MouseKind::Wheel(Wheel::Left) => (MouseAction::Press, MouseButton::WheelLeft),
                MouseKind::Wheel(Wheel::Right) => (MouseAction::Press, MouseButton::WheelRight),
            };
            s.mouse(action, button, cell, ev.ctrl, ev.alt);
        } else if let (MouseKind::Wheel(w), true) = (ev.kind, t.snap.alternate) {
            // 全画面のアプリには、スクロールバックが無い。ホイールは矢印のキーにする（DEC 1007 を切っていなければ）
            if t.snap.alt_scroll && matches!(w, Wheel::Up | Wheel::Down) {
                let key = if w == Wheel::Up { Key::Up } else { Key::Down };
                for _ in 0..3 {
                    s.key(KeyEv::plain(key), false);
                }
            }
        } else {
            return false;
        }
        let t = self.cur_mut(id).vterm.as_mut().expect("ある");
        t.typed_at = Some(Instant::now());
        true
    }

    /// 端末の画面を押したまま動かし始めた: コピーモードに入り、押した所からのリージョンにする。`from` は、押した
    /// ウィンドウの中の (行, 桁)
    pub(super) fn vterm_drag_start(&mut self, id: u32, from: (usize, usize)) {
        if self.vterm_live(self.views[&id].buf) {
            self.vterm_set_mode(id, Mode::Copy { auto: false });
        }
        let start = self.pos_at(id, from.0, from.1);
        self.views.get_mut(&id).expect("ある").drag = Some(Drag::Text { start, marked: false });
    }

    // -----------------------------------------------------------------------
    // モードとコマンド
    // -----------------------------------------------------------------------

    fn vterm_mut(&mut self, id: u32) -> Result<&mut TermBuf, String> {
        let t = self.cur_mut(id).vterm.as_mut().ok_or_else(|| tr!("Not a terminal (M-x vterm) buffer"))?;
        if t.session.is_none() { Err(tr!("The command of the terminal has ended")) } else { Ok(t) }
    }

    /// モードを変える
    fn vterm_set_mode(&mut self, id: u32, mode: Mode) {
        let b = self.views[&id].buf;
        if self.vterm_live(b) && !mode.live() {
            // 描いた後に届いたものを写してから、いま見えている画面のまま止める
            self.vterm_refresh(b);
            if !self.vterm_running(b) {
                return;
            }
            let ids: Vec<u32> = self.views.keys().copied().collect();
            for v in ids {
                self.for_each_window(v, |ed, w| {
                    if ed.views[&w].buf == b {
                        ed.vterm_align(w);
                    }
                });
            }
        }
        let e = self.bufs.get_mut(&b).expect("ある");
        let Some(t) = e.vterm.as_mut().filter(|t| t.session.is_some()) else { return };
        let was = std::mem::replace(&mut t.mode, mode);
        if was == mode {
            return;
        }
        if mode.live() {
            e.mark_active = false;
            e.rect_mark = false;
        }
        // 止めている間に届いたものを写す
        self.vterm_refresh(b);
        if mode.live() && self.vterm_running(b) {
            let ids: Vec<u32> = self.views.keys().copied().collect();
            for v in ids {
                self.for_each_window(v, |ed, w| ed.vterm_shown(w));
            }
        }
    }

    /// 端末のバッファを表示した: ポイントを端末のカーソルに合わせる
    pub(super) fn vterm_shown(&mut self, id: u32) {
        if self.vterm_live(self.views[&id].buf) {
            self.vterm_align(id);
        }
    }

    /// コマンドの後: 端末にキーを送っている間に、ポイントを動かした（検索、C-x h など）なら、コピーモードにする
    pub(super) fn vterm_after_command(&mut self, id: u32, b: u32, was_live: bool) {
        let Some(v) = self.views.get(&id) else { return };
        if !was_live || v.buf != b || !self.vterm_live(b) {
            return;
        }
        let e = &self.bufs[&b];
        let t = e.vterm.as_ref().expect("端末のバッファ");
        if v.isearch.is_some() || e.mark_active || self.point(id) != t.live_start + t.cursor {
            let (p, active) = (self.point(id), e.mark_active);
            self.vterm_set_mode(id, Mode::Copy { auto: false });
            let end = self.cur(id).buf.len_bytes();
            self.set_point(id, p.min(end));
            self.cur_mut(id).mark_active = active;
        }
    }

    /// スクロールの前: 端末にキーを送っているなら、コピーモードに入って前へ。先へは動けない
    pub(super) fn vterm_before_scroll(&mut self, id: u32, delta: isize) -> R {
        if !self.vterm_live(self.views[&id].buf) {
            return Ok(());
        }
        if delta >= 0 {
            return Err(tr!("End of the terminal"));
        }
        self.vterm_set_mode(id, Mode::Copy { auto: true });
        Ok(())
    }

    /// スクロールの後: スクロールで入ったコピーモードなら、末尾まで戻ったら端末に戻る（選んでいる所があれば戻らない）
    pub(super) fn vterm_after_scroll(&mut self, id: u32, delta: isize) {
        let v = &self.views[&id];
        let e = &self.bufs[&v.buf];
        let auto = e.vterm.as_ref().is_some_and(|t| t.mode == Mode::Copy { auto: true });
        if delta <= 0 || !auto || e.mark_active || v.isearch.is_some() {
            return;
        }
        let last = e.buf.line_count() - 1;
        let len = e.buf.line_end(last) - e.buf.line_start(last);
        let (line, row, _) = self.screen_pos(id, e.buf.line_start(last) + len);
        if self.rows_between(id, v.top, Top { line, row }, v.text_rows()) < v.text_rows() {
            self.vterm_set_mode(id, Mode::Semi);
        }
    }

    /// 端末のコマンド
    pub(super) fn vterm_command(&mut self, id: u32, cmd: Cmd, n: i64) -> R {
        self.vterm_mut(id)?;
        let mode = |ed: &mut Editor, m, msg: String| {
            ed.vterm_set_mode(id, m);
            ed.echo(id, msg);
        };
        match cmd {
            Cmd::VtermSemiChar => mode(self, Mode::Semi, tr!("Keys are sent to the terminal")),
            Cmd::VtermChar => mode(self, Mode::Char, tr!("All keys are sent to the terminal (M-RET returns)")),
            Cmd::VtermEmacs => {
                mode(self, Mode::Emacs, tr!("Reading as a normal buffer (C-c C-j returns to the terminal)"))
            }
            Cmd::VtermCopy => {
                if matches!(self.vterm_mut(id)?.mode, Mode::Copy { .. }) {
                    mode(self, Mode::Semi, tr!("Keys are sent to the terminal"));
                } else {
                    mode(self, Mode::Copy { auto: false }, tr!("Copy mode (M-w copies and returns, q returns)"));
                }
            }
            Cmd::VtermCopyDone => {
                let r = self.region(id)?;
                let text = self.cur(id).buf.slice(r);
                self.push_kill(id, text, false);
                mode(self, Mode::Semi, tr!("Saved to the kill ring"));
            }
            Cmd::VtermSendKey => {
                let (ev, shift) = self.vterm_last;
                self.vterm_send(id, ev, shift);
            }
            Cmd::VtermSendNextKey => {
                self.views.get_mut(&id).expect("ある").quoted = true;
                self.echo(id, tr!("The next key is sent to the terminal as is"));
            }
            Cmd::VtermYank => {
                self.clipboard_in();
                let text = self.kill_ring.first().cloned().ok_or_else(|| tr!("The kill ring is empty"))?;
                self.vterm_paste(id, &text)?;
            }
            Cmd::VtermClear => {
                let t = self.vterm_mut(id)?;
                if t.snap.alternate {
                    return Err(tr!("A full-screen application is running"));
                }
                t.session.as_ref().expect("動いている").clear();
                self.vterm_set_mode(id, Mode::Semi);
                let b = self.views[&id].buf;
                self.vterm_refresh(b);
            }
            Cmd::VtermPreviousPrompt => self.vterm_prompt_move(id, -n)?,
            Cmd::VtermNextPrompt => self.vterm_prompt_move(id, n)?,
            Cmd::VtermCopyOutput => {
                let text = self.vterm_last_output(id)?;
                let lines = text.lines().count();
                self.push_kill(id, text, false);
                self.echo(id, tr!("Saved the output of the last command ({lines} lines) to the kill ring", lines));
            }
            Cmd::VtermCopyAll => {
                let text = self.cur(id).buf.text();
                self.push_kill(id, text, false);
                self.echo(id, tr!("Saved the scrollback and the screen to the kill ring"));
            }
            _ => unreachable!("端末のコマンドではない"),
        }
        Ok(())
    }

    /// プロンプトの後ろ（入力の始まり）へ移る。コピーモードに入る
    fn vterm_prompt_move(&mut self, id: u32, n: i64) -> R {
        if self.vterm_live(self.views[&id].buf) {
            self.vterm_set_mode(id, Mode::Copy { auto: false });
        }
        self.vterm_mut(id)?;
        let e = self.cur(id);
        let t = e.vterm.as_ref().expect("端末のバッファ");
        let prompts: Vec<usize> = t
            .lines
            .iter()
            .chain(&t.live)
            .enumerate()
            .filter_map(|(l, m)| Some(e.buf.line_start(l) + m.prompt?))
            .collect();
        if prompts.is_empty() {
            return Err(tr!("No prompt marks (they need a shell with shell integration)"));
        }
        let p = self.point(id);
        let to = if n < 0 {
            // いまのプロンプトの行にいるなら、その前へ
            let line = e.buf.line_start(e.buf.line_of(p));
            let i = prompts.partition_point(|x| *x < line);
            i.checked_sub(n.unsigned_abs() as usize).map(|i| prompts[i])
        } else {
            prompts.get(prompts.partition_point(|x| *x <= p) + n as usize - 1).copied()
        };
        let to = to.ok_or(if n < 0 { tr!("First prompt") } else { tr!("Last prompt") })?;
        self.set_point(id, to);
        Ok(())
    }

    /// 直前のコマンドの出力（動いている途中なら、いままでの分）
    fn vterm_last_output(&mut self, id: u32) -> Result<String, String> {
        let b = self.views[&id].buf;
        self.vterm_refresh(b);
        self.vterm_mut(id)?;
        let e = self.cur(id);
        let t = e.vterm.as_ref().expect("端末のバッファ");
        let metas: Vec<&LineMeta> = t.lines.iter().chain(&t.live).collect();
        let starts: Vec<usize> = (0..metas.len()).filter(|l| metas[*l].prompt_start).collect();
        // 入力を待っていれば、最後のプロンプトの手前まで
        let (from, to) = match (starts.as_slice(), t.snap.at_prompt) {
            ([.., a, z], true) => (*a, *z),
            ([.., a], false) => (*a, metas.len()),
            _ => return Err(tr!("The output of the command was not found (it needs a shell with shell integration)")),
        };
        // 出力は、プロンプトの終わりのある行（入力した行）の次から
        let first = (from..to).rfind(|l| metas[*l].prompt.is_some()).map_or(from, |l| l + 1);
        let end = if to < metas.len() { e.buf.line_start(to) } else { e.buf.len_bytes() };
        let text = e.buf.slice(e.buf.line_start(first.min(metas.len() - 1)).min(end)..end);
        if first >= to || text.trim().is_empty() { Err(tr!("The last command had no output")) } else { Ok(text) }
    }

    // -----------------------------------------------------------------------
    // 拡張から
    // -----------------------------------------------------------------------

    fn vterm_of(&self, b: u32) -> Result<&TermBuf, String> {
        self.bufs.get(&b).and_then(|e| e.vterm.as_ref()).ok_or_else(|| tr!("Not a terminal buffer"))
    }

    fn vterm_ext_session(&self, b: u32) -> Result<&Session, String> {
        self.vterm_of(b)?.session.as_ref().ok_or_else(|| tr!("The command of the terminal has ended"))
    }

    pub(super) fn vterm_command_line(&self, b: u32) -> Result<String, String> {
        Ok(self.vterm_of(b)?.command.clone())
    }

    pub(super) fn vterm_title(&self, b: u32) -> Result<String, String> {
        Ok(self.vterm_of(b)?.title.clone())
    }

    /// カレントディレクトリ（OSC 7。知らされるまでは、起動した所）
    pub(super) fn vterm_dir(&self, b: u32) -> Option<PathBuf> {
        self.bufs[&b].vterm.as_ref().map(|t| t.dir.clone())
    }

    pub(super) fn vterm_exit_code(&self, b: u32) -> Result<Option<isize>, String> {
        Ok(self.vterm_of(b)?.exit.flatten().map(|n| n as isize))
    }

    pub(super) fn vterm_mode_name(&self, b: u32) -> Result<String, String> {
        Ok(self.vterm_of(b)?.mode.name().to_string())
    }

    pub(super) fn vterm_ext_mode(&mut self, id: u32, name: &str) -> R {
        self.vterm_mut(id)?;
        let m = Mode::by_name(name).ok_or_else(|| tr!("The mode must be semi-char, char, emacs or copy"))?;
        self.vterm_set_mode(id, m);
        Ok(())
    }

    pub(super) fn vterm_ext_send(&self, b: u32, text: &str, paste: bool) -> R {
        let s = self.vterm_ext_session(b)?;
        if paste {
            s.paste(text)
        } else {
            s.write(text.as_bytes())
        }
        Ok(())
    }

    pub(super) fn vterm_ext_key(&self, b: u32, spec: &str) -> R {
        let s = self.vterm_ext_session(b)?;
        for ev in keymap::parse_keys(spec)? {
            s.key(ev, false);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 行をつないで_行ごとの印を付ける() {
        let red = Attr { fg: Some(syake_protocol::msg::Rgb::Index(1)), ..Attr::default() };
        let r = |text: &str, wraps| Row { text: text.into(), wraps, ..Row::default() };
        let rows = [
            Row { prompt_cols: 2, prompt_start: true, ..r("$ あ", true) },
            Row { colors: vec![(0..1, red)], ..r("bc", false) },
            r("", false),
            r("x", true),
        ];
        let j = join(&rows, true);
        assert_eq!(j.text, "$ あbc\n\nx\n");
        assert_eq!(j.starts, [0, 5, 8, 9]);
        assert_eq!(j.lines.len(), 3);
        assert_eq!(
            j.lines[0],
            LineMeta { colors: vec![(5..6, red)], prompt: Some(2), prompt_start: true, ..LineMeta::default() }
        );
        let j = join(&rows[..2], false);
        assert_eq!((j.text.as_str(), j.lines.len()), ("$ あbc", 1));
    }

    #[test]
    fn 画像を置く所は文字の代わりに置く() {
        let row = Row { text: "ab日本c".into(), ..Row::default() };
        let cell = |x, n| (x, n, Span::with_face("#".repeat(n), style::IMAGE, 1));
        let paint = |cols, cells: Vec<Cells>| -> String {
            paint_row(&row, cols, Some(&cells), false).iter().map(|s| s.text.as_str()).collect()
        };
        assert_eq!(paint(20, vec![]), "ab日本c");
        assert_eq!(paint(20, vec![cell(0, 2), cell(6, 1)]), "##日本#");
        assert_eq!(paint(20, vec![cell(2, 2)]), "ab##本c");
        assert_eq!(paint(20, vec![cell(9, 2)]), "ab日本c  ##", "文字のない所");
        assert_eq!(paint(20, vec![cell(3, 2)]), "ab ## c", "2 桁の文字の途中から途中まで");
        assert_eq!(paint(7, vec![]), "ab日本c");
        assert_eq!(paint(5, vec![]), "ab日");
    }

    #[test]
    fn 共通の先頭は文字の境界まで() {
        assert_eq!(common_prefix("あい", "あう"), 3);
        assert_eq!(common_prefix("ab", "ab"), 2);
        assert_eq!(common_prefix("", "x"), 0);
    }
}
