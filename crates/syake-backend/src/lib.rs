//! プロジェクト単位で常駐するバックエンド（docs/concept-r4.md §4-1〜§4-3-1）。
//!
//! - 接続ごとに読み取りタスクと書き込みタスクを持つ。読み取りタスクは、受け取ったメッセージを
//!   編集スレッドのキュー（上限なし）に入れるだけで、待たない
//! - C-g（`Interrupt`）は、読み取りタスクの中ですぐに中断フラグを立てる。編集スレッドがコマンドを
//!   実行中でも、キューの後ろに並ばずに効く（§4-3）
//! - 編集スレッドは、溜まったメッセージをまとめて処理してから、ビューごとに差分のフレームを
//!   1 回だけ作って送る（§4-3-1）。Phase 3 で、このスレッドに Steel を載せる
//! - 標準エラー出力はログファイルにつながっている（クライアントが起動するときに渡す。§4-8）
//! - 未保存の変更は、編集スレッドが時間を見て自動保存する（§5-14）。止めるときにも書き出す
//! - 構文の全体の解析は裏のスレッドで行い、済んだら編集スレッドを起こして描き直す（§7-1）
//!
//! このクレートはクライアントから使われない（クライアントを軽く保つため）。

/// ログに 1 行書く（`format!` と同じ引数）。
macro_rules! log {
    ($($arg:tt)*) => {
        $crate::log::write(&format!($($arg)*))
    };
}

mod autosave;
mod calc;
mod clipboard;
mod comint;
mod config;
mod config_edit;
mod editor;
mod ext;
mod file;
mod filer;
mod git;
mod grammar;
mod grep;
mod http;
mod icons;
mod image;
mod log;
mod lsp;
mod merge;
mod org;
mod orgdoc;
mod plainlang;
mod refine;
mod shell;
mod syntax;
mod term;
mod theme;
mod trust;
mod vterm;
mod vtimage;
mod watch;

use std::collections::BTreeMap;
use std::io;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};
use syake_i18n::tr;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use syake_protocol::endpoint::{self, Endpoint};
use syake_protocol::frame::{read_handshake, read_msg, write_handshake, write_msg};
use syake_protocol::msg::{C2S, S2C, Stats, TermInfo};
use syake_protocol::project::Project;
use syake_protocol::{APP_VERSION, Handshake, PROTO_VERSION, RAW_SHUTDOWN, sys};

use autosave::AutoSave;
use editor::{Editor, Recheck};
use watch::DirWatcher;

/// バックエンドを動かす（`syake backend --project DIR` / `--no-project`。クライアントが起動する）。
pub fn run(project: Project) -> io::Result<()> {
    let ep = Endpoint::new(project);
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build()?;
    rt.block_on(serve(ep))
}

async fn serve(ep: Endpoint) -> io::Result<()> {
    let Some(mut listener) = endpoint::bind(&ep)? else {
        log!("ほかのバックエンドが動いているので終了する（{}）", ep.project.describe());
        return Ok(());
    };
    endpoint::write_info(&ep, std::process::id(), PROTO_VERSION)?;
    log!("起動した（版 {APP_VERSION}、プロトコル {PROTO_VERSION}）{} {}", ep.project.describe(), ep.address());
    let (core, mut shutdown_rx) =
        Core::start(ep.project.root().map(|p| p.display().to_string()).unwrap_or_default(), true)?;
    let mut next_id = 1u32;
    loop {
        tokio::select! {
            conn = listener.accept() => match conn {
                Ok(s) => {
                    tokio::spawn(handle_conn(s, next_id, core.clone()));
                    next_id += 1;
                }
                Err(e) => log!("接続を受け付けられない: {e}"),
            },
            _ = shutdown_rx.recv() => break,
        }
    }
    // クライアントへの Bye を書き終えるのを少し待つ
    tokio::time::sleep(Duration::from_millis(50)).await;
    listener.cleanup();
    endpoint::remove_info(&ep);
    log!("終了する");
    // 編集スレッドがコマンドの実行中でも終わる
    std::process::exit(0);
}

/// 接続のタスクと編集スレッドが共有するもの。
struct Shared {
    interrupt: AtomicBool,
    interrupt_seq: AtomicU64,
    interrupt_client: AtomicU32,
    clients: AtomicU32,
    lines: AtomicU64,
    started: Instant,
    project: String,
    /// ユーザーのフォルダ（自動保存、設定）を使うか（テストでは使わない。本物のフォルダに触れないように）
    user_dirs: bool,
    shutdown: UnboundedSender<()>,
    /// 拡張（Steel）を動かしている間の C-g（読み取りタスクが止める）
    ext: Arc<ext::Ctl>,
}

