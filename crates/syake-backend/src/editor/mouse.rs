//! マウス（設定の `editor.mouse`）。emacs の mouse.el と mwheel.el に合わせる。
//!
//! - 押した操作は、`<mouse-1>` や `<C-double-mouse-1>` という名前のキーとして、押したウィンドウのバッファの
//!   割り当てを引き、コマンドとして動かす（既定は `keymap`）。続けて押した回数は、時刻と所で数える。
//!   `<triple-mouse-1>` などの割り当てが無ければ、回数の少ないものを使う
//! - 名前が `mouse-` で始まるコマンドは、押した所を自分で扱う。ほかのコマンドは、先に押した所へ移ってから動かす
//! - 押したまま動かす（mouse-drag-region）: 押した位置にマークを置き、ポイントを動かしてリージョンにする。語や行を
//!   選んだ後なら、その単位で伸ばす
//! - 分割の境目（上下に分けたときの、上のウィンドウのモードライン。左右に分けたときの区切りの線）を押したまま
//!   動かす: 境目を動かしてウィンドウの大きさを変える（emacs の mouse-drag-mode-line、mouse-drag-vertical-line）。
//!   動かさずに離したら、そのウィンドウを選ぶ
//! - モードラインとヘッダーラインの部品（バッファの名前など）: 選んでいるウィンドウのものを押して離すと、部品の
//!   コマンドを動かす（emacs のモードラインの mouse-1）。ほかのウィンドウのものは、そのウィンドウを選ぶだけ
//! - ホイール（mwheel-scroll）: マウスの下のウィンドウをスクロールする（選ぶウィンドウは変えない）。横のホイールは、
//!   行を折り返していないウィンドウだけ
//! - 補完の小窓とミニバッファの候補は、クリックで選んで決め、ホイールで送る。それ以外は、ミニバッファで読んでいる
//!   間と、置き換えの途中は、ホイールのほかは使わない

use std::ops::Range;
use std::time::{Duration, Instant};

use syake_i18n::tr;
use syake_protocol::msg::{Key, KeyEv, MouseEv, MouseKind, Wheel};

use super::commands::word_class;
use super::keymap::{Bound, Cmd, Lookup};
use super::{Editor, lookup_in};

/// ホイールの 1 回でスクロールする行と、横に送る桁
const WHEEL_LINES: isize = 3;
const WHEEL_COLS: isize = 6;
/// ウィンドウの外まで引いている間に、続けてスクロールする間隔
const DRAG_SCROLL: Duration = Duration::from_millis(60);
/// 続けて押したとみなす間（emacs の double-click-time と同じ）
const MULTI_CLICK: Duration = Duration::from_millis(500);

/// 続けて押した回数を数えるための、前に押した時刻、所とボタン（と修飾）、回数
pub(super) type Clicks = (Instant, MouseEv, u8);

/// ドラッグしているもの
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Drag {
    /// 本文。押した位置と、マークを置いたか
    Text { start: usize, marked: bool },
    /// 語か行を選んだ後。始めに選んだ範囲と、行の単位か
    Unit { from: Range<usize>, lines: bool },
    /// 埋め込みの端末の画面。押した (行, 桁)。動かしたら、コピーモードに入って [`Drag::Text`] にする
    Term { from: (usize, usize) },
    /// 埋め込みの端末のアプリに送っている（離すまで、同じウィンドウの端末に送る）
    TermApp,
    /// 分割の境目。分割への道、押したウィンドウ（区切りの線なら無い）、動かしたか
    Border { path: Vec<bool>, win: Option<usize>, moved: bool },
    /// モードラインかヘッダーラインの部品。動かさずに離したら、コマンドを動かす
    Line { command: String },
}

impl Editor {
    /// クライアントからのマウスの操作
    pub fn mouse(&mut self, id: u32, seq: u64, ev: &MouseEv) {
        if !self.views.contains_key(&id) {
            return;
        }
        self.ack(id, seq);
        self.tick += 1;
        let v = self.views.get_mut(&id).expect("上で確かめた");
        v.last_input = self.tick;
        if !v.settings.mouse {
            return;
        }
        let (x, y) = (ev.x as usize, ev.y as usize);
        if self.menu_mouse(id, ev) || self.candidate_mouse(id, ev) || self.mouse_to_term(id, ev, x, y) {
            return;
        }
        match ev.kind {
            MouseKind::Wheel(w) => self.mouse_wheel(id, ev, w),
            MouseKind::Down => self.mouse_down(id, ev),
            MouseKind::Drag if ev.button == 0 => self.mouse_drag(id, x, y),
            MouseKind::Up if ev.button == 0 => self.mouse_up(id, x, y),
            _ => {}
        }
    }

