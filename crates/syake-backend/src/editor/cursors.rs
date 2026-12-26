//! マルチカーソル（docs/concept-r4.md §5-1）。
//!
//! - ふだんのポイント（主のカーソル）のほかに、ウィンドウごとではなく、いま選んでいるウィンドウのために、ほかの
//!   カーソルを持つ。ほかのバッファかウィンドウへ移ったら、1 つに戻す
//! - コマンドをカーソルごとに動かすときは、ポイント、マーク、kill ring を、そのカーソルのものに入れ替えて、ふつうに
//!   実行する（[`Editor::exec_all`]）。だから、コマンドの側はカーソルの数を知らなくてよい
//! - どのコマンドをカーソルごとに動かすかは [`each_cursor`]。拡張のコマンドは、`each-cursor-command!` で決めたものだけ
//! - どこにカーソルを足すかとキーは、同梱の拡張 `scheme/syake/multiple-cursors.scm`

use std::collections::{HashSet, VecDeque};
use std::ops::Range;
use syake_i18n::tr;

use syake_buffer::{AnchorId, Bias, Buffer};

use super::capf::is_word;
use super::keymap::Cmd;
use super::{Arg, Editor};

/// カーソルの数の上限（主のカーソルを含む）
pub(super) const MAX_CURSORS: usize = 1000;
/// undo の時点ごとの位置を、いくつ覚えるか
const MAX_PLACES: usize = 100;

struct Cursor {
    point: AnchorId,
    mark: AnchorId,
    mark_set: bool,
    /// リージョンを選んでいる
    active: bool,
    /// C-n / C-p で保つ列
    goal: Option<usize>,
    /// このカーソルで最後に kill したもの
    kill: Option<String>,
}

/// ビューの、ほかのカーソル
#[derive(Default)]
pub(super) struct Cursors {
    /// どのバッファの、どのウィンドウのものか
    buf: u32,
    win: usize,
    /// 主のカーソルのほか（足した順）
    others: Vec<Cursor>,
    /// 主のカーソルで最後に kill したもの
    kill: Option<String>,
    /// カーソルごとに kill したものをつないで、kill ring に入れたもの
    joined: Option<String>,
    /// undo の時点ごとの、ほかのカーソルの位置（undo したときに戻す）
    places: VecDeque<(u64, Vec<usize>)>,
}

/// カーソルごとに動かすコマンドか（ほかは、主のカーソルで 1 回だけ動かす）
fn each_cursor(c: Cmd) -> bool {
    use Cmd::*;
    matches!(
        c,
        ForwardChar
            | BackwardChar
            | NextLine
            | PreviousLine
            | BeginningOfLine
            | EndOfLine
            | BackToIndentation
            | ForwardWord
            | BackwardWord
            | ForwardParagraph
            | BackwardParagraph
            | BeginningOfBuffer
            | EndOfBuffer
            | ForwardSexp
            | BackwardSexp
            | ForwardList
            | BackwardList
            | DownList
            | BackwardUpList
            | GotoMatchingParen
            | SetMark
            | ExchangePointAndMark
            | MarkSexp
            | SelfInsert
            | Newline
            | OpenLine
            | InsertTab
            | DeleteChar
            | DeleteBackwardChar
            | DeleteHorizontalSpace
            | JustOneSpace
            | DeleteIndentation
            | TransposeChars
            | KillSexp
            | TransposeSexps
            | UpcaseWord
            | DowncaseWord
            | CapitalizeWord
            | KillLine
            | KillWord
            | BackwardKillWord
            | KillRegion
            | KillRingSave
            | Yank
            | YankPop
            | FillParagraph
    )
}

/// 同梱の拡張のコマンドのうち、カーソルごとに動かすもの（`each-cursor-command!` で変えられる）
const EACH_CURSOR_EXT: &[&str] = &[
    "sp-forward-slurp-sexp",
    "sp-forward-barf-sexp",
    "sp-backward-slurp-sexp",
    "sp-backward-barf-sexp",
    "sp-unwrap-sexp",
    "sp-rewrap-sexp",
    "sp-rewrap-sexp-with",
    "sp-wrap-sexp",
    "sp-wrap-sexp-with",
    "sp-raise-sexp",
];

