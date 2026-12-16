//! 疑似端末（PTY）の中でエディタを動かし、出力を vt100 で画面に組み立てる。
//!
//! - 出力は読み取りスレッドが受け取った時刻つきで渡す。時刻は「受け取った時刻」で測る
//! - エディタが送る端末への問い合わせ（DA1、カーソル位置、背景色など）には、
//!   ふつうの端末と同じように答える（答えないと、エディタによっては応答を待って遅くなる）
use std::collections::BTreeSet;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};

pub const ROWS: u16 = 40;
pub const COLS: u16 = 120;
pub const TERM: &str = "xterm-256color";

pub struct Spec<'a> {
    pub program: &'a Path,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub cwd: &'a Path,
}

pub struct Session {
    _master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    rx: Receiver<(Instant, Vec<u8>)>,
    pub child: Box<dyn Child + Send + Sync>,
    pub parser: vt100::Parser,
    pending: Vec<u8>,
    pub t0: Instant,
    pub first_output: Option<Instant>,
    pub last_output: Instant,
    pub queries: BTreeSet<String>,
    pub eof: bool,
    pub bytes: usize,
    /// 最後に send してから最初の出力の時刻
    pub first_since_send: Option<Instant>,
}

impl Session {
    pub fn spawn(spec: &Spec) -> std::io::Result<Session> {
        let pty = native_pty_system();
        let pair = pty.openpty(PtySize { rows: ROWS, cols: COLS, pixel_width: 0, pixel_height: 0 }).map_err(io)?;
        let mut cmd = CommandBuilder::new(spec.program);
        cmd.args(&spec.args);
        cmd.cwd(spec.cwd);
        // Windows のコンソールのアプリには、ふつう TERM が無い（Windows Terminal も設定しない）
        if cfg!(windows) {
            cmd.env_remove("TERM");
        } else {
            cmd.env("TERM", TERM);
        }
        cmd.env_remove("COLORTERM");
        cmd.env_remove("TERM_PROGRAM");
        cmd.env_remove("TMUX");
        for (k, v) in &spec.env {
            cmd.env(k, v);
        }
        let t0 = Instant::now();
        let child = pair.slave.spawn_command(cmd).map_err(io)?;
        drop(pair.slave);
        let mut reader = pair.master.try_clone_reader().map_err(io)?;
        let writer = pair.master.take_writer().map_err(io)?;
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let mut buf = vec![0u8; 65536];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if tx.send((Instant::now(), buf[..n].to_vec())).is_err() {
                            break;
                        }
                    }
                }
            }
        });
        Ok(Session {
            _master: pair.master,
            writer,
            rx,
            child,
            parser: vt100::Parser::new(
                std::num::NonZeroU16::new(ROWS).unwrap(),
                std::num::NonZeroU16::new(COLS).unwrap(),
                0,
            ),
            pending: Vec::new(),
            t0,
            first_output: None,
            last_output: t0,
            queries: BTreeSet::new(),
            eof: false,
            bytes: 0,
            first_since_send: None,
        })
    }

    pub fn send(&mut self, bytes: &[u8]) -> Instant {
        // 先に届いている出力を片付けてから送る
        while let Ok((t2, d2)) = self.rx.try_recv() {
            self.handle(t2, &d2);
        }
        self.first_since_send = None;
        let t = Instant::now();
        let _ = self.writer.write_all(bytes);
        let _ = self.writer.flush();
        t
    }

    pub fn screen(&self) -> &vt100::Screen {
        self.parser.screen()
    }

    /// 出力を 1 回受け取って処理する。受け取ったら Some(受け取った時刻)
    fn pump(&mut self, deadline: Instant) -> Option<Instant> {
        if self.eof {
            return None;
        }
        let wait = deadline.saturating_duration_since(Instant::now());
        match self.rx.recv_timeout(wait) {
            Ok((t, data)) => {
                self.handle(t, &data);
                // すでに届いているものもまとめて処理する（時刻は最後のもの）
                let mut last = t;
                while let Ok((t2, d2)) = self.rx.try_recv() {
                    self.handle(t2, &d2);
                    last = t2;
                }
                Some(last)
            }
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => {
                self.eof = true;
                None
            }
        }
    }

    fn handle(&mut self, t: Instant, data: &[u8]) {
        if self.first_output.is_none() {
            self.first_output = Some(t);
        }
        self.last_output = t;
        if self.first_since_send.is_none() {
            self.first_since_send = Some(t);
        }
        self.bytes += data.len();
        self.parser.process(data);
        self.pending.extend_from_slice(data);
        self.answer_queries();
    }

    /// 条件が成り立つまで待つ。成り立ったときの出力の時刻を返す
    pub fn wait_for(&mut self, timeout: Duration, cond: impl Fn(&vt100::Screen) -> bool) -> Option<Instant> {
        if cond(self.screen()) {
            // すでに成り立っている: 最後に処理した出力で成り立った
            return Some(self.last_output);
        }
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if let Some(t) = self.pump(deadline) {
                if cond(self.screen()) {
                    return Some(t);
                }
            } else if self.eof {
                return None;
            }
        }
        None
    }

    /// 出力が quiet の間止まるまで待つ。最後の出力の時刻を返す
    pub fn wait_quiet(&mut self, quiet: Duration, timeout: Duration) -> Instant {
        let deadline = Instant::now() + timeout;
        loop {
            let until = (Instant::now() + quiet).min(deadline);
            if self.pump(until).is_none() || Instant::now() >= deadline {
                return self.last_output;
            }
        }
    }

    /// プロセスが終わるまで待つ。終わらなければ止める。終わったら true
    pub fn wait_exit(&mut self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if let Ok(Some(_)) = self.child.try_wait() {
                return true;
            }
            self.pump(Instant::now() + Duration::from_millis(10));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        false
    }

    // ---- 端末への問い合わせへの応答 ----

    fn reply(&mut self, s: &str) {
        let _ = self.writer.write_all(s.as_bytes());
        let _ = self.writer.flush();
    }

    fn answer_queries(&mut self) {
        let b = std::mem::take(&mut self.pending);
        let mut i = 0;
        let mut keep_from = b.len();
        while i < b.len() {
            if b[i] != 0x1b {
                i += 1;
                continue;
            }
            if i + 1 >= b.len() {
                keep_from = i;
                break;
            }
            match b[i + 1] {
                b'[' => {
                    let mut j = i + 2;
                    while j < b.len() && (0x20..=0x3f).contains(&b[j]) {
                        j += 1;
                    }
                    if j >= b.len() {
                        if j - i < 64 {
                            keep_from = i;
                        }
                        break;
                    }
                    let params = String::from_utf8_lossy(&b[i + 2..j]).into_owned();
                    self.csi(&params, b[j]);
                    i = j + 1;
                }
                b']' | b'P' => {
                    // OSC / DCS: BEL か ESC \ まで
                    let mut j = i + 2;
                    let mut end = None;
                    while j < b.len() {
                        if b[j] == 0x07 {
                            end = Some((j, j + 1));
                            break;
                        }
                        if b[j] == 0x1b && j + 1 < b.len() && b[j + 1] == b'\\' {
                            end = Some((j, j + 2));
                            break;
                        }
                        j += 1;
                    }
                    let Some((body_end, next)) = end else {
                        if b.len() - i < 4096 {
                            keep_from = i;
                        }
                        break;
                    };
                    let body = String::from_utf8_lossy(&b[i + 2..body_end]).into_owned();
                    if b[i + 1] == b']' {
                        self.osc(&body);
                    } else {
                        self.dcs(&body);
                    }
                    i = next;
                }
                _ => i += 2,
            }
        }
        if keep_from < b.len() {
            self.pending = b[keep_from..].to_vec();
        }
    }

    fn csi(&mut self, p: &str, fin: u8) {
        match (p, fin) {
            ("" | "0", b'c') => {
                self.queries.insert("DA1（CSI c）".into());
                self.reply("\x1b[?62;22c");
            }
            (">" | ">0", b'c') => {
                self.queries.insert("DA2（CSI > c）".into());
                self.reply("\x1b[>1;10;0c");
            }
            ("6", b'n') => {
                self.queries.insert("カーソル位置（CSI 6 n）".into());
                let (r, c) = self.screen().cursor_position();
                self.reply(&format!("\x1b[{};{}R", r + 1, c + 1));
            }
            ("5", b'n') => {
                self.queries.insert("状態（CSI 5 n）".into());
                self.reply("\x1b[0n");
            }
            ("?", b'u') => {
                // kitty keyboard protocol の問い合わせ。対応しない端末は答えない
                self.queries.insert("kitty keyboard（CSI ? u）".into());
            }
            (">" | ">0", b'q') => {
                self.queries.insert("XTVERSION（CSI > q）".into());
                self.reply("\x1bP>|editor-baseline\x1b\\");
            }
            ("18", b't') => {
                self.queries.insert("文字数での大きさ（CSI 18 t）".into());
                self.reply(&format!("\x1b[8;{ROWS};{COLS}t"));
            }
            ("14", b't') => {
                self.queries.insert("画素での大きさ（CSI 14 t）".into());
                self.reply(&format!("\x1b[4;{};{}t", ROWS as u32 * 16, COLS as u32 * 8));
            }
            ("16", b't') => {
                self.queries.insert("セルの画素（CSI 16 t）".into());
                self.reply("\x1b[6;16;8t");
            }
            _ if fin == b'p' && p.starts_with('?') && p.ends_with('$') => {
                // DECRQM: 知らないモードとして答える
                let n = &p[1..p.len() - 1];
                self.queries.insert(format!("DECRQM ?{n}"));
                self.reply(&format!("\x1b[?{n};0$y"));
            }
            _ => {}
        }
    }

    fn osc(&mut self, body: &str) {
        let mut it = body.splitn(2, ';');
        let num = it.next().unwrap_or("");
        let rest = it.next().unwrap_or("");
        if !rest.ends_with('?') {
            return;
        }
        match num {
            "10" => {
                self.queries.insert("前景色（OSC 10）".into());
                self.reply("\x1b]10;rgb:dddd/dddd/dddd\x1b\\");
            }
            "11" => {
                self.queries.insert("背景色（OSC 11）".into());
                self.reply("\x1b]11;rgb:1c1c/1c1c/1c1c\x1b\\");
            }
            "4" => {
                self.queries.insert("パレット（OSC 4）".into());
                let idx = rest.trim_end_matches(";?");
                self.reply(&format!("\x1b]4;{idx};rgb:8080/8080/8080\x1b\\"));
            }
            n => {
                self.queries.insert(format!("OSC {n} ?"));
            }
        }
    }

    fn dcs(&mut self, body: &str) {
        if let Some(hex) = body.strip_prefix("+q") {
            // XTGETTCAP: 名前を読めるようにして記録し、「無い」と答える
            let names: Vec<String> = hex.split(';').map(hex_decode).collect();
            self.queries.insert(format!("XTGETTCAP {}", names.join(",")));
            self.reply("\x1bP0+r\x1b\\");
        } else if let Some(q) = body.strip_prefix("$q") {
            self.queries.insert(format!("DECRQSS {q}"));
            self.reply("\x1bP0$r\x1b\\");
        }
    }
}

