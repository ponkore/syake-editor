//! LaTeX のプレビュー（M-x latex-preview。docs/concept-r4.md §5-9）。LaTeX を、Markdown のプレビューと同じ描き方
//! （pulldown-cmark のイベント）に直す。組版はせず、文章の形（見出し、段落、リスト、表、コード、数式、脚注）だけを見せる。
//!
//! 読むもの:
//! - `\input`、`\include`、`\subfile`、`\import` で分けたファイル（[`super::texpre`] で、先につなぐ）
//! - `\newcommand` などのマクロ（[`super::texpre`] で、先に広げる）
//! - `\begin{document}` があれば、その前（プリアンブル）は `\title`、`\author`、`\date` などだけを読み、`\maketitle` で出す。
//!   文書全体のファイルなので、章や節、式、図と表、定理に番号を付け、`\ref` などもその番号にする
//! - 目次（`\tableofcontents`）、図と表の一覧（`\listoffigures`、`\listoftables`）、BibTeX の文献（`\bibliography`、`\addbibresource`。[`super::bib`]）
//! - 見出し（`\part` 〜 `\subparagraph`）、段落（空の行、`\par`）、`\\`、強調（`\textbf`、`\emph`、`{\bfseries …}` など）、
//!   `\texttt`、`\verb`、`\url`、`\href`、`\footnote`、`\cite`、`\ref`、`\includegraphics`、`\caption`、記号とアクセント、
//!   `` `` `` と `''`、`--`、`---`、`~`
//! - 環境: itemize、enumerate、description、quote、quotation、verse、abstract、verbatim、lstlisting、minted、
//!   tabular（tabularx、longtable）、数式（equation、align など、`\[ \]`、`$$`）、thebibliography。知らない環境は中身を出す
//! - 数式は組まず、読める文字にする（[`math_text`]。ギリシャ文字、記号、上付きと下付き、`\frac` など）
//! - 知らないコマンドは、`{…}` の引数があれば中身を出す。設定のコマンド（`\usepackage` など）は出さない

use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use syake_i18n::tr;

use pulldown_cmark::{Alignment, CowStr, Event, Tag};

use super::super::links::{latex_ref, latex_url};
use super::sink::{Ev, Sink, anchor, contents, heading, heading_id, image, link};
use super::{Span, bib};

/// LaTeX の文書を、描き方のイベントにする。`base` は、画像と文献のファイルの相対パスの基準
pub(in crate::editor) fn events(text: &str, base: Option<&Path>) -> Vec<Ev> {
    let src = super::texpre::expand(text, base);
    let mut t = Tex::new(&src.text);
    t.base = base.map(Path::to_path_buf);
    t.quiet = has_document_env(&src.text);
    // 断片のファイルでは、番号が文書全体と合わないので付けない
    t.numbered = t.quiet;
    t.ctx.push(Ctx { kind: Kind::Block, depth: 0 });
    t.run(&Stop::Eof);
    t.close_para();
    let end = src.text.len();
    t.out.end_to(0, end..end);
    t.footnotes();
    let mut evs = t.finish();
    for (_, r) in &mut evs {
        *r = src.source(r.start)..src.source(r.end);
    }
    evs
}

/// 文書 `text` には無い行き先 `anchor`（`bib:文献` か、`\label` の名前）が書いてある、BibTeX のファイルか `\input` で分けた
/// ファイルと、その行（1 から）
pub(in crate::editor) fn place_in_files(text: &str, base: Option<&Path>, anchor: &str) -> Option<(PathBuf, usize)> {
    static RE: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"\\(?:bibliography|addbibresource)\s*(?:\[[^\]]*\])?\{([^{}]*)\}").expect("正しい")
    });
    let src = super::texpre::expand(text, base);
    let find = |re: String| {
        let re = regex::Regex::new(&re).ok()?;
        src.files.iter().find_map(|p| {
            let t = String::from_utf8_lossy(&std::fs::read(p).ok()?).into_owned();
            let at = re.find(&t)?.start();
            Some((p.clone(), t[..at].matches('\n').count() + 1))
        })
    };
    let Some(key) = anchor.strip_prefix("bib:") else {
        return find(format!(r"\\label\s*\{{\s*{}\s*\}}", regex::escape(anchor)));
    };
    let in_bib = RE.captures_iter(&src.text).flat_map(|c| bib::files(&c[1], base)).find_map(|p| {
        let line = bib::read(&p).into_iter().find(|e| e.key == key)?.line;
        Some((p, line))
    });
    in_bib.or_else(|| find(format!(r"\\bibitem\s*(?:\[[^\]]*\])?\s*\{{\s*{}\s*\}}", regex::escape(key))))
}

/// 番号の付く物の種類（`\autoref` で、番号の前に書く言葉を決める）
#[derive(Clone, PartialEq, Eq, Debug)]
enum Thing {
    Chapter,
    Section,
    Equation,
    Figure,
    Table,
    /// 定理など（見出し）
    Theorem(String),
    /// リストの項目、脚注
    Plain,
}

/// `\label` が指すもの
#[derive(Clone, Debug)]
struct Label {
    thing: Thing,
    num: String,
    /// 見出しの題（`\nameref`）
    name: String,
    /// 始まりのイベントの番号
    at: usize,
}

impl Label {
    /// `\autoref`、`\cref` の文字
    fn full(&self) -> String {
        let n = &self.num;
        match &self.thing {
            Thing::Chapter => tr!("Chapter {n}", n),
            Thing::Section => tr!("Section {n}", n),
            Thing::Equation => tr!("Equation ({n})", n),
            Thing::Figure => tr!("Figure {n}", n),
            Thing::Table => tr!("Table {n}", n),
            Thing::Theorem(t) => format!("{t} {n}"),
            Thing::Plain => n.clone(),
        }
    }
}

/// `\newtheorem` で作った環境
struct Theorem {
    title: String,
    /// 番号を数えるもの（`\newtheorem*` なら None）
    counter: Option<String>,
}

/// 参照できる文献
struct Cited {
    /// `[…]` の中の文字
    mark: String,
    authors: String,
    year: String,
}

/// 番号などの、読み終えるまで決まらない文字の印（この後ろに `種類:名前`）
const LATER: char = '\u{1}';

const SECTIONS: [&str; 6] = ["chapter", "section", "subsection", "subsubsection", "paragraph", "subparagraph"];

/// 大文字のローマ数字
fn roman(mut n: usize) -> String {
    const R: [(usize, &str); 13] = [
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ];
    let mut out = String::new();
    for (v, s) in R {
        while n >= v {
            out.push_str(s);
            n -= v;
        }
    }
    out
}

/// イベントの文字だけ
fn text_of(evs: &[Ev]) -> String {
    let mut out = String::new();
    for (e, _) in evs {
        match e {
            Event::Text(t) | Event::Code(t) | Event::InlineMath(t) if !t.starts_with(LATER) => out.push_str(t),
            Event::SoftBreak | Event::HardBreak => out.push(' '),
            _ => {}
        }
    }
    out
}

/// 別の行の数式を、行（`\\\\`。`cases` などの環境と中括弧の中は除く）に分ける
fn math_rows(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut depth, mut from, mut i) = (0i32, 0, 0);
    while i < s.len() {
        let t = &s[i..];
        if t.starts_with("\\\\") {
            if depth <= 0 {
                out.push(&s[from..i]);
                from = i + 2;
            }
            i += 2;
        } else if t.starts_with("\\begin{") {
            depth += 1;
            i += 6;
        } else if t.starts_with("\\end{") {
            depth -= 1;
            i += 4;
        } else {
            let c = t.chars().next().expect("ある");
            match c {
                '{' => depth += 1,
                '}' => depth -= 1,
                '%' => {
                    i += t.find('\n').unwrap_or(t.len());
                    continue;
                }
                '\\' => i += t[1..].chars().next().filter(|c| !c.is_alphabetic()).map_or(0, char::len_utf8),
                _ => {}
            }
            i += c.len_utf8();
        }
    }
    out.push(&s[from..]);
    out
}

/// 数式の番号の付け方
#[derive(Clone, Copy, PartialEq, Eq)]
enum Number {
    No,
    One,
    Rows,
}

/// `\begin{document}` がある（コメントの行は除く）
fn has_document_env(text: &str) -> bool {
    text.lines().any(|l| l.split('%').next().unwrap_or("").contains("\\begin{document}"))
}

/// どこまで読むか
enum Stop {
    Eof,
    /// `\end{名前}`
    Env(String),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    /// 段落を作る所（文書、引用）
    Block,
    /// リスト（説明のリストか）
    List { desc: bool },
    /// リストの項目（段落を作らない）
    Item,
    /// 見出し、脚注、セルなど（段落を作らない）
    Inline,
}

struct Ctx {
    kind: Kind,
    /// 始めたときの、開いているタグの数
    depth: usize,
}

struct Tex<'a> {
    s: &'a str,
    pos: usize,
    end: usize,
    out: Sink,
    ctx: Vec<Ctx>,
    /// `{` ごとの、その中で切り替えた強調のタグの深さ
    groups: Vec<Option<usize>>,
    /// 開いている段落（開く前のタグの数）
    para: Option<usize>,
    buf: String,
    /// `\begin{document}` の前（文字を出さない）
    quiet: bool,
    title: Option<Range<usize>>,
    author: Option<Range<usize>>,
    date: Option<Range<usize>>,
    notes: Vec<Vec<Ev>>,
    /// 囲んでいる figure、table（`\caption` の頭）
    floats: Vec<&'static str>,
    /// `\newtheorem{名前}{見出し}` の名前 → 見出しと番号の数え方
    theorems: HashMap<String, Theorem>,
    /// リストの項目の中の空の行（次に文字が来たら改行する）
    pending_break: bool,
    base: Option<PathBuf>,
    /// 番号を付ける（文書全体のファイル）
    numbered: bool,
    /// 章のある文書
    book: bool,
    /// 章、節、〜 の番号と、`\part` の番号
    secs: [usize; 6],
    part: usize,
    appendix: bool,
    /// `\frontmatter`、`\backmatter` の中（章に番号を付けない）
    matter: bool,
    /// 番号を付ける段と、目次に出す段（`secnumdepth`、`tocdepth`）
    secnumdepth: Option<isize>,
    tocdepth: Option<isize>,
    /// 式、図、定理などの数（数えるものの名前と、属する節の番号ごと）
    counts: HashMap<(String, String), usize>,
    /// 番号が属する段（`\numberwithin`）
    within: HashMap<String, String>,
    /// 番号付きのリストの、いまの項目（番号の無いリストは None）
    items: Vec<Option<usize>>,
    /// `\label` が指すもの
    cur: Option<Label>,
    labels: HashMap<String, Label>,
    /// 見出し（段、ID、番号と題）
    heads: Vec<(usize, String, Vec<Ev>)>,
    /// 引いた文献（最初に引いた順）
    cited: Vec<String>,
    /// `\nocite{*}`
    cite_all: bool,
    /// 文献の体裁
    style: bib::Style,
    /// natbib を使っている（`\cite` が、著者を文の中に書く）、番号で引く、年を丸括弧で囲む
    natbib: bool,
    numbers: bool,
    round: bool,
    /// リンクの行き先（イベントの番号と名前）
    anchors: Vec<(usize, String)>,
    /// 番号を付けない文書で `\label` が指す、すぐ前の見出しか図表の題（イベントの番号）
    near: usize,
    /// 番号の付く図と表（表か、行き先の名前、番号と題）
    captions: Vec<(bool, String, Vec<Ev>)>,
    /// `thebibliography` の文献と、BibTeX のファイル
    refs: HashMap<String, Cited>,
    bibs: Vec<PathBuf>,
    /// `\graphicspath`
    images: Vec<String>,
}

impl<'a> Tex<'a> {
    fn new(s: &'a str) -> Self {
        Tex {
            s,
            pos: 0,
            end: s.len(),
            out: Sink::default(),
            ctx: Vec::new(),
            groups: Vec::new(),
            para: None,
            buf: String::new(),
            quiet: false,
            title: None,
            author: None,
            date: None,
            notes: Vec::new(),
            floats: Vec::new(),
            theorems: HashMap::new(),
            pending_break: false,
            base: None,
            numbered: false,
            book: s.contains("\\chapter{"),
            secs: [0; 6],
            part: 0,
            appendix: false,
            matter: false,
            secnumdepth: None,
            tocdepth: None,
            counts: HashMap::new(),
            within: HashMap::new(),
            items: Vec::new(),
            cur: None,
            labels: HashMap::new(),
            heads: Vec::new(),
            cited: Vec::new(),
            cite_all: false,
            style: bib::Style::default(),
            natbib: false,
            numbers: false,
            round: false,
            anchors: Vec::new(),
            near: 0,
            captions: Vec::new(),
            refs: HashMap::new(),
            bibs: Vec::new(),
            images: Vec::new(),
        }
    }

