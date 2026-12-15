//! ropey と crop を同じインタフェースで比較するためのアダプタと、テストデータの生成。
//!
//! syake-editor のバッファ層は「バイトオフセット」を内部の位置の単位にする想定（concept-r3 §4-4）。
//! そのため、共通インタフェース [`TextRope`] もバイトオフセットで定義している。
//! ropey 1.x は文字（char）インデックスの API なので、アダプタ内で byte⇔char の変換が入る。
//! これも「エディタから使ったときのコスト」として計測に含める。

use std::ops::Range;

/// エディタのバッファ層が Rope に求める操作。位置はすべて UTF-8 のバイトオフセット。
///
/// 行の数え方: 行区切りは `\n` のみ。行数は `\n` の数 + 1（`"a\n"` は 2 行で、最終行は空）。
pub trait TextRope: Clone {
    const NAME: &'static str;

    fn from_str(s: &str) -> Self;
    fn len_bytes(&self) -> usize;
    fn insert(&mut self, byte: usize, text: &str);
    fn delete(&mut self, range: Range<usize>);
    fn line_count(&self) -> usize;
    /// `line` 行目の先頭のバイトオフセット（`line < line_count()`）。
    fn line_to_byte(&self, line: usize) -> usize;
    fn byte_to_line(&self, byte: usize) -> usize;
    /// LSP 用: バイトオフセット → UTF-16 のコードユニットのオフセット。
    fn byte_to_utf16(&self, byte: usize) -> usize;
    /// LSP 用: UTF-16 のコードユニットのオフセット → バイトオフセット。
    fn utf16_to_byte(&self, utf16: usize) -> usize;
    /// `byte` 以下で最も近い文字境界。
    fn floor_char_boundary(&self, byte: usize) -> usize;
    fn append_slice(&self, range: Range<usize>, out: &mut String);
    fn for_each_chunk(&self, f: impl FnMut(&str));

    /// `line` 行目のバイト範囲（行末の `\n` を含む）。
    fn line_range(&self, line: usize) -> Range<usize> {
        let start = self.line_to_byte(line);
        let end = if line + 1 < self.line_count() {
            self.line_to_byte(line + 1)
        } else {
            self.len_bytes()
        };
        start..end
    }

    fn contents(&self) -> String {
        let mut s = String::with_capacity(self.len_bytes());
        self.for_each_chunk(|c| s.push_str(c));
        s
    }
}

// ---------------------------------------------------------------------------
// ropey
// ---------------------------------------------------------------------------

#[derive(Clone)]
pub struct RopeyRope(pub ropey::Rope);

impl TextRope for RopeyRope {
    const NAME: &'static str = "ropey 1.6.1";

    fn from_str(s: &str) -> Self {
        Self(ropey::Rope::from_str(s))
    }
    fn len_bytes(&self) -> usize {
        self.0.len_bytes()
    }
    fn insert(&mut self, byte: usize, text: &str) {
        let c = self.0.byte_to_char(byte);
        self.0.insert(c, text);
    }
    fn delete(&mut self, range: Range<usize>) {
        let s = self.0.byte_to_char(range.start);
        let e = self.0.byte_to_char(range.end);
        self.0.remove(s..e);
    }
    fn line_count(&self) -> usize {
        // LF のみを行区切りにしているので「\n の数 + 1」になる。
        self.0.len_lines()
    }
    fn line_to_byte(&self, line: usize) -> usize {
        self.0.line_to_byte(line)
    }
    fn byte_to_line(&self, byte: usize) -> usize {
        self.0.byte_to_line(byte)
    }
    fn byte_to_utf16(&self, byte: usize) -> usize {
        self.0.char_to_utf16_cu(self.0.byte_to_char(byte))
    }
    fn utf16_to_byte(&self, utf16: usize) -> usize {
        self.0.char_to_byte(self.0.utf16_cu_to_char(utf16))
    }
    fn floor_char_boundary(&self, byte: usize) -> usize {
        self.0.char_to_byte(self.0.byte_to_char(byte))
    }
    fn append_slice(&self, range: Range<usize>, out: &mut String) {
        for c in self.0.byte_slice(range).chunks() {
            out.push_str(c);
        }
    }
    fn for_each_chunk(&self, mut f: impl FnMut(&str)) {
        for c in self.0.chunks() {
            f(c);
        }
    }
}

// ---------------------------------------------------------------------------
// crop
// ---------------------------------------------------------------------------

#[derive(Clone)]
pub struct CropRope(pub crop::Rope);

