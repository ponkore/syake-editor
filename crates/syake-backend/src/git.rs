//! git（docs/concept-r4.md §5-7）。gix で読む。git のコマンドは呼ばない（Windows で git が無くても動く）。
//!
//! 時間のかかる処理なので、編集スレッドでは行わない。2 つのスレッドで処理する:
//! - `git`: すぐに済むもの。HEAD の内容（差分マーカーの基準）、差分マーカー（基準といまの内容の行の差分）、
//!   あるコミットでのファイルの変更
//! - `git-history`: 履歴をたどるもの。ファイルの履歴（`git log --follow` 相当）、blame。
//!   長くかかっても、差分マーカーを待たせない
//!
//! どれも結果を [`Done`] で返し、済むたびに編集スレッドを起こす。

use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use syake_i18n::tr;

pub use gix::ObjectId;
use syake_buffer::Snapshot;

use crate::file::{self, Coding, EditorConfig};
use crate::merge;
use crate::refine;

/// 履歴をたどるコミットの数の上限（大きいリポジトリで、いつまでも終わらないことがないように）
const LOG_MAX_VISIT: usize = 200_000;
/// 履歴に出すコミットの数の上限
const LOG_MAX_ENTRIES: usize = 2_000;

/// ファイルのある場所
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Loc {
    /// 作業ツリーのルート
    pub workdir: PathBuf,
    /// リポジトリのフォルダ（`.git`。監視に使う）
    pub git_dir: PathBuf,
    /// 作業ツリーからのパス（区切りは `/`）
    pub rel: String,
}

/// HEAD の内容
#[derive(Clone, Debug)]
pub struct Base {
    pub loc: Loc,
    /// HEAD のコミット。まだコミットが無ければ None
    pub head: Option<ObjectId>,
    /// いまのブランチ（HEAD が直にコミットを指していれば None）
    pub branch: Option<String>,
    /// HEAD でのファイルの内容（バッファと同じく、改行は `\n` にそろえる）。HEAD に無ければ None
    pub text: Option<Arc<str>>,
}

/// 差分マーカーの種類
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkKind {
    Added,
    Changed,
    /// 消した行がある（印は、消した行の後ろの行に付ける）
    Removed,
}

/// 差分マーカーの 1 つ（スナップショットの版での位置）
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawMark {
    pub kind: MarkKind,
    /// 基準（HEAD）での行の範囲
    pub old: Range<usize>,
    /// いまの内容での行の範囲（消しただけなら空）
    pub new: Range<usize>,
    /// 範囲の先頭の行の先頭と、最後の行の末尾（改行の前）のオフセット。消しただけなら、どちらも後ろの行の先頭
    pub start: usize,
    pub end: usize,
    /// 行の中の変わった所: 基準の行ごとの範囲（行の先頭から）と、いまの内容での範囲（[`marks`] に頼んだときだけ）
    pub old_words: refine::Words,
    pub new_words: Vec<Range<usize>>,
}

/// コミットの情報
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Commit {
    pub id: ObjectId,
    pub author: String,
    /// 作者の時刻（UNIX 時刻の秒と、その人のタイムゾーンのずれの秒）
    pub time: (i64, i32),
    /// メッセージの 1 行目
    pub summary: String,
}

impl Commit {
    pub fn short(&self) -> String {
        self.id.to_hex_with_len(7).to_string()
    }

    /// `2026-12-17`（作者のタイムゾーンで。git log と同じ）
    pub fn date(&self) -> String {
        date(self.time.0 + i64::from(self.time.1))
    }
}

/// 履歴の 1 つ
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogEntry {
    pub commit: Commit,
    /// このコミットでのパス
    pub path: String,
    /// 比べる相手（最初の親と、そこでのパス）。最初のコミットなら None
    pub parent: Option<(ObjectId, String)>,
}

#[derive(Clone, Debug)]
pub struct Log {
    pub entries: Vec<LogEntry>,
    /// 上限で打ち切った
    pub truncated: bool,
}

