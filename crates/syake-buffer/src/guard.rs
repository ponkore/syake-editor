//! 読み取り専用の範囲（emacs の text property の `read-only` に当たる。docs/concept-r4.md §4-4-2）。
//!
//! - 範囲は Anchor で持ち、編集に追従する（始めは `Bias::Right`、終わりは `Bias::Left`。範囲の端に入れた文字は
//!   範囲の外になる。emacs の `insert` が文字の属性を受け継がないのと同じ）
//! - 断る編集: 範囲の文字を 1 つでも消すか置き換える編集と、範囲の中に入れる編集。範囲の端に入れる編集は、
//!   その端の「粘り」で決める（emacs の `front-sticky` と `rear-nonsticky`。既定は emacs と同じく、前の端は
//!   入れられ、後ろの端は断る）
//! - 確かめ方は 2 つ:
//!   - 前もって: [`Buffer::blocks`] で確かめてから編集する（拡張と MCP の編集。断れば、その編集はしない）
//!   - まとめて: [`Buffer::begin_guard`] から [`Buffer::end_guard`] の間（コマンド 1 回）の編集は、ふつうに行い、
//!     どれかが断る編集なら、終わりにその間の編集をすべて戻す（emacs の `atomic-change-group` と同じく、
//!     コマンドの途中までの編集も残さない）。コマンドは自分の編集を前提に位置を計算するので、途中で止めない
//! - [`Buffer::edit_unguarded`] は確かめない（emacs の `inhibit-read-only`。プログラムが範囲を書き換えるとき）

use std::ops::Range;

use crate::{AnchorId, AnchorSetId, Bias, Buffer, undo};

/// 読み取り専用の範囲の集まり
pub(crate) struct Guard {
    set: AnchorSetId,
    ranges: Vec<Item>,
}

#[derive(Clone, Copy)]
struct Item {
    start: AnchorId,
    end: AnchorId,
    sticky: Sticky,
}

/// 範囲の端の粘り（その端に文字を入れるのを断るか）
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sticky {
    /// 始めの端に入れるのを断る（emacs の `front-sticky`）
    pub front: bool,
    /// 終わりの端に入れるのを断る（emacs の既定。`rear-nonsticky` なら `false`）
    pub rear: bool,
}

impl Default for Sticky {
    /// emacs の既定と同じ（前の端は入れられ、後ろの端は断る）
    fn default() -> Self {
        Self { front: false, rear: true }
    }
}

/// [`Buffer::begin_guard`] から [`Buffer::end_guard`] までの記録
pub(crate) struct Txn {
    /// 始めの undo の記録（戻したら、これに戻す）
    history: undo::History,
    /// 始めの読み取り専用の範囲
    ranges: Vec<(Range<usize>, Sticky)>,
    /// この間に行った編集（行った順）
    changes: Vec<undo::Change>,
    /// 断る編集があった
    hit: bool,
}

impl Buffer {
    /// `range` を読み取り専用にする（空の範囲は何もしない）。
    ///
    /// # Panics
    /// `range` が範囲外、または文字境界にないとき。
    pub fn protect(&mut self, range: Range<usize>, sticky: Sticky) {
        self.check_offset(range.start);
        self.check_offset(range.end);
        if range.is_empty() {
            return;
        }
        let set = match &self.guard {
            Some(g) => g.set,
            None => {
                let set = self.add_anchor_set();
                self.guard = Some(Guard { set, ranges: Vec::new() });
                set
            }
        };
        let ids = self.create_anchors(set, &[(range.start, Bias::Right), (range.end, Bias::Left)]);
        self.guard.as_mut().expect("作った").ranges.push(Item { start: ids[0], end: ids[1], sticky });
    }

