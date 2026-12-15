//! Steel 組み込みの計測。結果を Markdown で標準出力に出す。
//!
//! 使い方: cargo run --release

use std::alloc::{GlobalAlloc, Layout, System};
use std::path::PathBuf;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::thread::sleep;
use std::time::{Duration, Instant};

use steel_embed::host::{EngineKind, ExtensionHost, Job, Outcome};

struct CountingAlloc;
static ALLOCATED: AtomicIsize = AtomicIsize::new(0);

unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATED.fetch_add(layout.size() as isize, Ordering::Relaxed);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        ALLOCATED.fetch_sub(layout.size() as isize, Ordering::Relaxed);
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        ALLOCATED.fetch_add(new_size as isize - layout.size() as isize, Ordering::Relaxed);
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: CountingAlloc = CountingAlloc;

fn median(mut v: Vec<Duration>) -> Duration {
    v.sort();
    v[v.len() / 2]
}

fn ms(d: Duration) -> String {
    format!("{:.1} ms", d.as_secs_f64() * 1e3)
}

fn us(d: Duration) -> String {
    format!("{:.1} µs", d.as_secs_f64() * 1e6)
}

fn expect_ok(o: &Outcome) {
    assert!(matches!(o, Outcome::Ok(_)), "{o:?}");
}