    /// 埋め込みの端末のアプリに送るマウスの操作（マウスの報告を使うアプリと、全画面のアプリのホイール）
    fn mouse_to_term(&mut self, id: u32, ev: &MouseEv, x: usize, y: usize) -> bool {
        if self.mouse_busy(id) {
            return false;
        }
        match ev.kind {
            MouseKind::Drag | MouseKind::Up => {
                if self.views[&id].drag != Some(Drag::TermApp) {
                    return false;
                }
                let r = self.views[&id].win_rect();
                let top = r.y + self.views[&id].header_rows();
                let at = (x.saturating_sub(r.x), y.saturating_sub(top));
                self.vterm_mouse(id, ev, at);
                if ev.kind == MouseKind::Up {
                    self.views.get_mut(&id).expect("ある").drag = None;
                }
                true
            }
            kind => {
                let Some((w, r)) = self.window_at(id, x, y) else { return false };
                // モードラインと、左右の区切りの線は除く
                if y + 1 >= r.y + r.h || x >= r.x + r.w {
                    return false;
                }
                let send = |ed: &mut Editor, id: u32| {
                    // ヘッダーラインは端末の外
                    let Some(y) = (y - r.y).checked_sub(ed.views[&id].header_rows()) else { return false };
                    ed.vterm_mouse(id, ev, (x - r.x, y))
                };
                let sent = if w == self.views[&id].wins.sel { send(self, id) } else { self.in_window(id, w, send) };
                if sent && kind == MouseKind::Down {
                    self.mouse_select(id, w);
                    let v = self.views.get_mut(&id).expect("ある");
                    v.keys.clear();
                    v.drag = Some(Drag::TermApp);
                }
                sent
            }
        }
    }

    /// 画面の (x, y) にあるウィンドウと、その四角
    fn window_at(&self, id: u32, x: usize, y: usize) -> Option<(usize, super::window::Rect)> {
        let v = &self.views[&id];
        v.wins.layout.rects(v.win_area()).into_iter().find(|(_, r)| r.contains(x, y))
    }

    /// ミニバッファで読んでいるか、置き換えの途中（クリックとドラッグは使わない）
    fn mouse_busy(&self, id: u32) -> bool {
        let v = &self.views[&id];
        v.mini.is_some() || v.replace.is_some()
    }

