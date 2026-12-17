//! git の差分マーカー、ファイルの履歴、blame を、バッファと描画につなぐ（docs/concept-r4.md §5-7。
//! gix で読む処理は [`crate::git`]）。
//!
//! - ファイルを開いたら、裏で HEAD の内容を読む。フォーカスを得たときと、`.git` やファイルのフォルダが
//!   変わったとき（コミット、checkout など）にも読み直す
//! - 差分マーカー: HEAD の内容といまの内容の行の差分を、裏で作る。印は Anchor の上に載せるので、
//!   編集してもずれない。編集が止まって [`MARKS_DELAY`] たったら作り直す
//! - 履歴（`C-x v l`）: `*log 名前*` に新しい順に並べる。`RET` で、そのコミットの変更を差分の画面で見せる
//! - blame（`C-x v g`）: ガターの列に、行ごとのコミット、日付、作者を出す。HEAD の内容の blame を、
//!   差分マーカーの塊を使っていまの行に合わせる（まだコミットしていない行は「未コミット」）

use std::ops::Range;
use std::sync::Arc;
use std::time::{Duration, Instant};

use syake_buffer::{AnchorId, AnchorSetId, Bias, Buffer, Version};
use syake_protocol::msg::face;
use unicode_width::UnicodeWidthStr;

use super::Editor;
use super::diff::DiffKind;
use crate::git::{self, Done, Job, MarkKind, ObjectId};

/// 編集が止まってから、差分マーカーを作り直すまでの時間
pub(super) const MARKS_DELAY: Duration = Duration::from_millis(200);

/// バッファの git の状態
pub(super) struct GitInfo {
    /// 場所（HEAD を読むまでは None）
    pub loc: Option<git::Loc>,
    /// HEAD のコミット（まだコミットが無ければ None）
    pub head: Option<ObjectId>,
    /// HEAD の内容。None なら HEAD に無い（まだ git に入っていない）
    pub base: Option<Arc<str>>,
    /// HEAD の内容を変えた回数（差分のバッファが古いかの判断に使う）
    pub base_gen: u64,
    /// HEAD の内容を読んでいる
    base_pending: bool,
    /// 差分マーカー（Anchor は `set` の中）
    marks: Vec<Mark>,
    set: Option<AnchorSetId>,
    /// 差分マーカーを作った版。None なら、まだ作っていない（すぐに作る）
    marks_at: Option<Version>,
    /// 差分マーカーを作っている
    marks_pending: bool,
    /// 最後に見た版と、それが変わった時刻
    seen: Version,
    changed_at: Instant,
    /// blame の列を出す
    pub blame_on: bool,
    pub blame: Option<Arc<git::Blame>>,
    blame_pending: bool,
}

impl GitInfo {
    fn new(version: Version, now: Instant) -> Self {
        Self {
            loc: None,
            head: None,
            base: None,
            base_gen: 0,
            base_pending: false,
            marks: Vec::new(),
            set: None,
            marks_at: None,
            marks_pending: false,
            seen: version,
            changed_at: now,
            blame_on: false,
            blame: None,
            blame_pending: false,
        }
    }
}

/// 差分マーカーの 1 つ
struct Mark {
    kind: MarkKind,
    /// HEAD での行の範囲
    old: Range<usize>,
    /// 範囲の先頭の行の先頭（Bias::Left）と、最後の行の末尾（Bias::Right。改行を打って増えた行も含める）。
    /// 消しただけなら、どちらも後ろの行の先頭
    start: AnchorId,
    end: AnchorId,
}

/// 描画に使う、差分マーカーの行
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct MarkLines {
    pub kind: MarkKind,
    /// 印を付ける行
    pub lines: Range<usize>,
    /// いまの内容での行の範囲（消しただけなら空）と、HEAD での行の範囲（blame の行を合わせるのに使う）
    pub new: Range<usize>,
    pub old: Range<usize>,
}

