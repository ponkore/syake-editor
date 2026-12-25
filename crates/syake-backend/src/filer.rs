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
//!
//! 動かしている間に syake の側で C-g を押すと（[`FilerJobs::cancel`]）、ファイラーのペインを閉じる
//! （拡張が閉じるコマンドを渡していればそれを、無ければペインの ID の分かるものは端末のアダプタで閉じる）。
//!
//! yazi の中の C-g で閉じられるように、利用者の yazi の設定に C-g を足した設定のフォルダを作り
//! （[`yazi_overlay`]）、`YAZI_CONFIG_HOME` で渡す。

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use syake_i18n::tr;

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
    /// C-g で閉じるときに動かすコマンド（拡張が渡したもの。無ければ、ペインの ID が分かればアダプタで閉じる）
    pub cancel: Option<Vec<String>>,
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
    /// 動かしているもの（ビュー → C-g で閉じてほしいか）
    cancels: HashMap<u32, Arc<AtomicBool>>,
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
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancels.insert(view, cancel.clone());
        let push = move |result| {
            done.lock().expect("毒されない").push(Done { view, result });
            if let Some(w) = &wake {
                w();
            }
        };
        let chooser = req.chooser.clone();
        if let Err(e) = std::thread::Builder::new().name("filer".into()).spawn(move || {
            let result = run(&req, &stopped, &cancel);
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
                .push(Done { view, result: Err(tr!("Cannot start a thread: {error}", error = e)) });
        }
    }

    /// 終わったものを受け取る（編集スレッドが呼ぶ）
    pub fn take(&mut self) -> Vec<Done> {
        let done = std::mem::take(&mut *self.done.lock().expect("毒されない"));
        for d in &done {
            self.cancels.remove(&d.view);
        }
        done
    }

    /// そのビューのファイラーを閉じてもらう（C-g）。動かしていなければ false
    pub fn cancel(&mut self, view: u32) -> bool {
        #[cfg(test)]
        if self.recorded.is_some() {
            return false;
        }
        match self.cancels.get(&view) {
            Some(c) => {
                c.store(true, Ordering::SeqCst);
                true
            }
            None => false,
        }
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

/// コマンドを動かし、[`Wait`] に従って待つ。`cancel` が立ったら（C-g）、ファイラーを閉じて戻る
fn run(req: &FilerReq, stopped: &AtomicBool, cancel: &AtomicBool) -> Result<(), String> {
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
    let mut child =
        cmd.spawn().map_err(|e| tr!("Cannot start {program} (not in PATH?): {error}", program, error = e))?;
    // 出力は別のスレッドで読み続ける（終わる前に、ペインの ID を読めるように。Rex の `run --wait --json` は、
    // 作ったブロックを先に出してから待つ）
    let reader = |r: Option<Box<dyn Read + Send>>| {
        let buf = Arc::new(Mutex::new(Vec::new()));
        let b = buf.clone();
        let h = r.map(|mut r| {
            std::thread::spawn(move || {
                let mut chunk = [0u8; 4096];
                while let Ok(n) = r.read(&mut chunk) {
                    if n == 0 {
                        break;
                    }
                    b.lock().expect("毒されない").extend_from_slice(&chunk[..n]);
                }
            })
        });
        (buf, h)
    };
    let (stdout, h_out) = reader(child.stdout.take().map(|s| Box::new(s) as Box<dyn Read + Send>));
    let (stderr, h_err) = reader(child.stderr.take().map(|s| Box::new(s) as Box<dyn Read + Send>));
    let text = |b: &Arc<Mutex<Vec<u8>>>| String::from_utf8_lossy(&b.lock().expect("毒されない")).into_owned();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) => {}
            Err(e) => return Err(tr!("Cannot wait for {program}: {error}", program, error = e)),
        }
        if cancel.load(Ordering::SeqCst) {
            close_filer(req, pane_id(&text(&stdout)).as_deref());
            let _ = child.kill();
            let _ = child.wait();
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(30));
    };
    for h in [h_out, h_err].into_iter().flatten() {
        let _ = h.join();
    }
    let (out, err) = (text(&stdout), text(&stderr));
    if !status.success() {
        let msg = if err.trim().is_empty() { &out } else { &err };
        return Err(tr!("{program} failed ({status}): {message}", program, status, message = msg.trim()));
    }
    if req.wait == Wait::Pane {
        let kind = req.kind.ok_or_else(|| tr!("Waiting for a pane needs the kind of the terminal (not inside one)"))?;
        let Some(pane) = pane_id(&out) else {
            return Err(tr!("{program} did not print a pane ID", program));
        };
        if wait_pane(kind, &req.env, &pane, stopped, cancel) {
            close_filer(req, Some(&pane));
        }
    }
    Ok(())
}

