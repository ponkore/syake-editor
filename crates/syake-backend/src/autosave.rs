//! 自動保存（docs/concept-r4.md §5-14）。
//!
//! バックエンドは全クライアントのバッファを 1 つのプロセスで持つので、落ちるとすべての未保存の変更が失われる。
//! そこで、未保存のファイルのバッファを状態のフォルダ（`<状態>/autosave/`、本人だけが読める）に書き出しておく。
//! 元のファイルの隣には置かない（エージェントや git に見つからないように）。
//!
//! - いつ: 最後の編集から [`IDLE`] たったとき、または前に書き出してから [`EDITS`] 回編集したとき。
//!   バックエンドを止めるときにも書き出す
//! - どうやって: スナップショットを取り、書き出し用のスレッドで書く（編集を止めない）。一時ファイルに書いて置き換える
//! - 形式: 先頭に `syake-autosave 1` と `名前: 値` の行、空行、その後に本文（UTF-8、改行は `\n`）。
//!   壊れたときに手で取り出せるように、テキストにする
//! - 名前: 元のファイルの絶対パスのハッシュ（FNV-1a。Rust の版で変わらないもの）とファイル名
//! - 消すとき: 保存した、変更を戻した（未保存の変更が無くなった）、バッファを閉じた（変更を捨てた）

use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use syake_i18n::tr;

use syake_buffer::Snapshot;

/// 最後の編集からこの時間たったら書き出す
pub const IDLE: Duration = Duration::from_secs(2);

/// 前に書き出してからこの回数の編集をしたら、続けて編集していても書き出す
pub const EDITS: u64 = 300;

const MAGIC: &str = "syake-autosave 1";

/// 自動保存の中身
#[derive(Debug, PartialEq, Eq)]
pub struct Record {
    /// 元のファイル
    pub path: PathBuf,
    /// 書き出した時点で、バッファが基準にしていたディスクの内容のハッシュ（新しいファイルは None）
    pub disk_hash: Option<u64>,
    /// 書き出した時刻（UNIX 時刻のミリ秒）
    pub time_ms: u64,
    /// 本文（見出しだけを読んだときは空）
    pub text: String,
}

impl Record {
    /// どれだけ前に書き出したか（`3 分前`）
    pub fn ago(&self) -> String {
        ago(self.time_ms)
    }
}

/// 時刻（[`now_ms`] の値）が、どれだけ前か（`3 分前`）
pub fn ago(time_ms: u64) -> String {
    let s = now_ms().saturating_sub(time_ms) / 1000;
    match s {
        0..60 => tr!("{n} seconds ago", n = s),
        60..3600 => tr!("{n} minutes ago", n = s / 60),
        3600..86_400 => tr!("{n} hours ago", n = s / 3600),
        _ => tr!("{n} days ago", n = s / 86_400),
    }
}

/// 時刻（[`now_ms`] の値）を、時計の形にする（`14:05:02`。今日でなければ `12-25 14:05`）
pub fn clock(time_ms: u64) -> String {
    use jiff::{Timestamp, ZonedDateTime, tz::TimeZone};
    let Ok(t) = Timestamp::from_millisecond(time_ms as i64) else { return String::new() };
    let t = t.to_zoned_datetime(TimeZone::system());
    let today = t.date() == ZonedDateTime::now().date();
    t.strftime(if today { "%H:%M:%S" } else { "%m-%d %H:%M" }).to_string()
}

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}

/// 比べるためのパス（親のフォルダをたどったもの。/var と /private/var のようなシンボリックリンクをそろえる）
pub fn key_path(path: &Path) -> PathBuf {
    match (
        path.parent().and_then(|p| p.canonicalize().ok()).map(|c| syake_protocol::project::simplify(&c)),
        path.file_name(),
    ) {
        (Some(dir), Some(name)) => dir.join(name),
        _ => path.to_path_buf(),
    }
}

/// FNV-1a（64 ビット）
pub fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3))
}

/// 自動保存のファイルの名前
pub fn file_name_for(path: &Path) -> String {
    format!("{}.autosave", stem_for(path))
}

/// 状態のフォルダに置く、`path` のためのファイルの名前（拡張子を除く）
pub fn stem_for(path: &Path) -> String {
    let p = key_path(path);
    // Windows のパスは大文字と小文字を区別しない
    let h = if cfg!(windows) {
        fnv1a(p.to_string_lossy().to_lowercase().as_bytes())
    } else {
        fnv1a(p.as_os_str().as_encoded_bytes())
    };
    let name: String = p
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
        .chars()
        .map(|c| if c.is_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '_' })
        .take(40)
        .collect();
    format!("{h:016x}-{name}")
}

