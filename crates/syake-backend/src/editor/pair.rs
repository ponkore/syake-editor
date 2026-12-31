//! 括弧と引用符の自動補完（emacs の electric-pair-mode、smartparens。設定の editor.smartparens）。
//!
//! 編集できるバッファで（シェルと、拡張が作った専用のバッファを除く）:
//! - 開き括弧（`(` `[` `{`）や引用符を打つと、対の閉じ括弧を入れて、ポイントは間に置く
//! - リージョンがあるときに打つと、リージョンを囲む（ポイントは、もとの側の中身の端）
//! - 閉じ括弧や引用符を打ったとき、ポイントの直後が同じ文字なら、入れずに飛び越える
//! - 空の対（`()` の間）の DEL は、両方を消す
//! - 空の対の間の RET は、間に行を開く（字下げが有効なとき。emacs の
//!   electric-pair-open-newline-between-pairs）
//!
//! 対を入れないのは: 直後が語の文字（`(foo` の前）、直後が同じ文字、エスケープ（`\`）の直後。引用符では
//! さらに、直前が語の文字（`don't`、Rust の `'a`）か、文字列やコメントの中のとき
//!
//! 設定の `editor.pairs` で、対を足せる（`「」`、`$$` など。開きと閉じが同じなら、引用符と同じ扱い）。
//! 2 文字以上の対は、開きと閉じを空白で区切って書く（`<% %>`、`begin end`）。記号で終わる開きは、打ち終えたときに
//! 閉じを入れる（語は、ふつうの文章でも打つので、入れない）。
//!
//! 言語の無いバッファ（.txt など）では、括弧だけを対にする（引用符は、ふつうの文章の記号なので。emacs の
//! text-mode と同じ）。対にする引用符は言語ごと（Rust と Lisp の `'`、Lisp の `` ` `` は quote なので対にしない）。文字列や
//! コメントの中かは、構文木があればそれで、無ければ軽い走査で見分ける（`delim`。`sexp` と同じ）。

use super::Editor;
use super::commands::word_class;
use super::delim::ends_inside;

/// 対にする括弧（どの言語でも同じ）
pub(super) const BRACKETS: &[(char, char)] = &[('(', ')'), ('[', ']'), ('{', '}')];

/// 言語ごとの、対にする引用符（文字列の区切りとしても使う）
pub(super) fn quotes(lang: &str) -> &'static [char] {
    match lang {
        // ' はライフタイム（`'a`）なので対にしない
        "rust" => &['"'],
        // ' は quote、` は quasiquote
        l if crate::syntax::is_lisp(l) => &['"'],
        // " と ' はふつうの引用符。` はインラインのコード
        "markdown" | "asciidoc" => &['`'],
        // " と ' はふつうの引用符（` と ' で囲む）。$ は数式だが、対にはしない（AUCTeX の既定と同じ）
        "latex" => &[],
        // 強調の印（* / = ~ など）は、見出しやリストの印、パスにも使うので対にしない
        "org" => &[],
        // Vim の " はコメントの印でもある
        "vim" => &['\''],
        "diff" | "log" => &[],
        "json" => &['"'],
        // ` はテンプレート文字列、コマンド置換
        "javascript" | "javascriptreact" | "typescript" | "typescriptreact" | "shellscript" => &['"', '\'', '`'],
        l => crate::syntax::rules(l).map_or(&['"', '\''], |r| r.quotes),
    }
}

/// `c` が開き括弧なら、その閉じ括弧
pub(super) fn closer_of(c: char) -> Option<char> {
    BRACKETS.iter().find(|p| p.0 == c).map(|p| p.1)
}

/// 語の文字（記号の中の文字。`_` も語として扱う）
pub(super) fn is_word(c: char) -> bool {
    word_class(c) != 0 || c == '_'
}

/// バッファで対にする文字（括弧、言語の引用符、設定の `editor.pairs`）
#[derive(Clone, Debug)]
pub(super) struct Pairs {
    /// 開きと閉じが違うもの
    pub brackets: Vec<(char, char)>,
    /// 開きと閉じが同じもの
    pub quotes: Vec<char>,
    /// 2 文字以上のもの
    pub wide: Vec<(String, String)>,
}

impl Pairs {
    pub fn new(quotes: &[char], more: &[String]) -> Self {
        let mut p = Self { brackets: BRACKETS.to_vec(), quotes: quotes.to_vec(), wide: Vec::new() };
        for m in more {
            if let Some((a, b)) = m.split_once(' ') {
                p.wide.push((a.to_string(), b.to_string()));
                continue;
            }
            let mut cs = m.chars();
            match (cs.next(), cs.next()) {
                (Some(a), Some(b)) if a == b => p.quotes.push(a),
                (Some(a), Some(b)) => p.brackets.push((a, b)),
                _ => {}
            }
        }
        p
    }