impl TextRope for CropRope {
    const NAME: &'static str = "crop 0.4.3";

    fn from_str(s: &str) -> Self {
        Self(crop::Rope::from(s))
    }
    fn len_bytes(&self) -> usize {
        self.0.byte_len()
    }
    fn insert(&mut self, byte: usize, text: &str) {
        self.0.insert(byte, text);
    }
    fn delete(&mut self, range: Range<usize>) {
        self.0.delete(range);
    }
    fn line_count(&self) -> usize {
        // crop の line_len() は末尾の改行の後ろを行として数えない（"a\n" → 1）。
        // ropey と意味をそろえるため「末尾までの \n の数 + 1」で数える。
        self.0.line_of_byte(self.0.byte_len()) + 1
    }
    fn line_to_byte(&self, line: usize) -> usize {
        self.0.byte_of_line(line)
    }
    fn byte_to_line(&self, byte: usize) -> usize {
        self.0.line_of_byte(byte)
    }
    fn byte_to_utf16(&self, byte: usize) -> usize {
        self.0.utf16_code_unit_of_byte(byte)
    }
    fn utf16_to_byte(&self, utf16: usize) -> usize {
        self.0.byte_of_utf16_code_unit(utf16)
    }
    fn floor_char_boundary(&self, byte: usize) -> usize {
        let mut b = byte;
        while !self.0.is_char_boundary(b) {
            b -= 1;
        }
        b
    }
    fn append_slice(&self, range: Range<usize>, out: &mut String) {
        for c in self.0.byte_slice(range).chunks() {
            out.push_str(c);
        }
    }
    fn for_each_chunk(&self, mut f: impl FnMut(&str)) {
        for c in self.0.chunks() {
            f(c);
        }
    }
}

// ---------------------------------------------------------------------------
// 乱数とテストデータ
// ---------------------------------------------------------------------------

/// 再現性のための小さな擬似乱数（xorshift64*）。外部クレートに依存しないため自前で持つ。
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
    /// 0..n の一様乱数（n > 0）。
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

const ASCII_WORDS: &[&str] = &[
    "fn", "let", "mut", "self", "buffer", "anchor", "rope", "insert", "delete", "line", "offset",
    "Some(x)", "None", "match", "impl", "pub", "struct", "=>", "{", "}", "(", ");", "&mut", "0",
    "42", "\"text\"", "//", "if", "else", "return", "Vec<u8>", "String", "usize", "::",
];

const JA_WORDS: &[&str] = &[
    "日本語", "のテキスト", "を編集する", "。", "、", "バッファ", "カーソル位置", "全角文字",
    "ひらがな", "カタカナ", "漢字", "〜", "①", "「引用」", "（括弧）", "変換", "表示幅",
];

const WIDE_CHARS: &[&str] = &["😀", "𠮷", "👍🏽", "🍣", "𩸽"]; // UTF-16 でサロゲートペアになる文字

/// エディタで開くソースやログを模した、日本語と絵文字を含むテキストを生成する。
pub fn gen_corpus(lines: usize, seed: u64) -> String {
    let mut rng = Rng::new(seed);
    let mut s = String::with_capacity(lines * 50);
    for _ in 0..lines {
        let kind = rng.below(100);
        if kind < 10 {
            // 空行
        } else if kind < 70 {
            // コード風の ASCII 行
            let indent = rng.below(5) * 4;
            s.extend(std::iter::repeat_n(' ', indent));
            for i in 0..(1 + rng.below(12)) {
                if i > 0 {
                    s.push(' ');
                }
                s.push_str(rng.pick(ASCII_WORDS));
            }
        } else if kind < 95 {
            // 日本語を含む行（コメントやログのメッセージ）
            s.push_str("// ");
            for _ in 0..(1 + rng.below(8)) {
                if rng.chance(30) {
                    s.push_str(rng.pick(ASCII_WORDS));
                    s.push(' ');
                } else {
                    s.push_str(rng.pick(JA_WORDS));
                }
            }
        } else {
            // 絵文字やサロゲートペアの文字を含む行
            s.push_str("log: ");
            for _ in 0..(1 + rng.below(4)) {
                s.push_str(rng.pick(WIDE_CHARS));
                s.push_str(rng.pick(JA_WORDS));
            }
        }
        s.push('\n');
    }
    s
}

/// テキストに対する編集操作。位置はバイトオフセット。
#[derive(Clone, Debug)]
pub enum Op {
    Insert(usize, String),
    Delete(Range<usize>),
}

