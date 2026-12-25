//! シェルのコマンド（M-!、M-|、M-&。docs/concept-r4.md §5-6）を、裏のスレッドで動かす。
//!
//! - コマンドごとにスレッドを立て、標準出力と標準エラーを読むたびに知らせる（編集スレッドは止めない）
//! - 止めるときは、子のプロセスごと止める（Unix はプロセスグループに SIGTERM、効かなければ SIGKILL。
//!   Windows は taskkill /T）
//! - シェルが終わった後も、孫のプロセスがパイプを持ち続けていれば、出力を待つのは少しだけにする

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use syake_i18n::tr;

use encoding_rs::Encoding;

use crate::file::{Charset, Coding};

pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// 動かすコマンド
pub struct ShellReq {
    /// シェルと、コマンドの前に付ける引数（`["/bin/zsh", "-c"]` など。空でないこと）。`direct` なら、
    /// 動かすプログラムと引数そのもの
    pub program: Vec<String>,
    /// シェルに渡すコマンド（`direct` なら使わない）
    pub command: String,
    /// シェルを通さずに `program` を動かす（拡張の run-process）
    pub direct: bool,
    pub cwd: PathBuf,
    /// 標準入力に渡すもの（無ければ空の入力）
    pub input: Option<Vec<u8>>,
    /// 足す環境変数
    pub env: Vec<(String, String)>,
    /// 標準エラーを [`ShellEv::Err`] で分けて知らせる（false なら標準出力と混ぜる）
    pub split_stderr: bool,
}

/// 裏のスレッドからの知らせ
#[derive(Debug, PartialEq, Eq)]
pub enum ShellEv {
    /// 標準出力に出たもの（標準エラーを分けなければ、標準エラーも）
    Out(Vec<u8>),
    /// 標準エラーに出たもの（[`ShellReq::split_stderr`] のときだけ）
    Err(Vec<u8>),
    /// 終わった（終了コード。シグナルで終わったら None）。起動できなければ Err
    Done(Result<Option<i32>, String>),
}

#[derive(Clone)]
struct Sink {
    job: u64,
    events: Arc<Mutex<Vec<(u64, ShellEv)>>>,
    wake: Option<Wake>,
}

impl Sink {
    fn push(&self, ev: ShellEv) {
        self.events.lock().expect("毒されない").push((self.job, ev));
        if let Some(w) = &self.wake {
            w();
        }
    }
}

/// 動いているコマンドの一覧
#[derive(Default)]
pub struct ShellJobs {
    wake: Option<Wake>,
    events: Arc<Mutex<Vec<(u64, ShellEv)>>>,
    cancels: HashMap<u64, Arc<AtomicBool>>,
    next: u64,
}

impl ShellJobs {
    /// 知らせが届いたら編集スレッドを起こしてもらう
    pub fn set_wake(&mut self, w: Wake) {
        self.wake = Some(w);
    }

    /// コマンドを動かし始める（起動できなくても、番号を返して Done(Err) を知らせる）
    pub fn start(&mut self, req: ShellReq) -> u64 {
        self.next += 1;
        let job = self.next;
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancels.insert(job, cancel.clone());
        let sink = Sink { job, events: self.events.clone(), wake: self.wake.clone() };
        let s = sink.clone();
        if let Err(e) = std::thread::Builder::new().name(format!("shell-{job}")).spawn(move || run(req, cancel, s)) {
            sink.push(ShellEv::Done(Err(tr!("Cannot start a thread: {error}", error = e))));
        }
        job
    }

    /// 止める（止まったら Done が届く）
    pub fn cancel(&mut self, job: u64) {
        if let Some(c) = self.cancels.get(&job) {
            c.store(true, Ordering::SeqCst);
        }
    }

    /// 届いた知らせ（届いた順）
    pub fn take(&mut self) -> Vec<(u64, ShellEv)> {
        let evs = std::mem::take(&mut *self.events.lock().expect("毒されない"));
        for (job, ev) in &evs {
            if matches!(ev, ShellEv::Done(_)) {
                self.cancels.remove(job);
            }
        }
        evs
    }

    /// 動いているコマンドをすべて止める
    pub fn cancel_all(&mut self) {
        for c in self.cancels.values() {
            c.store(true, Ordering::SeqCst);
        }
    }

