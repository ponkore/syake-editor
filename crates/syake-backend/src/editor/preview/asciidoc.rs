//! AsciiDoc のプレビュー（M-x asciidoc-preview。docs/concept-r4.md §5-9）。AsciiDoc を、Markdown のプレビューと
//! 同じ描き方（pulldown-cmark のイベント）に直す。描くのは Markdown と同じもの（[`super::Writer`]）。
//!
//! 読むもの（Asciidoctor のよく使う所）:
//! - 文書の見出し（`= 題`）と、その下の著者と版の行、属性（`:名前: 値`、`{名前}`）、見出し（`==` 〜 `======`）
//! - 段落、字下げした段落（そのまま）、注意書き（`NOTE:` と `[NOTE]`）、ブロックの題（`.題`）、横線（`'''`）、改ページ
//! - 区切りのブロック: `----`（コード。`[source,rust]` は文法の色、`[mermaid]` は図）、`....`、`____`（引用。
//!   `[verse]` は行のまま）、`====`（例。注意書きにもなる）、`****`（囲み）、`--`、`++++`（`[stem]` は数式）、`////`（読まない）
//! - リスト（`*`、`-`、`.`、`1.`、入れ子、`[x]`、`+` で続けるブロック）、説明のリスト（`語:: 説明`）、表（`|===`、`,===`、`:===`。
//!   `cols`、`%header`、見出しの行の決まり）、画像（`image::`、`image:`）
//! - 段落の中: `*太字*`、`_強調_`、`` `等幅` ``（2 つ重ねれば語の途中でも）、`#目立たせる#`、`^上付き^`、`~下付き~`、`+そのまま+`、
//!   リンク（URL、`link:`、`mailto:`、`<<id,文字>>`、`xref:`）、脚注（`footnote:[…]`）、`kbd:`、`btn:`、`menu:`、`stem:[…]`、
//!   行末の ` +`（改行）、`...` などの置き換え
//!
//! - `include::`（手元のファイル）と `ifdef::` などの条件（[`super::adocpre`]）、目次（`:toc:`、`toc::[]`）、表のセルの結合
//!   （`2+|`、`.3+|`）

use std::collections::HashMap;
use std::ops::Range;
use std::path::Path;
use std::sync::LazyLock;

use pulldown_cmark::{Alignment, BlockQuoteKind, CowStr, Event, Tag};
use syake_i18n::tr;

use super::super::links::{asciidoc_slug, xref_dest};
use super::Span;
use super::adocpre::expand;
use super::latex::math_text;
use super::sink::{Ev, Sink, contents, heading, heading_id, image, link};

/// AsciiDoc の文書を、描き方のイベントにする。`base` は `include::` の相対パスの基準
pub(in crate::editor) fn events(text: &str, base: Option<&Path>) -> Vec<Ev> {
    let src = expand(text, base);
    let lines = src.iter().map(|(s, at)| Line { s, at: *at }).collect();
    let mut p =
        Adoc { lines, attrs: HashMap::new(), notes: Vec::new(), out: Sink::default(), toc: false, ids: HashMap::new() };
    p.ids = p.heading_ids();
    let start = p.header();
    // :toc: の目次は、文書の見出しのすぐ下に出す（macro なら toc::[] の所、preamble なら最初の見出しの前）
    p.toc = p.attrs.get("toc").is_some_and(|v| v != "macro");
    if p.toc && p.attrs.get("toc").is_some_and(|v| v != "preamble") {
        p.contents();
    }
    let n = p.lines.len();
    p.blocks(start, n, false);
    p.footnotes();
    p.out.evs
}

#[derive(Clone, Copy)]
struct Line<'a> {
    s: &'a str,
    at: usize,
}

/// ブロックの属性（`[source,rust]`、`[quote, 人, 出典]`、`[%header,cols="1,2"]`）
#[derive(Default, Clone, Debug)]
struct Attrs {
    /// 最初の位置の値の、`#id`、`.role`、`%opt` を除いたもの
    style: String,
    pos: Vec<String>,
    named: HashMap<String, String>,
    opts: Vec<String>,
}

impl Attrs {
    fn parse(inner: &str) -> Self {
        let mut a = Attrs::default();
        for (k, part) in split_attrs(inner).into_iter().enumerate() {
            let part = part.trim();
            if let Some((key, val)) = part.split_once('=').filter(|(k, _)| is_name(k.trim())) {
                let val = unquote(val.trim());
                if key.trim() == "options" || key.trim() == "opts" {
                    a.opts.extend(val.split(',').map(|s| s.trim().to_string()));
                }
                a.named.insert(key.trim().to_string(), val);
                continue;
            }
            if k == 0 {
                // 略記（style#id.role%opt）
                let cut = part.find(['#', '.', '%']).unwrap_or(part.len());
                a.style = part[..cut].to_string();
                let mut rest = &part[cut..];
                while let Some(c) = rest.chars().next() {
                    let end = rest[1..].find(['#', '.', '%']).map_or(rest.len(), |i| i + 1);
                    if c == '%' {
                        a.opts.push(rest[1..end].to_string());
                    }
                    rest = &rest[end..];
                }
            }
            a.pos.push(unquote(part));
        }
        a
    }

    fn admonition(&self) -> Option<BlockQuoteKind> {
        admonition_kind(&self.style)
    }

    fn has_opt(&self, o: &str) -> bool {
        self.opts.iter().any(|x| x == o)
    }
}

/// `,` で分ける（引用符の中は分けない）
pub(super) fn split_attrs(s: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut q: Option<char> = None;
    for c in s.chars() {
        match (q, c) {
            (None, '"' | '\'') => {
                q = Some(c);
                out.last_mut().expect("ある").push(c);
            }
            (Some(x), _) if x == c => {
                q = None;
                out.last_mut().expect("ある").push(c);
            }
            (None, ',') => out.push(String::new()),
            _ => out.last_mut().expect("ある").push(c),
        }
    }
    out
}

pub(super) fn unquote(s: &str) -> String {
    let t = s.trim();
    for q in ['"', '\''] {
        if t.len() >= 2 && t.starts_with(q) && t.ends_with(q) {
            return t[1..t.len() - 1].to_string();
        }
    }
    t.to_string()
}

fn is_name(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '_')
}

fn admonition_kind(s: &str) -> Option<BlockQuoteKind> {
    Some(match s {
        "NOTE" => BlockQuoteKind::Note,
        "TIP" => BlockQuoteKind::Tip,
        "IMPORTANT" => BlockQuoteKind::Important,
        "WARNING" => BlockQuoteKind::Warning,
        "CAUTION" => BlockQuoteKind::Caution,
        _ => return None,
    })
}

/// 区切りのブロックの種類
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Delim {
    Listing,
    Literal,
    Quote,
    Sidebar,
    Example,
    Pass,
    Comment,
    Open,
    /// 表（区切りの文字）
    Table(char),
}

