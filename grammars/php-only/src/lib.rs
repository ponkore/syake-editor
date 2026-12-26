//! PHP だけの文法（tree-sitter-php の php_only。`<?php` が無くてもよい）。syake が実行時に読み込む
//! （grammars/abi の取り決め）。Markdown の ```php のコードブロックは `<?php` を書かないことが多いので、
//! こちらを使う（`.php` のファイルには php を使う）。問い合わせは php と同じ（HTML の埋め込みは無い）

pub const INJECTIONS: &str = concat!(
    include_str!("../../php/queries/injections-heredoc.scm"),
    "\n",
    include_str!("../../php/queries/injections-phpdoc.scm")
);

syake_grammar::export!(tree_sitter_php::LANGUAGE_PHP_ONLY, tree_sitter_php::HIGHLIGHTS_QUERY, INJECTIONS);

#[cfg(test)]
mod tests {
    use tree_sitter::{Parser, Query, QueryCursor, StreamingIterator};

    /// 文字列ごとの、付いた名前（syake と同じく、同じ範囲なら問い合わせの中で先に書いた方）
    fn names(src: &str) -> Vec<(String, String)> {
        let lang = tree_sitter_php::LANGUAGE_PHP_ONLY.into();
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
        let lang = tree_sitter_php::LANGUAGE_PHP_ONLY.into();
        Query::new(&lang, tree_sitter_php::HIGHLIGHTS_QUERY).unwrap();
        Query::new(&lang, super::INJECTIONS).unwrap();
    }

    #[test]
    fn php_のタグが無くても色を付ける() {
        let src = "$a = new Foo();\nforeach ($a as $b) { echo \"x\"; }\n";
        check(
            &names(src),
            &[
                ("new", "keyword"),
                ("Foo", "constructor"),
                ("foreach", "keyword"),
                ("echo", "keyword"),
                ("\"x\"", "string"),
            ],
        );
    }
}
