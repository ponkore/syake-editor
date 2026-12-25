//! LSP サーバーとのやりとり（docs/concept-r4.md §4-3、§10-3 の 7）。
//!
//! - サーバーごとに、標準出力を読むスレッド、標準入力に書くスレッド、標準エラーを読むスレッドを立てる
//!   （git と同じく、編集スレッドは止めない。届いたものは [`Hub::poll`] で受け取る）
//! - メッセージは `Content-Length` で区切った JSON-RPC。型は持たず、`serde_json::Value` で扱う（使う部分は
//!   少ないので、lsp-types には頼らない）
//! - 編集スレッドとの取り決め（初期化、文書の同期、診断）は [`crate::editor`] の lsp の側に置く

use std::collections::VecDeque;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use syake_i18n::tr;

use serde_json::{Value, json};

/// サーバーの番号（起動し直したら変わる）
pub type ServerId = u32;

/// サーバーから届いたもの
#[derive(Debug)]
pub enum Incoming {
    /// こちらの要求への応答（`result` か `error`）
    Response {
        id: i64,
        result: Result<Value, String>,
    },
    /// サーバーからの要求（応答を返す）
    Request {
        id: Value,
        method: String,
        params: Value,
    },
    Notification {
        method: String,
        params: Value,
    },
    /// 標準出力が閉じた（サーバーが終わった）。標準エラーの最後の数行
    Exited {
        stderr: Vec<String>,
    },
}

/// メッセージを 1 つ読む（閉じていれば None）
pub fn read_message(r: &mut impl BufRead) -> io::Result<Option<Value>> {
    let mut len: Option<usize> = None;
    loop {
        let mut line = String::new();
        if r.read_line(&mut line)? == 0 {
            return Ok(None);
        }
        let l = line.trim_end();
        if l.is_empty() {
            if len.is_some() {
                break;
            }
            continue;
        }
        if let Some((k, v)) = l.split_once(':')
            && k.eq_ignore_ascii_case("content-length")
        {
            len = v.trim().parse().ok();
        }
    }
    let n = len.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, tr!("No Content-Length")))?;
    let mut buf = vec![0; n];
    r.read_exact(&mut buf)?;
    serde_json::from_slice(&buf).map(Some).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

pub fn write_message(w: &mut impl Write, v: &Value) -> io::Result<()> {
    let body = serde_json::to_vec(v)?;
    write!(w, "Content-Length: {}\r\n\r\n", body.len())?;
    w.write_all(&body)?;
    w.flush()
}

/// 届いた JSON を分ける
/// 取り消された頼みの返事の、理由の頭に付ける印（ContentModified と ServerCancelled。問い合わせ直してよいもの）
pub const CANCELLED: &str = "[cancelled] ";

/// 返事の error を、理由の文字列にする（問い合わせ直してよい取り消しなら、頭に [`CANCELLED`] を付ける）
fn error_text(e: &Value) -> String {
    let msg = e.get("message").and_then(Value::as_str).map_or_else(|| tr!("(no reason given)"), str::to_string);
    let code = e.get("code").and_then(Value::as_i64);
    // ServerCancelled の data.retriggerRequest が false なら、問い合わせ直さない
    let retrigger = e.get("data").and_then(|d| d.get("retriggerRequest")).and_then(Value::as_bool) != Some(false);
    match code {
        Some(-32801 | -32802) if retrigger => format!("{CANCELLED}{msg}"),
        _ => msg.to_string(),
    }
}

fn classify(v: Value) -> Option<Incoming> {
    let method = v.get("method").and_then(Value::as_str).map(str::to_string);
    let id = v.get("id").cloned();
    match (method, id) {
        (Some(method), Some(id)) => {
            Some(Incoming::Request { id, method, params: v.get("params").cloned().unwrap_or(Value::Null) })
        }
        (Some(method), None) => {
            Some(Incoming::Notification { method, params: v.get("params").cloned().unwrap_or(Value::Null) })
        }
        (None, Some(id)) => {
            let id = id.as_i64()?;
            let result = match v.get("error") {
                Some(e) => Err(error_text(e)),
                None => Ok(v.get("result").cloned().unwrap_or(Value::Null)),
            };
            Some(Incoming::Response { id, result })
        }
        (None, None) => None,
    }
}

