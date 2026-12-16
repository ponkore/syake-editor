//! syake の計測（docs/concept-r4.md §7-1、§7-5）
//!
//!   syake-bench [--runs N] [--compare] [--only syake,vim,neovim,helix]
//!               [--syake PATH] [--vim PATH] [--nvim PATH] [--hx PATH] [--out FILE]
//!               [--syake-config FILE] [--skip-startup]
//!
//! `--syake-config` は syake の設定（config.toml）を差し替える（切り分け用。既定は空の設定）。
//! `--skip-startup` は起動の計測を飛ばす（操作とメモリだけを測る）。
//!
//! 疑似端末（120x40）の中でエディタを起動し、出力を vt100 で画面に組み立てて、画面に出た時刻で測る。
//! 道具は spikes/editor-baseline/ から移した。測り方も同じ（README.md）。
//! 最後に §7-1 の目標と比べて、満たしたかどうかを出す。
mod editors;
mod files;
mod mem;
mod term;

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use editors::{Editor, Kind};
use files::{END_MARKER, MARKER, TYPE_CHAR};
use term::{Session, Spec};

const KEYS: usize = 100;
const PAGES: usize = 20;
const JUMPS: usize = 5;
/// Steel のヒープ（§7-1。Phase 3 で載せる）。バックエンドのメモリの目標には、これを含める
const STEEL_MIB: f64 = 24.0;

struct Out {
    text: String,
}

impl Out {
    fn line(&mut self, s: impl AsRef<str>) {
        println!("{}", s.as_ref());
        let _ = writeln!(self.text, "{}", s.as_ref());
    }
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

#[derive(Default)]
struct Stat(Vec<f64>);

impl Stat {
    fn push(&mut self, v: f64) {
        self.0.push(v);
    }
    fn sorted(&self) -> Vec<f64> {
        let mut v = self.0.clone();
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        v
    }
    fn pct(&self, p: f64) -> Option<f64> {
        let v = self.sorted();
        if v.is_empty() {
            return None;
        }
        let i = ((v.len() - 1) as f64 * p).round() as usize;
        Some(v[i])
    }
    fn med(&self) -> String {
        fmt_opt(self.pct(0.5))
    }
    fn summary(&self) -> String {
        if self.0.is_empty() {
            return "—".into();
        }
        format!("中央 {} / p95 {} / 最大 {}", fmt_opt(self.pct(0.5)), fmt_opt(self.pct(0.95)), fmt_opt(self.pct(1.0)))
    }
    fn range(&self) -> String {
        let v = self.sorted();
        if v.is_empty() {
            "—".to_string()
        } else {
            format!("{} [{}〜{}]", self.med(), fmt_opt(v.first().copied()), fmt_opt(v.last().copied()))
        }
    }
}

fn fmt_opt(v: Option<f64>) -> String {
    match v {
        Some(x) if x >= 100.0 => format!("{x:.0}"),
        Some(x) if x >= 10.0 => format!("{x:.1}"),
        Some(x) => format!("{x:.2}"),
        None => "—".into(),
    }
}

/// syake を、ふだんのバックエンドや設定と混ざらないように動かすための置き場所
struct Home {
    base: PathBuf,
    /// --syake-config の内容（どの計測にも使う）
    base_config: String,
}

impl Home {
    fn new(base_config: String) -> Home {
        // Unix のソケットのパスの長さに限りがあるので、一時フォルダの下に作る
        let base = std::env::temp_dir().join(format!("syake-bench-{}", std::process::id()));
        std::fs::create_dir_all(base.join("config")).unwrap();
        Home { base, base_config }
    }
    fn env(&self) -> Vec<(String, String)> {
        let d = |n: &str| self.base.join(n).display().to_string();
        vec![
            ("SYAKE_RUNTIME_DIR".into(), d("run")),
            ("SYAKE_STATE_DIR".into(), d("state")),
            ("SYAKE_CONFIG_DIR".into(), d("config")),
        ]
    }
    fn set_config(&self, text: &str) {
        std::fs::write(self.base.join("config/config.toml"), format!("{text}{}", self.base_config)).unwrap();
    }
    /// 自動保存を消す（打った内容が残ると、次に開くときに復元を尋ねられるため）
    fn clear_autosave(&self) {
        let _ = std::fs::remove_dir_all(self.base.join("state/autosave"));
    }
}

struct Ctx {
    data: PathBuf,
    empty_config: PathBuf,
    home: Home,
    queries: std::collections::BTreeMap<&'static str, BTreeSet<String>>,
}

impl Ctx {
    fn spawn(&mut self, ed: &Editor, file: &Path) -> std::io::Result<Session> {
        let args = ed.args(file, &self.empty_config);
        let spec = Spec { program: &ed.program, args, env: ed.env.clone(), cwd: &self.data };
        Session::spawn(&spec)
    }

