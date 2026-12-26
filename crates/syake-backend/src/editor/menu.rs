//! マウスで選ぶメニュー（右クリック。docs/concept-r4.md §5-17）。項目は、見せる文字とコマンドの名前。
//! 何を並べるかは拡張（同梱の `scheme/syake/mouse.scm`。`popup-menu!`）が決める。
//!
//! - 出している間は、キーとクリックはメニューのもの。`n` / `p`（矢印）と `RET`、クリックで選ぶ。右ボタンを押した
//!   まま項目まで動かして離しても選べる。ほかのキーと、外のクリックでは閉じる

use syake_protocol::msg::{Key, KeyEv, MouseEv, MouseKind, Row, Span, Wheel, style};

use super::keymap::{Bound, Cmd};
use super::render::{Metrics, clip, splice, width_of};
use super::window::Rect;
use super::{Editor, View};

pub(super) struct Item {
    label: String,
    /// 割り当てたキー（あれば見せる）
    key: String,
    command: String,
}

pub(super) struct Menu {
    items: Vec<Item>,
    sel: usize,
    /// 出す所（画面の桁と行。左上の角。はみ出すなら、内側へ寄せる）
    at: (usize, usize),
    /// 押したまま、項目の上へ動かした
    dragged: bool,
}

impl Menu {
    fn label_width(&self, m: Metrics) -> usize {
        self.items.iter().map(|i| width_of(&i.label, m)).max().unwrap_or(0)
    }

    /// 画面の四角
    fn rect(&self, v: &View, m: Metrics) -> Rect {
        let (cols, rows) = (v.term.cols as usize, v.term.rows as usize);
        let kw = self.items.iter().map(|i| width_of(&i.key, m)).max().unwrap_or(0);
        let w = (self.label_width(m) + if kw > 0 { kw + 3 } else { 0 } + 2).min(cols);
        let h = self.items.len().min(rows);
        // 押した所の右下に。下に余地が無ければ、上に
        let (x, y) = self.at;
        let y = if y + 1 + h <= rows { y + 1 } else { y.saturating_sub(h) };
        Rect { x: x.min(cols - w), y: y.min(rows - h), w, h }
    }
}

impl Editor {
    /// メニューを出す（`items` は、見せる文字とコマンドの名前）
    pub(super) fn popup_menu(&mut self, id: u32, items: Vec<(String, String)>) {
        let b = self.views[&id].buf;
        let maps = self.active_keymaps(b);
        let key = |name: &str| {
            let bound = Bound::from_name(name);
            maps.iter().find_map(|(_, m)| m.keys_for_bound(&bound)).unwrap_or_default()
        };
        let items: Vec<Item> =
            items.into_iter().map(|(label, command)| Item { label, key: key(&command), command }).collect();
        let v = self.views.get_mut(&id).expect("呼んだ側で確かめた");
        let at = v.menu_at.or(v.last_cursor.map(|c| (c.0 as usize, c.1 as usize))).unwrap_or((0, 0));
        v.popup = None;
        v.hover_popup = None;
        v.menu = (!items.is_empty()).then_some(Menu { items, sel: 0, at, dragged: false });
    }

    /// メニューを出している間のキー（処理したら true）
    pub(super) fn menu_key(&mut self, id: u32, ev: KeyEv) -> bool {
        let v = self.views.get_mut(&id).expect("呼んだ側で確かめた");
        let Some(m) = &mut v.menu else { return false };
        let n = m.items.len();
        let step = match ev {
            KeyEv { key: Key::Down | Key::Char('n'), ctrl: false, alt: false }
            | KeyEv { key: Key::Char('n'), ctrl: true, alt: false } => 1,
            KeyEv { key: Key::Up | Key::Char('p'), ctrl: false, alt: false }
            | KeyEv { key: Key::Char('p'), ctrl: true, alt: false } => n - 1,
            KeyEv { key: Key::Enter, ctrl: false, alt: false } => {
                self.menu_run(id);
                return true;
            }
            _ => {
                v.menu = None;
                return true;
            }
        };
        m.sel = (m.sel + step) % n;
        true
    }

    /// 選んでいる項目のコマンドを動かす
    fn menu_run(&mut self, id: u32) {
        let v = self.views.get_mut(&id).expect("ある");
        let Some(m) = v.menu.take() else { return };
        v.echo.clear();
        match Bound::from_name(&m.items[m.sel].command) {
            Bound::Cmd(c) => self.run_with(id, c, None),
            Bound::Ext(n) => {
                self.ext.next = Some(n.to_string());
                self.run_with(id, Cmd::ExtCommand, None);
            }
        }
    }

    /// メニューを出している間のマウス（処理したら true）
    pub(super) fn menu_mouse(&mut self, id: u32, ev: &MouseEv) -> bool {
        let mt = self.metrics(id);
        let v = self.views.get_mut(&id).expect("呼んだ側で確かめた");
        let Some(m) = &v.menu else { return false };
        let r = m.rect(v, mt);
        let (x, y) = (ev.x as usize, ev.y as usize);
        let hit = r.contains(x, y).then(|| y - r.y);
        let m = v.menu.as_mut().expect("上で確かめた");
        match (ev.kind, hit) {
            (MouseKind::Down, Some(i)) => (m.sel, m.dragged) = (i, true),
            (MouseKind::Down, None) => v.menu = None,
            (MouseKind::Drag, Some(i)) => (m.sel, m.dragged) = (i, true),
            (MouseKind::Drag, None) => m.dragged = false,
            (MouseKind::Up, Some(_)) if m.dragged => self.menu_run(id),
            (MouseKind::Up, _) => {}
            (MouseKind::Wheel(Wheel::Up), _) => m.sel = m.sel.saturating_sub(1),
            (MouseKind::Wheel(Wheel::Down), _) => m.sel = (m.sel + 1).min(m.items.len() - 1),
            (MouseKind::Wheel(_), _) => {}
        }
        true
    }

    /// メニューを画面に重ねる
    pub(super) fn menu_overlay(&self, id: u32, out: &mut Vec<Row>, mt: Metrics) {
        let v = &self.views[&id];
        let Some(m) = &v.menu else { return };
        let r = m.rect(v, mt);
        let lw = m.label_width(mt);
        out.resize_with(out.len().max(r.y + r.h), Vec::new);
        for (i, item) in m.items.iter().take(r.h).enumerate() {
            let (base, dim) = if i == m.sel {
                (style::POPUP_SELECTED, style::POPUP_SELECTED)
            } else {
                (style::POPUP, style::POPUP_ANNOT)
            };
            let label = format!(" {}{} ", item.label, " ".repeat(lw - width_of(&item.label, mt)));
            let label = clip(&label, r.w, mt);
            let used = width_of(&label, mt);
            // キーは右にそろえる
            let kw = width_of(&item.key, mt);
            let mut row = vec![Span::new(label, base)];
            if used + kw < r.w {
                let key = format!("{}{} ", " ".repeat(r.w - used - kw - 1), item.key);
                row.push(Span::new(key, dim));
            }
            splice(&mut out[r.y + i], r.x, row, r.w, mt);
        }
    }
}
