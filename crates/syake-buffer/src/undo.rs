//! undo の記録（docs/concept-r4.md §4-4-1）。
//!
//! - 編集ログ（Anchor の変換のためのもの）とは別に持つ。寿命が違うため
//! - 時点（まとまりを当てた後の内容）を木にして持つ。undo は親へ、redo は最後に通った子へ移る。戻ってから
//!   新しく編集すると、枝分かれになる（戻る前の枝も残る）
//! - 上限を超えたら、いまの時点の祖先でも子孫でもない枝の先を、古いものから捨てる。それでも超えていれば、根を進める
//! - まとめる単位（undo 1 回で戻す範囲）は、区切り（[`crate::Buffer::undo_boundary`]）から区切りまで。
//!   どこで区切るかはコマンドの側で決める（コマンド 1 回、連続した文字の入力は 20 文字までなど）
//! - undo の逆操作はふつうの編集として行う。Anchor は §4-4 の規則で動き、元の位置には戻らない。
//!   ポイントだけは、そのまとまりの編集の前にあった位置に戻す

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

/// 1 回の置き換え。`start` から `old` を `new` に置き換えた。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Change {
    pub start: usize,
    pub old: String,
    pub new: String,
}

impl Change {
    fn bytes(&self) -> usize {
        self.old.len() + self.new.len() + size_of::<Change>()
    }

    /// 直後の置き換え `next` を、このまとまりの 1 つにまとめられれば、まとめる（記録を小さくするため）。
    /// 続けて打った文字と、続けて打った Backspace をまとめる。
    fn merge(&mut self, next: &Change) -> bool {
        if self.old.is_empty() && next.old.is_empty() && next.start == self.start + self.new.len() {
            // 続けて入力した
            self.new.push_str(&next.new);
            true
        } else if self.new.is_empty() && next.new.is_empty() && next.start + next.old.len() == self.start {
            // 続けて後ろへ削除した（Backspace）
            self.old.insert_str(0, &next.old);
            self.start = next.start;
            true
        } else if self.new.is_empty() && next.new.is_empty() && next.start == self.start {
            // 続けて前へ削除した（C-d）
            self.old.push_str(&next.old);
            true
        } else {
            false
        }
    }
}

/// undo 1 回で戻すまとまり。
#[derive(Clone, Debug, Default)]
pub(crate) struct Group {
    /// 行った順
    pub changes: Vec<Change>,
    /// 最初の編集の前のポイント（undo の後にポイントを置く位置）
    pub point_before: Option<usize>,
    bytes: usize,
}

impl Group {
    fn push(&mut self, c: Change) {
        if let Some(last) = self.changes.last_mut()
            && last.merge(&c)
        {
            self.bytes += c.old.len() + c.new.len();
            return;
        }
        self.bytes += c.bytes();
        self.changes.push(c);
    }

    /// undo の後にポイントを置く位置
    pub fn undo_point(&self) -> usize {
        self.point_before.unwrap_or_else(|| self.changes.first().map_or(0, |c| c.start + c.old.len()))
    }

    /// redo の後にポイントを置く位置（最後の編集の後ろ）
    pub fn redo_point(&self) -> usize {
        self.changes.last().map_or(0, |c| c.start + c.new.len())
    }
}

/// undo の記録の既定の上限（バイト数）。超えたら古いまとまりから捨てる（最新のまとまりは捨てない）。
pub const DEFAULT_LIMIT: usize = 16 * 1024 * 1024;

/// 時点（まとまりを当てた後の内容）
#[derive(Clone, Debug)]
struct Node {
    /// 親からこの時点への編集（根では空）
    group: Arc<Group>,
    parent: Option<u64>,
    /// redo で移る子（最後に通った枝）
    next: Option<u64>,
    /// 編集を始めた時刻（1970 年からのミリ秒。根では 0）
    time: u64,
}

