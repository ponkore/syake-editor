//! 場所の一覧のバッファ（`*xref*` と、診断の一覧。emacs の xref と flymake の一覧に合わせる）。
//!
//! - `*xref*`: 参照（M-?）や定義の一覧を、ファイルごとにまとめて残す。C-u M-? で直接、ミニバッファで選んでいる途中なら
//!   C-c C-o で、このバッファに出す（consult と embark-export を使う emacs と同じ）
//! - 診断の一覧: `M-x flymake-show-buffer-diagnostics` でいまのバッファの、`M-x flymake-show-project-diagnostics` で
//!   LSP をつないでいるすべてのバッファの診断を出す。g で作り直す
//! - キー: RET でその場所へ移る（ほかのウィンドウで。ウィンドウが 1 つなら分ける）。C-o はほかのウィンドウに見せるだけ。
//!   n / p で次（前）の項目へ移り、その場所をほかのウィンドウに見せる。q で閉じる（前のバッファに戻す）
//! - 一覧の位置は、作ったときの行と桁（後から編集すると、ずれることがある。診断は g で作り直す）

use std::collections::BTreeMap;
use std::ops::Range;
use syake_buffer::Buffer;
use syake_i18n::tr;

use super::Editor;
use super::lsp::ServerKey;
use super::xref::Loc;

/// 一覧の出どころ（g で作り直すため）
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Source {
    Xref,
    /// 診断（バッファ。None ならすべて）
    Diagnostics(Option<u32>),
}

/// 一覧のバッファの状態
pub(super) struct LocList {
    /// 行ごとの項目（見出しの行は None）
    rows: Vec<Option<usize>>,
    locs: Vec<Loc>,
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
}

impl LocList {
    /// 行 `lines` の、ファイルの見出しの範囲（色を付ける）
    pub(super) fn headings(&self, b: &Buffer, lines: Range<usize>) -> Vec<Range<usize>> {
        (lines.start.max(1)..lines.end.min(self.rows.len()))
            .filter(|&l| self.rows[l].is_none())
            .map(|l| b.line_start(l)..b.line_end(l))
            .collect()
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
    let mut rows = vec![None];
    for f in order {
        text.push_str(f);
        text.push('\n');
        rows.push(None);
        for &i in &groups[f] {
            text.push_str("  ");
            text.push_str(&entries[i].text);
            text.push('\n');
            rows.push(Some(i));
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
        let (text, rows) = layout(title, &entries);
        let first = rows.iter().position(Option::is_some);
        let locs = entries.into_iter().map(|e| e.loc).collect();
        let here = self.views[&id].buf;
        if self.bufs[&here].name != name {
            self.pop_to_other_window(id);
        }
        self.show_text(id, name, &text);
        let b = self.views[&id].buf;
        self.bufs.get_mut(&b).expect("作った").locs = Some(LocList { rows, locs, key, utf8, source });
        if let Some(l) = first {
            let p = self.buf(id).line_start(l);
            self.set_point(id, p);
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
            let next = if n >= 0 {
                (line + 1..l.rows.len()).find(|&r| l.rows[r].is_some())
            } else {
                (0..line).rev().find(|&r| l.rows[r].is_some())
            };
            match next {
                Some(r) => line = r,
                None => return Err(if n >= 0 { tr!("Last item") } else { tr!("First item") }),
            }
        }
        let p = self.buf(id).line_start(line);
        self.set_point(id, p);
        self.loc_goto(id, false)
    }

    /// g: 作り直す（診断の一覧だけ）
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
            Entry { loc: loc(1), file: "a.rs".into(), text: "2: one".into() },
            Entry { loc: loc(2), file: "b.rs".into(), text: "3: two".into() },
            Entry { loc: loc(3), file: "a.rs".into(), text: "4: three".into() },
        ];
        let (text, rows) = layout("参照", &entries);
        assert_eq!(text, "参照\na.rs\n  2: one\n  4: three\nb.rs\n  3: two\n");
        assert_eq!(rows, vec![None, None, Some(0), Some(2), None, Some(1)]);
    }
}