/// カーソルごとに kill したものをつなぐ（行の終わりまで kill したものには、改行を足さない）
fn join(kills: &[String]) -> String {
    let mut out = String::new();
    for (i, k) in kills.iter().enumerate() {
        out.push_str(k);
        if i + 1 < kills.len() && !k.ends_with('\n') {
            out.push('\n');
        }
    }
    out
}

/// `text` の中の `pat`（重ならないもの。前から）。`word` なら、語の途中のものを除く
pub(super) fn matches(text: &str, pat: &str, word: bool) -> Vec<Range<usize>> {
    if pat.is_empty() {
        return Vec::new();
    }
    let joins = |a: Option<char>, b: Option<char>| a.is_some_and(is_word) && b.is_some_and(is_word);
    text.match_indices(pat)
        .map(|(i, _)| i..i + pat.len())
        .filter(|r| {
            !word
                || !(joins(text[..r.start].chars().next_back(), pat.chars().next())
                    || joins(pat.chars().next_back(), text[r.end..].chars().next()))
        })
        .collect()
}

impl Editor {
    /// 拡張のコマンド `name` を、カーソルごとに動かすか
    fn ext_each_cursor(&self, name: &str) -> bool {
        self.ext.each_cursor.get(name).copied().unwrap_or_else(|| EACH_CURSOR_EXT.contains(&name))
    }

    /// ほかのカーソルが、いまのウィンドウにあるか
    pub(super) fn has_cursors(&self, id: u32) -> bool {
        let v = &self.views[&id];
        !v.cursors.others.is_empty() && v.cursors.buf == v.buf && v.cursors.win == v.wins.sel
    }

    /// カーソルの数（主のカーソルを含む）
    pub(super) fn cursor_count(&self, id: u32) -> usize {
        if self.has_cursors(id) { self.views[&id].cursors.others.len() + 1 } else { 1 }
    }

    /// ほかのカーソルの (ポイント, 選んでいればマーク)（足した順）
    pub(super) fn other_cursors(&self, id: u32) -> Vec<(usize, Option<usize>)> {
        if !self.has_cursors(id) {
            return Vec::new();
        }
        let v = &self.views[&id];
        let b = &self.bufs[&v.buf].buf;
        let at = |a| b.anchor(Buffer::MARKS, a);
        v.cursors.others.iter().map(|c| (at(c.point), c.active.then(|| at(c.mark)))).collect()
    }

    /// カーソルを 1 つに戻す
    pub(super) fn clear_cursors(&mut self, id: u32) {
        let Some(v) = self.views.get_mut(&id) else { return };
        let old = std::mem::take(&mut v.cursors);
        if let Some(e) = self.bufs.get_mut(&old.buf) {
            for c in old.others {
                e.buf.remove_anchor(Buffer::MARKS, c.point);
                e.buf.remove_anchor(Buffer::MARKS, c.mark);
            }
        }
    }

    /// ほかのバッファかウィンドウへ移っていたら、カーソルを 1 つに戻す
    pub(super) fn check_cursors(&mut self, id: u32) {
        if self.views.get(&id).is_some_and(|v| !v.cursors.others.is_empty()) && !self.has_cursors(id) {
            self.clear_cursors(id);
        }
    }

    /// カーソルを足す（`mark` があれば、そこからポイントまでを選んだ状態で）
    pub(super) fn add_cursor(&mut self, id: u32, point: usize, mark: Option<usize>) -> Result<(), String> {
        self.check_cursors(id);
        if self.cursor_count(id) >= MAX_CURSORS {
            return Err(tr!("Too many cursors (up to {max})", max = MAX_CURSORS));
        }
        // 小窓とスニペットは、主のカーソルだけのもの
        self.capf_close(id);
        self.snippet_end(id);
        let e = self.cur_mut(id);
        let new = Cursor {
            point: e.buf.create_anchor(Buffer::MARKS, point, Bias::Left),
            mark: e.buf.create_anchor(Buffer::MARKS, mark.unwrap_or(point), Bias::Left),
            mark_set: mark.is_some(),
            active: mark.is_some(),
            goal: None,
            kill: None,
        };
        let v = self.views.get_mut(&id).expect("ある");
        (v.cursors.buf, v.cursors.win) = (v.buf, v.wins.sel);
        v.cursors.others.push(new);
        v.cursors.places.clear();
        Ok(())
    }

