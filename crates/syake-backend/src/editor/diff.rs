//! 差分の画面（docs/concept-r4.md §5-3 の 2、§5-7）。
//!
//! - 「前回見た時点から」の差分（`diff-since-reviewed`）: 確認済みの内容（最初はファイルを開いた時点。
//!   `mark-reviewed` で、いまの内容にする）と、いまのバッファの差分。エージェントが何を変えたかを確かめる
//! - 未保存の変更（`diff-buffer-with-file`）: 基準の内容（最後に読み込んだか保存した時点）との差分
//!
//! - HEAD からの変更（`vc-diff`。§5-7）: git の HEAD の内容と、いまのバッファの差分
//! - コミットの変更（ファイルの履歴から選ぶ。§5-7）: そのコミットで、このファイルをどう変えたか
//!
//! どれも unified diff の形で、読み取り専用のバッファ（`*diff 名前*`）に色を付けて出す。
//! 差分のバッファでは 1 文字のキーが使える（[`super::keymap::DIFF_KEYS`]）。
//! 差分は作った時点のもの。元のバッファが変わったら、モードラインに「古い」と出し、`g` で作り直す。

use std::ops::Range;
use syake_buffer::{Bias, Buffer, Version};
use syake_i18n::tr;
use syake_protocol::msg::face;

use super::Editor;
use crate::merge;
use crate::refine;

/// 変更の前後に見せる行の数（diff -u と同じ）
const CONTEXT: usize = 3;

/// 何と何の差分か
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DiffKind {
    /// 確認済みの内容 → いまの内容
    Reviewed,
    /// 基準の内容（ディスク） → いまの内容
    File,
    /// git の HEAD の内容 → いまの内容
    Head,
    /// undo の履歴の、ある時点の内容 → いまの内容
    Undo(u64),
    /// あるコミットでの変更（作り直すことは無い）
    Commit,
}

/// 差分のバッファの情報
pub(super) struct DiffBuf {
    /// 元のバッファ
    pub source: u32,
    pub kind: DiffKind,
    /// 作ったときの元のバッファの版と、比べた相手の印（確認済みにした回数か、ディスクの内容のハッシュ）
    basis: (Version, u64),
    /// 行ごとの色
    pub faces: Vec<u8>,
    /// 行ごとの、元のバッファでの行と、その行の先頭のオフセット（作ったときの版での）。
    /// 消した行は、その後ろに続く行を指す。`bool` は、行の中の桁をそのまま使えるか（文脈と加えた行）
    targets: Vec<Option<(usize, usize, bool)>>,
    /// 行ごとの、行の中の変わった所（行の先頭の印も含めた、行の先頭から）
    pub words: refine::Words,
    /// 変更の塊の見出し（`@@`）の行
    hunks: Vec<usize>,
    /// 行ごとの、変更の塊の番号（`@@` の行なら、その下のすべて。文脈の行なら空）
    pub changes: Vec<Range<usize>>,
}

/// unified diff の本文（見出しの `---` / `+++` は含めない）
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Unified {
    pub lines: Vec<String>,
    pub faces: Vec<u8>,
    /// 行ごとの、新しい方の行と、桁をそのまま使えるか
    pub targets: Vec<Option<(usize, bool)>>,
    /// 行ごとの、行の中の変わった所（[`DiffBuf::words`]）
    pub words: refine::Words,
    /// `@@` の行
    pub hunks: Vec<usize>,
    /// 行ごとの、変更の塊の番号（[`DiffBuf::changes`]）
    pub changes: Vec<Range<usize>>,
}

/// `\n` で区切った行（`\n` は含めない）と、最後の行に改行があるか
fn split_lines(s: &str) -> (Vec<&str>, bool) {
    let ends_nl = s.is_empty() || s.ends_with('\n');
    let body = s.strip_suffix('\n').unwrap_or(s);
    let lines = if s.is_empty() { Vec::new() } else { body.split('\n').collect() };
    (lines, ends_nl)
}

/// `-3,2` の形（長さが 0 なら、その前の行の番号）
fn range_label(start: usize, len: usize) -> String {
    match len {
        0 => format!("{start},0"),
        1 => format!("{}", start + 1),
        _ => format!("{},{len}", start + 1),
    }
}

