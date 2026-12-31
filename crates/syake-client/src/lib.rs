//! 薄いクライアント（docs/concept-r4.md §4-2、§4-3-1）。
//!
//! 入力を送り、バックエンドが作った画面の差分を端末に書くだけにする。拡張言語、LSP、
//! バッファ層を載せない（**syake-buffer と syake-backend に依存しない**。`tests/deps.rs` で確かめる）。
//! 運用のコマンド（`start` / `list` / `kill` / `kill-all`）もここに置く。

mod color;
pub mod conn;
mod filer;
mod image;
mod mcp;
mod tui;

use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use syake_i18n::tr;
use syake_protocol::endpoint::{self, Endpoint};
use syake_protocol::frame::{read_msg, write_msg};
use syake_protocol::msg::{C2S, S2C};
use syake_protocol::project::{Project, display_path, simplify};
use syake_protocol::sys;
use syake_protocol::{APP_VERSION, PROTO_VERSION};

use conn::{ConnectError, connect_or_spawn, request_shutdown, stats};

/// クライアントの起動の指定。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Options {
    /// 開くファイル。最初のファイルからプロジェクトを決める。無ければカレントディレクトリから（§4-2）
    pub files: Vec<PathBuf>,
    /// `$EDITOR` として、編集が終わるまで待つ（§5-3）
    pub wait: bool,
    /// `wait` と同じだが、syake の中の端末から呼ばれたら、外側の syake の画面に出す
    pub edit: bool,
    /// 文書のプレビューを、画面いっぱいに出す
    pub preview: bool,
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
///
/// syake の中の端末（M-x vterm、M-x shell）では画面を開かない（C-x C-c などを外側の syake が受け取り、終えにくい）。
/// `opts.edit` なら、外側の syake に出して待つ。
pub fn run(opts: Options, exe: &Path) -> io::Result<()> {
    let files: Vec<String> =
        opts.files.iter().map(|f| absolute(f).map(|p| display_path(&p))).collect::<io::Result<_>>()?;
    match endpoint::inside() {
        Some((ep, token)) if opts.edit => return rt()?.block_on(edit_in_outer(&ep, token, files)),
        Some(_) => {
            return Err(io::Error::other(tr!(
                "Cannot start syake inside syake (M-x vterm or M-x shell). Open the file in the outer syake with C-x C-f, or use syake --edit FILE"
            )));
        }
        None => {}
    }
    let ep = Endpoint::new(project_for(&opts.files)?);
    rt()?.block_on(tui::interactive(&ep, exe, &files, opts.wait || opts.edit, opts.preview))
}

/// 外側の syake の画面にファイルを出し、編集が終わるまで待つ
async fn edit_in_outer(ep: &Endpoint, token: u64, paths: Vec<String>) -> io::Result<()> {
    let mut c = connect_or_spawn(ep, None).await?;
    write_msg(&mut c.wr, &C2S::Edit { token, paths }).await?;
    loop {
        match read_msg::<_, S2C>(&mut c.rd).await {
            Ok((S2C::WaitDone { aborted: false }, _)) => return Ok(()),
            // 外側が止まったときも、取りやめたことにする（git などが、書きかけの内容で進まないように）
            Ok((S2C::WaitDone { aborted: true } | S2C::Bye, _)) | Err(_) => {
                return Err(io::Error::other(tr!("Editing was aborted")));
            }
            Ok(_) => {}
        }
    }
}

/// このプロジェクトのバックエンドを起動しておく（`syake start`）。
pub fn start(exe: &Path) -> io::Result<()> {
    let ep = Endpoint::new(Project::for_cwd()?);
    rt()?.block_on(async {
        let mut c = connect_or_spawn(&ep, Some(exe)).await.map_err(|e| match e {
            ConnectError::Mismatch { .. } => {
                io::Error::other(tr!("{error}. Stop it with syake kill, then start it again", error = e))
            }
            e => e.into(),
        })?;
        let s = stats(&mut c).await?;
        let what = if c.spawned.is_some() { tr!("Started") } else { tr!("Already running") };
        println!("{what}: pid={} {}", s.pid, ep.describe());
        Ok(())
    })
}

