//! 段落の詰め直し（M-q。emacs の fill-paragraph）。
//!
//! - ポイントのある段落の行をつなぎ、`editor.fill_column`（既定 70 桁）に収まるように折り返す。リージョンがあれば、
//!   その中の段落をすべて詰め直す
//! - 段落: 空の行（行の頭だけの行も）で区切った行の並び。箇条書きの印（`- `、`* `、`+ `、`1. `、`・` など）で始まる行と、
//!   行の頭（下の）が変わる行も、新しい段落の始まりにする。Markdown の見出し（`#`）、コードブロックの囲み（```）、
//!   表（`|`）の行は、段落に入れない
//! - 行の頭（fill prefix）: 行の始めの空白と、コメントの印（`//`、`#`、`;`、`*` など。言語で決める）と、引用の `>`。
//!   1 行目は 1 行目の頭のまま、2 行目からは 2 行目の頭（1 行だけの段落なら 1 行目の頭。箇条書きの印は同じ幅の空白に）
//!   を付ける（emacs の adaptive-fill-mode）
//! - プログラムの言語のバッファでは、コメントの中だけを詰め直す（コードはそのまま）
//! - 日本語: 空白の無いところでも、全角の文字の間で折り返す。行頭に来てはいけない文字（`、。）」` など）と、行末に来ては
//!   いけない文字（`「（` など）を避ける（禁則）。行をつなぐとき、全角の文字どうしの間には空白を入れない
//! - 1 回の undo で戻せる。中身が変わらなければバッファを変えない。ポイントは、同じ文字の前に保つ

use std::ops::Range;
use syake_i18n::tr;

use super::Editor;
use super::render::{Metrics, width_of};

/// 行頭に来てはいけない文字
pub(super) const NO_START: &str = "、。，．,.)）]］}｝〕〉》」』】〙〗〟’”｠»ゝゞーァィゥェォッャュョヮヵヶぁぃぅぇぉっゃゅょゎゕゖㇰㇱㇲㇳㇴㇵㇶㇷㇸㇹㇺㇻㇼㇽㇾㇿ々〻‐゠–〜～?!？！‼⁇⁈⁉・:;：；/";
/// 行末に来てはいけない文字
pub(super) const NO_END: &str = "(（[［{｛〔〈《「『【〘〖〝‘“｟«";

/// 言語のコメントの印（長いものを先に）
fn comment_marks(lang: Option<&str>) -> &'static [&'static str] {
    match lang {
        Some(
            "rust" | "javascript" | "javascriptreact" | "typescript" | "typescriptreact" | "json" | "php" | "css"
            | "scss" | "less",
        ) => &["//!", "///", "//", "/**", "/*", "*/", "*", "#"],
        Some("python" | "toml" | "shellscript" | "dockerfile") => &["#"],
        Some("vim") => &["\""],
        Some("diff" | "log") => &[],
        Some(l) if crate::syntax::is_lisp(l) => &[";"],
        Some("markdown" | "html" | "asciidoc") => &[],
        Some("latex") => &["%"],
        // `#` の後に空白が要る（`#+title:` などと分ける）
        Some("org") => &["# "],
        Some(l) if crate::syntax::rules(l).is_some() => crate::syntax::rules(l).map_or(&[], |r| r.comments),
        _ => &["//", "#", ";", "%", "--"],
    }
}

/// プログラムの言語（コメントの中だけを詰め直す）
fn is_prog(lang: Option<&str>) -> bool {
    !matches!(lang, None | Some("markdown" | "html" | "asciidoc" | "latex" | "org"))
}

/// 1 行を、行の頭（空白、コメントの印、引用）と中身に分ける。中身の先頭のバイト位置を返す
fn split_prefix(line: &str, marks: &[&str]) -> usize {
    let mut i = 0;
    loop {
        let rest = &line[i..];
        let ws = rest.len() - rest.trim_start_matches([' ', '\t']).len();
        i += ws;
        let rest = &line[i..];
        if let Some(m) = marks.iter().find(|m| rest.starts_with(**m)) {
            // `;;;` や `###` のように続く印は、まとめて頭に入れる
            let c = m.chars().next().expect("空でない");
            let n = if m.len() == 1 { rest.len() - rest.trim_start_matches(c).len() } else { m.len() };
            i += n;
            continue;
        }
        if rest.starts_with('>') {
            i += 1;
            continue;
        }
        return i;
    }
}

