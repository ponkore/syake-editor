//! SQL の文法（DerekStride の tree-sitter-sql。crates.io では tree-sitter-sequel）。syake が実行時に読み込む
//! （grammars/abi の取り決め）。ハイライトの問い合わせは、文法のクレートのものの前に、数（文法では文字列と
//! 同じ literal）を定数の色にする分を足す（`queries/highlights.scm`。先に書いた方が勝つので、クレートの
//! 問い合わせのままでは、数も文字列の色になる）

use std::sync::OnceLock;

static QUERY: OnceLock<String> = OnceLock::new();

pub fn highlights() -> &'static str {
    syake_grammar::join(&QUERY, &[include_str!("../queries/highlights.scm"), tree_sitter_sequel::HIGHLIGHTS_QUERY])
}

syake_grammar::export!(tree_sitter_sequel::LANGUAGE, highlights());

#[cfg(test)]
mod tests {
    use tree_sitter::{Parser, Query, QueryCursor, StreamingIterator};

    fn names(src: &str) -> Vec<(String, String)> {
        let lang = tree_sitter_sequel::LANGUAGE.into();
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
        Query::new(&tree_sitter_sequel::LANGUAGE.into(), super::highlights()).unwrap();
    }

    #[test]
    fn キーワードと文字列と数に色を付ける() {
        let src = "-- c\nSELECT name, count(*) FROM users u WHERE age > 20 AND city = 'Tokyo';\n";
        check(
            &names(src),
            &[
                ("-- c", "comment"),
                ("SELECT", "keyword"),
                ("FROM", "keyword"),
                ("count", "function.call"),
                ("users", "type"),
                ("20", "number"),
                ("'Tokyo'", "string"),
            ],
        );
    }
}
