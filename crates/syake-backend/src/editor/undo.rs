//! undo の履歴の、時点の間の移動（docs/concept-r4.md §4-4-1）。履歴そのものは syake-buffer が持つ。
//! 一覧の見せ方とキーは、同梱の拡張 `scheme/syake/undo-tree.scm`

use super::Editor;
use syake_buffer::Buffer;
use syake_i18n::tr;

impl Editor {
    /// バッファ `b` を、時点 `n` の内容にする。ビュー `id` の、それを見せているウィンドウのポイントは、変わった所へ
    /// 動かす。いまの時点なら何もせず、`false` を返す
    pub(super) fn undo_goto(&mut self, id: Option<u32>, b: u32, n: u64) -> Result<bool, String> {
        let e = self.bufs.get_mut(&b).expect("呼んだ側で確かめた");
        if e.read_only {
            return Err(tr!("{name} is read-only", name = e.name));
        }
        if e.buf.undo_time(n).is_none() {
            return Err(tr!("That state is no longer in the undo history of {name}", name = e.name));
        }
        self.typing = None;
        let Some(p) = e.buf.undo_goto(n) else { return Ok(false) };
        e.mark_active = false;
        e.buf.move_anchor(Buffer::MARKS, e.point, p);
        let Some(id) = id else { return Ok(true) };
        for w in self.window_ids(id) {
            self.in_window(id, w, |ed, v| {
                if ed.views[&v].buf == b {
                    ed.set_point(v, p);
                }
            });
        }
        Ok(true)
    }
}
