//! Less の文法（tree-sitter-less）。syake が実行時に読み込む（grammars/abi の取り決め）。
//! Less の文法も CSS の文法を広げたものなので、ハイライトの問い合わせは、Less の分（`queries/highlights.scm`）の後に、
//! CSS の問い合わせを重ねる（先に書いた方が勝つ。grammars/scss と同じ）

use std::sync::OnceLock;

use tree_sitter_language::LanguageFn;
// C の関数をつなぐため（クレートの Rust の関数は tree-sitter の版に縛られるので使わない）
use tree_sitter_less as _;

unsafe extern "C" {
    fn tree_sitter_less() -> *const ();
}

/// 言語
pub const LANGUAGE: LanguageFn = unsafe { LanguageFn::from_raw(tree_sitter_less) };

static QUERY: OnceLock<String> = OnceLock::new();

pub fn highlights() -> &'static str {
    syake_grammar::join(
        &QUERY,
        &[
            include_str!("../queries/highlights.scm"),
            include_str!("../../css/queries/highlights.scm"),
            tree_sitter_css::HIGHLIGHTS_QUERY,
        ],
    )
}

syake_grammar::export!(LANGUAGE, highlights());

#[cfg(test)]
mod tests {
    use tree_sitter::{Parser, Query, QueryCursor, StreamingIterator};

    /// 文字列ごとの、付いた名前（syake と同じく、同じ範囲なら問い合わせの中で先に書いた方。`_` で始まる名前は除く）
    fn names(src: &str) -> Vec<(String, String)> {
        let lang = super::LANGUAGE.into();
        let q = Query::new(&lang, super::highlights()).unwrap();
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
    fn 変数と入れ子とミックスインに色を付ける() {
        let src = "// c\n@blue: #056ef0;\n.pad(@n) { padding: @n; }\n#main {\n  .pad(2px);\n  color: darken(@blue, 10%);\n  &:hover { margin: 0 !important; }\n  ul { margin: 0; }\n}\n@media (max-width: 10px) { .b { top: 0; } }\n";
        check(
            &names(src),
            &[
                ("// c", "comment"),
                ("@blue", "attribute"),
                ("#056ef0", "string.special"),
                ("@n", "attribute"),
                ("main", "function"),
                ("pad", "function"),
                ("color", "attribute"),
                ("darken", "function"),
                ("hover", "attribute"),
                ("!important", "keyword"),
                ("ul", "tag"),
                ("@media", "keyword"),
                ("max-width", "attribute"),
                ("b", "function"),
            ],
        );
    }
}