fn header(path: &Path, disk_hash: Option<u64>, time_ms: u64) -> String {
    let hash = disk_hash.map_or("none".into(), |h| format!("{h:016x}"));
    format!("{MAGIC}\npath: {}\ndisk-hash: {hash}\ntime: {time_ms}\n\n", key_path(path).display())
}

/// 見出しを読む。`body` が true なら本文も読む
fn read_record(r: &mut impl BufRead, body: bool) -> Option<Record> {
    let mut line = String::new();
    r.read_line(&mut line).ok()?;
    if line.trim_end() != MAGIC {
        return None;
    }
    let (mut path, mut disk_hash, mut time_ms) = (None, None, 0);
    loop {
        line.clear();
        if r.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let l = line.trim_end_matches(['\r', '\n']);
        if l.is_empty() {
            break;
        }
        let (k, v) = l.split_once(": ")?;
        match k {
            "path" => path = Some(PathBuf::from(v)),
            "disk-hash" => disk_hash = u64::from_str_radix(v, 16).ok(),
            "time" => time_ms = v.parse().ok()?,
            _ => {}
        }
    }
    let mut text = String::new();
    if body {
        r.read_to_string(&mut text).ok()?;
    }
    Some(Record { path: path?, disk_hash, time_ms, text })
}

enum Job {
    Write {
        file: PathBuf,
        header: String,
        snap: Snapshot,
    },
    /// できているものを書く（undo の履歴）
    Raw {
        file: PathBuf,
        bytes: Vec<u8>,
    },
    Remove(PathBuf),
    Flush(mpsc::Sender<()>),
}

fn run_job(job: Job) {
    match job {
        Job::Write { file, header, snap } => {
            let parts = std::iter::once(header.as_bytes()).chain(snap.chunks().map(str::as_bytes));
            if let Err(e) = write_atomic(&file, parts) {
                log!("自動保存を書けない（{}）: {e}", file.display());
            }
        }
        Job::Raw { file, bytes } => {
            if let Err(e) = write_atomic(&file, std::iter::once(&bytes[..])) {
                log!("{} を書けない: {e}", file.display());
            }
        }
        Job::Remove(file) => match std::fs::remove_file(&file) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => log!("自動保存を消せない（{}）: {e}", file.display()),
        },
        Job::Flush(done) => {
            let _ = done.send(());
        }
    }
}

fn write_atomic<'a>(file: &Path, parts: impl Iterator<Item = &'a [u8]>) -> io::Result<()> {
    let tmp = file.with_extension(format!("{}.tmp", std::process::id()));
    let r = (|| {
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
        let mut w = io::BufWriter::new(opts.open(&tmp)?);
        for p in parts {
            w.write_all(p)?;
        }
        let f = w.into_inner().map_err(|e| e.into_error())?;
        f.sync_data()?;
        drop(f);
        std::fs::rename(&tmp, file)
    })();
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    r
}

/// 自動保存の書き出し口
pub struct AutoSave {
    dir: PathBuf,
    /// 書き出し用のスレッド。None なら、その場で書く（テスト用）
    tx: Option<mpsc::Sender<Job>>,
}

impl AutoSave {
    /// 書き出し用のスレッドを起動する
    pub fn spawn(dir: PathBuf) -> io::Result<Self> {
        let (tx, rx) = mpsc::channel::<Job>();
        std::thread::Builder::new().name("autosave".into()).spawn(move || {
            for job in rx {
                run_job(job);
            }
        })?;
        Ok(Self { dir, tx: Some(tx) })
    }

    /// その場で書く（テスト用）
    #[cfg(test)]
    pub fn sync(dir: PathBuf) -> Self {
        Self { dir, tx: None }
    }

    fn send(&self, job: Job) {
        match &self.tx {
            Some(tx) => {
                if let Err(mpsc::SendError(job)) = tx.send(job) {
                    run_job(job);
                }
            }
            None => run_job(job),
        }
    }

    pub fn file_for(&self, path: &Path) -> PathBuf {
        self.dir.join(file_name_for(path))
    }

