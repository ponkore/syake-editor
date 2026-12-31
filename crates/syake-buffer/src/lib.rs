//! バッファ層（docs/concept-r4.md §4-4、§4-4-1）。
//!
//! - テキスト: crop（`=0.4.3`、`utf16-metric`）。**Rope の操作はこのクレートの中に閉じ込め、外には出さない**
//!   （ropey に差し替えられるようにするため）
//! - [`edit`] … 編集の表現（「`start` から `old_len` バイトを `new_len` バイトで置き換える」）、
//!   位置と範囲の変換規則、版番号つきの編集ログ
//! - [`anchor`] … Anchor（「オフセット ＋ 寄り方」）。位置の順に並べた配列で持つ
//! - [`Snapshot`] … バックグラウンドの処理に渡すテキストと版。結果の位置は編集ログで現在の版に変換する
//! - undo の記録（編集ログとは別に持つ。戻ってから編集すると、枝分かれする）
//! - 基準の内容（最後に読み込んだか保存した時点の内容。§5-14）。未保存の変更があるかの判断、
//!   外部変更の 3-way マージの共通の祖先に使う
//! - 確認済みの内容（利用者が最後に確認済みにした時点の内容。最初は読み込んだ時点）。「前回見た時点から」の
//!   差分に使う（§5-3 の 2）
//! - 行と桁つきの編集（[`PointEdit`]）。tree-sitter の構文木を編集に合わせるのに使う（§7-1）
//! - 読み取り専用の範囲（[`guard`]。emacs の text property の `read-only` に当たる。§4-4-2）
//!
//! 位置の単位はバイトのオフセット。LSP とやりとりするときだけ UTF-16 に変換する。
//! 行区切りは `\n` だけを想定する（改行コードの変換はファイルの読み書きで行う。§5-14）。

pub mod anchor;
pub mod edit;
pub mod guard;
mod undo;

use std::cell::Cell;
use std::ops::Range;
use std::sync::{Arc, Weak};

use crop::Rope;

pub use anchor::{AnchorId, AnchorSet};
pub use edit::{Bias, Edit, EditLog, Version};
pub use guard::Sticky;
pub use undo::{UndoState, UndoText};

/// Anchor の集まりの番号。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AnchorSetId(u32);

/// 行と桁で表した位置（桁は行の先頭からのバイト数。tree-sitter の Point と同じ）
pub type Point = (usize, usize);

/// 行と桁つきの編集（tree-sitter の InputEdit と同じ形）。位置は、その編集の直前の内容での位置。
/// `new_end` と `new_end_point` だけは、編集の後の内容での位置
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PointEdit {
    pub start: usize,
    pub old_end: usize,
    pub new_end: usize,
    pub start_point: Point,
    pub old_end_point: Point,
    pub new_end_point: Point,
}

/// 編集ログがこの件数を超えたら、使用中のスナップショットが必要としない古い編集を捨てる。
const COMPACT_LIMIT: usize = 4096;

/// テキスト ＋ 編集ログ ＋ Anchor ＋ undo の記録。
///
/// テキストを変えるのは [`Buffer::edit`]（と undo / redo）だけ。どの編集も、編集ログ、すべての Anchor、
/// undo の記録に反映される。
pub struct Buffer {
    rope: Rope,
    log: EditLog,
    sets: Vec<Option<AnchorSet>>,
    /// 使用中のスナップショット（版と、スナップショットが持つ印）
    pins: Vec<(Version, Weak<()>)>,
    history: undo::History,
    compact_limit: usize,
    /// 基準の内容（Rope の複製なので安い）
    base: Rope,
    /// 未保存の変更があるか（版ごとに覚えておく）
    modified_at: Cell<Option<(Version, bool)>>,
    /// 確認済みの内容（Rope の複製なので安い）
    reviewed: Rope,
    /// 行と桁つきの編集を溜めているなら、その列（[`Buffer::track_points`]）
    point_edits: Option<Vec<PointEdit>>,
    /// 読み取り専用の範囲
    guard: Option<guard::Guard>,
    /// 編集を確かめている間の記録（[`Buffer::begin_guard`]）
    txn: Option<guard::Txn>,
}

impl Default for Buffer {
    fn default() -> Self {
        Self::from_text("")
    }
}

impl Buffer {
    /// ポイントとマークを入れる Anchor の集まり（最初から作ってある）。
    pub const MARKS: AnchorSetId = AnchorSetId(0);

    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_text(text: &str) -> Self {
        Self {
            rope: Rope::from(text),
            log: EditLog::new(),
            sets: vec![Some(AnchorSet::new())],
            pins: Vec::new(),
            history: undo::History::default(),
            compact_limit: COMPACT_LIMIT,
            base: Rope::from(text),
            modified_at: Cell::new(None),
            reviewed: Rope::from(text),
            point_edits: None,
            guard: None,
            txn: None,
        }
    }

    // -----------------------------------------------------------------------
    // テキストを読む
    // -----------------------------------------------------------------------

    pub fn len_bytes(&self) -> usize {
        self.rope.byte_len()
    }

    pub fn is_empty(&self) -> bool {
        self.rope.is_empty()
    }

