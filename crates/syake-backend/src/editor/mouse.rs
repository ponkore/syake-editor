//! マウス（設定の `editor.mouse`）。キーと同じく、クリックとドラッグはコマンドとして動かす（emacs の mouse.el と
//! mwheel.el に合わせる）。
//!
//! - 本文を左で押す（mouse-set-point）: そのウィンドウを選び、押した文字の位置にポイントを置く。リージョンは解く
//! - 押したまま動かす（mouse-drag-region）: 押した位置にマークを置き、ポイントを動かしてリージョンにする
//! - 分割の境目（上下に分けたときの、上のウィンドウのモードライン。左右に分けたときの区切りの線）を押したまま
//!   動かす: 境目を動かしてウィンドウの大きさを変える（emacs の mouse-drag-mode-line、mouse-drag-vertical-line）。
//!   動かさずに離したら、そのウィンドウを選ぶ。いちばん下のモードラインは、そのウィンドウを選ぶだけ
//! - ホイール（mwheel-scroll）: マウスの下のウィンドウを 3 行ずつスクロールする（選ぶウィンドウは変えない）
//! - ミニバッファで読んでいる間と、置き換えの途中は、ホイールのほかは使わない

use syake_i18n::tr;
use syake_protocol::msg::{MouseEv, MouseKind};

use super::Editor;
use super::keymap::Cmd;

/// ホイールの 1 回でスクロールする行
const WHEEL_LINES: isize = 3;

/// ドラッグしているもの
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Drag {
    /// 本文。押した位置と、マークを置いたか
    Text { start: usize, marked: bool },
    /// 埋め込みの端末の画面。押した (行, 桁)。動かしたら、コピーモードに入って [`Drag::Text`] にする
    Term { from: (usize, usize) },
    /// 埋め込みの端末のアプリに送っている（離すまで、同じウィンドウの端末に送る）
    TermApp,
    /// 分割の境目。分割への道、押したウィンドウ（区切りの線なら無い）、動かしたか
    Border { path: Vec<bool>, win: Option<usize>, moved: bool },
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
        if self.mouse_to_term(id, ev, x, y) {
            return;
        }
        match ev.kind {
            MouseKind::WheelUp => self.mouse_wheel(id, x, y, -WHEEL_LINES),
            MouseKind::WheelDown => self.mouse_wheel(id, x, y, WHEEL_LINES),
            MouseKind::Down if ev.button == 0 => self.mouse_down(id, x, y),
            MouseKind::Drag if ev.button == 0 => self.mouse_drag(id, x, y),
            MouseKind::Up if ev.button == 0 => self.mouse_up(id),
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
                let at = (x.saturating_sub(r.x), y.saturating_sub(r.y));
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
                let at = (x - r.x, y - r.y);
                let sent = if w == self.views[&id].wins.sel {
                    self.vterm_mouse(id, ev, at)
                } else {
                    self.in_window(id, w, |ed, id| ed.vterm_mouse(id, ev, at))
                };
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

    fn mouse_down(&mut self, id: u32, x: usize, y: usize) {
        if self.mouse_busy(id) {
            return;
        }
        let v = self.views.get_mut(&id).expect("ある");
        v.keys.clear();
        v.drag = None;
        let area = v.win_area();
        let hit = self.window_at(id, x, y);
        let v = &self.views[&id];
        // 分割の境目なら、ドラッグで大きさを変える
        if let Some(path) = v.wins.layout.border_at(area, x, y) {
            let win = hit.map(|(w, _)| w);
            self.views.get_mut(&id).expect("ある").drag = Some(Drag::Border { path, win, moved: false });
            return;
        }
        let Some((w, r)) = hit else { return };
        // いちばん下のモードラインは、そのウィンドウを選ぶだけ
        if y + 1 == r.y + r.h {
            self.mouse_select(id, w);
            return;
        }
        if self.views[&id].isearch.is_some() {
            self.isearch_exit(id);
        }
        // 埋め込みの端末は、押しただけならウィンドウを選ぶだけ（コピーモードには、動かしたら入る）
        self.mouse_select_term(id, w);
        if self.views[&id].wins.sel == w && self.vterm_live(self.views[&id].buf) {
            self.views.get_mut(&id).expect("ある").drag = Some(Drag::Term { from: (y - r.y, x - r.x) });
            return;
        }
        let v = self.views.get_mut(&id).expect("ある");
        v.mouse_at = Some((w, y - r.y, x - r.x));
        self.run_with(id, Cmd::MouseSetPoint, None);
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
            Some(d @ (Drag::Text { .. } | Drag::Term { .. })) => {
                if let Drag::Term { from } = d {
                    self.vterm_drag_start(id, from);
                }
                // 選んでいるウィンドウの中に収める（外へ出たら、端の行と桁）
                let v = self.views.get_mut(&id).expect("ある");
                let r = v.win_rect();
                let row = y.saturating_sub(r.y).min((v.header_rows() + v.text_rows()).saturating_sub(1));
                let col = x.saturating_sub(r.x).min(r.w.saturating_sub(1));
                v.mouse_at = Some((v.wins.sel, row, col));
                self.run_with(id, Cmd::MouseDragRegion, None);
            }
            Some(Drag::TermApp) | None => {}
        }
    }

    fn mouse_up(&mut self, id: u32) {
        let v = self.views.get_mut(&id).expect("ある");
        if let Some(Drag::Border { win: Some(w), moved: false, .. }) = v.drag.take() {
            self.mouse_select(id, w);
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

    /// マウスの下のウィンドウを `n` 行スクロールする（選んでいるウィンドウは変えない）
    fn mouse_wheel(&mut self, id: u32, x: usize, y: usize, n: isize) {
        let v = &self.views[&id];
        if v.replace.is_some() || v.isearch.is_some() {
            return;
        }
        let Some((w, _)) = self.window_at(id, x, y) else { return };
        // バッファの端で止まったことは知らせない（ホイールは続けて回すので）
        if w == v.wins.sel {
            let _ = self.scroll(id, n);
        } else {
            self.in_window(id, w, |ed, id| {
                let _ = ed.scroll(id, n);
            });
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
        let p = self.pos_at(id, row, col);
        self.cur_mut(id).mark_active = false;
        self.set_point(id, p);
        self.views.get_mut(&id).expect("ある").drag = Some(Drag::Text { start: p, marked: false });
        Ok(())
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
        let Some(Drag::Text { start, marked }) = self.views[&id].drag.clone() else {
            return Err(tr!("This command is for the mouse"));
        };
        let p = self.pos_at(id, row, col);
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
