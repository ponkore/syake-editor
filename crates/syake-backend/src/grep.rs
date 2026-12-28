//! フォルダの下のファイルをまとめて探す（`M-x project-search`）。外部の rg は呼ばず、ripgrep の部品（ignore クレート）で
//! ファイルをたどり、regex クレートで探す。
//!
//! - 裏のスレッドで動かし、見つけたものを溜めて、[`TICK`] ごとと、終わったときに編集スレッドを起こす。動かすのは 1 つだけ
//!   （新しく始めたら前のものは止める）
//! - `.gitignore`、`.ignore`、git の全体の除外の設定に合うファイルと、`.git`、バイナリファイルは除く。`.` で始まるファイルは探す。
//!   シンボリックリンクはたどらない
//! - 開いているファイルは、バッファの内容（スナップショット）を探す（未保存の変更も、文字コードの指定も効く）
//! - 1 行ずつ探す（一致は行をまたがない。ripgrep と同じ）。行と桁は、バッファにしたときのもの（桁は行の先頭からのバイト）

use std::borrow::Cow;
use std::collections::HashMap;
use std::io::Read;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ignore::overrides::Override;
use ignore::{WalkBuilder, WalkState};
use regex::{Captures, Regex};
use syake_buffer::Snapshot;

use crate::file::{self, Coding, EditorConfig};

/// 起こしてもらう
pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// 一覧に出す行の数の上限
pub const MAX_LINES: usize = 10_000;
/// 途中の結果を渡す間隔
const TICK: Duration = Duration::from_millis(100);
/// これより大きいファイルは探さない
const MAX_FILE: u64 = 64 * 1024 * 1024;
/// 一覧に出す 1 行の長さ（文字の数）の上限と、一致がそれより後ろにあるときに前に残す長さ
const MAX_TEXT: usize = 240;
const LEAD: usize = 40;

/// 一致を置き換えた後の文字列を作る
pub type Replacer = Box<dyn Fn(&Captures) -> String + Send + Sync>;

/// 探すもの
pub struct Request {
    pub re: Regex,
    /// 置き換えるなら、置き換えた後の文字列の作り方
    pub replace: Option<Replacer>,
    /// 探すフォルダ
    pub root: PathBuf,
    /// ファイルの絞り込み（`*.rs` など。無ければすべて）
    pub filter: Option<Override>,
    /// 開いているファイルの内容（パスは [`key`] の形）
    pub buffers: HashMap<PathBuf, Snapshot>,
    /// 中身から推測する前に試す文字コード（設定の files.charset）
    pub coding: Option<Coding>,
}

/// 行の置き換え
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    /// 行の中の一致（バイト）と、置き換えた後の文字列（前から順に）
    pub edits: Vec<(Range<usize>, String)>,
    /// 置き換えた後の行の、一覧に出す文字と、その中の置き換えた所
    pub text: String,
    pub marks: Vec<Range<usize>>,
}

/// 一致のある行
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub line: usize,
    /// 最初の一致の桁（行の先頭からのバイトと、文字の数）
    pub col: usize,
    pub chars: usize,
    /// 一覧に出す文字（前の空白を除き、長ければ一致の前後だけ）と、その中の一致
    pub text: String,
    pub marks: Vec<Range<usize>>,
    /// この行の一致の数
    pub count: usize,
    /// 行のハッシュ（[`line_hash`]。置き換えるときに、変わっていないかを確かめる）
    pub hash: u64,
    /// 置き換え（置き換えるときだけ）
    pub change: Option<Change>,
}

/// 一致のあるファイル
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileHits {
    /// 探したフォルダからの相対パス
    pub rel: PathBuf,
    pub lines: Vec<Line>,
}

/// 前に受け取ってから見つかったもの
#[derive(Debug, Default)]
pub struct Progress {
    /// 一致のあるファイル（この中ではパスの順。1 つのファイルは、分けずに渡す）
    pub files: Vec<FileHits>,
    /// 初めからの、調べたファイルの数
    pub searched: usize,
    /// 終わったなら、そのようす
    pub end: Option<End>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct End {
    /// 読めなかったか、大きすぎて探さなかったファイルの数
    pub skipped: usize,
    /// 行の数が上限を超えたので、途中でやめた
    pub truncated: bool,
}

/// 動いている検索と、その途中の結果
#[derive(Default)]
struct Job {
    stop: AtomicBool,
    /// 途中の結果を渡すときになった
    due: AtomicBool,
    searched: AtomicUsize,
    out: Mutex<(Vec<FileHits>, Option<End>)>,
}

impl Job {
    fn take(&self) -> Progress {
        let (mut files, end) = {
            let mut out = self.out.lock().expect("毒されない");
            (std::mem::take(&mut out.0), out.1.take())
        };
        files.sort_by(|a, b| a.rel.cmp(&b.rel));
        Progress { files, searched: self.searched.load(Ordering::Relaxed), end }
    }
}

pub struct GrepJobs {
    wake: Option<Wake>,
    running: Option<Arc<Job>>,
    tick: Duration,
}

impl Default for GrepJobs {
    fn default() -> Self {
        GrepJobs { wake: None, running: None, tick: TICK }
    }
}

impl GrepJobs {
    pub fn set_wake(&mut self, w: Wake) {
        self.wake = Some(w);
    }

