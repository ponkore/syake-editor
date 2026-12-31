//! テキストを、コード、文字列、コメントに分け、2 文字以上の対（HTML のタグ、LaTeX の `\begin` と `\end`、シェルの
//! `if` と `fi` など）を探す。S 式の移動と括弧の構造編集（`sexp`）、引用符の自動補完（`pair`）で使う。
//!
//! 構文木は使わない（無い言語でも、書きかけでも同じに働かせるため）。行をまたぐ文字列とコメントは、言語ごとの表
//! （[`Syn::of`]）にあるものだけを読む。表に無い引用符は、行の終わりで打ち切る。

use super::indent::line_comment;
use super::pair::{Pairs, is_word, quotes};
use std::collections::HashMap;
use std::ops::Range;

/// バイトごとの区分
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Tok {
    Code,
    Str,
    /// 1 文字を表すもの（Rust の `'('`、Scheme の `#\(`、emacs-lisp の `?\(`）。中の括弧は数えない
    Char,
    Comment,
}

/// 対（開きと閉じの範囲）
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Enclosing {
    pub open: Range<usize>,
    pub close: Range<usize>,
}

/// 文字列の範囲（引用符も含める）
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Span {
    pub range: Range<usize>,
    /// 開きの引用符の長さ
    pub open: usize,
    /// 閉じの引用符の長さ（閉じていなければ 0）
    pub close: usize,
}

impl Span {
    /// 閉じている文字列の、開きと閉じ
    pub fn pair(&self) -> Option<Enclosing> {
        let Range { start, end } = self.range;
        (self.close > 0).then(|| Enclosing { open: start..start + self.open, close: end - self.close..end })
    }

    fn inner(&self) -> Range<usize> {
        self.range.start + self.open..self.range.end - self.close
    }
}

/// 行をまたぐ文字列の書き方
#[derive(Clone, Copy)]
struct Multi {
    open: &'static str,
    /// `\` で次の文字を打ち消すか
    escape: bool,
}

/// 文字列とコメントの書き方
struct Syn {
    lang: &'static str,
    /// 行の終わりまでのコメントの印
    lines: Vec<&'static str>,
    /// ブロックのコメントの、始まりと終わり
    blocks: Vec<(&'static str, &'static str)>,
    /// ブロックのコメントを入れ子にできるか
    nest: bool,
    multi: Vec<Multi>,
    /// 行の中で閉じる引用符
    quotes: Vec<char>,
}

impl Syn {
    fn of(lang: &'static str, quotes: &[char]) -> Self {
        let rules = crate::syntax::rules(lang);
        let mut blocks: Vec<(&str, &str)> = match lang {
            "rust" | "javascript" | "javascriptreact" | "typescript" | "typescriptreact" | "php" | "css" | "scss"
            | "less" | "csharp" | "sql" => vec![("/*", "*/")],
            "scheme" | "commonlisp" | "racket" => vec![("#|", "|#")],
            "markdown" | "html" => vec![("<!--", "-->")],
            _ => Vec::new(),
        };
        let m = |open, escape| Multi { open, escape };
        let mut multi = match lang {
            "python" => vec![m("\"\"\"", true), m("'''", true)],
            "toml" => vec![m("\"\"\"", true), m("'''", false)],
            "rust" => vec![m("\"", true)],
            "csharp" => vec![m("\"\"\"", false)],
            "javascript" | "javascriptreact" | "typescript" | "typescriptreact" => vec![m("`", true)],
            l if crate::syntax::is_lisp(l) => vec![m("\"", true)],
            _ => Vec::new(),
        };
        if let Some(r) = rules {
            blocks.extend(r.block_comment.iter().copied());
            multi.extend(r.block_quotes.iter().map(|q| m(q, true)));
        }
        // org の `#+…` は、コメントではない
        let lines = if lang == "org" { vec!["# "] } else { line_comment(lang).to_vec() };
        let nest = lang == "rust" || crate::syntax::is_lisp(lang);
        Self { lang, lines, blocks, nest, multi, quotes: quotes.to_vec() }
    }
}