/// バックエンドのプロトコルの版（この syake と違えばつながらないので、印を付ける）。
/// つないで聞けたときはその版、聞けなければ情報ファイルに書いてある版
fn proto_text(proto: u32) -> String {
    if proto == PROTO_VERSION {
        tr!("protocol {n}", n = proto)
    } else {
        tr!("protocol {n} (different from this syake)", n = proto)
    }
}

/// この syake の版（`syake --version`）
pub fn version_text() -> String {
    tr!("syake {version} (protocol {protocol})", version = APP_VERSION, protocol = PROTO_VERSION)
}

/// 動いているバックエンドの一覧（`syake list`）。落ちたバックエンドの情報ファイルは消す。
/// 1 行目は、呼び出した syake 自身の版（`syake --version` と同じ）。
pub fn list() -> io::Result<()> {
    println!("{}", version_text());
    let infos = endpoint::list_infos();
    if infos.is_empty() {
        println!("{}", tr!("No backends are running"));
        return Ok(());
    }
    rt()?.block_on(async {
        for info in infos {
            let ep = info.endpoint();
            let name = ep.describe();
            match connect_or_spawn(&ep, None).await {
                Ok(mut c) => match stats(&mut c).await {
                    Ok(s) => {
                        let state = tr!(
                            "{clients} clients  {lines} lines  {memory}  up {seconds} s",
                            clients = s.clients,
                            lines = s.lines,
                            memory = sys::mib(s.rss),
                            seconds = format!("{:.0}", s.uptime_ms as f64 / 1000.0)
                        );
                        println!("pid={} {}  {state}  {name}", s.pid, proto_text(s.proto))
                    }
                    Err(e) => {
                        let state = tr!("no response ({error})", error = e);
                        println!("pid={} {}  {state}  {name}", info.pid, proto_text(info.proto))
                    }
                },
                Err(ConnectError::Mismatch { backend_proto, .. }) => {
                    println!("pid={} {}  {}  {name}", info.pid, proto_text(backend_proto), tr!("different version"))
                }
                Err(ConnectError::Io(_)) if !sys::pid_alive(info.pid) => {
                    let _ = std::fs::remove_file(&info.path);
                    println!("pid={} {}  {name}", info.pid, tr!("had crashed (removed its information file)"));
                }
                Err(ConnectError::Io(e)) => {
                    let state = tr!("cannot connect ({error})", error = e);
                    println!("pid={} {}  {state}  {name}", info.pid, proto_text(info.proto))
                }
            }
        }
        Ok(())
    })
}

/// このプロジェクトのバックエンド、または全部を止める（`syake kill` / `syake kill-all`）。
/// プロセスが無くなるまで待つ。
pub fn kill(all: bool) -> io::Result<()> {
    let targets: Vec<(Endpoint, Option<u32>)> = if all {
        endpoint::list_infos().into_iter().map(|i| (i.endpoint(), Some(i.pid))).collect()
    } else {
        let ep = Endpoint::new(Project::for_cwd()?);
        let pid = endpoint::list_infos().into_iter().find(|i| i.endpoint().key == ep.key).map(|i| i.pid);
        vec![(ep, pid)]
    };
    if targets.is_empty() {
        println!("{}", tr!("No backends are running"));
    }
    rt()?.block_on(async {
        for (ep, pid) in targets {
            let ok = request_shutdown(&ep).await?;
            let t = Instant::now();
            while let Some(pid) = pid {
                if !sys::pid_alive(pid) || t.elapsed() > Duration::from_secs(3) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            let what = if ok { tr!("Stopped") } else { tr!("Not running") };
            println!("{what}: {}", ep.describe());
        }
        Ok(())
    })
}

/// 標準入出力の MCP サーバー（`syake mcp`。§5-4）。
pub fn mcp() -> io::Result<()> {
    mcp::serve()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 一覧のプロトコルの版は_違えば印を付ける() {
        assert_eq!(proto_text(PROTO_VERSION), format!("protocol {PROTO_VERSION}"));
        assert_eq!(
            proto_text(PROTO_VERSION - 1),
            format!("protocol {} (different from this syake)", PROTO_VERSION - 1)
        );
    }
}
