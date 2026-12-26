//! 変えた行の中の、変わった所（docs/concept-r4.md §5-7。emacs の diff-refine に当たる）。
//! 差分の画面と、差分を重ねる表示で、背景を濃くするのに使う。
//!
//! - 変更の塊の古い行と新しい行を、順番を保ったまま、似ているものどうしの組にし、組ごとに語の列にして比べる
//!   （塊をまとめて比べると、`);` のような記号が、加えた別の行のものと対応してしまう）。組にならない行は強調しない
//! - 語は、英数字と `_` の続き、空白の続き、ほかは 1 文字ずつ（日本語は分かち書きをしないので、1 文字ずつ）
//! - 大半が変わった行は、強調しない（行の色だけで足りる。拾い読みの色が並ぶと、かえって読みにくい）

use std::cmp::Ordering;
use std::ops::Range;

use imara_diff::{Algorithm, Diff, InternedInput};

/// 1 つの塊で比べる大きさの上限（両方のバイト数の和）。大きな塊は、1 語ずつ見るものではない
const MAX_BYTES: usize = 64 << 10;

/// 似ている行を探す組み合わせの数（古い行の数 × 新しい行の数）の上限。超えたら、行の数が同じなら順に組にする
const MAX_PAIRS: usize = 40_000;

/// 組にする行の、似ている度合い（[`similarity`]）の下限
const MIN_SIMILARITY: u32 = 300;

/// 変わった所。行ごとに、行の先頭からのバイトの範囲（前から順に）
pub type Words = Vec<Vec<Range<usize>>>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    Word,
    Space,
    /// 1 文字ずつ（日本語、記号）
    Single,
}

fn class(c: char) -> Class {
    match c {
        '_' => Class::Word,
        c if c.is_whitespace() => Class::Space,
        // 幅の広い文字（日本語など）は 1 文字ずつ。ハングルは分かち書きをするが、同じ扱いにする
        c if c.is_alphanumeric() && unicode_width::UnicodeWidthChar::width(c) != Some(2) => Class::Word,
        // 結合文字は、前の語から切り離さない
        c if unicode_width::UnicodeWidthChar::width(c) == Some(0) => Class::Word,
        _ => Class::Single,
    }
}

/// 語の範囲
fn tokens(s: &str) -> Vec<Range<usize>> {
    let mut out: Vec<Range<usize>> = Vec::new();
    let mut prev = Class::Single;
    for (i, c) in s.char_indices() {
        let (k, end) = (class(c), i + c.len_utf8());
        match out.last_mut() {
            Some(t) if k == prev && k != Class::Single => t.end = end,
            _ => out.push(i..end),
        }
        prev = k;
    }
    out
}

/// 変更の塊の `old` と `new`（行の並び）の、変わった所。大きすぎるか、片方が空なら、無し
pub fn refine(old: &str, new: &str) -> (Words, Words) {
    if old.is_empty() || new.is_empty() || old.len() + new.len() > MAX_BYTES {
        return Default::default();
    }
    let (ol, nl) = (lines(old), lines(new));
    let (mut ow, mut nw) = (vec![Vec::new(); ol.len()], vec![Vec::new(); nl.len()]);
    for (i, j) in pairs(&ol, &nl) {
        (ow[i], nw[j]) = refine_line(ol[i], nl[j]);
    }
    (ow, nw)
}

/// 行（改行は含めない）
fn lines(s: &str) -> Vec<&str> {
    s.split_inclusive('\n').map(|l| l.strip_suffix('\n').unwrap_or(l)).collect()
}

