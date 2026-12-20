//! シェル（bash）の文法（tree-sitter-bash）。syake が実行時に読み込む（grammars/abi の取り決め）。
//! ハイライトの問い合わせは、文法のクレートのものの前に、`local` や `declare` などのキーワードを足す
//! （`queries/highlights.scm`。先に書いた方が勝つ）。sh と zsh のファイルにも使う

use std::sync::OnceLock;

static QUERY: OnceLock<String> = OnceLock::new();

pub fn highlights() -> &'static str {
    syake_grammar::join(&QUERY, &[include_str!("../queries/highlights.scm"), tree_sitter_bash::HIGHLIGHT_QUERY])
}

syake_grammar::export!(tree_sitter_bash::LANGUAGE, highlights());

#[cfg(test)]
mod tests {
    use tree_sitter::{Parser, Query, QueryCursor, StreamingIterator};

    /// 文字列ごとの、付いた名前（syake と同じく、同じ範囲なら問い合わせの中で先に書いた方）
    fn names(src: &str) -> Vec<(String, String)> {
        let lang = tree_sitter_bash::LANGUAGE.into();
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
        Query::new(&tree_sitter_bash::LANGUAGE.into(), super::highlights()).unwrap();
    }

    #[test]
    fn キーワードとコマンドと文字列に色を付ける() {
        let src = "#!/bin/bash\n# c\nf() {\n  local a=\"x\"\n  if [ -n \"$a\" ]; then echo 'y' | grep -q y; fi\n}\nexport B=1\n";
        check(
            &names(src),
            &[
                ("#!/bin/bash", "comment"),
                ("# c", "comment"),
                ("f", "function"),
                ("local", "keyword"),
                ("\"x\"", "string"),
                ("if", "keyword"),
                ("then", "keyword"),
                ("echo", "function"),
                ("'y'", "string"),
                ("-q", "constant"),
                ("fi", "keyword"),
                ("export", "keyword"),
            ],
        );
    }
}