    /// `range` を読み取り専用でなくする（重なる範囲は、外の部分だけ残す）。
    pub fn unprotect(&mut self, range: Range<usize>) {
        let old = self.protected();
        if !old.iter().any(|(r, _)| r.start < range.end && r.end > range.start) {
            return;
        }
        let mut keep = Vec::new();
        for (r, s) in old {
            if r.start < range.end && r.end > range.start {
                keep.push((r.start..range.start.max(r.start), s));
                keep.push((range.end.min(r.end)..r.end, s));
            } else {
                keep.push((r, s));
            }
        }
        self.set_protected(&keep);
    }

    /// 読み取り専用の範囲をすべて外す。
    pub fn clear_protected(&mut self) {
        if let Some(g) = self.guard.take() {
            self.remove_anchor_set(g.set);
        }
    }

    /// 読み取り専用の範囲（空になったものは除く。位置の順）。
    pub fn protected(&self) -> Vec<(Range<usize>, Sticky)> {
        let Some(g) = &self.guard else { return Vec::new() };
        let mut v: Vec<_> = g
            .ranges
            .iter()
            .map(|i| (self.anchor(g.set, i.start)..self.anchor(g.set, i.end), i.sticky))
            .filter(|(r, _)| r.start < r.end)
            .collect();
        v.sort_by_key(|(r, _)| (r.start, r.end));
        v
    }

    /// `offset` の文字が読み取り専用か。
    pub fn is_protected(&self, offset: usize) -> bool {
        self.protected().iter().any(|(r, _)| r.contains(&offset))
    }

    /// `range` を `text` で置き換える編集を、読み取り専用の範囲が断るか。
    pub fn blocks(&self, range: &Range<usize>, text: &str) -> bool {
        let Some(g) = &self.guard else { return false };
        g.ranges.iter().any(|i| {
            let (s, e) = (self.anchor(g.set, i.start), self.anchor(g.set, i.end));
            if s >= e {
                return false;
            }
            // 範囲の文字を消す
            if !range.is_empty() && range.start < e && range.end > s {
                return true;
            }
            // 範囲の中か端に入れる（入れる所は range.start）
            let p = range.start;
            !text.is_empty() && ((s < p && p < e) || (p == s && i.sticky.front) || (p == e && i.sticky.rear))
        })
    }

    /// ここからの編集を確かめ始める（コマンドの前）。読み取り専用の範囲が無ければ何もしない。
    /// 始めているなら何もしない。
    pub fn begin_guard(&mut self) {
        if self.txn.is_some() {
            return;
        }
        let ranges = self.protected();
        if ranges.is_empty() {
            return;
        }
        // 空になった範囲を捨てる
        if self.guard.as_ref().is_some_and(|g| g.ranges.len() != ranges.len()) {
            self.set_protected(&ranges);
        }
        self.txn = Some(Txn { history: self.history.clone(), ranges, changes: Vec::new(), hit: false });
    }

    /// 確かめるのを終える（コマンドの後）。断る編集があったなら、[`Buffer::begin_guard`] からの編集を
    /// すべて戻し（undo の記録も戻す）、`true` を返す。
    pub fn end_guard(&mut self) -> bool {
        let Some(t) = self.txn.take() else { return false };
        if !t.hit {
            return false;
        }
        for c in t.changes.iter().rev() {
            self.apply(c.start..c.start + c.new.len(), &c.old);
        }
        self.history = t.history;
        self.set_protected(&t.ranges);
        true
    }

    /// 確かめている間に、断る編集をしたか（[`Buffer::end_guard`] で戻すことになる）。
    pub fn guard_hit(&self) -> bool {
        self.txn.as_ref().is_some_and(|t| t.hit)
    }

    /// 読み取り専用の範囲を、`ranges` に作り直す
    fn set_protected(&mut self, ranges: &[(Range<usize>, Sticky)]) {
        self.clear_protected();
        for (r, s) in ranges {
            self.protect(r.clone(), *s);
        }
    }

