//! プロジェクト全体の検索（`C-x p g`。`M-x project-search`）。探すのは裏のスレッドで行う（[`crate::grep`]）。
//!
//! - 探す文字列をミニバッファで読む。何も打たずに RET なら、リージョン（1 行の中のもの）か、ポイントの語を探す。
//!   入力の途中の M-r で、文字列と正規表現を切り替える（C-s と同じ）。大文字と小文字の扱いも C-s と同じ
//! - 探すのは、いまのバッファのプロジェクト。C-u を付けると、フォルダか、ファイルの名前の形（`*.rs` など）で絞る。
//!   プロジェクトの外では、探すフォルダをいつも尋ねる
//! - 結果は `*search*` バッファに、場所の一覧（[`super::loclist`]）として出す。g で、同じものを探し直す
//! - 置き換え（`C-x p r` か、結果の一覧の r）: 置き換えた後の文字列を読み、項目ごとに変更前と変更後の行を並べる。
//!   M-% と同じ SPC / y で 1 つずつ置き換えて次へ移り、n で飛ばし、! で残りをすべて置き換える。C-c C-c は一覧のすべて。
//!   d で外し、C-c C-k でやめる。置き換えた後の書き方と大文字小文字は M-% / C-M-% と同じ
//! - 置き換えたファイルは、保存せずにバッファとして開いておく。ファイルごとに 1 回の undo で戻せる。一覧を作った後に
//!   変わった行、読み取り専用のファイルなどは、置き換えずに数を知らせる
//! - 待っている間も編集できる。C-g でやめる。終わったときにほかのことをしていれば、画面は変えずに知らせるだけにする

use std::ops::Range;
use std::path::{Path, PathBuf};
use syake_i18n::tr;

use ignore::overrides::OverrideBuilder;
use syake_protocol::project::Project;

use super::Editor;
use super::capf::is_word;
use super::loclist::{Change, Entry, Planned, Source};
use super::minibuf::{Kind, Read};
use super::replace::match_case;
use super::search::{build_regex, expand_emacs, smart_fold, smart_fold_regex};
use super::xref::{Loc, short_path};
use crate::file;
use crate::grep::{self, Found, Replacer, Request};

/// 結果のバッファの名前
const BUFFER: &str = "*search*";

/// 探すもの（g で探し直すために、一覧に残す）
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Query {
    pub text: String,
    pub regex: bool,
    /// 探すフォルダ
    pub root: PathBuf,
    /// 絞り込み（打ったまま。フォルダか、空白で区切ったファイルの名前の形）
    pub files: String,
    /// 置き換えるなら、置き換えた後の文字列
    pub to: Option<String>,
}

/// ミニバッファで探す文字列を読んでいる
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ask {
    pub regex: bool,
    /// 絞り込みも尋ねる（C-u）
    files: bool,
    /// 置き換える（C-x p r）
    replace: bool,
    /// 何も打たなかったときに探すもの
    word: Option<String>,
}

/// 探している途中の検索
pub(super) struct SearchRun {
    view: u32,
    query: Query,
    /// 探し直し（g）
    refresh: bool,
    /// 始めたときのバッファとポイント（終わるまでに動いていたら、画面を変えない）
    origin: (u32, usize),
}

impl Editor {
    /// C-x p g / C-x p r: 探す文字列を読む（`files` なら、その後で絞り込みも読む）
    pub(super) fn project_search(&mut self, id: u32, files: bool, replace: bool) {
        let word = self.search_word(id);
        self.search_read(id, Ask { regex: false, files, replace, word }, "");
    }

    fn search_read(&mut self, id: u32, ask: Ask, initial: &str) {
        // 正規表現では、既定の文字列をそのままの文字として探す形にする
        let def = ask.word.as_ref().map(|w| if ask.regex { regex::escape(w) } else { w.clone() });
        let what = match (ask.replace, ask.regex) {
            (false, false) => tr!("Search project"),
            (false, true) => tr!("Search project for regexp"),
            (true, false) => tr!("Replace in project"),
            (true, true) => tr!("Replace regexp in project"),
        };
        let prompt = match &def {
            Some(d) => tr!("{what} (default {default}): ", what, default = d),
            None => format!("{what}: "),
        };
        self.read(id, prompt, initial, def, Read::Search(ask));
    }

