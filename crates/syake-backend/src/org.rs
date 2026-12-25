//! Org の段落の中の色付け（強調、リンク、日付など）。docs/concept-r4.md §7-1。
//!
//! 文法（grammars/org）はブロックだけを読み、段落の中を読まない。そこで、文法の埋め込みの問い合わせが
//! `org_inline`、`org_item`、`org_headline` として渡す所を、ここで読む。決まりは emacs の org に合わせた:
//!
//! - 強調（`*太字*`、`/斜体/`、`_下線_`、`+取り消し+`、`=そのまま=`、`~コード~`）は、前が行の頭か空白か `-('"{`、
//!   後ろが行の終わりか空白か `-.,;:!?'")}\[` で、中身の両端が空白でないものだけ。改行は 1 つまでまたぐ
//! - `=` と `~` の中は、ほかの記法を読まない

use std::ops::Range;

use syake_protocol::msg::face;

/// TODO の語（済んでいないもの、済んだもの）。org の既定の 2 つと、よく使われるもの。`#+TODO:` の行は読まない
const TODO: &[&str] = &["TODO", "NEXT", "WAITING", "HOLD"];
const DONE: &[&str] = &["DONE", "CANCELLED", "CANCELED"];

/// 強調の印
const MARKS: [char; 6] = ['*', '/', '_', '+', '=', '~'];

/// 強調やリンクの長さの上限（バイト）。閉じる印の無い長い行で、探す手間が増えすぎないように
const MAX_SPAN: usize = 4096;

/// 埋め込みの名前 `name` がここで読むものなら、`text` のバイトごとの色
pub fn highlight(name: &str, text: &str) -> Option<Vec<u8>> {
    let mut p = Painter { text, faces: vec![face::NONE; text.len()], closes: [0; MARKS.len()] };
    match name {
        "org_inline" => p.inline(0..text.len()),
        "org_item" => {
            p.term();
            p.inline(0..text.len());
        }
        "org_headline" => {
            let rest = p.headline();
            p.inline(rest..text.len());
        }
        _ => return None,
    }
    Some(p.faces)
}

struct Painter<'a> {
    text: &'a str,
    faces: Vec<u8>,
    /// 印ごとの、最後に見つけた閉じる印の位置（無ければ文の終わり）。前から順に読むので、そこまでは探し直さない
    closes: [usize; MARKS.len()],
}

