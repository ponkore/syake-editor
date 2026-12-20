//! Scheme の文法（tree-sitter-scheme）。syake が実行時に読み込む（grammars/abi の取り決め）。
//! ハイライトの問い合わせは、emacs の scheme-mode に合わせて自分で書いた（`queries/highlights.scm`）。
//! 文法のクレートのものは、リストの先頭をすべて関数の呼び出しとして色を付けるので使わない

pub const HIGHLIGHTS: &str = include_str!("../queries/highlights.scm");

syake_grammar::export!(tree_sitter_scheme::LANGUAGE, HIGHLIGHTS);

#[cfg(test)]
mod tests {
    use tree_sitter::{Parser, Query, QueryCursor, StreamingIterator};

    /// 文字列ごとの、付いた名前（syake と同じく、同じ範囲なら問い合わせの中で先に書いた方。`_` で始まる名前は除く）
    fn names(src: &str) -> Vec<(String, String)> {
        let lang = tree_sitter_scheme::LANGUAGE.into();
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
        items.into_iter().map(|(s, e, _, n)| (src[s..e].to_string(), n)).collect()
    }

    fn has(got: &[(String, String)], text: &str, name: &str) -> bool {
        got.iter().any(|(t, n)| t == text && n == name)
    }

    #[test]
    fn 問い合わせを文法で読める() {
        Query::new(&tree_sitter_scheme::LANGUAGE.into(), super::HIGHLIGHTS).unwrap();
    }

    #[test]
    fn emacs_の_scheme_mode_のように色を付ける() {
        let src = r#"; コメント
#| ブロック |#
(define (add a b) (+ a b))
(define pi 3.14)
(define-syntax swap! (syntax-rules () [(_ x y) (let ([t x]) (set! x y) (set! y t))]))
(define-command! "hello" "挨拶" (lambda () (insert! "hi\n") (put-face! 0 2 'error)))
(let loop ([i 0]) (when (< i 3) (loop (+ i 1))))
(cond [(null? xs) #t] [else #\a])
#;(ignored form)
(f #:key 1)
"#;
        let got = names(src);
        for (text, name) in [
            ("; コメント", "comment"),
            ("#| ブロック |#", "comment"),
            ("#;(ignored form)", "comment"),
            ("define", "keyword"),
            ("add", "function"),
            ("pi", "function"),
            ("3.14", "constant"),
            ("define-syntax", "keyword"),
            ("swap!", "function"),
            ("syntax-rules", "keyword"),
            ("let", "keyword"),
            ("set!", "keyword"),
            ("define-command!", "keyword"),
            ("\"hello\"", "string"),
            ("\\n", "escape"),
            ("lambda", "keyword"),
            ("error", "constant"),
            ("when", "keyword"),
            ("cond", "keyword"),
            ("else", "keyword"),
            ("#t", "constant"),
            ("#\\a", "constant"),
            ("#:key", "constant"),
        ] {
            assert!(has(&got, text, name), "{text} が {name} でない: {got:?}");
        }
        // 関数の呼び出しと、let で束ねる名前には色を付けない（emacs と同じ）
        for text in ["+", "insert!", "put-face!", "loop", "t", "x", "null?", "f", "a"] {
            assert!(!got.iter().any(|(t, _)| t == text), "{text} に色が付いた: {got:?}");
        }
    }
}