    fn here(&self) -> Range<usize> {
        self.pos..self.pos
    }

    fn rest(&self) -> &'a str {
        &self.s[self.pos.min(self.end)..self.end]
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn kind(&self) -> Kind {
        self.ctx.last().map_or(Kind::Block, |c| c.kind)
    }

    fn flush(&mut self) {
        if !self.buf.is_empty() {
            let r = self.here();
            self.out.text(std::mem::take(&mut self.buf), r);
        }
    }

    /// 段落の中の物を出す前（段落を作る所なら、段落を始める。項目の中の空の行の後ろなら改行する）
    fn ensure_inline(&mut self) {
        if std::mem::take(&mut self.pending_break) && self.after_inline() {
            let t = self.buf.trim_end().len();
            self.buf.truncate(t);
            self.flush();
            let r = self.here();
            self.out.ev(Event::HardBreak, r);
        }
        if self.para.is_none() && self.kind() == Kind::Block {
            self.para = Some(self.out.depth());
            let r = self.here();
            self.out.start(Tag::Paragraph, r);
        }
    }

    fn close_para(&mut self) {
        self.flush();
        if let Some(d) = self.para.take() {
            let r = self.here();
            self.out.end_to(d, r);
        }
    }

    /// 文字
    fn put(&mut self, s: &str) {
        if self.quiet || s.is_empty() {
            return;
        }
        self.ensure_inline();
        self.buf.push_str(s);
    }

    fn space(&mut self) {
        if self.quiet || (self.buf.is_empty() && self.para.is_none() && self.kind() == Kind::Block) {
            return;
        }
        if !self.buf.ends_with(' ') && self.after_inline() {
            self.buf.push(' ');
        }
    }

    /// 段落の中で、何かを出した後か（空白と改行を入れてよいか）
    fn after_inline(&self) -> bool {
        !self.buf.is_empty()
            || self
                .out
                .evs
                .last()
                .is_some_and(|(e, _)| !matches!(e, Event::Start(_) | Event::SoftBreak | Event::HardBreak))
    }

    /// イベント（段落の中の物）
    fn inline_ev(&mut self, e: Event<'static>) {
        if self.quiet {
            return;
        }
        self.ensure_inline();
        self.flush();
        let r = self.here();
        self.out.ev(e, r);
    }

    fn start_inline(&mut self, t: Tag<'static>) {
        self.ensure_inline();
        self.flush();
        let r = self.here();
        self.out.start(t, r);
    }

    fn par_break(&mut self) {
        match self.kind() {
            Kind::Block => self.close_para(),
            _ => self.pending_break = true,
        }
    }

    fn skip_ws(&mut self) {
        let n = self.rest().len() - self.rest().trim_start_matches([' ', '\t']).len();
        self.pos += n;
        if self.rest().starts_with('\n') && !self.rest()[1..].trim_start_matches([' ', '\t']).starts_with('\n') {
            self.pos += 1;
            let n = self.rest().len() - self.rest().trim_start_matches([' ', '\t']).len();
            self.pos += n;
        }
    }

    /// `[…]` があれば読む（中身の範囲）
    fn opt(&mut self) -> Option<Range<usize>> {
        let save = self.pos;
        self.skip_ws();
        if self.peek() != Some('[') {
            self.pos = save;
            return None;
        }
        let r = balanced(self.s, self.pos, self.end, '[', ']');
        self.pos = (r.end + 1).min(self.end);
        Some((r.start + 1).min(r.end)..r.end)
    }

    /// 引数（`{…}` の中か、1 つの文字かコマンド）の範囲
    fn arg(&mut self) -> Range<usize> {
        self.skip_ws();
        match self.peek() {
            Some('{') => {
                let r = balanced(self.s, self.pos, self.end, '{', '}');
                self.pos = (r.end + 1).min(self.end);
                (r.start + 1).min(r.end)..r.end
            }
            Some('\\') => {
                let st = self.pos;
                self.pos += 1;
                let n = self.rest().chars().take_while(char::is_ascii_alphabetic).count().max(1);
                self.pos += self.rest().chars().take(n).map(char::len_utf8).sum::<usize>();
                st..self.pos
            }
            Some(c) => {
                let st = self.pos;
                self.pos += c.len_utf8();
                st..self.pos
            }
            None => self.pos..self.pos,
        }
    }

