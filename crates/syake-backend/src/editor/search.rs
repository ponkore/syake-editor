//! 文字列と正規表現の検索（インクリメンタルサーチ、置き換え、completion で使う）。
//!
//! - 大文字と小文字: 探す文字列に大文字が無ければ区別しない（emacs の search-upper-case と同じ。正規表現では、
//!   `\W` のような `\` の後の文字は数えない）
//! - 区別しないときは、1 文字の小文字にできる文字だけを小文字にして比べる（バイトの長さが変わらない範囲で）
//! - 正規表現は Rust の regex クレートの書き方（emacs の `\(` `\)` `\|` ではなく `(` `)` `|`）。`^` と `$` は行の先頭と
//!   末尾に一致する。バッファを探すときは、探し始める行の先頭から末尾までを文字列にして探す（`^` や `\b` が
//!   正しく効くように）。長さ 0 の一致（`^` など）もある

use std::ops::Range;
use syake_i18n::tr;

use regex::{Captures, Regex, RegexBuilder};
use syake_buffer::Buffer;

/// 大文字と小文字を区別しないときの比べ方
pub fn fold_char(c: char) -> char {
    let mut l = c.to_lowercase();
    match (l.next(), l.next()) {
        (Some(x), None) => x,
        _ => c,
    }
}

/// 探す文字列から、大文字と小文字を区別しないかを決める（大文字が無ければ区別しない）
pub fn smart_fold(pat: &str) -> bool {
    !pat.chars().any(char::is_uppercase)
}

/// 正規表現から、大文字と小文字を区別しないかを決める（`\W` のような `\` の後の文字は数えない）
pub fn smart_fold_regex(pat: &str) -> bool {
    let mut it = pat.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            it.next();
        } else if c.is_uppercase() {
            return false;
        }
    }
    true
}

/// 正規表現を作る（`^` と `$` は行の先頭と末尾。書き方が誤っていれば、その理由）
pub fn build_regex(pat: &str, fold: bool) -> Result<Regex, String> {
    RegexBuilder::new(pat).case_insensitive(fold).multi_line(true).build().map_err(|e| match e {
        regex::Error::Syntax(s) => s.lines().last().unwrap_or(&tr!("invalid regular expression")).trim().to_string(),
        e => e.to_string(),
    })
}

/// 探すもの（文字列か正規表現）
pub enum Pattern {
    /// 比べる形にした文字列
    Literal {
        chars: Vec<char>,
        fold: bool,
    },
    Regex(Regex),
}

impl Pattern {
    pub fn new(pat: &str, fold: bool) -> Self {
        let chars = pat.chars().map(|c| if fold { fold_char(c) } else { c }).collect();
        Self::Literal { chars, fold }
    }

    /// 正規表現（書き方が誤っていれば、その理由）
    pub fn regex(pat: &str, fold: bool) -> Result<Self, String> {
        build_regex(pat, fold).map(Self::Regex)
    }

    pub fn is_empty(&self) -> bool {
        match self {
            Self::Literal { chars, .. } => chars.is_empty(),
            Self::Regex(re) => re.as_str().is_empty(),
        }
    }

    fn eq(&self, i: usize, c: char) -> bool {
        let Self::Literal { chars, fold } = self else { return false };
        let c = if *fold { fold_char(c) } else { c };
        chars[i] == c
    }

    fn len(&self) -> usize {
        match self {
            Self::Literal { chars, .. } => chars.len(),
            Self::Regex(_) => 0,
        }
    }

    /// 文字の並びの先頭が一致すれば、一致した部分のバイトの長さ
    fn prefix_len(&self, mut it: impl Iterator<Item = char>) -> Option<usize> {
        let mut len = 0;
        for i in 0..self.len() {
            let c = it.next()?;
            if !self.eq(i, c) {
                return None;
            }
            len += c.len_utf8();
        }
        Some(len)
    }

    /// `hay` の中の最初の一致
    pub fn find_in(&self, hay: &str) -> Option<Range<usize>> {
        self.find_all_in(hay).next()
    }

    /// `hay` の中の一致をすべて（重ならないもの。正規表現の長さ 0 の一致は除く）
    pub fn find_all_in<'a>(&'a self, hay: &'a str) -> Box<dyn Iterator<Item = Range<usize>> + 'a> {
        if let Self::Regex(re) = self {
            return Box::new(re.find_iter(hay).map(|m| m.range()).filter(|r| !r.is_empty()));
        }
        let mut from = 0;
        Box::new(std::iter::from_fn(move || {
            if self.is_empty() {
                return None;
            }
            for (i, c) in hay[from..].char_indices() {
                let at = from + i;
                if self.eq(0, c)
                    && let Some(n) = self.prefix_len(hay[at..].chars())
                {
                    from = at + n;
                    return Some(at..at + n);
                }
            }
            from = hay.len();
            None
        }))
    }

    /// 正規表現で探すための、`from` の行の先頭から末尾までの文字列と、その先頭の位置
    fn hay(b: &Buffer, from: usize) -> (String, usize) {
        let base = b.line_start(b.line_of(from));
        (b.slice(base..b.len_bytes()), base)
    }

