//! LSP のスニペット（`foo(${1:a}, ${2:b})$0`）と、欄を TAB で順に移る操作（yasnippet と同じ）。
//!
//! - 書式は LSP の仕様の Snippet Syntax。欄（`$1`、`${1:既定}`、`${1|a,b|}`）、最後の位置（`$0`）、
//!   変数（`$TM_FILENAME` など。使わないので、既定の文字か空にする）、`\$` `\}` `\\` の逃がし
//! - 同じ番号の欄が何度か出てきたら、最初のものだけを欄にする（ほかは文字として入れる。ミラーは作らない）
//! - 欄に移ったら、その既定の文字を選んだ扱いにする: そのまま文字を打つ（または C-d を押す）と、既定の文字を
//!   消してから入れる。TAB / S-TAB で次 / 前の欄へ。最後の欄から TAB で `$0`（無ければスニペットの末尾）へ
//!   移って終わる。ポイントがスニペットの外へ出たら終わる。C-g でも終わる

use std::ops::Range;
use syake_i18n::tr;

use syake_buffer::{AnchorId, AnchorSetId, Bias, Version};
use syake_protocol::msg::Key;

use super::Editor;
use super::keymap::Cmd;

/// 読んだスニペット
#[derive(Debug, PartialEq, Eq)]
pub struct Parsed {
    pub text: String,
    /// 欄（番号の順。1 から。0 は `last`）。テキストの中の範囲
    pub fields: Vec<Range<usize>>,
    /// `$0` の位置
    pub last: Option<usize>,
}

/// スニペットを読む
pub fn parse(s: &str) -> Parsed {
    let chars: Vec<char> = s.chars().collect();
    let mut p = Parser { chars: &chars, i: 0, text: String::new(), stops: Vec::new() };
    p.run(false);
    let mut stops = p.stops;
    stops.sort_by_key(|(n, _)| *n);
    let last = stops.iter().find(|(n, _)| *n == 0).map(|(_, r)| r.start);
    let mut fields: Vec<Range<usize>> = Vec::new();
    let mut seen = Vec::new();
    for (n, r) in stops {
        if n != 0 && !seen.contains(&n) {
            seen.push(n);
            fields.push(r);
        }
    }
    Parsed { text: p.text, fields, last }
}

struct Parser<'a> {
    chars: &'a [char],
    i: usize,
    text: String,
    stops: Vec<(u32, Range<usize>)>,
}

impl Parser<'_> {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.i).copied()
    }

    /// `}` まで（`nested` のとき）か終わりまで読む
    fn run(&mut self, nested: bool) {
        while let Some(c) = self.peek() {
            match c {
                '\\' if matches!(self.chars.get(self.i + 1), Some('$' | '}' | '\\')) => {
                    self.text.push(self.chars[self.i + 1]);
                    self.i += 2;
                }
                '}' if nested => return,
                '$' => self.dollar(),
                _ => {
                    self.text.push(c);
                    self.i += 1;
                }
            }
        }
    }

    fn number(&mut self) -> Option<u32> {
        let start = self.i;
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.i += 1;
        }
        (self.i > start).then(|| self.chars[start..self.i].iter().collect::<String>().parse().ok()).flatten()
    }

    fn name(&mut self) -> String {
        let start = self.i;
        while self.peek().is_some_and(|c| c.is_ascii_alphanumeric() || c == '_') {
            self.i += 1;
        }
        self.chars[start..self.i].iter().collect()
    }

    fn dollar(&mut self) {
        let at = self.i;
        self.i += 1;
        // $1
        if let Some(n) = self.number() {
            let pos = self.text.len();
            self.stops.push((n, pos..pos));
            return;
        }
        // $NAME（変数は使わないので、何も入れない）
        if self.peek().is_some_and(|c| c.is_ascii_alphabetic() || c == '_') {
            self.name();
            return;
        }
        if self.peek() != Some('{') {
            self.text.push('$');
            return;
        }
        self.i += 1;
        let start = self.text.len();
        if let Some(n) = self.number() {
            match self.peek() {
                Some('}') => self.i += 1,
                Some(':') => {
                    self.i += 1;
                    self.run(true);
                    self.i += 1;
                }
                Some('|') => {
                    // 選択肢は最初のものを入れる
                    self.i += 1;
                    let mut first = true;
                    while let Some(c) = self.peek() {
                        self.i += 1;
                        match c {
                            '\\' => {
                                if let Some(e) = self.peek() {
                                    self.i += 1;
                                    if first {
                                        self.text.push(e);
                                    }
                                }
                            }
                            ',' => first = false,
                            '|' => break,
                            _ if first => self.text.push(c),
                            _ => {}
                        }
                    }
                    if self.peek() == Some('}') {
                        self.i += 1;
                    }
                }
                _ => {
                    // 読めない書き方は、そのまま文字にする
                    self.i = at + 1;
                    self.text.truncate(start);
                    self.text.push('$');
                    return;
                }
            }
            self.stops.push((n, start..self.text.len()));
            return;
        }
        // ${NAME} / ${NAME:既定}（変換 ${NAME/…/…/} は使わないので、既定も無いものとする）
        let name = self.name();
        if name.is_empty() {
            self.i = at + 1;
            self.text.push('$');
            return;
        }
        match self.peek() {
            Some(':') => {
                self.i += 1;
                self.run(true);
                self.i += 1;
            }
            _ => {
                while let Some(c) = self.peek() {
                    self.i += 1;
                    if c == '}' {
                        break;
                    }
                }
            }
        }
    }
}

