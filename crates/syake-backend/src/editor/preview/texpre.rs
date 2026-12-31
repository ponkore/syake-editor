//! LaTeX の、本文を読む前の処理: `\input` などで分けたファイルをつなぎ、`\newcommand`、`\def`、`\DeclareMathOperator` で
//! 定義したマクロを広げる。
//!
//! 読むのは手元のファイルだけ。読めないものは `\input{パス}` の形で残し、本文の側が `[input: パス]` と書く。読み込んだ所の元の
//! 位置は、`\input` の位置とみなす（追従のため）。
//!
//! TeX の展開をまねるものではなく、よくある短いマクロ（記号の別名、書式を付けるもの）が読めればよい。
//! 定義の範囲（グループ）は見ない。`verbatim` などの環境、`\verb`、コメントの中は、そのまま写す。

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use super::adocpre::local_file;
use super::latex::balanced;

/// 入れ子、広げる回数、できた文字の大きさの上限
const MAX_DEPTH: usize = 20;
const MAX_USES: usize = 20_000;
const MAX_OUT: usize = 16 << 20;
/// 読み込むファイルの数の上限
const MAX_FILES: usize = 500;

/// `\input` で読んでも、文章ではないもの（図の命令）
const DRAWINGS: [&str; 6] = ["tikz", "pgf", "pdf_tex", "pdf_t", "pstex_t", "eps_tex"];

/// 中身をそのまま写す環境
const VERBATIM: [&str; 8] =
    ["verbatim", "Verbatim", "lstlisting", "minted", "alltt", "BVerbatim", "comment", "filecontents"];

/// 定義し直しても、もとの意味で読むもの（文書の形を作る。体裁だけを変える定義が多い）
const KEEP: [&str; 21] = [
    "part",
    "chapter",
    "section",
    "subsection",
    "subsubsection",
    "paragraph",
    "subparagraph",
    "item",
    "begin",
    "end",
    "label",
    "ref",
    "cite",
    "maketitle",
    "footnote",
    "caption",
    "title",
    "author",
    "date",
    "tableofcontents",
    "bibliography",
];

#[derive(Clone)]
struct Macro {
    args: usize,
    /// 1 つ目の引数の既定（`[…]` で渡す）
    default: Option<String>,
    body: String,
}

/// 広げた文字と、もとの位置との対応
pub(super) struct Expanded {
    pub text: String,
    /// （広げた後の位置、もとの位置、その先も並んで進むか）
    map: Vec<(usize, usize, bool)>,
    /// 読み込んだファイル（読んだ順）
    pub files: Vec<PathBuf>,
}

impl Expanded {
    /// 広げた後の位置 `at` の、もとの位置
    pub fn source(&self, at: usize) -> usize {
        let i = self.map.partition_point(|m| m.0 <= at);
        match i.checked_sub(1).map(|i| self.map[i]) {
            Some((o, s, true)) => s + (at - o),
            Some((_, s, false)) => s,
            None => at,
        }
    }
}

/// `base` は、`\input` の相対パスの基準（文書のフォルダ）
pub(super) fn expand(text: &str, base: Option<&Path>) -> Expanded {
    let mut p = Pre {
        macros: HashMap::new(),
        out: Expanded { text: String::new(), map: Vec::new(), files: Vec::new() },
        uses: 0,
        base: base.map(Path::to_path_buf),
        dirs: Vec::new(),
        open: Vec::new(),
        only: None,
    };
    p.run(text, None, 0);
    p.out
}

/// 読み込んだファイルの、つなぐ所: それだけで文書になるもの（subfiles など）は本文だけ、`\endinput` があればその前まで
fn body(text: &str) -> &str {
    let find = |s: &str, what: &str| {
        let mut at = 0;
        s.split_inclusive('\n').find_map(|l| {
            let k = l.find(what).filter(|k| !l[..*k].replace("\\%", "").contains('%')).map(|k| at + k);
            at += l.len();
            k
        })
    };
    const BEGIN: &str = "\\begin{document}";
    let s = find(text, BEGIN).map_or(text, |k| &text[k + BEGIN.len()..]);
    let s = find(s, "\\end{document}").map_or(s, |k| &s[..k]);
    find(s, "\\endinput").map_or(s, |k| &s[..k])
}

struct Pre {
    macros: HashMap<String, Macro>,
    out: Expanded,
    uses: usize,
    base: Option<PathBuf>,
    /// `\import` で移ったフォルダと、読んでいるファイルのフォルダ（`\import` なら true）
    dirs: Vec<(PathBuf, bool)>,
    /// 読んでいる途中のファイル
    open: Vec<PathBuf>,
    /// `\includeonly` で選んだもの
    only: Option<Vec<String>>,
}