    /// 行の数（「`\n` の数 + 1」。crop の `line_len()` は末尾の改行の後ろを数えないので、そろえる）。
    pub fn line_count(&self) -> usize {
        line_count(&self.rope)
    }

    /// 行の内容（`\n` を含まない）。範囲外は空。
    ///
    /// LF と CRLF が混ざったファイルでは、行末の `\r` も含む（表示では `^M` として見せる）。
    pub fn line(&self, i: usize) -> String {
        if i < self.line_count() { self.slice(self.line_start(i)..self.line_end(i)) } else { String::new() }
    }

    /// 行の先頭のバイトのオフセット。範囲外は末尾。
    pub fn line_start(&self, i: usize) -> usize {
        if i < self.rope.line_len() { self.rope.byte_of_line(i) } else { self.len_bytes() }
    }

    /// 行の末尾（行区切りの前）のバイトのオフセット。範囲外は末尾。
    pub fn line_end(&self, i: usize) -> usize {
        if i + 1 < self.line_count() { self.line_start(i + 1) - 1 } else { self.len_bytes() }
    }

    /// オフセットのある行。末尾（`len_bytes()`）は最後の行。
    pub fn line_of(&self, offset: usize) -> usize {
        self.rope.line_of_byte(offset.min(self.len_bytes()))
    }

    pub fn slice(&self, range: Range<usize>) -> String {
        self.rope.byte_slice(range).to_string()
    }

    pub fn text(&self) -> String {
        self.rope.to_string()
    }

    pub fn is_char_boundary(&self, offset: usize) -> bool {
        offset <= self.len_bytes() && self.rope.is_char_boundary(offset)
    }

