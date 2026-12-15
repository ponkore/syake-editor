//! 編集状態（骨格のスパイクから移した最小限のもの）。バッファは全クライアントで共有し、
//! ポイント（カーソル）と表示位置はクライアント（ビュー）ごとに持つ。ポイントはバッファの Anchor なので、
//! ほかのクライアントが編集しても、同じ文字の前に留まる。描画はバックエンドで行い、
//! 前に送った画面との差分（変わった行）だけを送る（§4-3-1）。
//!
//! Phase 1 の手順 6 で、emacs の編集に置き換える。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use syake_buffer::{AnchorId, Bias, Buffer};

use crate::file::{self, EditorConfig, Format};
use crate::merge;
use crate::watch::DirWatcher;

/// ファイルが消えたと判断するまで待つ時間（rename の直後に作り直す道具があるため）
const MISSING_GRACE: std::time::Duration = std::time::Duration::from_millis(500);

/// [`Editor::check_file`] の結果
#[derive(Debug, PartialEq, Eq)]
pub enum Recheck {
    No,
    /// この時間の後に、もう一度確かめる
    After(std::time::Duration),
}
use syake_protocol::msg::{Frame, Key, KeyEv, Row, Span, TermInfo};
use unicode_width::UnicodeWidthChar;

const WELCOME: &str =
    "syake-editor（Phase 1 の骨格）\n\nC-x C-c: 終了  C-x C-s: 保存  C-g: 中断  C-/: undo  C-M-_: redo\n";

/// 続けて入力した文字を、undo の 1 つのまとまりにする上限（emacs と同じ）
const UNDO_RUN: usize = 20;

pub struct View {
    pub term: TermInfo,
    /// ポイント（Buffer::MARKS の Anchor）
    point: AnchorId,
    /// C-n / C-p で保つ列（文字の数）
    goal: Option<usize>,
    pub top: usize,
    /// 前に送った画面。None なら次は全体を送る
    last: Option<Vec<Row>>,
    pub ack: u64,
    sent_ack: u64,
    last_cursor: Option<(u16, u16)>,
    prefix: Option<char>,
}

impl View {
    fn text_rows(&self) -> usize {
        (self.term.rows as usize).saturating_sub(2).max(1)
    }
}

/// 開いているファイル
pub struct FileState {
    pub path: PathBuf,
    pub format: Format,
    /// 最後に読み込んだか保存した時点のディスクの中身のハッシュ（外部変更の検知に使う。§5-14）。
    /// まだディスクに無いファイルは None
    pub disk_hash: Option<u64>,
    /// 読めないバイトを置き換え文字にした（保存すると壊れるので、保存しない）
    pub lossy: bool,
    /// 外部の変更と未保存の変更が衝突してマージしなかった。そのディスクの内容のハッシュ（同じ内容で何度も知らせない）
    pub conflict: Option<u64>,
    /// ディスクから消えた（知らせ済み）
    pub missing: bool,
    /// 消えているのを一度見た（少し待ってから確かめ直す）
    missing_pending: bool,
}

/// 利用者に尋ねていること（y / n）
enum Ask {
    /// 大きいファイルやバイナリファイルを開くか
    Open { view: u32, path: String },
    /// ディスクの内容が外部で変わっているが、上書きして保存するか
    Overwrite { view: u32 },
}

impl Ask {
    fn view(&self) -> u32 {
        match self {
            Ask::Open { view, .. } | Ask::Overwrite { view } => *view,
        }
    }
}

pub struct Editor {
    pub buf: Buffer,
    pub file: Option<FileState>,
    ask: Option<Ask>,
    /// ディレクトリの監視（テストでは None）
    pub watcher: Option<DirWatcher>,
    pub views: BTreeMap<u32, View>,
    pub message: String,
    /// 直前のコマンドが文字の入力なら、そのビューと、続けて入力した数
    typing: Option<(u32, usize)>,
}

impl Default for Editor {
    fn default() -> Self {
        Self::new()
    }
}

/// コマンドの種類（undo の区切り方を決める）
#[derive(PartialEq)]
enum Kind {
    Insert,
    Other,
}

impl Editor {
    pub fn new() -> Self {
        Self {
            buf: Buffer::from_text(WELCOME),
            file: None,
            ask: None,
            watcher: None,
            views: BTreeMap::new(),
            message: String::new(),
            typing: None,
        }
    }

    /// ファイルを開く（ビュー `view` からの求め）。大きいファイルとバイナリファイルは、`force` でなければ尋ねる
    pub fn open(&mut self, view: u32, path: &str, force: bool) {
        if let Err(e) = self.try_open(view, path, force) {
            self.message = format!("{path} を開けない: {e}");
        }
    }