impl Painter<'_> {
    fn fill(&mut self, r: Range<usize>, f: u8) {
        self.faces[r].fill(f);
    }

    /// 見出しの頭の TODO の語。続きを読む位置を返す
    fn headline(&mut self) -> usize {
        let word = self.text.split_whitespace().next().unwrap_or("");
        let f = if TODO.contains(&word) {
            face::KEYWORD
        } else if DONE.contains(&word) {
            face::STRING
        } else {
            return 0;
        };
        self.fill(0..word.len(), f);
        word.len()
    }

    /// 定義のリストの語（`語 :: 説明`）
    fn term(&mut self) {
        let line = self.text.lines().next().unwrap_or("");
        let end = line.find(" :: ").or_else(|| line.strip_suffix(" ::").map(str::len));
        if let Some(n) = end {
            self.fill(0..n, face::STRONG);
        }
    }

    /// 範囲 `r` の中の記法に色を付ける
    fn inline(&mut self, r: Range<usize>) {
        let text = self.text;
        let mut i = r.start;
        while i < r.end {
            let rest = &text[i..r.end];
            // 行の頭: `: 等幅の行`、横線
            if i == 0 || text[..i].ends_with('\n') {
                let line = rest.lines().next().unwrap_or("");
                let body = line.trim();
                let f = if body == ":" || body.starts_with(": ") {
                    face::CONSTANT
                } else if body.len() >= 5 && body.bytes().all(|b| b == b'-') {
                    face::MARKUP
                } else {
                    face::NONE
                };
                if f != face::NONE {
                    self.fill(i..i + line.len(), f);
                    i += line.len().max(1);
                    continue;
                }
            }
            let c = rest.chars().next().expect("空でない");
            let n = match c {
                '*' | '/' | '_' | '+' | '=' | '~' => self.emphasis(i, r.end, c),
                '[' => self.bracket(i, &rest[..rest.floor_char_boundary(MAX_SPAN)]),
                '<' => self.angle(i, &rest[..rest.floor_char_boundary(MAX_SPAN)]),
                'h' | 'm' => self.url(i, rest),
                _ => None,
            };
            i += n.unwrap_or(c.len_utf8());
        }
    }

    /// `at` の印で始まる強調。読めたら、進めるバイト数
    fn emphasis(&mut self, at: usize, end: usize, mark: char) -> Option<usize> {
        let text = self.text;
        let before = text[..at].chars().next_back();
        if !before.is_none_or(|c| is_space(c) || "-('\"{".contains(c)) {
            return None;
        }
        let from = at + 1;
        if text[from..end].chars().next().is_none_or(is_space) {
            return None;
        }
        // 中身は 1 文字以上（`==` は強調ではない）
        let close = self.next_close(from, mark);
        if close >= end || close - from > MAX_SPAN || text[from..close].matches('\n').nth(1).is_some() {
            return None;
        }
        let f = match mark {
            '*' => face::STRONG,
            '+' => face::STRIKE,
            '=' | '~' => face::CONSTANT,
            _ => face::EMPHASIS,
        };
        self.fill(at..close + 1, f);
        if !matches!(mark, '=' | '~') {
            self.inline(from..close);
        }
        Some(close + 1 - at)
    }

    /// `from` の次の文字より後の、強調を閉じる印の位置（無ければ文の終わり）
    fn next_close(&mut self, from: usize, mark: char) -> usize {
        let text = self.text;
        let m = MARKS.iter().position(|c| *c == mark).expect("強調の印");
        if self.closes[m] <= from {
            let second = from + text[from..].chars().next().map_or(0, char::len_utf8);
            self.closes[m] = text[second..]
                .match_indices(mark)
                .map(|(i, _)| second + i)
                .find(|i| {
                    let after = text[i + 1..].chars().next();
                    !text[..*i].ends_with(is_space)
                        && after.is_none_or(|c| is_space(c) || "-.,;:!?'\")}\\[".contains(c))
                })
                .unwrap_or(text.len());
        }
        self.closes[m]
    }

    /// `[` で始まるもの: リンク、脚注、日付、進み具合、優先度
    fn bracket(&mut self, at: usize, rest: &str) -> Option<usize> {
        if let Some(body) = rest.strip_prefix("[[") {
            let n = body.find("]]").filter(|n| *n > 0 && !body[..*n].contains("\n\n"))?;
            let (from, len) = (at + 2, n + 4);
            self.fill(at..at + len, face::MARKUP);
            match body[..n].find("][") {
                Some(m) => {
                    self.fill(from..from + m, face::STRING);
                    self.fill(from + m + 2..from + n, face::LINK);
                }
                None => self.fill(from..from + n, face::LINK),
            }
            return Some(len);
        }
        let line = rest.lines().next().unwrap_or("");
        let n = line.find(']')?;
        let body = &line[1..n];
        let f = if body.starts_with("fn:") {
            face::LINK
        } else if is_date(body) {
            face::TYPE
        } else if is_cookie(body) {
            face::KEYWORD
        } else if body.strip_prefix('#').is_some_and(|p| p.len() == 1 && p.as_bytes()[0].is_ascii_alphanumeric()) {
            face::ATTRIBUTE
        } else {
            return None;
        };
        self.fill(at..at + n + 1, f);
        Some(n + 1)
    }

    /// `<` で始まるもの: 日付、リンク
    fn angle(&mut self, at: usize, rest: &str) -> Option<usize> {
        let line = rest.lines().next().unwrap_or("");
        let n = line.find('>')?;
        let body = &line[1..n];
        let f = if is_date(body) {
            face::TYPE
        } else if url_len(body) == body.len() && !body.is_empty() {
            face::LINK
        } else {
            return None;
        };
        self.fill(at..at + n + 1, f);
        Some(n + 1)
    }

    /// 文の中の URL
    fn url(&mut self, at: usize, rest: &str) -> Option<usize> {
        if self.text[..at].chars().next_back().is_some_and(|c| c.is_ascii_alphanumeric()) {
            return None;
        }
        let n = url_len(rest);
        self.fill(at..at + n, face::LINK);
        (n > 0).then_some(n)
    }
}

/// 強調の外側の空白（日本語の文でよく使う、幅の無い空白も。org の手引きのやり方）
fn is_space(c: char) -> bool {
    c.is_whitespace() || c == '\u{200b}'
}

/// `2026-12-25` で始まる
fn is_date(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 10
        && b[..10].iter().enumerate().all(|(i, c)| if i == 4 || i == 7 { *c == b'-' } else { c.is_ascii_digit() })
}

/// 進み具合（`1/3`、`33%`、`/`、`%`）
fn is_cookie(s: &str) -> bool {
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    s.strip_suffix('%').is_some_and(digits) || s.split_once('/').is_some_and(|(a, b)| digits(a) && digits(b))
}

