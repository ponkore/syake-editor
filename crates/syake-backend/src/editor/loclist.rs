//! 場所の一覧のバッファ（`*xref*` と、診断の一覧。emacs の xref と flymake の一覧に合わせる）。
//!
//! - `*xref*`: 参照（M-?）や定義の一覧を、ファイルごとにまとめて残す。C-u M-? で直接、ミニバッファで選んでいる途中なら
//!   C-c C-o で、このバッファに出す（consult と embark-export を使う emacs と同じ）
//! - 診断の一覧: `M-x flymake-show-buffer-diagnostics` でいまのバッファの、`M-x flymake-show-project-diagnostics` で
//!   LSP をつないでいるすべてのバッファの診断を出す。g で作り直す
//! - `*search*`: プロジェクト全体の検索の結果（C-x p g。[`super::psearch`]）。g で探し直す
//! - キー: RET でその場所へ移る（ほかのウィンドウで。ウィンドウが 1 つなら分ける）。C-o はほかのウィンドウに見せるだけ。
//!   n / p で次（前）の項目へ移り、その場所をほかのウィンドウに見せる。q で閉じる（前のバッファに戻す）
//! - 一覧の位置は、作ったときの行と桁（後から編集すると、ずれることがある。診断は g で作り直す）

use std::collections::{BTreeMap, HashSet};
use std::ops::Range;
use std::path::PathBuf;
use syake_i18n::tr;

use syake_buffer::Buffer;
use syake_protocol::msg::{Attr, face, style};

use super::Editor;
use super::lsp::ServerKey;
use super::xref::Loc;
use crate::grep;

/// 一覧の出どころ（g で作り直すため）
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Source {
    Xref,
    /// 診断（バッファ。None ならすべて）
    Diagnostics(Option<u32>),
    /// プロジェクト全体の検索
    Search(Box<super::psearch::Query>),
}

/// 一覧のバッファの状態
pub(super) struct LocList {
    /// 行ごとの項目（見出しの行は None）
    rows: Vec<Option<usize>>,
    locs: Vec<Loc>,
    /// 項目ごとの、一致の範囲（項目の文字の中）
    marks: Vec<Vec<Range<usize>>>,
    /// 項目ごとの置き換え（置き換えを確かめている間だけ）。項目は、変更前と変更後の 2 行になる
    changes: Vec<Option<Change>>,
    /// 項目ごとの、一致の数と、行のハッシュ（検索の結果だけ）
    found: Vec<Option<(usize, u64)>>,
    /// 置き換えないことにした項目と、置き換えた項目
    off: HashSet<usize>,
    done: HashSet<usize>,
    /// 見出し（一覧の題）の行の数
    head: usize,
    /// 移るときにつなぐサーバー（定義や参照）と、桁の数え方
    key: Option<ServerKey>,
    utf8: bool,
    source: Source,
}

/// 一覧の 1 項目（見せる文字と場所）
pub(super) struct Entry {
    pub loc: Loc,
    /// ファイルの見出しに出すパス
    pub file: String,
    /// 項目の行に出す文字
    pub text: String,
    /// 目立たせる範囲（`text` の中。検索の一致）
    pub marks: Vec<Range<usize>>,
    /// 一致の数と、行のハッシュ（検索の結果だけ）
    pub found: Option<(usize, u64)>,
    /// 置き換え
    pub change: Option<Change>,
}

/// 項目の置き換え
pub(super) struct Change {
    /// 変更後の行に出す文字と、置き換えた所
    pub text: String,
    pub marks: Vec<Range<usize>>,
    pub line: grep::Change,
}

/// 置き換える 1 項目
pub(super) struct Planned {
    pub item: usize,
    pub loc: Loc,
    pub hash: u64,
    pub edits: Vec<(Range<usize>, String)>,
}

/// 項目の行の字下げと、置き換えないことにした印、置き換えた印（どれも同じ長さ）
const INDENT: &str = "  ";
const OFF: &str = "x ";
const DONE: &str = "+ ";