    /// `offset` から後ろへ、文字と、その先頭のオフセット。
    pub fn chars_from(&self, offset: usize) -> impl Iterator<Item = (usize, char)> + '_ {
        self.rope.byte_slice(offset..).chars().scan(offset, |o, c| {
            let at = *o;
            *o += c.len_utf8();
            Some((at, c))
        })
    }

    /// `offset` から前へ、文字と、その先頭のオフセット。
    pub fn chars_before(&self, offset: usize) -> impl Iterator<Item = (usize, char)> + '_ {
        self.rope.byte_slice(..offset).chars().rev().scan(offset, |o, c| {
            *o -= c.len_utf8();
            Some((*o, c))
        })
    }

    /// 次の文字の先頭（末尾ならそのまま）。
    pub fn next_char(&self, offset: usize) -> usize {
        let len = self.len_bytes();
        let mut b = (offset + 1).min(len);
        while !self.rope.is_char_boundary(b) {
            b += 1;
        }
        b
    }

    /// 前の文字の先頭（先頭ならそのまま）。
    pub fn prev_char(&self, offset: usize) -> usize {
        let mut b = offset.min(self.len_bytes()).saturating_sub(1);
        while !self.rope.is_char_boundary(b) {
            b -= 1;
        }
        b
    }

    /// オフセットの行と桁（桁は行の先頭からのバイト数）。
    pub fn point_of(&self, offset: usize) -> Point {
        let line = self.line_of(offset);
        (line, offset - self.line_start(line))
    }

    /// `offset` から、その位置を含む断片の終わりまでのバイト（tree-sitter に少しずつ渡す）。末尾なら空。
    pub fn chunk_at(&self, offset: usize) -> &[u8] {
        chunk_at(&self.rope, offset)
    }

    /// UTF-16 のオフセットへ（LSP とのやりとり用）。
    pub fn to_utf16(&self, offset: usize) -> usize {
        self.rope.utf16_code_unit_of_byte(offset)
    }

    /// UTF-16 のオフセットから（LSP とのやりとり用）。
    pub fn from_utf16(&self, utf16: usize) -> usize {
        self.rope.byte_of_utf16_code_unit(utf16)
    }

    // -----------------------------------------------------------------------
    // 編集
    // -----------------------------------------------------------------------

    /// `range` を `text` で置き換える。挿入は空の範囲、削除は空の文字列。
    ///
    /// # Panics
    /// `range` が範囲外、または文字境界にないとき。
    pub fn edit(&mut self, range: Range<usize>, text: &str) {
        self.note_guard(&range, text);
        self.edit_unguarded(range, text);
    }

    /// 読み取り専用の範囲を確かめずに、[`Buffer::edit`] と同じく置き換える（emacs の `inhibit-read-only`）。
    pub fn edit_unguarded(&mut self, range: Range<usize>, text: &str) {
        if let Some(c) = self.apply(range, text) {
            self.journal(&c);
            self.history.record(c);
        }
    }

    /// テキスト、編集ログ、Anchor に反映する（undo の記録はしない）。
    fn apply(&mut self, range: Range<usize>, text: &str) -> Option<undo::Change> {
        assert!(
            range.start <= range.end && self.is_char_boundary(range.start) && self.is_char_boundary(range.end),
            "編集の範囲 {range:?} が不正（長さ {}）",
            self.len_bytes()
        );
        if range.is_empty() && text.is_empty() {
            return None;
        }
        let old = self.slice(range.clone());
        let e = Edit { start: range.start, old_len: range.len(), new_len: text.len() };
        let points = self.point_edits.is_some().then(|| (self.point_of(range.start), self.point_of(range.end)));
        self.rope.replace(range, text);
        if let Some((start_point, old_end_point)) = points {
            let new_end_point = self.point_of(e.new_end());
            self.point_edits.get_or_insert_default().push(PointEdit {
                start: e.start,
                old_end: e.old_end(),
                new_end: e.new_end(),
                start_point,
                old_end_point,
                new_end_point,
            });
        }
        self.log.push(e);
        for s in self.sets.iter_mut().flatten() {
            s.apply_edit(&e);
        }
        if self.log.len() > self.compact_limit {
            self.compact();
        }
        Some(undo::Change { start: e.start, old, new: text.to_string() })
    }

    // -----------------------------------------------------------------------
    // 基準の内容
    // -----------------------------------------------------------------------

    /// いまの内容を基準の内容にする（読み込んだとき、保存したとき）。
    pub fn set_base(&mut self) {
        self.base = self.rope.clone();
        self.history.mark_saved();
        self.modified_at.set(Some((self.version(), false)));
    }

    /// 基準の内容を `text` にする（外部の変更をマージしたとき。基準の内容はディスクの内容になる）。
    pub fn set_base_text(&mut self, text: &str) {
        self.base = Rope::from(text);
        self.history.forget_saved();
        self.modified_at.set(None);
    }

    /// 基準の内容から変わっているか（未保存の変更があるか）。undo で基準の内容に戻れば `false`。
    pub fn is_modified(&self) -> bool {
        let v = self.version();
        if let Some((at, m)) = self.modified_at.get()
            && at == v
        {
            return m;
        }
        // 長さが違えば比べるまでもない。同じなら中身を比べる（版ごとに 1 回だけ）
        let m = self.rope.byte_len() != self.base.byte_len() || self.rope != self.base;
        self.modified_at.set(Some((v, m)));
        m
    }

    /// 基準の内容。
    pub fn base_text(&self) -> String {
        self.base.to_string()
    }

    // -----------------------------------------------------------------------
    // 確認済みの内容（§5-3 の 2）
    // -----------------------------------------------------------------------

    /// いまの内容を確認済みの内容にする。
    pub fn set_reviewed(&mut self) {
        self.reviewed = self.rope.clone();
    }

    /// 確認済みの内容。
    pub fn reviewed_text(&self) -> String {
        self.reviewed.to_string()
    }

    /// 確認済みの内容から変わっているか。
    pub fn differs_from_reviewed(&self) -> bool {
        self.rope.byte_len() != self.reviewed.byte_len() || self.rope != self.reviewed
    }

    // -----------------------------------------------------------------------
    // undo
    // -----------------------------------------------------------------------

    /// undo のまとまりを区切る。コマンドの前に呼ぶ（続けて入力した文字をまとめるときは呼ばない）。
    pub fn undo_boundary(&mut self) {
        self.history.boundary();
    }

    /// 次のまとまりの「編集の前のポイント」を覚える。undo したら、ポイントをここに戻す。
    /// コマンドの前に呼ぶ（そのコマンドが編集しなければ使われない）。
    pub fn set_undo_point(&mut self, point: usize) {
        self.history.set_point(point);
    }

    /// 1 まとまり戻す。戻したら、ポイントを置く位置を返す。戻すものが無ければ `None`。
    pub fn undo(&mut self) -> Option<usize> {
        let g = self.history.back()?;
        Some(self.apply_group(&g, true))
    }

    /// undo したまとまりをやり直す（枝分かれしていれば、最後に通った枝へ）。やり直したら、ポイントを置く位置を返す。
    /// やり直すものが無ければ `None`。
    pub fn redo(&mut self) -> Option<usize> {
        let g = self.history.forward()?;
        Some(self.apply_group(&g, false))
    }

    /// まとまりを取り消すか（`back`）、やり直す。ポイントを置く位置を返す
    fn apply_group(&mut self, g: &undo::Group, back: bool) -> usize {
        let mut step = |start: usize, old: &str, new: &str| {
            let r = start..start + old.len();
            self.note_guard(&r, new);
            if let Some(x) = self.apply(r, new) {
                self.journal(&x);
            }
        };
        if back {
            g.changes.iter().rev().for_each(|c| step(c.start, &c.new, &c.old));
        } else {
            g.changes.iter().for_each(|c| step(c.start, &c.old, &c.new));
        }
        let point = if back { g.undo_point() } else { g.redo_point() };
        point.min(self.len_bytes())
    }

    /// 時点の一覧（古い順。区切っていない編集は、区切って含める）。
    pub fn undo_states(&mut self) -> Vec<UndoState> {
        self.history.boundary();
        self.history.states()
    }

    /// 時点 `id` から redo で移る時点（最後に通った枝）。
    pub fn undo_next(&self, id: u64) -> Option<u64> {
        self.history.next(id)
    }

    /// 時点 `id` の時刻（[`UndoState::time`]）。
    pub fn undo_time(&self, id: u64) -> Option<u64> {
        self.history.time(id)
    }

    /// いまの時点の番号。
    pub fn undo_current(&mut self) -> u64 {
        self.history.boundary();
        self.history.current()
    }

    /// 時点 `id` の内容にする。変えたら、ポイントを置く位置を返す。いまの時点か、記録に無い時点なら `None`。
    pub fn undo_goto(&mut self, id: u64) -> Option<usize> {
        let r = self.history.go(id)?;
        let mut point = None;
        for g in &r.back {
            point = Some(self.apply_group(g, true));
        }
        for g in &r.forward {
            point = Some(self.apply_group(g, false));
        }
        point
    }

    /// 時点 `id` の内容（バッファは変えない）。記録に無ければ `None`。
    pub fn undo_text(&self, id: u64) -> Option<String> {
        let r = self.history.route(id)?;
        let mut rope = self.rope.clone();
        // まだ区切っていない編集を戻してから、道のりをたどる
        let open = self.history.open().iter().rev();
        for c in open.chain(r.back.iter().flat_map(|g| g.changes.iter().rev())) {
            rope.replace(c.start..c.start + c.new.len(), &c.old);
        }
        for c in r.forward.iter().flat_map(|g| &g.changes) {
            rope.replace(c.start..c.start + c.old.len(), &c.new);
        }
        Some(rope.to_string())
    }

    pub fn can_undo(&self) -> bool {
        self.history.can_undo()
    }

    pub fn can_redo(&self) -> bool {
        self.history.can_redo()
    }

    /// undo の記録を捨てる（ファイルを開き直したときなど）。
    pub fn clear_undo(&mut self) {
        self.history.clear();
    }

    /// undo の記録を、ファイルに残せるバイト列にする（`limit` バイトほどに収まるように、古いものを捨てる）。いまの
    /// 内容の時点が「いまの時点」になる。戻せるものが何も無ければ `None`。
    pub fn undo_dump(&mut self, limit: usize) -> Option<Vec<u8>> {
        self.history.boundary();
        (self.history.states_len() > 1).then(|| self.history.dump(limit))
    }

    /// [`Buffer::undo_dump`] の記録に取り替える。いまの内容が、書き出したときの内容と同じでなければならない（違うと、
    /// undo が壊れる）。形が違えば、何もせずに `false`。
    pub fn undo_restore(&mut self, data: &[u8]) -> bool {
        match undo::History::parse(data, self.history.limit) {
            Some(h) => {
                self.history = h;
                true
            }
            None => false,
        }
    }

    /// undo の記録の上限（バイト数）を変える。
    pub fn set_undo_limit(&mut self, bytes: usize) {
        self.history.limit = bytes;
    }

    /// undo の記録のバイト数（すべての枝を含む）。
    pub fn undo_bytes(&self) -> usize {
        self.history.bytes()
    }

    // -----------------------------------------------------------------------
    // Anchor
    // -----------------------------------------------------------------------

    /// 新しい Anchor の集まりを作る（診断、git の差分マーカーなど、用途ごとに分ける）。
    pub fn add_anchor_set(&mut self) -> AnchorSetId {
        if let Some(i) = self.sets.iter().position(Option::is_none) {
            self.sets[i] = Some(AnchorSet::new());
            AnchorSetId(i as u32)
        } else {
            self.sets.push(Some(AnchorSet::new()));
            AnchorSetId(self.sets.len() as u32 - 1)
        }
    }

    pub fn remove_anchor_set(&mut self, set: AnchorSetId) {
        assert_ne!(set, Self::MARKS, "ポイントとマークの集まりは消せない");
        self.sets[set.0 as usize] = None;
    }

    /// Anchor の集まり（位置の取得と範囲の検索）。
    pub fn anchors(&self, set: AnchorSetId) -> &AnchorSet {
        self.sets.get(set.0 as usize).and_then(Option::as_ref).expect("消した Anchor の集まり")
    }

    fn anchors_mut(&mut self, set: AnchorSetId) -> &mut AnchorSet {
        self.sets.get_mut(set.0 as usize).and_then(Option::as_mut).expect("消した Anchor の集まり")
    }

    fn check_offset(&self, offset: usize) {
        assert!(self.is_char_boundary(offset), "Anchor の位置 {offset} が不正（長さ {}）", self.len_bytes());
    }

    pub fn create_anchor(&mut self, set: AnchorSetId, offset: usize, bias: Bias) -> AnchorId {
        self.check_offset(offset);
        self.anchors_mut(set).create(offset, bias)
    }

    /// まとめて作る（LSP の診断を一括で受け取る場合など）。
    pub fn create_anchors(&mut self, set: AnchorSetId, items: &[(usize, Bias)]) -> Vec<AnchorId> {
        for &(o, _) in items {
            self.check_offset(o);
        }
        self.anchors_mut(set).create_batch(items)
    }

    pub fn remove_anchor(&mut self, set: AnchorSetId, id: AnchorId) {
        self.anchors_mut(set).remove(id);
    }

    pub fn anchor(&self, set: AnchorSetId, id: AnchorId) -> usize {
        self.anchors(set).offset(id)
    }

    /// Anchor を動かす（ポイントの移動など）。
    pub fn move_anchor(&mut self, set: AnchorSetId, id: AnchorId, offset: usize) {
        self.check_offset(offset);
        self.anchors_mut(set).set_offset(id, offset);
    }

    // -----------------------------------------------------------------------
    // 版とスナップショット
    // -----------------------------------------------------------------------

    /// 現在の版（これまでの編集の回数）。
    pub fn version(&self) -> Version {
        self.log.version()
    }

    /// 編集ログ。スナップショットに対して出した結果の位置を、現在の版に変換するのに使う。
    pub fn log(&self) -> &EditLog {
        &self.log
    }

    /// スナップショットを取る。スナップショット（とその複製）がすべて捨てられるまで、
    /// その版からの変換に必要な編集ログは捨てない。
    pub fn snapshot(&mut self) -> Snapshot {
        let pin = Arc::new(());
        let version = self.log.version();
        self.pins.push((version, Arc::downgrade(&pin)));
        Snapshot { rope: self.rope.clone(), version, _pin: pin }
    }

    /// 使用中のスナップショットが必要としない編集ログを捨てる。
    pub fn compact(&mut self) {
        self.pins.retain(|(_, w)| w.strong_count() > 0);
        let keep_from = self.pins.iter().map(|(v, _)| *v).min().unwrap_or(self.log.version());
        self.log.compact(keep_from);
    }

    // -----------------------------------------------------------------------
    // 行と桁つきの編集
    // -----------------------------------------------------------------------

    /// 行と桁つきの編集を、これから溜める（`true`。それまで溜めたものは捨てる）か、溜めるのをやめる（`false`）。
    /// 構文木を持っている間だけ溜める
    pub fn track_points(&mut self, on: bool) {
        self.point_edits = on.then(Vec::new);
    }

    /// 溜めた行と桁つきの編集を取り出す（溜めるのは続ける）。
    pub fn take_point_edits(&mut self) -> Vec<PointEdit> {
        self.point_edits.as_mut().map(std::mem::take).unwrap_or_default()
    }

    /// 溜めている行と桁つきの編集の数。
    pub fn pending_point_edits(&self) -> usize {
        self.point_edits.as_ref().map_or(0, Vec::len)
    }

    /// テスト用: 編集ログを切り詰める件数を変える。
    #[doc(hidden)]
    pub fn set_compact_limit(&mut self, n: usize) {
        self.compact_limit = n;
    }
}

