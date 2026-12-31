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
//! 字下げと同じ考え方）。分け方と、2 文字以上の対（タグや `begin` / `end`）は `delim` にある。行をまたぐ文字列や
//! ブロックのコメントの中にポイントがあるときは、その中身をふつうのテキストとして読む。

use super::Editor;
use super::delim::{Enclosing, Span, Tok, Tokens, Wide, tokenize, wide_pairs};
use super::keymap::Cmd;
use super::pair::{Pairs, is_word, quotes};
use std::ops::Range;
use syake_i18n::tr;

/// 走査する範囲（ポイントの前後それぞれのバイト）
const SCAN_LIMIT: usize = 64 * 1024;

/// 構文木の無いバッファを先頭から走査する上限（行をまたぐ文字列やコメントの途中から読み始めないように）
const HEAD_LIMIT: usize = 512 * 1024;

/// 走査する窓（バッファの `lo` から始まるテキストと、その区分）
pub(super) struct Scan {
    text: String,
    toks: Vec<Tok>,
    /// 文字列（前から順に）
    strs: Vec<Span>,
    /// 中身をふつうのテキストとして読んでいる、行をまたぐ文字列（ポイントがその中にあるとき）
    opened: Option<Enclosing>,
    /// 2 文字以上の対
    wide: Wide,
    lo: usize,
    /// 語の文字のほかに、記号に使う文字（Lisp の `-` など）
    extra: &'static str,
    pairs: Pairs,
    /// Lisp（区切りは空白だけ）
    lisp: bool,
}

/// 言語ごとの、語の文字のほかに記号に使う文字
fn symbol_extra(lang: &str) -> &'static str {
    match lang {
        l if crate::syntax::is_lisp(l) => "-+*/<>=!?.:$%&~^",
        "css" | "scss" | "less" | "html" => "-",
        l => crate::syntax::rules(l).map_or("", |r| r.symbols),
    }
}

impl Scan {
    /// `text`（`head` なら、バッファの先頭から）の `focus` の前後を読む
    fn new(text: String, lang: &'static str, pairs: Pairs, head: bool, focus: &Range<usize>) -> Self {
        let mut t = tokenize(&text, lang, &pairs.quotes, head);
        let opened = t.open_up(&text, focus).and_then(|s| s.pair());
        let wide = wide_pairs(&text, lang, &mut t, &pairs);
        let Tokens { toks, strs, .. } = t;
        let lisp = crate::syntax::is_lisp(lang);
        Self { text, toks, strs, opened, wide, lo: 0, extra: symbol_extra(lang), pairs, lisp }
    }

    /// `i` から始まる開きの、終わりの位置
    fn open_at(&self, i: usize) -> Option<usize> {
        if let Some(e) = self.wide.open_start(i) {
            return Some(e.open.end);
        }
        let c = self.ch(i).filter(|_| self.toks[i] == Tok::Code)?;
        self.pairs.closer_of(c).map(|_| i + c.len_utf8())
    }

    /// `i` から始まる閉じの、終わりの位置
    fn close_at(&self, i: usize) -> Option<usize> {
        if let Some(e) = self.wide.close_start(i) {
            return Some(e.close.end);
        }
        let c = self.ch(i).filter(|_| self.toks[i] == Tok::Code)?;
        self.pairs.is_closer(c).then(|| i + c.len_utf8())
    }

    /// `i` で終わる開きの、始めの位置
    fn open_before(&self, i: usize) -> Option<usize> {
        if let Some(e) = self.wide.open_end(i) {
            return Some(e.open.start);
        }
        let (k, c) = self.prev(i).filter(|(k, _)| self.toks[*k] == Tok::Code)?;
        self.pairs.closer_of(c).map(|_| k)
    }

    /// `i` で終わる閉じの、始めの位置
    fn close_before(&self, i: usize) -> Option<usize> {
        if let Some(e) = self.wide.close_end(i) {
            return Some(e.close.start);
        }
        let (k, c) = self.prev(i).filter(|(k, _)| self.toks[*k] == Tok::Code)?;
        self.pairs.is_closer(c).then_some(k)
    }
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

    /// `i` を含む文字列
    fn span(&self, i: usize) -> Option<&Span> {
        let k = self.strs.partition_point(|s| s.range.end <= i);
        self.strs.get(k).filter(|s| s.range.start <= i)
    }

    /// `i` を含む文字列の範囲
    fn str_range(&self, i: usize) -> (usize, usize) {
        self.span(i).map_or((i, i + self.ch(i).map_or(0, char::len_utf8)), |s| (s.range.start, s.range.end))
    }

