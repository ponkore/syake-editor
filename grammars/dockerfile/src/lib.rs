//! Dockerfile（Containerfile）の文法（wharflab の tree-sitter-containerfile。もとは camdencheek の
//! tree-sitter-dockerfile）。syake が実行時に読み込む（grammars/abi の取り決め）。ハイライトの問い合わせは、イメージの
//! 名前など、syake で色の付かないものを足した（`queries/highlights.scm`）。後に文法のクレートのものを重ねる。
//! `RUN` の中のシェルなどには、その言語の文法を埋め込む（問い合わせは文法のクレートのもの）

use std::sync::OnceLock;

/// 言語
pub const LANGUAGE: tree_sitter_language::LanguageFn = tree_sitter_containerfile::LANGUAGE;

static QUERY: OnceLock<String> = OnceLock::new();

pub fn highlights() -> &'static str {
    syake_grammar::join(
        &QUERY,
        &[include_str!("../queries/highlights.scm"), tree_sitter_containerfile::HIGHLIGHTS_QUERY],
    )
}

syake_grammar::export!(LANGUAGE, highlights(), tree_sitter_containerfile::INJECTIONS_QUERY);

#[cfg(test)]
mod tests {
    use tree_sitter::{Parser, Query};

    #[test]
    fn 問い合わせが文法で読める() {
        let lang = super::LANGUAGE.into();
        Query::new(&lang, super::highlights()).unwrap();
        Query::new(&lang, tree_sitter_containerfile::INJECTIONS_QUERY).unwrap();
        let mut p = Parser::new();
        p.set_language(&lang).unwrap();
        let src = "# syntax=docker/dockerfile:1\nARG V=3.20\nFROM --platform=linux/amd64 alpine:$V AS build\nRUN apk add \\\n  # c\n  git && \\\n  true\nCOPY --from=build /a /b\nRUN <<EOF\necho a\nEOF\nCMD [\"sh\", \"-c\"]\n";
        let t = p.parse(src, None).unwrap();
        assert!(!t.root_node().has_error(), "{}", t.root_node().to_sexp());
    }
}
