//! TypeScript の文法（tree-sitter-typescript）。syake が実行時に読み込む（grammars/abi の取り決め）。
//! ハイライトの問い合わせは、TypeScript の分を JavaScript の分に重ねる（TypeScript の分を先に書き、勝たせる）

use std::sync::OnceLock;

static QUERY: OnceLock<String> = OnceLock::new();

pub fn highlights() -> &'static str {
    syake_grammar::join(&QUERY, &[tree_sitter_typescript::HIGHLIGHTS_QUERY, tree_sitter_javascript::HIGHLIGHT_QUERY])
}

syake_grammar::export!(tree_sitter_typescript::LANGUAGE_TYPESCRIPT, highlights());

#[cfg(test)]
mod tests {
    #[test]
    fn 問い合わせを文法で読める() {
        tree_sitter::Query::new(&tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(), super::highlights()).unwrap();
    }
}