    /// 1 文字を表すものの範囲（続いていれば、つないで 1 つとみなす）
    fn char_range(&self, i: usize) -> (usize, usize) {
        let start = self.toks[..i].iter().rposition(|t| *t != Tok::Char).map_or(0, |k| k + 1);
        let end = self.toks[i..].iter().position(|t| *t != Tok::Char).map_or(self.text.len(), |k| i + k);
        (start, end)
    }

    /// `at` が文字列の中（引用符の間）なら、その引用符。閉じていなければ None
    fn quotes_around(&self, at: usize) -> Option<Enclosing> {
        self.span(at).filter(|s| at >= s.range.start + s.open)?.pair()
    }

    /// `at` を囲んでいる、いちばん内側の対（文字列の中なら、その引用符）
    fn enclosing(&self, at: usize) -> Option<Enclosing> {
        if let Some(q) = self.quotes_around(at) {
            return Some(q);
        }
        let opened = self.opened.as_ref().filter(|o| o.open.end <= at && at <= o.close.start);
        let found = self.up_backward(at).ok().and_then(|open| self.pair_from(open));
        found.filter(|e| opened.is_none_or(|o| o.open.end <= e.open.start)).or(opened.cloned())
    }

    /// `open` から始まる対
    fn pair_from(&self, open: usize) -> Option<Enclosing> {
        if let Some(e) = self.wide.open_start(open) {
            return Some(e.clone());
        }
        let end = self.close_forward(open)?;
        let (close, _) = self.prev(end)?;
        Some(Enclosing { open: open..self.open_at(open)?, close: close..end })
    }

    /// 式の間の区切り（空白と、Lisp のほかでは `,` と `;`）
    fn is_separator(&self, c: char) -> bool {
        c.is_whitespace() || (!self.lisp && matches!(c, ',' | ';'))
    }

    /// `at` から後ろの、次の項目（空白か区切りまでの、つながったもの。`a.b(c)`、`'(x y)`）。記号の途中なら、
    /// その記号の始めから。閉じ括弧に当たれば None
    fn next_item(&self, at: usize) -> Option<Range<usize>> {
        let mut i = at;
        loop {
            let c = self.ch(i)?;
            if self.close_at(i).is_some() {
                return None;
            }
            match self.toks[i] {
                Tok::Comment => i += c.len_utf8(),
                Tok::Code if self.is_separator(c) => i += c.len_utf8(),
                _ => break,
            }
        }
        let mut start = i;
        if i == at && self.toks[i] == Tok::Code && self.ch(i).is_some_and(|c| self.is_symbol(c)) {
            while let Some((k, _)) = self.prev(start).filter(|(k, c)| self.toks[*k] == Tok::Code && self.is_symbol(*c))
            {
                start = k;
            }
            // `begin` などの途中なら、対の始めから
            if self.open_at(start).is_some() {
                i = start;
            }
        }
        while let Some(c) = self.ch(i) {
            if self.open_at(i).is_some() {
                i = self.close_forward(i)?;
                continue;
            }
            match self.toks[i] {
                Tok::Comment => break,
                Tok::Str => i = self.str_range(i).1,
                Tok::Code if self.is_separator(c) || self.close_at(i).is_some() => break,
                _ => i += c.len_utf8(),
            }
        }
        Some(start..i)
    }

    /// `at` から前の、前の項目。開き括弧に当たれば None
    fn previous_item(&self, at: usize) -> Option<Range<usize>> {
        let mut i = at;
        loop {
            let (k, c) = self.prev(i)?;
            if self.open_before(i).is_some() {
                return None;
            }
            match self.toks[k] {
                Tok::Comment => i = k,
                Tok::Code if self.is_separator(c) => i = k,
                _ => break,
            }
        }
        let end = i;
        while let Some((k, c)) = self.prev(i) {
            if self.close_before(i).is_some() {
                i = self.open_backward(i)?;
                continue;
            }
            match self.toks[k] {
                Tok::Comment => break,
                Tok::Str => i = self.str_range(k).0,
                Tok::Code if self.is_separator(c) || self.open_before(i).is_some() => break,
                _ => i = k,
            }
        }
        Some(i..end)
    }