/// 印の文字と色
pub(super) fn mark_glyph(kind: MarkKind) -> (&'static str, u8) {
    match kind {
        MarkKind::Added => ("+", face::DIFF_ADDED),
        MarkKind::Changed => ("~", face::DIFF_HUNK),
        MarkKind::Removed => ("-", face::DIFF_REMOVED),
    }
}

/// 履歴のバッファの情報
pub(super) struct LogBuf {
    /// 元のバッファ
    pub source: u32,
    pub entries: Vec<git::LogEntry>,
    /// 最初のコミットの行
    pub first: usize,
    /// 行ごとの色
    pub faces: Vec<u8>,
}

/// blame の列の幅（`abc1234 2026-12-17 作者名   `）
pub(super) const BLAME_WIDTH: usize = 7 + 1 + 10 + 1 + AUTHOR_WIDTH + 1;
const AUTHOR_WIDTH: usize = 10;

/// 表示の幅 `w` に切り詰めて、足りなければ空白で埋める
fn pad(s: &str, w: usize) -> String {
    let mut out = String::new();
    let mut used = 0;
    for c in s.chars() {
        let cw = UnicodeWidthStr::width(c.encode_utf8(&mut [0; 4]) as &str);
        if used + cw > w {
            break;
        }
        out.push(c);
        used += cw;
    }
    out.push_str(&" ".repeat(w - used));
    out
}

/// blame の列の中身（色の番号と）。`None` は HEAD の行に当たらない行、`Some(None)` はまだコミットしていない行
pub(super) fn blame_cell(c: Option<Option<&git::Commit>>) -> (String, u8) {
    match c {
        Some(Some(c)) => (format!("{} {} {} ", c.short(), c.date(), pad(&c.author, AUTHOR_WIDTH)), face::COMMENT),
        Some(None) => (pad("未コミット", BLAME_WIDTH), face::DIFF_ADDED),
        None => (pad("", BLAME_WIDTH), face::NONE),
    }
}

impl Editor {
    // -----------------------------------------------------------------------
    // HEAD の内容
    // -----------------------------------------------------------------------

    /// ファイルのバッファに git の状態を付け、HEAD の内容を読み始める（ファイルを開いたとき、名前を変えて保存したとき）。
    /// git のリポジトリの外なら外す
    pub(super) fn git_attach(&mut self, b: u32) {
        if !self.git.enabled() {
            return;
        }
        let Some(e) = self.bufs.get_mut(&b) else { return };
        let Some(f) = &e.file else { return };
        // 上のフォルダに .git があれば、すぐに列を出す（読み終わってから出すと、本文が横にずれるので）
        let in_repo = f.path.parent().is_some_and(|d| d.ancestors().any(|d| d.join(".git").exists()));
        if let Some(set) = e.git.take().and_then(|g| g.set) {
            e.buf.remove_anchor_set(set);
        }
        if in_repo {
            e.git = Some(GitInfo::new(e.buf.version(), Instant::now()));
            self.git_refresh(b);
        }
    }

    /// HEAD の内容を読み直す
    pub(super) fn git_refresh(&mut self, b: u32) {
        let Some(e) = self.bufs.get_mut(&b) else { return };
        let (Some(f), Some(g)) = (&e.file, &mut e.git) else { return };
        if g.base_pending {
            return;
        }
        let coding = crate::file::Coding { charset: f.format.charset, bom: f.format.bom, eol: Some(f.format.eol) };
        let job = Job::Base { buf: b, path: f.path.clone(), coding };
        g.base_pending = self.git.submit(job).is_ok();
    }

    /// git のリポジトリのファイルの、HEAD の内容をすべて読み直す（フォーカス、ファイルの監視をきっかけに）
    pub fn git_refresh_all(&mut self) {
        let ids: Vec<u32> = self.bufs.iter().filter(|(_, e)| e.git.is_some()).map(|(b, _)| *b).collect();
        for b in ids {
            self.git_refresh(b);
        }
    }

