//! BibTeX のファイル（.bib）を読み、参考文献の 1 件を LaTeX の文にする（LaTeX のプレビュー用）。
//!
//! 体裁（[`Style`]）は、`\bibliographystyle` と biblatex の `style=` の名前から、近いものを選ぶ（.bst は読まない）。

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use super::latex::balanced;

/// 1 つのファイルの大きさの上限
const MAX_FILE: u64 = 4 << 20;

/// `[…]` に書く印
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(super) enum Mark {
    #[default]
    Number,
    /// `Knu84`
    Alpha,
    /// `Knuth, 1984`
    AuthorYear,
}

/// 1 件の書き方
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(super) enum Form {
    /// BibTeX の plain
    #[default]
    Plain,
    /// 題を引用符で囲み、`vol. 1, no. 2, pp. 3–4` と書く
    Ieee,
    /// 著者のすぐ後ろに年を書く（apalike）
    AuthorYear,
}

/// 文献の体裁
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(super) struct Style {
    pub mark: Mark,
    pub form: Form,
    /// 名を頭文字にする
    pub initials: bool,
    /// 引いた順に並べる
    pub unsorted: bool,
}

impl Style {
    /// `\bibliographystyle` か、biblatex の `style=` の名前から
    pub fn named(name: &str) -> Self {
        let n = name.trim().to_lowercase();
        let has = |words: &[&str]| words.iter().any(|w| n.contains(w));
        let ieee = has(&["ieee"]);
        let year = has(&["apa", "authoryear", "chicago", "agsm", "harv", "econ"]);
        Style {
            mark: match () {
                _ if year || n.ends_with("nat") => Mark::AuthorYear,
                _ if has(&["alpha"]) => Mark::Alpha,
                _ => Mark::Number,
            },
            form: match () {
                _ if ieee => Form::Ieee,
                _ if year => Form::AuthorYear,
                _ => Form::Plain,
            },
            initials: ieee || year || has(&["abbrv", "vancouver"]) || matches!(n.as_str(), "acm" | "siam"),
            unsorted: ieee || has(&["unsrt", "vancouver"]) || matches!(n.as_str(), "nature" | "science"),
        }
    }
}

pub(super) struct Entry {
    /// 種類（`article` など。小文字）
    kind: String,
    pub key: String,
    fields: HashMap<String, String>,
    /// 書いてある行（1 から）
    pub line: usize,
    /// 印が同じ文献を分ける文字（`a`、`b`、〜）
    pub suffix: String,
}

/// `\bibliography{a,b}` や `\addbibresource{a.bib}` の引数の、手元のファイル
pub(super) fn files(arg: &str, base: Option<&Path>) -> Vec<PathBuf> {
    arg.split(',')
        .map(str::trim)
        .filter(|n| !n.is_empty() && !n.contains("://") && !n.starts_with("\\\\") && !n.starts_with("//"))
        .filter_map(|n| {
            let n = if n.ends_with(".bib") { n.to_string() } else { format!("{n}.bib") };
            let p = Path::new(&n);
            let p = if p.is_absolute() { p.to_path_buf() } else { base?.join(p) };
            let m = std::fs::metadata(&p).ok()?;
            (m.is_file() && m.len() <= MAX_FILE).then_some(p)
        })
        .collect()
}

pub(super) fn read(path: &Path) -> Vec<Entry> {
    std::fs::read(path).map(|b| parse(&String::from_utf8_lossy(&b))).unwrap_or_default()
}

fn skip_ws(s: &str, at: usize) -> usize {
    at + s[at..].len() - s[at..].trim_start().len()
}

/// 値（`{…}`、`"…"`、数、`@string` の名前。`#` でつなぐ）と、その次の位置
fn value(s: &str, mut at: usize, strings: &HashMap<String, String>) -> (String, usize) {
    let mut out = String::new();
    loop {
        at = skip_ws(s, at);
        match s[at..].chars().next() {
            Some('{') => {
                let r = balanced(s, at, s.len(), '{', '}');
                out.push_str(&s[(at + 1).min(r.end)..r.end]);
                at = (r.end + 1).min(s.len());
            }
            Some('"') => {
                let mut depth = 0;
                let body = &s[at + 1..];
                let end = body.bytes().position(|b| {
                    match b {
                        b'{' => depth += 1,
                        b'}' => depth -= 1,
                        _ => {}
                    }
                    b == b'"' && depth <= 0
                });
                let end = end.unwrap_or(body.len());
                out.push_str(&body[..end]);
                at = (at + 1 + end + 1).min(s.len());
            }
            _ => {
                let w = s[at..].find(|c: char| c.is_whitespace() || ",#{}()\"".contains(c)).unwrap_or(s.len() - at);
                let name = &s[at..at + w];
                out.push_str(strings.get(&name.to_lowercase()).map_or(name, String::as_str));
                at += w;
            }
        }
        at = skip_ws(s, at);
        if !s[at..].starts_with('#') {
            return (out.split_whitespace().collect::<Vec<_>>().join(" "), at);
        }
        at += 1;
    }
}

