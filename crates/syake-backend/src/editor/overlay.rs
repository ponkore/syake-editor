//! 差分をファイルの中に重ねる表示（docs/concept-r4.md §5-3 の 2、§10-3 の 5）。
//!
//! - `C-c C-d`（diff-overlay-mode）でバッファごとに出す / 消す。比べる相手は、前回見た時点（確認済みにした
//!   時点。`C-x C-d` と同じ）。`C-u C-c C-d` で HEAD と比べる（git の差分マーカーと同じ）
//! - 加えた行（変えた行の新しい方）は背景に色を付け、ガターの印の列に `+` を出す。消した行（変えた行の古い方）は、
//!   その位置に編集できない行として挟み、印の列に `-` を出す。挟んだ行はバッファのテキストではないので、
//!   ポイントは入らない（C-n / C-p は飛び越す）
//! - 出している間は、編集が止まって少したったら作り直す（[`super::marks`]）。確認済みにすれば消える

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;
use syake_i18n::tr;

use syake_buffer::Version;

use super::Editor;
use super::marks::MarkSet;
use crate::git::MarkKind;

/// バッファに重ねる差分
pub(super) struct Overlay {
    /// HEAD と比べる（false なら前回見た時点と比べる）
    pub head: bool,
    /// 前回見た時点と比べるとき、基準を作ったときの確認済みにした回数
    reviewed_gen: Option<u64>,
    pub marks: MarkSet,
    /// 基準の内容の行の先頭（挟む行を取り出すのに使う）
    base_starts: Vec<usize>,
    /// 描画に使う情報（版と塊が変わらなければ使い回す）
    cache: RefCell<Option<Rc<Virt>>>,
}

impl Overlay {
    fn new(head: bool, version: Version, now: Instant) -> Self {
        Self {
            head,
            reviewed_gen: None,
            marks: MarkSet::new(version, now),
            base_starts: Vec::new(),
            cache: RefCell::new(None),
        }
    }

    /// 基準の内容の `i` 行目（改行は含めない）
    fn base_line(&self, i: usize) -> &str {
        let Some(base) = &self.marks.base else { return "" };
        let s = self.base_starts.get(i).copied().unwrap_or(base.len());
        let e = self.base_starts.get(i + 1).map_or(base.len(), |e| e - 1);
        &base[s..e.max(s)]
    }
}

/// 描画に使う、重ねる差分の情報
pub(super) struct Virt {
    version: Version,
    generation: u64,
    /// 行の前に挟む、消した行（行 → 消した行の中身）
    pub before: BTreeMap<usize, Vec<OldLine>>,
    /// 最後の行の後ろに挟む行（末尾に改行の無い最後の行の後ろを消した）
    pub after_last: Vec<OldLine>,
    /// 加えた行（変えた行の新しい方）の範囲（前から順に）
    pub added: Vec<Range<usize>>,
    /// 加えた行の中の変わった所（バイトの範囲。前から順に）
    words: Vec<Range<usize>>,
}

/// 挟む、消した行（変えた行の古い方）
pub(super) struct OldLine {
    pub text: String,
    /// 行の中の変わった所
    pub words: Vec<Range<usize>>,
}

impl Virt {
    /// 範囲 `r` にかかる、行の中の変わった所
    pub fn words_in(&self, r: Range<usize>) -> &[Range<usize>] {
        let s = self.words.partition_point(|w| w.end <= r.start);
        let e = self.words.partition_point(|w| w.start < r.end);
        &self.words[s..e.max(s)]
    }

    /// 行 `line` を加えたか
    pub fn is_added(&self, line: usize) -> bool {
        let i = self.added.partition_point(|r| r.end <= line);
        self.added.get(i).is_some_and(|r| r.contains(&line))
    }
}