    /// 途中の結果を渡す間隔を変える（テスト用）
    #[cfg(test)]
    pub fn set_tick(&mut self, tick: Duration) {
        self.tick = tick;
    }

    /// 編集スレッドを起こす
    pub fn wake(&self) {
        if let Some(w) = &self.wake {
            w();
        }
    }

    /// 探し始める（前のものは止める）
    pub fn start(&mut self, req: Request) -> std::io::Result<()> {
        self.cancel();
        let job = Arc::new(Job::default());
        let (j, wake, tick) = (job.clone(), self.wake.clone(), self.tick);
        std::thread::Builder::new().name("search".into()).spawn(move || {
            let wake = || {
                if let Some(w) = &wake {
                    w();
                }
            };
            let end = run(&req, &j, tick, &wake);
            // 開いているファイルのスナップショットを、結果を渡す前に手放す
            drop(req);
            j.out.lock().expect("毒されない").1 = Some(end);
            wake();
        })?;
        self.running = Some(job);
        Ok(())
    }

    /// 止める（まだ渡していない結果は捨てる）
    pub fn cancel(&mut self) {
        if let Some(job) = self.running.take() {
            job.stop.store(true, Ordering::Relaxed);
        }
    }

    /// 渡すときになったか、終わっていれば、前に受け取ってから見つかったもの（止めたものは除く）
    pub fn poll(&mut self) -> Option<Progress> {
        let job = self.running.as_ref()?;
        let due = job.due.swap(false, Ordering::Relaxed);
        if !due && job.out.lock().expect("毒されない").1.is_none() {
            return None;
        }
        let p = job.take();
        if p.end.is_some() {
            self.running = None;
        }
        Some(p)
    }
}

/// 開いているファイルと突き合わせるときのパス（リンクをたどったもの。Windows では大文字と小文字を区別しない）
pub fn key(path: &Path) -> PathBuf {
    fold_case(&syake_protocol::project::canonical(path))
}

fn fold_case(path: &Path) -> PathBuf {
    if cfg!(windows) { path.to_string_lossy().to_lowercase().into() } else { path.to_path_buf() }
}

/// `root` の下のファイルを探して、`job` に溜める。`tick` ごとに `wake` を呼ぶ
fn run(req: &Request, job: &Job, tick: Duration, wake: &(dyn Fn() + Sync)) -> End {
    let root = syake_protocol::project::canonical(&req.root);
    let (started, tick, told) = (Instant::now(), tick.as_millis() as u64, AtomicU64::new(0));
    let (lines, skipped, truncated) = (AtomicUsize::new(0), AtomicUsize::new(0), AtomicBool::new(false));
    let mut walk = WalkBuilder::new(&root);
    // git のリポジトリでなくても .gitignore を読む
    let filter = req.filter.clone();
    walk.hidden(false).require_git(false).filter_entry(move |e| {
        let dir = e.file_type().is_some_and(|t| t.is_dir());
        // 絞り込みの `!名前` で除いたフォルダには入らない
        e.file_name() != ".git"
            && (e.depth() == 0 || filter.as_ref().is_none_or(|f| !f.matched(e.path(), dir).is_ignore()))
    });
    walk.threads(std::thread::available_parallelism().map_or(1, |n| n.get()).min(8));
    walk.build_parallel().run(|| {
        Box::new(|entry| {
            if job.stop.load(Ordering::Relaxed) || truncated.load(Ordering::Relaxed) {
                return WalkState::Quit;
            }
            let (now, last) = (started.elapsed().as_millis() as u64, told.load(Ordering::Relaxed));
            if now >= last + tick && told.compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed).is_ok() {
                job.due.store(true, Ordering::Relaxed);
                wake();
            }
            let Ok(entry) = entry else {
                skipped.fetch_add(1, Ordering::Relaxed);
                return WalkState::Continue;
            };
            let path = entry.path();
            if !entry.file_type().is_some_and(|t| t.is_file()) {
                return WalkState::Continue;
            }
            job.searched.fetch_add(1, Ordering::Relaxed);
            let text = match req.buffers.get(&fold_case(path)) {
                Some(s) => Some(s.text()),
                None => match read(path, entry.metadata().map_or(0, |m| m.len()), &req.re, req.coding) {
                    Ok(t) => t,
                    Err(()) => {
                        skipped.fetch_add(1, Ordering::Relaxed);
                        return WalkState::Continue;
                    }
                },
            };
            let Some(mut found) = text.map(|t| find_lines(&t, &req.re, req.replace.as_ref())).filter(|l| !l.is_empty())
            else {
                return WalkState::Continue;
            };
            let before = lines.fetch_add(found.len(), Ordering::Relaxed);
            if before + found.len() > MAX_LINES {
                truncated.store(true, Ordering::Relaxed);
                found.truncate(MAX_LINES.saturating_sub(before));
            }
            if !found.is_empty() {
                let rel = path.strip_prefix(&root).unwrap_or(path).to_path_buf();
                job.out.lock().expect("毒されない").0.push(FileHits { rel, lines: found });
            }
            WalkState::Continue
        })
    });
    End { skipped: skipped.into_inner(), truncated: truncated.into_inner() }
}