/// 欄を順に移っている状態（ビューごと）
pub(super) struct Session {
    pub buf: u32,
    set: AnchorSetId,
    /// 欄の始まりと終わり（番号の順）
    fields: Vec<(AnchorId, AnchorId)>,
    /// `$0`（無ければスニペットの末尾）
    last: AnchorId,
    /// スニペット全体
    whole: (AnchorId, AnchorId),
    /// いまの欄
    cur: usize,
    /// いまの欄に移ったときの版（変わっていなければ、既定の文字はまだ選んだ扱い）
    entered: Version,
}

impl Editor {
    /// 入れたスニペットの欄を移り始める（`at` はスニペットを入れた位置。欄が無ければ `$0` へ移るだけ）
    pub(super) fn snippet_start(&mut self, id: u32, at: usize, s: &Parsed) {
        self.snippet_end(id);
        let b = self.views[&id].buf;
        let end = at + s.text.len();
        let last = s.last.map_or(end, |o| at + o);
        if s.fields.is_empty() {
            self.set_point(id, last);
            return;
        }
        let buf = &mut self.bufs.get_mut(&b).expect("ある").buf;
        let set = buf.add_anchor_set();
        // 欄は打った文字を含むように広げる（始まりは左、終わりは右に寄せる）
        let mut items = vec![(at, Bias::Left), (end, Bias::Right), (last, Bias::Right)];
        for r in &s.fields {
            items.push((at + r.start, Bias::Left));
            items.push((at + r.end, Bias::Right));
        }
        let ids = buf.create_anchors(set, &items);
        let fields = ids[3..].chunks(2).map(|c| (c[0], c[1])).collect();
        let version = buf.version();
        let v = self.views.get_mut(&id).expect("ある");
        v.snippet =
            Some(Session { buf: b, set, fields, last: ids[2], whole: (ids[0], ids[1]), cur: 0, entered: version });
        self.snippet_goto(id, 0);
    }

    pub(super) fn snippet_end(&mut self, id: u32) {
        let Some(v) = self.views.get_mut(&id) else { return };
        let Some(s) = v.snippet.take() else { return };
        if let Some(e) = self.bufs.get_mut(&s.buf) {
            e.buf.remove_anchor_set(s.set);
        }
    }

    /// いまの欄の範囲（描画に使う）
    pub(super) fn snippet_field(&self, id: u32) -> Option<Range<usize>> {
        let v = self.views.get(&id)?;
        let s = v.snippet.as_ref().filter(|s| s.buf == v.buf)?;
        let buf = &self.bufs.get(&s.buf)?.buf;
        let (a, b) = s.fields[s.cur];
        Some(buf.anchor(s.set, a)..buf.anchor(s.set, b))
    }

    fn snippet_goto(&mut self, id: u32, i: usize) {
        let v = self.views.get_mut(&id).expect("ある");
        let s = v.snippet.as_mut().expect("呼んだ側で確かめた");
        s.cur = i;
        let buf = &self.bufs[&s.buf].buf;
        s.entered = buf.version();
        let (a, b) = s.fields[i];
        let (a, b) = (buf.anchor(s.set, a), buf.anchor(s.set, b));
        self.set_point(id, a);
        let msg = if a == b {
            String::new()
        } else {
            tr!(" (typing replaces the default text; TAB: next field, S-TAB: previous field)")
        };
        if !msg.is_empty() {
            self.views.get_mut(&id).expect("ある").echo =
                tr!("Field {n}/{total}{help}", n = i + 1, total = self.snippet_len(id), help = msg);
        }
    }

