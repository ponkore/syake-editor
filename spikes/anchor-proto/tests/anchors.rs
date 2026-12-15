//! Anchor の意味と、3 つの格納方法の正しさの確認。

use anchor_proto::testdata::*;
use anchor_proto::*;

// ---------------------------------------------------------------------------
// 位置の変換規則
// ---------------------------------------------------------------------------

fn ins(start: usize, len: usize) -> Edit {
    Edit { start, old_len: 0, new_len: len }
}
fn del(start: usize, end: usize) -> Edit {
    Edit { start, old_len: end - start, new_len: 0 }
}
fn repl(start: usize, end: usize, len: usize) -> Edit {
    Edit { start, old_len: end - start, new_len: len }
}

#[test]
fn insertion_rules() {
    let e = ins(5, 3);
    assert_eq!(e.transform(4, Bias::Left), 4, "前はそのまま");
    assert_eq!(e.transform(5, Bias::Left), 5, "ちょうどの位置: Left は挿入文字の前に残る");
    assert_eq!(e.transform(5, Bias::Right), 8, "ちょうどの位置: Right は挿入文字の後ろへ");
    assert_eq!(e.transform(6, Bias::Left), 9, "後ろは挿入した長さだけずれる");
}

#[test]
fn deletion_rules() {
    let e = del(5, 10);
    assert_eq!(e.transform(4, Bias::Right), 4);
    for pos in 5..=10 {
        for bias in [Bias::Left, Bias::Right] {
            assert_eq!(e.transform(pos, bias), 5, "削除範囲の中（両端を含む）は開始位置に寄る");
        }
    }
    assert_eq!(e.transform(11, Bias::Left), 6);
}

#[test]
fn replacement_rules() {
    let e = repl(5, 10, 2); // 5 バイトを 2 バイトで置き換え
    assert_eq!(e.transform(7, Bias::Left), 5, "置き換えられた範囲の中: Left は新しいテキストの前");
    assert_eq!(e.transform(7, Bias::Right), 7, "置き換えられた範囲の中: Right は新しいテキストの後ろ");
    assert_eq!(e.transform(10, Bias::Left), 5);
    assert_eq!(e.transform(10, Bias::Right), 7);
    assert_eq!(e.transform(12, Bias::Left), 9);
}

#[test]
fn range_rules() {
    let r = 10..20;
    assert_eq!(ins(15, 3).transform_range(r.clone()), None, "内部への挿入で無効");
    assert_eq!(ins(10, 3).transform_range(r.clone()), Some(13..23), "始点ちょうどへの挿入は範囲に含めない");
    assert_eq!(ins(20, 3).transform_range(r.clone()), Some(10..20), "終点ちょうどへの挿入も含めない");
    assert_eq!(del(5, 10).transform_range(r.clone()), Some(5..15), "直前の削除");
    assert_eq!(del(5, 11).transform_range(r.clone()), None, "範囲にかかる削除で無効");
    assert_eq!(del(20, 25).transform_range(r.clone()), Some(10..20), "直後の削除");
    assert_eq!(repl(0, 10, 2).transform_range(r.clone()), Some(2..12), "直前の置換");
    assert_eq!(repl(12, 13, 1).transform_range(r.clone()), None, "内部の置換で無効");
    assert_eq!(ins(10, 3).transform_range(10..10), Some(13..13), "空の範囲への挿入");
    assert_eq!(del(10, 10).transform_range(r), Some(10..20));
}

#[test]
fn edit_log_versions() {
    let mut log = EditLog::new();
    assert_eq!(log.version(), 0);
    log.push(ins(0, 2)); // 版 0 → 1
    log.push(del(10, 15)); // 版 1 → 2
    assert_eq!(log.version(), 2);
    assert_eq!(log.transform(20, Bias::Left, 0), 17, "版 0 の 20 → +2 → 22 → -5 → 17");
    assert_eq!(log.transform(20, Bias::Left, 1), 15, "版 1 の 20 → -5 → 15");
    log.compact(1);
    assert_eq!(log.oldest(), 1);
    assert_eq!(log.transform(20, Bias::Left, 1), 15);
}

#[test]
#[should_panic(expected = "すでに捨てられている")]
fn transform_from_compacted_version_panics() {
    let mut log = EditLog::new();
    log.push(ins(0, 1));
    log.compact(1);
    log.transform(0, Bias::Left, 0);
}

// ---------------------------------------------------------------------------
// 格納方法の正しさ（素朴な実装との比較）
// ---------------------------------------------------------------------------

/// 素朴な基準: 全 Anchor を Edit::transform で 1 つずつ動かす。
struct Reference {
    anchors: Vec<Option<(usize, Bias)>>, // AnchorId の番号で引く
}

impl Reference {
    fn set(&mut self, id: AnchorId, v: Option<(usize, Bias)>) {
        let i = id.0 as usize;
        if self.anchors.len() <= i {
            self.anchors.resize(i + 1, None);
        }
        self.anchors[i] = v;
    }
    fn apply(&mut self, e: &Edit) {
        for (o, b) in self.anchors.iter_mut().flatten() {
            *o = e.transform(*o, *b);
        }
    }
}

