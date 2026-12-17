//! WezTerm: `wezterm cli` を呼ぶ。

use std::path::PathBuf;

use crate::Env;
use crate::adapter::*;
use crate::cli::{Cli, args, json};
use crate::detect::Kind;

pub struct WezTerm {
    cli: Cli,
}

impl WezTerm {
    pub fn new(env: &Env) -> Self {
        Self { cli: Cli::new(Self::program(env), &["cli"], env) }
    }

    /// ペインの中では WEZTERM_EXECUTABLE（wezterm-gui などの絶対パス）が設定される。
    /// 同じフォルダにある wezterm を優先し、無ければ PATH から探す。
    fn program(env: &Env) -> PathBuf {
        let exe = if cfg!(windows) { "wezterm.exe" } else { "wezterm" };
        if let Some(dir) = env.get("WEZTERM_EXECUTABLE").and_then(|p| PathBuf::from(p).parent().map(PathBuf::from)) {
            let cand = dir.join(exe);
            if cand.exists() {
                return cand;
            }
        }
        PathBuf::from(exe)
    }

    fn active_of(&self, pane: &str) -> Option<bool> {
        self.list_panes().ok()?.into_iter().find(|p| p.id == pane)?.is_active
    }
}

/// cwd は `file://host/path` の形で返る。パスだけにする
fn cwd_path(url: &str) -> String {
    let Some(rest) = url.strip_prefix("file://") else { return url.to_string() };
    let path = rest.find('/').map_or("", |i| &rest[i..]);
    // Windows: file://host/C:/Users/... → C:/Users/...
    let path = match path.as_bytes() {
        [b'/', d, b':', ..] if d.is_ascii_alphabetic() => &path[1..],
        _ => path,
    };
    percent_decode(path)
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16)
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

impl TermAdapter for WezTerm {
    fn kind(&self) -> Kind {
        Kind::WezTerm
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
        self.cli.var("WEZTERM_PANE").map(str::to_string)
    }

    fn list_panes(&self) -> Result<Vec<PaneInfo>> {
        let v = json("list", &self.cli.run("list", &args(&["list", "--format", "json"]), None)?)?;
        let mut panes = Vec::new();
        for p in v.as_array().into_iter().flatten() {
            let str_of = |k: &str| p.get(k).and_then(|x| x.as_str()).map(|s| s.to_string());
            let size =
                p.get("size").and_then(|s| Some((s.get("cols")?.as_u64()? as u32, s.get("rows")?.as_u64()? as u32)));
            panes.push(PaneInfo {
                id: p.get("pane_id").map(|x| x.to_string()).unwrap_or_default(),
                title: str_of("title"),
                cwd: str_of("cwd").filter(|c| !c.is_empty()).map(|c| cwd_path(&c)),
                is_active: p.get("is_active").and_then(|x| x.as_bool()),
                size,
                command: None,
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
        }
        Ok(id)
    }

    fn send(&self, pane: &str, text: &str, how: Delivery) -> Result<()> {
        let mut a = args(&["send-text", "--pane-id", pane]);
        if how == Delivery::Raw {
            a.push("--no-paste".into());
        }
        self.cli.run("send-text", &a, Some(text.as_bytes())).map(|_| ())
    }

    fn get_text(&self, pane: &str, lines: Lines) -> Result<String> {
        let mut a = args(&["get-text", "--pane-id", pane]);
        if let Lines::Last(n) = lines {
            a.extend(["--start-line".into(), format!("-{n}")]);
        }
        self.cli.run("get-text", &a, None)
    }

    fn focus(&self, pane: &str) -> Result<()> {
        self.cli.run("activate-pane", &args(&["activate-pane", "--pane-id", pane]), None).map(|_| ())
    }

    fn kill(&self, pane: &str) -> Result<()> {
        self.cli.run("kill-pane", &args(&["kill-pane", "--pane-id", pane]), None).map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cwd_の_url_をパスにする() {
        assert_eq!(cwd_path("file://mac.local/Users/a/my%20proj"), "/Users/a/my proj");
        assert_eq!(cwd_path("file:///tmp"), "/tmp");
        assert_eq!(cwd_path("file://pc/C:/Users/a"), "C:/Users/a");
    }
}
