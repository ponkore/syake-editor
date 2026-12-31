//! 括弧の対応の強調（emacs の show-paren-mode。設定の editor.show_paren）。
//!
//! - ポイントの直後が開き括弧なら、それと対になる閉じ括弧を、直前が閉じ括弧なら、対になる開き括弧を探す
//!   （どちらもあれば直後の開き括弧。emacs と同じ）
//! - 構文木があれば、その括弧を最初か最後の子に持つノードの反対の端を対とする（文字列やコメントの中の括弧を
//!   数えない）。構文木で決まらなければ、文字を数えて探す（同じ種類の括弧の入れ子を数え、違う種類の閉じ括弧に
//!   当たれば対にならない）。探すのは前後 64 KiB まで
//! - 対にならなければ（違う種類の括弧に当たるか、バッファの端まで無ければ）、ポイントの括弧だけを別の色にする
//!
//! `%`（設定の editor.percent_match。vim の `%`）も、同じ決め方で対になる括弧を探して飛ぶ。ポイントの直後
//! （カーソルの下）が括弧のときだけで、括弧の上でなければ `%` の文字を入れる。

use super::Editor;
use syake_i18n::tr;

/// 文字を数えて探す範囲（バイト）
const SCAN_LIMIT: usize = 64 * 1024;

const PAIRS: &[(char, char)] = &[('(', ')'), ('[', ']'), ('{', '}')];

fn closer_of(c: char) -> Option<char> {
    PAIRS.iter().find(|p| p.0 == c).map(|p| p.1)
}

fn opener_of(c: char) -> Option<char> {
    PAIRS.iter().find(|p| p.1 == c).map(|p| p.0)
}

/// 強調する括弧（ポイントの括弧の位置と、対になる括弧の位置。対にならなければ None）
pub(super) type ParenHit = (usize, Option<usize>);

/// `text` の `pos` の開き括弧と対になる閉じ括弧を、文字を数えて探す（`text` は `pos` から先）
fn scan_forward(text: &str, open: char) -> Option<Option<usize>> {
    let close = closer_of(open)?;
    let mut stack = vec![close];
    for (i, c) in text.char_indices().skip(1) {
        if let Some(cl) = closer_of(c) {
            stack.push(cl);
        } else if opener_of(c).is_some() {
            let want = stack.pop()?;
            if c != want {
                return Some(None);
            }
            if stack.is_empty() {
                return Some(Some(i));
            }
        }
    }
    None
}

/// `text`（閉じ括弧の手前まで）を後ろから数えて、`close` と対になる開き括弧を探す
fn scan_backward(text: &str, close: char) -> Option<Option<usize>> {
    let open = opener_of(close)?;
    let mut stack = vec![open];
    for (i, c) in text.char_indices().rev() {
        if let Some(op) = opener_of(c) {
            // 閉じ括弧（後ろから見ると入れ子の始まり）
            stack.push(op);
        } else if closer_of(c).is_some() {
            let want = stack.pop()?;
            if c != want {
                return Some(None);
            }
            if stack.is_empty() {
                return Some(Some(i));
            }
        }
    }
    None
}

/// `at` の閉じ括弧と対になる開き括弧を、文字を数えて探す（字下げに使う）
pub(super) fn open_before(b: &syake_buffer::Buffer, at: usize) -> Option<usize> {
    let close = b.slice(at..b.next_char(at)).chars().next()?;
    let start = at.saturating_sub(SCAN_LIMIT);
    let start = (0..=start).rev().find(|&i| b.is_char_boundary(i)).unwrap_or(0);
    scan_backward(&b.slice(start..at), close)?.map(|i| start + i)
}

impl Editor {
    /// `at` の括弧（開きでも閉じでも）と対になる括弧の位置。括弧でないか、対にならなければ None。
    /// 構文木があればそれで、無ければ文字を数えて探す（強調と同じ決め方。`%` と字下げが使う）
    pub(super) fn matching_paren(&self, id: u32, at: usize) -> Option<usize> {
        let e = self.cur(id);
        let b = &e.buf;
        let len = b.len_bytes();
        let c = b.slice(at..b.next_char(at).min(len)).chars().next()?;
        if let Some(want) = closer_of(c) {
            if let Some(q) = e.syntax.as_ref().and_then(|s| s.bracket_pair(at)).filter(|q| *q > at) {
                return b.slice(q..q + 1).starts_with(want).then_some(q);
            }
            let end = (at + SCAN_LIMIT).min(len);
            let end = (end..=len).find(|&i| b.is_char_boundary(i)).unwrap_or(len);
            scan_forward(&b.slice(at..end), c)?.map(|i| at + i)
        } else if let Some(want) = opener_of(c) {
            if let Some(q) = e.syntax.as_ref().and_then(|s| s.bracket_pair(at)).filter(|q| *q < at) {
                return b.slice(q..q + 1).starts_with(want).then_some(q);
            }
            open_before(b, at)
        } else {
            None
        }
    }