/// C-g で、ファイラーを閉じる。拡張が閉じるコマンドを渡していればそれを動かし、無ければペインの ID の
/// 分かるものを端末のアダプタで閉じる（tmux のポップアップのように ID の無いものは、コマンドを止めるだけ）
fn close_filer(req: &FilerReq, pane: Option<&str>) {
    if let Some((program, args)) = req.cancel.as_ref().and_then(|c| c.split_first()) {
        let mut cmd = Command::new(program);
        cmd.args(args).current_dir(&req.cwd).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        for k in TERM_ENV_VARS {
            cmd.env_remove(k);
        }
        cmd.envs(&req.env);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        if let Err(e) = cmd.status() {
            log!("ファイラーを閉じるコマンド {program} を動かせない: {e}");
        }
        return;
    }
    let (Some(kind), Some(pane)) = (req.kind, pane) else { return };
    if let Err(e) = kind.make(&req.env).kill(pane) {
        log!("ファイラーのペイン {pane} を閉じられない: {e}");
    }
}

/// [`Wait::Pane`] のコマンドの標準出力から、ペインの ID を取り出す。ふつうは出力そのもの（WezTerm）。
/// JSON のオブジェクトなら `block_ids` の最初のもの（Rex の `rex api call session.new_layer` など）
fn pane_id(stdout: &str) -> Option<String> {
    let s = stdout.trim();
    if s.starts_with('{') {
        // 最初の JSON の値（Rex の `run --wait --json` は、作ったブロックの後ろに続けて出すことがある）
        let v: serde_json::Value = serde_json::Deserializer::from_str(s).into_iter().next()?.ok()?;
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

/// ペインが消えるまで待つ（端末に聞けなくなったら、終わったものとみなす）。C-g で閉じてほしいなら true
fn wait_pane(kind: Kind, env: &Env, pane: &str, stopped: &AtomicBool, cancel: &AtomicBool) -> bool {
    let adapter = kind.make(env);
    let start = Instant::now();
    let mut last = Instant::now();
    while start.elapsed() < POLL_LIMIT {
        // C-g はすぐに効かせ、ペインの一覧は POLL ごとに確かめる
        std::thread::sleep(Duration::from_millis(30));
        if stopped.load(Ordering::SeqCst) {
            return false;
        }
        if cancel.load(Ordering::SeqCst) {
            return true;
        }
        if last.elapsed() < POLL {
            continue;
        }
        last = Instant::now();
        match adapter.list_panes() {
            Ok(panes) if panes.iter().any(|p| p.id == pane) => continue,
            Ok(_) => return false,
            Err(e) => {
                log!("ファイラーのペイン {pane} を確かめられない（終わったものとみなす）: {e}");
                return false;
            }
        }
    }
    log!("ファイラーのペイン {pane} が {POLL_LIMIT:?} 経っても閉じない（待つのをやめる）");
    false
}

/// yazi か（プログラムの名前で見る。`yazi`、`yazi.exe`、`/opt/homebrew/bin/yazi` など）
pub fn is_yazi(program: &str) -> bool {
    Path::new(program).file_stem().and_then(|s| s.to_str()).is_some_and(|s| s.eq_ignore_ascii_case("yazi"))
}

/// 利用者の yazi の設定のフォルダ（`YAZI_CONFIG_HOME`、無ければ Windows は `%APPDATA%\yazi\config`、
/// ほかは `$XDG_CONFIG_HOME/yazi` か `~/.config/yazi`）
pub fn yazi_user_config() -> Option<PathBuf> {
    if let Some(d) = std::env::var_os("YAZI_CONFIG_HOME").filter(|d| !d.is_empty()) {
        return Some(d.into());
    }
    if cfg!(windows) {
        return std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("yazi").join("config"));
    }
    let xdg = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|p| p.is_absolute());
    xdg.or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config"))).map(|d| d.join("yazi"))
}

