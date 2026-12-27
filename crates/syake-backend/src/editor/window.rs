//! ウィンドウの分割（C-x 2 / 3 / o / 0 / 1。emacs と同じキー。docs/concept-r4.md §5-1）。
//!
//! - クライアント（ビュー）ごとに、分割の木（[`Layout`]）を持つ。分割は選んでいるウィンドウを半分にする
//! - 選んでいるウィンドウの状態（表示しているバッファ、ポイント、表示の先頭など）は、これまでどおり [`View`] の
//!   フィールドに置く。ほかのウィンドウの状態は [`WinState`] にしまっておき、選ぶときと描くときに入れ替える。
//!   こうすると、コマンドは選んでいるウィンドウだけを見ればよい
//! - ポイントはウィンドウごと（同じバッファを 2 つのウィンドウで見ても、別々に動く。emacs と同じ）
//! - 左右に分けたときは、左のウィンドウの右端の 1 桁を区切りの線にする。モードラインはウィンドウごと
//!   （選んでいないウィンドウのモードラインは暗くする）
//! - 大きさを変える（C-x ^ / C-x } / C-x { / C-x +）: 分割は、半分からのずれ（行か桁）を持つ。選んでいるウィンドウを
//!   含む、同じ向きのいちばん近い分割のずれを変える。端末の大きさが変わっても、ずれはそのまま（収まらなければ縮める）。
//!   C-x + で、すべての分割を半分に戻す
//! - ほかのウィンドウで開く（C-x 4 f / C-x 4 b / C-x 4 C-o / C-x 4 0）: ウィンドウが 1 つなら分ける（幅が 160 桁以上なら
//!   左右に、でなければ上下に。emacs の split-width-threshold と同じ）

use std::collections::{BTreeMap, BTreeSet, HashMap};
use syake_i18n::tr;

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

/// 左右に分ける幅の下限（これより狭ければ上下に分ける。emacs の split-width-threshold）
const SPLIT_WIDTH: usize = 160;

/// 分割の木
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Layout {
    Leaf(usize),
    /// `side` なら左右に、でなければ上下に分ける。`delta` は、前（上か左）の大きさの、半分からのずれ
    Split {
        side: bool,
        delta: i32,
        a: Box<Layout>,
        b: Box<Layout>,
    },
}

/// 前（上か左）の大きさ。`total` を半分にし（余りは `half` の決め方で）、ずれを足して、両方が `min` 以上に収まるようにする
fn first_size(total: usize, half: usize, delta: i32, min: usize, sep: usize) -> usize {
    if total < 2 * min + sep {
        return half;
    }
    (half as i64 + delta as i64).clamp(min as i64, (total - sep - min) as i64) as usize
}

/// 分割の前（上か左）と後ろの四角
fn split_rects(r: Rect, side: bool, delta: i32) -> (Rect, Rect) {
    if side {
        // 左の幅（区切りの線の 1 桁は含めない）。右に余りを渡す
        let lw = first_size(r.w, r.w.saturating_sub(1) / 2, delta, MIN_COLS, 1);
        (Rect { w: lw, ..r }, Rect { x: r.x + lw + 1, w: r.w.saturating_sub(lw + 1), ..r })
    } else {
        // 上に余りを渡す（emacs と同じ）。どちらも本文の 1 行とモードラインを残す
        let th = first_size(r.h, r.h.div_ceil(2), delta, MIN_ROWS + 1, 0);
        (Rect { h: th, ..r }, Rect { y: r.y + th, h: r.h - th, ..r })
    }
}

