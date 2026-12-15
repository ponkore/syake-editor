//! バックエンド: 接続を受け付ける非同期の部分（tokio）と、編集スレッド。
//!
//! - 接続ごとに読み取りタスクと書き込みタスクを持つ。読み取りタスクは
//!   受け取ったメッセージを編集スレッドのキュー（上限なし）に入れるだけで、待たない。
//! - C-g（Interrupt）は、読み取りタスクの中ですぐに中断フラグを立てる。
//!   編集スレッドがコマンドを実行中でも、キューの後ろに並ばずに効く。
//! - 編集スレッドは、溜まったメッセージをまとめて処理してから、ビューごとに
//!   差分のフレームを 1 回だけ作って送る（キー入力が溜まっていても描画は 1 回）。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

use crate::editor::{Action, Editor};
use crate::endpoint::{self, Endpoint};
use crate::proto::*;
use crate::sys;

struct Shared {
    interrupt: AtomicBool,
    interrupt_seq: AtomicU64,
    interrupt_client: AtomicU32,
    clients: AtomicU32,
    lines: AtomicU64,
    started: Instant,
    proto: u32,
    project: String,
    security: String,
    shutdown: UnboundedSender<()>,
}

enum Ev {
    Connect { id: u32, tx: UnboundedSender<S2C>, cols: u16, rows: u16 },
    Msg { id: u32, msg: C2S },
    Disconnect { id: u32 },
}

pub fn run(project: PathBuf) -> std::io::Result<()> {
    let ep = Endpoint::for_project(&project);
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build()?;
    rt.block_on(serve(ep))
}

async fn serve(ep: Endpoint) -> std::io::Result<()> {
    let Some((mut listener, security)) = endpoint::bind(&ep)? else {
        eprintln!("[backend {}] ほかのバックエンドが動いているので終了", std::process::id());
        return Ok(());
    };
    let proto = proto_version();
    endpoint::write_info(&ep, std::process::id(), proto)?;
    eprintln!("[backend {}] 起動 proto={proto} {}", std::process::id(), ep.address());
    let (shutdown_tx, mut shutdown_rx) = unbounded_channel::<()>();
    let shared = Arc::new(Shared {
        interrupt: AtomicBool::new(false),
        interrupt_seq: AtomicU64::new(0),
        interrupt_client: AtomicU32::new(0),
        clients: AtomicU32::new(0),
        lines: AtomicU64::new(0),
        started: Instant::now(),
        proto,
        project: ep.project.display().to_string(),
        security,
        shutdown: shutdown_tx,
    });
    let (etx, erx) = mpsc::channel::<Ev>();
    {
        let shared = shared.clone();
        std::thread::Builder::new().name("editor".into()).spawn(move || editor_loop(erx, shared))?;
    }
    let mut next_id = 1u32;
    loop {
        tokio::select! {
            conn = listener.accept() => match conn {
                Ok(s) => {
                    let id = next_id;
                    next_id += 1;
                    tokio::spawn(handle_conn(s, id, etx.clone(), shared.clone()));
                }
                Err(e) => eprintln!("[backend] accept: {e}"),
            },
            _ = shutdown_rx.recv() => break,
        }
    }
    listener.cleanup();
    let _ = std::fs::remove_file(ep.info_path());
    eprintln!("[backend {}] 終了", std::process::id());
    // 編集スレッドがコマンドの実行中でも終わる
    std::process::exit(0);
}

async fn handle_conn<S>(mut s: S, id: u32, etx: mpsc::Sender<Ev>, shared: Arc<Shared>)
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    // 版の確認（固定の 8 バイト）
    let Ok(client_proto) = read_handshake(&mut s).await else { return };
    if s.write_all(&handshake_bytes(shared.proto)).await.is_err() {
        return;
    }
    if client_proto != shared.proto {
        // 版が違う。1 バイトの終了要求だけ受け付ける
        let mut b = [0u8; 1];
        if s.read_exact(&mut b).await.is_ok() && b[0] == RAW_SHUTDOWN {
            let _ = shared.shutdown.send(());
        }
        return;
    }
    let (mut rd, mut wr) = tokio::io::split(s);
    let (tx, mut rx) = unbounded_channel::<S2C>();
    tokio::spawn(async move {
        while let Some(m) = rx.recv().await {
            let bye = matches!(m, S2C::Bye);
            if write_msg(&mut wr, &m).await.is_err() || bye {
                break;
            }
        }
    });
    let mut connected = false;
    loop {
        let msg = match read_msg::<_, C2S>(&mut rd).await {
            Ok((m, _)) => m,
            Err(_) => break,
        };
        match msg {
            C2S::Hello { cols, rows, .. } if !connected => {
                connected = true;
                shared.clients.fetch_add(1, Ordering::SeqCst);
                let _ = etx.send(Ev::Connect { id, tx: tx.clone(), cols, rows });
            }
            C2S::Interrupt { seq } => {
                // 優先経路: 編集スレッドを待たずにフラグを立てる
                shared.interrupt_seq.store(seq, Ordering::SeqCst);
                shared.interrupt_client.store(id, Ordering::SeqCst);
                shared.interrupt.store(true, Ordering::SeqCst);
                let _ = etx.send(Ev::Msg { id, msg: C2S::Interrupt { seq } });
            }
            C2S::Stats => {
                let (rss, peak) = sys::rss();
                let _ = tx.send(S2C::Stats(Stats {
                    pid: std::process::id(),
                    proto: shared.proto,
                    version: APP_VERSION.into(),
                    project: shared.project.clone(),
                    clients: shared.clients.load(Ordering::SeqCst),
                    lines: shared.lines.load(Ordering::SeqCst),
                    uptime_ms: shared.started.elapsed().as_millis() as u64,
                    rss,
                    peak_rss: peak,
                    job: sys::job_info(),
                    security: shared.security.clone(),
                }));
            }
            C2S::Shutdown => {
                let _ = tx.send(S2C::Bye);
                tokio::time::sleep(Duration::from_millis(20)).await;
                let _ = shared.shutdown.send(());
            }
            C2S::Detach => break,
            m if connected => {
                let _ = etx.send(Ev::Msg { id, msg: m });
            }
            _ => {}
        }
    }
    if connected {
        shared.clients.fetch_sub(1, Ordering::SeqCst);
        let _ = etx.send(Ev::Disconnect { id });
    }
}

