//! Markdown のブロックの文法（tree-sitter-md）。syake が実行時に読み込む（grammars/abi の取り決め）。
//! ハイライトと埋め込みの問い合わせは、emacs の markdown-mode に合わせて自分で書いた（`queries/`）。
//! 段落の中（強調、コード、リンク）は markdown-inline の文法を、```rust のコードブロックはその言語の文法を埋め込む

pub const HIGHLIGHTS: &str = include_str!("../queries/highlights.scm");
pub const INJECTIONS: &str = include_str!("../queries/injections.scm");

syake_grammar::export!(tree_sitter_md::LANGUAGE, HIGHLIGHTS, INJECTIONS);

#[cfg(test)]
mod tests {
    use tree_sitter::{Parser, Query, QueryCursor, StreamingIterator};

    /// 文字列ごとの、付いた名前（syake と同じく、同じ範囲なら問い合わせの中で先に書いた方）
    fn names(src: &str) -> Vec<(String, String)> {
        let lang = tree_sitter_md::LANGUAGE.into();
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
        items.into_iter().map(|(s, e, _, n)| (src[s..e].trim_end().to_string(), n)).collect()
    }

    #[test]
    fn 問い合わせを文法で読める() {
        let lang = tree_sitter_md::LANGUAGE.into();
        Query::new(&lang, super::HIGHLIGHTS).unwrap();
        let q = Query::new(&lang, super::INJECTIONS).unwrap();
        assert!(q.capture_index_for_name("injection.content").is_some());
        assert!(q.capture_index_for_name("injection.language").is_some());
    }

    #[test]
    fn 先頭の_front_matter_を読む() {
        let lang = tree_sitter_md::LANGUAGE.into();
        let mut p = Parser::new();
        p.set_language(&lang).unwrap();
        let src = "---
title: a
---
# h
";
        let tree = p.parse(src, None).unwrap();
        let first = tree.root_node().child(0).unwrap();
        assert_eq!((first.kind(), &src[first.byte_range()]), ("minus_metadata", "---\ntitle: a\n---\n"));
    }

    #[test]
    fn emacs_の_markdown_mode_のように色を付ける() {
        let src = "# 見出し\n\n本文\n\n> 引用\n\n- [ ] 項目\n1. 番号\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n```rust\nfn main() {}\n```\n\n<!-- メモ -->\n\n[r]: https://example.com \"題\"\n\n---\n";
        let got = names(src);
        for (text, name) in [
            ("#", "markup.delimiter"),
            ("見出し", "markup.heading.1"),
            ("> 引用", "markup.quote"),
            (">", "markup.delimiter"),
            ("-", "markup.list"),
            ("[ ]", "markup.list.unchecked"),
            ("1.", "markup.list"),
            ("a", "markup.strong"),
            ("|---|---|", "markup.delimiter"),
            ("```", "markup.delimiter"),
            ("rust", "type"),
            ("fn main() {}", "markup.raw.block"),
            ("<!-- メモ -->", "comment"),
            ("[r]", "markup.link.label"),
            ("https://example.com", "markup.link.url"),
            ("\"題\"", "comment"),
            ("---", "markup.delimiter"),
        ] {
            assert!(got.iter().any(|(t, n)| t == text && n == name), "{text} が {name} でない: {got:?}");
        }
        assert!(!got.iter().any(|(t, _)| t == "本文"), "段落には色を付けない（中は markdown-inline）: {got:?}");
    }
}