/// 時点の一覧の 1 つ（[`crate::Buffer::undo_states`]）
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UndoState {
    /// 番号（新しいほど大きい。親は、子より小さい）
    pub id: u64,
    /// 1 つ前の時点（いちばん古いものでは `None`）
    pub parent: Option<u64>,
    /// redo で移る時点
    pub next: Option<u64>,
    /// 編集を始めた時刻（1970 年からのミリ秒。いちばん古いものでは 0）
    pub time: u64,
    pub current: bool,
    /// 最後に保存した（読み込んだ）時点か
    pub saved: bool,
    /// 編集した所の数
    pub places: usize,
    pub added: UndoText,
    pub removed: UndoText,
}

/// 加えた（消した）文字のあらまし
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UndoText {
    /// 空白だけでない最初の行（長ければ途中まで。無ければ空）
    pub head: String,
    /// 行の数（文字が無ければ 0。何か所もあれば、いちばん多い所のもの）
    pub lines: usize,
}

impl UndoText {
    /// あらましに入れる文字の数
    const MAX: usize = 200;

    /// 所ごとの文字から。行の数は、いちばん多い所のもの（同じことを何か所にもしたときに、足し合わせない）
    fn new<'a>(texts: impl Iterator<Item = &'a str> + Clone) -> Self {
        let head = texts.clone().flat_map(str::lines).map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
        Self {
            head: head.chars().take(Self::MAX).collect(),
            lines: texts.map(|t| t.lines().count()).max().unwrap_or(0),
        }
    }
}

/// まとまりの中で変わった 1 か所（始まり、加えた文字、消した文字）
#[derive(Debug, Default, PartialEq, Eq)]
struct Spot {
    pos: usize,
    added: String,
    removed: String,
}

/// 変わった所にまとめる。マルチカーソルで続けて打つと、置き換えは所をまたいで交互に並ぶので、位置で集める。
/// 打ってから消した文字は、数えない
fn spots(changes: &[Change]) -> Vec<Spot> {
    /// これより多ければ、続きは見ない（あらましなので）
    const MAX: usize = 2000;
    let mut out: Vec<Spot> = Vec::new();
    for c in changes.iter().take(MAX) {
        let end = c.start + c.old.len();
        let hit = out.iter().position(|s| c.start <= s.pos + s.added.len() && end >= s.pos);
        for (i, s) in out.iter_mut().enumerate() {
            if Some(i) != hit && s.pos >= end {
                s.pos = s.pos - c.old.len() + c.new.len();
            }
        }
        let Some(s) = hit.map(|i| &mut out[i]) else {
            out.push(Spot { pos: c.start, added: c.new.clone(), removed: c.old.clone() });
            continue;
        };
        // 消した文字のうち、この所の前、加えた文字の中、後ろにあったもの
        let before = s.pos.saturating_sub(c.start).min(c.old.len());
        let a = c.start.saturating_sub(s.pos);
        let z = (end.saturating_sub(s.pos)).min(s.added.len()).max(a);
        s.removed.insert_str(0, &c.old[..before]);
        s.removed.push_str(&c.old[before + (z - a)..]);
        s.added.replace_range(a..z, &c.new);
        s.pos = s.pos.min(c.start);
    }
    out.retain(|s| s.added != s.removed);
    out
}

/// ほかの時点への道のり（この順に行う）
#[derive(Debug, Default)]
pub(crate) struct Route {
    /// undo するまとまり
    pub back: Vec<Arc<Group>>,
    /// その後に redo するまとまり
    pub forward: Vec<Arc<Group>>,
}

#[derive(Clone, Debug)]
pub(crate) struct History {
    nodes: BTreeMap<u64, Node>,
    /// いちばん古い時点
    root: u64,
    /// いまの時点（区切っていないまとまりを除く）
    current: u64,
    /// 最後に保存した時点（捨てたか、記録に無い内容なら `None`）
    saved: Option<u64>,
    /// 次に使う番号
    next_id: u64,
    /// まだ区切っていないまとまりと、その始まりの時刻
    open: Group,
    open_time: u64,
    /// 次のまとまりの「編集の前のポイント」
    pending_point: Option<usize>,
    /// 記録のバイト数（すべての枝と、open を含む）
    bytes: usize,
    pub limit: usize,
}

