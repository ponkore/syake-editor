//! 字下げ（emacs の electric-indent-mode と indent-for-tab-command。設定の editor.electric_indent）。
//!
//! - 言語の決まったバッファ（Markdown を除く）で、RET は改行して次の行を字下げし、TAB は今の行を字下げする。
//!   閉じ括弧を打ったときも、その前が空白だけなら行を字下げし直す。言語の無いバッファは、これまでどおり
//!   （RET は改行だけ、TAB はタブ）
//! - 字下げの幅は：括弧で決める（言語によらない、軽い方法。tree-sitter の字下げの問い合わせは使わない）
//!   - 前の空でない行の字下げを基にし、その行で開いたまま閉じていない括弧があれば 1 段深くする。Python と YAML は、
//!     `:` で終わる行の次も深くする
//!   - 前の行で、それより前に開いた括弧を閉じていれば、その括弧を開いた行の字下げに戻す
//!   - 行が閉じ括弧で始まれば、対になる括弧を開いた行の字下げにそろえる
//!   - 文字列の中の括弧と、行の末尾のコメントは数えない（引用符と、言語ごとのコメントの印で見分ける、軽い方法）
//! - 1 段の幅とタブを使うかは、editorconfig（indent_size、indent_style）、無ければ設定の editor.indent_width と
//!   editor.indent_tabs（言語ごとにも書ける）。幅の既定は言語ごと（多くは 2、Rust、Python、C#、PHP、SQL、シェルは 4）

use super::Editor;

/// 言語ごとの 1 段の幅の既定
fn default_width(lang: &str) -> usize {
    match lang {
        "rust" | "python" | "csharp" | "php" | "sql" | "shellscript" => 4,
        l => crate::syntax::rules(l).map_or(2, |r| r.indent),
    }
}

/// 行の末尾のコメントの印
pub(super) fn line_comment(lang: &str) -> &'static [&'static str] {
    match lang {
        "python" | "shellscript" | "yaml" | "toml" | "org" | "dockerfile" => &["#"],
        "vim" => &["\""],
        l if crate::syntax::is_lisp(l) => &[";"],
        "sql" => &["--"],
        "latex" => &["%"],
        "php" => &["//", "#"],
        "html" | "css" | "json" | "diff" | "log" => &[],
        l => crate::syntax::rules(l).map_or(&["//"], |r| r.comments),
    }
}

/// 括弧の数え方の結果
#[derive(Debug, PartialEq, Eq)]
struct Count {
    /// 行の中で開いたまま閉じていない括弧の数
    open: usize,
    /// それより前の行で開いた括弧を、この行で閉じた（最初に閉じた括弧の、行の中のバイトの位置）
    first_close: Option<usize>,
    /// コメントを除いた行の末尾の文字（空白を除く）
    last: Option<char>,
}

/// 行の括弧を数える（文字列の中と、行の末尾のコメントは数えない）
fn count(line: &str, comments: &[&str]) -> Count {
    let mut depth: isize = 0;
    let mut first_close = None;
    let mut quote: Option<char> = None;
    let mut last = None;
    let mut it = line.char_indices().peekable();
    while let Some((i, c)) = it.next() {
        if let Some(q) = quote {
            if c == '\\' {
                it.next();
            } else if c == q {
                quote = None;
            }
            last = Some(c);
            continue;
        }
        if comments.iter().any(|m| line[i..].starts_with(m)) {
            break;
        }
        match c {
            '"' | '\'' | '`' => quote = Some(c),
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => {
                depth -= 1;
                if depth < 0 && first_close.is_none() {
                    first_close = Some(i);
                }
            }
            _ => {}
        }
        if !c.is_whitespace() {
            last = Some(c);
        }
    }
    // 前の行の括弧を閉じた後に開いたものだけを数える
    let open = match first_close {
        Some(fc) => {
            let rest = count(&line[fc + 1..], comments);
            rest.open
        }
        None => depth.max(0) as usize,
    };
    Count { open, first_close, last }
}