    fn arg_str(&mut self) -> &'a str {
        let r = self.arg();
        &self.s[r]
    }

    /// 章や節の番号（`2.1`）。まだ無ければ空
    fn sec_num(&self, name: &str) -> String {
        let Some(k) = SECTIONS.iter().position(|s| *s == name) else { return String::new() };
        let first = usize::from(!self.book);
        if k < first || self.secs[first] == 0 {
            return String::new();
        }
        let mut out = String::new();
        for (i, n) in self.secs[first..=k].iter().enumerate() {
            if i > 0 {
                out.push('.');
            }
            match n.checked_sub(1).filter(|n| i == 0 && self.appendix && *n < 26) {
                Some(n) => out.push(char::from(b'A' + n as u8)),
                None => out.push_str(&n.to_string()),
            }
        }
        out
    }

    /// `counter` の次の番号
    fn next(&mut self, counter: &str) -> String {
        let within = match self.within.get(counter) {
            Some(w) => self.sec_num(w),
            None if self.book && matches!(counter, "equation" | "figure" | "table") => self.sec_num("chapter"),
            None => String::new(),
        };
        let n = self.counts.entry((counter.to_string(), within.clone())).or_insert(0);
        *n += 1;
        if within.is_empty() { n.to_string() } else { format!("{within}.{n}") }
    }

    /// 見出し（`star` なら番号と目次は無し）
    fn section(&mut self, name: &str, star: bool, start: usize) {
        let level = match name {
            "part" | "chapter" => 1,
            "section" => 2,
            "subsection" => 3,
            "subsubsection" => 4,
            "paragraph" => 5,
            _ => 6,
        };
        self.opt();
        if self.quiet {
            self.arg();
            return;
        }
        self.close_para();
        let depth = self.secnumdepth.unwrap_or(if self.book { 2 } else { 3 });
        let k = SECTIONS.iter().position(|s| *s == name);
        let mut num = String::new();
        if self.numbered && !star && !self.matter && k.map_or(0, |k| k as isize) <= depth {
            match k {
                Some(k) => {
                    self.secs[k] += 1;
                    self.secs[k + 1..].fill(0);
                    num = self.sec_num(name);
                }
                None => {
                    self.part += 1;
                    num = roman(self.part);
                }
            }
        }
        // 題の中の \label も、この見出しを指す
        let thing = if name == "chapter" { Thing::Chapter } else { Thing::Section };
        let at = self.out.evs.len();
        self.near = at;
        self.cur = (!num.is_empty()).then(|| Label { thing, num: num.clone(), name: String::new(), at });
        let r = start..self.pos;
        self.out.start(heading(level), r.clone());
        if !num.is_empty() {
            self.out.text(format!("{num} "), r.clone());
        }
        let title_at = self.out.evs.len();
        self.arg_inline();
        self.out.end(r.clone());
        let end = self.out.evs.len() - 1;
        if let Some(c) = &mut self.cur {
            c.name = text_of(&self.out.evs[title_at..end]);
        }
        let id = text_of(&self.out.evs[at + 1..end]).trim().to_string();
        let same = self.heads.iter().filter(|h| h.1 == id || h.1.starts_with(&format!("{id}-"))).count();
        let id = if same > 0 { format!("{id}-{}", same + 1) } else { id };
        self.out.evs[at].0 = Event::Start(heading_id(level, id.clone()));
        let toc = self.tocdepth.unwrap_or(if self.book { 2 } else { 3 });
        if !star && k.map_or(-1, |k| k as isize) <= toc {
            let title = self.out.evs[at + 1..end].iter().filter(|e| !matches!(e.0, Event::FootnoteReference(_)));
            self.heads.push((k.map_or(0, |k| k + 1), id, title.cloned().collect()));
        }
    }

    /// 読み終えるまで決まらない文字（番号など）のリンク
    fn later(&mut self, kind: &str, key: &str, dest: String) {
        self.start_inline(link(dest));
        let r = self.here();
        self.out.text(format!("{LATER}{kind}:{key}"), r.clone());
        self.out.end(r);
    }

    /// 文献の参照（`\cite`、`\citet` など）
    fn cite(&mut self, name: &str) {
        let (a, b) = (self.opt(), self.opt());
        let keys: Vec<&str> = self.arg_str().split(',').map(str::trim).filter(|k| !k.is_empty()).collect();
        if self.quiet {
            return;
        }
        for k in &keys {
            if !self.cited.iter().any(|c| c == k) {
                self.cited.push(k.to_string());
            }
        }
        let bare = match name {
            "citeauthor" => Some("author"),
            "citeyear" => Some("year"),
            _ => None,
        };
        if let Some(kind) = bare {
            for (i, k) in keys.iter().enumerate() {
                if i > 0 {
                    self.put(", ");
                }
                self.later(kind, k, format!("#bib:{k}"));
            }
            return;
        }
        // 著者を文の中に書くもの。natbib の \cite は、著者と年の体裁のときだけ
        let textual = matches!(name, "citet" | "textcite");
        let nat = name == "cite" && self.natbib;
        let (who, short) = match (textual, nat) {
            (true, _) => (Some("who"), true),
            (_, true) => (Some("natwho"), true),
            _ => (None, false),
        };
        // 1 つだけなら、括弧ごとリンクにする
        if let ([k], None, None) = (keys.as_slice(), &a, &b) {
            if let Some(w) = who {
                self.mark(w, k);
            }
            self.later(if short { "short1" } else { "cite1" }, k, format!("#bib:{k}"));
            return;
        }
        // 1 つだけなら後ろに、2 つなら前と後ろに添える文字
        let (before, after) = if b.is_some() { (a, b) } else { (None, a) };
        // 括弧は、番号なら全体を、著者と年なら 1 件ずつの年を囲む（\citet は、いつも 1 件ずつ）
        let either = |t: &mut Self, number: &str, year: &str| t.mark("if", &format!("{number}{LATER}{year}"));
        if !textual {
            either(self, "[", if nat { "" } else { "(" });
        }
        for (i, k) in keys.iter().enumerate() {
            if i > 0 {
                either(self, ", ", "; ");
            }
            if let Some(w) = who {
                self.mark(w, k);
            }
            if short {
                either(self, if textual { "[" } else { "" }, "(");
            }
            if let Some(r) = before.clone().filter(|r| i == 0 && !r.is_empty()) {
                self.sub(r, Kind::Inline);
                self.put(" ");
            }
            self.later(if short { "short" } else { "cite" }, k, format!("#bib:{k}"));
            if let Some(r) = after.clone().filter(|r| i + 1 == keys.len() && !r.is_empty()) {
                self.put(", ");
                self.sub(r, Kind::Inline);
            }
            if short {
                either(self, if textual { "]" } else { "" }, ")");
            }
        }
        if !textual {
            either(self, "]", if nat { "" } else { ")" });
        }
    }

    /// 読み終えるまで決まらない文字（リンクにしない）
    fn mark(&mut self, kind: &str, key: &str) {
        self.inline_ev(Event::Text(CowStr::from(format!("{LATER}{kind}:{key}"))));
    }

    /// natbib と biblatex の、括弧と番号の指定（`\usepackage` のオプションと `\setcitestyle`）
    fn cite_options(&mut self, opts: &str) {
        for o in opts.split(',').map(str::trim) {
            match o {
                "numbers" | "super" => self.numbers = true,
                "authoryear" => self.numbers = false,
                "square" => self.round = false,
                "round" => self.round = true,
                _ => {}
            }
        }
    }

    /// `\label` の名前を、`at` のイベントの所の行き先にする
    fn anchor(&mut self, at: usize, id: &str) {
        self.anchors.push((at, id.to_string()));
    }

    /// 後で中身を入れる所（目次、文献）
    fn placeholder(&mut self, kind: &str, start: usize) {
        if self.quiet || self.kind() != Kind::Block {
            return;
        }
        self.close_para();
        self.out.text(format!("{LATER}{kind}:"), start..self.pos);
    }

    /// 画像のパス（`\graphicspath` のフォルダにあれば、それを前に付ける）
    fn image_path(&self, p: &str) -> String {
        let Some(base) = &self.base else { return p.to_string() };
        let found = |dir: &str| {
            ["", ".png", ".jpg", ".jpeg", ".svg", ".gif", ".webp"]
                .iter()
                .any(|e| base.join(format!("{dir}{p}{e}")).is_file())
        };
        if p.contains("://") || found("") {
            return p.to_string();
        }
        match self.images.iter().find(|d| found(d)) {
            Some(d) => format!("{d}{p}"),
            None => p.to_string(),
        }
    }

    /// 文（文献の 1 件など）を、段落の中のイベントにする
    fn inline_evs(s: &str) -> Vec<Ev> {
        let mut t = Tex::new(s);
        t.ctx.push(Ctx { kind: Kind::Inline, depth: 0 });
        t.run(&Stop::Eof);
        t.flush();
        t.out.end_to(0, 0..0);
        t.out.evs
    }

    /// 引いた文献を並べる。番号（`refs`）もここで決める
    fn bibliography(&mut self) -> Vec<(String, Vec<Ev>)> {
        let mut all: Vec<bib::Entry> = Vec::new();
        for p in std::mem::take(&mut self.bibs) {
            all.extend(bib::read(&p));
        }
        let mut used: Vec<bib::Entry> = Vec::new();
        for k in &self.cited {
            if let Some(i) = all.iter().position(|e| e.key == *k) {
                used.push(all.remove(i));
            }
        }
        if self.cite_all {
            used.extend(all);
        }
        let plain = |s: &str| text_of(&Self::inline_evs(s));
        let kind = if self.author_year() || self.style.mark != bib::Mark::AuthorYear {
            self.style.mark
        } else {
            bib::Mark::Number
        };
        let same_as = |e: &bib::Entry| match kind {
            bib::Mark::Number => String::new(),
            bib::Mark::Alpha => e.alpha(plain),
            bib::Mark::AuthorYear => format!("{}, {}", plain(&e.authors()), e.year()),
        };
        if !self.style.unsorted {
            used.sort_by_cached_key(|e| {
                (if kind == bib::Mark::Alpha { same_as(e).to_lowercase() } else { String::new() }, e.sort_key())
            });
        }
        // 印が同じものは、a、b、〜 で分ける
        let marks: Vec<String> = used.iter().map(same_as).collect();
        for (i, e) in used.iter_mut().enumerate().filter(|_| kind != bib::Mark::Number) {
            if marks.iter().filter(|m| **m == marks[i]).count() > 1 {
                let n = marks[..i].iter().filter(|m| **m == marks[i]).count();
                e.suffix = char::from(b'a' + (n % 26) as u8).to_string();
            }
        }
        let mut out = Vec::new();
        for (i, e) in used.into_iter().enumerate() {
            let (authors, year) = (plain(&e.authors()), format!("{}{}", e.year(), e.suffix));
            let mark = match kind {
                bib::Mark::Number => (i + 1).to_string(),
                bib::Mark::Alpha => e.alpha(plain),
                bib::Mark::AuthorYear => {
                    let who = if authors.is_empty() { &e.key } else { &authors };
                    if year.is_empty() { who.clone() } else { format!("{who}, {year}") }
                }
            };
            out.push((e.key.clone(), Self::inline_evs(&e.latex(self.style))));
            self.refs.insert(e.key.clone(), Cited { mark, authors, year });
        }
        out
    }

    /// 文献を、著者と年で引く
    fn author_year(&self) -> bool {
        self.style.mark == bib::Mark::AuthorYear && !self.numbers
    }

    /// 読み終えてから決まる所（番号、文献、目次）を入れて、イベントを返す
    fn finish(mut self) -> Vec<Ev> {
        let bib = if self.bibs.is_empty() { Vec::new() } else { self.bibliography() };
        let mut bib = Some(bib).filter(|b| !b.is_empty());
        // 著者と年で引くか（文書の中の文献は、番号のまま）と、その括弧
        let years = bib.is_some() && self.author_year();
        let (open, close) = if years && self.round { ("(", ")") } else { ("[", "]") };
        let mut anchors = std::mem::take(&mut self.anchors);
        anchors.sort_by_key(|a| a.0);
        let mut anchors = anchors.into_iter().peekable();
        let mut out = Vec::with_capacity(self.out.evs.len());
        let fill = |e: Event<'static>| -> Event<'static> {
            let Event::Text(t) = &e else { return e };
            let Some((kind, key)) = t.strip_prefix(LATER).and_then(|t| t.split_once(':')) else { return e };
            let (label, cited) = (self.labels.get(key), self.refs.get(key));
            let short = |c: &Cited| if years && !c.year.is_empty() { c.year.clone() } else { c.mark.clone() };
            let s = match kind {
                "if" => match key.split_once(LATER) {
                    Some((_, y)) if years => y.replace('(', open).replace(')', close),
                    Some((n, _)) => n.to_string(),
                    None => String::new(),
                },
                "ref" => label.map_or_else(|| format!("[{key}]"), |l| l.num.clone()),
                "eqref" => format!("({})", label.map_or(key, |l| l.num.as_str())),
                "auto" => label.map_or_else(|| format!("[{key}]"), Label::full),
                "name" => {
                    let l = label.filter(|l| !l.name.is_empty());
                    l.map_or_else(|| format!("[{key}]"), |l| l.name.clone())
                }
                "cite" => cited.map_or(key, |c| c.mark.as_str()).to_string(),
                "cite1" => format!("{open}{}{close}", cited.map_or(key, |c| c.mark.as_str())),
                "short" => cited.map_or_else(|| key.to_string(), short),
                "short1" => format!("{open}{}{close}", cited.map_or_else(|| key.to_string(), short)),
                "natwho" if !years => String::new(),
                "author" => cited.map(|c| c.authors.clone()).unwrap_or_else(|| format!("[{key}]")),
                "year" => cited.map(|c| c.year.clone()).unwrap_or_else(|| format!("[{key}]")),
                "who" | "natwho" => {
                    let c = cited.filter(|c| !c.authors.is_empty());
                    c.map(|c| format!("{} ", c.authors)).unwrap_or_default()
                }
                _ => String::new(),
            };
            Event::Text(CowStr::from(s))
        };
        for (i, (e, r)) in std::mem::take(&mut self.out.evs).into_iter().enumerate() {
            while let Some((_, id)) = anchors.next_if(|a| a.0 <= i) {
                out.push((anchor(&id), r.clone()));
            }
            let marker = match &e {
                Event::Text(t) => t.strip_prefix(LATER).unwrap_or(""),
                _ => "",
            };
            match marker {
                "toc:" => {
                    if !self.heads.is_empty() {
                        let heads = self.heads.clone();
                        let toc = contents(tr!("Table of Contents"), heads, r);
                        out.extend(toc.into_iter().map(|(e, r)| (fill(e), r)));
                    }
                }
                "lof:" | "lot:" => {
                    let table = marker == "lot:";
                    let of = self.captions.iter().filter(|c| c.0 == table);
                    let lines: Vec<_> = of.map(|(_, id, evs)| (1, id.clone(), evs.clone())).collect();
                    if !lines.is_empty() {
                        let title = if table { tr!("List of Tables") } else { tr!("List of Figures") };
                        out.extend(contents(title, lines, r).into_iter().map(|(e, r)| (fill(e), r)));
                    }
                }
                "bib:" => {
                    let Some(bib) = bib.take() else { continue };
                    let mut s = Sink::default();
                    s.start(heading(2), r.clone());
                    s.text(tr!("References"), r.clone());
                    s.end(r.clone());
                    s.start(Tag::List(None), r.clone());
                    for (key, evs) in bib {
                        s.start(Tag::Item, r.clone());
                        s.start(link(format!("#cite:{key}")), r.clone());
                        s.text(format!("[{}]", self.refs[&key].mark), r.clone());
                        s.end(r.clone());
                        s.text(" ", r.clone());
                        s.evs.extend(evs.into_iter().map(|(e, _)| (e, r.clone())));
                        s.end(r.clone());
                    }
                    s.end_to(0, r);
                    out.extend(s.evs);
                }
                _ => out.push((fill(e), r)),
            }
        }
        out
    }

    /// 範囲の中を、段落を作らずに読む
    fn sub(&mut self, r: Range<usize>, kind: Kind) {
        let (pos, end) = (self.pos, self.end);
        self.pos = r.start;
        self.end = r.end;
        self.ctx.push(Ctx { kind, depth: self.out.depth() });
        let groups = std::mem::take(&mut self.groups);
        self.run(&Stop::Eof);
        self.flush();
        self.groups = groups;
        self.ctx.pop();
        self.pos = pos;
        self.end = end;
    }

    /// 引数を、段落の中の物として読む
    fn arg_inline(&mut self) {
        let r = self.arg();
        self.sub(r, Kind::Inline);
    }

    /// 段落の中のタグで包んだ引数
    fn wrapped_arg(&mut self, t: Tag<'static>) {
        if self.quiet {
            self.arg();
            return;
        }
        self.start_inline(t);
        let d = self.out.depth();
        self.arg_inline();
        self.flush();
        let r = self.here();
        self.out.end_to(d - 1, r);
    }

    fn run(&mut self, stop: &Stop) {
        while self.pos < self.end {
            let c = self.peek().expect("ある");
            match c {
                '%' => {
                    // 行末と、次の行の頭の空白まで
                    let e = self.rest().find('\n').map_or(self.end, |e| self.pos + e + 1);
                    self.pos = e;
                    let n = self.rest().len() - self.rest().trim_start_matches([' ', '\t']).len();
                    self.pos += n;
                }
                '\\' => {
                    if self.command(stop) {
                        return;
                    }
                }
                '{' => {
                    self.pos += 1;
                    self.groups.push(None);
                }
                '}' => {
                    self.pos += 1;
                    if let Some(g) = self.groups.pop()
                        && let Some(d) = g
                    {
                        self.flush();
                        let r = self.here();
                        self.out.end_to(d, r);
                    }
                }
                '$' => self.math_dollar(),
                '~' => {
                    self.pos += 1;
                    self.put(" ");
                }
                '&' => {
                    self.pos += 1;
                    self.space();
                }
                c if c.is_whitespace() => {
                    let rest = self.rest();
                    let n = rest.len() - rest.trim_start().len();
                    let nl = rest[..n].matches('\n').count();
                    self.pos += n;
                    if nl >= 2 {
                        self.par_break();
                    } else if nl == 1 && !self.quiet && self.after_inline() {
                        // 改行（日本語の間は詰める。描くときに決める）
                        self.flush();
                        let r = self.here();
                        self.out.ev(Event::SoftBreak, r);
                    } else {
                        self.space();
                    }
                }
                _ => {
                    let rest = self.rest();
                    for (from, to) in
                        [("---", "—"), ("--", "–"), ("``", "“"), ("''", "”"), ("`", "‘"), ("!`", "¡"), ("?`", "¿")]
                    {
                        if rest.starts_with(from) {
                            self.pos += from.len();
                            self.put(to);
                            break;
                        }
                    }
                    if self.rest().as_ptr() == rest.as_ptr() {
                        // 次の特別な文字まで
                        let n = rest
                            .find(|x: char| {
                                matches!(x, '\\' | '{' | '}' | '$' | '%' | '~' | '&' | '-' | '`' | '\'' | '!' | '?')
                                    || x.is_whitespace()
                            })
                            .unwrap_or(rest.len())
                            .max(c.len_utf8());
                        self.pos += n;
                        self.put(&rest[..n]);
                    }
                }
            }
        }
    }

    /// コマンド（`\` の所）。読むのを止めるなら true
    fn command(&mut self, stop: &Stop) -> bool {
        let start = self.pos;
        self.pos += 1;
        let Some(c) = self.peek() else { return false };
        if !c.is_ascii_alphabetic() {
            self.pos += c.len_utf8();
            match c {
                '\\' => {
                    if self.peek() == Some('*') {
                        self.pos += 1;
                    }
                    self.opt();
                    if self.kind() == Kind::Block && self.para.is_none() {
                        return false;
                    }
                    let t = self.buf.trim_end().len();
                    self.buf.truncate(t);
                    self.inline_ev(Event::HardBreak);
                }
                '[' => self.display_math_until("\\]", start, Number::No),
                '(' => {
                    let e = self.rest().find("\\)").map_or(self.end, |e| self.pos + e);
                    let m = math_text(&self.s[self.pos..e]);
                    self.pos = (e + 2).min(self.end);
                    self.inline_ev(Event::InlineMath(CowStr::from(m)));
                }
                ' ' | '\n' | ',' | ';' | ':' | '>' => self.put(" "),
                '!' | '@' | '/' | '-' | ')' | ']' => {}
                '%' | '&' | '$' | '#' | '_' | '{' | '}' => self.put(&c.to_string()),
                '\'' | '`' | '^' | '"' | '~' | '=' | '.' => {
                    let base = self.arg_str();
                    self.put(&accent(c, base));
                }
                _ => self.put(&c.to_string()),
            }
            return false;
        }
        let n = self.rest().chars().take_while(char::is_ascii_alphabetic).count();
        let mut name = self.rest()[..n].to_string();
        self.pos += n;
        if self.peek() == Some('*') {
            self.pos += 1;
            name.push('*');
        }
        let base = name.trim_end_matches('*');
        // 文字を出すコマンドの後ろの空白は、TeX と同じく読み飛ばす
        let after_ws = |t: &mut Self| {
            let n = t.rest().len() - t.rest().trim_start_matches([' ', '\t']).len();
            t.pos += n;
        };
        match base {
            "begin" => {
                let env = self.arg_str().trim().to_string();
                self.begin_env(&env, start);
            }
            "end" => {
                let env = self.arg_str().trim().to_string();
                if env == "document" {
                    self.pos = self.end;
                    return true;
                }
                if matches!(stop, Stop::Env(e) if *e == env) {
                    return true;
                }
            }
            "item" => self.item(),
            "bibitem" => {
                let own = self.opt().map(|r| plain(&self.s[r]));
                let key = self.arg_str().trim().to_string();
                self.item();
                if self.quiet {
                    return false;
                }
                // natbib の \bibitem[Knuth(1984)]{…} は、番号にして、著者と年を覚える
                let (own, who) = match own.as_deref().and_then(|o| o.split_once('(')) {
                    Some((a, y)) => (None, (a.trim().to_string(), y.split(')').next().unwrap_or("").to_string())),
                    None => (own, Default::default()),
                };
                let n = self.counts.entry(("bibitem".into(), String::new())).or_insert(0);
                *n += 1;
                let mark = own.unwrap_or_else(|| n.to_string());
                self.start_inline(link(format!("#cite:{key}")));
                let r = self.here();
                self.out.text(format!("[{mark}]"), r.clone());
                self.out.end(r);
                self.put(" ");
                self.skip_ws();
                self.refs.insert(key, Cited { mark, authors: who.0, year: who.1 });
            }
            "part" | "chapter" | "section" | "subsection" | "subsubsection" | "paragraph" | "subparagraph" => {
                self.section(base, name.ends_with('*'), start);
            }
            "documentclass" => {
                self.opt();
                let c = self.arg_str();
                self.book |= c.contains("book") || c.contains("report");
            }
            "appendix" => {
                self.appendix = true;
                self.secs = [0; 6];
                after_ws(self);
            }
            "frontmatter" | "backmatter" | "mainmatter" => {
                self.matter = base != "mainmatter";
                after_ws(self);
            }
            "setcounter" => {
                let (c, n) = (self.arg_str().trim(), self.arg_str().trim());
                if let Ok(n) = n.parse::<isize>() {
                    match c {
                        "secnumdepth" => self.secnumdepth = Some(n),
                        "tocdepth" => self.tocdepth = Some(n),
                        _ => {
                            if let Some(k) = SECTIONS.iter().position(|s| *s == c) {
                                self.secs[k] = usize::try_from(n).unwrap_or(0);
                            }
                        }
                    }
                }
            }
            "numberwithin" | "counterwithin" => {
                self.opt();
                let (c, w) = (self.arg_str().trim(), self.arg_str().trim());
                self.within.insert(c.to_string(), w.to_string());
            }
            "label" => {
                let k = self.arg_str().trim().to_string();
                if !self.quiet {
                    self.anchor(self.cur.as_ref().map_or(self.near, |c| c.at), &k);
                }
                if let Some(c) = self.cur.clone().filter(|_| !self.quiet) {
                    self.labels.insert(k, c);
                }
                after_ws(self);
            }
            "tableofcontents" | "listoffigures" | "listoftables" => {
                let kind = match base {
                    "tableofcontents" => "toc",
                    "listoffigures" => "lof",
                    _ => "lot",
                };
                self.placeholder(kind, start);
                after_ws(self);
            }
            "bibliography" | "addbibresource" => {
                self.opt();
                let files = bib::files(self.arg_str(), self.base.as_deref());
                self.bibs.extend(files);
                if base == "bibliography" {
                    self.placeholder("bib", start);
                }
                after_ws(self);
            }
            "printbibliography" => {
                self.opt();
                self.placeholder("bib", start);
                after_ws(self);
            }
            "bibliographystyle" => {
                self.style = bib::Style::named(self.arg_str());
                after_ws(self);
            }
            "usepackage" => {
                let o = self.opt().map(|r| self.s[r].replace(' ', ""));
                let o = o.unwrap_or_default();
                match self.arg_str().trim() {
                    "natbib" => {
                        (self.natbib, self.round) = (true, true);
                        self.cite_options(&o);
                    }
                    "biblatex" => {
                        self.round = true;
                        for (k, v) in o.split(',').filter_map(|kv| kv.split_once('=')) {
                            match k {
                                "style" => self.style = bib::Style::named(v),
                                "citestyle" => self.style.mark = bib::Style::named(v).mark,
                                "sorting" => self.style.unsorted = v == "none",
                                _ => {}
                            }
                        }
                    }
                    _ => {}
                }
                self.opt();
            }
            "setcitestyle" => {
                let o = self.arg_str();
                self.cite_options(o);
            }
            "nocite" => {
                for k in self.arg_str().split(',').map(str::trim) {
                    if k == "*" {
                        self.cite_all = true;
                    } else if !self.cited.iter().any(|c| c == k) {
                        self.cited.push(k.to_string());
                    }
                }
                after_ws(self);
            }
            "graphicspath" => {
                let dirs = self.arg();
                self.images =
                    self.s[dirs].split(['{', '}']).map(str::trim).filter(|d| !d.is_empty()).map(String::from).collect();
            }
            "title" => self.title = Some(self.arg()),
            "author" => self.author = Some(self.arg()),
            "date" => self.date = Some(self.arg()),
            "maketitle" => self.maketitle(start),
            "textbf" | "mathbf" => self.wrapped_arg(Tag::Strong),
            "textit" | "emph" | "textsl" | "underline" | "uline" | "mathit" => self.wrapped_arg(Tag::Emphasis),
            "sout" | "st" | "xout" => self.wrapped_arg(Tag::Strikethrough),
            "textsuperscript" => self.wrapped_arg(Tag::Superscript),
            "textsubscript" => self.wrapped_arg(Tag::Subscript),
            "texttt" | "path" => {
                let t = plain(self.arg_str());
                self.inline_ev(Event::Code(CowStr::from(t)));
            }
            "verb" => {
                let Some(d) = self.peek() else { return false };
                self.pos += d.len_utf8();
                let e = self.rest().find(d).map_or(self.end, |e| self.pos + e);
                let t = self.s[self.pos..e].to_string();
                self.pos = (e + d.len_utf8()).min(self.end);
                self.inline_ev(Event::Code(CowStr::from(t)));
            }
            "bfseries" | "bf" | "itshape" | "it" | "em" | "slshape" | "sl" => {
                if self.quiet {
                    return false;
                }
                self.start_inline(if matches!(base, "bfseries" | "bf") { Tag::Strong } else { Tag::Emphasis });
                let d = self.out.depth() - 1;
                if let Some(g) = self.groups.last_mut() {
                    g.get_or_insert(d);
                }
                after_ws(self);
            }
            "footnote" | "thanks" | "footnotetext" => {
                self.opt();
                let r = self.arg();
                if self.quiet && base != "thanks" {
                    return false;
                }
                self.footnote(r);
            }
            "url" | "nolinkurl" => {
                let u = self.arg_str().to_string();
                self.start_inline(link(latex_url(&u)));
                let r = self.here();
                self.out.text(u, r.clone());
                self.out.end(r);
            }
            "href" => {
                let u = self.arg_str().to_string();
                self.wrapped_arg(link(latex_url(&u)));
            }
            "cite" | "citep" | "citet" | "parencite" | "textcite" | "autocite" | "footcite" | "citeauthor"
            | "citeyear" => self.cite(base),
            "ref" | "pageref" | "autoref" | "cref" | "Cref" | "nameref" | "vref" | "eqref" => {
                let keys = self.arg_str();
                if self.quiet {
                    return false;
                }
                let kind = match base {
                    "autoref" | "cref" | "Cref" => "auto",
                    "nameref" => "name",
                    "eqref" => "eqref",
                    // ページは無いので、ラベルのまま
                    "pageref" => "page",
                    _ => "ref",
                };
                for (i, k) in keys.split(',').map(str::trim).enumerate() {
                    if i > 0 {
                        self.put(", ");
                    }
                    if kind == "page" {
                        self.start_inline(link(latex_ref(k)));
                        let r = self.here();
                        self.out.text(format!("[{k}]"), r.clone());
                        self.out.end(r);
                    } else {
                        self.later(kind, k, latex_ref(k));
                    }
                }
            }
            "includegraphics" => {
                self.opt();
                let p = self.arg_str().trim().to_string();
                if self.quiet {
                    return false;
                }
                let alt = p.rsplit('/').next().unwrap_or(&p).to_string();
                self.start_inline(image(self.image_path(&p)));
                let r = self.here();
                self.out.text(alt, r.clone());
                self.out.end(r);
            }
            "caption" | "captionof" => {
                let of = if base == "captionof" { self.arg_str().trim() } else { "" };
                let short = self.opt();
                let r = self.arg();
                if self.quiet || self.s[r.clone()].trim().is_empty() {
                    return false;
                }
                self.close_para();
                let float = match of {
                    "table" => "table",
                    "" => self.floats.last().copied().unwrap_or("figure"),
                    _ => "figure",
                };
                let begin = self.out.evs.len();
                self.near = begin;
                let mut num = None;
                let label = match float {
                    "sub" => String::new(),
                    // \caption* は番号を付けない
                    _ if name.ends_with('*') => String::new(),
                    _ if self.numbered => {
                        let n = self.next(float);
                        let (thing, label) = if float == "table" {
                            (Thing::Table, tr!("Table {n}: ", n))
                        } else {
                            (Thing::Figure, tr!("Figure {n}: ", n))
                        };
                        num = Some(n.clone());
                        self.cur = Some(Label { thing, num: n, name: plain(&self.s[r.clone()]), at: begin });
                        label
                    }
                    "table" => tr!("Table: "),
                    _ => tr!("Figure: "),
                };
                let at = start..self.pos;
                self.out.start(Tag::Paragraph, at.clone());
                self.out.start(Tag::Emphasis, at.clone());
                self.out.text(label, at.clone());
                let title = self.out.evs.len();
                self.sub(r, Kind::Inline);
                let title: Vec<Ev> = match short.filter(|s| !s.is_empty()) {
                    // 一覧に出す短い題
                    Some(s) => {
                        let saved = std::mem::take(&mut self.out);
                        self.sub(s, Kind::Inline);
                        std::mem::replace(&mut self.out, saved).evs
                    }
                    None => self.out.evs[title..].to_vec(),
                };
                self.out.end(at.clone());
                self.out.end(at.clone());
                if float != "sub" && !name.ends_with('*') {
                    let table = float == "table";
                    let id = format!("{float}:{}", self.captions.iter().filter(|c| c.0 == table).count() + 1);
                    self.anchor(begin, &id);
                    let mut line = Sink::default();
                    line.text(num.map(|n| format!("{n} ")).unwrap_or_default(), at);
                    line.evs.extend(title.into_iter().filter(|e| !matches!(e.0, Event::FootnoteReference(_))));
                    self.captions.push((table, id, line.evs));
                }
            }
            "par" => self.par_break(),
            "newline" | "linebreak" => self.inline_ev(Event::HardBreak),
            "input" | "include" | "subfile" | "import" => {
                let p = self.arg_str().trim().to_string();
                if !self.quiet {
                    self.close_para();
                    self.inline_ev(Event::InlineHtml(CowStr::from(format!("[input: {p}]"))));
                    self.close_para();
                }
            }
            "textcolor" | "colorbox" | "highlight" => {
                self.arg();
                self.arg_inline();
            }
            "multicolumn" | "multirow" => {
                self.arg();
                self.opt();
                self.arg();
                self.arg_inline();
            }
            "newcommand" | "renewcommand" | "providecommand" | "DeclareRobustCommand" => {
                self.arg();
                self.opt();
                self.opt();
                self.arg();
            }
            "newtheorem" => {
                let env = self.arg_str().trim().to_string();
                let shared = self.opt().map(|r| self.s[r].trim().to_string());
                let title = plain(self.arg_str()).trim().to_string();
                if let Some(w) = self.opt() {
                    self.within.insert(env.clone(), self.s[w].trim().to_string());
                }
                // 番号を分け合う相手が、さらに分け合っていれば、その元
                let counter = shared.map_or_else(
                    || env.clone(),
                    |c| self.theorems.get(&c).and_then(|t| t.counter.clone()).unwrap_or(c),
                );
                let counter = (!name.ends_with('*')).then_some(counter);
                self.theorems.insert(env, Theorem { title, counter });
            }
            "newenvironment" | "renewenvironment" => {
                self.arg();
                self.opt();
                self.opt();
                self.arg();
                self.arg();
            }
            "def" => {
                // \def\name#1{…}
                let e = self.rest().find('{').map_or(self.end, |e| self.pos + e);
                self.pos = e;
                self.arg();
            }
            "today" => {
                self.put(&tr!("(today)"));
                after_ws(self);
            }
            "and" => {
                let t = self.buf.trim_end().len();
                self.buf.truncate(t);
                self.put(", ");
                after_ws(self);
            }
            _ => {
                if let Some(t) = symbol(base) {
                    self.put(t);
                    after_ws(self);
                } else if let Some(n) = skip_args(base) {
                    self.opt();
                    for _ in 0..n {
                        self.arg();
                    }
                    self.opt();
                    after_ws(self);
                } else if let Some(t) = letter(base) {
                    self.put(t);
                    after_ws(self);
                } else {
                    // 知らないコマンド: {…} があれば中身を出す
                    self.opt();
                    let save = self.pos;
                    self.skip_ws();
                    if self.peek() == Some('{') {
                        self.arg_inline();
                    } else {
                        self.pos = save;
                        after_ws(self);
                    }
                }
            }
        }
        false
    }

    fn footnote(&mut self, r: Range<usize>) {
        if self.quiet {
            return;
        }
        self.ensure_inline();
        self.flush();
        let saved_out = std::mem::take(&mut self.out);
        let saved_para = self.para.take();
        let n = (self.notes.len() + 1).to_string();
        let at = saved_out.evs.len();
        let cur = self.cur.replace(Label { thing: Thing::Plain, num: n, name: String::new(), at });
        self.sub(r, Kind::Inline);
        self.cur = cur;
        let evs = std::mem::replace(&mut self.out, saved_out).evs;
        self.para = saved_para;
        self.notes.push(evs);
        let n = self.notes.len();
        let at = self.here();
        self.out.ev(Event::FootnoteReference(CowStr::from(n.to_string())), at);
    }

    fn footnotes(&mut self) {
        let end = self.s.len();
        for (n, evs) in std::mem::take(&mut self.notes).into_iter().enumerate() {
            self.out.start(Tag::FootnoteDefinition(CowStr::from((n + 1).to_string())), end..end);
            self.out.evs.extend(evs);
            self.out.end(end..end);
        }
    }

    fn maketitle(&mut self, start: usize) {
        let r = start..self.pos;
        self.close_para();
        if let Some(t) = self.title.clone() {
            self.out.start(heading(1), r.clone());
            self.sub(t, Kind::Inline);
            self.out.end(r.clone());
        }
        for part in [self.author.clone(), self.date.clone()].into_iter().flatten() {
            if self.s[part.clone()].trim().is_empty() {
                continue;
            }
            self.out.start(Tag::Paragraph, r.clone());
            self.out.start(Tag::Emphasis, r.clone());
            self.sub(part, Kind::Inline);
            self.out.end(r.clone());
            self.out.end(r.clone());
        }
    }

    /// リストの項目（前の項目を閉じる）
    fn item(&mut self) {
        let label = self.opt();
        if self.quiet {
            return;
        }
        self.pending_break = false;
        // 前の項目を閉じる
        if self.kind() == Kind::Item {
            self.flush();
            let c = self.ctx.pop().expect("ある");
            let r = self.here();
            self.out.end_to(c.depth, r);
        }
        self.close_para();
        let r = self.here();
        let desc = matches!(self.kind(), Kind::List { desc: true });
        if !matches!(self.kind(), Kind::List { .. }) {
            // リストの外の \item は、ふつうの段落にする
            if let Some(l) = label {
                self.put(&self.s[l]);
                self.space();
            }
            return;
        }
        let depth = self.out.depth();
        if let Some(Some(n)) = self.items.last_mut() {
            // 参照では、囲んでいるリストの番号とつなぐ
            let num = match &label {
                Some(l) => plain(&self.s[l.clone()]),
                None => {
                    *n += 1;
                    let nums: Vec<String> = self.items.iter().flatten().map(usize::to_string).collect();
                    nums.join(".")
                }
            };
            self.cur = Some(Label { thing: Thing::Plain, num, name: String::new(), at: self.out.evs.len() });
        }
        if desc {
            self.out.start(Tag::DefinitionListTitle, r.clone());
            if let Some(l) = label {
                self.sub(l, Kind::Inline);
            }
            self.out.end(r.clone());
            self.out.start(Tag::DefinitionListDefinition, r);
        } else {
            self.out.start(Tag::Item, r);
            if let Some(l) = label {
                self.sub(l, Kind::Inline);
                self.buf.push(' ');
            }
        }
        self.ctx.push(Ctx { kind: Kind::Item, depth });
        self.skip_ws();
    }

    fn begin_env(&mut self, env: &str, start: usize) {
        // 環境の中で付いた番号は、外の \label からは見えない
        let cur = (env != "document").then(|| self.cur.clone());
        self.env(env, start);
        if let Some(c) = cur {
            self.cur = c;
        }
    }

    fn env(&mut self, env: &str, start: usize) {
        let name = env.trim_end_matches('*');
        match name {
            "document" => {
                self.quiet = false;
                self.close_para();
            }
            "itemize" | "enumerate" | "description" | "compactitem" | "compactenum" | "inparaenum" | "list"
            | "thebibliography" => {
                if name == "list" {
                    self.arg();
                    self.arg();
                }
                if name == "thebibliography" {
                    self.arg();
                    if !self.quiet {
                        self.close_para();
                        let r = start..self.pos;
                        self.out.start(heading(2), r.clone());
                        self.out.text(tr!("References"), r.clone());
                        self.out.end(r);
                    }
                }
                self.opt();
                if self.quiet {
                    self.run(&Stop::Env(env.to_string()));
                    return;
                }
                self.close_para();
                let desc = name == "description";
                let r = start..self.pos;
                let depth = self.out.depth();
                self.out.start(
                    if desc {
                        Tag::DefinitionList
                    } else {
                        Tag::List(matches!(name, "enumerate" | "compactenum" | "inparaenum").then_some(1))
                    },
                    r,
                );
                self.ctx.push(Ctx { kind: Kind::List { desc }, depth });
                self.items.push(matches!(name, "enumerate" | "compactenum" | "inparaenum").then_some(0));
                self.run(&Stop::Env(env.to_string()));
                self.items.pop();
                self.flush();
                // 開いている項目ごと閉じる
                while self.ctx.last().is_some_and(|c| c.depth > depth || c.kind == Kind::Item) {
                    self.ctx.pop();
                }
                self.ctx.pop();
                let r = self.here();
                self.para = None;
                self.out.end_to(depth, r);
            }
            "quote" | "quotation" | "verse" | "abstract" | "shaded" | "framed" | "mdframed" | "tcolorbox" => {
                self.opt();
                if self.quiet {
                    self.run(&Stop::Env(env.to_string()));
                    return;
                }
                self.close_para();
                let r = start..self.pos;
                let depth = self.out.depth();
                self.out.start(Tag::BlockQuote(None), r.clone());
                if name == "abstract" {
                    self.out.para_with("Abstract", Some(Tag::Strong), r);
                }
                self.ctx.push(Ctx { kind: Kind::Block, depth });
                self.run(&Stop::Env(env.to_string()));
                self.close_para();
                self.ctx.pop();
                let r = self.here();
                self.out.end_to(depth, r);
            }
            "verbatim" | "Verbatim" | "lstlisting" | "minted" | "alltt" | "BVerbatim" | "comment" | "filecontents" => {
                let mut lang = String::new();
                if let Some(o) = self.opt() {
                    // [language=Python]
                    if let Some(l) = self.s[o].split(',').find_map(|kv| kv.trim().strip_prefix("language=")) {
                        lang = l.trim().trim_matches(['{', '}']).to_string();
                    }
                }
                if name == "minted" {
                    lang = self.arg_str().trim().to_string();
                }
                if name == "filecontents" {
                    self.arg();
                }
                let close = format!("\\end{{{env}}}");
                let body_end = self.rest().find(&close).map_or(self.end, |e| self.pos + e);
                let mut body_start = self.pos;
                if let Some(nl) = self.s[body_start..body_end].find('\n')
                    && self.s[body_start..body_start + nl].trim().is_empty()
                {
                    body_start += nl + 1;
                }
                self.pos = (body_end + close.len()).min(self.end);
                if self.quiet || name == "comment" {
                    return;
                }
                self.close_para();
                let body = &self.s[body_start..body_end];
                let body = body.strip_suffix('\n').unwrap_or(body);
                let mut lines = Vec::new();
                let mut at = body_start;
                for l in body.split('\n') {
                    lines.push((l.trim_end_matches('\r'), at));
                    at += l.len() + 1;
                }
                let lang = lang.to_ascii_lowercase();
                self.out.code(&lang, lines, start..self.pos);
            }
            "equation" | "align" | "gather" | "multline" | "flalign" | "alignat" | "eqnarray" | "displaymath"
            | "math" | "dmath" => {
                if name == "alignat" {
                    self.arg();
                }
                let close = format!("\\end{{{env}}}");
                let number = match name {
                    _ if env.ends_with('*') || !self.numbered => Number::No,
                    "displaymath" | "math" => Number::No,
                    "equation" | "multline" | "dmath" => Number::One,
                    _ => Number::Rows,
                };
                self.display_math_until(&close, start, number);
            }
            "tabular" | "tabularx" | "tabulary" | "longtable" | "tabu" | "array" | "supertabular" => {
                if matches!(name, "tabularx" | "tabulary") {
                    self.arg();
                }
                self.opt();
                let spec = self.arg_str().to_string();
                self.table(env, &spec, start);
            }
            "figure" | "table" | "wrapfigure" | "subfigure" | "SCfigure" | "minipage" => {
                self.opt();
                if name == "wrapfigure" {
                    self.arg();
                }
                if matches!(name, "minipage" | "subfigure") {
                    self.opt();
                    self.arg();
                }
                self.close_para();
                let float = match name {
                    "table" => "table",
                    "subfigure" => "sub",
                    "minipage" => self.floats.last().copied().unwrap_or("figure"),
                    _ => "figure",
                };
                self.floats.push(float);
                let cur = self.cur.clone();
                self.run(&Stop::Env(env.to_string()));
                self.floats.pop();
                // minipage の中の \caption は、囲んでいる図の \label からも見える
                if name != "minipage" {
                    self.cur = cur;
                }
                self.close_para();
            }
            _ => {
                let own = self.theorems.get(env).map(|t| (t.title.clone(), t.counter.clone()));
                let counter = own.as_ref().and_then(|t| t.1.clone()).filter(|_| self.numbered && !self.quiet);
                let title = own.map(|t| t.0).or_else(|| theorem_title(name).map(str::to_string));
                let Some(title) = title.filter(|_| !self.quiet) else {
                    // 知らない環境: 中身を出す
                    self.opt();
                    self.run(&Stop::Env(env.to_string()));
                    return;
                };
                // 定理など: 見出しを太字（証明は斜体）にして、同じ段落に続ける
                let note = self.opt().map(|r| plain(&self.s[r]));
                let mut title = title;
                self.close_para();
                if let Some(c) = counter {
                    let num = self.next(&c);
                    let thing = Thing::Theorem(title.clone());
                    title = format!("{title} {num}");
                    self.cur =
                        Some(Label { thing, num, name: note.clone().unwrap_or_default(), at: self.out.evs.len() });
                }
                let proof = name == "proof";
                self.start_inline(if proof { Tag::Emphasis } else { Tag::Strong });
                let label = match note {
                    Some(n) if proof => format!("{n}."),
                    Some(n) => format!("{title} ({n})."),
                    None => format!("{title}."),
                };
                self.buf.push_str(&label);
                self.flush();
                let r = self.here();
                self.out.end(r);
                self.buf.push(' ');
                self.skip_ws();
                self.run(&Stop::Env(env.to_string()));
                if proof {
                    self.put(" ∎");
                }
                self.close_para();
            }
        }
    }

    /// `$…$` と `$$…$$`
    fn math_dollar(&mut self) {
        let start = self.pos;
        if self.rest().starts_with("$$") {
            self.pos += 2;
            self.display_math_until("$$", start, Number::No);
            return;
        }
        self.pos += 1;
        let mut e = self.pos;
        let b = self.s.as_bytes();
        while e < self.end && !(b[e] == b'$' && b[e - 1] != b'\\') {
            e += 1;
        }
        let m = math_text(&self.s[self.pos..e]);
        self.pos = (e + 1).min(self.end);
        self.inline_ev(Event::InlineMath(CowStr::from(m)));
    }

    /// 別の行の数式（`close` まで）。コードブロックの形で出す
    fn display_math_until(&mut self, close: &str, start: usize, number: Number) {
        let e = self.rest().find(close).map_or(self.end, |e| self.pos + e);
        let src = &self.s[self.pos..e];
        self.pos = (e + close.len()).min(self.end);
        if self.quiet {
            return;
        }
        if self.kind() == Kind::Block {
            self.close_para();
        }
        let m = math_text(&self.number_math(src, number));
        if self.kind() != Kind::Block {
            // リストの項目などの中: 段落の中の数式にする
            self.inline_ev(Event::InlineMath(CowStr::from(m.replace('\n', "  "))));
            return;
        }
        let r = start..self.pos;
        let lines: Vec<(&str, usize)> = m.lines().map(|l| (l, start)).collect();
        self.out.code("", lines, r);
    }

    /// 別の行の数式に、番号（`\tag{…}` の形）を付ける。`\label` もここで覚える
    fn number_math(&mut self, src: &str, number: Number) -> String {
        if number == Number::No {
            return src.to_string();
        }
        static LABEL: LazyLock<regex::Regex> =
            LazyLock::new(|| regex::Regex::new(r"\\(label|tag)\*?\s*\{([^{}]*)\}").expect("正しい"));
        let rows = if number == Number::Rows { math_rows(src) } else { vec![src] };
        let mut out = Vec::new();
        for row in rows {
            if row.trim().is_empty() {
                continue;
            }
            let find = |k: &str| LABEL.captures_iter(row).find(|c| &c[1] == k).map(|c| c[2].trim().to_string());
            let (key, tag) = (find("label"), find("tag"));
            let off = row.contains("\\notag") || row.contains("\\nonumber");
            let num = match &tag {
                Some(t) => plain(t),
                None if off => String::new(),
                None => self.next("equation"),
            };
            if let Some(k) = key.filter(|_| !num.is_empty()) {
                let at = self.out.evs.len();
                self.anchor(at, &k);
                self.labels.insert(k, Label { thing: Thing::Equation, num: num.clone(), name: String::new(), at });
            }
            let add = if tag.is_none() && !num.is_empty() { format!("\n\\tag{{{num}}}") } else { String::new() };
            out.push(format!("{row}{add}"));
        }
        out.join("\\\\")
    }

    /// 表のセルの結合（`\multicolumn{2}{c}{…}`、`\multirow{2}{*}{…}`）
    fn cell_span(&self, cell: &str) -> Span {
        let t = cell.trim_start();
        let mut p = Tex::new(t);
        let mut span = Span::default();
        for (name, rows) in [("\\multicolumn", false), ("\\multirow", true)] {
            if !t.starts_with(name) {
                continue;
            }
            p.pos = name.len();
            if p.peek() == Some('*') {
                p.pos += 1;
            }
            p.opt();
            let n = p.arg_str().trim().trim_start_matches('-').parse::<usize>().unwrap_or(1).clamp(1, 200);
            if rows {
                span.rows = n;
            } else {
                span.cols = n;
                span.align = col_aligns(p.arg_str()).first().copied().filter(|a| *a != Alignment::None);
            }
        }
        span
    }

    /// 表（`\\` で行、`&` でセルに分ける。罫線のコマンドは除く）
    fn table(&mut self, env: &str, spec: &str, start: usize) {
        let close = format!("\\end{{{env}}}");
        let body_end = find_env_end(self.s, self.pos, self.end, env).unwrap_or(self.end);
        let body = self.pos..body_end;
        self.pos = (body_end + close.len()).min(self.end);
        if self.quiet {
            return;
        }
        self.close_para();
        // 行（範囲）と、その後ろに罫線があるか
        let mut rows: Vec<(Vec<Range<usize>>, bool)> = Vec::new();
        let mut rule_after_first = false;
        for (k, row) in split_top(self.s, body.clone(), "\\\\").into_iter().enumerate() {
            let (row, rules) = strip_rules(self.s, row);
            if k == 1 && rules.0 {
                rule_after_first = true;
            }
            if k == 0 && rules.1 {
                rule_after_first = true;
            }
            let cells = split_top(self.s, row, "&");
            if cells.len() == 1 && self.s[cells[0].clone()].trim().is_empty() {
                continue;
            }
            rows.push((cells, false));
        }
        let aligns = col_aligns(spec);
        // セルと、その結合。上の行から延びたセルの下の、空のセルは除く
        let mut below: Vec<usize> = Vec::new();
        let mut spans: Vec<Vec<(Range<usize>, Span)>> = Vec::new();
        for (cells, _) in rows {
            let mut line = Vec::new();
            let mut col = 0;
            for c in cells {
                let span = self.cell_span(&self.s[c.clone()]);
                if below.len() < col + span.cols {
                    below.resize(col + span.cols, 0);
                }
                if below[col] > 0 && self.s[c.clone()].trim().is_empty() {
                    below[col] -= 1;
                } else {
                    below[col..col + span.cols].fill(span.rows - 1);
                    line.push((c, span));
                }
                col += span.cols;
            }
            spans.push(line);
        }
        let ncols = below.len().max(aligns.len()).max(1);
        let mut aligns = aligns;
        aligns.resize(ncols, Alignment::None);
        let r = start..self.pos;
        self.out.start(Tag::Table(aligns), r.clone());
        for (k, cells) in spans.into_iter().enumerate() {
            let rr = cells.first().map_or(r.clone(), |c| c.0.start..c.0.start);
            let head = k == 0 && rule_after_first;
            self.out.start(if head { Tag::TableHead } else { Tag::TableRow }, rr.clone());
            for (c, span) in cells {
                self.out.start(Tag::TableCell, rr.clone());
                if span != Span::default() {
                    self.out.ev(span.event(), rr.clone());
                }
                self.sub(c, Kind::Inline);
                self.out.end(rr.clone());
            }
            self.out.end(rr);
        }
        self.out.end(r);
    }
}