impl Default for History {
    fn default() -> Self {
        let root = Node { group: Arc::default(), parent: None, next: None, time: 0 };
        Self {
            nodes: BTreeMap::from([(0, root)]),
            root: 0,
            current: 0,
            saved: Some(0),
            next_id: 1,
            open: Group::default(),
            open_time: 0,
            pending_point: None,
            bytes: 0,
            limit: DEFAULT_LIMIT,
        }
    }
}

impl History {
    /// ふつうの編集を記録する。
    pub fn record(&mut self, c: Change) {
        if self.open.changes.is_empty() {
            self.open.point_before = self.pending_point.take();
            self.open_time = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64;
        }
        let before = self.open.bytes;
        self.open.push(c);
        self.bytes += self.open.bytes - before;
    }

    pub fn set_point(&mut self, point: usize) {
        self.pending_point = Some(point);
    }

    fn node(&self, id: u64) -> &Node {
        &self.nodes[&id]
    }

    /// 区切る（いまの時点の子を作り、そこへ移る）。まだ編集が無ければ何もしない。
    pub fn boundary(&mut self) {
        if self.open.changes.is_empty() {
            return;
        }
        let id = self.next_id;
        self.next_id += 1;
        let group = Arc::new(std::mem::take(&mut self.open));
        self.nodes.insert(id, Node { group, parent: Some(self.current), next: None, time: self.open_time });
        self.nodes.get_mut(&self.current).expect("ある").next = Some(id);
        self.current = id;
        self.trim();
    }

