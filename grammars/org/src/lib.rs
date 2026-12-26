//! Org のブロックの文法（nvim-orgmode の tree-sitter-org。もとは emiasims の tree-sitter-org）。syake が実行時に
//! 読み込む（grammars/abi の取り決め）。ハイライトと埋め込みの問い合わせは、emacs の org-mode に合わせて自分で書いた
//! （`queries/`）。文法は段落の中（強調、リンク）を読まないので、そこは syake の側（syake-backend の org.rs）が
//! 読む。`#+begin_src` のブロックには、その言語の文法を埋め込む
//!
//! 上流の Rust のクレートは古い tree-sitter 0.20 に依存していて使えないので、C のソースだけを `vendor/` に取り込んだ
//! （コミット 219c0b27fdb2c0aeb43841f23f03d6f54657f288 の src/ のまま。MIT。`vendor/LICENSE`）

use tree_sitter_language::LanguageFn;

unsafe extern "C" {
    fn tree_sitter_org() -> *const ();
}

/// tree-sitter の言語
// SAFETY: tree-sitter の CLI が作った言語の関数
pub const LANGUAGE: LanguageFn = unsafe { LanguageFn::from_raw(tree_sitter_org) };

pub const HIGHLIGHTS: &str = include_str!("../queries/highlights.scm");
pub const INJECTIONS: &str = include_str!("../queries/injections.scm");

syake_grammar::export!(LANGUAGE, HIGHLIGHTS, INJECTIONS);

#[cfg(test)]
mod tests {
    use tree_sitter::{InputEdit, Parser, Point, Query, QueryCursor, StreamingIterator};

    fn parser() -> Parser {
        let mut p = Parser::new();
        p.set_language(&super::LANGUAGE.into()).unwrap();
        p
    }

    /// 問い合わせで付いた名前と文字列（`色` の側は、syake と同じく、同じ範囲なら先に書いた方）
    fn captures(query: &str, src: &str) -> Vec<(String, String)> {
        let q = Query::new(&super::LANGUAGE.into(), query).unwrap();
        let tree = parser().parse(src, None).unwrap();
        assert!(!tree.root_node().has_error(), "{}", tree.root_node().to_sexp());
        let mut c = QueryCursor::new();
        let mut caps = c.captures(&q, tree.root_node(), src.as_bytes());
        let mut items = Vec::new();
        while let Some((m, i)) = caps.next() {
            let cap = m.captures()[*i];
            let name = q.capture_names()[cap.index as usize];
            items.push((cap.node.start_byte(), cap.node.end_byte(), m.pattern_index, name.to_string()));
        }
        items.sort();
        items.dedup_by(|b, a| (a.0, a.1) == (b.0, b.1) && !query.contains("injection"));
        items.into_iter().map(|(s, e, _, n)| (src[s..e].to_string(), n)).collect()
    }

    fn check(got: &[(String, String)], want: &[(&str, &str)]) {
        for (text, name) in want {
            assert!(got.iter().any(|(t, n)| t == text && n == name), "{text:?} が {name} でない: {got:?}");
        }
    }

    #[test]
    fn 見出しと予定と引き出しに色を付ける() {
        let src = "#+TITLE: Notes\n#+AUTHOR: me\n\n* TODO Head :work:\nSCHEDULED: <2026-12-25 Fri>\n:PROPERTIES:\n:ID: x\n:END:\n:LOG:\nlog\n:END:\n# c\n";
        check(
            &captures(super::HIGHLIGHTS, src),
            &[
                ("TITLE", "attribute"),
                ("Notes", "markup.heading"),
                ("me", "string"),
                ("*", "markup.heading.1"),
                ("TODO Head", "markup.heading.1"),
                (":work:", "attribute"),
                ("SCHEDULED", "keyword"),
                ("<2026-12-25 Fri>", "type"),
                ("ID", "attribute"),
                ("x", "string"),
                ("LOG", "attribute"),
                ("# c\n", "comment"),
            ],
        );
    }