impl LocList {
    /// 検索の結果なら、探したもの
    pub(super) fn query(&self) -> Option<&super::psearch::Query> {
        match &self.source {
            Source::Search(q) => Some(q),
            _ => None,
        }
    }

    /// 行 `lines` に付ける色（ファイルの見出しと一致）
    pub(super) fn faces(&self, b: &Buffer, lines: Range<usize>) -> Vec<(Range<usize>, u8, u8, Option<Attr>)> {
        let mut out = Vec::new();
        let on = |start: usize, marks: &[Range<usize>], f: u8, st: u8, out: &mut Vec<_>| {
            let at = start + INDENT.len();
            out.extend(marks.iter().map(|r| (at + r.start..at + r.end, f, st, None)));
        };
        for line in lines.start.max(self.head)..lines.end.min(self.rows.len()) {
            let start = b.line_start(line);
            match self.rows[line] {
                None => out.push((start..b.line_start(line + 1), face::HEADING, 0, None)),
                Some(i) if self.off.contains(&i) => out.push((start..b.line_end(line), 0, style::DIM, None)),
                // 置き換えたものは、変更前の行だけを薄くする
                Some(i) if self.done.contains(&i) && !self.is_after(line) => {
                    out.push((start..b.line_end(line), 0, style::DIM, None))
                }
                Some(i) => match &self.changes[i] {
                    None => on(start, &self.marks[i], 0, style::LAZY, &mut out),
                    Some(c) if self.is_after(line) => on(start, &c.marks, face::DIFF_ADDED, 0, &mut out),
                    Some(_) => on(start, &self.marks[i], face::DIFF_REMOVED, 0, &mut out),
                },
            }
        }
        out
    }

    /// この行の項目
    pub(super) fn item_at(&self, line: usize) -> Option<usize> {
        self.rows.get(line).copied().flatten()
    }

    /// 項目の 2 行目（変更後）か
    fn is_after(&self, line: usize) -> bool {
        line > 0 && self.rows[line].is_some() && self.rows[line - 1] == self.rows[line]
    }

    /// まだ置き換えていない（外してもいない）項目か
    fn pending(&self, i: usize) -> bool {
        !self.off.contains(&i) && !self.done.contains(&i)
    }

    /// 行 `from` 以降の、これから置き換える項目（一覧の順に）
    pub(super) fn planned(&self, from: usize) -> Vec<Planned> {
        let mut items: Vec<usize> = self.rows.iter().skip(from).flatten().copied().collect();
        items.dedup();
        items
            .into_iter()
            .filter(|&i| self.pending(i))
            .filter_map(|i| {
                let edits = self.changes[i].as_ref()?.line.edits.clone();
                Some(Planned { item: i, loc: self.locs[i].clone(), hash: self.found[i]?.1, edits })
            })
            .collect()
    }

    /// これから置き換える数と、一致の数
    pub(super) fn plan_count(&self) -> (usize, usize) {
        let n = |i: usize| self.found[i].map_or(0, |f| f.0);
        let all = 0..self.locs.len();
        (all.clone().filter(|&i| self.pending(i)).map(n).sum(), all.map(n).sum())
    }

    /// すべて置き換えた（外したものは除く）
    pub(super) fn finished(&self) -> bool {
        !self.done.is_empty() && (0..self.locs.len()).all(|i| !self.pending(i))
    }

    /// 作り直しても、置き換えないことにした項目を保つための印（ファイルと行の中身）
    fn off_keys(&self) -> HashSet<(PathBuf, u64)> {
        self.off.iter().filter_map(|&i| Some((self.locs[i].path.clone(), self.found[i]?.1))).collect()
    }
}