fn main() {
    let init = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("scheme/init.scm");

    println!("## Steel 組み込みの計測\n");
    println!(
        "- 環境: {} / {}、steel-core 0.8.3（`sync` feature なし）",
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    if let Ok(meta) = std::env::current_exe().and_then(std::fs::metadata) {
        println!("- この計測プログラムのバイナリサイズ: {:.1} MiB（release、strip なし）", meta.len() as f64 / 1048576.0);
    }
    println!();

    // ------------------------------------------------------------------
    eprintln!("起動時間 ...");
    println!("### 起動\n");
    println!("| 項目 | 値 |");
    println!("|---|--:|");
    for (label, kind) in [("Engine::new()（標準）", EngineKind::Standard), ("Engine::new_base()（最小限）", EngineKind::Base)] {
        let mut times = Vec::new();
        let mut mem = 0isize;
        for _ in 0..5 {
            let before = ALLOCATED.load(Ordering::Relaxed);
            let h = ExtensionHost::start(kind);
            mem = ALLOCATED.load(Ordering::Relaxed) - before;
            times.push(h.init_time);
        }
        println!("| {label} の生成とホスト API の登録（5 回の中央値） | {} |", ms(median(times)));
        println!("| 　└ 確保したヒープ | {:.1} MiB |", mem as f64 / 1048576.0);
    }

    let mut h = ExtensionHost::start(EngineKind::Standard);
    let load = median((0..5).map(|_| h.run(Job::Load(init.clone())).elapsed).collect());
    println!("| `init.scm`（{} 行）の読み込み（コンパイルと実行） | {} |", std::fs::read_to_string(&init).unwrap().lines().count(), ms(load));
    println!();

    // ------------------------------------------------------------------
    eprintln!("呼び出しの費用 ...");
    println!("### 呼び出しの費用\n");
    println!("| 項目 | 値 |");
    println!("|---|--:|");
    h.query(|e| {
        e.edit(0, 0, "hello\nworld\n");
    });
    // UI 側からコマンドを投げて結果を受け取るまで（チャネルの往復を含む）
    let rt = median(
        (0..2000)
            .map(|_| {
                let t = Instant::now();
                let r = h.run(Job::Command("count-lines".into()));
                expect_ok(&r.outcome);
                t.elapsed()
            })
            .collect(),
    );
    println!("| コマンド 1 回の往復（UI → ワーカー → UI、`count-lines`） | {} |", us(rt));
    let ev = median(
        (0..500)
            .map(|_| {
                let t = Instant::now();
                expect_ok(&h.run_eval("(+ 1 2)"));
                t.elapsed()
            })
            .collect(),
    );
    println!("| `(+ 1 2)` の eval 1 回の往復（コンパイルを含む） | {} |", us(ev));

    // ホスト関数 1 回あたりの費用: Steel のループで n 回呼び、空のループとの差を取る
    let loop_time = |h: &mut ExtensionHost, body: &str, n: usize| -> Duration {
        let src = format!("(let loop ([i 0]) (if (= i {n}) 'done (begin {body} (loop (+ i 1)))))");
        median((0..3).map(|_| {
            let r = h.run(Job::Eval(src.clone()));
            expect_ok(&r.outcome);
            r.elapsed
        }).collect())
    };
    let n = 1_000_000;
    let empty = loop_time(&mut h, "0", n);
    println!("| Steel のループ 1 周（空の本体） | {:.0} ns |", empty.as_nanos() as f64 / n as f64);
    for (label, body, n) in [
        ("何もしないホスト関数 `(noop)`", "(noop)", 1_000_000),
        ("スレッドローカルの状態を読む `(point)`", "(point)", 1_000_000),
        ("`Arc<Mutex<_>>` の状態を読む `(point-mutex)`", "(point-mutex)", 1_000_000),
        ("別スレッドへ要求して応答を待つ `(point-remote)`", "(point-remote)", 100_000),
    ] {
        let base = loop_time(&mut h, "0", n);
        let t = loop_time(&mut h, body, n);
        let per = (t.as_nanos() as f64 - base.as_nanos() as f64) / n as f64;
        println!("| ホスト関数 1 回: {label} | {per:.0} ns |");
    }

    // インタプリタの速さ
    expect_ok(&h.run_eval("(define (fib n) (if (< n 2) n (+ (fib (- n 1)) (fib (- n 2)))))"));
    let steel_fib = median((0..3).map(|_| h.run(Job::Eval("(fib 25)".into())).elapsed).collect());
    fn fib(n: u64) -> u64 {
        if n < 2 { n } else { fib(n - 1) + fib(n - 2) }
    }
    let t = Instant::now();
    std::hint::black_box(fib(std::hint::black_box(25)));
    let rust_fib = t.elapsed();
    println!(
        "| `(fib 25)`（関数呼び出し約 24 万回） | {}（Rust は {}、約 {:.0} 倍） |",
        ms(steel_fib),
        us(rust_fib),
        steel_fib.as_secs_f64() / rust_fib.as_secs_f64()
    );
    println!();

    // ------------------------------------------------------------------
    eprintln!("中断 ...");
    println!("### 中断（C-g）\n");
    println!("`cancel()` を呼んでから、ジョブが「中断」として返ってくるまでの時間。\n");
    println!("| 状況 | 中央値 | 最大 |");
    println!("|---|--:|--:|");
    let measure_cancel = |h: &mut ExtensionHost, src: &str, wait_before: Duration, trials: usize| -> (Duration, Duration, Outcome) {
        let mut lat = Vec::new();
        let mut last = Outcome::Ok(String::new());
        for _ in 0..trials {
            let id = h.eval(src);
            sleep(wait_before);
            let t = Instant::now();
            h.cancel(id);
            let r = h.wait(id);
            lat.push(t.elapsed());
            last = r.outcome;
        }
        let max = *lat.iter().max().unwrap();
        (median(lat), max, last)
    };
    expect_ok(&h.run_eval("(define (spin n) (spin (+ n 1)))"));
    let (m, x, o) = measure_cancel(&mut h, "(spin 0)", Duration::from_millis(20), 20);
    println!("| Scheme の無限ループ | {} | {} |", us(m), us(x));
    assert_eq!(o, Outcome::Interrupted);
    let (m, x, _) = measure_cancel(&mut h, "(host-busy 10000)", Duration::from_millis(20), 10);
    println!("| 中断フラグを確認するホスト関数の実行中 | {} | {} |", us(m), us(x));

    // 組み込みのネイティブ関数（Rust 実装）の実行中は止まらない
    let big = "(length (range 0 20000000))";
    let full = h.run(Job::Eval(big.into()));
    let (m, x, _) = measure_cancel(&mut h, big, Duration::from_millis(10), 3);
    println!(
        "| 組み込み関数 `{big}` の実行中（単独で {}） | {} | {} |",
        ms(full.elapsed),
        ms(m),
        ms(x)
    );
    println!();
}