    /// いまのポイントの所に、カーソルを残す（この後で、主のカーソルを次の所へ動かす）
    pub(super) fn push_cursor(&mut self, id: u32) -> Result<(), String> {
        let mark = self.mark(id).filter(|_| self.cur(id).mark_active);
        self.add_cursor(id, self.point(id), mark)
    }

    /// 最後に足したカーソルを外し、主のカーソルをそこへ戻す。無ければ `false`
    pub(super) fn pop_cursor(&mut self, id: u32) -> bool {
        let Some((point, mark)) = self.other_cursors(id).pop() else { return false };
        let v = self.views.get_mut(&id).expect("ある");
        let c = v.cursors.others.pop().expect("上で確かめた");
        v.cursors.places.clear();
        let e = self.cur_mut(id);
        e.buf.remove_anchor(Buffer::MARKS, c.point);
        e.buf.remove_anchor(Buffer::MARKS, c.mark);
        match mark {
            Some(m) => self.set_mark(id, m, true),
            None => self.cur_mut(id).mark_active = false,
        }
        self.set_point(id, point);
        true
    }

    /// C-g: どのカーソルのリージョンも解く。1 つも選んでいなければ、カーソルを 1 つに戻して `true` を返す
    pub(super) fn quit_cursors(&mut self, id: u32) -> bool {
        let mut any = self.cur(id).mark_active;
        let v = self.views.get_mut(&id).expect("ある");
        for c in &mut v.cursors.others {
            any |= std::mem::take(&mut c.active);
        }
        if !any {
            self.clear_cursors(id);
        }
        !any
    }

    /// コマンドを実行する。カーソルがいくつもあれば、動かすコマンドはカーソルごとに
    pub(super) fn exec_all(&mut self, id: u32, cmd: Cmd, arg: Option<Arg>, ch: Option<char>) -> Result<(), String> {
        self.check_cursors(id);
        if !self.has_cursors(id) {
            return self.exec(id, cmd, arg, ch);
        }
        let ext = self.ext.next.clone().filter(|_| cmd == Cmd::ExtCommand);
        if ext.as_ref().map_or(each_cursor(cmd), |n| self.ext_each_cursor(n)) {
            return self.exec_each(id, cmd, ext, arg, ch);
        }
        match cmd {
            // クリックした所の 1 つだけにする
            Cmd::MouseSetPoint
            | Cmd::MouseDragRegion
            | Cmd::MouseSelectWord
            | Cmd::MouseSelectLine
            | Cmd::MouseYank => self.clear_cursors(id),
            // 候補は、すべてのカーソルに入れる（[`Editor::capf_accept`]）
            Cmd::CompletionAccept => self.remember_cursors(id),
            Cmd::Undo | Cmd::UndoRedo => {
                let r = self.exec(id, cmd, arg, ch);
                let state = self.cur_mut(id).buf.undo_current();
                let places = &self.views[&id].cursors.places;
                if let Some((_, at)) = places.iter().find(|(s, _)| *s == state).cloned() {
                    self.move_cursors(id, &at);
                }
                self.merge_cursors(id);
                return r;
            }
            _ => {}
        }
        self.exec(id, cmd, arg, ch)
    }

    /// ほかのカーソルを、覚えておいた位置へ戻す（数が変わっていれば、そのまま）
    pub(super) fn move_cursors(&mut self, id: u32, at: &[usize]) {
        if !self.has_cursors(id) || self.views[&id].cursors.others.len() != at.len() {
            return;
        }
        let b = self.views[&id].buf;
        let anchors: Vec<AnchorId> = self.views[&id].cursors.others.iter().map(|c| c.point).collect();
        let buf = &mut self.bufs.get_mut(&b).expect("生きている").buf;
        for (a, p) in anchors.into_iter().zip(at) {
            buf.move_anchor(Buffer::MARKS, a, *p);
        }
    }

    /// 同じ位置に来たカーソルを 1 つにまとめる
    fn merge_cursors(&mut self, id: u32) {
        if !self.has_cursors(id) {
            return;
        }
        let mut seen = HashSet::from([self.point(id)]);
        let keep: Vec<bool> = self.other_cursors(id).iter().rev().map(|(p, _)| seen.insert(*p)).collect();
        if keep.iter().all(|k| *k) {
            return;
        }
        let v = self.views.get_mut(&id).expect("ある");
        let mut keep = keep.into_iter().rev();
        let (stay, gone): (Vec<_>, Vec<_>) =
            std::mem::take(&mut v.cursors.others).into_iter().partition(|_| keep.next().expect("同じ数"));
        v.cursors.others = stay;
        let e = self.cur_mut(id);
        for c in gone {
            e.buf.remove_anchor(Buffer::MARKS, c.point);
            e.buf.remove_anchor(Buffer::MARKS, c.mark);
        }
    }