/// `offset` から、その位置を含む断片の終わりまでのバイト。`offset` が文字の途中でもよい
/// （crop の切り出しは文字の境界でしかできないので、手前の境界から切り出して、余分を除く）
fn chunk_at(rope: &Rope, offset: usize) -> &[u8] {
    let offset = offset.min(rope.byte_len());
    let mut b = offset;
    while !rope.is_char_boundary(b) {
        b -= 1;
    }
    let chunk = rope.byte_slice(b..).chunks().next().unwrap_or("");
    &chunk.as_bytes()[(offset - b).min(chunk.len())..]
}

fn line_count(rope: &Rope) -> usize {
    let n = rope.line_len();
    let len = rope.byte_len();
    let ends_nl = len > 0 && rope.byte(len - 1) == b'\n';
    if n == 0 || ends_nl { n + 1 } else { n }
}

/// ある版のテキスト。バックグラウンドの処理（tree-sitter、LSP、検索）に渡す。別のスレッドに送れる。
#[derive(Clone)]
pub struct Snapshot {
    rope: Rope,
    version: Version,
    _pin: Arc<()>,
}

impl Snapshot {
    pub fn version(&self) -> Version {
        self.version
    }

    pub fn len_bytes(&self) -> usize {
        self.rope.byte_len()
    }