fn delim(s: &str) -> Option<Delim> {
    let t = s.trim_end();
    if t == "--" {
        return Some(Delim::Open);
    }
    if t.len() == 4 && t.ends_with("===") {
        let c = t.chars().next()?;
        if matches!(c, '|' | ',' | ':' | '!') {
            return Some(Delim::Table(c));
        }
    }
    let c = t.chars().next()?;
    if t.len() < 4 || !t.chars().all(|x| x == c) {
        return None;
    }
    Some(match c {
        '-' => Delim::Listing,
        '.' => Delim::Literal,
        '_' => Delim::Quote,
        '*' => Delim::Sidebar,
        '=' => Delim::Example,
        '+' => Delim::Pass,
        '/' => Delim::Comment,
        _ => return None,
    })
}

/// 見出し（`==` か `##` の数と、題）
pub(in crate::editor) fn heading_of(s: &str) -> Option<(usize, &str)> {
    let c = s.chars().next().filter(|c| *c == '=' || *c == '#')?;
    let n = s.chars().take_while(|x| *x == c).count();
    let rest = &s[n..];
    let mut t = rest.trim();
    // 後ろのアンカー（== 題 [[id]]）
    if t.ends_with("]]")
        && let Some(b) = t.rfind("[[")
    {
        t = t[..b].trim_end();
    }
    (n <= 6 && rest.starts_with([' ', '\t']) && !t.is_empty()).then_some((n, t))
}

/// リストの項目（印の種類、番号付きか、文字の始まり）
fn list_marker(s: &str) -> Option<(String, bool, usize)> {
    let t = s.trim_start();
    let ind = s.len() - t.len();
    for (c, ordered) in [('*', false), ('.', true)] {
        let n = t.chars().take_while(|x| *x == c).count();
        if (1..=5).contains(&n) && t[n..].starts_with([' ', '\t']) && !t[n..].trim().is_empty() {
            return Some((c.to_string().repeat(n), ordered, ind + n + 1));
        }
    }
    if (t.starts_with("- ") || t.starts_with("-\t")) && !t[2..].trim().is_empty() {
        return Some(("-".into(), false, ind + 2));
    }
    // 1. と、コードの説明（<1>）
    let d = t.chars().take_while(char::is_ascii_digit).count();
    if d > 0 && t[d..].starts_with(". ") {
        return Some((".".into(), true, ind + d + 2));
    }
    if t.starts_with('<')
        && let Some(e) = t.find("> ")
        && t[1..e].chars().all(|c| c.is_ascii_digit() || c == '.')
        && e > 1
    {
        return Some(("<>".into(), true, ind + e + 2));
    }
    None
}

/// 説明のリスト（語、説明）
fn dlist(s: &str) -> Option<(&str, &str)> {
    if s.starts_with([' ', '\t']) {
        return None;
    }
    for sep in ["::::", ":::", "::", ";;"] {
        let mut from = 0;
        while let Some(i) = s[from..].find(sep).map(|i| i + from) {
            let after = &s[i + sep.len()..];
            let term = s[..i].trim();
            if !term.is_empty()
                && !s[..i].ends_with(':')
                && (after.is_empty() || after.starts_with([' ', '\t']))
                && !term.contains("://")
            {
                return Some((term, after.trim()));
            }
            from = i + sep.len();
        }
    }
    None
}

/// 属性の行（`:名前: 値`、`:名前!:`）
pub(super) fn attr_entry(s: &str) -> Option<(String, Option<String>)> {
    let rest = s.strip_prefix(':')?;
    let e = rest.find(':')?;
    let name = &rest[..e];
    let val = rest[e + 1..].trim();
    if let Some(n) = name.strip_suffix('!').or_else(|| name.strip_prefix('!')) {
        return is_name(n).then(|| (n.to_string(), None));
    }
    is_name(name).then(|| (name.to_string(), Some(val.trim_end_matches(" \\").to_string())))
}

struct Adoc<'a> {
    lines: Vec<Line<'a>>,
    attrs: HashMap<String, String>,
    /// 脚注（id、中身）
    notes: Vec<(Option<String>, String)>,
    out: Sink,
    /// 目次を、まだ出していない
    toc: bool,
    /// 見出しの行の、見出しの ID
    ids: HashMap<usize, String>,
}

impl<'a> Adoc<'a> {
    fn r(&self, i: usize) -> Range<usize> {
        let l = self.lines[i.min(self.lines.len().saturating_sub(1))];
        l.at..l.at + l.s.len()
    }

    fn blank(&self, i: usize) -> bool {
        self.lines[i].s.trim().is_empty()
    }

    /// 文書の見出しと、その下の著者と版の行。本文の最初の行を返す
    fn header(&mut self) -> usize {
        let n = self.lines.len();
        let mut i = 0;
        while i < n && (self.blank(i) || is_comment_line(self.lines[i].s)) {
            i += 1;
        }
        // 見出しの前の属性
        while i < n && attr_entry(self.lines[i].s).is_some() {
            self.attr_line(i);
            i += 1;
        }
        let Some(title) = self.lines.get(i).and_then(|l| l.s.strip_prefix("= ")).map(str::trim) else { return 0 };
        let r = self.r(i);
        self.out.start(heading(1), r.clone());
        self.inline(title, r.clone());
        self.out.end(r);
        i += 1;
        let mut meta = Vec::new();
        while i < n && !self.blank(i) {
            if attr_entry(self.lines[i].s).is_some() {
                self.attr_line(i);
            } else if !is_comment_line(self.lines[i].s) {
                meta.push(i);
            }
            i += 1;
        }
        if let (Some(&f), Some(&l)) = (meta.first(), meta.last()) {
            let r = self.r(f).start..self.r(l).end;
            self.out.start(Tag::Paragraph, r.clone());
            self.out.start(Tag::Emphasis, r.clone());
            for (k, &m) in meta.iter().enumerate() {
                if k > 0 {
                    self.out.ev(Event::HardBreak, r.clone());
                }
                self.out.text(self.lines[m].s.trim(), r.clone());
            }
            self.out.end(r.clone());
            self.out.end(r);
        }
        i
    }

    fn attr_line(&mut self, i: usize) {
        if let Some((k, v)) = attr_entry(self.lines[i].s) {
            match v {
                Some(v) => self.attrs.insert(k, v),
                None => self.attrs.remove(&k),
            };
        }
    }