    /// `%` で飛べるか（設定が有効で、ポイントの直後（カーソルの下）が括弧）
    pub(super) fn at_matching_paren(&self, id: u32) -> bool {
        // `{%` などの対を打っているところなら、文字を入れる
        let typing = || self.smartparens(id) && self.wide_typed(id, '%', &self.pairs(id)).is_some();
        if !self.local(id).percent_match || typing() {
            return false;
        }
        let b = self.buf(id);
        let p = self.point(id);
        b.slice(p..b.next_char(p)).chars().next().is_some_and(|c| closer_of(c).is_some() || opener_of(c).is_some())
    }

    /// 対になる括弧へ飛ぶ（vim の `%`。飛ぶ前にマークを置く）
    pub(super) fn goto_matching_paren(&mut self, id: u32) -> Result<(), String> {
        let p = self.point(id);
        let q = self.matching_paren(id, p).ok_or_else(|| tr!("No matching parenthesis"))?;
        self.set_mark(id, p, false);
        self.set_point(id, q);
        Ok(())
    }

    /// ウィンドウ `id` の、強調する括弧（設定で切っていれば、括弧が無ければ None）
    pub(super) fn paren_hit(&self, id: u32) -> Option<ParenHit> {
        if !self.local(id).show_paren {
            return None;
        }
        let e = self.cur(id);
        let b = &e.buf;
        let p = self.point(id);
        let len = b.len_bytes();
        let after = b.slice(p..b.next_char(p).min(len)).chars().next();
        let before = (p > 0).then(|| b.slice(b.prev_char(p)..p).chars().next()).flatten();
        let tree_pair = |pos: usize| e.syntax.as_ref().and_then(|s| s.bracket_pair(pos));
        let matches = |pos: usize, want: char| b.slice(pos..pos + 1).starts_with(want);
        if let Some(c) = after.filter(|c| closer_of(*c).is_some()) {
            let want = closer_of(c).expect("開き括弧");
            if let Some(q) = tree_pair(p).filter(|q| *q > p) {
                return Some((p, matches(q, want).then_some(q)));
            }
            let end = (p + SCAN_LIMIT).min(len);
            let end = (end..=len).find(|&i| b.is_char_boundary(i)).unwrap_or(len);
            // バッファの末尾まで探して無ければ、対にならない（探す範囲で切ったなら、わからないので何もしない）
            let found = match scan_forward(&b.slice(p..end), c) {
                Some(f) => f,
                None if end == len => None,
                None => return None,
            };
            return Some((p, found.map(|i| p + i)));
        }
        if let Some(c) = before.filter(|c| opener_of(*c).is_some()) {
            let at = p - 1;
            let want = opener_of(c).expect("閉じ括弧");
            if let Some(q) = tree_pair(at).filter(|q| *q < at) {
                return Some((at, matches(q, want).then_some(q)));
            }
            let start = at.saturating_sub(SCAN_LIMIT);
            let start = (0..=start).rev().find(|&i| b.is_char_boundary(i)).unwrap_or(0);
            let found = match scan_backward(&b.slice(start..at), c) {
                Some(f) => f,
                None if start == 0 => None,
                None => return None,
            };
            return Some((at, found.map(|i| start + i)));
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 文字を数えて括弧の対を探す() {
        assert_eq!(scan_forward("(a [b] {c})x", '('), Some(Some(10)));
        assert_eq!(scan_forward("(a ]", '('), Some(None), "違う種類の閉じ括弧");
        assert_eq!(scan_forward("(a (b)", '('), None, "閉じていない");
        assert_eq!(scan_backward("x(a [b] {c}", ')'), Some(Some(1)));
        assert_eq!(scan_backward("[a ", ')'), Some(None));
        assert_eq!(scan_backward("a b", ')'), None);
        assert_eq!(scan_backward("(a [", ']'), Some(Some(3)));
        assert_eq!(scan_backward("{(a ", ']'), Some(None));
    }
}
