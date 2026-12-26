//! ランダムな編集で、Anchor、スナップショット、undo を確かめる（試作は `spikes/anchor-proto/tests/anchors.rs`）。

use std::ops::Range;

use syake_buffer::{AnchorId, Bias, Buffer, Edit};

/// 再現性のための小さな擬似乱数（xorshift64*）。
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed.max(1))
    }
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn chance(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }
    fn pick<'a>(&mut self, xs: &[&'a str]) -> &'a str {
        xs[self.below(xs.len())]
    }
    fn bias(&mut self) -> Bias {
        if self.chance(50) { Bias::Left } else { Bias::Right }
    }
}

const NEEDLE: &str = "anchor";
const WORDS: &[&str] =
    &["fn", "let", "buffer", NEEDLE, "rope", "{", "}", "0", "日本語", "のテキスト", "。", "😀", "𠮷", "\n", " "];

fn corpus(lines: usize, rng: &mut Rng) -> String {
    let mut s = String::new();
    for _ in 0..lines {
        for _ in 0..rng.below(8) {
            s.push_str(rng.pick(WORDS));
            s.push(' ');
        }
        s.push('\n');
    }
    s
}

fn boundary(b: &Buffer, rng: &mut Rng) -> usize {
    let mut p = rng.below(b.len_bytes() + 1);
    while !b.is_char_boundary(p) {
        p -= 1;
    }
    p
}

/// ランダムな挿入、削除、置換、打鍵
fn random_edit(b: &Buffer, rng: &mut Rng) -> (Range<usize>, String) {
    let start = boundary(b, rng);
    let len = b.len_bytes();
    let end_after = |rng: &mut Rng, max: usize| {
        let mut e = (start + 1 + rng.below(max)).min(len);
        while !b.is_char_boundary(e) {
            e -= 1;
        }
        e.max(start)
    };
    let snippet = |rng: &mut Rng| (0..1 + rng.below(3)).map(|_| rng.pick(WORDS)).collect::<String>();
    match rng.below(10) {
        0..4 => (start..start, snippet(rng)),
        4..6 => (start..start, rng.pick(WORDS).chars().next().unwrap().to_string()),
        6..8 => (start..end_after(rng, 60), String::new()),
        _ => (start..end_after(rng, 30), snippet(rng)),
    }
}

/// 素朴な基準: 全 Anchor を Edit::transform で 1 つずつ動かす。
#[derive(Default)]
struct Reference(Vec<Option<(usize, Bias)>>);

impl Reference {
    fn set(&mut self, id: AnchorId, v: Option<(usize, Bias)>) {
        let i = id.0 as usize;
        if self.0.len() <= i {
            self.0.resize(i + 1, None);
        }
        self.0[i] = v;
    }
    fn apply(&mut self, e: &Edit) {
        for (o, b) in self.0.iter_mut().flatten() {
            *o = e.transform(*o, *b);
        }
    }
}

#[test]
fn anchor_は素朴な実装と同じに動く() {
    let mut rng = Rng::new(5);
    let mut b = Buffer::from_text(&corpus(300, &mut rng));
    b.set_compact_limit(64);
    let set = b.add_anchor_set();
    let mut reference = Reference::default();

    let items: Vec<_> = (0..1500).map(|_| (boundary(&b, &mut rng), rng.bias())).collect();
    for (id, item) in b.create_anchors(set, &items).into_iter().zip(&items) {
        reference.set(id, Some(*item));
    }
    // 同じ位置に Left と Right を混ぜる（並び順の逆転が起きやすい）
    for _ in 0..50 {
        let p = boundary(&b, &mut rng);
        for bias in [Bias::Right, Bias::Left, Bias::Right] {
            let id = b.create_anchor(set, p, bias);
            reference.set(id, Some((p, bias)));
        }
    }

    for i in 0..3000 {
        let (range, text) = random_edit(&b, &mut rng);
        let e = Edit { start: range.start, old_len: range.len(), new_len: text.len() };
        b.edit(range.clone(), &text);
        if !(range.is_empty() && text.is_empty()) {
            reference.apply(&e);
        }

        // ときどき Anchor を削除・追加・移動する（ハンドルの再利用を含む）
        if i % 50 == 0 {
            for _ in 0..10 {
                let k = rng.below(reference.0.len());
                if reference.0[k].is_some() {
                    b.remove_anchor(set, AnchorId(k as u32));
                    reference.set(AnchorId(k as u32), None);
                }
            }
            for _ in 0..10 {
                let (p, bias) = (boundary(&b, &mut rng), rng.bias());
                let id = b.create_anchor(set, p, bias);
                reference.set(id, Some((p, bias)));
            }
            for _ in 0..10 {
                let k = rng.below(reference.0.len());
                if let Some((_, bias)) = reference.0[k] {
                    let p = boundary(&b, &mut rng);
                    b.move_anchor(set, AnchorId(k as u32), p);
                    reference.set(AnchorId(k as u32), Some((p, bias)));
                }
            }
        }

        if i % 100 == 0 || i == 2999 {
            let anchors = b.anchors(set);
            anchors.debug_check();
            assert_eq!(anchors.len(), reference.0.iter().flatten().count(), "件数");
            for (k, v) in reference.0.iter().enumerate() {
                if let Some((o, _)) = v {
                    let got = anchors.offset(AnchorId(k as u32));
                    assert_eq!(got, *o, "Anchor {k} の位置（操作 {i}）");
                    assert!(b.is_char_boundary(got), "文字境界にない");
                }
            }
            let a = rng.below(b.len_bytes() + 1);
            let range = a..(a + rng.below(2000)).min(b.len_bytes() + 1);
            let mut got: Vec<_> = anchors.in_range(range.clone()).collect();
            got.sort();
            let mut expected: Vec<_> = reference
                .0
                .iter()
                .enumerate()
                .filter_map(|(k, v)| v.map(|(o, _)| (AnchorId(k as u32), o)))
                .filter(|(_, o)| range.contains(o))
                .collect();
            expected.sort();
            assert_eq!(got, expected, "in_range({range:?})");
        }
    }
    assert!(b.log().len() <= 64, "編集ログが切り詰められていない");
}