    /// `lo..hi` の行のブロック。`one` なら最初のブロックだけ（リストの `+` で続けるもの）。続きの行を返す
    fn blocks(&mut self, lo: usize, hi: usize, one: bool) -> usize {
        let mut i = lo;
        let mut attrs: Option<Attrs> = None;
        let mut title: Option<(String, usize)> = None;
        while i < hi {
            let s = self.lines[i].s;
            if s.trim().is_empty() {
                i += 1;
                continue;
            }
            if delim(s) == Some(Delim::Comment) {
                i = self.close_of(i, hi) + 1;
                continue;
            }
            if is_comment_line(s) {
                i += 1;
                continue;
            }
            if attr_entry(s).is_some() {
                self.attr_line(i);
                i += 1;
                continue;
            }
            // アンカー（[[id]]）
            if s.starts_with("[[") && s.trim_end().ends_with("]]") {
                i += 1;
                continue;
            }
            if s.starts_with('[') && s.trim_end().ends_with(']') && !s.contains("]]") {
                let t = s.trim_end();
                attrs = Some(Attrs::parse(&t[1..t.len() - 1]));
                i += 1;
                continue;
            }
            if s.starts_with('.') && s.len() > 1 && !s.starts_with("..") && !s[1..].starts_with([' ', '\t']) {
                title = Some((s[1..].trim().to_string(), i));
                i += 1;
                continue;
            }
            let a = attrs.take().unwrap_or_default();
            if let Some((t, at)) = title.take() {
                let r = self.r(at);
                self.out.start(Tag::Paragraph, r.clone());
                self.out.start(Tag::Strong, r.clone());
                self.inline(&t, r.clone());
                self.out.end(r.clone());
                self.out.end(r);
            }
            i = self.block(i, hi, &a);
            if one {
                return i;
            }
        }
        i
    }

    /// `i` の行から始まるブロックを 1 つ。続きの行を返す
    fn block(&mut self, i: usize, hi: usize, a: &Attrs) -> usize {
        let s = self.lines[i].s;
        let r = self.r(i);
        if let Some((level, t)) = heading_of(s) {
            if level > 1 && self.toc {
                self.contents();
            }
            let tag = match self.ids.get(&i) {
                Some(id) => heading_id(level, id.clone()),
                None => heading(level),
            };
            self.out.start(tag, r.clone());
            self.inline(t, r.clone());
            self.out.end(r);
            return i + 1;
        }
        if let Some(d) = delim(s) {
            let j = self.close_of(i, hi);
            self.delimited(d, i, j, a);
            return (j + 1).min(hi.max(j));
        }
        let t = s.trim_end();
        if matches!(t, "'''" | "---" | "***" | "- - -" | "* * *" | "<<<") {
            self.out.ev(Event::Rule, r);
            return i + 1;
        }
        if let Some(rest) = t.strip_prefix("image::") {
            self.image_block(rest, r);
            return i + 1;
        }
        if let Some(rest) = t.strip_prefix("include::") {
            let path = rest.split('[').next().unwrap_or(rest);
            self.out.start(Tag::Paragraph, r.clone());
            self.out.note(format!("[include: {path}]"), r.clone());
            self.out.end(r);
            return i + 1;
        }
        if t.starts_with("toc::[") {
            if self.attrs.contains_key("toc") {
                self.contents();
            }
            return i + 1;
        }
        if t.starts_with("video::") || t.starts_with("audio::") {
            return i + 1;
        }
        if list_marker(s).is_some() {
            let mut parents = Vec::new();
            return self.list(i, hi, &mut parents);
        }
        if dlist(s).is_some() {
            return self.dlist(i, hi);
        }
        // 字下げした段落（そのまま）
        if s.starts_with([' ', '\t']) && a.style.is_empty() {
            let j = self.para_end(i, hi);
            let ind = (i..j).map(|k| indent_of(self.lines[k].s)).min().unwrap_or(0);
            let lines: Vec<(&str, usize)> =
                (i..j).map(|k| (self.lines[k].s.get(ind..).unwrap_or(""), self.lines[k].at + ind)).collect();
            self.out.code("", lines, r.start..self.r(j - 1).end);
            return j;
        }
        let j = self.para_end(i, hi);
        self.paragraph(i, j, a);
        j
    }

    /// 本文の見出し（コードなどの中は除く）: 行、段、題
    fn heads(&self) -> Vec<(usize, usize, &'a str)> {
        let mut out = Vec::new();
        let mut i = 0;
        while i < self.lines.len() {
            let s = self.lines[i].s;
            let verbatim = [Delim::Listing, Delim::Literal, Delim::Pass, Delim::Comment];
            if delim(s).is_some_and(|d| verbatim.contains(&d)) {
                i = self.close_of(i, self.lines.len());
            } else if let Some((level, t)) = heading_of(s) {
                out.push((i, level, t));
            }
            i += 1;
        }
        out
    }

    /// 見出しの ID。書いてあるもの（前の行の `[[id]]`、`[#id]`、後ろの `[[id]]`）か、題から作るもの（同じ題の
    /// 2 つ目からは `_2` を付ける）
    fn heading_ids(&self) -> HashMap<usize, String> {
        fn own(s: &str) -> Option<&str> {
            let t = s.trim_end();
            let id = match t.strip_suffix("]]") {
                Some(t) => &t[t.rfind("[[")? + 2..],
                None => t.strip_prefix("[#")?.strip_suffix(']')?,
            };
            Some(id.split([',', '.', '%']).next().unwrap_or(id)).filter(|i| !i.is_empty())
        }
        let mut seen: HashMap<String, usize> = HashMap::new();
        let mut out = HashMap::new();
        for (i, _, t) in self.heads() {
            let before = i.checked_sub(1).map(|k| self.lines[k].s).filter(|s| s.starts_with('['));
            let id = own(self.lines[i].s).or_else(|| before.and_then(own)).map(str::to_string);
            let id = id.unwrap_or_else(|| asciidoc_slug(t));
            let n = seen.entry(id.clone()).and_modify(|n| *n += 1).or_insert(1);
            out.insert(i, if *n > 1 { format!("{id}_{n}") } else { id });
        }
        out
    }

    /// 目次（見出しの段は `:toclevels:`。既定は 2）
    fn contents(&mut self) {
        self.toc = false;
        let depth = self.attrs.get("toclevels").and_then(|n| n.trim().parse::<usize>().ok()).unwrap_or(2);
        let heads: Vec<_> = self.heads().into_iter().filter(|h| (2..=depth.saturating_add(1)).contains(&h.1)).collect();
        if heads.is_empty() {
            return;
        }
        // 元の位置は、いまの所（追従で目次へ飛ばないように）
        let at = self.out.evs.last().map_or(0, |e| e.1.end);
        let title = self.attrs.get("toc-title").cloned().unwrap_or_else(|| tr!("Table of Contents"));
        let mut lines = Vec::new();
        for (i, level, t) in heads {
            let saved = std::mem::take(&mut self.out);
            self.inline(t, at..at);
            let text = std::mem::replace(&mut self.out, saved).evs;
            lines.push((level, self.ids.get(&i).cloned().unwrap_or_default(), text));
        }
        self.out.evs.extend(contents(title, lines, at..at));
    }

    /// 段落の終わり（空の行、区切りの行の前）
    fn para_end(&self, i: usize, hi: usize) -> usize {
        let mut j = i + 1;
        while j < hi && !self.blank(j) && delim(self.lines[j].s).is_none() {
            j += 1;
        }
        j
    }

    /// 区切りのブロックの閉じる行（無ければ `hi`）
    fn close_of(&self, i: usize, hi: usize) -> usize {
        let open = self.lines[i].s.trim_end();
        (i + 1..hi).find(|&j| self.lines[j].s.trim_end() == open).unwrap_or(hi)
    }

