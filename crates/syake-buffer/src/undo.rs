//! undo の記録（docs/concept-r4.md §4-4-1）。
//!
//! - 編集ログ（Anchor の変換のためのもの）とは別に持つ。寿命が違うため
//! - undo と redo を分ける方式（§8 の A3）。undo すると、そのまとまりは redo の側に移る。
//!   新しく編集すると redo の側は消える
//! - まとめる単位（undo 1 回で戻す範囲）は、区切り（[`crate::Buffer::undo_boundary`]）から区切りまで。
//!   どこで区切るかはコマンドの側で決める（コマンド 1 回、連続した文字の入力は 20 文字までなど）
//! - undo の逆操作はふつうの編集として行う。Anchor は §4-4 の規則で動き、元の位置には戻らない。
//!   ポイントだけは、そのまとまりの編集の前にあった位置に戻す

/// 1 回の置き換え。`start` から `old` を `new` に置き換えた。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Change {
    pub start: usize,
    pub old: String,
    pub new: String,
}

impl Change {
    fn bytes(&self) -> usize {
        self.old.len() + self.new.len() + size_of::<Change>()
    }

    /// 直後の置き換え `next` を、このまとまりの 1 つにまとめられれば、まとめる（記録を小さくするため）。
    /// 続けて打った文字と、続けて打った Backspace をまとめる。
    fn merge(&mut self, next: &Change) -> bool {
        if self.old.is_empty() && next.old.is_empty() && next.start == self.start + self.new.len() {
            // 続けて入力した
            self.new.push_str(&next.new);
            true
        } else if self.new.is_empty() && next.new.is_empty() && next.start + next.old.len() == self.start {
            // 続けて後ろへ削除した（Backspace）
            self.old.insert_str(0, &next.old);
            self.start = next.start;
            true
        } else if self.new.is_empty() && next.new.is_empty() && next.start == self.start {
            // 続けて前へ削除した（C-d）
            self.old.push_str(&next.old);
            true
        } else {
            false
        }
    }
}

/// undo 1 回で戻すまとまり。
#[derive(Clone, Debug, Default)]
pub(crate) struct Group {
    /// 行った順
    pub changes: Vec<Change>,
    /// 最初の編集の前のポイント（undo の後にポイントを置く位置）
    pub point_before: Option<usize>,
    bytes: usize,
}

impl Group {
    fn push(&mut self, c: Change) {
        if let Some(last) = self.changes.last_mut()
            && last.merge(&c)
        {
            self.bytes += c.old.len() + c.new.len();
            return;
        }
        self.bytes += c.bytes();
        self.changes.push(c);
    }

    /// undo の後にポイントを置く位置
    pub fn undo_point(&self) -> usize {
        self.point_before.unwrap_or_else(|| self.changes.first().map_or(0, |c| c.start + c.old.len()))
    }

    /// redo の後にポイントを置く位置（最後の編集の後ろ）
    pub fn redo_point(&self) -> usize {
        self.changes.last().map_or(0, |c| c.start + c.new.len())
    }
}

/// undo の記録の既定の上限（バイト数）。超えたら古いまとまりから捨てる（最新のまとまりは捨てない）。
pub const DEFAULT_LIMIT: usize = 16 * 1024 * 1024;

#[derive(Clone, Debug)]
pub(crate) struct History {
    undo: Vec<Group>,
    redo: Vec<Group>,
    /// まだ区切っていないまとまり
    open: Group,
    /// 次のまとまりの「編集の前のポイント」
    pending_point: Option<usize>,
    /// undo の記録のバイト数（open を含む。redo は含まない）
    bytes: usize,
    pub limit: usize,
}

impl Default for History {
    fn default() -> Self {
        Self {
            undo: Vec::new(),
            redo: Vec::new(),
            open: Group::default(),
            pending_point: None,
            bytes: 0,
            limit: DEFAULT_LIMIT,
        }
    }
}

impl History {
    /// ふつうの編集を記録する。redo の側は消える。
    pub fn record(&mut self, c: Change) {
        if self.open.changes.is_empty() {
            self.open.point_before = self.pending_point.take();
        }
        self.redo.clear();
        let before = self.open.bytes;
        self.open.push(c);
        self.bytes += self.open.bytes - before;
    }

    pub fn set_point(&mut self, point: usize) {
        self.pending_point = Some(point);
    }

    /// 区切る。まだ編集が無ければ何もしない。
    pub fn boundary(&mut self) {
        if self.open.changes.is_empty() {
            return;
        }
        self.undo.push(std::mem::take(&mut self.open));
        self.trim();
    }

    fn trim(&mut self) {
        let mut drop = 0;
        while self.bytes > self.limit && drop + 1 < self.undo.len() {
            self.bytes -= self.undo[drop].bytes;
            drop += 1;
        }
        self.undo.drain(..drop);
    }

    /// undo するまとまりを取り出す（呼んだ側が逆操作を行い、[`History::push_redo`] に渡す）。
    pub fn pop_undo(&mut self) -> Option<Group> {
        self.boundary();
        let g = self.undo.pop()?;
        self.bytes -= g.bytes;
        Some(g)
    }

    pub fn push_redo(&mut self, g: Group) {
        self.redo.push(g);
    }

    /// redo するまとまりを取り出す（呼んだ側が編集をやり直し、[`History::push_undo`] に渡す）。
    pub fn pop_redo(&mut self) -> Option<Group> {
        self.boundary();
        self.redo.pop()
    }

    pub fn push_undo(&mut self, g: Group) {
        self.bytes += g.bytes;
        self.undo.push(g);
        self.trim();
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty() || !self.open.changes.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn clear(&mut self) {
        *self = Self { limit: self.limit, ..Self::default() };
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ch(start: usize, old: &str, new: &str) -> Change {
        Change { start, old: old.into(), new: new.into() }
    }

    #[test]
    fn 続けた入力と削除はまとめる() {
        let mut g = Group::default();
        g.push(ch(3, "", "a"));
        g.push(ch(4, "", "い"));
        assert_eq!(g.changes, vec![ch(3, "", "aい")]);
        g.push(ch(0, "", "x"));
        assert_eq!(g.changes.len(), 2, "離れた位置はまとめない");

        let mut g = Group::default();
        g.push(ch(5, "c", ""));
        g.push(ch(4, "b", ""));
        assert_eq!(g.changes, vec![ch(4, "bc", "")], "Backspace");
        g.push(ch(4, "d", ""));
        assert_eq!(g.changes, vec![ch(4, "bcd", "")], "C-d");
    }

    #[test]
    fn 上限を超えたら古いものから捨てる() {
        let mut h = History { limit: 1000, ..History::default() };
        for i in 0..100 {
            h.record(ch(i * 100, "", &"x".repeat(50)));
            h.boundary();
        }
        assert!(h.bytes() <= 1000, "{}", h.bytes());
        assert!(h.undo.len() > 1);
        // 最新のまとまりは、上限より大きくても捨てない
        h.record(ch(0, "", &"y".repeat(5000)));
        h.boundary();
        assert_eq!(h.undo.len(), 1);
        assert_eq!(h.pop_undo().unwrap().changes[0].new.len(), 5000);
        assert_eq!(h.bytes(), 0);
    }
}