    /// M-r: 文字列と正規表現を切り替える（打った文字は残す）
    pub(super) fn search_toggle_regex(&mut self, id: u32) {
        let Some(m) = self.views.get(&id).and_then(|v| v.mini.as_ref()) else { return };
        let Kind::Read(Read::Search(ask)) = &m.kind else { return };
        let (ask, text, cursor) = (Ask { regex: !ask.regex, ..ask.clone() }, m.text.clone(), m.cursor);
        self.search_read(id, ask, &text);
        if let Some(m) = self.views.get_mut(&id).and_then(|v| v.mini.as_mut()) {
            m.cursor = cursor;
        }
    }

    /// 何も打たなかったときに探すもの（リージョンか、ポイントの語）
    fn search_word(&self, id: u32) -> Option<String> {
        let b = self.buf(id);
        let e = self.cur(id);
        let range = match self.region(id) {
            Ok(r) if e.mark_active && !e.rect_mark => r,
            _ => {
                let p = self.point(id);
                let start = b.chars_before(p).take_while(|(_, c)| is_word(*c)).last().map_or(p, |(o, _)| o);
                let end = b.chars_from(p).find(|(_, c)| !is_word(*c)).map_or(b.len_bytes(), |(o, _)| o);
                start..end
            }
        };
        if b.line_of(range.start) != b.line_of(range.end) {
            return None;
        }
        Some(b.slice(range)).filter(|s| !s.trim().is_empty())
    }

    /// 探すフォルダ（いまのバッファのプロジェクト。無ければバックエンドのプロジェクト。検索の結果のバッファでは、
    /// その検索と同じ所）
    fn search_root(&self, id: u32) -> Option<PathBuf> {
        if let Some(q) = self.cur(id).locs.as_ref().and_then(|l| l.query()) {
            return Some(q.root.clone());
        }
        let p = Project::detect(&self.default_directory(id));
        p.root().map(Path::to_path_buf).or_else(|| self.project.clone())
    }

    /// 探す文字列を読んだ
    pub(super) fn search_read_done(&mut self, id: u32, text: String, ask: Ask) {
        if text.is_empty() {
            self.echo(id, tr!("No string to search for"));
            return;
        }
        if ask.regex
            && let Err(e) = build_regex(&text, true)
        {
            self.echo(id, tr!("Invalid regular expression: {error}", error = e));
            return;
        }
        let root = self.search_root(id);
        // プロジェクトの外では、いまのフォルダでよいかを確かめてもらう
        let outside = root.is_none();
        let root = root.unwrap_or_else(|| self.default_directory(id));
        let initial = if outside { self.dir_input(&root) } else { String::new() };
        let q = Query { text, regex: ask.regex, root, files: String::new(), to: None };
        if ask.files || outside {
            let kind = Read::SearchFiles(Box::new(q), ask.replace);
            self.read(id, tr!("Search in (folder or *.rs): "), &initial, None, kind);
        } else {
            self.search_files_done(id, String::new(), q, ask.replace);
        }
    }

    /// 絞り込みを読んだ（尋ねなかった）
    pub(super) fn search_files_done(&mut self, id: u32, files: String, mut q: Query, replace: bool) {
        q.files = files.trim().to_string();
        if !replace {
            self.search_or_echo(id, q, false);
        } else if let Err(e) = scope(&q.root, &q.files) {
            self.echo(id, e);
        } else {
            self.search_read_to(id, q, "", false);
        }
    }

    fn search_read_to(&mut self, id: u32, q: Query, initial: &str, refresh: bool) {
        let prompt = tr!("Replace {text} with: ", text = q.text);
        self.read(id, prompt, initial, None, Read::SearchTo(Box::new(q), refresh));
    }