/// 行の頭のうち、コメントの印と引用だけ（段落の区切りを比べる）
fn marker_of(prefix: &str) -> String {
    prefix.chars().filter(|c| !c.is_whitespace()).collect()
}

/// 箇条書きの印で始まれば、その印（後ろの空白を含む）のバイトの長さ
fn bullet_len(body: &str) -> Option<usize> {
    let mut it = body.char_indices();
    let (_, c) = it.next()?;
    let after = |i: usize| {
        let rest = &body[i..];
        let ws = rest.len() - rest.trim_start_matches([' ', '\t']).len();
        (ws > 0).then_some(i + ws)
    };
    match c {
        '-' | '*' | '+' => after(1),
        // LaTeX の `\item`（`\item[ラベル]` も）
        '\\' if body.starts_with("\\item") => {
            let rest = &body[5..];
            match rest.chars().next() {
                None => Some(5),
                Some('[') => rest.find(']').map(|i| after(5 + i + 1).unwrap_or(5 + i + 1)),
                Some(c) if c.is_ascii_alphabetic() => None,
                Some(_) => Some(after(5).unwrap_or(5)),
            }
        }
        '・' | '•' | '●' | '○' | '■' | '□' | '◆' | '※' => {
            let n = c.len_utf8();
            Some(after(n).unwrap_or(n))
        }
        '0'..='9' => {
            let digits = body.len() - body.trim_start_matches(|c: char| c.is_ascii_digit()).len();
            let rest = &body[digits..];
            (rest.starts_with('.') || rest.starts_with(')')).then(|| after(digits + 1)).flatten()
        }
        _ => None,
    }
}

/// 段落に入れない行（空、見出し、コードブロックの囲み、表）
fn is_separator(body: &str, lang: Option<&str>) -> bool {
    let b = body.trim();
    if b.is_empty() || b.starts_with("```") || b.starts_with("~~~") || b.starts_with('|') {
        return true;
    }
    match lang {
        Some("markdown") => b.starts_with('#'),
        // 見出し（`==`）、属性の行（`:toc: left`、`[source,rust]`）、コメント、ブロックの区切り（`----`、`....` など）
        Some("asciidoc") => {
            b.starts_with('=')
                || b.starts_with('[')
                || b.starts_with("//")
                || (b.starts_with(':') && b[1..].contains(':'))
                || is_rule(b)
        }
        Some("latex") => is_latex_separator(b),
        Some("org") => is_org_separator(b),
        _ => false,
    }
}

/// 同じ記号を 4 つ以上並べた行（AsciiDoc のブロックの区切り）
fn is_rule(b: &str) -> bool {
    let mut cs = b.chars();
    let Some(c) = cs.next() else { return false };
    "-.=*_+/".contains(c) && b.chars().count() >= 4 && cs.all(|x| x == c)
}

/// Org の段落の区切り: 見出し、`#+` の行、引き出しと等幅の行、予定、LaTeX の環境、横線
fn is_org_separator(b: &str) -> bool {
    let stars = b.len() - b.trim_start_matches('*').len();
    b.starts_with("#+")
        || b == "#"
        || (stars > 0 && b[stars..].starts_with(' '))
        || b == ":"
        || b.starts_with(": ")
        || (b.starts_with(':') && b[1..].split_once(':').is_some_and(|(n, _)| !n.is_empty() && !n.contains(' ')))
        || ["SCHEDULED:", "DEADLINE:", "CLOSED:", "\\begin{", "\\end{"].iter().any(|p| b.starts_with(p))
        || (b.len() >= 5 && b.bytes().all(|c| c == b'-'))
}

