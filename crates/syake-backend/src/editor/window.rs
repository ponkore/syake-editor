//! ウィンドウの分割（C-x 2 / 3 / o / 0 / 1。emacs と同じキー。docs/concept-r4.md §5-1）。
//!
//! - クライアント（ビュー）ごとに、分割の木（[`Layout`]）を持つ。分割は選んでいるウィンドウを半分にする
//! - 選んでいるウィンドウの状態（表示しているバッファ、ポイント、表示の先頭など）は、これまでどおり [`View`] の
//!   フィールドに置く。ほかのウィンドウの状態は [`WinState`] にしまっておき、選ぶときと描くときに入れ替える。
//!   こうすると、コマンドは選んでいるウィンドウだけを見ればよい
//! - ポイントはウィンドウごと（同じバッファを 2 つのウィンドウで見ても、別々に動く。emacs と同じ）
//! - 左右に分けたときは、左のウィンドウの右端の 1 桁を区切りの線にする。モードラインはウィンドウごと
//!   （選んでいないウィンドウのモードラインは暗くする）

use std::collections::{BTreeMap, HashMap};

use syake_buffer::{AnchorId, Bias, Buffer};

use super::render::Top;
use super::{Editor, View};

/// 分割できる、いちばん小さいウィンドウ（本文の行と、桁）
const MIN_ROWS: usize = 1;
const MIN_COLS: usize = 10;

/// 画面の中の四角（`h` はモードラインを含む）
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Rect {
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
}

/// 分割の木
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Layout {
    Leaf(usize),
    /// `side` なら左右に、でなければ上下に分ける（半分ずつ）
    Split {
        side: bool,
        a: Box<Layout>,
        b: Box<Layout>,
    },
}

impl Layout {
    /// ウィンドウと、その四角（左上から順に）
    pub fn rects(&self, r: Rect) -> Vec<(usize, Rect)> {
        let mut out = Vec::new();
        self.collect(r, &mut out);
        out
    }

    fn collect(&self, r: Rect, out: &mut Vec<(usize, Rect)>) {
        match self {
            Layout::Leaf(w) => out.push((*w, r)),
            Layout::Split { side: true, a, b } => {
                // 左の幅（区切りの線の 1 桁は含めない）。右に余りを渡す
                let lw = r.w.saturating_sub(1) / 2;
                a.collect(Rect { w: lw, ..r }, out);
                b.collect(Rect { x: r.x + lw + 1, w: r.w.saturating_sub(lw + 1), ..r }, out);
            }
            Layout::Split { side: false, a, b } => {
                // 上に余りを渡す（emacs と同じ）
                let th = r.h.div_ceil(2);
                a.collect(Rect { h: th, ..r }, out);
                b.collect(Rect { y: r.y + th, h: r.h - th, ..r }, out);
            }
        }
    }

    /// ウィンドウ `w` の四角
    pub fn rect_of(&self, w: usize, r: Rect) -> Option<Rect> {
        self.rects(r).into_iter().find(|(x, _)| *x == w).map(|(_, r)| r)
    }

    /// ウィンドウの番号（左上から順に）
    pub fn leaves(&self) -> Vec<usize> {
        match self {
            Layout::Leaf(w) => vec![*w],
            Layout::Split { a, b, .. } => [a.leaves(), b.leaves()].concat(),
        }
    }

    /// ウィンドウ `w` を分けて、`new` を後ろ（下か右）に置く
    fn split(&mut self, w: usize, new: usize, side: bool) {
        match self {
            Layout::Leaf(x) if *x == w => {
                *self = Layout::Split { side, a: Box::new(Layout::Leaf(w)), b: Box::new(Layout::Leaf(new)) };
            }
            Layout::Leaf(_) => {}
            Layout::Split { a, b, .. } => {
                a.split(w, new, side);
                b.split(w, new, side);
            }
        }
    }

