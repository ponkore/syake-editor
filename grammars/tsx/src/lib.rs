//! TSX の文法（tree-sitter-typescript の TSX）。syake が実行時に読み込む（grammars/abi の取り決め）。
//! ハイライトの問い合わせは、TypeScript、JSX、JavaScript の分をこの順に重ねる（先に書いた方が勝つ）

use std::sync::OnceLock;

static QUERY: OnceLock<String> = OnceLock::new();

pub fn highlights() -> &'static str {
    syake_grammar::join(
        &QUERY,
        &[
            tree_sitter_typescript::HIGHLIGHTS_QUERY,
            tree_sitter_javascript::JSX_HIGHLIGHT_QUERY,
            tree_sitter_javascript::HIGHLIGHT_QUERY,
        ],
    )
}

syake_grammar::export!(tree_sitter_typescript::LANGUAGE_TSX, highlights());

#[cfg(test)]
mod tests {
    #[test]
    fn 問い合わせを文法で読める() {
        tree_sitter::Query::new(&tree_sitter_typescript::LANGUAGE_TSX.into(), super::highlights()).unwrap();
    }
}
