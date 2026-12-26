//! Vim script の文法（tree-sitter-grammars の tree-sitter-vim）。syake が実行時に読み込む（grammars/abi の取り決め）。
//! ハイライトの問い合わせは、オプションの名前などの色を変える分（`queries/highlights.scm`）の後に、文法のクレートの
//! ものを重ねる。`python << EOF` などの中には、その言語の文法を埋め込む（問い合わせは文法のクレートのもの）

use std::sync::OnceLock;

use tree_sitter_language::LanguageFn;
// C の関数をつなぐため（クレートの Rust の関数は tree-sitter の版に縛られるので使わない）
use tree_sitter_vim as _;

unsafe extern "C" {
    fn tree_sitter_vim() -> *const ();
}

/// 言語
// SAFETY: tree-sitter の CLI が作った言語の関数
pub const LANGUAGE: LanguageFn = unsafe { LanguageFn::from_raw(tree_sitter_vim) };

static QUERY: OnceLock<String> = OnceLock::new();

pub fn highlights() -> &'static str {
    syake_grammar::join(&QUERY, &[include_str!("../queries/highlights.scm"), tree_sitter_vim::HIGHLIGHTS_QUERY])
}

syake_grammar::export!(LANGUAGE, highlights(), tree_sitter_vim::INJECTIONS_QUERY);

#[cfg(test)]
mod tests {
    use tree_sitter::{Parser, Query};

    #[test]
    fn 問い合わせが文法で読める() {
        let lang = super::LANGUAGE.into();
        Query::new(&lang, super::highlights()).unwrap();
        Query::new(&lang, tree_sitter_vim::INJECTIONS_QUERY).unwrap();
        let mut p = Parser::new();
        p.set_language(&lang).unwrap();
        let src = "\" c\nset nocompatible\nset ts=4 sw=4\nlet g:mapleader = \",\"\nnnoremap <silent> <leader>w :w<CR>\nif has('nvim')\n  colorscheme desert\nendif\nfunction! s:F(a) abort\n  return a:a + 1\nendfunction\naugroup x\n  autocmd!\n  autocmd BufRead *.md setlocal wrap\naugroup END\ncall plug#begin('~/.vim/plugged')\nPlug 'tpope/vim-fugitive'\n";
        let t = p.parse(src, None).unwrap();
        assert!(!t.root_node().has_error(), "{}", t.root_node().to_sexp());
    }
}
