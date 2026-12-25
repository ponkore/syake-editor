//! S 式の移動と編集（emacs の forward-sexp など。smartparens の移動に当たる）。
//!
//! - `forward-sexp`（C-M-f）は、空白とコメントと区切りの記号を飛ばしてから、括弧の組（入れ子を数える）、
//!   文字列、記号（語の文字と、言語ごとの記号の文字）のどれかを 1 つ飛び越える。`backward-sexp`（C-M-b）は
//!   その逆。数引数の回数だけ繰り返し、負なら向きを変える
//! - `forward-list` / `backward-list`（C-M-n / C-M-p）は括弧の組だけを飛び越える。`down-list`（C-M-d）は
//!   次の括弧の中へ入り、`backward-up-list`（C-M-u）はいまの括弧の外（開き括弧の前）へ出る
//! - `kill-sexp`（C-M-k）、`mark-sexp`（C-M-SPC。続けて押すと伸ばす）、`transpose-sexps`（C-M-t）
//!
//! 文字列とコメントは、ポイントの前後 64 KiB を行の先頭から走査して見分ける（軽い方法。括弧の対応の強調や
//! 字下げと同じ考え方）。行をまたぐ文字列（Rust の生文字列、Python の `"""`）と、`/* */` のブロックの
//! コメントはまだ数えない。

use super::keymap::Cmd;
use super::pair::{closer_of, is_closer, is_word, quotes};
use super::{Editor, indent::line_comment};
use syake_i18n::tr;

/// 走査する範囲（ポイントの前後それぞれのバイト）
const SCAN_LIMIT: usize = 64 * 1024;

/// バイトごとの区分
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Tok {
    Code,
    Str,
    Comment,
}

/// 走査する窓（バッファの `lo` から始まるテキストと、その区分）
struct Scan {
    text: String,
    toks: Vec<Tok>,
    lo: usize,
    /// 語の文字のほかに、記号に使う文字（Lisp の `-` など）
    extra: &'static str,
}

/// 言語ごとの、語の文字のほかに記号に使う文字
fn symbol_extra(lang: &str) -> &'static str {
    match lang {
        "scheme" | "emacs-lisp" => "-+*/<>=!?.:$%&~^",
        "css" | "scss" | "html" => "-",
        _ => "",
    }
}

/// テキストの区分を決める（文字列は区切りの引用符も含める。コメントは行末まで）
fn tokenize(text: &str, comments: &[&str], quotes: &[char]) -> Vec<Tok> {
    /// 1 文字ぶんの区分を決める
    fn mark(toks: &mut [Tok], i: usize, c: char, t: Tok) {
        toks[i..i + c.len_utf8()].fill(t);
    }

    let mut toks = vec![Tok::Code; text.len()];
    let mut it = text.char_indices();
    let mut quote: Option<char> = None;
    let mut comment = false;
    while let Some((i, c)) = it.next() {
        if c == '\n' {
            // 行をまたぐ文字列は、ここで終わりにする（軽い方法）
            (quote, comment) = (None, false);
            continue;
        }
        if comment {
            mark(&mut toks, i, c, Tok::Comment);
            continue;
        }
        if let Some(q) = quote {
            mark(&mut toks, i, c, Tok::Str);
            if c == '\\' {
                if let Some((j, d)) = it.next() {
                    if d == '\n' {
                        quote = None;
                    } else {
                        mark(&mut toks, j, d, Tok::Str);
                    }
                }
            } else if c == q {
                quote = None;
            }
            continue;
        }
        if comments.iter().any(|m| text[i..].starts_with(m)) {
            comment = true;
            mark(&mut toks, i, c, Tok::Comment);
        } else if quotes.contains(&c) {
            quote = Some(c);
            mark(&mut toks, i, c, Tok::Str);
        }
    }
    toks
}

impl Scan {
    /// テキストの `i` の文字
    fn ch(&self, i: usize) -> Option<char> {
        self.text[i..].chars().next()
    }

    /// テキストの `i` の前の文字（その先頭の位置と文字）
    fn prev(&self, i: usize) -> Option<(usize, char)> {
        self.text[..i].char_indices().next_back()
    }

    fn is_symbol(&self, c: char) -> bool {
        is_word(c) || self.extra.contains(c)
    }

    /// 文字列の範囲（`i` はその中のどこか）
    fn str_range(&self, i: usize) -> (usize, usize) {
        let mut start = i;
        while start > 0 && self.toks[start - 1] == Tok::Str {
            start -= 1;
        }
        let mut end = i;
        while end < self.text.len() && self.toks[end] == Tok::Str {
            end += 1;
        }
        (start, end)
    }

