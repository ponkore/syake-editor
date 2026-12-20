//! YAML の文法（tree-sitter-yaml）。syake が実行時に読み込む（grammars/abi の取り決め）。
//! ハイライトの問い合わせは、文法のクレートのものの前に、キーを JSON のキーと同じ色（`string.special.key`）に
//! する分を足す（`queries/highlights.scm`。クレートの問い合わせでは、syake で色を付けない `@property` になる）。
//! Markdown の front matter（`---` で囲んだ先頭）にも使う

use std::sync::OnceLock;

static QUERY: OnceLock<String> = OnceLock::new();

pub fn highlights() -> &'static str {
    syake_grammar::join(&QUERY, &[include_str!("../queries/highlights.scm"), tree_sitter_yaml::HIGHLIGHTS_QUERY])
}

syake_grammar::export!(tree_sitter_yaml::LANGUAGE, highlights());

#[cfg(test)]
mod tests {
    use tree_sitter::{Parser, Query, QueryCursor, StreamingIterator};

    fn names(src: &str) -> Vec<(String, String)> {
        let lang = tree_sitter_yaml::LANGUAGE.into();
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
        Query::new(&tree_sitter_yaml::LANGUAGE.into(), super::highlights()).unwrap();
    }

    #[test]
    fn キーと値に色を付ける() {
        let src = "# c\nname: ci\non: [push]\njobs:\n  build:\n    \"runs-on\": ubuntu\n    retries: 3\n    debug: true\n    base: &b x\n    use: *b\n    run: |\n      echo hi\n";
        check(
            &names(src),
            &[
                ("# c", "comment"),
                ("name", "string.special.key"),
                ("\"runs-on\"", "string.special.key"),
                ("ci", "string"),
                ("3", "number"),
                ("true", "boolean"),
                ("b", "label"),
                ("|\n      echo hi\n", "string"),
            ],
        );
    }
}