/// 字下げの桁の数（タブは `tab` 桁まで進む）
fn indent_cols(line: &str, tab: usize) -> usize {
    let mut col = 0;
    for c in line.chars() {
        match c {
            ' ' => col += 1,
            '\t' => col = (col / tab + 1) * tab,
            _ => break,
        }
    }
    col
}

impl Editor {
    /// このバッファで字下げするか
    pub(super) fn electric_indent(&self, id: u32) -> bool {
        let e = self.cur(id);
        self.local(id).electric_indent
            && e.comint.is_none()
            && !e.read_only
            && e.lang.is_some_and(|l| !matches!(l.name, "markdown" | "asciidoc" | "org" | "diff" | "log"))
    }

    /// 1 段の幅と、タブを使うか
    fn indent_unit(&self, id: u32) -> (usize, bool) {
        let s = self.local(id);
        let lang = self.cur(id).lang.map_or("", |l| l.name);
        let width = match s.indent_width {
            0 if s.indent_tabs => s.tab_width,
            0 => default_width(lang),
            n => n,
        };
        (width, s.indent_tabs)
    }

    /// 行 `line`（0 から）の字下げの桁
    pub(super) fn calc_indent(&self, id: u32, line: usize) -> usize {
        let e = self.cur(id);
        let b = &e.buf;
        let lang = e.lang.map_or("", |l| l.name);
        let comments = line_comment(lang);
        let tab = self.local(id).tab_width;
        let (width, _) = self.indent_unit(id);
        let text = |l: usize| b.slice(b.line_start(l)..b.line_end(l));
        // 閉じ括弧で始まる行は、対になる括弧を開いた行にそろえる
        let cur = text(line);
        let trimmed = cur.trim_start();
        if trimmed.starts_with([')', ']', '}']) {
            let at = b.line_start(line) + (cur.len() - trimmed.len());
            if let Some(open) = self.matching_paren(id, at) {
                return indent_cols(&text(b.line_of(open)), tab);
            }
        }
        // 前の空でない行（1000 行まで）
        let Some(prev) = (line.saturating_sub(1000)..line).rev().find(|l| !text(*l).trim().is_empty()) else {
            return 0;
        };
        let ptext = text(prev);
        let c = count(&ptext, comments);
        let mut base = indent_cols(&ptext, tab);
        if let Some(fc) = c.first_close {
            // 前の行で閉じた括弧を開いた行の字下げに戻す
            if let Some(open) = self.matching_paren(id, b.line_start(prev) + fc) {
                base = indent_cols(&text(b.line_of(open)), tab);
            }
        }
        let colon = matches!(lang, "python" | "yaml") && c.last == Some(':');
        if c.open > 0 || colon { base + width } else { base }
    }

    /// 行の字下げを `col` 桁にする（ポイントが字下げの中なら、字下げの後ろへ）
    pub(super) fn indent_line_to(&mut self, id: u32, line: usize, col: usize) {
        let (_, tabs) = self.indent_unit(id);
        let tab = self.local(id).tab_width;
        let b = &self.cur(id).buf;
        let start = b.line_start(line);
        let text = b.slice(start..b.line_end(line));
        let ws = text.len() - text.trim_start_matches([' ', '\t']).len();
        let new = if tabs { "\t".repeat(col / tab) + &" ".repeat(col % tab) } else { " ".repeat(col) };
        let p = self.point(id);
        if text[..ws] != new {
            self.edit(id, start..start + ws, &new);
        }
        if p >= start && p <= start + ws {
            self.set_point(id, start + new.len());
        } else if p > start + ws {
            self.set_point(id, p - ws + new.len());
        }
    }