/// blame（HEAD の内容の行ごとに、その行を入れたコミット）
#[derive(Clone, Debug)]
pub struct Blame {
    /// HEAD の内容の行ごとの、`commits` の添字
    pub lines: Vec<u32>,
    pub commits: Vec<Commit>,
}

/// あるコミットでのファイルの変更
#[derive(Clone, Debug)]
pub struct Show {
    pub entry: LogEntry,
    /// メッセージの全体
    pub message: String,
    pub old: String,
    pub new: String,
}

pub enum Job {
    /// HEAD の内容を読む
    Base { buf: u32, path: PathBuf, coding: Coding },
    /// 差分の塊を作る（`base` とスナップショットの行の差分）。`overlay` なら差分を重ねる表示の分、
    /// そうでなければ git の差分マーカーの分
    Marks { buf: u32, overlay: bool, base: Arc<str>, snap: Snapshot },
    /// ファイルの履歴
    Log { view: u32, buf: u32, workdir: PathBuf, rel: String },
    /// あるコミットでのファイルの変更
    Show { view: u32, buf: u32, workdir: PathBuf, entry: LogEntry, coding: Coding },
    /// blame
    Blame { buf: u32, workdir: PathBuf, rel: String, head: ObjectId },
}

impl Job {
    /// 履歴をたどる（時間のかかる）処理か
    fn is_slow(&self) -> bool {
        matches!(self, Job::Log { .. } | Job::Blame { .. })
    }
}

pub enum Done {
    /// `Ok(None)` はリポジトリの外
    Base {
        buf: u32,
        path: PathBuf,
        result: Result<Option<Base>, String>,
    },
    /// `snap` は作ったときのスナップショット（いまの版に位置を合わせるまで、編集ログを残すため）
    Marks {
        buf: u32,
        overlay: bool,
        base: Arc<str>,
        snap: Snapshot,
        marks: Vec<RawMark>,
    },
    Log {
        view: u32,
        buf: u32,
        result: Result<Log, String>,
    },
    Show {
        view: u32,
        buf: u32,
        result: Result<Show, String>,
    },
    Blame {
        buf: u32,
        head: ObjectId,
        result: Result<Blame, String>,
    },
}

enum Mode {
    /// 使えない（編集スレッドが用意する前と、テストで指定しないとき）
    Off,
    Thread {
        quick: mpsc::Sender<Job>,
        slow: mpsc::Sender<Job>,
    },
    /// その場で処理する（テスト用）
    #[cfg(test)]
    Inline(std::cell::RefCell<Repos>, mpsc::Sender<Done>),
}

pub struct GitJobs {
    mode: Mode,
    done: mpsc::Receiver<Done>,
}

impl Default for GitJobs {
    fn default() -> Self {
        Self { mode: Mode::Off, done: mpsc::channel().1 }
    }
}

impl GitJobs {
    /// 専用のスレッドで処理する。済むたびに `wake` を呼ぶ
    pub fn spawn(wake: Arc<dyn Fn() + Send + Sync>) -> std::io::Result<Self> {
        let (dtx, done) = mpsc::channel();
        let start = |name: &str| -> std::io::Result<mpsc::Sender<Job>> {
            let (tx, rx) = mpsc::channel::<Job>();
            let (dtx, wake) = (dtx.clone(), wake.clone());
            std::thread::Builder::new().name(name.into()).spawn(move || {
                let mut repos = Repos::default();
                for job in rx {
                    if dtx.send(run(&mut repos, job)).is_err() {
                        break;
                    }
                    wake();
                }
            })?;
            Ok(tx)
        };
        let quick = start("git")?;
        let slow = start("git-history")?;
        Ok(Self { mode: Mode::Thread { quick, slow }, done })
    }

    /// その場で処理する（テスト用）。結果は [`GitJobs::poll`] で受け取る
    #[cfg(test)]
    pub fn inline() -> Self {
        let (dtx, done) = mpsc::channel();
        Self { mode: Mode::Inline(Default::default(), dtx), done }
    }

