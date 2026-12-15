//! 編集状態（骨格のスパイクから移した最小限のもの）。バッファは全クライアントで共有し、
//! カーソルと表示位置はクライアント（ビュー）ごとに持つ。描画はバックエンドで行い、
//! 前に送った画面との差分（変わった行）だけを送る（§4-3-1）。
//!
//! Phase 1 の手順 3〜6 で、バッファ層（Anchor、undo）、ファイルの読み書き、emacs の編集に置き換える。

use std::collections::BTreeMap;
use std::path::PathBuf;

use syake_buffer::Buffer;
use syake_protocol::msg::{Frame, Key, KeyEv, Row, Span, TermInfo};
use unicode_width::UnicodeWidthChar;

const WELCOME: &str = "syake-editor（Phase 1 の骨格）\n\nC-x C-c: 終了  C-g: 中断\n";

pub struct View {
    pub term: TermInfo,
    pub line: usize,
    /// 行の中の文字の位置（char 単位）
    pub col: usize,
    pub top: usize,
    /// 前に送った画面。None なら次は全体を送る
    last: Option<Vec<Row>>,
    pub ack: u64,
    sent_ack: u64,
    last_cursor: Option<(u16, u16)>,
    prefix: Option<char>,
}

impl View {
    fn new(term: TermInfo) -> Self {
        Self { term, line: 0, col: 0, top: 0, last: None, ack: 0, sent_ack: 0, last_cursor: None, prefix: None }
    }

    fn text_rows(&self) -> usize {
        (self.term.rows as usize).saturating_sub(2).max(1)
    }
}

pub struct Editor {
    pub buf: Buffer,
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
        Self { buf: Buffer::from_text(WELCOME), path: None, views: BTreeMap::new(), message: String::new() }
    }

    pub fn open(&mut self, path: &str) -> std::io::Result<()> {
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            // まだ無いファイルは空のバッファにする
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(e),
        };
        self.buf = Buffer::from_text(&text);
        self.path = Some(PathBuf::from(path));
        for v in self.views.values_mut() {
            (v.line, v.col, v.top) = (0, 0, 0);
        }
        self.message = format!("{path} を開いた（{} 行）", self.total_lines());
        Ok(())
    }

    pub fn total_lines(&self) -> usize {
        self.buf.line_count()
    }

    fn byte_at(&self, line: usize, col: usize) -> usize {
        let s = self.buf.line(line);
        let off = s.char_indices().nth(col).map(|(b, _)| b).unwrap_or(s.len());
        self.buf.line_start(line) + off
    }

    fn line_chars(&self, line: usize) -> usize {
        self.buf.line(line).chars().count()
    }

    pub fn add_view(&mut self, id: u32, term: TermInfo) {
        self.views.insert(id, View::new(term));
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

    pub fn key(&mut self, id: u32, seq: u64, ev: &KeyEv) {
        let Some(v) = self.views.get(&id) else { return };
        let (mut line, mut col, page, prefix) = (v.line, v.col, v.text_rows(), v.prefix);
        let mut new_prefix = None;
        let total = self.total_lines();
        match (prefix, ev) {
            (Some('x'), KeyEv { key: Key::Char('c'), ctrl: true, .. }) => {
                self.message = "C-x C-c はクライアントが処理する".into();
            }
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
                self.buf.insert(at, c.encode_utf8(&mut [0; 4]));
                col += 1;
            }
            (None, KeyEv { key: Key::Tab, .. }) => {
                let at = self.byte_at(line, col);
                self.buf.insert(at, "\t");
                col += 1;
            }
            (None, KeyEv { key: Key::Enter, .. }) => {
                let at = self.byte_at(line, col);
                self.buf.insert(at, "\n");
                line += 1;
                col = 0;
            }
            (None, KeyEv { key: Key::Backspace, .. }) => {
                if col > 0 {
                    let col = col.min(self.line_chars(line));
                    let (a, b) = (self.byte_at(line, col - 1), self.byte_at(line, col));
                    self.buf.delete(a..b);
                } else if line > 0 {
                    let prev = self.line_chars(line - 1);
                    let (a, b) = (self.byte_at(line - 1, prev), self.buf.line_start(line));
                    self.buf.delete(a..b);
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
        let v = self.views.get_mut(&id).expect("上で確かめた");
        (v.line, v.col, v.prefix) = (line, col, new_prefix);
        v.ack = v.ack.max(seq);
        if prefix.is_some() && new_prefix.is_none() && self.message.ends_with('-') {
            self.message.clear();
        }
        // ほかのビューのカーソルがバッファの外に出ないようにする
        for v in self.views.values_mut() {
            v.line = v.line.min(total - 1);
        }
    }

    /// ビューの画面を作る（行の内容とカーソルの位置）
    pub fn render(&mut self, id: u32) -> Option<(Vec<Row>, (u16, u16))> {
        let total = self.total_lines();
        let clients = self.views.len();
        // emacs のバッファ名と同じく、ファイル名だけを出す（長いパスでモードラインが切れないように）
        let name = self
            .path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "*scratch*".into());
        let v = self.views.get_mut(&id)?;
        let text_rows = v.text_rows();
        let cols = v.term.cols as usize;
        // カーソルが見えるように表示位置を動かす
        if v.line < v.top {
            v.top = v.line;
        } else if v.line >= v.top + text_rows {
            v.top = v.line + 1 - text_rows;
        }
        let (line, col, top, rows) = (v.line, v.col, v.top, v.term.rows);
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
        let mode = format!(" {name}  L{} C{}  {total} 行  clients={clients} ", line + 1, col);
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
        let v = &e.views[&1];
        assert_eq!((v.line, v.col), (0, 2));
        e.key(1, 5, &KeyEv::plain(Key::Enter));
        assert_eq!(e.buf.text(), "ab\ncd\n");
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
}