fn check_store<S: AnchorStore>() {
    let text = gen_corpus(300, 11);
    let mut buf: Buffer<S> = Buffer::new(&text);
    buf.compact_limit = Some(64); // 編集ログの切り詰めも何度も起こす
    let mut reference = Reference { anchors: Vec::new() };
    let mut rng = Rng::new(5);
    let bias = |rng: &mut Rng| if rng.chance(50) { Bias::Left } else { Bias::Right };

    // 一括作成
    let items: Vec<(usize, Bias)> =
        random_positions(&text, 1500, 1).into_iter().map(|p| (p, bias(&mut rng))).collect();
    let ids = buf.anchors.create_batch(&items, &buf.log);
    for (id, item) in ids.iter().zip(&items) {
        reference.set(*id, Some(*item));
    }
    // 同じ位置に Left と Right を混ぜた Anchor（並び順の逆転が起きやすい状況）
    for p in random_positions(&text, 50, 2) {
        for b in [Bias::Right, Bias::Left, Bias::Right] {
            let id = buf.anchors.create(p, b, &buf.log);
            reference.set(id, Some((p, b)));
        }
    }

    let mut ops = gen_random_ops(&text, 1500, 3);
    let typed_base = {
        let mut r = crop::Rope::from(text.as_str());
        for op in &ops {
            r.replace(op.range.clone(), &op.text);
        }
        r.to_string()
    };
    ops.extend(gen_typing_ops(&typed_base, 1500, 200, 4));

    let mut out = Vec::new();
    for (i, op) in ops.iter().enumerate() {
        let e = Edit { start: op.range.start, old_len: op.range.len(), new_len: op.text.len() };
        buf.edit(op.range.clone(), &op.text);
        if !(op.range.is_empty() && op.text.is_empty()) {
            reference.apply(&e);
        }

        // ときどき Anchor を削除・追加する（ハンドルの再利用を含む）
        if i % 50 == 0 {
            for _ in 0..10 {
                let i = rng.below(reference.anchors.len());
                if reference.anchors[i].is_some() {
                    buf.anchors.remove(AnchorId(i as u32));
                    reference.set(AnchorId(i as u32), None);
                }
            }
            for _ in 0..10 {
                let p = {
                    let mut b = rng.below(buf.rope.byte_len() + 1);
                    while !buf.rope.is_char_boundary(b) {
                        b -= 1;
                    }
                    b
                };
                let b = bias(&mut rng);
                let id = buf.anchors.create(p, b, &buf.log);
                reference.set(id, Some((p, b)));
            }
        }

        if i % 100 == 0 || i + 1 == ops.len() {
            buf.anchors.debug_check();
            assert_eq!(
                buf.anchors.len(),
                reference.anchors.iter().flatten().count(),
                "{}: 件数",
                S::NAME
            );
            for (id, v) in reference.anchors.iter().enumerate() {
                if let Some((o, _)) = v {
                    let got = buf.anchors.resolve(AnchorId(id as u32), &buf.log);
                    assert_eq!(got, *o, "{}: Anchor {id} の位置（操作 {i}）", S::NAME);
                    assert!(buf.rope.is_char_boundary(got), "{}: 文字境界にない", S::NAME);
                }
            }
            // 範囲の検索
            let len = buf.rope.byte_len();
            let a = rng.below(len + 1);
            let range = a..(a + rng.below(2000)).min(len + 1);
            out.clear();
            buf.anchors.in_range(range.clone(), &buf.log, &mut out);
            out.sort();
            let mut expected: Vec<(AnchorId, usize)> = reference
                .anchors
                .iter()
                .enumerate()
                .filter_map(|(id, v)| v.map(|(o, _)| (AnchorId(id as u32), o)))
                .filter(|(_, o)| range.contains(o))
                .collect();
            expected.sort();
            assert_eq!(out, expected, "{}: in_range({range:?})", S::NAME);
        }
    }
    assert!(buf.log.len() <= 64, "編集ログが切り詰められていない");
}

#[test]
fn eager_vec_matches_reference() {
    check_store::<EagerVec>();
}

#[test]
fn sorted_vec_matches_reference() {
    check_store::<SortedVec>();
}

#[test]
fn lazy_log_matches_reference() {
    check_store::<LazyLog>();
}

// ---------------------------------------------------------------------------
// スナップショットに対して出した結果を、現在の版に変換する
// ---------------------------------------------------------------------------

#[test]
fn snapshot_results_are_transformed_to_current_version() {
    let text = gen_corpus(2000, 21);
    let mut buf: Buffer<SortedVec> = Buffer::new(&text);
    buf.compact_limit = Some(64);

    // バックグラウンド処理の模型: スナップショットに対して NEEDLE を検索する。
    let snap = buf.snapshot();
    let snap_text = snap.rope.to_string();
    let found: Vec<_> =
        snap_text.match_indices(NEEDLE).map(|(i, m)| i..i + m.len()).collect();
    assert!(found.len() > 100);

    // その間に利用者が編集を続ける（編集ログの切り詰めも起きるが、スナップショットの版より後ろは残る）。
    for op in gen_random_ops(&text, 800, 22) {
        buf.edit(op.range, &op.text);
    }
    assert!(buf.log.len() > 64, "使用中のスナップショットが必要とする編集ログは捨てない");

    // 結果を現在の版に変換して反映する。
    let mut alive = 0;
    let mut invalidated = 0;
    for r in &found {
        match buf.log.transform_range(r.clone(), snap.version) {
            Some(nr) => {
                assert_eq!(buf.rope.byte_slice(nr.clone()).to_string(), NEEDLE, "{r:?} → {nr:?}");
                alive += 1;
            }
            None => invalidated += 1,
        }
    }
    assert!(alive > 0 && invalidated > 0, "生きている {alive}、無効 {invalidated}");

    // スナップショットを手放せば、編集ログは捨てられる。
    buf.release(&snap);
    buf.compact();
    assert!(buf.log.is_empty());
}
