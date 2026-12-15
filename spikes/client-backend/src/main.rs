//! syake-spike: クライアントとバックエンドの骨格のスパイク（構想書 §9 の 5）。
//!
//!   syake-spike [FILE] [--restart]   クライアント（端末で表示。無ければバックエンドを起動）
//!   syake-spike bench [--out FILE]   シナリオを流して結果を保存する
//!   syake-spike list                 動いているバックエンドの一覧
//!   syake-spike kill                 このプロジェクトのバックエンドを止める
//!   syake-spike kill-all             すべてのバックエンドを止める
//!   syake-spike backend --project D  （内部用）バックエンド
//!   syake-spike probe --project D    （内部用）接続して最初の描画まで測る

mod backend;
mod bench;
mod client;
mod editor;
mod endpoint;
mod proto;
mod sys;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use endpoint::Endpoint;
use proto::*;

fn main() {
    let t0 = Instant::now();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let flag = |f: &str| args.iter().any(|a| a == f);
    let value = |f: &str| args.iter().position(|a| a == f).and_then(|i| args.get(i + 1)).cloned();
    let r = match args.first().map(|s| s.as_str()) {
        Some("backend") => backend::run(PathBuf::from(value("--project").expect("--project"))),
        Some("probe") => probe(t0, PathBuf::from(value("--project").expect("--project")), flag("--restart")),
        Some("bench") => bench::run(value("--out").map(PathBuf::from)),
        Some("list") => list(),
        Some("kill") => kill(false),
        Some("kill-all") => kill(true),
        _ => {
            let file = args.iter().find(|a| !a.starts_with("--")).cloned();
            client::interactive(file, flag("--restart"))
        }
    };
    if let Err(e) = r {
        eprintln!("エラー: {e}");
        std::process::exit(1);
    }
}

fn rt() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap()
}

/// 接続（必要なら起動）して最初のフレームを受け取るまでを測り、1 行で出力する。
fn probe(t0: Instant, project: PathBuf, restart: bool) -> std::io::Result<()> {
    rt().block_on(async move {
        let ep = Endpoint::for_project(&project);
        let mut restart_ms = None;
        let mut conn = match client::connect_or_spawn(&ep, true).await {
            Ok(c) => c,
            Err(client::ConnectError::Mismatch { backend_proto, stream }) => {
                if !restart {
                    println!("PROBE ok=0 mismatch={backend_proto}");
                    return Ok(());
                }
                let d = client::shutdown_mismatched(&ep, stream).await?;
                restart_ms = Some(d.as_secs_f64() * 1000.0);
                client::connect_or_spawn(&ep, true).await.map_err(|e| std::io::Error::other(e.to_string()))?
            }
            Err(e) => return Err(std::io::Error::other(e.to_string())),
        };
        let t_connected = t0.elapsed();
        write_msg(&mut conn.wr, &C2S::Hello { version: APP_VERSION.into(), cols: 80, rows: 24, pid: std::process::id() })
            .await?;
        let mut backend_pid = 0;
        loop {
            match read_msg::<_, S2C>(&mut conn.rd).await?.0 {
                S2C::HelloOk { pid, .. } => backend_pid = pid,
                S2C::Frame(_) => break,
                _ => {}
            }
        }
        let t_frame = t0.elapsed();
        let _ = write_msg(&mut conn.wr, &C2S::Detach).await;
        let (rss, peak) = sys::rss();
        let ms = |d: Duration| d.as_secs_f64() * 1000.0;
        println!(
            "PROBE ok=1 spawned={} spawn_pid={} breakaway={} backend_pid={backend_pid} connect_ms={:.2} first_frame_ms={:.2} restart_ms={} rss={rss} peak_rss={peak}",
            conn.spawned.is_some() as u8,
            conn.spawned.as_ref().map(|s| s.pid).unwrap_or(0),
            conn.spawned.as_ref().and_then(|s| s.breakaway).map(|b| b.to_string()).unwrap_or_else(|| "-".into()),
            ms(t_connected),
            ms(t_frame),
            restart_ms.map(|d| format!("{d:.2}")).unwrap_or_else(|| "-".into()),
        );
        Ok(())
    })
}

fn ns() -> String {
    std::env::var("SYAKE_SPIKE_NS").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "default".into())
}

fn list() -> std::io::Result<()> {
    let infos = endpoint::list_infos(&ns());
    if infos.is_empty() {
        println!("動いているバックエンドはありません（{}）", endpoint::runtime_dir().display());
    }
    rt().block_on(async {
        for (pid, project, path) in infos {
            let ep = Endpoint::for_project(std::path::Path::new(&project));
            match client::stats(&ep).await {
                Ok(s) => println!(
                    "pid={} clients={} lines={} rss={} 起動から {:.1} 秒  {}",
                    s.pid,
                    s.clients,
                    s.lines,
                    sys::mib(s.rss),
                    s.uptime_ms as f64 / 1000.0,
                    s.project
                ),
                Err(e) => println!("pid={pid} 応答なし（{e}）{project}  情報ファイル {}", path.display()),
            }
        }
    });
    Ok(())
}

fn kill(all: bool) -> std::io::Result<()> {
    rt().block_on(async {
        let targets: Vec<PathBuf> = if all {
            endpoint::list_infos(&ns()).into_iter().map(|(_, p, _)| PathBuf::from(p)).collect()
        } else {
            vec![endpoint::project_root(&std::env::current_dir()?)]
        };
        for p in targets {
            let ep = Endpoint::for_project(&p);
            let pid = client::stats(&ep).await.ok().map(|s| s.pid);
            let ok = client::request_shutdown(&ep).await?;
            // プロセスが無くなるまで待つ
            let t = Instant::now();
            while let Some(pid) = pid {
                if !sys::pid_alive(pid) || t.elapsed() > Duration::from_secs(3) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            println!("{} {}", if ok { "止めた:" } else { "動いていない:" }, p.display());
        }
        Ok(())
    })
}
