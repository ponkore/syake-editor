//! Racket の文法（tree-sitter-racket）。syake が実行時に読み込む（grammars/abi の取り決め）。
//! ハイライトの問い合わせは、emacs の racket-mode に合わせて自分で書いた（`queries/highlights.scm`）

pub const HIGHLIGHTS: &str = include_str!("../queries/highlights.scm");

/// 言語
pub const LANGUAGE: tree_sitter_language::LanguageFn = tree_sitter_racket::LANGUAGE;

syake_grammar::export!(LANGUAGE, HIGHLIGHTS);

#[cfg(test)]
mod tests {
    use tree_sitter::{Parser, Query, QueryCursor, StreamingIterator};

    /// 文字列ごとの、付いた名前（syake と同じく、同じ範囲なら問い合わせの中で先に書いた方。`_` で始まる名前は除く）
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
            if !name.starts_with('_') {
                items.push((cap.node.start_byte(), cap.node.end_byte(), m.pattern_index, name.to_string()));
            }
        }
        items.sort();
        items.dedup_by(|b, a| (a.0, a.1) == (b.0, b.1));
        items.into_iter().map(|(s, e, _, n)| (src[s..e].trim_end().to_string(), n)).collect()
    }

    fn check(got: &[(String, String)], want: &[(&str, &str)]) {
        for (text, name) in want {
            assert!(got.iter().any(|(t, n)| t == text && n == name), "{text} が {name} でない: {got:?}");
        }
    }

    /// 色を付けないもの
    fn plain(got: &[(String, String)], texts: &[&str]) {
        for text in texts {
            assert!(!got.iter().any(|(t, _)| t == text), "{text} に色が付いている: {got:?}");
        }
    }

    #[test]
    fn emacs_の_racket_mode_のように色を付ける() {
        let got = names(
            r##"#lang racket/base
(require racket/list) ; c
#;(ignored)
(define (add a #:by [b 1]) (+ a b))
(define ((curried x) y) y)
(define pi 3.14)
(struct point (px py) #:transparent)
(for/list ([i '(1 2)]) (helper i 'sym "s\n" #rx"re"))
"##,
        );
        check(
            &got,
            &[
                ("racket/base", "type"),
                ("; c", "comment"),
                ("#;(ignored)", "comment"),
                ("require", "keyword"),
                ("define", "keyword"),
                ("add", "function"),
                ("#:by", "constant"),
                ("curried", "function"),
                ("pi", "function"),
                ("struct", "keyword"),
                ("point", "type"),
                ("for/list", "keyword"),
                ("sym", "constant"),
                ("\\n", "escape"),
                ("#rx\"re\"", "string"),
            ],
        );
        plain(&got, &["helper"]);
    }
}
