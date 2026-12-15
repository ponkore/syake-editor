//! WezTerm: `wezterm cli` を呼ぶ。

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::env;
use std::path::PathBuf;
use std::time::Duration;

use crate::adapter::*;
use crate::cli::{Cli, args};

pub struct WezTerm {
    cli: Cli,
    notes: RefCell<Vec<String>>,
}

impl WezTerm {
    pub fn new() -> Self {
        Self { cli: Cli::new(Self::program(), &["cli"]), notes: RefCell::new(Vec::new()) }
    }

    /// ペインの中では WEZTERM_EXECUTABLE（wezterm-gui などの絶対パス）が設定される。
    /// 同じフォルダにある wezterm を優先し、無ければ PATH から探す。
    fn program() -> PathBuf {
        let exe = if cfg!(windows) { "wezterm.exe" } else { "wezterm" };
        if let Some(p) = env::var_os("WEZTERM_EXECUTABLE") {
            if let Some(dir) = PathBuf::from(p).parent() {
                let cand = dir.join(exe);
                if cand.exists() {
                    return cand;
                }
            }
        }
        PathBuf::from(exe)
    }

    fn active_of(&self, pane: &str) -> Option<bool> {
        self.list_panes().ok()?.into_iter().find(|p| p.id == pane)?.is_active
    }
}

impl Default for WezTerm {
    fn default() -> Self {
        Self::new()
    }
}

impl TermAdapter for WezTerm {
    fn name(&self) -> &'static str {
        "wezterm"
    }

    fn version(&self) -> Option<String> {
        let out = std::process::Command::new(&self.cli.program).arg("--version").output().ok()?;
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
        env::var("WEZTERM_PANE").ok().filter(|s| !s.is_empty())
    }

    fn list_panes(&self) -> Result<Vec<PaneInfo>> {
        let out = self.cli.run("list", &args(&["list", "--format", "json"]), None)?;
        let v: serde_json::Value = serde_json::from_str(&out).map_err(|e| CliError {
            op: "list".into(),
            code: None,
            message: format!("JSON を解釈できない: {e}"),
        })?;
        let mut panes = Vec::new();
        for p in v.as_array().into_iter().flatten() {
            let str_of = |k: &str| p.get(k).and_then(|x| x.as_str()).map(|s| s.to_string());
            let size = p.get("size").and_then(|s| {
                Some((s.get("cols")?.as_u64()? as u32, s.get("rows")?.as_u64()? as u32))
            });
            panes.push(PaneInfo {
                id: p.get("pane_id").map(|x| x.to_string()).unwrap_or_default(),
                title: str_of("title"),
                cwd: str_of("cwd"),
                is_active: p.get("is_active").and_then(|x| x.as_bool()),
                size,
                extra: Some(format!(
                    "window={} tab={} workspace={} tty={}",
                    p.get("window_id").map(|x| x.to_string()).unwrap_or_default(),
                    p.get("tab_id").map(|x| x.to_string()).unwrap_or_default(),
                    str_of("workspace").unwrap_or_default(),
                    str_of("tty_name").unwrap_or_else(|| "-".into()),
                )),
            });
        }
        Ok(panes)
    }

    fn split(&self, req: &SplitReq) -> Result<String> {
        let mut a = args(&["split-pane", "--pane-id", req.from]);
        a.push(match req.dir {
            Dir::Right => "--right".into(),
            Dir::Below => "--bottom".into(),
        });
        a.extend(["--percent".into(), req.percent.to_string()]);
        if let Some(cwd) = req.cwd {
            a.extend(["--cwd".into(), cwd.display().to_string()]);
        }
        a.push("--".into());
        a.extend(req.prog.iter().cloned());
        let id = self.cli.run("split", &a, None)?.trim().to_string();
        // split-pane には「フォーカスを移さない」指定が無い。新しいペインが
        // アクティブになっていれば、元のペインに戻す。
        if !req.focus && self.active_of(&id) == Some(true) {
            self.focus(req.from)?;
            self.notes
                .borrow_mut()
                .push("split-pane の後は新しいペインがアクティブになる。activate-pane で元のペインに戻した".into());
        }
        Ok(id)
    }

    fn send(&self, pane: &str, text: &str, how: Delivery) -> Result<()> {
        let mut a = args(&["send-text", "--pane-id", pane]);
        if how == Delivery::Raw {
            a.push("--no-paste".into());
        }
        let op = if how == Delivery::Raw { "send(raw)" } else { "send(paste)" };
        self.cli.run(op, &a, Some(text.as_bytes())).map(|_| ())
    }

    fn get_text(&self, pane: &str, lines: Lines) -> Result<String> {
        let mut a = args(&["get-text", "--pane-id", pane]);
        if let Lines::Last(n) = lines {
            a.extend(["--start-line".into(), format!("-{n}")]);
        }
        let op = if matches!(lines, Lines::Screen) { "get-text(screen)" } else { "get-text(scrollback)" };
        self.cli.run(op, &a, None)
    }

    fn focus(&self, pane: &str) -> Result<()> {
        self.cli.run("focus", &args(&["activate-pane", "--pane-id", pane]), None).map(|_| ())
    }

    fn kill(&self, pane: &str) -> Result<()> {
        self.cli.run("kill", &args(&["kill-pane", "--pane-id", pane]), None).map(|_| ())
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
