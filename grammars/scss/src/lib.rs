//! SCSS の文法（tree-sitter-scss）。syake が実行時に読み込む（grammars/abi の取り決め）。
//! SCSS の文法は CSS の文法を広げたものなので、ハイライトの問い合わせは、SCSS の分（文法のクレートのものと、
//! `queries/highlights.scm` で足した分）の後に、CSS の問い合わせ（grammars/css で足した分と、tree-sitter-css のもの）を
//! 重ねる（先に書いた方が勝つ）

use std::sync::OnceLock;

use tree_sitter_language::LanguageFn;

unsafe extern "C" {
    fn tree_sitter_scss() -> *const ();
}

/// SCSS の言語（tree-sitter-scss の C の関数。クレートの Rust の関数は tree-sitter の版に縛られるので使わない）
pub const LANGUAGE: LanguageFn = unsafe { LanguageFn::from_raw(tree_sitter_scss) };

static QUERY: OnceLock<String> = OnceLock::new();

pub fn highlights() -> &'static str {
    syake_grammar::join(
        &QUERY,
        &[
            include_str!("../queries/highlights.scm"),
            tree_sitter_scss::HIGHLIGHTS_QUERY,
            include_str!("../../css/queries/highlights.scm"),
            tree_sitter_css::HIGHLIGHTS_QUERY,
        ],
    )
}

syake_grammar::export!(LANGUAGE, highlights());

#[cfg(test)]
mod tests {
    use tree_sitter::{Parser, Query, QueryCursor, StreamingIterator};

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
            items.push((cap.node.start_byte(), cap.node.end_byte(), m.pattern_index, name.to_string()));
        }
        items.sort();
        items.dedup_by(|b, a| (a.0, a.1) == (b.0, b.1));
        items.into_iter().map(|(s, e, _, n)| (src[s..e].to_string(), n)).collect()
    }

    fn check(got: &[(String, String)], want: &[(&str, &str)]) {
        for (text, name) in want {
            assert!(got.iter().any(|(t, n)| t == text && n == name), "{text} が {name} でない: {got:?}");
        }
    }

    #[test]
    fn 問い合わせを文法で読める() {
        Query::new(&super::LANGUAGE.into(), super::highlights()).unwrap();
    }

    #[test]
    fn 変数と入れ子とミックスインに色を付ける() {
        let src = "// c\n$blue: #056ef0;\n@mixin pad($n) { padding: $n; }\n.nav {\n  color: $blue;\n  &:hover { @include pad(2px); }\n  ul { margin: 0; }\n}\n";
        check(
            &names(src),
            &[
                ("// c", "comment"),
                ("$blue", "attribute"),
                ("@mixin", "keyword"),
                ("pad", "function"),
                ("@include", "keyword.import"),
                ("nav", "function"),
                ("color", "attribute"),
                ("#056ef0", "string.special"),
                ("ul", "tag"),
                ("hover", "attribute"),
            ],
        );
    }
}