    fn try_open(&mut self, view: u32, path: &str, force: bool) -> std::io::Result<()> {
        if self.file.as_ref().is_some_and(|f| f.path == Path::new(path)) {
            return Ok(());
        }
        // いまはバッファが 1 つだけなので、未保存の変更があれば捨てない（複数のバッファは手順 6 で作る）
        if self.file.is_some() && self.buf.is_modified() {
            self.message =
                format!("{} に未保存の変更があるので、{path} を開かない（C-x C-s で保存してから）", self.name());
            return Ok(());
        }
        let p = Path::new(path);
        let ec = EditorConfig::for_path(p);
        let (decoded, disk_hash) = match std::fs::metadata(p) {
            Ok(m) if m.is_dir() => return Err(std::io::Error::other("ディレクトリは開けない")),
            Ok(m) => {
                if !force && m.len() > file::LARGE_FILE {
                    self.ask_open(view, path, format!("{path} は大きい（{} MiB）。開く？ (y / n)", m.len() >> 20));
                    return Ok(());
                }
                let bytes = std::fs::read(p)?;
                if !force && file::looks_binary(&bytes) {
                    self.ask_open(view, path, format!("{path} はバイナリファイルらしい。開く？ (y / n)"));
                    return Ok(());
                }
                (file::decode(&bytes, &ec), Some(file::hash(&bytes)))
            }
            // まだ無いファイルは空のバッファにする
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let format = ec.new_file_format();
                (file::Decoded { text: String::new(), format, lossy: false }, None)
            }
            Err(e) => return Err(e),
        };
        self.buf = Buffer::from_text(&decoded.text);
        self.typing = None;
        for v in self.views.values_mut() {
            v.point = self.buf.create_anchor(Buffer::MARKS, 0, Bias::Left);
            (v.goal, v.top, v.last) = (None, 0, None);
        }
        let fmt = decoded.format.label();
        self.message = match (decoded.lossy, disk_hash) {
            (true, _) => format!(
                "{path} に {} として読めないバイトがあった。壊さないように、このバッファは保存しない",
                decoded.format.charset.name()
            ),
            (false, None) => format!("{path}（新しいファイル。{fmt}）"),
            (false, Some(_)) => format!("{path} を開いた（{} 行、{fmt}）", self.total_lines()),
        };
        self.file = Some(FileState {
            path: p.to_path_buf(),
            format: decoded.format,
            disk_hash,
            lossy: decoded.lossy,
            conflict: None,
            missing: false,
            missing_pending: false,
        });
        self.update_watch();
        Ok(())
    }

    fn ask_open(&mut self, view: u32, path: &str, question: String) {
        self.ask = Some(Ask::Open { view, path: path.to_string() });
        self.message = question;
    }

    /// 保存する（C-x C-s）。ディスクの内容が外部で変わっていれば、`force` でなければ上書きするか尋ねる
    pub fn save(&mut self, view: u32, force: bool) {
        let Some(f) = &self.file else {
            self.message = "ファイルを開いていないので保存しない".into();
            return;
        };
        if f.lossy {
            self.message = format!("{} は読み込みのときに壊れた文字があったので、保存しない", self.name());
            return;
        }
        if !self.buf.is_modified() && f.disk_hash.is_some() && !f.missing {
            self.message = "（保存する変更は無い）".into();
            return;
        }
        if !force {
            let disk = std::fs::read(&f.path).ok().map(|b| file::hash(&b));
            if disk.is_some() && disk != f.disk_hash {
                self.ask = Some(Ask::Overwrite { view });
                self.message = format!("{} はディスクで変わっている。上書きして保存する？ (y / n)", self.name());
                return;
            }
        }
        // 末尾に改行が無ければ加える（元のファイルか editorconfig に従う）。undo できる 1 つの編集にする
        let len = self.buf.len_bytes();
        if f.format.final_newline && len > 0 && self.buf.slice(self.buf.prev_char(len)..len) != "\n" {
            self.buf.undo_boundary();
            self.buf.edit(len..len, "\n");
            self.buf.undo_boundary();
            self.typing = None;
        }
        let f = self.file.as_ref().expect("上で確かめた");
        let bytes = match file::encode(&self.buf.text(), &f.format) {
            Ok(b) => b,
            Err(u) => {
                self.message = format!("{u} は {} に変換できないので、保存しなかった", f.format.charset.name());
                return;
            }
        };
        match file::write(&f.path, &bytes) {
            Ok(method) => {
                let how = if method == file::Method::InPlace { "（その場で書き換えた）" } else { "" };
                self.message = format!("{} を保存した{how}", f.path.display());
                self.buf.set_base();
                let f = self.file.as_mut().expect("上で確かめた");
                (f.disk_hash, f.conflict, f.missing) = (Some(file::hash(&bytes)), None, false);
            }
            Err(e) => self.message = format!("{} を保存できない: {e}", f.path.display()),
        }
    }

    // -----------------------------------------------------------------------
    // 外部変更（§5-14）
    // -----------------------------------------------------------------------

    /// 監視するディレクトリを、開いているファイルのディレクトリにする
    fn update_watch(&mut self) {
        let dir = self.file.as_ref().and_then(|f| f.path.parent()).map(Path::to_path_buf);
        if let Some(w) = &mut self.watcher {
            match &dir {
                Some(d) => w.set(&[d.as_path()]),
                None => w.set(&[]),
            }
        }
    }

    /// 開いているファイルがディスクで変わっていないか確かめ、変わっていれば反映する。
    /// 監視のイベント、クライアントの接続、端末のフォーカスをきっかけに呼ぶ。
    /// ファイルが消えていたら、少し待ってからもう一度確かめる（rename の直後に作り直す道具があるため）
    pub fn check_file(&mut self) -> Recheck {
        let Some(f) = &mut self.file else { return Recheck::No };
        match std::fs::read(&f.path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if f.disk_hash.is_none() || f.missing {
                    // まだ保存していない新しいファイル、または知らせ済み
                    Recheck::No
                } else if !f.missing_pending {
                    f.missing_pending = true;
                    Recheck::After(MISSING_GRACE)
                } else {
                    f.missing_pending = false;
                    f.missing = true;
                    log!("{} はディスクから消えた", f.path.display());
                    self.message =
                        format!("{} はディスクから消えた（バッファは残す。保存すれば作り直す）", self.name());
                    Recheck::No
                }
            }
            Err(e) => {
                log!("{} を読めない: {e}", f.path.display());
                Recheck::No
            }
            Ok(bytes) => {
                f.missing_pending = false;
                let h = file::hash(&bytes);
                if Some(h) == f.disk_hash {
                    f.missing = false;
                } else if f.conflict != Some(h) {
                    self.apply_external(&bytes, h);
                }
                Recheck::No
            }
        }
    }

    /// ディスクの内容（ハッシュは `h`）を反映する
    fn apply_external(&mut self, bytes: &[u8], h: u64) {
        let path = self.name();
        let f = self.file.as_mut().expect("呼んだ側で確かめた");
        let decoded = file::decode(bytes, &EditorConfig::for_path(&f.path));
        if decoded.lossy {
            f.conflict = Some(h);
            self.message = format!("{path} が外部で変わったが、読めないバイトがあるので読み直さない");
            log!("{}: {}", self.file.as_ref().expect("開いている").path.display(), self.message);
            return;
        }
        let ours = self.buf.text();
        let modified = self.buf.is_modified();
        let target = if modified {
            match merge::merge3(&self.buf.base_text(), &ours, &decoded.text) {
                Ok(m) => m,
                Err(c) => {
                    f.conflict = Some(h);
                    self.message = format!(
                        "{path} の外部の変更が、未保存の変更と衝突している（{} か所、{} 行目から）。マージしなかった",
                        c.count, c.first_line
                    );
                    log!("{}: {}", self.file.as_ref().expect("開いている").path.display(), self.message);
                    return;
                }
            }
        } else {
            decoded.text.clone()
        };
        // 差分を「編集」として適用する（変わっていない部分の Anchor はそのまま残る）。1 つの undo のまとまりにする
        self.buf.undo_boundary();
        for (range, text) in merge::changes(&ours, &target).into_iter().rev() {
            self.buf.edit(range, &text);
        }
        self.buf.undo_boundary();
        self.typing = None;
        self.buf.set_base_text(&decoded.text);
        let f = self.file.as_mut().expect("上で確かめた");
        (f.disk_hash, f.format, f.conflict, f.missing) = (Some(h), decoded.format, None, false);
        self.message = if modified {
            format!("{path} の外部の変更をマージした（未保存の変更は残っている）")
        } else {
            format!("{path} が外部で変わったので読み直した")
        };
        log!("{}: {}", self.file.as_ref().expect("開いている").path.display(), self.message);
    }

    /// モードラインに出す名前（emacs のバッファ名と同じく、ファイル名だけ）
    fn name(&self) -> String {
        self.file
            .as_ref()
            .and_then(|f| f.path.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "*scratch*".into())
    }

    pub fn total_lines(&self) -> usize {
        self.buf.line_count()
    }

    pub fn add_view(&mut self, id: u32, term: TermInfo) {
        let point = self.buf.create_anchor(Buffer::MARKS, 0, Bias::Left);
        let v =
            View { term, point, goal: None, top: 0, last: None, ack: 0, sent_ack: 0, last_cursor: None, prefix: None };
        self.views.insert(id, v);
    }

    pub fn remove_view(&mut self, id: u32) {
        if let Some(v) = self.views.remove(&id) {
            self.buf.remove_anchor(Buffer::MARKS, v.point);
        }
    }

    pub fn resize(&mut self, id: u32, cols: u16, rows: u16) {
        if let Some(v) = self.views.get_mut(&id) {
            (v.term.cols, v.term.rows) = (cols, rows);
            v.last = None;
        }
    }

    pub fn ack(&mut self, id: u32, seq: u64) {
        if let Some(v) = self.views.get_mut(&id) {
            v.ack = v.ack.max(seq);
        }
    }

    /// ビューのポイント（バイトのオフセット）
    pub fn point(&self, id: u32) -> usize {
        self.buf.anchor(Buffer::MARKS, self.views[&id].point)
    }

    fn set_point(&mut self, id: u32, offset: usize) {
        let a = self.views[&id].point;
        self.buf.move_anchor(Buffer::MARKS, a, offset);
    }

    /// (行, 行の中の文字の位置)
    pub fn line_col(&self, offset: usize) -> (usize, usize) {
        let line = self.buf.line_of(offset);
        (line, self.buf.slice(self.buf.line_start(line)..offset).chars().count())
    }

    /// 行 `line` の `col` 文字目（行より長ければ行末）
    fn offset_at(&self, line: usize, col: usize) -> usize {
        let s = self.buf.line(line);
        self.buf.line_start(line) + s.char_indices().nth(col).map_or(s.len(), |(b, _)| b)
    }

    /// 行を `delta` だけ動かす（列は goal を保つ）
    fn move_lines(&mut self, id: u32, delta: isize) {
        let (line, col) = self.line_col(self.point(id));
        let goal = self.views[&id].goal.unwrap_or(col);
        let target = line.saturating_add_signed(delta).min(self.total_lines() - 1);
        let off = self.offset_at(target, goal);
        self.set_point(id, off);
        self.views.get_mut(&id).expect("呼んだ側で確かめた").goal = Some(goal);
    }

    pub fn key(&mut self, id: u32, seq: u64, ev: &KeyEv) {
        if self.ask.as_ref().is_some_and(|a| a.view() == id) {
            let yes = matches!(ev, KeyEv { key: Key::Char('y'), ctrl: false, alt: false });
            match self.ask.take().expect("上で確かめた") {
                Ask::Open { path, .. } if yes => self.open(id, &path, true),
                Ask::Open { path, .. } => self.message = format!("{path} を開くのをやめた"),
                Ask::Overwrite { .. } if yes => self.save(id, true),
                Ask::Overwrite { .. } => self.message = "保存をやめた".into(),
            }
            self.ack(id, seq);
            return;
        }
        let Some(v) = self.views.get(&id) else { return };
        let (page, prefix) = (v.text_rows() as isize, v.prefix);
        let keeps_goal = matches!(
            (prefix, ev),
            (None, KeyEv { key: Key::Char('n' | 'p' | 'v'), ctrl: true, alt: false })
                | (None, KeyEv { key: Key::Char('v'), ctrl: false, alt: true })
                | (None, KeyEv { key: Key::Up | Key::Down | Key::PageUp | Key::PageDown, .. })
        );
        let kind = if prefix.is_none() && matches!(ev, KeyEv { key: Key::Char(_), ctrl: false, alt: false }) {
            Kind::Insert
        } else {
            Kind::Other
        };
        self.before_command(id, &kind);
        let mut new_prefix = None;
        let p = self.point(id);
        match (prefix, ev) {
            (Some('x'), KeyEv { key: Key::Char('c'), ctrl: true, .. }) => {
                self.message = "C-x C-c はクライアントが処理する".into();
            }
            (Some('x'), KeyEv { key: Key::Char('u'), ctrl: false, alt: false }) => self.undo(id),
            (Some('x'), KeyEv { key: Key::Char('s'), ctrl: true, alt: false }) => self.save(id, false),
            (Some(_), _) => self.message = "未定義のキー".into(),
            // C-/ と C-_ は、端末によっては C-7 として届く。C-M-_ は redo（emacs 28 の undo-redo）
            (None, KeyEv { key: Key::Char('/' | '_' | '7'), ctrl: true, alt: false }) => self.undo(id),
            (None, KeyEv { key: Key::Char('/' | '_' | '7'), ctrl: true, alt: true }) => self.redo(id),
            (None, KeyEv { key: Key::Char(c), ctrl: true, alt: false }) => match c {
                'x' | 'c' => {
                    new_prefix = Some(*c);
                    self.message = format!("C-{c}-");
                }
                'f' => self.set_point(id, self.buf.next_char(p)),
                'b' => self.set_point(id, self.buf.prev_char(p)),
                'n' => self.move_lines(id, 1),
                'p' => self.move_lines(id, -1),
                'v' => self.move_lines(id, page),
                'a' => self.set_point(id, self.buf.line_start(self.buf.line_of(p))),
                'e' => self.set_point(id, self.buf.line_end(self.buf.line_of(p))),
                'd' => self.buf.edit(p..self.buf.next_char(p), ""),
                'g' => self.message = "Quit".into(),
                _ => self.message = format!("C-{c} は未定義"),
            },
            (None, KeyEv { key: Key::Char(c), alt: true, .. }) => match c {
                'v' => self.move_lines(id, -page),
                '<' => self.set_point(id, 0),
                '>' => self.set_point(id, self.buf.len_bytes()),
                _ => self.message = format!("M-{c} は未定義"),
            },
            (None, KeyEv { key: Key::Char(c), .. }) => self.insert(id, c.encode_utf8(&mut [0; 4])),
            (None, KeyEv { key: Key::Tab, .. }) => self.insert(id, "\t"),
            (None, KeyEv { key: Key::Enter, .. }) => self.insert(id, "\n"),
            (None, KeyEv { key: Key::Backspace, .. }) => self.buf.edit(self.buf.prev_char(p)..p, ""),
            (None, KeyEv { key: Key::Left, .. }) => self.set_point(id, self.buf.prev_char(p)),
            (None, KeyEv { key: Key::Right, .. }) => self.set_point(id, self.buf.next_char(p)),
            (None, KeyEv { key: Key::Up, .. }) => self.move_lines(id, -1),
            (None, KeyEv { key: Key::Down, .. }) => self.move_lines(id, 1),
            (None, KeyEv { key: Key::PageDown, .. }) => self.move_lines(id, page),
            (None, KeyEv { key: Key::PageUp, .. }) => self.move_lines(id, -page),
            (None, KeyEv { key: Key::Home, .. }) => self.set_point(id, self.buf.line_start(self.buf.line_of(p))),
            (None, KeyEv { key: Key::End, .. }) => self.set_point(id, self.buf.line_end(self.buf.line_of(p))),
            (None, KeyEv { key: Key::Esc, .. }) => {}
        }
        let v = self.views.get_mut(&id).expect("上で確かめた");
        v.prefix = new_prefix;
        v.ack = v.ack.max(seq);
        if !keeps_goal {
            v.goal = None;
        }
        if prefix.is_some() && new_prefix.is_none() && self.message.ends_with('-') {
            self.message.clear();
        }
    }

    /// コマンドの前に undo を区切る。続けて入力した文字は UNDO_RUN 文字まで 1 つにまとめる
    fn before_command(&mut self, id: u32, kind: &Kind) {
        let run = match (kind, self.typing) {
            (Kind::Insert, Some((who, n))) if who == id && n < UNDO_RUN => n + 1,
            (Kind::Insert, _) => {
                self.buf.undo_boundary();
                1
            }
            (Kind::Other, _) => {
                self.buf.undo_boundary();
                0
            }
        };
        self.typing = (run > 0).then_some((id, run));
        let p = self.point(id);
        self.buf.set_undo_point(p);
    }

    fn insert(&mut self, id: u32, s: &str) {
        let p = self.point(id);
        self.buf.edit(p..p, s);
        // ポイントは Left なので、挿入した文字の前に残る。後ろへ動かす
        self.set_point(id, p + s.len());
    }

    fn undo(&mut self, id: u32) {
        match self.buf.undo() {
            Some(p) => {
                self.set_point(id, p);
                self.message = "Undo".into();
            }
            None => self.message = "これ以上 undo できない".into(),
        }
    }

    fn redo(&mut self, id: u32) {
        match self.buf.redo() {
            Some(p) => {
                self.set_point(id, p);
                self.message = "Redo".into();
            }
            None => self.message = "これ以上 redo できない".into(),
        }
    }

    /// ビューの画面を作る（行の内容とカーソルの位置）
    pub fn render(&mut self, id: u32) -> Option<(Vec<Row>, (u16, u16))> {
        let total = self.total_lines();
        let clients = self.views.len();
        let name = self.name();
        let modified = if self.buf.is_modified() { "**" } else { "--" };
        let format = self.file.as_ref().map(|f| f.format).unwrap_or_default().label();
        let flags = match &self.file {
            Some(f) if f.conflict.is_some() => " [外部の変更と衝突]",
            Some(f) if f.missing => " [ディスクから消えた]",
            _ => "",
        };
        let (line, col) = self.line_col(self.buf.anchor(Buffer::MARKS, self.views.get(&id)?.point));
        let v = self.views.get_mut(&id)?;
        let text_rows = v.text_rows();
        let cols = v.term.cols as usize;
        // カーソルが見えるように表示位置を動かす
        if line < v.top {
            v.top = line;
        } else if line >= v.top + text_rows {
            v.top = line + 1 - text_rows;
        }
        let (top, rows) = (v.top, v.term.rows);
        let mut out = Vec::with_capacity(rows as usize);
        let mut cursor = (0u16, (line - top) as u16);
        for r in 0..text_rows {
            let li = top + r;
            if li < total {
                let s = self.buf.line(li);
                if li == line {
                    let before: String = s.chars().take(col).collect();
                    cursor.0 = fit(&before, usize::MAX).1.min(cols.saturating_sub(1)) as u16;
                }
                out.push(vec![Span { text: fit(&s, cols).0, style: 0 }]);
            } else {
                out.push(vec![Span { text: "~".into(), style: 3 }]);
            }
        }
        let mode =
            format!(" {modified} {name}{flags}  L{} C{}  {total} 行  {format}  clients={clients} ", line + 1, col);
        let (mut mode, w) = fit(&mode, cols);
        mode.push_str(&" ".repeat(cols.saturating_sub(w)));
        out.push(vec![Span { text: mode, style: 1 }]);
        out.push(vec![Span { text: fit(&self.message, cols).0, style: 2 }]);
        out.truncate(rows as usize);
        Some((out, cursor))
    }

    /// 前回からの差分のフレームを作る。変化が無ければ None
    pub fn frame(&mut self, id: u32) -> Option<Frame> {
        let (rows, cursor) = self.render(id)?;
        let v = self.views.get_mut(&id)?;
        let (full, changed) = match &v.last {
            None => (true, rows.iter().enumerate().map(|(y, r)| (y as u16, r.clone())).collect::<Vec<_>>()),
            Some(old) => (false, diff_rows(old, &rows)),
        };
        if !full && changed.is_empty() && v.ack == v.sent_ack && v.last_cursor == Some(cursor) {
            return None;
        }
        v.last = Some(rows);
        v.sent_ack = v.ack;
        v.last_cursor = Some(cursor);
        Some(Frame { ack: v.ack, full, cursor, rows: changed })
    }
}

