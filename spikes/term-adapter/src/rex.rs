//! Rex: `rex` コマンドを呼ぶ。
//!
//! Rex の `send` はキー入力としてそのまま送るだけで、貼り付けの指定が無い。
//! ブロックのメソッド `modes` でアプリがブラケットペーストを有効にしているかを
//! 問い合わせ、有効ならアダプタ自身がマーカーで囲む。

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::env;
use std::path::PathBuf;
use std::time::Duration;

use crate::adapter::*;
use crate::cli::{Cli, args};

pub struct Rex {
    cli: Cli,
    notes: RefCell<Vec<String>>,
}

impl Rex {
    pub fn new() -> Self {
        let exe = if cfg!(windows) { "rex.exe" } else { "rex" };
        let program = env::var_os("REX_BIN_DIR")
            .map(|d| PathBuf::from(d).join(exe))
            .filter(|p| p.exists())
            .unwrap_or_else(|| PathBuf::from(exe));
        Self { cli: Cli::new(program, &[]), notes: RefCell::new(Vec::new()) }
    }

    fn call(&self, op: &str, block: &str, method: &str) -> Result<serde_json::Value> {
        let out = self.cli.run(op, &args(&["block", "call", "-b", block, method]), None)?;
        serde_json::from_str(&out).map_err(|e| CliError {
            op: op.into(),
            code: None,
            message: format!("JSON を解釈できない: {e}"),
        })
    }

    fn bracketed_paste_on(&self, block: &str) -> Result<bool> {
        let v = self.call("modes", block, "modes")?;
        Ok(v.get("modes")
            .and_then(|m| m.as_array())
            .into_iter()
            .flatten()
            .any(|m| m.get("number").and_then(|n| n.as_u64()) == Some(2004)
                && m.get("set").and_then(|s| s.as_bool()) == Some(true)))
    }
}

impl Default for Rex {
    fn default() -> Self {
        Self::new()
    }
}

impl TermAdapter for Rex {
    fn name(&self) -> &'static str {
        "rex"
    }

    fn version(&self) -> Option<String> {
        let out = std::process::Command::new(&self.cli.program).arg("version").output().ok()?;
        String::from_utf8_lossy(&out.stdout).lines().next().map(|s| s.trim().to_string())
    }

    fn caps(&self) -> Caps {
        Caps {
            can_split: true,
            can_send_text: true,
            can_paste: true, // modes の問い合わせ ＋ アダプタ自身で囲む
            can_read_output: true,
            can_focus: true,
            can_list_panes: true,
        }
    }

    fn self_pane(&self) -> Option<String> {
        env::var("REX_BLOCK").ok().filter(|s| !s.is_empty())
    }

    fn list_panes(&self) -> Result<Vec<PaneInfo>> {
        // block ls にはタイトルや cwd が無いので、ブロックごとに title を問い合わせる
        let out = self.cli.run("list", &args(&["block", "ls", "--json", "--short=false"]), None)?;
        let v: serde_json::Value = serde_json::from_str(&out).map_err(|e| CliError {
            op: "list".into(),
            code: None,
            message: format!("JSON を解釈できない: {e}"),
        })?;
        let mut panes = Vec::new();
        for b in v.get("blocks").and_then(|b| b.as_array()).into_iter().flatten() {
            let Some(id) = b.get("block_id").and_then(|x| x.as_str()) else { continue };
            let title = self
                .call("list(title)", id, "title")
                .ok()
                .and_then(|t| t.get("title").and_then(|s| s.as_str()).map(|s| s.to_string()));
            panes.push(PaneInfo {
                id: id.to_string(),
                title,
                cwd: None,
                is_active: None,
                size: None,
                extra: Some(format!(
                    "label={} window={}",
                    b.get("label").and_then(|x| x.as_str()).unwrap_or(""),
                    b.get("window_id").and_then(|x| x.as_str()).unwrap_or("")
                )),
            });
        }
        Ok(panes)
    }

    fn split(&self, req: &SplitReq) -> Result<String> {
        let mut a = args(&["split", "-b", req.from, "--split"]);
        a.push(match req.dir {
            Dir::Right => "right".into(),
            Dir::Below => "below".into(),
        });
        a.extend([
            "--ratio".into(),
            req.percent.to_string(),
            format!("--focus={}", req.focus),
            "--shell=none".into(),
            "--json".into(),
        ]);
        if let Some(cwd) = req.cwd {
            a.extend(["-c".into(), cwd.display().to_string()]);
        }
        a.push("--".into());
        a.extend(req.prog.iter().cloned());
        let out = self.cli.run("split", &a, None)?;
        let v: serde_json::Value = serde_json::from_str(&out).map_err(|e| CliError {
            op: "split".into(),
            code: None,
            message: format!("JSON を解釈できない: {e}: {out}"),
        })?;
        v.get("block_ids")
            .and_then(|b| b.get(0))
            .and_then(|b| b.as_str())
            .map(|s| s.to_string())
            .ok_or_else(|| CliError { op: "split".into(), code: None, message: format!("block_ids が無い: {out}") })
    }

    fn send(&self, pane: &str, text: &str, how: Delivery) -> Result<()> {
        let data = if how == Delivery::Paste && self.bracketed_paste_on(pane)? {
            format!("{PASTE_START}{text}{PASTE_END}")
        } else {
            text.to_string()
        };
        let op = if how == Delivery::Raw { "send(raw)" } else { "send(paste)" };
        self.cli.run(op, &args(&["send", "-b", pane]), Some(data.as_bytes())).map(|_| ())
    }

    fn get_text(&self, pane: &str, lines: Lines) -> Result<String> {
        // capture は常にスクロールバック全体を返す。必要な分だけ末尾から切り出す
        let (op, keep) = match lines {
            Lines::Screen => {
                let rows = self
                    .call("size", pane, "size")?
                    .get("rows")
                    .and_then(|r| r.as_u64())
                    .unwrap_or(24) as usize;
                ("get-text(screen)", rows)
            }
            Lines::Last(n) => ("get-text(scrollback)", n as usize),
        };
        let out = self.cli.run(op, &args(&["capture", "-b", pane, "--unwrap"]), None)?;
        let all: Vec<&str> = out.lines().collect();
        let from = all.len().saturating_sub(keep);
        Ok(all[from..].join("\n"))
    }

    fn focus(&self, pane: &str) -> Result<()> {
        self.cli.run("focus", &args(&["focus", pane]), None).map(|_| ())
    }

    fn kill(&self, pane: &str) -> Result<()> {
        self.cli.run("kill", &args(&["block", "close", pane]), None).map(|_| ())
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
