//! tmux: `tmux` コマンドを呼ぶ。ソケットは環境変数 TMUX から tmux 自身が選ぶ。

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::env;
use std::path::PathBuf;
use std::time::Duration;

use crate::adapter::*;
use crate::cli::{Cli, args};

pub struct Tmux {
    cli: Cli,
    notes: RefCell<Vec<String>>,
}

const FMT: &str = "#{pane_id}\t#{session_name}:#{window_index}\t#{pane_active}\t#{window_active}\t#{pane_width}\t#{pane_height}\t#{pane_current_path}\t#{pane_current_command}\t#{pane_title}";
const BUF: &str = "syake-send";

impl Tmux {
    pub fn new() -> Self {
        Self { cli: Cli::new(PathBuf::from("tmux"), &[]), notes: RefCell::new(Vec::new()) }
    }

    fn paste(&self, pane: &str, text: &str, bracketed: bool, op: &str) -> Result<()> {
        // 1 回の呼び出しで、標準入力をバッファに読み込んで貼り付ける。
        // -r: LF を CR に置き換えない（改行の扱いは送る側で決める）
        // -p: アプリがブラケットペーストを有効にしていれば囲む
        // -d: 貼り付けた後にバッファを消す
        let mut a = args(&["load-buffer", "-b", BUF, "-", ";", "paste-buffer", "-b", BUF, "-d", "-r"]);
        if bracketed {
            a.push("-p".into());
        }
        a.extend(["-t".into(), pane.into()]);
        self.cli.run(op, &a, Some(text.as_bytes())).map(|_| ())
    }
}

impl Default for Tmux {
    fn default() -> Self {
        Self::new()
    }
}

/// 文字の境目で、おおよそ `max` バイトずつに分ける。
fn chunks(s: &str, max: usize) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = s;
    while !rest.is_empty() {
        let mut end = rest.len().min(max);
        while !rest.is_char_boundary(end) {
            end -= 1;
        }
        out.push(&rest[..end]);
        rest = &rest[end..];
    }
    out
}

fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

impl TermAdapter for Tmux {
    fn name(&self) -> &'static str {
        "tmux"
    }

    fn version(&self) -> Option<String> {
        let out = std::process::Command::new("tmux").arg("-V").output().ok()?;
        Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
    }

    fn caps(&self) -> Caps {
        Caps {
            can_split: true,
            can_send_text: true,
            can_paste: true,
            can_read_output: true,
            can_focus: true,
            can_list_panes: true,
        }
    }

    fn self_pane(&self) -> Option<String> {
        env::var("TMUX_PANE").ok().filter(|s| !s.is_empty())
    }

    fn list_panes(&self) -> Result<Vec<PaneInfo>> {
        let out = self.cli.run("list", &args(&["list-panes", "-a", "-F", FMT]), None)?;
        Ok(out
            .lines()
            .filter(|l| !l.is_empty())
            .map(|l| {
                let f: Vec<&str> = l.splitn(9, '\t').collect();
                let get = |i: usize| f.get(i).copied().unwrap_or("");
                PaneInfo {
                    id: get(0).into(),
                    is_active: Some(get(2) == "1" && get(3) == "1"),
                    size: Some((get(4).parse().unwrap_or(0), get(5).parse().unwrap_or(0))),
                    cwd: Some(get(6).into()),
                    title: Some(get(8).into()),
                    extra: Some(format!("window={} command={}", get(1), get(7))),
                }
            })
            .collect())
    }

    fn split(&self, req: &SplitReq) -> Result<String> {
        let mut a = args(&["split-window", "-t", req.from]);
        a.push(match req.dir {
            Dir::Right => "-h".into(),
            Dir::Below => "-v".into(),
        });
        a.extend(["-l".into(), format!("{}%", req.percent), "-P".into(), "-F".into(), "#{pane_id}".into()]);
        if !req.focus {
            a.push("-d".into());
        }
        if let Some(cwd) = req.cwd {
            a.extend(["-c".into(), cwd.display().to_string()]);
        }
        // tmux はコマンドを sh -c で実行する
        let cmd: Vec<String> = req.prog.iter().map(|s| sh_quote(s)).collect();
        a.push(format!("exec {}", cmd.join(" ")));
        Ok(self.cli.run("split", &a, None)?.trim().to_string())
    }

    fn send(&self, pane: &str, text: &str, how: Delivery) -> Result<()> {
        // paste-buffer は制御文字（\t \r \n 以外）を ^C のような表記に変えて送る。
        // キー入力として送るときに制御文字があれば send-keys -l を使う。
        // send-keys は引数で渡すので、長いテキストは分けて送る。
        let has_ctrl = text.chars().any(|c| (c < ' ' && !matches!(c, '\t' | '\r' | '\n')) || c == '\x7f');
        match how {
            Delivery::Paste => self.paste(pane, text, true, "send(paste)"),
            Delivery::Raw if !has_ctrl => self.paste(pane, text, false, "send(raw)"),
            Delivery::Raw => {
                self.notes.borrow_mut().push("制御文字を含むので send-keys -l で送った".into());
                for chunk in chunks(text, 2000) {
                    let a = args(&["send-keys", "-t", pane, "-l", "--", chunk]);
                    self.cli.run("send(raw/keys)", &a, None)?;
                }
                Ok(())
            }
        }
    }

    fn get_text(&self, pane: &str, lines: Lines) -> Result<String> {
        // -J: 折り返しを繋ぐ
        let mut a = args(&["capture-pane", "-p", "-J", "-t", pane]);
        if let Lines::Last(n) = lines {
            a.extend(["-S".into(), format!("-{n}")]);
        }
        let op = if matches!(lines, Lines::Screen) { "get-text(screen)" } else { "get-text(scrollback)" };
        self.cli.run(op, &a, None)
    }

    fn focus(&self, pane: &str) -> Result<()> {
        self.cli.run("focus", &args(&["select-pane", "-t", pane]), None).map(|_| ())
    }

    fn kill(&self, pane: &str) -> Result<()> {
        self.cli.run("kill", &args(&["kill-pane", "-t", pane]), None).map(|_| ())
    }

    fn times(&self) -> BTreeMap<String, Vec<Duration>> {
        self.cli.times()
    }

    fn clear_times(&self) {
        self.cli.clear_times()
    }

    fn take_notes(&self) -> Vec<String> {
        std::mem::take(&mut self.notes.borrow_mut())
    }
}