impl Rect {
    pub fn contains(&self, x: usize, y: usize) -> bool {
        (self.x..self.x + self.w).contains(&x) && (self.y..self.y + self.h).contains(&y)
    }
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
            Layout::Split { side, delta, a, b } => {
                let (ra, rb) = split_rects(r, *side, *delta);
                a.collect(ra, out);
                b.collect(rb, out);
            }
        }
    }

    /// 画面の (x, y) が分割の境目（上下に分けたときの、上のウィンドウのモードラインの行。左右に分けたときの、
    /// 区切りの線の桁）なら、その分割への道（false は前、true は後ろの子へ進む）
    pub fn border_at(&self, r: Rect, x: usize, y: usize) -> Option<Vec<bool>> {
        let Layout::Split { side, delta, a, b } = self else { return None };
        if !r.contains(x, y) {
            return None;
        }
        let (ra, rb) = split_rects(r, *side, *delta);
        let on_border = if *side { x == ra.x + ra.w } else { y + 1 == ra.y + ra.h };
        if on_border {
            return Some(Vec::new());
        }
        let (child, rc, step) = if ra.contains(x, y) { (a, ra, false) } else { (b, rb, true) };
        let mut path = child.border_at(rc, x, y)?;
        path.insert(0, step);
        Some(path)
    }

    /// 道 `path` の分割の境目を、画面の (x, y) へ動かす（収まらない分は [`Layout::settle`] で縮める）
    fn drag_border(&mut self, r: Rect, path: &[bool], x: usize, y: usize) {
        let Layout::Split { side, delta, a, b } = self else { return };
        if let Some((first, rest)) = path.split_first() {
            let (ra, rb) = split_rects(r, *side, *delta);
            if *first {
                b.drag_border(rb, rest, x, y)
            } else {
                a.drag_border(ra, rest, x, y)
            }
            return;
        }
        // 上下なら上のウィンドウのモードラインを y に、左右なら区切りの線を x に
        let (half, want) = if *side {
            (r.w.saturating_sub(1) / 2, x as i64 - r.x as i64)
        } else {
            (r.h.div_ceil(2), y as i64 - r.y as i64 + 1)
        };
        *delta = (want - half as i64).clamp(-10_000, 10_000) as i32;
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
                *self = Layout::Split { side, delta: 0, a: Box::new(Layout::Leaf(w)), b: Box::new(Layout::Leaf(new)) };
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

    fn contains(&self, w: usize) -> bool {
        match self {
            Layout::Leaf(x) => *x == w,
            Layout::Split { a, b, .. } => a.contains(w) || b.contains(w),
        }
    }

    /// ウィンドウ `w` を含む、向きが `side` のいちばん近い分割のずれを変え、`w` を `n` だけ大きくする。
    /// そういう分割が無ければ false
    fn grow(&mut self, w: usize, side: bool, n: i32) -> bool {
        let Layout::Split { side: s, delta, a, b } = self else { return false };
        let in_a = a.contains(w);
        if !in_a && !b.contains(w) {
            return false;
        }
        // 内側の分割が先
        let inner = if in_a { a.grow(w, side, n) } else { b.grow(w, side, n) };
        if inner {
            return true;
        }
        if *s != side {
            return false;
        }
        *delta += if in_a { n } else { -n };
        true
    }

    /// ずれを、描いたときの大きさに合わせる（収まらずに縮めた分を捨てる。続けて押したときに効くように）
    fn settle(&mut self, r: Rect) {
        let Layout::Split { side, delta, a, b } = self else { return };
        let (total, half, min, sep) =
            if *side { (r.w, r.w.saturating_sub(1) / 2, MIN_COLS, 1) } else { (r.h, r.h.div_ceil(2), MIN_ROWS + 1, 0) };
        let first = first_size(total, half, *delta, min, sep);
        *delta = first as i32 - half as i32;
        let (ra, rb) = split_rects(r, *side, *delta);
        a.settle(ra);
        b.settle(rb);
    }

    /// ウィンドウ `w` をじかに分けている分割の向きを変え、半分に戻す。変えた向き（左右なら true）を返す
    /// （`w` が分けられていなければ None）
    pub(super) fn flip(&mut self, w: usize) -> Option<bool> {
        let Layout::Split { side, delta, a, b } = self else { return None };
        if matches!(**a, Layout::Leaf(x) if x == w) || matches!(**b, Layout::Leaf(x) if x == w) {
            *side = !*side;
            *delta = 0;
            return Some(*side);
        }
        a.flip(w).or_else(|| b.flip(w))
    }

    /// すべての分割を半分に戻す
    fn balance(&mut self) {
        if let Layout::Split { delta, a, b, .. } = self {
            *delta = 0;
            a.balance();
            b.balance();
        }
    }
}

