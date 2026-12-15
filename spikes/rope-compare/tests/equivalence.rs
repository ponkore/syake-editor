//! アダプタの正しさの確認: ropey と crop が、素朴な String 実装と同じ結果を返すか。
//! ベンチマークの数値を信用する前提として、両者が同じ意味の操作をしていることを確かめる。

use rope_compare::*;

/// 比較の基準にする素朴な実装。
struct Reference<'a>(&'a str);

impl Reference<'_> {
    fn line_starts(&self) -> Vec<usize> {
        std::iter::once(0)
            .chain(self.0.match_indices('\n').map(|(i, _)| i + 1))
            .collect()
    }
    fn byte_to_line(&self, b: usize) -> usize {
        self.0[..b].bytes().filter(|&c| c == b'\n').count()
    }
    fn byte_to_utf16(&self, b: usize) -> usize {
        self.0[..b].encode_utf16().count()
    }
}

fn check<R: TextRope>(r: &R, expected: &str, rng: &mut Rng) {
    let name = R::NAME;
    assert_eq!(r.contents(), expected, "{name}: 内容が一致しない");
    assert_eq!(r.len_bytes(), expected.len(), "{name}: 長さ");

    let reference = Reference(expected);
    let starts = reference.line_starts();
    assert_eq!(r.line_count(), starts.len(), "{name}: 行数（{expected:?}）");
    for (line, &start) in starts.iter().enumerate() {
        assert_eq!(r.line_to_byte(line), start, "{name}: line_to_byte({line})");
    }

    // 文字境界上のランダムな位置で、行と UTF-16 の変換を確かめる。
    for _ in 0..50 {
        let mut b = rng.below(expected.len() + 1);
        while !expected.is_char_boundary(b) {
            b -= 1;
        }
        assert_eq!(r.byte_to_line(b), reference.byte_to_line(b), "{name}: byte_to_line({b})");
        let u = reference.byte_to_utf16(b);
        assert_eq!(r.byte_to_utf16(b), u, "{name}: byte_to_utf16({b})");
        assert_eq!(r.utf16_to_byte(u), b, "{name}: utf16_to_byte({u})");
    }
}

#[test]
fn edge_cases() {
    let mut rng = Rng::new(1);
    for s in [
        "",
        "\n",
        "a",
        "a\n",
        "a\nb",
        "\n\n\n",
        "a\r\nb\r\n",
        "日本語\n😀𠮷\n①〜\n",
        "末尾に改行なし😀",
    ] {
        check(&RopeyRope::from_str(s), s, &mut rng);
        check(&CropRope::from_str(s), s, &mut rng);
    }
}

#[test]
fn random_edits_match_reference() {
    let base = gen_corpus(2_000, 99);
    let ops = gen_random_edit_ops(&base, 3_000, 5);
    let mut expected = base.clone();
    let mut a = RopeyRope::from_str(&base);
    let mut b = CropRope::from_str(&base);
    let mut rng = Rng::new(2);
    for (i, op) in ops.iter().enumerate() {
        match op {
            Op::Insert(at, t) => expected.insert_str(*at, t),
            Op::Delete(r) => expected.replace_range(r.clone(), ""),
        }
        apply(&mut a, op);
        apply(&mut b, op);
        if i % 250 == 0 {
            check(&a, &expected, &mut rng);
            check(&b, &expected, &mut rng);
        }
    }
    check(&a, &expected, &mut rng);
    check(&b, &expected, &mut rng);
}

#[test]
fn typing_matches_reference() {
    let base = gen_corpus(500, 3);
    let ops = gen_typing_ops(&base, 2_000, 4);
    let mut expected = base.clone();
    let mut a = RopeyRope::from_str(&base);
    let mut b = CropRope::from_str(&base);
    for op in &ops {
        match op {
            Op::Insert(at, t) => expected.insert_str(*at, t),
            Op::Delete(r) => expected.replace_range(r.clone(), ""),
        }
        apply(&mut a, op);
        apply(&mut b, op);
    }
    let mut rng = Rng::new(3);
    check(&a, &expected, &mut rng);
    check(&b, &expected, &mut rng);
}

#[test]
fn snapshot_is_isolated() {
    // スナップショット（clone）後に元を編集しても、スナップショットは変わらないこと。
    fn run<R: TextRope>() {
        let mut r = R::from_str("abc\n日本語\n");
        let snap = r.clone();
        r.insert(0, "X");
        r.delete(4..5);
        assert_eq!(snap.contents(), "abc\n日本語\n", "{}", R::NAME);
        assert_eq!(r.contents(), "Xabc日本語\n", "{}", R::NAME);
    }
    run::<RopeyRope>();
    run::<CropRope>();
}
