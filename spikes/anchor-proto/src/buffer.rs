//! crop の Rope ＋ 編集ログ ＋ Anchor をまとめたバッファ（エディタのバッファ層の最小模型）。

use std::ops::Range;

use crop::Rope;

use crate::edit::{Edit, EditLog, Version};
use crate::store::AnchorStore;

/// バックグラウンド処理に渡すスナップショット。テキストと、それがどの版かを持つ。
#[derive(Clone)]
pub struct Snapshot {
    pub rope: Rope,
    pub version: Version,
}

#[derive(Clone)]
pub struct Buffer<S: AnchorStore> {
    pub rope: Rope,
    pub log: EditLog,
    pub anchors: S,
    /// 編集ログがこの件数を超えたら、古い編集を捨てる（None なら捨てない）
    pub compact_limit: Option<usize>,
    /// 使用中のスナップショットの版。これより古い編集は捨てられない。
    pins: Vec<Version>,
}

impl<S: AnchorStore> Buffer<S> {
    pub fn new(text: &str) -> Self {
        Self {
            rope: Rope::from(text),
            log: EditLog::new(),
            anchors: S::new(),
            compact_limit: Some(4096),
            pins: Vec::new(),
        }
    }

    /// `range` を `text` で置き換える。挿入は空の範囲、削除は空の文字列。
    pub fn edit(&mut self, range: Range<usize>, text: &str) {
        if range.is_empty() && text.is_empty() {
            return;
        }
        let e = Edit { start: range.start, old_len: range.len(), new_len: text.len() };
        self.rope.replace(range, text);
        self.log.push(e);
        self.anchors.apply_edit(&e, &self.log);
        if let Some(limit) = self.compact_limit
            && self.log.len() > limit
        {
            self.compact();
        }
    }

    /// スナップショットを取る。`release` するまで、その版からの変換に必要な編集ログは捨てない。
    pub fn snapshot(&mut self) -> Snapshot {
        let version = self.log.version();
        self.pins.push(version);
        Snapshot { rope: self.rope.clone(), version }
    }

    pub fn release(&mut self, snap: &Snapshot) {
        let i = self.pins.iter().position(|&v| v == snap.version).expect("未登録のスナップショット");
        self.pins.swap_remove(i);
    }

    /// 使用中のスナップショットが参照しない編集ログを捨てる。
    pub fn compact(&mut self) {
        let keep_from = self.pins.iter().copied().min().unwrap_or(self.log.version());
        // LazyLog の Anchor は編集ログに依存しているので、捨てる前に現在の版にそろえる。
        self.anchors.sync_all(&self.log);
        self.log.compact(keep_from);
    }
}