    fn paragraph(&mut self, i: usize, j: usize, a: &Attrs) {
        let r = self.r(i).start..self.r(j - 1).end;
        let lines: Vec<&str> = (i..j).map(|k| self.lines[k].s).collect();
        match a.style.as_str() {
            "source" | "listing" | "literal" => {
                let lang = if a.style == "source" { self.source_lang(a) } else { String::new() };
                let ls: Vec<(&str, usize)> = (i..j).map(|k| (self.lines[k].s, self.lines[k].at)).collect();
                self.out.code(&lang, ls, r);
                return;
            }
            "quote" | "verse" => {
                self.out.start(Tag::BlockQuote(None), r.clone());
                self.out.start(Tag::Paragraph, r.clone());
                if a.style == "verse" {
                    self.verse(&lines, r.clone());
                } else {
                    self.inline(&lines.join("\n"), r.clone());
                }
                self.out.end(r.clone());
                self.attribution(a, r.clone());
                self.out.end(r);
                return;
            }
            "stem" | "latexmath" => {
                let m = math_text(&lines.join("\n"));
                let ls: Vec<(&str, usize)> = m.lines().map(|l| (l, r.start)).collect();
                self.out.code("", ls, r);
                return;
            }
            _ => {}
        }
        // 注意書き（[NOTE] か NOTE: ）
        let (kind, first) = match a.admonition() {
            Some(k) => (Some(k), lines[0]),
            None => match lines[0].split_once(": ").filter(|(k, _)| admonition_kind(k).is_some()) {
                Some((k, rest)) => (admonition_kind(k), rest),
                None => (None, lines[0]),
            },
        };
        let mut text = first.to_string();
        for l in &lines[1..] {
            text.push('\n');
            text.push_str(l);
        }
        if let Some(k) = kind {
            self.out.start(Tag::BlockQuote(Some(k)), r.clone());
        }
        self.out.start(Tag::Paragraph, r.clone());
        self.inline(&text, r.clone());
        self.out.end(r.clone());
        if kind.is_some() {
            self.out.end(r);
        }
    }

    /// 詩（行をそのまま）
    fn verse(&mut self, lines: &[&str], r: Range<usize>) {
        for (k, l) in lines.iter().enumerate() {
            if k > 0 {
                self.out.ev(Event::HardBreak, r.clone());
            }
            self.inline(l, r.clone());
        }
    }

    /// 引用の出典（— 人, 出典）
    fn attribution(&mut self, a: &Attrs, r: Range<usize>) {
        let who: Vec<&str> = a.pos.iter().skip(1).map(String::as_str).filter(|s| !s.is_empty()).collect();
        if !who.is_empty() {
            self.out.para_with(format!("— {}", who.join(", ")), Some(Tag::Emphasis), r);
        }
    }

    fn source_lang(&self, a: &Attrs) -> String {
        a.pos
            .get(1)
            .filter(|s| !s.is_empty())
            .cloned()
            .or_else(|| a.named.get("language").cloned())
            .unwrap_or_else(|| self.attrs.get("source-language").cloned().unwrap_or_default())
    }

    fn delimited(&mut self, d: Delim, i: usize, j: usize, a: &Attrs) {
        let r = self.r(i).start..self.r(j.min(self.lines.len().saturating_sub(1))).end;
        let inner: Vec<(&str, usize)> = (i + 1..j).map(|k| (self.lines[k].s, self.lines[k].at)).collect();
        match d {
            Delim::Comment => {}
            Delim::Listing | Delim::Literal => {
                let lang = match a.style.as_str() {
                    "source" => self.source_lang(a),
                    "" if d == Delim::Listing => a.pos.get(1).cloned().unwrap_or_default(),
                    "literal" | "listing" | "" => String::new(),
                    // [mermaid]、[plantuml] など
                    s => s.to_string(),
                };
                self.out.code(&lang, inner, r);
            }
            Delim::Pass => {
                if matches!(a.style.as_str(), "stem" | "latexmath" | "asciimath") {
                    let src: Vec<&str> = inner.iter().map(|x| x.0).collect();
                    let m = if a.style == "asciimath" { src.join("\n") } else { math_text(&src.join("\n")) };
                    let ls: Vec<(&str, usize)> = m.lines().map(|l| (l, r.start)).collect();
                    self.out.code("", ls, r);
                } else {
                    self.out.start(Tag::HtmlBlock, r.clone());
                    for (l, at) in inner {
                        self.out.ev(Event::Html(CowStr::from(format!("{l}\n"))), at..at + l.len());
                    }
                    self.out.end(r);
                }
            }
            Delim::Quote if a.style == "verse" => {
                let lines: Vec<&str> = inner.iter().map(|x| x.0).collect();
                self.out.start(Tag::BlockQuote(None), r.clone());
                self.out.start(Tag::Paragraph, r.clone());
                self.verse(&lines, r.clone());
                self.out.end(r.clone());
                self.attribution(a, r.clone());
                self.out.end(r);
            }
            Delim::Quote | Delim::Sidebar | Delim::Example => {
                let kind = a.admonition();
                self.out.start(Tag::BlockQuote(kind), r.clone());
                self.blocks(i + 1, j, false);
                if d == Delim::Quote {
                    self.attribution(a, r.clone());
                }
                self.out.end(r);
            }
            Delim::Open => match a.style.as_str() {
                "source" | "listing" | "literal" => {
                    let lang = if a.style == "source" { self.source_lang(a) } else { String::new() };
                    self.out.code(&lang, inner, r);
                }
                _ if a.admonition().is_some() || matches!(a.style.as_str(), "abstract" | "quote" | "sidebar") => {
                    self.out.start(Tag::BlockQuote(a.admonition()), r.clone());
                    self.blocks(i + 1, j, false);
                    self.out.end(r);
                }
                _ => {
                    self.blocks(i + 1, j, false);
                }
            },
            Delim::Table(sep) => self.table(i, j, sep, a),
        }
    }

    fn image_block(&mut self, rest: &str, r: Range<usize>) {
        let (path, alt) = match rest.split_once('[') {
            Some((p, a)) => (p, a.trim_end_matches(']')),
            None => (rest, ""),
        };
        let alt = Attrs::parse(alt).pos.first().cloned().filter(|s| !s.is_empty()).unwrap_or_else(|| {
            let f = path.rsplit('/').next().unwrap_or(path);
            f.rsplit_once('.').map_or(f, |x| x.0).to_string()
        });
        self.out.start(Tag::Paragraph, r.clone());
        self.out.start(image(self.image_path(path)), r.clone());
        self.out.text(alt, r.clone());
        self.out.end(r.clone());
        self.out.end(r);
    }

    /// 画像のパス（`imagesdir` を前に付ける）
    fn image_path(&self, p: &str) -> String {
        let p = self.subst(p);
        match self.attrs.get("imagesdir") {
            Some(d) if !d.is_empty() && !p.contains("://") && !p.starts_with('/') => {
                format!("{}/{p}", d.trim_end_matches('/'))
            }
            _ => p,
        }
    }