    /// 置き換えた後の文字列を読んだ（空なら消す）
    pub(super) fn search_to_done(&mut self, id: u32, to: String, mut q: Query, refresh: bool) {
        q.to = Some(to);
        self.search_or_echo(id, q, refresh);
    }

    /// 一覧の r: 一致を置き換える（確かめている途中なら、置き換えた後の文字列を打ち直す）
    pub(super) fn search_replace(&mut self, id: u32) -> Result<(), String> {
        let q = self.cur(id).locs.as_ref().and_then(|l| l.query()).cloned();
        let q = q.ok_or_else(|| tr!("Not a list of matches"))?;
        let initial = q.to.clone().unwrap_or_default();
        self.search_read_to(id, q, &initial, true);
        Ok(())
    }

    /// 置き換えを確かめている一覧の、探したもの
    fn replace_query(&self, id: u32) -> Result<Query, String> {
        let q = self.cur(id).locs.as_ref().and_then(|l| l.query()).filter(|q| q.to.is_some());
        q.cloned().ok_or_else(|| tr!("Not a list of replacements"))
    }

    /// C-c C-k: 置き換えをやめて、検索の結果に戻す
    pub(super) fn replace_quit(&mut self, id: u32) -> Result<(), String> {
        let q = self.replace_query(id)?;
        self.search_start(id, Query { to: None, ..q }, true)
    }

    /// SPC / y: この行の項目を置き換えて、次へ移る（置き換えないものの上なら、次へ移るだけ）
    pub(super) fn replace_and_next_item(&mut self, id: u32) -> Result<(), String> {
        self.replace_query(id)?;
        let line = self.buf(id).line_of(self.point(id));
        let l = self.cur(id).locs.as_ref().expect("上で確かめた");
        let one: Vec<Planned> =
            l.planned(line).into_iter().take(1).filter(|p| l.item_at(line) == Some(p.item)).collect();
        if one.is_empty() {
            if l.planned(line).is_empty() {
                return Err(tr!("No more places to replace after this line"));
            }
            self.loc_next_pending(id, line);
            return Ok(());
        }
        let (n, _, skip) = self.replace_items(id, one)?;
        self.loc_next_pending(id, line);
        let (left, _) = self.cur(id).locs.as_ref().expect("一覧のまま").plan_count();
        debug_assert!(skip.is_none(), "1 つだけなので、置き換えられなければ上で終わっている");
        self.echo(id, tr!("Replaced {n} places, {left} left (not saved)", n, left));
        Ok(())
    }

    /// !: この行から後ろを、すべて置き換える
    pub(super) fn replace_rest(&mut self, id: u32) -> Result<(), String> {
        let line = self.buf(id).line_of(self.point(id));
        self.replace_from(id, line)
    }

    /// C-c C-c: 外していない項目を、すべて置き換える
    pub(super) fn replace_apply(&mut self, id: u32) -> Result<(), String> {
        self.replace_from(id, 0)
    }

    fn replace_from(&mut self, id: u32, line: usize) -> Result<(), String> {
        self.replace_query(id)?;
        let items = self.cur(id).locs.as_ref().expect("上で確かめた").planned(line);
        let (n, files, skip) = self.replace_items(id, items)?;
        let mut msg = tr!("Replaced {n} places in {files} files (not saved; C-x s saves them)", n, files);
        if let Some(s) = skip {
            msg = format!("{msg}  {s}");
        }
        self.echo(id, msg);
        Ok(())
    }