    /// undo で戻ったときのために、この時点の位置を覚える（続けて打っている間は、まとまりの始めだけ）
    fn remember_cursors(&mut self, id: u32) {
        if self.typing.is_some_and(|(_, _, n)| n != 1) {
            return;
        }
        let state = self.cur_mut(id).buf.undo_current();
        let at = self.other_cursors(id).into_iter().map(|c| c.0).collect();
        let places = &mut self.views.get_mut(&id).expect("ある").cursors.places;
        places.retain(|(s, _)| *s != state);
        places.push_back((state, at));
        if places.len() > MAX_PLACES {
            places.pop_front();
        }
    }

    /// コマンドを、カーソルごとに実行する（`ext` は拡張のコマンドの名前）。どれか 1 つでもできれば成功とする
    fn exec_each(
        &mut self,
        id: u32,
        cmd: Cmd,
        ext: Option<String>,
        arg: Option<Arg>,
        ch: Option<char>,
    ) -> Result<(), String> {
        let b = self.views[&id].buf;
        self.remember_cursors(id);
        if cmd == Cmd::Yank {
            self.clipboard_in();
        }
        // 主のカーソルも、ほかと同じ形にして混ぜ、位置の順に動かす
        let mark = self.mark(id);
        let (point, active) = (self.point(id), self.cur(id).mark_active);
        let e = self.cur_mut(id);
        let main = Cursor {
            point: e.buf.create_anchor(Buffer::MARKS, point, Bias::Left),
            mark: e.buf.create_anchor(Buffer::MARKS, mark.unwrap_or(point), Bias::Left),
            mark_set: mark.is_some(),
            active,
            goal: None,
            kill: None,
        };
        let v = self.views.get_mut(&id).expect("ある");
        let main = Cursor { goal: v.goal, kill: v.cursors.kill.take(), ..main };
        let mut all = std::mem::take(&mut v.cursors.others);
        let n = all.len();
        all.push(main);
        let buf = &self.bufs[&b].buf;
        let mut order: Vec<usize> = (0..=n).collect();
        order.sort_by_key(|i| buf.anchor(Buffer::MARKS, all[*i].point));

        // kill は、カーソルごとの kill ring（1 つだけ）に
        let again = super::commands::is_kill(self.views[&id].last_cmd);
        let joined = self.views[&id].cursors.joined.clone();
        let own_yank =
            cmd == Cmd::Yank && arg.is_none() && joined.is_some() && self.kill_ring.first() == joined.as_ref();
        let shared = matches!(cmd, Cmd::Yank | Cmd::YankPop) && !own_yank;
        let ring = std::mem::take(&mut self.kill_ring);
        let yank_idx = self.yank_idx;
        let mut killed = vec![None; n + 1];
        let mut results: Vec<Result<(), String>> = Vec::new();
        let mut done = 0;
        self.each_cursor = true;
        for &i in &order {
            let c = &all[i];
            let e = self.bufs.get_mut(&b).expect("下で確かめる");
            let (p, m) = (e.buf.anchor(Buffer::MARKS, c.point), e.buf.anchor(Buffer::MARKS, c.mark));
            e.buf.move_anchor(Buffer::MARKS, e.mark, m);
            (e.mark_set, e.mark_active, e.rect_mark) = (c.mark_set, c.active, false);
            let version = e.buf.version();
            self.set_point(id, p);
            self.views.get_mut(&id).expect("ある").goal = c.goal;
            self.yank_idx = yank_idx;
            self.kill_ring = if shared {
                ring.clone()
            } else if own_yank {
                vec![c.kill.clone().unwrap_or_default()]
            } else {
                c.kill.clone().filter(|_| again).into_iter().collect()
            };
            if ext.is_some() {
                self.ext.next = ext.clone();
            }
            let had = self.kill_ring.first().cloned();
            results.push(self.exec(id, cmd, arg, ch));
            done += 1;
            // 拡張のコマンドが、ほかのバッファへ移ったか、バッファを閉じた
            if self.views.get(&id).is_none_or(|v| v.buf != b) || !self.bufs.contains_key(&b) {
                break;
            }
            if !shared && !own_yank && self.kill_ring.first() != had.as_ref() {
                killed[i] = self.kill_ring.first().cloned();
            }
            let point = self.point(id);
            let goal = self.views[&id].goal.filter(|_| matches!(cmd, Cmd::NextLine | Cmd::PreviousLine));
            let e = self.bufs.get_mut(&b).expect("上で確かめた");
            let c = &mut all[i];
            let m = e.buf.anchor(Buffer::MARKS, e.mark);
            e.buf.move_anchor(Buffer::MARKS, c.point, point);
            e.buf.move_anchor(Buffer::MARKS, c.mark, m);
            c.mark_set = e.mark_set;
            // テキストを変えたらリージョンを解く
            c.active = e.mark_active && e.buf.version() == version;
            c.goal = goal;
        }
        self.each_cursor = false;
        self.kill_ring = ring;
        let mut main = all.pop().expect("足した");

        if killed.iter().any(Option::is_some) {
            // 何も kill しなかったカーソルは、続けて kill しているなら前のもの、そうでなければ空にする
            let main_kill = std::mem::take(&mut main.kill);
            let olds = all.iter_mut().map(|c| c.kill.take()).chain([main_kill]).collect::<Vec<_>>();
            let now: Vec<String> =
                killed.into_iter().zip(olds).map(|(k, old)| k.or(old.filter(|_| again)).unwrap_or_default()).collect();
            let text = join(&order.iter().map(|i| now[*i].clone()).collect::<Vec<_>>());
            for (c, k) in all.iter_mut().chain([&mut main]).zip(now) {
                c.kill = Some(k);
            }
            if again && joined.is_some() && self.kill_ring.first() == joined.as_ref() {
                self.kill_ring[0] = text.clone();
            } else {
                self.kill_ring.insert(0, text.clone());
                self.kill_ring.truncate(self.global.kill_ring_max);
            }
            self.clipboard_out(id, text.clone());
            self.views.get_mut(&id).expect("ある").cursors.joined = Some(text);
        }

        // 主のカーソルに戻す
        if let Some(e) = self.bufs.get_mut(&b) {
            let (p, m) = (e.buf.anchor(Buffer::MARKS, main.point), e.buf.anchor(Buffer::MARKS, main.mark));
            e.buf.remove_anchor(Buffer::MARKS, main.point);
            e.buf.remove_anchor(Buffer::MARKS, main.mark);
            if done == n + 1 && self.views.get(&id).is_some_and(|v| v.buf == b) {
                let e = self.bufs.get_mut(&b).expect("上で確かめた");
                e.buf.move_anchor(Buffer::MARKS, e.mark, m);
                (e.mark_set, e.mark_active) = (main.mark_set, main.active);
                self.set_point(id, p);
            }
        }
        if let Some(v) = self.views.get_mut(&id) {
            v.goal = main.goal;
            v.cursors.kill = main.kill;
            v.cursors.others = all;
        }
        self.check_cursors(id);
        self.merge_cursors(id);
        if results.iter().any(Result::is_ok) { Ok(()) } else { results.swap_remove(0) }
    }
}

#[cfg(test)]
impl super::View {
    /// 持っているカーソルの数（片付けたか）
    pub(super) fn cursors_len(&self) -> usize {
        self.cursors.others.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 同じ文字列を探す() {
        let text = "foo foobar foo_x (foo) 日本語 の日本語";
        let get = |p, w| matches(text, p, w).into_iter().map(|r| r.start).collect::<Vec<_>>();
        assert_eq!(get("foo", false), [0, 4, 11, 18]);
        assert_eq!(get("foo", true), [0, 18]);
        assert_eq!(get("日本語", true), [23]);
        assert_eq!(get("(foo", true), [17]);
        assert!(get("", false).is_empty());
        assert_eq!(matches("aaaa", "aa", false).len(), 2, "重ならないものだけ");
    }

    #[test]
    fn kill_したものをつなぐ() {
        let j = |ks: &[&str]| join(&ks.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(j(&["a", "b"]), "a\nb");
        assert_eq!(j(&["a\n", "b\n"]), "a\nb\n");
        assert_eq!(j(&["a", "", "b"]), "a\n\nb");
    }
}