/// ファイルごとにまとめた一覧の本文と、行ごとの項目
fn layout(title: &str, entries: &[Entry]) -> (String, Vec<Option<usize>>) {
    let mut groups: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    let mut order = Vec::new();
    for (i, e) in entries.iter().enumerate() {
        let g = groups.entry(&e.file).or_default();
        if g.is_empty() {
            order.push(e.file.as_str());
        }
        g.push(i);
    }
    let mut text = format!("{title}\n");
    let mut rows = vec![None; title.split('\n').count()];
    for f in order {
        text.push_str(f);
        text.push('\n');
        rows.push(None);
        for &i in &groups[f] {
            text.push_str(INDENT);
            text.push_str(&entries[i].text);
            text.push('\n');
            rows.push(Some(i));
            if let Some(c) = &entries[i].change {
                text.push_str(INDENT);
                text.push_str(&c.text);
                text.push('\n');
                rows.push(Some(i));
            }
        }
    }
    (text, rows)
}

impl Editor {
    /// 一覧のバッファ `name` を作り（あれば入れ替え）、ほかのウィンドウに出して選ぶ
    #[allow(clippy::too_many_arguments)]
    pub(super) fn show_loclist(
        &mut self,
        id: u32,
        name: &str,
        title: &str,
        entries: Vec<Entry>,
        key: Option<ServerKey>,
        utf8: bool,
        source: Source,
    ) {
        let here = self.views[&id].buf;
        if self.bufs[&here].name != name {
            self.pop_to_other_window(id);
        }
        let b = self.fill_loclist(name, title, entries, key, utf8, source);
        self.switch_to(id, b);
        self.set_point(id, 0);
        let first = self.bufs[&b].locs.as_ref().and_then(|l| l.rows.iter().position(Option::is_some));
        if let Some(l) = first {
            let p = self.buf(id).line_start(l);
            self.set_point(id, p);
        }
    }

    /// 一覧のバッファ `name` の中身を作る（画面には出さない）
    fn fill_loclist(
        &mut self,
        name: &str,
        title: &str,
        entries: Vec<Entry>,
        key: Option<ServerKey>,
        utf8: bool,
        source: Source,
    ) -> u32 {
        let (text, rows) = layout(title, &entries);
        let b = self.fill_text(name, &text);
        let (mut locs, mut marks, mut found, mut changes) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for e in entries {
            locs.push(e.loc);
            marks.push(e.marks);
            found.push(e.found);
            changes.push(e.change);
        }
        let head = title.split('\n').count();
        let (off, done) = Default::default();
        let l = LocList { rows, locs, marks, changes, found, off, done, head, key, utf8, source };
        self.bufs.get_mut(&b).expect("作った").locs = Some(l);
        b
    }

    /// 一覧のバッファ `name` を作り直す。出しているウィンドウでは、ポイントを同じ場所の項目に置く
    /// （無ければ同じ行）。置き換えないことにした項目も保つ
    pub(super) fn refill_loclist(&mut self, name: &str, title: &str, entries: Vec<Entry>, source: Source) {
        let old = self.buffer_by_name(name);
        let shown: Vec<(u32, usize, Option<Loc>)> = self
            .views
            .keys()
            .copied()
            .filter(|v| Some(self.views[v].buf) == old)
            .map(|v| (v, self.buf(v).line_of(self.point(v)), self.loc_at_point(v).map(|l| l.0)))
            .collect();
        let off = old.and_then(|b| self.bufs[&b].locs.as_ref()).map(LocList::off_keys).unwrap_or_default();
        let b = self.fill_loclist(name, title, entries, None, true, source);
        let l = self.bufs[&b].locs.as_ref().expect("作った");
        let hash = |i: usize| l.found[i].map(|f| f.1);
        let keep = (0..l.locs.len()).filter(|&i| hash(i).is_some_and(|h| off.contains(&(l.locs[i].path.clone(), h))));
        let keep: Vec<usize> = if off.is_empty() { Vec::new() } else { keep.collect() };
        self.loc_set_off(b, &keep, true);
        for (v, line, loc) in shown {
            let l = self.bufs[&b].locs.as_ref().expect("作った");
            let same = |i: usize| loc.as_ref().is_some_and(|o| o.path == l.locs[i].path && o.line == l.locs[i].line);
            let line = l.rows.iter().position(|r| r.is_some_and(same)).unwrap_or(line);
            let buf = self.buf(v);
            let p = buf.line_start(line.min(buf.line_count() - 1));
            self.set_point(v, p);
        }
    }