pub(super) fn parse(s: &str) -> Vec<Entry> {
    let mut out = Vec::new();
    let mut strings = HashMap::new();
    let mut i = 0;
    // 行の番号（`seen` の位置まで数えた）
    let (mut line, mut seen) = (1, 0);
    while let Some(at) = s[i..].find('@').map(|k| i + k) {
        let n = at + 1 + s[at + 1..].bytes().take_while(u8::is_ascii_alphabetic).count();
        let kind = s[at + 1..n].to_lowercase();
        let open = skip_ws(s, n);
        i = n;
        let Some(c) = s[open..].chars().next().filter(|c| *c == '{' || *c == '(') else { continue };
        let close = if c == '{' { '}' } else { ')' };
        if kind.is_empty() || kind == "comment" {
            continue;
        }
        if kind == "preamble" {
            i = balanced(s, open, s.len(), c, close).end;
            continue;
        }
        let mut p = open + 1;
        let mut key = "";
        if kind != "string" {
            let e = s[p..].find([',', close, '\n']).map_or(s.len(), |e| p + e);
            key = s[p..e].trim();
            p = e;
        }
        let mut fields = HashMap::new();
        loop {
            p += s[p..].len() - s[p..].trim_start_matches(|c: char| c.is_whitespace() || c == ',').len();
            let e = p + s[p..].bytes().take_while(|b| b.is_ascii_alphanumeric() || b"-_:.+".contains(b)).count();
            let eq = skip_ws(s, e);
            if e == p || !s[eq..].starts_with('=') {
                break;
            }
            let (v, next) = value(s, eq + 1, &strings);
            fields.insert(s[p..e].to_lowercase(), v);
            p = next;
        }
        i = p;
        if kind == "string" {
            strings.extend(fields);
        } else if !key.is_empty() {
            line += s[seen..at].matches('\n').count();
            seen = at;
            out.push(Entry { kind, key: key.to_string(), fields, line, suffix: String::new() });
        }
    }
    out
}

/// 人の名前（姓、名）
struct Name {
    last: String,
    first: String,
}

fn is_cjk(s: &str) -> bool {
    s.contains(|c: char| c >= '\u{2e80}')
}

impl Name {
    fn parse(s: &str) -> Self {
        let s = s.trim();
        if let [l, .., f] = split_depth0(s, ",").as_slice() {
            // 姓, Jr., 名 は、姓と名だけを見る
            return Name { last: l.trim().into(), first: f.trim().into() };
        }
        if is_cjk(s) {
            let (l, f) = s.split_once([' ', '　']).unwrap_or((s, ""));
            return Name { last: l.into(), first: f.trim().into() };
        }
        // 中括弧の外の、最後の空白の後ろが姓。小文字で始まる語（von など）も姓に入れる
        let words = split_depth0(s, " ");
        let n = words.len();
        let von = words.iter().take(n.saturating_sub(1)).position(|w| w.starts_with(|c: char| c.is_ascii_lowercase()));
        let k = von.filter(|k| *k > 0).unwrap_or(n - 1);
        Name { last: words[k..].join(" "), first: words[..k].join(" ") }
    }

    fn show(&self, style: Style) -> String {
        if self.first.is_empty() {
            return self.last.clone();
        }
        if is_cjk(&self.last) {
            return format!("{} {}", self.last, self.first);
        }
        let first = if style.initials { initials(&self.first) } else { self.first.clone() };
        match style.form {
            Form::AuthorYear => format!("{}, {first}", self.last),
            _ => format!("{first} {}", self.last),
        }
    }
}

