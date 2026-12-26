//! PHP の文法（tree-sitter-php の php。`<?php` の外は HTML）。syake が実行時に読み込む（grammars/abi の取り決め）。
//! ハイライトの問い合わせは文法のクレートのもの。埋め込みの問い合わせは自分で書いた（`queries/`。`<?php` の外を
//! HTML で、ヒアドキュメントの中をその言語で、`/** … */` の中を PHPDoc で）。Markdown のコードブロックには、PHP だけの文法（php-only）を使う

use std::sync::OnceLock;

static INJECTIONS: OnceLock<String> = OnceLock::new();

pub fn injections() -> &'static str {
    syake_grammar::join(
        &INJECTIONS,
        &[
            include_str!("../queries/injections-text.scm"),
            include_str!("../queries/injections-heredoc.scm"),
            include_str!("../queries/injections-phpdoc.scm"),
        ],
    )
}

syake_grammar::export!(tree_sitter_php::LANGUAGE_PHP, tree_sitter_php::HIGHLIGHTS_QUERY, injections());

#[cfg(test)]
mod tests {
    use tree_sitter::{Parser, Query, QueryCursor, StreamingIterator};

    /// 文字列ごとの、付いた名前（syake と同じく、同じ範囲なら問い合わせの中で先に書いた方）
    fn names(src: &str) -> Vec<(String, String)> {
        let lang = tree_sitter_php::LANGUAGE_PHP.into();
        let q = Query::new(&lang, tree_sitter_php::HIGHLIGHTS_QUERY).unwrap();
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
        let lang = tree_sitter_php::LANGUAGE_PHP.into();
        Query::new(&lang, tree_sitter_php::HIGHLIGHTS_QUERY).unwrap();
        let q = Query::new(&lang, super::injections()).unwrap();
        assert!(q.capture_index_for_name("injection.content").is_some());
    }

    #[test]
    fn キーワードと関数と文字列に色を付ける() {
        let src = "<p>a</p>\n<?php\n// c\nfunction f(int $x): bool { return true; }\necho 'x', f(1);\n?>\n";
        check(
            &names(src),
            &[
                ("<?php", "tag"),
                ("// c", "comment"),
                ("function", "keyword"),
                ("f", "function"),
                ("int", "type.builtin"),
                ("return", "keyword"),
                ("true", "constant.builtin"),
                ("echo", "keyword"),
                ("'x'", "string"),
                ("1", "number"),
                ("?>", "tag"),
            ],
        );
    }
}
