//! 基準の内容といまの内容の行の差分を、Anchor の上に載せたもの（docs/concept-r4.md §5-7、§5-3 の 2）。
//! git の差分マーカー（基準は HEAD）と、差分を重ねる表示（基準は前回見た時点か HEAD）が使う。
//!
//! - 差分は裏のスレッドで作る（[`crate::git`] のスレッド。imara-diff の Histogram）。編集が止まって
//!   [`MARKS_DELAY`] たったら作り直す
//! - 作っている間の編集は、結果を編集ログでいまの版に合わせる。印は Anchor の上に載せるので、作り直す前でも、
//!   編集した所より後ろの印はずれない

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;
use std::time::{Duration, Instant};

use syake_buffer::{AnchorId, AnchorSetId, Bias, Buffer, Snapshot, Version};

use crate::git::{MarkKind, RawMark};
use crate::refine::Words;

/// 編集が止まってから、差分を作り直すまでの時間
pub(super) const MARKS_DELAY: Duration = Duration::from_millis(200);

/// 差分の塊の 1 つ
struct Mark {
    kind: MarkKind,
    /// 基準での行の範囲
    old: Range<usize>,
    /// 範囲の先頭の行の先頭（Bias::Left）と、最後の行の末尾（Bias::Right。改行を打って増えた行も含める）。
    /// 消しただけなら、どちらも後ろの行の先頭
    start: AnchorId,
    end: AnchorId,
    /// 行の中の変わった所（[`RawMark::old_words`]、[`RawMark::new_words`]）
    old_words: Words,
    new_words: Vec<(AnchorId, AnchorId)>,
}

/// 差分の塊の、いまの行
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct MarkLines {
    pub kind: MarkKind,
    /// 印を付ける行（消しただけなら、後ろの行。末尾を消したなら最後の行）
    pub lines: Range<usize>,
    /// いまの内容での行の範囲（消しただけなら空）と、基準での行の範囲
    pub new: Range<usize>,
    pub old: Range<usize>,
    /// 消しただけで、末尾に改行の無い最後の行の後ろを消した（消した行は、最後の行の後ろに挟む）
    pub after_last: bool,
}

/// [`MarkSet::tick`] の結果
pub(super) enum Tick {
    /// 作り直すものは無い
    Idle,
    /// この時刻に、また確かめる
    At(Instant),
    /// 作り直す（この基準とスナップショットで）
    Run(Arc<str>, Snapshot),
}

/// 基準といまの内容の差分の塊（Anchor の上に載せる）
pub(super) struct MarkSet {
    /// 基準の内容。None なら差分を出さない
    pub base: Option<Arc<str>>,
    marks: Vec<Mark>,
    set: Option<AnchorSetId>,
    /// 作った版。None なら、まだ作っていない（すぐに作る）
    at: Option<Version>,
    /// 作っている
    pending: bool,
    /// 最後に見た版と、それが変わった時刻
    seen: Version,
    changed_at: Instant,
    /// 塊を作り直した回数（描画の情報を作り直すかの判断に使う）
    pub generation: u64,
}

impl MarkSet {
    pub fn new(version: Version, now: Instant) -> Self {
        Self {
            base: None,
            marks: Vec::new(),
            set: None,
            at: None,
            pending: false,
            seen: version,
            changed_at: now,
            generation: 0,
        }
    }

    /// 基準を変える（すぐに作り直す）
    pub fn set_base(&mut self, base: Option<Arc<str>>) {
        self.base = base;
        self.at = None;
    }

    /// Anchor の集まりを外す（使わなくなったとき）
    pub fn release(&mut self, buf: &mut Buffer) {
        if let Some(set) = self.set.take() {
            buf.remove_anchor_set(set);
        }
        self.marks.clear();
        self.generation += 1;
    }

    /// 作り直すか決める（編集が止まって MARKS_DELAY たったら）
    pub fn tick(&mut self, buf: &mut Buffer, now: Instant) -> Tick {
        let v = buf.version();
        if v != self.seen {
            (self.seen, self.changed_at) = (v, now);
        }
        if self.pending || self.at == Some(v) {
            return Tick::Idle;
        }
        let Some(base) = self.base.clone() else {
            // 基準が無い。差分は出さない
            self.release(buf);
            self.at = Some(v);
            return Tick::Idle;
        };
        let due = if self.at.is_none() { now } else { self.changed_at + MARKS_DELAY };
        if now < due {
            return Tick::At(due);
        }
        self.pending = true;
        Tick::Run(base, buf.snapshot())
    }

    /// 作り直しを頼めなかった
    pub fn submit_failed(&mut self) {
        self.pending = false;
    }