fn editor_loop(erx: mpsc::Receiver<Ev>, shared: Arc<Shared>) {
    let mut ed = Editor::new();
    let mut txs: std::collections::BTreeMap<u32, UnboundedSender<S2C>> = Default::default();
    let mut replied_interrupt = 0u64;
    while let Ok(first) = erx.recv() {
        let mut batch = vec![first];
        while let Ok(e) = erx.try_recv() {
            batch.push(e);
        }
        for ev in batch {
            match ev {
                Ev::Connect { id, tx, cols, rows } => {
                    ed.add_view(id, cols, rows);
                    let _ = tx.send(S2C::HelloOk { version: APP_VERSION.into(), client_id: id, pid: std::process::id() });
                    txs.insert(id, tx);
                }
                Ev::Disconnect { id } => {
                    ed.views.remove(&id);
                    txs.remove(&id);
                }
                Ev::Msg { id, msg } => match msg {
                    C2S::Open { path } => {
                        if let Err(e) = ed.open(&path) {
                            ed.message = format!("{path} を開けない: {e}");
                        }
                    }
                    C2S::Resize { cols, rows } => ed.resize(id, cols, rows),
                    C2S::Key { seq, ev } => {
                        if let Action::Busy(ms) = ed.key(id, seq, &ev) {
                            run_busy(&mut ed, &shared, &txs, ms, &mut replied_interrupt);
                        }
                    }
                    C2S::Command { seq, name, arg } => {
                        ed.ack(id, seq);
                        if name == "busy" {
                            run_busy(&mut ed, &shared, &txs, arg, &mut replied_interrupt);
                        }
                    }
                    C2S::Interrupt { seq } => {
                        // 実行中のコマンドが無いときの C-g
                        if seq > replied_interrupt {
                            replied_interrupt = seq;
                            shared.interrupt.store(false, Ordering::SeqCst);
                            ed.message = "Quit".into();
                            if let Some(tx) = txs.get(&id) {
                                let _ = tx.send(S2C::Interrupted { seq, busy: false, busy_ms: 0 });
                            }
                        }
                    }
                    _ => {}
                },
            }
        }
        shared.lines.store(ed.total_lines() as u64, Ordering::SeqCst);
        let ids: Vec<u32> = ed.views.keys().copied().collect();
        for id in ids {
            if let (Some(f), Some(tx)) = (ed.frame(id), txs.get(&id)) {
                let _ = tx.send(S2C::Frame(f));
            }
        }
    }
}

/// 中断フラグを見ながら CPU を使い続ける（Steel のコマンドやホスト関数の代わり）
fn run_busy(
    ed: &mut Editor,
    shared: &Shared,
    txs: &std::collections::BTreeMap<u32, UnboundedSender<S2C>>,
    ms: u64,
    replied: &mut u64,
) {
    let start = Instant::now();
    let end = start + Duration::from_millis(ms);
    let mut x = 0u64;
    let mut interrupted = false;
    while Instant::now() < end {
        for i in 0..2000u64 {
            x = std::hint::black_box(x.wrapping_mul(6364136223846793005).wrapping_add(i));
        }
        if shared.interrupt.swap(false, Ordering::SeqCst) {
            interrupted = true;
            break;
        }
    }
    let el = start.elapsed().as_millis() as u64;
    if interrupted {
        let seq = shared.interrupt_seq.load(Ordering::SeqCst);
        let who = shared.interrupt_client.load(Ordering::SeqCst);
        *replied = (*replied).max(seq);
        ed.message = format!("C-g でコマンドを中断した（{el} ms 実行）");
        if let Some(tx) = txs.get(&who) {
            let _ = tx.send(S2C::Interrupted { seq, busy: true, busy_ms: el });
        }
    } else {
        ed.message = format!("コマンドが終わった（{el} ms）");
    }
}
