//! 編集の表現、位置の変換規則、版番号つきの編集ログ（docs/concept-r4.md §4-4。試作は
//! `spikes/anchor-proto/src/edit.rs`）。

use std::ops::Range;

/// Anchor の寄り方。Anchor のちょうどその位置に文字が挿入されたときの振る舞いを決める。
///
/// - `Left`: 挿入された文字の**前**に残る（emacs の marker の insertion-type = nil）
/// - `Right`: 挿入された文字の**後ろ**に動く（insertion-type = t）
///
/// 並び順は `Left < Right`。同じ位置にある Anchor は Left が先に来る。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Bias {
    Left,
    Right,
}

/// 1 回の編集。「`start` から `old_len` バイトを、`new_len` バイトのテキストで置き換える」。
/// 挿入は `old_len == 0`、削除は `new_len == 0`。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Edit {
    pub start: usize,
    pub old_len: usize,
    pub new_len: usize,
}

impl Edit {
    pub fn old_end(&self) -> usize {
        self.start + self.old_len
    }

    pub fn new_end(&self) -> usize {
        self.start + self.new_len
    }

    /// 位置 `pos` を、この編集の後の位置に変換する。
    ///
    /// 規則（emacs で「削除してから挿入する」ときの marker の動きと同じ）:
    /// - 編集範囲より前: そのまま
    /// - 編集範囲より後ろ: 長さの差だけずらす
    /// - 編集範囲 `[start, old_end]` の中（両端を含む）: 置き換えられたテキストと一緒に消えるので、
    ///   Left なら新しいテキストの前（`start`）、Right なら後ろ（`start + new_len`）に寄せる
    ///
    /// 純粋な挿入（`old_len == 0`）では 3 つ目の規則が「挿入位置ちょうどの Anchor」に当たる。
    #[inline]
    pub fn transform(&self, pos: usize, bias: Bias) -> usize {
        if pos < self.start {
            pos
        } else if pos > self.old_end() {
            pos - self.old_len + self.new_len
        } else {
            match bias {
                Bias::Left => self.start,
                Bias::Right => self.new_end(),
            }
        }
    }

    /// 範囲 `[r.start, r.end)` を変換する。編集が範囲の**内部**に触れた場合は `None`（無効になった）を返す。
    ///
    /// 範囲の端の扱い: 始点は Right、終点は Left として変換する。
    /// つまり、範囲のちょうど前や後ろに挿入された文字は範囲に含めない（範囲は広がらない）。
    /// LSP の診断や検索結果のように「その時点のテキストを指していた範囲」は、中身が変わったら意味を失うため。
    #[inline]
    pub fn transform_range(&self, r: Range<usize>) -> Option<Range<usize>> {
        let touches_inside = if self.old_len == 0 {
            r.start < self.start && self.start < r.end
        } else {
            self.start < r.end && r.start < self.old_end()
        };
        if touches_inside {
            None
        } else {
            let start = self.transform(r.start, Bias::Right);
            // 空の範囲のちょうどその位置に挿入された場合、始点（Right）が終点（Left）を追い越すので、空のまま後ろに寄せる
            let end = self.transform(r.end, Bias::Left).max(start);
            Some(start..end)
        }
    }
}

/// 版番号は「これまでに行った編集の回数」。
pub type Version = u64;

/// 版番号つきの編集ログ。`edits[i]` は版 `base + i` から `base + i + 1` への編集。
///
/// 古いスナップショット（版 v）に対して計算した位置を、現在の版の位置に変換するために使う。
/// 古い版が不要になったら `compact` で捨てる。
#[derive(Clone, Debug, Default)]
pub struct EditLog {
    base: Version,
    edits: Vec<Edit>,
}

impl EditLog {
    pub fn new() -> Self {
        Self::default()
    }

    /// 現在の版。
    pub fn version(&self) -> Version {
        self.base + self.edits.len() as Version
    }

    /// まだ保持している最も古い版。これより古い版からは変換できない。
    pub fn oldest(&self) -> Version {
        self.base
    }

    pub fn len(&self) -> usize {
        self.edits.len()
    }

    pub fn is_empty(&self) -> bool {
        self.edits.is_empty()
    }

    pub(crate) fn push(&mut self, e: Edit) {
        self.edits.push(e);
    }

    /// 版 `from` から現在までの編集。`from` がすでに捨てた版なら `None`。
    pub fn since(&self, from: Version) -> Option<&[Edit]> {
        let i = from.checked_sub(self.base)?;
        self.edits.get(i as usize..)
    }

    /// 版 `from` の位置を現在の版の位置に変換する。`from` がすでに捨てた版なら `None`。
    pub fn transform(&self, pos: usize, bias: Bias, from: Version) -> Option<usize> {
        Some(self.since(from)?.iter().fold(pos, |p, e| e.transform(p, bias)))
    }