    fn finish(&mut self, ed: &Editor, mut s: Session) {
        let keys = ed.keys();
        send_steps(&mut s, keys.quit);
        if !s.wait_exit(Duration::from_secs(3)) {
            eprintln!("  {}: 終了しなかったので止めた", ed.name);
        }
        self.queries.entry(ed.name).or_default().extend(s.queries.iter().cloned());
    }

    // ---- syake のバックエンドの操作 ----
    fn syake(&self, ed: &Editor, args: &[&str]) -> String {
        let mut c = Command::new(&ed.program);
        c.args(args).current_dir(&self.data);
        for (k, v) in &ed.env {
            c.env(k, v);
        }
        c.output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()
    }
    fn backend_pids(&self, ed: &Editor) -> Vec<u32> {
        self.syake(ed, &["list"])
            .lines()
            .filter_map(|l| l.strip_prefix("pid=")?.split_whitespace().next()?.parse().ok())
            .collect()
    }
    fn kill(&self, ed: &Editor) {
        self.syake(ed, &["kill-all"]);
        self.home.clear_autosave();
    }
    /// メモリ。syake はクライアントとバックエンドを分ける。ほかのエディタは子のプロセスも含める
    fn memory(&self, ed: &Editor, s: &Session) -> Mem {
        let pid = s.child.process_id().unwrap_or(0);
        if ed.kind.is_syake() {
            let backend: Vec<mem::ProcMem> = self.backend_pids(ed).iter().filter_map(|p| mem::one(*p)).collect();
            Mem { client: mem::one(pid).into_iter().collect(), backend }
        } else {
            Mem { client: mem::tree(pid, &[]), backend: vec![] }
        }
    }
}

#[derive(Default)]
struct Mem {
    client: Vec<mem::ProcMem>,
    backend: Vec<mem::ProcMem>,
}

impl Mem {
    fn client_bytes(&self) -> u64 {
        self.client.iter().map(|p| p.bytes).sum()
    }
    fn backend_bytes(&self) -> u64 {
        self.backend.iter().map(|p| p.bytes).sum()
    }
    fn rss(&self) -> u64 {
        self.client.iter().chain(&self.backend).map(|p| p.rss).sum()
    }
    /// フットプリントの内訳と、参考の RSS
    fn describe(&self) -> String {
        if self.backend.is_empty() {
            return format!("{}、RSS {}", mem_list(&self.client), mem::mib(self.rss()));
        }
        format!(
            "{}（クライアント {} ＋ バックエンド {}）、RSS {}",
            mem::mib(self.client_bytes() + self.backend_bytes()),
            mem::mib(self.client_bytes()),
            mem::mib(self.backend_bytes()),
            mem::mib(self.rss())
        )
    }
}

/// 要素ごとに送り、出力が落ち着くのを待つ（ESC の直後の文字が Alt と解釈されないように）
fn send_steps(s: &mut Session, steps: &[&[u8]]) {
    for st in steps {
        s.send(st);
        s.wait_quiet(Duration::from_millis(150), Duration::from_secs(3));
    }
}

fn rel(s: &Session, t: Option<Instant>) -> Option<f64> {
    t.map(|t| ms(t.saturating_duration_since(s.t0)))
}

#[derive(Default)]
struct Startup {
    first: Stat,
    text: Stat,
    hl: Stat,
    settle: Stat,
    mem: Option<Mem>,
    failures: usize,
}

fn startup(ctx: &mut Ctx, ed: &Editor, file: &Path, runs: usize) -> Startup {
    let mut r = Startup::default();
    // 1 回目はディスクのキャッシュを温めるために捨てる
    for i in 0..=runs {
        if ed.kind == Kind::SyakeCold {
            ctx.kill(ed);
        }
        let Ok(mut s) = ctx.spawn(ed, file) else {
            r.failures += 1;
            continue;
        };
        let t_text = s.wait_for(Duration::from_secs(10), |sc| term::has_text(sc, MARKER));
        let col = term::find_text(s.screen(), "const ").map(|(_, c)| c).unwrap_or(0);
        let t_hl = if ed.highlights && t_text.is_some() {
            s.wait_for(Duration::from_secs(5), |sc| term::text_colors(sc, col) >= 3)
        } else {
            None
        };
        let t_settle = s.wait_quiet(Duration::from_millis(300), Duration::from_secs(10));
        if t_text.is_none() {
            r.failures += 1;
            eprintln!("  {}: 本文が表示されなかった。画面:\n{}", ed.name, s.screen().contents());
        }
        if i > 0 {
            if let Some(v) = rel(&s, s.first_output) {
                r.first.push(v);
            }
            if let Some(v) = rel(&s, t_text) {
                r.text.push(v);
            }
            if let Some(v) = rel(&s, t_hl) {
                r.hl.push(v);
            }
            if t_text.is_some() {
                r.settle.push(ms(t_settle - s.t0));
            }
        }
        if i == runs {
            // 最後の回だけ、落ち着いてからメモリを測る
            s.wait_quiet(Duration::from_millis(1000), Duration::from_secs(5));
            r.mem = Some(ctx.memory(ed, &s));
        }
        ctx.finish(ed, s);
        if ed.kind == Kind::SyakeCold {
            ctx.kill(ed);
        }
    }
    r
}

#[derive(Default)]
struct Interactive {
    key_first: Stat,
    key_drawn: Stat,
    key_settle: Stat,
    key_missed: usize,
    page_first: Stat,
    page_drawn: Stat,
    page_settle: Stat,
    page_missed: usize,
    end_drawn: Stat,
    end_hl: Stat,
    end_settle: Stat,
    mem: Mem,
}

/// 3 行ぶんの先頭（ページ送りで画面が変わったかを見る）
fn head_rows(sc: &vt100::Screen) -> String {
    sc.rows(0, term::COLS).take(3).collect::<Vec<_>>().join("\n")
}

/// full が false ならキー入力だけ測る
fn interactive(ctx: &mut Ctx, ed: &Editor, file: &Path, full: bool) -> Option<Interactive> {
    if ed.kind == Kind::SyakeCold {
        ctx.kill(ed);
    }
    let mut s = ctx.spawn(ed, file).ok()?;
    s.wait_for(Duration::from_secs(10), |sc| term::has_text(sc, MARKER))?;
    let col = term::find_text(s.screen(), "const ").map(|(_, c)| c).unwrap_or(0);
    s.wait_quiet(Duration::from_millis(500), Duration::from_secs(10));
    let keys = ed.keys();
    let mut r = Interactive::default();

    // 1. キー入力: 1 行目の下に行を開き、z を 1 つずつ打つ
    send_steps(&mut s, keys.open_line);
    let mut typed = String::new();
    for _ in 0..KEYS {
        typed.push(TYPE_CHAR);
        let want = typed.clone();
        let t = s.send(TYPE_CHAR.to_string().as_bytes());
        let drawn = s.wait_for(Duration::from_secs(2), |sc| term::has_text(sc, &want));
        let settle = s.wait_quiet(Duration::from_millis(30), Duration::from_secs(2));
        match drawn {
            Some(d) => {
                r.key_drawn.push(ms(d.saturating_duration_since(t)));
                r.key_settle.push(ms(settle.saturating_duration_since(t)));
                if let Some(f) = s.first_since_send {
                    r.key_first.push(ms(f.saturating_duration_since(t)));
                }
            }
            None => r.key_missed += 1,
        }
    }
    send_steps(&mut s, keys.leave_insert);
    if !full {
        r.mem = ctx.memory(ed, &s);
        ctx.finish(ed, s);
        return Some(r);
    }

    // 2. ページ送り: 先頭から PAGES 回
    send_steps(&mut s, keys.top);
    for _ in 0..PAGES {
        let before = head_rows(s.screen());
        let t = s.send(keys.page_down);
        let drawn = s.wait_for(Duration::from_secs(2), |sc| head_rows(sc) != before);
        let settle = s.wait_quiet(Duration::from_millis(50), Duration::from_secs(2));
        match drawn {
            Some(d) => {
                r.page_drawn.push(ms(d.saturating_duration_since(t)));
                r.page_settle.push(ms(settle.saturating_duration_since(t)));
                if let Some(f) = s.first_since_send {
                    r.page_first.push(ms(f.saturating_duration_since(t)));
                }
            }
            None => r.page_missed += 1,
        }
    }

    // 3. 末尾への移動: 先頭へ戻ってから末尾へ、を JUMPS 回
    for _ in 0..JUMPS {
        send_steps(&mut s, keys.top);
        s.wait_for(Duration::from_secs(2), |sc| term::has_text(sc, MARKER));
        s.wait_quiet(Duration::from_millis(200), Duration::from_secs(3));
        let mut steps = keys.end.iter();
        let first = steps.next().unwrap();
        // 末尾への移動が複数のキーのとき（helix の ge）は、最後のキーから測る
        let mut t = s.send(first);
        for st in steps {
            t = s.send(st);
        }
        let drawn = s.wait_for(Duration::from_secs(5), |sc| term::has_text(sc, END_MARKER));
        let hl = if ed.highlights && drawn.is_some() {
            s.wait_for(Duration::from_secs(5), |sc| term::text_colors(sc, col) >= 3)
        } else {
            None
        };
        let settle = s.wait_quiet(Duration::from_millis(100), Duration::from_secs(5));
        if let Some(d) = drawn {
            r.end_drawn.push(ms(d.saturating_duration_since(t)));
            r.end_settle.push(ms(settle.saturating_duration_since(t)));
        }
        if let Some(h) = hl {
            r.end_hl.push(ms(h.saturating_duration_since(t)));
        }
    }

    s.wait_quiet(Duration::from_millis(1000), Duration::from_secs(5));
    r.mem = ctx.memory(ed, &s);
    ctx.finish(ed, s);
    Some(r)
}

/// バックエンドのメモリだけを測る（設定を変えて、内訳を見るため）。フットプリントと RSS
fn backend_memory(ctx: &mut Ctx, ed: &Editor, file: &Path, config: &str) -> Option<(u64, u64)> {
    ctx.home.set_config(config);
    ctx.kill(ed);
    let mut s = ctx.spawn(ed, file).ok()?;
    s.wait_for(Duration::from_secs(10), |sc| term::has_text(sc, MARKER))?;
    s.wait_quiet(Duration::from_millis(1000), Duration::from_secs(5));
    let m = ctx.memory(ed, &s);
    ctx.finish(ed, s);
    ctx.kill(ed);
    ctx.home.set_config("");
    Some((m.backend_bytes(), m.backend.iter().map(|p| p.rss).sum()))
}

fn mem_list(v: &[mem::ProcMem]) -> String {
    let total: u64 = v.iter().map(|p| p.bytes).sum();
    let parts: Vec<String> = v.iter().map(|p| format!("{} {}", p.name, mem::mib(p.bytes))).collect();
    if v.len() > 1 { format!("{}（{}）", mem::mib(total), parts.join(" ＋ ")) } else { mem::mib(total) }
}

fn to_mib(b: u64) -> f64 {
    b as f64 / 1024.0 / 1024.0
}

/// 目標と比べた 1 行
struct Judge {
    rows: Vec<(String, String, String, Option<bool>)>,
}

impl Judge {
    fn add(&mut self, what: &str, target: String, value: Option<f64>, unit: &str, ok: impl Fn(f64) -> bool) {
        let v = value.map(|v| format!("{}{unit}", fmt_opt(Some(v)))).unwrap_or_else(|| "—".into());
        self.rows.push((what.into(), target, v, value.map(ok)));
    }
    fn add_raw(&mut self, what: &str, target: String, value: String, ok: Option<bool>) {
        self.rows.push((what.into(), target, value, ok));
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let value = |f: &str| args.iter().position(|a| a == f).and_then(|i| args.get(i + 1)).cloned();
    let runs: usize = value("--runs").and_then(|v| v.parse().ok()).unwrap_or(10);
    let compare = args.iter().any(|a| a == "--compare");
    let only: Option<Vec<String>> = value("--only").map(|v| v.split(',').map(|s| s.trim().to_string()).collect());
    let here = std::env::current_dir().unwrap();
    if !here.join("src/term.rs").exists() {
        eprintln!("tools/bench のフォルダで実行すること");
        std::process::exit(2);
    }
    let repo = here.join("../..").canonicalize().unwrap();
    let data = here.join("data");
    let (small_lines, big_lines) = files::generate(&data).expect("ファイルを作れない");
    // data をプロジェクトのルートにする（リポジトリの .git まで上らないように）
    std::fs::write(data.join(".syake-project"), "").unwrap();
    let empty_config = data.join("empty-config.toml");
    std::fs::write(&empty_config, "").unwrap();
    std::fs::create_dir_all(data.join("xdg-config/helix")).unwrap();
    let base_config = value("--syake-config")
        .map(|p| std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{p} を読めない: {e}")))
        .map(|s| if s.ends_with('\n') || s.is_empty() { s } else { s + "\n" })
        .unwrap_or_default();
    let skip_startup = args.iter().any(|a| a == "--skip-startup");
    let home = Home::new(base_config.clone());
    home.set_config("");

    let ov = editors::Overrides {
        vim: value("--vim").map(PathBuf::from),
        nvim: value("--nvim").map(PathBuf::from),
        hx: value("--hx").map(PathBuf::from),
        syake: value("--syake").map(PathBuf::from),
    };
    let mut notes = Vec::new();
    let mut eds = editors::discover(&here, &repo, &ov, &home.env(), compare, &mut notes);
    if let Some(only) = &only {
        eds.retain(|e| {
            only.iter().any(|o| match o.as_str() {
                "vim" => e.kind == Kind::Vim,
                "neovim" | "nvim" => e.kind == Kind::Nvim,
                "helix" | "hx" => e.kind == Kind::Helix,
                "syake" => e.kind.is_syake(),
                _ => false,
            })
        });
    }
    let out_path = value("--out")
        .map(PathBuf::from)
        .unwrap_or_else(|| here.join(format!("syake-bench-result-{}.txt", std::env::consts::OS)));

    let mut ctx = Ctx { data: data.clone(), empty_config, home, queries: Default::default() };
    let mut o = Out { text: String::new() };
    o.line("== syake-bench の結果 ==");
    o.line(format!("OS: {} {}", std::env::consts::OS, std::env::consts::ARCH));
    o.line(format!(
        "端末: 疑似端末 {}x{}、{}",
        term::COLS,
        term::ROWS,
        if cfg!(windows) { "ConPTY、TERM なし".to_string() } else { format!("TERM={}", term::TERM) }
    ));
    o.line(format!("ファイル: small.rs {small_lines} 行、big.rs {big_lines} 行（Rust）"));
    o.line(format!(
        "回数: 起動は各 {runs} 回（その前に 1 回、捨てる回）、キー入力 {KEYS} 回、ページ送り {PAGES} 回、末尾への移動 {JUMPS} 回"
    ));
    if !base_config.is_empty() {
        o.line(format!("syake の設定: {}", base_config.trim_end().replace('\n', " / ")));
    }
    o.line("");
    o.line("== 0. エディタ ==");
    for e in &eds {
        if e.kind == Kind::SyakeWarm {
            continue;
        }
        let size = std::fs::metadata(&e.program).map(|m| m.len()).unwrap_or(0);
        let name = if e.kind.is_syake() { "syake" } else { e.name };
        o.line(format!("  {name}: {}（{}、実行ファイル {}）", e.version, e.program.display(), mem::mib(size)));
    }
    for n in &notes {
        o.line(format!("  注: {n}"));
    }
    if compare {
        o.line("  起動の引数: vim と neovim は --clean -n、helix は -c 空の設定（rust-analyzer を PATH から外す）");
    }
    o.line("");

    // 1. 起動
    o.line("== 1. 起動（ミリ秒。中央値 [最小〜最大]。起動の開始から） ==");
    o.line(format!(
        "  最初の出力 / 本文が見えた / ハイライトされた（3 色以上）/ 出力が 300 ms 止まった、とメモリ（{}。最後の回、1 秒待ってから）",
        mem::METRIC
    ));
    let mut big_cold = None;
    let mut big_warm = None;
    let mut small_cold = None;
    let mut small_warm = None;
    for (fname, label) in [("small.rs", "small"), ("big.rs", "big")] {
        if skip_startup {
            o.line("  （--skip-startup で飛ばした）");
            break;
        }
        let file = data.join(fname);
        for e in &eds {
            if e.kind == Kind::SyakeWarm {
                // バックエンドを起動しておく
                ctx.kill(e);
                if let Ok(mut s) = ctx.spawn(e, &file) {
                    s.wait_for(Duration::from_secs(10), |sc| term::has_text(sc, MARKER));
                    s.wait_quiet(Duration::from_millis(300), Duration::from_secs(5));
                    ctx.finish(e, s);
                }
            }
            eprintln!("起動: {} {fname}", e.name);
            let r = startup(&mut ctx, e, &file, runs);
            o.line(format!(
                "  {label:<5} {:<28} 最初 {} / 本文 {} / ハイライト {} / 静止 {}{}",
                e.name,
                r.first.range(),
                r.text.range(),
                r.hl.range(),
                r.settle.range(),
                if r.failures > 0 { format!("（失敗 {}）", r.failures) } else { String::new() }
            ));
            o.line(format!("        メモリ {}", r.mem.as_ref().map(Mem::describe).unwrap_or_else(|| "—".into())));
            match (e.kind, label) {
                (Kind::SyakeCold, "big") => big_cold = Some(r),
                (Kind::SyakeWarm, "big") => big_warm = Some(r),
                (Kind::SyakeCold, "small") => small_cold = Some(r),
                (Kind::SyakeWarm, "small") => small_warm = Some(r),
                _ => {}
            }
        }
        o.line("");
    }
    for e in &eds {
        if e.kind.is_syake() {
            ctx.kill(e);
        }
    }

    // 2. 操作
    o.line("== 2. 操作（big.rs。ミリ秒。送ってから） ==");
    o.line(format!(
        "  キー入力: 1 行目の下に行を開いて {TYPE_CHAR} を {KEYS} 回。最初の出力 / 画面に出た / 出力が 30 ms 止まった"
    ));
    o.line(format!(
        "  ページ送り: 先頭から {PAGES} 回（vim、neovim、helix は C-f、syake は C-v）。最初の出力 / 画面が変わった / 出力が 50 ms 止まった"
    ));
    o.line(format!(
        "  末尾への移動: {JUMPS} 回（vim と neovim は G、helix は ge、syake は M->）。末尾が見えた / ハイライト / 出力が 100 ms 止まった"
    ));
    let label = |e: &Editor| if e.kind.is_syake() { "syake" } else { e.name };
    let mut syake_small_keys = None;
    let mut syake_big = None;
    o.line("  キー入力（small.rs。ファイルの大きさの影響を見る）");
    for e in &eds {
        if e.kind == Kind::SyakeWarm {
            continue; // 操作はバックエンドの有無で変わらない
        }
        eprintln!("キー入力: {} small.rs", e.name);
        match interactive(&mut ctx, e, &data.join("small.rs"), false) {
            Some(r) => {
                o.line(format!("    {:<12} 最初 {}", label(e), r.key_first.summary(),));
                o.line(format!(
                    "    {:<12} 画面 {}{}",
                    "",
                    r.key_drawn.summary(),
                    if r.key_missed > 0 { format!("（出なかった {}）", r.key_missed) } else { String::new() }
                ));
                if e.kind == Kind::SyakeCold {
                    syake_small_keys = Some(r);
                }
            }
            None => o.line(format!("    {}: 失敗", e.name)),
        }
        if e.kind == Kind::SyakeCold {
            ctx.kill(e);
        }
    }
    for e in &eds {
        if e.kind == Kind::SyakeWarm {
            continue;
        }
        eprintln!("操作: {}", e.name);
        let Some(r) = interactive(&mut ctx, e, &data.join("big.rs"), true) else {
            o.line(format!("  {}: 失敗", e.name));
            continue;
        };
        o.line(format!("  {}", label(e)));
        o.line(format!("    キー入力   最初 {}", r.key_first.summary()));
        o.line(format!("               画面 {}", r.key_drawn.summary()));
        o.line(format!(
            "               静止 {}{}",
            r.key_settle.summary(),
            if r.key_missed > 0 { format!("（出なかった {}）", r.key_missed) } else { String::new() }
        ));
        o.line(format!("    ページ送り 最初 {}", r.page_first.summary()));
        o.line(format!("               画面 {}", r.page_drawn.summary()));
        o.line(format!(
            "               静止 {}{}",
            r.page_settle.summary(),
            if r.page_missed > 0 { format!("（変わらなかった {}）", r.page_missed) } else { String::new() }
        ));
        o.line(format!("    末尾へ     画面 {}", r.end_drawn.summary()));
        o.line(format!("               ハイライト {}", r.end_hl.summary()));
        o.line(format!("               静止 {}", r.end_settle.summary()));
        o.line(format!("    メモリ（操作の後） {}", r.mem.describe()));
        if e.kind == Kind::SyakeCold {
            ctx.kill(e);
            syake_big = Some(r);
        }
    }
    o.line("");

    // 3. バックエンドのメモリの内訳（設定を変えて比べる）
    let mut no_syntax = None;
    if let Some(e) = eds.iter().find(|e| e.kind == Kind::SyakeCold) {
        eprintln!("メモリ: syake");
        o.line(format!("== 3. バックエンドのメモリ（{}。開いて 1 秒待ってから） ==", mem::METRIC));
        let hl = backend_memory(&mut ctx, e, &data.join("big.rs"), "");
        no_syntax = backend_memory(&mut ctx, e, &data.join("big.rs"), "syntax.enabled = false\n");
        let small = backend_memory(&mut ctx, e, &data.join("small.rs"), "");
        let f = |v: Option<(u64, u64)>| {
            v.map(|(b, rss)| format!("{}（RSS {}）", mem::mib(b), mem::mib(rss))).unwrap_or_else(|| "—".into())
        };
        o.line(format!("  big.rs、ハイライトあり: {}", f(hl)));
        o.line(format!("  big.rs、ハイライトなし（syntax.enabled = false）: {}", f(no_syntax)));
        o.line(format!("  small.rs、ハイライトあり: {}", f(small)));
        o.line("");
    }

    // 4. 端末への問い合わせ
    o.line("== 4. 端末への問い合わせ（起動から終了までに送ってきたもの。測定の側で答えた） ==");
    for e in &eds {
        if let Some(q) = ctx.queries.get(e.name) {
            o.line(format!(
                "  {}: {}",
                e.name,
                if q.is_empty() { "なし".into() } else { q.iter().cloned().collect::<Vec<_>>().join("、") }
            ));
        }
    }
    o.line("");

    // 5. §7-1 の目標との比較
    if let (Some(bc), Some(bw), Some(sk), Some(big)) = (&big_cold, &big_warm, &syake_small_keys, &syake_big) {
        let win = cfg!(windows);
        let pick = |mac: f64, w: f64| if win { w } else { mac };
        let mut j = Judge { rows: vec![] };
        let cold = small_cold.as_ref().map(|r| r.text.pct(0.5)).unwrap_or(None);
        let warm = small_warm.as_ref().map(|r| r.text.pct(0.5)).unwrap_or(None);
        let t = pick(50.0, 100.0);
        j.add("バックエンド無しから本文（small.rs）", format!("{t} ms 以下"), cold, " ms", |v| v <= t);
        j.add("バックエンド無しから本文（big.rs）", format!("{t} ms 以下"), bc.text.pct(0.5), " ms", |v| v <= t);
        let t = pick(20.0, 40.0);
        j.add("バックエンド有りで本文（small.rs）", format!("{t} ms 以下"), warm, " ms", |v| v <= t);
        j.add("バックエンド有りで本文（big.rs）", format!("{t} ms 以下"), bw.text.pct(0.5), " ms", |v| v <= t);
        let t = pick(100.0, 150.0);
        j.add(
            "ハイライトが付くまで（big.rs、バックエンド無し）",
            format!("{t} ms 以下"),
            bc.hl.pct(0.5),
            " ms",
            |v| v <= t,
        );
        // Windows は ConPTY の刻みを除くため、最初の出力で測る（§7-1）
        let (kd, ks, pd) = if win {
            (&big.key_first, &sk.key_first, &big.page_first)
        } else {
            (&big.key_drawn, &sk.key_drawn, &big.page_drawn)
        };
        j.add("キー入力（big.rs）の中央値", "2 ms 以下".into(), kd.pct(0.5), " ms", |v| v <= 2.0);
        j.add("キー入力（big.rs）の p95", "5 ms 以下".into(), kd.pct(0.95), " ms", |v| v <= 5.0);
        j.add("キー入力（small.rs）の中央値", "2 ms 以下".into(), ks.pct(0.5), " ms", |v| v <= 2.0);
        j.add("キー入力（small.rs）の p95", "5 ms 以下".into(), ks.pct(0.95), " ms", |v| v <= 5.0);
        j.add("ページ送りの p95", "10 ms 以下".into(), pd.pct(0.95), " ms", |v| v <= 10.0);
        if let Some(m) = &bc.mem {
            let t = pick(5.0, 10.0);
            let c = to_mib(m.client_bytes());
            j.add(
                &format!("メモリ（{}）: クライアント", mem::METRIC),
                format!("{t} MiB 以下"),
                Some(c),
                " MiB",
                |v| v <= t,
            );
            // 構文木の分（1 万行で約 9 MiB）を見込んで上げた（§8 の A4。2026-12-16）
            let t = pick(50.0, 55.0);
            let b = to_mib(m.backend_bytes());
            j.add_raw(
                &format!("メモリ（{}）: バックエンド（Steel の分を足す）", mem::METRIC),
                format!("{t} MiB 以下"),
                format!("{} MiB ＋ {STEEL_MIB} MiB ＝ {} MiB", fmt_opt(Some(b)), fmt_opt(Some(b + STEEL_MIB))),
                Some(b + STEEL_MIB <= t),
            );
        }
        o.line(format!(
            "== 5. §7-1 の目標との比較（{}。目標は【案】） ==",
            if win {
                "Windows。キー入力とページ送りは最初の出力で見る"
            } else {
                "macOS などの値で見る"
            }
        ));
        for (what, target, v, ok) in &j.rows {
            let mark = match ok {
                Some(true) => "満たす",
                Some(false) => "満たさない",
                None => "測れなかった",
            };
            o.line(format!("  {mark:<6} {what}: {v}（目標 {target}）"));
        }
        if let Some((n, _)) = no_syntax {
            o.line(format!("  参考: ハイライトなしのバックエンド {}", mem::mib(n)));
        }
        o.line("");
    }

    // 後始末
    for e in &eds {
        if e.kind.is_syake() {
            ctx.kill(e);
        }
    }
    let _ = std::fs::remove_dir_all(&ctx.home.base);
    std::fs::write(&out_path, &o.text).unwrap();
    println!("保存した: {}", out_path.display());
}