    /// 編集の前: 確かめている間なら、断る編集かを覚える
    pub(crate) fn note_guard(&mut self, range: &Range<usize>, text: &str) {
        if self.txn.as_ref().is_some_and(|t| !t.hit) && self.blocks(range, text) {
            self.txn.as_mut().expect("確かめた").hit = true;
        }
    }

    /// 編集の後: 確かめている間なら、戻せるように覚える
    pub(crate) fn journal(&mut self, c: &undo::Change) {
        if let Some(t) = &mut self.txn {
            t.changes.push(c.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn buf() -> Buffer {
        // 「本文」の後ろの改行から「前日分」までを読み取り専用にする
        let mut b = Buffer::from_text("本文\n前日分\n");
        b.protect(6..17, Sticky::default());
        b
    }

    #[test]
    fn 範囲の文字を消すか中に入れる編集を断る() {
        let b = buf();
        assert!(b.blocks(&(7..10), ""));
        assert!(b.blocks(&(3..7), ""));
        assert!(b.blocks(&(9..9), "x"));
        assert!(b.blocks(&(0..17), "y"));
        // 後ろの端は断り、前の端と外は断らない
        assert!(b.blocks(&(17..17), "x"));
        assert!(!b.blocks(&(6..6), "x"));
        assert!(!b.blocks(&(0..6), ""));
        assert!(!b.blocks(&(9..9), ""));
        let mut c = Buffer::from_text("abc");
        c.protect(1..2, Sticky { front: true, rear: false });
        assert!(c.blocks(&(1..1), "x"));
        assert!(!c.blocks(&(2..2), "x"));
        assert!(c.is_protected(1) && !c.is_protected(2));
    }

    #[test]
    fn 範囲は編集に追従し_端に入れた文字は外になる() {
        let mut b = buf();
        b.edit(0..0, "前に");
        b.edit(12..12, "x");
        assert_eq!(b.text(), "前に本文x\n前日分\n");
        assert_eq!(b.protected()[0].0, 13..24);
        // 確かめない編集は、範囲の中も変える
        b.edit_unguarded(13..24, "");
        assert!(b.protected().is_empty());
    }

    #[test]
    fn 確かめている間に断る編集があれば_その間の編集をすべて戻す() {
        let mut b = buf();
        b.edit(0..0, "a");
        b.undo_boundary();
        b.begin_guard();
        b.edit(1..1, "b");
        b.edit(8..9, "");
        assert!(b.guard_hit());
        b.edit(0..0, "c");
        assert!(b.end_guard());
        assert_eq!(b.text(), "a本文\n前日分\n");
        assert_eq!(b.protected()[0].0, 7..18);
        // undo の記録も戻っている（「a」を入れたことだけ）
        assert_eq!(b.undo(), Some(0));
        assert_eq!(b.text(), "本文\n前日分\n");
        // 断る編集が無ければ残す
        let mut b = buf();
        b.begin_guard();
        b.edit(0..0, "z");
        assert!(!b.end_guard());
        assert_eq!(b.text(), "z本文\n前日分\n");
    }

    #[test]
    fn undo_も範囲を変えるなら戻す() {
        let mut b = Buffer::from_text("abc");
        b.edit(3..3, "def");
        b.undo_boundary();
        b.protect(3..6, Sticky::default());
        b.begin_guard();
        b.undo();
        assert!(b.end_guard());
        assert_eq!(b.text(), "abcdef");
        assert!(b.can_undo());
    }

    #[test]
    fn 読み取り専用でなくすると_外の部分だけ残る() {
        let mut b = Buffer::from_text("0123456789");
        b.protect(2..8, Sticky::default());
        b.unprotect(4..6);
        let r: Vec<_> = b.protected().into_iter().map(|(r, _)| r).collect();
        assert_eq!(r, vec![2..4, 6..8]);
        b.clear_protected();
        assert!(b.protected().is_empty());
        // 範囲が無ければ、確かめ始めても何もしない
        b.begin_guard();
        b.edit(0..10, "");
        assert!(!b.end_guard());
    }
}