/// `at` から後ろの空白を読み飛ばした位置
fn skip_ws(s: &str, at: usize) -> usize {
    at + s[at..].len() - s[at..].trim_start().len()
}

/// コマンドの名前の終わり（`at` は `\` の次）
fn name_end(s: &str, at: usize) -> usize {
    at + s[at..].bytes().take_while(u8::is_ascii_alphabetic).count()
}

/// `{…}` か `[…]` の中身と、その次の位置
fn group(s: &str, at: usize, open: char, close: char) -> Option<(&str, usize)> {
    if !s[at..].starts_with(open) {
        return None;
    }
    let r = balanced(s, at, s.len(), open, close);
    Some((&s[(r.start + 1).min(r.end)..r.end], (r.end + 1).min(s.len())))
}

/// 引数（`{…}` か、1 つの文字かコマンド）
fn arg(s: &str, at: usize) -> Option<(&str, usize)> {
    let at = skip_ws(s, at);
    if let Some(g) = group(s, at, '{', '}') {
        return Some(g);
    }
    let c = s[at..].chars().next().filter(|c| *c != '}')?;
    let end = if c == '\\' {
        let e = name_end(s, at + 1);
        if e == at + 1 { e + s[e..].chars().next().map_or(0, char::len_utf8) } else { e }
    } else {
        at + c.len_utf8()
    };
    Some((&s[at..end], end))
}

impl Pre {
    /// `s[a..b]` を写す（`at` は、マクロの中なら、その呼び出しの位置）
    fn copy(&mut self, s: &str, a: usize, b: usize, at: Option<usize>) {
        if a < b {
            self.out.map.push((self.out.text.len(), at.unwrap_or(a), at.is_none()));
            self.out.text.push_str(&s[a..b]);
        }
    }

    fn run(&mut self, s: &str, at: Option<usize>, depth: usize) {
        let mut i = 0;
        // まだ写していない所の始まり
        let mut from = 0;
        while let Some(k) = s[i..].find(['\\', '%']).map(|k| i + k) {
            if s[k..].starts_with('%') {
                i = s[k..].find('\n').map_or(s.len(), |e| k + e + 1);
                continue;
            }
            let e = name_end(s, k + 1);
            if e == k + 1 {
                i = e + s[e..].chars().next().map_or(0, char::len_utf8);
                continue;
            }
            let name = &s[k + 1..e];
            i = e;
            match name {
                "verb" | "lstinline" => {
                    let b = if s[e..].starts_with('*') { e + 1 } else { e };
                    if let Some(d) = s[b..].chars().next().filter(|c| !c.is_alphanumeric() && *c != '{' && *c != '[') {
                        let b = b + d.len_utf8();
                        i = s[b..].find(d).map_or(b, |x| b + x + d.len_utf8());
                    }
                }
                "begin" => {
                    if let Some((env, b)) = group(s, e, '{', '}')
                        && VERBATIM.contains(&env.trim_end_matches('*'))
                    {
                        let close = format!("\\end{{{env}}}");
                        i = s[b..].find(&close).map_or(s.len(), |x| b + x + close.len());
                    }
                }
                "newcommand"
                | "renewcommand"
                | "providecommand"
                | "DeclareRobustCommand"
                | "DeclareMathOperator"
                | "def" => {
                    let Some((def, end)) = definition(s, name, e) else { continue };
                    if let Some((n, m)) = def
                        && !KEEP.contains(&n)
                        && !m.body.contains('@')
                        && !(name == "providecommand" && self.macros.contains_key(n))
                    {
                        self.macros.insert(n.to_string(), m);
                    }
                    self.copy(s, from, k, at);
                    (i, from) = (end, end);
                }
                "includeonly" => {
                    let Some((names, end)) = arg(s, e) else { continue };
                    self.only = Some(names.split(',').map(|n| n.trim().to_string()).collect());
                    self.copy(s, from, k, at);
                    (i, from) = (end, end);
                }
                "input" | "include" | "subfile" | "subfileinclude" | "import" | "subimport" | "inputfrom"
                | "subinputfrom" | "includefrom" | "subincludefrom" => {
                    let Some((dir, file, end)) = input_args(s, name, e) else { continue };
                    self.copy(s, from, k, at);
                    self.input(name, dir, file, at.unwrap_or(k), depth);
                    (i, from) = (end, end);
                }
                _ => {
                    if depth >= MAX_DEPTH || self.uses >= MAX_USES || self.out.text.len() > MAX_OUT {
                        continue;
                    }
                    let Some((body, end)) = self.call(s, name, e) else { continue };
                    self.uses += 1;
                    self.copy(s, from, k, at);
                    self.run(&body, Some(at.unwrap_or(k)), depth + 1);
                    // \alpha で終わる中身が、後ろの文字とつながらないように
                    let out = &self.out.text;
                    let word = out.len() - out.bytes().rev().take_while(u8::is_ascii_alphabetic).count();
                    if word < out.len()
                        && out[..word].ends_with('\\')
                        && s[end..].starts_with(|c: char| c.is_ascii_alphabetic())
                    {
                        self.out.text.push(' ');
                    }
                    (i, from) = (end, end);
                }
            }
        }
        self.copy(s, from, s.len(), at);
    }