/// `old` から `new` への unified diff（前後に `context` 行の文脈を付ける）
pub(super) fn unified(old: &str, new: &str, context: usize) -> Unified {
    let (ol, onl) = split_lines(old);
    let (nl, nnl) = split_lines(new);
    let hunks = merge::line_hunks(old, new);
    let (old_starts, new_starts) = (merge::line_starts(old), merge::line_starts(new));
    let mut u = Unified::default();
    let push = |u: &mut Unified, text: String, f: u8, t: Option<(usize, bool)>, c: Range<usize>| {
        u.lines.push(text);
        u.faces.push(f);
        u.targets.push(t);
        u.changes.push(c);
        u.words.push(Vec::new());
    };
    // 最後の行に改行が無いことを示す（diff と同じく、その行の直後に出す）
    let no_nl = |line: usize, lines: &[&str], ends_nl: bool| !ends_nl && line + 1 == lines.len();
    let no_nl_text = format!("\\ {}", tr!("No newline at end of file"));
    let mut i = 0;
    while i < hunks.len() {
        // 文脈が重なるか接する変更をまとめる
        let mut j = i + 1;
        while j < hunks.len() && hunks[j].0.start - hunks[j - 1].0.end <= 2 * context {
            j += 1;
        }
        let (first, last) = (&hunks[i], &hunks[j - 1]);
        let before = context.min(first.0.start).min(first.1.start);
        let after = context.min(ol.len() - last.0.end).min(nl.len() - last.1.end);
        let (os, oe) = (first.0.start - before, last.0.end + after);
        let (ns, ne) = (first.1.start - before, last.1.end + after);
        // 見出しから飛ぶ先は、最初に変わった行
        let head = format!("@@ -{} +{} @@", range_label(os, oe - os), range_label(ns, ne - ns));
        u.hunks.push(u.lines.len());
        push(&mut u, head, face::DIFF_HUNK, Some((first.1.start, false)), i..j);
        let (mut o, mut n) = (os, ns);
        let context_line = |u: &mut Unified, o: usize, n: usize| {
            push(u, format!(" {}", nl[n]), face::NONE, Some((n, true)), 0..0);
            if no_nl(n, &nl, nnl) || no_nl(o, &ol, onl) {
                push(u, no_nl_text.clone(), face::COMMENT, None, 0..0);
            }
        };
        for (c, h) in (i..j).zip(&hunks[i..j]) {
            while o < h.0.start {
                context_line(&mut u, o, n);
                (o, n) = (o + 1, n + 1);
            }
            let (ow, nw) = refine::refine(
                &old[old_starts[h.0.start]..old_starts[h.0.end]],
                &new[new_starts[h.1.start]..new_starts[h.1.end]],
            );
            // 行の先頭の + と - の分だけ、後ろへ
            let shift = |w: Option<&Vec<Range<usize>>>| -> Vec<Range<usize>> {
                w.into_iter().flatten().map(|r| r.start + 1..r.end + 1).collect()
            };
            for (i, k) in h.0.clone().enumerate() {
                push(&mut u, format!("-{}", ol[k]), face::DIFF_REMOVED, Some((h.1.start, false)), c..c + 1);
                *u.words.last_mut().expect("足した") = shift(ow.get(i));
                if no_nl(k, &ol, onl) {
                    push(&mut u, no_nl_text.clone(), face::COMMENT, None, c..c + 1);
                }
            }
            for (i, k) in h.1.clone().enumerate() {
                push(&mut u, format!("+{}", nl[k]), face::DIFF_ADDED, Some((k, true)), c..c + 1);
                *u.words.last_mut().expect("足した") = shift(nw.get(i));
                if no_nl(k, &nl, nnl) {
                    push(&mut u, no_nl_text.clone(), face::COMMENT, None, c..c + 1);
                }
            }
            (o, n) = (h.0.end, h.1.end);
        }
        while o < oe {
            context_line(&mut u, o, n);
            (o, n) = (o + 1, n + 1);
        }
        debug_assert_eq!(n, ne);
        i = j;
    }
    u
}

impl Editor {
    /// ビュー `id` が表示している差分のバッファ
    fn diff_of(&self, id: u32) -> Option<&DiffBuf> {
        self.cur(id).diff.as_ref()
    }