    /// 属性の参照だけを置き換える
    fn subst(&self, s: &str) -> String {
        let mut out = String::new();
        let mut rest = s;
        while let Some(b) = rest.find('{') {
            out.push_str(&rest[..b]);
            let after = &rest[b + 1..];
            match after.find('}').map(|e| &after[..e]).and_then(|n| self.attr_value(n).map(|v| (n, v))) {
                Some((n, v)) => {
                    out.push_str(&v);
                    rest = &after[n.len() + 1..];
                }
                None => {
                    out.push('{');
                    rest = after;
                }
            }
        }
        out.push_str(rest);
        out
    }

    fn attr_value(&self, name: &str) -> Option<String> {
        if !is_name(name) {
            return None;
        }
        if let Some(v) = self.attrs.get(name) {
            return Some(v.clone());
        }
        Some(
            match name {
                "nbsp" | "sp" | "zwsp" => " ",
                "empty" | "blank" => "",
                "amp" => "&",
                "lt" => "<",
                "gt" => ">",
                "startsb" => "[",
                "endsb" => "]",
                "vbar" => "|",
                "caret" => "^",
                "asterisk" => "*",
                "tilde" => "~",
                "apos" => "'",
                "quot" => "\"",
                "backslash" => "\\",
                "backtick" => "`",
                "plus" => "+",
                "two-colons" => "::",
                "two-semicolons" => ";;",
                "cpp" => "C++",
                "deg" => "°",
                "pp" => "++",
                "lsquo" => "‘",
                "rsquo" => "’",
                "ldquo" => "“",
                "rdquo" => "”",
                _ => return None,
            }
            .to_string(),
        )
    }