    /// 一致した範囲の、置き換えた後の文字列（正規表現なら `\&`、`\1`〜`\9` を一致した部分にする。emacs と同じ）
    pub fn expand(&self, b: &Buffer, m: &Range<usize>, to: &str) -> String {
        let Self::Regex(re) = self else { return to.to_string() };
        let (hay, base) = Self::hay(b, m.start);
        let Some(caps) = re.captures_at(&hay, m.start - base) else { return to.to_string() };
        expand_emacs(&caps, to)
    }

    /// 範囲 `r` の一致を、前から順にすべて（1 つずつ置き換えていくときと同じ進み方。長さ 0 の一致も含み、その後は
    /// 1 文字進める）。正規表現では、`r` の行の先頭から、`r` の終わりの行の末尾までを見る
    pub fn matches_between(&self, b: &Buffer, r: Range<usize>) -> Vec<Range<usize>> {
        if self.is_empty() || r.is_empty() && !matches!(self, Self::Regex(_)) {
            return Vec::new();
        }
        let Self::Regex(re) = self else {
            return self.find_all_in(&b.slice(r.clone())).map(|m| r.start + m.start..r.start + m.end).collect();
        };
        let base = b.line_start(b.line_of(r.start));
        let hay = b.slice(base..line_after(b, r.end));
        let mut out = Vec::new();
        let mut at = r.start - base;
        while let Some(m) = re.find_at(&hay, at).filter(|m| base + m.end() <= r.end) {
            out.push(base + m.start()..base + m.end());
            at = match hay[m.end()..].chars().next() {
                _ if !m.is_empty() => m.end(),
                Some(c) => m.end() + c.len_utf8(),
                None => break,
            };
        }
        out
    }

    /// [`Pattern::expand`] を、並んだ一致についてまとめて行う（見せるだけなので、最後の一致の行の末尾までしか見ない）
    pub fn expand_all(&self, b: &Buffer, ms: &[Range<usize>], to: &str) -> Vec<String> {
        let (Self::Regex(re), Some(first), Some(last)) = (self, ms.first(), ms.last()) else {
            return vec![to.to_string(); ms.len()];
        };
        if !to.contains('\\') {
            return vec![to.to_string(); ms.len()];
        }
        let base = b.line_start(b.line_of(first.start));
        let hay = b.slice(base..line_after(b, last.end));
        let one = |m: &Range<usize>| {
            re.captures_at(&hay, m.start - base).map_or_else(|| to.to_string(), |c| expand_emacs(&c, to))
        };
        ms.iter().map(one).collect()
    }

    fn match_at(&self, b: &Buffer, at: usize) -> Option<usize> {
        self.prefix_len(b.chars_from(at).map(|(_, c)| c)).map(|n| at + n)
    }

    /// `from` 以降から始まる最初の一致
    pub fn search_forward(&self, b: &Buffer, from: usize) -> Option<Range<usize>> {
        if self.is_empty() {
            return None;
        }
        if let Self::Regex(re) = self {
            let (hay, base) = Self::hay(b, from);
            return re.find_at(&hay, from - base).map(|m| base + m.start()..base + m.end());
        }
        for (at, c) in b.chars_from(from) {
            if self.eq(0, c)
                && let Some(end) = self.match_at(b, at)
            {
                return Some(at..end);
            }
        }
        None
    }

    /// 先頭が `limit` 以前にある最後の一致。`max_end` があれば、末尾がそれを超えるものは除く
    pub fn search_backward(&self, b: &Buffer, limit: usize, max_end: Option<usize>) -> Option<Range<usize>> {
        if self.is_empty() {
            return None;
        }
        let limit = limit.min(b.len_bytes());
        if let Self::Regex(re) = self {
            return Self::regex_backward(re, b, limit, max_end);
        }
        let here = b.chars_from(limit).next().map(|(_, c)| (limit, c));
        for (at, c) in here.into_iter().chain(b.chars_before(limit)) {
            if self.eq(0, c)
                && let Some(end) = self.match_at(b, at)
                && max_end.is_none_or(|m| end <= m)
            {
                return Some(at..end);
            }
        }
        None
    }
}

impl Pattern {
    /// 正規表現で、先頭が `limit` 以前にある最後の一致。バッファの先頭から `limit` まで、重なる一致も見ながら
    /// 前へ進む（行をまたぐ一致や `^` も、前向きと同じに効く。かかる時間は `limit` までの長さに比例する）
    fn regex_backward(re: &Regex, b: &Buffer, limit: usize, max_end: Option<usize>) -> Option<Range<usize>> {
        let hay = b.slice(0..b.len_bytes());
        let mut best = None;
        let mut at = 0;
        while let Some(m) = re.find_at(&hay, at) {
            if m.start() > limit {
                break;
            }
            if max_end.is_none_or(|e| m.end() <= e) {
                best = Some(m.range());
            }
            at = match hay[m.start()..].chars().next() {
                Some(c) => m.start() + c.len_utf8(),
                None => break,
            };
        }
        best
    }
}