    /// 監視する git のリポジトリのフォルダ
    pub(super) fn git_dirs(&self) -> Vec<std::path::PathBuf> {
        self.bufs.values().filter_map(|e| Some(e.git.as_ref()?.loc.as_ref()?.git_dir.clone())).collect()
    }

    /// HEAD の内容（無ければ、その理由）
    pub(super) fn head_text(&self, b: u32) -> Result<Arc<str>, String> {
        let e = &self.bufs[&b];
        let Some(g) = &e.git else {
            return Err(if e.file.is_some() {
                format!("{} は git のリポジトリの中に無い", e.name)
            } else {
                format!("{} にはファイルが無い", e.name)
            });
        };
        if g.loc.is_none() {
            return Err("git の情報を読んでいる".into());
        }
        if g.head.is_none() {
            return Err("まだコミットが無い".into());
        }
        g.base.clone().ok_or_else(|| format!("{} は HEAD に無い（まだ git に入っていない）", e.name))
    }

    /// HEAD のコミットの短い id
    pub(super) fn head_label(&self, b: u32) -> String {
        let head = self.bufs[&b].git.as_ref().and_then(|g| g.head);
        head.map_or("（無い）".into(), |h| h.to_hex_with_len(7).to_string())
    }

    // -----------------------------------------------------------------------
    // 結果を受け取る
    // -----------------------------------------------------------------------

    /// 裏の処理の結果を受け取る
    pub fn poll_git(&mut self) {
        loop {
            let done = self.git.poll();
            if done.is_empty() {
                break;
            }
            for d in done {
                self.git_done(d);
            }
        }
    }

    fn git_done(&mut self, d: Done) {
        match d {
            Done::Base { buf, path, result } => self.base_done(buf, &path, result),
            Done::Marks { buf, base, snap, marks } => {
                let Some(e) = self.bufs.get_mut(&buf) else { return };
                let Some(g) = &mut e.git else { return };
                g.marks_pending = false;
                // 作っている間に HEAD の内容が変わったら捨てる（すぐに作り直す）
                if !g.base.as_ref().is_some_and(|b| Arc::ptr_eq(b, &base)) {
                    g.marks_at = None;
                    return;
                }
                let from = snap.version();
                let log = e.buf.log();
                let mut items = Vec::with_capacity(marks.len() * 2);
                for m in &marks {
                    let (Some(s), Some(t)) =
                        (log.transform(m.start, Bias::Left, from), log.transform(m.end, Bias::Right, from))
                    else {
                        // 編集ログが残っていない（作り直す）
                        g.marks_at = None;
                        return;
                    };
                    items.push((s, Bias::Left));
                    items.push((t.max(s), Bias::Right));
                }
                if let Some(set) = g.set.take() {
                    e.buf.remove_anchor_set(set);
                }
                let set = e.buf.add_anchor_set();
                let ids = e.buf.create_anchors(set, &items);
                let g = e.git.as_mut().expect("上で確かめた");
                g.set = Some(set);
                g.marks = marks
                    .into_iter()
                    .zip(ids.chunks(2))
                    .map(|(m, a)| Mark { kind: m.kind, old: m.old, start: a[0], end: a[1] })
                    .collect();
                g.marks_at = Some(from);
                drop(snap);
            }
            Done::Log { view, buf, result } => match result {
                Ok(log) => self.show_log(view, buf, log),
                Err(e) => self.echo(view, format!("履歴を読めない: {e}")),
            },
            Done::Show { view, buf, result } => match result {
                Ok(s) => self.show_commit(view, buf, s),
                Err(e) => self.echo(view, format!("コミットの変更を読めない: {e}")),
            },
            Done::Blame { buf, head, result } => {
                let Some(g) = self.bufs.get_mut(&buf).and_then(|e| e.git.as_mut()) else { return };
                g.blame_pending = false;
                match result {
                    Ok(bl) if g.head == Some(head) => g.blame = Some(Arc::new(bl)),
                    // 読んでいる間に HEAD が変わった
                    Ok(_) => self.request_blame(buf),
                    Err(e) => {
                        g.blame_on = false;
                        let name = self.bufs[&buf].name.clone();
                        self.echo_all(format!("{name} の blame を作れない: {e}"));
                    }
                }
            }
        }
    }