    /// リスト（`i` は最初の項目の行）。続きの行を返す
    fn list(&mut self, mut i: usize, hi: usize, parents: &mut Vec<String>) -> usize {
        let Some((key, ordered, _)) = list_marker(self.lines[i].s) else { return i + 1 };
        let r0 = self.r(i);
        self.out.start(Tag::List(ordered.then_some(1)), r0.clone());
        parents.push(key.clone());
        let ret = 'items: loop {
            let r = self.r(i);
            let (_, _, ts) = list_marker(self.lines[i].s).expect("項目の行");
            self.out.start(Tag::Item, r.clone());
            let mut text = &self.lines[i].s[ts.min(self.lines[i].s.len())..];
            for (mark, done) in [("[x] ", true), ("[X] ", true), ("[*] ", true), ("[ ] ", false)] {
                if let Some(t) = text.strip_prefix(mark) {
                    self.out.ev(Event::TaskListMarker(done), r.clone());
                    text = t;
                }
            }
            let mut buf = text.trim().to_string();
            let mut j = i + 1;
            while j < hi {
                let s = self.lines[j].s;
                if s.trim().is_empty()
                    || list_marker(s).is_some()
                    || s.trim() == "+"
                    || delim(s).is_some()
                    || dlist(s).is_some()
                {
                    break;
                }
                buf.push('\n');
                buf.push_str(s.trim());
                j += 1;
            }
            self.inline(&buf, r.start..self.r(j - 1).end);
            loop {
                // + で続けるブロック
                if j < hi && self.lines[j].s.trim() == "+" {
                    j = self.blocks(j + 1, hi, true);
                    continue;
                }
                let mut k = j;
                while k < hi && self.blank(k) {
                    k += 1;
                }
                match (k < hi).then(|| list_marker(self.lines[k].s)).flatten() {
                    Some((k2, ..)) if k2 == key => {
                        self.out.end(self.r(k));
                        i = k;
                        continue 'items;
                    }
                    Some((k2, ..)) if parents.contains(&k2) => {
                        self.out.end(self.r(k));
                        break 'items k;
                    }
                    Some(_) => {
                        // 入れ子のリスト
                        j = self.list(k, hi, parents);
                    }
                    None => {
                        self.out.end(self.r(j.saturating_sub(1)));
                        break 'items j;
                    }
                }
            }
        };
        parents.pop();
        self.out.end(self.r(ret.saturating_sub(1)));
        ret
    }

    /// 説明のリスト
    fn dlist(&mut self, mut i: usize, hi: usize) -> usize {
        let r0 = self.r(i);
        self.out.start(Tag::DefinitionList, r0);
        loop {
            let r = self.r(i);
            let Some((term, rest)) = dlist(self.lines[i].s) else { break };
            self.out.start(Tag::DefinitionListTitle, r.clone());
            self.inline(term, r.clone());
            self.out.end(r.clone());
            self.out.start(Tag::DefinitionListDefinition, r.clone());
            let mut buf = rest.to_string();
            let mut j = i + 1;
            // 説明が次の行からなら、空の行を越える
            if buf.is_empty() {
                while j < hi && self.blank(j) {
                    j += 1;
                }
            }
            while j < hi {
                let s = self.lines[j].s;
                if s.trim().is_empty() || dlist(s).is_some() || list_marker(s).is_some() || delim(s).is_some() {
                    break;
                }
                if !buf.is_empty() {
                    buf.push('\n');
                }
                buf.push_str(s.trim());
                j += 1;
            }
            self.inline(&buf, r.start..self.r(j.saturating_sub(1)).end);
            if j < hi && list_marker(self.lines[j].s).is_some() {
                let mut parents = Vec::new();
                j = self.list(j, hi, &mut parents);
            }
            self.out.end(self.r(j.saturating_sub(1)));
            let mut k = j;
            while k < hi && self.blank(k) {
                k += 1;
            }
            if k < hi && dlist(self.lines[k].s).is_some() {
                i = k;
                continue;
            }
            i = j;
            break;
        }
        self.out.end(self.r(i.saturating_sub(1)));
        i
    }

    /// 表
    fn table(&mut self, i: usize, j: usize, sep: char, a: &Attrs) {
        let r = self.r(i);
        let (form, sep) = table_form(sep, a);
        // セル（中身、行の番号、書式）。表の最初の行の後ろに空の行があるか
        let mut cells: Vec<(String, usize, CellSpec)> = Vec::new();
        let mut first_line: Option<(usize, usize)> = None; // （行、列の数）
        let mut blank_after_first = false;
        let width = |cs: &[(String, usize, CellSpec)]| cs.iter().map(|c| c.2.span.cols * c.2.times).sum::<usize>();
        let n = self.lines.len();
        // CSV の、引用符が開いたままの行（引用符の中の改行）。始まりの行の番号と、ここまでの文字
        let mut open: Option<(usize, String)> = None;
        for (k, line) in self.lines[..j.min(n)].iter().enumerate().skip(i + 1) {
            let s = line.s;
            if s.trim().is_empty() && open.is_none() {
                if first_line.is_some_and(|(f, _)| f + 1 == k) {
                    blank_after_first = true;
                }
                continue;
            }
            let before = cells.len();
            if form == TableForm::Psv {
                let parts = split_unescaped(s, sep);
                let mut next = CellSpec::default();
                for (n, part) in parts.iter().enumerate() {
                    if n == 0 {
                        // 最初の区切りの前は、セルの書式か、前のセルの続き
                        match CellSpec::parse(part.trim()).filter(|_| parts.len() > 1) {
                            Some(sp) => next = sp,
                            None => {
                                if let Some(c) = cells.last_mut() {
                                    c.0.push('\n');
                                    c.0.push_str(part.trim());
                                }
                            }
                        }
                        continue;
                    }
                    let mut text = part.as_str();
                    let mut after = CellSpec::default();
                    // 次のセルの書式（2+| など）を後ろから外す
                    if n + 1 < parts.len()
                        && let Some(sp) = text.rfind([' ', '\t'])
                        && !text[sp + 1..].is_empty()
                        && let Some(spec) = CellSpec::parse(&text[sp + 1..])
                    {
                        text = &text[..sp];
                        after = spec;
                    }
                    cells.push((text.trim().to_string(), k, std::mem::replace(&mut next, after)));
                }
            } else if form == TableForm::Dsv {
                cells.extend(split_unescaped(s, sep).iter().map(|p| (p.trim().into(), k, CellSpec::default())));
            } else {
                let (from, text) = match open.take() {
                    Some((from, t)) => (from, t + "\n" + s),
                    None => (k, s.to_string()),
                };
                match split_csv(&text, sep) {
                    // 閉じない引用符は、表の終わりまで待つ
                    (_, true) if k + 1 < j.min(n) => {
                        open = Some((from, text));
                        continue;
                    }
                    (parts, _) => cells.extend(parts.into_iter().map(|p| (p, from, CellSpec::default()))),
                }
            }
            if first_line.is_none() && cells.len() > before {
                first_line = Some((k, width(&cells[before..])));
            }
        }
        let (aligns, ncols) = match a.named.get("cols") {
            Some(c) => cols_spec(c),
            None => (Vec::new(), first_line.map_or(1, |f| f.1)),
        };
        let ncols = ncols.clamp(1, 200);
        let aligns = if aligns.len() == ncols { aligns } else { vec![Alignment::None; ncols] };
        let header = a.has_opt("header")
            || (!a.has_opt("noheader") && blank_after_first && first_line.is_some_and(|f| f.1 == ncols));
        self.out.start(Tag::Table(aligns), r.clone());
        // 上の行から延びたセルが、あと何行を占めるか（列ごと）
        let mut taken = vec![0usize; ncols];
        let mut cells = cells.into_iter().flat_map(|(t, k, sp)| std::iter::repeat_n((t, k, sp), sp.times)).peekable();
        let mut nth = 0;
        while let Some((_, line, _)) = cells.peek() {
            let rr = self.r(*line);
            let head = nth == 0 && header;
            nth += 1;
            self.out.start(if head { Tag::TableHead } else { Tag::TableRow }, rr.clone());
            let mut c = 0;
            while c < ncols {
                if taken[c] > 0 {
                    taken[c] -= 1;
                    c += 1;
                    continue;
                }
                let Some((t, _, sp)) = cells.next() else { break };
                let cols = (c..ncols).take(sp.span.cols).take_while(|k| taken[*k] == 0).count();
                taken[c..c + cols].fill(sp.span.rows - 1);
                c += cols;
                self.out.start(Tag::TableCell, rr.clone());
                if sp.span != Span::default() {
                    self.out.ev(Span { cols, ..sp.span }.event(), rr.clone());
                }
                let depth = self.out.depth();
                match sp.style {
                    's' | 'h' => self.out.start(Tag::Strong, rr.clone()),
                    'e' => self.out.start(Tag::Emphasis, rr.clone()),
                    _ => {}
                }
                if matches!(sp.style, 'm' | 'l') && !t.is_empty() {
                    self.out.ev(Event::Code(CowStr::from(t)), rr.clone());
                } else {
                    self.inline(&t, rr.clone());
                }
                self.out.end_to(depth, rr.clone());
                self.out.end(rr.clone());
            }
            self.out.end(rr);
        }
        self.out.end(r);
    }

    fn footnotes(&mut self) {
        let notes = std::mem::take(&mut self.notes);
        let end = self.lines.last().map_or(0, |l| l.at + l.s.len());
        for (n, (_, text)) in notes.iter().enumerate() {
            let r = end..end;
            self.out.start(Tag::FootnoteDefinition(CowStr::from((n + 1).to_string())), r.clone());
            self.inline(text, r.clone());
            self.out.end(r);
        }
    }

    /// 段落の中（改行は SoftBreak）
    fn inline(&mut self, s: &str, r: Range<usize>) {
        let mut buf = String::new();
        let flush = |out: &mut Sink, buf: &mut String| {
            if !buf.is_empty() {
                out.text(std::mem::take(buf), r.clone());
            }
        };
        let mut i = 0;
        while i < s.len() {
            let rest = &s[i..];
            let c = rest.chars().next().expect("ある");
            let prev = s[..i].chars().next_back();
            let word_start = prev.is_none_or(|p| !p.is_alphanumeric());
            // 行末の ` +`（改行）
            if c == '+' && prev == Some(' ') && (rest.len() == 1 || rest[1..].starts_with('\n')) {
                let t = buf.trim_end().len();
                buf.truncate(t);
                flush(&mut self.out, &mut buf);
                self.out.ev(Event::HardBreak, r.clone());
                i += 1 + usize::from(rest.len() > 1);
                continue;
            }
            if c == '\n' {
                flush(&mut self.out, &mut buf);
                self.out.ev(Event::SoftBreak, r.clone());
                i += 1;
                continue;
            }
            if c == '\\'
                && let Some(n) = rest[1..].chars().next()
                && "*_`#^~+{[<\\".contains(n)
            {
                buf.push(n);
                i += 1 + n.len_utf8();
                continue;
            }
            if c == '{'
                && let Some(e) = rest.find('}')
                && let Some(v) = self.attr_value(&rest[1..e])
            {
                buf.push_str(&v);
                i += e + 1;
                continue;
            }
            // 書式
            if matches!(c, '*' | '_' | '`' | '#')
                && let Some((inner, len)) = mark(s, i, c)
            {
                flush(&mut self.out, &mut buf);
                if c == '`' {
                    let inner = inner.strip_prefix('+').and_then(|x| x.strip_suffix('+')).unwrap_or(inner);
                    self.out.ev(Event::Code(CowStr::from(inner.to_string())), r.clone());
                } else {
                    let tag = match c {
                        '*' => Tag::Strong,
                        _ => Tag::Emphasis,
                    };
                    self.out.start(tag, r.clone());
                    self.inline(inner, r.clone());
                    self.out.end(r.clone());
                }
                i += len;
                continue;
            }
            if matches!(c, '^' | '~')
                && let Some(e) = rest[1..].find(c).map(|e| e + 1)
                && e > 1
                && !rest[1..e].contains(char::is_whitespace)
            {
                flush(&mut self.out, &mut buf);
                self.out.start(if c == '^' { Tag::Superscript } else { Tag::Subscript }, r.clone());
                self.inline(&rest[1..e], r.clone());
                self.out.end(r.clone());
                i += e + 1;
                continue;
            }
            // そのまま（+++x+++、++x++、+x+）
            if c == '+' {
                let n = rest.chars().take_while(|x| *x == '+').count().min(3);
                let open = &rest[..n];
                if let Some(e) = rest[n..].find(open).map(|e| e + n)
                    && e > n
                    && (n > 1 || (word_start && !rest[1..].starts_with(' ')))
                {
                    buf.push_str(&rest[n..e]);
                    i += e + n;
                    continue;
                }
            }
            // 相互参照（<<id,文字>>）
            if rest.starts_with("<<")
                && let Some(e) = rest.find(">>")
            {
                let inner = &rest[2..e];
                let (id, text) = inner.split_once(',').map_or((inner, None), |(a, b)| (a, Some(b.trim())));
                flush(&mut self.out, &mut buf);
                self.out.start(link(xref_dest(id, false)), r.clone());
                match text {
                    Some(t) if !t.is_empty() => self.inline(t, r.clone()),
                    _ => self.out.text(format!("[{}]", id.trim()), r.clone()),
                }
                self.out.end(r.clone());
                i += e + 2;
                continue;
            }
            // アンカー（[[id]]）
            if rest.starts_with("[[")
                && let Some(e) = rest.find("]]")
            {
                i += e + 2;
                continue;
            }
            if word_start && let Some(len) = self.macro_at(s, i, &r, &mut buf) {
                i += len;
                continue;
            }
            // 置き換え
            let reps: [(&str, &str); 9] = [
                ("...", "…"),
                (" -- ", " — "),
                ("->", "→"),
                ("=>", "⇒"),
                ("<-", "←"),
                ("<=", "⇐"),
                ("(C)", "©"),
                ("(R)", "®"),
                ("(TM)", "™"),
            ];
            if let Some((from, to)) = reps.iter().find(|(f, _)| rest.starts_with(f)) {
                buf.push_str(to);
                i += from.len();
                continue;
            }
            buf.push(c);
            i += c.len_utf8();
        }
        flush(&mut self.out, &mut buf);
    }

    /// 段落の中のマクロ（リンク、画像、脚注など）。読んだ長さを返す
    fn macro_at(&mut self, s: &str, i: usize, r: &Range<usize>, buf: &mut String) -> Option<usize> {
        let rest = &s[i..];
        let flush = |out: &mut Sink, buf: &mut String| {
            if !buf.is_empty() {
                out.text(std::mem::take(buf), r.clone());
            }
        };
        // URL
        for scheme in ["https://", "http://", "ftp://", "irc://", "mailto:"] {
            if rest.starts_with(scheme) {
                let end =
                    rest.find(|c: char| c.is_whitespace() || matches!(c, '[' | '<' | '>' | '"')).unwrap_or(rest.len());
                let mut url = &rest[..end];
                let mut len = end;
                let text = if rest[end..].starts_with('[') {
                    let (t, l) = bracket(&rest[end..])?;
                    len += l;
                    Some(t)
                } else {
                    let t = url.trim_end_matches(['.', ',', ';', ':', '!', '?', ')']);
                    len -= url.len() - t.len();
                    url = t;
                    None
                };
                if url.len() <= scheme.len() {
                    return None;
                }
                flush(&mut self.out, buf);
                self.out.start(link(url), r.clone());
                match text.map(|t| Attrs::parse(t).pos.first().cloned().unwrap_or_default()) {
                    Some(t) if !t.is_empty() => self.inline(&t, r.clone()),
                    _ => self.out.text(url.strip_prefix("mailto:").unwrap_or(url), r.clone()),
                }
                self.out.end(r.clone());
                return Some(len);
            }
        }
        let name_end = rest.find(':')?;
        let name = &rest[..name_end];
        if !name.chars().all(|c| c.is_ascii_lowercase()) || name.is_empty() {
            return None;
        }
        let after = &rest[name_end + 1..];
        if after.starts_with(':') {
            return None;
        }
        // 対象と [中身]
        let b = after.find('[')?;
        let target = &after[..b];
        if target.contains(char::is_whitespace) {
            return None;
        }
        let (inner, blen) = bracket(&after[b..])?;
        let len = name_end + 1 + b + blen;
        flush(&mut self.out, buf);
        match name {
            "link" | "xref" => {
                let dest = if name == "xref" { xref_dest(target, true) } else { target.to_string() };
                self.out.start(link(dest), r.clone());
                let t = Attrs::parse(inner).pos.first().cloned().unwrap_or_default();
                if t.is_empty() {
                    self.out.text(target, r.clone());
                } else {
                    self.inline(&t, r.clone());
                }
                self.out.end(r.clone());
            }
            "image" => {
                let alt = Attrs::parse(inner).pos.first().cloned().unwrap_or_default();
                self.out.start(image(self.image_path(target)), r.clone());
                self.out.text(if alt.is_empty() { target.to_string() } else { alt }, r.clone());
                self.out.end(r.clone());
            }
            "footnote" | "footnoteref" => {
                let (id, text) = if name == "footnoteref" {
                    inner.split_once(',').map_or((Some(inner.to_string()), String::new()), |(a, b)| {
                        (Some(a.trim().to_string()), b.trim().to_string())
                    })
                } else {
                    ((!target.is_empty()).then(|| target.to_string()), inner.to_string())
                };
                let n = match id.as_ref().and_then(|id| self.notes.iter().position(|x| x.0.as_ref() == Some(id))) {
                    Some(k) => k + 1,
                    None => {
                        self.notes.push((id, text));
                        self.notes.len()
                    }
                };
                self.out.ev(Event::FootnoteReference(CowStr::from(n.to_string())), r.clone());
            }
            "kbd" => self.out.ev(Event::Code(CowStr::from(inner.to_string())), r.clone()),
            "btn" => {
                self.out.start(Tag::Strong, r.clone());
                self.out.text(format!("[{inner}]"), r.clone());
                self.out.end(r.clone());
            }
            "menu" => {
                let mut items = vec![target.to_string()];
                items.extend(inner.split('>').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()));
                self.out.start(Tag::Strong, r.clone());
                self.out.text(items.join(" › "), r.clone());
                self.out.end(r.clone());
            }
            "stem" | "latexmath" => self.out.ev(Event::InlineMath(CowStr::from(math_text(inner))), r.clone()),
            "asciimath" => self.out.ev(Event::InlineMath(CowStr::from(inner.to_string())), r.clone()),
            "pass" => self.out.text(inner, r.clone()),
            "anchor" | "indexterm" => {}
            "indexterm2" => self.out.text(inner, r.clone()),
            _ => return None,
        }
        Some(len)
    }
}