    /// 差分の元にするバッファ（差分のバッファを表示していれば、その元）
    fn diff_source(&self, id: u32) -> u32 {
        self.diff_of(id).map_or(self.views[&id].buf, |d| d.source)
    }

    /// 比べた相手の印（変わったら差分は古い）
    fn diff_basis(&self, source: u32, kind: DiffKind) -> Option<(Version, u64)> {
        let e = self.bufs.get(&source)?;
        let other = match kind {
            DiffKind::Reviewed => e.reviewed_gen,
            DiffKind::File => e.file.as_ref().and_then(|f| f.disk_hash).unwrap_or(0),
            DiffKind::Head => e.git.as_ref().map_or(0, |g| g.base_gen),
            DiffKind::Undo(n) => n,
            DiffKind::Commit => return Some((0, 0)),
        };
        Some((e.buf.version(), other))
    }

    /// 差分のバッファが古いか（元のバッファが変わった、確認済みにした、保存した、HEAD が変わった、閉じた）
    pub(super) fn diff_is_stale(&self, d: &DiffBuf) -> bool {
        d.kind != DiffKind::Commit && self.diff_basis(d.source, d.kind) != Some(d.basis)
    }

    /// 差分を作って見せる（C-x C-d、diff-buffer-with-file）。変更が無ければ、知らせるだけにする
    pub(super) fn show_diff(&mut self, id: u32, kind: DiffKind) -> Result<(), String> {
        self.show_diff_of(id, self.diff_source(id), kind)
    }

    /// バッファ `source` の差分を、選んでいるウィンドウに見せる
    pub(super) fn show_diff_of(&mut self, id: u32, source: u32, kind: DiffKind) -> Result<(), String> {
        let e = &self.bufs[&source];
        if kind == DiffKind::File && e.file.is_none() {
            return Err(tr!("{name} is not visiting a file", name = e.name));
        }
        // プログラムが作り直すバッファ（*Buffer List* など）の差分は、見ても仕方がない
        if kind == DiffKind::Reviewed && e.file.is_none() && e.read_only {
            return Err(tr!(
                "Changes are not shown in {name} (it is a read-only buffer without a file)",
                name = e.name
            ));
        }
        if kind == DiffKind::Head {
            self.head_text(source)?;
        }
        let changed = match kind {
            DiffKind::Reviewed => e.buf.differs_from_reviewed(),
            DiffKind::File => e.buf.is_modified(),
            DiffKind::Head => *self.head_text(source)? != *e.buf.text(),
            DiffKind::Undo(n) => undo_text(e, n)? != e.buf.text(),
            DiffKind::Commit => true,
        };
        let from_source = self.diff_of(id).is_none_or(|d| d.kind != kind);
        if !changed && from_source {
            let msg = match kind {
                DiffKind::Reviewed => tr!(
                    "{name} has not changed since it was last viewed ({when})",
                    name = e.name,
                    when = reviewed_label(e)
                ),
                DiffKind::File => tr!("{name} has no unsaved changes", name = e.name),
                DiffKind::Undo(_) => tr!("{name} is the same as in that state", name = e.name),
                _ => tr!("{name} has not changed from HEAD ({head})", name = e.name, head = self.head_label(source)),
            };
            return Err(msg);
        }
        self.fill_diff(id, source, kind, from_source);
        Ok(())
    }