    /// 作った塊を受け取る（いまの版に合わせて Anchor に載せる）
    pub fn apply(&mut self, buf: &mut Buffer, base: &Arc<str>, snap: Snapshot, marks: Vec<RawMark>) {
        self.pending = false;
        // 作っている間に基準が変わったら捨てる（すぐに作り直す）
        if !self.base.as_ref().is_some_and(|b| Arc::ptr_eq(b, base)) {
            self.at = None;
            return;
        }
        let from = snap.version();
        let log = buf.log();
        let mut items = Vec::with_capacity(marks.len() * 2);
        for m in &marks {
            let (Some(s), Some(t)) =
                (log.transform(m.start, Bias::Left, from), log.transform(m.end, Bias::Right, from))
            else {
                // 編集ログが残っていない（作り直す）
                self.at = None;
                return;
            };
            items.push((s, Bias::Left));
            items.push((t.max(s), Bias::Right));
            // 変わった所の両端に打った文字は、作り直すまで含めない
            for r in &m.new_words {
                let s = log.transform(r.start, Bias::Right, from).unwrap_or(s);
                let t = log.transform(r.end, Bias::Left, from).unwrap_or(s);
                items.push((s, Bias::Right));
                items.push((t.max(s), Bias::Left));
            }
        }
        self.release(buf);
        let set = buf.add_anchor_set();
        let ids = buf.create_anchors(set, &items);
        self.set = Some(set);
        let mut ids = ids.chunks(2).map(|a| (a[0], a[1]));
        let mut pair = || ids.next().expect("塊と語の数だけ作った");
        self.marks = marks
            .into_iter()
            .map(|m| {
                let (start, end) = pair();
                let new_words = m.new_words.iter().map(|_| pair()).collect();
                Mark { kind: m.kind, old: m.old, start, end, old_words: m.old_words, new_words }
            })
            .collect();
        self.at = Some(from);
        drop(snap);
    }

    /// 行の中の変わった所（いまの内容での範囲。前から順に）
    pub fn new_words(&self, buf: &Buffer) -> Vec<Range<usize>> {
        let Some(set) = self.set else { return Vec::new() };
        let mut out: Vec<Range<usize>> = self
            .marks
            .iter()
            .flat_map(|m| &m.new_words)
            .map(|(s, t)| buf.anchor(set, *s)..buf.anchor(set, *t))
            .filter(|r| r.start < r.end)
            .collect();
        out.sort_by_key(|r| r.start);
        out
    }

    /// 基準の行の中の変わった所（行 → 行の先頭からの範囲）
    pub fn old_words(&self) -> HashMap<usize, &[Range<usize>]> {
        let words = self.marks.iter().flat_map(|m| m.old.clone().zip(&m.old_words));
        words.filter(|(_, w)| !w.is_empty()).map(|(l, w)| (l, w.as_slice())).collect()
    }

    /// 塊のいまの行（前から順に）
    pub fn lines(&self, buf: &Buffer) -> Vec<MarkLines> {
        let Some(set) = self.set else { return Vec::new() };
        let len = buf.len_bytes();
        let mut out: Vec<MarkLines> = self
            .marks
            .iter()
            .map(|m| {
                let s = buf.anchor(set, m.start);
                let t = buf.anchor(set, m.end).max(s);
                let first = buf.line_of(s);
                if m.kind == MarkKind::Removed {
                    // 末尾を消したなら、最後の行に印を付ける
                    let at_end = s == len && first > 0 && buf.line_start(first) == s;
                    let after_last = s == len && len > 0 && buf.line_start(first) != s;
                    let l = if at_end { first - 1 } else { first };
                    MarkLines { kind: m.kind, lines: l..l + 1, new: first..first, old: m.old.clone(), after_last }
                } else {
                    let last = buf.line_of(t).max(first);
                    let r = first..last + 1;
                    MarkLines { kind: m.kind, lines: r.clone(), new: r, old: m.old.clone(), after_last: false }
                }
            })
            .collect();
        out.sort_by_key(|m| (m.new.start, m.new.end));
        out
    }
}

/// 塊の先頭の行（続いている塊は 1 つにする。次 / 前の変更へ移るときに使う）
pub(super) fn change_starts(lines: &[MarkLines]) -> Vec<usize> {
    let mut starts: Vec<usize> = Vec::new();
    let mut prev_end = None;
    for m in lines {
        if prev_end != Some(m.lines.start) {
            starts.push(m.lines.start);
        }
        prev_end = Some(m.lines.end);
    }
    starts.dedup();
    starts
}