    /// `path` のバッファの内容 `snap` を書き出す
    pub fn write(&self, path: &Path, disk_hash: Option<u64>, snap: Snapshot) {
        let header = header(path, disk_hash, now_ms());
        self.send(Job::Write { file: self.file_for(path), header, snap });
    }

    /// `file` に `bytes` を書く（書き出し用のスレッドで。undo の履歴）
    pub fn write_raw(&self, file: PathBuf, bytes: Vec<u8>) {
        self.send(Job::Raw { file, bytes });
    }

    /// `file` を消す（先に頼んだ書き出しの後で）
    pub fn remove_raw(&self, file: PathBuf) {
        self.send(Job::Remove(file));
    }

    pub fn remove(&self, path: &Path) {
        self.send(Job::Remove(self.file_for(path)));
    }

    /// 頼んだ書き出しが終わるまで待つ
    pub fn flush(&self) {
        let (tx, rx) = mpsc::channel();
        self.send(Job::Flush(tx));
        let _ = rx.recv_timeout(Duration::from_secs(10));
    }

    /// `path` の自動保存を読む（パスが合わなければ None）
    pub fn read(&self, path: &Path) -> Option<Record> {
        let f = std::fs::File::open(self.file_for(path)).ok()?;
        let rec = read_record(&mut io::BufReader::new(f), true)?;
        (rec.path == key_path(path)).then_some(rec)
    }

    /// 残っている自動保存の一覧（見出しだけ。古い順）
    pub fn list(&self) -> Vec<Record> {
        let Ok(rd) = std::fs::read_dir(&self.dir) else { return Vec::new() };
        let mut v: Vec<Record> = rd
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "autosave"))
            .filter_map(|e| read_record(&mut io::BufReader::new(std::fs::File::open(e.path()).ok()?), false))
            .collect();
        v.sort_by_key(|r| r.time_ms);
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 時計の形() {
        let now = now_ms();
        let ok = |s: &str, re: &str| regex::Regex::new(re).unwrap().is_match(s);
        // 日付が変わる瞬間に走っても落ちないように、どちらの形も認める
        assert!(ok(&clock(now), r"^(\d\d:\d\d:\d\d|\d\d-\d\d \d\d:\d\d)$"), "{}", clock(now));
        assert!(ok(&clock(now - 3 * 86_400_000), r"^\d\d-\d\d \d\d:\d\d$"));
        // 秒は、どの時間帯でも同じ
        if clock(now).len() == 8 {
            assert_eq!(clock(now)[6..].parse::<u64>().unwrap(), now / 1000 % 60);
        }
    }

    use syake_buffer::Buffer;

    #[test]
    fn 名前はパスから決まり_版で変わらない() {
        // FNV-1a の既知の値
        assert_eq!(fnv1a(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a(b"a"), 0xaf63_dc4c_8601_ec8c);
        let n = file_name_for(Path::new("/no/such/dir/日本語 file.txt"));
        assert!(n.ends_with("-日本語_file.txt.autosave"), "{n}");
        assert_ne!(n, file_name_for(Path::new("/no/such/other/日本語 file.txt")));
    }

    #[test]
    fn 書いて読む() {
        let dir = std::env::temp_dir().join(format!("syake-autosave-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.txt");
        for a in [AutoSave::sync(dir.clone()), AutoSave::spawn(dir.clone()).unwrap()] {
            let mut b = Buffer::from_text("一行目\n\nsyake-autosave 1\n");
            a.write(&path, Some(0xabc), b.snapshot());
            a.flush();
            let r = a.read(&path).unwrap();
            assert_eq!(
                (r.path, r.disk_hash, r.text.as_str()),
                (key_path(&path), Some(0xabc), "一行目\n\nsyake-autosave 1\n")
            );
            assert!(now_ms() - r.time_ms < 10_000);
            let l = a.list();
            assert_eq!((l.len(), l[0].text.as_str()), (1, ""), "一覧は見出しだけ");
            a.write(&dir.join("new.txt"), None, Buffer::new().snapshot());
            a.flush();
            assert_eq!(a.read(&dir.join("new.txt")).unwrap().disk_hash, None);
            a.remove(&path);
            a.remove(&dir.join("new.txt"));
            a.flush();
            assert!(a.read(&path).is_none());
            assert!(a.list().is_empty());
        }
        // 形式の違うファイルは読まない
        std::fs::write(dir.join("x.autosave"), "something else\n\nbody").unwrap();
        assert!(AutoSave::sync(dir.clone()).list().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