    /// `at` の文字（括弧か引用符）と対になるものの範囲。対が無ければ None。2 文字以上の対は含めない（釣り合いを保つ
    /// 編集で、タグの文字を消せなくなるため）
    fn partner(&self, at: usize) -> Option<Enclosing> {
        let c = self.ch(at)?;
        let n = c.len_utf8();
        let on = |e: &Enclosing| e.open.contains(&at) || e.close.contains(&at);
        if let Some(o) = self.opened.as_ref().filter(|o| on(o)) {
            return Some(o.clone());
        }
        match self.toks[at] {
            Tok::Str => self.span(at)?.pair().filter(on),
            Tok::Code if self.pairs.closer_of(c).is_some() => {
                let end = self.close_forward(at)?;
                Some(Enclosing { open: at..at + n, close: self.prev(end)?.0..end })
            }
            Tok::Code if self.pairs.is_closer(c) => {
                let open = self.open_backward(at + n)?;
                Some(Enclosing { open: open..open + self.ch(open)?.len_utf8(), close: at..at + n })
            }
            _ => None,
        }
    }

    /// `r` を消すと、対の片方だけが残るか（残るなら、その対の文字）
    fn breaks(&self, r: &Range<usize>) -> Option<char> {
        let mut i = r.start;
        while i < r.end {
            let c = self.ch(i)?;
            if let Some(p) = self.partner(i) {
                let inside = |q: &Range<usize>| r.start <= q.start && q.end <= r.end;
                if !(inside(&p.open) && inside(&p.close)) {
                    return Some(c);
                }
                // 対がまるごと入っていれば、中も釣り合っている
                i = p.close.end;
                continue;
            }
            i += c.len_utf8();
        }
        None
    }

    /// 釣り合いを保って、行の残りを消す範囲の終わり: 囲んでいる対の手前か、行末。行をまたぐ括弧は、まるごと含める
    fn kill_line_end(&self, at: usize) -> usize {
        let opened = self.opened.as_ref().filter(|o| o.open.end <= at && at <= o.close.start);
        let limit = self.quotes_around(at).as_ref().or(opened).map(|q| q.close.start);
        let mut i = at;
        while let Some(c) = self.ch(i).filter(|c| *c != '\n' && Some(i) != limit) {
            i = match self.toks[i] {
                Tok::Str if limit.is_none() => self.str_range(i).1,
                Tok::Code if self.pairs.is_closer(c) => break,
                Tok::Code if self.pairs.closer_of(c).is_some() => self.close_forward(i).unwrap_or(i + c.len_utf8()),
                _ => i + c.len_utf8(),
            };
        }
        i
    }

