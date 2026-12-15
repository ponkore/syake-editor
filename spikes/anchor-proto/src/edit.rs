//! 編集の表現、位置の変換規則、版番号つきの編集ログ。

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
                Bias::Right => self.start + self.new_len,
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
            // 空の範囲のちょうどその位置に挿入された場合、始点（Right）が終点（Left）を追い越すので、空のまま後ろに寄せる。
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

    pub fn push(&mut self, e: Edit) {
        self.edits.push(e);
    }

    /// 版 `from` から現在までの編集。
    ///
    /// # Panics
    /// `from` がすでに捨てた版のとき（`from < oldest()`）。
    pub fn since(&self, from: Version) -> &[Edit] {
        assert!(
            from >= self.base,
            "版 {from} はすでに捨てられている（保持しているのは {} 以降）",
            self.base
        );
        &self.edits[(from - self.base) as usize..]
    }

    /// 版 `from` の位置を現在の版の位置に変換する。
    pub fn transform(&self, pos: usize, bias: Bias, from: Version) -> usize {
        self.since(from).iter().fold(pos, |p, e| e.transform(p, bias))
    }

    /// 版 `from` の範囲を現在の版の範囲に変換する。途中の編集で無効になったら `None`。
    pub fn transform_range(&self, r: Range<usize>, from: Version) -> Option<Range<usize>> {
        self.since(from)
            .iter()
            .try_fold(r, |r, e| e.transform_range(r))
    }

    /// 版 `keep_from` より前の編集を捨てる。
    pub fn compact(&mut self, keep_from: Version) {
        let keep_from = keep_from.clamp(self.base, self.version());
        let n = (keep_from - self.base) as usize;
        self.edits.drain(..n);
        self.base = keep_from;
    }
}