/// LaTeX の段落の区切り（emacs の latex-mode の paragraph-separate と同じ考え方）: 環境の始めと終わり、見出しなどの
/// コマンドの行、別行立ての数式の区切り（`\[`、`\]`、`$$`）
fn is_latex_separator(b: &str) -> bool {
    const COMMANDS: &[&str] = &[
        "begin",
        "end",
        "part",
        "chapter",
        "section",
        "subsection",
        "subsubsection",
        "paragraph",
        "subparagraph",
        "documentclass",
        "usepackage",
        "title",
        "author",
        "date",
        "maketitle",
        "tableofcontents",
        "label",
        "caption",
        "par",
        "newpage",
        "clearpage",
        "input",
        "include",
        "bibliography",
        "bibliographystyle",
    ];
    if b == "$$" || b.starts_with("\\[") || b.starts_with("\\]") {
        return true;
    }
    let Some(rest) = b.strip_prefix('\\') else { return false };
    let word: String = rest.chars().take_while(|c| c.is_ascii_alphabetic()).collect();
    COMMANDS.contains(&word.as_str())
}

/// 全角の文字（空白が無くても、その前後で折り返せる）
pub(super) fn is_wide(c: char) -> bool {
    matches!(c as u32,
        0x1100..=0x115F | 0x2E80..=0x303E | 0x3041..=0x33FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF
        | 0xA000..=0xA4CF | 0xAC00..=0xD7A3 | 0xF900..=0xFAFF | 0xFE30..=0xFE4F | 0xFF00..=0xFF60
        | 0xFFE0..=0xFFE6 | 0x20000..=0x3FFFD)
}

/// 折り返しの単位（語か全角の 1 文字）。`space` は前に空白があったか
struct Atom<'a> {
    text: &'a str,
    space: bool,
}

/// 中身を、折り返しの単位に分ける
fn atoms(text: &str) -> Vec<Atom<'_>> {
    let mut out = Vec::new();
    for (wi, word) in text.split_whitespace().enumerate() {
        let mut start = 0;
        let chars: Vec<(usize, char)> = word.char_indices().collect();
        for (k, &(i, c)) in chars.iter().enumerate() {
            // 全角の文字の後ろか、次が全角の文字なら、そこで区切れる
            let next_wide = chars.get(k + 1).is_some_and(|&(_, n)| is_wide(n));
            if is_wide(c) || next_wide {
                let end = i + c.len_utf8();
                out.push(Atom { text: &word[start..end], space: wi > 0 && start == 0 });
                start = end;
            }
        }
        if start < word.len() {
            out.push(Atom { text: &word[start..], space: wi > 0 && start == 0 });
        }
    }
    out
}

/// 行をつないで中身にする（全角の文字どうしの間には空白を入れない）
fn join(bodies: &[&str]) -> String {
    let mut out = String::new();
    for b in bodies {
        let b = b.trim();
        if b.is_empty() {
            continue;
        }
        let wide_join = out.chars().last().is_some_and(is_wide) && b.chars().next().is_some_and(is_wide);
        if !out.is_empty() && !wide_join {
            out.push(' ');
        }
        out.push_str(b);
    }
    out
}

/// 中身を折り返す。`first` と `rest` は 1 行目と 2 行目からの頭
fn wrap(text: &str, first: &str, rest: &str, column: usize, m: Metrics) -> String {
    let atoms = atoms(text);
    let mut lines: Vec<Vec<&Atom>> = vec![Vec::new()];
    let mut width = width_of(first, m);
    for a in &atoms {
        let line = lines.last_mut().expect("空にしない");
        let w = width_of(a.text, m) + usize::from(a.space && !line.is_empty());
        let no_start = a.text.chars().count() == 1 && a.text.chars().all(|c| NO_START.contains(c));
        if !line.is_empty() && width + w > column && !no_start {
            // 行末に来てはいけない文字は、次の行へ送る
            let mut carry = Vec::new();
            while line.len() > 1 && line.last().is_some_and(|l| l.text.chars().all(|c| NO_END.contains(c))) {
                carry.insert(0, line.pop().expect("上で確かめた"));
            }
            lines.push(carry);
            let line = lines.last().expect("入れた");
            width = width_of(rest, m)
                + line
                    .iter()
                    .enumerate()
                    .map(|(i, l)| width_of(l.text, m) + usize::from(i > 0 && l.space))
                    .sum::<usize>();
        }
        let line = lines.last_mut().expect("空にしない");
        width += width_of(a.text, m) + usize::from(a.space && !line.is_empty());
        line.push(a);
    }
    let mut out = String::new();
    for (i, line) in lines.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        let head = if i == 0 { first } else { rest };
        let mut s = String::new();
        for (k, a) in line.iter().enumerate() {
            if k > 0 && a.space {
                s.push(' ');
            }
            s.push_str(a.text);
        }
        // 中身の無い行に、頭の後ろの空白を残さない
        if s.is_empty() {
            out.push_str(head.trim_end());
        } else {
            out.push_str(head);
            out.push_str(&s);
        }
    }
    out
}