    /// 動いているコマンドの数
    pub fn running(&self) -> usize {
        self.cancels.len()
    }
}

/// 既定のシェル。Unix は `$SHELL -c`（無ければ `/bin/sh -c`）、Windows は `cmd.exe /d /s /c`
pub fn default_program() -> Vec<String> {
    if cfg!(windows) {
        ["cmd.exe", "/d", "/s", "/c"].map(String::from).to_vec()
    } else {
        let sh = std::env::var("SHELL").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/bin/sh".into());
        vec![sh, "-c".into()]
    }
}

fn command(req: &ShellReq) -> Command {
    let (prog, args) = req.program.split_first().expect("呼んだ側で確かめた");
    let mut c = Command::new(prog);
    c.args(args);
    if req.direct {
        return c;
    }
    // cmd.exe は引数の読み方が独特なので、/s /c の後に "…" で囲んでそのまま渡す（/s は外側の " を外す）
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let stem = std::path::Path::new(prog).file_stem().map(|s| s.to_string_lossy().to_ascii_lowercase());
        if stem.as_deref() == Some("cmd") {
            c.raw_arg(format!("\"{}\"", req.command));
            return c;
        }
    }
    c.arg(&req.command);
    c
}

fn run(req: ShellReq, cancel: Arc<AtomicBool>, sink: Sink) {
    let mut cmd = command(&req);
    cmd.current_dir(&req.cwd)
        .stdin(if req.input.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        // 端末ではないので、ページャや色を使わせない
        .env("PAGER", "cat")
        .env("GIT_PAGER", "cat")
        .env("TERM", "dumb")
        .envs(req.env.iter().map(|(k, v)| (k, v)));
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // 止めるときに、シェルが起動したプロセスもまとめて止めるため
        cmd.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            sink.push(ShellEv::Done(Err(tr!("Cannot start {program}: {error}", program = req.program[0], error = e))));
            return;
        }
    };
    if let (Some(input), Some(mut stdin)) = (req.input, child.stdin.take()) {
        // 出力を読むのと並べて書く（出力のパイプが詰まると、書き終わらないため）
        std::thread::spawn(move || {
            let _ = stdin.write_all(&input);
        });
    }
    let open = Arc::new(AtomicUsize::new(0));
    let readers: [Option<Box<dyn Read + Send>>; 2] = [
        child.stdout.take().map(|r| Box::new(r) as Box<dyn Read + Send>),
        child.stderr.take().map(|r| Box::new(r) as Box<dyn Read + Send>),
    ];
    for (i, r) in readers.into_iter().enumerate() {
        let Some(mut r) = r else { continue };
        let err = i == 1 && req.split_stderr;
        open.fetch_add(1, Ordering::SeqCst);
        let (open, sink) = (open.clone(), sink.clone());
        std::thread::spawn(move || {
            let mut buf = vec![0u8; 16 * 1024];
            while let Ok(n) = r.read(&mut buf) {
                if n == 0 {
                    break;
                }
                let bytes = buf[..n].to_vec();
                sink.push(if err { ShellEv::Err(bytes) } else { ShellEv::Out(bytes) });
            }
            open.fetch_sub(1, Ordering::SeqCst);
        });
    }
    let mut killed: Option<(Instant, bool)> = None;
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Ok(s.code()),
            Ok(None) => {}
            Err(e) => break Err(e.to_string()),
        }
        if cancel.load(Ordering::SeqCst) {
            match killed {
                None => {
                    kill_tree(&mut child, false);
                    killed = Some((Instant::now(), false));
                }
                Some((at, false)) if at.elapsed() > Duration::from_millis(500) => {
                    kill_tree(&mut child, true);
                    killed = Some((at, true));
                }
                _ => {}
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    // 出力を読み終えるまで待つ（孫のプロセスがパイプを持ち続けていれば、少しで諦める）
    let until = Instant::now() + Duration::from_millis(if killed.is_some() { 100 } else { 500 });
    while open.load(Ordering::SeqCst) > 0 && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(2));
    }
    sink.push(ShellEv::Done(status));
}