#[test]
fn スナップショットの結果を現在の版に変換する() {
    let mut rng = Rng::new(21);
    let mut b = Buffer::from_text(&corpus(2000, &mut rng));
    b.set_compact_limit(64);

    // バックグラウンド処理の模型: スナップショットに対して NEEDLE を検索する
    let snap = b.snapshot();
    let found: Vec<_> = snap.text().match_indices(NEEDLE).map(|(i, m)| i..i + m.len()).collect();
    assert!(found.len() > 100);

    for _ in 0..800 {
        let (range, text) = random_edit(&b, &mut rng);
        b.edit(range, &text);
    }
    assert!(b.log().len() > 64, "使用中のスナップショットが必要とする編集ログは捨てない");

    let (mut alive, mut invalidated) = (0, 0);
    for r in &found {
        match b.log().transform_range(r.clone(), snap.version()) {
            Some(nr) => {
                assert_eq!(b.slice(nr.clone()), NEEDLE, "{r:?} → {nr:?}");
                alive += 1;
            }
            None => invalidated += 1,
        }
    }
    assert!(alive > 0 && invalidated > 0, "生きている {alive}、無効 {invalidated}");

    drop(snap);
    b.compact();
    assert!(b.log().is_empty());
}

#[test]
fn undo_で各まとまりの前のテキストに戻り_redo_で戻る() {
    let mut rng = Rng::new(7);
    let mut b = Buffer::from_text(&corpus(200, &mut rng));
    // 各まとまりの後のテキスト
    let mut texts = vec![b.text()];
    for _ in 0..300 {
        b.undo_boundary();
        let mut changed = false;
        for _ in 0..1 + rng.below(5) {
            let (range, text) = random_edit(&b, &mut rng);
            changed |= !(range.is_empty() && text.is_empty());
            b.edit(range, &text);
        }
        if changed {
            texts.push(b.text());
        }
    }
    for i in (0..texts.len() - 1).rev() {
        let p = b.undo().expect("undo できる");
        assert_eq!(b.text(), texts[i], "undo で 1 つ前のまとまりの後に戻る");
        assert!(b.is_char_boundary(p));
    }
    assert_eq!(b.undo(), None);
    for t in &texts[1..] {
        assert!(b.redo().is_some());
        assert_eq!(b.text(), *t);
    }
    assert_eq!(b.redo(), None);

    // 途中まで undo して、そこで編集したら、枝分かれする
    for _ in 0..10 {
        b.undo();
    }
    b.edit(0..0, "新しい編集");
    assert!(!b.can_redo());

    // 枝を作りながら編集し、どの時点へも、でたらめな順に移れる
    let mut seen = std::collections::HashMap::new();
    for _ in 0..300 {
        let states = b.undo_states();
        if rng.below(3) == 0 {
            let to = states[rng.below(states.len())].id;
            b.undo_goto(to);
            assert_eq!(b.undo_current(), to);
        } else {
            b.undo_boundary();
            let (range, text) = random_edit(&b, &mut rng);
            b.edit(range, &text);
        }
        let (now, text) = (b.undo_current(), b.text());
        assert_eq!(*seen.entry(now).or_insert_with(|| text.clone()), text, "同じ時点は同じ内容");
    }
    for (id, text) in &seen {
        assert_eq!(b.undo_text(*id).as_ref(), Some(text));
        b.undo_goto(*id);
        assert_eq!(b.text(), *text);
    }
}
