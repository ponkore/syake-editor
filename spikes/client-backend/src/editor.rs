//! バックエンドの編集状態（最小限）。バッファは全クライアントで共有し、
//! カーソルと表示位置はクライアント（ビュー）ごとに持つ。
//! 描画はバックエンドで行い、前回送った画面との差分（変わった行）だけを送る。

use std::collections::BTreeMap;
use std::path::PathBuf;

use crop::Rope;
use unicode_width::UnicodeWidthChar;

use crate::proto::{Frame, Key, KeyEv, Row, Span};

pub struct View {
    pub cols: u16,
    pub rows: u16,
    pub line: usize,
    /// 行の中の文字の位置（char 単位）
    pub col: usize,
    pub top: usize,
    /// 前に送った画面。None なら次は全体を送る
    pub last: Option<Vec<Row>>,
    pub ack: u64,
    pub sent_ack: u64,
    last_cursor: Option<(u16, u16)>,
    prefix: Option<char>,
}

impl View {
    pub fn new(cols: u16, rows: u16) -> Self {
        Self { cols, rows, line: 0, col: 0, top: 0, last: None, ack: 0, sent_ack: 0, last_cursor: None, prefix: None }
    }
    fn text_rows(&self) -> usize {
        (self.rows as usize).saturating_sub(2).max(1)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    None,
    /// C-c b: 中断フラグを見ながら arg ミリ秒 CPU を使う
    Busy(u64),
}

pub struct Editor {
    pub rope: Rope,
    pub path: Option<PathBuf>,
    pub views: BTreeMap<u32, View>,
    pub message: String,
}

impl Default for Editor {
    fn default() -> Self {
        Self::new()
    }
}

impl Editor {
    pub fn new() -> Self {
        Self {
            rope: Rope::from("syake-editor のスパイク: クライアントとバックエンドの骨格\n\nC-x C-c: 終了  C-c b: 5 秒かかるコマンド（C-g で中断）\n"),
            path: None,
            views: BTreeMap::new(),
            message: String::new(),
        }
    }

    pub fn open(&mut self, path: &str) -> std::io::Result<()> {
        let text = std::fs::read_to_string(path)?;
        self.rope = Rope::from(text);
        self.path = Some(PathBuf::from(path));
        for v in self.views.values_mut() {
            v.line = 0;
            v.col = 0;
            v.top = 0;
        }
        self.message = format!("{} を開いた（{} 行）", path, self.total_lines());
        Ok(())
    }

    pub fn total_lines(&self) -> usize {
        let n = self.rope.line_len();
        let ends_nl = self.rope.byte_len() > 0 && self.rope.byte(self.rope.byte_len() - 1) == b'\n';
        if n == 0 || ends_nl { n + 1 } else { n }
    }

    pub fn line_str(&self, i: usize) -> String {
        if i < self.rope.line_len() { self.rope.line(i).to_string() } else { String::new() }
    }

    fn line_start(&self, i: usize) -> usize {
        if i < self.rope.line_len() { self.rope.byte_of_line(i) } else { self.rope.byte_len() }
    }

    fn byte_at(&self, line: usize, col: usize) -> usize {
        let s = self.line_str(line);
        let off = s.char_indices().nth(col).map(|(b, _)| b).unwrap_or(s.len());
        self.line_start(line) + off
    }

    fn line_chars(&self, line: usize) -> usize {
        self.line_str(line).chars().count()
    }

    pub fn add_view(&mut self, id: u32, cols: u16, rows: u16) {
        self.views.insert(id, View::new(cols, rows));
    }

    pub fn resize(&mut self, id: u32, cols: u16, rows: u16) {
        if let Some(v) = self.views.get_mut(&id) {
            v.cols = cols;
            v.rows = rows;
            v.last = None;
        }
    }

