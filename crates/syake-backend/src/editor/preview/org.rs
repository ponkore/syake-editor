//! Org のプレビュー（M-x org-preview。docs/concept-r4.md §5-9、§5-24）。Org を、Markdown のプレビューと同じ描き方
//! （pulldown-cmark のイベント）に直す。
//!
//! 読むもの:
//! - `#+TITLE:` と著者、日付、見出し（TODO、優先度、タグ）、予定の行。`COMMENT` の見出しと `:noexport:` のタグの付いた
//!   まとまりは出さない（書き出しと同じ）
//! - 段落、リスト（入れ子、チェックボックス、説明）、表（横線の上が見出し）、ブロック（`src` は文法の色と mermaid の図、
//!   `example`、`quote`、`verse` など）、`: 等幅の行`、横線、数式の環境、脚注、画像
//! - 段落の中: 強調、リンク、`\\` の改行、数式、`\alpha` などの記号、日付
//!
//! 引き出し（`:PROPERTIES:` など）、`#+` の行、コメントは出さない。`#+INCLUDE:` は読み込まず、その旨を書く。

use std::ops::Range;

use pulldown_cmark::{Alignment, CowStr, Event, Tag};

use super::super::links::org_url;
use super::latex::math_text;
use super::local_image_name;
use super::sink::{Ev, Sink, heading, image, link};
use crate::org::{Words, is_date, is_space, url_len};
use crate::orgdoc::{Headline, outline};

/// 強調やリンクを探す長さの上限（バイト）
const MAX_SPAN: usize = 4096;

/// Org の文書を、描き方のイベントにする
pub(in crate::editor) fn events(text: &str) -> Vec<Ev> {
    let words = Words::of(text.lines());
    let heads = outline(text, &words);
    let mut at = 0;
    let mut lines = Vec::new();
    for raw in text.split_inclusive('\n') {
        lines.push(Line { s: raw.trim_end_matches(['\n', '\r']), at });
        at += raw.len();
    }
    let mut p = Org { lines, notes: Vec::new(), out: Sink::default() };
    let title = p.title();
    let first = heads.first().map_or(p.lines.len(), |h| h.line);
    p.blocks(0, first);
    let mut skip = 0;
    for (k, h) in heads.iter().enumerate() {
        if h.line < skip {
            continue;
        }
        let comment = h.title == "COMMENT" || h.title.starts_with("COMMENT ");
        if comment || h.tags.iter().any(|t| t == "noexport") {
            skip = h.last + 1;
            continue;
        }
        p.headline(h, usize::from(title));
        p.blocks(h.line + 1, heads.get(k + 1).map_or(p.lines.len(), |n| n.line));
    }
    p.footnotes(at);
    p.out.evs
}

#[derive(Clone, Copy)]
struct Line<'a> {
    s: &'a str,
    at: usize,
}

struct Org<'a> {
    lines: Vec<Line<'a>>,
    /// 文の中に書いた脚注（名前、中身）
    notes: Vec<(String, String)>,
    out: Sink,
}

/// `#+名前: 値` の行（名前は小文字に）
fn keyword(s: &str) -> Option<(String, &str)> {
    let (k, v) = s.trim().strip_prefix("#+")?.split_once(':')?;
    let k = k.split('[').next().unwrap_or(k);
    (!k.is_empty() && !k.contains(char::is_whitespace)).then(|| (k.to_ascii_lowercase(), v.trim()))
}

/// `#+begin_名前 引数` の行
fn begin(s: &str) -> Option<(String, &str)> {
    let t = s.trim();
    if !t.get(..8)?.eq_ignore_ascii_case("#+begin_") {
        return None;
    }
    let (name, args) = t[8..].split_once(char::is_whitespace).unwrap_or((&t[8..], ""));
    (!name.is_empty()).then(|| (name.to_ascii_lowercase(), args.trim()))
}

fn indent(s: &str) -> usize {
    s.len() - s.trim_start().len()
}

/// `: 等幅の行` の中身
fn fixed(s: &str) -> Option<&str> {
    let t = s.trim_start().strip_prefix(':')?;
    if t.is_empty() { Some("") } else { t.strip_prefix(' ') }
}

fn is_rule(s: &str) -> bool {
    let t = s.trim();
    t.len() >= 5 && t.bytes().all(|b| b == b'-')
}

