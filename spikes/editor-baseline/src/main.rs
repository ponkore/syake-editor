//! スパイク: vim / neovim / helix の基準値（構想書 §7-1、§9 の 6）
//!
//!   editor-baseline [--runs N] [--only vim,neovim,helix,syake] [--vim PATH] [--nvim PATH] [--hx PATH] [--syake PATH] [--out FILE]
//!
//! 疑似端末（120x40、TERM=xterm-256color）の中でエディタを起動し、画面を組み立てて測る。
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
        format!(
            "中央 {} / p95 {} / 最大 {}",
            fmt_opt(self.pct(0.5)),
            fmt_opt(self.pct(0.95)),
            fmt_opt(self.pct(1.0))
        )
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

struct Ctx {
    here: PathBuf,
    data: PathBuf,
    empty_config: PathBuf,
    ns: String,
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
        let o = Command::new(&ed.program).args(args).env("SYAKE_SPIKE_NS", &self.ns).current_dir(&self.data).output();
        o.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()
    }
    fn syake_backend_pids(&self, ed: &Editor) -> Vec<u32> {
        self.syake(ed, &["list"])
            .lines()
            .filter_map(|l| l.strip_prefix("pid=")?.split_whitespace().next()?.parse().ok())
            .collect()
    }
    fn syake_kill(&self, ed: &Editor) {
        self.syake(ed, &["kill-all"]);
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

struct Startup {
    first: Stat,
    text: Stat,
    hl: Stat,
    settle: Stat,
    mem: Option<Vec<mem::ProcMem>>,
    failures: usize,
}

fn startup(ctx: &mut Ctx, ed: &Editor, file: &Path, runs: usize) -> Startup {
    let mut r = Startup { first: Stat::default(), text: Stat::default(), hl: Stat::default(), settle: Stat::default(), mem: None, failures: 0 };
    // 1 回目はディスクのキャッシュを温めるために捨てる
    for i in 0..=runs {
        match ed.kind {
            Kind::SyakeCold => ctx.syake_kill(ed),
            Kind::SyakeWarm => {}
            _ => {}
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
            let pid = s.child.process_id().unwrap_or(0);
            let extra = if matches!(ed.kind, Kind::SyakeCold | Kind::SyakeWarm) { ctx.syake_backend_pids(ed) } else { vec![] };
            r.mem = Some(mem::tree(pid, &extra));
        }
        ctx.finish(ed, s);
        if ed.kind == Kind::SyakeCold {
            ctx.syake_kill(ed);
        }
    }
    r
}

struct Interactive {
    key_first: Stat,
    key_drawn: Stat,
    key_settle: Stat,
    key_missed: usize,
    page_drawn: Stat,
    page_settle: Stat,
    page_missed: usize,
    end_drawn: Stat,
    end_hl: Stat,
    end_settle: Stat,
    mem: Vec<mem::ProcMem>,
}

/// 3 行ぶんの先頭（ページ送りで画面が変わったかを見る）
fn head_rows(sc: &vt100::Screen) -> String {
    sc.rows(0, term::COLS).take(3).collect::<Vec<_>>().join("\n")
}

/// full が false ならキー入力だけ測る
fn interactive(ctx: &mut Ctx, ed: &Editor, file: &Path, full: bool) -> Option<Interactive> {
    if ed.kind == Kind::SyakeCold {
        ctx.syake_kill(ed);
    }
    let mut s = ctx.spawn(ed, file).ok()?;
    s.wait_for(Duration::from_secs(10), |sc| term::has_text(sc, MARKER))?;
    let col = term::find_text(s.screen(), "const ").map(|(_, c)| c).unwrap_or(0);
    s.wait_quiet(Duration::from_millis(500), Duration::from_secs(10));
    let keys = ed.keys();
    let mut r = Interactive {
        key_first: Stat::default(),
        key_drawn: Stat::default(),
        key_settle: Stat::default(),
        key_missed: 0,
        page_drawn: Stat::default(),
        page_settle: Stat::default(),
        page_missed: 0,
        end_drawn: Stat::default(),
        end_hl: Stat::default(),
        end_settle: Stat::default(),
        mem: vec![],
    };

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
        let pid = s.child.process_id().unwrap_or(0);
        r.mem = mem::tree(pid, &[]);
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
    let pid = s.child.process_id().unwrap_or(0);
    let extra = if matches!(ed.kind, Kind::SyakeCold | Kind::SyakeWarm) { ctx.syake_backend_pids(ed) } else { vec![] };
    r.mem = mem::tree(pid, &extra);
    ctx.finish(ed, s);
    Some(r)
}

fn mem_line(v: &Option<Vec<mem::ProcMem>>) -> String {
    match v {
        None => "—".into(),
        Some(v) => mem_list(v),
    }
}

fn mem_list(v: &[mem::ProcMem]) -> String {
    let total: u64 = v.iter().map(|p| p.bytes).sum();
    let parts: Vec<String> = v.iter().map(|p| format!("{} {}", p.name, mem::mib(p.bytes))).collect();
    if v.len() > 1 { format!("{}（{}）", mem::mib(total), parts.join(" ＋ ")) } else { mem::mib(total) }
}

fn cleanup_syake_files(ns: &str) {
    let mut dirs = vec![std::env::temp_dir()];
    if let Some(d) = std::env::var_os("LOCALAPPDATA") {
        dirs.push(PathBuf::from(d));
    }
    if let Some(d) = std::env::var_os("XDG_RUNTIME_DIR") {
        dirs.push(PathBuf::from(d));
    }
    for base in dirs {
        let Ok(rd) = std::fs::read_dir(&base) else { continue };
        for e in rd.flatten() {
            if !e.file_name().to_string_lossy().starts_with("syake-spike") {
                continue;
            }
            if let Ok(rd2) = std::fs::read_dir(e.path()) {
                for f in rd2.flatten() {
                    if f.file_name().to_string_lossy().starts_with(&format!("{ns}-")) {
                        let _ = std::fs::remove_file(f.path());
                    }
                }
            }
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let value = |f: &str| args.iter().position(|a| a == f).and_then(|i| args.get(i + 1)).cloned();
    let runs: usize = value("--runs").and_then(|v| v.parse().ok()).unwrap_or(10);
    let only: Option<Vec<String>> = value("--only").map(|v| v.split(',').map(|s| s.trim().to_string()).collect());
    let here = std::env::current_dir().unwrap();
    if !here.join("src/term.rs").exists() {
        eprintln!("editor-baseline のフォルダで実行すること");
        std::process::exit(2);
    }
    let data = here.join("data");
    let (small_lines, big_lines) = files::generate(&data).expect("ファイルを作れない");
    // helix の設定（既定は空）。--hx-config で差し替えて、設定による違いを見る
    let empty_config = match value("--hx-config") {
        Some(p) => PathBuf::from(p),
        None => {
            let p = data.join("empty-config.toml");
            std::fs::write(&p, "").unwrap();
            p
        }
    };
    std::fs::create_dir_all(data.join("xdg-config/helix")).unwrap();
    let ns = format!("ebl{}", std::process::id());

    let ov = editors::Overrides {
        vim: value("--vim").map(PathBuf::from),
        nvim: value("--nvim").map(PathBuf::from),
        hx: value("--hx").map(PathBuf::from),
        syake: value("--syake").map(PathBuf::from),
    };
    let mut notes = Vec::new();
    let mut eds = editors::discover(&here, &ov, &ns, &mut notes);
    if let Some(only) = &only {
        eds.retain(|e| {
            only.iter().any(|o| match o.as_str() {
                "vim" => e.kind == Kind::Vim,
                "neovim" | "nvim" => e.kind == Kind::Nvim,
                "helix" | "hx" => e.kind == Kind::Helix,
                "syake" => matches!(e.kind, Kind::SyakeCold | Kind::SyakeWarm),
                _ => false,
            })
        });
    }
    let out_path = value("--out")
        .map(PathBuf::from)
        .unwrap_or_else(|| here.join(format!("editor-baseline-result-{}.txt", std::env::consts::OS)));

    let mut ctx = Ctx { here: here.clone(), data: data.clone(), empty_config, ns: ns.clone(), queries: Default::default() };
    let _ = &ctx.here;
    let mut o = Out { text: String::new() };
    o.line("== editor-baseline スパイクの結果 ==");
    o.line(format!("OS: {} {}", std::env::consts::OS, std::env::consts::ARCH));
    o.line(format!(
        "端末: 疑似端末 {}x{}、{}",
        term::COLS,
        term::ROWS,
        if cfg!(windows) { "ConPTY、TERM なし".to_string() } else { format!("TERM={}", term::TERM) }
    ));
    o.line(format!("ファイル: small.rs {small_lines} 行、big.rs {big_lines} 行（Rust）"));
    o.line(format!("回数: 起動は各 {runs} 回（その前に 1 回、捨てる回）、キー入力 {KEYS} 回、ページ送り {PAGES} 回、末尾への移動 {JUMPS} 回"));
    o.line("");
    o.line("== 0. エディタ ==");
    for e in &eds {
        let size = std::fs::metadata(&e.program).map(|m| m.len()).unwrap_or(0);
        o.line(format!("  {}: {}（{}、実行ファイル {}）", e.name, e.version, e.program.display(), mem::mib(size)));
    }
    for n in &notes {
        o.line(format!("  注: {n}"));
    }
    o.line("  起動の引数: vim と neovim は --clean -n、helix は -c 空の設定（rust-analyzer を PATH から外す）");
    o.line("");

    // 1. 起動
    o.line("== 1. 起動（ミリ秒。中央値 [最小〜最大]。起動の開始から） ==");
    o.line("  最初の出力 / 本文が見えた / ハイライトされた（3 色以上）/ 出力が 300 ms 止まった、とメモリ（最後の回、1 秒待ってから）");
    for (fname, label) in [("small.rs", "small"), ("big.rs", "big")] {
        // --small / --big でファイルを差し替えられる（切り分け用）
        let file = value(&format!("--{label}")).map(PathBuf::from).unwrap_or_else(|| data.join(fname));
        for e in &eds {
            if e.kind == Kind::SyakeWarm {
                // バックエンドを起動しておく
                ctx.syake_kill(e);
                if let Ok(mut s) = ctx.spawn(e, &file) {
                    s.wait_for(Duration::from_secs(10), |sc| term::has_text(sc, MARKER));
                    s.wait_quiet(Duration::from_millis(300), Duration::from_secs(5));
                    ctx.finish(e, s);
                }
            }
            eprintln!("起動: {} {fname}", e.name);
            let r = startup(&mut ctx, e, &file, runs);
            let range = |st: &Stat| {
                let v = st.sorted();
                if v.is_empty() { "—".to_string() } else { format!("{} [{}〜{}]", st.med(), fmt_opt(v.first().copied()), fmt_opt(v.last().copied())) }
            };
            o.line(format!(
                "  {label:<5} {:<32} 最初 {} / 本文 {} / ハイライト {} / 静止 {}{}",
                e.name,
                range(&r.first),
                range(&r.text),
                range(&r.hl),
                range(&r.settle),
                if r.failures > 0 { format!("（失敗 {}）", r.failures) } else { String::new() }
            ));
            o.line(format!("        メモリ {}", mem_line(&r.mem)));
        }
        o.line("");
    }
    for e in &eds {
        if matches!(e.kind, Kind::SyakeCold | Kind::SyakeWarm) {
            ctx.syake_kill(e);
        }
    }

    // 2〜4. 操作
    o.line("== 2. 操作（big.rs。ミリ秒。送ってから） ==");
    o.line(format!("  キー入力: 1 行目の下に行を開いて {TYPE_CHAR} を {KEYS} 回。最初の出力 / 画面に出た / 出力が 30 ms 止まった"));
    o.line(format!("  ページ送り: 先頭から {PAGES} 回（vim、neovim、helix は C-f、syake は C-v）。画面が変わった / 出力が 50 ms 止まった"));
    o.line(format!("  末尾への移動: {JUMPS} 回（vim と neovim は G、helix は ge、syake は M->）。末尾が見えた / ハイライト / 出力が 100 ms 止まった"));
    o.line("  キー入力（small.rs。ファイルの大きさの影響を見る）");
    for e in &eds {
        if e.kind == Kind::SyakeWarm {
            continue;
        }
        eprintln!("キー入力: {} small.rs", e.name);
        match interactive(&mut ctx, e, &data.join("small.rs"), false) {
            Some(r) => o.line(format!(
                "    {:<12} 画面 {}{}",
                if e.kind == Kind::SyakeCold { "syake 骨格" } else { e.name },
                r.key_drawn.summary(),
                if r.key_missed > 0 { format!("（出なかった {}）", r.key_missed) } else { String::new() }
            )),
            None => o.line(format!("    {}: 失敗", e.name)),
        }
        if e.kind == Kind::SyakeCold {
            ctx.syake_kill(e);
        }
    }
    for e in &eds {
        if e.kind == Kind::SyakeWarm {
            continue; // 操作はバックエンドの有無で変わらない
        }
        eprintln!("操作: {}", e.name);
        let big = value("--big").map(PathBuf::from).unwrap_or_else(|| data.join("big.rs"));
        let Some(r) = interactive(&mut ctx, e, &big, true) else {
            o.line(format!("  {}: 失敗", e.name));
            continue;
        };
        o.line(format!("  {}", if e.kind == Kind::SyakeCold { "syake 骨格" } else { e.name }));
        o.line(format!("    キー入力   最初 {}", r.key_first.summary()));
        o.line(format!("               画面 {}", r.key_drawn.summary()));
        o.line(format!("               静止 {}{}", r.key_settle.summary(), if r.key_missed > 0 { format!("（出なかった {}）", r.key_missed) } else { String::new() }));
        o.line(format!("    ページ送り 画面 {}", r.page_drawn.summary()));
        o.line(format!("               静止 {}{}", r.page_settle.summary(), if r.page_missed > 0 { format!("（変わらなかった {}）", r.page_missed) } else { String::new() }));
        o.line(format!("    末尾へ     画面 {}", r.end_drawn.summary()));
        o.line(format!("               ハイライト {}", r.end_hl.summary()));
        o.line(format!("               静止 {}", r.end_settle.summary()));
        o.line(format!("    メモリ（操作の後） {}", mem_list(&r.mem)));
        if e.kind == Kind::SyakeCold {
            ctx.syake_kill(e);
        }
    }
    o.line("");

    // 5. 端末への問い合わせ
    o.line("== 3. 端末への問い合わせ（起動から終了までに送ってきたもの。測定の側で答えた） ==");
    for e in &eds {
        if let Some(q) = ctx.queries.get(e.name) {
            o.line(format!("  {}: {}", e.name, if q.is_empty() { "なし".into() } else { q.iter().cloned().collect::<Vec<_>>().join("、") }));
        }
    }
    o.line("");

    // 後始末: このスパイクの data を開いたままのバックエンドが残っていたら止める
    for e in &eds {
        if matches!(e.kind, Kind::SyakeCold | Kind::SyakeWarm) {
            ctx.syake_kill(e);
        }
    }
    let left = mem::kill_matching(&["syake-spike", "backend", &data.display().to_string()]);
    if !left.is_empty() {
        o.line(format!("注: 残っていたバックエンドを止めた（pid {left:?}）"));
    }
    cleanup_syake_files(&ns);
    std::fs::write(&out_path, &o.text).unwrap();
    println!("保存した: {}", out_path.display());
}
