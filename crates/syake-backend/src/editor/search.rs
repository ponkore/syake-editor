//! 文字列の検索（インクリメンタルサーチと completion で使う）。
//!
//! - 大文字と小文字: 探す文字列に大文字が無ければ区別しない（emacs の search-upper-case と同じ）
//! - 区別しないときは、1 文字の小文字にできる文字だけを小文字にして比べる（バイトの長さが変わらない範囲で）

use std::ops::Range;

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

/// 比べる形にした、探す文字列
pub struct Pattern {
    chars: Vec<char>,
    fold: bool,
}

impl Pattern {
    pub fn new(pat: &str, fold: bool) -> Self {
        let chars = pat.chars().map(|c| if fold { fold_char(c) } else { c }).collect();
        Self { chars, fold }
    }

    pub fn is_empty(&self) -> bool {
        self.chars.is_empty()
    }

    fn eq(&self, i: usize, c: char) -> bool {
        let c = if self.fold { fold_char(c) } else { c };
        self.chars[i] == c
    }

    /// 文字の並びの先頭が一致すれば、一致した部分のバイトの長さ
    fn prefix_len(&self, mut it: impl Iterator<Item = char>) -> Option<usize> {
        let mut len = 0;
        for i in 0..self.chars.len() {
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

    /// `hay` の中の一致をすべて（重ならないもの）
    pub fn find_all_in<'a>(&'a self, hay: &'a str) -> impl Iterator<Item = Range<usize>> + 'a {
        let mut from = 0;
        std::iter::from_fn(move || {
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
        })
    }

    fn match_at(&self, b: &Buffer, at: usize) -> Option<usize> {
        self.prefix_len(b.chars_from(at).map(|(_, c)| c)).map(|n| at + n)
    }

    /// `from` 以降から始まる最初の一致
    pub fn search_forward(&self, b: &Buffer, from: usize) -> Option<Range<usize>> {
        if self.is_empty() {
            return None;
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
}
