//! 送り先のペインで動かす受け手。
//!
//! - 入力を raw モードで受け、届いたバイト列をそのままログファイルに追記する
//! - 起動時に、読み取り（get-text）の確認用の行を出す
//! - ブラケットペーストのモードを有効にする。C-] (0x1d) を受け取るたびに切り替える
//!
//! 使い方: probe <log-path> [--no-bracketed]

use std::fs::OpenOptions;
use std::io::Write;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(log_path) = args.first().cloned() else {
        eprintln!("usage: probe <log-path> [--no-bracketed]");
        std::process::exit(2);
    };
    let mut bracketed = !args.iter().any(|a| a == "--no-bracketed");
    let mut log = OpenOptions::new().create(true).append(true).open(&log_path).expect("open log");

    let input = term::Input::raw();
    let mut out = std::io::stdout().lock();
    let mut emit = |s: &str| {
        let _ = out.write_all(s.as_bytes());
        let _ = out.flush();
    };

    emit("\x1b]0;syake-probe\x07\x1b]2;syake-probe\x07");
    let mut s = String::new();
    for i in 1..=500 {
        s.push_str(&format!("SB-{i:04} scrollback line\r\n"));
    }
    emit(&s);
    emit("GT-ASCII: hello world\r\n");
    emit("GT-JA: 日本語のテキスト\r\n");
    emit("GT-AMB: ─│○※\r\n");
    emit("GT-EMOJI: 🍣🍺\r\n");
    emit("GT-COLOR: \x1b[31mred\x1b[0m \x1b[1;32mbold-green\x1b[0m\r\n");
    emit(&format!("GT-WRAP:{}:END\r\n", "0123456789".repeat(30)));
    emit(if bracketed { "\x1b[?2004h" } else { "\x1b[?2004l" });
    emit(&format!("PROBE-READY bracketed={}\r\n", if bracketed { "on" } else { "off" }));

    let mut buf = Vec::new();
    loop {
        buf.clear();
        if !input.read(&mut buf) {
            break;
        }
        if buf.is_empty() {
            continue;
        }
        let _ = log.write_all(&buf);
        let _ = log.flush();
        let shown = term_adapter::escape(&buf, 100);
        emit(&format!("IN({}): {}\r\n", buf.len(), shown));
        for _ in buf.iter().filter(|b| **b == 0x1d) {
            bracketed = !bracketed;
            emit(if bracketed { "\x1b[?2004h" } else { "\x1b[?2004l" });
            emit(&format!("MODE bracketed={}\r\n", if bracketed { "on" } else { "off" }));
        }
    }
}

#[cfg(unix)]
mod term {
    pub struct Input;

    impl Input {
        pub fn raw() -> Self {
            unsafe {
                let mut t: libc::termios = std::mem::zeroed();
                if libc::tcgetattr(0, &mut t) == 0 {
                    libc::cfmakeraw(&mut t);
                    libc::tcsetattr(0, libc::TCSANOW, &t);
                }
            }
            Input
        }

        /// false なら入力の終わり
        pub fn read(&self, buf: &mut Vec<u8>) -> bool {
            let mut tmp = [0u8; 65536];
            let n = unsafe { libc::read(0, tmp.as_mut_ptr() as *mut _, tmp.len()) };
            if n < 0 {
                return std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted;
            }
            if n == 0 {
                return false;
            }
            buf.extend_from_slice(&tmp[..n as usize]);
            true
        }
    }
}

#[cfg(windows)]
mod term {
    use std::cell::Cell;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::Console::*;

    pub struct Input {
        handle: HANDLE,
        /// 読み取りの境目で分かれたサロゲートの前半
        pending: Cell<Option<u16>>,
    }

    impl Input {
        pub fn raw() -> Self {
            unsafe {
                let _ = SetConsoleCP(65001);
                let _ = SetConsoleOutputCP(65001);
                let out = GetStdHandle(STD_OUTPUT_HANDLE).expect("stdout");
                let mut m = CONSOLE_MODE(0);
                if GetConsoleMode(out, &mut m).is_ok() {
                    let _ = SetConsoleMode(
                        out,
                        m | ENABLE_PROCESSED_OUTPUT | ENABLE_VIRTUAL_TERMINAL_PROCESSING | DISABLE_NEWLINE_AUTO_RETURN,
                    );
                }
                let handle = GetStdHandle(STD_INPUT_HANDLE).expect("stdin");
                // VT 入力を有効にし、行入力、エコー、Ctrl-C の処理を止める
                let _ = SetConsoleMode(handle, ENABLE_VIRTUAL_TERMINAL_INPUT | ENABLE_EXTENDED_FLAGS);
                Input { handle, pending: Cell::new(None) }
            }
        }

        pub fn read(&self, buf: &mut Vec<u8>) -> bool {
            let mut w = [0u16; 8192];
            let mut n = 0u32;
            let ok = unsafe { ReadConsoleW(self.handle, w.as_mut_ptr() as *mut _, w.len() as u32, &mut n, None) };
            if ok.is_err() {
                return false;
            }
            let mut units: Vec<u16> = Vec::with_capacity(n as usize + 1);
            if let Some(h) = self.pending.take() {
                units.push(h);
            }
            units.extend_from_slice(&w[..n as usize]);
            if let Some(&last) = units.last() {
                if (0xD800..0xDC00).contains(&last) {
                    self.pending.set(Some(last));
                    units.pop();
                }
            }
            let s: String = char::decode_utf16(units).map(|r| r.unwrap_or('\u{FFFD}')).collect();
            buf.extend_from_slice(s.as_bytes());
            true
        }
    }
}
