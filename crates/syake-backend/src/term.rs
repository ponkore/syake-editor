//! ターミナルアダプタの呼び出し（docs/concept-r4.md §5-5）。
//!
//! 端末の CLI を呼ぶのは 1 回 10〜42 ms かかる（Rex のペインの一覧は、ブロックの数だけ呼ぶ）。編集スレッドを
//! 止めないように、専用のスレッドで 1 つずつ順に呼ぶ（送る順を保つため）。済んだら編集スレッドを起こし、
//! 編集スレッドは [`TermJobs::poll`] で結果を受け取る。
//!
//! 端末の環境変数（どのペインか、端末の CLI がどこにつなぐか）は、クライアントから受け取ったものを使う。
//! バックエンドは端末を持たず、クライアントごとに入っている端末が違うため。

use std::sync::{Arc, mpsc};
use syake_i18n::tr;

use syake_term::send::{self, Op};
use syake_term::{Env, Kind, PaneInfo, TermAdapter, detect};

/// 送り先の種類（送り方と、記憶するペインが違う。§5-5）
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Target {
    /// claude などのエージェント
    Agent,
    /// シェル
    Shell,
}

impl Target {
    pub const ALL: [Target; 2] = [Target::Agent, Target::Shell];

    /// 記憶と M-x で使う名前
    pub fn id(self) -> &'static str {
        match self {
            Target::Agent => "agent",
            Target::Shell => "shell",
        }
    }

    pub fn parse(s: &str) -> Option<Target> {
        Self::ALL.into_iter().find(|t| t.id() == s)
    }

    /// 利用者に見せる名前
    pub fn label(self) -> String {
        match self {
            Target::Agent => tr!("the agent"),
            Target::Shell => tr!("the shell"),
        }
    }
}

/// 記憶している送り先のペイン
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pane {
    pub kind: Kind,
    /// 端末の実体（[`detect::Candidate::instance`]）。違えば、端末を起動し直したので使わない
    pub instance: String,
    pub id: String,
    pub title: Option<String>,
    pub cwd: Option<String>,
}

impl Pane {
    /// 「WezTerm のペイン 3「claude」」
    pub fn describe(&self) -> String {
        let id = short_id(self.kind, &self.id);
        match self.title.as_deref().filter(|t| !t.trim().is_empty()) {
            Some(t) => tr!("pane {id} of {terminal} \"{title}\"", terminal = self.kind.label(), id, title = t.trim()),
            None => tr!("pane {id} of {terminal}", terminal = self.kind.label(), id),
        }
    }
}

/// ペインの ID を短くする（Rex の `block:01a25d88-…` は先頭の 8 文字に）
pub fn short_id(kind: Kind, id: &str) -> &str {
    match kind {
        Kind::Rex => {
            let s = id.strip_prefix("block:").unwrap_or(id);
            s.get(..8).unwrap_or(s)
        }
        _ => id,
    }
}

/// 送り先が決まったら送るもの
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pending {
    pub ops: Vec<Op>,
    /// 送った後で、送り先のペインにフォーカスを移す
    pub focus: bool,
    /// 送ったときの知らせ（「@src/a.rs#L1-2 」など）
    pub what: String,
    /// 送ったときの知らせに添えること（未保存の変更があった、など）
    pub note: String,
}

/// ペインの一覧（自分のいる端末の）
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listing {
    pub kind: Kind,
    pub instance: String,
    /// 自分（クライアント）のペイン
    pub self_pane: String,
    pub panes: Vec<PaneInfo>,
}

pub enum Job {
    /// ペインの一覧を取る（送り先を選ぶため）。`then` は、選んだら送るもの。
    /// `retry` は、記憶していたペインが無くなったので選び直す
    List { view: u32, target: Target, env: Env, then: Option<Pending>, retry: bool },
    /// 送る
    Send { view: u32, target: Target, env: Env, to: Pane, pending: Pending },
}

#[derive(Debug)]
pub enum SendError {
    /// 送り先のペインが無い（閉じた）
    Gone,
    Other(String),
}

pub enum Done {
    Listed { view: u32, target: Target, result: Result<Listing, String>, then: Option<Pending>, retry: bool },
    Sent { view: u32, target: Target, to: Pane, result: Result<(), SendError>, pending: Pending },
}