/// 動いているサーバーとのつながり
pub struct Conn {
    pub id: ServerId,
    out: Option<Sender<Value>>,
    child: Option<std::process::Child>,
}

impl Conn {
    pub fn send(&self, v: Value) {
        if let Some(tx) = &self.out {
            let _ = tx.send(v);
        }
    }

    pub fn request(&self, id: i64, method: &str, params: Value) {
        self.send(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
    }

    pub fn notify(&self, method: &str, params: Value) {
        self.send(json!({ "jsonrpc": "2.0", "method": method, "params": params }));
    }

    pub fn respond(&self, id: Value, result: Result<Value, (i64, String)>) {
        let v = match result {
            Ok(r) => json!({ "jsonrpc": "2.0", "id": id, "result": r }),
            Err((code, msg)) => json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": msg } }),
        };
        self.send(v);
    }
}

impl Drop for Conn {
    /// 書くスレッドを終わらせ（標準入力が閉じる）、少し待っても終わらなければ止める
    fn drop(&mut self) {
        self.out = None;
        if let Some(mut child) = self.child.take() {
            std::thread::spawn(move || {
                for _ in 0..40 {
                    if !matches!(child.try_wait(), Ok(None)) {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
                let _ = child.kill();
                let _ = child.wait();
            });
        }
    }
}

/// テストで、プロセスの代わりにつなぐもの（サーバーへ書く先と、サーバーから読む元）
#[cfg(test)]
pub type FakeSpawn = Box<dyn Fn(&[String]) -> io::Result<(Box<dyn Read + Send>, Box<dyn Write + Send>)>>;

/// サーバーを起動し、届いたものを集める
pub struct Hub {
    /// サーバーを起動してよいか（編集スレッドが [`Hub::enable`] で許す。テストでは、偽物をつながなければ使わない。
    /// テストが、PATH にある本物のサーバーを動かさないように）
    enabled: bool,
    tx: Sender<(ServerId, Incoming)>,
    rx: Receiver<(ServerId, Incoming)>,
    wake: Arc<dyn Fn() + Send + Sync>,
    next: ServerId,
    #[cfg(test)]
    pub fake: Option<FakeSpawn>,
}

impl Default for Hub {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            enabled: false,
            tx,
            rx,
            wake: Arc::new(|| {}),
            next: 1,
            #[cfg(test)]
            fake: None,
        }
    }
}

impl Hub {
    /// サーバーを起動できるようにする。届いたら `wake` を呼ぶ（編集スレッドを起こす）
    pub fn enable(&mut self, wake: Arc<dyn Fn() + Send + Sync>) {
        self.enabled = true;
        self.wake = wake;
    }

    pub fn enabled(&self) -> bool {
        #[cfg(test)]
        if self.fake.is_some() {
            return true;
        }
        self.enabled
    }

    pub fn poll(&self) -> Vec<(ServerId, Incoming)> {
        self.rx.try_iter().collect()
    }

    /// サーバーを起動する。`command` の最初は、PATH で見つけた実行ファイル
    pub fn start(&mut self, command: &[String], root: &Path, name: &str) -> io::Result<Conn> {
        let id = self.next;
        self.next += 1;
        #[cfg(test)]
        if let Some(f) = &self.fake {
            let (r, w) = f(command)?;
            return Ok(self.connect(id, r, w, None, None, name));
        }
        let mut cmd = std::process::Command::new(&command[0]);
        cmd.args(&command[1..])
            .current_dir(root)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = cmd.spawn()?;
        let stdin = child.stdin.take().expect("piped");
        let stdout = child.stdout.take().expect("piped");
        let stderr = child.stderr.take().map(|e| Box::new(e) as Box<dyn Read + Send>);
        Ok(self.connect(id, Box::new(stdout), Box::new(stdin), stderr, Some(child), name))
    }

