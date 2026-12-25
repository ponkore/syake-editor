//! 端末のほかのペインへ送る（docs/concept-r4.md §5-3 の 3、§5-5）。
//!
//! - `send-context-to-agent`（C-c C-a）: ファイルとリージョンの行を `@path#L10-20` の形でエージェントの
//!   入力欄に置き（Enter は送らない）、エージェントのペインへ移る。続けて指示を書ける
//! - `send-region-to-agent`（C-u C-c C-a）: リージョン（無ければ今の行）をエージェントの入力欄に貼り付けて、移る
//! - `send-region`（C-c C-r）: リージョン（無ければ今の行）をシェルのペインに送って実行する（フォーカスは残す）
//! - `select-send-target`（C-c C-s）: 送り先のペインを選び直す
//!
//! 送り先のペインは、送り先の種類と端末の種類ごとに、プロジェクト単位で記憶する（状態のフォルダの
//! `send-targets.tsv`。§4-8）。記憶が無い、端末を起動し直した、ペインが無くなったときは、一覧から選んでもらう。
//! 端末の CLI は専用のスレッドで呼ぶ（[`crate::term`]）。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use syake_i18n::tr;

use syake_term::send::SendPolicy;
use syake_term::{Candidate, Env, Kind, PaneInfo, detect};

use super::Editor;
use super::complete::Cand;
use super::minibuf::Read;
use crate::term::{self, Done, Job, Listing, Pane, Pending, SendError, Target, short_id};

/// 送り先のペインを選ぶ（[`Read::SendPane`]）
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PanePick {
    pub target: Target,
    pub listing: Listing,
    /// 候補の表示（`listing.panes` と同じ順）
    pub labels: Vec<String>,
    /// 選んだら送るもの
    pub then: Option<Pending>,
}

/// 送り先のペインの記憶（プロジェクト単位）
#[derive(Default)]
pub(crate) struct Targets {
    /// 書き出すファイル（テストでは None。本物のフォルダに触れないように）
    path: Option<PathBuf>,
    /// プロジェクトのルート（無ければ空）
    project: String,
    map: BTreeMap<(Target, Kind), Pane>,
}

const HEADER: &str =
    "# syake: panes to send to (tab-separated: project, destination, terminal, instance, pane, title, cwd)";

/// タブと改行は区切りに使うので、空白にする
fn field(s: &str) -> String {
    s.replace(['\t', '\n', '\r'], " ")
}

impl Targets {
    /// 記憶を読む。ほかのプロジェクトの行は読み飛ばす
    pub(crate) fn load(path: PathBuf, project: String) -> Self {
        let mut t = Self { path: Some(path), project, map: BTreeMap::new() };
        let text = std::fs::read_to_string(t.path.as_ref().expect("ある")).unwrap_or_default();
        for line in text.lines().filter(|l| !l.starts_with('#')) {
            let f: Vec<&str> = line.split('\t').collect();
            let [proj, target, kind, instance, id, title, cwd] = f[..] else { continue };
            let (Some(target), Some(kind)) = (Target::parse(target), Kind::parse(kind)) else { continue };
            if proj != t.project {
                continue;
            }
            let opt = |s: &str| (!s.is_empty()).then(|| s.to_string());
            let pane = Pane { kind, instance: instance.into(), id: id.into(), title: opt(title), cwd: opt(cwd) };
            t.map.insert((target, kind), pane);
        }
        t
    }

    /// 自分のいる端末（候補のどれか）で使える記憶。端末の実体が違えば使わない
    fn find(&self, target: Target, cands: &[Candidate]) -> Option<&Pane> {
        cands.iter().find_map(|c| self.map.get(&(target, c.kind)).filter(|p| p.instance == c.instance))
    }

    fn set(&mut self, target: Target, pane: Pane) {
        self.map.insert((target, pane.kind), pane);
        self.save();
    }

    fn forget(&mut self, target: Target, kind: Kind) {
        if self.map.remove(&(target, kind)).is_some() {
            self.save();
        }
    }