    pub fn line_count(&self) -> usize {
        line_count(&self.rope)
    }

    pub fn slice(&self, range: Range<usize>) -> String {
        self.rope.byte_slice(range).to_string()
    }

    pub fn text(&self) -> String {
        self.rope.to_string()
    }

    /// テキストの断片を順に（tree-sitter や検索に渡すため）。
    pub fn chunks(&self) -> impl Iterator<Item = &str> {
        self.rope.chunks()
    }

    /// `offset` から、その位置を含む断片の終わりまでのバイト（tree-sitter に少しずつ渡す）。末尾なら空。
    pub fn chunk_at(&self, offset: usize) -> &[u8] {
        chunk_at(&self.rope, offset)
    }

    /// オフセットのある行（[`Buffer::line_of`] と同じ）。
    pub fn line_of(&self, offset: usize) -> usize {
        self.rope.line_of_byte(offset.min(self.len_bytes()))
    }

    /// 行の先頭のバイトのオフセット。範囲外は末尾（[`Buffer::line_start`] と同じ）。
    pub fn line_start(&self, i: usize) -> usize {
        if i < self.rope.line_len() { self.rope.byte_of_line(i) } else { self.len_bytes() }
    }

    /// 行の末尾（行区切りの前）のバイトのオフセット。範囲外は末尾。
    pub fn line_end(&self, i: usize) -> usize {
        if i + 1 < self.line_count() { self.line_start(i + 1) - 1 } else { self.len_bytes() }
    }

    /// UTF-16 のオフセットへ（LSP とのやりとり用）。
    pub fn to_utf16(&self, offset: usize) -> usize {
        self.rope.utf16_code_unit_of_byte(offset)
    }

    /// UTF-16 のオフセットから（LSP とのやりとり用）。
    pub fn from_utf16(&self, utf16: usize) -> usize {
        self.rope.byte_of_utf16_code_unit(utf16)
    }

