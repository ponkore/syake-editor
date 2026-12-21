//! ファイラー（yazi）を、端末のペインで動かす（docs/concept-r4.md §5-8）。
//!
//! 拡張（Steel）の `filer-run` / `filer-run-pane` で頼まれたコマンドを、専用のスレッドで動かす。
//! コマンドにはクライアントの端末の環境変数（`TMUX`、`WEZTERM_PANE` など。§5-5）を渡す。バックエンドは
//! 端末を持たず、クライアントごとに入っている端末が違うため、自分の分は消してから渡す。
//!
//! 待ち方は 2 つ:
//!
//! - [`Wait::Exit`] … コマンドが終わるまで待つ（tmux の `display-popup -E`、`rex run --wait` など)
//! - [`Wait::Pane`] … コマンドの標準出力をペインの ID とみなし、そのペインが消えるまで待つ
//!   （WezTerm の `cli split-pane` は、ペインを作るとすぐ終わるため）。標準出力が JSON のオブジェクトなら、
//!   その `block_ids` の最初のものをペインの ID とする（Rex の `rex api call session.new_layer`。
//!   フローティングのレイヤーを作るとすぐ終わる）
//!
//! 待ち終わったら、自分（クライアント）のペインにフォーカスを戻し（ファイラーのペインが閉じたあと、
//! フォーカスがほかへ行く端末があるため）、選んだファイルの一時ファイル（`--chooser-file`）を読んで消し、
//! 編集スレッドに渡す。
//! 端末を明け渡す形（組み込み。クライアントが動かす）は [`crate::editor::FilerRequest`] のほう。

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use syake_protocol::msg::TERM_ENV_VARS;
use syake_term::{Env, Kind};

pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// ペインが消えたかを確かめる間隔と、あきらめるまでの時間（端末の CLI の呼び出しは 1 回 10〜42 ms）
const POLL: Duration = Duration::from_millis(500);
const POLL_LIMIT: Duration = Duration::from_secs(2 * 60 * 60);

/// コマンドが終わるのを待つか、ペインが消えるのを待つか
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wait {
    Exit,
    Pane,
}

/// 拡張が頼んだファイラーの起動
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilerReq {
    /// 動かすプログラムと引数（空でないこと）
    pub command: Vec<String>,
    pub cwd: PathBuf,
    /// クライアントの端末の環境変数
    pub env: Env,
    /// [`Wait::Pane`] で、ペインの一覧を取るために使う
    pub kind: Option<Kind>,
    pub wait: Wait,
    /// 選んだファイルを書かせた一時ファイル（読んだら消す）
    pub chooser: PathBuf,
}

/// 終わった。`result` は選んだファイルの行（絶対パスとは限らない）か、起動できなかった理由
#[derive(Debug)]
pub struct Done {
    pub view: u32,
    pub result: Result<Vec<String>, String>,
}

/// 動かしているファイラー（エディタに 1 つ）
#[derive(Default)]
pub struct FilerJobs {
    wake: Option<Wake>,
    done: Arc<Mutex<Vec<Done>>>,
    /// 終わったことにする（バックエンドを止めるとき。スレッドはそのまま終わる）
    stopped: Arc<AtomicBool>,
    /// コマンドを動かさずに覚えるだけにする（テスト用）
    #[cfg(test)]
    recorded: Option<Vec<(u32, FilerReq)>>,
}

impl FilerJobs {
    /// 終わったら編集スレッドを起こしてもらう
    pub fn set_wake(&mut self, w: Wake) {
        self.wake = Some(w);
    }

    /// 動かし始める（起動できなくても、知らせは [`Self::take`] に届く）
    pub fn start(&mut self, view: u32, req: FilerReq) {
        #[cfg(test)]
        if let Some(rec) = self.recorded.as_mut() {
            let _ = std::fs::remove_file(&req.chooser);
            rec.push((view, req));
            return;
        }
        let (done, wake, stopped) = (self.done.clone(), self.wake.clone(), self.stopped.clone());
        let push = move |result| {
            done.lock().expect("毒されない").push(Done { view, result });
            if let Some(w) = &wake {
                w();
            }
        };
        let chooser = req.chooser.clone();
        if let Err(e) = std::thread::Builder::new().name("filer".into()).spawn(move || {
            let result = run(&req, &stopped);
            if !stopped.load(Ordering::SeqCst) {
                focus_back(&req);
            }
            // 選んだファイルの一時ファイルは、読めても読めなくても消す
            let chosen = std::fs::read_to_string(&req.chooser).unwrap_or_default();
            let _ = std::fs::remove_file(&req.chooser);
            let paths: Vec<String> =
                chosen.lines().map(|l| l.trim_end_matches('\r')).filter(|l| !l.is_empty()).map(String::from).collect();
            // 終了コードが 0 でなくても、選んだファイルがあれば開く（ポップアップを Esc で閉じたときなど。
            // クライアントが動かす形と同じ）
            push(match (result, paths.is_empty()) {
                (Ok(()), _) | (Err(_), false) => Ok(paths),
                (Err(e), true) => Err(e),
            });
        }) {
            let _ = std::fs::remove_file(&chooser);
            self.done
                .lock()
                .expect("毒されない")
                .push(Done { view, result: Err(format!("スレッドを起動できない: {e}")) });
        }
    }