    /// 書き出す。ほかのプロジェクトの行は残す（ほかのバックエンドも同じファイルを使う）
    fn save(&self) {
        let Some(path) = &self.path else { return };
        let old = std::fs::read_to_string(path).unwrap_or_default();
        let mut out = format!("{HEADER}\n");
        for line in old.lines().filter(|l| !l.starts_with('#') && !l.is_empty()) {
            if line.split('\t').next() != Some(self.project.as_str()) {
                out.push_str(line);
                out.push('\n');
            }
        }
        for ((target, kind), p) in &self.map {
            let row = [
                field(&self.project),
                target.id().into(),
                kind.id().into(),
                field(&p.instance),
                field(&p.id),
                field(p.title.as_deref().unwrap_or("")),
                field(p.cwd.as_deref().unwrap_or("")),
            ];
            out.push_str(&row.join("\t"));
            out.push('\n');
        }
        let r = syake_protocol::dirs::ensure_state_dir().and_then(|_| {
            let tmp = path.with_extension("tmp");
            std::fs::write(&tmp, out)?;
            std::fs::rename(&tmp, path)
        });
        if let Err(e) = r {
            log!("送り先のペインの記憶を書き出せない（{}）: {e}", path.display());
        }
    }
}

/// エージェントらしいペイン（タイトルかコマンドに名前がある）
fn looks_like(target: Target, p: &PaneInfo) -> bool {
    let words: &[&str] = match target {
        Target::Agent => &["claude", "codex", "gemini", "aider", "copilot", "opencode", "cursor-agent"],
        Target::Shell => &["zsh", "bash", "fish", "pwsh", "powershell", "nu", "cmd.exe", "sh"],
    };
    let hay = format!("{} {}", p.title.as_deref().unwrap_or(""), p.command.as_deref().unwrap_or("")).to_lowercase();
    words.iter().any(|w| hay.split(|c: char| !c.is_alphanumeric() && c != '-' && c != '.').any(|t| t == *w))
}

impl Editor {
    // -----------------------------------------------------------------------
    // コマンド
    // -----------------------------------------------------------------------

    /// C-c C-a: `@path#L10-20` をエージェントの入力欄に置き、エージェントのペインへ移る
    pub(super) fn send_context_to_agent(&mut self, id: u32) -> Result<(), String> {
        let e = self.cur(id);
        let file =
            e.file.as_ref().ok_or_else(|| tr!("This buffer is not visiting a file (there is no path to send)"))?;
        let path = self.agent_path(&file.path);
        let lines = self.region_lines(id);
        let what = match lines {
            Some((a, b)) if a == b => format!("@{path}#L{a}"),
            Some((a, b)) => format!("@{path}#L{a}-{b}"),
            None => format!("@{path}"),
        };
        let ops = SendPolicy::paste_only().plan(&format!("{what} "));
        let note = if e.buf.is_modified() {
            tr!(". The buffer has unsaved changes (the agent reads the file on disk)")
        } else {
            String::new()
        };
        self.cur_mut(id).mark_active = false;
        self.send_to(id, Target::Agent, Pending { ops, focus: true, what, note })
    }

    /// リージョン（無ければ今の行）を送る。シェルには実行させ、エージェントには入力欄に置いて移る
    pub(super) fn send_region(&mut self, id: u32, target: Target) -> Result<(), String> {
        let (text, what) = match self.active_region(id) {
            Some(r) => {
                let n = self.buf(id).slice(r.clone()).trim_end_matches('\n').lines().count();
                (self.buf(id).slice(r), tr!("the region ({n} lines)", n))
            }
            None => {
                let b = self.buf(id);
                let line = b.line_of(self.point(id));
                let end = if line + 1 < b.line_count() { b.line_start(line + 1) } else { b.len_bytes() };
                (b.slice(b.line_start(line)..end), tr!("the current line"))
            }
        };
        if text.trim().is_empty() {
            return Err(tr!("Nothing to send (empty line)"));
        }
        let (policy, focus) = match target {
            Target::Shell => (SendPolicy::shell(), false),
            Target::Agent => (SendPolicy::paste_only(), true),
        };
        self.cur_mut(id).mark_active = false;
        self.send_to(id, target, Pending { ops: policy.plan(&text), focus, what, note: String::new() })
    }