/// 似ている行の組（前から順に。似ている度合いの和が最も大きくなるように選ぶ）
fn pairs(old: &[&str], new: &[&str]) -> Vec<(usize, usize)> {
    let (n, m) = (old.len(), new.len());
    if n * m > MAX_PAIRS {
        return if n == m { (0..n).map(|i| (i, i)).collect() } else { Vec::new() };
    }
    let sorted = |ls: &[&str]| -> Vec<Vec<String>> {
        let words = |l: &&str| {
            let mut ws: Vec<String> = tokens(l).into_iter().map(|r| l[r].to_string()).collect();
            ws.retain(|w| !w.trim().is_empty());
            ws.sort_unstable();
            ws
        };
        ls.iter().map(words).collect()
    };
    let (ow, nw) = (sorted(old), sorted(new));
    // best[i][j]: 古い行 i から後ろと、新しい行 j から後ろの、似ている度合いの和の最大
    let at = |i: usize, j: usize| i * (m + 1) + j;
    let mut sim = vec![0u32; n * m];
    let mut best = vec![0u32; (n + 1) * (m + 1)];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            let s = Some(similarity(&ow[i], &nw[j])).filter(|s| *s >= MIN_SIMILARITY).unwrap_or(0);
            sim[i * m + j] = s;
            best[at(i, j)] = best[at(i + 1, j)].max(best[at(i, j + 1)]).max(best[at(i + 1, j + 1)] + s);
        }
    }
    let (mut i, mut j) = (0, 0);
    let mut out = Vec::new();
    while i < n && j < m {
        let s = sim[i * m + j];
        if s > 0 && best[at(i, j)] == best[at(i + 1, j + 1)] + s {
            out.push((i, j));
            (i, j) = (i + 1, j + 1);
        } else if best[at(i, j)] == best[at(i + 1, j)] {
            i += 1;
        } else {
            j += 1;
        }
    }
    out
}

/// 似ている度合い: 並べ替えた語の列の、共通する語の長さの割合（0 〜 1000）
fn similarity(a: &[String], b: &[String]) -> u32 {
    let len = |ws: &[String]| ws.iter().map(String::len).sum::<usize>();
    let (mut i, mut j, mut common) = (0, 0, 0);
    while i < a.len() && j < b.len() {
        match a[i].cmp(&b[j]) {
            Ordering::Less => i += 1,
            Ordering::Greater => j += 1,
            Ordering::Equal => {
                common += a[i].len();
                (i, j) = (i + 1, j + 1);
            }
        }
    }
    (2000 * common / (len(a) + len(b)).max(1)) as u32
}

/// 1 行ずつを比べる
fn refine_line(old: &str, new: &str) -> (Vec<Range<usize>>, Vec<Range<usize>>) {
    let (ot, nt) = (tokens(old), tokens(new));
    let mut input: InternedInput<&str> = InternedInput::default();
    input.update_before(ot.iter().map(|r| &old[r.clone()]));
    input.update_after(nt.iter().map(|r| &new[r.clone()]));
    let mut diff = Diff::compute(Algorithm::Histogram, &input);
    diff.postprocess_no_heuristic(&input);
    let mut hunks: Vec<(Range<usize>, Range<usize>)> = Vec::new();
    for h in diff.hunks() {
        let (o, n) = (h.before.start as usize..h.before.end as usize, h.after.start as usize..h.after.end as usize);
        // 置き換えた所どうしの間が、空白か、日本語の 1 文字だけなら、つなげる（色がちらつかないように）
        if let Some((po, pn)) = hunks.last_mut()
            && ![&*po, &*pn, &o, &n].iter().any(|r| r.is_empty())
            && joins(&old[ot[po.end].start..ot[o.start].start])
        {
            (po.end, pn.end) = (o.end, n.end);
            continue;
        }
        hunks.push((o, n));
    }
    let bytes = |ts: &[Range<usize>], r: &Range<usize>| (!r.is_empty()).then(|| ts[r.start].start..ts[r.end - 1].end);
    let keep = |line: &str, ws: Vec<Range<usize>>| if mostly_changed(line, &ws) { Vec::new() } else { ws };
    (
        keep(old, hunks.iter().filter_map(|h| bytes(&ot, &h.0)).collect()),
        keep(new, hunks.iter().filter_map(|h| bytes(&nt, &h.1)).collect()),
    )
}

/// 置き換えた所の間の `gap` をつなげるか
fn joins(gap: &str) -> bool {
    let mut cs = gap.chars();
    match (cs.next(), cs.next()) {
        (Some(c), None) if c.is_alphanumeric() => class(c) == Class::Single,
        _ => gap.chars().all(|c| class(c) == Class::Space),
    }
}