fn is_comment_line(s: &str) -> bool {
    s.starts_with("//") && !s.starts_with("////")
}

fn indent_of(s: &str) -> usize {
    if s.trim().is_empty() { usize::MAX } else { s.len() - s.trim_start().len() }
}

/// 書式の印（`*太字*`、`**太字**`）。中身と、印を含めた長さ
fn mark(s: &str, i: usize, c: char) -> Option<(&str, usize)> {
    let rest = &s[i..];
    let double: String = [c, c].iter().collect();
    // 2 つ重ねたもの（語の途中でも）
    if rest.starts_with(&double)
        && let Some(e) = rest[2..].find(&double)
        && e > 0
    {
        return Some((&rest[2..2 + e], e + 4));
    }
    // 1 つ（語の境目だけ）
    let prev = s[..i].chars().next_back();
    if prev.is_some_and(|p| p.is_alphanumeric() || p == c) {
        return None;
    }
    let next = rest[1..].chars().next()?;
    if next.is_whitespace() || next == c {
        return None;
    }
    let mut from = 1;
    while let Some(k) = rest[from..].find(c).map(|k| k + from) {
        let before = rest[..k].chars().next_back();
        let after = rest[k + 1..].chars().next();
        if before.is_some_and(|b| !b.is_whitespace()) && after.is_none_or(|a| !a.is_alphanumeric()) && k > 1 {
            return Some((&rest[1..k], k + 1));
        }
        from = k + 1;
    }
    None
}

