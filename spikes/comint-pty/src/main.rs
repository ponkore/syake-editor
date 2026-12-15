//! comint のスパイク: シェルを PTY ＋ libghostty-vt で動かし、決まった手順のコマンドを送って結果を Markdown で出す。
//!
//! 使い方:
//!   cargo run --release                         # この OS の既定のシェルを、統合あり・そのままの両方で
//!   cargo run --release -- pwsh nyagos cmd      # シェルを指定
//!   cargo run --release -- --integrated-only    # 統合ありだけ
//!   cargo run --release -- --system-conpty      # Windows: OS 同梱の ConPTY を使う
//!   cargo run --release -- --interactive pwsh   # 手で試す（:c で Ctrl-C、:b でブロック一覧、:s で画面、:q で終了）

use std::io::BufRead;
use std::time::{Duration, Instant};

use comint_pty::session::Session;
use comint_pty::shells::ShellSpec;
use comint_pty::transcript::{self, Block, Mark};

const COLS: u16 = 100;
const ROWS: u16 = 30;
/// OSC 133 が無いとき、出力がこの時間止まったらコマンドが終わったとみなす
const QUIET: Duration = Duration::from_millis(400);

struct Step {
    elapsed: Duration,
    exit: Option<Option<i32>>,
    heuristic: String,
    block: Option<Block>,
    timed_out: bool,
}

fn mark(s: &Session) -> Mark {
    s.mark()
}

/// OSC 133 が無いときの手がかり（emacs の comint-prompt-regexp に相当するもの）。起動直後のプロンプトから決める
struct Ctx {
    /// カーソルのある行の、カーソルより左の文字列（プロンプトの最後の行）
    sig: String,
    /// プロンプトの行数（starship などの 2 行のプロンプトなら 2）
    prompt_lines: usize,
}

/// 1 行送って、終わるまで待つ
fn run_cmd(s: &Session, spec: &ShellSpec, ctx: &Ctx, cmd: &str, timeout: Duration) -> Step {
    let before = mark(s);
    let ends0 = s.command_end_count();
    let t0 = Instant::now();
    s.send_line(cmd);
    let (exit, elapsed, timed_out) = if spec.integrated {
        let e = s.wait_command_end(ends0, timeout);
        let el = t0.elapsed();
        s.wait_idle(Duration::from_millis(150), Duration::from_secs(3));
        (e.clone(), el, e.is_none())
    } else {
        // 出力が止まり、カーソルの行が起動時と同じプロンプトになるまで待つ
        let ok = s.wait_until(timeout, |s| s.idle_for(QUIET) && { let m = s.mark(); m.row > before.row && m.prompt == ctx.sig });
        let last = s.with_state(|st| st.last_output);
        (None, last.saturating_duration_since(t0), !ok)
    };
    let mut after = mark(s);
    // 複数行のプロンプトなら、プロンプトの最初の行より前までを出力とする
    after.row = after.row.saturating_sub(ctx.prompt_lines - 1);
    let rows = s.rows();
    let heuristic = transcript::output_between(&rows, &before, &after);
    let block = transcript::blocks(&rows).into_iter().rev().find(|b| b.input.trim() == cmd.trim() || b.input.contains(cmd));
    Step { elapsed, exit, heuristic, block, timed_out }
}