    fn connect(
        &self,
        id: ServerId,
        r: Box<dyn Read + Send>,
        mut w: Box<dyn Write + Send>,
        stderr: Option<Box<dyn Read + Send>>,
        child: Option<std::process::Child>,
        name: &str,
    ) -> Conn {
        let (out_tx, out_rx) = mpsc::channel::<Value>();
        let tail = Arc::new(Mutex::new(VecDeque::<String>::new()));
        // 標準エラー（ログに書き、最後の数行を残す）
        let err_thread = stderr.map(|e| {
            let (tail, name) = (tail.clone(), name.to_string());
            std::thread::Builder::new()
                .name(format!("lsp-err-{id}"))
                .spawn(move || {
                    for line in BufReader::new(e).lines() {
                        let Ok(line) = line else { break };
                        log!("[{name}] {line}");
                        let mut t = tail.lock().unwrap_or_else(|e| e.into_inner());
                        t.push_back(line);
                        if t.len() > 5 {
                            t.pop_front();
                        }
                    }
                })
                .ok()
        });
        // 書く
        let _ = std::thread::Builder::new().name(format!("lsp-out-{id}")).spawn(move || {
            for v in out_rx {
                if write_message(&mut w, &v).is_err() {
                    break;
                }
            }
        });
        // 読む
        let (tx, wake, name) = (self.tx.clone(), self.wake.clone(), name.to_string());
        let _ = std::thread::Builder::new().name(format!("lsp-in-{id}")).spawn(move || {
            let mut r = BufReader::new(r);
            loop {
                match read_message(&mut r) {
                    Ok(Some(v)) => {
                        if let Some(m) = classify(v) {
                            let _ = tx.send((id, m));
                            wake();
                        }
                    }
                    Ok(None) => break,
                    Err(e) if e.kind() == io::ErrorKind::InvalidData => log!("[{name}] 読めないメッセージ: {e}"),
                    Err(_) => break,
                }
            }
            if let Some(Some(h)) = err_thread {
                let _ = h.join();
            }
            let stderr = tail.lock().unwrap_or_else(|e| e.into_inner()).iter().cloned().collect();
            let _ = tx.send((id, Incoming::Exited { stderr }));
            wake();
        });
        Conn { id, out: Some(out_tx), child }
    }
}

/// 実行ファイルを PATH から探す（パスを含めば、そのまま確かめる）。Windows では PATHEXT の拡張子も試す
pub fn which(name: &str) -> Option<PathBuf> {
    let p = Path::new(name);
    let exts: Vec<String> = if cfg!(windows) {
        let pe = std::env::var("PATHEXT").unwrap_or_else(|_| ".EXE;.CMD;.BAT".into());
        std::iter::once(String::new()).chain(pe.split(';').filter(|e| !e.is_empty()).map(str::to_lowercase)).collect()
    } else {
        vec![String::new()]
    };
    let found =
        |base: &Path| exts.iter().map(|e| PathBuf::from(format!("{}{e}", base.display()))).find(|c| is_executable(c));
    if p.components().count() > 1 || p.is_absolute() {
        return found(p);
    }
    std::env::split_paths(&std::env::var_os("PATH")?).find_map(|d| found(&d.join(name)))
}

fn is_executable(p: &Path) -> bool {
    let Ok(m) = std::fs::metadata(p) else { return false };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        m.is_file() && m.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        m.is_file()
    }
}