/// ウィンドウの上に出している、固定の行
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Header {
    /// 拡張のヘッダーライン（`set-header-line!`）
    pub line: bool,
    /// CSV の 1 行目
    pub csv: bool,
}

/// これより低いウィンドウ（モードラインを含めた行数）には、固定の行を出さない
pub(super) const MIN_HEADER_ROWS: usize = 5;

/// 選んでいないウィンドウの状態（選ぶと [`View`] のフィールドに入れる）
pub(super) struct WinState {
    buf: u32,
    points: HashMap<u32, AnchorId>,
    goal: Option<usize>,
    top: Top,
    hscroll: usize,
    hscroll_held: Option<usize>,
    header: Header,
    prev_buf: Option<u32>,
    recenter_cycle: u8,
}

#[cfg(test)]
impl WinState {
    pub fn buf_id(&self) -> u32 {
        self.buf
    }
}

/// ビューの、ウィンドウの分割
pub(super) struct Windows {
    pub layout: Layout,
    /// 選んでいるウィンドウ
    pub sel: usize,
    /// 選んでいないウィンドウの状態
    pub others: BTreeMap<usize, WinState>,
    next: usize,
    /// ほかのウィンドウに出すために分けて作ったウィンドウ（q（quit-window）で消す。emacs の quit-restore）
    pub popped: BTreeSet<usize>,
    /// いま描いているウィンドウの四角（描いている間だけ。無ければ選んでいるウィンドウ）
    pub drawing: Option<Rect>,
}

impl Default for Windows {
    fn default() -> Self {
        Self {
            layout: Layout::Leaf(0),
            sel: 0,
            others: BTreeMap::new(),
            next: 1,
            popped: BTreeSet::new(),
            drawing: None,
        }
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
        std::mem::swap(&mut self.hscroll, &mut st.hscroll);
        std::mem::swap(&mut self.hscroll_held, &mut st.hscroll_held);
        std::mem::swap(&mut self.header, &mut st.header);
        std::mem::swap(&mut self.prev_buf, &mut st.prev_buf);
        std::mem::swap(&mut self.recenter_cycle, &mut st.recenter_cycle);
    }

    /// バッファ `b` を出している、選んでいないウィンドウ
    pub(super) fn other_window_showing(&self, b: u32) -> Option<usize> {
        self.wins.others.iter().find(|(_, w)| w.buf == b).map(|(w, _)| *w)
    }

