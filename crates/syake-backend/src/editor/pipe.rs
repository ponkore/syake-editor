//! 行で問い合わせるプロセス（拡張の `pipe-process-open` / `pipe-process-query`）。
//!
//! 動かしたままにしておき、1 行を書いて 1 行の答えを読む（cmigemo のように、起動に時間のかかる辞書を
//! 引くプログラムを、キーを打つたびに使うため）。答えは同期で待つ（待つ時間の上限は呼ぶ側が決める）。
//! 出力を読むのは別のスレッドで、行ごとにチャネルへ送る。

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::Duration;
use syake_i18n::tr;

pub struct Pipe {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: Receiver<String>,
    /// 作った Engine の世代（Engine を作り直したら止める）
    pub era: u64,
}

impl Pipe {
    pub fn open(argv: &[String], cwd: &Path, era: u64) -> Result<Self, String> {
        let (prog, args) = argv.split_first().ok_or_else(|| tr!("No program"))?;
        let path =
            crate::lsp::which(prog).ok_or_else(|| tr!("{program} was not found (not in PATH)", program = prog))?;
        let mut cmd = Command::new(path);
        cmd.args(args).current_dir(cwd).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = cmd.spawn().map_err(|e| tr!("Cannot start {program}: {error}", program = prog, error = e))?;
        let stdout = child.stdout.take().expect("piped");
        let stdin = child.stdin.take();
        let (tx, lines) = channel();
        std::thread::spawn(move || {
            let mut r = BufReader::new(stdout);
            let mut buf = Vec::new();
            loop {
                buf.clear();
                match r.read_until(b'\n', &mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        let s = String::from_utf8_lossy(&buf);
                        if tx.send(s.trim_end_matches(['\n', '\r']).to_string()).is_err() {
                            break;
                        }
                    }
                }
            }
        });
        Ok(Pipe { child, stdin, lines, era })
    }

    /// 動いているか
    pub fn live(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    /// 1 行を書き、答えの 1 行を待つ。`timeout` までに来なければ None（終わっていればエラー）
    pub fn query(&mut self, line: &str, timeout: Duration) -> Result<Option<String>, String> {
        // 前の問い合わせで待ちきれなかった答えは捨てる
        while self.lines.try_recv().is_ok() {}
        let stdin = self.stdin.as_mut().ok_or_else(|| tr!("The input is closed"))?;
        let mut data = line.replace(['\n', '\r'], " ");
        data.push('\n');
        stdin
            .write_all(data.as_bytes())
            .and_then(|()| stdin.flush())
            .map_err(|e| tr!("Cannot write: {error}", error = e))?;
        match self.lines.recv_timeout(timeout) {
            Ok(s) => Ok(Some(s)),
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => Err(tr!("The process ended")),
        }
    }
}

impl Drop for Pipe {
    fn drop(&mut self) {
        self.stdin.take();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