/// ファイルのパスを `file://` の URI にする（Windows のドライブ文字も）
pub fn path_to_uri(p: &Path) -> String {
    let s = p.display().to_string().replace('\\', "/");
    let s = if s.starts_with('/') { s } else { format!("/{s}") };
    let mut out = String::from("file://");
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            // ドライブ文字の `C:` はそのまま（多くのサーバーが、どちらの形でも読む）
            b':' => out.push(':'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// `file://` の URI をパスにする（ほかの形なら None）
pub fn uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    // ホストの部分（localhost）を除く
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    let mut bytes = Vec::with_capacity(rest.len());
    let b = rest.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            let h = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok())?;
            bytes.push(h);
            i += 3;
        } else {
            bytes.push(b[i]);
            i += 1;
        }
    }
    let s = String::from_utf8(bytes).ok()?;
    // `/c:/x` → `C:/x`（サーバーはドライブ文字を小文字で返すことがある。開いたファイルのパスとそろえる）
    let s = match s.as_bytes() {
        [b'/', d, b':', ..] if d.is_ascii_alphabetic() => format!("{}{}", d.to_ascii_uppercase() as char, &s[2..]),
        _ => s,
    };
    // Windows では区切りも `\\` にそろえる
    let s = if cfg!(windows) { s.replace('/', "\\") } else { s };
    Some(PathBuf::from(s))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn メッセージを区切って読み書きする() {
        let mut buf = Vec::new();
        assert_eq!(error_text(&json!({ "code": -32802, "message": "x" })), format!("{CANCELLED}x"));
        assert_eq!(error_text(&json!({ "code": -32802, "message": "x", "data": { "retriggerRequest": false } })), "x");
        assert_eq!(error_text(&json!({ "code": -32601, "message": "x" })), "x");
        write_message(&mut buf, &json!({ "a": "あ" })).unwrap();
        write_message(&mut buf, &json!([1, 2])).unwrap();
        let mut r = io::Cursor::new(buf);
        assert_eq!(read_message(&mut r).unwrap(), Some(json!({ "a": "あ" })));
        assert_eq!(read_message(&mut r).unwrap(), Some(json!([1, 2])));
        assert_eq!(read_message(&mut r).unwrap(), None);
        // ほかのヘッダーと、大文字小文字の違い
        let raw = "content-length: 2\r\nContent-Type: x\r\n\r\n{}";
        assert_eq!(read_message(&mut io::Cursor::new(raw)).unwrap(), Some(json!({})));
    }

    #[test]
    fn 届いたものを分ける() {
        let r = classify(json!({ "jsonrpc": "2.0", "id": 3, "result": { "x": 1 } }));
        assert!(matches!(r, Some(Incoming::Response { id: 3, result: Ok(_) })));
        let r = classify(json!({ "id": 4, "error": { "code": 1, "message": "だめ" } }));
        assert!(matches!(r, Some(Incoming::Response { id: 4, result: Err(m) }) if m == "だめ"));
        let r = classify(json!({ "id": "a", "method": "workspace/configuration", "params": {} }));
        assert!(matches!(r, Some(Incoming::Request { method, .. }) if method == "workspace/configuration"));
        let r = classify(json!({ "method": "$/progress" }));
        assert!(matches!(r, Some(Incoming::Notification { params: Value::Null, .. })));
    }

    #[test]
    fn パスと_uri() {
        let p = Path::new("/tmp/a b/日本.rs");
        let u = path_to_uri(p);
        assert_eq!(u, "file:///tmp/a%20b/%E6%97%A5%E6%9C%AC.rs");
        assert_eq!(uri_to_path(&u).unwrap(), p);
        assert_eq!(uri_to_path("file:///C:/x/y.rs").unwrap(), PathBuf::from("C:/x/y.rs"));
        assert_eq!(uri_to_path("file:///c%3A/x/y.rs").unwrap(), PathBuf::from("C:/x/y.rs"));
        assert_eq!(uri_to_path("untitled:x"), None);
    }

    #[cfg(unix)]
    #[test]
    fn path_から探す() {
        assert!(which("sh").is_some());
        assert!(which("syake-no-such-command").is_none());
        assert!(which("/bin/sh").is_some());
    }
}