    /// 使えるか（テストでは、指定しなければ使わない）
    pub fn enabled(&self) -> bool {
        !matches!(self.mode, Mode::Off)
    }

    pub fn submit(&self, job: Job) -> Result<(), String> {
        match &self.mode {
            Mode::Off => Err(tr!("git is not available")),
            Mode::Thread { quick, slow } => {
                let tx = if job.is_slow() { slow } else { quick };
                tx.send(job).map_err(|_| tr!("The git thread has stopped"))
            }
            #[cfg(test)]
            Mode::Inline(repos, dtx) => {
                let _ = dtx.send(run(&mut repos.borrow_mut(), job));
                Ok(())
            }
        }
    }

    pub fn poll(&self) -> Vec<Done> {
        self.done.try_iter().collect()
    }
}

/// 開いたリポジトリ（スレッドごと）
#[derive(Default)]
pub struct Repos {
    /// フォルダ → そのフォルダを含むリポジトリの `.git`（リポジトリの外なら None）
    by_dir: HashMap<PathBuf, Option<PathBuf>>,
    /// `.git` → リポジトリ
    repos: HashMap<PathBuf, gix::Repository>,
}

impl Repos {
    /// フォルダ `dir` を含むリポジトリ（作業ツリーの無いリポジトリは使わない）
    fn for_dir(&mut self, dir: &Path) -> Result<Option<&gix::Repository>, String> {
        let git_dir = match self.by_dir.get(dir) {
            Some(g) => g.clone(),
            None => {
                // 上のフォルダに .git が無ければ、リポジトリの外（gix に探させるより速い）
                let g = if !dir.ancestors().any(|d| d.join(".git").exists()) {
                    None
                } else {
                    match gix::discover(dir).map_err(err)? {
                        repo if repo.workdir().is_some() => {
                            let g = repo.git_dir().to_path_buf();
                            self.repos.entry(g.clone()).or_insert(repo);
                            Some(g)
                        }
                        _ => None,
                    }
                };
                self.by_dir.insert(dir.to_path_buf(), g.clone());
                g
            }
        };
        Ok(git_dir.and_then(|g| self.repos.get(&g)))
    }

    /// 作業ツリーのルートから、リポジトリを開く
    fn for_workdir(&mut self, workdir: &Path) -> Result<&gix::Repository, String> {
        self.for_dir(workdir)?.ok_or_else(|| tr!("{path} is not in a git repository", path = workdir.display()))
    }
}

fn run(repos: &mut Repos, job: Job) -> Done {
    match job {
        Job::Base { buf, path, coding } => {
            let result = base(repos, &path, coding);
            Done::Base { buf, path, result }
        }
        Job::Marks { buf, overlay, base, snap } => {
            let marks = marks(&base, &snap.text(), overlay);
            Done::Marks { buf, overlay, base, snap, marks }
        }
        Job::Log { view, buf, workdir, rel } => {
            let result = repos.for_workdir(&workdir).and_then(|r| log(r, &rel));
            Done::Log { view, buf, result }
        }
        Job::Show { view, buf, workdir, entry, coding } => {
            let result = repos.for_workdir(&workdir).and_then(|r| show(r, entry, coding));
            Done::Show { view, buf, result }
        }
        Job::Blame { buf, workdir, rel, head } => {
            let result = repos.for_workdir(&workdir).and_then(|r| blame(r, &rel, head));
            Done::Blame { buf, head, result }
        }
    }
}