/// 1 つのファイルの一致（テスト用）
#[cfg(test)]
pub fn hits(rel: &str, text: &str, re: &str) -> FileHits {
    FileHits { rel: rel.into(), lines: find_lines(text, &Regex::new(re).expect("正しい"), None) }
}

/// ファイルを読む。一致が無いかバイナリなら None、読めないか大きすぎれば Err
fn read(path: &Path, len: u64, re: &Regex, coding: Option<Coding>) -> Result<Option<String>, ()> {
    if len > MAX_FILE {
        return Err(());
    }
    let Some(bytes) = read_text(path, len).map_err(|_| ())? else { return Ok(None) };
    // ほとんどのファイルは UTF-8 なので、写さずに確かめる。ほかの文字コードらしいものは、開くときと同じに読む
    // （ESC は ISO-2022-JP、先頭の EF、FE、FF は BOM かもしれない）
    let text = match std::str::from_utf8(&bytes) {
        Ok(s) if !bytes.contains(&0x1B) && !matches!(bytes.first(), Some(0xEF | 0xFE | 0xFF)) => {
            if bytes.contains(&b'\r') { Cow::Owned(s.replace("\r\n", "\n")) } else { Cow::Borrowed(s) }
        }
        _ => {
            // BOM があれば文字コードは決まっている。.editorconfig は上のフォルダまで読みに行くので、要るときだけ調べる
            // （BOM の付いたファイルが何千もあると、検索の時間の半分近くになる）
            let bom = encoding_rs::Encoding::for_bom(&bytes).is_some();
            let mut ec = if bom { EditorConfig::default() } else { EditorConfig::for_path(path) };
            ec.charset = ec.charset.or(coding.map(|c| (c.charset, c.bom)));
            Cow::Owned(file::decode(&bytes, &ec).text)
        }
    };
    Ok(re.is_match(&text).then(|| text.into_owned()))
}

/// ファイルの中身。バイナリなら None（先頭だけを読んで見分ける。画像などの大きなファイルを、すべて読まずに済む）
fn read_text(path: &Path, len: u64) -> std::io::Result<Option<Vec<u8>>> {
    let mut f = std::fs::File::open(path)?;
    let mut bytes = Vec::with_capacity(len.min(file::SNIFF as u64) as usize);
    f.by_ref().take(file::SNIFF as u64).read_to_end(&mut bytes)?;
    if file::looks_binary(&bytes) {
        return Ok(None);
    }
    if bytes.len() == file::SNIFF {
        bytes.reserve(len as usize - file::SNIFF.min(len as usize) + 1);
        f.read_to_end(&mut bytes)?;
    }
    Ok(Some(bytes))
}