/// `at` の行の、次の行の先頭（最後の行ならバッファの末尾）
fn line_after(b: &Buffer, at: usize) -> usize {
    let next = b.line_of(at) + 1;
    if next < b.line_count() { b.line_start(next) } else { b.len_bytes() }
}

/// emacs の置き換えの書き方（`\&` は一致全体、`\1`〜`\9` はその番号の括弧、`\\` は `\`）を展開する
pub fn expand_emacs(caps: &Captures, to: &str) -> String {
    let mut out = String::new();
    let mut it = to.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('&') => out.push_str(caps.get(0).map_or("", |m| m.as_str())),
            Some(d @ '0'..='9') => {
                let n = d as usize - '0' as usize;
                out.push_str(caps.get(n).map_or("", |m| m.as_str()));
            }
            Some(c) => out.push(c),
            None => out.push('\\'),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 文字列の中を探す() {
        let p = Pattern::new("ab", true);
        assert_eq!(p.find_all_in("xAbyab").collect::<Vec<_>>(), vec![1..3, 4..6]);
        let p = Pattern::new("Ab", false);
        assert_eq!(p.find_all_in("xAbyab").collect::<Vec<_>>(), vec![1..3]);
        let p = Pattern::new("本語", true);
        assert_eq!(p.find_in("日本語"), Some(3..9));
        assert_eq!(Pattern::new("aa", true).find_all_in("aaaaa").count(), 2, "重ならない");
        assert!(smart_fold("abc") && !smart_fold("aBc"));
    }

    #[test]
    fn バッファの中を前後に探す() {
        let b = Buffer::from_text("foo bar foo\nbar");
        let p = Pattern::new("foo", true);
        assert_eq!(p.search_forward(&b, 0), Some(0..3));
        assert_eq!(p.search_forward(&b, 1), Some(8..11));
        assert_eq!(p.search_forward(&b, 9), None);
        assert_eq!(p.search_backward(&b, 15, None), Some(8..11));
        assert_eq!(p.search_backward(&b, 8, None), Some(8..11), "limit の位置から始まるものも");
        assert_eq!(p.search_backward(&b, 9, Some(10)), Some(0..3), "末尾の制限");
        let p = Pattern::new("o\nb", true);
        assert_eq!(p.search_forward(&b, 0), Some(10..13), "改行をまたぐ");
    }

    #[test]
    fn 正規表現で前後に探す() {
        let b = Buffer::from_text("foo bar fo1\nbar food");
        let p = Pattern::regex(r"fo\w", true).unwrap();
        assert_eq!(p.search_forward(&b, 0), Some(0..3));
        assert_eq!(p.search_forward(&b, 1), Some(8..11));
        assert_eq!(p.search_forward(&b, 9), Some(16..19), "次の行も");
        assert_eq!(p.search_backward(&b, 20, None), Some(16..19));
        assert_eq!(p.search_backward(&b, 15, None), Some(8..11), "前の行へ戻る");
        assert_eq!(p.search_backward(&b, 8, None), Some(8..11), "limit の位置から始まるものも");
        assert_eq!(p.search_backward(&b, 9, Some(10)), Some(0..3), "末尾の制限");
        // ^ は行の先頭（探し始める位置が行の途中でも）
        let p = Pattern::regex("^bar", true).unwrap();
        assert_eq!(p.search_forward(&b, 2), Some(12..15));
        assert_eq!(p.search_backward(&b, 20, None), Some(12..15));
        // 長さ 0 の一致
        let p = Pattern::regex("^", true).unwrap();
        assert_eq!(p.search_forward(&b, 1), Some(12..12));
        // 行をまたぐ一致
        let p = Pattern::regex(r"1\nb", true).unwrap();
        assert_eq!(p.search_backward(&b, 20, None), Some(10..13));
        // 大文字と小文字
        assert!(Pattern::regex("FOO", false).unwrap().search_forward(&b, 0).is_none());
        assert!(smart_fold_regex(r"\w+\S") && !smart_fold_regex(r"\wA"));
        // 誤り
        assert!(Pattern::regex("(", true).is_err());
    }

    #[test]
    fn 正規表現の置き換えの文字列を展開する() {
        let b = Buffer::from_text("x = foo(1, 2)");
        let p = Pattern::regex(r"(\w+)\((\d), (\d)\)", true).unwrap();
        let m = p.search_forward(&b, 0).unwrap();
        assert_eq!(p.expand(&b, &m, r"\1[\3, \2] / \& \\"), r"foo[2, 1] / foo(1, 2) \");
        // 文字列のときは、そのまま
        assert_eq!(Pattern::new("foo", true).expand(&b, &(4..7), r"\1"), r"\1");
    }

    #[test]
    fn 正規表現の一致をすべて() {
        let p = Pattern::regex(r"\d+", true).unwrap();
        assert_eq!(p.find_all_in("a1b22c").collect::<Vec<_>>(), vec![1..2, 3..5]);
        assert_eq!(Pattern::regex("x*", true).unwrap().find_all_in("ab").count(), 0, "長さ 0 は除く");
    }
}