/// `[中身]`（入れ子と `\]` を見る）。中身と、括弧を含めた長さ
fn bracket(s: &str) -> Option<(&str, usize)> {
    if !s.starts_with('[') {
        return None;
    }
    let mut depth = 0;
    let mut esc = false;
    for (k, c) in s.char_indices() {
        match c {
            _ if esc => esc = false,
            '\\' => esc = true,
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                if depth == 0 {
                    return Some((&s[1..k], k + 1));
                }
            }
            '\n' if depth > 0 && s[..k].ends_with('\n') => return None,
            _ => {}
        }
    }
    None
}

/// `\|` を除いて分ける
fn split_unescaped(s: &str, sep: char) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut esc = false;
    for c in s.chars() {
        if esc {
            if c != sep {
                out.last_mut().expect("ある").push('\\');
            }
            out.last_mut().expect("ある").push(c);
            esc = false;
        } else if c == '\\' {
            esc = true;
        } else if c == sep {
            out.push(String::new());
        } else {
            out.last_mut().expect("ある").push(c);
        }
    }
    out
}

/// 表のデータの書き方
#[derive(Clone, Copy, Debug, PartialEq)]
enum TableForm {
    /// `|` で始まるセル
    Psv,
    /// CSV と TSV（引用符がある）
    Csv,
    /// `:` で分ける（`\:` は区切りにしない）
    Dsv,
}

/// 表の書き方と区切り。囲みの文字（`|===`、`,===`、`:===`）よりも、`format` と `separator` が先
fn table_form(sep: char, a: &Attrs) -> (TableForm, char) {
    let (form, sep) = match (a.named.get("format").map(String::as_str), sep) {
        (Some("csv"), _) => (TableForm::Csv, ','),
        (Some("tsv"), _) => (TableForm::Csv, '\t'),
        (Some("dsv"), _) => (TableForm::Dsv, ':'),
        (_, ',') => (TableForm::Csv, ','),
        (_, ':') => (TableForm::Dsv, ':'),
        _ => (TableForm::Psv, sep),
    };
    let own = a.named.get("separator").and_then(|s| if s == "\\t" { Some('\t') } else { s.chars().next() });
    (form, own.unwrap_or(sep))
}

/// CSV を項目に分ける（引用符の中の区切りと改行は分けない。`""` は `"`）。引用符が開いたままかも返す
fn split_csv(s: &str, sep: char) -> (Vec<String>, bool) {
    let mut out = Vec::new();
    let mut cur = String::new();
    let (mut q, mut quoted) = (false, false);
    let mut cs = s.chars().peekable();
    while let Some(c) = cs.next() {
        match c {
            '"' if q && cs.peek() == Some(&'"') => {
                cs.next();
                cur.push('"');
            }
            '"' if q => q = false,
            // 引用符は、項目の始まりにあるときだけ（`5"` のような途中のものは、ただの文字）
            '"' if !quoted && cur.trim().is_empty() => (q, quoted) = (true, true),
            c if c == sep && !q => {
                out.push(std::mem::take(&mut cur).trim().to_string());
                quoted = false;
            }
            c => cur.push(c),
        }
    }
    out.push(cur.trim().to_string());
    (out, q)
}

/// セルの書式（`2+`、`.3+`、`2.3+`、`3*`、`^.^`、`>s` など）
#[derive(Clone, Copy, Debug, PartialEq)]
struct CellSpec {
    span: Span,
    /// 同じセルを並べる数（`3*`）
    times: usize,
    /// 書き方（`s` は太字、`e` は強調、`m` は等幅、`h` は見出し。無ければ空白）
    style: char,
}

impl Default for CellSpec {
    fn default() -> Self {
        CellSpec { span: Span::default(), times: 1, style: ' ' }
    }
}

impl CellSpec {
    fn parse(s: &str) -> Option<Self> {
        static RE: LazyLock<regex::Regex> = LazyLock::new(|| {
            regex::Regex::new(r"^(?:(\d{1,3})?(?:\.(\d{1,3}))?([+*]))?([<^>])?(?:\.[<^>])?([adehlmsv])?$")
                .expect("正しい")
        });
        let c = RE.captures(s)?;
        let num = |i: usize| c.get(i).and_then(|m| m.as_str().parse::<usize>().ok()).unwrap_or(1).max(1);
        let repeat = c.get(3).is_some_and(|m| m.as_str() == "*");
        let align = c.get(4).map(|m| match m.as_str() {
            "<" => Alignment::Left,
            "^" => Alignment::Center,
            _ => Alignment::Right,
        });
        let (cols, rows) = if repeat { (1, 1) } else { (num(1), num(2)) };
        Some(CellSpec {
            span: Span { cols, rows, align },
            times: if repeat { num(1) } else { 1 },
            style: c.get(5).and_then(|m| m.as_str().chars().next()).unwrap_or(' '),
        })
    }
}

/// `cols` の値（列のそろえと数）
fn cols_spec(c: &str) -> (Vec<Alignment>, usize) {
    let c = c.trim();
    if let Ok(n) = c.parse::<usize>() {
        return (vec![Alignment::None; n], n);
    }
    let mut aligns = Vec::new();
    for part in c.split([',', ';']) {
        let part = part.trim();
        let (times, spec) = match part.split_once('*') {
            Some((n, s)) => (n.trim().parse().unwrap_or(1), s),
            None => (1, part),
        };
        let al = if spec.contains('^') {
            Alignment::Center
        } else if spec.contains('>') {
            Alignment::Right
        } else if spec.contains('<') {
            Alignment::Left
        } else {
            Alignment::None
        };
        for _ in 0..times {
            aligns.push(al);
        }
    }
    let n = aligns.len();
    (aligns, n)
}