/// 一致のある行をすべて（長さ 0 の一致は除く）
fn find_lines(text: &str, re: &Regex, replace: Option<&Replacer>) -> Vec<Line> {
    let mut out = Vec::new();
    for (i, line) in text.split('\n').enumerate() {
        let hits: Vec<Range<usize>> = re.find_iter(line).map(|m| m.range()).filter(|r| !r.is_empty()).collect();
        let Some(first) = hits.first() else { continue };
        let (col, chars) = (first.start, line[..first.start].chars().count());
        let change = replace.map(|f| change(line, re, f));
        let (text, marks) = excerpt(line, &hits);
        out.push(Line { line: i, col, chars, text, marks, count: hits.len(), hash: line_hash(line), change });
        if out.len() > MAX_LINES {
            break;
        }
    }
    out
}

/// 行の一致をすべて置き換えたもの（長さ 0 の一致は除く）
fn change(line: &str, re: &Regex, f: &Replacer) -> Change {
    let edits: Vec<(Range<usize>, String)> = re
        .captures_iter(line)
        .map(|c| (c.get(0).expect("全体はいつもある").range(), c))
        .filter(|(r, _)| !r.is_empty())
        .map(|(r, c)| (r, f(&c)))
        .collect();
    let (mut new, mut hits, mut at) = (String::with_capacity(line.len()), Vec::with_capacity(edits.len()), 0);
    for (r, to) in &edits {
        new.push_str(&line[at..r.start]);
        let start = new.len();
        // 一覧では 1 行に見せる
        new.push_str(&to.replace('\n', "↵"));
        hits.push(start..new.len());
        at = r.end;
    }
    new.push_str(&line[at..]);
    let (text, marks) = excerpt(&new, &hits);
    Change { edits, text, marks }
}

/// 行が変わっていないかを確かめるためのハッシュ（改行コードが混ざったファイルの `\r` は除く。バッファでは残ることがある）
pub fn line_hash(line: &str) -> u64 {
    file::hash(line.strip_suffix('\r').unwrap_or(line).as_bytes())
}