    /// 名前の中のマクロを広げる
    fn flat(&self, s: &str) -> String {
        if !s.contains('\\') {
            return s.trim().to_string();
        }
        let mut p = Pre {
            macros: self.macros.clone(),
            out: Expanded { text: String::new(), map: Vec::new(), files: Vec::new() },
            uses: 0,
            base: None,
            dirs: Vec::new(),
            open: Vec::new(),
            only: None,
        };
        p.run(s, None, 0);
        p.out.text.trim().to_string()
    }

    /// `\input` などのファイルをつなぐ。読めなければ `\input{パス}` を残す
    fn input(&mut self, cmd: &str, dir: Option<&str>, file: &str, at: usize, depth: usize) {
        let file = self.flat(file).trim_matches('"').to_string();
        let dir = dir.map(|d| self.flat(d));
        let own_page = cmd.contains("include");
        let skipped = cmd == "include"
            && self.only.as_ref().is_some_and(|o| !o.iter().any(|n| *n == file.trim_end_matches(".tex")));
        let found = if skipped { None } else { self.find(cmd, dir.as_deref(), &file) };
        let room = depth < MAX_DEPTH && self.out.files.len() < MAX_FILES && self.out.text.len() < MAX_OUT;
        let text = found.filter(|(p, _)| room && !self.open.contains(p)).and_then(|(p, d)| {
            let b = std::fs::read(&p).ok()?;
            Some((p, d, String::from_utf8_lossy(&b).into_owned()))
        });
        self.out.map.push((self.out.text.len(), at, false));
        let Some((path, import, text)) = text else {
            let shown = dir.map_or(file.clone(), |d| format!("{}/{file}", d.trim_end_matches('/')));
            self.out.text.push_str(&format!("\\input{{{shown}}}"));
            return;
        };
        if own_page {
            self.out.text.push_str("\n\n");
        }
        let n = self.dirs.len();
        self.dirs.extend(import.map(|d| (d, true)));
        self.dirs.extend(path.parent().map(|d| (d.to_path_buf(), false)));
        self.out.files.push(path.clone());
        self.open.push(path);
        self.run(body(&text), Some(at), depth + 1);
        self.open.pop();
        self.dirs.truncate(n);
        self.out.map.push((self.out.text.len(), at, false));
        // 最後の行がコメントでも、続きを巻き込まない
        self.out.text.push_str(match (own_page, self.out.text.ends_with('\n')) {
            (true, _) => "\n\n",
            (false, false) => "\n",
            (false, true) => "",
        });
    }

    /// `\input` などのファイルと、`\import` なら移る先のフォルダ
    fn find(&self, cmd: &str, dir: Option<&str>, file: &str) -> Option<(PathBuf, Option<PathBuf>)> {
        let ext = file.rsplit('/').next().and_then(|n| n.split_once('.')).map_or("", |x| x.1).to_ascii_lowercase();
        if file.is_empty() || DRAWINGS.iter().any(|d| ext.ends_with(d)) {
            return None;
        }
        let names = [format!("{file}.tex"), file.to_string()];
        let imported = self.dirs.iter().rev().find(|d| d.1).map(|d| d.0.as_path());
        let base = self.base.as_deref();
        if let Some(dir) = dir {
            // \import は文書のフォルダから、\subimport はいまのフォルダから
            let from = if cmd.starts_with("sub") { imported.or(base) } else { base };
            let to = if Path::new(dir).is_absolute() { PathBuf::from(dir) } else { from?.join(dir) };
            return names.iter().find_map(|n| local_file(n, Some(&to))).map(|p| (p, Some(to)));
        }
        let near = self.dirs.last().map(|d| d.0.as_path());
        let p = [imported, base, near]
            .into_iter()
            .flatten()
            .find_map(|d| names.iter().find_map(|n| local_file(n, Some(d))))?;
        Some((p, None))
    }