/// yazi の中の C-g で閉じるための、設定のフォルダを作る（`dest` を作り直す）。利用者の設定（`user`）の
/// keymap.toml のほかは、そのまま見えるようにし（Unix はシンボリックリンク、Windows は写し）、keymap.toml
/// には C-g を足す（[`keymap_with_ctrl_g`]）。yazi には `YAZI_CONFIG_HOME` で渡す
pub fn yazi_overlay(user: Option<&Path>, dest: &Path) -> std::io::Result<()> {
    // remove_dir_all はシンボリックリンクの先を消さない
    if dest.symlink_metadata().is_ok() {
        std::fs::remove_dir_all(dest)?;
    }
    std::fs::create_dir_all(dest)?;
    let user = user.filter(|u| u.is_dir() && *u != dest);
    if let Some(u) = user {
        for entry in std::fs::read_dir(u)? {
            let entry = entry?;
            let name = entry.file_name();
            if name == "keymap.toml" {
                continue;
            }
            link_or_copy(&entry.path(), &dest.join(&name))?;
        }
    }
    let keymap = user.and_then(|u| std::fs::read_to_string(u.join("keymap.toml")).ok()).unwrap_or_default();
    std::fs::write(dest.join("keymap.toml"), keymap_with_ctrl_g(&keymap))
}

#[cfg(unix)]
fn link_or_copy(src: &Path, dest: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(src, dest)
}

/// Windows のシンボリックリンクは開発者モードか管理者が要るので、写す（yazi の設定は小さい）
#[cfg(not(unix))]
fn link_or_copy(src: &Path, dest: &Path) -> std::io::Result<()> {
    if src.is_dir() {
        std::fs::create_dir_all(dest)?;
        for entry in std::fs::read_dir(src)? {
            let entry = entry?;
            link_or_copy(&entry.path(), &dest.join(entry.file_name()))?;
        }
        Ok(())
    } else {
        std::fs::copy(src, dest).map(|_| ())
    }
}