/// `text` を分けた結果
pub(super) struct Tokens {
    pub toks: Vec<Tok>,
    /// 文字列（前から順に。重なりなし）
    pub strs: Vec<Span>,
    /// ブロックのコメントの中身
    comments: Vec<Range<usize>>,
    /// HTML などのタグ（範囲、名前、閉じるタグか）
    tags: Vec<(Range<usize>, String, bool)>,
    /// テキストの終わりが、文字列やコメントの中か
    pub inside: bool,
}

/// `text` を区分する。`head` は、`text` がバッファの先頭から始まっているか
pub(super) fn tokenize(text: &str, lang: &'static str, quotes: &[char], head: bool) -> Tokens {
    let n = text.len();
    let mut t =
        Tokens { toks: vec![Tok::Code; n], strs: Vec::new(), comments: Vec::new(), tags: Vec::new(), inside: false };
    match lang {
        "html" | "php" => t.html(text, lang, quotes, head),
        _ => t.code(text, 0..n, &Syn::of(lang, quotes)),
    }
    if matches!(lang, "markdown" | "javascript" | "javascriptreact" | "typescriptreact") {
        t.find_tags(text);
    }
    t
}

impl Tokens {
    fn mark(&mut self, r: Range<usize>, t: Tok) {
        self.toks[r].fill(t);
    }

    fn string(&mut self, range: Range<usize>, open: usize, close: usize) {
        self.mark(range.clone(), Tok::Str);
        self.strs.push(Span { range, open, close });
    }

    /// ブロックのコメント（`open` と `close` は印の長さ）
    fn block(&mut self, r: Range<usize>, open: usize, close: usize) {
        self.mark(r.clone(), Tok::Comment);
        self.comments.push(r.start + open..r.end - close);
    }

    /// プログラムの `r` を分ける
    fn code(&mut self, text: &str, r: Range<usize>, syn: &Syn) {
        let text = &text[..r.end];
        let mut i = r.start;
        // 終わりまで閉じていない文字列があったか（終わりは、その中とみなす）
        let mut unclosed = false;
        while let Some(c) = text[i..].chars().next() {
            let s = &text[i..];
            if let Some(n) = char_literal(s, syn.lang) {
                self.mark(i..i + n, Tok::Char);
                i += n;
            } else if let Some((open, close)) = syn.blocks.iter().find(|b| s.starts_with(b.0)) {
                let end = block_end(s, open, close, syn.nest);
                self.inside = end.is_none();
                let e = end.map_or(r.end, |n| i + n);
                self.block(i..e, open.len(), end.map_or(0, |_| close.len()));
                i = e;
            } else if syn.lines.iter().any(|m| s.starts_with(m)) {
                let n = s.find('\n');
                self.inside = n.is_none();
                let e = n.map_or(r.end, |n| i + n);
                self.mark(i..e, Tok::Comment);
                i = e;
            } else if let Some((n, open, close)) = long_string(text, i, syn) {
                self.inside = n.is_none();
                // 閉じていなければ、行の終わりまでにする（書きかけの文字列で、後ろをすべて文字列にしない）
                let e = n.map_or_else(|| s.find('\n').map_or(r.end, |n| i + n), |n| i + n);
                self.string(i..e, open, n.map_or(0, |_| close));
                unclosed |= n.is_none();
                i = e;
            } else if syn.quotes.contains(&c) {
                let end = line_string(s, c);
                // JSX の文章の中の、対の無い ' （don't など）は、引用符とみなさない
                if end.is_none() && matches!(syn.lang, "javascript" | "javascriptreact" | "typescriptreact") {
                    unclosed |= !s.contains('\n');
                    i += c.len_utf8();
                    continue;
                }
                let line = s.find('\n').map_or(r.end, |n| i + n);
                self.inside = end.is_none() && line == r.end;
                let e = end.map_or(line, |n| i + n);
                self.string(i..e, c.len_utf8(), end.map_or(0, |_| c.len_utf8()));
                i = e;
            } else {
                i += c.len_utf8();
            }
        }
        self.inside |= unclosed;
    }