    /// 項目を置き換えて、一覧に印を付ける（保存はしない）。置き換えた数、ファイルの数、置き換えなかったものの説明を返す。
    /// 1 つも置き換えられなければ、その理由
    fn replace_items(&mut self, id: u32, items: Vec<Planned>) -> Result<(usize, usize, Option<String>), String> {
        // 探し直している途中なら、いま見えているものを置き換える
        self.search_cancel(id);
        let mut files: Vec<(PathBuf, Vec<Planned>)> = Vec::new();
        for p in items {
            match files.last_mut() {
                Some((path, items)) if *path == p.loc.path => items.push(p),
                _ => files.push((p.loc.path.clone(), vec![p])),
            }
        }
        self.typing = None;
        let (mut n, mut n_files, mut skipped, mut why) = (0, 0, 0, None);
        let (mut done, mut added) = (Vec::new(), Vec::new());
        for (path, items) in files {
            let b = match self.replace_buffer(&path) {
                Ok(b) => b,
                Err(e) => {
                    skipped += items.iter().map(|p| p.edits.len()).sum::<usize>();
                    why.get_or_insert(e);
                    continue;
                }
            };
            let file = file_name(&path);
            let buf = &mut self.bufs.get_mut(&b).expect("開いた").buf;
            let mut edits = Vec::new();
            for p in items {
                let line = p.loc.line as usize;
                let (start, end) = (buf.line_start(line), buf.line_end(line));
                if line >= buf.line_count() || grep::line_hash(&buf.slice(start..end)) != p.hash {
                    skipped += p.edits.len();
                    why.get_or_insert_with(|| tr!("{file} has changed since the search", file));
                    continue;
                }
                done.push(p.item);
                // 置き換えた後の文字列に改行があれば、後ろの項目の行がずれる
                let lines: usize = p.edits.iter().map(|(_, to)| to.matches('\n').count()).sum();
                if lines > 0 {
                    added.push((path.clone(), p.loc.line, lines as u32));
                }
                edits.extend(p.edits.into_iter().map(|(r, to)| (start + r.start..start + r.end, to)));
            }
            if edits.is_empty() {
                continue;
            }
            n += edits.len();
            n_files += 1;
            buf.undo_boundary();
            // 後ろから置き換える（前の位置がずれないように）
            for (r, to) in edits.into_iter().rev() {
                buf.edit(r, &to);
            }
            buf.undo_boundary();
        }
        let skip = why.map(|why| tr!("{n} places were not replaced: {why}", n = skipped, why));
        if n == 0 {
            return Err(skip.unwrap_or_else(|| tr!("Nothing to replace")));
        }
        self.loc_set_done(self.views[&id].buf, &done, &added);
        Ok((n, n_files, skip))
    }

    /// 置き換えるファイルのバッファ（開いていなければ開く）。置き換えられなければ、その理由
    fn replace_buffer(&mut self, path: &Path) -> Result<u32, String> {
        let b = match self.buffer_of_path(path) {
            Some(b) => b,
            None => {
                // 自動保存が残っていれば、復元するかを決めてもらうまで変えない（変えると、自動保存を上書きする）
                if self.autosave.as_ref().is_some_and(|a| a.read(path).is_some()) {
                    let name = file_name(path);
                    return Err(tr!("{name} has an auto-save file (open it to decide whether to recover it)", name));
                }
                self.open_quietly(path)?
            }
        };
        let e = &self.bufs[&b];
        if e.read_only {
            return Err(tr!("{name} is read-only", name = e.name));
        }
        if e.file.as_ref().is_some_and(|f| f.lossy) {
            return Err(tr!("{name} has bytes that cannot be decoded", name = e.name));
        }
        Ok(b)
    }

    fn search_or_echo(&mut self, id: u32, q: Query, refresh: bool) {
        if let Err(e) = self.search_start(id, q, refresh) {
            self.echo(id, e);
        }
    }

    /// 拡張の `project-search` と `project-replace`（`to`）: 尋ねずに、いまのプロジェクトを探す
    pub(super) fn search_from_ext(
        &mut self,
        id: u32,
        text: String,
        to: Option<String>,
        regex: bool,
        files: String,
    ) -> Result<(), String> {
        if text.is_empty() {
            return Err(tr!("No string to search for"));
        }
        let root = self.search_root(id).unwrap_or_else(|| self.default_directory(id));
        self.search_start(id, Query { text, regex, root, files, to }, false)
    }