    /// ウィンドウ `w` を消す（兄弟が場所を引き継ぐ）。兄弟のうち最初のウィンドウを返す
    fn remove(&mut self, w: usize) -> Option<usize> {
        let Layout::Split { a, b, .. } = self else { return None };
        let rest = match (&**a, &**b) {
            (Layout::Leaf(x), _) if *x == w => Some((**b).clone()),
            (_, Layout::Leaf(x)) if *x == w => Some((**a).clone()),
            _ => None,
        };
        if let Some(rest) = rest {
            *self = rest;
            return self.leaves().first().copied();
        }
        a.remove(w).or_else(|| b.remove(w))
    }
}

/// 選んでいないウィンドウの状態（選ぶと [`View`] のフィールドに入れる）
pub(super) struct WinState {
    buf: u32,
    points: HashMap<u32, AnchorId>,
    goal: Option<usize>,
    top: Top,
    prev_buf: Option<u32>,
    recenter_cycle: u8,
}

/// ビューの、ウィンドウの分割
pub(super) struct Windows {
    pub layout: Layout,
    /// 選んでいるウィンドウ
    pub sel: usize,
    /// 選んでいないウィンドウの状態
    pub others: BTreeMap<usize, WinState>,
    next: usize,
    /// いま描いているウィンドウの四角（描いている間だけ。無ければ選んでいるウィンドウ）
    pub drawing: Option<Rect>,
}

impl Default for Windows {
    fn default() -> Self {
        Self { layout: Layout::Leaf(0), sel: 0, others: BTreeMap::new(), next: 1, drawing: None }
    }
}

impl View {
    /// ウィンドウに使える画面の四角（エコー領域とミニバッファの候補の行を除く）
    pub(super) fn win_area(&self) -> Rect {
        let h = (self.term.rows as usize).saturating_sub(1 + self.mini_rows()).max(2);
        Rect { x: 0, y: 0, w: (self.term.cols as usize).max(1), h }
    }

    /// 選んでいる（描いている）ウィンドウの四角
    pub(super) fn win_rect(&self) -> Rect {
        self.wins.drawing.unwrap_or_else(|| {
            let area = self.win_area();
            self.wins.layout.rect_of(self.wins.sel, area).unwrap_or(area)
        })
    }

    /// このビューのどれかのウィンドウが、バッファ `b` を表示している
    pub(super) fn shows(&self, b: u32) -> bool {
        self.buf == b || self.wins.others.values().any(|w| w.buf == b)
    }

    /// 選んでいるウィンドウの状態と、`st` を入れ替える
    fn swap_state(&mut self, st: &mut WinState) {
        std::mem::swap(&mut self.buf, &mut st.buf);
        std::mem::swap(&mut self.points, &mut st.points);
        std::mem::swap(&mut self.goal, &mut st.goal);
        std::mem::swap(&mut self.top, &mut st.top);
        std::mem::swap(&mut self.prev_buf, &mut st.prev_buf);
        std::mem::swap(&mut self.recenter_cycle, &mut st.recenter_cycle);
    }

    /// ウィンドウ `w` の状態を、選んでいるウィンドウの場所に入れる（描くとき。もう一度呼ぶと戻る）
    pub(super) fn swap_with(&mut self, w: usize) {
        let mut st = self.wins.others.remove(&w).expect("選んでいないウィンドウ");
        self.swap_state(&mut st);
        self.wins.others.insert(w, st);
    }

    /// 表示していたバッファ `b` の中身を入れ替えたので、表示の先頭を戻す（どのウィンドウでも）
    pub(super) fn reset_top_for(&mut self, b: u32) {
        if self.buf == b {
            self.top = Top::default();
        }
        for w in self.wins.others.values_mut().filter(|w| w.buf == b) {
            w.top = Top::default();
        }
    }
}

impl Editor {
    /// C-x 2 / C-x 3: 選んでいるウィンドウを半分にする（`side` なら左右に）。新しいウィンドウは同じバッファを
    /// 同じ位置で表示する（選ぶのは元のウィンドウ。emacs と同じ）
    pub(super) fn split_window(&mut self, id: u32, side: bool) -> Result<(), String> {
        let r = self.views[&id].win_rect();
        let small = if side { r.w.saturating_sub(1) / 2 < MIN_COLS } else { r.h / 2 < MIN_ROWS + 1 };
        if small {
            return Err("ウィンドウが小さすぎて分けられない".into());
        }
        let p = self.point(id);
        let v = &self.views[&id];
        let b = v.buf;
        let e = self.bufs.get_mut(&b).expect("生きている");
        let a = e.buf.create_anchor(Buffer::MARKS, p, Bias::Left);
        let v = self.views.get_mut(&id).expect("ある");
        let st = WinState {
            buf: b,
            points: HashMap::from([(b, a)]),
            goal: v.goal,
            top: v.top,
            prev_buf: v.prev_buf,
            recenter_cycle: 0,
        };
        let new = v.wins.next;
        v.wins.next += 1;
        v.wins.layout.split(v.wins.sel, new, side);
        v.wins.others.insert(new, st);
        v.last = None;
        Ok(())
    }