pub fn apply<R: TextRope>(r: &mut R, op: &Op) {
    match op {
        Op::Insert(at, text) => r.insert(*at, text),
        Op::Delete(range) => r.delete(range.clone()),
    }
}

fn random_snippet(rng: &mut Rng) -> String {
    let mut t = String::new();
    for _ in 0..(1 + rng.below(4)) {
        match rng.below(10) {
            0..=4 => t.push_str(rng.pick(ASCII_WORDS)),
            5..=7 => t.push_str(rng.pick(JA_WORDS)),
            8 => t.push_str(rng.pick(WIDE_CHARS)),
            _ => t.push('\n'),
        }
        if rng.chance(50) {
            t.push(' ');
        }
    }
    t
}

/// 「打鍵」を模した操作列: ある行の先頭に移動して 1 文字ずつ入力し、ときどき Backspace と改行を入れる。
/// 200 打鍵ごとに別の行へ移動する。
///
/// 操作の位置は ropey で計算する（計測の対象外）。両実装とも同じ内容になるので、同じ操作列をそのまま再生できる。
pub fn gen_typing_ops(base: &str, n: usize, seed: u64) -> Vec<Op> {
    let mut rng = Rng::new(seed);
    let mut r = RopeyRope::from_str(base);
    let typed: Vec<char> = "let バッファ = rope.insert(位置, \"テキスト\"); // 😀 確認\n"
        .chars()
        .collect();
    let mut ops = Vec::with_capacity(n);
    let mut cursor = 0;
    let mut history: Vec<usize> = Vec::new(); // 直前に入力した文字のバイト長（Backspace 用）
    for i in 0..n {
        if i % 200 == 0 {
            let line = rng.below(r.line_count());
            cursor = r.line_to_byte(line);
            history.clear();
        }
        let op = if !history.is_empty() && rng.chance(8) {
            let len = history.pop().unwrap();
            cursor -= len;
            Op::Delete(cursor..cursor + len)
        } else {
            let ch = typed[i % typed.len()];
            let mut buf = [0u8; 4];
            let s = ch.encode_utf8(&mut buf).to_string();
            let at = cursor;
            cursor += s.len();
            history.push(s.len());
            Op::Insert(at, s)
        };
        apply(&mut r, &op);
        ops.push(op);
    }
    ops
}

/// ランダムな位置への挿入と削除（貼り付けや、エージェントの変更をリロードしたときの差分適用を想定）。
pub fn gen_random_edit_ops(base: &str, n: usize, seed: u64) -> Vec<Op> {
    let mut rng = Rng::new(seed);
    let mut r = RopeyRope::from_str(base);
    let mut ops = Vec::with_capacity(n);
    for _ in 0..n {
        let len = r.len_bytes();
        let op = if len == 0 || rng.chance(60) {
            let at = r.floor_char_boundary(rng.below(len + 1));
            Op::Insert(at, random_snippet(&mut rng))
        } else {
            let start = r.floor_char_boundary(rng.below(len));
            let end = r.floor_char_boundary((start + 1 + rng.below(80)).min(len));
            if end <= start {
                Op::Insert(start, random_snippet(&mut rng))
            } else {
                Op::Delete(start..end)
            }
        };
        apply(&mut r, &op);
        ops.push(op);
    }
    ops
}

/// 位置の変換を計測するための、文字境界上のランダムな位置。(バイトオフセット, UTF-16 オフセット) の組。
pub fn sample_positions(text: &str, n: usize, seed: u64) -> Vec<(usize, usize)> {
    let mut rng = Rng::new(seed);
    let mut bytes: Vec<usize> = (0..n)
        .map(|_| {
            let mut b = rng.below(text.len() + 1);
            while !text.is_char_boundary(b) {
                b -= 1;
            }
            b
        })
        .collect();
    bytes.sort_unstable();
    // 1 回の走査で UTF-16 のオフセットを求める。
    let mut out = Vec::with_capacity(n);
    let mut utf16 = 0;
    let mut chars = text.char_indices().peekable();
    for b in bytes {
        while let Some(&(i, c)) = chars.peek() {
            if i >= b {
                break;
            }
            utf16 += c.len_utf16();
            chars.next();
        }
        out.push((b, utf16));
    }
    // 計測時のアクセス順をランダムにする。
    for i in (1..out.len()).rev() {
        let j = rng.below(i + 1);
        out.swap(i, j);
    }
    out
}