    /// 終わったものを受け取る（編集スレッドが呼ぶ）
    pub fn take(&mut self) -> Vec<Done> {
        std::mem::take(&mut *self.done.lock().expect("毒されない"))
    }

    /// 待つのをやめる（バックエンドを止めるとき。ファイラー自体は端末のペインで動いたまま）
    pub fn stop_all(&mut self) {
        self.stopped.store(true, Ordering::SeqCst);
    }

    /// コマンドを動かさずに覚えるだけにする（テスト用）
    #[cfg(test)]
    pub fn record(&mut self) {
        self.recorded = Some(Vec::new());
    }

    /// 覚えたものを取り出す（テスト用）
    #[cfg(test)]
    pub fn recorded(&mut self) -> Vec<(u32, FilerReq)> {
        std::mem::take(self.recorded.as_mut().expect("record を呼んでから"))
    }
}

/// コマンドを動かし、[`Wait`] に従って待つ
fn run(req: &FilerReq, stopped: &AtomicBool) -> Result<(), String> {
    let (program, args) = req.command.split_first().expect("空でない");
    let mut cmd = Command::new(program);
    cmd.args(args).current_dir(&req.cwd).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    // 自分（バックエンド）の端末の環境変数ではなく、クライアントのものを渡す
    for k in TERM_ENV_VARS {
        cmd.env_remove(k);
    }
    cmd.envs(&req.env);
    #[cfg(windows)]
    {
        // バックエンドはコンソールを持たないので、コンソールのウィンドウが開かないようにする
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let out = cmd
        .spawn()
        .and_then(|c| c.wait_with_output())
        .map_err(|e| format!("{program} を起動できない（PATH に無い？）: {e}"))?;
    if !out.status.success() {
        let msg = String::from_utf8_lossy(&out.stderr);
        let msg = if msg.trim().is_empty() { String::from_utf8_lossy(&out.stdout) } else { msg };
        return Err(format!("{program} が失敗した（{}）: {}", out.status, msg.trim()));
    }
    if req.wait == Wait::Pane {
        let kind = req.kind.ok_or("ペインを待つには端末の種類が要る（この端末の中にいない）")?;
        let Some(pane) = pane_id(&String::from_utf8_lossy(&out.stdout)) else {
            return Err(format!("{program} がペインの ID を出さなかった"));
        };
        wait_pane(kind, &req.env, &pane, stopped);
    }
    Ok(())
}

/// [`Wait::Pane`] のコマンドの標準出力から、ペインの ID を取り出す。ふつうは出力そのもの（WezTerm）。
/// JSON のオブジェクトなら `block_ids` の最初のもの（Rex の `rex api call session.new_layer` など）
fn pane_id(stdout: &str) -> Option<String> {
    let s = stdout.trim();
    if s.starts_with('{') {
        let v: serde_json::Value = serde_json::from_str(s).ok()?;
        return v.get("block_ids")?.get(0)?.as_str().map(str::to_string);
    }
    (!s.is_empty()).then(|| s.to_string())
}

/// ファイラーが終わったら、自分（クライアント）のペインにフォーカスを戻す。Rex は、分けたブロックや
/// フローティングのレイヤーが閉じたあと、フォーカスが元のブロックに戻らないことがある（2026-12-22。
/// 利用者が確かめた）。端末の中にいなければ何もしない
fn focus_back(req: &FilerReq) {
    let Some(kind) = req.kind else { return };
    let adapter = kind.make(&req.env);
    let Some(pane) = adapter.self_pane() else { return };
    if let Err(e) = adapter.focus(&pane) {
        log!("ファイラーのあと、ペイン {pane} にフォーカスを戻せない: {e}");
    }
}

/// ペインが消えるまで待つ（端末に聞けなくなったら、終わったものとみなす）
fn wait_pane(kind: Kind, env: &Env, pane: &str, stopped: &AtomicBool) {
    let adapter = kind.make(env);
    let start = Instant::now();
    while start.elapsed() < POLL_LIMIT {
        std::thread::sleep(POLL);
        if stopped.load(Ordering::SeqCst) {
            return;
        }
        match adapter.list_panes() {
            Ok(panes) if panes.iter().any(|p| p.id == pane) => continue,
            Ok(_) => return,
            Err(e) => {
                log!("ファイラーのペイン {pane} を確かめられない（終わったものとみなす）: {e}");
                return;
            }
        }
    }
    log!("ファイラーのペイン {pane} が {POLL_LIMIT:?} 経っても閉じない（待つのをやめる）");
}

/// 選んだファイルを受け取る一時ファイル（空のものを新しく作る。ほかの人が先に置いたものは使わない）。
/// クライアントが動かす形（端末の明け渡し）では、クライアントの `filer.rs` が同じものを作る
pub fn chooser_file() -> std::io::Result<PathBuf> {
    let dir = std::env::temp_dir();
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos());
    for i in 0..100u32 {
        let p = dir.join(format!("syake-chooser-{}-{nanos}-{i}.txt", std::process::id()));
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&p) {
            Ok(_) => return Ok(p),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::other("名前が空いていない"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(command: &[&str], chooser: PathBuf) -> FilerReq {
        FilerReq {
            command: command.iter().map(|s| s.to_string()).collect(),
            cwd: std::env::temp_dir(),
            env: Env::new(),
            kind: None,
            wait: Wait::Exit,
            chooser,
        }
    }

    /// 終わるのを待ち、選んだファイルを読んで、一時ファイルを消す
    #[test]
    fn コマンドが終わるまで待って選んだファイルを読む() {
        let chooser = chooser_file().unwrap();
        std::fs::write(&chooser, "/a/b.txt\n/c/d.txt\n").unwrap();
        let mut jobs = FilerJobs::default();
        // 何もしないコマンド（一時ファイルは、この試験では先に書いておく）
        let cmd: &[&str] = if cfg!(windows) { &["cmd", "/c", "exit", "0"] } else { &["true"] };
        jobs.start(1, req(cmd, chooser.clone()));
        let done = wait_done(&mut jobs);
        assert_eq!(done.view, 1);
        assert_eq!(done.result.unwrap(), ["/a/b.txt", "/c/d.txt"]);
        assert!(!chooser.exists(), "一時ファイルを消していない");
    }

    #[test]
    fn 起動できなければ知らせる() {
        let chooser = chooser_file().unwrap();
        let mut jobs = FilerJobs::default();
        jobs.start(1, req(&["syake-no-such-filer-command"], chooser.clone()));
        let e = wait_done(&mut jobs).result.unwrap_err();
        assert!(e.contains("起動できない"), "{e}");
        assert!(!chooser.exists(), "一時ファイルを消していない");
    }

    #[test]
    fn 失敗した終了コードを知らせる() {
        let cmd: &[&str] = if cfg!(windows) { &["cmd", "/c", "exit", "3"] } else { &["false"] };
        let chooser = chooser_file().unwrap();
        let mut jobs = FilerJobs::default();
        jobs.start(1, req(cmd, chooser));
        let e = wait_done(&mut jobs).result.unwrap_err();
        assert!(e.contains("失敗した"), "{e}");
        // 選んだファイルがあれば、終了コードが 0 でなくても開く（ポップアップを Esc で閉じたときなど）
        let chooser = chooser_file().unwrap();
        std::fs::write(&chooser, "/a/b.txt\n").unwrap();
        jobs.start(1, req(cmd, chooser));
        assert_eq!(wait_done(&mut jobs).result.unwrap(), ["/a/b.txt"]);
    }

    #[test]
    fn ペインの_id_を取り出す() {
        assert_eq!(pane_id("12\n").as_deref(), Some("12"), "WezTerm は ID だけを出す");
        assert_eq!(pane_id("  \n"), None);
        // Rex の session.new_layer は JSON を返す
        let rex = r#"{"layer_id":"layer:1","block_ids":["block:2"],"revision":3}"#;
        assert_eq!(pane_id(rex).as_deref(), Some("block:2"));
        assert_eq!(pane_id(r#"{"block_ids":[]}"#), None);
        assert_eq!(pane_id("{壊れた"), None);
    }

    fn wait_done(jobs: &mut FilerJobs) -> Done {
        for _ in 0..600 {
            if let Some(d) = jobs.take().pop() {
                return d;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("終わらない");
    }
}