    /// `id` から根までの時点
    fn ancestors(&self, id: u64) -> impl Iterator<Item = u64> + '_ {
        std::iter::successors(Some(id), |i| self.node(*i).parent)
    }

    fn trim(&mut self) {
        if self.bytes <= self.limit {
            return;
        }
        // 区切るたびに木をたどらないように、少し余分に捨てる
        let goal = self.limit - self.limit / 10;
        let mut keep: HashSet<u64> = self.ancestors(self.current).collect();
        // 子は親より番号が大きいので、番号の順に見れば、親が先に決まる
        let mut below = HashSet::from([self.current]);
        let mut children: HashMap<u64, usize> = HashMap::new();
        for (id, n) in &self.nodes {
            if let Some(p) = n.parent {
                *children.entry(p).or_default() += 1;
                if below.contains(&p) {
                    below.insert(*id);
                }
            }
        }
        keep.extend(below);
        let mut leaves: BTreeSet<u64> =
            self.nodes.keys().filter(|i| !keep.contains(i) && !children.contains_key(i)).copied().collect();
        while self.bytes > goal
            && let Some(id) = leaves.pop_first()
        {
            let n = self.remove(id);
            let p = n.parent.expect("根は残す");
            let left = children.get_mut(&p).expect("数えた");
            *left -= 1;
            if *left == 0 && !keep.contains(&p) {
                leaves.insert(p);
            }
            // redo の先が無くなったら、残っている子のうち新しいものへ
            if self.node(p).next == Some(id) {
                let next = self.nodes.range(p..).rev().find(|(_, c)| c.parent == Some(p)).map(|(i, _)| *i);
                self.nodes.get_mut(&p).expect("ある").next = next;
            }
        }
        if self.bytes <= self.limit {
            return;
        }
        // 枝は残っていないので、根はいまの時点へ一本道でつながっている。最新のまとまりは捨てない
        let mut path: Vec<u64> = self.ancestors(self.current).collect();
        path.pop();
        while self.bytes > goal && path.len() > 1 {
            let id = path.pop().expect("ある");
            self.remove(self.root);
            let n = self.nodes.get_mut(&id).expect("ある");
            self.bytes -= n.group.bytes;
            (n.group, n.parent, n.time) = (Arc::default(), None, 0);
            self.root = id;
        }
    }

    fn remove(&mut self, id: u64) -> Node {
        let n = self.nodes.remove(&id).expect("ある");
        self.bytes -= n.group.bytes;
        if self.saved == Some(id) {
            self.saved = None;
        }
        n
    }

    /// 1 つ戻る（呼んだ側が、返したまとまりの逆操作を行う）。
    pub fn back(&mut self) -> Option<Arc<Group>> {
        self.boundary();
        let n = self.node(self.current);
        let (p, g) = (n.parent?, n.group.clone());
        self.nodes.get_mut(&p).expect("ある").next = Some(self.current);
        self.current = p;
        Some(g)
    }

    /// 最後に通った枝へ 1 つ進む（呼んだ側が、返したまとまりの編集を行う）。
    pub fn forward(&mut self) -> Option<Arc<Group>> {
        self.boundary();
        self.current = self.node(self.current).next?;
        Some(self.node(self.current).group.clone())
    }

    /// 時点 `to` までの道のり。無い時点なら `None`
    pub fn route(&self, to: u64) -> Option<Route> {
        if !self.nodes.contains_key(&to) {
            return None;
        }
        let up: HashSet<u64> = self.ancestors(self.current).collect();
        let down: Vec<u64> = self.ancestors(to).take_while(|i| !up.contains(i)).collect();
        let meet = down.last().map_or(to, |i| self.node(*i).parent.expect("根は共通"));
        let group = |i: u64| self.node(i).group.clone();
        Some(Route {
            back: self.ancestors(self.current).take_while(|i| *i != meet).map(group).collect(),
            forward: down.into_iter().rev().map(group).collect(),
        })
    }

    /// 時点 `to` へ移る（呼んだ側が、返した道のりのとおりに編集する）。無い時点なら `None`
    pub fn go(&mut self, to: u64) -> Option<Route> {
        self.boundary();
        let r = self.route(to)?;
        // 通った枝を、次の redo の先にする
        for from in [self.current, to] {
            for i in self.ancestors(from).collect::<Vec<_>>() {
                if let Some(p) = self.node(i).parent {
                    self.nodes.get_mut(&p).expect("ある").next = Some(i);
                }
            }
        }
        self.current = to;
        Some(r)
    }

    /// まだ区切っていない編集
    pub fn open(&self) -> &[Change] {
        &self.open.changes
    }

    pub fn time(&self, id: u64) -> Option<u64> {
        Some(self.nodes.get(&id)?.time)
    }

    pub fn next(&self, id: u64) -> Option<u64> {
        self.nodes.get(&id)?.next
    }

    pub fn current(&self) -> u64 {
        self.current
    }

    /// いまの内容を保存した
    pub fn mark_saved(&mut self) {
        self.boundary();
        self.saved = Some(self.current);
    }

    /// 保存してある内容が、どの時点のものでもなくなった
    pub fn forget_saved(&mut self) {
        self.saved = None;
    }

    /// 時点の一覧（古い順）
    pub fn states(&self) -> Vec<UndoState> {
        let state = |(id, n): (&u64, &Node)| {
            let spots = spots(&n.group.changes);
            UndoState {
                id: *id,
                parent: n.parent,
                next: n.next,
                time: n.time,
                current: *id == self.current,
                saved: self.saved == Some(*id),
                places: spots.len(),
                added: UndoText::new(spots.iter().map(|c| c.added.as_str())),
                removed: UndoText::new(spots.iter().map(|c| c.removed.as_str())),
            }
        };
        self.nodes.iter().map(state).collect()
    }

    pub fn states_len(&self) -> usize {
        self.nodes.len()
    }

    pub fn can_undo(&self) -> bool {
        self.node(self.current).parent.is_some() || !self.open.changes.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        self.open.changes.is_empty() && self.node(self.current).next.is_some()
    }

    /// 記録を捨てる。番号は続きから付ける（捨てる前の番号が、ほかの時点を指さないように）
    pub fn clear(&mut self) {
        let saved = self.saved == Some(self.current) && self.open.changes.is_empty();
        let mut h = Self { limit: self.limit, ..Self::default() };
        let root = h.nodes.remove(&0).expect("作った");
        h.nodes.insert(self.next_id, root);
        (h.root, h.current, h.next_id) = (self.next_id, self.next_id, self.next_id + 1);
        h.saved = saved.then_some(h.root);
        *self = h;
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }

    // -----------------------------------------------------------------------
    // ファイルに残す形
    // -----------------------------------------------------------------------

    /// バイト列にする（大きければ、`limit` に収まるように古いものを捨てる）。区切っていない編集は含めない。
    /// 数は 8 バイトのリトルエンディアン、文字列は長さと中身。無い番号は [`NONE`]
    pub fn dump(&self, limit: usize) -> Vec<u8> {
        let trimmed;
        let h = if self.bytes > limit {
            let mut h = self.clone();
            h.limit = limit;
            h.trim();
            trimmed = h;
            &trimmed
        } else {
            self
        };
        let mut out = Vec::with_capacity(h.bytes + h.nodes.len() * 64);
        let mut num = |n: u64| out.extend_from_slice(&n.to_le_bytes());
        for n in [h.root, h.current, h.next_id, h.nodes.len() as u64] {
            num(n);
        }
        for (id, n) in &h.nodes {
            let g = &n.group;
            let point = g.point_before.map_or(NONE, |p| p as u64);
            let mut num = |n: u64| out.extend_from_slice(&n.to_le_bytes());
            for x in [*id, n.parent.unwrap_or(NONE), n.next.unwrap_or(NONE), n.time, point, g.changes.len() as u64] {
                num(x);
            }
            for c in &g.changes {
                for x in [c.start, c.old.len(), c.new.len()] {
                    out.extend_from_slice(&(x as u64).to_le_bytes());
                }
                out.extend_from_slice(c.old.as_bytes());
                out.extend_from_slice(c.new.as_bytes());
            }
        }
        out
    }

    /// [`History::dump`] の逆。いまの時点を、保存した時点とする。形が違えば `None`。編集の位置が本文に合うかは
    /// 確かめないので、呼んだ側が、書いたときと同じ本文であることを確かめる
    pub fn parse(data: &[u8], limit: usize) -> Option<Self> {
        let mut r = Reader(data);
        let (root, current, next_id, count) = (r.num()?, r.num()?, r.num()?, r.num()?);
        let id = |n: u64| (n != NONE).then_some(n);
        let mut h =
            Self { nodes: BTreeMap::new(), root, current, next_id, saved: Some(current), limit, ..Self::default() };
        for _ in 0..count {
            let (at, parent, next, time) = (r.num()?, id(r.num()?), id(r.num()?), r.num()?);
            let mut g = Group { point_before: id(r.num()?).map(|p| p as usize), ..Group::default() };
            for _ in 0..r.num()? {
                let (start, old, new) = (r.num()? as usize, r.num()? as usize, r.num()? as usize);
                let c = Change { start, old: r.text(old)?, new: r.text(new)? };
                g.bytes += c.bytes();
                g.changes.push(c);
            }
            // 親は、子より先に並ぶ
            if at >= next_id
                || parent.is_some_and(|p| p >= at || !h.nodes.contains_key(&p))
                || parent.is_none() != (at == root)
            {
                return None;
            }
            h.bytes += g.bytes;
            h.nodes.insert(at, Node { group: Arc::new(g), parent, next, time });
        }
        let linked =
            h.nodes.iter().all(|(i, n)| n.next.is_none_or(|c| h.nodes.get(&c).is_some_and(|c| c.parent == Some(*i))));
        (r.0.is_empty() && linked && h.nodes.contains_key(&root) && h.nodes.contains_key(&current)).then_some(h)
    }
}

