//! ターミナルアダプタのシナリオを流し、結果を表示してファイルにも保存する。
//!
//! 使い方（端末のペインの中で）:
//!   cargo build --release
//!   target/release/term-adapter [--term wezterm|tmux|rex] [--out FILE] [--keep] [--no-focus]

use std::fs::{self, File};
use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use term_adapter::adapter::*;
use term_adapter::detect::{self, Kind};
use term_adapter::escape;
use term_adapter::send::{Op, SendPolicy, expected_bytes};

struct Report {
    file: Option<File>,
    pass: usize,
    fail: usize,
}

impl Report {
    fn line(&mut self, s: impl AsRef<str>) {
        println!("{}", s.as_ref());
        if let Some(f) = &mut self.file {
            let _ = writeln!(f, "{}", s.as_ref());
        }
    }
    fn mark(&mut self, ok: bool) -> &'static str {
        if ok {
            self.pass += 1;
            "○"
        } else {
            self.fail += 1;
            "×"
        }
    }
}

macro_rules! say {
    ($r:expr) => { $r.line("") };
    ($r:expr, $($t:tt)*) => { $r.line(format!($($t)*)) };
}

struct Opts {
    term: Option<Kind>,
    out: Option<PathBuf>,
    keep: bool,
    no_focus: bool,
}

fn parse_opts() -> Opts {
    let mut o = Opts { term: None, out: None, keep: false, no_focus: false };
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--term" => o.term = it.next().and_then(|s| Kind::parse(&s)),
            "--out" => o.out = it.next().map(PathBuf::from),
            "--keep" => o.keep = true,
            "--no-focus" => o.no_focus = true,
            other => {
                eprintln!("不明な引数: {other}");
                std::process::exit(2);
            }
        }
    }
    o
}

/// probe のログファイルを見張り、新しく届いたバイト列を取り出す。
struct Watch {
    path: PathBuf,
    pos: usize,
}

impl Watch {
    fn len(&self) -> usize {
        fs::metadata(&self.path).map(|m| m.len() as usize).unwrap_or(0)
    }