    /// `offset` が文字の境界か（末尾も境界）。
    pub fn is_char_boundary(&self, offset: usize) -> bool {
        offset <= self.len_bytes() && self.rope.is_char_boundary(offset)
    }

    /// `old` から `self` への変更を、1 つの置き換えにまとめる。同じ先頭のバイト数と、同じ末尾のバイト数
    /// （重ならない。どちらも文字の境界にそろえる）を返す。LSP に変わった所だけを送るのに使う
    pub fn common_affixes(&self, old: &Snapshot) -> (usize, usize) {
        let (a, b) = (&old.rope, &self.rope);
        let max = a.byte_len().min(b.byte_len());
        let mut pre = common_len(a.chunks().map(str::as_bytes), b.chunks().map(str::as_bytes), max, false);
        while pre > 0 && !(a.is_char_boundary(pre) && b.is_char_boundary(pre)) {
            pre -= 1;
        }
        // 末尾から（先頭の分とは重ねない）
        let limit = max - pre;
        let mut suf = common_len(a.chunks().rev().map(str::as_bytes), b.chunks().rev().map(str::as_bytes), limit, true);
        while suf > 0 && !(a.is_char_boundary(a.byte_len() - suf) && b.is_char_boundary(b.byte_len() - suf)) {
            suf -= 1;
        }
        (pre, suf)
    }
}