    fn mouse_down(&mut self, id: u32, ev: &MouseEv) {
        let (x, y) = (ev.x as usize, ev.y as usize);
        let left = ev.button == 0;
        if self.mouse_busy(id) {
            return;
        }
        let v = self.views.get_mut(&id).expect("ある");
        v.keys.clear();
        v.drag = None;
        v.drag_scroll = None;
        let area = v.win_area();
        let hit = self.window_at(id, x, y);
        let v = &self.views[&id];
        // 分割の境目なら、ドラッグで大きさを変える
        if let Some(path) = v.wins.layout.border_at(area, x, y).filter(|_| left) {
            let win = hit.map(|(w, _)| w);
            self.views.get_mut(&id).expect("ある").drag = Some(Drag::Border { path, win, moved: false });
            return;
        }
        let Some((w, r)) = hit else { return };
        if y + 1 == r.y + r.h || x >= r.x + r.w {
            if left && self.views[&id].wins.sel != w {
                self.mouse_select(id, w);
            } else if left && x < r.x + r.w {
                self.mouse_line(id, false, x - r.x);
            }
            return;
        }
        let v = &self.views[&id];
        if left && v.wins.sel == w && y - r.y < v.header_rows() && self.mouse_line(id, true, x - r.x) {
            return;
        }
        if self.views[&id].isearch.is_some() {
            self.isearch_exit(id);
        }
        // 埋め込みの端末は、押しただけならウィンドウを選ぶだけ（コピーモードには、動かしたら入る）
        self.mouse_select_term(id, w);
        let plain = left && !ev.ctrl && !ev.alt;
        if plain && self.views[&id].wins.sel == w && self.vterm_live(self.views[&id].buf) {
            self.views.get_mut(&id).expect("ある").drag = Some(Drag::Term { from: (y - r.y, x - r.x) });
            return;
        }
        let clicks = self.count_clicks(id, ev);
        let v = self.views.get_mut(&id).expect("ある");
        v.mouse_at = Some((w, y - r.y, x - r.x));
        v.menu_at = Some((x, y));
        let buf = if w == v.wins.sel { v.buf } else { self.in_window(id, w, |ed, id| ed.views[&id].buf) };
        let maps = self.active_keymaps(buf);
        let key = |clicks| KeyEv { key: Key::Mouse { button: ev.button + 1, clicks }, ctrl: ev.ctrl, alt: ev.alt };
        let mut found = (1..=clicks)
            .rev()
            .map(|n| lookup_in(&maps, &[key(n)]).1)
            .find(|l| *l != Lookup::None)
            .unwrap_or(Lookup::None);
        // 一覧のバッファ（読み取り専用で、RET の割り当てがあるもの）では、RET と同じにする
        if found == Lookup::Command(Cmd::MouseSelectWord) && clicks == 2 {
            let e = &self.bufs[&buf];
            let ret = lookup_in(&maps[..maps.len() - 1], &[KeyEv::plain(Key::Enter)]).1;
            if e.read_only && e.vterm.is_none() && matches!(ret, Lookup::Command(_) | Lookup::Ext(_)) {
                found = ret;
            }
        }
        self.mouse_run(id, found);
        if let Some(v) = self.views.get_mut(&id) {
            v.mouse_at = None;
        }
    }

    /// 続けて押した回数（1〜3。4 回目は 1 に戻る）
    fn count_clicks(&mut self, id: u32, ev: &MouseEv) -> u8 {
        let v = self.views.get_mut(&id).expect("ある");
        let now = Instant::now();
        let n = match &v.clicks {
            Some((at, last, n)) if last == ev && *n < 3 && now.duration_since(*at) < MULTI_CLICK => n + 1,
            _ => 1,
        };
        v.clicks = Some((now, *ev, n));
        n
    }

    /// マウスの操作に割り当てたものを動かす（押した所は `mouse_at`）
    fn mouse_run(&mut self, id: u32, found: Lookup) {
        let name = match &found {
            Lookup::Command(c) => c.name().to_string(),
            Lookup::Ext(n) => n.to_string(),
            _ => return,
        };
        // 押した所を扱うコマンドでなければ、先にそこへ移る
        if !name.starts_with("mouse-") {
            self.run_with(id, Cmd::MouseSetPoint, None);
            self.views.get_mut(&id).expect("ある").drag = None;
        }
        match found {
            Lookup::Command(c) => self.run_with(id, c, None),
            Lookup::Ext(n) => {
                self.ext.next = Some(n.to_string());
                self.run_with(id, Cmd::ExtCommand, None);
            }
            _ => {}
        }
    }

    /// 補完の小窓とミニバッファの候補の上でのマウス（処理したら true）
    fn candidate_mouse(&mut self, id: u32, ev: &MouseEv) -> bool {
        let (x, y) = (ev.x as usize, ev.y as usize);
        let click = ev.kind == MouseKind::Down && ev.button == 0;
        let delta = match ev.kind {
            MouseKind::Wheel(Wheel::Up) => -WHEEL_LINES,
            MouseKind::Wheel(Wheel::Down) => WHEEL_LINES,
            _ if click => 0,
            _ => return false,
        };
        let v = self.views.get_mut(&id).expect("呼んだ側で確かめた");
        let first = v.win_area().h + 1;
        if let Some(m) = &mut v.mini {
            let Some(c) = m.comp.as_mut().filter(|_| y >= first) else { return false };
            if click {
                let i = c.scroll + y - first;
                if i >= c.shown.len() {
                    return true;
                }
                c.sel = Some(i);
                self.mini_accept(id, false);
            } else {
                c.move_sel(delta);
            }
            self.mini_change_hook(id);
            self.ext_flush();
            self.xref_preview(id);
            return true;
        }
        let Some((_, top)) = v.popup_at.filter(|(r, _)| r.contains(x, y)) else { return false };
        let rect = v.popup_at.expect("上で確かめた").0;
        let Some(p) = v.popup.as_mut() else { return false };
        if click {
            p.select(top + y - rect.y);
            self.run_with(id, Cmd::CompletionAccept, None);
        } else {
            let key = KeyEv::plain(if delta > 0 { Key::Down } else { Key::Up });
            for _ in 0..WHEEL_LINES {
                self.capf_key(id, key);
            }
        }
        true
    }

