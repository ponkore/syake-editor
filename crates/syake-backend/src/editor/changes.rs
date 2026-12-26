//! 変更の塊を読み、元に戻す（拡張の `buffer-changes` と `change-revert!`。docs/concept-r4.md §5-7）。
//!
//! - 塊は、比べる相手（HEAD、前回見た時点、ディスク）と、いまの内容の行の差分。差分マーカーの印とは別に、頼まれたときに作る
//!   （印は編集が止まってから作り直すので、少し古いことがある）
//! - 戻すのはバッファだけ（保存しない）。1 回の undo で取り消せる。塊を作った後にバッファが変わっていれば、戻さない
//! - どの塊を戻すか（ポイントの所、リージョン、差分の画面の行）とキーは、同梱の拡張 `scheme/syake/changes.scm`

use std::ops::Range;
use std::sync::Arc;
use syake_i18n::tr;

use syake_buffer::Version;

use super::Editor;
use super::diff::DiffKind;
use crate::git::MarkKind;
use crate::merge::{self, line_starts};

/// 1 回に作った塊の、共通のもの
#[derive(Debug)]
struct Origin {
    buf: u32,
    /// 作ったときの版
    version: Version,
}

/// 変更の塊（拡張に渡す値）
#[derive(Clone, Debug)]
pub struct Change {
    origin: Arc<Origin>,
    pub(super) kind: MarkKind,
    /// いまの内容でのバイトの範囲と、そこにあった元の内容
    pub(super) range: Range<usize>,
    pub(super) old: Arc<str>,
    /// 印の付く行（0 から。消しただけなら、後ろの行。末尾を消したなら最後の行）
    pub(super) lines: Range<usize>,
}

/// 1 度に戻せる: 同じバッファの、同じときに作ったものだけ
fn same_origin(a: &Change, b: &Change) -> bool {
    a.origin.buf == b.origin.buf && a.origin.version == b.origin.version
}

impl Editor {
    /// 比べる相手の内容（無ければ、その理由）
    fn change_base(&self, b: u32, kind: DiffKind) -> Result<String, String> {
        let e = &self.bufs[&b];
        match kind {
            DiffKind::Reviewed => Ok(e.buf.reviewed_text()),
            DiffKind::File if e.file.is_none() => Err(tr!("{name} is not visiting a file", name = e.name)),
            DiffKind::File => Ok(e.buf.base_text()),
            DiffKind::Head => Ok(self.head_text(b)?.to_string()),
            DiffKind::Undo(n) => super::diff::undo_text(e, n),
            DiffKind::Commit => Err(tr!("The changes of a commit cannot be undone here")),
        }
    }

    /// バッファ `b` の変更の塊（前から順に）
    pub(super) fn buffer_changes(&self, b: u32, kind: DiffKind) -> Result<Vec<Change>, String> {
        let (old, buf) = (self.change_base(b, kind)?, &self.bufs[&b].buf);
        let new = buf.text();
        let (ol, nl) = (line_starts(&old), line_starts(&new));
        let origin = Arc::new(Origin { buf: b, version: buf.version() });
        Ok(merge::line_hunks(&old, &new)
            .into_iter()
            .map(|(o, n)| {
                let kind = MarkKind::of(&o, &n);
                let range = nl[n.start]..nl[n.end];
                let lines = if n.is_empty() {
                    let l = buf.line_of(range.start);
                    let l = if range.start == new.len() && buf.line_start(l) == range.start { l.max(1) - 1 } else { l };
                    l..l + 1
                } else {
                    n
                };
                Change { origin: origin.clone(), kind, range, old: old[ol[o.start]..ol[o.end]].into(), lines }
            })
            .collect())
    }

    /// 差分のバッファ `b` の行 `line` の変更（`@@` の行なら、その下のすべて。文脈の行なら無し）
    pub(super) fn diff_line_changes(&self, b: u32, line: usize) -> Result<Vec<Change>, String> {
        let d = self.bufs[&b].diff.as_ref().ok_or_else(|| tr!("Not a diff buffer"))?;
        if d.kind != DiffKind::Commit && !self.bufs.contains_key(&d.source) {
            return Err(tr!("The original buffer was killed"));
        }
        if self.diff_is_stale(d) {
            return Err(tr!("The buffer has changed since this diff was made (g refreshes)"));
        }
        // 古くないので、差分を作ったときと同じ塊になる
        let all = self.buffer_changes(d.source, d.kind)?;
        Ok(d.changes.get(line).cloned().and_then(|r| all.get(r).map(<[_]>::to_vec)).unwrap_or_default())
    }

    /// 塊を、元の内容に戻す（保存はしない）
    pub(super) fn revert_changes(&mut self, mut items: Vec<Change>) -> Result<(), String> {
        let Some(first) = items.first() else { return Err(tr!("No changes to undo")) };
        if !items.iter().all(|c| same_origin(c, first)) {
            return Err(tr!("The changes are not from the same buffer"));
        }
        let origin = first.origin.clone();
        let e = self.bufs.get_mut(&origin.buf).ok_or_else(|| tr!("The original buffer was killed"))?;
        if e.read_only {
            return Err(tr!("{name} is read-only", name = e.name));
        }
        if e.buf.version() != origin.version {
            return Err(tr!("{name} has changed in the meantime, so nothing was undone", name = e.name));
        }
        items.sort_by_key(|c| (c.range.start, c.range.end));
        items.dedup_by(|a, b| a.range == b.range);
        self.typing = None;
        e.buf.undo_boundary();
        // 後ろから戻す（前の位置がずれないように）
        for c in items.iter().rev() {
            e.buf.edit(c.range.clone(), &c.old);
        }
        e.buf.undo_boundary();
        Ok(())
    }
}