    fn snippet_len(&self, id: u32) -> usize {
        self.views[&id].snippet.as_ref().map_or(0, |s| s.fields.len())
    }

    /// TAB / S-TAB: 次 / 前の欄へ（`SnippetNextField` / `SnippetPrevField`）
    pub(super) fn snippet_move(&mut self, id: u32, forward: bool) -> Result<(), String> {
        let Some(s) = self.views[&id].snippet.as_ref() else {
            return Err(tr!("Not moving between snippet fields"));
        };
        let (cur, n) = (s.cur, s.fields.len());
        if forward {
            if cur + 1 < n {
                self.snippet_goto(id, cur + 1);
            } else {
                // 最後の欄の次は $0 へ移って終わる
                let s = self.views[&id].snippet.as_ref().expect("上で確かめた");
                let p = self.bufs[&s.buf].buf.anchor(s.set, s.last);
                self.snippet_end(id);
                self.set_point(id, p);
            }
        } else if cur > 0 {
            self.snippet_goto(id, cur - 1);
        }
        Ok(())
    }

    /// コマンドの前に: 既定の文字を選んでいる欄の始まりで文字を打つ（C-d を押す）と、既定の文字を消す。
    /// C-d なら、それで済んだので true を返す（コマンドは動かさない）
    pub(super) fn snippet_before(&mut self, id: u32, cmd: Cmd) -> bool {
        if !matches!(cmd, Cmd::SelfInsert | Cmd::DeleteChar) {
            return false;
        }
        let Some(r) = self.snippet_field(id) else { return false };
        let s = self.views[&id].snippet.as_ref().expect("上で確かめた");
        let untouched = self.bufs[&s.buf].buf.version() == s.entered;
        if untouched && !r.is_empty() && self.point(id) == r.start {
            self.cur_mut(id).buf.edit(r, "");
            return cmd == Cmd::DeleteChar;
        }
        false
    }

    /// コマンドの後で: ポイントがスニペットの外へ出たら、またはバッファを替えたら終わる
    pub(super) fn snippet_after(&mut self, id: u32) {
        let Some(v) = self.views.get(&id) else { return };
        let Some(s) = &v.snippet else { return };
        if s.buf != v.buf {
            self.snippet_end(id);
            return;
        }
        let buf = &self.bufs[&s.buf].buf;
        let (a, b) = (buf.anchor(s.set, s.whole.0), buf.anchor(s.set, s.whole.1));
        let p = self.point(id);
        if p < a || p > b {
            self.snippet_end(id);
        }
    }

    /// 欄を移っている間の TAB と S-TAB（処理したら true）
    pub(super) fn snippet_key(&mut self, id: u32, key: Key, ctrl: bool, alt: bool) -> bool {
        if self.views[&id].snippet.is_none() || ctrl || alt {
            return false;
        }
        match key {
            Key::Tab => self.run_with(id, Cmd::SnippetNextField, None),
            Key::BackTab => self.run_with(id, Cmd::SnippetPrevField, None),
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
#[allow(clippy::single_range_in_vec_init)]
mod tests {
    use super::*;

    #[test]
    fn スニペットを読む() {
        let p = parse("foo(${1:a}, ${2:b})$0");
        assert_eq!(p.text, "foo(a, b)");
        assert_eq!(p.fields, [4..5, 7..8]);
        assert_eq!(p.last, Some(9));
        // 空の欄、番号の順、逃がし、選択肢、変数
        let p = parse("${2:x} \\$1 $1 ${3|one,two|} $TM_FILENAME ${VAR:def} \\} $");
        assert_eq!(p.text, "x $1  one  def } $");
        assert_eq!(p.fields, [5..5, 0..1, 6..9]);
        assert_eq!(p.last, None);
        // 入れ子の既定の文字。同じ番号は最初だけ
        let p = parse("${1:outer ${2:inner}} $1");
        assert_eq!(p.text, "outer inner ");
        assert_eq!(p.fields, [0..11, 6..11]);
        // 日本語
        let p = parse("日本(${1:語})");
        assert_eq!(p.text, "日本(語)");
        assert_eq!(p.fields, [7..10]);
        // 閉じていない
        assert_eq!(parse("${1:abc").text, "abc");
        assert_eq!(parse("${").text, "${");
    }
}