    /// HTML と PHP。引用符は、タグの中（と、文章の行の中で閉じている `"`）だけを文字列にする
    fn html(&mut self, text: &str, lang: &'static str, quotes: &[char], head: bool) {
        let len = text.len();
        let php = (lang == "php").then(|| Syn::of("php", quotes));
        let mut i = 0;
        // 書きかけのタグの、属性の値の中で終わっているか
        let mut cut = false;
        // 途中から読むときは、最初の `<?` と `?>` の順で、PHP の中から始まっているかを決める
        if let Some(syn) = php.as_ref().filter(|_| !head) {
            let (open, close) = (text.find("<?"), text.find("?>"));
            if open.is_none_or(|o| close.is_some_and(|c| c < o)) {
                let end = close.unwrap_or(len);
                self.code(text, 0..end, syn);
                self.inside &= end == len;
                i = (end + 2).min(len);
            }
        }
        while let Some(c) = text[i..].chars().next() {
            let s = &text[i..];
            self.inside = false;
            if s.starts_with("<!--") {
                let end = s.find("-->").map(|n| n + 3);
                self.inside = end.is_none();
                let e = end.map_or(len, |n| i + n);
                self.block(i..e, 4, end.map_or(0, |_| 3));
                i = e;
            } else if s.starts_with("<?") {
                let end = s.find("?>").map_or(len, |n| i + n);
                if let Some(syn) = &php {
                    self.code(text, i + 2..end, syn);
                    self.inside &= end == len;
                }
                i = (end + 2).min(len);
            } else if let Some(tag) = read_tag(s, false) {
                for q in tag.quotes {
                    self.string(i + q.start..i + q.end, 1, 1);
                }
                let raw = !tag.close && !tag.empty && matches!(tag.name.as_str(), "script" | "style");
                let name = tag.name.clone();
                if !tag.empty {
                    self.tags.push((i..i + tag.len, tag.name, tag.close));
                }
                i += tag.len;
                if raw {
                    let end = find_close(&text[i..], &name).map_or(len, |n| i + n);
                    let l = if name == "script" { "javascript" } else { "css" };
                    self.code(text, i..end, &Syn::of(l, super::pair::quotes(l)));
                    self.inside &= end == len;
                    i = end;
                }
            } else if c == '<' && s[1..].starts_with(|c: char| c.is_ascii_alphabetic()) {
                cut |= open_quote(s);
                i += 1;
            } else if c == '"' {
                let n = s[1..].find(['"', '<', '\n']).filter(|n| s[1 + n..].starts_with('"'));
                if let Some(n) = n {
                    self.string(i..i + n + 2, 1, 1);
                }
                i += n.map_or(1, |n| n + 2);
            } else {
                i += c.len_utf8();
            }
        }
        self.inside |= cut;
    }

    /// Markdown と JSX のタグ（引用符は、もう分けてある）
    fn find_tags(&mut self, text: &str) {
        let mut i = 0;
        while let Some(n) = text[i..].find('<') {
            i += n;
            let tag = (self.toks[i] == Tok::Code).then(|| read_tag(&text[i..], true)).flatten();
            let Some(tag) = tag else {
                i += 1;
                continue;
            };
            let void = tag.empty && !text[i..i + tag.len].ends_with("/>");
            // JSX の部品の名前は、大文字と小文字を区別する（`<Link>` は HTML の link ではない）
            if !tag.empty || void && tag.raw_name.starts_with(char::is_uppercase) {
                self.tags.push((i..i + tag.len, tag.raw_name, tag.close));
            }
            // `{…}` の中にもタグがありうるので、名前の後ろから続ける
            i += 1;
        }
    }

    /// `at` が、行をまたぐ文字列やコメントの中なら、その中身をふつうのテキストとして分け直す（中でも、語や括弧の
    /// 単位で動けるように）。文字列なら、それを返す
    pub fn open_up(&mut self, text: &str, at: &Range<usize>) -> Option<Span> {
        let within = |r: &Range<usize>| r.start <= at.start && at.end <= r.end && text[r.clone()].contains('\n');
        let found = self.strs.iter().position(|s| s.close > 0 && within(&s.inner()));
        let (body, span) = match found {
            Some(k) => {
                let s = self.strs.remove(k);
                (s.inner(), Some(s))
            }
            None => (self.comments.iter().find(|r| within(r))?.clone(), None),
        };
        if let Some(s) = &span {
            self.mark(s.range.clone(), Tok::Comment);
        }
        self.mark(body.clone(), Tok::Code);
        let syn = Syn {
            lang: "",
            lines: Vec::new(),
            blocks: Vec::new(),
            nest: false,
            multi: Vec::new(),
            quotes: vec!['"', '`'],
        };
        self.code(text, body, &syn);
        self.strs.sort_by_key(|s| s.range.start);
        span
    }
}