    fn mouse_drag(&mut self, id: u32, x: usize, y: usize) {
        if self.mouse_busy(id) {
            return;
        }
        match self.views[&id].drag.clone() {
            Some(Drag::Border { path, .. }) => {
                if self.drag_window_border(id, &path, x, y)
                    && let Some(Drag::Border { moved, .. }) = &mut self.views.get_mut(&id).expect("ある").drag
                {
                    *moved = true;
                }
            }
            Some(d @ (Drag::Text { .. } | Drag::Unit { .. } | Drag::Term { .. })) => {
                if let Drag::Term { from } = d {
                    self.vterm_drag_start(id, from);
                }
                // 選んでいるウィンドウの中に収める（外へ出たら、端の行と桁）
                let v = self.views.get_mut(&id).expect("ある");
                let r = v.win_rect();
                // 上か下に出ていれば、動かさなくても続けてスクロールする（[`Editor::mouse_tick`]）
                v.drag_scroll = (y < r.y || (y == 0 && r.y == 0) || y + 1 >= r.y + r.h)
                    .then(|| v.drag_scroll.map_or(Instant::now() + DRAG_SCROLL, |d| d.0))
                    .map(|at| (at, x, y));
                let row = y.saturating_sub(r.y).min((v.header_rows() + v.text_rows()).saturating_sub(1));
                let col = x.saturating_sub(r.x).min(r.w.saturating_sub(1));
                v.mouse_at = Some((v.wins.sel, row, col));
                self.run_with(id, Cmd::MouseDragRegion, None);
            }
            // 押したまま動かしたら、やめる
            Some(Drag::Line { .. }) => self.views.get_mut(&id).expect("ある").drag = None,
            Some(Drag::TermApp) | None => {}
        }
    }

    /// ウィンドウの外まで引いたままなら、その向きへスクロールして、範囲を伸ばす。次に動かす時刻を返す
    pub fn mouse_tick(&mut self, now: Instant) -> Option<Instant> {
        let due: Vec<(u32, usize, usize)> = self
            .views
            .iter()
            .filter_map(|(id, v)| v.drag_scroll.filter(|(at, ..)| *at <= now).map(|(_, x, y)| (*id, x, y)))
            .collect();
        for (id, x, y) in due {
            let v = &self.views[&id];
            let r = v.win_rect();
            let dragging = matches!(v.drag, Some(Drag::Text { .. } | Drag::Unit { .. }));
            let up = y <= r.y;
            // 離れているほど速く
            let n = if up { r.y - y } else { (y + 1).saturating_sub(r.y + r.h) }.clamp(1, 5) as isize;
            // 端まで来たら止める
            let moved = dragging && !self.mouse_busy(id) && self.scroll(id, if up { -n } else { n }).is_ok();
            if moved {
                self.mouse_drag(id, x, y);
            }
            let v = self.views.get_mut(&id).expect("ある");
            v.drag_scroll = moved.then_some((now + DRAG_SCROLL, x, y));
        }
        self.views.values().filter_map(|v| v.drag_scroll.map(|d| d.0)).min()
    }

    fn mouse_up(&mut self, id: u32, x: usize, y: usize) {
        let v = self.views.get_mut(&id).expect("ある");
        v.drag_scroll = None;
        match v.drag.take() {
            Some(Drag::Border { win: Some(w), moved: false, .. }) if v.wins.sel != w => self.mouse_select(id, w),
            // 上下に分けたときの、上のウィンドウのモードライン
            Some(Drag::Border { win: Some(w), moved: false, .. }) => {
                let area = v.win_area();
                let rect = v.wins.layout.rects(area).into_iter().find(|(k, _)| *k == w).map(|(_, r)| r);
                if let Some(r) = rect.filter(|r| y + 1 == r.y + r.h && r.contains(x, y)) {
                    self.mouse_line(id, false, x - r.x);
                    self.mouse_up(id, x, y);
                }
            }
            Some(Drag::Line { command }) => self.run_bound(id, Bound::from_name(&command)),
            _ => {}
        }
    }