/// 名を頭文字にする（`Donald Ervin` → `D. E.`、`Jean-Pierre` → `J.-P.`）
fn initials(first: &str) -> String {
    let one = |w: &str| {
        // 中括弧のまとまり（{\'E}）と、アクセント（\'E）は、1 つの文字とみなす
        let n = match w.as_bytes() {
            [b'{', ..] => balanced(w, 0, w.len(), '{', '}').end + 1,
            [b'\\', b'{', ..] | [b'\\', _, b'{', ..] => w.find('}').map_or(w.len(), |e| e + 1),
            [b'\\', c, ..] if !c.is_ascii_alphabetic() => {
                w.char_indices().nth(2).map_or(w.len(), |(i, c)| i + c.len_utf8())
            }
            _ => w.chars().next().map_or(0, char::len_utf8),
        };
        format!("{}.", w.get(..n).unwrap_or(w))
    };
    let words = split_depth0(first, " ");
    let words = words.iter().filter(|w| !w.is_empty());
    let parts =
        |w: &&str| split_depth0(w, "-").into_iter().filter(|p| !p.is_empty()).map(one).collect::<Vec<_>>().join("-");
    words.map(parts).collect::<Vec<_>>().join(" ")
}

/// 中括弧の外の `sep` で分ける
fn split_depth0<'a>(s: &'a str, sep: &str) -> Vec<&'a str> {
    let mut out = Vec::new();
    let (mut depth, mut from, mut i) = (0i32, 0, 0);
    while i < s.len() {
        if depth == 0 && s[i..].starts_with(sep) {
            out.push(&s[from..i]);
            i += sep.len();
            from = i;
            continue;
        }
        let c = s[i..].chars().next().expect("ある");
        match c {
            '{' => depth += 1,
            '}' => depth -= 1,
            _ => {}
        }
        i += c.len_utf8();
    }
    out.push(&s[from..]);
    out
}

impl Entry {
    fn get(&self, names: &[&str]) -> Option<&str> {
        names.iter().find_map(|n| self.fields.get(*n)).map(String::as_str).filter(|v| !v.trim().is_empty())
    }

    fn names(&self) -> Vec<Name> {
        let who = self.get(&["author", "editor", "organization", "key"]).unwrap_or("");
        split_depth0(who, " and ").into_iter().filter(|n| !n.trim().is_empty()).map(Name::parse).collect()
    }

    /// 本文に書く著者（`Knuth`、`A and B`、`A et al.`）
    pub fn authors(&self) -> String {
        match self.names().as_slice() {
            [] => String::new(),
            [a] => a.last.clone(),
            [a, b] if b.last == "others" => format!("{} et al.", a.last),
            [a, b] if is_cjk(&a.last) => format!("{}, {}", a.last, b.last),
            [a, b] => format!("{} and {}", a.last, b.last),
            [a, ..] => format!("{} et al.", a.last),
        }
    }

    /// 年（`suffix` は付けない）
    pub fn year(&self) -> String {
        let y = self.get(&["year", "date"]).unwrap_or("");
        // date = 2020-01-02
        y.split('-').next().unwrap_or(y).to_string()
    }

    /// 並べる順（著者、年、題）
    pub fn sort_key(&self) -> (String, String, String) {
        let who = match self.get(&["yomi", "sortname"]) {
            Some(y) => y.to_string(),
            None => self.names().iter().map(|n| format!("{} {} ", n.last, n.first)).collect(),
        };
        let bare = |s: &str| s.replace(['{', '}', '\\', '"', '\''], "").to_lowercase();
        (bare(&who), self.year(), bare(self.get(&["title"]).unwrap_or("")))
    }

    /// 名前を「A、B and C」の形につなぐ
    fn who(&self, style: Style) -> String {
        const MAX_NAMES: usize = 10;
        let names = self.names();
        let n = names.len();
        let mut who = String::new();
        for (i, name) in names.iter().enumerate() {
            if i == MAX_NAMES || (name.last == "others" && name.first.is_empty()) {
                who.push_str(" et al.");
                break;
            }
            who.push_str(match i {
                0 => "",
                _ if i + 1 == n && n == 2 && !is_cjk(&name.last) => " and ",
                _ if i + 1 == n && !is_cjk(&name.last) && name.last != "others" => ", and ",
                _ => ", ",
            });
            who.push_str(&name.show(style));
        }
        who
    }