/// 行の大半（空白を除いた文字の 2/3 より多く）が変わったか
fn mostly_changed(line: &str, words: &[Range<usize>]) -> bool {
    let count = |s: &str| s.chars().filter(|c| !c.is_whitespace()).count();
    let changed: usize = words.iter().map(|r| count(&line[r.clone()])).sum();
    changed * 3 > count(line) * 2
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 変わった所を [ ] でくくる
    fn show(text: &str, words: &Words) -> String {
        let mut out = String::new();
        for (l, line) in text.lines().enumerate() {
            let mut at = 0;
            for r in words.get(l).into_iter().flatten() {
                out += &format!("{}[{}]", &line[at..r.start], &line[r.clone()]);
                at = r.end;
            }
            out += &line[at..];
            out.push('\n');
        }
        out
    }

    #[track_caller]
    fn check(old: &str, new: &str, want: (&str, &str)) {
        let (o, n) = refine(old, new);
        assert_eq!((show(old, &o).as_str(), show(new, &n).as_str()), want);
    }

    #[test]
    fn 変わった語だけを選ぶ() {
        check(
            "let count = foo(a);\n",
            "let total = foo(a, b);\n",
            ("let [count] = foo(a);\n", "let [total] = foo(a[, b]);\n"),
        );
        // 語の途中では切らない
        check("call(get_name, 1)\n", "call(get_names, 1)\n", ("call([get_name], 1)\n", "call([get_names], 1)\n"));
        // 間の空白はつなげる
        check(
            "return one two in the list;\n",
            "return three four in the list;\n",
            ("return [one two] in the list;\n", "return [three four] in the list;\n"),
        );
        // 末尾の改行が無くてもよい
        check("a b c", "a b d", ("a b [c]\n", "a b [d]\n"));
        // 字下げだけ
        check("  foo();\n", "    foo();\n", ("[  ]foo();\n", "[    ]foo();\n"));
    }

    #[test]
    fn 似ている行どうしを比べる() {
        // 前に行を加え、後ろの行を変えた
        check(
            "let width = area.width;\nlet height = area.height;\n",
            "// 余白を引く\nlet width = area.width - 2;\nlet height = area.height - 2;\n",
            (
                "let width = area.width;\nlet height = area.height;\n",
                "// 余白を引く\nlet width = area.width[ - 2];\nlet height = area.height[ - 2];\n",
            ),
        );
        // 1 行目を消し、2 行目を変えた
        check(
            "open(path)\nread(path, 10)\n",
            "read(path, 20)\n",
            ("open(path)\nread(path, [10])\n", "read(path, [20])\n"),
        );
        // 組み合わせが多すぎれば、行の数が同じときだけ、順に比べる
        let many = |x: &str| format!("a b {x}\n").repeat(300);
        let (o, n) = refine(&many("c"), &many("d"));
        assert_eq!((o[299].first(), n[299].first()), (Some(&(4..5)), Some(&(4..5))));
        assert!(refine(&many("c"), &(many("d") + "x\n")).1.iter().all(Vec::is_empty));
    }

    #[test]
    fn 日本語は_1_文字ずつ比べる() {
        check("変更の印を見せる\n", "変更の色を見せる\n", ("変更の[印]を見せる\n", "変更の[色]を見せる\n"));
        // 置き換えた所の間の 1 文字は、つなげる
        check(
            "この画面では追加の行を数えて見せる\n",
            "この画面では削除の列を数えて見せる\n",
            ("この画面では[追加の行]を数えて見せる\n", "この画面では[削除の列]を数えて見せる\n"),
        );
    }

    #[test]
    fn 大半が変わった行は強調しない() {
        check("two\n", "TWO\n", ("two\n", "TWO\n"));
        // 1 行を 2 行にした。加えた行は、行の色だけにする
        check(
            "let x = compute(a, b);\n",
            "let x = compute(a, c);\nprintln!(\"done\");\n",
            ("let x = compute(a, [b]);\n", "let x = compute(a, [c]);\nprintln!(\"done\");\n"),
        );
        // 大きすぎるもの、片方が空のもの
        let big = "a b c d\n".repeat(MAX_BYTES / 8);
        assert_eq!(refine(&big, &big.replace('d', "e")), Default::default());
        assert_eq!(refine("", "a\n"), Default::default());
    }

    #[test]
    fn 語に分ける() {
        let t = |s: &str| tokens(s).into_iter().map(|r| s[r].to_string()).collect::<Vec<_>>();
        assert_eq!(t("ab_1  = 日本x;"), ["ab_1", "  ", "=", " ", "日", "本", "x", ";"]);
        assert_eq!(t("cafe\u{301} é"), ["cafe\u{301}", " ", "é"]);
    }
}