/// 編集スレッドへの入力。
enum Ev {
    Connect {
        id: u32,
        tx: UnboundedSender<S2C>,
        term: TermInfo,
    },
    Msg {
        id: u32,
        msg: C2S,
    },
    Disconnect {
        id: u32,
    },
    /// 監視しているディレクトリで何かが変わった（まとめた後）
    FsChanged,
    /// 開いているファイルを確かめ直す（消えていたとき）
    Recheck,
    /// 裏の構文の解析が済んだ
    Syntax,
    /// ターミナルアダプタの呼び出しが済んだ
    Term,
    /// git の裏の処理が済んだ
    Git,
    /// LSP のサーバーから届いた
    Lsp,
    /// シェルのコマンドの出力が届いたか、終わった
    Shell,
    /// 端末のペインのファイラー（§5-8）が終わった
    Filer,
    /// プロジェクト全体の検索が終わった
    Search,
    /// comint（M-x shell）のシェルの出力が届いたか、終わった
    Comint,
    /// 拡張（Steel）の Engine ができた
    Ext,
    /// MCP の道具の呼び出し（`syake mcp` から。答えは tx に送る）
    Mcp {
        tx: UnboundedSender<S2C>,
        req: u64,
        tool: String,
        args: String,
    },
    /// 中の端末で動いた `syake --edit` から（`id` は接続の番号。終わりは tx に送る）
    Edit {
        id: u32,
        tx: UnboundedSender<S2C>,
        token: u64,
        paths: Vec<String>,
    },
    /// 止める前に、未保存の変更を自動保存する
    Shutdown,
}

/// 止める。未保存の変更を編集スレッドに自動保存させてから止める。
/// 編集スレッドがコマンドを実行していて答えなければ、待たずに止める
fn request_shutdown(shared: &Arc<Shared>, etx: &mpsc::Sender<Ev>) {
    // 拡張が動き続けていれば止める（自動保存できるように）
    shared.ext.interrupt(0, 0);
    let _ = etx.send(Ev::Shutdown);
    let s = shared.clone();
    std::thread::spawn(move || {
        std::thread::sleep(SHUTDOWN_WAIT);
        log!("編集スレッドが答えないので、自動保存を待たずに終了する");
        let _ = s.shutdown.send(());
    });
}

const SHUTDOWN_WAIT: Duration = Duration::from_secs(3);

/// 編集スレッドのスタック
const EDITOR_STACK: usize = 32 * 1024 * 1024;

#[derive(Clone)]
struct Core {
    shared: Arc<Shared>,
    etx: mpsc::Sender<Ev>,
}

impl Core {
    /// 編集スレッドを起動する。終了の要求は戻り値の受け口に届く。
    fn start(project: String, user_dirs: bool) -> io::Result<(Core, UnboundedReceiver<()>)> {
        let (shutdown, shutdown_rx) = unbounded_channel();
        let shared = Arc::new(Shared {
            interrupt: AtomicBool::new(false),
            interrupt_seq: AtomicU64::new(0),
            interrupt_client: AtomicU32::new(0),
            clients: AtomicU32::new(0),
            lines: AtomicU64::new(0),
            started: Instant::now(),
            project,
            user_dirs,
            shutdown,
            ext: Default::default(),
        });
        let (etx, erx) = mpsc::channel();
        let s = shared.clone();
        let etx2 = etx.clone();
        // スタックは広めに取る（拡張の Steel は編集スレッドで動き、再帰が深くなることがある）
        std::thread::Builder::new()
            .name("editor".into())
            .stack_size(EDITOR_STACK)
            .spawn(move || editor_loop(erx, etx2, s))?;
        Ok((Core { shared, etx }, shutdown_rx))
    }
}

