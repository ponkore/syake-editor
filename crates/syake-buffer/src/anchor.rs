//! Anchor（編集してもずれない位置の参照）の格納（docs/concept-r4.md §4-4。試作は
//! `spikes/anchor-proto/src/store.rs` の SortedVec）。
//!
//! (位置, 寄り方) の順に並べた配列 ＋ ハンドル → 添字の対応表。
//!
//! | 操作 | 費用 |
//! |---|---|
//! | 編集の反映 | 編集位置より後ろの件数に比例 |
//! | 位置の取得 | O(1) |
//! | 範囲の検索 | O(log n + k) |
//! | 1 個の作成・削除 | O(n)。大量に作るときは [`AnchorSet::create_batch`] を使う |
//!
//! 用途ごと（ポイントとマーク、診断、git の差分マーカーなど）に [`AnchorSet`] を分けて、
//! 1 つあたりの件数を小さく保つ。1 つが 10 万個を超えるようになったら B 木に移る（§4-4）。

use std::ops::Range;

use crate::edit::{Bias, Edit};

/// Anchor のハンドル。拡張 API などに渡す「編集してもずれない位置」の識別子。
/// 削除したハンドルの番号は、後で作る Anchor に使い回す。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AnchorId(pub u32);

#[derive(Clone, Copy, Debug)]
struct Entry {
    offset: usize,
    bias: Bias,
    id: u32,
}

const DEAD: u32 = u32::MAX;

/// Anchor の集まり。位置は常に現在の版のもの。
#[derive(Clone, Default)]
pub struct AnchorSet {
    entries: Vec<Entry>,
    /// ハンドル → entries の添字（削除済みは DEAD）
    index_of: Vec<u32>,
    free: Vec<u32>,
    scratch: Vec<Entry>,
}

impl AnchorSet {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn alloc_id(&mut self) -> u32 {
        if let Some(id) = self.free.pop() {
            id
        } else {
            self.index_of.push(DEAD);
            self.index_of.len() as u32 - 1
        }
    }

    fn reindex(&mut self, range: Range<usize>) {
        for i in range {
            self.index_of[self.entries[i].id as usize] = i as u32;
        }
    }

    fn index(&self, id: AnchorId) -> usize {
        let idx = self.index_of.get(id.0 as usize).copied().unwrap_or(DEAD);
        assert_ne!(idx, DEAD, "削除済みの Anchor {id:?}");
        idx as usize
    }

    /// (位置, 寄り方) の順で `entry` が入る添字
    fn slot_for(&self, offset: usize, bias: Bias) -> usize {
        self.entries.partition_point(|e| (e.offset, e.bias) <= (offset, bias))
    }

    /// Anchor を作る。`offset` は現在のテキストの文字境界であること（[`crate::Buffer`] を通すと確かめる）。
    pub(crate) fn create(&mut self, offset: usize, bias: Bias) -> AnchorId {
        let id = self.alloc_id();
        let idx = self.slot_for(offset, bias);
        self.entries.insert(idx, Entry { offset, bias, id });
        let n = self.entries.len();
        self.reindex(idx..n);
        AnchorId(id)
    }

    /// まとめて作る（LSP の診断を一括で受け取る場合など）。O((n + m) log(n + m))。
    pub(crate) fn create_batch(&mut self, items: &[(usize, Bias)]) -> Vec<AnchorId> {
        let mut ids = Vec::with_capacity(items.len());
        for &(offset, bias) in items {
            let id = self.alloc_id();
            self.entries.push(Entry { offset, bias, id });
            ids.push(AnchorId(id));
        }
        self.entries.sort_by_key(|e| (e.offset, e.bias));
        let n = self.entries.len();
        self.reindex(0..n);
        ids
    }

    pub fn remove(&mut self, id: AnchorId) {
        let idx = self.index(id);
        self.entries.remove(idx);
        self.index_of[id.0 as usize] = DEAD;
        self.free.push(id.0);
        let n = self.entries.len();
        self.reindex(idx..n);
    }

    /// すべて削除する（ハンドルはすべて無効になる）。
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Anchor の現在の位置。
    pub fn offset(&self, id: AnchorId) -> usize {
        self.entries[self.index(id)].offset
    }

    pub fn bias(&self, id: AnchorId) -> Bias {
        self.entries[self.index(id)].bias
    }

    pub fn contains(&self, id: AnchorId) -> bool {
        self.index_of.get(id.0 as usize).is_some_and(|&i| i != DEAD)
    }