    /// `i` の開き括弧と対になる閉じ括弧の、後ろの位置
    fn close_forward(&self, i: usize) -> Option<usize> {
        let mut stack: Vec<char> = Vec::new();
        let mut j = i;
        while j < self.text.len() {
            if self.toks[j] != Tok::Code {
                j += 1;
                continue;
            }
            let c = self.ch(j)?;
            if let Some(cl) = closer_of(c) {
                stack.push(cl);
            } else if is_closer(c) {
                if stack.pop() != Some(c) {
                    return None;
                }
                if stack.is_empty() {
                    return Some(j + c.len_utf8());
                }
            }
            j += c.len_utf8();
        }
        None
    }

    /// `i` の閉じ括弧と対になる開き括弧の位置
    fn open_backward(&self, i: usize) -> Option<usize> {
        let mut stack: Vec<char> = Vec::new();
        let mut j = i + self.ch(i)?.len_utf8();
        while let Some((k, c)) = self.prev(j) {
            j = k;
            if self.toks[k] != Tok::Code {
                continue;
            }
            if is_closer(c) {
                stack.push(c);
            } else if let Some(cl) = closer_of(c) {
                if stack.pop() != Some(cl) {
                    return None;
                }
                if stack.is_empty() {
                    return Some(k);
                }
            }
        }
        None
    }

    /// 次の S 式の後ろ
    fn forward_sexp(&self, at: usize) -> Result<usize, String> {
        let mut i = at;
        while i < self.text.len() {
            match self.toks[i] {
                Tok::Comment => {
                    i += 1;
                    continue;
                }
                Tok::Str => return Ok(self.str_range(i).1),
                Tok::Code => {}
            }
            let Some(c) = self.ch(i) else { break };
            if c.is_whitespace() {
                i += c.len_utf8();
            } else if closer_of(c).is_some() {
                return self.close_forward(i).ok_or_else(|| tr!("Unbalanced parentheses"));
            } else if is_closer(c) {
                return Err(tr!("The expression ends here"));
            } else if self.is_symbol(c) {
                let mut j = i;
                while j < self.text.len() && self.toks[j] == Tok::Code {
                    match self.ch(j) {
                        Some(d) if self.is_symbol(d) => j += d.len_utf8(),
                        _ => break,
                    }
                }
                return Ok(j);
            } else {
                // 区切りの記号（`,` `;` `=` など）は飛ばす
                i += c.len_utf8();
            }
        }
        Err(tr!("No more s-expressions"))
    }

    /// 前の S 式の先頭
    fn backward_sexp(&self, at: usize) -> Result<usize, String> {
        let mut i = at;
        while let Some((j, c)) = self.prev(i) {
            match self.toks[j] {
                Tok::Comment => {
                    i = j;
                    continue;
                }
                Tok::Str => return Ok(self.str_range(j).0),
                Tok::Code => {}
            }
            if c.is_whitespace() {
                i = j;
            } else if is_closer(c) {
                return self.open_backward(j).ok_or_else(|| tr!("Unbalanced parentheses"));
            } else if closer_of(c).is_some() {
                return Err(tr!("The expression starts here"));
            } else if self.is_symbol(c) {
                let mut k = j;
                while let Some((m, d)) = self.prev(k) {
                    if self.toks[m] != Tok::Code || !self.is_symbol(d) {
                        break;
                    }
                    k = m;
                }
                return Ok(k);
            } else {
                i = j;
            }
        }
        Err(tr!("No more s-expressions"))
    }

    /// 次の括弧の組の後ろ
    fn list_forward(&self, at: usize) -> Result<usize, String> {
        let mut i = at;
        while i < self.text.len() {
            if self.toks[i] != Tok::Code {
                i += 1;
                continue;
            }
            let Some(c) = self.ch(i) else { break };
            if closer_of(c).is_some() {
                return self.close_forward(i).ok_or_else(|| tr!("Unbalanced parentheses"));
            }
            if is_closer(c) {
                return Err(tr!("The expression ends here"));
            }
            i += c.len_utf8();
        }
        Err(tr!("No next parenthesis"))
    }

    /// 前の括弧の組の先頭
    fn list_backward(&self, at: usize) -> Result<usize, String> {
        let mut i = at;
        while let Some((j, c)) = self.prev(i) {
            i = j;
            if self.toks[j] != Tok::Code {
                continue;
            }
            if is_closer(c) {
                return self.open_backward(j).ok_or_else(|| tr!("Unbalanced parentheses"));
            }
            if closer_of(c).is_some() {
                return Err(tr!("The expression starts here"));
            }
        }
        Err(tr!("No previous parenthesis"))
    }