    /// ウィンドウ `w` を選んだことにする（小窓などはそのまま。裏で別のウィンドウを触るとき）
    fn raw_select(&mut self, w: usize) {
        if w == self.wins.sel {
            return;
        }
        let mut st = self.wins.others.remove(&w).expect("ある");
        self.swap_state(&mut st);
        let old = std::mem::replace(&mut self.wins.sel, w);
        self.wins.others.insert(old, st);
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
            return Err(tr!("The window is too small to split"));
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
            hscroll: v.hscroll,
            hscroll_held: v.hscroll_held,
            header: v.header,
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

    /// 選んでいないウィンドウ `w` を上下に分け、下に `b` を出す（選ぶウィンドウは変えない。分けられなければ false）
    pub(super) fn split_other_window_for(&mut self, id: u32, w: usize, b: u32) -> bool {
        let v = self.views.get_mut(&id).expect("ある");
        let orig = v.wins.sel;
        v.raw_select(w);
        let ok = self.split_window(id, false).is_ok();
        if ok {
            self.mark_popped(id);
            let v = self.views.get_mut(&id).expect("ある");
            let new = v.wins.next - 1;
            v.raw_select(new);
            self.switch_to(id, b);
            self.set_point(id, 0);
        }
        self.views.get_mut(&id).expect("ある").raw_select(orig);
        ok
    }

    /// 選んでいないウィンドウ `w` を選んだことにして `f` を動かす（拡張のウィンドウの API。選ぶウィンドウは変えない）
    pub(super) fn in_window<R>(&mut self, id: u32, w: usize, f: impl FnOnce(&mut Editor, u32) -> R) -> R {
        let orig = self.views[&id].wins.sel;
        self.views.get_mut(&id).expect("ある").raw_select(w);
        let r = f(self, id);
        let v = self.views.get_mut(&id).expect("ある");
        if v.wins.layout.contains(orig) {
            v.raw_select(orig);
        }
        r
    }

    /// ウィンドウの番号（左上から）
    pub(super) fn window_ids(&self, id: u32) -> Vec<usize> {
        self.views[&id].wins.layout.leaves()
    }

    /// ウィンドウの大きさ（桁、行。モードラインを含む）
    pub(super) fn window_size(&self, id: u32, w: usize) -> Option<(usize, usize)> {
        let v = &self.views[&id];
        v.wins.layout.rect_of(w, v.win_area()).map(|r| (r.w, r.h))
    }

    /// 最後に分けて作ったウィンドウ
    pub(super) fn newest_window(&self, id: u32) -> usize {
        self.views[&id].wins.next - 1
    }

    /// ウィンドウ `w` を選ぶ
    pub(super) fn select_window(&mut self, id: u32, w: usize) {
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
            return Err(tr!("No other window"));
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
            return Err(tr!("Cannot delete the only window"));
        }
        let sel = v.wins.sel;
        let mut layout = v.wins.layout.clone();
        let next = layout.remove(sel).expect("分けてある");
        self.select_window(id, next);
        let v = self.views.get_mut(&id).expect("ある");
        v.wins.layout = layout;
        let st = v.wins.others.remove(&sel).expect("選び直した");
        v.wins.popped.remove(&sel);
        v.last = None;
        self.drop_window_state(st);
        Ok(())
    }

    /// バッファ `b` を出すために分けて作ったウィンドウを、どのビューのものも消す（選んでいるウィンドウは、できるだけ
    /// 変えない）
    pub(super) fn close_popped_windows(&mut self, b: u32) {
        let ids: Vec<u32> = self.views.keys().copied().collect();
        for id in ids {
            let v = self.views.get_mut(&id).expect("ある");
            let wins = &mut v.wins;
            let gone: Vec<usize> =
                wins.others.iter().filter(|(w, s)| s.buf == b && wins.popped.contains(w)).map(|(w, _)| *w).collect();
            for w in gone {
                let v = self.views.get_mut(&id).expect("ある");
                v.wins.layout.remove(w).expect("分けてある");
                v.wins.popped.remove(&w);
                v.last = None;
                let st = v.wins.others.remove(&w).expect("ある");
                self.drop_window_state(st);
            }
            if self.views[&id].buf == b {
                self.quit_popped_window(id);
            }
        }
    }

    /// C-x 1: ほかのウィンドウをすべて消す
    pub(super) fn delete_other_windows(&mut self, id: u32) -> Result<(), String> {
        let v = self.views.get_mut(&id).expect("ある");
        if v.wins.others.is_empty() {
            return Err(tr!("No other window"));
        }
        v.wins.layout = Layout::Leaf(v.wins.sel);
        v.wins.popped.clear();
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
        if self.views[&id].wins.others.is_empty() {
            if self.split_window(id, false).is_err() {
                f(self, id);
                return;
            }
            self.mark_popped(id);
        }
        let v = &self.views[&id];
        let ws = v.wins.layout.leaves();
        let i = ws.iter().position(|w| *w == v.wins.sel).expect("ある");
        let w = ws[(i + 1) % ws.len()];
        self.views.get_mut(&id).expect("ある").swap_with(w);
        f(self, id);
        self.views.get_mut(&id).expect("ある").swap_with(w);
    }

    /// いま分けて作ったウィンドウ（最後に作ったもの）を、ほかのウィンドウに出すためのものとして覚える
    pub(super) fn mark_popped(&mut self, id: u32) {
        let w = &mut self.views.get_mut(&id).expect("ある").wins;
        w.popped.insert(w.next - 1);
    }