    /// 差分のバッファを作り直して（無ければ作って）表示する。`first` なら最初の変更へ動く
    fn fill_diff(&mut self, id: u32, source: u32, kind: DiffKind, first: bool) {
        let e = &self.bufs[&source];
        let new = e.buf.text();
        let (old, title, from, to) = match kind {
            DiffKind::Reviewed => (
                e.buf.reviewed_text(),
                tr!("{name}: changes since it was last viewed ({when})", name = e.name, when = reviewed_label(e)),
                tr!("Reviewed"),
                tr!("Now"),
            ),
            DiffKind::File => {
                (e.buf.base_text(), tr!("{name}: unsaved changes", name = e.name), tr!("Disk"), tr!("Buffer"))
            }
            DiffKind::Undo(n) => {
                let when = undo_label(e, n);
                (
                    undo_text(e, n).unwrap_or_default(),
                    tr!("{name}: changes from an earlier state ({when})", name = e.name, when),
                    when,
                    tr!("Now"),
                )
            }
            DiffKind::Head | DiffKind::Commit => {
                let head = self.head_label(source);
                let old = self.head_text(source).map(|t| t.to_string()).unwrap_or_default();
                (
                    old,
                    tr!("{name}: changes from HEAD ({head})", name = e.name, head),
                    format!("HEAD {head}"),
                    tr!("Now"),
                )
            }
        };
        let label = e.file.as_ref().map_or(e.name.clone(), |f| self.show_path(&f.path));
        let help = match kind {
            DiffKind::Reviewed => {
                tr!(
                    "n / p: next / previous change  RET: go there  u: undo it  r: mark as reviewed  g: refresh  q: quit"
                )
            }
            _ => tr!("n / p: next / previous change  RET: go there  u: undo it  g: refresh  q: quit"),
        };
        let header = vec![
            (title, face::DIFF_HEADER),
            (help, face::COMMENT),
            (tr!("--- {label} ({when})", label, when = from), face::DIFF_HEADER),
            (tr!("+++ {label} ({when})", label, when = to), face::DIFF_HEADER),
        ];
        self.put_diff(id, source, kind, header, (&old, &new), first);
    }

    /// 差分のバッファに、見出し `header` と、`texts`（前、後）の差分を入れて表示する。`first` なら最初の変更へ動く。
    /// コミットの差分のほかは、後の内容は元のバッファのいまの内容（RET で飛べる）
    pub(super) fn put_diff(
        &mut self,
        id: u32,
        source: u32,
        kind: DiffKind,
        header: Vec<(String, u8)>,
        (old, new): (&str, &str),
        first: bool,
    ) {
        let u = unified(old, new, CONTEXT);
        let skip = header.len();
        let mut text: String = header.iter().map(|(t, _)| format!("{t}\n")).collect();
        let mut faces: Vec<u8> = header.iter().map(|(_, f)| *f).collect();
        let mut targets = vec![None; skip];
        let mut changes = vec![0..0; skip];
        changes.extend(u.changes.iter().cloned());
        let mut words = vec![Vec::new(); skip];
        words.extend(u.words.iter().cloned());
        if u.lines.is_empty() {
            text.push_str(&tr!("(no changes)\n"));
            faces.push(face::COMMENT);
            targets.push(None);
        }
        // 飛ぶ先は、行の先頭のオフセットも覚える（元のバッファが変わっても、編集ログで追える）
        let starts: Vec<usize> = std::iter::once(0).chain(new.match_indices('\n').map(|(i, _)| i + 1)).collect();
        let jump = kind != DiffKind::Commit;
        for (k, line) in u.lines.iter().enumerate() {
            text.push_str(line);
            text.push('\n');
            faces.push(u.faces[k]);
            targets.push(u.targets[k].filter(|_| jump).map(|(l, keep)| (l, starts[l.min(starts.len() - 1)], keep)));
        }
        let hunks = u.hunks.iter().map(|h| h + skip).collect::<Vec<_>>();
        let basis = self.diff_basis(source, kind).expect("ある");
        let info = DiffBuf { source, kind, basis, faces, words, targets, hunks, changes };

        let name = format!("*diff {}*", self.bufs[&source].name);
        let b = match self.bufs.values().find(|x| x.diff.as_ref().is_some_and(|d| d.source == source)) {
            Some(x) => x.id,
            None => {
                let b = self.create_buffer(&name, Buffer::new());
                self.bufs.get_mut(&b).expect("作った").read_only = true;
                b
            }
        };
        // 作り直すときは、同じ行に留まる
        let keep_line = (self.views[&id].buf == b).then(|| self.buf_line(id));
        let x = self.bufs.get_mut(&b).expect("ある");
        let len = x.buf.len_bytes();
        x.buf.edit(0..len, &text);
        x.buf.clear_undo();
        x.buf.set_base();
        let first_hunk = info.hunks.first().copied();
        x.diff = Some(info);
        // 中身を入れ替えたので、このバッファを表示しているビューの表示位置は使えない
        for v in self.views.values_mut() {
            v.reset_top_for(b);
        }
        self.switch_to(id, b);
        let line = match (first, keep_line) {
            (false, Some(l)) => l,
            _ => first_hunk.unwrap_or(0),
        };
        let b = &self.cur(id).buf;
        let off = b.line_start(line.min(b.line_count() - 1));
        self.set_point(id, off);
        self.recenter_if_needed(id, off);
    }