/// gix のエラーを文字列に
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// ファイル `path` の場所と、HEAD での内容
fn base(repos: &mut Repos, path: &Path, coding: Coding) -> Result<Option<Base>, String> {
    // シンボリックリンクをたどったフォルダで探す（/var と /private/var のような違いをそろえる）
    let dir = path.parent().ok_or_else(|| tr!("The path has no directory"))?;
    let dir = syake_protocol::project::canonical(dir);
    let Some(repo) = repos.for_dir(&dir)? else { return Ok(None) };
    let workdir = repo.workdir().expect("作業ツリーのあるものだけ").to_path_buf();
    let name = path.file_name().ok_or_else(|| tr!("The path has no file name"))?;
    let full = dir.join(name);
    let rel = full
        .strip_prefix(&workdir)
        .or_else(|_| full.strip_prefix(syake_protocol::project::canonical(&workdir)))
        .map_err(|_| tr!("{path} is not in the work tree {tree}", path = full.display(), tree = workdir.display()))?;
    let rel: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    let rel = rel.join("/");
    // .git の中のファイル（COMMIT_EDITMSG など）は、作業ツリーのファイルではない
    if rel.split('/').next() == Some(".git") {
        return Ok(None);
    }
    let loc = Loc { workdir, git_dir: repo.git_dir().to_path_buf(), rel };
    let branch = repo.head_name().ok().flatten().map(|n| n.shorten().to_string());
    let head = match repo.head_id() {
        Ok(id) => id.detach(),
        // まだコミットが無い
        Err(_) if repo.head().map(|h| h.is_unborn()).unwrap_or(false) => {
            return Ok(Some(Base { loc, head: None, branch, text: None }));
        }
        Err(e) => return Err(err(e)),
    };
    let text = blob_at(repo, head, &loc.rel)?.and_then(|bytes| decode(&bytes, coding)).map(Arc::from);
    Ok(Some(Base { loc, head: Some(head), branch, text }))
}

/// コミット `commit` での `rel` の中身（無ければ None）
fn blob_at(repo: &gix::Repository, commit: ObjectId, rel: &str) -> Result<Option<Vec<u8>>, String> {
    let tree = repo.find_commit(commit).map_err(err)?.tree().map_err(err)?;
    let Some(entry) = tree.lookup_entry_by_path(rel).map_err(err)? else { return Ok(None) };
    if !entry.mode().is_blob() {
        return Ok(None);
    }
    Ok(Some(entry.object().map_err(err)?.detach().data))
}

/// バッファと同じ文字コードで読む（バイナリなら None）
fn decode(bytes: &[u8], coding: Coding) -> Option<String> {
    if file::looks_binary(bytes) {
        return None;
    }
    Some(file::decode_as(bytes, coding, &EditorConfig::default()).text)
}

impl MarkKind {
    /// 基準での行の範囲と、いまの行の範囲から決める
    pub fn of(old: &Range<usize>, new: &Range<usize>) -> Self {
        match (old.is_empty(), new.is_empty()) {
            (_, true) => Self::Removed,
            (true, false) => Self::Added,
            (false, false) => Self::Changed,
        }
    }
}

/// `base` から `text` への差分マーカー。`words` なら、行の中の変わった所も調べる
pub fn marks(base: &str, text: &str, words: bool) -> Vec<RawMark> {
    let old_starts = if words { merge::line_starts(base) } else { Vec::new() };
    let starts: Vec<usize> = std::iter::once(0).chain(text.match_indices('\n').map(|(i, _)| i + 1)).collect();
    // 行 `l` の先頭と、末尾（改行の前）
    let start_of = |l: usize| starts.get(l).copied().unwrap_or(text.len());
    let end_of = |l: usize| starts.get(l + 1).map_or(text.len(), |s| s - 1);
    merge::line_hunks(base, text)
        .into_iter()
        .map(|(old, new)| {
            let kind = MarkKind::of(&old, &new);
            let (start, end) = if new.is_empty() {
                (start_of(new.start), start_of(new.start))
            } else {
                (start_of(new.start), end_of(new.end - 1))
            };
            let (mut old_words, mut new_words) = Default::default();
            if words && kind == MarkKind::Changed {
                let (o, n) = refine::refine(&base[old_starts[old.start]..old_starts[old.end]], &text[start..end]);
                old_words = o;
                new_words = (new.start..)
                    .zip(n)
                    .flat_map(|(l, rs)| {
                        let s = start_of(l);
                        rs.into_iter().map(move |r| s + r.start..s + r.end)
                    })
                    .collect();
            }
            RawMark { kind, old, new, start, end, old_words, new_words }
        })
        .collect()
}