    /// モードライン（`header` ならヘッダーライン）の `col` 桁目に部品のコマンドがあれば、離したときに動かす
    fn mouse_line(&mut self, id: u32, header: bool, col: usize) -> bool {
        let found = self.line_command(id, header, col);
        let hit = found.is_some();
        self.views.get_mut(&id).expect("ある").drag = found.map(|command| Drag::Line { command });
        hit
    }

    /// 割り当てたものを動かす
    pub(super) fn run_bound(&mut self, id: u32, bound: Bound) {
        match bound {
            Bound::Cmd(c) => self.run_with(id, c, None),
            Bound::Ext(n) => {
                self.ext.next = Some(n.to_string());
                self.run_with(id, Cmd::ExtCommand, None);
            }
        }
    }

    /// ウィンドウを選ぶ（モードラインを押したとき）
    fn mouse_select(&mut self, id: u32, w: usize) {
        if self.views[&id].wins.sel != w {
            self.select_window(id, w);
        }
    }

    /// ウィンドウ `w` が、キーを端末に送っている埋め込みの端末なら、選ぶ
    fn mouse_select_term(&mut self, id: u32, w: usize) {
        if self.views[&id].wins.sel != w && self.in_window(id, w, |ed, id| ed.vterm_live(ed.views[&id].buf)) {
            self.select_window(id, w);
        }
    }

    /// ホイール: 割り当てたものを動かす（ふだんは、マウスの下のウィンドウをスクロールする。選んでいるウィンドウは
    /// 変えない）
    fn mouse_wheel(&mut self, id: u32, ev: &MouseEv, wheel: Wheel) {
        let v = &self.views[&id];
        if v.replace.is_some() || v.isearch.is_some() {
            return;
        }
        let (x, y) = (ev.x as usize, ev.y as usize);
        let Some((w, r)) = self.window_at(id, x, y) else { return };
        let buf = if w == v.wins.sel { v.buf } else { self.in_window(id, w, |ed, id| ed.views[&id].buf) };
        let maps = self.active_keymaps(buf);
        let find = |ctrl, alt| lookup_in(&maps, &[KeyEv { key: Key::Wheel(wheel), ctrl, alt }]).1;
        let found = match find(ev.ctrl, ev.alt) {
            Lookup::None => find(false, false),
            f => f,
        };
        if found != Lookup::Command(Cmd::MwheelScroll) {
            if !self.mouse_busy(id) {
                self.views.get_mut(&id).expect("ある").mouse_at = Some((w, y - r.y, x - r.x));
                self.mouse_run(id, found);
                if let Some(v) = self.views.get_mut(&id) {
                    v.mouse_at = None;
                }
            }
            return;
        }
        let scroll = |ed: &mut Editor, id: u32| match wheel {
            // バッファの端で止まったことは知らせない（ホイールは続けて回すので）
            Wheel::Up | Wheel::Down => {
                let _ = ed.scroll(id, if wheel == Wheel::Up { -WHEEL_LINES } else { WHEEL_LINES });
            }
            Wheel::Left | Wheel::Right => {
                let by = if wheel == Wheel::Left { -WHEEL_COLS } else { WHEEL_COLS };
                let to = ed.views[&id].hscroll.saturating_add_signed(by);
                ed.set_hscroll(id, to);
            }
        };
        if w == self.views[&id].wins.sel {
            scroll(self, id);
        } else {
            self.in_window(id, w, scroll);
        }
    }