/// `s` の始めのブロックのコメントの長さ（閉じていなければ None）
fn block_end(s: &str, open: &str, close: &str, nest: bool) -> Option<usize> {
    let mut i = open.len();
    let mut depth = 1;
    while i < s.len() {
        let rest = &s[i..];
        if rest.starts_with(close) {
            i += close.len();
            depth -= 1;
            if depth == 0 {
                return Some(i);
            }
        } else if nest && rest.starts_with(open) {
            i += open.len();
            depth += 1;
        } else {
            i += rest.chars().next()?.len_utf8();
        }
    }
    None
}

/// `s` の始めの、行の中で閉じる文字列の長さ（閉じていなければ None）
fn line_string(s: &str, quote: char) -> Option<usize> {
    let mut it = s.char_indices().skip(1);
    while let Some((k, c)) = it.next() {
        match c {
            '\n' => return None,
            '\\' if it.next()?.1 == '\n' => return None,
            c if c == quote => return Some(k + c.len_utf8()),
            _ => {}
        }
    }
    None
}

/// `text` の `i` から始まる、行をまたげる文字列（全体の長さ、開きと閉じの長さ。閉じていなければ、全体は None）
fn long_string(text: &str, i: usize, syn: &Syn) -> Option<(Option<usize>, usize, usize)> {
    let s = &text[i..];
    if syn.lang == "rust" && s.starts_with('r') {
        // 生文字列（r"…"、r#"…"#、br"…"）
        let before = text[..i].trim_end_matches(['b', 'c']).chars().next_back();
        let hashes = s[1..].bytes().take_while(|b| *b == b'#').count();
        if s[1 + hashes..].starts_with('"') && !before.is_some_and(is_word) {
            let (open, close) = (hashes + 2, format!("\"{}", "#".repeat(hashes)));
            return Some((s[open..].find(&close).map(|n| open + n + close.len()), open, close.len()));
        }
    }
    if syn.lang == "csharp" && s.starts_with("@\"") {
        return Some((s[2..].find('"').map(|n| n + 3), 2, 1));
    }
    let m = syn.multi.iter().find(|m| s.starts_with(m.open))?;
    let n = m.open.len();
    let template = m.open == "`" && !syn.lang.is_empty();
    let mut j = n;
    while j < s.len() {
        let rest = &s[j..];
        if rest.starts_with(m.open) {
            return Some((Some(j + n), n, n));
        }
        let c = rest.chars().next()?;
        if c == '\\' && m.escape {
            j += 1 + rest[1..].chars().next().map_or(0, char::len_utf8);
        } else if template && rest.starts_with("${") {
            j += hole_end(rest, syn).unwrap_or(2);
        } else {
            j += c.len_utf8();
        }
    }
    Some((None, n, n))
}

/// テンプレート文字列の `${…}` の長さ（中に文字列があってもよい）
fn hole_end(s: &str, syn: &Syn) -> Option<usize> {
    let mut depth = 0;
    let mut i = 1;
    while let Some(c) = s[i..].chars().next() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i + 1);
                }
            }
            '`' => {
                i += long_string(s, i, syn)?.0?;
                continue;
            }
            '"' | '\'' => {
                i += line_string(&s[i..], c).unwrap_or(1);
                continue;
            }
            _ => {}
        }
        i += c.len_utf8();
    }
    None
}

/// `s` が 1 文字を表すもので始まっていれば、その長さ
fn char_literal(s: &str, lang: &str) -> Option<usize> {
    let after = |mark: &str| s.strip_prefix(mark)?.chars().next().map(|c| mark.len() + c.len_utf8());
    match lang {
        "rust" => {
            let rest = s.strip_prefix('\'')?;
            let mut cs = rest.chars();
            let c = cs.next().filter(|c| *c != '\'')?;
            let n = c.len_utf8() + if c == '\\' { cs.next()?.len_utf8() } else { 0 };
            rest[n..].starts_with('\'').then_some(n + 2)
        }
        "scheme" | "commonlisp" | "racket" => after("#\\"),
        "emacs-lisp" => after("?\\").or_else(|| s.starts_with("?\"").then_some(2)),
        "clojure" => after("\\"),
        "latex" => s.strip_prefix('\\')?.starts_with(['{', '}', '%', '$', '\\']).then_some(2),
        _ => None,
    }
}

