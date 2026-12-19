//! JavaScript の文法（tree-sitter-javascript。JSX を含む）。syake が実行時に読み込む（grammars/abi の取り決め）。

use std::sync::OnceLock;

static QUERY: OnceLock<String> = OnceLock::new();

/// ハイライトの問い合わせ（JSX の分を先に）
pub fn highlights() -> &'static str {
    syake_grammar::join(&QUERY, &[tree_sitter_javascript::JSX_HIGHLIGHT_QUERY, tree_sitter_javascript::HIGHLIGHT_QUERY])
}

syake_grammar::export!(tree_sitter_javascript::LANGUAGE, highlights());

#[cfg(test)]
mod tests {
    #[test]
    fn 問い合わせを文法で読める() {
        tree_sitter::Query::new(&tree_sitter_javascript::LANGUAGE.into(), super::highlights()).unwrap();
    }
}