    /// mouse-set-point: マウスで押した所にポイントを置く（ウィンドウも選ぶ）
    pub(super) fn mouse_set_point(&mut self, id: u32) -> Result<(), String> {
        let (w, row, col) = self
            .views
            .get_mut(&id)
            .expect("ある")
            .mouse_at
            .take()
            .ok_or_else(|| tr!("This command is for the mouse"))?;
        if self.views[&id].wins.sel != w {
            self.select_window(id, w);
        }
        // 端末にキーを送っている間は、ポイントはアプリのカーソルの所
        if self.vterm_live(self.views[&id].buf) {
            return Ok(());
        }
        let p = self.pos_at(id, row, col);
        self.cur_mut(id).mark_active = false;
        self.set_point(id, p);
        self.views.get_mut(&id).expect("ある").drag = Some(Drag::Text { start: p, marked: false });
        Ok(())
    }

    /// 押した所のウィンドウと、そのバッファでの位置
    pub(super) fn mouse_position(&mut self, id: u32) -> Option<(usize, usize)> {
        let (w, row, col) = self.views[&id].mouse_at?;
        let p = if w == self.views[&id].wins.sel {
            self.pos_at(id, row, col)
        } else {
            self.in_window(id, w, |ed, id| ed.pos_at(id, row, col))
        };
        Some((w, p))
    }

    /// mouse-select-word、mouse-select-line: 押した所の語（括弧の上なら、対になる括弧まで）か行を選ぶ
    pub(super) fn mouse_select_unit(&mut self, id: u32, lines: bool) -> Result<(), String> {
        self.mouse_set_point(id)?;
        if self.vterm_live(self.views[&id].buf) {
            return Ok(());
        }
        let from = self.unit_at(id, self.point(id), lines, true);
        self.set_mark(id, from.start, !from.is_empty());
        self.set_point(id, from.end);
        self.views.get_mut(&id).expect("ある").drag = Some(Drag::Unit { from, lines });
        Ok(())
    }

    /// 位置 `p` の行か、同じ種類の文字の並び（`pairs` なら、括弧と引用符の上では、対になるものまで）
    fn unit_at(&self, id: u32, p: usize, lines: bool, pairs: bool) -> Range<usize> {
        let b = self.buf(id);
        let line = b.line_of(p);
        if lines {
            return b.line_start(line)..b.next_char(b.line_end(line));
        }
        if let Some(r) = pairs.then(|| self.pair_at(id, p)).flatten() {
            return r;
        }
        let class = |c: char| if c == '_' { 1 } else { word_class(c) };
        let Some((_, c)) = b.chars_from(p).next().filter(|(_, c)| *c != '\n') else { return p..p };
        // 記号は 1 文字だけ。空白は、続いている分
        let same = |d: char| match class(c) {
            0 => c.is_whitespace() && d.is_whitespace() && d != '\n',
            k => class(d) == k,
        };
        let start = b.chars_before(p).take_while(|(_, d)| same(*d)).last().map_or(p, |(o, _)| o);
        let after = b.next_char(p);
        let end = b.chars_from(after).take_while(|(_, d)| same(*d)).last().map_or(after, |(o, d)| o + d.len_utf8());
        start..end
    }

    /// mouse-drag-region: 押した所から、いまマウスのある所までをリージョンにする
    pub(super) fn mouse_drag_region(&mut self, id: u32) -> Result<(), String> {
        let (_, row, col) = self
            .views
            .get_mut(&id)
            .expect("ある")
            .mouse_at
            .take()
            .ok_or_else(|| tr!("This command is for the mouse"))?;
        let p = self.pos_at(id, row, col);
        let (start, marked) = match self.views[&id].drag.clone() {
            Some(Drag::Text { start, marked }) => (start, marked),
            Some(Drag::Unit { from, lines }) => {
                // 始めに選んだ範囲は、いつも含める
                let to = self.unit_at(id, p, lines, false);
                let back = p < from.start;
                self.set_mark(id, if back { from.end } else { from.start }, true);
                self.set_point(id, if back { to.start } else { to.end.max(from.end) });
                return Ok(());
            }
            _ => return Err(tr!("This command is for the mouse")),
        };
        if !marked {
            if p == start {
                return Ok(());
            }
            let start = start.min(self.cur(id).buf.len_bytes());
            self.set_mark(id, start, true);
            self.views.get_mut(&id).expect("ある").drag = Some(Drag::Text { start, marked: true });
        }
        self.cur_mut(id).mark_active = true;
        self.set_point(id, p);
        Ok(())
    }
}