/// 子のプロセスごと止める（`hard` なら、終わる機会を与えずに）
fn kill_tree(child: &mut Child, hard: bool) {
    #[cfg(unix)]
    {
        let sig = if hard { libc::SIGKILL } else { libc::SIGTERM };
        unsafe { libc::kill(-(child.id() as i32), sig) };
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        if !hard {
            let _ = Command::new("taskkill")
                .args(["/T", "/F", "/PID", &child.id().to_string()])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .creation_flags(CREATE_NO_WINDOW)
                .status();
        }
    }
    if hard || cfg!(windows) {
        let _ = child.kill();
    }
}

/// 設定の文字コード（`shell.coding`）の encoding_rs の文字コード。空なら None（出力から決める）
pub fn encoding_of(c: Option<Coding>) -> Option<&'static Encoding> {
    c.map(|c| match c.charset {
        Charset::Utf8 => encoding_rs::UTF_8,
        Charset::Utf16Le => encoding_rs::UTF_16LE,
        Charset::Utf16Be => encoding_rs::UTF_16BE,
        Charset::Other(e) => e,
    })
}

/// UTF-8 として読めないときに使う文字コード（Windows は OEM のコードページ。日本語なら CP932）
fn fallback_encoding() -> Option<&'static Encoding> {
    #[cfg(windows)]
    {
        let cp = unsafe { windows::Win32::Globalization::GetOEMCP() };
        return match cp {
            932 => Some(encoding_rs::SHIFT_JIS),
            936 => Some(encoding_rs::GBK),
            949 => Some(encoding_rs::EUC_KR),
            950 => Some(encoding_rs::BIG5),
            1252 => Some(encoding_rs::WINDOWS_1252),
            _ => None,
        };
    }
    #[allow(unreachable_code)]
    None
}

/// 出力を少しずつ文字列にする（文字や CRLF が区切りをまたいでもよい）。文字コードの指定が無ければ、
/// ASCII でない最初の出力が UTF-8 として読めるかで決める
pub struct StreamDecoder {
    enc: Option<&'static Encoding>,
    dec: Option<encoding_rs::Decoder>,
    /// 文字コードを決める前の出力
    pending: Vec<u8>,
    /// 前の出力の最後の CR（次が LF なら CRLF）
    cr: bool,
}

impl StreamDecoder {
    pub fn new(enc: Option<&'static Encoding>) -> Self {
        Self { enc, dec: enc.map(|e| e.new_decoder_without_bom_handling()), pending: Vec::new(), cr: false }
    }

    /// 出力を足し、読めた分の文字列を返す（`last` なら残りもすべて）
    pub fn push(&mut self, bytes: &[u8], last: bool) -> String {
        if self.dec.is_none() {
            self.pending.extend_from_slice(bytes);
            let undecided = self.pending.is_ascii() && !last;
            if undecided {
                // ASCII のままなら、そのまま渡してよい
                let s = String::from_utf8(std::mem::take(&mut self.pending)).expect("ASCII");
                return self.crlf(s, last);
            }
            let enc = match std::str::from_utf8(&self.pending) {
                Ok(_) => encoding_rs::UTF_8,
                // 終わりで切れているだけなら UTF-8
                Err(e) if e.error_len().is_none() && !last => encoding_rs::UTF_8,
                Err(_) => fallback_encoding().unwrap_or(encoding_rs::UTF_8),
            };
            self.enc = Some(enc);
            self.dec = Some(enc.new_decoder_without_bom_handling());
            let pending = std::mem::take(&mut self.pending);
            return self.decode(&pending, last);
        }
        self.decode(bytes, last)
    }

    fn decode(&mut self, bytes: &[u8], last: bool) -> String {
        let dec = self.dec.as_mut().expect("決めた");
        let mut s = String::with_capacity(dec.max_utf8_buffer_length(bytes.len()).unwrap_or(bytes.len() * 3));
        let _ = dec.decode_to_string(bytes, &mut s, last);
        self.crlf(s, last)
    }

    /// CRLF を LF にする
    fn crlf(&mut self, s: String, last: bool) -> String {
        let mut s = if std::mem::take(&mut self.cr) { format!("\r{s}") } else { s };
        if !last && s.ends_with('\r') {
            s.pop();
            self.cr = true;
        }
        s.replace("\r\n", "\n")
    }
}