/// 一覧に出す文字と、その中の一致。前後の空白を除き（一致が空白なら残す）、長ければ最初の一致の前後だけにする
fn excerpt(line: &str, hits: &[Range<usize>]) -> (String, Vec<Range<usize>>) {
    let first = hits[0].start;
    let mut start = (line.len() - line.trim_start().len()).min(first);
    let end = line.trim_end().len().max(hits[0].end);
    let mut out = String::new();
    // 一致が 1 行の幅に入らないほど後ろなら、その少し前から出す
    if line[start..hits[0].end].chars().count() > MAX_TEXT
        && let Some((n, _)) = line[start..first].char_indices().rev().nth(LEAD - 1)
        && n > 0
    {
        start += n;
        out.push('…');
    }
    let lead = out.len();
    let cut = line[start..end].char_indices().nth(MAX_TEXT).map_or(end, |(n, _)| start + n);
    out.push_str(&line[start..cut]);
    if cut < end {
        out.push('…');
    }
    let marks = hits
        .iter()
        .take_while(|r| r.start < cut)
        .map(|r| r.start - start + lead..r.end.min(cut) - start + lead)
        .collect();
    (out, marks)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ignore::overrides::OverrideBuilder;
    use syake_buffer::Buffer;

    struct Tmp(PathBuf);
    impl Tmp {
        fn new(name: &str) -> Self {
            let p = std::env::temp_dir().join(format!("syake-grep-test-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p).unwrap();
            Tmp(p)
        }
        fn write(&self, name: &str, text: impl AsRef<[u8]>) {
            let p = self.0.join(name);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        fn req(&self, re: &str) -> Request {
            Request {
                re: regex::RegexBuilder::new(re).multi_line(true).build().unwrap(),
                replace: None,
                root: self.0.clone(),
                filter: None,
                buffers: HashMap::new(),
                coding: None,
            }
        }
    }
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// `ファイル:行:桁` の並び（行は 1 から）
    fn list(f: &Progress) -> Vec<String> {
        let rel = |p: &Path| p.to_string_lossy().replace('\\', "/");
        f.files
            .iter()
            .flat_map(|f| f.lines.iter().map(move |l| format!("{}:{}:{}", rel(&f.rel), l.line + 1, l.col)))
            .collect()
    }

    fn go(r: &Request) -> Progress {
        let job = Job::default();
        let end = run(r, &job, TICK, &|| ());
        Progress { end: Some(end), ..job.take() }
    }

    fn matches(f: &Progress) -> usize {
        f.files.iter().flat_map(|f| &f.lines).map(|l| l.count).sum()
    }

    #[test]
    fn 除くファイルを除いて_パスの順に並べる() {
        let t = Tmp::new("walk");
        t.write("b.txt", "x\nfoo foo\n");
        t.write("a/z.txt", "  foo\n");
        t.write(".github/ci.yml", "foo");
        t.write(".gitignore", "target\n*.log\n");
        t.write("target/x.txt", "foo");
        t.write("a/y.log", "foo");
        t.write(".git/config", "foo");
        t.write("bin", b"foo\0foo");
        let f = go(&t.req("foo"));
        assert_eq!(list(&f), [".github/ci.yml:1:0", "a/z.txt:1:2", "b.txt:2:0"]);
        assert_eq!((matches(&f), f.searched, f.end), (4, 5, Some(End::default())));
        // 絞り込み。.gitignore で除いたものは、指定しても出さない
        let mut r = t.req("foo");
        let root = syake_protocol::project::canonical(&t.0);
        let filter = |gs: &[&str]| {
            let mut b = OverrideBuilder::new(&root);
            for g in gs {
                b.add(g).unwrap();
            }
            Some(b.build().unwrap())
        };
        r.filter = filter(&["*.txt", "*.log"]);
        assert_eq!(list(&go(&r)), ["a/z.txt:1:2", "b.txt:2:0"]);
        r.filter = filter(&["!*.txt"]);
        assert_eq!(list(&go(&r)), [".github/ci.yml:1:0"]);
        r.filter = filter(&["!a", "!.github"]);
        assert_eq!(list(&go(&r)), ["b.txt:2:0"]);
    }

    #[test]
    fn 文字コードと改行と行の頭と末尾() {
        let t = Tmp::new("coding");
        let (sjis, ..) = encoding_rs::SHIFT_JIS.encode("これは日本語の文章です。\n設定を読み込む処理\n");
        t.write("sjis.txt", &sjis);
        t.write("bom.txt", "\u{feff}設定\r\nx設定\r\n");
        t.write("crlf.txt", "設定\r\n");
        assert_eq!(list(&go(&t.req("^設定"))), ["bom.txt:1:0", "crlf.txt:1:0", "sjis.txt:2:0"]);
        assert_eq!(list(&go(&t.req("設定$"))), ["bom.txt:1:0", "bom.txt:2:1", "crlf.txt:1:0"]);
        // 行をまたがない
        assert!(go(&t.req(r"設定\s+x")).files.is_empty());
    }

    #[test]
    fn バイナリは先頭で見分け_長いファイルは最後まで探す() {
        let t = Tmp::new("sniff");
        let n = file::SNIFF;
        // 先頭の NUL はバイナリ。それより後ろの NUL は、開くときと同じくテキスト
        t.write("a.bin", [vec![b'x'; n - 1], vec![0], b"\nfoo".to_vec()].concat());
        t.write("b.txt", [vec![b'x'; n], b"\nfoo\0".to_vec()].concat());
        // ちょうど境目にまたがる一致
        for (i, len) in [n - 3, n - 1, n, n + 1].into_iter().enumerate() {
            t.write(&format!("c{i}.txt"), [vec![b'x'; len], b"foo".to_vec()].concat());
        }
        t.write("empty.txt", "");
        let cols = [n - 3, n - 1, n, n + 1].into_iter().enumerate().map(|(i, c)| format!("c{i}.txt:1:{c}"));
        let want: Vec<_> = ["b.txt:2:0".to_string()].into_iter().chain(cols).collect();
        assert_eq!(list(&go(&t.req("foo"))), want);
    }

    #[test]
    fn 文字コードの指定より_bom_が優先する() {
        let t = Tmp::new("bom");
        t.write(".editorconfig", "root = true\n[*]\ncharset = latin1\n");
        t.write("utf8.txt", "\u{feff}x\r\n設定\r\n");
        let utf16: Vec<u8> = "\u{feff}x\r\n設定\r\n".encode_utf16().flat_map(u16::to_le_bytes).collect();
        t.write("utf16.txt", utf16);
        // BOM が無ければ、指定のとおりに読む（Shift_JIS とは推測しない）
        t.write("sjis.txt", encoding_rs::SHIFT_JIS.encode("これは日本語の文章です。\n設定\n").0);
        assert_eq!(list(&go(&t.req("^設定$"))), ["utf16.txt:2:0", "utf8.txt:2:0"]);
        t.write(".editorconfig", "root = true\n");
        assert_eq!(list(&go(&t.req("^設定$"))), ["sjis.txt:2:0", "utf16.txt:2:0", "utf8.txt:2:0"]);
    }

    #[test]
    fn 開いているファイルはバッファの内容を探す() {
        let t = Tmp::new("buffer");
        t.write("a.txt", "old\n");
        let mut r = t.req("new");
        r.buffers.insert(key(&t.0.join("a.txt")), Buffer::from_text("x\nnew\n").snapshot());
        assert_eq!(list(&go(&r)), ["a.txt:2:0"]);
        r.re = Regex::new("old").unwrap();
        assert!(go(&r).files.is_empty());
    }

    #[test]
    fn 上限で止め_止めれば結果を出さない() {
        let t = Tmp::new("limit");
        t.write("a.txt", "foo\n".repeat(MAX_LINES + 5));
        let f = go(&t.req("foo"));
        assert!(f.end.unwrap().truncated);
        assert_eq!(matches(&f), MAX_LINES);
        let job = Job { stop: true.into(), ..Default::default() };
        run(&t.req("foo"), &job, TICK, &|| ());
        assert!(job.take().files.is_empty());
        let mut j = GrepJobs::default();
        j.start(t.req("foo")).unwrap();
        j.cancel();
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert!(j.poll().is_none());
    }

    #[test]
    fn 途中の結果を_重ならずに渡す() {
        let t = Tmp::new("stream");
        for i in 0..300 {
            t.write(&format!("d{}/{i:03}.txt", i % 7), "foo\nbar\nfoo\n");
        }
        let mut j = GrepJobs::default();
        let woken = Arc::new(AtomicUsize::new(0));
        let w = woken.clone();
        j.set_wake(Arc::new(move || {
            w.fetch_add(1, Ordering::Relaxed);
        }));
        j.set_tick(Duration::ZERO);
        j.start(t.req("foo")).unwrap();
        let (mut all, mut searched, until) = (Vec::new(), 0, Instant::now() + Duration::from_secs(20));
        loop {
            assert!(Instant::now() < until, "検索が終わらない");
            let Some(p) = j.poll() else { continue };
            assert!(p.searched >= searched && p.files.is_sorted_by(|a, b| a.rel < b.rel));
            searched = p.searched;
            all.extend(p.files);
            if p.end.is_some() {
                break;
            }
        }
        assert!(j.poll().is_none() && woken.load(Ordering::Relaxed) > 1);
        all.sort_by(|a, b| a.rel.cmp(&b.rel));
        assert_eq!((searched, all), (300, go(&t.req("foo")).files));
    }

    #[test]
    fn 長い行は一致の前後だけにする() {
        let one = |line: &str, re: &str| find_lines(line, &Regex::new(re).unwrap(), None).remove(0);
        let l = one("\t  let x = 日本; // 日本  ", "日本");
        assert_eq!(l.text, "let x = 日本; // 日本");
        assert_eq!(l.marks.iter().map(|r| &l.text[r.clone()]).collect::<Vec<_>>(), ["日本", "日本"]);
        assert_eq!((l.col, l.chars, l.count), (11, 11, 2));
        let long = format!("{}foo{}foo", "あ".repeat(500), "い".repeat(500));
        let l = one(&long, "foo");
        assert!(l.text.starts_with("…あ") && l.text.ends_with("い…"), "{}", l.text);
        assert_eq!(l.text.chars().count(), MAX_TEXT + 2);
        assert_eq!(l.marks.len(), 1);
        assert_eq!(&l.text[l.marks[0].clone()], "foo");
        assert_eq!((l.col, l.chars, l.count), (1500, 500, 2));
        // 置き換えた後の行
        let f: Replacer = Box::new(|c| format!("<{}>\n", &c[1]));
        let l = find_lines("  a1 a2", &Regex::new(r"a(\d)").unwrap(), Some(&f)).remove(0);
        let c = l.change.unwrap();
        assert_eq!(c.edits, [(2..4, "<1>\n".to_string()), (5..7, "<2>\n".to_string())]);
        assert_eq!((c.text.as_str(), l.hash), ("<1>↵ <2>↵", line_hash("  a1 a2\r")));
        assert_eq!(c.marks.iter().map(|r| &c.text[r.clone()]).collect::<Vec<_>>(), ["<1>↵", "<2>↵"]);
        // 行がすべて消える
        let f: Replacer = Box::new(|_| String::new());
        let l = find_lines("   xx  ", &Regex::new("x+").unwrap(), Some(&f)).remove(0);
        assert_eq!(l.change.unwrap().text, "");
        // 一致そのものが長い、空白だけの一致
        assert_eq!(one(&"x".repeat(1000), "x+").marks, vec![0..MAX_TEXT]);
        assert_eq!(one("a  ", " +$").text, "a  ");
    }
}