    /// C-c C-s: 送り先のペインを選び直す（まず送り先の種類を尋ねる）
    pub(super) fn select_send_target(&mut self, id: u32) -> Result<(), String> {
        let cands = detect::candidates(&self.term_env(id));
        if cands.is_empty() {
            return Err(term::not_in_terminal());
        }
        self.read(id, tr!("Kind of destination: "), "", Some(Target::Agent.id().into()), Read::SendTarget);
        Ok(())
    }

    // -----------------------------------------------------------------------
    // 送る
    // -----------------------------------------------------------------------

    /// クライアントの端末の環境変数（ファイラーの出し方（§5-8）と、拡張の `term-kind` なども使う）
    pub(super) fn term_env(&self, id: u32) -> Env {
        self.views[&id].term.env.iter().cloned().collect()
    }

    /// 記憶したペインに送る。記憶が無ければ、ペインの一覧を取って選んでもらってから送る
    fn send_to(&mut self, id: u32, target: Target, pending: Pending) -> Result<(), String> {
        let env = self.term_env(id);
        let cands = detect::candidates(&env);
        if cands.is_empty() {
            return Err(term::not_in_terminal());
        }
        let job = match self.send_targets.find(target, &cands) {
            Some(to) => Job::Send { view: id, target, env, to: to.clone(), pending },
            None => Job::List { view: id, target, env, then: Some(pending), retry: false },
        };
        self.term.submit(job)
    }

    /// 送り先の種類を決めた（[`Read::SendTarget`]）
    pub(super) fn send_target_chosen(&mut self, id: u32, text: &str) {
        let Some(target) = Target::parse(text.trim()) else {
            self.echo(id, tr!("There is no destination named {name}", name = text));
            return;
        };
        let env = self.term_env(id);
        if let Err(e) = self.term.submit(Job::List { view: id, target, env, then: None, retry: false }) {
            self.echo(id, e);
        }
    }

    /// 送り先のペインを決めた（[`Read::SendPane`]）
    pub(super) fn send_pane_chosen(&mut self, id: u32, pick: PanePick, text: &str) {
        let Some(i) = pick.labels.iter().position(|l| l == text) else {
            self.echo(id, tr!("There is no pane named {name}", name = text));
            return;
        };
        let p = &pick.listing.panes[i];
        let pane = Pane {
            kind: pick.listing.kind,
            instance: pick.listing.instance.clone(),
            id: p.id.clone(),
            title: p.title.clone(),
            cwd: p.cwd.clone(),
        };
        self.send_targets.set(pick.target, pane.clone());
        match pick.then {
            Some(pending) => {
                let job = Job::Send { view: id, target: pick.target, env: self.term_env(id), to: pane, pending };
                if let Err(e) = self.term.submit(job) {
                    self.echo(id, e);
                }
            }
            None => self.echo(
                id,
                tr!("The destination of {target} is now {pane}", target = pick.target.label(), pane = pane.describe()),
            ),
        }
    }

    /// 端末の CLI の結果を受け取る（編集スレッドが起こされたとき）
    pub fn poll_term(&mut self) {
        // 結果を受けて呼んだもの（選び直すための一覧など）も、続けて受け取る（テストではその場で済む）
        loop {
            let batch = self.term.poll();
            if batch.is_empty() {
                break;
            }
            for done in batch {
                self.term_done(done);
            }
        }
    }