/// `open` から対の `close` まで（入れ子を見る。`\{` は数えない）。中身の範囲（`open` の位置から `close` の位置）
pub(super) fn balanced(s: &str, at: usize, end: usize, open: char, close: char) -> Range<usize> {
    let b = s.as_bytes();
    let mut depth = 0;
    let mut i = at;
    while i < end {
        let c = b[i];
        if c == b'\\' {
            i += 2;
            continue;
        }
        if c == open as u8 {
            depth += 1;
        } else if c == close as u8 {
            depth -= 1;
            if depth == 0 {
                return at..i;
            }
        }
        i += 1;
    }
    at..end
}

/// `\end{env}` の位置（同じ名前の入れ子を見る）
fn find_env_end(s: &str, from: usize, end: usize, env: &str) -> Option<usize> {
    let (open, close) = (format!("\\begin{{{env}}}"), format!("\\end{{{env}}}"));
    let mut depth = 0;
    let mut i = from;
    while i < end {
        let rest = &s[i..end];
        let o = rest.find(&open);
        let c = rest.find(&close)?;
        match o {
            Some(o) if o < c => {
                depth += 1;
                i += o + open.len();
            }
            _ => {
                if depth == 0 {
                    return Some(i + c);
                }
                depth -= 1;
                i += c + close.len();
            }
        }
    }
    None
}