    /// 版 `from` の範囲を現在の版の範囲に変換する。途中の編集で無効になったとき、
    /// または `from` がすでに捨てた版のときは `None`。
    pub fn transform_range(&self, r: Range<usize>, from: Version) -> Option<Range<usize>> {
        self.since(from)?.iter().try_fold(r, |r, e| e.transform_range(r))
    }

    /// 版 `keep_from` より前の編集を捨てる。
    pub(crate) fn compact(&mut self, keep_from: Version) {
        let keep_from = keep_from.clamp(self.base, self.version());
        let n = (keep_from - self.base) as usize;
        self.edits.drain(..n);
        self.base = keep_from;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ins(start: usize, len: usize) -> Edit {
        Edit { start, old_len: 0, new_len: len }
    }
    fn del(start: usize, end: usize) -> Edit {
        Edit { start, old_len: end - start, new_len: 0 }
    }
    fn repl(start: usize, end: usize, len: usize) -> Edit {
        Edit { start, old_len: end - start, new_len: len }
    }

    #[test]
    fn 挿入の規則() {
        let e = ins(5, 3);
        assert_eq!(e.transform(4, Bias::Left), 4, "前はそのまま");
        assert_eq!(e.transform(5, Bias::Left), 5, "ちょうどの位置: Left は挿入文字の前に残る");
        assert_eq!(e.transform(5, Bias::Right), 8, "ちょうどの位置: Right は挿入文字の後ろへ");
        assert_eq!(e.transform(6, Bias::Left), 9, "後ろは挿入した長さだけずれる");
    }

    #[test]
    fn 削除の規則() {
        let e = del(5, 10);
        assert_eq!(e.transform(4, Bias::Right), 4);
        for pos in 5..=10 {
            for bias in [Bias::Left, Bias::Right] {
                assert_eq!(e.transform(pos, bias), 5, "削除範囲の中（両端を含む）は開始位置に寄る");
            }
        }
        assert_eq!(e.transform(11, Bias::Left), 6);
    }

    #[test]
    fn 置換の規則() {
        let e = repl(5, 10, 2);
        assert_eq!(e.transform(7, Bias::Left), 5, "置き換えられた範囲の中: Left は新しいテキストの前");
        assert_eq!(e.transform(7, Bias::Right), 7, "置き換えられた範囲の中: Right は新しいテキストの後ろ");
        assert_eq!(e.transform(10, Bias::Left), 5);
        assert_eq!(e.transform(10, Bias::Right), 7);
        assert_eq!(e.transform(12, Bias::Left), 9);
    }

    #[test]
    fn 範囲の規則() {
        let r = 10..20;
        assert_eq!(ins(15, 3).transform_range(r.clone()), None, "内部への挿入で無効");
        assert_eq!(ins(10, 3).transform_range(r.clone()), Some(13..23), "始点ちょうどへの挿入は範囲に含めない");
        assert_eq!(ins(20, 3).transform_range(r.clone()), Some(10..20), "終点ちょうどへの挿入も含めない");
        assert_eq!(del(5, 10).transform_range(r.clone()), Some(5..15), "直前の削除");
        assert_eq!(del(5, 11).transform_range(r.clone()), None, "範囲にかかる削除で無効");
        assert_eq!(del(20, 25).transform_range(r.clone()), Some(10..20), "直後の削除");
        assert_eq!(repl(0, 10, 2).transform_range(r.clone()), Some(2..12), "直前の置換");
        assert_eq!(repl(12, 13, 1).transform_range(r.clone()), None, "内部の置換で無効");
        assert_eq!(ins(10, 3).transform_range(10..10), Some(13..13), "空の範囲への挿入");
        assert_eq!(del(10, 10).transform_range(r), Some(10..20));
    }

    #[test]
    fn 編集ログの版() {
        let mut log = EditLog::new();
        assert_eq!(log.version(), 0);
        log.push(ins(0, 2)); // 版 0 → 1
        log.push(del(10, 15)); // 版 1 → 2
        assert_eq!(log.version(), 2);
        assert_eq!(log.transform(20, Bias::Left, 0), Some(17), "版 0 の 20 → +2 → 22 → -5 → 17");
        assert_eq!(log.transform(20, Bias::Left, 1), Some(15), "版 1 の 20 → -5 → 15");
        log.compact(1);
        assert_eq!(log.oldest(), 1);
        assert_eq!(log.transform(20, Bias::Left, 1), Some(15));
        assert_eq!(log.transform(20, Bias::Left, 0), None, "捨てた版からは変換できない");
        assert_eq!(log.transform(20, Bias::Left, 3), None, "まだ無い版");
    }
}