    fn term_done(&mut self, done: Done) {
        match done {
            Done::Listed { view, .. } if !self.views.contains_key(&view) => {}
            Done::Listed { view, target, result, then, retry } => match result {
                Ok(l) => self.pick_pane(view, target, l, then, retry),
                Err(e) => self.echo(view, e),
            },
            Done::Sent { view, target, to, result, pending } => match result {
                Ok(()) => {
                    let moved = if pending.focus { tr!(" (moved to the pane)") } else { String::new() };
                    // 日本語では、英数字で終わるとき（@path など）だけ、後ろに空白を入れる
                    let ja = syake_i18n::lang() == syake_i18n::Lang::Ja;
                    let sp = if ja && pending.what.ends_with(|c: char| c.is_ascii()) { " " } else { "" };
                    let what = format!("{}{sp}", pending.what);
                    self.echo(
                        view,
                        tr!(
                            "Sent {what} to {target} ({pane}){moved}{note}",
                            what,
                            target = target.label(),
                            pane = to.describe(),
                            moved,
                            note = pending.note
                        ),
                    );
                }
                Err(SendError::Gone) if self.views.contains_key(&view) => {
                    // 閉じたペイン。記憶を消して、選び直してもらう
                    self.send_targets.forget(target, to.kind);
                    let job = Job::List { view, target, env: self.term_env(view), then: Some(pending), retry: true };
                    if let Err(e) = self.term.submit(job) {
                        self.echo(view, e);
                    }
                }
                Err(SendError::Gone) => self.send_targets.forget(target, to.kind),
                Err(SendError::Other(e)) => self.echo(view, e),
            },
        }
    }

    /// ペインの一覧から選んでもらう
    fn pick_pane(&mut self, id: u32, target: Target, mut l: Listing, then: Option<Pending>, retry: bool) {
        if self.views[&id].mini.is_some() {
            log!("ミニバッファを使っているので、送り先のペインを尋ねなかった");
            return;
        }
        l.panes.retain(|p| p.id != l.self_pane);
        if l.panes.is_empty() {
            let msg = tr!(
                "{terminal} has no pane for it (open a pane of {target}, then try again)",
                terminal = l.kind.label(),
                target = target.label()
            );
            self.echo(id, msg);
            return;
        }
        // 記憶しているペイン、それらしいペインの順に並べる（ほかは端末の一覧の順）
        let cur =
            self.send_targets.map.get(&(target, l.kind)).filter(|p| p.instance == l.instance).map(|p| p.id.clone());
        l.panes.sort_by_key(|p| (Some(&p.id) != cur.as_ref(), !looks_like(target, p)));
        let labels = l
            .panes
            .iter()
            .map(|p| format!("{}  {}", short_id(l.kind, &p.id), p.title.as_deref().unwrap_or("").trim()))
            .collect();
        let target_name = target.label();
        let prompt = if retry {
            tr!("Pane to send to for {target} (the previous pane is gone): ", target = target_name)
        } else {
            tr!("Pane to send to for {target}: ", target = target_name)
        };
        self.read(id, prompt, "", None, Read::SendPane(Box::new(PanePick { target, listing: l, labels, then })));
    }

    /// 送り先の種類の候補
    pub(super) fn send_target_cands(&self, id: u32) -> Vec<Cand> {
        let cands = detect::candidates(&self.term_env(id));
        Target::ALL
            .iter()
            .map(|t| {
                let cur = self.send_targets.find(*t, &cands).map(|p| tr!("current: {pane}", pane = p.describe()));
                Cand::new(t.id(), format!("{}  {}", t.label(), cur.unwrap_or_default()))
            })
            .collect()
    }

    /// ペインの候補（説明は cwd と、tmux ならコマンド）
    pub(super) fn send_pane_cands(pick: &PanePick) -> Vec<Cand> {
        let home = std::env::home_dir().map(|h| h.display().to_string()).filter(|h| !h.is_empty());
        pick.labels
            .iter()
            .zip(&pick.listing.panes)
            .map(|(label, p)| {
                let mut cwd = p.cwd.clone().unwrap_or_default();
                if let Some(h) = &home
                    && let Some(rest) = cwd.strip_prefix(h.as_str())
                {
                    cwd = format!("~{rest}");
                }
                let cmd = p.command.as_deref().map(|c| format!("{c}  ")).unwrap_or_default();
                Cand::new(label, format!("{cmd}{cwd}"))
            })
            .collect()
    }

