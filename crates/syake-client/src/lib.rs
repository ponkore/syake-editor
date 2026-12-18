//! 薄いクライアント（docs/concept-r4.md §4-2、§4-3-1）。
//!
//! 入力を送り、バックエンドが作った画面の差分を端末に書くだけにする。拡張言語、LSP、
//! バッファ層を載せない（**syake-buffer と syake-backend に依存しない**。`tests/deps.rs` で確かめる）。
//! 運用のコマンド（`start` / `list` / `kill` / `kill-all`）もここに置く。

pub mod conn;
mod filer;
mod tui;

use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use syake_protocol::endpoint::{self, Endpoint};
use syake_protocol::project::{Project, display_path, simplify};
use syake_protocol::sys;

use conn::{ConnectError, connect_or_spawn, request_shutdown, stats};

/// クライアントの起動の指定。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Options {
    /// 開くファイル。最初のファイルからプロジェクトを決める。無ければカレントディレクトリから（§4-2）
    pub files: Vec<PathBuf>,
    /// `$EDITOR` として、編集が終わるまで待つ（§5-3）
    pub wait: bool,
}

fn rt() -> io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread().enable_all().build()
}

fn absolute(p: &Path) -> io::Result<PathBuf> {
    match p.canonicalize() {
        Ok(c) => Ok(simplify(&c)),
        Err(_) if p.is_absolute() => Ok(p.to_path_buf()),
        Err(_) => Ok(std::env::current_dir()?.join(p)),
    }
}

/// 接続先のプロジェクト（§4-2。§8 の A1 の案）。
fn project_for(files: &[PathBuf]) -> io::Result<Project> {
    match files.first() {
        Some(f) => Project::for_file(f),
        None => Project::for_cwd(),
    }
}

/// クライアントを動かす（`syake [ファイル...]`）。`exe` はバックエンドとして起動する syake の実行ファイル。
/// `opts.wait` なら、開いたファイルの編集が終わる（C-x #）まで待ち、取りやめたら（M-x server-edit-abort）エラーを返す
/// （`$EDITOR` として呼んだ側に、0 でない終了コードで知らせるため）。
pub fn run(opts: Options, exe: &Path) -> io::Result<()> {
    let ep = Endpoint::new(project_for(&opts.files)?);
    let files: Vec<String> =
        opts.files.iter().map(|f| absolute(f).map(|p| display_path(&p))).collect::<io::Result<_>>()?;
    rt()?.block_on(tui::interactive(&ep, exe, &files, opts.wait))
}

/// このプロジェクトのバックエンドを起動しておく（`syake start`）。
pub fn start(exe: &Path) -> io::Result<()> {
    let ep = Endpoint::new(Project::for_cwd()?);
    rt()?.block_on(async {
        let mut c = connect_or_spawn(&ep, Some(exe)).await.map_err(|e| match e {
            ConnectError::Mismatch { .. } => {
                io::Error::other(format!("{e}。syake kill で止めてから起動し直してください"))
            }
            e => e.into(),
        })?;
        let s = stats(&mut c).await?;
        let what = if c.spawned.is_some() { "起動した" } else { "すでに動いている" };
        println!("{what}: pid={} {}", s.pid, ep.project.describe());
        Ok(())
    })
}

/// 動いているバックエンドの一覧（`syake list`）。落ちたバックエンドの情報ファイルは消す。
pub fn list() -> io::Result<()> {
    let infos = endpoint::list_infos();
    if infos.is_empty() {
        println!("動いているバックエンドはありません");
        return Ok(());
    }
    rt()?.block_on(async {
        for info in infos {
            let ep = Endpoint::new(info.project.clone());
            let name = info.project.describe();
            match connect_or_spawn(&ep, None).await {
                Ok(mut c) => match stats(&mut c).await {
                    Ok(s) => println!(
                        "pid={} クライアント {} 個  {} 行  {}  起動から {:.0} 秒  {name}",
                        s.pid,
                        s.clients,
                        s.lines,
                        sys::mib(s.rss),
                        s.uptime_ms as f64 / 1000.0
                    ),
                    Err(e) => println!("pid={} 応答なし（{e}）  {name}", info.pid),
                },
                Err(ConnectError::Mismatch { backend_proto, .. }) => {
                    println!("pid={} 版が違う（プロトコル {backend_proto}）  {name}", info.pid)
                }
                Err(ConnectError::Io(_)) if !sys::pid_alive(info.pid) => {
                    let _ = std::fs::remove_file(&info.path);
                    println!("pid={} 落ちていた（情報ファイルを消した）  {name}", info.pid);
                }
                Err(ConnectError::Io(e)) => println!("pid={} つながらない（{e}）  {name}", info.pid),
            }
        }
        Ok(())
    })
}

/// このプロジェクトのバックエンド、または全部を止める（`syake kill` / `syake kill-all`）。
/// プロセスが無くなるまで待つ。
pub fn kill(all: bool) -> io::Result<()> {
    let targets: Vec<(Project, Option<u32>)> = if all {
        endpoint::list_infos().into_iter().map(|i| (i.project, Some(i.pid))).collect()
    } else {
        let p = Project::for_cwd()?;
        let pid = endpoint::list_infos().into_iter().find(|i| i.project == p).map(|i| i.pid);
        vec![(p, pid)]
    };
    if targets.is_empty() {
        println!("動いているバックエンドはありません");
    }
    rt()?.block_on(async {
        for (project, pid) in targets {
            let ep = Endpoint::new(project);
            let ok = request_shutdown(&ep).await?;
            let t = Instant::now();
            while let Some(pid) = pid {
                if !sys::pid_alive(pid) || t.elapsed() > Duration::from_secs(3) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            let what = if ok { "止めた" } else { "動いていない" };
            println!("{what}: {}", ep.project.describe());
        }
        Ok(())
    })
}

/// 標準入出力の MCP サーバー（`syake mcp`。§5-4。Phase 3）。
pub fn mcp() -> io::Result<()> {
    Err(io::Error::other("mcp はまだ実装していません（Phase 3）"))
}
