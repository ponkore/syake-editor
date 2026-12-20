//! C# の文法（tree-sitter-c-sharp）。syake が実行時に読み込む（grammars/abi の取り決め）。
//! ハイライトの問い合わせは文法のクレートのもの。ただし、クレートの問い合わせは後に書いたものが勝つ書き方
//! （neovim の流儀）で、先頭にすべての識別子に当たる `(identifier) @variable` がある。syake は同じ範囲なら先に書いた
//! ものを使うので、これを最後に回す。埋め込みも文法のクレートのもの（`// lang=json` などのコメントの後の文字列に、
//! JSON、HTML、CSS、JavaScript を埋め込む。正規表現、SQL、XML の文法は同梱していないので使わない）

use std::sync::OnceLock;

/// すべての識別子に当たる形（最後に回す）
const CATCH_ALL: &str = "(identifier) @variable\n";

static QUERY: OnceLock<String> = OnceLock::new();

pub fn highlights() -> &'static str {
    QUERY.get_or_init(|| {
        let q = tree_sitter_c_sharp::HIGHLIGHTS_QUERY;
        let rest = q.strip_prefix(CATCH_ALL).expect("文法のクレートの問い合わせの先頭が変わった");
        format!("{rest}\n{CATCH_ALL}")
    })
}

syake_grammar::export!(tree_sitter_c_sharp::LANGUAGE, highlights(), tree_sitter_c_sharp::INJECTIONS_QUERY);

#[cfg(test)]
mod tests {
    use tree_sitter::{Parser, Query, QueryCursor, StreamingIterator};

    /// 文字列ごとの、付いた名前（syake と同じく、同じ範囲なら問い合わせの中で先に書いた方）
    fn names(src: &str) -> Vec<(String, String)> {
        let lang = tree_sitter_c_sharp::LANGUAGE.into();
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
        let lang = tree_sitter_c_sharp::LANGUAGE.into();
        Query::new(&lang, super::highlights()).unwrap();
        Query::new(&lang, tree_sitter_c_sharp::INJECTIONS_QUERY).unwrap();
    }

    #[test]
    fn クラスとメソッドに色を付ける() {
        let src = "// c\nnamespace App;\n\npublic class Greeter\n{\n    public string Hello(int n) => $\"hi {n}\";\n    void Run() { Console.WriteLine(Hello(1)); var x = 2; }\n}\n";
        check(
            &names(src),
            &[
                ("// c", "comment"),
                ("namespace", "keyword"),
                ("public", "keyword"),
                ("class", "keyword"),
                ("Greeter", "type"),
                ("Hello", "function"),
                ("int", "type.builtin"),
                ("App", "module"),
                ("WriteLine", "function"),
                ("var", "keyword"),
                ("x", "variable"),
            ],
        );
    }
}