/// [`History::dump`] で、番号が無いこと
const NONE: u64 = u64::MAX;

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn num(&mut self) -> Option<u64> {
        let (n, rest) = self.0.split_first_chunk::<8>()?;
        self.0 = rest;
        Some(u64::from_le_bytes(*n))
    }

    fn text(&mut self, len: usize) -> Option<String> {
        let (s, rest) = self.0.split_at_checked(len)?;
        self.0 = rest;
        Some(std::str::from_utf8(s).ok()?.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ch(start: usize, old: &str, new: &str) -> Change {
        Change { start, old: old.into(), new: new.into() }
    }

    #[test]
    fn 続けた入力と削除はまとめる() {
        let mut g = Group::default();
        g.push(ch(3, "", "a"));
        g.push(ch(4, "", "い"));
        assert_eq!(g.changes, vec![ch(3, "", "aい")]);
        g.push(ch(0, "", "x"));
        assert_eq!(g.changes.len(), 2, "離れた位置はまとめない");

        let mut g = Group::default();
        g.push(ch(5, "c", ""));
        g.push(ch(4, "b", ""));
        assert_eq!(g.changes, vec![ch(4, "bc", "")], "Backspace");
        g.push(ch(4, "d", ""));
        assert_eq!(g.changes, vec![ch(4, "bcd", "")], "C-d");
    }

    /// 長さ `len` の文字を入れて区切る。その時点の番号を返す
    fn put(h: &mut History, len: usize) -> u64 {
        h.record(ch(h.next_id as usize * 100, "", &"x".repeat(len)));
        h.boundary();
        h.current()
    }

    fn ids(h: &History) -> Vec<u64> {
        h.states().iter().map(|s| s.id).collect()
    }

    /// 木のつながりとバイト数が合っている
    fn check(h: &History) {
        assert_eq!(h.bytes, h.open.bytes + h.nodes.values().map(|n| n.group.bytes).sum::<usize>());
        assert_eq!(h.nodes.iter().filter(|(_, n)| n.parent.is_none()).map(|x| *x.0).collect::<Vec<_>>(), [h.root]);
        for (id, n) in &h.nodes {
            assert!(n.parent.is_none_or(|p| p < *id && h.nodes.contains_key(&p)));
            assert_eq!(n.next.is_some(), h.nodes.values().any(|c| c.parent == Some(*id)), "{id}");
            assert!(n.next.is_none_or(|c| h.node(c).parent == Some(*id)));
        }
        assert!(h.nodes.contains_key(&h.current) && h.saved.is_none_or(|s| h.nodes.contains_key(&s)));
    }

    #[test]
    fn 上限を超えたら古いものから捨てる() {
        let mut h = History { limit: 1000, ..History::default() };
        for _ in 0..100 {
            put(&mut h, 50);
            check(&h);
        }
        assert!(h.bytes() <= 1000, "{}", h.bytes());
        assert!(h.nodes.len() > 2);
        assert_eq!(h.saved, None, "保存した時点も捨てた");
        // 最新のまとまりは、上限より大きくても捨てない
        put(&mut h, 5000);
        check(&h);
        assert_eq!(h.nodes.len(), 2);
        assert_eq!(h.back().unwrap().changes[0].new.len(), 5000);
        assert!(!h.can_undo() && h.can_redo());
    }

    #[test]
    fn 上限を超えたら_つながらない枝から捨てる() {
        let mut h = History::default();
        let a = put(&mut h, 50);
        let b = put(&mut h, 50);
        let b2 = put(&mut h, 50);
        h.go(a).unwrap();
        let c = put(&mut h, 50);
        h.go(a).unwrap();
        let d = put(&mut h, 50);
        let e = put(&mut h, 50);
        h.back();
        // いまは d。a は祖先、e は子孫、b と b2 と c はつながらない
        h.limit = h.bytes - 1;
        h.trim();
        check(&h);
        assert_eq!(ids(&h), [0, a, b, c, d, e], "いちばん古い枝の先から");
        h.limit = h.bytes - 1;
        h.trim();
        assert_eq!(ids(&h), [0, a, c, d, e]);
        h.limit = 1;
        h.trim();
        check(&h);
        assert_eq!(ids(&h), [a, d, e], "根を進める。最新のまとまりと、redo の側は残す");
        assert_eq!((b < b2, h.current()), (true, d));
    }

    #[test]
    fn 枝をたどる() {
        let mut h = History::default();
        let a = put(&mut h, 1);
        let b = put(&mut h, 2);
        h.back();
        let c = put(&mut h, 3);
        let len = |gs: &[Arc<Group>]| gs.iter().map(|g| g.changes[0].new.len()).collect::<Vec<_>>();
        let r = h.go(b).unwrap();
        assert_eq!((len(&r.back), len(&r.forward)), (vec![3], vec![2]));
        assert_eq!(h.node(a).next, Some(b), "redo は、最後に通った枝へ");
        let r = h.go(0).unwrap();
        assert_eq!((len(&r.back), len(&r.forward)), (vec![2, 1], vec![]));
        assert_eq!((h.forward().unwrap().changes[0].new.len(), h.forward().unwrap().changes[0].new.len()), (1, 2));
        assert!(h.forward().is_none() && h.go(99).is_none());
        let r = h.go(b).unwrap();
        assert!(r.back.is_empty() && r.forward.is_empty(), "いまの時点");
        h.go(c).unwrap();
        check(&h);
        h.clear();
        check(&h);
        assert!(h.go(a).is_none(), "捨てた番号は使い回さない");
        assert_eq!((h.states().len(), h.can_undo()), (1, false));
    }

    #[test]
    fn 書き出して読み戻す() {
        let mut h = History::default();
        h.set_point(3);
        let a = put(&mut h, 1);
        let b = put(&mut h, 2);
        h.back();
        h.record(ch(7, "消した", "日本"));
        h.mark_saved();
        let c = h.current();
        let data = h.dump(usize::MAX);
        let mut r = History::parse(&data, 1000).unwrap();
        check(&r);
        assert_eq!((r.states(), r.current(), r.saved, r.bytes, r.limit), (h.states(), c, Some(c), h.bytes, 1000));
        assert_eq!(r.node(a).group.point_before, Some(3));
        assert_eq!(r.back().unwrap().changes, [ch(7, "消した", "日本")]);
        assert_eq!(r.go(b).unwrap().forward.len(), 1);
        // 新しい時点の番号は重ならない
        assert!(put(&mut r, 1) > c);
        // 大きければ古いものを捨てる（元の記録は変えない）
        let small = History::parse(&h.dump(1), 1000).unwrap();
        check(&small);
        assert_eq!((ids(&small), h.nodes.len()), (vec![a, c], 4));
        // 途中で切れたもの、余ったもの、番号の合わないもの
        assert!((0..data.len()).all(|n| History::parse(&data[..n], 1000).is_none()));
        assert!(History::parse(&[&data[..], &[0]].concat(), 1000).is_none());
        let mut bad = data.clone();
        bad[8] = 99;
        assert!(History::parse(&bad, 1000).is_none());
    }

    #[test]
    fn 変わった所にまとめる() {
        let get = |cs: &[Change]| spots(cs).into_iter().map(|s| (s.pos, s.added, s.removed)).collect::<Vec<_>>();
        let spot = |p, a: &str, r: &str| (p, a.to_string(), r.to_string());
        // 2 つのカーソルで foo を消して ba と打った（後ろから順でも、前から順でも）
        let cs = [ch(0, "foo", ""), ch(7, "foo", ""), ch(0, "", "b"), ch(8, "", "b"), ch(1, "", "a"), ch(10, "", "a")];
        assert_eq!(get(&cs), [spot(0, "ba", "foo"), spot(9, "ba", "foo")]);
        // 打ってから消した文字は数えない。前へ後ろへ消したものはつなぐ
        assert_eq!(get(&[ch(5, "", "x"), ch(5, "x", "")]), []);
        assert_eq!(get(&[ch(5, "", "あx"), ch(8, "x", ""), ch(4, "p", ""), ch(7, "q", "")]), [spot(4, "あ", "pq")]);
        // 語の途中をまたぐ置き換え
        assert_eq!(get(&[ch(5, "", "abc"), ch(4, "pab", "Z")]), [spot(4, "Zc", "p")]);
    }

    #[test]
    fn 時点のあらまし() {
        let mut h = History::default();
        h.record(ch(0, "", "\n  あ い\n"));
        h.record(ch(50, "x\ny\nz", ""));
        h.mark_saved();
        let s = &h.states()[1];
        assert_eq!((s.added.head.as_str(), s.added.lines), ("あ い", 2));
        assert_eq!((s.removed.head.as_str(), s.removed.lines, s.places), ("x", 3, 2));
        assert!(s.saved && s.current && s.time > 0);
        assert_eq!(h.states()[0].added, UndoText::default());
    }
}
