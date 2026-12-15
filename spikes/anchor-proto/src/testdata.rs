//! テストとベンチマーク用のデータ生成（rope-compare スパイクの生成器を簡略化したもの）。

use std::ops::Range;

use crop::Rope;

/// 再現性のための小さな擬似乱数（xorshift64*）。
#[derive(Clone)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed.max(1))
    }
    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    pub fn below(&mut self, n: usize) -> usize {
        (self.next_u64() % n as u64) as usize
    }
    pub fn chance(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }
    pub fn pick<'a, T>(&mut self, xs: &'a [T]) -> &'a T {
        &xs[self.below(xs.len())]
    }
}

pub const NEEDLE: &str = "anchor";

const ASCII_WORDS: &[&str] = &[
    "fn", "let", "mut", "self", "buffer", NEEDLE, "rope", "insert", "delete", "line", "offset",
    "Some(x)", "None", "match", "impl", "pub", "{", "}", "(", ");", "0", "42", "\"text\"", "//",
];
const JA_WORDS: &[&str] =
    &["日本語", "のテキスト", "を編集する", "。", "、", "バッファ", "カーソル位置", "〜", "①"];
const WIDE_CHARS: &[&str] = &["😀", "𠮷", "🍣"];

/// コード、日本語のコメント、絵文字を含むテキストを生成する。
pub fn gen_corpus(lines: usize, seed: u64) -> String {
    let mut rng = Rng::new(seed);
    let mut s = String::with_capacity(lines * 45);
    for _ in 0..lines {
        match rng.below(100) {
            0..10 => {}
            10..70 => {
                s.extend(std::iter::repeat_n(' ', rng.below(4) * 4));
                for i in 0..(1 + rng.below(10)) {
                    if i > 0 {
                        s.push(' ');
                    }
                    s.push_str(rng.pick(ASCII_WORDS));
                }
            }
            70..95 => {
                s.push_str("// ");
                for _ in 0..(1 + rng.below(6)) {
                    s.push_str(rng.pick(JA_WORDS));
                }
            }
            _ => {
                s.push_str("log: ");
                s.push_str(rng.pick(WIDE_CHARS));
                s.push_str(rng.pick(JA_WORDS));
            }
        }
        s.push('\n');
    }
    s
}

/// 編集操作: `range` を `text` で置き換える（挿入は空の範囲、削除は空の文字列）。
#[derive(Clone, Debug)]
pub struct Op {
    pub range: Range<usize>,
    pub text: String,
}

fn floor_boundary(r: &Rope, mut b: usize) -> usize {
    while !r.is_char_boundary(b) {
        b -= 1;
    }
    b
}

fn snippet(rng: &mut Rng) -> String {
    let mut t = String::new();
    for _ in 0..(1 + rng.below(3)) {
        match rng.below(10) {
            0..5 => t.push_str(rng.pick(ASCII_WORDS)),
            5..8 => t.push_str(rng.pick(JA_WORDS)),
            8 => t.push_str(rng.pick(WIDE_CHARS)),
            _ => t.push('\n'),
        }
        if rng.chance(50) {
            t.push(' ');
        }
    }
    t
}

/// 打鍵: 行頭に移動して 1 文字ずつ入力し、ときどき Backspace する。`jump_every` 打鍵ごとに別の行へ移る。
pub fn gen_typing_ops(base: &str, n: usize, jump_every: usize, seed: u64) -> Vec<Op> {
    let mut rng = Rng::new(seed);
    let mut r = Rope::from(base);
    let typed: Vec<char> = "let バッファ = anchor(位置); // 😀\n".chars().collect();
    let mut ops = Vec::with_capacity(n);
    let mut cursor = 0;
    let mut history: Vec<usize> = Vec::new();
    for i in 0..n {
        if i % jump_every == 0 {
            let line = rng.below(r.line_len().max(1));
            cursor = r.byte_of_line(line);
            history.clear();
        }
        let op = if !history.is_empty() && rng.chance(8) {
            let len = history.pop().unwrap();
            cursor -= len;
            Op { range: cursor..cursor + len, text: String::new() }
        } else {
            let s = typed[i % typed.len()].to_string();
            let at = cursor;
            cursor += s.len();
            history.push(s.len());
            Op { range: at..at, text: s }
        };
        r.replace(op.range.clone(), &op.text);
        ops.push(op);
    }
    ops
}

/// ランダムな挿入・削除・置換（貼り付けや、外部での変更を差分で取り込む場合を想定）。
pub fn gen_random_ops(base: &str, n: usize, seed: u64) -> Vec<Op> {
    let mut rng = Rng::new(seed);
    let mut r = Rope::from(base);
    let mut ops = Vec::with_capacity(n);
    for _ in 0..n {
        let len = r.byte_len();
        let start = floor_boundary(&r, rng.below(len + 1));
        let op = match rng.below(10) {
            // 挿入
            0..5 => Op { range: start..start, text: snippet(&mut rng) },
            // 削除
            5..8 => {
                let end = floor_boundary(&r, (start + 1 + rng.below(80)).min(len));
                Op { range: start..end.max(start), text: String::new() }
            }
            // 置換
            _ => {
                let end = floor_boundary(&r, (start + 1 + rng.below(40)).min(len));
                Op { range: start..end.max(start), text: snippet(&mut rng) }
            }
        };
        r.replace(op.range.clone(), &op.text);
        ops.push(op);
    }
    ops
}

/// 文字境界上のランダムな位置。
pub fn random_positions(text: &str, n: usize, seed: u64) -> Vec<usize> {
    let mut rng = Rng::new(seed);
    (0..n)
        .map(|_| {
            let mut b = rng.below(text.len() + 1);
            while !text.is_char_boundary(b) {
                b -= 1;
            }
            b
        })
        .collect()
}