/// 読んだタグ
struct Tag {
    len: usize,
    /// 小文字にした名前
    name: String,
    raw_name: String,
    close: bool,
    /// 閉じるタグの要らないもの（`<br>`、`<x/>`）
    empty: bool,
    /// 属性の値の文字列（`s` の中の位置）
    quotes: Vec<Range<usize>>,
}

/// 閉じるタグの無い HTML の要素
const VOID: &[&str] =
    &["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track", "wbr"];

/// 1 つのタグとして読む長さの上限
const TAG_LIMIT: usize = 16 * 1024;

/// `s` の始めのタグ。`jsx` なら、`<>` と、属性の `{…}` も読む
fn read_tag(s: &str, jsx: bool) -> Option<Tag> {
    let rest = s.strip_prefix('<')?;
    let close = rest.starts_with('/');
    let from = 1 + usize::from(close);
    let n = s[from..].find(|c: char| !(c.is_alphanumeric() || "-_:.".contains(c))).unwrap_or(s.len() - from);
    let raw_name = &s[from..from + n];
    if !(raw_name.starts_with(|c: char| c.is_ascii_alphabetic())
        || jsx && raw_name.is_empty() && s[from..].starts_with('>'))
    {
        return None;
    }
    let mut quotes = Vec::new();
    let mut depth = 0usize;
    let mut i = from + n;
    while let Some(c) = s[i..].chars().next().filter(|_| i < TAG_LIMIT) {
        match c {
            '"' | '\'' => {
                let end = i + 1 + s[i + 1..].find(c)? + 1;
                quotes.push(i..end);
                i = end;
                continue;
            }
            '{' if jsx => depth += 1,
            '}' if jsx => depth = depth.checked_sub(1)?,
            '<' if depth == 0 => return None,
            '>' if depth == 0 => {
                let name = raw_name.to_ascii_lowercase();
                let empty = !close && (s[..i].ends_with('/') || VOID.contains(&name.as_str()));
                return Some(Tag { len: i + 1, name, raw_name: raw_name.to_string(), close, empty, quotes });
            }
            _ => {}
        }
        i += c.len_utf8();
    }
    None
}

/// 書きかけのタグ `s` の終わりが、属性の値の中か
fn open_quote(s: &str) -> bool {
    if s.len() > TAG_LIMIT {
        return false;
    }
    let mut quote = None;
    for c in s.chars().skip(1) {
        match quote {
            Some(q) if c == q => quote = None,
            None if matches!(c, '"' | '\'') => quote = Some(c),
            None if matches!(c, '<' | '>') => return false,
            _ => {}
        }
    }
    quote.is_some()
}

/// `</name` の始まり（大文字と小文字を区別しない）
fn find_close(s: &str, name: &str) -> Option<usize> {
    s.match_indices("</")
        .map(|(i, _)| i)
        .find(|i| s.get(i + 2..i + 2 + name.len()).is_some_and(|t| t.eq_ignore_ascii_case(name)))
}

/// 2 文字以上の対（開きの順）と、その端の位置からの引き当て
#[derive(Default)]
pub(super) struct Wide {
    pub list: Vec<Enclosing>,
    /// 端のある位置（ほとんどの位置には無いので、先にこれを見る）
    edges: Vec<bool>,
    open_start: HashMap<usize, usize>,
    open_end: HashMap<usize, usize>,
    close_start: HashMap<usize, usize>,
    close_end: HashMap<usize, usize>,
}

impl Wide {
    fn new(list: Vec<Enclosing>, len: usize) -> Self {
        let mut w = Self { edges: vec![false; if list.is_empty() { 0 } else { len + 1 }], ..Self::default() };
        for (k, e) in list.iter().enumerate() {
            for (map, i) in [
                (&mut w.open_start, e.open.start),
                (&mut w.open_end, e.open.end),
                (&mut w.close_start, e.close.start),
                (&mut w.close_end, e.close.end),
            ] {
                map.insert(i, k);
                w.edges[i] = true;
            }
        }
        w.list = list;
        w
    }

    fn get(&self, map: &HashMap<usize, usize>, i: usize) -> Option<&Enclosing> {
        self.edges.get(i).filter(|e| **e)?;
        map.get(&i).map(|k| &self.list[*k])
    }