fn hex_decode(s: &str) -> String {
    let bytes: Vec<u8> =
        (0..s.len() / 2).filter_map(|i| u8::from_str_radix(s.get(i * 2..i * 2 + 2)?, 16).ok()).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

fn io(e: impl std::fmt::Display) -> std::io::Error {
    std::io::Error::other(e.to_string())
}

// ---- 画面の判定 ----

/// 画面のどこかに文字列があるか
pub fn has_text(s: &vt100::Screen, needle: &str) -> bool {
    s.contents().contains(needle)
}

/// 文字列がある行と桁（ASCII の文字列を前提にする）
pub fn find_text(s: &vt100::Screen, needle: &str) -> Option<(u16, u16)> {
    for (r, line) in s.rows(0, COLS).enumerate() {
        if let Some(byte) = line.find(needle) {
            let col = line[..byte].chars().count();
            return Some((r as u16, col as u16));
        }
    }
    None
}

/// 本文の領域（from_col より右、下の 2 行を除く）で、空白以外の文字の前景色が何種類あるか
pub fn text_colors(s: &vt100::Screen, from_col: u16) -> usize {
    let mut seen: Vec<vt100::Color> = Vec::new();
    for r in 0..ROWS.saturating_sub(2) {
        for c in from_col..COLS {
            if let Some(cell) = s.cell(r, c) {
                let t = cell.contents();
                if t.is_empty() || t.chars().all(char::is_whitespace) {
                    continue;
                }
                let fg = cell.fgcolor();
                if !seen.contains(&fg) {
                    seen.push(fg);
                }
            }
        }
    }
    seen.len()
}
