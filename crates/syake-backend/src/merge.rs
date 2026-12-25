//! 行単位の差分と 3-way マージ（docs/concept-r4.md §5-14）。差分は imara-diff（Histogram）で取る
//! （§8 の B6。2026-12-17 に決めた）。
//!
//! - [`line_hunks`] … 変わった行の範囲の列。差分の画面（§5-3 の 2）に使う
//! - [`changes`] … 古いテキストを新しいテキストにする置き換えの列。外部変更の読み直しで、
//!   バッファに「編集」として適用する（変わっていない部分の Anchor をそのまま残すため）
//! - [`merge3`] … 共通の祖先（基準の内容）、自分（バッファ）、相手（ディスク）の 3-way マージ。
//!   両方が同じ場所（隣り合う場所を含む）を違うように変えていれば衝突にする
//! - [`merge3_marked`] … 衝突した所に、git と同じ印（`<<<<<<<`、`=======`、`>>>>>>>`）を入れてマージする
//!   （外部変更の衝突を、バッファの中で直すため。§8 の B3）

use std::ops::Range;

use imara_diff::{Algorithm, Diff, InternedInput};

/// 各行の先頭のバイトのオフセット（最後に末尾を加える）。行は `\n` を含む
pub fn line_starts(s: &str) -> Vec<usize> {
    let mut v = vec![0];
    v.extend(s.match_indices('\n').map(|(i, _)| i + 1));
    if *v.last().expect("空ではない") != s.len() {
        v.push(s.len());
    }
    v
}

/// 行の範囲の差分（`before` の行の範囲 → `after` の行の範囲）。前から順に並ぶ。
/// 行は `\n` で区切る（末尾の改行の無い最後の行も 1 行）
pub fn line_hunks(before: &str, after: &str) -> Vec<(Range<usize>, Range<usize>)> {
    let input = InternedInput::new(before, after);
    let mut diff = Diff::compute(Algorithm::Histogram, &input);
    diff.postprocess_lines(&input);
    diff.hunks()
        .map(|h| (h.before.start as usize..h.before.end as usize, h.after.start as usize..h.after.end as usize))
        .collect()
}

/// `old` を `new` にする置き換え: (`old` のバイトの範囲, 置き換えるテキスト)。前から順に並ぶ。
/// 適用するときは後ろから行う（前の置き換えで、後ろのオフセットがずれないように）
pub fn changes(old: &str, new: &str) -> Vec<(Range<usize>, String)> {
    let (ol, nl) = (line_starts(old), line_starts(new));
    line_hunks(old, new)
        .into_iter()
        .map(|(b, a)| (ol[b.start]..ol[b.end], new[nl[a.start]..nl[a.end]].to_string()))
        .collect()
}

/// マージできなかった
#[derive(Debug, PartialEq, Eq)]
pub struct Conflict {
    /// 衝突した箇所の数
    pub count: usize,
    /// 最初の衝突の、共通の祖先での行（1 から）
    pub first_line: usize,
}

/// 3-way マージ。衝突が無ければ、マージしたテキストを返す
pub fn merge3(base: &str, ours: &str, theirs: &str) -> Result<String, Conflict> {
    match merge(base, ours, theirs, None) {
        (m, None) => Ok(m),
        (_, Some(c)) => Err(c),
    }
}

/// 衝突した所に印を入れる 3-way マージ。マージしたテキストと、衝突の数を返す。
/// 印は git と同じ形（`<<<<<<< 自分の名前`、自分の行、`=======`、相手の行、`>>>>>>> 相手の名前`）
pub fn merge3_marked(base: &str, ours: &str, theirs: &str, names: (&str, &str)) -> (String, usize) {
    let (m, c) = merge(base, ours, theirs, Some(names));
    (m, c.map_or(0, |c| c.count))
}