    /// 1 件の文（LaTeX）
    pub fn latex(&self, style: Style) -> String {
        let form = style.form;
        let whole =
            matches!(self.kind.as_str(), "book" | "proceedings" | "manual" | "phdthesis" | "thesis" | "booklet");
        let who = self.who(style);
        let title = self.get(&["title"]).unwrap_or("");
        let place = self.place(form);
        let mut out: Vec<String> = Vec::new();
        match form {
            Form::Plain => {
                out.extend([who, if whole { emph(title) } else { title.to_string() }, place.join(", ")]);
            }
            Form::Ieee if whole => {
                out.push([who, emph(title)].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", "));
                out.push(place.join(", "));
            }
            Form::Ieee => {
                let mut s = who;
                if !title.is_empty() {
                    if !s.is_empty() {
                        s.push_str(", ");
                    }
                    // 題の後ろの読点は、引用符の中に入れる
                    let comma = if place.is_empty() || title.ends_with(['?', '!']) { "" } else { "," };
                    s.push_str(&match is_cjk(title) {
                        true => format!("\u{300c}{title}\u{300d}{comma}"),
                        false => format!("``{title}{comma}''"),
                    });
                }
                if !place.is_empty() {
                    s.push_str(if title.is_empty() && !s.is_empty() { ", " } else { " " });
                    s.push_str(&place.join(", "));
                }
                out.push(s.trim_start().to_string());
            }
            Form::AuthorYear => {
                let year = Some(self.year()).filter(|y| !y.is_empty()).unwrap_or_else(|| "n.d.".into());
                let title = if whole { emph(title) } else { title.to_string() };
                // 著者が無ければ、題を前に出す
                let (head, title) = if who.is_empty() { (title, String::new()) } else { (who, title) };
                out.extend([
                    format!("{head} ({year}{})", self.suffix).trim_start().to_string(),
                    title,
                    place.join(", "),
                ]);
            }
        }
        out.extend(self.get(&["note"]).map(str::to_string));
        let mut s: String = out
            .iter()
            .filter(|p| !p.is_empty())
            .map(|p| if p.ends_with(['.', '?', '!', '。']) { format!("{p} ") } else { format!("{p}. ") })
            .collect();
        match (self.get(&["url"]), self.get(&["doi"])) {
            (Some(u), _) => s.push_str(&format!("\\url{{{u}}}")),
            (None, Some(d)) => {
                let d = d.trim_start_matches("https://doi.org/");
                s.push_str(&format!("\\url{{https://doi.org/{d}}}"));
            }
            _ => {}
        }
        s.trim_end().to_string()
    }

    /// 載っている所と年（`,` でつなぐもの）
    fn place(&self, form: Form) -> Vec<String> {
        let ieee = form == Form::Ieee;
        let mut place: Vec<String> = Vec::new();
        let pages = self.get(&["pages"]).map(|p| p.replace("---", "--"));
        let pp = |p: String| match (ieee, p.contains(['-', '–', ','])) {
            (true, true) => format!("pp. {p}"),
            (true, false) => format!("p. {p}"),
            _ => format!("pages {p}"),
        };
        let (vol, no) = (self.get(&["volume"]), self.get(&["number", "issue"]));
        if let Some(j) = self.get(&["journal", "journaltitle"]) {
            place.push(emph(j));
            if ieee {
                place.extend(vol.map(|v| format!("vol. {v}")));
                place.extend(no.map(|n| format!("no. {n}")));
                place.extend(pages.map(pp));
            } else {
                let mut v = vol.unwrap_or("").to_string();
                if let Some(k) = no {
                    v.push_str(&format!("({k})"));
                }
                if let Some(p) = &pages {
                    v.push_str(&if v.is_empty() { p.clone() } else { format!(":{p}") });
                }
                place.push(v);
            }
        } else if let Some(b) = self.get(&["booktitle"]) {
            place.push(format!("{} {}", if ieee { "in" } else { "In" }, emph(b)));
            place.extend(pages.map(pp));
        }
        let given = self.get(&["type"]);
        match self.kind.as_str() {
            "phdthesis" | "thesis" => place.push(given.unwrap_or("PhD thesis").into()),
            "mastersthesis" => place.push(given.unwrap_or("Master's thesis").into()),
            "techreport" | "report" => {
                let no = no.map(|n| format!(" {n}")).unwrap_or_default();
                place.push(format!("{}{no}", given.unwrap_or("Technical report")));
            }
            _ => {}
        }
        for f in [&["publisher"][..], &["school", "institution"], &["howpublished"], &["eprint"]] {
            place.extend(self.get(f).map(str::to_string));
        }
        if let Some(e) = self.get(&["edition"]) {
            place.push(format!("{e} edition"));
        }
        if form != Form::AuthorYear {
            place.push(self.year());
        }
        place.retain(|p| !p.is_empty());
        place
    }

    /// `Knu84` のような印（alpha）。`plain` は、LaTeX の文を文字にする
    pub fn alpha(&self, plain: impl Fn(&str) -> String) -> String {
        let names: Vec<String> = self.names().iter().map(|n| plain(&n.last)).collect();
        let others = names.last().is_some_and(|n| n == "others");
        let names = &names[..names.len() - usize::from(others)];
        // von Neumann は vN
        let initials = |s: &str| s.split_whitespace().filter_map(|w| w.chars().next()).collect::<String>();
        let mut out = match names {
            [] => self.key.chars().take(3).collect(),
            [a] if a.starts_with(char::is_lowercase) && a.contains(' ') => initials(a),
            [a] => a.chars().filter(|c| c.is_alphanumeric()).take(3).collect(),
            _ if names.len() > 4 => names[..3].iter().map(|n| initials(n)).collect(),
            _ => names.iter().map(|n| initials(n)).collect::<String>(),
        };
        if others || names.len() > 4 {
            out.push('+');
        }
        let y: Vec<char> = self.year().chars().collect();
        out.extend(&y[y.len().saturating_sub(2)..]);
        out + &self.suffix
    }
}

