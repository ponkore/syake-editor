//! プロジェクト全体の検索と置き換えの、中身の部分（拡張の `project-grep` と `grep-replace!`）。探すのは裏のスレッドで行う
//! （[`crate::grep`]）。文字列を尋ねる流れ、一覧（`*search*`）の表示とキーは、同梱の拡張 `scheme/syake/project-search.scm`。
//!
//! - 探し終わったら、結果を拡張の関数に渡す。C-g でやめたとき（とほかの検索を始めたとき）は呼ばない
//! - 一致は、中身を見せない値（[`Match`]）として渡す。置き換えは、この値を `grep-replace!` に返して行う。場所と
//!   置き換えた後の文字列を拡張に組み立てさせないので、拡張をどう書いても、下の確かめを必ず通る
//! - 置き換えは、バッファの内容だけを変える（保存しない）。ファイルごとに 1 回の undo で戻せる。探した後に変わった行、
//!   読み取り専用のファイル、復元していない自動保存のあるファイルは、置き換えずに数と理由を返す

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use syake_i18n::tr;

use ignore::overrides::OverrideBuilder;
use steel::rvals::SteelVal;

use super::Editor;
use super::replace::match_case;
use super::search::{build_regex, expand_emacs, smart_fold, smart_fold_regex};
use super::xref::short_path;
use crate::file;
use crate::grep::{self, Found, Replacer, Request};

/// 探すもの
#[derive(Clone, Debug)]
pub(super) struct Query {
    pub text: String,
    pub regex: bool,
    /// 探すフォルダ
    pub root: PathBuf,
    /// 絞り込み（フォルダか、空白で区切ったファイルの名前の形）
    pub files: String,
    /// 置き換えるなら、置き換えた後の文字列
    pub to: Option<String>,
}

/// 探している途中の検索
pub(super) struct SearchRun {
    view: u32,
    query: Query,
    /// 結果を渡す関数と、それを作った Engine の世代
    f: SteelVal,
    era: u64,
    /// 始めたときのバッファとポイント（終わるまでに動いていたら、拡張に知らせる）
    origin: (u32, usize),
}

/// 1 回の検索で見つかった行（[`Match`] で分け合う）
#[derive(Debug)]
struct Hits {
    /// ファイル（パスと、探したフォルダからの見せるパス）
    files: Vec<(PathBuf, String)>,
    lines: Vec<(usize, grep::Line)>,
    /// 改行を含む置き換えで増えた行（ファイル、探したときの行、増えた数）。後ろの一致の行をずらす
    added: Mutex<Vec<(usize, usize, usize)>>,
}

/// 一致のある行（拡張に渡す値）
#[derive(Clone, Debug)]
pub struct Match {
    hits: Arc<Hits>,
    i: usize,
}

impl Match {
    fn get(&self) -> &(usize, grep::Line) {
        &self.hits.lines[self.i]
    }

    pub(super) fn path(&self) -> &Path {
        &self.hits.files[self.get().0].0
    }

    /// 見せるパス（探したフォルダからの相対）
    pub(super) fn label(&self) -> &str {
        &self.hits.files[self.get().0].1
    }

    pub(super) fn found(&self) -> &grep::Line {
        &self.get().1
    }

    /// いまの行（0 から。この検索の置き換えで増えた行のぶんを足す）
    pub(super) fn line(&self) -> usize {
        let (file, l) = self.get();
        let added = self.hits.added.lock().expect("毒されない");
        l.line + added.iter().filter(|(f, at, _)| f == file && *at < l.line).map(|a| a.2).sum::<usize>()
    }
}

/// 探し終わったときの、画面のようす
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Attention {
    /// 始めたときのまま
    Idle,
    /// ほかのバッファへ移ったか、ポイントを動かした
    Moved,
    /// ミニバッファなど、キーの続きを待っている
    Busy,
}

/// 拡張に渡す結果
pub(super) struct Results {
    pub matches: Vec<Match>,
    pub found: Found,
    pub attention: Attention,
}

/// 置き換えた結果
#[derive(Default)]
pub(super) struct Replaced {
    /// 渡された一致ごとに、置き換えたか
    pub done: Vec<bool>,
    /// 置き換えた数と、ファイルの数
    pub n: usize,
    pub files: usize,
    /// 置き換えなかった数と、その理由（初めのもの）
    pub skipped: usize,
    pub why: Option<String>,
}

impl Editor {
    /// 探すものが正しいか（正規表現と絞り込みの書き方）
    pub(super) fn search_check(&self, q: &Query) -> Result<(), String> {
        self.search_regex(q)?;
        if !q.root.is_dir() {
            return Err(tr!("{path} is not a folder", path = self.show_path(&q.root)));
        }
        scope(&q.root, &q.files).map(|_| ())
    }

    /// 正規表現と、大文字と小文字を区別しないか（C-s と同じ決め方）
    fn search_regex(&self, q: &Query) -> Result<(regex::Regex, bool), String> {
        if q.text.is_empty() {
            return Err(tr!("No string to search for"));
        }
        let fold = match self.global.case_fold.as_str() {
            "ignore" => true,
            "respect" => false,
            _ if q.regex => smart_fold_regex(&q.text),
            _ => smart_fold(&q.text),
        };
        let pat = if q.regex { q.text.clone() } else { regex::escape(&q.text) };
        let re = build_regex(&pat, fold).map_err(|e| tr!("Invalid regular expression: {error}", error = e))?;
        Ok((re, fold))
    }

