//! Markdown の段落の中の文法（tree-sitter-md の inline）。syake が実行時に読み込む（grammars/abi の取り決め）。
//! ブロックの文法（markdown）が、段落、見出し、表のセルに埋め込む。ハイライトの問い合わせは、emacs の
//! markdown-mode に合わせて自分で書いた（`queries/highlights.scm`）。段落の中の HTML のタグは、HTML の文法を埋め込む
//! （`queries/injections.scm`）

pub const HIGHLIGHTS: &str = include_str!("../queries/highlights.scm");
pub const INJECTIONS: &str = include_str!("../queries/injections.scm");

syake_grammar::export!(tree_sitter_md::INLINE_LANGUAGE, HIGHLIGHTS, INJECTIONS);

#[cfg(test)]
mod tests {
    use tree_sitter::{Parser, Query, QueryCursor, StreamingIterator};

    /// 文字列ごとの、付いた名前（syake と同じく、同じ範囲なら問い合わせの中で先に書いた方）
    fn names(src: &str) -> Vec<(String, String)> {
        let lang = tree_sitter_md::INLINE_LANGUAGE.into();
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
            items.push((cap.node.start_byte(), cap.node.end_byte(), m.pattern_index, name.to_string()));
        }
        items.sort();
        items.dedup_by(|b, a| (a.0, a.1) == (b.0, b.1));
        items.into_iter().map(|(s, e, _, n)| (src[s..e].to_string(), n)).collect()
    }

    #[test]
    fn 問い合わせを文法で読める() {
        let lang = tree_sitter_md::INLINE_LANGUAGE.into();
        Query::new(&lang, super::HIGHLIGHTS).unwrap();
        Query::new(&lang, super::INJECTIONS).unwrap();
    }

    #[test]
    fn 数式に色を付け_金額は数えない() {
        let math = |src: &str| names(src).into_iter().filter(|x| x.1 == "markup.raw").map(|x| x.0).collect::<Vec<_>>();
        assert_eq!(math("a $x^2$ と $$\\sum_i$$ と $y$。"), ["$x^2$", "$$\\sum_i$$", "$y$"]);
        assert!(math("それは $5 で、これは $ 6 です").is_empty());
        assert!(math("$5 and $6").is_empty());
    }

    #[test]
    fn 強調とコードとリンクに色を付ける() {
        let src = "*斜体* と **太字** と ~~消し~~ と `code` と [リンク](https://a.b \"題\") と ![画像](p.png) と <https://c.d> と [参照][r] と <!-- c --> と <br>";
        let got = names(src);
        for (text, name) in [
            ("*斜体*", "markup.italic"),
            ("**太字**", "markup.strong"),
            ("~~消し~~", "markup.strikethrough"),
            ("*", "markup.delimiter"),
            ("`code`", "markup.raw"),
            ("`", "markup.delimiter"),
            ("リンク", "markup.link"),
            ("https://a.b", "markup.link.url"),
            ("\"題\"", "comment"),
            ("画像", "markup.link"),
            ("!", "markup.delimiter"),
            ("<https://c.d>", "markup.link.url"),
            ("[r]", "markup.link.label"),
            ("<!-- c -->", "comment"),
        ] {
            assert!(got.iter().any(|(t, n)| t == text && n == name), "{text} が {name} でない: {got:?}");
        }
    }
}