    fn base_done(&mut self, b: u32, path: &std::path::Path, result: Result<Option<git::Base>, String>) {
        let Some(e) = self.bufs.get_mut(&b) else { return };
        // 読んでいる間に、名前を変えて保存した
        if e.file.as_ref().is_none_or(|f| f.path != path) {
            if let Some(g) = &mut e.git {
                g.base_pending = false;
            }
            return;
        }
        let Some(g) = &mut e.git else { return };
        g.base_pending = false;
        match result {
            Ok(Some(base)) => {
                let head_changed = g.head != base.head;
                let text_changed = match (&g.base, &base.text) {
                    (Some(a), Some(b)) => **a != **b,
                    (None, None) => false,
                    _ => true,
                };
                let first = g.loc.is_none();
                let watch = g.loc.as_ref().map(|l| &l.git_dir) != Some(&base.loc.git_dir);
                g.loc = Some(base.loc);
                g.head = base.head;
                if text_changed || first {
                    g.base = base.text;
                    g.base_gen += 1;
                    g.marks_at = None;
                }
                if head_changed {
                    g.blame = None;
                    if g.blame_on {
                        self.request_blame(b);
                    }
                }
                if watch {
                    self.update_watch();
                }
            }
            Ok(None) => {
                // リポジトリの外だった（列を外す）
                if let Some(set) = e.git.take().and_then(|g| g.set) {
                    e.buf.remove_anchor_set(set);
                }
            }
            Err(err) => {
                // 読めない。印は出さずに、列は残す（次のきっかけで読み直す）
                let msg = format!("{} の git の情報を読めない: {err}", e.name);
                log!("{msg}");
                self.log_message(&msg);
            }
        }
    }

    // -----------------------------------------------------------------------
    // 差分マーカー
    // -----------------------------------------------------------------------

    /// 差分マーカーを、必要なら作り直す（編集が止まって MARKS_DELAY たったもの）。次に確かめる時刻を返す
    pub fn git_tick(&mut self, now: Instant) -> Option<Instant> {
        let mut next: Option<Instant> = None;
        let mut jobs = Vec::new();
        for (b, e) in self.bufs.iter_mut() {
            let Some(g) = &mut e.git else { continue };
            let v = e.buf.version();
            if v != g.seen {
                (g.seen, g.changed_at) = (v, now);
            }
            if g.marks_pending || g.marks_at == Some(v) {
                continue;
            }
            let Some(base) = g.base.clone() else {
                // HEAD に無い（まだ git に入っていない）。印は出さない
                if let Some(set) = g.set.take() {
                    e.buf.remove_anchor_set(set);
                }
                g.marks.clear();
                g.marks_at = Some(v);
                continue;
            };
            let due = if g.marks_at.is_none() { now } else { g.changed_at + MARKS_DELAY };
            if now < due {
                next = Some(next.map_or(due, |n| n.min(due)));
                continue;
            }
            g.marks_pending = true;
            jobs.push(Job::Marks { buf: *b, base, snap: e.buf.snapshot() });
        }
        for job in jobs {
            let Job::Marks { buf, .. } = &job else { unreachable!() };
            let b = *buf;
            if self.git.submit(job).is_err()
                && let Some(g) = self.bufs.get_mut(&b).and_then(|e| e.git.as_mut())
            {
                g.marks_pending = false;
            }
        }
        next
    }

