//! バッファ層（docs/concept-r4.md §4-4、§4-4-1）。
//!
//! Phase 1 で次のものをここに作る:
//! - テキスト: crop（`=0.4.3`、`utf16-metric`）。**Rope の操作はこのクレートの中に閉じ込め、外には出さない**
//!   （ropey に差し替えられるようにするため）
//! - Anchor: 「オフセット ＋ 寄り方」、SortedVec の格納（`spikes/anchor-proto/` から移す）
//! - 版番号と編集ログ（バックグラウンドの処理の結果を現在の版に変換する）
//! - undo の記録（編集ログとは別に持つ）
//!
//! 位置の単位はバイトのオフセット。LSP とやりとりするときだけ UTF-16 に変換する。

use std::ops::Range;

use crop::Rope;

/// テキスト。Rope の操作はこの型の中に閉じ込める。
///
/// いまは骨格を動かすための最小限（手順 3 で Anchor、編集ログ、undo を加える）。
/// 行区切りは `\n` だけを想定する（改行コードの変換はファイルの読み書きで行う。§5-14）。
#[derive(Clone, Default)]
pub struct Buffer {
    rope: Rope,
}

impl Buffer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_text(text: &str) -> Self {
        Self { rope: Rope::from(text) }
    }

    pub fn len_bytes(&self) -> usize {
        self.rope.byte_len()
    }

    /// 行の数（「`\n` の数 + 1」。crop の `line_len()` は末尾の改行の後ろを数えないので、そろえる）。
    pub fn line_count(&self) -> usize {
        let n = self.rope.line_len();
        let ends_nl = self.len_bytes() > 0 && self.rope.byte(self.len_bytes() - 1) == b'\n';
        if n == 0 || ends_nl { n + 1 } else { n }
    }

    /// 行の内容（行区切りを含まない）。範囲外は空。
    pub fn line(&self, i: usize) -> String {
        if i < self.rope.line_len() { self.rope.line(i).to_string() } else { String::new() }
    }

    /// 行の先頭のバイトのオフセット。範囲外は末尾。
    pub fn line_start(&self, i: usize) -> usize {
        if i < self.rope.line_len() { self.rope.byte_of_line(i) } else { self.len_bytes() }
    }

    pub fn insert(&mut self, at: usize, text: &str) {
        self.rope.insert(at, text);
    }

    pub fn delete(&mut self, range: Range<usize>) {
        self.rope.delete(range);
    }

    pub fn text(&self) -> String {
        self.rope.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 行の数は改行の数に1を足す() {
        assert_eq!(Buffer::new().line_count(), 1);
        assert_eq!(Buffer::from_text("a").line_count(), 1);
        assert_eq!(Buffer::from_text("a\n").line_count(), 2);
        assert_eq!(Buffer::from_text("a\nb").line_count(), 2);
    }

    #[test]
    fn 行と編集() {
        let mut b = Buffer::from_text("ab\n日本\n");
        assert_eq!((b.line(0), b.line(1), b.line(2)), ("ab".into(), "日本".into(), String::new()));
        assert_eq!((b.line_start(1), b.line_start(2), b.line_start(9)), (3, 10, 10));
        b.insert(3, "x");
        b.delete(0..1);
        assert_eq!(b.text(), "b\nx日本\n");
    }
}
