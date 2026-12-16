//! TOML の文法（tree-sitter-toml-ng）。syake が実行時に読み込む（grammars/abi の取り決め）。

syake_grammar::export!(tree_sitter_toml_ng::LANGUAGE, tree_sitter_toml_ng::HIGHLIGHTS_QUERY);