    /// `i` から始まる開きを持つ対
    pub fn open_start(&self, i: usize) -> Option<&Enclosing> {
        self.get(&self.open_start, i)
    }

    /// `i` で終わる開きを持つ対
    pub fn open_end(&self, i: usize) -> Option<&Enclosing> {
        self.get(&self.open_end, i)
    }

    /// `i` から始まる閉じを持つ対
    pub fn close_start(&self, i: usize) -> Option<&Enclosing> {
        self.get(&self.close_start, i)
    }

    /// `i` で終わる閉じを持つ対
    pub fn close_end(&self, i: usize) -> Option<&Enclosing> {
        self.get(&self.close_end, i)
    }
}

/// 対の片方
struct Mark {
    range: Range<usize>,
    /// 組になるものどうしで同じ名前
    key: String,
    side: Side,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Open,
    Close,
    /// 開きと閉じが同じもの（`**` など）。行の中で、交互に開きと閉じにする
    Both,
}

/// `text` の中の、2 文字以上の対（開きの順。きちんと入れ子になっている）。対の無いものは含めない
pub(super) fn wide_pairs(text: &str, lang: &str, t: &mut Tokens, pairs: &Pairs) -> Wide {
    let mut marks: Vec<Mark> = std::mem::take(&mut t.tags)
        .into_iter()
        .map(|(range, key, close)| Mark { range, key, side: if close { Side::Close } else { Side::Open } })
        .collect();
    match lang {
        "latex" => environments(text, &t.toks, &mut marks),
        "org" => org_blocks(text, &mut marks),
        "shellscript" | "sql" | "vim" => keywords(text, lang, &t.toks, &mut marks),
        _ => {}
    }
    for (k, (open, close)) in pairs.wide.iter().enumerate() {
        let both = open == close;
        let mut find = |w: &str, side| {
            for (i, _) in text.match_indices(w).filter(|(i, _)| t.toks[*i] == Tok::Code && stands_alone(text, *i, w)) {
                marks.push(Mark { range: i..i + w.len(), key: format!(" {k}"), side });
            }
        };
        find(open, if both { Side::Both } else { Side::Open });
        if !both {
            find(close, Side::Close);
        }
    }
    marks.sort_by_key(|m| (m.range.start, std::cmp::Reverse(m.range.end)));
    if lang == "shellscript" {
        case_patterns(text, &mut t.toks, &marks);
    }
    let mut out = Vec::new();
    let mut stack: Vec<Mark> = Vec::new();
    let mut end = 0;
    for m in marks {
        if m.range.start < end {
            continue;
        }
        end = m.range.end;
        let same = stack.iter().rposition(|o| o.key == m.key);
        let near = |o: &Mark| m.side != Side::Both || !text[o.range.end..m.range.start].contains('\n');
        match same.filter(|k| m.side != Side::Open && near(&stack[*k])) {
            Some(k) => {
                out.push(Enclosing { open: stack[k].range.clone(), close: m.range });
                stack.truncate(k);
            }
            None if m.side != Side::Close => stack.push(m),
            None => {}
        }
    }
    out.sort_by_key(|e: &Enclosing| e.open.start);
    Wide::new(out, text.len())
}

/// `text` の `i` の `w` が、語の一部ではないか（`w` の端が記号なら、その側は見ない）
fn stands_alone(text: &str, i: usize, w: &str) -> bool {
    let before = text[..i].chars().next_back().filter(|_| w.starts_with(is_word));
    let after = text[i + w.len()..].chars().next().filter(|_| w.ends_with(is_word));
    !before.is_some_and(is_word) && !after.is_some_and(is_word)
}

/// LaTeX の `\begin{x}` と `\end{x}`
fn environments(text: &str, toks: &[Tok], marks: &mut Vec<Mark>) {
    for (word, side) in [("\\begin{", Side::Open), ("\\end{", Side::Close)] {
        for (i, _) in text.match_indices(word).filter(|(i, _)| toks[*i] == Tok::Code) {
            let from = i + word.len();
            if let Some(n) = text[from..].find(['}', '\n']).filter(|n| text[from + n..].starts_with('}')) {
                marks.push(Mark { range: i..from + n + 1, key: text[from..from + n].to_string(), side });
            }
        }
    }
}