    /// 差分マーカーの行（前から順に）
    pub(super) fn mark_lines(&self, b: u32) -> Vec<MarkLines> {
        let e = &self.bufs[&b];
        let (Some(g), buf) = (&e.git, &e.buf) else { return Vec::new() };
        let Some(set) = g.set else { return Vec::new() };
        let mut out: Vec<MarkLines> = g
            .marks
            .iter()
            .map(|m| {
                let s = buf.anchor(set, m.start);
                let t = buf.anchor(set, m.end).max(s);
                let first = buf.line_of(s);
                if m.kind == MarkKind::Removed {
                    // 末尾を消したなら、最後の行に印を付ける
                    let at_end = s == buf.len_bytes() && first > 0 && buf.line_start(first) == s;
                    let l = if at_end { first - 1 } else { first };
                    MarkLines { kind: m.kind, lines: l..l + 1, new: first..first, old: m.old.clone() }
                } else {
                    let last = buf.line_of(t).max(first);
                    MarkLines { kind: m.kind, lines: first..last + 1, new: first..last + 1, old: m.old.clone() }
                }
            })
            .collect();
        out.sort_by_key(|m| (m.new.start, m.new.end));
        out
    }

    /// 次（`n` が負なら前）の変更へ（`C-x v ]` / `C-x v [`）
    pub(super) fn vc_change_move(&mut self, id: u32, n: i64) -> Result<(), String> {
        let b = self.views[&id].buf;
        if self.bufs[&b].git.is_none() {
            return Err(format!("{} は git のリポジトリの中に無い", self.bufs[&b].name));
        }
        // 塊の先頭の行（続いている塊は 1 つにする）
        let mut starts: Vec<usize> = Vec::new();
        let mut prev_end = None;
        for m in self.mark_lines(b) {
            if prev_end != Some(m.lines.start) {
                starts.push(m.lines.start);
            }
            prev_end = Some(m.lines.end);
        }
        starts.dedup();
        let cur = self.cur(id).buf.line_of(self.point(id));
        let mut line = cur;
        for _ in 0..n.unsigned_abs() {
            let next = if n >= 0 {
                starts.iter().copied().find(|s| *s > line)
            } else {
                starts.iter().rev().copied().find(|s| *s < line)
            };
            match next {
                Some(s) => line = s,
                None if line == cur => {
                    return Err(if n >= 0 {
                        "これより後に変更は無い".into()
                    } else {
                        "これより前に変更は無い".into()
                    });
                }
                None => break,
            }
        }
        let off = self.cur(id).buf.line_start(line);
        self.set_point(id, off);
        Ok(())
    }

    // -----------------------------------------------------------------------
    // blame
    // -----------------------------------------------------------------------

    /// blame の列を出す / 消す（`C-x v g`）
    pub(super) fn vc_annotate(&mut self, id: u32) -> Result<(), String> {
        let b = self.views[&id].buf;
        self.head_text(b)?;
        let e = self.bufs.get_mut(&b).expect("ある");
        let g = e.git.as_mut().expect("head_text で確かめた");
        g.blame_on = !g.blame_on;
        let name = e.name.clone();
        if !g.blame_on {
            self.echo(id, format!("{name} の blame を消した"));
            return Ok(());
        }
        if g.blame.is_none() {
            self.request_blame(b);
            self.echo(id, format!("{name} の blame を作っている…（C-x v g で消す）"));
        } else {
            self.echo(id, format!("{name} の blame を出した（C-x v g で消す）"));
        }
        Ok(())
    }

    fn request_blame(&mut self, b: u32) {
        let Some(g) = self.bufs.get_mut(&b).and_then(|e| e.git.as_mut()) else { return };
        let (Some(loc), Some(head)) = (&g.loc, g.head) else { return };
        if g.blame_pending {
            return;
        }
        let job = Job::Blame { buf: b, workdir: loc.workdir.clone(), rel: loc.rel.clone(), head };
        g.blame_pending = self.git.submit(job).is_ok();
    }