    // -----------------------------------------------------------------------
    // 位置とパス
    // -----------------------------------------------------------------------

    /// 有効なリージョン（マークが有効で、空でない）
    fn active_region(&self, id: u32) -> Option<std::ops::Range<usize>> {
        let e = self.cur(id);
        let m = self.mark(id).filter(|_| e.mark_active)?;
        let p = self.point(id);
        (m != p).then(|| m.min(p)..m.max(p))
    }

    /// リージョンの行（1 から数える）。行の先頭で終わっていれば、その行は含めない
    fn region_lines(&self, id: u32) -> Option<(usize, usize)> {
        let r = self.active_region(id)?;
        let b = self.buf(id);
        let first = b.line_of(r.start);
        let mut last = b.line_of(r.end);
        if last > first && b.line_start(last) == r.end {
            last -= 1;
        }
        Some((first + 1, last + 1))
    }

    /// エージェントに送るパス。プロジェクトの中ならルートからの相対パス（区切りは `/`）、外なら絶対パス
    fn agent_path(&self, path: &Path) -> String {
        let rel = self.project.as_ref().and_then(|root| {
            path.strip_prefix(root).ok().map(Path::to_path_buf).or_else(|| {
                let (p, r) = (syake_protocol::project::canonical(path), syake_protocol::project::canonical(root));
                p.strip_prefix(r).ok().map(Path::to_path_buf)
            })
        });
        match rel {
            Some(r) => r.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/"),
            None => path.display().to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 記憶はプロジェクトごとに書き出し_ほかのプロジェクトの行は残す() {
        let dir = std::env::temp_dir().join(format!("syake-targets-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("send-targets.tsv");
        std::fs::write(&path, "other\tagent\twezterm\ts\t9\tclaude\t/x\n").unwrap();
        let mut t = Targets::load(path.clone(), "/p".into());
        assert!(t.map.is_empty(), "ほかのプロジェクトの行は読まない");
        let pane = Pane {
            kind: Kind::Tmux,
            instance: "/tmp/tmux,1,0".into(),
            id: "%3".into(),
            title: Some("a\tb".into()),
            cwd: Some("/p".into()),
        };
        t.set(Target::Shell, pane.clone());
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("other\tagent\twezterm\ts\t9\tclaude\t/x\n"), "{text}");
        assert!(text.contains("/p\tshell\ttmux\t/tmp/tmux,1,0\t%3\ta b\t/p\n"), "{text}");
        let t2 = Targets::load(path.clone(), "/p".into());
        let cand = |instance: &str| Candidate { kind: Kind::Tmux, pane: "%1".into(), instance: instance.into() };
        assert_eq!(t2.find(Target::Shell, &[cand("/tmp/tmux,1,0")]).map(|p| p.id.as_str()), Some("%3"));
        assert!(t2.find(Target::Shell, &[cand("/tmp/tmux,2,0")]).is_none(), "端末を起動し直したら使わない");
        assert!(t2.find(Target::Agent, &[cand("/tmp/tmux,1,0")]).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn それらしいペインはタイトルかコマンドで見分ける() {
        let p = |title: &str, cmd: Option<&str>| PaneInfo {
            title: Some(title.into()),
            command: cmd.map(Into::into),
            ..Default::default()
        };
        assert!(looks_like(Target::Agent, &p("✳ Claude Code", None)));
        assert!(looks_like(Target::Agent, &p("x", Some("claude"))));
        assert!(!looks_like(Target::Agent, &p("claudette", None)));
        assert!(looks_like(Target::Shell, &p("", Some("zsh"))));
        assert!(!looks_like(Target::Shell, &p("vim main.rs", Some("vim"))));
    }
}