    pub fn key(&mut self, id: u32, seq: u64, ev: &KeyEv) -> Action {
        let Some(v) = self.views.get(&id) else { return Action::None };
        let (mut line, mut col, page) = (v.line, v.col, v.text_rows());
        let prefix = v.prefix;
        let mut new_prefix = None;
        let mut action = Action::None;
        let total = self.total_lines();
        match (prefix, ev) {
            (Some('x'), KeyEv { key: Key::Char('c'), ctrl: true, .. }) => {
                self.message = "C-x C-c はクライアントが処理する".into();
            }
            (Some('c'), KeyEv { key: Key::Char('b'), .. }) => action = Action::Busy(5000),
            (Some(_), _) => self.message = "未定義のキー".into(),
            (None, KeyEv { key: Key::Char(c), ctrl: true, alt: false }) => match c {
                'x' | 'c' => {
                    new_prefix = Some(*c);
                    self.message = format!("C-{c}-");
                }
                'f' => col += 1,
                'b' => col = col.saturating_sub(1),
                'n' => line += 1,
                'p' => line = line.saturating_sub(1),
                'a' => col = 0,
                'e' => col = usize::MAX,
                'v' => line += page,
                'g' => self.message = "Quit".into(),
                _ => self.message = format!("C-{c} は未定義"),
            },
            (None, KeyEv { key: Key::Char(c), alt: true, .. }) => match c {
                'v' => line = line.saturating_sub(page),
                '<' => (line, col) = (0, 0),
                '>' => line = total - 1,
                _ => self.message = format!("M-{c} は未定義"),
            },
            (None, KeyEv { key: Key::Char(c), .. }) => {
                let at = self.byte_at(line, col);
                self.rope.insert(at, c.encode_utf8(&mut [0; 4]));
                col += 1;
            }
            (None, KeyEv { key: Key::Tab, .. }) => {
                let at = self.byte_at(line, col);
                self.rope.insert(at, "\t");
                col += 1;
            }
            (None, KeyEv { key: Key::Enter, .. }) => {
                let at = self.byte_at(line, col);
                self.rope.insert(at, "\n");
                line += 1;
                col = 0;
            }
            (None, KeyEv { key: Key::Backspace, .. }) => {
                if col > 0 {
                    let col = col.min(self.line_chars(line));
                    let (a, b) = (self.byte_at(line, col - 1), self.byte_at(line, col));
                    self.rope.delete(a..b);
                } else if line > 0 {
                    let prev = self.line_chars(line - 1);
                    let (a, b) = (self.byte_at(line - 1, prev), self.line_start(line));
                    self.rope.delete(a..b);
                    line -= 1;
                    col = prev + 1;
                }
                col = col.saturating_sub(1);
            }
            (None, KeyEv { key: Key::Left, .. }) => col = col.saturating_sub(1),
            (None, KeyEv { key: Key::Right, .. }) => col += 1,
            (None, KeyEv { key: Key::Up, .. }) => line = line.saturating_sub(1),
            (None, KeyEv { key: Key::Down, .. }) => line += 1,
            (None, KeyEv { key: Key::PageDown, .. }) => line += page,
            (None, KeyEv { key: Key::PageUp, .. }) => line = line.saturating_sub(page),
            (None, KeyEv { key: Key::Home, .. }) => col = 0,
            (None, KeyEv { key: Key::End, .. }) => col = usize::MAX,
            (None, KeyEv { key: Key::Esc, .. }) => {}
        }
        let total = self.total_lines();
        line = line.min(total - 1);
        col = col.min(self.line_chars(line));
        let v = self.views.get_mut(&id).unwrap();
        v.line = line;
        v.col = col;
        v.prefix = new_prefix;
        v.ack = v.ack.max(seq);
        if prefix.is_some() && new_prefix.is_none() && self.message.ends_with('-') {
            self.message.clear();
        }
        // ほかのビューのカーソルがバッファの外に出ないようにする
        for v in self.views.values_mut() {
            v.line = v.line.min(total - 1);
        }
        action
    }

    pub fn ack(&mut self, id: u32, seq: u64) {
        if let Some(v) = self.views.get_mut(&id) {
            v.ack = v.ack.max(seq);
        }
    }