fn commit_info(c: &gix::Commit<'_>) -> Result<Commit, String> {
    let author = c.author().map_err(err)?;
    let time = author.time().map(|t| (t.seconds, t.offset)).unwrap_or_default();
    let summary = c.message().map_err(err)?.summary().to_string();
    Ok(Commit { id: c.id, author: author.name.to_string(), time, summary })
}

/// ファイルの履歴（`git log --follow` 相当）。HEAD から新しい順にたどり、ファイルの中身が最初の親と違う
/// コミットを集める。最初の親で見つからなければ改名を探し、それより前は改名前のパスで探す。
/// マージは、どれかの親と同じ中身なら出さない（git log と同じ）
fn log(repo: &gix::Repository, rel: &str) -> Result<Log, String> {
    use gix::revision::walk::Sorting;
    use gix::traverse::commit::simple::CommitTimeOrder;
    let head = repo.head_id().map_err(|_| tr!("No commits yet"))?;
    let walk = repo.rev_walk([head]).sorting(Sorting::ByCommitTime(CommitTimeOrder::NewestFirst)).all().map_err(err)?;
    let mut path = rel.to_string();
    let mut entries = Vec::new();
    let mut truncated = false;
    // コミットとパス → その中身の id（親を調べるときに、同じものを何度も引かないように）
    let mut cache: HashMap<(ObjectId, String), Option<ObjectId>> = HashMap::new();
    let mut id_at = |c: ObjectId, p: &str| -> Result<Option<ObjectId>, String> {
        if let Some(v) = cache.get(&(c, p.to_string())) {
            return Ok(*v);
        }
        let tree = repo.find_commit(c).map_err(err)?.tree().map_err(err)?;
        let v = tree.lookup_entry_by_path(p).map_err(err)?.filter(|e| e.mode().is_blob()).map(|e| e.object_id());
        cache.insert((c, p.to_string()), v);
        Ok(v)
    };
    for (n, info) in walk.enumerate() {
        if n >= LOG_MAX_VISIT || entries.len() >= LOG_MAX_ENTRIES {
            truncated = true;
            break;
        }
        let info = info.map_err(err)?;
        let Some(id) = id_at(info.id, &path)? else { continue };
        let parents: Vec<ObjectId> = info.parent_ids().map(|p| p.detach()).collect();
        let mut same = false;
        for p in &parents {
            if id_at(*p, &path)? == Some(id) {
                same = true;
                break;
            }
        }
        if same {
            continue;
        }
        let commit = repo.find_commit(info.id).map_err(err)?;
        let mut entry = LogEntry { commit: commit_info(&commit)?, path: path.clone(), parent: None };
        if let Some(&first) = parents.first() {
            let mut parent_path = path.clone();
            if id_at(first, &path)?.is_none()
                && let Some(src) = renamed_from(repo, first, info.id, &path)?
            {
                parent_path = src;
            }
            entry.parent = Some((first, parent_path.clone()));
            path = parent_path;
        }
        entries.push(entry);
    }
    Ok(Log { entries, truncated })
}

/// `parent` から `commit` で、`path` に改名したなら、改名前のパス
fn renamed_from(
    repo: &gix::Repository,
    parent: ObjectId,
    commit: ObjectId,
    path: &str,
) -> Result<Option<String>, String> {
    use gix::object::tree::diff::ChangeDetached;
    let old = repo.find_commit(parent).map_err(err)?.tree().map_err(err)?;
    let new = repo.find_commit(commit).map_err(err)?.tree().map_err(err)?;
    let opts = gix::diff::Options::default().with_rewrites(Some(Default::default()));
    let changes = repo.diff_tree_to_tree(&old, &new, opts).map_err(err)?;
    Ok(changes.into_iter().find_map(|c| match c {
        ChangeDetached::Rewrite { source_location, location, copy: false, .. } if location == path => {
            Some(source_location.to_string())
        }
        _ => None,
    }))
}

