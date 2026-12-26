//! 長い行を折り返さずに描くこと（docs/concept-r4.md §4-6 の `editor.truncate_lines`）と、横のスクロール。
//!
//! - 折り返さないのは、CSV の列をそろえているウィンドウと、設定で決めたウィンドウ。横のスクロールはウィンドウごと
//! - ポイントが動いて見えなくなれば、見える所まで横にずらす。手で送ったとき（拡張の `set-window-hscroll!`）は、
//!   ポイントを見える所へ動かす。行が短くて動かせなければ、ポイントが次に動くまで、送った所のままにする
//! - 切り替えと横送りのコマンドは、同梱の拡張 `scheme/syake/truncate.scm`

use super::Editor;
use super::render::Top;
use crate::config::Truncate;

impl Editor {
    /// 選んでいる（描いている）ウィンドウで、行を折り返さずに描くか
    pub(super) fn truncates(&self, id: u32) -> bool {
        let v = &self.views[&id];
        // 埋め込みの端末は、端末と同じ所で折り返す
        if self.is_vterm(v.buf) {
            return false;
        }
        let set = match self.local(id).truncate_lines {
            Truncate::Never => false,
            Truncate::Always => true,
            Truncate::Split => v.win_rect().w < v.win_area().w,
        };
        set || self.csv_fmt(v.buf, self.metrics(id)).is_some()
    }

    /// 長い行を、単語の切れ目で折り返すか
    pub(super) fn wraps_words(&self, id: u32) -> bool {
        self.local(id).word_wrap && !self.is_vterm(self.views[&id].buf) && !self.truncates(id)
    }

    /// 描く前に、横のスクロールを、ポイント `p` が見える所に合わせる
    pub(super) fn hscroll_sync(&mut self, id: u32, p: usize) {
        let to = if self.truncates(id) {
            let v = &self.views[&id];
            let (h, held) = (v.hscroll, v.hscroll_held == Some(p));
            if held {
                return;
            }
            let (cols, (_, _, col)) = (self.cols(id), self.screen_pos(id, p));
            // 端の桁は `$` に使うことがある
            match col < h + usize::from(h > 0) || col + 2 > h + cols {
                false => h,
                true if col + 2 <= cols => 0,
                true => col - cols / 2,
            }
        } else {
            0
        };
        let v = self.views.get_mut(&id).expect("ある");
        (v.hscroll, v.hscroll_held) = (to, None);
    }

    /// 横のスクロールを `to` 桁にする（見えている行の右端より先へは送らない）。決まった桁を返す
    pub(super) fn set_hscroll(&mut self, id: u32, to: usize) -> usize {
        if !self.truncates(id) {
            return 0;
        }
        let v = &self.views[&id];
        let (b, now, top, h) = (v.buf, v.hscroll, v.top.line, v.text_rows());
        let (m, cols) = (self.metrics(id), self.cols(id));
        let last = self.bufs[&b].buf.line_count();
        let width = |l| self.line_cells(b, l, m).iter().map(|c| c.width).sum::<usize>();
        let widest = (top..(top + h).min(last)).map(width).max().unwrap_or(0);
        let to = to.min((widest + 2).saturating_sub(cols).max(now));
        // ポイントを、見えている桁の中へ
        let p = self.point(id);
        let (line, row, col) = self.screen_pos(id, p);
        let (lo, hi) = (to + usize::from(to > 0), to + cols - 2);
        let mut p = p;
        if !(lo..=hi).contains(&col) {
            let buf = &self.bufs[&b].buf;
            let (start, end) = (buf.line_start(line), buf.line_end(line));
            let want = col.clamp(lo, hi);
            p = start + self.byte_at(id, Top { line, row }, want, end - start);
            // 幅の広い文字の途中なら、次の文字へ
            if p < end && self.screen_pos(id, p).2 < lo {
                p = self.bufs[&b].buf.next_char(p);
            }
            self.set_point(id, p);
        }
        let v = self.views.get_mut(&id).expect("ある");
        v.goal = None;
        (v.hscroll, v.hscroll_held) = (to, Some(p));
        to
    }
}