/// Org の `#+begin_x` と `#+end_x`（行の終わりまでを、印とみなす）
fn org_blocks(text: &str, marks: &mut Vec<Mark>) {
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        let body = line.trim();
        let start = at + (line.len() - line.trim_start().len());
        at += line.len();
        let word = body.split_whitespace().next().unwrap_or("").to_ascii_lowercase();
        let (key, side) = match (word.strip_prefix("#+begin_"), word.strip_prefix("#+end_")) {
            (Some(k), _) => (k, Side::Open),
            (_, Some(k)) => (k, Side::Close),
            _ => continue,
        };
        marks.push(Mark { range: start..start + body.len(), key: key.to_string(), side });
    }
}

/// シェル、SQL、Vim script の、語の対
fn keywords(text: &str, lang: &str, toks: &[Tok], marks: &mut Vec<Mark>) {
    use Side::{Close, Open};
    let mut it = text.char_indices().peekable();
    // 前の語（SQL の `END IF` と、シェルの `then if` を見分ける）
    let mut last: (Range<usize>, String) = (0..0, String::new());
    while let Some((i, c)) = it.next() {
        if !is_word(c) {
            continue;
        }
        let mut end = i + c.len_utf8();
        while let Some((_, d)) = it.next_if(|(_, d)| is_word(*d)) {
            end += d.len_utf8();
        }
        if toks[i] != Tok::Code {
            continue;
        }
        let word = if lang == "sql" { text[i..end].to_ascii_lowercase() } else { text[i..end].to_string() };
        let before = text[..i].trim_end_matches([' ', '\t']);
        let line_start = before.is_empty() || before.ends_with('\n');
        let after = &text[end..];
        let hit = match lang {
            "shellscript" => {
                // コマンドの始めにある語だけ（`echo if` や `--if`、`if=x` は違う）
                let starts = line_start
                    || before.ends_with([';', '&', '|', '(', '{', '!', '`'])
                    || before.len() == last.0.end
                        && matches!(last.1.as_str(), "then" | "do" | "else" | "elif" | "if" | "while" | "until")
                    // case の `a) if …` と、`for x in …` の後ろの行の do
                    || before.ends_with(')');
                let whole = !after.starts_with(['=', '-', '.', '/', '(']);
                match word.as_str() {
                    _ if !(starts && whole) => None,
                    "if" => Some(("if", Open)),
                    "fi" => Some(("if", Close)),
                    "do" => Some(("do", Open)),
                    "done" => Some(("do", Close)),
                    "case" => Some(("case", Open)),
                    "esac" => Some(("case", Close)),
                    _ => None,
                }
            }
            "sql" => {
                let next = after.trim_start().split(|c: char| !is_word(c)).next().unwrap_or("").to_ascii_lowercase();
                // `BEGIN;` と `BEGIN TRANSACTION` は、トランザクションの始まり
                let transaction = after.trim_start().starts_with(';')
                    || matches!(
                        next.as_str(),
                        "transaction" | "tran" | "work" | "isolation" | "deferred" | "immediate"
                    );
                let ended = last.1 == "end" && text[last.0.end..i].trim().is_empty();
                match word.as_str() {
                    "begin" if !transaction => Some(("end", Open)),
                    "case" if !ended => Some(("end", Open)),
                    "end" if !matches!(next.as_str(), "if" | "loop" | "while" | "repeat" | "for") => {
                        Some(("end", Close))
                    }
                    _ => None,
                }
            }
            _ if !line_start => None,
            _ => match word.as_str() {
                "fu" | "fun" | "func" | "funct" | "functi" | "functio" | "function" => Some(("function", Open)),
                "endf" | "endfu" | "endfun" | "endfunc" | "endfunction" => Some(("function", Close)),
                "def" => Some(("def", Open)),
                "enddef" => Some(("def", Close)),
                "if" => Some(("if", Open)),
                "en" | "end" | "endi" | "endif" => Some(("if", Close)),
                "for" => Some(("for", Open)),
                "endfo" | "endfor" => Some(("for", Close)),
                "while" => Some(("while", Open)),
                "endw" | "endwhile" => Some(("while", Close)),
                "try" => Some(("try", Open)),
                "endt" | "endtry" => Some(("try", Close)),
                "augroup" if after.trim_start().to_ascii_lowercase().starts_with("end") => Some(("augroup", Close)),
                "augroup" => Some(("augroup", Open)),
                _ => None,
            },
        };
        if let Some((key, side)) = hit {
            marks.push(Mark { range: i..end, key: key.to_string(), side });
        }
        last = (i..end, word);
    }
}