    /// 項目を、置き換えないことにする（`off`）か、戻す
    fn loc_set_off(&mut self, b: u32, items: &[usize], off: bool) {
        let Some(l) = self.bufs.get_mut(&b).and_then(|e| e.locs.as_mut()) else { return };
        if off {
            l.off.extend(items);
        } else {
            for i in items {
                l.off.remove(i);
            }
        }
        self.loc_mark(b, items, if off { OFF } else { INDENT });
    }

    /// 項目を、置き換えたことにする。`added` は、増えた行（パス、元の行、増えた数）
    pub(super) fn loc_set_done(&mut self, b: u32, items: &[usize], added: &[(PathBuf, u32, u32)]) {
        let Some(l) = self.bufs.get_mut(&b).and_then(|e| e.locs.as_mut()) else { return };
        l.done.extend(items);
        if !added.is_empty() {
            for loc in &mut l.locs {
                let n: u32 = added.iter().filter(|(p, line, _)| *p == loc.path && *line < loc.line).map(|a| a.2).sum();
                loc.line += n;
            }
        }
        self.loc_mark(b, items, DONE);
    }

    /// 項目の行の頭に印を付ける
    fn loc_mark(&mut self, b: u32, items: &[usize], mark: &str) {
        let e = self.bufs.get_mut(&b).expect("呼んだ側で確かめた");
        let Some(l) = e.locs.as_ref() else { return };
        let items: HashSet<usize> = items.iter().copied().collect();
        for (line, _) in l.rows.iter().enumerate().filter(|(_, r)| r.is_some_and(|i| items.contains(&i))) {
            let at = e.buf.line_start(line);
            e.buf.edit(at..at + INDENT.len(), mark);
        }
        e.buf.clear_undo();
        e.buf.set_base();
    }

    /// d: この行の項目（ファイルの見出しなら、そのファイルのすべて）を、置き換えないことにするか、戻す。次の項目へ移る。
    /// 検索の結果の一覧でも使える（r で置き換えを始めたときに引き継ぐ）
    pub(super) fn loc_toggle(&mut self, id: u32) -> Result<(), String> {
        let b = self.views[&id].buf;
        let line = self.buf(id).line_of(self.point(id));
        let l = self.bufs[&b].locs.as_ref().filter(|l| l.query().is_some());
        let l = l.ok_or_else(|| tr!("Not a list of matches"))?;
        let planning = l.query().is_some_and(|q| q.to.is_some());
        let (mut items, next): (Vec<usize>, _) = match l.rows.get(line) {
            Some(Some(i)) => (vec![*i], (line..l.rows.len()).find(|&r| l.rows[r] != Some(*i))),
            Some(None) if line >= l.head => {
                let end = (line + 1..l.rows.len()).find(|&r| l.rows[r].is_none());
                (l.rows[line + 1..end.unwrap_or(l.rows.len())].iter().flatten().copied().collect(), end)
            }
            _ => return Err(tr!("No item on this line")),
        };
        items.retain(|i| !l.done.contains(i));
        if items.is_empty() {
            return Err(tr!("Already replaced (C-/ in the file undoes it)"));
        }
        // 1 つでも置き換えるものがあれば外し、すべて外してあれば戻す
        let off = items.iter().any(|i| !l.off.contains(i));
        self.loc_set_off(b, &items, off);
        if let Some(r) = next {
            let p = self.buf(id).line_start(r);
            self.set_point(id, p);
        }
        let (n, total) = self.bufs[&b].locs.as_ref().expect("上で確かめた").plan_count();
        let msg = if planning {
            tr!("{n} of {total} places will be replaced", n, total)
        } else {
            tr!("{n} of {total} places will be replaced (r starts replacing)", n, total)
        };
        self.echo(id, msg);
        Ok(())
    }

