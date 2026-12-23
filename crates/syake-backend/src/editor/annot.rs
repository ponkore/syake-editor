//! 行の下に挟む注記（拡張の `put-annotation!`。docs/concept-r4.md §5-12。emacs のオーバーレイの after-string に
//! 当たる）。コメントの訳を、そのコメントの下に出すのに使う。
//!
//! - 見せるだけで、バッファの中身は変えない。ポイントは入らない（C-n / C-p は飛び越す）
//! - 範囲は Anchor で持ち、編集に追従する。範囲の終わりのある行の下に出す。範囲の中身がすべて消えたら出さない
//! - 幅で折り返す。2 行目からも同じだけ字下げする
//! - CSV の列をそろえて見せている間は出さない

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ops::Range;
use std::rc::Rc;

use syake_buffer::{AnchorId, AnchorSetId, Bias, Buffer, Version};
use syake_protocol::msg::Attr;

/// 色（構文の色の番号、スタイルの番号、直に決めた色）
pub(super) type Look = (u8, u8, Option<Attr>);

struct Item {
    start: AnchorId,
    end: AnchorId,
    note: Rc<Note>,
}

/// 1 つの注記
pub(super) struct Note {
    pub text: String,
    /// 字下げ（桁）
    pub indent: usize,
    pub look: Look,
}

/// 行 → その行の下に出す注記
pub(super) type ByLine = BTreeMap<usize, Vec<Rc<Note>>>;

/// バッファの注記
pub(super) struct Notes {
    set: AnchorSetId,
    items: Vec<Item>,
    /// 描画に使う表（版が変わるか、足したり消したりするまで使い回す）
    cache: RefCell<Option<(Version, Rc<ByLine>)>>,
}

impl Notes {
    pub fn new(buf: &mut Buffer) -> Self {
        Self { set: buf.add_anchor_set(), items: Vec::new(), cache: RefCell::new(None) }
    }

    pub fn add(&mut self, buf: &mut Buffer, range: Range<usize>, note: Note) {
        let ids = buf.create_anchors(self.set, &[(range.start, Bias::Right), (range.end, Bias::Left)]);
        self.items.push(Item { start: ids[0], end: ids[1], note: Rc::new(note) });
        self.cache.take();
    }

    fn range(&self, buf: &Buffer, it: &Item) -> Range<usize> {
        let s = buf.anchor(self.set, it.start);
        s..buf.anchor(self.set, it.end).max(s)
    }

    /// `range` に重なる注記を消す。消した数（中身が消えて、もう見えないものは数えない）
    pub fn remove(&mut self, buf: &mut Buffer, range: Range<usize>) -> usize {
        let mut n = 0;
        let mut keep = Vec::new();
        for it in std::mem::take(&mut self.items) {
            let r = self.range(buf, &it);
            if r.start <= range.end && r.end >= range.start {
                n += usize::from(!r.is_empty());
                buf.remove_anchor(self.set, it.start);
                buf.remove_anchor(self.set, it.end);
            } else {
                keep.push(it);
            }
        }
        self.items = keep;
        self.cache.take();
        n
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// 使わなくなった Anchor の組を外す
    pub fn release(self, buf: &mut Buffer) {
        buf.remove_anchor_set(self.set);
    }

    pub fn by_line(&self, buf: &Buffer) -> Rc<ByLine> {
        if let Some((v, m)) = self.cache.borrow().as_ref()
            && *v == buf.version()
        {
            return m.clone();
        }
        let mut m = ByLine::new();
        for it in &self.items {
            let r = self.range(buf, it);
            if !r.is_empty() {
                m.entry(buf.line_of(r.end)).or_default().push(it.note.clone());
            }
        }
        let m = Rc::new(m);
        *self.cache.borrow_mut() = Some((buf.version(), m.clone()));
        m
    }
}
