//! AsciiDoc の段落の中の文法（cathaysia の tree-sitter-asciidoc-inline）。syake が実行時に読み込む（grammars/abi の
//! 取り決め）。ブロックの文法（asciidoc）が、段落、リストの項目、表のセルに埋め込む。ハイライトの問い合わせは、
//! emacs の adoc-mode に合わせて自分で書いた（`queries/highlights.scm`）
//!
//! tree-sitter-asciidoc-inline は、古い形（`language()` が tree-sitter の `Language` を返す）なので、C の関数を直接使う

use tree_sitter_language::LanguageFn;

// C のライブラリ（tree-sitter-asciidoc-inline の build.rs がコンパイルしたもの）をリンクする
extern crate tree_sitter_asciidoc_inline;

unsafe extern "C" {
    fn tree_sitter_asciidoc_inline() -> *const ();
}

/// tree-sitter の言語
// SAFETY: tree-sitter の CLI が作った言語の関数
pub const LANGUAGE: LanguageFn = unsafe { LanguageFn::from_raw(tree_sitter_asciidoc_inline) };

pub const HIGHLIGHTS: &str = include_str!("../queries/highlights.scm");

syake_grammar::export!(LANGUAGE, HIGHLIGHTS);

#[cfg(test)]
mod tests {
    use tree_sitter::{Parser, Query, QueryCursor, StreamingIterator};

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
        Query::new(&super::LANGUAGE.into(), super::HIGHLIGHTS).unwrap();
    }

    #[test]
    fn 強調と等幅とリンクに色を付ける() {
        let src = "This is *bold*, _italic_, `mono` and https://example.com[Example], <<sec>> {toc} kbd:[C-x] \\*.\n";
        let got = names(src);
        check(
            &got,
            &[
                ("*bold*", "markup.strong"),
                ("_italic_", "markup.italic"),
                ("`mono`", "markup.raw"),
                ("https://example.com", "markup.link.url"),
                ("Example", "markup.link"),
                ("<<sec>>", "markup.link"),
                ("{toc}", "attribute"),
                ("kbd", "keyword"),
                ("\\*", "escape"),
            ],
        );
        // ふつうの語の中のマクロの名前（`link`）には色を付けない
        let got = names("a link here\n");
        assert!(!got.iter().any(|(t, _)| t == "link"), "{got:?}");
    }
}