    /// マクロの呼び出し（名前は `e` で終わる）を、引数を入れた中身にする
    fn call(&self, s: &str, name: &str, e: usize) -> Option<(String, usize)> {
        let m = self.macros.get(name)?;
        let mut at = e;
        let mut args: Vec<&str> = Vec::new();
        if let Some(d) = &m.default {
            match group(s, skip_ws(s, at), '[', ']') {
                Some((a, n)) => {
                    args.push(a);
                    at = n;
                }
                None => args.push(d),
            }
        }
        while args.len() < m.args {
            // 書きかけで足りなければ、空の引数
            let (a, n) = arg(s, at).unwrap_or(("", at));
            args.push(a);
            at = n;
        }
        if m.args == 0 {
            // TeX と同じく、名前の後ろの空白は読み飛ばす
            at += s[at..].len() - s[at..].trim_start_matches([' ', '\t']).len();
        }
        let mut out = String::with_capacity(m.body.len());
        let mut rest = m.body.as_str();
        while let Some(h) = rest.find('#') {
            out.push_str(&rest[..h]);
            rest = &rest[h + 1..];
            match rest.chars().next().and_then(|c| c.to_digit(10)) {
                Some(n) => {
                    out.push_str(args.get((n as usize).wrapping_sub(1)).copied().unwrap_or(""));
                    rest = &rest[1..];
                }
                None => out.push('#'),
            }
        }
        out.push_str(rest);
        Some((out, at))
    }
}

/// `\input` などの、フォルダ（`\import` だけ）とファイルと、その次の位置（`e` は名前の終わり）
fn input_args<'a>(s: &'a str, name: &str, e: usize) -> Option<(Option<&'a str>, &'a str, usize)> {
    let e = if s[e..].starts_with('*') { e + 1 } else { e };
    if name.contains("import") || name.contains("from") {
        let (dir, n) = group(s, skip_ws(s, e), '{', '}')?;
        let (file, end) = group(s, skip_ws(s, n), '{', '}')?;
        return Some((Some(dir), file, end));
    }
    let at = skip_ws(s, e);
    if let Some((file, end)) = group(s, at, '{', '}') {
        return Some((None, file, end));
    }
    // \input a.tex（空白まで）
    let n = s[at..].find(|c: char| c.is_whitespace() || "{}%".contains(c)).unwrap_or(s.len() - at);
    (name == "input" && n > 0 && at > e).then(|| (None, &s[at..at + n], at + n))
}

/// 読んだ定義（扱えないものは None）と、その次の位置
type Definition<'a> = (Option<(&'a str, Macro)>, usize);