/// 中括弧の外の `sep` で分ける
fn split_top(s: &str, r: Range<usize>, sep: &str) -> Vec<Range<usize>> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut i = r.start;
    let mut from = r.start;
    while i < r.end {
        if b[i..r.end].starts_with(sep.as_bytes()) && depth == 0 {
            out.push(from..i);
            i += sep.len();
            from = i;
            continue;
        }
        match b[i] {
            b'\\' if sep != "\\\\" || !b[i..].starts_with(b"\\\\") => {
                i += 2;
                continue;
            }
            b'{' => depth += 1,
            b'}' => depth -= 1,
            b'%' => {
                let e = b[i..r.end].iter().position(|&x| x == b'\n').map_or(r.end, |e| i + e);
                i = e;
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    out.push(from..r.end);
    out
}

/// 行の前と後ろの罫線のコマンドを除く（前に罫線があったか、後ろにあったか）
fn strip_rules(s: &str, mut r: Range<usize>) -> (Range<usize>, (bool, bool)) {
    const RULES: [&str; 10] = [
        "\\hline",
        "\\toprule",
        "\\midrule",
        "\\bottomrule",
        "\\cline",
        "\\cmidrule",
        "\\endhead",
        "\\endfirsthead",
        "\\endfoot",
        "\\endlastfoot",
    ];
    let mut before = false;
    loop {
        let t = &s[r.clone()];
        let lead = t.len() - t.trim_start().len();
        r.start += lead;
        let t = &s[r.clone()];
        if t.starts_with('%') {
            r.start += t.find('\n').map_or(t.len(), |e| e + 1);
            continue;
        }
        // 行の頭の [2mm]（\\[2mm] の残り）
        if t.starts_with('[')
            && let Some(e) = t.find(']')
        {
            r.start += e + 1;
            continue;
        }
        match RULES.iter().find(|x| t.starts_with(*x)) {
            Some(x) => {
                before = true;
                r.start += x.len();
                // \cline{2-3}、\cmidrule(lr){2-3}
                let t = &s[r.clone()];
                let skip = if t.starts_with('(') { t.find(')').map_or(0, |e| e + 1) } else { 0 };
                r.start += skip;
                if s[r.clone()].starts_with('{') {
                    let b = balanced(s, r.start, r.end, '{', '}');
                    r.start = (b.end + 1).min(r.end);
                }
            }
            None => break,
        }
    }
    let after = RULES.iter().any(|x| s[r.clone()].trim_end().ends_with(x));
    (r, (before, after))
}

/// 列の書式（`|l|c|r|p{3cm}|`）のそろえ
fn col_aligns(spec: &str) -> Vec<Alignment> {
    let mut out = Vec::new();
    let mut chars = spec.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            'l' => out.push(Alignment::Left),
            'c' => out.push(Alignment::Center),
            'r' => out.push(Alignment::Right),
            'p' | 'm' | 'b' | 'X' | 'L' | 'C' | 'R' | 'S' => out.push(Alignment::None),
            '{' => {
                // 中括弧の中は読み飛ばす
                let mut d = 1;
                for x in chars.by_ref() {
                    match x {
                        '{' => d += 1,
                        '}' => {
                            d -= 1;
                            if d == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// コマンドを除いた文字（`\texttt` の中身など）
fn plain(s: &str) -> String {
    let mut out = String::new();
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '\\' => match it.peek().copied() {
                Some(n) if !n.is_ascii_alphabetic() => {
                    it.next();
                    out.push(n);
                }
                Some(_) => {
                    let mut name = String::new();
                    while let Some(&n) = it.peek().filter(|n| n.is_ascii_alphabetic()) {
                        name.push(n);
                        it.next();
                    }
                    if name == "today" {
                        out.push_str(&tr!("(today)"));
                    } else if let Some(t) = symbol(&name).or_else(|| letter(&name)) {
                        out.push_str(t);
                    }
                }
                None => out.push('\\'),
            },
            '{' | '}' => {}
            '~' => out.push(' '),
            _ => out.push(c),
        }
    }
    out
}

/// よく使う定理などの環境の見出し（`\newtheorem` が無くても）
fn theorem_title(name: &str) -> Option<&'static str> {
    Some(match name {
        "theorem" | "thm" => "Theorem",
        "lemma" | "lem" => "Lemma",
        "corollary" | "cor" => "Corollary",
        "proposition" | "prop" => "Proposition",
        "definition" | "defn" | "dfn" => "Definition",
        "remark" | "rem" => "Remark",
        "example" | "exa" => "Example",
        "conjecture" => "Conjecture",
        "claim" => "Claim",
        "fact" => "Fact",
        "notation" => "Notation",
        "exercise" => "Exercise",
        "problem" => "Problem",
        "assumption" => "Assumption",
        "proof" => "Proof",
        _ => return None,
    })
}

/// 引数を取らない、文字を出すコマンド
fn symbol(name: &str) -> Option<&'static str> {
    Some(match name {
        "LaTeX" => "LaTeX",
        "TeX" => "TeX",
        "LaTeXe" => "LaTeX2ε",
        "BibTeX" => "BibTeX",
        "XeTeX" => "XeTeX",
        "LuaTeX" => "LuaTeX",
        "pLaTeX" => "pLaTeX",
        "ldots" | "dots" | "textellipsis" => "…",
        "textbackslash" => "\\",
        "copyright" | "textcopyright" => "©",
        "textregistered" => "®",
        "texttrademark" => "™",
        "S" | "textsection" => "§",
        "P" | "textparagraph" => "¶",
        "dag" | "textdagger" => "†",
        "ddag" | "textdaggerdbl" => "‡",
        "pounds" | "textsterling" => "£",
        "euro" | "texteuro" => "€",
        "yen" | "textyen" => "¥",
        "textendash" => "–",
        "textemdash" => "—",
        "textbullet" => "•",
        "textdegree" | "degree" => "°",
        "textasciitilde" => "~",
        "textasciicircum" => "^",
        "textunderscore" => "_",
        "textbar" => "|",
        "textless" => "<",
        "textgreater" => ">",
        "textquotedblleft" => "“",
        "textquotedblright" => "”",
        "textquoteleft" => "‘",
        "textquoteright" => "’",
        "quad" | "qquad" | "enspace" | "thinspace" | "enskip" | "hfill" | "hfil" | "space" | "nobreakspace" => " ",
        "checkmark" => "✓",
        _ => return None,
    })
}

/// 特別な文字（`\ss`、`\o` など）
fn letter(name: &str) -> Option<&'static str> {
    Some(match name {
        "ss" => "ß",
        "o" => "ø",
        "O" => "Ø",
        "ae" => "æ",
        "AE" => "Æ",
        "oe" => "œ",
        "OE" => "Œ",
        "aa" => "å",
        "AA" => "Å",
        "l" => "ł",
        "L" => "Ł",
        "i" => "ı",
        "j" => "ȷ",
        _ => return None,
    })
}

/// 読み飛ばすコマンドと、その引数の数（`[…]` は前後にあれば読む）
fn skip_args(name: &str) -> Option<usize> {
    Some(match name {
        "RequirePackage"
        | "index"
        | "glossary"
        | "vspace"
        | "hspace"
        | "pagestyle"
        | "thispagestyle"
        | "pagenumbering"
        | "hypersetup"
        | "geometry"
        | "lstset"
        | "usetikzlibrary"
        | "captionsetup"
        | "theoremstyle"
        | "setmainfont"
        | "setsansfont"
        | "setmonofont"
        | "setCJKmainfont"
        | "setCJKsansfont"
        | "setCJKmonofont"
        | "color"
        | "linespread"
        | "newcounter"
        | "ProvidesPackage"
        | "NeedsTeXFormat"
        | "usefont"
        | "fontfamily"
        | "pagecolor"
        | "enlargethispage"
        | "addcontentsline"
        | "settowidth"
        | "includeonly"
        | "vskip"
        | "hskip"
        | "rowcolor"
        | "arrayrulecolor"
        | "newpagestyle"
        | "titleformat"
        | "setuptoc"
        | "urlstyle"
        | "lstinputlisting"
        | "inputminted"
        | "DeclareGraphicsExtensions"
        | "addtocontents"
        | "tikz"
        | "tikzset"
        | "pgfplotsset"
        | "special"
        | "address"
        | "curraddr"
        | "email"
        | "urladdr"
        | "subjclass"
        | "keywords"
        | "dedicatory"
        | "affiliation"
        | "institute"
        | "translator" => 1,
        "setlength"
        | "addtolength"
        | "addtocounter"
        | "DeclareMathOperator"
        | "newtheorem"
        | "colorlet"
        | "fontsize"
        | "renewcommandx"
        | "newlength" => 2,
        "definecolor" => 3,
        "centering" | "raggedright" | "raggedleft" | "noindent" | "indent" | "newpage" | "clearpage"
        | "cleardoublepage" | "pagebreak" | "nopagebreak" | "bigskip" | "medskip" | "smallskip" | "hline"
        | "toprule" | "midrule" | "bottomrule" | "makeatletter" | "makeatother" | "normalsize" | "small"
        | "footnotesize" | "scriptsize" | "tiny" | "large" | "Large" | "LARGE" | "huge" | "Huge" | "selectfont"
        | "rmfamily" | "sffamily" | "ttfamily" | "tt" | "rm" | "sf" | "mdseries" | "upshape" | "normalfont"
        | "scshape" | "protect" | "relax" | "phantomsection" | "maketitlepage" | "allowbreak" | "break" | "sloppy"
        | "fussy" | "vfill" | "null" | "strut" | "printindex" | "makeindex" | "FloatBarrier" | "nolinebreak"
        | "displaystyle" | "textstyle" => 0,
        _ => return None,
    })
}

/// アクセント（`\'e` → é）
fn accent(a: char, base: &str) -> String {
    let base = base.trim_matches(['{', '}']).trim();
    let ch = match base {
        "\\i" => 'i',
        "\\j" => 'j',
        _ => match base.chars().next() {
            Some(c) => c,
            None => return String::new(),
        },
    };
    let combining = match a {
        '\'' => '\u{301}',
        '`' => '\u{300}',
        '^' => '\u{302}',
        '"' => '\u{308}',
        '~' => '\u{303}',
        '=' => '\u{304}',
        '.' => '\u{307}',
        _ => return ch.to_string(),
    };
    // よく使うものは合成済みの文字にする
    const PRE: &[(char, char, char)] = &[
        ('a', '\u{301}', 'á'),
        ('e', '\u{301}', 'é'),
        ('i', '\u{301}', 'í'),
        ('o', '\u{301}', 'ó'),
        ('u', '\u{301}', 'ú'),
        ('y', '\u{301}', 'ý'),
        ('E', '\u{301}', 'É'),
        ('A', '\u{301}', 'Á'),
        ('a', '\u{300}', 'à'),
        ('e', '\u{300}', 'è'),
        ('i', '\u{300}', 'ì'),
        ('o', '\u{300}', 'ò'),
        ('u', '\u{300}', 'ù'),
        ('E', '\u{300}', 'È'),
        ('A', '\u{300}', 'À'),
        ('a', '\u{302}', 'â'),
        ('e', '\u{302}', 'ê'),
        ('i', '\u{302}', 'î'),
        ('o', '\u{302}', 'ô'),
        ('u', '\u{302}', 'û'),
        ('a', '\u{308}', 'ä'),
        ('e', '\u{308}', 'ë'),
        ('i', '\u{308}', 'ï'),
        ('o', '\u{308}', 'ö'),
        ('u', '\u{308}', 'ü'),
        ('A', '\u{308}', 'Ä'),
        ('O', '\u{308}', 'Ö'),
        ('U', '\u{308}', 'Ü'),
        ('n', '\u{303}', 'ñ'),
        ('N', '\u{303}', 'Ñ'),
        ('a', '\u{303}', 'ã'),
        ('o', '\u{303}', 'õ'),
    ];
    match PRE.iter().find(|(c, m, _)| *c == ch && *m == combining) {
        Some((_, _, p)) => p.to_string(),
        None => format!("{ch}{combining}"),
    }
}

// ---------------------------------------------------------------------------
// 数式を読める文字にする
// ---------------------------------------------------------------------------

/// LaTeX の数式を、読める文字にする（組まない）。`\\` は改行。各行の空白は詰める
pub(in crate::editor) fn math_text(src: &str) -> String {
    let mut m = Math { s: src, pos: 0 };
    let out = m.seq(false);
    out.split('\n')
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

struct Math<'a> {
    s: &'a str,
    pos: usize,
}

impl Math<'_> {
    fn peek(&self) -> Option<char> {
        self.s[self.pos..].chars().next()
    }

    /// `}` か終わりまで
    fn seq(&mut self, in_group: bool) -> String {
        let mut out = String::new();
        while let Some(c) = self.peek() {
            match c {
                '}' => {
                    self.pos += 1;
                    if in_group {
                        return out;
                    }
                }
                '^' | '_' => {
                    self.pos += 1;
                    let a = self.atom();
                    out.push_str(&if c == '^' { sup(&a) } else { sub(&a) });
                }
                '%' => {
                    let e = self.s[self.pos..].find('\n').map_or(self.s.len(), |e| self.pos + e);
                    self.pos = e;
                }
                '&' | '~' => {
                    self.pos += 1;
                    out.push(' ');
                }
                ' ' | '\t' | '\n' | '\r' => {
                    self.pos += 1;
                    out.push(' ');
                }
                '\'' => {
                    self.pos += 1;
                    out.push('′');
                }
                _ => out.push_str(&self.atom()),
            }
        }
        out
    }

    /// 1 つの物（`{…}`、コマンド、文字）
    fn atom(&mut self) -> String {
        while self.peek().is_some_and(|c| c == ' ' || c == '\n' || c == '\t') {
            self.pos += 1;
        }
        let Some(c) = self.peek() else { return String::new() };
        match c {
            '{' => {
                self.pos += 1;
                self.seq(true)
            }
            '\\' => self.cmd(),
            _ => {
                self.pos += c.len_utf8();
                c.to_string()
            }
        }
    }

    /// `[…]`
    fn opt(&mut self) -> Option<String> {
        if self.peek() != Some('[') {
            return None;
        }
        let e = self.s[self.pos..].find(']').map_or(self.s.len(), |e| self.pos + e);
        let inner = self.s[self.pos + 1..e].to_string();
        self.pos = (e + 1).min(self.s.len());
        Some(math_text(&inner))
    }

    fn cmd(&mut self) -> String {
        self.pos += 1;
        let Some(c) = self.peek() else { return "\\".into() };
        if !c.is_ascii_alphabetic() {
            self.pos += c.len_utf8();
            return match c {
                '\\' => {
                    self.opt();
                    "\n".into()
                }
                ',' | ';' | ':' | '>' | ' ' => " ".into(),
                '!' => String::new(),
                '|' => "‖".into(),
                '{' | '}' | '%' | '$' | '&' | '#' | '_' => c.to_string(),
                _ => c.to_string(),
            };
        }
        let n = self.s[self.pos..].chars().take_while(char::is_ascii_alphabetic).count();
        let name = &self.s[self.pos..self.pos + n];
        self.pos += n;
        if self.peek() == Some('*') {
            self.pos += 1;
        }
        match name {
            "frac" | "dfrac" | "tfrac" | "cfrac" => {
                let (a, b) = (self.atom(), self.atom());
                format!("{}/{}", wrap(&a), wrap(&b))
            }
            "binom" | "dbinom" | "tbinom" => {
                let (a, b) = (self.atom(), self.atom());
                format!("C({}, {})", a.trim(), b.trim())
            }
            "sqrt" => {
                let n = self.opt();
                let a = self.atom();
                let root = match n.as_deref() {
                    Some("3") => "∛".to_string(),
                    Some("4") => "∜".to_string(),
                    Some(k) => format!("{}√", sup(k)),
                    None => "√".to_string(),
                };
                format!("{root}{}", wrap(&a))
            }
            "mathbb" => {
                let a = self.atom();
                a.chars()
                    .map(|c| match c {
                        'R' => 'ℝ',
                        'N' => 'ℕ',
                        'Z' => 'ℤ',
                        'Q' => 'ℚ',
                        'C' => 'ℂ',
                        'P' => 'ℙ',
                        'H' => 'ℍ',
                        'E' => '𝔼',
                        _ => c,
                    })
                    .collect()
            }
            "mathrm" | "mathbf" | "mathit" | "mathsf" | "mathtt" | "mathcal" | "mathscr" | "mathfrak" | "text"
            | "textrm" | "textbf" | "textit" | "textsf" | "texttt" | "mbox" | "operatorname" | "boldsymbol" | "bm"
            | "mathnormal" | "emph" | "hbox" => {
                let a = self.atom();
                if name.starts_with("text") || name == "mbox" || name == "hbox" { format!(" {a} ") } else { a }
            }
            "hat" | "widehat" | "bar" | "overline" | "vec" | "dot" | "ddot" | "tilde" | "widetilde" | "check"
            | "breve" | "acute" | "grave" | "underline" | "overrightarrow" => {
                let a = self.atom();
                let mark = match name {
                    "hat" | "widehat" => '\u{302}',
                    "bar" | "overline" => '\u{305}',
                    "vec" | "overrightarrow" => '\u{20d7}',
                    "dot" => '\u{307}',
                    "ddot" => '\u{308}',
                    "tilde" | "widetilde" => '\u{303}',
                    "check" => '\u{30c}',
                    "breve" => '\u{306}',
                    "acute" => '\u{301}',
                    "grave" => '\u{300}',
                    _ => '\u{332}',
                };
                if a.chars().count() == 1 { format!("{a}{mark}") } else { format!("{}{mark}", wrap(&a)) }
            }
            "left" | "right" | "bigl" | "bigr" | "Bigl" | "Bigr" | "biggl" | "biggr" | "Biggl" | "Biggr" | "big"
            | "Big" | "bigg" | "Bigg" | "middle" => {
                if self.peek() == Some('.') {
                    self.pos += 1;
                }
                String::new()
            }
            "label" | "hspace" | "vspace" | "phantom" | "hphantom" | "vphantom" => {
                self.atom();
                String::new()
            }
            "tag" => format!("  ({})", self.atom()),
            "nonumber" | "notag" | "displaystyle" | "textstyle" | "scriptstyle" | "limits" | "nolimits"
            | "nonscript" | "qedhere" => String::new(),
            "quad" => "  ".into(),
            "qquad" => "    ".into(),
            "begin" | "end" => {
                let env = self.atom();
                let open = name == "begin";
                if open && env.starts_with("array") {
                    self.atom();
                }
                match env.trim_end_matches('*') {
                    "pmatrix" => (if open { "(" } else { ")" }).into(),
                    "bmatrix" => (if open { "[" } else { "]" }).into(),
                    "Bmatrix" => (if open { "{" } else { "}" }).into(),
                    "vmatrix" => "|".into(),
                    "Vmatrix" => "‖".into(),
                    "cases" => (if open { "{ " } else { "" }).into(),
                    _ => String::new(),
                }
            }
            "sin" | "cos" | "tan" | "sec" | "csc" | "cot" | "sinh" | "cosh" | "tanh" | "arcsin" | "arccos"
            | "arctan" | "log" | "ln" | "lg" | "exp" | "lim" | "liminf" | "limsup" | "max" | "min" | "sup" | "inf"
            | "det" | "dim" | "gcd" | "arg" | "deg" | "Pr" | "ker" | "hom" | "mod" | "bmod" => format!("{name} "),
            "pmod" => format!(" (mod {})", self.atom()),
            _ => match math_symbol(name) {
                Some(s) => s.to_string(),
                None => format!("\\{name}"),
            },
        }
    }
}

/// 括弧で包む（1 つの物でなければ）
fn wrap(s: &str) -> String {
    let t = s.trim();
    if t.chars().count() <= 1 || t.chars().all(|c| c.is_alphanumeric() || c == '.') || is_wrapped(t) {
        t.to_string()
    } else {
        format!("({t})")
    }
}

fn is_wrapped(t: &str) -> bool {
    t.starts_with('(') && t.ends_with(')') && t[1..t.len() - 1].find(')').is_none_or(|e| t[1..1 + e].contains('('))
}

fn sup(a: &str) -> String {
    script(a, '^', |c| {
        Some(match c {
            '0' => '⁰',
            '1' => '¹',
            '2' => '²',
            '3' => '³',
            '4' => '⁴',
            '5' => '⁵',
            '6' => '⁶',
            '7' => '⁷',
            '8' => '⁸',
            '9' => '⁹',
            '+' => '⁺',
            '-' | '−' => '⁻',
            '=' => '⁼',
            '(' => '⁽',
            ')' => '⁾',
            'n' => 'ⁿ',
            'i' => 'ⁱ',
            'a' => 'ᵃ',
            'b' => 'ᵇ',
            'c' => 'ᶜ',
            'd' => 'ᵈ',
            'e' => 'ᵉ',
            'f' => 'ᶠ',
            'g' => 'ᵍ',
            'h' => 'ʰ',
            'j' => 'ʲ',
            'k' => 'ᵏ',
            'l' => 'ˡ',
            'm' => 'ᵐ',
            'o' => 'ᵒ',
            'p' => 'ᵖ',
            'r' => 'ʳ',
            's' => 'ˢ',
            't' => 'ᵗ',
            'u' => 'ᵘ',
            'v' => 'ᵛ',
            'w' => 'ʷ',
            'x' => 'ˣ',
            'y' => 'ʸ',
            'z' => 'ᶻ',
            'T' => 'ᵀ',
            '′' => '′',
            '*' => '*',
            _ => return None,
        })
    })
}

fn sub(a: &str) -> String {
    script(a, '_', |c| {
        Some(match c {
            '0' => '₀',
            '1' => '₁',
            '2' => '₂',
            '3' => '₃',
            '4' => '₄',
            '5' => '₅',
            '6' => '₆',
            '7' => '₇',
            '8' => '₈',
            '9' => '₉',
            '+' => '₊',
            '-' | '−' => '₋',
            '=' => '₌',
            '(' => '₍',
            ')' => '₎',
            'a' => 'ₐ',
            'e' => 'ₑ',
            'h' => 'ₕ',
            'i' => 'ᵢ',
            'j' => 'ⱼ',
            'k' => 'ₖ',
            'l' => 'ₗ',
            'm' => 'ₘ',
            'n' => 'ₙ',
            'o' => 'ₒ',
            'p' => 'ₚ',
            'r' => 'ᵣ',
            's' => 'ₛ',
            't' => 'ₜ',
            'u' => 'ᵤ',
            'v' => 'ᵥ',
            'x' => 'ₓ',
            _ => return None,
        })
    })
}

/// 上付きか下付きの文字にする（できなければ `^(…)`）
fn script(a: &str, mark: char, map: impl Fn(char) -> Option<char>) -> String {
    let t: String = a.chars().filter(|c| !c.is_whitespace()).collect();
    if t.is_empty() {
        return String::new();
    }
    // すでに上付き（下付き）の文字はそのまま
    let same = |c: char| map(c) == Some(c) || "⁰¹²³⁴⁵⁶⁷⁸⁹⁺⁻⁼⁽⁾ⁿⁱ₀₁₂₃₄₅₆₇₈₉₊₋₌₍₎".contains(c);
    if let Some(s) = t.chars().map(|c| if same(c) { Some(c) } else { map(c) }).collect::<Option<String>>() {
        return s;
    }
    if t.chars().count() == 1 { format!("{mark}{t}") } else { format!("{mark}({})", a.trim()) }
}

/// 数式の記号
fn math_symbol(name: &str) -> Option<&'static str> {
    Some(match name {
        "alpha" => "α",
        "beta" => "β",
        "gamma" => "γ",
        "delta" => "δ",
        "epsilon" => "ϵ",
        "varepsilon" => "ε",
        "zeta" => "ζ",
        "eta" => "η",
        "theta" => "θ",
        "vartheta" => "ϑ",
        "iota" => "ι",
        "kappa" => "κ",
        "lambda" => "λ",
        "mu" => "μ",
        "nu" => "ν",
        "xi" => "ξ",
        "pi" => "π",
        "varpi" => "ϖ",
        "rho" => "ρ",
        "varrho" => "ϱ",
        "sigma" => "σ",
        "varsigma" => "ς",
        "tau" => "τ",
        "upsilon" => "υ",
        "phi" => "ϕ",
        "varphi" => "φ",
        "chi" => "χ",
        "psi" => "ψ",
        "omega" => "ω",
        "Gamma" => "Γ",
        "Delta" => "Δ",
        "Theta" => "Θ",
        "Lambda" => "Λ",
        "Xi" => "Ξ",
        "Pi" => "Π",
        "Sigma" => "Σ",
        "Upsilon" => "Υ",
        "Phi" => "Φ",
        "Psi" => "Ψ",
        "Omega" => "Ω",
        "le" | "leq" => "≤",
        "ge" | "geq" => "≥",
        "leqslant" => "⩽",
        "geqslant" => "⩾",
        "ne" | "neq" => "≠",
        "ll" => "≪",
        "gg" => "≫",
        "approx" => "≈",
        "sim" => "∼",
        "simeq" => "≃",
        "cong" => "≅",
        "equiv" => "≡",
        "propto" => "∝",
        "times" => "×",
        "div" => "÷",
        "cdot" => "·",
        "cdots" => "⋯",
        "ldots" | "dots" | "dotsc" | "dotsb" => "…",
        "vdots" => "⋮",
        "ddots" => "⋱",
        "pm" => "±",
        "mp" => "∓",
        "ast" => "∗",
        "star" => "⋆",
        "circ" => "∘",
        "bullet" => "∙",
        "oplus" => "⊕",
        "otimes" => "⊗",
        "infty" => "∞",
        "partial" => "∂",
        "nabla" => "∇",
        "sum" => "∑",
        "prod" => "∏",
        "coprod" => "∐",
        "int" => "∫",
        "iint" => "∬",
        "iiint" => "∭",
        "oint" => "∮",
        "bigcup" => "⋃",
        "bigcap" => "⋂",
        "bigvee" => "⋁",
        "bigwedge" => "⋀",
        "bigoplus" => "⨁",
        "bigotimes" => "⨂",
        "bigsqcup" => "⨆",
        "sqcup" => "⊔",
        "sqcap" => "⊓",
        "prec" => "≺",
        "succ" => "≻",
        "preceq" => "⪯",
        "succeq" => "⪰",
        "subsetneq" => "⊊",
        "supsetneq" => "⊋",
        "hookrightarrow" => "↪",
        "leadsto" => "⇝",
        "dagger" => "†",
        "ddagger" => "‡",
        "flat" => "♭",
        "sharp" => "♯",
        "natural" => "♮",
        "smallsetminus" => "∖",
        "uplus" => "⊎",
        "wp" => "℘",
        "lhd" => "⊲",
        "rhd" => "⊳",
        "unlhd" => "⊴",
        "unrhd" => "⊵",
        "bowtie" => "⋈",
        "Box" => "□",
        "Diamond" => "◇",
        "nmid" => "∤",
        "nsubseteq" => "⊈",
        "approxeq" => "≊",
        "doteq" => "≐",
        "asymp" => "≍",
        "lesssim" => "≲",
        "gtrsim" => "≳",
        "longmapsto" => "⟼",
        "Longleftrightarrow" => "⟺",
        "rightleftharpoons" => "⇌",
        "updownarrow" => "↕",
        "nearrow" => "↗",
        "searrow" => "↘",
        "imath" => "ı",
        "jmath" => "ȷ",
        "in" => "∈",
        "notin" => "∉",
        "ni" => "∋",
        "subset" => "⊂",
        "supset" => "⊃",
        "subseteq" => "⊆",
        "supseteq" => "⊇",
        "cup" => "∪",
        "cap" => "∩",
        "setminus" => "∖",
        "emptyset" | "varnothing" => "∅",
        "forall" => "∀",
        "exists" => "∃",
        "nexists" => "∄",
        "neg" | "lnot" => "¬",
        "land" | "wedge" => "∧",
        "lor" | "vee" => "∨",
        "to" | "rightarrow" => "→",
        "gets" | "leftarrow" => "←",
        "leftrightarrow" => "↔",
        "Rightarrow" | "implies" => "⇒",
        "Leftarrow" => "⇐",
        "Leftrightarrow" | "iff" => "⇔",
        "mapsto" => "↦",
        "uparrow" => "↑",
        "downarrow" => "↓",
        "longrightarrow" => "⟶",
        "longleftarrow" => "⟵",
        "Longrightarrow" => "⟹",
        "hbar" => "ℏ",
        "ell" => "ℓ",
        "Re" => "ℜ",
        "Im" => "ℑ",
        "aleph" => "ℵ",
        "angle" => "∠",
        "perp" => "⊥",
        "parallel" => "∥",
        "mid" => "∣",
        "prime" => "′",
        "degree" => "°",
        "langle" => "⟨",
        "rangle" => "⟩",
        "lceil" => "⌈",
        "rceil" => "⌉",
        "lfloor" => "⌊",
        "rfloor" => "⌋",
        "lbrace" => "{",
        "rbrace" => "}",
        "vert" | "lvert" | "rvert" => "|",
        "Vert" | "lVert" | "rVert" => "‖",
        "backslash" => "\\",
        "therefore" => "∴",
        "because" => "∵",
        "top" => "⊤",
        "bot" => "⊥",
        "vdash" => "⊢",
        "models" => "⊨",
        "triangle" => "△",
        "square" => "□",
        "checkmark" => "✓",
        "colon" => ":",
        _ => return None,
    })
}