/// 頭の URL の長さ（URL でなければ 0）。文の句読点は含めない
fn url_len(s: &str) -> usize {
    let Some(scheme) = ["https://", "http://", "mailto:"].iter().find(|p| s.starts_with(**p)) else { return 0 };
    let end = s.find(|c: char| !c.is_ascii_graphic() || "<>[]\"".contains(c)).unwrap_or(s.len());
    let url = s[..end].trim_end_matches(|c| ".,;:!?'".contains(c));
    let url = if url.contains('(') { url } else { url.trim_end_matches(')') };
    if url.len() > scheme.len() { url.len() } else { 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 色の付いた所と色
    fn spans<'a>(name: &str, text: &'a str) -> Vec<(&'a str, u8)> {
        let faces = highlight(name, text).unwrap();
        let mut out = Vec::new();
        let mut from = 0;
        for i in 1..=faces.len() {
            if i == faces.len() || faces[i] != faces[from] {
                if faces[from] != face::NONE {
                    out.push((&text[from..i], faces[from]));
                }
                from = i;
            }
        }
        out
    }

    fn inline(text: &str) -> Vec<(&str, u8)> {
        spans("org_inline", text)
    }

    #[test]
    fn 強調は前後の文字を見る() {
        assert_eq!(
            inline("*b* /i/ _u_ +s+ =v= ~c~"),
            [
                ("*b*", face::STRONG),
                ("/i/", face::EMPHASIS),
                ("_u_", face::EMPHASIS),
                ("+s+", face::STRIKE),
                ("=v=", face::CONSTANT),
                ("~c~", face::CONSTANT),
            ]
        );
        for plain in
            ["a*b*", "* b*", "*b *", "*b*c", "a/b/c", "1 * 2 * 3", "==", "**", "snake_case_name", "これは*太字*です"]
        {
            assert_eq!(inline(plain), [], "{plain}");
        }
        assert_eq!(inline("(*b*), \"/i/\"."), [("*b*", face::STRONG), ("/i/", face::EMPHASIS)]);
        assert_eq!(inline("これは *太字* です"), [("*太字*", face::STRONG)]);
        assert_eq!(inline("これは\u{200b}*太字*\u{200b}です"), [("*太字*", face::STRONG)]);
        assert_eq!(inline("*太 *b* 字"), [("*太 *b*", face::STRONG)]);
        // 途中の、閉じる形でない印は飛ばす
        assert_eq!(inline("=a=b= x"), [("=a=b=", face::CONSTANT)]);
    }

    #[test]
    fn 強調は改行を_1_つまでまたぎ_入れ子にできる() {
        assert_eq!(inline("*a\nb* c"), [("*a\nb*", face::STRONG)]);
        assert_eq!(inline("*a\nb\nc* d"), []);
        assert_eq!(inline("*a /b/ c*"), [("*a ", face::STRONG), ("/b/", face::EMPHASIS), (" c*", face::STRONG)]);
        assert_eq!(inline("=a *b* c="), [("=a *b* c=", face::CONSTANT)]);
    }

    #[test]
    fn リンクと日付と脚注() {
        assert_eq!(
            inline("[[https://a.b][名前]] [[file:x.org]]"),
            [
                ("[[", face::MARKUP),
                ("https://a.b", face::STRING),
                ("][", face::MARKUP),
                ("名前", face::LINK),
                ("]]", face::MARKUP),
                ("[[", face::MARKUP),
                ("file:x.org", face::LINK),
                ("]]", face::MARKUP),
            ]
        );
        assert_eq!(
            inline("See https://a.b/c_d_e. Or (http://x.y)"),
            [("https://a.b/c_d_e", face::LINK), ("http://x.y", face::LINK)]
        );
        assert_eq!(inline("<https://a.b> <x> a < b > c"), [("<https://a.b>", face::LINK)]);
        assert_eq!(
            inline("<2026-12-25 Fri +1w>, [2026-12-25]"),
            [("<2026-12-25 Fri +1w>", face::TYPE), ("[2026-12-25]", face::TYPE)]
        );
        assert_eq!(
            inline("x[fn:1] [1/3] [50%] [a]"),
            [("[fn:1]", face::LINK), ("[1/3]", face::KEYWORD), ("[50%]", face::KEYWORD)]
        );
        for broken in ["[[", "[[]]", "[[a", "[", "<", "https://", "h", "[fn:1"] {
            assert_eq!(inline(broken), [], "{broken}");
        }
    }

    #[test]
    fn 等幅の行と横線() {
        assert_eq!(inline("a\n: x *b*\n-----\n:x\n"), [(": x *b*", face::CONSTANT), ("-----", face::MARKUP)]);
    }

    #[test]
    fn 見出しと定義の語() {
        assert_eq!(
            spans("org_headline", "TODO [#A] a *b* [1/2]"),
            [("TODO", face::KEYWORD), ("[#A]", face::ATTRIBUTE), ("*b*", face::STRONG), ("[1/2]", face::KEYWORD),]
        );
        assert_eq!(spans("org_headline", "DONE"), [("DONE", face::STRING)]);
        assert_eq!(spans("org_headline", "TODOS a TODO"), []);
        assert_eq!(spans("org_item", "語 =v= :: 説明 :: x\n"), [("語 ", face::STRONG), ("=v=", face::CONSTANT)]);
        assert_eq!(spans("org_item", "a::b"), []);
        assert_eq!(highlight("rust", "x"), None);
    }

    /// 閉じる印の無い長い行でも、かかる時間は長さに比べて増えすぎない
    #[test]
    fn 閉じない印が並んでも遅くならない() {
        for piece in [" *a", " [", " [[a", " <a", " *a /b _c", " *a\n"] {
            let text = piece.repeat(50_000);
            let t = std::time::Instant::now();
            assert_eq!(inline(&text), [], "{piece}");
            assert!(t.elapsed() < std::time::Duration::from_secs(3), "{piece}: {:?}", t.elapsed());
        }
    }
}