    /// 次の括弧の中（開き括弧の後ろ）
    fn down_forward(&self, at: usize) -> Result<usize, String> {
        let mut i = at;
        while i < self.text.len() {
            if self.toks[i] != Tok::Code {
                i += 1;
                continue;
            }
            let Some(c) = self.ch(i) else { break };
            if closer_of(c).is_some() {
                return Ok(i + c.len_utf8());
            }
            if is_closer(c) {
                return Err(tr!("The expression ends here"));
            }
            i += c.len_utf8();
        }
        Err(tr!("No next parenthesis"))
    }

    /// 前の括弧の中（閉じ括弧の前）
    fn down_backward(&self, at: usize) -> Result<usize, String> {
        let mut i = at;
        while let Some((j, c)) = self.prev(i) {
            i = j;
            if self.toks[j] != Tok::Code {
                continue;
            }
            if is_closer(c) {
                return Ok(j);
            }
            if closer_of(c).is_some() {
                return Err(tr!("The expression starts here"));
            }
        }
        Err(tr!("No previous parenthesis"))
    }

    /// いまの括弧の外（開き括弧の前）
    fn up_backward(&self, at: usize) -> Result<usize, String> {
        let mut i = at;
        let mut depth = 0usize;
        while let Some((j, c)) = self.prev(i) {
            i = j;
            if self.toks[j] != Tok::Code {
                continue;
            }
            if is_closer(c) {
                depth += 1;
            } else if closer_of(c).is_some() {
                if depth == 0 {
                    return Ok(j);
                }
                depth -= 1;
            }
        }
        Err(tr!("No enclosing parentheses"))
    }

    /// いまの括弧の外（閉じ括弧の後ろ）
    fn up_forward(&self, at: usize) -> Result<usize, String> {
        let mut i = at;
        let mut depth = 0usize;
        while i < self.text.len() {
            if self.toks[i] != Tok::Code {
                i += 1;
                continue;
            }
            let Some(c) = self.ch(i) else { break };
            if closer_of(c).is_some() {
                depth += 1;
            } else if is_closer(c) {
                if depth == 0 {
                    return Ok(i + c.len_utf8());
                }
                depth -= 1;
            }
            i += c.len_utf8();
        }
        Err(tr!("No enclosing parentheses"))
    }
}

impl Editor {
    /// ポイントの前後を走査する窓（行の先頭から、前後 64 KiB まで）
    fn sexp_scan(&self, id: u32) -> Scan {
        let b = self.buf(id);
        let p = self.point(id);
        let len = b.len_bytes();
        let lo = b.line_start(b.line_of(p.saturating_sub(SCAN_LIMIT)));
        let hi = (p + SCAN_LIMIT).min(len);
        let hi = (hi..=len).find(|&i| b.is_char_boundary(i)).unwrap_or(len);
        let lang = self.lang_name(id);
        let text = b.slice(lo..hi);
        let toks = tokenize(&text, line_comment(lang), quotes(lang));
        Scan { text, toks, lo, extra: symbol_extra(lang) }
    }