    /// Anchor を動かす（ポイントの移動など）。ハンドルは変わらない。費用は移動の前後の間にある件数に比例する。
    pub(crate) fn set_offset(&mut self, id: AnchorId, offset: usize) {
        let from = self.index(id);
        let mut e = self.entries[from];
        if e.offset == offset {
            return;
        }
        e.offset = offset;
        self.entries.remove(from);
        let to = self.slot_for(e.offset, e.bias);
        self.entries.insert(to, e);
        self.reindex(from.min(to)..from.max(to) + 1);
    }

    /// 位置が `range` に含まれる Anchor を、位置の順に返す（画面に見えている範囲の診断を描く場合など）。
    pub fn in_range(&self, range: Range<usize>) -> impl Iterator<Item = (AnchorId, usize)> + '_ {
        let lo = self.entries.partition_point(|e| e.offset < range.start);
        self.entries[lo..].iter().take_while(move |e| e.offset < range.end).map(|e| (AnchorId(e.id), e.offset))
    }

    /// 編集を反映する。
    pub(crate) fn apply_edit(&mut self, edit: &Edit) {
        // 編集位置より前の Anchor は変わらないので触らない
        let lo = self.entries.partition_point(|e| e.offset < edit.start);
        let hi = self.entries.partition_point(|e| e.offset <= edit.old_end());

        // [lo, hi): 編集範囲の中（両端を含む）。Left は start、Right は start + new_len に寄せる。
        // 元の並びで Right の後ろに Left が来ていると順序が逆転するので、Left を前に集め直す（安定な分割）
        if lo < hi {
            let seg = &self.entries[lo..hi];
            let needs_reorder = seg.windows(2).any(|w| w[0].bias == Bias::Right && w[1].bias == Bias::Left);
            if needs_reorder {
                self.scratch.clear();
                self.scratch.extend(seg.iter().filter(|e| e.bias == Bias::Left));
                self.scratch.extend(seg.iter().filter(|e| e.bias == Bias::Right));
                self.entries[lo..hi].copy_from_slice(&self.scratch);
            }
            for e in &mut self.entries[lo..hi] {
                e.offset = edit.transform(e.offset, e.bias);
            }
            if needs_reorder {
                self.reindex(lo..hi);
            }
        }

        // [hi, ..): 編集範囲より後ろ。全員が同じだけずれる（順序は変わらない）
        if edit.old_len != edit.new_len {
            for e in &mut self.entries[hi..] {
                e.offset = e.offset - edit.old_len + edit.new_len;
            }
        }
    }

    /// 確保しているヒープのバイト数（概算）。
    pub fn heap_bytes(&self) -> usize {
        (self.entries.capacity() + self.scratch.capacity()) * size_of::<Entry>()
            + (self.index_of.capacity() + self.free.capacity()) * 4
    }

    /// テスト用: 並び順と対応表が正しいか確かめる。
    #[doc(hidden)]
    pub fn debug_check(&self) {
        for w in self.entries.windows(2) {
            assert!(
                (w[0].offset, w[0].bias) <= (w[1].offset, w[1].bias),
                "並び順が壊れている: {:?} > {:?}",
                w[0],
                w[1]
            );
        }
        for (i, e) in self.entries.iter().enumerate() {
            assert_eq!(self.index_of[e.id as usize], i as u32, "対応表が壊れている");
        }
        let live = self.index_of.iter().filter(|&&i| i != DEAD).count();
        assert_eq!(live, self.entries.len(), "対応表の件数");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 動かしても対応表は正しい() {
        let mut s = AnchorSet::new();
        let ids: Vec<_> = (0..10).map(|i| s.create(i * 10, Bias::Left)).collect();
        s.set_offset(ids[2], 95);
        s.set_offset(ids[9], 0);
        s.set_offset(ids[5], 50);
        s.debug_check();
        assert_eq!((s.offset(ids[2]), s.offset(ids[9]), s.offset(ids[5])), (95, 0, 50));
        let found: Vec<_> = s.in_range(0..21).map(|(_, o)| o).collect();
        assert_eq!(found, vec![0, 0, 10]);
        s.remove(ids[0]);
        assert!(!s.contains(ids[0]));
        let again = s.create(7, Bias::Right);
        assert_eq!(again, ids[0], "削除したハンドルの番号は使い回す");
        s.debug_check();
    }

    #[test]
    #[should_panic(expected = "削除済み")]
    fn 削除したハンドルは使えない() {
        let mut s = AnchorSet::new();
        let id = s.create(0, Bias::Left);
        s.remove(id);
        s.offset(id);
    }
}
