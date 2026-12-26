//! BibTeX のファイル（.bib）を読み、参考文献の 1 件を LaTeX の文にする（LaTeX のプレビュー用）。
//!
//! 体裁は、BibTeX の plain に近い 1 通りだけ（.bst は読まない）。

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use super::latex::balanced;

/// 1 つのファイルの大きさの上限
const MAX_FILE: u64 = 4 << 20;

pub(super) struct Entry {
    /// 種類（`article` など。小文字）
    kind: String,
    pub key: String,
    fields: HashMap<String, String>,
    /// 書いてある行（1 から）
    pub line: usize,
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
            out.push(Entry { kind, key: key.to_string(), fields, line });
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

    fn full(&self) -> String {
        if self.first.is_empty() {
            self.last.clone()
        } else if is_cjk(&self.last) {
            format!("{} {}", self.last, self.first)
        } else {
            format!("{} {}", self.first, self.last)
        }
    }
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

    /// 1 件の文（LaTeX）
    pub fn latex(&self) -> String {
        const MAX_NAMES: usize = 10;
        let mut out: Vec<String> = Vec::new();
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
            who.push_str(&name.full());
        }
        if !who.is_empty() {
            out.push(who);
        }
        let whole =
            matches!(self.kind.as_str(), "book" | "proceedings" | "manual" | "phdthesis" | "thesis" | "booklet");
        if let Some(t) = self.get(&["title"]) {
            out.push(if whole { format!("\\emph{{{t}}}") } else { t.to_string() });
        }
        // 載っている所と年は、`,` でつなぐ
        let mut place: Vec<String> = Vec::new();
        let pages = self.get(&["pages"]).map(|p| p.replace("---", "--"));
        if let Some(j) = self.get(&["journal", "journaltitle"]) {
            let mut v = self.get(&["volume"]).unwrap_or("").to_string();
            if let Some(k) = self.get(&["number", "issue"]) {
                v.push_str(&format!("({k})"));
            }
            if let Some(p) = &pages {
                v.push_str(&if v.is_empty() { p.clone() } else { format!(":{p}") });
            }
            place.push(format!("\\emph{{{j}}}"));
            place.push(v);
        } else if let Some(b) = self.get(&["booktitle"]) {
            place.push(format!("In \\emph{{{b}}}"));
            place.extend(pages.map(|p| format!("pages {p}")));
        }
        let given = self.get(&["type"]);
        match self.kind.as_str() {
            "phdthesis" | "thesis" => place.push(given.unwrap_or("PhD thesis").into()),
            "mastersthesis" => place.push(given.unwrap_or("Master's thesis").into()),
            "techreport" | "report" => {
                let no = self.get(&["number"]).map(|n| format!(" {n}")).unwrap_or_default();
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
        place.push(self.year());
        place.retain(|p| !p.is_empty());
        if !place.is_empty() {
            out.push(place.join(", "));
        }
        out.extend(self.get(&["note"]).map(str::to_string));
        let mut s: String = out
            .iter()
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
            e[0].latex(),
            r"Donald E. Knuth. Literate {Programming}. \emph{The Computer Journal}, 27(2):97--111, 1984."
        );
        assert_eq!(
            e[1].latex(),
            r"Leslie Lamport, {Some, Inc.} et al. \emph{{LaTeX}}. ACM Press, 1994. \url{https://a.b/c_d}"
        );
        assert_eq!(e[2].latex(), r"山田 太郎, 鈴木 花子. 題. In \emph{会議}, 2020. \url{https://doi.org/10.1/x}");
        assert_eq!(e.iter().map(Entry::authors).collect::<Vec<_>>(), ["Knuth", "Lamport et al.", "山田, 鈴木", ""]);
        // 書きかけでも落ちない
        for (i, _) in BIB.char_indices() {
            for e in parse(&BIB[..i]) {
                e.latex();
            }
        }
    }
}