    /// 描画する行 `lines` の、blame のコミット（まだコミットしていない行は `Some(None)`、HEAD の行に当たらない行
    /// （末尾の改行の後ろ）は None。blame が無ければ空）
    pub(super) fn blame_lines(
        &self,
        b: u32,
        lines: Range<usize>,
        marks: &[MarkLines],
    ) -> Vec<Option<Option<git::Commit>>> {
        let Some(bl) = self.bufs[&b].git.as_ref().and_then(|g| g.blame.as_ref()) else { return Vec::new() };
        let mut out = Vec::with_capacity(lines.len());
        let mut k = 0;
        // いまの行 - HEAD の行
        let mut delta: isize = 0;
        for l in lines {
            while k < marks.len() && marks[k].new.end <= l {
                delta = marks[k].old.end as isize - marks[k].new.end as isize;
                k += 1;
            }
            let uncommitted = marks.get(k).is_some_and(|m| m.new.contains(&l));
            let c = if uncommitted {
                Some(None)
            } else {
                let head_line = (l as isize + delta) as usize;
                bl.lines.get(head_line).map(|i| bl.commits.get(*i as usize).cloned())
            };
            out.push(c);
        }
        out
    }

    // -----------------------------------------------------------------------
    // 履歴
    // -----------------------------------------------------------------------

    /// ファイルの履歴を見せる（`C-x v l`）
    pub(super) fn vc_print_log(&mut self, id: u32) -> Result<(), String> {
        let b = self.log_source(id);
        let e = &self.bufs[&b];
        let g = e.git.as_ref().ok_or_else(|| format!("{} は git のリポジトリの中に無い", e.name))?;
        let loc = g.loc.as_ref().ok_or("git の情報を読んでいる")?;
        g.head.ok_or("まだコミットが無い")?;
        let job = Job::Log { view: id, buf: b, workdir: loc.workdir.clone(), rel: loc.rel.clone() };
        self.git.submit(job)?;
        let name = self.bufs[&b].name.clone();
        self.echo(id, format!("{name} の履歴を読んでいる…"));
        Ok(())
    }

    /// 履歴の元のバッファ（履歴や差分のバッファなら、その元）
    fn log_source(&self, id: u32) -> u32 {
        let e = self.cur(id);
        e.log.as_ref().map(|l| l.source).or_else(|| e.diff.as_ref().map(|d| d.source)).unwrap_or(e.id)
    }

    fn show_log(&mut self, id: u32, source: u32, log: git::Log) {
        if !self.views.contains_key(&id) || !self.bufs.contains_key(&source) {
            return;
        }
        // blame を出していれば、ポイントの行のコミットへ
        let want = (self.views[&id].buf == source)
            .then(|| {
                let l = self.cur(id).buf.line_of(self.point(id));
                let marks = self.mark_lines(source);
                self.blame_lines(source, l..l + 1, &marks).into_iter().next().flatten().flatten().map(|c| c.id)
            })
            .flatten();
        let e = &self.bufs[&source];
        let rel = e.git.as_ref().and_then(|g| g.loc.as_ref()).map_or(e.name.clone(), |l| l.rel.clone());
        let more = if log.truncated { "。多いので途中で打ち切った" } else { "" };
        let header = [
            (format!("{rel} の履歴（新しい順。{} 件{more}）", log.entries.len()), face::DIFF_HEADER),
            ("RET: そのコミットの変更  n / p: 次 / 前  g: 読み直す  q: 戻る".into(), face::COMMENT),
            (String::new(), face::NONE),
        ];
        let mut text: String = header.iter().map(|(t, _)| format!("{t}\n")).collect();
        let mut faces: Vec<u8> = header.iter().map(|(_, f)| *f).collect();
        let first = header.len();
        for en in &log.entries {
            let c = &en.commit;
            let renamed = match &en.parent {
                Some((_, p)) if *p != en.path => format!("（{p} から改名）"),
                _ => String::new(),
            };
            text.push_str(&format!(
                "{} {} {} {}{renamed}\n",
                c.short(),
                c.date(),
                pad(&c.author, AUTHOR_WIDTH),
                c.summary
            ));
            faces.push(face::NONE);
        }
        if log.entries.is_empty() {
            text.push_str("（コミットが無い）\n");
            faces.push(face::COMMENT);
        }
        let at = want.and_then(|w| log.entries.iter().position(|en| en.commit.id == w)).unwrap_or(0);
        let info = LogBuf { source, entries: log.entries, first, faces };
        let name = format!("*log {}*", self.bufs[&source].name);
        let b = match self.bufs.values().find(|x| x.log.as_ref().is_some_and(|l| l.source == source)) {
            Some(x) => x.id,
            None => {
                let b = self.create_buffer(&name, Buffer::new());
                self.bufs.get_mut(&b).expect("作った").read_only = true;
                b
            }
        };
        let x = self.bufs.get_mut(&b).expect("ある");
        let len = x.buf.len_bytes();
        x.buf.edit(0..len, &text);
        x.buf.clear_undo();
        x.buf.set_base();
        x.log = Some(info);
        for v in self.views.values_mut().filter(|v| v.buf == b) {
            v.top = super::render::Top::default();
        }
        self.switch_to(id, b);
        let off = self.cur(id).buf.line_start(first + at);
        self.set_point(id, off);
        self.recenter_if_needed(id, off);
        self.views.get_mut(&id).expect("ある").echo.clear();
    }

