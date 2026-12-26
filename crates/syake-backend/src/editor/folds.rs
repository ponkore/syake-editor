//! 行の折りたたみ（拡張の `fold-lines!`。docs/concept-r4.md §5-25。emacs の outline の、見えないオーバーレイに当たる）。
//!
//! - 見出しの行の下の行を隠し、見出しの行の終わりに `…` を出す。バッファの中身は変えない。どの行を畳むかは、拡張
//!   （同梱の `syake/org`）が決める
//! - 範囲は Anchor で持ち、編集に追従する。入れ子にもできる。バッファのもので、どのウィンドウでも同じ
//! - 隠した行は、表示、C-n / C-p、スクロールで飛び越す。横に動いて入ったら、向こう側か見出しの終わりへ出す。検索や
//!   行の番号などで中へ入ったら、その所を開く

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

use syake_buffer::{AnchorId, AnchorSetId, Bias, Buffer, Version};

use super::Editor;
use super::keymap::Cmd;

/// バッファの折りたたみ
pub(super) struct Folds {
    set: AnchorSetId,
    /// 見出しの行の終わりと、隠す最後の行の終わり
    items: Vec<(AnchorId, AnchorId)>,
    cache: RefCell<Option<(Version, Rc<Hidden>)>>,
}

/// 隠している行（前から順の、重ならない範囲。どの範囲の前の行も、見出しとして見えている）
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Hidden(Vec<Range<usize>>);

impl Hidden {
    fn new(mut rs: Vec<Range<usize>>) -> Self {
        rs.sort_by_key(|r| (r.start, r.end));
        let mut out: Vec<Range<usize>> = Vec::new();
        for r in rs {
            match out.last_mut() {
                Some(l) if r.start <= l.end => l.end = l.end.max(r.end),
                _ => out.push(r),
            }
        }
        Self(out)
    }

    /// `line` を隠している範囲
    fn range(&self, line: usize) -> Option<&Range<usize>> {
        let i = self.0.partition_point(|r| r.end <= line);
        self.0.get(i).filter(|r| r.contains(&line))
    }

    pub fn contains(&self, line: usize) -> bool {
        self.range(line).is_some()
    }

    /// `line` から後ろの、見えている行
    pub fn down(&self, line: usize) -> usize {
        self.range(line).map_or(line, |r| r.end)
    }

    /// `line` から前の、見えている行
    pub fn up(&self, line: usize) -> usize {
        self.range(line).map_or(line, |r| r.start.saturating_sub(1))
    }

    /// 下を畳んでいる見出しの行か
    pub fn is_header(&self, line: usize) -> bool {
        self.contains(line + 1) && !self.contains(line)
    }
}

impl Folds {
    fn new(buf: &mut Buffer) -> Self {
        Self { set: buf.add_anchor_set(), items: Vec::new(), cache: RefCell::new(None) }
    }

    /// 見出しの行と、隠す最後の行
    fn lines(&self, buf: &Buffer, it: &(AnchorId, AnchorId)) -> (usize, usize) {
        (buf.line_of(buf.anchor(self.set, it.0)), buf.line_of(buf.anchor(self.set, it.1)))
    }

    /// 見出しが条件に合うものを開く
    fn remove(&mut self, buf: &mut Buffer, mut open: impl FnMut(usize, usize) -> bool) {
        let mut keep = Vec::new();
        for it in std::mem::take(&mut self.items) {
            let (h, last) = self.lines(buf, &it);
            // 中身が無くなったものも捨てる
            if h >= last || open(h, last) {
                buf.remove_anchor(self.set, it.0);
                buf.remove_anchor(self.set, it.1);
            } else {
                keep.push(it);
            }
        }
        self.items = keep;
        self.cache.take();
    }

    fn hidden(&self, buf: &Buffer) -> Rc<Hidden> {
        if let Some((v, h)) = self.cache.borrow().as_ref()
            && *v == buf.version()
        {
            return h.clone();
        }
        let rs = self.items.iter().map(|it| self.lines(buf, it)).filter(|(h, l)| h < l).map(|(h, l)| h + 1..l + 1);
        let h = Rc::new(Hidden::new(rs.collect()));
        *self.cache.borrow_mut() = Some((buf.version(), h.clone()));
        h
    }
}

impl Editor {
    /// バッファの、隠している行（畳んでいなければ None）
    pub(super) fn hidden(&self, b: u32) -> Option<Rc<Hidden>> {
        let e = self.bufs.get(&b)?;
        e.folds.as_ref().map(|f| f.hidden(&e.buf))
    }

