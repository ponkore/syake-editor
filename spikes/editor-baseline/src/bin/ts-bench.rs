//! tree-sitter の処理にかかる時間（構想書 §4-7、§7-1）。
//! エディタが 1 キーごとにする処理（差分の再解析と、ハイライトの問い合わせ）を、ライブラリを直接呼んで測る。
//!
//!   ts-bench [ファイル]   （省略すると data/big.rs。editor-baseline を先に 1 回動かしておく）
//! 結果は ts-bench-result-<OS>.txt にも保存する。
use std::time::Instant;

use streaming_iterator::StreamingIterator;
use tree_sitter::{InputEdit, Parser, Point, Query, QueryCursor, Tree};

const VIEW_LINES: usize = 38;

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

fn summary(mut v: Vec<f64>) -> String {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let p = |q: f64| v[((v.len() - 1) as f64 * q).round() as usize];
    format!("中央 {:.3} / p95 {:.3} / 最大 {:.3} ms（{} 回）", p(0.5), p(0.95), p(1.0), v.len())
}

/// 行 line の先頭のバイト位置
fn line_start(src: &str, line: usize) -> usize {
    src.split_inclusive('\n').take(line).map(str::len).sum()
}

/// 範囲の中のハイライトの捕捉の数を数える（実際の色付けの代わり）
fn highlight(q: &Query, tree: &Tree, src: &str, range: std::ops::Range<usize>) -> usize {
    let mut cur = QueryCursor::new();
    cur.set_byte_range(range);
    let mut n = 0;
    let mut it = cur.captures(q, tree.root_node(), src.as_bytes());
    while it.next().is_some() {
        n += 1;
    }
    n
}

fn main() {
    let mut out = String::new();
    macro_rules! p {
        ($($t:tt)*) => {{
            let line = format!($($t)*);
            println!("{line}");
            out.push_str(&line);
            out.push('\n');
        }};
    }
    let path = std::env::args().nth(1).unwrap_or_else(|| "data/big.rs".into());
    let mut src = std::fs::read_to_string(&path).expect("ファイルを読めない（editor-baseline を先に動かす）");
    let lines = src.lines().count();
    let lang: tree_sitter::Language = tree_sitter_rust::LANGUAGE.into();
    p!("== ts-bench: {path}（{lines} 行、{} バイト） ==", src.len());
    p!("tree-sitter 0.27、tree-sitter-rust 0.24（{}）", std::env::consts::OS);

    // 問い合わせの準備（コンパイル）
    let t = Instant::now();
    let hq = Query::new(&lang, tree_sitter_rust::HIGHLIGHTS_QUERY).unwrap();
    let t_hq = ms(t);
    let t = Instant::now();
    let iq = Query::new(&lang, tree_sitter_rust::INJECTIONS_QUERY).unwrap();
    let t_iq = ms(t);
    p!("問い合わせのコンパイル: ハイライト {t_hq:.2} ms（パターン {}）、注入 {t_iq:.2} ms（パターン {}）", hq.pattern_count(), iq.pattern_count());

    // 全体の解析
    let mut parser = Parser::new();
    parser.set_language(&lang).unwrap();
    let mut full = Vec::new();
    let mut tree = None;
    for _ in 0..10 {
        let t = Instant::now();
        tree = parser.parse(&src, None);
        full.push(ms(t));
    }
    let mut tree = tree.unwrap();
    p!("全体の解析:           {}", summary(full));

    // ハイライトの問い合わせ: 画面の分（38 行）と、ファイル全体
    let view = line_start(&src, 0)..line_start(&src, VIEW_LINES);
    let mut hv = Vec::new();
    let mut caps_view = 0;
    for _ in 0..20 {
        let t = Instant::now();
        caps_view = highlight(&hq, &tree, &src, view.clone());
        hv.push(ms(t));
    }
    let mut hf = Vec::new();
    let mut caps_full = 0;
    for _ in 0..5 {
        let t = Instant::now();
        caps_full = highlight(&hq, &tree, &src, 0..src.len());
        hf.push(ms(t));
    }
    p!("ハイライト（画面の分）: {}、捕捉 {caps_view}", summary(hv));
    p!("ハイライト（全体）:     {}、捕捉 {caps_full}", summary(hf));

    // 1 キーごと: 2 行目に 1 文字入れて、差分の再解析 ＋ 画面の分のハイライト
    let at_line = 1;
    let mut base = line_start(&src, at_line);
    src.insert(base, '\n');
    // 改行を入れたことを木に伝える
    tree.edit(&InputEdit {
        start_byte: base,
        old_end_byte: base,
        new_end_byte: base + 1,
        start_position: Point::new(at_line, 0),
        old_end_position: Point::new(at_line, 0),
        new_end_position: Point::new(at_line + 1, 0),
    });
    tree = parser.parse(&src, Some(&tree)).unwrap();
    let mut reparse = Vec::new();
    let mut per_key = Vec::new();
    for k in 0..100 {
        let t = Instant::now();
        src.insert(base, 'z');
        tree.edit(&InputEdit {
            start_byte: base,
            old_end_byte: base,
            new_end_byte: base + 1,
            start_position: Point::new(at_line, k),
            old_end_position: Point::new(at_line, k),
            new_end_position: Point::new(at_line, k + 1),
        });
        let t1 = Instant::now();
        tree = parser.parse(&src, Some(&tree)).unwrap();
        reparse.push(ms(t1));
        let view = 0..line_start(&src, VIEW_LINES);
        highlight(&hq, &tree, &src, view);
        per_key.push(ms(t));
        base += 1;
    }
    p!("差分の再解析（1 文字）: {}", summary(reparse));
    p!("1 キー（再解析 ＋ 画面の分のハイライト）: {}", summary(per_key));
    let file = format!("ts-bench-result-{}.txt", std::env::consts::OS);
    std::fs::write(&file, &out).unwrap();
    println!("保存した: {file}");
}