/// あるコミットでのファイルの変更
fn show(repo: &gix::Repository, entry: LogEntry, coding: Coding) -> Result<Show, String> {
    let read = |c: ObjectId, p: &str| -> Result<String, String> {
        let bytes = blob_at(repo, c, p)?.unwrap_or_default();
        Ok(decode(&bytes, coding).unwrap_or_else(|| tr!("(binary file)\n")))
    };
    let new = read(entry.commit.id, &entry.path)?;
    let old = match &entry.parent {
        Some((p, path)) => read(*p, path)?,
        None => String::new(),
    };
    let message = repo.find_commit(entry.commit.id).map_err(err)?.message_raw().map_err(err)?.to_string();
    Ok(Show { entry, message, old, new })
}

/// HEAD の内容の blame（改名もたどる）
fn blame(repo: &gix::Repository, rel: &str, head: ObjectId) -> Result<Blame, String> {
    use gix::bstr::ByteSlice;
    let opts = gix::repository::blame_file::Options { rewrites: Some(Default::default()), ..Default::default() };
    let out = repo.blame_file(rel.as_bytes().as_bstr(), head, opts).map_err(err)?;
    let mut commits: Vec<Commit> = Vec::new();
    let mut index: HashMap<ObjectId, u32> = HashMap::new();
    let mut lines: Vec<u32> = Vec::new();
    for e in &out.entries {
        let i = match index.get(&e.commit_id) {
            Some(i) => *i,
            None => {
                let c = repo.find_commit(e.commit_id).map_err(err)?;
                commits.push(commit_info(&c)?);
                let i = commits.len() as u32 - 1;
                index.insert(e.commit_id, i);
                i
            }
        };
        let at = e.start_in_blamed_file as usize;
        if lines.len() < at + e.len.get() as usize {
            lines.resize(at + e.len.get() as usize, u32::MAX);
        }
        lines[at..at + e.len.get() as usize].fill(i);
    }
    Ok(Blame { lines, commits })
}

/// UNIX 時刻（秒）の日付（`2026-12-17`）
pub fn date(secs: i64) -> String {
    // Howard Hinnant の civil_from_days
    let z = secs.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 日付() {
        assert_eq!(date(0), "1970-01-01");
        assert_eq!(date(1_766_000_000), "2025-12-17");
        assert_eq!(date(951_782_400), "2000-02-29");
        assert_eq!(date(-86_400), "1969-12-31");
    }

    #[test]
    fn 差分マーカー() {
        let base = "a\nb\nc\nd\n";
        // b を変え、d の後ろに e を加え、a を消した
        let m = marks(base, "B\nc\nd\ne\n", false);
        let kinds: Vec<(MarkKind, Range<usize>, Range<usize>)> =
            m.iter().map(|m| (m.kind, m.old.clone(), m.new.clone())).collect();
        assert_eq!(kinds, [(MarkKind::Changed, 0..2, 0..1), (MarkKind::Added, 4..4, 3..4)]);
        assert_eq!((m[0].start, m[0].end), (0, 1));
        assert_eq!((m[1].start, m[1].end), (6, 7));
        // 消しただけなら、後ろの行の先頭
        let m = marks(base, "a\nd\n", false);
        assert_eq!((m[0].kind, m[0].new.clone(), m[0].start, m[0].end), (MarkKind::Removed, 1..1, 2, 2));
        // 末尾を消した
        let m = marks(base, "a\nb\n", false);
        assert_eq!((m[0].kind, m[0].start), (MarkKind::Removed, 4));
        assert!(marks(base, base, false).is_empty());
    }
}