    /// 見出しの行 `header` の下から `last` までを隠す（行は 0 から）。中にあったポイントは、見出しの行へ移す
    pub(super) fn fold_lines(&mut self, b: u32, header: usize, last: usize) {
        let e = self.bufs.get_mut(&b).expect("ある");
        let last = last.min(e.buf.line_count() - 1);
        // 終わりの改行の後ろの、空の行は隠さない（バッファの末尾へ行けるように）
        let last = if last > header && e.buf.line_start(last) == e.buf.len_bytes() { last - 1 } else { last };
        if last <= header {
            return;
        }
        let mut f = e.folds.take().unwrap_or_else(|| Folds::new(&mut e.buf));
        f.remove(&mut e.buf, |h, l| (h, l) == (header, last));
        let (s, t) = (e.buf.line_end(header), e.buf.line_end(last));
        let ids = e.buf.create_anchors(f.set, &[(s, Bias::Right), (t, Bias::Left)]);
        f.items.push((ids[0], ids[1]));
        e.folds = Some(f);
        let hidden = self.hidden(b).expect("畳んだ");
        let ids: Vec<u32> = self.views.keys().copied().collect();
        for id in ids {
            self.for_each_window(id, |ed, v| {
                if ed.views[&v].buf != b {
                    return;
                }
                let buf = &ed.bufs[&b].buf;
                let line = buf.line_of(ed.point(v));
                if hidden.contains(line) {
                    let to = buf.line_start(hidden.up(line));
                    ed.set_point(v, to);
                }
            });
        }
    }

    /// 見出しの行が `lines` にある折りたたみを開く
    pub(super) fn unfold_lines(&mut self, b: u32, lines: Range<usize>) {
        self.open_folds(b, |h, _| lines.contains(&h));
    }

    /// 行 `line` を隠しているものを、すべて開く
    pub(super) fn reveal_line(&mut self, b: u32, line: usize) {
        self.open_folds(b, |h, last| h < line && line <= last);
    }

    fn open_folds(&mut self, b: u32, open: impl FnMut(usize, usize) -> bool) {
        let Some(e) = self.bufs.get_mut(&b) else { return };
        let Some(mut f) = e.folds.take() else { return };
        f.remove(&mut e.buf, open);
        if f.items.is_empty() {
            e.buf.remove_anchor_set(f.set);
        } else {
            e.folds = Some(f);
        }
    }

    /// 横に動くコマンドで隠した行に入ったら、向こう側（戻るコマンドなら見出しの行の終わり）へ出す
    pub(super) fn leave_fold(&mut self, id: u32, cmd: Cmd) {
        let Some(v) = self.views.get(&id) else { return };
        let Some(h) = self.hidden(v.buf) else { return };
        let buf = &self.bufs[&v.buf].buf;
        let p = self.point(id);
        let line = buf.line_of(p);
        if !h.contains(line) {
            return;
        }
        let to = match cmd {
            Cmd::ForwardChar | Cmd::ForwardWord | Cmd::ForwardSexp | Cmd::ForwardParagraph
                if h.down(line) < buf.line_count() =>
            {
                buf.line_start(h.down(line))
            }
            Cmd::ForwardChar
            | Cmd::ForwardWord
            | Cmd::ForwardSexp
            | Cmd::ForwardParagraph
            | Cmd::BackwardChar
            | Cmd::BackwardWord
            | Cmd::BackwardSexp
            | Cmd::BackwardParagraph => buf.line_end(h.up(line)),
            _ => return,
        };
        self.set_point(id, to);
    }

    /// 描く前に: ポイントが隠した行にあれば、そこを開く
    pub(super) fn reveal_point(&mut self, id: u32) {
        let b = self.views[&id].buf;
        let line = self.bufs[&b].buf.line_of(self.point(id));
        if self.hidden(b).is_some_and(|h| h.contains(line)) {
            self.reveal_line(b, line);
        }
    }

    /// 表示の先頭から `rows` 行を見せたときの、最後の行の次（隠した行を数えずに。印や色を用意する範囲）
    pub(super) fn shown_end(&self, id: u32, rows: usize) -> usize {
        let v = &self.views[&id];
        let count = self.bufs[&v.buf].buf.line_count();
        let mut line = v.top.line;
        match self.hidden(v.buf) {
            None => line += rows,
            Some(h) => {
                for _ in 0..rows {
                    if line >= count {
                        break;
                    }
                    line = h.down(line + 1);
                }
            }
        }
        line.min(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 隠した行を飛び越す() {
        let h = Hidden::new(vec![5..8, 2..4, 6..10, 12..13]);
        assert_eq!(h.0, [2..4, 5..10, 12..13], "重なるものはまとめる");
        assert_eq!((h.down(1), h.down(2), h.down(3), h.down(7), h.down(11)), (1, 4, 4, 10, 11));
        assert_eq!((h.up(3), h.up(4), h.up(9), h.up(12)), (1, 4, 4, 11));
        let headers: Vec<usize> = (0..14).filter(|l| h.is_header(*l)).collect();
        assert_eq!(headers, [1, 4, 11]);
    }
}
