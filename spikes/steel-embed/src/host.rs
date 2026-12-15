//! 拡張言語ホスト: Steel の Engine を専用のワーカースレッドで動かし、UI 側からジョブを投げて結果を受け取る。
//!
//! - Engine はワーカースレッドの**中で**生成し、そのスレッドから動かさない（`sync` feature は不要）
//! - 中断（C-g）は `ThreadStateController::interrupt()` で行う。Steel の VM は命令ごとにこのフラグを確認する
//! - ネイティブ関数（Rust のホスト関数）の実行中は VM の確認が働かないので、別の中断フラグ（`cancel`）も同時に立てる
//! - 中断が**別のジョブに当たらない**よう、ジョブ番号で照合し、照合と中断を同じロックの中で行う

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use steel::SteelVal;
use steel::steel_vm::engine::Engine;
use steel::steel_vm::ThreadStateController;

use crate::editor;

pub type JobId = u64;

/// ワーカーで実行する仕事。
pub enum Job {
    /// Scheme のコードを評価する
    Eval(String),
    /// ファイルを読み込んで評価する（設定ファイルの読み込み・再読み込み）
    Load(PathBuf),
    /// 登録済みのコマンドを名前で呼ぶ（M-x、キーバインド）
    Command(String),
    /// ワーカー上でエディタの状態を参照する（テストや描画用のスナップショット取得の代わり）
    Query(Box<dyn FnOnce(&mut editor::Editor) -> String + Send>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// 正常終了。最後の値を文字列にしたもの
    Ok(String),
    /// Scheme のエラー（構文エラー、型エラー、契約違反など）。表示用に整形したメッセージ
    Error(String),
    /// C-g による中断
    Interrupted,
}

#[derive(Debug)]
pub struct JobResult {
    pub id: JobId,
    pub outcome: Outcome,
    pub elapsed: Duration,
}

/// どの Engine を作るか（起動時間の比較用）。
#[derive(Clone, Copy, Debug)]
pub enum EngineKind {
    /// 標準（prelude 込み）
    Standard,
    /// 最小限（`Engine::new_base`）
    Base,
}

struct Shared {
    /// 実行中のジョブ番号。中断の照合と、ジョブの開始・終了は、このロックの中で行う
    running: Mutex<Option<JobId>>,
    controller: OnceLock<ThreadStateController>,
    /// ホスト関数（ネイティブコード）向けの中断フラグ
    cancel: Arc<AtomicBool>,
}

pub struct ExtensionHost {
    job_tx: Option<mpsc::Sender<(JobId, Job)>>,
    result_rx: mpsc::Receiver<JobResult>,
    shared: Arc<Shared>,
    next_id: JobId,
    /// 先に届いた、他のジョブの結果
    pending: HashMap<JobId, JobResult>,
    worker: Option<JoinHandle<()>>,
    /// Engine の生成とホスト API の登録にかかった時間
    pub init_time: Duration,
}

impl ExtensionHost {
    /// ワーカースレッドを起動し、Engine の準備ができるまで待つ。
    pub fn start(kind: EngineKind) -> Self {
        let (job_tx, job_rx) = mpsc::channel::<(JobId, Job)>();
        let (result_tx, result_rx) = mpsc::channel::<JobResult>();
        let (ready_tx, ready_rx) = mpsc::channel::<Duration>();
        let shared = Arc::new(Shared {
            running: Mutex::new(None),
            controller: OnceLock::new(),
            cancel: Arc::new(AtomicBool::new(false)),
        });

        let sh = shared.clone();
        let worker = std::thread::Builder::new()
            .name("steel-worker".into())
            .stack_size(32 * 1024 * 1024)
            .spawn(move || {
                let t = Instant::now();
                let mut engine = match kind {
                    EngineKind::Standard => Engine::new(),
                    EngineKind::Base => Engine::new_base(),
                };
                editor::install(&mut engine, sh.cancel.clone());
                editor::install_bench_fns(&mut engine);
                let _ = sh.controller.set(engine.get_thread_state_controller());
                ready_tx.send(t.elapsed()).unwrap();
                worker_loop(&mut engine, &sh, job_rx, result_tx);
            })
            .expect("ワーカースレッドを起動できない");

        let init_time = ready_rx.recv().expect("ワーカーの初期化に失敗した");
        Self {
            job_tx: Some(job_tx),
            result_rx,
            shared,
            next_id: 1,
            pending: HashMap::new(),
            worker: Some(worker),
            init_time,
        }
    }