impl Editor {
    /// M-q: 段落を詰め直す（リージョンがあれば、その中の段落をすべて）
    pub(super) fn fill_paragraph(&mut self, id: u32) -> Result<(), String> {
        let e = self.cur(id);
        let region = (e.mark_active && e.mark_set).then(|| self.region(id)).transpose()?;
        let b = self.buf(id);
        let (mut line, last) = match &region {
            Some(r) => {
                // 終わりがある行（行の先頭なら、その前の行）まで
                let end = b.line_of(r.end);
                let end = if end > b.line_of(r.start) && b.line_start(end) == r.end { end - 1 } else { end };
                (b.line_of(r.start), end)
            }
            None => (b.line_of(self.point(id)), b.line_of(self.point(id))),
        };
        // 詰め直すと行の数が変わるので、終わりの行は後ろから数えて覚える
        let after = b.line_count() - last;
        let mut filled = 0;
        let mut reason = None;
        while line + after <= self.buf(id).line_count() {
            match self.paragraph_at(id, line) {
                Ok(lines) => {
                    let n = self.fill_lines(id, lines.clone());
                    filled += 1;
                    line = lines.start + n;
                }
                Err(e) => {
                    reason.get_or_insert(e);
                    line += 1;
                }
            }
            if region.is_none() {
                break;
            }
        }
        if filled == 0 {
            return Err(reason.unwrap_or_else(|| tr!("No paragraph to fill")));
        }
        if region.is_some() {
            self.cur_mut(id).mark_active = false;
        }
        Ok(())
    }

    /// `line` の行を含む段落の行の範囲
    fn paragraph_at(&self, id: u32, line: usize) -> Result<Range<usize>, String> {
        let lang = self.cur(id).lang.map(|l| l.name);
        let marks = comment_marks(lang);
        let b = self.buf(id);
        let get = |l: usize| {
            let s = b.line(l);
            let s = s.trim_end_matches(['\n', '\r']).to_string();
            let i = split_prefix(&s, marks);
            let marker = marker_of(&s[..i]);
            (s[i..].to_string(), marker)
        };
        let (body, marker) = get(line);
        if is_separator(&body, lang) {
            return Err(tr!("Not in a paragraph"));
        }
        if is_prog(lang) && marker.is_empty() {
            return Err(tr!("In programs, only comments are filled"));
        }
        let same = |l: usize| {
            let (bd, mk) = get(l);
            !is_separator(&bd, lang) && mk == marker
        };
        let mut start = line;
        while start > 0 && bullet_len(&get(start).0).is_none() && same(start - 1) {
            start -= 1;
        }
        let mut end = line + 1;
        let count = b.line_count();
        while end < count && same(end) && bullet_len(&get(end).0).is_none() {
            end += 1;
        }
        Ok(start..end)
    }

