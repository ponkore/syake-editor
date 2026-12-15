//! Anchor の格納方法。同じインタフェース [`AnchorStore`] で 3 つの方式を比べる。
//!
//! | 方式 | 編集 1 回 | 位置の取得 | 範囲の検索 |
//! |---|---|---|---|
//! | [`EagerVec`]   全 Anchor を毎回更新する単純な配列 | O(n) | O(1) | O(n) |
//! | [`SortedVec`]  位置順に並べた配列（r3 §4-4 の「最初の案」） | 編集位置より後ろだけ O(n) | O(1) | O(log n + k) |
//! | [`LazyLog`]    編集ログを使って、必要になったときに解決する | O(1) | 未反映の編集数に比例 | 全件の解決が必要 |

use std::ops::Range;

use crate::edit::{Bias, Edit, EditLog};

/// Anchor のハンドル。拡張 API などに渡す「編集してもずれない位置」の識別子。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AnchorId(pub u32);

pub trait AnchorStore: Clone {
    const NAME: &'static str;

    fn new() -> Self;
    /// 現在の版の位置 `offset` に Anchor を作る。
    fn create(&mut self, offset: usize, bias: Bias, log: &EditLog) -> AnchorId;
    /// まとめて作る（LSP の診断を一括で受け取る場合など）。
    fn create_batch(&mut self, items: &[(usize, Bias)], log: &EditLog) -> Vec<AnchorId> {
        items.iter().map(|&(o, b)| self.create(o, b, log)).collect()
    }
    fn remove(&mut self, id: AnchorId);
    /// 編集を反映する。`log` にはすでに `edit` が追加されている。
    fn apply_edit(&mut self, edit: &Edit, log: &EditLog);
    /// Anchor の現在の位置。
    fn resolve(&mut self, id: AnchorId, log: &EditLog) -> usize;
    /// 位置が `range` に含まれる Anchor を `out` に追加する（画面に見えている範囲の診断を描く場合など）。
    fn in_range(&mut self, range: Range<usize>, log: &EditLog, out: &mut Vec<(AnchorId, usize)>);
    /// すべての Anchor を現在の版にそろえる（編集ログを捨てる前に呼ぶ）。
    fn sync_all(&mut self, _log: &EditLog) {}
    fn len(&self) -> usize;
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// 確保しているヒープのバイト数（概算）。
    fn heap_bytes(&self) -> usize;
    /// テスト用: 内部の整合性を確かめる。
    fn debug_check(&self) {}
}

// ---------------------------------------------------------------------------
// EagerVec: 単純な配列。編集のたびに全 Anchor を更新する。
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct Slot {
    offset: usize,
    bias: Bias,
    alive: bool,
}

#[derive(Clone, Default)]
pub struct EagerVec {
    slots: Vec<Slot>,
    free: Vec<u32>,
    live: usize,
}

impl AnchorStore for EagerVec {
    const NAME: &'static str = "EagerVec";

    fn new() -> Self {
        Self::default()
    }
    fn create(&mut self, offset: usize, bias: Bias, _log: &EditLog) -> AnchorId {
        let slot = Slot { offset, bias, alive: true };
        self.live += 1;
        if let Some(i) = self.free.pop() {
            self.slots[i as usize] = slot;
            AnchorId(i)
        } else {
            self.slots.push(slot);
            AnchorId(self.slots.len() as u32 - 1)
        }
    }
    fn remove(&mut self, id: AnchorId) {
        let s = &mut self.slots[id.0 as usize];
        assert!(s.alive, "削除済みの Anchor {id:?}");
        s.alive = false;
        self.free.push(id.0);
        self.live -= 1;
    }
    fn apply_edit(&mut self, edit: &Edit, _log: &EditLog) {
        // 削除済みのスロットも一緒に変換する（分岐をなくすため。値は使わない）。
        for s in &mut self.slots {
            s.offset = edit.transform(s.offset, s.bias);
        }
    }
    fn resolve(&mut self, id: AnchorId, _log: &EditLog) -> usize {
        self.slots[id.0 as usize].offset
    }
    fn in_range(&mut self, range: Range<usize>, _log: &EditLog, out: &mut Vec<(AnchorId, usize)>) {
        for (i, s) in self.slots.iter().enumerate() {
            if s.alive && range.contains(&s.offset) {
                out.push((AnchorId(i as u32), s.offset));
            }
        }
    }
    fn len(&self) -> usize {
        self.live
    }
    fn heap_bytes(&self) -> usize {
        self.slots.capacity() * size_of::<Slot>() + self.free.capacity() * 4
    }
}

// ---------------------------------------------------------------------------
// SortedVec: (位置, 寄り方) の順に並べた配列 ＋ ハンドル → 添字の対応表。
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug)]
struct Entry {
    offset: usize,
    bias: Bias,
    id: u32,
}

const DEAD: u32 = u32::MAX;

#[derive(Clone, Default)]
pub struct SortedVec {
    entries: Vec<Entry>,
    /// ハンドル → entries の添字（削除済みは DEAD）
    index_of: Vec<u32>,
    free: Vec<u32>,
    scratch: Vec<Entry>,
}

impl SortedVec {
    fn alloc_id(&mut self) -> u32 {
        if let Some(id) = self.free.pop() {
            id
        } else {
            self.index_of.push(DEAD);
            self.index_of.len() as u32 - 1
        }
    }
    fn reindex(&mut self, from: usize, to: usize) {
        for i in from..to {
            self.index_of[self.entries[i].id as usize] = i as u32;
        }
    }
    /// 並び順と対応表が正しいか確かめる。
    fn check_invariants(&self) {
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
    }
}

impl AnchorStore for SortedVec {
    const NAME: &'static str = "SortedVec";