fn emph(s: &str) -> String {
    if s.is_empty() { String::new() } else { format!("\\emph{{{s}}}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BIB: &str = r#"
@string{acm = "ACM"}
% コメント
@article{knuth84, author = {Donald E. Knuth}, title = "Literate {Programming}",
  journal = {The Computer Journal}, volume = 27, number = 2, pages = {97--111}, year = 1984 }
@Book(lamport, author = "Lamport, Leslie and {Some, Inc.} and others", title = {{LaTeX}},
  publisher = acm # " Press", date = {1994-01-02}, url = {https://a.b/c_d})
@inproceedings{yamada, author = {山田 太郎 and 鈴木, 花子}, title = {題}, booktitle = {会議}, year = 2020, doi = {10.1/x}}
@misc{open, title = {書きかけ
"#;

    #[test]
    fn bibtex_を読む() {
        let e = parse(BIB);
        assert_eq!(
            e.iter().map(|e| (e.key.as_str(), e.line)).collect::<Vec<_>>(),
            [("knuth84", 4), ("lamport", 6), ("yamada", 8), ("open", 9)]
        );
        assert_eq!(
            e[0].latex(Style::default()),
            r"Donald E. Knuth. Literate {Programming}. \emph{The Computer Journal}, 27(2):97--111, 1984."
        );
        assert_eq!(
            e[1].latex(Style::default()),
            r"Leslie Lamport, {Some, Inc.} et al. \emph{{LaTeX}}. ACM Press, 1994. \url{https://a.b/c_d}"
        );
        assert_eq!(
            e[2].latex(Style::default()),
            r"山田 太郎, 鈴木 花子. 題. In \emph{会議}, 2020. \url{https://doi.org/10.1/x}"
        );
        assert_eq!(e.iter().map(Entry::authors).collect::<Vec<_>>(), ["Knuth", "Lamport et al.", "山田, 鈴木", ""]);
        // 書きかけでも落ちない
        for (i, _) in BIB.char_indices() {
            for e in parse(&BIB[..i]) {
                for s in ["plain", "ieeetr", "apalike"] {
                    e.latex(Style::named(s));
                }
                e.alpha(str::to_string);
            }
        }
    }

    #[test]
    fn 体裁の名前で書き方が変わる() {
        let e = parse(BIB);
        let f = |i: usize, s: &str| e[i].latex(Style::named(s));
        assert_eq!(
            f(0, "IEEEtran"),
            r"D. E. Knuth, ``Literate {Programming},'' \emph{The Computer Journal}, vol. 27, no. 2, pp. 97--111, 1984."
        );
        assert_eq!(f(2, "ieeetr"), r"山田 太郎, 鈴木 花子, 「題」, in \emph{会議}, 2020. \url{https://doi.org/10.1/x}");
        assert_eq!(
            f(1, "ieeetr"),
            r"L. Lamport, {Some, Inc.} et al., \emph{{LaTeX}}. ACM Press, 1994. \url{https://a.b/c_d}"
        );
        assert_eq!(
            f(0, "apalike"),
            r"Knuth, D. E. (1984). Literate {Programming}. \emph{The Computer Journal}, 27(2):97--111."
        );
        assert!(f(0, "jabbrv").starts_with("D. E. Knuth. Literate"));
        assert_eq!(e.iter().map(|e| e.alpha(str::to_string)).collect::<Vec<_>>(), ["Knu84", "L{I+94", "山鈴20", "ope"]);
        assert_eq!(initials(r"Jean-Pierre {\'E}mile \'Etienne K."), r"J.-P. {\'E}. \'E. K.");
        let s = Style::named;
        assert_eq!(s("unsrtnat"), Style { mark: Mark::AuthorYear, unsorted: true, ..Style::default() });
        assert_eq!(s("alphabetic").mark, Mark::Alpha);
        assert_eq!(s("plain"), Style::default());
    }
}