    /// 探し始める
    fn search_start(&mut self, id: u32, query: Query, refresh: bool) -> Result<(), String> {
        let fold = match self.global.case_fold.as_str() {
            "ignore" => true,
            "respect" => false,
            _ if query.regex => smart_fold_regex(&query.text),
            _ => smart_fold(&query.text),
        };
        let pat = if query.regex { query.text.clone() } else { regex::escape(&query.text) };
        let re = build_regex(&pat, fold).map_err(|e| tr!("Invalid regular expression: {error}", error = e))?;
        let replace = query.to.clone().map(|to| -> Replacer {
            let regex = query.regex;
            Box::new(move |c| {
                let to = if regex { expand_emacs(c, &to) } else { to.clone() };
                match_case(&c[0], &to, fold)
            })
        });
        let (dir, filter) = scope(&query.root, &query.files)?;
        let buffers = self
            .bufs
            .values_mut()
            .filter_map(|e| Some((grep::key(&e.file.as_ref()?.path), e.buf.snapshot())))
            .collect();
        let coding = file::parse_coding(&self.global.charset);
        let old = self.search_run.take();
        self.grep
            .start(Request { re, replace, root: dir, filter, buffers, coding })
            .map_err(|e| tr!("Cannot make a thread: {error}", error = e))?;
        // ほかの画面で待っていた検索は止めた
        if let Some(o) = old
            && o.view != id
        {
            self.echo(o.view, tr!("Stopped searching"));
        }
        self.echo(id, tr!("Searching for {text}…", text = query.text));
        let origin = (self.views[&id].buf, self.point(id));
        self.search_run = Some(SearchRun { view: id, query, refresh, origin });
        Ok(())
    }

    /// C-g: 待っている検索をやめる
    pub(super) fn search_cancel(&mut self, id: u32) -> bool {
        if self.search_run.as_ref().is_none_or(|r| r.view != id) {
            return false;
        }
        self.search_run = None;
        self.grep.cancel();
        true
    }

    /// 一覧の g: 同じものを探し直す
    pub(super) fn search_again(&mut self, id: u32, query: Query) -> Result<(), String> {
        self.search_start(id, query, true)
    }

    /// 裏の検索が終わっていれば、一覧にする
    pub fn poll_search(&mut self) {
        let Some(found) = self.grep.take() else { return };
        let Some(run) = self.search_run.take() else { return };
        let id = run.view;
        let Some(v) = self.views.get(&id) else { return };
        let busy = v.mini.is_some() || v.isearch.is_some() || v.replace.is_some() || !v.keys.is_empty();
        let moved = (v.buf, self.point(id)) != run.origin;
        let text = run.query.text.clone();
        if found.matches == 0 && !run.refresh {
            self.note(id, busy, tr!("No matches for {text}", text));
            return;
        }
        let msg = if run.query.to.is_some() {
            tr!("{n} places to replace (SPC: one by one, C-c C-c: all)", n = found.matches)
        } else {
            tr!("{n} matches for {text}", n = found.matches, text)
        };
        let title = self.search_title(&run.query, &found);
        let sep = self.path_sep();
        let root = scope(&run.query.root, &run.query.files).map_or(run.query.root.clone(), |s| s.0);
        let mut entries = Vec::new();
        for f in found.files {
            let path = root.join(&f.rel);
            let file = short_path(&path, &run.query.root, sep);
            for l in f.lines {
                let head = format!("{}:{}: ", l.line + 1, l.chars + 1);
                entries.push(Entry {
                    loc: Loc { path: path.clone(), line: l.line as u32, character: l.col as u32 },
                    file: file.clone(),
                    marks: shifted(&l.marks, head.len()),
                    found: Some((l.count, l.hash)),
                    change: l.change.map(|c| {
                        // 変更後の行は、変更前の行と桁をそろえる
                        let arrow = format!("{:>w$}", "=> ", w = head.chars().count());
                        Change { text: arrow.clone() + &c.text, marks: shifted(&c.marks, arrow.len()), line: c }
                    }),
                    text: head + &l.text,
                });
            }
        }
        let source = Source::Search(Box::new(run.query));
        if run.refresh {
            self.refill_loclist(BUFFER, &title, entries, source);
            self.note(id, busy, msg);
        } else if busy || moved {
            self.refill_loclist(BUFFER, &title, entries, source);
            self.note(id, busy, tr!("{n} matches for {text} (in {buffer})", n = found.matches, text, buffer = BUFFER));
        } else {
            self.show_loclist(id, BUFFER, &title, entries, None, true, source);
            self.echo(id, msg);
        }
    }

