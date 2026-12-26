//! LaTeX の文法（latex-lsp の tree-sitter-latex。crates.io では codebook-tree-sitter-latex）。syake が実行時に読み込む
//! （grammars/abi の取り決め）。ハイライトと埋め込みの問い合わせは、emacs の AUCTeX（font-latex）に合わせて自分で
//! 書いた（`queries/`。上流は問い合わせを持たず、nvim-treesitter のものは nvim の述語を使うので）。
//! `\begin{minted}{python}` と `\begin{pycode}` の中は、その言語の文法を埋め込む

pub const HIGHLIGHTS: &str = include_str!("../queries/highlights.scm");
pub const INJECTIONS: &str = include_str!("../queries/injections.scm");

syake_grammar::export!(codebook_tree_sitter_latex::LANGUAGE, HIGHLIGHTS, INJECTIONS);

#[cfg(test)]
mod tests {
    use tree_sitter::{Parser, Query, QueryCursor, StreamingIterator};

    fn names(src: &str) -> Vec<(String, String)> {
        let lang = codebook_tree_sitter_latex::LANGUAGE.into();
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
            if name.starts_with('_') {
                continue;
            }
            items.push((cap.node.start_byte(), cap.node.end_byte(), m.pattern_index, name.to_string()));
        }
        items.sort();
        items.dedup_by(|b, a| (a.0, a.1) == (b.0, b.1));
        items.into_iter().map(|(s, e, _, n)| (src[s..e].to_string(), n)).collect()
    }

    fn check(got: &[(String, String)], want: &[(&str, &str)]) {
        for (text, name) in want {
            assert!(got.iter().any(|(t, n)| t == text && n == name), "{text:?} が {name} でない: {got:?}");
        }
    }

    #[test]
    fn 問い合わせを文法で読める() {
        let lang = codebook_tree_sitter_latex::LANGUAGE.into();
        Query::new(&lang, super::HIGHLIGHTS).unwrap();
        Query::new(&lang, super::INJECTIONS).unwrap();
    }

    #[test]
    fn コマンドと見出しと数式とコメントに色を付ける() {
        let src = "% c\n\\documentclass{article}\n\\usepackage{amsmath}\n\\newcommand{\\foo}[1]{#1}\n\\begin{document}\n\\section{Intro}\\label{sec:a}\nSee \\ref{sec:a}, \\cite{knuth}, \\emph{it}, \\textbf{bf}, \\foo{x} and $a^2$.\n\\end{document}\n";
        check(
            &names(src),
            &[
                ("% c", "comment"),
                ("\\documentclass", "keyword"),
                ("{article}", "constant"),
                ("{amsmath}", "constant"),
                ("\\newcommand", "keyword"),
                ("\\foo", "function"),
                ("#1", "constant"),
                ("\\begin", "keyword"),
                ("{document}", "function"),
                ("\\section", "keyword"),
                ("{Intro}", "markup.heading.2"),
                ("{sec:a}", "constant"),
                ("{knuth}", "constant"),
                ("{it}", "markup.italic"),
                ("{bf}", "markup.strong"),
                ("\\emph", "function.macro"),
                ("$a^2$", "markup.raw"),
            ],
        );
        // \foo{x} の \foo（使う所）は、文法が知らないコマンドの色
        let got = names("\\foo{x}\n");
        check(&got, &[("\\foo", "function.macro")]);
    }
}