/// 端末の種類と環境変数から、アダプタを作る（テストでは偽物を作る）
pub type Factory = Arc<dyn Fn(Kind, &Env) -> Box<dyn TermAdapter> + Send + Sync>;

enum Mode {
    /// 使えない（編集スレッドが用意する前と、テストで指定しないとき）
    Off,
    Thread(mpsc::Sender<Job>),
    /// その場で呼ぶ（テスト用）
    #[cfg(test)]
    Inline(Factory, mpsc::Sender<Done>),
}

pub struct TermJobs {
    mode: Mode,
    done: mpsc::Receiver<Done>,
}

impl Default for TermJobs {
    fn default() -> Self {
        Self { mode: Mode::Off, done: mpsc::channel().1 }
    }
}

impl TermJobs {
    /// 専用のスレッドで呼ぶ。済むたびに `wake` を呼ぶ
    pub fn spawn(wake: Arc<dyn Fn() + Send + Sync>) -> std::io::Result<Self> {
        let (tx, rx) = mpsc::channel::<Job>();
        let (dtx, done) = mpsc::channel();
        let factory: Factory = Arc::new(|kind, env| kind.make(env));
        std::thread::Builder::new().name("term".into()).spawn(move || {
            for job in rx {
                if dtx.send(run(&factory, job)).is_err() {
                    break;
                }
                wake();
            }
        })?;
        Ok(Self { mode: Mode::Thread(tx), done })
    }

    /// その場で呼ぶ（テスト用）。結果は [`TermJobs::poll`] で受け取る
    #[cfg(test)]
    pub fn inline(factory: Factory) -> Self {
        let (dtx, done) = mpsc::channel();
        Self { mode: Mode::Inline(factory, dtx), done }
    }

    pub fn submit(&self, job: Job) -> Result<(), String> {
        match &self.mode {
            Mode::Off => Err(tr!("The terminal adapter is not available")),
            Mode::Thread(tx) => tx.send(job).map_err(|_| tr!("The thread of the terminal adapter has stopped")),
            #[cfg(test)]
            Mode::Inline(f, dtx) => {
                let _ = dtx.send(run(f, job));
                Ok(())
            }
        }
    }

    pub fn poll(&self) -> Vec<Done> {
        self.done.try_iter().collect()
    }
}

/// 端末の中にいなければ、そう知らせる
pub fn not_in_terminal() -> String {
    tr!("Not inside a terminal that the adapter supports (WezTerm, tmux, Rex)")
}

fn run(factory: &Factory, job: Job) -> Done {
    match job {
        Job::List { view, target, env, then, retry } => {
            Done::Listed { view, target, result: list(factory, &env), then, retry }
        }
        Job::Send { view, target, env, to, pending } => {
            let a = factory(to.kind, &env);
            let result = match send::run(a.as_ref(), &to.id, &pending.ops) {
                // 無いペインへの送信はエラーになる（3 つの端末とも）。一覧で確かめる
                Err(e) => match a.list_panes() {
                    Ok(panes) if !panes.iter().any(|p| p.id == to.id) => Err(SendError::Gone),
                    _ => Err(SendError::Other(e.to_string())),
                },
                Ok(()) if pending.focus => a
                    .focus(&to.id)
                    .map_err(|e| SendError::Other(tr!("Sent, but could not move to the pane: {error}", error = e))),
                Ok(()) => Ok(()),
            };
            Done::Sent { view, target, to, result, pending }
        }
    }
}

/// 自分のいる端末のペインの一覧。入れ子のときは内側から試し、一覧に自分のペインがある端末を使う
/// （外側の端末の環境変数が残っていることがあるため。§5-5）
fn list(factory: &Factory, env: &Env) -> Result<Listing, String> {
    let cands = detect::candidates(env);
    let mut first: Option<Result<Listing, String>> = None;
    for c in cands {
        let a = factory(c.kind, env);
        let r = a
            .list_panes()
            .map(|panes| Listing { kind: c.kind, instance: c.instance, self_pane: c.pane, panes })
            .map_err(|e| e.to_string());
        if let Ok(l) = &r
            && l.panes.iter().any(|p| p.id == l.self_pane)
        {
            return r;
        }
        first.get_or_insert(r);
    }
    first.unwrap_or_else(|| Err(not_in_terminal()))
}