async fn handle_conn<S>(mut s: S, id: u32, core: Core)
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let Core { shared, etx } = core;
    // 版の確認（固定の 8 バイト）
    let Ok(peer) = read_handshake(&mut s).await else { return };
    if write_handshake(&mut s, Handshake::current()).await.is_err() {
        return;
    }
    if !peer.is_compatible() {
        // 版が違う。1 バイトの終了要求だけを受け付ける
        let mut b = [0u8; 1];
        if s.read_exact(&mut b).await.is_ok() && b[0] == RAW_SHUTDOWN {
            log!("版の違うクライアント（プロトコル {}）から終了を求められた", peer.version);
            request_shutdown(&shared, &etx);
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
    // `syake --edit`（画面を持たない）
    let mut editing = false;
    while let Ok((msg, _)) = read_msg::<_, C2S>(&mut rd).await {
        match msg {
            C2S::Hello { term, .. } if !connected => {
                connected = true;
                shared.clients.fetch_add(1, Ordering::SeqCst);
                let _ = etx.send(Ev::Connect { id, tx: tx.clone(), term });
            }
            C2S::Interrupt { seq } => {
                // 優先経路: 編集スレッドを待たずにフラグを立てる
                shared.interrupt_seq.store(seq, Ordering::SeqCst);
                shared.interrupt_client.store(id, Ordering::SeqCst);
                shared.interrupt.store(true, Ordering::SeqCst);
                // 拡張を動かしていれば、Steel を止める
                shared.ext.interrupt(id, seq);
                let _ = etx.send(Ev::Msg { id, msg: C2S::Interrupt { seq } });
            }
            C2S::Stats => {
                let _ = tx.send(S2C::Stats(Stats {
                    pid: std::process::id(),
                    proto: PROTO_VERSION,
                    version: APP_VERSION.into(),
                    project: shared.project.clone(),
                    clients: shared.clients.load(Ordering::SeqCst),
                    lines: shared.lines.load(Ordering::SeqCst),
                    uptime_ms: shared.started.elapsed().as_millis() as u64,
                    rss: sys::rss(),
                }));
            }
            C2S::Shutdown => {
                log!("終了を求められた");
                let _ = tx.send(S2C::Bye);
                tokio::time::sleep(Duration::from_millis(20)).await;
                request_shutdown(&shared, &etx);
            }
            // MCP（syake mcp）はクライアントとして名乗らずに呼ぶ
            C2S::Mcp { req, tool, args } => {
                let _ = etx.send(Ev::Mcp { tx: tx.clone(), req, tool, args });
            }
            C2S::Edit { token, paths } if !connected && !editing => {
                editing = true;
                let _ = etx.send(Ev::Edit { id, tx: tx.clone(), token, paths });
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
    }
    if connected || editing {
        let _ = etx.send(Ev::Disconnect { id });
    }
}

fn editor_loop(erx: mpsc::Receiver<Ev>, etx: mpsc::Sender<Ev>, shared: Arc<Shared>) {
    // ファイルを開くときの既定のディレクトリ（プロジェクトのルート。無ければバックエンドの作業ディレクトリ）
    let dir = if shared.project.is_empty() {
        std::env::current_dir().unwrap_or_default()
    } else {
        std::path::PathBuf::from(&shared.project)
    };
    let mut ed = Editor::new(dir.clone());
    ed.project = (!shared.project.is_empty()).then_some(dir);
    if shared.user_dirs {
        match syake_protocol::dirs::ensure_autosave_dir().and_then(AutoSave::spawn) {
            Ok(a) => ed.autosave = Some(a),
            Err(e) => log!("自動保存を始められない（未保存の変更は、バックエンドが落ちると失われる）: {e}"),
        }
    }
    let w = etx.clone();
    match DirWatcher::new(move |_| {
        let _ = w.send(Ev::FsChanged);
    }) {
        Ok(watcher) => ed.watcher = Some(watcher),
        Err(e) => log!("ファイルの監視を始められない（外部変更は、フォーカスを得たときなどにだけ確かめる）: {e}"),
    }
    // 構文のハイライト。文法のライブラリは実行ファイルと同じフォルダから読み込む
    ed.highlighter = syntax::Highlighter::new(syntax::Highlighter::default_dirs());
    ed.highlighter.set_user_dir(syake_protocol::dirs::config_dir().join("grammars"));
    let w = etx.clone();
    ed.highlighter.set_wake(Arc::new(move || {
        let _ = w.send(Ev::Syntax);
    }));
    // ターミナルアダプタ（端末の CLI は専用のスレッドで呼ぶ）と、送り先のペインの記憶
    let w = etx.clone();
    match term::TermJobs::spawn(Arc::new(move || {
        let _ = w.send(Ev::Term);
    })) {
        Ok(t) => ed.term = t,
        Err(e) => log!("ターミナルアダプタのスレッドを起動できない: {e}"),
    }
    // git（gix で読む処理は専用のスレッドで行う。§5-7）
    let w = etx.clone();
    match git::GitJobs::spawn(Arc::new(move || {
        let _ = w.send(Ev::Git);
    })) {
        Ok(g) => ed.git = g,
        Err(e) => log!("git のスレッドを起動できない（差分マーカー、履歴、blame は使えない）: {e}"),
    }
    // LSP（サーバーごとのスレッドが読む。届いたら起こしてもらう）
    let w = etx.clone();
    ed.lsp.enable(Arc::new(move || {
        let _ = w.send(Ev::Lsp);
    }));
    // シェルのコマンド（M-! など。コマンドごとのスレッドが読む）
    let w = etx.clone();
    ed.shell.set_wake(Arc::new(move || {
        let _ = w.send(Ev::Shell);
    }));
    // プロジェクト全体の検索（専用のスレッドで探す）
    let w = etx.clone();
    ed.grep.set_wake(Arc::new(move || {
        let _ = w.send(Ev::Search);
    }));
    // ファイラー（端末のペインで動かす形。§5-8。専用のスレッドが起こす）
    let w = etx.clone();
    ed.filer_jobs.set_wake(Arc::new(move || {
        let _ = w.send(Ev::Filer);
    }));
    // comint（M-x shell。シェルごとの PTY の読みのスレッドが起こす）
    let w = etx.clone();
    ed.set_comint_wake(Arc::new(move || {
        let _ = w.send(Ev::Comint);
    }));
    if shared.user_dirs {
        // OS のクリップボード（テストでは使わない）
        ed.clipboard.enable();
        ed.send_targets = editor::Targets::load(syake_protocol::dirs::send_targets_file(), shared.project.clone());
        ed.comint_history_dir = Some(syake_protocol::dirs::shell_history_dir());
        ed.minibuffer_history_dir = Some(syake_protocol::dirs::minibuffer_history_dir());
        match syake_protocol::dirs::ensure_undo_dir() {
            Ok(d) => {
                let dir = d.clone();
                std::thread::spawn(move || editor::undofile::sweep(&dir));
                ed.undo_dir = Some(d);
            }
            Err(e) => log!("undo の履歴のフォルダを作れない: {e}"),
        }
        ed.recent_file = Some(syake_protocol::dirs::recent_files_file());
        // 信頼したプロジェクトの設定（設定を読む前に）
        ed.trust = trust::TrustStore::load(syake_protocol::dirs::trust_file());
    }
    // 設定（ユーザー → プロジェクト）。監視を始めてから読む（設定のフォルダも監視する）
    if shared.user_dirs {
        // --no-init なら、利用者のものもプロジェクトのものも読まない
        let read = !syake_protocol::dirs::no_init();
        let mut paths = Vec::new();
        if read {
            paths.push(syake_protocol::dirs::config_dir().join("config.toml"));
            paths.extend(ed.project.as_ref().map(|root| root.join(".syake").join("config.toml")));
        }
        ed.set_config_paths(paths);
        // 拡張（init.scm）。Engine は裏で作る（最初の描画を待たせない。§4-5）
        let mut files = editor::ext::init_files(&syake_protocol::dirs::config_dir(), ed.project.as_deref());
        files.retain(|_| read);
        let w = etx.clone();
        ed.ext_start(
            files,
            shared.ext.clone(),
            Arc::new(move || {
                let _ = w.send(Ev::Ext);
            }),
        );
    }
    // 開いているファイルを確かめる。消えていたら、少し待ってからもう一度
    let check = |ed: &mut Editor| {
        ed.check_config();
        // コミットや checkout で HEAD が変わったかもしれない
        ed.git_refresh_all();
        if let Recheck::After(d) = ed.check_files() {
            let etx = etx.clone();
            std::thread::spawn(move || {
                std::thread::sleep(d);
                let _ = etx.send(Ev::Recheck);
            });
        }
    };
    let mut txs: BTreeMap<u32, UnboundedSender<S2C>> = BTreeMap::new();
    // 返事をした C-g の seq（クライアントごと。seq はクライアントごとに 1 から数える）
    let mut replied_interrupt: BTreeMap<u32, u64> = BTreeMap::new();
    // 次に自動保存を確かめる時刻
    let mut deadline: Option<Instant> = None;
    loop {
        let first = match deadline {
            Some(d) => match erx.recv_timeout(d.saturating_duration_since(Instant::now())) {
                Ok(ev) => Some(ev),
                Err(mpsc::RecvTimeoutError::Timeout) => None,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            },
            None => match erx.recv() {
                Ok(ev) => Some(ev),
                Err(_) => break,
            },
        };
        let mut batch: Vec<Ev> = first.into_iter().collect();
        batch.extend(erx.try_iter());
        for ev in batch {
            match ev {
                Ev::Connect { id, tx, term } => {
                    ed.add_view(id, term);
                    check(&mut ed);
                    let _ =
                        tx.send(S2C::HelloOk { version: APP_VERSION.into(), client_id: id, pid: std::process::id() });
                    txs.insert(id, tx);
                }
                Ev::Disconnect { id } => {
                    ed.remove_view(id);
                    ed.outer_edit_gone(id);
                    txs.remove(&id);
                    replied_interrupt.remove(&id);
                }
                Ev::Edit { id, tx, token, paths } => {
                    txs.insert(id, tx);
                    ed.outer_edit(id, token, &paths);
                }
                Ev::FsChanged | Ev::Recheck => check(&mut ed),
                Ev::Syntax => ed.poll_syntax(),
                Ev::Term => ed.poll_term(),
                Ev::Git => ed.poll_git(),
                Ev::Lsp => ed.poll_lsp(),
                Ev::Shell => ed.poll_shell(),
                Ev::Search => ed.poll_search(),
                // ファイラーがファイルを動かしたかもしれないので、外部変更も確かめる
                Ev::Filer => {
                    check(&mut ed);
                    ed.poll_filer();
                }
                Ev::Comint => {
                    ed.poll_comint();
                    ed.poll_vterm();
                }
                Ev::Ext => ed.poll_ext(),
                Ev::Mcp { tx, req, tool, args } => {
                    log!("MCP: {tool}");
                    ed.mcp_call(
                        &tool,
                        &args,
                        Box::new(move |r| {
                            let (ok, text) = match r {
                                Ok(t) => (true, t),
                                Err(e) => (false, e),
                            };
                            let _ = tx.send(S2C::McpResult { req, ok, text });
                        }),
                    );
                }
                Ev::Shutdown => {
                    ed.filer_jobs.stop_all();
                    ed.lsp_shutdown_all();
                    ed.shell_shutdown();
                    ed.ext_shutdown();
                    ed.comint_shutdown();
                    ed.vterm_shutdown();
                    let n = ed.autosave_all();
                    if n > 0 {
                        log!("未保存のバッファ {n} 個を自動保存した");
                    }
                    // つながっているクライアントにも終わってもらう（落ちたと思って起動し直さないように）
                    for tx in txs.values() {
                        let _ = tx.send(S2C::Bye);
                    }
                    let _ = shared.shutdown.send(());
                }
                Ev::Msg { id, msg } => match msg {
                    C2S::Focus => {
                        check(&mut ed);
                        // 端末の明暗が変わったかもしれない（OS の外観に合わせる端末）
                        ed.background_recheck(id);
                    }
                    C2S::Background { color } => ed.set_background(id, color),
                    C2S::FilerDone { paths, error } => {
                        // ファイラーでファイルを動かしたかもしれないので、外部変更も確かめる
                        check(&mut ed);
                        ed.filer_done(id, paths, error);
                    }
                    C2S::Open { path, wait, preview } => {
                        let path = std::path::Path::new(&path);
                        ed.open_file(id, path, wait);
                        if preview {
                            ed.want_preview(id, path);
                        }
                    }
                    C2S::Resize { cols, rows } => ed.resize(id, cols, rows),
                    C2S::Key { seq, ev, shift } => ed.key_shift(id, seq, &ev, shift),
                    C2S::Paste { seq, text } => ed.paste(id, seq, &text),
                    C2S::Mouse { seq, ev } => ed.mouse(id, seq, &ev),
                    C2S::Command { seq, name, arg } => {
                        ed.ack(id, seq);
                        match name.as_str() {
                            "debug-busy" => run_busy(&mut ed, &shared, &txs, arg, &mut replied_interrupt),
                            _ => ed.echo(id, tr!("No command named {name}", name)),
                        }
                    }
                    C2S::Interrupt { seq } => {
                        // 実行中のコマンドが無いときの C-g
                        let replied = replied_interrupt.entry(id).or_default();
                        if seq > *replied {
                            *replied = seq;
                            shared.interrupt.store(false, Ordering::SeqCst);
                            ed.keyboard_quit(id);
                            ed.show_wanted_preview(id);
                            if let Some(tx) = txs.get(&id) {
                                let _ = tx.send(S2C::Interrupted { seq, busy: false, busy_ms: 0 });
                            }
                        }
                    }
                    _ => {}
                },
            }
            // 拡張を C-g で止めたら、そのクライアントに答える（後から届く同じ C-g は、答えたものとして捨てる）
            for (who, seq, ms) in ed.take_ext_interrupted() {
                let r = replied_interrupt.entry(who).or_default();
                *r = (*r).max(seq);
                shared.interrupt.store(false, Ordering::SeqCst);
                if let Some(tx) = txs.get(&who) {
                    let _ = tx.send(S2C::Interrupted { seq, busy: true, busy_ms: ms });
                }
            }
        }
        // MCP の保存の承認を、ミニバッファが空いたクライアントで尋ねる
        ed.mcp_tick();
        // comint の端末の大きさを、ウィンドウの大きさに合わせる
        ed.comint_tick();
        // ファイラーの起動をクライアントに頼む
        for (id, r) in std::mem::take(&mut ed.filer_requests) {
            if let Some(tx) = txs.get(&id) {
                let _ = tx.send(S2C::RunFiler { program: r.program, start: r.start.display().to_string(), env: r.env });
            }
        }
        // kill した内容を、クライアントの端末のクリップボードに書いてもらう（OSC 52）
        for (id, text) in std::mem::take(&mut ed.osc52) {
            if let Some(tx) = txs.get(&id) {
                let _ = tx.send(S2C::SetClipboard { text });
            }
        }
        // --wait の編集が終わったクライアントに知らせる（クライアントは終了する）
        for (id, aborted) in std::mem::take(&mut ed.finished) {
            if let Some(tx) = txs.get(&id) {
                let _ = tx.send(S2C::WaitDone { aborted });
            }
        }
        let now = Instant::now();
        // 自動保存、git、補完を自動で頼む時刻のうち、いちばん早いもの
        deadline = [
            ed.autosave_tick(now),
            ed.git_tick(now),
            ed.completion_tick(now),
            ed.hover_tick(now),
            ed.mouse_tick(now),
            ed.which_key_tick(now),
            ed.clock_tick(now),
            ed.ext_tick(now),
            ed.preview_tick(now),
            // 埋め込みの端末（大きさを合わせ、待たせた出力を写す）
            ed.vterm_tick(now),
        ]
        .into_iter()
        .flatten()
        .min();
        shared.lines.store(ed.total_lines() as u64, Ordering::SeqCst);
        send_frames(&mut ed, &txs);
        // 変わったバッファを LSP のサーバーに送る（描画を送ってから。キー入力から描画までを短くするため）
        ed.lsp_tick();
        // 設定の言語のサーバーを先に起動しておく（最初の描画を送った後に 1 度だけ）
        if shared.user_dirs {
            ed.lsp_prestart();
        }
        // 描画を送ってから差分の再解析をし、色が変われば描き直す（キー入力から描画までを短くするため。§7-1）
        if ed.reparse_syntax() {
            send_frames(&mut ed, &txs);
        }
    }
}

/// 変わったビューの描画をクライアントに送る
fn send_frames(ed: &mut Editor, txs: &BTreeMap<u32, UnboundedSender<S2C>>) {
    let ids: Vec<u32> = ed.views.keys().copied().collect();
    for id in ids {
        // テーマが "auto" なら、端末の背景の明暗を尋ね、答えが来てから描く
        if ed.background_ask(id)
            && let Some(tx) = txs.get(&id)
        {
            let _ = tx.send(S2C::AskBackground);
        }
        if ed.background_pending(id) {
            continue;
        }
        // 色が変わっていれば、描画の前に送る
        let (p, m, f) = (ed.palette_update(id), ed.mouse_update(id), ed.frame(id));
        // 描画が使う画像は、描画の前に送る
        let imgs = ed.take_image_msgs(id);
        let Some(tx) = txs.get(&id) else { continue };
        for im in imgs {
            let _ = tx.send(match im {
                editor::ImageMsg::Data { id, png, cols, rows, direct } => {
                    S2C::ImageData { id, png: std::sync::Arc::unwrap_or_clone(png), cols, rows, direct }
                }
                editor::ImageMsg::Delete(id) => S2C::ImageDelete { id },
            });
        }
        if let Some(p) = p {
            let _ = tx.send(S2C::Palette(p));
        }
        if let Some(enabled) = m {
            let _ = tx.send(S2C::Mouse { enabled });
        }
        if let Some(f) = f {
            let _ = tx.send(S2C::Frame(f));
        }
    }
}

/// 試験用のコマンド: 中断フラグを見ながら `ms` ミリ秒 CPU を使い続ける（Steel のコマンドやホスト関数の代わり）。
fn run_busy(
    ed: &mut Editor,
    shared: &Shared,
    txs: &BTreeMap<u32, UnboundedSender<S2C>>,
    ms: u64,
    replied: &mut BTreeMap<u32, u64>,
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
        let r = replied.entry(who).or_default();
        *r = (*r).max(seq);
        ed.echo_all(tr!("The command was interrupted with C-g (after {ms} ms)", ms = el));
        if let Some(tx) = txs.get(&who) {
            let _ = tx.send(S2C::Interrupted { seq, busy: true, busy_ms: el });
        }
    } else {
        ed.echo_all(tr!("The command finished ({ms} ms)", ms = el));
    }
}

/// エディタを作らないテストで、メッセージを日本語にする（エディタは、作るときに自分で決める）
#[cfg(test)]
pub(crate) fn test_ja() {
    // 裏のスレッドが作る文も日本語にする
    static ALL: std::sync::Once = std::sync::Once::new();
    let ja = || syake_i18n::Catalog::load(syake_i18n::Lang::Ja, None).0;
    ALL.call_once(|| syake_i18n::set(ja()));
    syake_i18n::set_in_thread(ja());
}

#[cfg(test)]
mod tests {
    use super::*;
    use syake_protocol::msg::{Key, KeyEv};
    use tokio::io::{AsyncWriteExt, DuplexStream};

    async fn connect(core: &Core, id: u32) -> DuplexStream {
        let (mut c, s) = tokio::io::duplex(1 << 20);
        tokio::spawn(handle_conn(s, id, core.clone()));
        write_handshake(&mut c, Handshake::current()).await.unwrap();
        assert!(read_handshake(&mut c).await.unwrap().is_compatible());
        let term = TermInfo { cols: 40, rows: 10, ..Default::default() };
        write_msg(&mut c, &C2S::Hello { version: "test".into(), pid: 0, term }).await.unwrap();
        c
    }

    /// 次のメッセージ（マウスを使うかの知らせは、最初の描画の前に来るので読み飛ばす）
    async fn recv(c: &mut DuplexStream) -> S2C {
        loop {
            let m = tokio::time::timeout(Duration::from_secs(5), read_msg::<_, S2C>(c))
                .await
                .expect("応答が無い")
                .unwrap()
                .0;
            if !matches!(m, S2C::Mouse { .. }) {
                return m;
            }
        }
    }

    #[tokio::test]
    async fn 最初の描画とキー入力の_ack() {
        let (core, _rx) = Core::start(String::new(), false).unwrap();
        let mut c = connect(&core, 1).await;
        assert!(matches!(recv(&mut c).await, S2C::HelloOk { client_id: 1, .. }));
        let S2C::Frame(f) = recv(&mut c).await else { panic!("フレームではない") };
        assert!(f.full);
        write_msg(&mut c, &C2S::Key { seq: 1, ev: KeyEv::ch('a'), shift: false }).await.unwrap();
        let S2C::Frame(f) = recv(&mut c).await else { panic!("フレームではない") };
        assert_eq!(f.ack, 1);
        assert!(!f.full);
    }

    #[tokio::test]
    async fn c_g_は実行中のコマンドを止める() {
        let (core, _rx) = Core::start(String::new(), false).unwrap();
        let mut c = connect(&core, 1).await;
        recv(&mut c).await; // HelloOk
        recv(&mut c).await; // 最初のフレーム
        write_msg(&mut c, &C2S::Command { seq: 1, name: "debug-busy".into(), arg: 5000 }).await.unwrap();
        // コマンドの後ろにキー入力を溜める。C-g はその後ろに並ばずに効く
        for seq in 2..200 {
            write_msg(&mut c, &C2S::Key { seq, ev: KeyEv::plain(Key::Right), shift: false }).await.unwrap();
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        let t = Instant::now();
        write_msg(&mut c, &C2S::Interrupt { seq: 200 }).await.unwrap();
        loop {
            if let S2C::Interrupted { seq, busy, .. } = recv(&mut c).await {
                assert_eq!((seq, busy), (200, true));
                break;
            }
        }
        assert!(t.elapsed() < Duration::from_secs(1), "C-g が効くまで {:?}", t.elapsed());
        // 溜まっていたキー入力は、なくならずに処理される
        loop {
            if let S2C::Frame(f) = recv(&mut c).await
                && f.ack == 199
            {
                break;
            }
        }
    }

    #[tokio::test]
    async fn 前のクライアントの後でも_c_x_の後の_c_g_で止める() {
        let (core, _rx) = Core::start(String::new(), false).unwrap();
        // 前のクライアントが、たくさんキーを打ってから C-g を押して終わる
        let mut a = connect(&core, 1).await;
        write_msg(&mut a, &C2S::Interrupt { seq: 500 }).await.unwrap();
        loop {
            if let S2C::Interrupted { seq, .. } = recv(&mut a).await {
                assert_eq!(seq, 500);
                break;
            }
        }
        drop(a);
        // 次のクライアントの seq は 1 から。C-x の後の C-g は Quit になる
        let mut b = connect(&core, 2).await;
        write_msg(&mut b, &C2S::Key { seq: 1, ev: KeyEv::ctrl('x'), shift: false }).await.unwrap();
        write_msg(&mut b, &C2S::Interrupt { seq: 2 }).await.unwrap();
        loop {
            match recv(&mut b).await {
                S2C::Interrupted { seq, busy, .. } => {
                    assert_eq!((seq, busy), (2, false));
                    break;
                }
                _ => continue,
            }
        }
        loop {
            if let S2C::Frame(f) = recv(&mut b).await
                && f.rows.iter().any(|(_, r)| r.iter().any(|s| s.text.starts_with("Quit")))
            {
                break;
            }
        }
    }

    #[tokio::test]
    async fn wait_で開いたファイルを_c_x_シャープで終えると知らせる() {
        let dir = std::env::temp_dir().join(format!("syake-backend-wait-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("msg.txt");
        std::fs::write(&path, "x\n").unwrap();
        let (core, _rx) = Core::start(String::new(), false).unwrap();
        let mut c = connect(&core, 1).await;
        let open = C2S::Open { path: path.display().to_string(), wait: true, preview: false };
        write_msg(&mut c, &open).await.unwrap();
        for (seq, ev) in [(1, KeyEv::ctrl('x')), (2, KeyEv::ch('#'))] {
            write_msg(&mut c, &C2S::Key { seq, ev, shift: false }).await.unwrap();
        }
        loop {
            if let S2C::WaitDone { aborted } = recv(&mut c).await {
                assert!(!aborted);
                break;
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn c_x_d_でファイラーを頼み_選んだファイルを開く() {
        let dir = std::env::temp_dir().join(format!("syake-backend-filer-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("chosen.txt");
        std::fs::write(&path, "えらんだ\n").unwrap();
        let (core, _rx) = Core::start(String::new(), false).unwrap();
        let mut c = connect(&core, 1).await;
        for (seq, ev) in [(1, KeyEv::ctrl('x')), (2, KeyEv::ch('d'))] {
            write_msg(&mut c, &C2S::Key { seq, ev, shift: false }).await.unwrap();
        }
        let start = loop {
            if let S2C::RunFiler { program, start, .. } = recv(&mut c).await {
                assert!(!program.is_empty());
                break start;
            }
        };
        assert!(std::path::Path::new(&start).is_absolute(), "{start}");
        let done = C2S::FilerDone { paths: vec![path.display().to_string()], error: None };
        write_msg(&mut c, &done).await.unwrap();
        // クライアントは続けて大きさを送る（すべて描き直してもらう）
        write_msg(&mut c, &C2S::Resize { cols: 40, rows: 10 }).await.unwrap();
        loop {
            if let S2C::Frame(f) = recv(&mut c).await
                && f.full
                && f.rows.iter().any(|(_, r)| r.iter().any(|s| s.text.contains("えらんだ")))
            {
                break;
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn 版が違えば終了要求だけを受け付ける() {
        let (core, mut shutdown_rx) = Core::start(String::new(), false).unwrap();
        let (mut c, s) = tokio::io::duplex(1024);
        tokio::spawn(handle_conn(s, 1, core));
        write_handshake(&mut c, Handshake { version: PROTO_VERSION + 1 }).await.unwrap();
        assert_eq!(read_handshake(&mut c).await.unwrap(), Handshake::current());
        c.write_all(&[RAW_SHUTDOWN]).await.unwrap();
        tokio::time::timeout(Duration::from_secs(5), shutdown_rx.recv()).await.unwrap().unwrap();
    }
}