    /// 探し始める。終わったら `f` に結果を渡す
    pub(super) fn search_start(&mut self, id: u32, query: Query, f: SteelVal, era: u64) -> Result<(), String> {
        let (re, fold) = self.search_regex(&query)?;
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
        let origin = (self.views[&id].buf, self.point(id));
        self.search_run = Some(SearchRun { view: id, query, f, era, origin });
        Ok(())
    }

    /// 待っている検索をやめる（C-g と、拡張の `project-grep-cancel!`）
    pub(super) fn search_cancel(&mut self, id: u32) -> bool {
        if self.search_run.as_ref().is_none_or(|r| r.view != id) {
            return false;
        }
        self.search_run = None;
        self.grep.cancel();
        true
    }

    /// 裏の検索が終わっていれば、結果を拡張に渡す
    pub fn poll_search(&mut self) {
        let Some(mut found) = self.grep.take() else { return };
        let Some(run) = self.search_run.take() else { return };
        let id = run.view;
        let Some(v) = self.views.get(&id) else { return };
        let busy = v.mini.is_some() || v.isearch.is_some() || v.replace.is_some() || !v.keys.is_empty();
        let attention = match (v.buf, self.point(id)) == run.origin {
            _ if busy => Attention::Busy,
            true => Attention::Idle,
            false => Attention::Moved,
        };
        let sep = self.path_sep();
        let root = scope(&run.query.root, &run.query.files).map_or(run.query.root.clone(), |s| s.0);
        let mut hits = Hits { files: Vec::new(), lines: Vec::new(), added: Mutex::default() };
        for f in &mut found.files {
            let path = root.join(&f.rel);
            let label = short_path(&path, &run.query.root, sep);
            hits.lines.extend(std::mem::take(&mut f.lines).into_iter().map(|l| (hits.files.len(), l)));
            hits.files.push((path, label));
        }
        let hits = Arc::new(hits);
        let matches = (0..hits.lines.len()).map(|i| Match { hits: hits.clone(), i }).collect();
        self.ext_search_done(id, run.era, run.f, Results { matches, found, attention });
    }

    /// 一致を置き換える（保存はしない）
    pub(super) fn search_replace(&mut self, items: Vec<Match>) -> Result<Replaced, String> {
        if items.iter().any(|m| m.found().change.is_none()) {
            return Err(tr!("These matches have no replacement (search with 'to' first)"));
        }
        // ファイルごとに、行の順にまとめる
        let mut files: Vec<(PathBuf, Vec<(usize, usize)>)> = Vec::new();
        let mut at: HashMap<PathBuf, usize> = HashMap::new();
        for (n, m) in items.iter().enumerate() {
            let i = *at.entry(m.path().to_path_buf()).or_insert_with(|| {
                files.push((m.path().to_path_buf(), Vec::new()));
                files.len() - 1
            });
            files[i].1.push((m.line(), n));
        }
        self.typing = None;
        let mut out = Replaced { done: vec![false; items.len()], ..Default::default() };
        for (path, mut lines) in files {
            lines.sort_unstable();
            let edits_of = |n: usize| &items[n].found().change.as_ref().expect("上で確かめた").edits;
            let b = match self.replace_buffer(&path) {
                Ok(b) => b,
                Err(e) => {
                    out.skipped += lines.iter().map(|(_, n)| edits_of(*n).len()).sum::<usize>();
                    out.why.get_or_insert(e);
                    continue;
                }
            };
            let buf = &mut self.bufs.get_mut(&b).expect("開いた").buf;
            let mut edits = Vec::new();
            let mut last = None;
            for (line, n) in lines {
                let l = items[n].found();
                // 同じ行を 2 度は変えない（同じ一致を 2 つ渡されたとき）
                let same = last != Some(line) && line < buf.line_count() && {
                    grep::line_hash(&buf.slice(buf.line_start(line)..buf.line_end(line))) == l.hash
                };
                if !same {
                    out.skipped += l.count;
                    out.why.get_or_insert_with(|| tr!("{file} has changed since the search", file = file_name(&path)));
                    continue;
                }
                last = Some(line);
                out.done[n] = true;
                let start = buf.line_start(line);
                let more: usize = edits_of(n).iter().map(|(_, to)| to.matches('\n').count()).sum();
                if more > 0 {
                    items[n].hits.added.lock().expect("毒されない").push((items[n].get().0, l.line, more));
                }
                edits.extend(edits_of(n).iter().map(|(r, to)| (start + r.start..start + r.end, to)));
            }
            if edits.is_empty() {
                continue;
            }
            out.n += edits.len();
            out.files += 1;
            buf.undo_boundary();
            // 後ろから置き換える（前の位置がずれないように）
            for (r, to) in edits.into_iter().rev() {
                buf.edit(r, to);
            }
            buf.undo_boundary();
        }
        Ok(out)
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
}

fn file_name(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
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