    /// 行の範囲を詰め直す。詰め直した後の行の数を返す
    fn fill_lines(&mut self, id: u32, lines: Range<usize>) -> usize {
        let lang = self.cur(id).lang.map(|l| l.name);
        let marks = comment_marks(lang);
        let column = self.local(id).fill_column;
        let m = self.metrics(id);
        let b = self.buf(id);
        let from = b.line_start(lines.start);
        let last = b.line(lines.end - 1);
        let to = b.line_start(lines.end - 1) + last.trim_end_matches(['\n', '\r']).len();
        let old = b.slice(from..to);
        let rows: Vec<&str> = old.split('\n').map(|r| r.trim_end_matches('\r')).collect();
        let pre: Vec<usize> = rows.iter().map(|r| split_prefix(r, marks)).collect();
        let first = &rows[0][..pre[0]];
        let rest = if rows.len() > 1 {
            rows[1][..pre[1]].to_string()
        } else {
            // 1 行だけなら 1 行目の頭。箇条書きの印は、同じ幅の空白にする
            first.to_string()
        };
        let first_body = &rows[0][pre[0]..];
        let (first, first_body, rest) = match bullet_len(first_body) {
            Some(n) => {
                let head = format!("{first}{}", &first_body[..n]);
                let rest =
                    if rows.len() > 1 { rest } else { format!("{first}{}", " ".repeat(width_of(&first_body[..n], m))) };
                (head, &first_body[n..], rest)
            }
            None => (first.to_string(), first_body, rest),
        };
        let bodies: Vec<&str> =
            std::iter::once(first_body).chain(rows.iter().zip(&pre).skip(1).map(|(r, &i)| &r[i..])).collect();
        let text = join(&bodies);
        let new = wrap(&text, &first, &rest, column, m);
        let count = new.split('\n').count();
        if new == old {
            return count;
        }
        // ポイントを、同じ文字（空白でないもの）の前に保つ
        let p = self.point(id);
        let keep = (from..to).contains(&p).then(|| old[..p - from].chars().filter(|c| !c.is_whitespace()).count());
        self.edit(id, from..to, &new);
        if let Some(n) = keep {
            let mut seen = 0;
            let mut off = new.len();
            for (i, c) in new.char_indices() {
                if seen == n && !c.is_whitespace() {
                    off = i;
                    break;
                }
                if !c.is_whitespace() {
                    seen += 1;
                }
            }
            self.set_point(id, from + off);
        }
        count
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const M: Metrics = Metrics { tab: 8, cjk: false };

    #[test]
    fn 行の頭を分ける() {
        let rust = comment_marks(Some("rust"));
        assert_eq!(split_prefix("    // foo", rust), 7);
        assert_eq!(split_prefix("/// foo", rust), 4);
        assert_eq!(split_prefix(" * foo", rust), 3);
        assert_eq!(split_prefix("> > foo", &[]), 4);
        assert_eq!(split_prefix(";;; foo", comment_marks(Some("scheme"))), 4);
        assert_eq!(split_prefix("foo", rust), 0);
    }

    #[test]
    fn 箇条書きの印() {
        assert_eq!(bullet_len("- foo"), Some(2));
        assert_eq!(bullet_len("12. foo"), Some(4));
        assert_eq!(bullet_len("・項目"), Some(3));
        assert_eq!(bullet_len("-foo"), None);
        assert_eq!(bullet_len("1.5 倍"), None);
    }

    #[test]
    fn 折り返す() {
        let t = "aaa bbb ccc ddd eee";
        assert_eq!(wrap(t, "", "", 11, M), "aaa bbb ccc\nddd eee");
        assert_eq!(wrap(t, "// ", "// ", 10, M), "// aaa bbb\n// ccc ddd\n// eee");
        // 長すぎる語はそのまま
        assert_eq!(wrap("abcdefghijkl x", "", "", 5, M), "abcdefghijkl\nx");
        // 日本語は文字の間で折り返す。禁則
        assert_eq!(wrap("あいうえお。かきく", "", "", 10, M), "あいうえお。\nかきく");
        assert_eq!(wrap("あいう「えお」", "", "", 8, M), "あいう\n「えお」");
        assert_eq!(wrap("日本語 and English", "", "", 10, M), "日本語 and\nEnglish");
    }

    #[test]
    fn 行をつなぐ() {
        assert_eq!(join(&["foo", " bar "]), "foo bar");
        assert_eq!(join(&["日本", "語です"]), "日本語です");
        assert_eq!(join(&["日本", "go"]), "日本 go");
    }
}