fn is_comment(s: &str) -> bool {
    let t = s.trim_start();
    t == "#" || t.starts_with("# ")
}

/// 引き出しの始まり（`:PROPERTIES:`、`:LOGBOOK:` など）
fn is_drawer(s: &str) -> bool {
    let t = s.trim();
    t.strip_prefix(':')
        .and_then(|t| t.strip_suffix(':'))
        .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '-'))
}

/// 数式の環境の始まり（`\begin{equation}`）
fn environment(s: &str) -> Option<&str> {
    s.trim_start().strip_prefix("\\begin{")?.split_once('}').map(|x| x.0)
}

/// リストの項目（番号付きか、中身の始まり）
fn marker(s: &str) -> Option<(bool, usize)> {
    let t = s.trim_start();
    let ind = s.len() - t.len();
    let digits = t.bytes().take_while(u8::is_ascii_digit).count();
    let n = if t.starts_with(['-', '+']) || (ind > 0 && t.starts_with('*')) {
        1
    } else if digits > 0 && t[digits..].starts_with(['.', ')']) {
        digits + 1
    } else {
        return None;
    };
    let rest = &t[n..];
    (rest.is_empty() || rest.starts_with([' ', '\t'])).then(|| (digits > 0, s.len() - rest.trim_start().len()))
}

/// 説明のリストの項目（語、説明）
fn term(s: &str) -> Option<(&str, &str)> {
    s.split_once(" :: ").or_else(|| s.strip_suffix(" ::").map(|t| (t, ""))).map(|(a, b)| (a.trim(), b.trim()))
}

/// 脚注の中身（`[fn:1] …`）の行
fn note_def(s: &str) -> Option<(&str, usize)> {
    let rest = s.strip_prefix("[fn:")?;
    let n = rest.find(']').filter(|n| *n > 0 && !rest[..*n].contains(':'))?;
    Some((&rest[..n], n + 5))
}