    /// 行 `from` 以降の、これから置き換える項目へ移り、その場所をほかのウィンドウに見せる。無ければ何もしない
    pub(super) fn loc_next_pending(&mut self, id: u32, from: usize) {
        let Some(l) = &self.cur(id).locs else { return };
        let next = (from..l.rows.len()).find(|&r| l.rows[r].is_some_and(|i| l.pending(i)));
        if let Some(r) = next {
            let p = self.buf(id).line_start(r);
            self.set_point(id, p);
            // 見せられなくても（ウィンドウが小さいなど）、置き換えは続けられる
            let _ = self.loc_goto(id, false);
        }
    }

    /// ポイントの行の項目（場所、つなぐサーバー、桁の数え方）
    fn loc_at_point(&self, id: u32) -> Option<(Loc, Option<ServerKey>, bool)> {
        let e = self.cur(id);
        let l = e.locs.as_ref()?;
        let line = e.buf.line_of(self.point(id));
        let i = (*l.rows.get(line)?)?;
        Some((l.locs[i].clone(), l.key.clone(), l.utf8))
    }

    /// RET（`select` なら移ったウィンドウを選ぶ）/ C-o（見せるだけ）
    pub(super) fn loc_goto(&mut self, id: u32, select: bool) -> Result<(), String> {
        let (loc, key, utf8) = self.loc_at_point(id).ok_or_else(|| tr!("No location on this line"))?;
        if select {
            self.pop_to_other_window(id);
            let p = self.point(id);
            let b = self.views[&id].buf;
            self.xref_push_at(id, b, p);
            self.goto_loc(id, key.as_ref(), utf8, &loc)
        } else {
            let mut r = Ok(());
            if self.views[&id].wins.others.is_empty() && self.split_window(id, false).is_err() {
                return Err(tr!("The window is too small to show it"));
            }
            self.with_other_window(id, |ed, id| r = ed.goto_loc(id, key.as_ref(), utf8, &loc));
            r
        }
    }

    /// n / p: 次（前）の項目へ移り、その場所をほかのウィンドウに見せる
    pub(super) fn loc_next(&mut self, id: u32, n: i64) -> Result<(), String> {
        let e = self.cur(id);
        let Some(l) = &e.locs else { return Err(tr!("Not a list of locations")) };
        let mut line = e.buf.line_of(self.point(id));
        for _ in 0..n.unsigned_abs() {
            // 項目の最初の行へ移る（変更後の行には止まらない）
            let cur = l.rows.get(line).copied().flatten();
            let ok = |r: usize| l.rows[r].is_some() && l.rows[r] != cur && !l.is_after(r);
            let next =
                if n >= 0 { (line + 1..l.rows.len()).find(|&r| ok(r)) } else { (0..line).rev().find(|&r| ok(r)) };
            match next {
                Some(r) => line = r,
                None => return Err(if n >= 0 { tr!("Last item") } else { tr!("First item") }),
            }
        }
        let p = self.buf(id).line_start(line);
        self.set_point(id, p);
        self.loc_goto(id, false)
    }

    /// g: 作り直す（診断の一覧と検索の結果）
    pub(super) fn loc_refresh(&mut self, id: u32) -> Result<(), String> {
        let src = self.cur(id).locs.as_ref().map(|l| l.source.clone());
        match src {
            Some(Source::Diagnostics(b)) => {
                let line = self.buf(id).line_of(self.point(id));
                self.diagnostics_list(id, b)?;
                let b = self.buf(id);
                let p = b.line_start(line.min(b.line_count() - 1));
                self.set_point(id, p);
                Ok(())
            }
            // すべて置き換えた後の g は、残っている一致を見せる（置き換えた後の文字列を、また置き換えないように）
            Some(Source::Search(q)) if self.cur(id).locs.as_ref().is_some_and(LocList::finished) => {
                self.search_again(id, super::psearch::Query { to: None, ..*q })
            }
            Some(Source::Search(q)) => self.search_again(id, *q),
            Some(Source::Xref) => Err(tr!("A list of references cannot be refreshed (search again with M-?)")),
            None => Err(tr!("Not a list of locations")),
        }
    }

