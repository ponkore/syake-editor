//! Org の予定の一覧（同梱の拡張 `syake/org-agenda`）の、ファイルを集めて読むところ。docs/concept-r4.md §5-24。
//!
//! 開いているファイルは、まだ保存していない中身を読む。並べ方、色、キーは拡張の側。

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ignore::WalkBuilder;

use super::Editor;
use super::complete::expand_dir;
use crate::file::{self, EditorConfig};
use crate::grep;
use crate::org::Words;
use crate::orgdoc::{self, Date, Entry, Headline};

/// 読むファイルの数と大きさの上限
const MAX_FILES: usize = 500;
const MAX_FILE: u64 = 8 << 20;
/// プロジェクトの中を探す時間の上限（大きなフォルダで、編集を止めないように）
const MAX_WALK: Duration = Duration::from_millis(800);

/// 読んだファイルと、その見出し
pub(super) struct OrgFile {
    pub path: PathBuf,
    /// 一覧に出す名前（`#+CATEGORY:` か、ファイルの名前）
    pub category: String,
    pub heads: Vec<Headline>,
}

impl OrgFile {
    fn new(path: PathBuf, text: &str) -> Self {
        let words = Words::of(text.lines());
        let category = text.lines().find_map(|l| {
            let (k, v) = l.strip_prefix("#+")?.split_once(':')?;
            (k.eq_ignore_ascii_case("category") && !v.trim().is_empty()).then(|| v.trim().to_string())
        });
        let stem = || path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        Self { category: category.unwrap_or_else(stem), heads: orgdoc::outline(text, &words), path }
    }

    /// `from` から `to` までの予定
    pub fn entries(&self, today: Date, from: Date, to: Date, warn: i64) -> Vec<Entry> {
        orgdoc::agenda(&self.heads, today, from, to, warn)
    }
}

fn is_org(p: &Path) -> bool {
    p.extension().is_some_and(|e| e.eq_ignore_ascii_case("org"))
}

/// フォルダのすぐ下の .org のファイル
fn in_dir(dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut out: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| is_org(p) && p.is_file()).collect();
    out.sort();
    out
}

/// プロジェクトの中の .org のファイル（`.gitignore` に書いたものを除く）
fn in_project(root: &Path) -> Vec<PathBuf> {
    let start = Instant::now();
    let walk = WalkBuilder::new(root).require_git(false).sort_by_file_name(|a, b| a.cmp(b)).build();
    walk.take_while(|_| start.elapsed() < MAX_WALK)
        .flatten()
        .filter(|e| is_org(e.path()) && e.file_type().is_some_and(|t| t.is_file()))
        .map(|e| e.into_path())
        .take(MAX_FILES)
        .collect()
}

impl Editor {
    /// 予定を集めるファイル: 設定の `org.agenda_files`（フォルダなら、すぐ下の .org）。空なら、開いている .org と、
    /// プロジェクトの中の .org
    pub(super) fn org_agenda_files(&self, root: Option<&Path>) -> Vec<PathBuf> {
        let set = &self.global.org_agenda_files;
        let mut files: Vec<PathBuf> = Vec::new();
        if set.is_empty() {
            files.extend(self.bufs.values().filter_map(|e| Some(e.file.as_ref()?.path.clone())).filter(|p| is_org(p)));
            files.sort();
            files.extend(root.map(in_project).unwrap_or_default());
        } else {
            for s in set {
                // 相対パスは、設定のファイルではなくホームから（どこで開いても同じになるように）
                let p = expand_dir(s, &std::env::home_dir().unwrap_or_default());
                if p.is_dir() { files.extend(in_dir(&p)) } else { files.push(p) }
            }
        }
        let mut seen = std::collections::HashSet::new();
        files.retain(|p| seen.insert(grep::key(p)));
        files.truncate(MAX_FILES);
        files
    }

    /// ファイルを読む（開いていれば、その中身）。読めないものは None
    pub(super) fn read_org(&self, path: &Path) -> Option<OrgFile> {
        let key = grep::key(path);
        let open =
            self.bufs.values().find(|e| e.file.as_ref().is_some_and(|f| f.path == path || grep::key(&f.path) == key));
        if let Some(e) = open {
            return Some(OrgFile::new(path.to_path_buf(), &e.buf.text()));
        }
        if std::fs::metadata(path).ok().filter(std::fs::Metadata::is_file)?.len() > MAX_FILE {
            return None;
        }
        let bytes = std::fs::read(path).ok()?;
        let text = file::decode(&bytes, &EditorConfig::for_path(path)).text;
        Some(OrgFile::new(path.to_path_buf(), &text))
    }
}