    /// ウィンドウ `w` を選ぶ
    fn select_window(&mut self, id: u32, w: usize) {
        let v = self.views.get_mut(&id).expect("ある");
        if w == v.wins.sel {
            return;
        }
        let mut st = v.wins.others.remove(&w).expect("ある");
        v.swap_state(&mut st);
        let old = std::mem::replace(&mut v.wins.sel, w);
        v.wins.others.insert(old, st);
        // 補完の小窓と説明の小窓は、選んでいたウィンドウのもの
        v.popup = None;
        v.hover_popup = None;
        v.isearch = None;
        v.replace = None;
        self.typing = None;
        let b = self.views[&id].buf;
        self.tick += 1;
        self.bufs.get_mut(&b).expect("生きている").shown_at = self.tick;
    }

    /// C-x o: 次のウィンドウを選ぶ（`n` が負なら前へ）
    pub(super) fn other_window(&mut self, id: u32, n: i64) -> Result<(), String> {
        let v = &self.views[&id];
        let ws = v.wins.layout.leaves();
        if ws.len() == 1 {
            return Err("ほかのウィンドウが無い".into());
        }
        let i = ws.iter().position(|w| *w == v.wins.sel).expect("ある") as i64;
        let len = ws.len() as i64;
        let next = ws[(i + n).rem_euclid(len) as usize];
        self.select_window(id, next);
        Ok(())
    }

    /// C-x 0: 選んでいるウィンドウを消す（場所は兄弟のウィンドウが引き継ぎ、それを選ぶ）
    pub(super) fn delete_window(&mut self, id: u32) -> Result<(), String> {
        let v = &self.views[&id];
        if v.wins.others.is_empty() {
            return Err("ウィンドウが 1 つだけなので消せない".into());
        }
        let sel = v.wins.sel;
        let mut layout = v.wins.layout.clone();
        let next = layout.remove(sel).expect("分けてある");
        self.select_window(id, next);
        let v = self.views.get_mut(&id).expect("ある");
        v.wins.layout = layout;
        let st = v.wins.others.remove(&sel).expect("選び直した");
        v.last = None;
        self.drop_window_state(st);
        Ok(())
    }

    /// C-x 1: ほかのウィンドウをすべて消す
    pub(super) fn delete_other_windows(&mut self, id: u32) -> Result<(), String> {
        let v = self.views.get_mut(&id).expect("ある");
        if v.wins.others.is_empty() {
            return Err("ほかのウィンドウが無い".into());
        }
        v.wins.layout = Layout::Leaf(v.wins.sel);
        let others = std::mem::take(&mut v.wins.others);
        v.last = None;
        for st in others.into_values() {
            self.drop_window_state(st);
        }
        Ok(())
    }

    /// 消したウィンドウのポイントの Anchor を消す
    fn drop_window_state(&mut self, st: WinState) {
        for (b, a) in st.points {
            if let Some(e) = self.bufs.get_mut(&b) {
                e.buf.remove_anchor(Buffer::MARKS, a);
            }
        }
    }

    /// ビューのすべてのウィンドウで `f` を実行する（選んでいるウィンドウから）
    pub(super) fn for_each_window(&mut self, id: u32, mut f: impl FnMut(&mut Editor, u32)) {
        f(self, id);
        self.for_other_windows(id, f);
    }