    /// ポイントの行
    fn buf_line(&self, id: u32) -> usize {
        self.cur(id).buf.line_of(self.point(id))
    }

    /// 差分のバッファを作り直す（g）
    pub(super) fn refresh_diff(&mut self, id: u32) -> Result<(), String> {
        let d = self.diff_of(id).ok_or_else(|| tr!("Not a diff buffer"))?;
        let (source, kind) = (d.source, d.kind);
        if kind == DiffKind::Commit {
            return Err(tr!("The diff of a commit never changes, so it is not refreshed"));
        }
        if !self.bufs.contains_key(&source) {
            return Err(tr!("The original buffer was killed"));
        }
        if kind == DiffKind::Head {
            self.head_text(source)?;
        }
        if let DiffKind::Undo(n) = kind {
            undo_text(&self.bufs[&source], n)?;
        }
        self.fill_diff(id, source, kind, false);
        Ok(())
    }

    /// 次（`n` が負なら前）の変更の塊の見出しへ
    pub(super) fn diff_hunk_move(&mut self, id: u32, n: i64) -> Result<(), String> {
        let d = self.diff_of(id).ok_or_else(|| tr!("Not a diff buffer"))?;
        let cur = self.buf_line(id);
        let mut line = cur;
        for _ in 0..n.unsigned_abs() {
            let next = if n >= 0 {
                d.hunks.iter().copied().find(|h| *h > line)
            } else {
                d.hunks.iter().rev().copied().find(|h| *h < line)
            };
            match next {
                Some(h) => line = h,
                None if line == cur => {
                    return Err(if n >= 0 { tr!("No more changes below") } else { tr!("No more changes above") });
                }
                None => break,
            }
        }
        let off = self.cur(id).buf.line_start(line);
        self.set_point(id, off);
        Ok(())
    }

    /// 差分の行の、元のバッファの位置へ（RET）
    pub(super) fn diff_goto_source(&mut self, id: u32) -> Result<(), String> {
        let d = self.diff_of(id).ok_or_else(|| tr!("Not a diff buffer"))?;
        let line = self.buf_line(id);
        if d.kind == DiffKind::Commit {
            return Err(tr!("Cannot go to the original buffer from the diff of a commit"));
        }
        let Some((src_line, start, keep)) = d.targets.get(line).copied().flatten() else {
            return Err(tr!("Not on a line of a change"));
        };
        let source = d.source;
        let version = d.basis.0;
        // 行の中の桁（先頭の 1 文字の印を除く）
        let b = &self.cur(id).buf;
        let col = if keep { self.point(id).saturating_sub(b.line_start(line) + 1) } else { 0 };
        let Some(e) = self.bufs.get(&source) else { return Err(tr!("The original buffer was killed")) };
        let sb = &e.buf;
        let line_start = match sb.log().transform(start, Bias::Left, version) {
            Some(off) => sb.line_start(sb.line_of(off)),
            None => sb.line_start(src_line.min(sb.line_count() - 1)),
        };
        let l = sb.line_of(line_start);
        let mut off = (line_start + col).min(sb.line_end(l));
        while !sb.is_char_boundary(off) {
            off -= 1;
        }
        self.switch_to(id, source);
        self.set_point(id, off);
        self.recenter_if_needed(id, off);
        Ok(())
    }

    /// いまの内容を確認済みにする（差分のバッファなら、その元を。差分のバッファは作り直す）
    pub(super) fn mark_reviewed(&mut self, id: u32) {
        if self.diff_of(id).is_some_and(|d| d.kind == DiffKind::Commit) {
            self.echo(id, tr!("The diff of a commit cannot be marked as reviewed"));
            return;
        }
        let source = self.diff_source(id);
        let e = self.bufs.get_mut(&source).expect("生きている");
        e.buf.set_reviewed();
        e.reviewed_at = Some(crate::autosave::now_ms());
        e.reviewed_gen += 1;
        e.unreviewed_external = false;
        let name = e.name.clone();
        if self.diff_of(id).is_some() {
            let _ = self.refresh_diff(id);
        }
        self.echo(id, tr!("Marked {name} as reviewed", name));
    }