fn diff_rows(old: &[Row], new: &[Row]) -> Vec<(u16, Row)> {
    new.iter().enumerate().filter(|(y, r)| old.get(*y) != Some(*r)).map(|(y, r)| (y as u16, r.clone())).collect()
}

/// タブを展開し、表示幅 `cols` に収まるように切る。(文字列, 表示幅)
fn fit(s: &str, cols: usize) -> (String, usize) {
    let mut out = String::new();
    let mut w = 0;
    for c in s.chars() {
        if c == '\t' {
            let n = 4 - w % 4;
            if w + n > cols {
                break;
            }
            out.push_str(&" ".repeat(n));
            w += n;
            continue;
        }
        // 制御文字は ^M のように見せる（端末に送ると画面が崩れる）
        if c.is_control() {
            if w + 2 > cols {
                break;
            }
            out.push('^');
            out.push(char::from_u32((c as u32 ^ 0x40) & 0x7F).unwrap_or('?'));
            w += 2;
            continue;
        }
        let cw = c.width().unwrap_or(0);
        if w + cw > cols {
            break;
        }
        out.push(c);
        w += cw;
    }
    (out, w)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ed(text: &str) -> Editor {
        let mut e = Editor::new();
        e.buf = Buffer::from_text(text);
        e.add_view(1, TermInfo { cols: 20, rows: 6, ..Default::default() });
        e
    }

    #[test]
    fn タブの展開と全角の切り詰め() {
        assert_eq!(fit("a\tb", 10), ("a   b".into(), 5));
        // 全角は 2 桁。5 桁には 2 文字まで
        assert_eq!(fit("日本語", 5), ("日本".into(), 4));
    }

    #[test]
    fn 挿入と削除と行の結合() {
        let mut e = ed("ab\ncd\n");
        e.key(1, 1, &KeyEv::ctrl('n'));
        e.key(1, 2, &KeyEv::ch('日'));
        assert_eq!(e.buf.text(), "ab\n日cd\n");
        e.key(1, 3, &KeyEv::plain(Key::Backspace));
        e.key(1, 4, &KeyEv::plain(Key::Backspace));
        assert_eq!(e.buf.text(), "abcd\n");
        assert_eq!(e.line_col(e.point(1)), (0, 2));
        e.key(1, 5, &KeyEv::plain(Key::Enter));
        assert_eq!(e.buf.text(), "ab\ncd\n");
        e.key(1, 6, &KeyEv::ctrl('d'));
        assert_eq!(e.buf.text(), "ab\nd\n");
    }

    #[test]
    fn 上下の移動は列を保つ() {
        let mut e = ed("abcdef\nx\nabcdef\n");
        e.key(1, 1, &KeyEv::ctrl('e'));
        e.key(1, 2, &KeyEv::ctrl('n'));
        assert_eq!(e.line_col(e.point(1)), (1, 1));
        e.key(1, 3, &KeyEv::ctrl('n'));
        assert_eq!(e.line_col(e.point(1)), (2, 6));
        e.key(1, 4, &KeyEv::ctrl('b'));
        e.key(1, 5, &KeyEv::ctrl('p'));
        e.key(1, 6, &KeyEv::ctrl('p'));
        assert_eq!(e.line_col(e.point(1)), (0, 5), "左右に動いたら、その列を保つ");
    }

    fn typing(e: &mut Editor, view: u32, s: &str) {
        for c in s.chars() {
            e.key(view, 0, &KeyEv::ch(c));
        }
    }

    #[test]
    fn 続けた入力は_20_文字ずつ_undo_する() {
        let mut e = ed("");
        typing(&mut e, 1, &"a".repeat(25));
        e.key(1, 0, &KeyEv::ctrl('/'));
        assert_eq!(e.buf.text(), "a".repeat(20));
        e.key(1, 0, &KeyEv::ctrl('/'));
        assert_eq!(e.buf.text(), "");
        assert_eq!(e.point(1), 0);
        e.key(1, 0, &KeyEv::ctrl('/'));
        assert_eq!(e.message, "これ以上 undo できない");
        // C-M-_ で redo。ポイントは最後の編集の後ろ
        e.key(1, 0, &KeyEv { key: Key::Char('_'), ctrl: true, alt: true });
        assert_eq!((e.buf.text(), e.point(1)), ("a".repeat(20), 20));
    }

    #[test]
    fn 移動をはさむと_undo_は分かれ_ポイントは編集の前に戻る() {
        let mut e = ed("hello\n");
        e.key(1, 0, &KeyEv::ctrl('e'));
        typing(&mut e, 1, "!!");
        e.key(1, 0, &KeyEv::ctrl('a'));
        typing(&mut e, 1, ">");
        e.key(1, 0, &KeyEv::ctrl('e'));
        // C-x u でも undo
        e.key(1, 0, &KeyEv::ctrl('x'));
        e.key(1, 0, &KeyEv::ch('u'));
        assert_eq!((e.buf.text(), e.point(1)), ("hello!!\n".into(), 0));
        e.key(1, 0, &KeyEv::ctrl('/'));
        assert_eq!((e.buf.text(), e.point(1)), ("hello\n".into(), 5));
    }

    #[test]
    fn ほかのクライアントの編集でポイントがずれない() {
        let mut e = ed("abc\ndef\n");
        e.add_view(2, TermInfo { cols: 20, rows: 6, ..Default::default() });
        // クライアント 2 は "def" の "e" の前にいる
        e.key(2, 0, &KeyEv::ctrl('n'));
        e.key(2, 0, &KeyEv::ctrl('f'));
        assert_eq!(e.line_col(e.point(2)), (1, 1));
        // クライアント 1 が先頭に 2 行入れる
        typing(&mut e, 1, "x\ny\n");
        e.key(1, 0, &KeyEv::plain(Key::Enter));
        let p2 = e.point(2);
        assert_eq!(e.buf.slice(p2..p2 + 1), "e", "同じ文字の前に留まる");
        assert_eq!(e.line_col(p2), (4, 1));
        // クライアント 2 のいる行を、クライアント 1 が消す
        e.key(1, 0, &KeyEv::ctrl('n'));
        for _ in 0..4 {
            e.key(1, 0, &KeyEv::ctrl('d'));
        }
        assert_eq!(e.buf.text(), "x\ny\n\nabc\n");
        assert_eq!(e.line_col(e.point(2)), (4, 0), "消された範囲の中にいたら、その位置に寄る");
        e.remove_view(2);
        assert_eq!(e.buf.anchors(Buffer::MARKS).len(), 1, "去ったクライアントのポイントは消す");
    }

    #[test]
    fn 変わった行だけを送る() {
        let mut e = ed("one\ntwo\nthree\n");
        let f = e.frame(1).unwrap();
        assert!(f.full);
        assert_eq!(f.rows.len(), 6);
        assert!(e.frame(1).is_none(), "変化が無ければ送らない");
        e.key(1, 1, &KeyEv::ch('X'));
        let f = e.frame(1).unwrap();
        assert!(!f.full);
        assert_eq!(f.ack, 1);
        // 1 行目とモードライン（C の値が変わる）
        assert_eq!(f.rows.iter().map(|r| r.0).collect::<Vec<_>>(), vec![0, 4]);
        // 画面が変わらなくても ack は届ける
        e.ack(1, 2);
        let f = e.frame(1).unwrap();
        assert_eq!((f.ack, f.rows.len()), (2, 0));
    }

    #[test]
    fn ビューごとに表示位置を持つ() {
        let body: String = (0..100).map(|i| format!("line {i}\n")).collect();
        let mut e = ed(&body);
        e.add_view(2, TermInfo { cols: 20, rows: 6, ..Default::default() });
        e.key(1, 1, &KeyEv::alt('>'));
        let (rows, cur) = e.render(1).unwrap();
        assert_eq!(rows[3][0].text, "");
        assert_eq!(rows[2][0].text, "line 99");
        assert_eq!(cur, (0, 3));
        let (rows2, _) = e.render(2).unwrap();
        assert_eq!(rows2[0][0].text, "line 0");
    }

    struct Tmp(PathBuf);
    impl Tmp {
        fn new(name: &str) -> Self {
            let p = std::env::temp_dir().join(format!("syake-editor-test-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p).unwrap();
            Tmp(p)
        }
        fn path(&self, name: &str) -> String {
            self.0.join(name).to_string_lossy().into_owned()
        }
    }
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn mode_line(e: &mut Editor) -> String {
        e.resize(1, 100, 6);
        let (rows, _) = e.render(1).unwrap();
        rows[rows.len() - 2][0].text.clone()
    }

    fn save(e: &mut Editor) {
        e.key(1, 0, &KeyEv::ctrl('x'));
        e.key(1, 0, &KeyEv::ctrl('s'));
    }

    #[test]
    fn shift_jis_と_crlf_のファイルを編集して元の形式で保存する() {
        let t = Tmp::new("sjis");
        let p = t.path("a.txt");
        let (bytes, _, _) = encoding_rs::SHIFT_JIS.encode("日本語の文章です。\r\n二行目\r\n");
        std::fs::write(&p, &bytes).unwrap();
        let mut e = ed("");
        e.open(1, &p, false);
        assert_eq!(e.buf.text(), "日本語の文章です。\n二行目\n");
        let m = mode_line(&mut e);
        assert!(m.contains("-- a.txt") && m.contains("Shift_JIS CRLF"), "{m}");
        typing(&mut e, 1, "追加");
        assert!(mode_line(&mut e).contains("** a.txt"));
        save(&mut e);
        assert!(e.message.contains("を保存した"), "{}", e.message);
        assert!(mode_line(&mut e).contains("-- a.txt"));
        let (want, _, _) = encoding_rs::SHIFT_JIS.encode("追加日本語の文章です。\r\n二行目\r\n");
        assert_eq!(std::fs::read(&p).unwrap(), want.into_owned());
        // Shift_JIS に無い文字は保存しない
        typing(&mut e, 1, "😀");
        save(&mut e);
        assert!(e.message.contains("「😀」（U+1F600、1 行目） は Shift_JIS に変換できない"), "{}", e.message);
        assert!(e.buf.is_modified());
    }

    #[test]
    fn 末尾の改行を加え_undo_できる() {
        let t = Tmp::new("eol");
        let p = t.path("b.txt");
        std::fs::write(&p, "a\n").unwrap();
        let mut e = ed("");
        e.open(1, &p, false);
        e.key(1, 0, &KeyEv::alt('>'));
        typing(&mut e, 1, "b");
        save(&mut e);
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "a\nb\n");
        assert_eq!(e.buf.text(), "a\nb\n", "バッファにも加える");
        e.key(1, 0, &KeyEv::ctrl('/'));
        assert_eq!(e.buf.text(), "a\nb", "加えた改行は 1 回の undo で戻る");
        // 元のファイルに末尾の改行が無ければ加えない
        let q = t.path("c.txt");
        std::fs::write(&q, "x").unwrap();
        save(&mut e);
        let mut e = ed("");
        e.open(1, &q, false);
        typing(&mut e, 1, "y");
        save(&mut e);
        assert_eq!(std::fs::read_to_string(&q).unwrap(), "yx");
    }

    #[test]
    fn 新しいファイルと_未保存の変更がある間は別のファイルを開かない() {
        let t = Tmp::new("new");
        let p = t.path("new.txt");
        let mut e = ed("");
        e.open(1, &p, false);
        assert!(e.message.contains("新しいファイル"), "{}", e.message);
        typing(&mut e, 1, "hi");
        e.open(1, &t.path("other.txt"), false);
        assert!(e.message.contains("未保存の変更がある"), "{}", e.message);
        assert_eq!(e.name(), "new.txt");
        save(&mut e);
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "hi\n", "新しいファイルは末尾に改行を加える");
        e.open(1, &t.path("other.txt"), false);
        assert_eq!(e.name(), "other.txt");
    }

    #[test]
    fn バイナリファイルは尋ねてから開く() {
        let t = Tmp::new("bin");
        let p = t.path("x.bin");
        std::fs::write(&p, b"\x00\x01ab\r").unwrap();
        let mut e = ed("");
        e.open(1, &p, false);
        assert!(e.message.contains("バイナリファイルらしい"));
        e.key(1, 0, &KeyEv::ch('n'));
        assert!(e.file.is_none());
        e.open(1, &p, false);
        e.key(1, 0, &KeyEv::ch('y'));
        assert_eq!(e.name(), "x.bin");
        // 制御文字は ^@ のように見せる
        let (rows, _) = e.render(1).unwrap();
        assert_eq!(rows[0][0].text, "^@^Aab^M");
    }

    fn opened(t: &Tmp, name: &str, text: &str) -> (Editor, String) {
        let p = t.path(name);
        std::fs::write(&p, text).unwrap();
        let mut e = ed("");
        e.open(1, &p, false);
        (e, p)
    }

    #[test]
    fn 外部で変わったら差分を編集として読み直し_ポイントは残る() {
        let t = Tmp::new("reload");
        let (mut e, p) = opened(&t, "a.txt", "one\ntwo\nthree\n");
        // ポイントは "three" の "h" の前
        e.key(1, 0, &KeyEv::ctrl('n'));
        e.key(1, 0, &KeyEv::ctrl('n'));
        e.key(1, 0, &KeyEv::ctrl('f'));
        assert_eq!(e.check_file(), Recheck::No, "変わっていない");
        std::fs::write(&p, "ONE\nzero\ntwo\nthree\n").unwrap();
        e.check_file();
        assert_eq!(e.buf.text(), "ONE\nzero\ntwo\nthree\n");
        assert!(e.message.contains("読み直した"), "{}", e.message);
        assert!(!e.buf.is_modified());
        let p1 = e.point(1);
        assert_eq!(e.buf.slice(p1..p1 + 1), "h", "変わっていない行のポイントはそのまま");
        // 読み直しは 1 回の undo で戻せる（戻すと未保存の変更になる）
        e.key(1, 0, &KeyEv::ctrl('/'));
        assert_eq!(e.buf.text(), "one\ntwo\nthree\n");
        assert!(e.buf.is_modified());
    }

    #[test]
    fn 未保存の変更があれば_3_way_マージする() {
        let t = Tmp::new("merge");
        let (mut e, p) = opened(&t, "a.txt", "1\n2\n3\n4\n5\n");
        typing(&mut e, 1, "mine ");
        std::fs::write(&p, "1\n2\n3\n4\ntheirs\n").unwrap();
        e.check_file();
        assert_eq!(e.buf.text(), "mine 1\n2\n3\n4\ntheirs\n");
        assert!(e.message.contains("マージした"), "{}", e.message);
        assert!(e.buf.is_modified(), "自分の変更はまだ保存していない");
        // 保存するとき、ディスクは基準の内容と同じなので尋ねない
        save(&mut e);
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "mine 1\n2\n3\n4\ntheirs\n");
        // 自分の保存は外部変更とみなさない
        e.check_file();
        assert!(e.message.contains("を保存した"), "{}", e.message);
    }

    #[test]
    fn 衝突したらマージせず_保存の前に尋ねる() {
        let t = Tmp::new("conflict");
        let (mut e, p) = opened(&t, "a.txt", "1\n2\n3\n");
        typing(&mut e, 1, "mine");
        std::fs::write(&p, "theirs\n2\n3\n").unwrap();
        e.check_file();
        assert_eq!(e.buf.text(), "mine1\n2\n3\n", "マージしない");
        assert!(e.message.contains("衝突している（1 か所、1 行目から）"), "{}", e.message);
        assert!(mode_line(&mut e).contains("[外部の変更と衝突]"));
        // 同じ内容では何度も知らせない
        e.message.clear();
        e.check_file();
        assert!(e.message.is_empty());
        // 保存しようとすると尋ねる。n ならやめる、y なら上書きする
        save(&mut e);
        assert!(e.message.contains("上書きして保存する？"), "{}", e.message);
        e.key(1, 0, &KeyEv::ch('n'));
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "theirs\n2\n3\n");
        save(&mut e);
        e.key(1, 0, &KeyEv::ch('y'));
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "mine1\n2\n3\n");
        assert!(!mode_line(&mut e).contains("衝突"));
    }

    #[test]
    fn 消えたら少し待ってから知らせ_保存すれば作り直す() {
        let t = Tmp::new("missing");
        let (mut e, p) = opened(&t, "a.txt", "x\n");
        std::fs::remove_file(&p).unwrap();
        assert_eq!(e.check_file(), Recheck::After(MISSING_GRACE));
        // 作り直されていれば、知らせない
        std::fs::write(&p, "x\n").unwrap();
        assert_eq!(e.check_file(), Recheck::No);
        assert!(!mode_line(&mut e).contains("消えた"));
        std::fs::remove_file(&p).unwrap();
        e.check_file();
        assert_eq!(e.check_file(), Recheck::No);
        assert!(mode_line(&mut e).contains("[ディスクから消えた]"));
        assert_eq!(e.buf.text(), "x\n", "バッファは残す");
        save(&mut e);
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "x\n");
        assert!(!mode_line(&mut e).contains("消えた"));
    }
}