/// yazi の keymap.toml に、C-g で閉じる割り当てを足す（各層の `prepend_keymap` の後ろに。その層で利用者が
/// もう C-g を割り当てていれば足さない）。読めない keymap.toml なら、C-g だけのものにする
pub fn keymap_with_ctrl_g(src: &str) -> String {
    use toml_edit::{Array, DocumentMut, InlineTable, Item, Table, Value};
    let mut doc: DocumentMut = src.parse().unwrap_or_else(|e| {
        log!("yazi の keymap.toml を読めない（C-g だけを割り当てる）: {e}");
        DocumentMut::new()
    });
    // yazi 25.4 から、manager の層の名前は mgr（古い名前で書いていれば、そちらに足す）
    let mgr = if doc.contains_key("manager") && !doc.contains_key("mgr") { "manager" } else { "mgr" };
    let layers = [(mgr, "quit"), ("tasks", "close"), ("spot", "close"), ("pick", "close"), ("input", "close")]
        .into_iter()
        .chain([("confirm", "close"), ("cmp", "close"), ("help", "close")]);
    for (layer, run) in layers {
        let Some(t) = doc.entry(layer).or_insert(Item::Table(Table::new())).as_table_like_mut() else { continue };
        let bound = |item: &Item| {
            let on = |v: Option<&Value>| match v {
                Some(Value::String(s)) => s.value() == "<C-g>",
                Some(Value::Array(a)) => a.len() == 1 && a.get(0).and_then(Value::as_str) == Some("<C-g>"),
                _ => false,
            };
            match item {
                Item::Value(Value::Array(a)) => a.iter().any(|v| on(v.as_inline_table().and_then(|t| t.get("on")))),
                Item::ArrayOfTables(a) => a.iter().any(|t| on(t.get("on").and_then(Item::as_value))),
                _ => false,
            }
        };
        if ["prepend_keymap", "keymap", "append_keymap"].iter().any(|k| t.get(k).is_some_and(bound)) {
            continue;
        }
        let mut b = InlineTable::new();
        b.insert("on", "<C-g>".into());
        b.insert("run", run.into());
        b.insert("desc", tr!("Close with C-g (added by syake)").into());
        match t.entry("prepend_keymap").or_insert(Item::Value(Value::Array(Array::new()))) {
            Item::Value(Value::Array(a)) => a.push(b),
            Item::ArrayOfTables(a) => a.push(b.into_table()),
            other => *other = Item::Value(Value::Array(Array::from_iter([Value::InlineTable(b)]))),
        }
    }
    doc.to_string()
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
    Err(std::io::Error::other(tr!("No unused name was found")))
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
            cancel: None,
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
        crate::test_ja();
        let chooser = chooser_file().unwrap();
        let mut jobs = FilerJobs::default();
        jobs.start(1, req(&["syake-no-such-filer-command"], chooser.clone()));
        let e = wait_done(&mut jobs).result.unwrap_err();
        assert!(e.contains("起動できない"), "{e}");
        assert!(!chooser.exists(), "一時ファイルを消していない");
    }

    #[test]
    fn 失敗した終了コードを知らせる() {
        crate::test_ja();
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

    #[test]
    fn yazi_の_keymap_に_c_g_を足す() {
        // 何も無ければ、各層に C-g だけ
        let k = keymap_with_ctrl_g("");
        let doc: toml_edit::DocumentMut = k.parse().unwrap();
        assert_eq!(doc["mgr"]["prepend_keymap"][0]["run"].as_str(), Some("quit"));
        assert_eq!(doc["input"]["prepend_keymap"][0]["run"].as_str(), Some("close"));
        // 利用者の割り当ては残し、後ろに足す（[[mgr.prepend_keymap]] の形でも）
        let src = "[[mgr.prepend_keymap]]\non = \"<C-x>\"\nrun = \"shell\"\n\n[input]\nprepend_keymap = [{ on = \"<C-g>\", run = \"escape\" }]\n";
        let doc: toml_edit::DocumentMut = keymap_with_ctrl_g(src).parse().unwrap();
        let mgr = doc["mgr"]["prepend_keymap"].as_array_of_tables().unwrap();
        assert_eq!(mgr.len(), 2);
        assert_eq!(mgr.get(0).unwrap()["on"].as_str(), Some("<C-x>"));
        assert_eq!(mgr.get(1).unwrap()["on"].as_str(), Some("<C-g>"));
        // その層で、もう C-g を割り当てていれば足さない
        let input = doc["input"]["prepend_keymap"].as_array().unwrap();
        assert_eq!(input.len(), 1);
        // 古い名前（manager）で書いていれば、そちらに足す
        let doc: toml_edit::DocumentMut = keymap_with_ctrl_g("[manager]\nkeymap = []\n").parse().unwrap();
        assert!(doc.get("mgr").is_none());
        assert_eq!(doc["manager"]["prepend_keymap"][0]["on"].as_str(), Some("<C-g>"));
        // 読めないものなら、C-g だけ
        assert!(keymap_with_ctrl_g("[壊れた").contains("<C-g>"));
    }

    #[test]
    fn yazi_の設定のフォルダを作り直す() {
        let base = std::env::temp_dir().join(format!("syake-yazi-overlay-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (user, dest) = (base.join("user"), base.join("dest"));
        std::fs::create_dir_all(user.join("plugins/a.yazi")).unwrap();
        std::fs::write(user.join("plugins/a.yazi/main.lua"), "-- a").unwrap();
        std::fs::write(user.join("yazi.toml"), "[mgr]\nshow_hidden = true\n").unwrap();
        std::fs::write(user.join("keymap.toml"), "[[mgr.prepend_keymap]]\non = \"x\"\nrun = \"quit\"\n").unwrap();
        yazi_overlay(Some(&user), &dest).unwrap();
        assert_eq!(std::fs::read_to_string(dest.join("yazi.toml")).unwrap(), "[mgr]\nshow_hidden = true\n");
        assert_eq!(std::fs::read_to_string(dest.join("plugins/a.yazi/main.lua")).unwrap(), "-- a");
        let k = std::fs::read_to_string(dest.join("keymap.toml")).unwrap();
        assert!(k.contains("on = \"x\"") && k.contains("<C-g>"), "{k}");
        // 作り直しても、利用者の設定は消さない
        std::fs::write(dest.join("stale"), "").unwrap();
        yazi_overlay(Some(&user), &dest).unwrap();
        assert!(!dest.join("stale").exists());
        assert!(user.join("plugins/a.yazi/main.lua").exists() && user.join("yazi.toml").exists());
        // 利用者の設定が無くても作る
        yazi_overlay(None, &dest).unwrap();
        assert!(std::fs::read_to_string(dest.join("keymap.toml")).unwrap().contains("<C-g>"));
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn yazi_かを名前で見る() {
        assert!(is_yazi("yazi") && is_yazi("/opt/homebrew/bin/yazi") && is_yazi("yazi.exe") && is_yazi("Yazi.EXE"));
        assert!(!is_yazi("ranger") && !is_yazi("yazi-wrapper"));
    }

    #[test]
    fn 出力の頭の_json_からペインの_id_を取る() {
        // Rex の run --wait --json は、作ったブロックを出した後に続けて出すことがある
        let s = "{\n  \"block_ids\": [\"block:9\"]\n}\n{\"exit\":0}\n";
        assert_eq!(pane_id(s).as_deref(), Some("block:9"));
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