impl Org<'_> {
    fn r(&self, i: usize) -> Range<usize> {
        let l = self.lines[i.min(self.lines.len().saturating_sub(1))];
        l.at..l.at + l.s.len()
    }

    fn blank(&self, i: usize) -> bool {
        self.lines[i].s.trim().is_empty()
    }

    /// 文書の題と、著者と日付。題があったか
    fn title(&mut self) -> bool {
        let find = |key: &str| {
            let hit = |i: &usize| keyword(self.lines[*i].s).is_some_and(|(k, v)| k == key && !v.is_empty());
            (0..self.lines.len()).filter(hit).collect::<Vec<_>>()
        };
        let titles = find("title");
        let meta: Vec<usize> = ["subtitle", "author", "date"].iter().flat_map(|k| find(k)).collect();
        let value = |p: &Self, i: usize| keyword(p.lines[i].s).map_or("", |k| k.1).to_string();
        if let Some(&i) = titles.first() {
            let (r, all) = (self.r(i), titles.iter().map(|i| value(self, *i)).collect::<Vec<_>>());
            self.out.start(heading(1), r.clone());
            self.inline(&all.join(" "), r.clone());
            self.out.end(r);
        }
        if let Some(&i) = meta.first() {
            let r = self.r(i);
            self.out.start(Tag::Paragraph, r.clone());
            self.out.start(Tag::Emphasis, r.clone());
            for (k, i) in meta.iter().enumerate() {
                if k > 0 {
                    self.out.ev(Event::HardBreak, r.clone());
                }
                let v = value(self, *i);
                self.inline(&v, r.clone());
            }
            self.out.end(r.clone());
            self.out.end(r);
        }
        !titles.is_empty()
    }

    fn headline(&mut self, h: &Headline, deeper: usize) {
        let r = self.r(h.line);
        self.out.start(heading(h.level + deeper), r.clone());
        if let Some(w) = &h.todo {
            if h.done {
                self.out.note(format!("{w} "), r.clone());
            } else {
                self.out.ev(Event::Code(CowStr::from(w.clone())), r.clone());
                self.out.text(" ", r.clone());
            }
        }
        if let Some(p) = h.priority {
            self.out.note(format!("[#{p}] "), r.clone());
        }
        self.inline(&h.title, r.clone());
        if !h.tags.is_empty() {
            self.out.note(format!("  :{}:", h.tags.join(":")), r.clone());
        }
        self.out.end(r);
    }

    /// 行 `lo` から `hi` の手前まで（見出しは含まない）
    fn blocks(&mut self, lo: usize, hi: usize) {
        let mut i = lo;
        while i < hi {
            let s = self.lines[i].s;
            let t = s.trim();
            if t.is_empty() || is_comment(s) {
                i += 1;
            } else if let Some((name, args)) = begin(s)
                && let Some(end) = self.block_end(i, hi, &name)
            {
                self.block(&name, args, i, end);
                i = end + 1;
            } else if let Some((k, v)) = keyword(s) {
                let r = self.r(i);
                match k.as_str() {
                    "caption" if !v.is_empty() => {
                        self.out.start(Tag::Paragraph, r.clone());
                        self.out.start(Tag::Emphasis, r.clone());
                        self.inline(v, r.clone());
                        self.out.end(r.clone());
                        self.out.end(r);
                    }
                    "include" => {
                        self.out.start(Tag::Paragraph, r.clone());
                        self.out.note(format!("[include: {v}]"), r.clone());
                        self.out.end(r);
                    }
                    _ => {}
                }
                i += 1;
            } else if is_drawer(s)
                && let Some(end) = (i + 1..hi).find(|j| self.lines[*j].s.trim().eq_ignore_ascii_case(":end:"))
            {
                i = end + 1;
            } else if ["SCHEDULED:", "DEADLINE:", "CLOSED:"].iter().any(|k| t.starts_with(k)) {
                let r = self.r(i);
                self.out.start(Tag::Paragraph, r.clone());
                self.out.note(t, r.clone());
                self.out.end(r);
                i += 1;
            } else if is_rule(s) {
                let r = self.r(i);
                self.out.ev(Event::Rule, r);
                i += 1;
            } else if fixed(s).is_some() {
                let j = (i..hi).find(|j| fixed(self.lines[*j].s).is_none()).unwrap_or(hi);
                let body: Vec<(&str, usize)> =
                    self.lines[i..j].iter().map(|l| (fixed(l.s).expect("見た"), l.at)).collect();
                let r = self.r(i).start..self.r(j - 1).end;
                self.out.code("", body, r);
                i = j;
            } else if t.starts_with('|') {
                let j = (i..hi).find(|j| !self.lines[*j].s.trim_start().starts_with('|')).unwrap_or(hi);
                self.table(i, j);
                i = j;
            } else if let Some(env) = environment(s)
                && let Some(end) = (i..hi).find(|j| self.lines[*j].s.contains(&format!("\\end{{{env}}}")))
            {
                let src: Vec<&str> = self.lines[i..=end].iter().map(|l| l.s).collect();
                let src = src.join("\n");
                let body = src.trim_start().trim_start_matches(&format!("\\begin{{{env}}}"));
                let body = body.split(&format!("\\end{{{env}}}")).next().unwrap_or(body);
                let r = self.r(i).start..self.r(end).end;
                self.out.start(Tag::Paragraph, r.clone());
                self.display_math(body, r.clone());
                self.out.end(r);
                i = end + 1;
            } else if marker(s).is_some() {
                i = self.list(i, hi);
            } else if let Some((name, n)) = note_def(s) {
                let mut j = i + 1;
                while j < hi && !self.blank(j) && note_def(self.lines[j].s).is_none() {
                    j += 1;
                }
                let r = self.r(i).start..self.r(j - 1).end;
                self.out.start(Tag::FootnoteDefinition(CowStr::from(name.to_string())), r.clone());
                self.lines[i] = Line { s: &s[n..], at: self.lines[i].at + n };
                self.paragraph(i, j, r.clone());
                self.out.end(r);
                i = j;
            } else {
                let mut j = i + 1;
                while j < hi && !self.starts_block(j) {
                    j += 1;
                }
                let r = self.r(i).start..self.r(j - 1).end;
                self.out.start(Tag::Paragraph, r.clone());
                self.paragraph(i, j, r.clone());
                self.out.end(r);
                i = j;
            }
        }
    }

    /// 段落を終わらせる行
    fn starts_block(&self, i: usize) -> bool {
        let s = self.lines[i].s;
        s.trim().is_empty()
            || is_comment(s)
            || begin(s).is_some()
            || keyword(s).is_some()
            || is_rule(s)
            || fixed(s).is_some()
            || s.trim_start().starts_with('|')
            || marker(s).is_some()
            || environment(s).is_some()
            || note_def(s).is_some()
    }

    /// 段落の文字（行は SoftBreak でつなぐ）
    fn paragraph(&mut self, i: usize, j: usize, r: Range<usize>) {
        let text: Vec<&str> = self.lines[i..j].iter().map(|l| l.s.trim()).collect();
        self.inline(&text.join("\n"), r);
    }

    fn block_end(&self, i: usize, hi: usize, name: &str) -> Option<usize> {
        let end = format!("#+end_{name}");
        (i + 1..hi).find(|j| self.lines[*j].s.trim().eq_ignore_ascii_case(&end))
    }

    fn block(&mut self, name: &str, args: &str, i: usize, end: usize) {
        let r = self.r(i).start..self.r(end).end;
        match name {
            "comment" | "export" => {}
            "src" | "example" => {
                let lang = if name == "src" { args.split_whitespace().next().unwrap_or("") } else { "" };
                let body = &self.lines[i + 1..end];
                // 共に字下げしている分と、行の頭の `,`（`,*` と `,#+`）を除く
                let ind = body.iter().filter(|l| !l.s.trim().is_empty()).map(|l| indent(l.s)).min().unwrap_or(0);
                let body: Vec<(&str, usize)> = body
                    .iter()
                    .map(|l| {
                        let s = l.s.get(ind..).unwrap_or("");
                        let bare = s.strip_prefix(',').filter(|t| t.starts_with(['*', ',']) || t.starts_with("#+"));
                        (bare.unwrap_or(s), l.at)
                    })
                    .collect();
                self.out.code(lang, body, r);
            }
            "verse" => {
                self.out.start(Tag::BlockQuote(None), r.clone());
                self.out.start(Tag::Paragraph, r.clone());
                for j in i + 1..end {
                    let (s, lr) = (self.lines[j].s, self.r(j));
                    if j > i + 1 {
                        self.out.ev(Event::HardBreak, lr.clone());
                    }
                    self.inline(s.trim_end(), lr);
                }
                self.out.end(r.clone());
                self.out.end(r);
            }
            "quote" => {
                self.out.start(Tag::BlockQuote(None), r.clone());
                self.blocks(i + 1, end);
                self.out.end(r);
            }
            _ => self.blocks(i + 1, end),
        }
    }

    /// 項目の終わり（次の行）。字下げが項目より深い行と、その間の空の行（2 つ続けば終わり）
    fn item_end(&self, i: usize, hi: usize) -> usize {
        let ind = indent(self.lines[i].s);
        let mut j = i + 1;
        let mut last = j;
        while j < hi {
            if self.blank(j) {
                if j + 1 < hi && self.blank(j + 1) {
                    break;
                }
            } else if indent(self.lines[j].s) <= ind {
                break;
            } else {
                last = j + 1;
            }
            j += 1;
        }
        last
    }

    /// 行 `i` からのリスト。その次の行を返す
    fn list(&mut self, mut i: usize, hi: usize) -> usize {
        let ind = indent(self.lines[i].s);
        let (ordered, _) = marker(self.lines[i].s).expect("見た");
        let r0 = self.r(i);
        self.out.start(Tag::List(ordered.then_some(1)), r0);
        let mut last = i;
        while i < hi {
            let s = self.lines[i].s;
            let Some((_, n)) = marker(s).filter(|m| indent(s) == ind && m.0 == ordered) else { break };
            let end = self.item_end(i, hi);
            let r = self.r(i).start..self.r(end - 1).end;
            self.out.start(Tag::Item, r.clone());
            let mut body = &s[n..];
            for (mark, done) in [("[ ]", false), ("[-]", false), ("[X]", true), ("[x]", true)] {
                if let Some(t) = body.strip_prefix(mark).filter(|t| t.is_empty() || t.starts_with(' ')) {
                    self.out.ev(Event::TaskListMarker(done), r.clone());
                    body = t.trim_start();
                    break;
                }
            }
            if let Some((t, d)) = term(body).filter(|_| !ordered) {
                self.out.start(Tag::Strong, r.clone());
                self.inline(t, r.clone());
                self.out.end(r.clone());
                self.out.text(if d.is_empty() { "" } else { " — " }, r.clone());
                body = d;
            }
            // 始めの段落は、そのまま項目の中に
            let mut j = i + 1;
            while j < end && !self.starts_block(j) {
                j += 1;
            }
            let mut text = vec![body];
            text.extend(self.lines[i + 1..j].iter().map(|l| l.s.trim()));
            self.inline(text.join("\n").trim_start(), r.clone());
            self.blocks(j, end);
            self.out.end(r.clone());
            last = end;
            // 空の行 1 つまでは、同じリスト
            i = if end < hi && self.blank(end) { end + 1 } else { end };
        }
        let r = self.r(last - 1);
        self.out.end(r);
        last
    }

    fn table(&mut self, i: usize, j: usize) {
        let r = self.r(i).start..self.r(j - 1).end;
        let mut rows: Vec<(usize, Vec<&str>)> = Vec::new();
        // 始めのまとまりの後に横線があれば、そこまでが見出し
        let mut head = 0;
        let mut aligns: Vec<Alignment> = Vec::new();
        for (k, line) in self.lines.iter().enumerate().take(j).skip(i) {
            let t = line.s.trim();
            let body = &t[1..];
            if body.starts_with('-') {
                if head == 0 {
                    head = rows.len();
                }
                continue;
            }
            let cells: Vec<&str> = body.strip_suffix('|').unwrap_or(body).split('|').map(str::trim).collect();
            // 列のそろえだけの行（`<l>`、`<r10>`）
            let cookie = |c: &str| {
                let c = c.strip_prefix('<')?.strip_suffix('>')?;
                let c = c.trim_end_matches(|x: char| x.is_ascii_digit());
                Some(match c {
                    "l" | "" => Alignment::Left,
                    "r" => Alignment::Right,
                    "c" => Alignment::Center,
                    _ => return None,
                })
            };
            if cells.iter().any(|c| !c.is_empty()) && cells.iter().all(|c| c.is_empty() || cookie(c).is_some()) {
                aligns = cells.iter().map(|c| cookie(c).unwrap_or(Alignment::None)).collect();
                continue;
            }
            rows.push((k, cells));
        }
        let n = rows.iter().map(|r| r.1.len()).max().unwrap_or(0);
        if n == 0 {
            return;
        }
        if head >= rows.len() {
            head = 0;
        }
        // そろえを書いていない列は、数の列なら右に（org の表と同じ）
        aligns.resize(n, Alignment::None);
        for (c, a) in aligns.iter_mut().enumerate().filter(|(_, a)| **a == Alignment::None) {
            let body: Vec<&str> =
                rows[head..].iter().filter_map(|r| r.1.get(c).copied()).filter(|s| !s.is_empty()).collect();
            if !body.is_empty() && body.iter().filter(|s| crate::orgdoc::is_number(s)).count() * 2 >= body.len() {
                *a = Alignment::Right;
            }
        }
        self.out.start(Tag::Table(aligns), r.clone());
        for (k, (line, cells)) in rows.iter().enumerate() {
            let rr = self.r(*line);
            // 描くほうは、見出しの行を 1 つだけ扱う。2 行目からは、ふつうの行の太字にする
            self.out.start(if k == 0 && head > 0 { Tag::TableHead } else { Tag::TableRow }, rr.clone());
            for c in 0..n {
                self.out.start(Tag::TableCell, rr.clone());
                let d = self.out.depth();
                if k > 0 && k < head {
                    self.out.start(Tag::Strong, rr.clone());
                }
                self.inline(cells.get(c).copied().unwrap_or(""), rr.clone());
                self.out.end_to(d, rr.clone());
                self.out.end(rr.clone());
            }
            self.out.end(rr);
        }
        self.out.end(r);
    }

    fn footnotes(&mut self, end: usize) {
        for (name, text) in std::mem::take(&mut self.notes) {
            self.out.start(Tag::FootnoteDefinition(CowStr::from(name)), end..end);
            self.inline(&text, end..end);
            self.out.end(end..end);
        }
    }

    fn display_math(&mut self, src: &str, r: Range<usize>) {
        for (k, l) in math_text(src).split('\n').enumerate() {
            if k > 0 {
                self.out.ev(Event::HardBreak, r.clone());
            }
            self.out.ev(Event::DisplayMath(CowStr::from(l.to_string())), r.clone());
        }
    }

    /// 段落の中（改行は SoftBreak）
    fn inline(&mut self, s: &str, r: Range<usize>) {
        let mut buf = String::new();
        let mut i = 0;
        // 印ごとの、閉じる印が無いと分かった所（そこより後では探さない）
        let mut none = [false; 128];
        while i < s.len() {
            let rest = &s[i..];
            let c = rest.chars().next().expect("ある");
            let prev = s[..i].chars().next_back();
            let near = &rest[..rest.floor_char_boundary(MAX_SPAN)];
            if c == '\n' {
                self.flush(&mut buf, &r);
                self.out.ev(Event::SoftBreak, r.clone());
                i += 1;
                continue;
            }
            // 強調
            if "*/_+=~".contains(c) && prev.is_none_or(|p| is_space(p) || "-('\"{".contains(p)) && !none[c as usize] {
                match close_of(near, c) {
                    Some(n) => {
                        self.flush(&mut buf, &r);
                        let body = &rest[1..n];
                        let tag = match c {
                            '*' => Tag::Strong,
                            '+' => Tag::Strikethrough,
                            _ => Tag::Emphasis,
                        };
                        if matches!(c, '=' | '~') {
                            self.out.ev(Event::Code(CowStr::from(body.replace('\n', " "))), r.clone());
                        } else {
                            self.out.start(tag, r.clone());
                            self.inline(body, r.clone());
                            self.out.end(r.clone());
                        }
                        i += n + 1;
                        continue;
                    }
                    None => none[c as usize] = near.len() == rest.len() && !rest[1..].contains(c),
                }
            }
            if let Some(n) = self.object(near, prev, &mut buf, &r) {
                i += n;
                continue;
            }
            if c != '\u{200b}' {
                buf.push(c);
            }
            i += c.len_utf8();
        }
        self.flush(&mut buf, &r);
    }

    fn flush(&mut self, buf: &mut String, r: &Range<usize>) {
        if !buf.is_empty() {
            self.out.text(std::mem::take(buf), r.clone());
        }
    }

    /// 強調のほかの、文の中の記法。読めたら、進めるバイト数
    fn object(&mut self, s: &str, prev: Option<char>, buf: &mut String, r: &Range<usize>) -> Option<usize> {
        let c = s.chars().next()?;
        match c {
            '[' if s.starts_with("[[") => {
                let n = s.find("]]").filter(|n| *n > 2)?;
                let (dest, desc) = s[2..n].split_once("][").map_or((&s[2..n], None), |(a, b)| (a, Some(b)));
                self.flush(buf, r);
                self.link(dest.trim(), desc, r);
                Some(n + 2)
            }
            '[' if s.starts_with("[fn:") => {
                // 中身に角括弧があってもよい（`[fn:: 見る [[x]] ]`）
                let mut depth = 0;
                let n = s.char_indices().find_map(|(i, c)| {
                    depth += match c {
                        '[' => 1,
                        ']' => -1,
                        _ => 0,
                    };
                    (depth == 0).then_some(i)
                })?;
                let (name, text) = s[4..n].split_once(':').map_or((&s[4..n], None), |(a, b)| (a, Some(b)));
                let name = if name.is_empty() { format!("*{}", self.notes.len() + 1) } else { name.to_string() };
                self.flush(buf, r);
                self.out.ev(Event::FootnoteReference(CowStr::from(name.clone())), r.clone());
                if let Some(t) = text {
                    self.notes.push((name, t.trim().to_string()));
                }
                Some(n + 1)
            }
            '[' | '<' => {
                if s.starts_with("<<") {
                    // 場所の名前（`<<名前>>`、`<<<名前>>>`）。出さない
                    let n = s.find(">>").filter(|n| !s[..*n].contains('\n'))?;
                    return Some(n + 2 + usize::from(s[n + 2..].starts_with('>')));
                }
                let close = if c == '[' { ']' } else { '>' };
                let n = s.find(close)?;
                let body = &s[1..n];
                if is_date(body) {
                    self.flush(buf, r);
                    self.out.note(&s[..=n], r.clone());
                    return Some(n + 1);
                }
                if c == '<' && !body.is_empty() && url_len(body) == body.len() {
                    self.flush(buf, r);
                    self.link(body, None, r);
                    return Some(n + 1);
                }
                None
            }
            'h' | 'm' if prev.is_none_or(|p| !p.is_ascii_alphanumeric()) => {
                let n = url_len(s);
                (n > 0).then(|| {
                    self.flush(buf, r);
                    self.link(&s[..n], None, r);
                    n
                })
            }
            '@' if s.starts_with("@@") => {
                // 書き出す形ごとの中身（`@@html:<b>@@`）。出さない
                let n = s[2..].find("@@").filter(|n| s[2..2 + n].contains(':'))?;
                Some(n + 4)
            }
            '-' if s.starts_with("---") => self.put(buf, "—", 3),
            '-' if s.starts_with("--") && !s.starts_with("--<") && !s.starts_with("--[") => self.put(buf, "–", 2),
            '.' if s.starts_with("...") => self.put(buf, "…", 3),
            '^' | '_' if s[1..].starts_with('{') && prev.is_some_and(|p| !is_space(p)) => {
                let n = s.find('}').filter(|n| !s[..*n].contains('\n'))?;
                buf.push_str(&math_text(&s[..=n]));
                Some(n + 1)
            }
            '\\' | '$' => self.math(s, prev, buf, r),
            _ => None,
        }
    }

    fn put(&mut self, buf: &mut String, to: &str, n: usize) -> Option<usize> {
        buf.push_str(to);
        Some(n)
    }

    fn math(&mut self, s: &str, prev: Option<char>, buf: &mut String, r: &Range<usize>) -> Option<usize> {
        // 行の終わりの `\\`
        if let Some(t) = s.strip_prefix("\\\\")
            && t.lines().next().unwrap_or("").trim().is_empty()
        {
            let n = buf.trim_end().len();
            buf.truncate(n);
            self.flush(buf, r);
            self.out.ev(Event::HardBreak, r.clone());
            return Some(2 + t.find('\n').map_or(t.len(), |i| i + 1));
        }
        if let Some(n) = crate::org::math_len(s, prev) {
            self.flush(buf, r);
            let wide = s.starts_with("$$") || s.starts_with("\\[");
            let k = if s.starts_with('$') && !wide { 1 } else { 2 };
            let body = &s[k..n - k];
            if wide {
                self.display_math(body, r.clone());
            } else {
                self.out.ev(Event::InlineMath(CowStr::from(math_text(body).replace('\n', " "))), r.clone());
            }
            return Some(n);
        }
        // 記号（`\alpha`、`\to{}`）
        let word = s.strip_prefix('\\')?;
        let n = word.find(|c: char| !c.is_ascii_alphabetic()).unwrap_or(word.len());
        let sign = math_text(&s[..=n]);
        if n == 0 || sign.is_empty() || sign.contains('\\') {
            return None;
        }
        buf.push_str(&sign);
        Some(1 + n + if word[n..].starts_with("{}") { 2 } else { 0 })
    }

    fn link(&mut self, dest: &str, desc: Option<&str>, r: &Range<usize>) {
        let url = org_url(dest);
        if let Some(name) = local_image_name(&url).filter(|_| desc.is_none()) {
            self.out.start(image(url), r.clone());
            self.out.text(name, r.clone());
        } else {
            self.out.start(link(url), r.clone());
            match desc {
                Some(d) => self.inline(d, r.clone()),
                None => self.out.text(dest.trim_start_matches("file:"), r.clone()),
            }
        }
        self.out.end(r.clone());
    }
}

/// `s` の頭の印 `mark` を閉じる印の位置（改行は 1 つまでまたぐ）
fn close_of(s: &str, mark: char) -> Option<usize> {
    let second = s[1..].chars().next().filter(|c| !is_space(*c))?;
    let from = 1 + second.len_utf8();
    let n = s[from..].match_indices(mark).map(|(i, _)| from + i).find(|i| {
        let after = s[i + 1..].chars().next();
        !s[..*i].ends_with(is_space) && after.is_none_or(|c| is_space(c) || "-.,;:!?'\")}\\[".contains(c))
    })?;
    (s[..n].matches('\n').count() <= 1).then_some(n)
}
