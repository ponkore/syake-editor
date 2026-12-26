//! AsciiDoc のブロックの文法（cathaysia の tree-sitter-asciidoc）。syake が実行時に読み込む（grammars/abi の取り決め）。
//! ハイライトと埋め込みの問い合わせは、emacs の adoc-mode に合わせて自分で書いた（`queries/`。上流の問い合わせは
//! nvim の述語を使うので）。段落の中（強調、等幅、リンク）は asciidoc-inline の文法を、`[source,rust]` のブロックは
//! その言語の文法を埋め込む
//!
//! tree-sitter-asciidoc は、古い形（`language()` が tree-sitter の `Language` を返す）なので、C の関数を直接使う

use tree_sitter_language::LanguageFn;

// C のライブラリ（tree-sitter-asciidoc の build.rs がコンパイルしたもの）をリンクする
extern crate tree_sitter_asciidoc;

unsafe extern "C" {
    fn tree_sitter_asciidoc() -> *const ();
}

/// tree-sitter の言語
// SAFETY: tree-sitter の CLI が作った言語の関数
pub const LANGUAGE: LanguageFn = unsafe { LanguageFn::from_raw(tree_sitter_asciidoc) };

pub const HIGHLIGHTS: &str = include_str!("../queries/highlights.scm");
pub const INJECTIONS: &str = include_str!("../queries/injections.scm");

syake_grammar::export!(LANGUAGE, HIGHLIGHTS, INJECTIONS);

#[cfg(test)]
mod tests {
    use tree_sitter::{Parser, Query, QueryCursor, StreamingIterator};

    /// 文字列ごとの、付いた名前（syake と同じく、同じ範囲なら問い合わせの中で先に書いた方）
    fn names(src: &str) -> Vec<(String, String)> {
        let lang = super::LANGUAGE.into();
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

    fn check(got: &[(String, String)], want: &[(&str, &str)]) {
        for (text, name) in want {
            assert!(got.iter().any(|(t, n)| t == text && n == name), "{text:?} が {name} でない: {got:?}");
        }
    }

    #[test]
    fn 問い合わせを文法で読める() {
        let lang = super::LANGUAGE.into();
        Query::new(&lang, super::HIGHLIGHTS).unwrap();
        Query::new(&lang, super::INJECTIONS).unwrap();
    }

    #[test]
    fn 見出しとコメントとリストとブロックに色を付ける() {
        let src = "= Title\n:toc: left\n\n== Section\n\n// c\n\n* item\n. one\nterm:: def\n\n[source,rust]\n----\nfn main() {}\n----\n\nimage::a.png[A]\n";
        check(
            &names(src),
            &[
                ("=", "markup.heading"),
                ("Title\n", "markup.heading"),
                ("== Section\n", "markup.heading.2"),
                ("toc", "attribute"),
                ("left", "string"),
                ("// c\n", "comment"),
                ("*", "markup.list"),
                (".", "markup.list"),
                ("term", "markup.strong"),
                ("source,rust", "attribute"),
                ("----", "markup.delimiter"),
                ("fn main() {}\n", "markup.raw"),
                ("image", "keyword"),
                ("a.png", "markup.link.url"),
            ],
        );
    }

    /// 段落とリストの項目は段落の中の文法を、`[source,rust]` はその言語の文法を埋め込む
    #[test]
    fn 埋め込む所() {
        let lang = super::LANGUAGE.into();
        let q = Query::new(&lang, super::INJECTIONS).unwrap();
        let src = "Some *bold* text.\n\n* item `x`\n\n[source,rust]\n----\nfn main() {}\n----\n";
        let mut p = Parser::new();
        p.set_language(&lang).unwrap();
        let tree = p.parse(src, None).unwrap();
        let content = q.capture_index_for_name("injection.content").unwrap();
        let mut c = QueryCursor::new();
        let mut ms = c.matches(&q, tree.root_node(), src.as_bytes());
        let mut got = Vec::new();
        while let Some(m) = ms.next() {
            for cap in m.captures().iter().filter(|c| c.index == content) {
                got.push(src[cap.node.byte_range()].to_string());
            }
        }
        assert!(got.iter().any(|t| t == "Some *bold* text.\n"), "{got:?}");
        assert!(got.iter().any(|t| t == "item `x`\n"), "{got:?}");
        assert!(got.iter().any(|t| t == "fn main() {}\n"), "{got:?}");
    }
}
