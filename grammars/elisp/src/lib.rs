//! Emacs Lisp の文法（tree-sitter-elisp）。syake が実行時に読み込む（grammars/abi の取り決め）。
//! ハイライトの問い合わせは、文法のクレートのもの（特殊形式、defun と defmacro）の前に、よく使うマクロ
//! （when、dolist、defcustom、use-package など）の分を足す（`queries/highlights.scm`。先に書いた方が勝つ）

use std::sync::OnceLock;

static QUERY: OnceLock<String> = OnceLock::new();

pub fn highlights() -> &'static str {
    syake_grammar::join(&QUERY, &[include_str!("../queries/highlights.scm"), tree_sitter_elisp::HIGHLIGHTS_QUERY])
}

syake_grammar::export!(tree_sitter_elisp::LANGUAGE, highlights());

#[cfg(test)]
mod tests {
    use tree_sitter::{Parser, Query, QueryCursor, StreamingIterator};

    /// 文字列ごとの、付いた名前（syake と同じく、同じ範囲なら問い合わせの中で先に書いた方。`_` で始まる名前は除く）
    fn names(src: &str) -> Vec<(String, String)> {
        let lang = tree_sitter_elisp::LANGUAGE.into();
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
            if !name.starts_with('_') {
                items.push((cap.node.start_byte(), cap.node.end_byte(), m.pattern_index, name.to_string()));
            }
        }
        items.sort();
        items.dedup_by(|b, a| (a.0, a.1) == (b.0, b.1));
        items.into_iter().map(|(s, e, _, n)| (src[s..e].to_string(), n)).collect()
    }

    #[test]
    fn 問い合わせを文法で読める() {
        Query::new(&tree_sitter_elisp::LANGUAGE.into(), super::highlights()).unwrap();
    }

    #[test]
    fn よく使うマクロと定義に色を付ける() {
        let src = r#";; コメント
(defun my-add (a b)
  "足す。"
  (+ a b))
(defcustom my-width 80 "幅。" :type 'integer)
(when (> x 1) (dolist (y xs) (message "%s" y)))
(use-package magit :ensure t)
(setq foo nil)
"#;
        let got = names(src);
        for (text, name) in [
            (";; コメント", "comment"),
            ("defun", "keyword"),
            ("my-add", "function"),
            ("\"足す。\"", "comment"),
            ("defcustom", "keyword"),
            ("my-width", "function"),
            ("when", "keyword"),
            ("dolist", "keyword"),
            ("use-package", "keyword"),
            (":ensure", "constant"),
            ("setq", "keyword"),
            ("nil", "constant.builtin"),
            ("\"%s\"", "string"),
        ] {
            assert!(got.iter().any(|(t, n)| t == text && n == name), "{text} が {name} でない: {got:?}");
        }
        for text in ["message", "y", "+"] {
            assert!(!got.iter().any(|(t, _)| t == text), "{text} に色が付いた: {got:?}");
        }
    }
}