    #[test]
    fn リストと表とブロックに色を付ける() {
        let src = "- [X] a\n- [ ] b\n\n| h |\n|---|\n| 1 |\n#+TBLFM: $1=2\n\n#+begin_src rust\nfn main() {}\n#+end_src\n\n#+begin_example\nraw\n#+end_example\n\n#+begin_comment\nhid\n#+end_comment\n\n#+begin_quote\nq\n#+end_quote\n";
        let got = captures(super::HIGHLIGHTS, src);
        check(
            &got,
            &[
                ("-", "markup.list"),
                ("[X]", "markup.list.checked"),
                ("[ ]", "markup.list.unchecked"),
                ("|", "markup.delimiter"),
                ("|---|\n", "markup.delimiter"),
                ("#+TBLFM: $1=2\n", "attribute"),
                ("#+begin_", "markup.delimiter"),
                ("src", "markup.delimiter"),
                ("rust", "attribute"),
                ("fn main() {}\n", "markup.raw"),
                ("raw\n", "markup.raw"),
                ("hid\n", "comment"),
            ],
        );
        assert!(!got.iter().any(|(t, _)| t == "q\n"), "{got:?}");
    }

    /// 段落、見出し、セルは syake の側の読み取りに渡し、`#+begin_src rust` はその言語の文法を埋め込む
    #[test]
    fn 埋め込む所() {
        let src = "Some *b*.\n\n* Head\n- it :: x\n\n| c |\n\n#+BEGIN_SRC rust :results output\nfn main() {}\n#+END_SRC\n\n#+begin_quote\nq *b*\n#+end_quote\n\n#+begin_example\nraw\n#+end_example\n\n\\begin{a}\nx\n\\end{a}\n";
        let got = captures(super::INJECTIONS, src);
        let content: Vec<&str> =
            got.iter().filter(|(_, n)| n == "injection.content").map(|(t, _)| t.as_str()).collect();
        for want in ["Some *b*.\n", "Head", "it :: x\n", "c", "fn main() {}\n", "q *b*\n", "\\begin{a}\nx\n\\end{a}\n"]
        {
            assert!(content.contains(&want), "{want:?}: {got:?}");
        }
        assert!(!content.contains(&"raw\n"), "{got:?}");
        assert_eq!(
            got.iter().filter(|(_, n)| n == "injection.language").map(|(t, _)| t.as_str()).collect::<Vec<_>>(),
            ["rust"]
        );
    }

    /// 取り込んだ C の走査器（行の頭の空白、リストと見出しの深さを積む）が、深い入れ子と乱れた編集で落ちないこと
    #[test]
    fn 深い入れ子と乱れた編集で落ちない() {
        let mut p = parser();
        let stars: String = (1..1500).map(|n| format!("{} h\n", "*".repeat(n))).collect();
        let lists: String = (0..600).map(|n| format!("{}- i\n", " ".repeat(n))).collect();
        for s in [&stars, &lists] {
            assert!(p.parse(s, None).is_some());
        }
        const PIECES: &[&str] = &[
            "\n",
            "\n\n",
            "* ",
            "** ",
            "- ",
            "  - ",
            "    1. ",
            "[ ] ",
            "#+begin_src rust\n",
            "#+end_src\n",
            ":PROPERTIES:\n",
            ":ID: 1\n",
            ":END:\n",
            "| a | b |\n",
            "|--+--|\n",
            "\\begin{a}\n",
            "\\end{a}\n",
            "[fn:1] ",
            "<2026-12-25 Fri>",
            "SCHEDULED: ",
            "# c\n",
            "#+TITLE: x\n",
            "日本語",
            "word ",
            "*b*",
            ":t:",
            "\0",
            "\t",
        ];
        let point = |s: &str, at: usize| {
            let b = &s.as_bytes()[..at];
            let line = b.iter().rposition(|c| *c == b'\n').map_or(0, |i| i + 1);
            Point { row: b.iter().filter(|c| **c == b'\n').count(), column: at - line }
        };
        let mut x = 0x9E37_79B9_7F4A_7C15u64;
        let mut rand = |n: usize| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 11) as usize % n
        };
        for _ in 0..300 {
            let mut s: String = (0..rand(60)).map(|_| PIECES[rand(PIECES.len())]).collect();
            let mut t = p.parse(&s, None).unwrap();
            for _ in 0..10 {
                let a = s.floor_char_boundary(rand(s.len() + 1));
                let b = s.ceil_char_boundary((a + rand(20)).min(s.len()));
                let ins = PIECES[rand(PIECES.len())];
                let (start_position, old_end_position) = (point(&s, a), point(&s, b));
                s.replace_range(a..b, ins);
                let end = a + ins.len();
                t.edit(&InputEdit {
                    start_byte: a,
                    old_end_byte: b,
                    new_end_byte: end,
                    start_position,
                    old_end_position,
                    new_end_position: point(&s, end),
                });
                t = p.parse(&s, Some(&t)).unwrap();
            }
        }
    }
}