/// 3-way マージ。`names` が無ければ、衝突したときはテキストを作り終えない（返すテキストは使わない）
fn merge(base: &str, ours: &str, theirs: &str, names: Option<(&str, &str)>) -> (String, Option<Conflict>) {
    if ours == theirs || theirs == base {
        return (ours.to_string(), None);
    }
    if ours == base {
        return (theirs.to_string(), None);
    }
    let (bl, ol, tl) = (line_starts(base), line_starts(ours), line_starts(theirs));
    // (祖先の行の範囲, 変えた側の行の範囲, 0 = 自分 / 1 = 相手)
    let mut all: Vec<(Range<usize>, Range<usize>, usize)> = Vec::new();
    all.extend(line_hunks(base, ours).into_iter().map(|(b, a)| (b, a, 0)));
    all.extend(line_hunks(base, theirs).into_iter().map(|(b, a)| (b, a, 1)));
    all.sort_by_key(|(b, _, side)| (b.start, b.end, *side));

    let texts = [ours, theirs];
    let starts = [&ol, &tl];
    // 各側で、まだ処理していない部分の「祖先の行 → その側の行」のずれ
    let mut delta = [0isize; 2];
    let mut out = String::with_capacity(ours.len().max(theirs.len()));
    let mut pos = 0; // 祖先の、ここまで出力した行
    let mut conflict: Option<Conflict> = None;
    let mut i = 0;
    while i < all.len() {
        // 重なるか隣り合う変更をまとめる
        let (gs, mut ge) = (all[i].0.start, all[i].0.end);
        let mut j = i + 1;
        while j < all.len() && all[j].0.start <= ge {
            ge = ge.max(all[j].0.end);
            j += 1;
        }
        let group = &all[i..j];
        out.push_str(&base[bl[pos]..bl[gs]]);
        // 各側で、このまとまりの祖先の範囲 [gs, ge) に当たる部分
        let mut sides: [Option<&str>; 2] = [None, None];
        for side in 0..2 {
            let changed: Vec<_> = group.iter().filter(|h| h.2 == side).collect();
            if changed.is_empty() {
                continue;
            }
            let growth: isize = changed.iter().map(|h| h.1.len() as isize - h.0.len() as isize).sum();
            let s = (gs as isize + delta[side]) as usize;
            let e = (ge as isize + delta[side] + growth) as usize;
            sides[side] = Some(&texts[side][starts[side][s]..starts[side][e]]);
            delta[side] += growth;
        }
        match sides {
            [Some(o), Some(t)] if o != t => {
                let c = conflict.get_or_insert(Conflict { count: 0, first_line: gs + 1 });
                c.count += 1;
                let Some((on, tn)) = names else { return (String::new(), conflict) };
                // 末尾の改行の無い最後の行でも、印は行の頭に置く
                let nl = |s: &str| if s.is_empty() || s.ends_with('\n') { "" } else { "\n" };
                out.push_str(&format!("<<<<<<< {on}\n{o}{}=======\n{t}{}>>>>>>> {tn}\n", nl(o), nl(t)));
            }
            [Some(x), _] | [None, Some(x)] => out.push_str(x),
            [None, None] => unreachable!("まとまりには変更が 1 つ以上ある"),
        }
        pos = ge;
        i = j;
    }
    out.push_str(&base[bl[pos]..]);
    (out, conflict)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apply(old: &str, ch: &[(Range<usize>, String)]) -> String {
        let mut s = old.to_string();
        for (r, t) in ch.iter().rev() {
            s.replace_range(r.clone(), t);
        }
        s
    }

    #[test]
    fn 差分を置き換えの列にする() {
        let cases = [
            ("a\nb\nc\n", "a\nB\nc\n"),
            ("a\nb\nc\n", "x\na\nc\nd\n"),
            ("", "new\n"),
            ("old\n", ""),
            ("no newline", "no newline\nmore"),
            ("日本\n語\n", "日本\n言語\n"),
        ];
        for (old, new) in cases {
            let ch = changes(old, new);
            assert_eq!(apply(old, &ch), new, "{old:?} → {new:?}");
        }
        assert_eq!(changes("a\nb\nc\n", "a\nB\nc\n"), vec![(2..4, "B\n".to_string())], "変わった行だけ");
    }

    #[test]
    fn 離れた変更はマージする() {
        let base = "1\n2\n3\n4\n5\n6\n";
        let ours = "1\nOURS\n3\n4\n5\n6\n";
        let theirs = "1\n2\n3\n4\nTHEIRS\n6\nadded\n";
        assert_eq!(merge3(base, ours, theirs).unwrap(), "1\nOURS\n3\n4\nTHEIRS\n6\nadded\n");
        // 同じ変更は 1 つにする
        assert_eq!(merge3(base, ours, "1\nOURS\n3\n4\n5\n6\nx\n").unwrap(), "1\nOURS\n3\n4\n5\n6\nx\n");
        // 片方しか変えていない
        assert_eq!(merge3(base, base, theirs).unwrap(), theirs);
        assert_eq!(merge3(base, ours, base).unwrap(), ours);
    }

    #[test]
    fn 同じ場所を違うように変えたら衝突() {
        let base = "1\n2\n3\n4\n5\n";
        assert_eq!(merge3(base, "1\nA\n3\n4\n5\n", "1\nB\n3\n4\n5\n"), Err(Conflict { count: 1, first_line: 2 }));
        // 隣り合う行の変更も衝突にする（git と同じ）
        assert!(merge3(base, "1\nA\n3\n4\n5\n", "1\n2\nB\n4\n5\n").is_err());
        // 1 行あいていればマージする
        assert_eq!(merge3(base, "1\nA\n3\n4\n5\n", "1\n2\n3\nB\n5\n").unwrap(), "1\nA\n3\nB\n5\n");
    }

    #[test]
    fn 衝突した所に印を入れる() {
        let base = "1\n2\n3\n4\n5\n6\n";
        let ours = "1\nA\n3\n4\n5\nX\n";
        let theirs = "1\nB\nB2\n3\n4\n5\n6\n";
        let (m, n) = merge3_marked(base, ours, theirs, ("バッファ", "ディスク"));
        assert_eq!(n, 1);
        assert_eq!(m, "1\n<<<<<<< バッファ\nA\n=======\nB\nB2\n>>>>>>> ディスク\n3\n4\n5\nX\n");
        // 片方が消した所と、末尾の改行の無い行
        let (m, n) = merge3_marked("a\nb", "a\n", "a\nc", ("o", "t"));
        assert_eq!(n, 1);
        assert_eq!(m, "a\n<<<<<<< o\n=======\nc\n>>>>>>> t\n");
        // 衝突が無ければ merge3 と同じ
        assert_eq!(merge3_marked(base, ours, base, ("o", "t")), (ours.to_string(), 0));
        assert_eq!(merge3_marked(base, "1\nA\n3\n4\n5\n6\n", "1\n2\n3\n4\n5\nZ\n", ("o", "t")).0, "1\nA\n3\n4\n5\nZ\n");
    }

    #[test]
    fn 末尾の改行の無いテキスト() {
        let base = "a\nb\nc";
        assert_eq!(merge3(base, "A\nb\nc", "a\nb\nc\nd").unwrap(), "A\nb\nc\nd");
    }
}
