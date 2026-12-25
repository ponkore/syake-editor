//! プロジェクト全体の検索（`C-x p g`。`M-x project-search`）。探すのは裏のスレッドで行う（[`crate::grep`]）。
//!
//! - 探す文字列をミニバッファで読む。何も打たずに RET なら、リージョン（1 行の中のもの）か、ポイントの語を探す。
//!   入力の途中の M-r で、文字列と正規表現を切り替える（C-s と同じ）。大文字と小文字の扱いも C-s と同じ
//! - 探すのは、いまのバッファのプロジェクト。C-u を付けると、フォルダか、ファイルの名前の形（`*.rs` など）で絞る。
//!   プロジェクトの外では、探すフォルダをいつも尋ねる
//! - 結果は `*search*` バッファに、場所の一覧（[`super::loclist`]）として出す。g で、同じものを探し直す
//! - 待っている間も編集できる。C-g でやめる。終わったときにほかのことをしていれば、画面は変えずに知らせるだけにする

use std::path::{Path, PathBuf};
use syake_i18n::tr;

use ignore::overrides::OverrideBuilder;
use syake_protocol::project::Project;

use super::Editor;
use super::capf::is_word;
use super::loclist::{Entry, Source};
use super::minibuf::{Kind, Read};
use super::search::{build_regex, smart_fold, smart_fold_regex};
use super::xref::Loc;
use crate::file;
use crate::grep::{self, Found, Request};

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
    /// C-x p g: 探す文字列を読む（`ask` なら、その後で絞り込みも読む）
    pub(super) fn project_search(&mut self, id: u32, ask: bool) {
        let word = self.search_word(id);
        self.search_read(id, false, ask, word, "");
    }

    fn search_read(&mut self, id: u32, regex: bool, ask: bool, word: Option<String>, initial: &str) {
        // 正規表現では、既定の文字列をそのままの文字として探す形にする
        let def = word.as_ref().map(|w| if regex { regex::escape(w) } else { w.clone() });
        let what = if regex { tr!("Search project for regexp") } else { tr!("Search project") };
        let prompt = match &def {
            Some(d) => tr!("{what} (default {default}): ", what, default = d),
            None => format!("{what}: "),
        };
        self.read(id, prompt, initial, def, Read::Search { regex, ask, word });
    }

    /// M-r: 文字列と正規表現を切り替える（打った文字は残す）
    pub(super) fn search_toggle_regex(&mut self, id: u32) {
        let Some(m) = self.views.get(&id).and_then(|v| v.mini.as_ref()) else { return };
        let Kind::Read(Read::Search { regex, ask, word }) = &m.kind else { return };
        let (regex, ask, word, text, cursor) = (!regex, *ask, word.clone(), m.text.clone(), m.cursor);
        self.search_read(id, regex, ask, word, &text);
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
    pub(super) fn search_read_done(&mut self, id: u32, text: String, regex: bool, ask: bool) {
        if text.is_empty() {
            self.echo(id, tr!("No string to search for"));
            return;
        }
        if regex && let Err(e) = build_regex(&text, true) {
            self.echo(id, tr!("Invalid regular expression: {error}", error = e));
            return;
        }
        match self.search_root(id) {
            Some(root) if !ask => self.search_or_echo(id, Query { text, regex, root, files: String::new() }),
            Some(root) => {
                self.read(
                    id,
                    tr!("Search in (folder or *.rs): "),
                    "",
                    None,
                    Read::SearchFiles(Box::new((text, regex, root))),
                );
            }
            // プロジェクトの外: いまのフォルダでよいかを確かめてもらう
            None => {
                let dir = self.default_directory(id);
                let initial = self.dir_input(&dir);
                let kind = Read::SearchFiles(Box::new((text, regex, dir)));
                self.read(id, tr!("Search in (folder or *.rs): "), &initial, None, kind);
            }
        }
    }

    /// 絞り込みを読んだ
    pub(super) fn search_files_done(&mut self, id: u32, files: String, (text, regex, root): (String, bool, PathBuf)) {
        self.search_or_echo(id, Query { text, regex, root, files: files.trim().to_string() });
    }

    fn search_or_echo(&mut self, id: u32, q: Query) {
        if let Err(e) = self.search_start(id, q, false) {
            self.echo(id, e);
        }
    }

    /// 拡張の `project-search`: 尋ねずに、いまのプロジェクトを探す
    pub(super) fn search_from_ext(&mut self, id: u32, text: String, regex: bool, files: String) -> Result<(), String> {
        if text.is_empty() {
            return Err(tr!("No string to search for"));
        }
        let root = self.search_root(id).unwrap_or_else(|| self.default_directory(id));
        self.search_start(id, Query { text, regex, root, files }, false)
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
        let (dir, filter) = scope(&query.root, &query.files)?;
        let buffers = self
            .bufs
            .values_mut()
            .filter_map(|e| Some((grep::key(&e.file.as_ref()?.path), e.buf.snapshot())))
            .collect();
        let coding = file::parse_coding(&self.global.charset);
        let old = self.search_run.take();
        self.grep
            .start(Request { re, root: dir, filter, buffers, coding })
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
        let msg = tr!("{n} matches for {text}", n = found.matches, text);
        let title = self.search_title(&run.query, &found);
        let sep = self.path_sep();
        let root = scope(&run.query.root, &run.query.files).map_or(run.query.root.clone(), |s| s.0);
        // 見出しのパスは、プロジェクトのルートからの相対にする
        let base = root.strip_prefix(&run.query.root).unwrap_or(Path::new("")).to_path_buf();
        let mut entries = Vec::new();
        for f in found.files {
            let path = root.join(&f.rel);
            let file = super::files::path_text(&base.join(&f.rel), sep);
            for l in f.lines {
                let head = format!("{}:{}: ", l.line + 1, l.chars + 1);
                entries.push(Entry {
                    loc: Loc { path: path.clone(), line: l.line as u32, character: l.col as u32 },
                    file: file.clone(),
                    marks: l.marks.iter().map(|r| r.start + head.len()..r.end + head.len()).collect(),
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
        let mut t = if q.regex {
            tr!("Regexp search: {text} ({n} matches, {files} files)", text, n, files)
        } else {
            tr!("Search: {text} ({n} matches, {files} files)", text, n, files)
        };
        if !q.files.is_empty() {
            t += &tr!(" in {files}", files = q.files);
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
    if home.is_some() || Path::new(files).is_absolute() {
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