    fn new() -> Self {
        Self::default()
    }
    fn create(&mut self, offset: usize, bias: Bias, _log: &EditLog) -> AnchorId {
        let id = self.alloc_id();
        let idx = self.entries.partition_point(|e| (e.offset, e.bias) <= (offset, bias));
        self.entries.insert(idx, Entry { offset, bias, id });
        let n = self.entries.len();
        self.reindex(idx, n);
        AnchorId(id)
    }
    fn create_batch(&mut self, items: &[(usize, Bias)], _log: &EditLog) -> Vec<AnchorId> {
        let mut ids = Vec::with_capacity(items.len());
        for &(offset, bias) in items {
            let id = self.alloc_id();
            self.entries.push(Entry { offset, bias, id });
            ids.push(AnchorId(id));
        }
        self.entries.sort_by_key(|e| (e.offset, e.bias));
        let n = self.entries.len();
        self.reindex(0, n);
        ids
    }
    fn remove(&mut self, id: AnchorId) {
        let idx = self.index_of[id.0 as usize];
        assert_ne!(idx, DEAD, "削除済みの Anchor {id:?}");
        self.entries.remove(idx as usize);
        self.index_of[id.0 as usize] = DEAD;
        self.free.push(id.0);
        let n = self.entries.len();
        self.reindex(idx as usize, n);
    }
    fn apply_edit(&mut self, edit: &Edit, _log: &EditLog) {
        // 編集位置より前の Anchor は変わらないので触らない。
        let lo = self.entries.partition_point(|e| e.offset < edit.start);
        let hi = self.entries.partition_point(|e| e.offset <= edit.old_end());

        // [lo, hi): 編集範囲の中（両端を含む）。Left は start、Right は start + new_len に寄せる。
        // 元の並びで Right の後ろに Left が来ていると順序が逆転するので、Left を前に集め直す（安定な分割）。
        if lo < hi {
            let seg = &self.entries[lo..hi];
            let needs_reorder = seg
                .windows(2)
                .any(|w| w[0].bias == Bias::Right && w[1].bias == Bias::Left);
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
                self.reindex(lo, hi);
            }
        }

        // [hi, ..): 編集範囲より後ろ。全員が同じだけずれる（順序は変わらない）。
        if edit.old_len != edit.new_len {
            for e in &mut self.entries[hi..] {
                e.offset = e.offset - edit.old_len + edit.new_len;
            }
        }
    }
    fn resolve(&mut self, id: AnchorId, _log: &EditLog) -> usize {
        self.entries[self.index_of[id.0 as usize] as usize].offset
    }
    fn in_range(&mut self, range: Range<usize>, _log: &EditLog, out: &mut Vec<(AnchorId, usize)>) {
        let lo = self.entries.partition_point(|e| e.offset < range.start);
        for e in &self.entries[lo..] {
            if e.offset >= range.end {
                break;
            }
            out.push((AnchorId(e.id), e.offset));
        }
    }
    fn len(&self) -> usize {
        self.entries.len()
    }
    fn heap_bytes(&self) -> usize {
        (self.entries.capacity() + self.scratch.capacity()) * size_of::<Entry>()
            + (self.index_of.capacity() + self.free.capacity()) * 4
    }
    fn debug_check(&self) {
        self.check_invariants();
    }
}

// ---------------------------------------------------------------------------
// LazyLog: 編集のときは何もしない。位置が必要になったときに、編集ログを再生して解決する。
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct LazySlot {
    offset: usize,
    bias: Bias,
    /// `offset` がどの版の位置か
    version: u64,
    alive: bool,
}

#[derive(Clone, Default)]
pub struct LazyLog {
    slots: Vec<LazySlot>,
    free: Vec<u32>,
    live: usize,
}

impl LazyLog {
    fn resolve_slot(s: &mut LazySlot, log: &EditLog) -> usize {
        if s.version < log.version() {
            s.offset = log.transform(s.offset, s.bias, s.version);
            s.version = log.version();
        }
        s.offset
    }
}

impl AnchorStore for LazyLog {
    const NAME: &'static str = "LazyLog";

    fn new() -> Self {
        Self::default()
    }
    fn create(&mut self, offset: usize, bias: Bias, log: &EditLog) -> AnchorId {
        let slot = LazySlot { offset, bias, version: log.version(), alive: true };
        self.live += 1;
        if let Some(i) = self.free.pop() {
            self.slots[i as usize] = slot;
            AnchorId(i)
        } else {
            self.slots.push(slot);
            AnchorId(self.slots.len() as u32 - 1)
        }
    }
    fn remove(&mut self, id: AnchorId) {
        let s = &mut self.slots[id.0 as usize];
        assert!(s.alive, "削除済みの Anchor {id:?}");
        s.alive = false;
        self.free.push(id.0);
        self.live -= 1;
    }
    fn apply_edit(&mut self, _edit: &Edit, _log: &EditLog) {}
    fn resolve(&mut self, id: AnchorId, log: &EditLog) -> usize {
        Self::resolve_slot(&mut self.slots[id.0 as usize], log)
    }
    fn in_range(&mut self, range: Range<usize>, log: &EditLog, out: &mut Vec<(AnchorId, usize)>) {
        for (i, s) in self.slots.iter_mut().enumerate() {
            if s.alive && range.contains(&Self::resolve_slot(s, log)) {
                out.push((AnchorId(i as u32), s.offset));
            }
        }
    }
    fn sync_all(&mut self, log: &EditLog) {
        for s in self.slots.iter_mut().filter(|s| s.alive) {
            Self::resolve_slot(s, log);
        }
    }
    fn len(&self) -> usize {
        self.live
    }
    fn heap_bytes(&self) -> usize {
        self.slots.capacity() * size_of::<LazySlot>() + self.free.capacity() * 4
    }
}