    /// 前のバッファに戻る（q）。履歴のバッファからは、元のバッファへ戻る
    /// （履歴 → コミットの差分 → q → 履歴 → q で、差分に戻らないように）
    pub(super) fn quit_window(&mut self, id: u32) {
        // ほかのウィンドウに出すために分けたウィンドウなら、ウィンドウごと消す（emacs の quit-restore）
        if self.quit_popped_window(id) {
            return;
        }
        let cur = self.views[&id].buf;
        let source = self.bufs[&cur].log.as_ref().map(|l| l.source).filter(|s| self.bufs.contains_key(s));
        if let Some(b) = source.or_else(|| self.other_buffer(id, cur)) {
            self.switch_to(id, b);
        }
    }
}

/// undo の履歴の、時点 `n` の内容
pub(super) fn undo_text(e: &super::BufEntry, n: u64) -> Result<String, String> {
    e.buf.undo_text(n).ok_or_else(|| tr!("That state is no longer in the undo history of {name}", name = e.name))
}

/// undo の履歴の、時点 `n` の時刻
fn undo_label(e: &super::BufEntry, n: u64) -> String {
    match e.buf.undo_time(n) {
        None | Some(0) => tr!("the beginning"),
        Some(ms) => crate::autosave::clock(ms),
    }
}

/// いつ確認済みにしたか（`開いた時点` / `3 分前`）
pub(super) fn reviewed_label(e: &super::BufEntry) -> String {
    match e.reviewed_at {
        None => tr!("when opened"),
        Some(ms) => tr!("reviewed {ago}", ago = crate::autosave::ago(ms)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(u: &Unified) -> Vec<&str> {
        u.lines.iter().map(String::as_str).collect()
    }

    #[test]
    fn 変更の前後に文脈を付ける() {
        let old = "1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n";
        let new = "1\n2\n3\n4\nfive\n6\n7\n8\n9\n10\n";
        let u = unified(old, new, 3);
        assert_eq!(lines(&u), ["@@ -2,7 +2,7 @@", " 2", " 3", " 4", "-5", "+five", " 6", " 7", " 8"]);
        assert_eq!(u.hunks, [0]);
        assert_eq!(u.faces[4], face::DIFF_REMOVED);
        assert_eq!(u.faces[5], face::DIFF_ADDED);
        assert_eq!(u.targets[0], Some((4, false)), "見出しは最初に変わった行へ");
        assert_eq!(u.targets[1], Some((1, true)));
        assert_eq!(u.targets[4], Some((4, false)), "消した行は、その位置の行へ（桁は使わない）");
        assert_eq!(u.targets[5], Some((4, true)));
    }

    #[test]
    fn 近い変更は_1_つの塊にまとめ_遠ければ分ける() {
        // 行 a と b を置き換えた 20 行
        let text = |a: usize, b: usize| -> String {
            (1..=20).map(|i| if i == a || i == b { "x\n".to_string() } else { format!("{i}\n") }).collect()
        };
        let old = text(0, 0);
        assert_eq!(unified(&old, &text(3, 8), 3).hunks.len(), 1, "間が 4 行（文脈 3 行の 2 倍以内）");
        let far = text(3, 15);
        let u = unified(&old, &far, 3);
        assert_eq!(u.hunks.len(), 2);
        assert_eq!(u.lines[u.hunks[1]], "@@ -12,7 +12,7 @@");
    }

    #[test]
    fn 先頭と末尾_空のファイル_改行の無い末尾() {
        crate::test_ja();
        assert_eq!(lines(&unified("", "a\n", 3)), ["@@ -0,0 +1 @@", "+a"]);
        assert_eq!(lines(&unified("a\nb\n", "", 3)), ["@@ -1,2 +0,0 @@", "-a", "-b"]);
        assert_eq!(lines(&unified("a\nb\n", "a\nb\nc\n", 3)), ["@@ -1,2 +1,3 @@", " a", " b", "+c"]);
        assert_eq!(
            lines(&unified("a\nb", "a\nb\n", 3)),
            ["@@ -1,2 +1,2 @@", " a", "-b", "\\ ファイルの末尾に改行が無い", "+b"]
        );
        assert!(unified("same\n", "same\n", 3).lines.is_empty());
        // 末尾に行を加えたので、消した行は、その後ろ（末尾）を指す
        let u = unified("a\n", "", 3);
        assert_eq!(u.targets[1], Some((0, false)));
    }
}