    /// S 式のコマンド（C-M-f、C-M-b、C-M-n、C-M-p、C-M-d、C-M-u、C-M-k、C-M-SPC、C-M-t）
    pub(super) fn sexp_command(&mut self, id: u32, cmd: Cmd, n: i64) -> Result<(), String> {
        use Cmd::*;
        let s = self.sexp_scan(id);
        let p = self.point(id);
        let times = n.unsigned_abs() as usize;
        // 前向きに動くか（負の数引数は向きを変える）
        let fwd = matches!(cmd, ForwardSexp | ForwardList | DownList | KillSexp | MarkSexp) != (n < 0);
        let step = |q: usize| -> Result<usize, String> {
            let at = q - s.lo;
            let r = match cmd {
                ForwardList | BackwardList => {
                    if fwd {
                        s.list_forward(at)
                    } else {
                        s.list_backward(at)
                    }
                }
                DownList => {
                    if fwd {
                        s.down_forward(at)
                    } else {
                        s.down_backward(at)
                    }
                }
                BackwardUpList => {
                    if fwd {
                        s.up_forward(at)
                    } else {
                        s.up_backward(at)
                    }
                }
                _ => {
                    if fwd {
                        s.forward_sexp(at)
                    } else {
                        s.backward_sexp(at)
                    }
                }
            };
            r.map(|i| i + s.lo)
        };
        if cmd == TransposeSexps {
            return self.transpose_sexps(id, &s, p);
        }
        let mut q = p;
        let mut err = None;
        for _ in 0..times {
            match step(q) {
                Ok(next) => q = next,
                Err(e) => {
                    err = Some(e);
                    break;
                }
            }
        }
        match cmd {
            KillSexp => {
                if q != p {
                    self.kill(id, p.min(q)..p.max(q), !fwd);
                }
            }
            MarkSexp => {
                // 続けて押したら、マークから伸ばす
                let from = (self.views[&id].last_cmd == Some(MarkSexp) && self.cur(id).mark_active)
                    .then(|| self.mark(id))
                    .flatten();
                if let Some(m) = from {
                    let mut q = m;
                    let mut e2 = None;
                    for _ in 0..times {
                        match step(q) {
                            Ok(next) => q = next,
                            Err(e) => {
                                e2 = Some(e);
                                break;
                            }
                        }
                    }
                    self.set_mark(id, q, true);
                    err = e2;
                } else if q != p {
                    self.set_mark(id, q, true);
                }
            }
            _ => self.set_point(id, q),
        }
        match err {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    /// 前後の S 式を入れ替える（C-M-t）
    fn transpose_sexps(&mut self, id: u32, s: &Scan, p: usize) -> Result<(), String> {
        let at = p - s.lo;
        // ポイントの後ろに S 式が無ければ（行や式の終わり）、前の 2 つを入れ替える
        let (s2, e2) = match s.forward_sexp(at) {
            Ok(e2) => (s.backward_sexp(e2)?, e2),
            Err(_) => {
                let s2 = s.backward_sexp(at)?;
                (s2, s.forward_sexp(s2)?)
            }
        };
        let s1 = s.backward_sexp(s2)?;
        let e1 = s.forward_sexp(s1)?;
        if !(s1 < e1 && e1 <= s2 && s2 < e2) {
            return Err(tr!("No s-expressions to transpose"));
        }
        let (s1, e1, s2, e2) = (s1 + s.lo, e1 + s.lo, s2 + s.lo, e2 + s.lo);
        let b = self.buf(id);
        let new = b.slice(s2..e2) + &b.slice(e1..s2) + &b.slice(s1..e1);
        self.edit(id, s1..e2, &new);
        self.set_point(id, e2);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scan(text: &str) -> Scan {
        let toks = tokenize(text, &["//"], &['"']);
        Scan { text: text.to_string(), toks, lo: 0, extra: "" }
    }

    #[test]
    fn 文字列とコメントを区分する() {
        let s = scan("a \"b (\" // (\nc");
        assert_eq!(s.toks[0], Tok::Code);
        assert_eq!(s.toks[2], Tok::Str, "引用符も文字列のうち");
        assert_eq!(s.toks[6], Tok::Str);
        assert_eq!(s.toks[9], Tok::Comment);
        assert_eq!(s.toks[13], Tok::Code, "次の行はコードに戻る");
    }

    #[test]
    fn s_式の端を探す() {
        let s = scan("f(a, [b]) x");
        assert_eq!(s.forward_sexp(0), Ok(1), "記号");
        assert_eq!(s.forward_sexp(1), Ok(9), "括弧の組（入れ子を数える）");
        assert_eq!(s.forward_sexp(3), Ok(8), "区切りの記号を飛ばして [b]");
        assert_eq!(s.forward_sexp(9), Ok(11));
        assert_eq!(s.backward_sexp(9), Ok(1));
        assert_eq!(s.backward_sexp(11), Ok(10));
        assert_eq!(s.forward_sexp(10), Ok(11));
        assert!(s.forward_sexp(11).is_err(), "末尾");
        assert!(s.forward_sexp(8).is_err(), "閉じ括弧");
        // 文字列は 1 つの S 式
        let s = scan("(\"a (b\" c)");
        assert_eq!(s.forward_sexp(1), Ok(7));
        assert_eq!(s.forward_sexp(0), Ok(10), "文字列の中の括弧は数えない");
        assert_eq!(s.backward_sexp(7), Ok(1));
        // 入れ子の外へ、中へ
        let s = scan("(a (b c) d)");
        assert_eq!(s.up_backward(5), Ok(3));
        assert_eq!(s.up_forward(5), Ok(8));
        assert_eq!(s.down_forward(0), Ok(1));
        assert_eq!(s.list_forward(1), Ok(8));
        assert_eq!(s.list_backward(10), Ok(3));
    }
}