/// 2 つのバイトの並び（断片に分かれている）の、同じ部分の長さ（`limit` まで）。`rev` なら断片も後ろから比べる
fn common_len<'a>(
    mut a: impl Iterator<Item = &'a [u8]>,
    mut b: impl Iterator<Item = &'a [u8]>,
    limit: usize,
    rev: bool,
) -> usize {
    let (mut x, mut y): (&[u8], &[u8]) = (&[], &[]);
    let mut n = 0;
    while n < limit {
        if x.is_empty() {
            match a.next() {
                Some(c) => x = c,
                None => break,
            }
            continue;
        }
        if y.is_empty() {
            match b.next() {
                Some(c) => y = c,
                None => break,
            }
            continue;
        }
        let k = x.len().min(y.len()).min(limit - n);
        // まとめて比べ（memcmp）、違うときだけ 1 バイトずつ数える
        let (xs, ys) = if rev { (&x[x.len() - k..], &y[y.len() - k..]) } else { (&x[..k], &y[..k]) };
        let same = if xs == ys {
            k
        } else if rev {
            xs.iter().rev().zip(ys.iter().rev()).take_while(|(p, q)| p == q).count()
        } else {
            xs.iter().zip(ys).take_while(|(p, q)| p == q).count()
        };
        n += same;
        if same < k {
            break;
        }
        if rev {
            (x, y) = (&x[..x.len() - k], &y[..y.len() - k]);
        } else {
            (x, y) = (&x[k..], &y[k..]);
        }
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 変わった所を_1_つの置き換えにまとめる() {
        let mut b = Buffer::from_text("abc\nあいう\nxyz\n");
        let old = b.snapshot();
        b.edit(7..10, "か"); // い → か（同じ長さのマルチバイト文字。境界にそろえる）
        let new = b.snapshot();
        assert_eq!(new.common_affixes(&old), (7, 8));
        // 同じなら、全体が先頭（末尾は 0）
        assert_eq!(new.common_affixes(&new.clone()), (new.len_bytes(), 0));
        // 挿入だけ、削除だけ、空から
        let mut b = Buffer::from_text("aaaa");
        let old = b.snapshot();
        b.edit(2..2, "XX");
        assert_eq!(b.snapshot().common_affixes(&old), (2, 2));
        let old = b.snapshot();
        b.edit(0..6, "");
        assert_eq!(b.snapshot().common_affixes(&old), (0, 0));
        // 断片をまたぐ大きいテキスト
        let big: String = (0..20_000).map(|i| format!("line {i}\n")).collect();
        let mut b = Buffer::from_text(&big);
        let old = b.snapshot();
        let at = big.find("line 10000").unwrap();
        b.edit(at..at + 4, "LINE");
        let (p, s) = b.snapshot().common_affixes(&old);
        assert_eq!((p, s), (at, big.len() - at - 4));
        let snap = b.snapshot();
        assert_eq!((snap.line_of(at), snap.line_start(10000), snap.to_utf16(at)), (10000, at, at));
    }

    #[test]
    fn 行の数は改行の数に1を足す() {
        assert_eq!(Buffer::new().line_count(), 1);
        assert_eq!(Buffer::from_text("a").line_count(), 1);
        assert_eq!(Buffer::from_text("a\n").line_count(), 2);
        assert_eq!(Buffer::from_text("a\nb").line_count(), 2);
    }

    #[test]
    fn 行と位置() {
        let b = Buffer::from_text("ab\n日本\n");
        assert_eq!((b.line(0), b.line(1), b.line(2)), ("ab".into(), "日本".into(), String::new()));
        assert_eq!((b.line_start(1), b.line_start(2), b.line_start(9)), (3, 10, 10));
        assert_eq!((b.line_end(0), b.line_end(1), b.line_end(2)), (2, 9, 10));
        assert_eq!((b.line_of(0), b.line_of(2), b.line_of(3), b.line_of(10)), (0, 0, 1, 2));
        assert_eq!((b.next_char(3), b.prev_char(6), b.prev_char(0), b.next_char(10)), (6, 3, 0, 10));
        // 「日」は UTF-16 で 1 単位
        assert_eq!((b.to_utf16(6), b.from_utf16(4)), (4, 6));
    }

    #[test]
    fn 文字を前後にたどる() {
        let b = Buffer::from_text("aあb");
        assert_eq!(b.chars_from(1).collect::<Vec<_>>(), vec![(1, 'あ'), (4, 'b')]);
        assert_eq!(b.chars_before(4).collect::<Vec<_>>(), vec![(1, 'あ'), (0, 'a')]);
    }

    #[test]
    #[should_panic(expected = "不正")]
    fn 文字の途中は編集できない() {
        Buffer::from_text("日本").edit(1..1, "x");
    }

    #[test]
    fn 編集でポイントとマークが動く() {
        let mut b = Buffer::from_text("hello world");
        let left = b.create_anchor(Buffer::MARKS, 6, Bias::Left);
        let right = b.create_anchor(Buffer::MARKS, 6, Bias::Right);
        b.edit(6..6, "big ");
        assert_eq!((b.anchor(Buffer::MARKS, left), b.anchor(Buffer::MARKS, right)), (6, 10));
        b.edit(0..5, "やあ");
        assert_eq!(b.text(), "やあ big world");
        assert_eq!((b.anchor(Buffer::MARKS, left), b.anchor(Buffer::MARKS, right)), (7, 11));
        b.move_anchor(Buffer::MARKS, left, 0);
        assert_eq!(b.anchor(Buffer::MARKS, left), 0);
    }

    #[test]
    fn 集まりを分けても全部が動く() {
        let mut b = Buffer::from_text("0123456789");
        let diag = b.add_anchor_set();
        let ids = b.create_anchors(diag, &[(8, Bias::Left), (2, Bias::Left), (5, Bias::Right)]);
        let m = b.create_anchor(Buffer::MARKS, 9, Bias::Left);
        b.edit(0..0, "xx");
        let got: Vec<_> = b.anchors(diag).in_range(0..100).map(|(_, o)| o).collect();
        assert_eq!(got, vec![4, 7, 10]);
        assert_eq!(b.anchor(diag, ids[0]), 10);
        assert_eq!(b.anchor(Buffer::MARKS, m), 11);
        b.remove_anchor_set(diag);
        assert_eq!(b.add_anchor_set(), diag, "消した番号は使い回す");
        assert!(b.anchors(diag).is_empty());
    }

    #[test]
    fn 基準の内容と比べて未保存かを判断する() {
        let mut b = Buffer::from_text("abc");
        assert!(!b.is_modified(), "読み込んだ直後");
        b.edit(0..1, "x");
        assert!(b.is_modified());
        b.edit(0..1, "a");
        assert!(!b.is_modified(), "手で元に戻した");
        b.edit(3..3, "d");
        b.undo();
        assert!(!b.is_modified(), "undo で元に戻した");
        b.redo();
        b.set_base();
        assert!(!b.is_modified(), "保存した");
        assert_eq!(b.base_text(), "abcd");
        b.undo();
        assert!(b.is_modified(), "保存の後の undo は変更");
    }

    #[test]
    fn 確認済みの内容は保存とは別に持つ() {
        let mut b = Buffer::from_text("abc");
        assert!(!b.differs_from_reviewed(), "読み込んだ時点が最初の確認済みの内容");
        b.edit(3..3, "d");
        b.set_base();
        assert!(b.differs_from_reviewed(), "保存しても確認済みにはならない");
        assert_eq!(b.reviewed_text(), "abc");
        b.set_reviewed();
        assert!(!b.differs_from_reviewed());
        b.undo();
        assert!(b.differs_from_reviewed());
        assert_eq!(b.reviewed_text(), "abcd");
    }

    #[test]
    fn 混ざった改行の_cr_は行に含める() {
        let b = Buffer::from_text("a\r\nb\nc");
        assert_eq!((b.line(0), b.line(1), b.line(2)), ("a\r".into(), "b".into(), "c".into()));
        assert_eq!(b.line_count(), 3);
    }

    #[test]
    fn undo_と_redo() {
        let mut b = Buffer::from_text("abc");
        b.set_undo_point(3);
        b.edit(3..3, "d");
        b.edit(4..4, "e");
        b.undo_boundary();
        b.set_undo_point(1);
        b.edit(1..2, "XY");
        assert_eq!(b.text(), "aXYcde");
        assert_eq!(b.undo(), Some(1), "ポイントは編集の前の位置へ");
        assert_eq!(b.text(), "abcde");
        assert_eq!(b.undo(), Some(3));
        assert_eq!(b.text(), "abc");
        assert_eq!(b.undo(), None);
        assert!(b.can_redo());
        assert_eq!(b.redo(), Some(5), "ポイントは最後の編集の後ろへ");
        assert_eq!(b.text(), "abcde");
        // 新しく編集すると、枝分かれする（redo の先は無い）
        b.edit(0..0, "z");
        assert!(!b.can_redo());
        assert_eq!(b.redo(), None);
        assert_eq!(b.undo(), Some(0));
        assert_eq!(b.text(), "abcde");
    }

    #[test]
    fn 枝分かれしたほかの時点へ移る() {
        let mut b = Buffer::from_text("a");
        let put = |b: &mut Buffer, s: &str| {
            b.undo_boundary();
            b.edit(b.len_bytes()..b.len_bytes(), s);
            b.undo_current()
        };
        let root = b.undo_current();
        let x = put(&mut b, "x");
        let y = put(&mut b, "y");
        b.undo();
        let z = put(&mut b, "z");
        b.set_base();
        assert_eq!(b.text(), "axz");
        assert_eq!(b.undo_text(y).unwrap(), "axy");
        assert_eq!(b.undo_text(root).unwrap(), "a");
        assert_eq!((b.text().as_str(), b.undo_goto(z)), ("axz", None), "いまの時点へは動かない");
        b.edit(0..0, "?");
        assert_eq!(b.undo_text(y).unwrap(), "axy", "区切っていない編集があっても");
        b.undo();
        assert_eq!((b.undo_next(x), b.undo_next(y)), (Some(z), None));
        assert_eq!(b.undo_goto(y), Some(3));
        assert_eq!(b.text(), "axy");
        assert!(b.is_modified());
        assert_eq!(b.undo_goto(root), Some(1));
        assert_eq!((b.redo(), b.redo(), b.redo()), (Some(2), Some(3), None));
        assert_eq!(b.text(), "axy", "redo は最後に通った枝へ");
        b.undo_goto(z);
        assert!(!b.is_modified(), "保存した時点");
        let s = b.undo_states();
        assert_eq!(
            s.iter().map(|s| (s.id, s.parent)).collect::<Vec<_>>(),
            [(root, None), (x, Some(root)), (y, Some(x)), (z, Some(x)), (z + 1, Some(z))]
        );
        assert!(s[3].saved && s[3].current && !s[2].saved);
        assert!(b.undo_goto(99).is_none() && b.undo_text(99).is_none());
        b.set_base_text("other");
        assert!(b.undo_states().iter().all(|s| !s.saved));
    }

    #[test]
    fn undo_しても_anchor_は元に戻さない() {
        // emacs と同じく、undo の逆操作はふつうの編集として Anchor を動かす（§4-4-1）
        let mut b = Buffer::from_text("abcdef");
        let m = b.create_anchor(Buffer::MARKS, 4, Bias::Left);
        b.edit(2..5, "");
        assert_eq!(b.anchor(Buffer::MARKS, m), 2);
        b.undo();
        assert_eq!(b.text(), "abcdef");
        assert_eq!(b.anchor(Buffer::MARKS, m), 2, "削除の中にあった Anchor は戻らない");
        assert_eq!(b.version(), 2, "undo も編集ログに載る");
    }

    #[test]
    fn 行と桁つきの編集を溜める() {
        let mut b = Buffer::from_text("ab\n日本\n");
        b.edit(0..0, "x");
        assert!(b.take_point_edits().is_empty(), "溜めると決めるまでは溜めない");
        b.track_points(true);
        // 「本」（4 行目の 3 バイト目から）を 2 行に置き換える
        b.edit(7..10, "c\nde");
        b.undo();
        let es = b.take_point_edits();
        assert_eq!(
            es[0],
            PointEdit {
                start: 7,
                old_end: 10,
                new_end: 11,
                start_point: (1, 3),
                old_end_point: (1, 6),
                new_end_point: (2, 2),
            }
        );
        assert_eq!((es[1].start, es[1].old_end, es[1].new_end), (7, 11, 10), "undo も載る");
        assert_eq!((es[1].old_end_point, es[1].new_end_point), ((2, 2), (1, 6)));
        assert!(b.take_point_edits().is_empty());
        b.track_points(false);
        b.edit(0..0, "y");
        assert_eq!(b.pending_point_edits(), 0);
    }

    #[test]
    fn 位置からの断片() {
        let mut b = Buffer::from_text(&"あいう".repeat(2000));
        b.edit(3..3, "x");
        let text = b.text();
        // どの位置からでも、断片をつなげば残りの全部になる（文字の途中からでもよい）
        for start in [0, 1, 3, 4, 5, 3000, text.len() - 1, text.len()] {
            let mut got = Vec::new();
            let mut at = start;
            loop {
                let c = b.chunk_at(at);
                if c.is_empty() {
                    break;
                }
                got.extend_from_slice(c);
                at += c.len();
            }
            assert_eq!(got, text.as_bytes()[start..], "{start} から");
        }
        assert_eq!(b.snapshot().chunk_at(4), b.chunk_at(4));
    }

    #[test]
    fn スナップショットを手放すまで編集ログを残す() {
        let mut b = Buffer::from_text("one two three");
        b.set_compact_limit(4);
        let snap = b.snapshot();
        let found = 4..7; // スナップショットで見つけた "two"
        for _ in 0..10 {
            b.edit(0..0, "x");
        }
        assert_eq!(b.log().len(), 10, "使用中のスナップショットより後ろは捨てない");
        let now = b.log().transform_range(found, snap.version()).unwrap();
        assert_eq!(b.slice(now), "two");
        // 別のスレッドに送って捨てる
        std::thread::spawn(move || drop(snap)).join().unwrap();
        b.edit(0..0, "x");
        assert!(b.log().len() <= 4);
    }
}