    /// `i` から始まる開きと対になる閉じの、後ろの位置
    fn close_forward(&self, i: usize) -> Option<usize> {
        let wide = |i: usize| self.wide.open_start(i).map(|e| e.close.end);
        if let Some(end) = wide(i) {
            return Some(end);
        }
        let mut stack: Vec<char> = Vec::new();
        let mut j = i;
        while j < self.text.len() {
            // 中の 2 文字以上の対は、まるごと飛び越える
            if let Some(end) = wide(j) {
                j = end;
                continue;
            }
            if self.toks[j] != Tok::Code {
                j += 1;
                continue;
            }
            let c = self.ch(j)?;
            if let Some(cl) = self.pairs.closer_of(c) {
                stack.push(cl);
            } else if self.pairs.is_closer(c) {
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

    /// `i` で終わる閉じと対になる開きの、始めの位置
    fn open_backward(&self, i: usize) -> Option<usize> {
        let wide = |i: usize| self.wide.close_end(i).map(|e| e.open.start);
        if let Some(start) = wide(i) {
            return Some(start);
        }
        let mut stack: Vec<char> = Vec::new();
        let mut j = i;
        while let Some((k, c)) = self.prev(j) {
            if let Some(start) = wide(j) {
                j = start;
                continue;
            }
            j = k;
            if self.toks[k] != Tok::Code {
                continue;
            }
            if self.pairs.is_closer(c) {
                stack.push(c);
            } else if let Some(cl) = self.pairs.closer_of(c) {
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
        while let Some(c) = self.ch(i) {
            if self.open_at(i).is_some() {
                return self.close_forward(i).ok_or_else(|| tr!("Unbalanced parentheses"));
            }
            if self.close_at(i).is_some() {
                return Err(tr!("The expression ends here"));
            }
            match self.toks[i] {
                Tok::Str => return Ok(self.str_range(i).1),
                Tok::Char => return Ok(self.char_range(i).1),
                Tok::Code if self.is_symbol(c) => {
                    let mut j = i;
                    while let Some(d) = self.ch(j).filter(|d| self.toks[j] == Tok::Code && self.is_symbol(*d)) {
                        j += d.len_utf8();
                    }
                    return Ok(j);
                }
                // コメント、空白、区切りの記号（`,` `;` `=` など）は飛ばす
                _ => i += c.len_utf8(),
            }
        }
        Err(tr!("No more s-expressions"))
    }

    /// 前の S 式の先頭
    fn backward_sexp(&self, at: usize) -> Result<usize, String> {
        let mut i = at;
        while let Some((j, c)) = self.prev(i) {
            if self.close_before(i).is_some() {
                return self.open_backward(i).ok_or_else(|| tr!("Unbalanced parentheses"));
            }
            if self.open_before(i).is_some() {
                return Err(tr!("The expression starts here"));
            }
            match self.toks[j] {
                Tok::Str => return Ok(self.str_range(j).0),
                Tok::Char => return Ok(self.char_range(j).0),
                Tok::Code if self.is_symbol(c) => {
                    let mut k = j;
                    while let Some((m, _)) =
                        self.prev(k).filter(|(m, d)| self.toks[*m] == Tok::Code && self.is_symbol(*d))
                    {
                        k = m;
                    }
                    return Ok(k);
                }
                _ => i = j,
            }
        }
        Err(tr!("No more s-expressions"))
    }

    /// 次の括弧の組の後ろ
    fn list_forward(&self, at: usize) -> Result<usize, String> {
        let open = self.down_forward(at)?;
        let start = self.open_before(open).expect("開きの後ろ");
        self.close_forward(start).ok_or_else(|| tr!("Unbalanced parentheses"))
    }

    /// 前の括弧の組の先頭
    fn list_backward(&self, at: usize) -> Result<usize, String> {
        let close = self.down_backward(at)?;
        let end = self.close_at(close).expect("閉じの前");
        self.open_backward(end).ok_or_else(|| tr!("Unbalanced parentheses"))
    }

    /// 次の括弧の中（開き括弧の後ろ）
    fn down_forward(&self, at: usize) -> Result<usize, String> {
        let mut i = at;
        while let Some(c) = self.ch(i) {
            if let Some(end) = self.open_at(i) {
                return Ok(end);
            }
            if self.close_at(i).is_some() {
                return Err(tr!("The expression ends here"));
            }
            i += c.len_utf8();
        }
        Err(tr!("No next parenthesis"))
    }

    /// 前の括弧の中（閉じ括弧の前）
    fn down_backward(&self, at: usize) -> Result<usize, String> {
        let mut i = at;
        while let Some((j, _)) = self.prev(i) {
            if let Some(start) = self.close_before(i) {
                return Ok(start);
            }
            if self.open_before(i).is_some() {
                return Err(tr!("The expression starts here"));
            }
            i = j;
        }
        Err(tr!("No previous parenthesis"))
    }

    /// いまの括弧の外（開き括弧の前）
    fn up_backward(&self, at: usize) -> Result<usize, String> {
        let mut i = at;
        let mut depth = 0usize;
        while let Some((j, c)) = self.prev(i) {
            if let Some(e) = self.wide.open_end(i).or_else(|| self.wide.close_end(i)) {
                // 中へは入らずに飛び越える。開きに当たれば、そこが外
                if e.open.end == i {
                    return Ok(e.open.start);
                }
                i = e.open.start;
                continue;
            }
            i = j;
            if self.toks[j] != Tok::Code {
                continue;
            }
            if self.pairs.is_closer(c) {
                depth += 1;
            } else if self.pairs.closer_of(c).is_some() {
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
        while let Some(c) = self.ch(i) {
            if let Some(e) = self.wide.close_start(i).or_else(|| self.wide.open_start(i)) {
                if e.close.start == i {
                    return Ok(e.close.end);
                }
                i = e.close.end;
                continue;
            }
            if self.toks[i] == Tok::Code {
                if self.pairs.closer_of(c).is_some() {
                    depth += 1;
                } else if self.pairs.is_closer(c) {
                    if depth == 0 {
                        return Ok(i + c.len_utf8());
                    }
                    depth -= 1;
                }
            }
            i += c.len_utf8();
        }
        Err(tr!("No enclosing parentheses"))
    }
}

impl Editor {
    /// ポイントの前後を走査する窓（行の先頭から、前後 64 KiB まで）
    fn sexp_scan(&self, id: u32) -> Scan {
        let p = self.point(id);
        self.scan_around(id, p..p)
    }

    /// `r` とその前後を走査する窓
    pub(super) fn scan_around(&self, id: u32, r: Range<usize>) -> Scan {
        let b = self.buf(id);
        let len = b.len_bytes();
        let lo = self.scan_start(id, b.line_start(b.line_of(r.start.saturating_sub(SCAN_LIMIT))));
        let hi = (r.end + SCAN_LIMIT).min(len);
        let hi = (hi..=len).find(|&i| b.is_char_boundary(i)).unwrap_or(len);
        let lang = self.lang_name(id);
        // 文字列の区切りは、対にしない引用符も含める（言語が無ければ、設定で足したものだけ）
        let pairs = Pairs::new(quotes(lang), &self.local(id).pairs);
        let s = Scan::new(b.slice(lo..hi), lang, pairs, lo == 0, &(r.start - lo..r.end - lo));
        Scan { lo, ..s }
    }

    /// 行の始め `lo` から走査してよいか。行をまたぐ文字列やコメントの中なら、その外の行の始めを返す（構文木が無ければ、
    /// バッファの先頭。遠すぎれば `lo` のまま）
    pub(super) fn scan_start(&self, id: u32, lo: usize) -> usize {
        let b = self.buf(id);
        match self.cur(id).syntax.as_ref().and_then(|s| s.string_or_comment_start(lo)) {
            Some(at) => at.map_or(lo, |at| b.line_start(b.line_of(at))),
            None if lo <= HEAD_LIMIT => 0,
            None => lo,
        }
    }

    // --- Scheme の名前の補完と説明（steel_names）のための、式の中の記号

    /// `at` を囲んでいる式の、先頭の記号（`(insert! x|)` の `insert!`。無ければ None）
    pub(super) fn form_head(&self, id: u32, at: usize) -> Option<String> {
        let s = self.scan_around(id, at..at);
        let open = s.up_backward(at - s.lo).ok()?;
        let from = open + s.ch(open)?.len_utf8();
        let n: usize = s.text[from..].chars().take_while(|c| s.is_symbol(*c)).map(char::len_utf8).sum();
        (n > 0).then(|| s.text[from..from + n].to_string())
    }

    /// `at` を含む、いちばん外側の式の中の記号（文字列、コメント、数と、`skip` の所のものを除く。重なりなし）
    pub(super) fn form_symbols(&self, id: u32, at: usize, skip: Option<&Range<usize>>) -> Vec<String> {
        let s = self.scan_around(id, at..at);
        let mut top = None;
        while let Ok(o) = s.up_backward(top.unwrap_or(at - s.lo)) {
            top = Some(o);
        }
        let Some(top) = top else { return Vec::new() };
        let end = s.close_forward(top).unwrap_or(s.text.len());
        let skip = skip.map(|r| r.start.saturating_sub(s.lo));
        let mut out = Vec::new();
        let mut from = None;
        for (i, c) in s.text[top..end].char_indices().map(|(i, c)| (top + i, c)).chain([(end, ' ')]) {
            let on = i < end && s.toks[i] == Tok::Code && s.is_symbol(c);
            match (from, on) {
                (None, true) => from = Some(i),
                (Some(b), false) => {
                    let w = &s.text[b..i];
                    // 閉じていない式が次の行の頭の式まで続いて見えるときも、名前が少し増えるだけ
                    if skip != Some(b) && w.chars().any(char::is_alphabetic) && !w.starts_with(|c: char| c.is_numeric())
                    {
                        out.push(w.to_string());
                    }
                    from = None;
                }
                _ => {}
            }
        }
        out.sort();
        out.dedup();
        out
    }

    // --- 括弧の構造編集（同梱の syake/structural-edit）のための、式の範囲

    /// `at` を囲んでいる、いちばん内側の対
    pub(super) fn enclosing_pair(&self, id: u32, at: usize) -> Option<Enclosing> {
        let s = self.scan_around(id, at..at);
        let e = s.enclosing(at - s.lo)?;
        let up = |r: Range<usize>| r.start + s.lo..r.end + s.lo;
        Some(Enclosing { open: up(e.open), close: up(e.close) })
    }

    /// `at` の文字（括弧か引用符）から、対になるものまで（両端を含む）
    pub(super) fn pair_at(&self, id: u32, at: usize) -> Option<Range<usize>> {
        let s = self.scan_around(id, at..at);
        let i = at - s.lo;
        // 2 文字以上の対は、端が記号のものだけ（`<p>` の `<` など。`begin` の上では、語を選べるように）
        let edge = |i: usize| s.ch(i).is_some_and(|c| !is_word(c));
        let end = i + s.ch(i)?.len_utf8();
        let wide = s.wide.open_start(i).or_else(|| s.wide.close_end(end)).filter(|_| edge(i));
        let e = wide.cloned().or_else(|| s.partner(i))?;
        Some(e.open.start + s.lo..e.close.end + s.lo)
    }

    /// `at` から後ろ（`fwd` でなければ前）の項目
    pub(super) fn item(&self, id: u32, at: usize, fwd: bool) -> Option<Range<usize>> {
        let s = self.scan_around(id, at..at);
        let r = if fwd { s.next_item(at - s.lo) } else { s.previous_item(at - s.lo) }?;
        Some(r.start + s.lo..r.end + s.lo)
    }

    /// `at` から次の S 式の後ろ（`fwd` でなければ、前の S 式の始め）
    pub(super) fn sexp_edge(&self, id: u32, at: usize, fwd: bool) -> Option<usize> {
        let s = self.scan_around(id, at..at);
        let r = if fwd { s.forward_sexp(at - s.lo) } else { s.backward_sexp(at - s.lo) };
        r.ok().map(|i| i + s.lo)
    }

    // --- 釣り合いを保つ編集（設定の editor.strict_pairs。emacs の smartparens-strict-mode）

    /// 1 文字消す（`fwd` なら後ろの文字）。中身のある対の括弧なら、消さずに飛び越え、空の対なら両方を消す
    pub(super) fn strict_delete_char(&mut self, id: u32, fwd: bool) -> Result<(), String> {
        let p = self.point(id);
        let q = if fwd { self.buf(id).next_char(p) } else { self.buf(id).prev_char(p) };
        if p == q {
            return Err(if fwd { tr!("End of buffer") } else { tr!("Beginning of buffer") });
        }
        let r = p.min(q)..p.max(q);
        let s = self.scan_around(id, r.clone());
        match s.partner(r.start - s.lo) {
            None => {
                self.edit(id, r.clone(), "");
                self.set_point(id, r.start);
            }
            Some(e) if e.open.end == e.close.start && p == e.open.end + s.lo => {
                self.edit(id, e.open.start + s.lo..e.close.end + s.lo, "");
                self.set_point(id, e.open.start + s.lo);
            }
            Some(_) => self.set_point(id, q),
        }
        Ok(())
    }

    /// `r` を消すと釣り合いが崩れるなら、その理由
    pub(super) fn strict_check(&self, id: u32, r: &Range<usize>) -> Result<(), String> {
        let s = self.scan_around(id, r.clone());
        match s.breaks(&(r.start - s.lo..r.end - s.lo)) {
            Some(c) => Err(tr!("Not killed, because {c} would lose its match (C-u C-w kills the region anyway)", c)),
            None => Ok(()),
        }
    }

    /// 釣り合いを保って、行の残りを消す範囲の終わり
    pub(super) fn strict_line_end(&self, id: u32) -> Result<usize, String> {
        let p = self.point(id);
        let s = self.sexp_scan(id);
        let end = s.kill_line_end(p - s.lo) + s.lo;
        let b = self.buf(id);
        if end < b.len_bytes() && b.slice(end..b.next_char(end)) == "\n" && b.slice(p..end).trim().is_empty() {
            return Ok(b.next_char(end));
        }
        if end == p {
            return Err(if p == b.len_bytes() { tr!("End of buffer") } else { tr!("The expression ends here") });
        }
        Ok(end)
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
        scan_as("", text)
    }

    fn scan_as(lang: &'static str, text: &str) -> Scan {
        scan_near(lang, text, 0)
    }

    fn scan_near(lang: &'static str, text: &str, at: usize) -> Scan {
        let q = if lang.is_empty() { &['"'] } else { quotes(lang) };
        let pairs = Pairs::new(q, &["「」".into(), "$$".into(), "<% %>".into(), "** **".into()]);
        Scan::new(text.to_string(), lang, pairs, true, &(at..at))
    }

    /// `|` の所での結果を、文字で見せる
    fn at<T>(lang: &'static str, text: &str, f: impl FnOnce(&Scan, usize) -> Option<T>) -> Option<T> {
        let i = text.find('|').expect("位置の印がある");
        f(&scan_near(lang, &text.replacen('|', "", 1), i), i)
    }

    #[test]
    fn 囲んでいる対を探す() {
        let get = |t: &str| at("rust", t, |s, i| s.enclosing(i).map(|e| s.text[e.open.start..e.close.end].to_string()));
        assert_eq!(get("f(a, [b|])").as_deref(), Some("[b]"));
        assert_eq!(get("f(a, |[b])").as_deref(), Some("(a, [b])"));
        assert_eq!(get("f(\"a|(\")").as_deref(), Some("\"a(\""), "文字列の中なら引用符");
        assert_eq!(get("f(|\"a\"\"b\")").as_deref(), Some("(\"a\"\"b\")"));
        assert_eq!(get("\"a\"\"b|\"").as_deref(), Some("\"b\""), "続いている文字列を分ける");
        assert_eq!(get("(「あ|」)").as_deref(), Some("「あ」"), "設定で足した対");
        assert_eq!(get("($x|$)").as_deref(), Some("$x$"));
        assert_eq!(get("(a == '(' |)").as_deref(), Some("(a == '(' )"), "1 文字を表すものの中は数えない");
        assert_eq!(get("a|"), None);
        assert_eq!(at("scheme", "(f #\\) |x)", |s, i| s.enclosing(i)).map(|e| e.close), Some(8..9));
    }

    #[test]
    fn 項目の範囲を探す() {
        let next = |l, t: &str| at(l, t, |s, i| s.next_item(i).map(|r| s.text[r].to_string()));
        let prev = |l, t: &str| at(l, t, |s, i| s.previous_item(i).map(|r| s.text[r].to_string()));
        assert_eq!(next("rust", "f(a)|, b.c(d, e)?; g").as_deref(), Some("b.c(d, e)?"));
        assert_eq!(next("rust", "fo|o.bar x").as_deref(), Some("foo.bar"), "記号の途中なら、始めから");
        assert_eq!(next("rust", "(a| )"), None);
        assert_eq!(next("scheme", "(a)| '(b c) d").as_deref(), Some("'(b c)"));
        assert_eq!(prev("rust", "f(a, x.y(1, 2)|)").as_deref(), Some("x.y(1, 2)"));
        assert_eq!(prev("rust", "f(a, 1.5 |)").as_deref(), Some("1.5"));
        assert_eq!(prev("rust", "f(|a)"), None);
        assert_eq!(prev("scheme", "(a ,b|)").as_deref(), Some(",b"));
    }

    #[test]
    fn 消すと釣り合いが崩れるかを調べる() {
        let get = |t: &str| {
            let (a, b) = (t.find('<').unwrap(), t.find('>').unwrap() - 1);
            scan_as("rust", &t.replace(['<', '>'], "")).breaks(&(a..b))
        };
        assert_eq!(get("f(<a, (b)>)"), None);
        assert_eq!(get("f(<a)> b"), Some(')'));
        assert_eq!(get("<f(a>)"), Some('('));
        assert_eq!(get("x <\"a> b\""), Some('"'));
        assert_eq!(get("\"a <(b> c\""), None, "文字列の中の括弧は数えない");
        assert_eq!(get("<a)> b"), None, "もともと対が無い");
        let end = |t: &str| at("rust", t, |s, i| Some(s.text[i..s.kill_line_end(i)].to_string())).unwrap();
        assert_eq!(end("f(|a, b) c\n"), "a, b");
        assert_eq!(end("|f(a,\n  b) c\nd"), "f(a,\n  b) c", "行をまたぐ括弧は、まるごと");
        assert_eq!(end("(\"a| b (\" c)"), " b (");
        assert_eq!(end("|a // x)\n"), "a // x)");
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

    #[test]
    fn 二文字以上の対を読む() {
        let get = |l, t: &str| at(l, t, |s, i| s.enclosing(i).map(|e| s.text[e.open.start..e.close.end].to_string()));
        let html = "<div>\n<p class=\"a>b\">x <br> it|'s</p>\n</div>";
        assert_eq!(get("html", html).as_deref(), Some("<p class=\"a>b\">x <br> it's</p>"));
        assert_eq!(get("html", "<ul><li>a<li>|b</ul>").as_deref(), Some("<ul><li>a<li>b</ul>"), "閉じるタグの省略");
        assert_eq!(get("html", "<p>:) |(</p>").as_deref(), Some("<p>:) (</p>"), "文章の括弧に惑わされない");
        assert_eq!(get("html", "<b><script>if (a<b|) '<b>'</script></b>").as_deref(), Some("(a<b)"));
        assert_eq!(get("php", "<p><?php f('</p>', a|) ?></p>").as_deref(), Some("('</p>', a)"));
        assert_eq!(get("php", "<p><?php // </p> ?>|</p>").as_deref(), Some("<p><?php // </p> ?></p>"));
        let jsx = "f(<Link to={() => a > b}>don't |<b/></Link>)";
        assert_eq!(get("typescriptreact", jsx).as_deref(), Some("<Link to={() => a > b}>don't <b/></Link>"));
        assert_eq!(get("typescriptreact", "<>a|</>").as_deref(), Some("<>a</>"));
        assert_eq!(get("typescriptreact", "g<T>(a|)").as_deref(), Some("(a)"));
        assert_eq!(get("markdown", "<details>\n\n|a `</details>`\n</details>").map(|s| s.len()), Some(36));
        let tex = "\\begin{a}\\begin{b}x\\end{b} 5\\% |\\} \\end{a} % \\end{a}";
        assert_eq!(get("latex", tex).as_deref(), Some("\\begin{a}\\begin{b}x\\end{b} 5\\% \\} \\end{a}"));
        assert_eq!(get("org", "#+BEGIN_SRC rust\n|x\n#+end_src\n").as_deref(), Some("#+BEGIN_SRC rust\nx\n#+end_src"));
        let sh = "if a; then\n  case x in\n    a) echo fi if |;;\n  esac\nfi";
        assert_eq!(get("shellscript", sh).map(|s| s.starts_with("case") && s.ends_with("esac")), Some(true));
        assert_eq!(get("shellscript", "for i in a; do |b; done").as_deref(), Some("do b; done"));
        let sql = "BEGIN; begin select case when a then 1 end; if x then y| end if; END";
        assert_eq!(get("sql", sql).map(|s| s.starts_with("begin select") && s.ends_with("END")), Some(true));
        assert_eq!(get("vim", "function! F()\n if a\n |b\n endif\nendfunction").as_deref(), Some("if a\n b\n endif"));
        assert_eq!(get("", "<% a| %>").as_deref(), Some("<% a %>"), "設定で足した対");
        assert_eq!(get("", "**a** **b|**").as_deref(), Some("**b**"));
    }

    #[test]
    fn 二文字以上の対を飛び越える() {
        let s = scan_as("html", "<p>a <b>c</b></p> d");
        assert_eq!((s.forward_sexp(0), s.list_forward(0), s.backward_sexp(17)), (Ok(17), Ok(17), Ok(0)));
        assert_eq!((s.forward_sexp(4), s.backward_sexp(13)), (Ok(13), Ok(5)));
        assert_eq!((s.down_forward(0), s.down_backward(17)), (Ok(3), Ok(13)));
        assert_eq!((s.up_backward(9), s.up_forward(9)), (Ok(5), Ok(13)));
        assert!(s.forward_sexp(13).is_err(), "閉じるタグ");
        assert!(s.backward_sexp(3).is_err(), "開くタグ");
        assert_eq!((s.next_item(4), s.previous_item(13)), (Some(5..13), Some(5..13)));
        assert_eq!(s.breaks(&(0..2)), None, "釣り合いを保つ編集では、数えない");
        let s = scan_as("shellscript", "if a; then b; fi; c");
        assert_eq!((s.forward_sexp(0), s.next_item(1)), (Ok(16), Some(0..16)), "語の途中からは、組ごと");
        let s = scan_as("html", &"<p>(a)</p>".repeat(10_000));
        assert_eq!(s.forward_sexp(0), Ok(10));
    }

    #[test]
    fn 行をまたぐ文字列とコメントを読む() {
        let get = |l, t: &str| at(l, t, |s, i| s.enclosing(i).map(|e| s.text[e.open.start..e.close.end].to_string()));
        let fwd = |l, t: &str| at(l, t, |s, i| s.forward_sexp(i).ok().map(|e| s.text[i..e].to_string()));
        let code = "(a /* ) \n /* ) */ */ \"b\n)\" r#\"\")\"#)";
        assert_eq!(fwd("rust", &format!("|{code} c")).as_deref(), Some(code));
        assert_eq!(fwd("python", "|(\"\"\"it's\n)\"\"\", ')') c").as_deref(), Some("(\"\"\"it's\n)\"\"\", ')')"));
        assert_eq!(fwd("typescript", "|{ `a ${f(`}`)}\n}` } c").as_deref(), Some("{ `a ${f(`}`)}\n}` }"));
        assert_eq!(fwd("scheme", "|(a \"b\n)\" #| ) \n |# c) d").as_deref(), Some("(a \"b\n)\" #| ) \n |# c)"));
        assert_eq!(fwd("css", "|{ /* }\n */ } a").as_deref(), Some("{ /* }\n */ }"));
        // 中では、中身をふつうのテキストとして読む
        let doc = "f(\"\"\"a (b, c|)\nd\"\"\")";
        assert_eq!(get("python", doc).as_deref(), Some("(b, c)"));
        assert_eq!(get("python", "f(\"\"\"a|\nd\"\"\")").as_deref(), Some("\"\"\"a\nd\"\"\""));
        assert_eq!(fwd("python", "\"\"\"a |foo\nd\"\"\"").as_deref(), Some("foo"));
        assert_eq!(fwd("rust", "/* a\n |foo */ x").as_deref(), Some("foo"));
        // 書きかけの文字列は、行の終わりまで
        assert_eq!(fwd("rust", "\"a\n|(b)").as_deref(), Some("(b)"));
    }
}