/// 定義を読む（`e` は、定義のコマンドの名前の終わり）。形が違えば None（写すだけにする）
fn definition<'a>(s: &'a str, kind: &str, e: usize) -> Option<Definition<'a>> {
    let mut at = e;
    if s[at..].starts_with('*') {
        at += 1;
    }
    at = skip_ws(s, at);
    let plain = |n: &'a str| {
        let n = n.trim().strip_prefix('\\')?;
        (!n.is_empty() && n.bytes().all(|b| b.is_ascii_alphabetic())).then_some(n)
    };
    if kind == "def" {
        let n = name_end(s, s[at..].starts_with('\\').then_some(at + 1)?);
        let name = plain(&s[at..n]);
        // #1#2 だけの、区切りの無い引数
        let b = s[n..].find('{').map(|b| n + b)?;
        let params = s[n..b].trim();
        let simple = params.bytes().enumerate().all(|(i, c)| if i % 2 == 0 { c == b'#' } else { c.is_ascii_digit() });
        let (body, end) = group(s, b, '{', '}')?;
        let m = Macro { args: params.len() / 2, default: None, body: body.to_string() };
        return Some((name.filter(|_| simple).map(|n| (n, m)), end));
    }
    let (name, n) = arg(s, at)?;
    at = skip_ws(s, n);
    let (mut args, mut default) = (0, None);
    if let Some((k, n)) = group(s, at, '[', ']') {
        args = k.trim().parse().unwrap_or(0).min(9);
        at = skip_ws(s, n);
        if let Some((d, n)) = group(s, at, '[', ']') {
            default = Some(d.to_string());
            at = n;
        }
    }
    let (body, end) = arg(s, at)?;
    let body = if kind == "DeclareMathOperator" { format!("\\operatorname{{{body}}} ") } else { body.to_string() };
    Some((plain(name).map(|n| (n, Macro { args, default, body })), end))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn x(s: &str) -> String {
        expand(s, None).text
    }

    #[test]
    fn マクロを広げる() {
        assert_eq!(x("\\newcommand{\\R}{\\mathbb{R}}$x \\in \\R$"), "$x \\in \\mathbb{R}$");
        assert_eq!(x("\\newcommand\\kw[1]{\\textbf{#1}}\\kw{a \\kw b}"), "\\textbf{a \\textbf{b}}");
        assert_eq!(x("\\newcommand{\\n}[2][x]{#1-#2}\\n{a} \\n[y]{b}"), "x-a y-b");
        assert_eq!(x("\\def\\p#1#2{(#1,#2)}\\p ab"), "(a,b)");
        assert_eq!(x("\\DeclareMathOperator*{\\argmax}{arg\\,max}\\argmax_x"), "\\operatorname{arg\\,max} _x");
        // 入れ子と、後ろの文字
        assert_eq!(
            x("\\newcommand{\\a}{\\alpha}\\newcommand{\\b}{\\a\\a}\\b x \\b{}"),
            "\\alpha\\alpha x \\alpha\\alpha{}"
        );
        assert_eq!(x("\\renewcommand{\\section}{x}\\section{a}"), "\\section{a}");
    }

    #[test]
    fn マクロを広げない所() {
        for s in [
            "\\verb|\\R| % \\R\n\\\\R \\Rr\n",
            "\\begin{verbatim}\n\\R\n\\end{verbatim}\n",
            "\\begin{lstlisting}[language=C]\n\\R\n\\end{lstlisting}\n",
        ] {
            assert_eq!(x(&format!("\\newcommand{{\\R}}{{r}}{s}")), s);
        }
    }

    #[test]
    fn 自分を呼ぶマクロでも止まり_位置が分かる() {
        assert!(x("\\newcommand{\\x}{\\x\\x}\\x").len() < 200_000);
        let s = "\\newcommand{\\R}{abc}x\\R y";
        let e = expand(s, None);
        assert_eq!(e.text, "xabcy");
        let at = |t: &str| s.rfind(t).unwrap();
        assert_eq!([0, 1, 3, 4].map(|i| e.source(i)), [at("x"), at("\\R"), at("\\R"), at("y")]);
        // 書きかけ
        for (i, _) in s.char_indices() {
            expand(&s[..i], None);
        }
    }

    #[test]
    fn 分けたファイルをつなぐ() {
        let dir = std::env::temp_dir().join(format!("syake-tex-input-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("ch/fig")).unwrap();
        let w = |n: &str, t: &str| std::fs::write(dir.join(n), t).unwrap();
        w("macros.tex", "\\newcommand{\\R}{r}\n");
        w("ch/a.tex", "A \\R\\input{ch/b}\\input{c}% 終わり");
        w("ch/b.tex", "B\n\\endinput\n捨てる\n");
        w("ch/c.tex", "C\\input{ch/a}\n");
        w("ch/sub.tex", "\\documentclass[../m]{subfiles}\n%\\begin{document}\n\\begin{document}S\\end{document}\nX");
        w("ch/fig/f.tex", "F\\subimport{../}{b}");
        w("t.tikz", "\\draw;");
        let t = |s: &str| expand(s, Some(&dir)).text;
        // 文書のフォルダから、無ければ読んでいるファイルのフォルダから。自分を読むものは残す
        assert_eq!(t("\\input{macros}\\input ch/a.tex z"), "\nA rB\nC\\input{ch/a}\n% 終わり\n z");
        assert_eq!(t("x\\include{ch/b}y"), "x\n\nB\n\n\ny");
        assert_eq!(t("\\includeonly{ch/a}\\include{ch/b}"), "\\input{ch/b}");
        assert_eq!(t("\\subfile{ch/sub}"), "S\n");
        assert_eq!(t("\\import{ch/fig/}{f}"), "FB\n");
        assert_eq!(t("\\newcommand{\\d}{ch}\\input{\\d/b}"), "B\n");
        // 読めないもの、図の命令、コメントの中
        assert_eq!(t("\\input{none}\\import{q/}{r}\\input{t.tikz}"), "\\input{none}\\input{q/r}\\input{t.tikz}");
        assert_eq!(t("% \\input{ch/b}\n"), "% \\input{ch/b}\n");
        // 位置は \input の所
        let e = expand("ab\\input{ch/b}cd", Some(&dir));
        assert_eq!((e.text.as_str(), [1, 2, 4, 5].map(|i| e.source(i))), ("abB\ncd", [1, 2, 14, 15]));
        assert_eq!(e.files, [dir.join("ch/b.tex")]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
