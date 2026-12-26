//! Common Lisp の文法（tree-sitter-commonlisp）。syake が実行時に読み込む（grammars/abi の取り決め）。
//! ハイライトの問い合わせは、emacs の lisp-mode に合わせて自分で書いた（文法のクレートには無い）

pub const HIGHLIGHTS: &str = include_str!("../queries/highlights.scm");

/// 言語
pub const LANGUAGE: tree_sitter_language::LanguageFn = tree_sitter_commonlisp::LANGUAGE_COMMONLISP;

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
    fn emacs_の_lisp_mode_のように色を付ける() {
        let got = names(
            r##"(in-package :app) ; c
#| b |#
(defun add (a &optional (b 1)) "doc" (+ a b))
(DEFVAR *x* 'sym)
(defclass point () ((px :initarg :px)))
(let ((y #'car)) (when y (format t "~a" #\a)))
(loop for i in xs collect i)
(with-open-file (s "f") (helper s))
"##,
        );
        check(
            &got,
            &[
                ("; c", "comment"),
                ("#| b |#", "comment"),
                (":app", "constant"),
                ("defun", "keyword"),
                ("add", "function"),
                ("&optional", "type"),
                ("DEFVAR", "keyword"),
                ("*x*", "function"),
                ("sym", "constant"),
                ("defclass", "keyword"),
                ("point", "type"),
                (":initarg", "constant"),
                ("let", "keyword"),
                ("car", "function"),
                ("when", "keyword"),
                ("~a", "escape"),
                ("#\\a", "constant"),
                ("loop", "keyword"),
                ("collect", "keyword"),
                ("with-open-file", "keyword"),
            ],
        );
        plain(&got, &["helper", "format"]);
    }
}
