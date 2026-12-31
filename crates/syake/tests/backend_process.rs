//! 実際のプロセスで、バックエンドの起動、接続、終了を確かめる（docs/concept-r4.md §4-2）。
//!
//! 各テストは専用の一時フォルダを、実行時のフォルダ（`SYAKE_RUNTIME_DIR`）と状態のフォルダ
//! （`SYAKE_STATE_DIR`）にする。ふだん使っているバックエンドとは混ざらない。

use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

const EXE: &str = env!("CARGO_BIN_EXE_syake");

struct Env {
    base: PathBuf,
    project: PathBuf,
}

impl Env {
    fn new() -> Env {
        static N: AtomicU32 = AtomicU32::new(0);
        // Unix ドメインソケットのパスの長さには上限（macOS は 104 バイト）があるので、名前は短くする
        let base = std::env::temp_dir().join(format!("sy{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        let _ = std::fs::remove_dir_all(&base);
        let project = base.join("proj");
        std::fs::create_dir_all(project.join(".git")).unwrap();
        let base = syake_protocol::project::canonical(&base);
        let project = syake_protocol::project::canonical(&project);
        Env { base, project }
    }

    fn cmd(&self, args: &[&str]) -> Command {
        let mut c = Command::new(EXE);
        c.args(args)
            .current_dir(&self.project)
            .env("SYAKE_RUNTIME_DIR", self.base.join("run"))
            .env("SYAKE_STATE_DIR", self.base.join("state"))
            .env("SYAKE_CONFIG_DIR", self.base.join("config"))
            .env("SYAKE_LANG", "ja")
            .env_remove("SYAKE_INSIDE")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        c
    }

    /// 実行して、出力の終わりまで読む。バックエンドが出力のパイプを引き継いでいると、
    /// 出力の終わりが来ずに時間切れになる（§4-2）。
    fn run(&self, args: &[&str]) -> Output {
        let child = self.cmd(args).spawn().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || tx.send(child.wait_with_output()));
        rx.recv_timeout(Duration::from_secs(15))
            .unwrap_or_else(|_| panic!("syake {args:?} の出力が終わらない"))
            .unwrap()
    }

    fn stdout(&self, args: &[&str]) -> String {
        let out = self.run(args);
        let s = String::from_utf8_lossy(&out.stdout).into_owned();
        assert!(out.status.success(), "syake {args:?} が失敗した: {s}{}", String::from_utf8_lossy(&out.stderr));
        s
    }

    fn infos(&self) -> Vec<PathBuf> {
        let Ok(rd) = std::fs::read_dir(self.base.join("run")) else { return Vec::new() };
        rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "info")).collect()
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = self.cmd(&["kill-all"]).output();
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

fn pid_of(start_out: &str) -> u32 {
    let s = start_out.split("pid=").nth(1).unwrap_or_else(|| panic!("pid が無い: {start_out}"));
    s.split_whitespace().next().unwrap().parse().unwrap()
}

fn kill_hard(pid: u32) {
    let st = if cfg!(windows) {
        Command::new("taskkill").args(["/F", "/PID", &pid.to_string()]).stdout(Stdio::null()).status()
    } else {
        Command::new("kill").args(["-9", &pid.to_string()]).status()
    };
    assert!(st.unwrap().success());
}

fn wait_until(what: &str, f: impl Fn() -> bool) {
    for _ in 0..300 {
        if f() {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("{what} にならない");
}

fn log_text(env: &Env) -> String {
    let dir = env.base.join("state/logs");
    std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .map(|e| std::fs::read_to_string(e.path()).unwrap_or_default())
        .collect::<Vec<_>>()
        .join("")
}

#[test]
fn 起動して止める() {
    let env = Env::new();
    // 呼び出し元の出力のパイプを引き継がない（引き継ぐと run が時間切れになる）
    let out = env.stdout(&["start"]);
    assert!(out.contains("起動した"), "{out}");
    assert!(out.contains(&env.project.display().to_string().replace(r"\\?\", "")), "{out}");
    let pid = pid_of(&out);
    let out2 = env.stdout(&["start"]);
    assert!(out2.contains("すでに動いている"), "{out2}");
    assert_eq!(pid_of(&out2), pid);
    assert_eq!(env.infos().len(), 1);
    // 一覧には、呼び出した syake 自身と、バックエンドのプロトコルの版を出す
    let list = env.stdout(&["list"]);
    let proto = syake_protocol::PROTO_VERSION;
    assert!(list.contains(&format!("syake {}（プロトコル {proto}）", syake_protocol::APP_VERSION)), "{list}");
    assert!(list.contains(&format!("pid={pid} プロトコル {proto}  クライアント")), "{list}");
    // ログ
    wait_until("ログが書かれる", || log_text(&env).contains("起動した"));
    // 止める
    assert!(env.stdout(&["kill"]).contains("止めた"));
    assert!(env.infos().is_empty(), "情報ファイルが残っている");
    let list = env.stdout(&["list"]);
    assert!(list.contains("動いているバックエンドはありません"), "{list}");
    assert!(list.contains(&format!("プロトコル {proto}")), "バックエンドが無くても自身の版は出す: {list}");
    assert!(log_text(&env).contains("終了する"));
}

#[test]
fn 中の端末では画面を開かず_ほかのコマンドは動く() {
    let env = Env::new();
    let pid = pid_of(&env.stdout(&["start"]));
    let run = |args: &[&str], pid: u32| {
        let out = env.cmd(args).env("SYAKE_INSIDE", format!("{pid}:1")).output().unwrap();
        (out.status.success(), String::from_utf8_lossy(&out.stderr).into_owned())
    };
    for args in [&["a.txt"][..], &["--wait", "a.txt"], &["--no-init"], &[]] {
        let (ok, err) = run(args, pid);
        assert!(!ok && err.contains("syake の中では syake を起動できません"), "{args:?}: {err}");
    }
    assert!(run(&["list"], pid).0);
    // 画面が無いので、外側では開けない（取りやめたことにする）
    let (ok, err) = run(&["--edit", "a.txt"], pid);
    assert!(!ok && err.contains("編集を取りやめた"), "{err}");
    // 外側がもう無ければ、止めない（端末が無いので、別の理由で終わる）
    let (ok, err) = run(&["a.txt"], 0);
    assert!(!ok && !err.contains("syake の中では"), "{err}");
}

#[test]
fn 同時に起動してもバックエンドは_1_つ() {
    let env = Env::new();
    let children: Vec<_> = (0..8).map(|_| env.cmd(&["start"]).spawn().unwrap()).collect();
    let pids: Vec<u32> = children
        .into_iter()
        .map(|c| {
            let out = c.wait_with_output().unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
            pid_of(&String::from_utf8_lossy(&out.stdout))
        })
        .collect();
    assert!(pids.iter().all(|p| *p == pids[0]), "{pids:?}");
    assert_eq!(env.infos().len(), 1);
}

#[test]
fn 落ちたバックエンドを検知して起動し直す() {
    let env = Env::new();
    let pid = pid_of(&env.stdout(&["start"]));
    kill_hard(pid);
    // 一覧は、落ちたバックエンドの情報ファイルを消す。強制終了の直後は、つながらないのにプロセスがまだ
    // 残っていることがあり、そのときは（落ちたとは言い切れないので）消さないため、消えるまで何度か呼ぶ
    wait_until("落ちたバックエンドの情報ファイルが消える", || {
        env.stdout(&["list"]);
        env.infos().is_empty()
    });
    let out = env.stdout(&["start"]);
    assert!(out.contains("起動した"), "{out}");
    assert_ne!(pid_of(&out), pid);
}

#[test]
fn プロジェクトなし() {
    let env = Env::new();
    let outside = env.base.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    let out = env.cmd(&["start"]).current_dir(&outside).output().unwrap();
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(s.contains("（プロジェクトなし）"), "{s}");
    // プロジェクトのバックエンドとは別
    let p = env.stdout(&["start"]);
    assert_ne!(pid_of(&p), pid_of(&s));
    assert_eq!(env.infos().len(), 2);
}

/// `--no-init` と `--config-dir` は、ふだんとは別のバックエンドになり、同じオプションで止められる
#[test]
fn オプションを付けると別のバックエンドになる() {
    let env = Env::new();
    let plain = pid_of(&env.stdout(&["start"]));
    let out = env.stdout(&["--no-init", "start"]);
    assert!(out.contains("[--no-init]"), "{out}");
    let quick = pid_of(&out);
    assert_ne!(plain, quick);
    assert_eq!(pid_of(&env.stdout(&["start", "--no-init"])), quick, "同じオプションなら同じもの");
    let conf = std::env::temp_dir().join(format!("syake-conf-{}", std::process::id()));
    std::fs::create_dir_all(&conf).unwrap();
    let opt = format!("--config-dir={}", conf.display());
    let other = pid_of(&env.stdout(&[&opt, "start"]));
    assert!(other != plain && other != quick);
    let list = env.stdout(&["list"]);
    assert!(list.contains("[--no-init]") && list.contains("[--config-dir="), "{list}");
    assert_eq!(env.infos().len(), 3);
    // 同じオプションで止める。ほかは動いたまま
    assert!(env.stdout(&["--no-init", "kill"]).contains("[--no-init]"));
    assert_eq!(env.infos().len(), 2);
    env.stdout(&["kill-all"]);
    assert_eq!(env.infos().len(), 0);
    assert!(!env.run(&["--config-dir=/no/such/folder", "start"]).status.success());
    let _ = std::fs::remove_dir_all(&conf);
}

#[test]
fn ヘルプと版() {
    let env = Env::new();
    assert!(env.stdout(&["--version"]).starts_with("syake "));
    assert!(env.stdout(&["--help"]).contains("syake start"));
    let out = env.run(&["--bogus"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("知らないオプション: --bogus"));
}

#[test]
fn 出力の言語を環境変数と設定で選ぶ() {
    let env = Env::new();
    let help = |lang: &str| {
        let out = env.cmd(&["--help"]).env("SYAKE_LANG", lang).output().unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    assert!(help("en").starts_with("Usage:") && help("en").is_ascii(), "{}", help("en"));
    assert!(help("ja").starts_with("使い方:"), "{}", help("ja"));
    // 設定は環境変数より先
    let conf = env.base.join("config");
    std::fs::create_dir_all(&conf).unwrap();
    std::fs::write(conf.join("config.toml"), "[display]\nlanguage = \"en\"\n").unwrap();
    assert!(help("ja").starts_with("Usage:"), "{}", help("ja"));
    assert!(env.stdout(&["list"]).contains("No backends are running"));
    // --no-init なら、設定を読まない（環境の言語になる）
    assert!(!env.stdout(&["--no-init", "list"]).contains("No backends are running"));
}