    /// `c` が開き括弧なら、その閉じ括弧
    pub fn closer_of(&self, c: char) -> Option<char> {
        self.brackets.iter().find(|p| p.0 == c).map(|p| p.1)
    }

    pub fn is_closer(&self, c: char) -> bool {
        self.brackets.iter().any(|p| p.1 == c)
    }

    /// 2 文字以上の対の、いちばん長い印の長さ
    fn longest(&self) -> usize {
        self.wide.iter().map(|(a, b)| a.len().max(b.len())).max().unwrap_or(0)
    }

    /// `c` を開きか閉じに持つ対
    pub fn with(&self, c: char) -> Option<(char, char)> {
        let q = self.quotes.contains(&c).then_some((c, c));
        self.brackets.iter().find(|p| p.0 == c || p.1 == c).copied().or(q)
    }
}

impl Editor {
    /// このバッファで括弧を自動で閉じるか
    pub(super) fn smartparens(&self, id: u32) -> bool {
        let e = self.cur(id);
        // 拡張が作った専用のバッファ（*Edit Macro* など。書くのは文章でもプログラムでもない）では働かない
        let special = e.ext_mode.is_some() && e.lang.is_none() && e.file.is_none();
        self.local(id).smartparens && e.comint.is_none() && !e.read_only && !special
    }

    /// このバッファの対（設定で足したものを含む）
    pub(super) fn pairs(&self, id: u32) -> Pairs {
        Pairs::new(self.cur(id).lang.map_or(&[], |l| quotes(l.name)), &self.local(id).pairs)
    }