    /// `start` は送る直前の時刻。期待するバイト数が届いて 150 ms 増えなくなるか、
    /// 何か届いた後 500 ms 増えなくなるか、時間切れまで待つ。
    /// 返り値の時間は、最後のバイトが届いたのを見た時刻（start から）。
    fn take(&mut self, start: Instant, expect: usize, timeout: Duration) -> (Vec<u8>, Option<Duration>) {
        let mut last_len = self.pos;
        let mut last_change: Option<Instant> = None;
        loop {
            let len = self.len();
            if len != last_len {
                last_len = len;
                last_change = Some(Instant::now());
            }
            let got = last_len.saturating_sub(self.pos);
            let quiet = last_change.map(|t| t.elapsed()).unwrap_or_default();
            if got >= expect && quiet >= Duration::from_millis(150) {
                break;
            }
            if got > 0 && quiet >= Duration::from_millis(500) {
                break;
            }
            if start.elapsed() >= timeout {
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        let data = fs::read(&self.path).unwrap_or_default();
        let bytes = data[self.pos.min(data.len())..].to_vec();
        self.pos = data.len();
        (bytes, last_change.map(|t| t.duration_since(start)))
    }
}

fn ms(d: Duration) -> String {
    format!("{:.1} ms", d.as_secs_f64() * 1000.0)
}

fn newline_counts(s: &str) -> String {
    let crlf = s.matches("\r\n").count();
    let lf = s.matches('\n').count() - crlf;
    let cr = s.matches('\r').count() - crlf;
    format!("LF={lf} CR={cr} CRLF={crlf}")
}

/// 期待値と比べる。改行の形だけ違うものは別に扱う。
fn compare(expected: &str, got: &[u8]) -> (bool, String) {
    let g = String::from_utf8_lossy(got);
    if g == expected {
        return (true, "一致".into());
    }
    let norm = |s: &str| s.replace("\r\n", "\r").replace('\n', "\r");
    if norm(&g) == norm(expected) {
        return (
            true,
            format!("改行の形だけ違う（期待 {} / 受信 {}）", newline_counts(expected), newline_counts(&g)),
        );
    }
    let mut why = Vec::new();
    match (expected.contains(PASTE_START), g.contains(PASTE_START)) {
        (true, false) => why.push("マーカーが無い"),
        (false, true) => why.push("マーカーが付いた"),
        _ => {}
    }
    let first = expected
        .bytes()
        .zip(got.iter())
        .position(|(a, b)| a != *b)
        .unwrap_or(expected.len().min(got.len()));
    why.push("");
    (
        false,
        format!(
            "不一致（{}{} バイト目から違う。期待 {} B、受信 {} B）",
            why.iter().filter(|w| !w.is_empty()).map(|w| format!("{w}、")).collect::<String>(),
            first,
            expected.len(),
            got.len()
        ),
    )
}

fn run_ops(ad: &dyn TermAdapter, pane: &str, ops: &[Op]) -> Result<Duration> {
    let t = Instant::now();
    for op in ops {
        match op {
            Op::Send(text, how) => ad.send(pane, text, *how)?,
            Op::Sleep(d) => std::thread::sleep(*d),
        }
    }
    Ok(t.elapsed())
}

fn wait_screen(ad: &dyn TermAdapter, pane: &str, timeout: Duration, pred: impl Fn(&str) -> bool) -> Option<Duration> {
    let t = Instant::now();
    while t.elapsed() < timeout {
        if let Ok(s) = ad.get_text(pane, Lines::Screen) {
            if pred(&s) {
                return Some(t.elapsed());
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    None
}

fn last_mode_line(screen: &str) -> Option<&str> {
    screen.lines().rev().map(|l| l.trim_end()).find(|l| l.starts_with("MODE bracketed="))
}

fn today() -> String {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let days = (secs / 86400) as i64;
    // civil_from_days（UTC）
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02}")
}

fn large_text() -> String {
    let mut s = String::new();
    let mut i = 0;
    while s.len() < 64 * 1024 {
        i += 1;
        s.push_str(&format!("{i:05} 日本語の行 ABCDEFGHIJKLMNOPQRSTUVWXYZ abcdefghijklmnopqrstuvwxyz 0123456789\n"));
    }
    s
}

struct Case {
    name: &'static str,
    ops: Vec<Op>,
    /// その時点でアプリがブラケットペーストを有効にしているか
    bracketed: bool,
    timeout: Duration,
}

fn main() {
    let opts = parse_opts();
    let env = detect::current_env();
    let cands = detect::candidates(&env);
    let kind = opts.term.or_else(|| cands.first().map(|c| c.kind));
    let Some(kind) = kind else {
        eprintln!("WezTerm / tmux / Rex のペインの中で実行してください（--term で指定もできます）");
        std::process::exit(2);
    };
    let ad = kind.make();
    let ad: &dyn TermAdapter = ad.as_ref();

    let out_path = opts
        .out
        .clone()
        .unwrap_or_else(|| PathBuf::from(format!("term-adapter-result-{}.txt", ad.name())));
    let mut r = Report { file: File::create(&out_path).ok(), pass: 0, fail: 0 };

    say!(r, "# term-adapter スパイクの結果");
    say!(r, "日付（UTC）: {}", today());
    say!(r, "OS: {} / {}", std::env::consts::OS, std::env::consts::ARCH);
    say!(r, "アダプタ: {}（{}）", ad.name(), ad.version().unwrap_or_else(|| "バージョン不明".into()));
    say!(r);

    // ---------------------------------------------------------------- 1
    say!(r, "== 1. 検出 ==");
    for k in ["TERM_PROGRAM", "TERM_PROGRAM_VERSION", "WEZTERM_PANE", "TMUX_PANE", "REX_BLOCK"] {
        say!(r, "  {k} = {}", env.get(k).map(|s| s.as_str()).unwrap_or("(なし)"));
    }
    for k in ["WEZTERM_UNIX_SOCKET", "WEZTERM_EXECUTABLE", "TMUX"] {
        say!(r, "  {k} = {}", if env.contains_key(k) { "(あり)" } else { "(なし)" });
    }
    for (i, c) in cands.iter().enumerate() {
        say!(r, "  候補 {}: {:?} pane={}（{}）", i + 1, c.kind, c.pane, c.reason);
    }
    let caps = ad.caps();
    say!(r, "  採用: {}{}", ad.name(), if opts.term.is_some() { "（--term で指定）" } else { "" });
    say!(r, "  機能: {caps:?}");
    let Some(me) = ad.self_pane() else {
        say!(r, "  自分のペインが分からない（環境変数が無い）。終了");
        std::process::exit(2);
    };
    say!(r, "  自分のペイン: {me}");
    say!(r);

    // ---------------------------------------------------------------- 2
    say!(r, "== 2. ペインの一覧 ==");
    match ad.list_panes() {
        Ok(panes) => {
            let found = panes.iter().any(|p| p.id == me);
            let ok = r.mark(found);
            say!(r, "[{ok}] 一覧に自分のペインがある（{} 個のペイン）", panes.len());
            for p in &panes {
                say!(
                    r,
                    "    {}{} active={:?} size={:?} title={:?} {}",
                    p.id,
                    if p.id == me { "（自分）" } else { "" },
                    p.is_active,
                    p.size,
                    p.title.as_deref().unwrap_or(""),
                    p.extra.as_deref().unwrap_or("")
                );
            }
        }
        Err(e) => {
            let ok = r.mark(false);
            say!(r, "[{ok}] 一覧を取れない: {e}");
        }
    }
    say!(r);

    // ---------------------------------------------------------------- 3
    say!(r, "== 3. 分割して受け手（probe）を起動 ==");
    let exe = std::env::current_exe().expect("current_exe");
    let probe = exe.with_file_name(format!("probe{}", std::env::consts::EXE_SUFFIX));
    if !probe.exists() {
        say!(r, "  {} が無い。先に cargo build --release を実行してください", probe.display());
        std::process::exit(2);
    }
    let log_path = std::env::temp_dir().join(format!("syake-term-adapter-{}.log", std::process::id()));
    let _ = File::create(&log_path);
    let prog = vec![probe.display().to_string(), log_path.display().to_string()];
    let cwd = std::env::current_dir().ok();
    let t = Instant::now();
    let split = ad.split(&SplitReq {
        from: &me,
        dir: Dir::Right,
        percent: 40,
        cwd: cwd.as_deref(),
        prog: &prog,
        focus: false,
    });
    let pane = match split {
        Ok(id) => {
            let ok = r.mark(true);
            say!(r, "[{ok}] 分割: 新しいペイン {id}（{}）", ms(t.elapsed()));
            id
        }
        Err(e) => {
            let ok = r.mark(false);
            say!(r, "[{ok}] 分割できない: {e}");
            std::process::exit(1);
        }
    };
    for n in ad.take_notes() {
        say!(r, "    補足: {n}");
    }
    let ready = wait_screen(ad, &pane, Duration::from_secs(15), |s| s.contains("PROBE-READY"));
    let since_split = t.elapsed();
    let ok = r.mark(ready.is_some());
    say!(
        r,
        "[{ok}] probe の起動を get-text で確認（分割から {}）",
        if ready.is_some() { ms(since_split) } else { "15 秒で現れず".into() }
    );
    if ready.is_none() {
        if let Ok(s) = ad.get_text(&pane, Lines::Screen) {
            say!(r, "    画面: {}", escape(s.as_bytes(), 300));
        }
    }
    if let Ok(panes) = ad.list_panes() {
        let mine = panes.iter().find(|p| p.id == me).and_then(|p| p.is_active);
        let theirs = panes.iter().find(|p| p.id == pane).and_then(|p| p.is_active);
        say!(r, "    分割後のアクティブ: 自分={mine:?} probe={theirs:?}（focus=false で分割）");
        let by_title: Vec<&PaneInfo> = panes
            .iter()
            .filter(|p| p.title.as_deref().is_some_and(|t| t.contains("syake-probe")))
            .collect();
        let ok = r.mark(by_title.len() == 1 && by_title[0].id == pane);
        say!(
            r,
            "[{ok}] タイトル（OSC 0/2）で probe のペインを探せる: {:?}",
            by_title.iter().map(|p| p.id.as_str()).collect::<Vec<_>>()
        );
        if let Some(p) = panes.iter().find(|p| p.id == pane) {
            say!(r, "    probe: size={:?} cwd={:?} {}", p.size, p.cwd, p.extra.as_deref().unwrap_or(""));
        }
    }
    say!(r);

    // ---------------------------------------------------------------- 4
    say!(r, "== 4. 読み取り（get-text） ==");
    match ad.get_text(&pane, Lines::Screen) {
        Ok(screen) => {
            for want in [
                "GT-ASCII: hello world",
                "GT-JA: 日本語のテキスト",
                "GT-AMB: ─│○※",
                "GT-EMOJI: 🍣🍺",
                "GT-COLOR: red bold-green",
            ] {
                let hit = screen.lines().any(|l| l.trim_end() == want);
                let ok = r.mark(hit);
                say!(r, "[{ok}] 画面に「{want}」がある");
                if !hit {
                    let near = screen.lines().find(|l| l.starts_with(&want[..want.find(':').unwrap_or(0)]));
                    say!(r, "    実際: {:?}", near.map(|l| escape(l.as_bytes(), 120)));
                }
            }
            let full = format!("GT-WRAP:{}:END", "0123456789".repeat(30));
            let joined = screen.lines().any(|l| l.trim_end() == full);
            let pieces: Vec<&str> = screen
                .lines()
                .skip_while(|l| !l.starts_with("GT-WRAP:"))
                .take_while(|l| !l.starts_with("PROBE-READY"))
                .collect();
            let concat: String = pieces.iter().map(|l| l.trim_end()).collect();
            say!(
                r,
                "    折り返し（310 文字の行）: {}",
                if joined {
                    "1 行に繋いで返す".to_string()
                } else if concat == full {
                    format!("画面の行ごとに分けて返す（{} 行。繋げば元に戻る）", pieces.len())
                } else {
                    format!("元に戻せない（{} 行）", pieces.len())
                }
            );
        }
        Err(e) => {
            let ok = r.mark(false);
            say!(r, "[{ok}] 画面を読めない: {e}");
        }
    }
    let t = Instant::now();
    match ad.get_text(&pane, Lines::Last(600)) {
        Ok(text) => {
            let el = t.elapsed();
            let mut seen = vec![false; 501];
            for l in text.lines() {
                if let Some(n) = l.strip_prefix("SB-").and_then(|s| s.get(..4)).and_then(|s| s.parse::<usize>().ok()) {
                    if n <= 500 {
                        seen[n] = true;
                    }
                }
            }
            let count = seen.iter().filter(|b| **b).count();
            let ok = r.mark(count == 500);
            say!(
                r,
                "[{ok}] スクロールバックを含めて読める: SB 行 {count}/500（{} 行、{} B、{}）",
                text.lines().count(),
                text.len(),
                ms(el)
            );
        }
        Err(e) => {
            let ok = r.mark(false);
            say!(r, "[{ok}] スクロールバックを読めない: {e}");
        }
    }
    say!(r);

    // ---------------------------------------------------------------- 5
    say!(r, "== 5. 送信（send-text） ==");
    say!(r, "  形式: [判定] 名前  送ったバイト数  コマンドの時間  到着までの時間  比較");
    let mut watch = Watch { path: log_path.clone(), pos: 0 };
    let big = large_text();
    let p = |s: &str| vec![Op::Send(s.to_string(), Delivery::Paste)];
    let k = |s: &str| vec![Op::Send(s.to_string(), Delivery::Raw)];
    let short = Duration::from_secs(5);
    let cases = vec![
        Case { name: "raw-ascii", ops: k("hello\r"), bracketed: true, timeout: short },
        Case { name: "raw-ja", ops: k("日本語テキスト🍣─│\r"), bracketed: true, timeout: short },
        Case { name: "raw-ctrl", ops: k("\x03\x07\t\x1b[A"), bracketed: true, timeout: short },
        Case { name: "paste-1line", ops: p("echo こんにちは"), bracketed: true, timeout: short },
        Case { name: "paste-ml", ops: p("line1\nline2\nline3\n"), bracketed: true, timeout: short },
        Case { name: "paste-crlf", ops: p("a\r\nb\r\n"), bracketed: true, timeout: short },
        Case { name: "paste-tab", ops: p("col1\tcol2\tcol3"), bracketed: true, timeout: short },
        Case {
            name: "policy-agent",
            ops: SendPolicy::agent().plan("@src/main.rs#L10-20 この関数を見て\n"),
            bracketed: true,
            timeout: short,
        },
        Case {
            name: "policy-sqlplus",
            ops: SendPolicy::sqlplus().plan("begin\n  null;\nend;\n"),
            bracketed: true,
            timeout: short,
        },
        Case { name: "paste-64KiB", ops: p(&big), bracketed: true, timeout: Duration::from_secs(30) },
        Case { name: "raw-64KiB", ops: k(&big), bracketed: true, timeout: Duration::from_secs(30) },
    ];
    for c in &cases {
        let expected = expected_bytes(&c.ops, c.bracketed);
        send_case(&mut r, ad, &pane, &mut watch, c.name, &c.ops, &expected, c.timeout);
    }

    // 貼り付けの中の終了マーカー（そのまま送ったとき、端末がどう扱うか）
    let inject = "safe\x1b[201~INJECTED\r";
    let start = Instant::now();
    match ad.send(&pane, inject, Delivery::Paste) {
        Ok(()) => {
            let (got, arrival) = watch.take(start, inject.len() + 12, short);
            let g = String::from_utf8_lossy(&got);
            let ends = g.matches(PASTE_END).count();
            say!(
                r,
                "[—] paste-inject  {} B  到着 {}  終了マーカー {} 個: {}",
                inject.len(),
                arrival.map(ms).unwrap_or_else(|| "-".into()),
                ends,
                if ends >= 2 {
                    "内側のマーカーがそのまま届く（端末は取り除かない。送る側で取り除く必要がある）"
                } else {
                    "内側のマーカーは端末が取り除いた（または変えた）"
                }
            );
            say!(r, "    受信: {}", escape(&got, 120));
        }
        Err(e) => {
            let ok = r.mark(false);
            say!(r, "[{ok}] paste-inject  送れない: {e}");
        }
    }
    // 送る側で取り除く（SendPolicy::shell）
    let ops = SendPolicy::shell().plan(inject);
    let expected = expected_bytes(&ops, true);
    send_case(&mut r, ad, &pane, &mut watch, "policy-shell(inject を除去)", &ops, &expected, short);

    // アプリがブラケットペーストを無効にしているとき
    let _ = ad.send(&pane, "\x1d", Delivery::Raw);
    let _ = watch.take(Instant::now(), 1, short);
    let off = wait_screen(ad, &pane, short, |s| last_mode_line(s) == Some("MODE bracketed=off"));
    say!(r, "  （probe がブラケットペーストを無効にした。画面で確認: {}）", off.map(ms).unwrap_or_else(|| "確認できず".into()));
    let ops = p("x\ny");
    send_case(&mut r, ad, &pane, &mut watch, "paste-mode-off", &ops, &expected_bytes(&ops, false), short);
    let _ = ad.send(&pane, "\x1d", Delivery::Raw);
    let _ = watch.take(Instant::now(), 1, short);
    let on = wait_screen(ad, &pane, short, |s| last_mode_line(s) == Some("MODE bracketed=on"));
    say!(r, "  （probe がブラケットペーストを有効に戻した。画面で確認: {}）", on.map(ms).unwrap_or_else(|| "確認できず".into()));
    let ops = p("z");
    send_case(&mut r, ad, &pane, &mut watch, "paste-mode-on", &ops, &expected_bytes(&ops, true), short);
    say!(r);

    // ---------------------------------------------------------------- 6
    say!(r, "== 6. フォーカス ==");
    if opts.no_focus {
        say!(r, "  --no-focus のため省略");
    } else {
        let t = Instant::now();
        let a = ad.focus(&pane);
        let el = t.elapsed();
        let active = ad.list_panes().ok().and_then(|ps| ps.into_iter().find(|p| p.id == pane)?.is_active);
        let ok = r.mark(a.is_ok() && active != Some(false));
        say!(r, "[{ok}] probe にフォーカス（{}）: 結果={:?} 一覧の active={active:?}", ms(el), a.err().map(|e| e.to_string()));
        let t = Instant::now();
        let b = ad.focus(&me);
        let el = t.elapsed();
        let active = ad.list_panes().ok().and_then(|ps| ps.into_iter().find(|p| p.id == me)?.is_active);
        let ok = r.mark(b.is_ok() && active != Some(false));
        say!(r, "[{ok}] 自分に戻す（{}）: 結果={:?} 一覧の active={active:?}", ms(el), b.err().map(|e| e.to_string()));
    }
    say!(r);

    // ---------------------------------------------------------------- 7
    say!(r, "== 7. 呼び出しの時間（各 10 回） ==");
    ad.clear_times();
    let mut arrivals = Vec::new();
    for _ in 0..10 {
        let _ = ad.list_panes();
        let _ = ad.get_text(&pane, Lines::Screen);
        let start = Instant::now();
        if ad.send(&pane, ".", Delivery::Raw).is_ok() {
            if let (_, Some(a)) = watch.take(start, 1, short) {
                arrivals.push(a);
            }
        }
    }
    for (op, ds) in ad.times() {
        say!(r, "  {op:<22} {}", stats(&ds));
    }
    say!(r, "  {:<22} {}", "send→到着", stats(&arrivals));
    say!(r);

    // ---------------------------------------------------------------- 8
    say!(r, "== 8. 後始末と、無くなったペインへの送信 ==");
    if opts.keep {
        say!(r, "  --keep のため probe のペイン {pane} を残す。ログ: {}", log_path.display());
    } else {
        let k = ad.kill(&pane);
        let ok = r.mark(k.is_ok());
        say!(r, "[{ok}] probe のペインを閉じる: {:?}", k.err().map(|e| e.to_string()));
        std::thread::sleep(Duration::from_millis(300));
        let gone = ad.list_panes().map(|ps| !ps.iter().any(|p| p.id == pane));
        let ok = r.mark(gone.as_ref().is_ok_and(|g| *g));
        say!(r, "[{ok}] 一覧から消えた: {gone:?}");
        let t = Instant::now();
        match ad.send(&pane, "x", Delivery::Raw) {
            Ok(()) => {
                let ok = r.mark(false);
                say!(r, "[{ok}] 無くなったペインへの送信がエラーにならない（{}）", ms(t.elapsed()));
            }
            Err(e) => {
                let ok = r.mark(true);
                say!(r, "[{ok}] 無くなったペインへの送信はエラー（{}）: {}", ms(t.elapsed()), escape(e.to_string().as_bytes(), 160));
            }
        }
        let _ = fs::remove_file(&log_path);
    }
    say!(r);
    say!(r, "== まとめ: ○ {} / × {} ==", r.pass, r.fail);
    say!(r, "結果を {} に保存しました", out_path.display());
    std::process::exit(if r.fail == 0 { 0 } else { 1 });
}

#[allow(clippy::too_many_arguments)]
fn send_case(
    r: &mut Report,
    ad: &dyn TermAdapter,
    pane: &str,
    watch: &mut Watch,
    name: &str,
    ops: &[Op],
    expected: &str,
    timeout: Duration,
) {
    let sent: usize = ops.iter().map(|o| if let Op::Send(t, _) = o { t.len() } else { 0 }).sum();
    let start = Instant::now();
    match run_ops(ad, pane, ops) {
        Ok(cmd) => {
            let (got, arrival) = watch.take(start, expected.len(), timeout);
            let (pass, how) = compare(expected, &got);
            let ok = r.mark(pass);
            say!(
                r,
                "[{ok}] {name:<14} {sent:>6} B  {:>9}  {:>9}  {how}",
                ms(cmd),
                arrival.map(ms).unwrap_or_else(|| "-".into())
            );
            if how != "一致" {
                say!(r, "    期待: {}", escape(expected.as_bytes(), 120));
                say!(r, "    受信: {}", escape(&got, 120));
            }
            let mut notes = ad.take_notes();
            notes.dedup();
            for n in notes {
                say!(r, "    補足: {n}");
            }
        }
        Err(e) => {
            let ok = r.mark(false);
            say!(r, "[{ok}] {name:<14} 送れない: {e}");
        }
    }
}

fn stats(ds: &[Duration]) -> String {
    if ds.is_empty() {
        return "-".into();
    }
    let mut v: Vec<Duration> = ds.to_vec();
    v.sort();
    let med = v[v.len() / 2];
    let p90 = v[((v.len() - 1) as f64 * 0.9).round() as usize];
    format!("n={:<3} 中央値 {:>9}  p90 {:>9}  最大 {:>9}", v.len(), ms(med), ms(p90), ms(*v.last().unwrap()))
}