    /// 診断の一覧を出す（`b` が None なら、LSP をつないでいるすべてのバッファ）
    pub(super) fn diagnostics_list(&mut self, id: u32, b: Option<u32>) -> Result<(), String> {
        let bufs: Vec<u32> = match b {
            Some(b) => {
                if self.bufs.get(&b).is_none_or(|e| e.lsp.is_none()) {
                    return Err(tr!("This buffer has no language server"));
                }
                vec![b]
            }
            None => self.bufs.iter().filter(|(_, e)| e.lsp.is_some()).map(|(b, _)| *b).collect(),
        };
        let sep = self.path_sep();
        let mut entries = Vec::new();
        for b in bufs {
            let e = &self.bufs[&b];
            let Some(path) = e.file.as_ref().map(|f| f.path.clone()) else { continue };
            // パスはサーバーのルート（プロジェクト）からの相対
            let root = e.lsp.as_ref().map(|d| d.key.root.clone()).or_else(|| self.project.clone());
            let file = match &root {
                Some(r) => super::xref::short_path(&path, r, sep),
                None => self.show_path(&path),
            };
            for d in self.diagnostics(b) {
                let line = e.buf.line_of(d.range.start);
                let col = d.range.start - e.buf.line_start(line);
                let chars = e.buf.slice(e.buf.line_start(line)..d.range.start).chars().count();
                let (glyph, _) = super::lsp::severity_glyph(d.severity);
                let msg = d.message.lines().next().unwrap_or("").to_string();
                let src = d.source.as_ref().map(|s| tr!(" ({source})", source = s)).unwrap_or_default();
                entries.push(Entry {
                    loc: Loc { path: path.clone(), line: line as u32, character: col as u32 },
                    file: file.clone(),
                    text: format!("{}:{}: {glyph} {msg}{src}", line + 1, chars + 1),
                    marks: Vec::new(),
                    found: None,
                    change: None,
                });
            }
        }
        let (name, title) = match b {
            Some(b) => {
                let n = &self.bufs[&b].name;
                (
                    format!("*Flymake diagnostics for `{n}`*"),
                    tr!("Diagnostics of {name} ({count})", name = n, count = entries.len()),
                )
            }
            None => (
                "*Flymake diagnostics for project*".into(),
                tr!("Diagnostics of the project ({count})", count = entries.len()),
            ),
        };
        if entries.is_empty() && self.cur(id).locs.is_none() {
            return Err(tr!("No diagnostics"));
        }
        self.show_loclist(id, &name, &title, entries, None, true, Source::Diagnostics(b));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn ファイルごとにまとめる() {
        let loc = |l| Loc { path: PathBuf::from("x"), line: l, character: 0 };
        let entries = vec![
            Entry {
                loc: loc(1),
                file: "a.rs".into(),
                text: "2: one".into(),
                marks: Vec::new(),
                found: None,
                change: None,
            },
            Entry {
                loc: loc(2),
                file: "b.rs".into(),
                text: "3: two".into(),
                marks: Vec::new(),
                found: None,
                change: None,
            },
            Entry {
                loc: loc(3),
                file: "a.rs".into(),
                text: "4: three".into(),
                marks: Vec::new(),
                found: None,
                change: None,
            },
        ];
        let (text, rows) = layout("参照", &entries);
        assert_eq!(text, "参照\na.rs\n  2: one\n  4: three\nb.rs\n  3: two\n");
        assert_eq!(rows, vec![None, None, Some(0), Some(2), None, Some(1)]);
        // 題が 2 行なら、その分だけ後ろになる
        assert_eq!(layout("題\n注", &entries).1.iter().position(Option::is_some), Some(3));
    }
}