    /// q（quit-window）で、選んでいるウィンドウを消すか（ほかのウィンドウに出すために作ったもので、ほかにもウィンドウがある）。
    /// 消したら true
    pub(super) fn quit_popped_window(&mut self, id: u32) -> bool {
        let w = &self.views[&id].wins;
        w.popped.contains(&w.sel) && !w.others.is_empty() && self.delete_window(id).is_ok()
    }

    /// C-x ^ / C-x }（`n` が負なら縮める）: 選んでいるウィンドウを `n` 行（`side` なら桁）大きくする
    pub(super) fn enlarge_window(&mut self, id: u32, n: i64, side: bool) -> Result<(), String> {
        let v = self.views.get_mut(&id).expect("ある");
        let area = v.win_area();
        let before = v.wins.layout.rects(area);
        let n = n.clamp(-10_000, 10_000) as i32;
        if !v.wins.layout.grow(v.wins.sel, side, n) {
            return Err(if side { tr!("No window side by side") } else { tr!("No window above or below") });
        }
        v.wins.layout.settle(area);
        v.last = None;
        if v.wins.layout.rects(area) == before {
            return Err(tr!("Cannot resize any further"));
        }
        Ok(())
    }

    /// マウスで、道 `path` の分割の境目を画面の (x, y) へ動かす。変わったら true
    pub(super) fn drag_window_border(&mut self, id: u32, path: &[bool], x: usize, y: usize) -> bool {
        let v = self.views.get_mut(&id).expect("ある");
        let area = v.win_area();
        let before = v.wins.layout.rects(area);
        v.wins.layout.drag_border(area, path, x, y);
        v.wins.layout.settle(area);
        let changed = v.wins.layout.rects(area) != before;
        if changed {
            v.last = None;
        }
        changed
    }

    /// C-x +: ウィンドウの大きさをそろえる
    pub(super) fn balance_windows(&mut self, id: u32) {
        let v = self.views.get_mut(&id).expect("ある");
        v.wins.layout.balance();
        v.last = None;
    }

    /// ほかのウィンドウを選ぶ（ウィンドウが 1 つなら分ける。小さくて分けられなければ、何もしない）
    pub(super) fn pop_to_other_window(&mut self, id: u32) {
        if self.views[&id].wins.others.is_empty() {
            let side = self.views[&id].win_rect().w >= SPLIT_WIDTH;
            if self.split_window(id, side).is_err() && (!side || self.split_window(id, false).is_err()) {
                return;
            }
            self.mark_popped(id);
        }
        let _ = self.other_window(id, 1);
    }

    /// C-x 4 C-o: バッファ `b` を、ほかのウィンドウに出す（選ぶウィンドウは変えない。出していても、そのまま）
    pub(super) fn display_buffer(&mut self, id: u32, b: u32) {
        if self.views[&id].wins.others.is_empty() {
            let side = self.views[&id].win_rect().w >= SPLIT_WIDTH;
            if self.split_window(id, side).is_ok() || self.split_window(id, false).is_ok() {
                self.mark_popped(id);
            }
        }
        self.show_in_other_window(id, b);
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

    #[test]
    fn ウィンドウの大きさを変える() {
        let area = Rect { x: 0, y: 0, w: 81, h: 20 };
        let mut l = Layout::Leaf(0);
        l.split(0, 1, false);
        l.split(1, 2, true);
        // 下の右のウィンドウを高くする: 上下の分割を動かす（下が大きくなる）
        assert!(l.grow(2, false, 3));
        let r = l.rects(area);
        assert_eq!((r[0].1.h, r[2].1.h), (7, 13));
        // 幅: 左右の分割（内側）
        assert!(l.grow(2, true, 5));
        assert_eq!(l.rects(area)[2].1.w, 45);
        // 上のウィンドウには左右の分割が無い
        assert!(!l.grow(0, true, 1));
        // 収まらない分は縮め、settle で捨てる
        assert!(l.grow(0, false, 100));
        l.settle(area);
        assert_eq!(l.rects(area)[0].1.h, 18);
        assert!(l.grow(0, false, -1));
        assert_eq!(l.rects(area)[0].1.h, 17, "続けて押せば、すぐに効く");
        l.balance();
        assert_eq!(l.rects(area)[0].1.h, 10);
    }
}