    /// 履歴の、ポイントの行のコミットの変更を見せる（履歴のバッファの RET）
    pub(super) fn vc_log_show(&mut self, id: u32) -> Result<(), String> {
        let e = self.cur(id);
        let l = e.log.as_ref().ok_or("履歴のバッファではない")?;
        let line = e.buf.line_of(self.point(id));
        let entry = line.checked_sub(l.first).and_then(|i| l.entries.get(i)).ok_or("コミットの行の上で押す")?;
        let source = l.source;
        let src = self.bufs.get(&source).ok_or("元のバッファは閉じられた")?;
        let (Some(f), Some(loc)) = (&src.file, src.git.as_ref().and_then(|g| g.loc.as_ref())) else {
            return Err("元のバッファの git の情報が無い".into());
        };
        let coding = crate::file::Coding { charset: f.format.charset, bom: f.format.bom, eol: Some(f.format.eol) };
        let job = Job::Show { view: id, buf: source, workdir: loc.workdir.clone(), entry: entry.clone(), coding };
        self.git.submit(job)
    }

    /// 履歴を読み直す（履歴のバッファの g）
    pub(super) fn vc_log_refresh(&mut self, id: u32) -> Result<(), String> {
        self.vc_print_log(id)
    }

    fn show_commit(&mut self, id: u32, source: u32, s: git::Show) {
        if !self.views.contains_key(&id) || !self.bufs.contains_key(&source) {
            return;
        }
        let c = &s.entry.commit;
        let mut header = vec![
            (format!("commit {}", c.id), face::DIFF_HEADER),
            (format!("Author: {}  {}", c.author, c.date()), face::COMMENT),
            (String::new(), face::NONE),
        ];
        for l in s.message.trim_end().lines() {
            header.push((format!("    {l}"), face::NONE));
        }
        header.push((String::new(), face::NONE));
        header.push(("n / p: 次 / 前の変更  q: 戻る".into(), face::COMMENT));
        let old_label = match &s.entry.parent {
            Some((p, path)) => format!("--- {path}（{}）", p.to_hex_with_len(7)),
            None => "--- （無い。最初のコミット）".into(),
        };
        header.push((old_label, face::DIFF_HEADER));
        header.push((format!("+++ {}（{}）", s.entry.path, c.short()), face::DIFF_HEADER));
        self.put_diff(id, source, DiffKind::Commit, header, (&s.old, &s.new), true);
    }

    // -----------------------------------------------------------------------
    // HEAD からの変更
    // -----------------------------------------------------------------------

    /// HEAD からの変更を見せる（`C-x v =`）
    pub(super) fn vc_diff(&mut self, id: u32) -> Result<(), String> {
        self.show_diff(id, DiffKind::Head)
    }
}