impl Editor {
    /// 差分を重ねる / やめる（`C-c C-d`。`head` なら HEAD と比べる。`C-u C-c C-d`）
    pub(super) fn diff_overlay_mode(&mut self, id: u32, head: bool) -> Result<(), String> {
        let b = self.views[&id].buf;
        let e = &self.bufs[&b];
        if e.file.is_none() && e.name != super::SCRATCH {
            return Err(tr!("Changes are not shown in {name} (only in files and *scratch*)", name = e.name));
        }
        if head {
            self.head_text(b)?;
        }
        let e = self.bufs.get_mut(&b).expect("ある");
        let name = e.name.clone();
        match &mut e.overlay {
            Some(o) if o.head == head => {
                o.marks.release(&mut e.buf);
                e.overlay = None;
                self.echo(id, tr!("Stopped showing the changes in {name}", name));
                return Ok(());
            }
            Some(o) => {
                // 比べる相手を替える（基準は次の git_tick で作り直す）
                o.head = head;
                o.reviewed_gen = None;
                o.marks.set_base(None);
                o.marks.release(&mut e.buf);
            }
            None => e.overlay = Some(Overlay::new(head, e.buf.version(), Instant::now())),
        }
        let msg = if head {
            tr!(
                "Showing the changes from HEAD ({head}) in {name} (C-u C-c C-d hides them)",
                name,
                head = self.head_label(b)
            )
        } else {
            let e = &self.bufs[&b];
            let none = if e.buf.differs_from_reviewed() { String::new() } else { tr!(". No changes now") };
            tr!(
                "Showing the changes since {name} was last viewed ({when}) (C-c C-d hides them, C-u C-c C-d compares with HEAD){none}",
                name,
                when = super::diff::reviewed_label(e),
                none
            )
        };
        self.echo(id, msg);
        Ok(())
    }

    /// 重ねる差分の基準を、いまの基準（前回見た時点か HEAD）に合わせる
    pub(super) fn sync_overlay_bases(&mut self) {
        for e in self.bufs.values_mut() {
            let Some(o) = &mut e.overlay else { continue };
            let want = if o.head {
                let b = e.git.as_ref().and_then(|g| g.marks.base.clone());
                let same = match (&o.marks.base, &b) {
                    (Some(x), Some(y)) => Arc::ptr_eq(x, y),
                    (None, None) => true,
                    _ => false,
                };
                if same {
                    continue;
                }
                b
            } else {
                if o.reviewed_gen == Some(e.reviewed_gen) {
                    continue;
                }
                o.reviewed_gen = Some(e.reviewed_gen);
                Some(Arc::<str>::from(e.buf.reviewed_text()))
            };
            o.base_starts = match &want {
                Some(t) => std::iter::once(0).chain(t.match_indices('\n').map(|(i, _)| i + 1)).collect(),
                None => Vec::new(),
            };
            // 前の基準の塊は、作り直すまで出さない
            o.marks.release(&mut e.buf);
            o.marks.set_base(want);
        }
    }

    /// 重ねる差分の、描画に使う情報（重ねていなければ None）
    pub(super) fn virt(&self, b: u32) -> Option<Rc<Virt>> {
        let e = self.bufs.get(&b)?;
        let o = e.overlay.as_ref()?;
        let (version, generation) = (e.buf.version(), o.marks.generation);
        if let Some(c) = o.cache.borrow().as_ref()
            && c.version == version
            && c.generation == generation
        {
            return Some(c.clone());
        }
        let mut v = Virt {
            version,
            generation,
            before: BTreeMap::new(),
            after_last: Vec::new(),
            added: Vec::new(),
            words: o.marks.new_words(&e.buf),
        };
        let old_words = o.marks.old_words();
        for m in o.marks.lines(&e.buf) {
            if !m.old.is_empty() {
                let line = |i: usize| OldLine {
                    text: o.base_line(i).to_string(),
                    words: old_words.get(&i).map_or_else(Vec::new, |w| w.to_vec()),
                };
                let lines: Vec<OldLine> = m.old.clone().map(line).collect();
                if m.after_last {
                    v.after_last.extend(lines);
                } else {
                    v.before.entry(m.new.start).or_default().extend(lines);
                }
            }
            if m.kind != MarkKind::Removed {
                v.added.push(m.new.clone());
            }
        }
        let v = Rc::new(v);
        *o.cache.borrow_mut() = Some(v.clone());
        Some(v)
    }

    /// モードラインに出す、重ねている差分の相手
    pub(super) fn overlay_label(&self, b: u32) -> Option<String> {
        let o = self.bufs[&b].overlay.as_ref()?;
        Some(if o.head { tr!(" [Diff: HEAD]") } else { tr!(" [Diff: last viewed]") })
    }
}