    /// ビューの、選んでいないウィンドウそれぞれで `f` を実行する（そのウィンドウを選んでいる状態にして）
    pub(super) fn for_other_windows(&mut self, id: u32, mut f: impl FnMut(&mut Editor, u32)) {
        let ws: Vec<usize> = self.views[&id].wins.others.keys().copied().collect();
        for w in ws {
            self.views.get_mut(&id).expect("ある").swap_with(w);
            f(self, id);
            self.views.get_mut(&id).expect("ある").swap_with(w);
        }
    }

    /// バッファ `b` を、選んでいるウィンドウとは別のウィンドウに出す（emacs の display-buffer）。どれかのウィンドウが
    /// 出していれば、そのまま。ウィンドウが 1 つなら上下に分ける（小さくて分けられなければ、選んでいるウィンドウに出す）
    pub(super) fn show_in_other_window(&mut self, id: u32, b: u32) {
        if self.views[&id].shows(b) {
            return;
        }
        self.with_other_window(id, |ed, id| ed.switch_to(id, b));
    }

    /// 選んでいるウィンドウの次のウィンドウで `f` を実行する（選ぶウィンドウは変えない）。ウィンドウが 1 つなら上下に
    /// 分ける（小さくて分けられなければ、選んでいるウィンドウで）
    pub(super) fn with_other_window(&mut self, id: u32, f: impl FnOnce(&mut Editor, u32)) {
        if self.views[&id].wins.others.is_empty() && self.split_window(id, false).is_err() {
            f(self, id);
            return;
        }
        let v = &self.views[&id];
        let ws = v.wins.layout.leaves();
        let i = ws.iter().position(|w| *w == v.wins.sel).expect("ある");
        let w = ws[(i + 1) % ws.len()];
        self.views.get_mut(&id).expect("ある").swap_with(w);
        f(self, id);
        self.views.get_mut(&id).expect("ある").swap_with(w);
    }

    /// バッファ `b` を出しているウィンドウそれぞれで `f` を実行する
    pub(super) fn for_window_showing(&mut self, id: u32, b: u32, mut f: impl FnMut(&mut Editor, u32)) {
        self.for_each_window(id, |ed, id| {
            if ed.views[&id].buf == b {
                f(ed, id);
            }
        });
    }

    /// バッファ `b` を、ほかのクライアントか、このクライアントの選んでいないウィンドウが表示している
    pub(super) fn shown_elsewhere(&self, id: u32, b: u32) -> bool {
        self.views
            .iter()
            .any(|(vid, v)| if *vid == id { v.wins.others.values().any(|w| w.buf == b) } else { v.shows(b) })
    }

    /// ビューを閉じるとき: 選んでいないウィンドウのポイントの Anchor を消す
    pub(super) fn drop_other_windows(&mut self, v: &mut View) {
        for st in std::mem::take(&mut v.wins.others).into_values() {
            self.drop_window_state(st);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 分割の木から四角を求める() {
        let area = Rect { x: 0, y: 0, w: 81, h: 20 };
        let mut l = Layout::Leaf(0);
        l.split(0, 1, false);
        assert_eq!(l.rects(area), vec![(0, Rect { h: 10, ..area }), (1, Rect { y: 10, h: 10, ..area })]);
        // 下を左右に分ける。左の右端の 1 桁は区切りの線
        l.split(1, 2, true);
        assert_eq!(
            l.rects(area),
            vec![
                (0, Rect { h: 10, ..area }),
                (1, Rect { x: 0, y: 10, w: 40, h: 10 }),
                (2, Rect { x: 41, y: 10, w: 40, h: 10 }),
            ]
        );
        assert_eq!(l.leaves(), [0, 1, 2]);
        // 消すと、兄弟が場所を引き継ぐ
        let mut m = l.clone();
        assert_eq!(m.remove(1), Some(2));
        assert_eq!(m.rects(area), vec![(0, Rect { h: 10, ..area }), (2, Rect { y: 10, h: 10, ..area })]);
        assert_eq!(l.remove(0), Some(1));
        assert_eq!(l.leaves(), [1, 2]);
        // 奇数の高さは上に余りを渡す
        let mut l = Layout::Leaf(0);
        l.split(0, 1, false);
        let r = l.rects(Rect { h: 7, ..area });
        assert_eq!((r[0].1.h, r[1].1.h), (4, 3));
    }
}