    /// ビューの画面を作る（行の内容とカーソルの位置）
    pub fn render(&mut self, id: u32) -> Option<(Vec<Row>, (u16, u16))> {
        let total = self.total_lines();
        let clients = self.views.len();
        let name = self.path.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| "*scratch*".into());
        let v = self.views.get_mut(&id)?;
        let text_rows = v.text_rows();
        let cols = v.cols as usize;
        // カーソルが見えるように表示位置を動かす
        if v.line < v.top {
            v.top = v.line;
        } else if v.line >= v.top + text_rows {
            v.top = v.line + 1 - text_rows;
        }
        let (line, col, top, rows) = (v.line, v.col, v.top, v.rows);
        let mut out = Vec::with_capacity(rows as usize);
        let mut cursor = (0u16, (line - top) as u16);
        for r in 0..text_rows {
            let li = top + r;
            if li < total {
                let s = self.line_str(li);
                let (text, _) = fit(&s, cols);
                if li == line {
                    let before: String = s.chars().take(col).collect();
                    cursor.0 = fit(&before, usize::MAX).1.min(cols.saturating_sub(1)) as u16;
                }
                out.push(vec![Span { text, style: 0 }]);
            } else {
                out.push(vec![Span { text: "~".into(), style: 3 }]);
            }
        }
        let mode = format!(" {name}  L{} C{}  {} 行  clients={} ", line + 1, col, total, clients);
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

pub fn diff_rows(old: &[Row], new: &[Row]) -> Vec<(u16, Row)> {
    new.iter()
        .enumerate()
        .filter(|(y, r)| old.get(*y) != Some(*r))
        .map(|(y, r)| (y as u16, r.clone()))
        .collect()
}

/// タブを展開し、表示幅 `cols` に収まるように切る。(文字列, 表示幅)
pub fn fit(s: &str, cols: usize) -> (String, usize) {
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
        e.rope = Rope::from(text);
        e.add_view(1, 20, 6);
        e
    }

    fn text(e: &Editor) -> String {
        e.rope.to_string()
    }

    #[test]
    fn fit_expands_tabs_and_cuts_wide_chars() {
        assert_eq!(fit("a\tb", 10), ("a   b".into(), 5));
        // 全角は 2 桁。5 桁には 2 文字まで
        assert_eq!(fit("日本語", 5), ("日本".into(), 4));
    }

    #[test]
    fn insert_backspace_and_join_lines() {
        let mut e = ed("ab\ncd\n");
        e.key(1, 1, &KeyEv::ctrl('n'));
        e.key(1, 2, &KeyEv::ch('日'));
        assert_eq!(text(&e), "ab\n日cd\n");
        e.key(1, 3, &KeyEv::plain(Key::Backspace));
        e.key(1, 4, &KeyEv::plain(Key::Backspace));
        assert_eq!(text(&e), "abcd\n");
        let v = &e.views[&1];
        assert_eq!((v.line, v.col), (0, 2));
        e.key(1, 5, &KeyEv::plain(Key::Enter));
        assert_eq!(text(&e), "ab\ncd\n");
    }

    #[test]
    fn crlf_join_removes_both_bytes() {
        let mut e = ed("ab\r\ncd");
        e.key(1, 1, &KeyEv::ctrl('n'));
        e.key(1, 2, &KeyEv::plain(Key::Backspace));
        assert_eq!(text(&e), "abcd");
    }

    #[test]
    fn frame_sends_only_changed_rows() {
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
    fn view_scrolls_to_cursor_and_views_are_independent() {
        let body: String = (0..100).map(|i| format!("line {i}\n")).collect();
        let mut e = ed(&body);
        e.add_view(2, 20, 6);
        e.key(1, 1, &KeyEv::alt('>'));
        let (rows, cur) = e.render(1).unwrap();
        assert_eq!(rows[3][0].text, "");
        assert_eq!(rows[2][0].text, "line 99");
        assert_eq!(cur, (0, 3));
        let (rows2, _) = e.render(2).unwrap();
        assert_eq!(rows2[0][0].text, "line 0");
    }
}