struct Report {
    rows: Vec<(String, &'static str, String)>,
}

impl Report {
    fn add(&mut self, item: impl Into<String>, ok: Option<bool>, detail: impl Into<String>) {
        let v = match ok {
            Some(true) => "○",
            Some(false) => "×",
            None => "－",
        };
        self.rows.push((item.into(), v, detail.into()));
    }
}

fn ms(d: Duration) -> String {
    format!("{:.0} ms", d.as_secs_f64() * 1e3)
}

fn short(s: &str, n: usize) -> String {
    let one = s.replace('\n', "⏎").replace('|', "\\|");
    if one.chars().count() > n { format!("{}…", one.chars().take(n).collect::<String>()) } else { one }
}

/// 出力の確かめ: OSC 133 のブロックと、カーソルの位置による推定の両方
fn check_output(r: &mut Report, spec: &ShellSpec, label: &str, step: &Step, expect: &str) {
    if spec.integrated {
        match &step.block {
            Some(b) => r.add(
                format!("{label}（OSC 133）"),
                Some(b.output == expect),
                format!("入力 `{}` → 出力 `{}`", short(&b.input, 40), short(&b.output, 60)),
            ),
            None => r.add(format!("{label}（OSC 133）"), Some(false), "入力が一致するブロックが無い"),
        }
    }
    r.add(
        format!("{label}（カーソル位置で推定）"),
        Some(step.heuristic == expect),
        format!("出力 `{}`{}", short(&step.heuristic, 60), if step.timed_out { "（時間切れ）" } else { "" }),
    );
}

fn scenario(spec: &ShellSpec) -> String {
    let mut out = String::new();
    let mode = if spec.integrated { "統合あり（OSC 133 を出す設定）" } else { "そのまま（ふだんの設定）" };
    out += &format!("### {} — {}\n\n", spec.name, mode);
    let argv: Vec<String> = spec.argv.iter().map(|a| a.to_string_lossy().into_owned()).collect();
    out += &format!("- 起動: `{}`\n", argv.join(" "));
    let t0 = Instant::now();
    let mut s = match Session::spawn(spec, COLS, ROWS) {
        Ok(s) => s,
        Err(e) => {
            out += &format!("- **起動できない**: {e}\n\n");
            return out;
        }
    };
    out += &format!("- PTY: {}\n", s.pty_kind);
    for w in &s.warnings {
        out += &format!("- 注意: {w}\n");
    }
    // 最初の出力を待ってから、出力が止まるまで待つ
    // ConPTY は起動直後に端末の設定の列を送ってくるので、「何か届いた」だけでは足りない。
    // カーソルの左に文字が出て（プロンプトが出て）、出力が止まるまで待つ
    let started = s.wait_until(Duration::from_secs(15), |s| {
        s.idle_for(Duration::from_millis(600)) && !s.mark().prompt.trim().is_empty()
    });
    if s.exited() {
        out += &format!("- **シェルがすぐに終了した**\n\n```text\n{}\n```\n\n", s.transcript_text());
        return out;
    }
    let startup = t0.elapsed().saturating_sub(Duration::from_millis(600));
    let mut r = Report { rows: Vec::new() };
    let first = mark(&s);
    // プロンプトの行数: OSC 133 が無いときは、空の行を 1 回送り、次のプロンプトまでの行数で測る
    // （起動時の画面から数えると、直前のバナーなどを数えてしまう）
    let mut prompt_lines = 1;
    if !spec.integrated {
        s.send(b"\r");
        let sig = first.prompt.clone();
        if s.wait_until(Duration::from_secs(10), |s| s.idle_for(QUIET) && { let m = s.mark(); m.row > first.row && m.prompt == sig }) {
            prompt_lines = (mark(&s).row - first.row).clamp(1, 6);
        }
    }
    let ctx = Ctx { sig: first.prompt.clone(), prompt_lines };
    if !spec.integrated {
        out += &format!("- OSC 133 が無いときの手がかり: プロンプトの最後の行 `{}`、プロンプトの行数 {}\n", first.prompt, prompt_lines);
    }
    r.add("起動して最初のプロンプトが出る", Some(started && !first.prompt.trim().is_empty()), format!("約 {}、プロンプト `{}`", ms(startup), short(&first.prompt, 40)));

    let c = &spec.cmds;
    let long = Duration::from_secs(20);

    let st = run_cmd(&s, spec, &ctx, &c.echo_ascii.0, long);
    check_output(&mut r, spec, "ASCII の出力", &st, &c.echo_ascii.1);
    let marks = transcript::has_semantic_marks(&s.rows());
    r.add("OSC 133 の印が画面にある", if spec.integrated { Some(marks) } else { None }, if marks { "あり" } else { "なし" });

    let st = run_cmd(&s, spec, &ctx, &c.echo_japanese.0, long);
    check_output(&mut r, spec, "日本語の入力と出力", &st, &c.echo_japanese.1);

    let st = run_cmd(&s, spec, &ctx, &c.echo_ambiguous.0, long);
    check_output(&mut r, spec, "曖昧幅の文字の出力", &st, &c.echo_ambiguous.1);
    // 出力の行で、各文字が何桁目に置かれたか（libghostty-vt は曖昧幅を 1 桁で数える）
    let cells = s.with_term(transcript::viewport_cells);
    let row = cells.iter().filter(|c| c.2 == '①').map(|c| c.0).max();
    if let Some(y) = row {
        let xs: Vec<String> = cells
            .iter()
            .filter(|c| c.0 == y && "①★※─○".contains(c.2))
            .map(|c| format!("{}@{}", c.2, c.1))
            .collect();
        let cols: Vec<u16> = cells.iter().filter(|c| c.0 == y && "①★※─○".contains(c.2)).map(|c| c.1).collect();
        let consecutive = cols.len() == 5 && cols.windows(2).all(|w| w[1] == w[0] + 1);
        r.add("曖昧幅の文字が 1 桁ずつ並ぶ", Some(consecutive), xs.join(" "));
    } else {
        r.add("曖昧幅の文字が 1 桁ずつ並ぶ", Some(false), "画面に見つからない");
    }

    if let Some(cmd) = &c.color {
        run_cmd(&s, spec, &ctx, cmd, long);
        let cells = s.with_term(transcript::viewport_cells);
        let mut found = None;
        for (i, w) in cells.windows(3).enumerate() {
            if w[0].2 == 'R' && w[1].2 == 'E' && w[2].2 == 'D' && w[0].0 == w[2].0 {
                // 入力の行のエコーにも RED がある。いちばん下（出力）を取る
                found = Some((i, w[0].3));
            }
        }
        match found {
            Some((_, Some((r_, g, b)))) => r.add("色（SGR）が端末に残る", Some(r_ > g && r_ > b), format!("前景色 rgb({r_},{g},{b})")),
            Some((_, None)) => r.add("色（SGR）が端末に残る", Some(false), "前景色が既定のまま"),
            None => r.add("色（SGR）が端末に残る", Some(false), "画面に見つからない"),
        }
    } else {
        r.add("色（SGR）が端末に残る", None, "このシェルでは簡単に色を出せないので省略");
    }

    let st = run_cmd(&s, spec, &ctx, &c.long_line.0, long);
    check_output(&mut r, spec, "端末の幅を超える行（折り返しをつなぐ）", &st, &c.long_line.1);

    let st = run_cmd(&s, spec, &ctx, &c.fail, long);
    if spec.reports_exit_code {
        r.add("終了コードを受け取る（OSC 133;D）", Some(st.exit == Some(Some(3))), format!("{:?}", st.exit.flatten()));
    } else {
        r.add("終了コードを受け取る（OSC 133;D）", None, format!("このシェルのプロンプトでは知らせられない（受け取った値: {:?}）", st.exit.flatten()));
    }

    let st = run_cmd(&s, spec, &ctx, &c.many_lines, Duration::from_secs(60));
    let count = |t: &str| t.lines().count();
    let summarize = |t: &str| {
        let lines: Vec<&str> = t.lines().collect();
        format!("{} 行（最初 `{}`、最後 `{}`）", lines.len(), lines.first().unwrap_or(&""), lines.last().unwrap_or(&""))
    };
    if spec.integrated {
        let b = st.block.as_ref().map(|b| b.output.as_str()).unwrap_or("");
        r.add("3000 行の出力（OSC 133）", Some(count(b) == 3000), format!("{}、{}", summarize(b), ms(st.elapsed)));
    }
    r.add("3000 行の出力（カーソル位置で推定）", Some(count(&st.heuristic) == 3000), format!("{}、{}", summarize(&st.heuristic), ms(st.elapsed)));

    // Ctrl-C
    let before = mark(&s);
    let ends0 = s.command_end_count();
    s.send_line(&c.sleep);
    std::thread::sleep(Duration::from_millis(1500));
    let t = Instant::now();
    s.interrupt();
    let back = if spec.integrated {
        s.wait_command_end(ends0, Duration::from_secs(10)).is_some()
    } else {
        s.wait_until(Duration::from_secs(10), |s| s.idle_for(QUIET) && { let m = s.mark(); m.row > before.row && m.prompt == ctx.sig })
    };
    let lat = if spec.integrated { t.elapsed() } else { t.elapsed().saturating_sub(QUIET) };
    s.wait_idle(Duration::from_millis(200), Duration::from_secs(3));
    let st = run_cmd(&s, spec, &ctx, "echo alive", long);
    let alive = st.heuristic == "alive" || st.block.as_ref().is_some_and(|b| b.output == "alive");
    r.add(
        "Ctrl-C で実行中のコマンドが止まり、プロンプトに戻る",
        Some(back && alive),
        format!("`{}` に Ctrl-C → {}{}", c.sleep, if back { format!("約 {} で戻った", ms(lat)) } else { "戻らない".into() }, if alive { "、その後も使える" } else { "、その後の echo が失敗" }),
    );

    // 入力履歴（comint 側で持つ）: OSC 133 のブロックの入力の一覧
    if spec.integrated {
        let inputs: Vec<String> = transcript::blocks(&s.rows()).into_iter().map(|b| b.input).filter(|i| !i.is_empty()).collect();
        // 送ったコマンドの数: echo 3 つ、色、長い行、失敗、3000 行、sleep、echo alive
        let expect = 8 + c.color.is_some() as usize;
        r.add(
            "入力履歴（ブロックの入力の一覧）",
            Some(inputs.len() >= expect),
            format!("{} 件: {}", inputs.len(), inputs.iter().map(|i| format!("`{}`", short(i, 20))).collect::<Vec<_>>().join(", ")),
        );
    }

    // 終了
    s.send_line(&c.exit);
    let exited = s.wait_until(Duration::from_secs(5), |s| s.exited());
    r.add("exit でシェルが終わる", Some(exited), "");
    let (committed, lost, ctime) = s.with_vt(|v| (v.committer.rows.len(), v.committer.lost, v.committer.time));
    r.add(
        "確定した行をエディタ側へ写す（スクロールバックの上限を超えても失わない）",
        Some(lost == 0),
        format!("写した行 {committed}、取りこぼし {lost} 回、写すのにかかった時間の合計 {}", ms(ctime)),
    );

    out += "\n| 項目 | 結果 | 詳細 |\n|---|:-:|---|\n";
    for (item, v, d) in &r.rows {
        out += &format!("| {item} | {v} | {d} |\n");
    }
    let ok = r.rows.iter().filter(|x| x.1 == "○").count();
    let ng = r.rows.iter().filter(|x| x.1 == "×").count();
    out += &format!("\n○ {ok} / × {ng}\n\n");
    let text = s.transcript_text();
    let tail: Vec<&str> = text.lines().filter(|l| !l.trim().chars().all(|c| c.is_ascii_digit())).collect();
    out += "<details><summary>画面の全文（数字だけの行は省略）</summary>\n\n```text\n";
    out += &tail.join("\n");
    out += "\n```\n\n</details>\n\n";
    s.close();
    out
}

fn interactive(spec: &ShellSpec) {
    let s = Session::spawn(spec, COLS, ROWS).expect("起動できない");
    eprintln!("PTY: {}。:c で Ctrl-C、:b でブロック一覧、:s で画面、:q で終了", s.pty_kind);
    s.wait_idle(QUIET, Duration::from_secs(10));
    let ctx = Ctx { sig: mark(&s).prompt, prompt_lines: 1 };
    println!("{}", ctx.sig);
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        match line.as_str() {
            ":q" => break,
            ":c" => s.interrupt(),
            ":s" => println!("{}", s.transcript_text()),
            ":b" => {
                for b in transcript::blocks(&s.rows()) {
                    println!("[{}] prompt={:?} input={:?} output={:?}", b.first_row, short(&b.prompt, 30), b.input, short(&b.output, 80));
                }
                continue;
            }
            _ => {
                let st = run_cmd(&s, spec, &ctx, &line, Duration::from_secs(60));
                if !st.heuristic.is_empty() {
                    println!("{}", st.heuristic);
                }
                if let Some(e) = st.exit {
                    eprintln!("（終了コード {e:?}、{}）", ms(st.elapsed));
                }
            }
        }
        if s.exited() {
            break;
        }
        s.wait_idle(Duration::from_millis(100), Duration::from_secs(2));
        print!("{}", mark(&s).prompt);
        use std::io::Write;
        std::io::stdout().flush().ok();
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let flag = |f: &str| args.iter().any(|a| a == f);
    if flag("--system-conpty") {
        // 再配布版の conpty.dll を探さない（OS 同梱の ConPTY を使う）
        unsafe { std::env::set_var("SYAKE_CONPTY_DIR", "") };
    }
    let mut names: Vec<String> = args.iter().filter(|a| !a.starts_with("--")).cloned().collect();
    if names.is_empty() {
        names = if cfg!(windows) { vec!["pwsh".into(), "cmd".into(), "nyagos".into()] } else { vec!["zsh".into(), "bash".into()] };
    }
    if flag("--interactive") {
        let spec = ShellSpec::new(&names[0], flag("--as-is")).expect("知らないシェル");
        interactive(&spec);
        return;
    }
    println!("## comint のスパイク（PTY ＋ libghostty-vt）\n");
    println!("- 環境: {} / {}、libghostty-vt {}、端末の大きさ {COLS}×{ROWS}", std::env::consts::OS, std::env::consts::ARCH, et_vt::version());
    println!("- 「OSC 133」はシェルが付けた印で区切った結果、「カーソル位置で推定」は印を使わず、送る前と後のカーソルの行から区切った結果\n");
    let modes: &[bool] = if flag("--integrated-only") { &[false] } else if flag("--as-is-only") { &[true] } else { &[false, true] };
    for name in &names {
        for &as_is in modes {
            let Some(spec) = ShellSpec::new(name, as_is) else {
                println!("### {name}\n\n知らないシェル\n");
                continue;
            };
            eprintln!("{name}（{}）...", if as_is { "そのまま" } else { "統合あり" });
            print!("{}", scenario(&spec));
        }
    }
}
