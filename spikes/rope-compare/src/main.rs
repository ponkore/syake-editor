//! ropey と crop のベンチマーク。結果を Markdown の表で標準出力に出す。
//!
//! 使い方:
//!   cargo run --release -- [--lines 10000,200000,1000000] [--reps 5] [--file PATH]
//!
//! --file を指定すると、生成したテキストの代わりにそのファイルの内容で計測する。

#[cfg(not(feature = "mimalloc"))]
use std::alloc::System;
use std::alloc::{GlobalAlloc, Layout};
use std::hint::black_box;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::time::{Duration, Instant};

use rope_compare::*;

// ---------------------------------------------------------------------------
// メモリ使用量の計測用アロケータ
// ---------------------------------------------------------------------------

// 実際のメモリ確保を担うアロケータ。`--features mimalloc` で mimalloc に切り替える。
#[cfg(not(feature = "mimalloc"))]
static INNER: System = System;
#[cfg(feature = "mimalloc")]
static INNER: mimalloc::MiMalloc = mimalloc::MiMalloc;

#[cfg(not(feature = "mimalloc"))]
const ALLOCATOR_NAME: &str = "OS 標準 (System)";
#[cfg(feature = "mimalloc")]
const ALLOCATOR_NAME: &str = "mimalloc";

struct CountingAlloc;
static ALLOCATED: AtomicIsize = AtomicIsize::new(0);
/// alloc と realloc の呼び出し回数（OS のアロケータの速さに左右される操作を見分けるため）
static ALLOC_CALLS: AtomicIsize = AtomicIsize::new(0);

unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATED.fetch_add(layout.size() as isize, Ordering::Relaxed);
        ALLOC_CALLS.fetch_add(1, Ordering::Relaxed);
        unsafe { INNER.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        ALLOCATED.fetch_sub(layout.size() as isize, Ordering::Relaxed);
        unsafe { INNER.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        ALLOCATED.fetch_add(new_size as isize - layout.size() as isize, Ordering::Relaxed);
        ALLOC_CALLS.fetch_add(1, Ordering::Relaxed);
        unsafe { INNER.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: CountingAlloc = CountingAlloc;

fn allocated() -> isize {
    ALLOCATED.load(Ordering::Relaxed)
}

fn alloc_calls() -> isize {
    ALLOC_CALLS.load(Ordering::Relaxed)
}

/// `f` を 1 回実行したときの alloc / realloc の呼び出し回数を `n` で割った値。
fn allocs_per(n: usize, f: impl FnOnce()) -> f64 {
    let before = alloc_calls();
    f();
    (alloc_calls() - before) as f64 / n as f64
}

// ---------------------------------------------------------------------------
// 計測の枠組み
// ---------------------------------------------------------------------------

/// `f` を `reps` 回実行し、所要時間の中央値を返す。
fn median_time(reps: usize, mut f: impl FnMut()) -> Duration {
    f(); // 空回し（キャッシュと CPU クロックを温める）
    let mut ts: Vec<Duration> = (0..reps)
        .map(|_| {
            let t = Instant::now();
            f();
            t.elapsed()
        })
        .collect();
    ts.sort();
    ts[ts.len() / 2]
}

#[derive(Clone, Copy)]
enum Unit {
    /// 1 操作あたりのナノ秒
    NsPerOp,
    /// 全体のミリ秒
    Ms,
    /// MiB
    MiB,
    /// MiB/s
    MiBps,
    /// 回数
    Count,
}

impl Unit {
    fn label(self) -> &'static str {
        match self {
            Unit::NsPerOp => "ns/op",
            Unit::Ms => "ms",
            Unit::MiB => "MiB",
            Unit::MiBps => "MiB/s",
            Unit::Count => "回",
        }
    }
    /// 値が小さいほど良いか。
    fn lower_is_better(self) -> bool {
        !matches!(self, Unit::MiBps)
    }
}

struct Row {
    name: &'static str,
    unit: Unit,
    values: Vec<f64>, // 実装ごとの値（ropey, crop の順）
}

struct Workload {
    text: String,
    typing: Vec<Op>,
    random_edits: Vec<Op>,
    positions: Vec<(usize, usize)>,
    lines: Vec<usize>,
    viewports: Vec<usize>,
}

const N_TYPING: usize = 20_000;
const N_RANDOM_EDITS: usize = 10_000;
const N_LOOKUPS: usize = 100_000;
const N_CLONES: usize = 10_000;
const N_SNAPSHOT_EDITS: usize = 5_000;
const N_VIEWPORTS: usize = 5_000;
const VIEWPORT_LINES: usize = 60;

impl Workload {
    fn new(text: String) -> Self {
        let line_count = text.bytes().filter(|&b| b == b'\n').count() + 1;
        let mut rng = Rng::new(7);
        Self {
            typing: gen_typing_ops(&text, N_TYPING, 1),
            random_edits: gen_random_edit_ops(&text, N_RANDOM_EDITS, 2),
            positions: sample_positions(&text, N_LOOKUPS, 3),
            lines: (0..N_LOOKUPS).map(|_| rng.below(line_count)).collect(),
            viewports: (0..N_VIEWPORTS)
                .map(|_| rng.below(line_count.saturating_sub(VIEWPORT_LINES).max(1)))
                .collect(),
            text,
        }
    }
}

fn ns_per(d: Duration, n: usize) -> f64 {
    d.as_nanos() as f64 / n as f64
}

/// 1 つの実装について全項目を計測する。戻り値は (項目名, 単位, 値) の並び。
fn bench<R: TextRope>(w: &Workload, reps: usize) -> Vec<(&'static str, Unit, f64)> {
    let mut out = Vec::new();
    let mib = w.text.len() as f64 / (1024.0 * 1024.0);

    // 読み込み
    let d = median_time(reps, || {
        black_box(R::from_str(black_box(&w.text)));
    });
    out.push(("読み込み (from_str)", Unit::Ms, d.as_secs_f64() * 1e3));

    // メモリ: 読み込んだ Rope が確保しているヒープ
    let before = allocated();
    let base = R::from_str(&w.text);
    let mem = (allocated() - before) as f64 / (1024.0 * 1024.0);
    out.push(("メモリ（Rope 本体）", Unit::MiB, mem));
    out.push(("  └ テキストサイズに対する倍率", Unit::MiB, mem / mib));

    // スナップショット（clone）
    let d = median_time(reps, || {
        for _ in 0..N_CLONES {
            black_box(base.clone());
        }
    });
    out.push(("スナップショット (clone)", Unit::NsPerOp, ns_per(d, N_CLONES)));

    // 行頭への 1 文字挿入: スナップショットなし／あり（コピーオンライトの費用）
    for (name, with_snapshot) in [
        ("行頭へ 1 文字挿入（スナップショットなし）", false),
        ("行頭へ 1 文字挿入（毎回スナップショットあり）", true),
    ] {
        let d = median_time(reps, || {
            let mut r = base.clone();
            let mut snap = None;
            for &line in w.lines.iter().take(N_SNAPSHOT_EDITS) {
                if with_snapshot {
                    snap = Some(r.clone());
                }
                let at = r.line_to_byte(line);
                r.insert(at, "x");
            }
            black_box((&r, &snap));
        });
        out.push((name, Unit::NsPerOp, ns_per(d, N_SNAPSHOT_EDITS)));
    }

    // 打鍵の再生
    let d = median_time(reps, || {
        let mut r = base.clone();
        for op in &w.typing {
            apply(&mut r, op);
        }
        black_box(&r);
    });
    out.push(("打鍵（1 文字の挿入・削除）", Unit::NsPerOp, ns_per(d, w.typing.len())));

    // ランダム編集の再生
    let d = median_time(reps, || {
        let mut r = base.clone();
        for op in &w.random_edits {
            apply(&mut r, op);
        }
        black_box(&r);
    });
    out.push(("ランダムな位置の挿入・削除", Unit::NsPerOp, ns_per(d, w.random_edits.len())));

    // メモリ確保の回数（clone は計測の外で行う）
    let mut r = base.clone();
    let a = allocs_per(w.typing.len(), || {
        for op in &w.typing {
            apply(&mut r, op);
        }
    });
    out.push(("  └ 打鍵 1 回あたりのメモリ確保", Unit::Count, a));
    let mut r = base.clone();
    let a = allocs_per(w.random_edits.len(), || {
        for op in &w.random_edits {
            apply(&mut r, op);
        }
    });
    out.push(("  └ ランダム編集 1 回あたりのメモリ確保", Unit::Count, a));
    let mut r = base.clone();
    let a = allocs_per(N_SNAPSHOT_EDITS, || {
        let mut snap = None;
        for &line in w.lines.iter().take(N_SNAPSHOT_EDITS) {
            snap = Some(r.clone());
            let at = r.line_to_byte(line);
            r.insert(at, "x");
        }
        black_box(&snap);
    });
    out.push(("  └ スナップショットあり挿入 1 回あたりのメモリ確保", Unit::Count, a));

    // 位置の変換
    let d = median_time(reps, || {
        for &l in &w.lines {
            black_box(base.line_to_byte(l));
        }
    });
    out.push(("行 → バイト", Unit::NsPerOp, ns_per(d, w.lines.len())));

    let d = median_time(reps, || {
        for &(b, _) in &w.positions {
            black_box(base.byte_to_line(b));
        }
    });
    out.push(("バイト → 行", Unit::NsPerOp, ns_per(d, w.positions.len())));

    let d = median_time(reps, || {
        for &(b, _) in &w.positions {
            black_box(base.byte_to_utf16(b));
        }
    });
    out.push(("バイト → UTF-16（LSP）", Unit::NsPerOp, ns_per(d, w.positions.len())));

    let d = median_time(reps, || {
        for &(_, u) in &w.positions {
            black_box(base.utf16_to_byte(u));
        }
    });
    out.push(("UTF-16 → バイト（LSP）", Unit::NsPerOp, ns_per(d, w.positions.len())));

    // 画面描画: 連続する 60 行を文字列に取り出す
    let d = median_time(reps, || {
        let mut buf = String::new();
        for &top in &w.viewports {
            buf.clear();
            let end_line = (top + VIEWPORT_LINES).min(base.line_count());
            let start = base.line_to_byte(top);
            let end = if end_line < base.line_count() {
                base.line_to_byte(end_line)
            } else {
                base.len_bytes()
            };
            base.append_slice(start..end, &mut buf);
            black_box(&buf);
        }
    });
    out.push(("画面描画（60 行の取り出し）", Unit::NsPerOp, ns_per(d, w.viewports.len())));

    // 全体の走査: 保存を想定し、全チャンクを 1 つのバッファにコピーする
    let mut buf: Vec<u8> = Vec::with_capacity(w.text.len());
    let d = median_time(reps, || {
        buf.clear();
        base.for_each_chunk(|c| buf.extend_from_slice(c.as_bytes()));
        black_box(&buf);
    });
    out.push(("全体の走査（保存を想定したコピー）", Unit::MiBps, mib / d.as_secs_f64()));

    out
}

fn run(label: &str, text: String, reps: usize) {
    let lines = text.bytes().filter(|&b| b == b'\n').count() + 1;
    let size = text.len() as f64 / (1024.0 * 1024.0);
    eprintln!("[{label}] 準備中 ...");
    let w = Workload::new(text);

    eprintln!("[{label}] {} を計測中 ...", RopeyRope::NAME);
    let a = bench::<RopeyRope>(&w, reps);
    eprintln!("[{label}] {} を計測中 ...", CropRope::NAME);
    let b = bench::<CropRope>(&w, reps);

    let rows: Vec<Row> = a
        .into_iter()
        .zip(b)
        .map(|((name, unit, va), (_, _, vb))| Row { name, unit, values: vec![va, vb] })
        .collect();

    println!("### {label}（{lines} 行、{size:.1} MiB）\n");
    println!("| 項目 | 単位 | {} | {} | 優位 |", RopeyRope::NAME, CropRope::NAME);
    println!("|---|---|--:|--:|---|");
    for r in rows {
        let (a, b) = (r.values[0], r.values[1]);
        let is_ratio = r.name.contains("倍率");
        let unit = if is_ratio { "倍" } else { r.unit.label() };
        let better = if a == b {
            "-".to_string()
        } else {
            let (win, ratio) = if r.unit.lower_is_better() == (a < b) {
                ("ropey", if a < b { b / a } else { a / b })
            } else {
                ("crop", if a < b { b / a } else { a / b })
            };
            if ratio < 1.1 { "≒".to_string() } else { format!("{win} ×{ratio:.1}") }
        };
        println!("| {} | {} | {} | {} | {} |", r.name, unit, fmt(a), fmt(b), better);
    }
    println!();
}

fn fmt(v: f64) -> String {
    if v >= 100.0 {
        format!("{v:.0}")
    } else if v >= 10.0 {
        format!("{v:.1}")
    } else {
        format!("{v:.2}")
    }
}

fn main() {
    let mut lines = vec![10_000usize, 200_000, 1_000_000];
    let mut reps = 5usize;
    let mut file: Option<String> = None;

    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--lines" => {
                lines = args
                    .next()
                    .expect("--lines の値がありません")
                    .split(',')
                    .map(|s| s.trim().replace('_', "").parse().expect("--lines は数値で指定"))
                    .collect()
            }
            "--reps" => reps = args.next().expect("--reps の値がありません").parse().unwrap(),
            "--file" => file = Some(args.next().expect("--file の値がありません")),
            "-h" | "--help" => {
                println!("cargo run --release -- [--lines 10000,200000,1000000] [--reps 5] [--file PATH]");
                return;
            }
            other => panic!("不明な引数: {other}"),
        }
    }

    println!("## ropey と crop の比較結果\n");
    println!(
        "- 環境: {} / {}、アロケータ: {ALLOCATOR_NAME}、繰り返し {reps} 回の中央値",
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    println!(
        "- 打鍵 {N_TYPING} 回、ランダム編集 {N_RANDOM_EDITS} 回、位置の変換 {N_LOOKUPS} 回、clone {N_CLONES} 回\n"
    );

    if let Some(path) = file {
        let bytes = std::fs::read(&path).expect("ファイルを読めません");
        let text = String::from_utf8_lossy(&bytes).into_owned();
        run(&format!("ファイル: {path}"), text, reps);
    } else {
        for n in lines {
            run(&format!("生成テキスト {n} 行"), gen_corpus(n, 42), reps);
        }
    }
}