    /// 行 `line` の、いまの字下げの桁と、字下げするなら何桁か（字下げで意味の変わる言語と、字下げしないバッファでは
    /// None）
    pub(super) fn indentation(&self, id: u32, line: usize) -> (usize, Option<usize>) {
        let b = &self.cur(id).buf;
        let now = indent_cols(&b.line(line), self.local(id).tab_width);
        let safe = self.electric_indent(id) && !matches!(self.lang_name(id), "python" | "yaml");
        (now, safe.then(|| self.calc_indent(id, line)))
    }

    /// 行 `first` から `last` までの字下げを、`by` 桁ずらす（空の行は除く）
    pub(super) fn shift_lines(&mut self, id: u32, first: usize, last: usize, by: isize) {
        for l in first..=last.min(self.cur(id).buf.line_count() - 1) {
            let text = self.cur(id).buf.line(l);
            if !text.trim().is_empty() {
                let col = indent_cols(&text, self.local(id).tab_width).saturating_add_signed(by);
                self.indent_line_to(id, l, col);
            }
        }
    }

    /// RET（electric-indent）: ポイントの前の空白を消して改行し、次の行を字下げする
    pub(super) fn newline_and_indent(&mut self, id: u32) {
        let p = self.point(id);
        let b = &self.cur(id).buf;
        let ls = b.line_start(b.line_of(p));
        let before = b.slice(ls..p);
        let trail = before.len() - before.trim_end_matches([' ', '\t']).len();
        let after = b.slice(p..b.line_end(b.line_of(p)));
        let lead = after.len() - after.trim_start_matches([' ', '\t']).len();
        // 空白だけの行を残さない。ポイントの後ろの空白は、次の行の字下げで置き換える
        self.edit(id, p - trail..p + lead, "\n");
        let q = p - trail + 1;
        self.set_point(id, q);
        let line = self.cur(id).buf.line_of(q);
        let col = self.calc_indent(id, line);
        self.indent_line_to(id, line, col);
    }

    /// TAB（indent-for-tab-command）: 今の行を字下げする。リージョンがあれば、その行すべて
    pub(super) fn indent_for_tab(&mut self, id: u32) {
        let e = self.cur(id);
        if e.mark_active
            && let Ok(r) = self.region(id)
            && !r.is_empty()
        {
            let b = &self.cur(id).buf;
            let (first, last) = (b.line_of(r.start), b.line_of(r.end.saturating_sub(1).max(r.start)));
            for l in first..=last {
                if self
                    .cur(id)
                    .buf
                    .slice(self.cur(id).buf.line_start(l)..self.cur(id).buf.line_end(l))
                    .trim()
                    .is_empty()
                {
                    continue;
                }
                let col = self.calc_indent(id, l);
                self.indent_line_to(id, l, col);
            }
            self.cur_mut(id).mark_active = false;
            return;
        }
        let line = self.cur(id).buf.line_of(self.point(id));
        let col = self.calc_indent(id, line);
        self.indent_line_to(id, line, col);
    }

    /// 閉じ括弧を打った後: その前が空白だけなら、行を字下げし直す
    pub(super) fn electric_close(&mut self, id: u32) {
        let p = self.point(id);
        let b = &self.cur(id).buf;
        let line = b.line_of(p);
        let before = b.slice(b.line_start(line)..p);
        let mut cs = before.trim_start().chars();
        if matches!((cs.next(), cs.next()), (Some(')' | ']' | '}'), None)) {
            let col = self.calc_indent(id, line);
            self.indent_line_to(id, line, col);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 行の括弧を数える() {
        let c = |s: &str| count(s, &["//"]);
        assert_eq!(c("fn main() {"), Count { open: 1, first_close: None, last: Some('{') });
        assert_eq!(c("let s = \"({\"; // ("), Count { open: 0, first_close: None, last: Some(';') });
        assert_eq!(c("    })"), Count { open: 0, first_close: Some(4), last: Some(')') });
        assert_eq!(c("}).then(|x| {"), Count { open: 2, first_close: Some(0), last: Some('{') });
        assert_eq!(indent_cols("\t  x", 8), 10);
    }
}
