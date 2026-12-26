//! PHPDoc（`/** … */`）の文法（claytonrcarter の tree-sitter-phpdoc）。syake が実行時に読み込む（grammars/abi の
//! 取り決め）。ファイルの言語ではなく、PHP の文法が、コメントの中に埋め込む（grammars/php の `injections-phpdoc.scm`）。
//! ハイライトの問い合わせは、emacs の php-mode に合わせて自分で書いた（`queries/`）
//!
//! crates.io に無いので、C のソースだけを `vendor/` に取り込んだ（コミット
//! 12d50307e6c02e5f4f876fa6cf2edea1f7808c0d の src/ のまま。MIT。`vendor/LICENSE`）

use tree_sitter_language::LanguageFn;

unsafe extern "C" {
    fn tree_sitter_phpdoc() -> *const ();
}

/// tree-sitter の言語
// SAFETY: tree-sitter の CLI が作った言語の関数
pub const LANGUAGE: LanguageFn = unsafe { LanguageFn::from_raw(tree_sitter_phpdoc) };

pub const HIGHLIGHTS: &str = include_str!("../queries/highlights.scm");

syake_grammar::export!(LANGUAGE, HIGHLIGHTS);

#[cfg(test)]
mod tests {
    use tree_sitter::{Parser, Query, QueryCursor, StreamingIterator};

    /// 文字列ごとの、付いた名前（syake と同じく、同じ範囲なら問い合わせの中で先に書いた方。`_` で始まる名前は除く）
    fn names(src: &str) -> Vec<(String, String)> {
        let lang = super::LANGUAGE.into();
        let q = Query::new(&lang, super::HIGHLIGHTS).unwrap();
        let mut p = Parser::new();
        p.set_language(&lang).unwrap();
        let tree = p.parse(src, None).unwrap();
        let mut c = QueryCursor::new();
        let mut caps = c.captures(&q, tree.root_node(), src.as_bytes());
        let mut items = Vec::new();
        while let Some((m, i)) = caps.next() {
            let cap = m.captures()[*i];
            let name = q.capture_names()[cap.index as usize];
            if !name.starts_with('_') {
                items.push((cap.node.start_byte(), cap.node.end_byte(), m.pattern_index, name.to_string()));
            }
        }
        items.sort();
        items.dedup_by(|b, a| (a.0, a.1) == (b.0, b.1));
        items.into_iter().map(|(s, e, _, n)| (src[s..e].trim_end().to_string(), n)).collect()
    }

    fn check(got: &[(String, String)], want: &[(&str, &str)]) {
        for (text, name) in want {
            assert!(got.iter().any(|(t, n)| t == text && n == name), "{text} が {name} でない: {got:?}");
        }
    }

    #[test]
    fn タグと型と変数に色を付ける() {
        let src = "/**\n * 説明の文。\n *\n * @param array<string, Foo\\Bar> $xs 並び\n * @return int|null 結果\n * @see https://example.com/\n * @since 1.2.0\n */";
        check(
            &names(src),
            &[
                ("@param", "attribute"),
                ("string", "type"),
                ("Foo\\Bar", "type"),
                ("$xs", "constant"),
                ("@return", "attribute"),
                ("int", "type"),
                ("null", "type"),
                ("https://example.com/", "markup.link.url"),
                ("1.2.0", "constant"),
            ],
        );
    }
}