    pub fn submit(&mut self, job: Job) -> JobId {
        let id = self.next_id;
        self.next_id += 1;
        self.job_tx.as_ref().unwrap().send((id, job)).expect("ワーカーが停止している");
        id
    }

    pub fn eval(&mut self, src: impl Into<String>) -> JobId {
        self.submit(Job::Eval(src.into()))
    }

    /// C-g: ジョブ `id` が実行中なら中断する。実行中でなければ何もせず false を返す
    /// （すでに終わったジョブへの中断が、次のジョブに当たることはない）。
    pub fn cancel(&self, id: JobId) -> bool {
        let running = self.shared.running.lock().unwrap();
        if *running == Some(id) {
            self.shared.controller.get().unwrap().interrupt();
            self.shared.cancel.store(true, Ordering::Relaxed);
            true
        } else {
            false
        }
    }

    /// ジョブ `id` の結果を待つ。
    pub fn wait(&mut self, id: JobId) -> JobResult {
        if let Some(r) = self.pending.remove(&id) {
            return r;
        }
        loop {
            let r = self.result_rx.recv().expect("ワーカーが停止している");
            if r.id == id {
                return r;
            }
            self.pending.insert(r.id, r);
        }
    }

    /// 投げて待つ。
    pub fn run(&mut self, job: Job) -> JobResult {
        let id = self.submit(job);
        self.wait(id)
    }

    pub fn run_eval(&mut self, src: impl Into<String>) -> Outcome {
        self.run(Job::Eval(src.into())).outcome
    }

    pub fn query<R: Send + 'static>(&mut self, f: impl FnOnce(&mut editor::Editor) -> R + Send + 'static) -> R {
        let slot = Arc::new(Mutex::new(None));
        let s = slot.clone();
        self.run(Job::Query(Box::new(move |e| {
            *s.lock().unwrap() = Some(f(e));
            String::new()
        })));
        slot.lock().unwrap().take().unwrap()
    }
}

impl Drop for ExtensionHost {
    fn drop(&mut self) {
        self.job_tx.take(); // チャネルを閉じるとワーカーのループが終わる
        if let Some(w) = self.worker.take() {
            let _ = w.join();
        }
    }
}

fn worker_loop(
    engine: &mut Engine,
    sh: &Shared,
    job_rx: mpsc::Receiver<(JobId, Job)>,
    result_tx: mpsc::Sender<JobResult>,
) {
    let controller = sh.controller.get().unwrap();
    for (id, job) in job_rx {
        {
            // 開始: 前のジョブに向けた中断の残りをここで消す（照合と同じロックの中）
            let mut running = sh.running.lock().unwrap();
            *running = Some(id);
            controller.resume();
            sh.cancel.store(false, Ordering::Relaxed);
        }
        let t = Instant::now();
        let result: Result<String, steel::SteelErr> = match job {
            Job::Eval(src) => engine.compile_and_run_raw_program(src).map(last_value),
            Job::Load(path) => match std::fs::read_to_string(&path) {
                Ok(src) => engine
                    .compile_and_run_raw_program_with_path(src, path.clone())
                    .map(last_value),
                Err(e) => Ok(format!("読み込めない: {}: {e}", path.display())),
            },
            Job::Command(name) => {
                // 呼ぶたびに名前で引く。再定義（設定の再読み込み）はすぐに反映される
                let func = editor::with_editor(|e| e.commands.get(&name).map(|c| c.func.clone()));
                match func {
                    Some(f) => engine.call_function_with_args(f, vec![]).map(|v| v.to_string()),
                    None => Err(steel::SteelErr::new(
                        steel::rerrs::ErrorKind::FreeIdentifier,
                        format!("コマンド {name} は定義されていない"),
                    )),
                }
            }
            Job::Query(f) => Ok(editor::with_editor(f)),
        };
        let elapsed = t.elapsed();
        let interrupted = {
            let mut running = sh.running.lock().unwrap();
            *running = None;
            sh.cancel.load(Ordering::Relaxed)
        };
        let outcome = match result {
            Ok(v) => Outcome::Ok(v),
            Err(_) if interrupted => Outcome::Interrupted,
            Err(e) => Outcome::Error(
                engine.raise_error_to_string(e.clone()).unwrap_or_else(|| e.to_string()),
            ),
        };
        if result_tx.send(JobResult { id, outcome, elapsed }).is_err() {
            break;
        }
    }
}

fn last_value(vs: Vec<SteelVal>) -> String {
    vs.last().map(|v| v.to_string()).unwrap_or_default()
}