    /// このバッファの言語の名前（決まっていなければ空）
    pub(super) fn lang_name(&self, id: u32) -> &'static str {
        self.cur(id).lang.map_or("", |l| l.name)
    }

    /// `pos` が文字列やコメントの中か（構文木があればそれで、無ければ軽い走査で）
    pub(super) fn in_string_or_comment(&self, id: u32, pos: usize) -> bool {
        let e = self.cur(id);
        if let Some(r) = e.syntax.as_ref().and_then(|s| s.in_string_or_comment(pos)) {
            return r;
        }
        let b = &e.buf;
        let start = self.scan_start(id, b.line_start(b.line_of(pos)));
        ends_inside(&b.slice(start..pos), self.lang_name(id), start == 0)
    }

    /// ポイントの前後の文字
    fn around(&self, id: u32) -> (Option<char>, Option<char>) {
        let b = self.buf(id);
        let p = self.point(id);
        let after = b.slice(p..b.next_char(p)).chars().next();
        let before = (p > 0).then(|| b.slice(b.prev_char(p)..p).chars().next()).flatten();
        (before, after)
    }

    /// self-insert-command の代わりに、対を入れる・飛び越える・リージョンを囲む。扱ったら true
    pub(super) fn sp_insert(&mut self, id: u32, c: char) -> bool {
        if !self.smartparens(id) {
            return false;
        }
        let pairs = self.pairs(id);
        let quote = pairs.quotes.contains(&c);
        let close = pairs.closer_of(c);
        if let Some(close) = self.wide_typed(id, c, &pairs) {
            let p = self.point(id);
            if !close.is_empty() {
                self.edit(id, p..p, &format!("{c}{close}"));
            }
            self.set_point(id, p + c.len_utf8());
            return true;
        }
        // リージョンがあれば囲む
        if (close.is_some() || quote)
            && self.cur(id).mark_active
            && let Ok(r) = self.region(id)
            && !r.is_empty()
        {
            self.sp_wrap(id, r, c, close.unwrap_or(c));
            return true;
        }
        let (before, after) = self.around(id);
        // 直後が同じ閉じ括弧（引用符）なら、入れずに飛び越える
        if (pairs.is_closer(c) || quote) && after == Some(c) {
            let q = self.buf(id).next_char(self.point(id));
            self.set_point(id, q);
            return true;
        }
        let Some(close) = close.or(quote.then_some(c)) else { return false };
        // 入れないとき
        if before == Some('\\') || after == Some(c) || after.is_some_and(is_word) {
            return false;
        }
        if quote && (before.is_some_and(is_word) || before == Some(c) || self.in_string_or_comment(id, self.point(id)))
        {
            return false;
        }
        let p = self.point(id);
        let text: String = [c, close].iter().collect();
        self.edit(id, p..p, &text);
        self.set_point(id, p + c.len_utf8());
        true
    }

    /// ポイントの前後の、`n` バイトまでのテキスト
    fn beside(&self, id: u32, n: usize) -> (String, String) {
        let (b, p) = (self.buf(id), self.point(id));
        let lo = (p.saturating_sub(n)..=p).find(|&i| b.is_char_boundary(i)).unwrap_or(p);
        let hi = (p..=(p + n).min(b.len_bytes())).rev().find(|&i| b.is_char_boundary(i)).unwrap_or(p);
        (b.slice(lo..p), b.slice(p..hi))
    }

    /// `c` を打つと、2 文字以上の対の開きを打ち終えるなら、入れる閉じを、閉じの上で同じ文字を打つなら（飛び越える）、
    /// 空の文字列を返す
    pub(super) fn wide_typed(&self, id: u32, c: char, pairs: &Pairs) -> Option<String> {
        if is_word(c) || pairs.wide.is_empty() || self.cur(id).mark_active {
            return None;
        }
        let (before, after) = self.beside(id, pairs.longest());
        let over = |(_, close): &(String, String)| {
            close.char_indices().any(|(k, d)| d == c && after.starts_with(&close[k..]) && before.ends_with(&close[..k]))
        };
        if pairs.wide.iter().any(over) {
            return Some(String::new());
        }
        let typed = |(open, _): &&(String, String)| open.strip_suffix(c).is_some_and(|o| before.ends_with(o));
        let (_, close) = pairs.wide.iter().filter(typed).max_by_key(|(open, _)| open.len())?;
        if after.starts_with(is_word) {
            return None;
        }
        // `{%` の `{` で入った `}` のように、閉じの終わりがもうあれば、残りだけを入れる
        let there = close.char_indices().map(|(k, _)| k).find(|k| after.starts_with(&close[*k..]));
        Some(close[..there.unwrap_or(close.len())].to_string())
    }

    /// リージョンを `open` と `close` で囲む（ポイントは、もとの側の中身の端）
    fn sp_wrap(&mut self, id: u32, r: std::ops::Range<usize>, open: char, close: char) {
        let at_start = self.point(id) == r.start;
        self.edit(id, r.end..r.end, &close.to_string());
        self.edit(id, r.start..r.start, &open.to_string());
        let inside = if at_start { r.start + open.len_utf8() } else { r.end + open.len_utf8() };
        self.set_point(id, inside);
        self.cur_mut(id).mark_active = false;
    }

    /// DEL の代わりに、空の対（`()` の間）なら両方を消す。扱ったら true
    pub(super) fn sp_delete_pair(&mut self, id: u32) -> bool {
        if !self.smartparens(id) {
            return false;
        }
        let (before, after) = self.around(id);
        let (Some(b), Some(a)) = (before, after) else { return false };
        let pairs = self.pairs(id);
        let (lt, rt) = self.beside(id, pairs.longest());
        // 語の対（begin と end）は、消した語を打ち直せるように、1 文字ずつ消す
        let symbols = |(a, b): &&(String, String)| !a.ends_with(is_word) && lt.ends_with(a) && rt.starts_with(b);
        if let Some((a, b)) = pairs.wide.iter().find(symbols) {
            let p = self.point(id);
            self.edit(id, p - a.len()..p + b.len(), "");
            self.set_point(id, p - a.len());
            return true;
        }
        let pair = pairs.closer_of(b) == Some(a) || (b == a && pairs.quotes.contains(&b));
        if !pair {
            return false;
        }
        let p = self.point(id);
        let range = p - b.len_utf8()..p + a.len_utf8();
        self.edit(id, range.clone(), "");
        self.set_point(id, range.start);
        true
    }

    /// RET の代わりに、空の対の間に行を開く。扱ったら true
    pub(super) fn sp_newline(&mut self, id: u32) -> bool {
        if !self.smartparens(id) || !self.electric_indent(id) {
            return false;
        }
        let (before, after) = self.around(id);
        match (before, after) {
            (Some(b), Some(a)) if closer_of(b) == Some(a) => {}
            _ => return false,
        }
        let p = self.point(id);
        self.edit(id, p..p, "\n\n");
        self.set_point(id, p + 1);
        let mid = self.buf(id).line_of(p + 1);
        // 閉じ括弧の行を先に字下げする（中の行の字下げは、開いた行から決まる）
        let col = self.calc_indent(id, mid + 1);
        self.indent_line_to(id, mid + 1, col);
        let col = self.calc_indent(id, mid);
        self.indent_line_to(id, mid, col);
        true
    }
}