/// シェルの `case` の `a)` は、括弧の対ではないので、飛ばすものにする
fn case_patterns(text: &str, toks: &mut [Tok], marks: &[Mark]) {
    let mut marks = marks.iter().filter(|m| m.key == "case").peekable();
    // true は case、false は開き括弧
    let mut stack: Vec<bool> = Vec::new();
    for (i, c) in text.char_indices() {
        if let Some(m) = marks.next_if(|m| m.range.start == i) {
            if m.side == Side::Open {
                stack.push(true);
            } else if let Some(k) = stack.iter().rposition(|x| *x) {
                stack.truncate(k);
            }
        }
        match c {
            _ if toks[i] != Tok::Code => {}
            '(' => stack.push(false),
            ')' if stack.last() == Some(&true) => toks[i] = Tok::Comment,
            ')' => {
                stack.pop();
            }
            _ => {}
        }
    }
}

/// `text`（`head` なら、バッファの先頭から）の終わりが、文字列やコメントの中か
pub(super) fn ends_inside(text: &str, lang: &'static str, head: bool) -> bool {
    tokenize(text, lang, quotes(lang), head).inside
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 一文字を表すものを見分ける() {
        assert_eq!(char_literal("'(' x", "rust"), Some(3));
        assert_eq!(char_literal("'\\'' x", "rust"), Some(4));
        assert_eq!(char_literal("'あ'", "rust"), Some(5));
        assert_eq!(char_literal("'a, 'b", "rust"), None, "ライフタイム");
        assert_eq!(char_literal("'", "rust"), None);
        assert_eq!(char_literal("#\\) x", "scheme"), Some(3));
        assert_eq!(char_literal("#(", "scheme"), None);
        assert_eq!(char_literal("?\\( x", "emacs-lisp"), Some(3));
        assert_eq!(char_literal("#\\) x", "commonlisp"), Some(3));
        assert_eq!(char_literal("\\) x", "clojure"), Some(2));
        assert_eq!(char_literal("'('", "python"), None);
        assert_eq!(char_literal("\\% x", "latex"), Some(2));
    }

    #[test]
    fn 文字列やコメントの中かを見分ける() {
        let f = |l, s: &str| ends_inside(s, l, true);
        assert!(!f("rust", r#"let s = "#), "引用符そのものは外");
        assert!(f("rust", r#"let s = ""#));
        assert!(!f("rust", r#"let s = "a""#), "閉じた後は外");
        assert!(f("rust", r#"let s = "\"a"#), "エスケープした引用符では閉じない");
        assert!(f("rust", "x; // ("));
        assert!(!f("rust", "x; // (\n"));
        // 行をまたぐもの
        for (l, s) in [
            ("rust", "/* a\n b"),
            ("rust", "/* a /* b */\n"),
            ("rust", "let s = r#\"a\"\n"),
            ("rust", "\"a\n b"),
            ("python", "\"\"\"a \"\n"),
            ("toml", "a = '''\n\\"),
            ("typescript", "`a\n${b}"),
            ("scheme", "(f \"a\n"),
            ("scheme", "#| a\n"),
            ("html", "<p>a</p> <!-- a\n"),
            ("html", "<p a=\"b"),
            ("html", "<script>f('a"),
            ("php", "<p>it's <?php f('a"),
            ("csharp", "@\"\\"),
        ] {
            assert!(f(l, s), "{l}: {s}");
        }
        for (l, s) in [
            ("rust", "/* a /* b */ */"),
            ("rust", "r#\"a\"# "),
            ("rust", "fn f<'a>(x: &'a str) "),
            ("python", "'a\n"),
            ("typescript", "`${`a`}`"),
            ("html", "<p>it's "),
            ("html", "<script>'a'</script>"),
            ("php", "<?php // a ?>"),
            ("csharp", "@\"\\\""),
        ] {
            assert!(!f(l, s), "{l}: {s}");
        }
        // PHP を途中から読む
        assert!(ends_inside("f('a", "php", false));
        assert!(!ends_inside("a ?> it's ", "php", false));
    }
}
