//! Anchor の格納方法 3 種類のベンチマーク。結果を Markdown の表で標準出力に出す。
//!
//! 使い方:
//!   cargo run --release -- [--lines 200000] [--counts 100,10000,100000,1000000] [--reps 3]

use std::hint::black_box;
use std::time::{Duration, Instant};

use anchor_proto::testdata::*;
use anchor_proto::*;

/// `setup` で用意した状態に対して `f` を実行し、所要時間の中央値を返す（`setup` は計測しない）。
fn median_time<T>(reps: usize, mut setup: impl FnMut() -> T, mut f: impl FnMut(&mut T)) -> Duration {
    let mut warm = setup();
    f(&mut warm); // 空回し
    let mut ts: Vec<Duration> = (0..reps)
        .map(|_| {
            let mut st = setup();
            let t = Instant::now();
            f(&mut st);
            let d = t.elapsed();
            black_box(&st);
            d
        })
        .collect();
    ts.sort();
    ts[ts.len() / 2]
}

fn ns(d: Duration, n: usize) -> f64 {
    d.as_nanos() as f64 / n as f64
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

struct Fixture {
    text: String,
    typing: Vec<Op>,
    random: Vec<Op>,
    /// Anchor を置く位置の候補（最大件数ぶん）
    positions: Vec<(usize, Bias)>,
}

/// Anchor の件数が多いと EagerVec の計測に時間がかかりすぎるので、編集の回数を減らす。
fn op_count(n_anchors: usize, max: usize) -> usize {
    (200_000_000 / n_anchors.max(1)).clamp(200, max)
}

/// 1 つの格納方法・1 つの件数について計測し、各項目の値を返す。
fn bench<S: AnchorStore>(fx: &Fixture, n: usize, reps: usize) -> Vec<(&'static str, &'static str, f64)> {
    let mut out = Vec::new();
    let items = &fx.positions[..n];

    // 一括作成
    let d = median_time(
        reps,
        || Buffer::<S>::new(&fx.text),
        |b| {
            black_box(b.anchors.create_batch(items, &b.log));
        },
    );
    out.push(("一括作成（n 個）", "ms", d.as_secs_f64() * 1e3));

    let mut base = Buffer::<S>::new(&fx.text);
    let ids = base.anchors.create_batch(items, &base.log);
    let bytes = base.anchors.heap_bytes() as f64 / n.max(1) as f64;

    // 1 個ずつの作成と削除（n 個がある状態で 1,000 回）
    let extra: Vec<(usize, Bias)> = random_positions(&fx.text, 1000, 77)
        .into_iter()
        .map(|p| (p, Bias::Left))
        .collect();
    let d = median_time(
        reps,
        || base.clone(),
        |b| {
            let ids: Vec<_> = extra.iter().map(|&(p, bias)| b.anchors.create(p, bias, &b.log)).collect();
            for id in ids {
                b.anchors.remove(id);
            }
        },
    );
    out.push(("1 個の作成＋削除", "ns/op", ns(d, extra.len())));

    // 打鍵: 編集のたびに 10 個の Anchor（ポイント、マークなど）の位置を取得する
    let k = op_count(n, fx.typing.len());
    let watch: Vec<AnchorId> = ids.iter().step_by((n / 10).max(1)).take(10).copied().collect();
    let d = median_time(
        reps,
        || base.clone(),
        |b| {
            for op in &fx.typing[..k] {
                b.edit(op.range.clone(), &op.text);
                for &id in &watch {
                    black_box(b.anchors.resolve(id, &b.log));
                }
            }
        },
    );
    out.push(("打鍵 1 回（＋10 個の位置取得）", "ns/op", ns(d, k)));

    // ランダムな挿入・削除・置換
    let k = op_count(n, fx.random.len());
    let d = median_time(
        reps,
        || base.clone(),
        |b| {
            for op in &fx.random[..k] {
                b.edit(op.range.clone(), &op.text);
            }
        },
    );
    out.push(("ランダム編集 1 回", "ns/op", ns(d, k)));

    // 画面に見えている範囲（60 行）の Anchor を集める。直前に 100 回の打鍵を入れる（LazyLog は未反映の編集を解決する）。
    let line_count = base.rope.line_len();
    let mut rng = Rng::new(9);
    let tops: Vec<usize> = (0..1000).map(|_| rng.below(line_count.saturating_sub(60).max(1))).collect();
    let d = median_time(
        reps,
        || {
            let mut b = base.clone();
            for op in &fx.typing[..100] {
                b.edit(op.range.clone(), &op.text);
            }
            (b, Vec::new())
        },
        |(b, found)| {
            for &top in &tops {
                found.clear();
                let start = b.rope.byte_of_line(top);
                let end = b.rope.byte_of_line((top + 60).min(b.rope.line_len()));
                b.anchors.in_range(start..end, &b.log, found);
                black_box(&found);
            }
        },
    );
    out.push(("画面範囲の検索（60 行）", "ns/op", ns(d, tops.len())));

    // 編集ログの切り詰め: 未反映の編集 512 回を全 Anchor に反映する（LazyLog だけが費用を払う。一時停止になる）
    let d = median_time(
        reps,
        || {
            let mut b = base.clone();
            b.compact_limit = None;
            for op in &fx.random[..512] {
                b.edit(op.range.clone(), &op.text);
            }
            b
        },
        |b| b.compact(),
    );
    out.push(("ログ切り詰め時の一時停止（未反映 512 回）", "ms", d.as_secs_f64() * 1e3));

    out.push(("メモリ（1 個あたり）", "byte", bytes));
    out
}

fn bench_snapshot_transform(fx: &Fixture, reps: usize) {
    println!("### スナップショットに対する結果の変換（`EditLog::transform_range`）\n");
    println!("スナップショットで `{NEEDLE}` を検索し、その後 k 回の編集が入ってから、結果を現在の版に変換する。\n");
    println!("| 編集の回数 k | 結果の件数 | 変換 1 件あたり | 編集 1 回・1 件あたり | 有効のまま | 無効になった |");
    println!("|--:|--:|--:|--:|--:|--:|");
    for k in [1usize, 10, 100, 1000] {
        let mut buf: Buffer<SortedVec> = Buffer::new(&fx.text);
        buf.compact_limit = None;
        let snap = buf.snapshot();
        let snap_text = snap.rope.to_string();
        let found: Vec<_> = snap_text.match_indices(NEEDLE).map(|(i, m)| i..i + m.len()).collect();
        for op in &fx.random[..k] {
            buf.edit(op.range.clone(), &op.text);
        }
        let d = median_time(
            reps,
            || (),
            |_| {
                for r in &found {
                    black_box(buf.log.transform_range(r.clone(), snap.version));
                }
            },
        );
        let alive = found.iter().filter(|r| buf.log.transform_range((*r).clone(), snap.version).is_some()).count();
        let per = ns(d, found.len());
        println!(
            "| {k} | {} | {} ns | {} ns | {alive} | {} |",
            found.len(),
            fmt(per),
            fmt(per / k as f64),
            found.len() - alive
        );
    }
    println!();
}

fn main() {
    let mut lines = 200_000usize;
    let mut counts = vec![100usize, 10_000, 100_000, 1_000_000];
    let mut reps = 3usize;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        let mut next = || args.next().expect("値がありません");
        match a.as_str() {
            "--lines" => lines = next().replace('_', "").parse().unwrap(),
            "--counts" => {
                counts = next().split(',').map(|s| s.trim().replace('_', "").parse().unwrap()).collect()
            }
            "--reps" => reps = next().parse().unwrap(),
            "-h" | "--help" => {
                println!("cargo run --release -- [--lines 200000] [--counts 100,10000,100000,1000000] [--reps 3]");
                return;
            }
            other => panic!("不明な引数: {other}"),
        }
    }

    eprintln!("準備中 ...");
    let text = gen_corpus(lines, 42);
    let max_n = counts.iter().copied().max().unwrap_or(0);
    let mut rng = Rng::new(3);
    let fx = Fixture {
        typing: gen_typing_ops(&text, 20_000, 20, 1),
        random: gen_random_ops(&text, 20_000, 2),
        positions: random_positions(&text, max_n, 4)
            .into_iter()
            .map(|p| (p, if rng.chance(50) { Bias::Left } else { Bias::Right }))
            .collect(),
        text,
    };

    println!("## Anchor の格納方法の比較\n");
    println!(
        "- 環境: {} / {}、繰り返し {reps} 回の中央値",
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    println!(
        "- テキスト: 生成テキスト {lines} 行（{:.1} MiB）、Rope は crop 0.4.3",
        fx.text.len() as f64 / 1048576.0
    );
    println!("- 編集ログは 4096 件を超えたら切り詰める（LazyLog はその時点で全 Anchor を解決する）");
    println!("- 打鍵は 20 回ごとに別の行へ移動する。Anchor が多いときは、打鍵とランダム編集の回数を減らして計測した（1 回あたりの値は比較できる）\n");

    // Anchor なしの基準値
    let base = Buffer::<EagerVec>::new(&fx.text);
    let d = median_time(reps, || base.clone(), |b| {
        for op in &fx.typing {
            b.edit(op.range.clone(), &op.text);
        }
    });
    let d2 = median_time(reps, || base.clone(), |b| {
        for op in &fx.random {
            b.edit(op.range.clone(), &op.text);
        }
    });
    println!(
        "基準（Anchor なし）: 打鍵 1 回 {} ns、ランダム編集 1 回 {} ns\n",
        fmt(ns(d, fx.typing.len())),
        fmt(ns(d2, fx.random.len()))
    );

    for &n in &counts {
        eprintln!("Anchor {n} 個を計測中 ...");
        let a = bench::<EagerVec>(&fx, n, reps);
        let b = bench::<SortedVec>(&fx, n, reps);
        let c = bench::<LazyLog>(&fx, n, reps);
        println!("### Anchor {n} 個\n");
        println!("| 項目 | 単位 | {} | {} | {} |", EagerVec::NAME, SortedVec::NAME, LazyLog::NAME);
        println!("|---|---|--:|--:|--:|");
        for ((x, y), z) in a.iter().zip(&b).zip(&c) {
            println!("| {} | {} | {} | {} | {} |", x.0, x.1, fmt(x.2), fmt(y.2), fmt(z.2));
        }
        println!();
    }

    eprintln!("スナップショットの変換を計測中 ...");
    bench_snapshot_transform(&fx, reps);
}