/// 出力をまとめて文字列にする
pub fn decode_all(bytes: &[u8], enc: Option<&'static Encoding>) -> String {
    StreamDecoder::new(enc).push(bytes, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 出力を少しずつ文字列にする() {
        // 文字と CRLF が区切りをまたぐ
        let bytes = "あい\r\nう\r\n".as_bytes();
        let mut d = StreamDecoder::new(None);
        let mut s = String::new();
        for b in bytes.chunks(2) {
            s += &d.push(b, false);
        }
        s += &d.push(&[], true);
        assert_eq!(s, "あい\nう\n");
        // 指定があればその文字コード
        let (sjis, _, _) = encoding_rs::SHIFT_JIS.encode("日本\r\n");
        assert_eq!(decode_all(&sjis, Some(encoding_rs::SHIFT_JIS)), "日本\n");
        // ASCII だけなら、最後まで決めなくてよい
        assert_eq!(decode_all(b"ok\r", None), "ok\r");
    }

    fn wait(jobs: &mut ShellJobs) -> Vec<ShellEv> {
        let until = Instant::now() + Duration::from_secs(20);
        let mut out = Vec::new();
        while Instant::now() < until {
            let evs = jobs.take();
            let done = evs.iter().any(|(_, e)| matches!(e, ShellEv::Done(_)));
            out.extend(evs.into_iter().map(|(_, e)| e));
            if done {
                return out;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("終わらない");
    }

    fn joined(evs: &[ShellEv]) -> String {
        let bytes: Vec<u8> = evs
            .iter()
            .flat_map(|e| match e {
                ShellEv::Out(b) => b.clone(),
                _ => Vec::new(),
            })
            .collect();
        decode_all(&bytes, None)
    }

    #[test]
    fn シェルでコマンドを動かし_入力を渡し_止められる() {
        let mut jobs = ShellJobs::default();
        let req = |command: &str, input: Option<&str>| ShellReq {
            program: default_program(),
            command: command.into(),
            cwd: std::env::temp_dir(),
            input: input.map(|s| s.as_bytes().to_vec()),
            split_stderr: false,
            direct: false,
            env: Vec::new(),
        };
        jobs.start(req("echo hello", None));
        let evs = wait(&mut jobs);
        assert_eq!(joined(&evs).trim_end(), "hello");
        assert_eq!(evs.last(), Some(&ShellEv::Done(Ok(Some(0)))));
        // 標準エラーを分ける
        jobs.start(ShellReq { split_stderr: true, ..req("echo out&& echo err 1>&2", None) });
        let evs = wait(&mut jobs);
        let err: Vec<u8> =
            evs.iter().flat_map(|e| if let ShellEv::Err(b) = e { b.clone() } else { Vec::new() }).collect();
        assert_eq!((joined(&evs).trim_end(), decode_all(&err, None).trim_end()), ("out", "err"));
        // 終了コード
        jobs.start(req("exit 3", None));
        assert_eq!(wait(&mut jobs).last(), Some(&ShellEv::Done(Ok(Some(3)))));
        // 標準入力
        // Windows の sort は、LF だけの入力を読めない（エディタは Windows では CRLF にして渡す）
        let input = if cfg!(windows) { "b\r\nc\r\na\r\n" } else { "b\nc\na\n" };
        jobs.start(req("sort", Some(input)));
        let out = joined(&wait(&mut jobs));
        assert_eq!(out.lines().collect::<Vec<_>>(), ["a", "b", "c"]);
        // 止める
        let sleep = if cfg!(windows) { "ping -n 30 127.0.0.1 > nul" } else { "sleep 30" };
        let job = jobs.start(req(sleep, None));
        std::thread::sleep(Duration::from_millis(200));
        let t = Instant::now();
        jobs.cancel(job);
        let evs = wait(&mut jobs);
        assert!(t.elapsed() < Duration::from_secs(5), "{:?}", t.elapsed());
        assert!(matches!(evs.last(), Some(ShellEv::Done(Ok(c))) if *c != Some(0)), "{evs:?}");
        assert_eq!(jobs.running(), 0);
        // 起動できない
        jobs.start(ShellReq { program: vec!["syake-no-such-shell".into(), "-c".into()], ..req("x", None) });
        assert!(matches!(wait(&mut jobs).last(), Some(ShellEv::Done(Err(_)))));
    }
}