    /// 知らせる（ミニバッファなどを使っている間は、邪魔をしないように *Messages* だけに残す）
    fn note(&mut self, id: u32, busy: bool, msg: String) {
        if busy { self.log_message(&msg) } else { self.echo(id, msg) }
    }

    /// 一覧の見出し（探したもの、数、絞り込み、出していないもの）
    fn search_title(&self, q: &Query, found: &Found) -> String {
        let (text, n, files) = (&q.text, found.matches, found.files.len());
        let mut t = if let Some(to) = &q.to {
            let text = one_line(text);
            tr!("Replace: {text} → {to} ({n} places, {files} files)", text, to = one_line(to), n, files)
        } else if q.regex {
            tr!("Regexp search: {text} ({n} matches, {files} files)", text, n, files)
        } else {
            tr!("Search: {text} ({n} matches, {files} files)", text, n, files)
        };
        if !q.files.is_empty() {
            t += &tr!(" in {files}", files = q.files);
        }
        if q.to.is_some() {
            t.push('\n');
            t += &tr!("SPC: replace and go on, n: skip, !: replace the rest, C-c C-c: replace all");
            t.push('\n');
            t += &tr!("d: exclude / include, r: change the replacement, C-c C-k: quit");
        }
        if found.truncated {
            t.push('\n');
            t += &tr!("Stopped at {n} lines; narrow the search to see the rest", n = grep::MAX_LINES);
        }
        if found.skipped > 0 {
            t.push('\n');
            t += &tr!("{n} files were not searched (unreadable or too large)", n = found.skipped);
        }
        t
    }
}

fn file_name(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

/// 見出しに出す文字（改行を 1 行に見せる）
fn one_line(s: &str) -> String {
    s.replace('\n', "↵")
}

/// 範囲を `n` だけ後ろにずらす
fn shifted(marks: &[Range<usize>], n: usize) -> Vec<Range<usize>> {
    marks.iter().map(|r| r.start + n..r.end + n).collect()
}

/// 絞り込みを、探すフォルダと、ファイルの名前の形にする。
/// 全体が 1 つのフォルダならその中を、ほかは空白で区切った形（`*.rs`、`src/**/*.rs`、`!*.lock`、フォルダ）を探す。
/// どれも `root` からの相対（フォルダは、絶対パスと `~` も）
fn scope(root: &Path, files: &str) -> Result<(PathBuf, Option<ignore::overrides::Override>), String> {
    let files = files.trim();
    if files.is_empty() {
        return Ok((root.to_path_buf(), None));
    }
    let home = files.strip_prefix('~').filter(|r| r.is_empty() || r.starts_with(['/', '\\']));
    let dir = match (home, std::env::home_dir()) {
        (Some(rest), Some(h)) => h.join(rest.trim_start_matches(['/', '\\'])),
        _ => root.join(files),
    };
    if dir.is_dir() {
        // 末尾の区切りと `.` を除く
        return Ok((dir.components().collect(), None));
    }
    // Windows では、ドライブの無い `/名前` は is_absolute にならない
    if home.is_some() || Path::new(files).has_root() {
        return Err(tr!("{path} is not a folder", path = files));
    }
    let mut b = OverrideBuilder::new(syake_protocol::project::canonical(root));
    for f in files.split_whitespace() {
        let g = if cfg!(windows) { f.replace('\\', "/") } else { f.to_string() };
        let name = g.trim_start_matches("./").trim_end_matches('/');
        let g = if root.join(name).is_dir() { format!("/{name}/**") } else { g };
        b.add(&g).map_err(|e| tr!("Invalid file pattern {pattern}: {error}", pattern = f, error = e))?;
    }
    let o = b.build().map_err(|e| tr!("Invalid file pattern {pattern}: {error}", pattern = files, error = e))?;
    Ok((root.to_path_buf(), Some(o)))
}
