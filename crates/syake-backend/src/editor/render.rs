//! 画面を作る（折り返し、スクロール、モードライン、エコー領域、ミニバッファ）。
//!
//! - 長い行は折り返す（emacs の既定と同じ）。右端の桁に `\` を出す
//! - タブは 8 桁ごと（emacs の tab-width の既定）。制御文字は `^M` のように 2 桁で見せる
//! - ポイントが画面の外に出たら、少しだけスクロールする。遠くへ飛んだら、ポイントを中央にする
//! - ガター（行の左の帯。§5-7）は、いくつかの列を並べる場所。左から blame、行番号、git の差分マーカー。
//!   本文はガターの幅だけ右にずれる。本文の幅は [`Editor::cols`] の 1 か所で決める（折り返し、カーソルの桁、
//!   スクロールは、どれもこの幅を使う）。幅が変われば、すべての行が変わるので、全部を送り直すことになる

use std::rc::Rc;
use syake_i18n::tr;

use syake_buffer::Buffer;
use syake_protocol::msg::{Attr, Frame, Row, Span, face, style};
use unicode_width::UnicodeWidthChar;

use super::Editor;
use super::annot::{ByLine, Note};
use super::overlay::{OldLine, Virt};
use super::vc::{self, BLAME_WIDTH};
use super::window::Rect;
use crate::config::Settings;
use crate::git::MarkKind;
use crate::icons::Icon;

/// ガターを出しても、本文にこれだけの幅を残す（狭い端末ではガターを出さない）
const MIN_TEXT_COLS: usize = 20;

/// ガター（行の左の帯。§5-7）の列。左から blame、行番号、git の差分マーカーの順に並べる。
/// LSP の診断の印（Phase 2 の手順 7）も、ここに列として加える
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Gutter {
    /// blame（コミット、日付、作者）
    pub blame: bool,
    /// 行番号（数字の桁数。行数で変わる）
    pub numbers: Option<usize>,
    /// LSP の診断（印は 1 桁。E / W / I / H）
    pub diag: bool,
    /// git の差分マーカー（印は 1 桁）
    pub mark: bool,
}

impl Gutter {
    /// 幅。どの列も、後ろに 1 桁空ける
    pub fn width(&self) -> usize {
        (if self.blame { BLAME_WIDTH } else { 0 })
            + self.numbers.map_or(0, |d| d + 1)
            + if self.diag { 2 } else { 0 }
            + if self.mark { 2 } else { 0 }
    }
}

/// 表示の幅の決め方（設定から。タブの幅と、幅が曖昧な文字の幅）
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Metrics {
    pub tab: usize,
    /// 幅が曖昧な文字を 2 桁にする
    pub cjk: bool,
}

impl Metrics {
    pub(super) fn new(s: &Settings) -> Self {
        Self { tab: s.tab_width, cjk: s.ambiguous_width == 2 }
    }
}

impl Default for Metrics {
    fn default() -> Self {
        Self { tab: 8, cjk: false }
    }
}

/// 表示の先頭（論理行と、その行の中の画面の行）
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Top {
    pub line: usize,
    pub row: usize,
}

/// 画面の 1 桁以上を占める表示の単位（1 文字）
#[derive(Clone, Debug)]
pub(super) struct Cell {
    pub(super) text: String,
    pub(super) width: usize,
    /// 行の中のバイトのオフセット
    pub(super) byte: usize,
    pub(super) dim: bool,
    /// バッファに無い文字（置き換えの文字列を読んでいる間に見せる、置き換えた後の文字列）。`byte` は、挟んだ位置
    pub(super) ins: bool,
}

/// 表示の単位の並びに、バッファに無い文字列を挟む（(行の中の位置, 文字列)。前から順に）
fn insert_text(cells_: Vec<Cell>, ins: &[(usize, String)], m: Metrics) -> Vec<Cell> {
    let mut out = Vec::with_capacity(cells_.len());
    let mut rest = ins.iter().peekable();
    let mut put = |out: &mut Vec<Cell>, upto: usize| {
        while let Some((at, s)) = rest.next_if(|(at, _)| *at <= upto) {
            out.extend(cells(s, m).into_iter().map(|c| Cell { byte: *at, dim: false, ins: true, ..c }));
        }
    };
    for c in cells_ {
        put(&mut out, c.byte);
        out.push(c);
    }
    put(&mut out, usize::MAX);
    out
}

/// 行を表示の単位に分ける（タブの展開、制御文字、幅）
pub(super) fn cells(line: &str, m: Metrics) -> Vec<Cell> {
    let mut out = Vec::with_capacity(line.len());
    let mut col = 0;
    for (byte, c) in line.char_indices() {
        let cell = if c == '\t' {
            let n = m.tab - col % m.tab;
            Cell { text: " ".repeat(n), width: n, byte, dim: false, ins: false }
        } else if c.is_control() {
            let caret = char::from_u32((c as u32 ^ 0x40) & 0x7F).unwrap_or('?');
            Cell { text: format!("^{caret}"), width: 2, byte, dim: true, ins: false }
        } else {
            // 私用領域（Nerd Font のアイコン）は、幅が曖昧な文字を 2 桁にする端末でも 1 桁（WezTerm、kitty など）
            let w = if m.cjk && !is_private(c) { c.width_cjk() } else { c.width() };
            Cell { text: c.to_string(), width: w.unwrap_or(0), byte, dim: false, ins: false }
        };
        col += cell.width;
        out.push(cell);
    }
    out
}

/// Org の見出しの行なら、頭の `*` の並びを、空白と段の記号（`marks` の文字。足りなければ繰り返す）に見せる。
/// `*` 1 つが 1 つの単位のままなので、ポイントの動きと編集は変わらない
pub(super) fn draw_bullet(cells: &mut [Cell], line: &str, marks: &str, m: Metrics) {
    let Some(level) = crate::orgdoc::heading_level(line) else { return };
    let marks: Vec<char> = marks.chars().filter(|c| c.width().unwrap_or(0) > 0).collect();
    let Some(mark) = marks.get((level - 1) % marks.len().max(1)) else { return };
    for c in &mut cells[..level - 1] {
        c.text = " ".into();
    }
    let text = mark.to_string();
    cells[level - 1].width = width_of(&text, m);
    cells[level - 1].text = text;
}

fn is_private(c: char) -> bool {
    matches!(c, '\u{E000}'..='\u{F8FF}' | '\u{F0000}'..='\u{FFFFD}' | '\u{100000}'..='\u{10FFFD}')
}

/// 折り返した画面の行（cells の添字の範囲）。テキストに使える幅は `width`（右端の 1 桁は `\` 用）
fn wrap(cells: &[Cell], width: usize) -> Vec<std::ops::Range<usize>> {
    let width = width.max(2);
    let mut rows = Vec::new();
    let (mut start, mut w) = (0, 0);
    for (i, c) in cells.iter().enumerate() {
        if w + c.width > width && i > start {
            rows.push(start..i);
            (start, w) = (i, 0);
        }
        w += c.width;
    }
    rows.push(start..cells.len());
    rows
}

/// 単語の切れ目で折り返した画面の行。幅に収まらない語は、右端の文字の所で切る。区切りの空白 1 つは、右端の
/// 1 桁（ふだんは `\` の所）にはみ出してよい
fn wrap_words(cells: &[Cell], width: usize) -> Vec<std::ops::Range<usize>> {
    use super::fill::{NO_END, NO_START, is_wide};
    let width = width.max(2);
    let first = |i: usize| cells[i].text.chars().next().unwrap_or(' ');
    let blank = |i: usize| cells[i].text.starts_with(' ');
    // `i` の前で折り返せるか
    let can = |i: usize| {
        let (a, b) = (first(i - 1), first(i));
        !blank(i) && (blank(i - 1) || ((is_wide(a) || is_wide(b)) && !NO_START.contains(b) && !NO_END.contains(a)))
    };
    let sum = |r: std::ops::Range<usize>| cells[r].iter().map(|c| c.width).sum::<usize>();
    let mut rows = Vec::new();
    let (mut start, mut w, mut at) = (0, 0, None);
    for (i, cell) in cells.iter().enumerate() {
        if i > start && can(i) {
            at = Some(i);
        }
        let cw = cell.width;
        while w + cw > width && i > start && !(blank(i) && cw == 1 && w == width) {
            let b = at.take().unwrap_or(i);
            rows.push(start..b);
            (start, w) = (b, sum(b..i));
        }
        w += cw;
    }
    rows.push(start..cells.len());
    rows
}

/// 1 行の表示の情報
struct Layout {
    cells: Vec<Cell>,
    rows: Vec<std::ops::Range<usize>>,
    /// 挟んだ行の、変わった所（行の先頭からのバイトの範囲）
    words: Vec<std::ops::Range<usize>>,
    /// 折り返しの印の `\` を出す
    mark: bool,
}

/// 行の描き方: 幅で折り返すか、1 行に描く（はみ出しは横のスクロールで見る）か
#[derive(Clone, Copy)]
struct How<'a> {
    cols: usize,
    m: Metrics,
    csv: Option<&'a super::csv::Fmt<'a>>,
    /// 折り返さず、1 行に描く（CSV の列をそろえているときも）
    cut: bool,
    /// 単語の切れ目で折り返す（印の `\` は出さない）
    word: bool,
    /// Org の見出しの記号（空なら、`*` のまま）
    bullets: &'a str,
    /// 右端の桁まで使い、折り返しの `\` を出さない（埋め込みの端末のバッファ。端末と同じ所で折り返す）
    full: bool,
}

impl How<'_> {
    /// [`Layout::new`] に渡す幅（右端の 1 桁を `\` のために空ける分を足す）。折り返さないなら、限りなく
    fn wrap_cols(&self) -> usize {
        if self.cut { usize::MAX } else { self.cols + usize::from(self.full) }
    }

    /// バッファの行の表示（列をそろえた CSV のほか）
    fn lay(&self, text: &str, ins: &[(usize, String)]) -> Layout {
        let mut cells = cells(text, self.m);
        draw_bullet(&mut cells, text, self.bullets, self.m);
        if !ins.is_empty() {
            cells = insert_text(cells, ins, self.m);
        }
        Layout::of(cells, self.wrap_cols(), self.word)
    }
}

impl Layout {
    /// CSV の行（中身は `text`、行の番号は `line`）。`point` は行の中のポイント
    fn aligned(text: &str, line: usize, f: &super::csv::Fmt, point: Option<usize>) -> Self {
        let cells = f.cells(text, line, point);
        let rows = std::iter::once(0..cells.len()).collect();
        Self { cells, rows, words: Vec::new(), mark: false }
    }

    fn new(line: &str, cols: usize, m: Metrics, word: bool) -> Self {
        Self::of(cells(line, m), cols, word)
    }

    fn of(cells: Vec<Cell>, cols: usize, word: bool) -> Self {
        let rows = if word { wrap_words(&cells, cols.saturating_sub(1)) } else { wrap(&cells, cols.saturating_sub(1)) };
        Self { cells, rows, words: Vec::new(), mark: !word }
    }

    /// 行の中のバイトのオフセットの、(画面の行, 桁)
    fn pos_of(&self, byte: usize) -> (usize, usize) {
        let i = self.cells.partition_point(|c| c.byte < byte);
        for (r, range) in self.rows.iter().enumerate() {
            if i < range.end || r + 1 == self.rows.len() {
                let col = self.cells[range.start..i.min(range.end).max(range.start)].iter().map(|c| c.width).sum();
                return (r, col);
            }
        }
        (0, 0)
    }

    /// 画面の行 `row` の、桁 `col` にある文字のバイトのオフセット（行より右なら行末）
    fn byte_at(&self, row: usize, col: usize, line_len: usize) -> usize {
        let range = &self.rows[row.min(self.rows.len() - 1)];
        let mut w = 0;
        for c in &self.cells[range.clone()] {
            if w + c.width > col {
                return c.byte;
            }
            w += c.width;
        }
        // 折り返した行の右端なら、次の画面の行の先頭の手前
        if row + 1 < self.rows.len() { self.cells[range.end - 1].byte } else { line_len }
    }
}

/// 10 進の桁数
fn digits(mut n: usize) -> usize {
    let mut d = 1;
    while n >= 10 {
        n /= 10;
        d += 1;
    }
    d
}

/// 1 つの行の表示。差分を重ねていれば、前に挟む行（消した行）と、後ろに挟む行（最後の行の後ろを消したとき）も含む。
/// 挟んだ行はバッファのテキストではないので、ポイントは入らない
struct Disp {
    pre: Vec<Layout>,
    main: Layout,
    post: Vec<Layout>,
    /// 行の下に挟む注記（拡張の put-annotation!）
    notes: Vec<(Layout, Rc<Note>)>,
}

/// 画面の行が、行のどこか
enum RowOf<'a> {
    /// 挟んだ行（その行の中の画面の行）
    Virt(&'a Layout, usize),
    /// 行そのもの（その中の画面の行）
    Main(usize),
    /// 注記（その中の画面の行）
    Note(&'a Layout, &'a Note, usize),
}

impl Disp {
    /// 行 `line`（中身は `text`）の表示。`virt` は重ねる差分、`point` は行の中のポイント（この行にあれば）、`ins` は
    /// 行の中に挟む文字列（CSV の列をそろえているときは挟まない）
    fn new(
        text: &str,
        line: usize,
        last: bool,
        how: How,
        (virt, notes): (Option<&Virt>, Option<&ByLine>),
        point: Option<usize>,
        ins: &[(usize, String)],
    ) -> Self {
        let lay = |l: &OldLine| {
            let lay = match how.csv {
                Some(f) => Layout::aligned(&l.text, usize::MAX - 1, f, None),
                None => how.lay(&l.text, &[]),
            };
            Layout { words: l.words.clone(), ..lay }
        };
        let pre = virt.and_then(|v| v.before.get(&line)).map_or_else(Vec::new, |ls| ls.iter().map(lay).collect());
        let post = virt.filter(|_| last).map_or_else(Vec::new, |v| v.after_last.iter().map(lay).collect());
        let main = match how.csv {
            Some(f) => Layout::aligned(text, line, f, point),
            None => how.lay(text, ins),
        };
        // CSV は 1 行に 1 つの画面の行と決めているので、注記は出さない
        let notes = notes.filter(|_| how.csv.is_none()).and_then(|n| n.get(&line)).map_or_else(Vec::new, |ns| {
            let lay = |n: &Rc<Note>| {
                (Layout::new(&n.text, how.cols.saturating_sub(note_indent(n, how.cols)), how.m, how.word), n.clone())
            };
            ns.iter().map(lay).collect()
        });
        Self { pre, main, post, notes }
    }

    fn pre_rows(&self) -> usize {
        self.pre.iter().map(|l| l.rows.len()).sum()
    }

    fn rows(&self) -> usize {
        let after = self.post.iter().chain(self.notes.iter().map(|(l, _)| l));
        self.pre_rows() + self.main.rows.len() + after.map(|l| l.rows.len()).sum::<usize>()
    }

    /// 行の中のバイトのオフセットの、(画面の行, 桁)
    fn pos_of(&self, byte: usize) -> (usize, usize) {
        let (r, c) = self.main.pos_of(byte);
        (self.pre_rows() + r, c)
    }

    /// 画面の行 `row` の、桁 `col` にある文字のバイトのオフセット（挟んだ行なら、行の先頭か末尾）
    fn byte_at(&self, row: usize, col: usize, line_len: usize) -> usize {
        let p = self.pre_rows();
        match row.checked_sub(p) {
            None => 0,
            Some(r) if r < self.main.rows.len() => self.main.byte_at(r, col, line_len),
            Some(_) => line_len,
        }
    }

    /// 画面の行の並び
    fn row_list(&self) -> Vec<RowOf<'_>> {
        fn virt(ls: &[Layout]) -> impl Iterator<Item = RowOf<'_>> {
            ls.iter().flat_map(|l| (0..l.rows.len()).map(move |r| RowOf::Virt(l, r)))
        }
        let mut out: Vec<RowOf<'_>> = virt(&self.pre).collect();
        out.extend((0..self.main.rows.len()).map(RowOf::Main));
        out.extend(virt(&self.post));
        out.extend(self.notes.iter().flat_map(|(l, n)| (0..l.rows.len()).map(move |r| RowOf::Note(l, n, r))));
        out
    }
}

/// 表示の幅
pub(super) fn width_of(s: &str, m: Metrics) -> usize {
    cells(s, m).iter().map(|c| c.width).sum()
}

/// 幅に収める（はみ出せば … で切る）
pub(super) fn clip(s: &str, w: usize, m: Metrics) -> String {
    if width_of(s, m) <= w {
        return s.to_string();
    }
    let mut out = String::new();
    let mut used = 0;
    for c in cells(s, m) {
        if used + c.width + 1 > w {
            break;
        }
        out.push_str(&c.text);
        used += c.width;
    }
    out.push('…');
    out
}

/// 行の `x` 桁目から `w` 桁を、`ins` で置き換える（小窓を重ねる。幅の広い文字が境目にかかれば空白にする）
pub(super) fn splice(row: &mut Row, x: usize, ins: Row, w: usize, m: Metrics) {
    let mut out: Row = Vec::with_capacity(row.len() + ins.len() + 2);
    let push = |out: &mut Row, text: &str, sp: &Span| match out.last_mut() {
        Some(s) if s.style == sp.style && s.face == sp.face && s.attr == sp.attr && s.link == sp.link => {
            s.text.push_str(text)
        }
        _ => out.push(Span { text: text.to_string(), ..sp.clone_empty() }),
    };
    let mut col = 0;
    let mut rest: Vec<(String, &Span)> = Vec::new();
    for sp in row.iter() {
        for c in cells(&sp.text, m) {
            let (a, z) = (col, col + c.width);
            col = z;
            if z <= x {
                push(&mut out, &c.text, sp);
            } else if a < x {
                // 境目の左にかかる
                push(&mut out, &" ".repeat(x - a), sp);
                if z > x + w {
                    rest.push((" ".repeat(z - x - w), sp));
                }
            } else if a >= x + w {
                rest.push((c.text, sp));
            } else if z > x + w {
                // 境目の右にかかる
                rest.push((" ".repeat(z - x - w), sp));
            }
        }
    }
    if col < x {
        push(&mut out, &" ".repeat(x - col), &Span::new("", style::TEXT));
    }
    for s in &ins {
        push(&mut out, &s.text, s);
    }
    for (t, sp) in rest {
        push(&mut out, &t, sp);
    }
    *row = out;
}

/// 表示の単位の並びの、桁 `col` にある文字のバイトのオフセット（後ろなら行の長さ `len`）
pub(super) fn byte_at_col(cells: &[Cell], col: usize, len: usize) -> usize {
    let mut w = 0;
    for c in cells {
        if w + c.width > col {
            return c.byte;
        }
        w += c.width;
    }
    len
}

/// 文字列を表示幅 `cols` に収める（モードライン、エコー領域）
fn fit(s: &str, cols: usize, m: Metrics) -> (String, usize) {
    let mut out = String::new();
    let mut w = 0;
    for c in cells(s, m) {
        if w + c.width > cols {
            break;
        }
        out.push_str(&c.text);
        w += c.width;
    }
    (out, w)
}

/// 色の違う文字列の並びを、表示幅 `cols` に収める
fn fit_spans(segs: &[(&str, u8)], cols: usize, m: Metrics) -> (Row, usize) {
    let mut row: Row = Vec::new();
    let mut w = 0;
    for (text, st) in segs {
        let (t, tw) = fit(text, cols - w, m);
        if !t.is_empty() {
            match row.last_mut() {
                Some(s) if s.style == *st => s.text.push_str(&t),
                _ => row.push(Span::new(t, *st)),
            }
        }
        w += tw;
        if tw < width_of(text, m) {
            break;
        }
    }
    (row, w)
}

/// 末尾が `cols` に収まるように、先頭を削る（ミニバッファの長い入力）
fn fit_tail(s: &str, cols: usize, m: Metrics) -> String {
    let cs = cells(s, m);
    let mut w = 0;
    let mut start = cs.len();
    while start > 0 && w + cs[start - 1].width <= cols {
        start -= 1;
        w += cs[start].width;
    }
    cs[start..].iter().map(|c| c.text.as_str()).collect()
}

impl Editor {
    /// ウィンドウの幅（分けていなければ端末の幅）
    pub(super) fn term_cols(&self, id: u32) -> usize {
        self.views[&id].win_rect().w.max(4)
    }

    /// 端末の幅（エコー領域とミニバッファ）
    fn term_cols_full(&self, id: u32) -> usize {
        (self.views[&id].term.cols as usize).max(4)
    }

    /// 本文に使える幅（端末の幅からガターの幅を引いたもの。折り返し、カーソルの桁、スクロールはこれを使う）
    pub(super) fn cols(&self, id: u32) -> usize {
        (self.term_cols(id) - self.gutter(id).width()).max(4)
    }

    /// ビューのガターの列。ファイルと *scratch* のバッファだけに出す（*Messages*、ミニバッファ、差分や履歴の
    /// バッファには出さない）
    pub(super) fn gutter(&self, id: u32) -> Gutter {
        let v = &self.views[&id];
        let e = &self.bufs[&v.buf];
        if e.file.is_none() && e.name != super::SCRATCH {
            return Gutter::default();
        }
        let s = self.local(id);
        let git = e.git.as_ref();
        let numbers = s.gutter_line_numbers;
        let g = Gutter {
            blame: git.is_some_and(|g| g.blame_on),
            numbers: numbers.then(|| digits(e.buf.line_count()).max(2)),
            // LSP をつないでいれば、診断の列を出す（診断が届く前から。届いてから出すと本文が横にずれるので）
            diag: e.lsp.is_some(),
            // 差分を重ねていれば、その印を出す
            mark: (git.is_some() && s.gutter_git) || e.overlay.is_some(),
        };
        if self.term_cols(id) < g.width() + MIN_TEXT_COLS { Gutter::default() } else { g }
    }

    fn layout(&self, id: u32, line: usize) -> Disp {
        let v = &self.views[&id];
        let b = &self.bufs[&v.buf].buf;
        let virt = self.virt(v.buf);
        let last = line + 1 == b.line_count();
        let m = self.metrics(id);
        let csv = self.csv_fmt(v.buf, m);
        let how = How {
            cols: self.cols(id),
            m,
            csv: csv.as_ref(),
            cut: self.truncates(id),
            word: self.wraps_words(id),
            bullets: self.bullets(v.buf),
            full: self.is_vterm(v.buf),
        };
        let p = self.point(id);
        let point = (b.line_of(p) == line).then(|| p - b.line_start(line));
        let notes = self.notes(v.buf);
        let ins = self.replace_inserts(id, line);
        Disp::new(&b.line(line), line, last, how, (virt.as_deref(), notes.as_deref()), point, &ins)
    }

    /// バッファの見出しに見せる記号（Org でなければ、空）
    pub(super) fn bullets(&self, b: u32) -> &str {
        let org = self.bufs.get(&b).is_some_and(|e| e.lang.is_some_and(|l| l.name == "org"));
        if org { &self.global.org_bullets } else { "" }
    }

    /// バッファの、行の下に挟む注記
    fn notes(&self, b: u32) -> Option<Rc<ByLine>> {
        let e = self.bufs.get(&b)?;
        e.notes.as_ref().map(|n| n.by_line(&e.buf))
    }

    /// 画面の行 `at` の、桁 `col` にある文字の、行の中の位置
    pub(super) fn byte_at(&self, id: u32, at: Top, col: usize, line_len: usize) -> usize {
        self.layout(id, at.line).byte_at(at.row, col, line_len)
    }

    fn rows_of(&self, id: u32, line: usize) -> usize {
        // 折り返さず、差分も重ねず、注記も無ければ、いつも 1 行（CSV では注記を出さない）
        let v = &self.views[&id];
        let e = &self.bufs[&v.buf];
        let one = |e: &super::BufEntry| e.notes.is_none() || self.csv_fmt(v.buf, self.metrics(id)).is_some();
        if e.overlay.is_none() && self.truncates(id) && one(e) {
            return 1;
        }
        self.layout(id, line).rows()
    }

    /// オフセットの (論理行, 画面の行, 桁)
    pub(super) fn screen_pos(&self, id: u32, offset: usize) -> (usize, usize, usize) {
        let b = &self.cur(id).buf;
        let line = b.line_of(offset);
        let (r, c) = self.layout(id, line).pos_of(offset - b.line_start(line));
        (line, r, c)
    }

    /// `top` から `n` 画面行先（バッファの末尾で止まる）
    fn advance(&self, id: u32, mut top: Top, mut n: usize) -> Top {
        let count = self.cur(id).buf.line_count();
        let hidden = self.hidden(self.views[&id].buf);
        while n > 0 {
            let rows = self.rows_of(id, top.line);
            let next = hidden.as_ref().map_or(top.line + 1, |h| h.down(top.line + 1));
            if top.row + 1 < rows {
                top.row += 1;
            } else if next < count {
                top = Top { line: next, row: 0 };
            } else {
                break;
            }
            n -= 1;
        }
        top
    }

    /// `top` から `n` 画面行前（バッファの先頭で止まる）
    pub(super) fn retreat(&self, id: u32, mut top: Top, mut n: usize) -> Top {
        let hidden = self.hidden(self.views[&id].buf);
        while n > 0 {
            if top.row > 0 {
                top.row -= 1;
            } else if top.line > 0 {
                let line = hidden.as_ref().map_or(top.line - 1, |h| h.up(top.line - 1));
                top = Top { line, row: self.rows_of(id, line) - 1 };
            } else {
                break;
            }
            n -= 1;
        }
        top
    }

    /// `top` から `to` まで、画面の行がいくつあるか（`limit` を超えたら打ち切る）
    pub(super) fn rows_between(&self, id: u32, top: Top, to: Top, limit: usize) -> usize {
        if to <= top {
            return 0;
        }
        let mut n = 0;
        let mut line = top.line;
        let mut first = top.row;
        let hidden = self.hidden(self.views[&id].buf);
        while line < to.line {
            n += self.rows_of(id, line) - first;
            if n > limit {
                return n;
            }
            first = 0;
            line = hidden.as_ref().map_or(line + 1, |h| h.down(line + 1));
        }
        n + to.row - first
    }

    /// 表示の先頭を、いまのバッファと端末の幅で正しい位置に収める（端末の幅が変わって折り返しの行が減った、
    /// ほかのクライアントが行を消した、中身を入れ替えた、など）
    fn clamp_top(&mut self, id: u32) {
        let top = self.views[&id].top;
        let last = self.cur(id).buf.line_count() - 1;
        let line = top.line.min(last);
        let line = self.hidden(self.views[&id].buf).map_or(line, |h| h.up(line));
        let row = if line == top.line { top.row.min(self.rows_of(id, line) - 1) } else { 0 };
        self.views.get_mut(&id).expect("ある").top = Top { line, row };
    }

    /// ポイントが画面に入るように表示位置を動かす
    pub(super) fn recenter_if_needed(&mut self, id: u32, point: usize) {
        self.clamp_top(id);
        let (line, row, _) = self.screen_pos(id, point);
        let at = Top { line, row };
        let v = &self.views[&id];
        let (top, h) = (v.top, v.text_rows());
        let new_top = if at < top {
            // 上に出た。遠ければ中央に、近ければその行を先頭に
            if self.rows_between(id, at, top, h) > h { self.retreat(id, at, h / 2) } else { at }
        } else {
            let n = self.rows_between(id, top, at, 2 * h);
            if n < h {
                top
            } else if n < 2 * h {
                self.advance(id, top, n + 1 - h)
            } else {
                self.retreat(id, at, h / 2)
            }
        };
        self.views.get_mut(&id).expect("ある").top = new_top;
    }

    /// C-l: ポイントの行を中央、上、下へ（続けて押すと順に）
    pub(super) fn recenter(&mut self, id: u32) {
        let p = self.point(id);
        let (line, row, _) = self.screen_pos(id, p);
        let at = Top { line, row };
        let v = &self.views[&id];
        let h = v.text_rows();
        let cycle = v.recenter_cycle;
        let top = match cycle % 3 {
            0 => self.retreat(id, at, h / 2),
            1 => at,
            _ => self.retreat(id, at, h - 1),
        };
        let v = self.views.get_mut(&id).expect("ある");
        v.top = top;
        v.recenter_cycle = cycle + 1;
    }

    /// C-v / M-v（`lines` は、数引数で行の数を決めた）。emacs と同じく、先へは `delta` 行をまるごと動かせるときだけ
    /// 動かす（最後のページを残して止まる）。設定の scroll_error_top_bottom なら、止まったときにポイントを端へ移す
    pub(super) fn scroll_page(&mut self, id: u32, delta: isize, lines: bool) -> Result<(), String> {
        let term = self.vterm_live(self.views[&id].buf);
        let r = if delta > 0 && !term && !self.can_advance(id, delta as usize) {
            Err(tr!("End of buffer"))
        } else {
            self.scroll(id, delta)
        };
        let b = &self.cur(id).buf;
        let (p, end) = (self.point(id), if delta > 0 { b.len_bytes() } else { 0 });
        if r.is_ok() || term || delta == 0 || p == end || !self.views[&id].settings.scroll_error_top_bottom {
            return r;
        }
        // 行の数を決めたときは、その数だけポイントを動かす（emacs の forward-line）
        let to = match b.line_of(p).checked_add_signed(delta) {
            Some(l) if lines && l < b.line_count() => b.line_start(l),
            _ => end,
        };
        self.set_point(id, to);
        self.views.get_mut(&id).expect("ある").goal = None;
        Ok(())
    }

    /// 表示を `n` 画面行先へ動かしても、先頭がバッファの末尾に届かないか
    fn can_advance(&self, id: u32, n: usize) -> bool {
        let top = self.views[&id].top;
        let to = self.advance(id, top, n);
        let b = &self.cur(id).buf;
        self.rows_between(id, top, to, n) >= n && b.line_start(to.line) < b.len_bytes()
    }

    /// 画面の行で `delta` だけ表示を動かし、ポイントを画面の中に入れる（バッファの端で止まる）
    pub(super) fn scroll(&mut self, id: u32, delta: isize) -> Result<(), String> {
        self.vterm_before_scroll(id, delta)?;
        let v = &self.views[&id];
        let (top, h) = (v.top, v.text_rows());
        let new_top = if delta >= 0 {
            self.advance(id, top, delta as usize)
        } else {
            self.retreat(id, top, delta.unsigned_abs())
        };
        if new_top == top {
            return Err(if delta >= 0 { tr!("End of buffer") } else { tr!("Beginning of buffer") });
        }
        self.views.get_mut(&id).expect("ある").top = new_top;
        // ポイントを、画面の中の同じ桁あたりに置く
        let p = self.point(id);
        let (line, row, col) = self.screen_pos(id, p);
        let at = Top { line, row };
        let target = if at < new_top {
            Some(new_top)
        } else if self.rows_between(id, new_top, at, h) >= h {
            Some(self.advance(id, new_top, h - 1))
        } else {
            None
        };
        if let Some(t) = target {
            let b = &self.cur(id).buf;
            let len = b.line_end(t.line) - b.line_start(t.line);
            let off = b.line_start(t.line) + self.layout(id, t.line).byte_at(t.row, col, len);
            self.set_point(id, off);
        }
        self.vterm_after_scroll(id, delta);
        Ok(())
    }

    /// 選んでいるウィンドウの中の (行, 桁)（ガターを含む。マウスで指した所）にある文字の位置。本文より下なら
    /// バッファの末尾、行の末尾より右なら行の末尾
    pub(super) fn pos_at(&self, id: u32, row: usize, col: usize) -> usize {
        let v = &self.views[&id];
        let row = row.saturating_sub(v.header_rows()).min(v.text_rows().saturating_sub(1));
        let col = col.saturating_sub(self.gutter(id).width()) + v.hscroll;
        let top = v.top;
        let t = self.advance(id, top, row);
        let b = &self.cur(id).buf;
        if self.rows_between(id, top, t, row) < row {
            return b.len_bytes();
        }
        let len = b.line_end(t.line) - b.line_start(t.line);
        b.line_start(t.line) + self.layout(id, t.line).byte_at(t.row, col, len)
    }

    /// 画面のどの位置にいるか（モードラインの All / Top / Bot / NN%）
    fn position_label(&self, id: u32) -> String {
        let v = &self.views[&id];
        let b = &self.cur(id).buf;
        let h = v.text_rows();
        let at_top = v.top == Top::default();
        let last_line = b.line_count() - 1;
        let last_line = self.hidden(v.buf).map_or(last_line, |h| h.up(last_line));
        let end = Top { line: last_line, row: self.rows_of(id, last_line) - 1 };
        let at_bottom = self.rows_between(id, v.top, end, h) < h;
        match (at_top, at_bottom) {
            (true, true) => "All".into(),
            (true, false) => "Top".into(),
            (false, true) => "Bot".into(),
            _ => {
                let off = b.line_start(v.top.line);
                format!("{}%", off * 100 / b.len_bytes().max(1))
            }
        }
    }

    /// ビューの画面を作る（行の内容とカーソルの位置）
    pub fn render(&mut self, id: u32) -> Option<(Vec<Row>, (u16, u16))> {
        self.views.get(&id)?;
        self.isearch_sync(id);
        self.replace_sync(id);
        self.replace_preview_sync(id);
        // completion の候補の行（選んでいる候補が見えるように、表示の先頭も直す）
        let v = self.views.get_mut(&id).expect("ある");
        let avail = super::complete::available_rows(v.term.rows as usize);
        let cand_rows = v.mini.as_mut().and_then(|m| m.comp.as_mut()).map_or(0, |c| c.rows(avail));
        let mt = self.metrics(id);
        // ウィンドウごとに本文とモードラインを描いて、画面に並べる（左右に分けたら、間に区切りの線）
        let v = &self.views[&id];
        let area = v.win_area();
        let sel = v.wins.sel;
        let mut out: Vec<Row> = vec![Vec::new(); area.h];
        let mut cursor = (0u16, 0u16);
        let since = v.imgs.clock();
        for (w, r) in v.wins.layout.rects(area) {
            let active = w == sel;
            let v = self.views.get_mut(&id).expect("ある");
            if !active {
                v.swap_with(w);
            }
            v.wins.drawing = Some(r);
            let (rows, c) = self.render_window(id, active);
            let v = self.views.get_mut(&id).expect("ある");
            v.wins.drawing = None;
            if !active {
                v.swap_with(w);
            }
            if active {
                cursor = ((r.x + c.0 as usize) as u16, (r.y + c.1 as usize) as u16);
            }
            let sep = r.x + r.w < area.w;
            for (i, mut row) in rows.into_iter().take(r.h).enumerate() {
                // 右にウィンドウがあれば、幅まで空白で埋めてから区切りの線（右端のウィンドウは埋めない）
                if sep {
                    let rw: usize = row.iter().map(|s| width_of(&s.text, mt)).sum();
                    if rw < r.w {
                        row.push(Span::new(" ".repeat(r.w - rw), style::TEXT));
                    }
                    row.push(Span::new("|", style::MODE_LINE_INACTIVE));
                }
                splice(&mut out[r.y + i], r.x, row, r.w + sep as usize, mt);
            }
        }
        self.views.get_mut(&id).expect("ある").imgs.sweep_terminal(since);
        // 拡張が候補に付ける注記（見えている候補のぶんだけ。§5-1）
        let annots = self.ext_annotations(id, cand_rows);
        let icons = self.cand_icons(id, cand_rows);
        let tcols = self.term_cols_full(id);
        let sig = self.signature_spans(id);
        // エコー領域かミニバッファ
        let v = &self.views[&id];
        let note = match v.isearch.as_ref().and_then(|is| is.note()) {
            Some(n) if v.echo.is_empty() => Some(format!("  [{n}]")),
            None if v.echo.is_empty() => self.replace_note(id).map(|n| format!("  [{n}]")),
            _ => (!v.echo.is_empty()).then(|| format!("  [{}]", v.echo.lines().next().unwrap_or(""))),
        };
        match &v.mini {
            Some(m) => {
                // vertico と同じく、プロンプトの前に「選んでいる番号/候補の数」を出す
                let count = m.comp.as_ref().map_or(String::new(), |c| {
                    let cur = c.sel.map_or("*".to_string(), |s| (s + 1).to_string());
                    format!("{:<6} ", format!("{cur}/{}", c.shown.len()))
                });
                let (prompt, pw) = fit(&(count + &m.prompt), tcols.saturating_sub(1), mt);
                let before = &m.text[..m.cursor];
                let room = tcols.saturating_sub(pw + 1);
                let shown_before = fit_tail(before, room, mt);
                let bw = fit(&shown_before, room, mt).1;
                let (after, aw) = fit(&m.text[m.cursor..], room - bw, mt);
                cursor = ((pw + bw) as u16, (out.len()) as u16);
                let mut row = vec![Span::new(prompt, style::PROMPT), Span::new(shown_before + &after, style::TEXT)];
                if let Some(n) = &note {
                    row.extend(fit_spans(&[(n, style::DIM)], tcols.saturating_sub(pw + bw + aw), mt).0);
                }
                out.push(row);
                if let Some(c) = &m.comp {
                    out.extend(candidate_rows(c, cand_rows, tcols, mt, annots.as_deref(), icons.as_deref()));
                }
            }
            None if v.replace.is_some() && v.echo.is_empty() => {
                let q = v.replace.as_ref().expect("上で確かめた").prompt();
                out.push(fit_spans(&[(q.as_str(), style::PROMPT)], tcols, mt).0);
            }
            None => match &v.isearch {
                Some(is) => {
                    let (prompt, ok, bad) = is.prompt();
                    let mut segs = vec![(prompt.as_str(), style::PROMPT), (ok.as_str(), style::TEXT)];
                    segs.push((bad.as_str(), style::FAIL));
                    if let Some(n) = &note {
                        segs.push((n, style::DIM));
                    }
                    out.push(fit_spans(&segs, tcols, mt).0);
                }
                None => match &sig {
                    // 引数のヒント（エコー領域が空のとき）
                    Some(segs) => {
                        let segs: Vec<(&str, u8)> = segs.iter().map(|(t, st)| (t.as_str(), *st)).collect();
                        out.push(fit_spans(&segs, tcols, mt).0);
                    }
                    None => {
                        let first = v.echo.lines().next().unwrap_or("");
                        out.push(vec![Span::new(fit(first, tcols, mt).0, style::ECHO)]);
                    }
                },
            },
        }
        out.truncate(v.term.rows as usize);
        self.which_key_overlay(id, &mut out, area.h, mt);
        self.menu_overlay(id, &mut out, mt);
        Some((out, cursor))
    }

    /// 描いているウィンドウ（[`super::window::Windows::drawing`]。無ければ選んでいるウィンドウ）の本文と
    /// モードライン。カーソルの位置はウィンドウの中のもの。`active` でなければ、リージョンや検索の一致、
    /// 小窓は出さず、モードラインを暗くする
    fn render_window(&mut self, id: u32, active: bool) -> (Vec<Row>, (u16, u16)) {
        self.header_sync(id, active);
        self.csv_sync(id);
        // 埋め込みの端末にキーを送っている間は、端末の画面をそのまま描く
        let live = self.vterm_live(self.views[&id].buf);
        if live {
            self.vterm_align(id);
        } else {
            if active {
                self.reveal_point(id);
            }
            let p = self.point(id);
            self.recenter_if_needed(id, p);
        }
        let p = self.point(id);
        self.hscroll_sync(id, p);
        // Markdown のプレビューの画像の行（行の文字の後ろに、置き場の文字を置く）
        let (img_direct, img_rows) = self.preview_image_rows(id);
        let img_style = if img_direct { style::IMAGE_DIRECT } else { style::IMAGE };
        let vt_images = if live { self.vterm_image_cells(id) } else { Default::default() };
        let hl = self.highlight_view(id);
        let face_at = |off: usize| {
            hl.as_ref().and_then(|(start, fs)| fs.get(off.checked_sub(*start)?).copied()).unwrap_or(face::NONE)
        };
        let v = &self.views[&id];
        let e = self.cur(id);
        let b = &e.buf;
        let cols = self.cols(id);
        let tcols = self.term_cols(id);
        let mt = self.metrics(id);
        let h = v.text_rows();
        // CSV の列をそろえる
        let csv = self.csv_fmt(v.buf, mt);
        let how = How {
            cols,
            m: mt,
            csv: csv.as_ref(),
            cut: self.truncates(id),
            word: self.wraps_words(id),
            bullets: self.bullets(v.buf),
            full: self.is_vterm(v.buf),
        };
        let hs = v.hscroll;
        // ガター。画面に入りうる行（折り返しが無ければ h 行）の印と blame を先に決める
        let gut = self.gutter(id);
        let gw = gut.width();
        let shown = v.top.line..self.shown_end(id, h);
        // 差分を重ねていれば、印はその差分のもの（git の差分マーカーは出さない）
        let virt = self.virt(v.buf);
        let notes = self.notes(v.buf);
        let marks = if gut.mark || gut.blame { self.mark_lines(v.buf) } else { Vec::new() };
        let mut mark_at: Vec<Option<MarkKind>> = vec![None; shown.len()];
        if gut.mark && virt.is_none() {
            for m in &marks {
                for l in m.lines.start.max(shown.start)..m.lines.end.min(shown.end) {
                    let slot = &mut mark_at[l - shown.start];
                    // 消した印より、加えた・変えた印を先に見せる
                    if slot.is_none() || m.kind != MarkKind::Removed {
                        *slot = Some(m.kind);
                    }
                }
            }
        }
        let blame = if gut.blame { self.blame_lines(v.buf, shown.clone(), &marks) } else { Vec::new() };
        // LSP の診断。ガターの印（行の最初の診断の行に、いちばん重いもの）と、範囲の下線（ヒントは引かない）
        let diags = if e.lsp.is_some() { self.diagnostics(v.buf) } else { Vec::new() };
        let mut diag_at: Vec<Option<u8>> = vec![None; shown.len()];
        let mut under: Vec<(std::ops::Range<usize>, u8)> = Vec::new();
        {
            let (vis_start, vis_end) = (b.line_start(shown.start), b.line_start(shown.end));
            for d in &diags {
                let l = b.line_of(d.range.start);
                if shown.contains(&l) {
                    let slot = &mut diag_at[l - shown.start];
                    *slot = Some(slot.map_or(d.severity, |s| s.min(d.severity)));
                }
                if d.severity <= 3 && d.range.start <= vis_end && d.range.end >= vis_start {
                    // 空の範囲は、その位置の 1 文字に引く
                    let end = if d.range.is_empty() { b.next_char(d.range.start) } else { d.range.end };
                    under.push((d.range.start..end, d.severity));
                }
            }
        }
        // 前の行の blame（同じコミットが続けば出さない）
        let mut prev_blame: Option<Option<Option<crate::git::ObjectId>>> = None;
        let point_line = b.line_of(p);
        let region = (active && e.mark_active && e.mark_set).then(|| {
            let m = b.anchor(Buffer::MARKS, e.mark);
            m.min(p)..m.max(p)
        });
        // 矩形の選択（rectangle-mark-mode）: 行の範囲と、桁の範囲。ポイントの桁は、上下に動いて保っている桁
        // （goal）も見る（短い行を通っても、矩形の幅を保つ。emacs と同じ）
        let rect = region.as_ref().filter(|_| e.rect_mark).map(|_| {
            let m = b.anchor(Buffer::MARKS, e.mark);
            let col = |off: usize| self.column_at(v.buf, off, mt);
            let (pc, mc) = (col(p).max(v.goal.unwrap_or(0)), col(m));
            let (lp, lm) = (b.line_of(p), b.line_of(m));
            (lp.min(lm)..=lp.max(lm), pc.min(mc), pc.max(mc))
        });
        let region = if rect.is_some() { None } else { region };
        // マルチカーソルの、ほかのカーソルとリージョン（見えている範囲の分）
        let (mut more_points, mut more_regions) = (Vec::new(), Vec::new());
        if active && self.has_cursors(id) {
            let vis = b.line_start(shown.start)..b.line_start(shown.end - 1) + b.line(shown.end - 1).len() + 1;
            for (q, m) in self.other_cursors(id) {
                if vis.contains(&q) {
                    more_points.push(q);
                }
                let m = m.unwrap_or(q);
                if m != q && m.min(q) < vis.end && m.max(q) > vis.start {
                    more_regions.push(m.min(q)..m.max(q));
                }
            }
        }
        let (found, lazy) = match (&v.replace, &v.isearch) {
            _ if !active => Default::default(),
            (Some(r), _) => r.highlight(),
            (None, Some(is)) => is.highlight(),
            (None, None) => Default::default(),
        };
        // スニペットのいまの欄
        let field = self.snippet_field(id).filter(|r| active && !r.is_empty());
        // 括弧の対応（選んでいるウィンドウだけ。emacs と同じ）
        let paren = if active { self.paren_hit(id) } else { None };
        let paren_at = |off: usize| match paren {
            Some((p, m)) if off == p => Some(if m.is_some() { style::PAREN_MATCH } else { style::PAREN_MISMATCH }),
            Some((_, Some(m))) if off == m => Some(style::PAREN_MATCH),
            _ => None,
        };
        // 拡張が付けた色（見えている範囲の分）
        let mut ext_faces = e
            .ext_faces
            .as_ref()
            .map(|fs| fs.visible(b, b.line_start(shown.start)..b.line_start(shown.end)))
            .unwrap_or_default();
        // 場所の一覧の、ファイルの見出し
        if let Some(l) = &e.locs {
            ext_faces.extend(l.headings(b, shown.clone()).into_iter().map(|r| (r, face::HEADING, 0, None)));
        }
        let ext_face_at =
            |off: usize| ext_faces.iter().rev().find(|(r, f, ..)| *f != 0 && r.contains(&off)).map(|x| x.1);
        let ext_style_at =
            |off: usize| ext_faces.iter().rev().find(|(r, _, st, _)| *st != 0 && r.contains(&off)).map(|x| x.2);
        let ext_attr_at =
            |off: usize| ext_faces.iter().rev().find(|(r, .., at)| at.is_some() && r.contains(&off)).and_then(|x| x.3);
        // シェルの出力の色
        let term_colors = if e.comint.is_some() {
            self.comint_colors(v.buf, b.line_start(shown.start)..b.line_start(shown.end))
        } else if e.vterm.is_some() && !live {
            self.vterm_colors(v.buf, shown.clone())
        } else {
            Vec::new()
        };
        let term_color_at = |off: usize| term_colors.iter().find(|(r, _)| r.contains(&off)).map(|x| x.1);
        let mut out: Vec<Row> = Vec::with_capacity(v.term.rows as usize);
        let mut cursor = (0u16, 0u16);
        let hidden = self.hidden(v.buf);
        let (mut line, mut row) = (v.top.line, v.top.row);
        let total = b.line_count();
        // ヘッダーライン（中身は、モードラインと一緒に作る）
        if v.header.line {
            out.push(Row::new());
        }
        // 固定の見出し（1 行目）。本文と同じ桁だけ横にずらす
        if let Some(f) = csv.as_ref().filter(|_| v.header.csv) {
            let cs = super::csv::window(&f.cells(&b.line(0), 0, None), hs, cols, mt);
            let w: usize = cs.iter().map(|c| c.width).sum();
            let text: String = cs.iter().map(|c| c.text.as_str()).collect();
            let text = format!("{}{text}{}", " ".repeat(gw), " ".repeat(cols.saturating_sub(w)));
            out.push(vec![Span::with_face(text, style::GUTTER, face::HEADING)]);
        }
        let h = h + out.len();
        if live {
            let (rows, (x, y)) = self.vterm_rows(id, &vt_images);
            cursor = (x, y + out.len() as u16);
            out.extend(rows);
        }
        while out.len() < h {
            if line >= total {
                out.push(vec![]);
                continue;
            }
            let text = b.line(line);
            let start = b.line_start(line);
            let disp = {
                let point = (point_line == line).then(|| p - start);
                let ins = self.replace_inserts(id, line);
                Disp::new(&text, line, line + 1 == total, how, (virt.as_deref(), notes.as_deref()), point, &ins)
            };
            // 置き換えの文字列を読んでいる間の、この行の一致
            let to_replace = self.replace_hits(id, start..start + text.len());
            let lay = &disp.main;
            let added = virt.as_ref().is_some_and(|v| v.is_added(line));
            // 加えた行は、背景に色を付ける（スタイルの番号を変える）
            let plain = if added { style::ADDED_LINE } else { style::TEXT };
            // 行の中の変わった所（重ねた差分と、差分のバッファ）。バイトの範囲（行の先頭から）と、そのスタイル
            let (words, word_style) = match (&virt, &e.diff) {
                _ if !self.global.diff_refine => (Vec::new(), plain),
                (Some(v), _) if added => {
                    let ws = v.words_in(start..start + text.len()).iter();
                    (ws.map(|r| r.start.saturating_sub(start)..r.end - start).collect(), style::ADDED_WORD)
                }
                (_, Some(d)) => (
                    d.words.get(line).cloned().unwrap_or_default(),
                    if d.faces.get(line) == Some(&face::DIFF_REMOVED) {
                        style::REMOVED_WORD
                    } else {
                        style::ADDED_WORD
                    },
                ),
                _ => (Vec::new(), plain),
            };
            // この行の、プレビューと、端末のアプリのリンク
            let from_app;
            let links = match &e.preview {
                _ if !v.settings.hyperlinks => &[],
                Some(p) => p.web_links(start..start + text.len()),
                None if e.vterm.is_some() => {
                    from_app = self.vterm_web_links(v.buf, line);
                    from_app.as_slice()
                }
                None => &[],
            };
            // 矩形の選択の行なら、文字ごとの桁（バイトの位置、始まりの桁）と、行の幅
            let rect_line = rect.as_ref().filter(|(ls, ..)| ls.contains(&line)).map(|(_, l, r)| {
                let mut c = 0;
                let map: Vec<(usize, usize)> = self
                    .line_cells(v.buf, line, mt)
                    .iter()
                    .map(|cell| {
                        let at = (cell.byte, c);
                        c += cell.width;
                        at
                    })
                    .collect();
                (*l, *r, map, c)
            });
            let in_rect = |byte: usize| {
                rect_line.as_ref().is_some_and(|(l, r, map, _)| {
                    let i = map.partition_point(|(b, _)| *b <= byte);
                    i.checked_sub(1).is_some_and(|i| map[i].1 >= *l && map[i].1 < *r)
                })
            };
            let lazy_hits: Vec<std::ops::Range<usize>> =
                lazy.as_ref().map(|pat| pat.find_all_in(&text).collect()).unwrap_or_default();
            // 差分と履歴のバッファは、行ごとに色を付ける
            let line_face = e
                .diff
                .as_ref()
                .map(|d| &d.faces)
                .or(e.log.as_ref().map(|l| &l.faces))
                .and_then(|fs| fs.get(line).copied())
                .unwrap_or(face::NONE);
            if point_line == line {
                let (r, c) = disp.pos_of(p - start);
                if r >= row {
                    cursor = ((gw + c.saturating_sub(hs).min(cols - 1)) as u16, (out.len() + r - row) as u16);
                }
            }
            // この行の blame（前の行と同じコミットなら出さない）
            let blame_cell = gut.blame.then(|| {
                let c = blame.get(line - shown.start).cloned().flatten();
                let id = c.as_ref().map(|c| c.as_ref().map(|c| c.id));
                let same = prev_blame == Some(id);
                prev_blame = Some(id);
                match (same, blame.is_empty()) {
                    (false, false) => vc::blame_cell(c.as_ref().map(Option::as_ref)),
                    _ => (" ".repeat(BLAME_WIDTH), face::NONE),
                }
            });
            let diag = diag_at.get(line - shown.start).copied().flatten();
            let mark = match &virt {
                Some(_) => added.then_some(MarkKind::Added),
                None => mark_at.get(line - shown.start).copied().flatten(),
            };
            for ro in disp.row_list().into_iter().skip(row) {
                if out.len() >= h {
                    break;
                }
                let r = match ro {
                    RowOf::Main(r) => r,
                    RowOf::Virt(vl, vr) => {
                        out.push(virt_row(vl, vr, gut, cols, how.cut.then_some(hs), mt, self.global.diff_refine));
                        continue;
                    }
                    RowOf::Note(nl, n, nr) => {
                        out.push(note_row(nl, n, nr, gw, cols));
                        continue;
                    }
                };
                let range = &lay.rows[r];
                let mut spans: Vec<Span> = Vec::new();
                if gw > 0 {
                    // 折り返した 2 行目からは空ける
                    let first = r == 0;
                    if let Some((text, f)) = &blame_cell {
                        let text = if first { text.clone() } else { " ".repeat(BLAME_WIDTH) };
                        spans.push(Span::with_face(text, style::GUTTER, *f));
                    }
                    if let Some(d) = gut.numbers {
                        let text = if first { format!("{:>d$} ", line + 1) } else { " ".repeat(d + 1) };
                        let st = if line == point_line { style::GUTTER_CURRENT } else { style::GUTTER_NUMBER };
                        spans.push(Span::new(text, st));
                    }
                    if gut.diag {
                        let (g, f) = match diag.filter(|_| first) {
                            Some(sev) => super::lsp::severity_glyph(sev),
                            None => (" ", face::NONE),
                        };
                        spans.push(Span::with_face(format!("{g} "), style::GUTTER, f));
                    }
                    if gut.mark {
                        let (g, f) = match mark.filter(|_| first) {
                            Some(k) => vc::mark_glyph(k),
                            None => (" ", face::NONE),
                        };
                        spans.push(Span::with_face(format!("{g} "), style::GUTTER, f));
                    }
                }
                // `u` は端末のリンク（OSC 8）の行き先
                let mut push_link = |text: &str, st: u8, f: u8, a: Option<Attr>, u: Option<&str>| match spans.last_mut()
                {
                    Some(s) if s.style == st && s.face == f && s.attr == a && s.link.as_deref() == u => {
                        s.text.push_str(text)
                    }
                    _ => spans.push(Span { attr: a, link: u.map(str::to_string), ..Span::with_face(text, st, f) }),
                };
                // 折り返さないなら、見えている桁だけ
                let cut = how.cut.then(|| super::csv::window(&lay.cells, hs, cols, mt));
                let shown_cells = cut.as_deref().unwrap_or(&lay.cells[range.clone()]);
                for c in shown_cells {
                    let off = start + c.byte;
                    let st = if c.ins {
                        style::ADDED_WORD
                    } else if more_points.contains(&off) {
                        style::CURSOR
                    } else if found.as_ref().is_some_and(|rg| rg.contains(&off)) {
                        style::MATCH
                    } else if to_replace.iter().any(|rg| rg.contains(&off)) {
                        style::LAZY
                    } else if let Some(st) = paren_at(off) {
                        st
                    } else if region.iter().chain(&more_regions).any(|rg| rg.contains(&off)) || in_rect(c.byte) {
                        style::REGION
                    } else if field.as_ref().is_some_and(|rg| rg.contains(&off)) {
                        style::SNIPPET_FIELD
                    } else if lazy_hits.iter().any(|rg| rg.contains(&c.byte)) {
                        style::LAZY
                    } else if c.dim {
                        style::DIM
                    } else if let Some(sev) = under.iter().filter(|(r, _)| r.contains(&off)).map(|(_, s)| *s).min() {
                        match sev {
                            1 => style::UNDERLINE_ERROR,
                            2 => style::UNDERLINE_WARNING,
                            _ => style::UNDERLINE_INFO,
                        }
                    } else if let Some(st) = ext_style_at(off) {
                        st
                    } else if words.iter().any(|w| w.contains(&c.byte)) {
                        word_style
                    } else {
                        plain
                    };
                    let f = match face_at(off) {
                        _ if c.dim || c.ins => face::NONE,
                        // 拡張の色は構文の色に勝つ（emacs のオーバーレイと同じ）
                        _ if ext_face_at(off).is_some() => ext_face_at(off).expect("上で確かめた"),
                        face::NONE => line_face,
                        f => f,
                    };
                    // シェルの出力の色と、拡張が直に決めた色は、ふだんの文字の所にだけ付ける（リージョンや一致の
                    // 色を消さない）
                    let a = if st == plain || st == word_style {
                        ext_attr_at(off).or_else(|| term_color_at(off))
                    } else {
                        None
                    };
                    let u = links.iter().find(|(r, _)| r.contains(&off)).map(|(_, u)| u.as_str());
                    push_link(&c.text, st, f, a, u);
                }
                let mut push = |text: &str, st: u8, f: u8| push_link(text, st, f, None, None);
                let mut w: usize = shown_cells.iter().map(|c| c.width).sum();
                // 行末のカーソル（折り返さずに、行末が見えていなければ出さない）
                let eol = r + 1 == lay.rows.len() && more_points.contains(&(start + text.len()));
                if eol && w < cols && (!how.cut || hs + w >= lay.cells.iter().map(|c| c.width).sum()) {
                    push(" ", style::CURSOR, face::NONE);
                    w += 1;
                }
                // 下を畳んでいる見出しの行
                if r + 1 == lay.rows.len() && w < cols && hidden.as_ref().is_some_and(|h| h.is_header(line)) {
                    push("…", style::DIM, face::NONE);
                    w += width_of("…", mt);
                }
                if r + 1 < lay.rows.len() && (how.full || how.word) {
                    // 続きは次の行（端末と、単語の切れ目での折り返しでは、印は出さない）
                    if added {
                        push(&" ".repeat(cols.saturating_sub(w)), plain, face::NONE);
                    }
                } else if r + 1 < lay.rows.len() {
                    push(&" ".repeat(cols - 1 - w.min(cols - 1)), plain, face::NONE);
                    push("\\", style::DIM, face::NONE);
                } else if let Some((left, right, _, end)) = rect_line.as_ref().filter(|x| x.3 < x.1) {
                    // 矩形が行の後ろまで伸びていれば、その分も色を付ける（行の幅に収まる分だけ）
                    let room = cols.saturating_sub(1 + w);
                    let end = (*end).max(hs);
                    let gap = left.saturating_sub(end).min(room);
                    push(&" ".repeat(gap), plain, face::NONE);
                    let fill = right.saturating_sub(end.max(*left)).min(room - gap);
                    push(&" ".repeat(fill), style::REGION, face::NONE);
                } else if added {
                    // 色を行の右端まで伸ばす
                    push(&" ".repeat(cols.saturating_sub(w)), plain, face::NONE);
                }
                // 画像の置き場の文字（ウィンドウに収まる桁だけ。横に送っていれば、見えている桁から）
                for im in img_rows.get(&line).filter(|_| r == 0).into_iter().flatten() {
                    let left = if how.cut { hs } else { 0 };
                    let (x, skip) = (im.col.saturating_sub(left), left.saturating_sub(im.col));
                    let n = im.cols.saturating_sub(skip).min(cols.saturating_sub(x));
                    if n > 0 {
                        let cells = syake_protocol::image::placeholder_cells(im.row, skip, n);
                        splice(&mut spans, x, vec![Span::with_face(cells, img_style, im.slot)], n, mt);
                    }
                }
                out.push(spans);
            }
            line = hidden.as_ref().map_or(line + 1, |h| h.down(line + 1));
            row = 0;
        }
        let mut popup_at = None;
        // 補完の小窓。ポイントの下（余地が無ければ上）に、候補の文字を絞り込む文字の始まりにそろえて重ねる
        // （小窓の左端の 1 桁は空けるので、その分だけ左から）
        if active {
            let (cx, cy) = (cursor.0 as usize, cursor.1 as usize);
            let (below, above) = (h.saturating_sub(cy + 1), cy - v.header_rows().min(cy));
            let pv = self.capf_view(id, tcols.saturating_sub(gw), below.max(above), mt);
            let is_capf = pv.is_some();
            // 説明の小窓（C-h .）はポイントの桁から
            let pv = pv.or_else(|| self.hover_view(id, tcols.saturating_sub(gw), below.max(above), mt));
            if let Some(pv) = pv {
                let n = pv.rows.len();
                let y0 = if n <= below { cy + 1 } else { cy - n };
                let x0 = cx.saturating_sub(pv.query_width + 1).max(gw).min(tcols.saturating_sub(pv.width));
                if is_capf {
                    let r = v.win_rect();
                    popup_at = Some((Rect { x: r.x + x0, y: r.y + y0, w: pv.width, h: n }, pv.top));
                }
                for (i, r) in pv.rows.into_iter().enumerate() {
                    if let Some(row) = out.get_mut(y0 + i) {
                        splice(row, x0, r, pv.width, mt);
                    }
                }
            }
        }
        if active {
            self.views.get_mut(&id).expect("ある").popup_at = popup_at;
        }
        // ヘッダーライン（出すことは、描く前に決めてある）
        if self.views[&id].header.line {
            let info = self.mode_line_info(id, active);
            out[0] = self.ext_header_line(id, info, mt).map(|l| l.row).unwrap_or_default();
        }
        // モードライン。拡張のもの（set-mode-line!）が無ければ、組み込みのもの
        let info = self.mode_line_info(id, active);
        let default = info.default.clone();
        match self.ext_mode_line(id, info, mt) {
            Some(l) => out.push(l.row),
            None => {
                let (mut mode, w) = fit(&(default + " "), tcols, mt);
                mode.push_str(&"-".repeat(tcols.saturating_sub(w)));
                out.push(vec![Span::new(mode, if active { style::MODE_LINE } else { style::MODE_LINE_INACTIVE })]);
            }
        }
        (out, cursor)
    }

    /// モードラインとヘッダーラインに出す要素
    fn mode_line_info(&mut self, id: u32, active: bool) -> super::ext::ModeLineInfo {
        let (project, place) = (self.project_name(id), self.file_place(id));
        let p = self.point(id);
        let e = self.cur(id);
        let modified = e.buf.is_modified() && (e.file.is_some() || e.name == super::SCRATCH);
        let state = match (e.read_only, modified) {
            (false, false) => "--",
            (false, true) => "**",
            (true, false) => "%%",
            (true, true) => "%*",
        };
        let flags = match &e.file {
            Some(f) if f.conflict.is_some() => tr!(" [Conflicts with outside changes]"),
            Some(f) if f.missing => tr!(" [Deleted from disk]"),
            Some(_) if e.unreviewed_external => tr!(" [Outside changes not reviewed]"),
            // プロジェクトの設定に、信頼していないので外した設定がある
            Some(_) if !self.config.untrusted.is_empty() || self.ext.untrusted.is_some() => {
                tr!(" [Untrusted settings]")
            }
            _ => match &e.diff {
                Some(d) if !self.bufs.contains_key(&d.source) => tr!(" [Original buffer is gone]"),
                Some(d) if self.diff_is_stale(d) => tr!(" [Outdated; g refreshes]"),
                _ => String::new(),
            },
        };
        let format = e.file.as_ref().map(|f| f.format.label()).map(|l| format!("  [{l}]")).unwrap_or_default();
        let (line, col) = self.line_col(id, p);
        // モードの名前（言語か拡張のモード。そのバッファだけ変えてあれば、それ）
        let csv_label = self.csv_label(id);
        let mode_label = self.ext.buffer_label(e, e.ext_label.as_deref()).or(csv_label.as_deref());
        let minor_modes = self.ext.minor_labels(e);
        let cursors = Some(self.cursor_count(id)).filter(|n| active && *n > 1);
        let lang = match (mode_label, &minor_modes) {
            (None, None) => String::new(),
            (l, m) => format!("  ({})", [l, m.as_deref()].into_iter().flatten().collect::<Vec<_>>().join(" ")),
        };
        let position = self.position_label(id);
        // プロジェクトの名前は、emacs の project-mode-line と同じく後ろに
        let proj = project.as_deref().map(|p| format!("  {p}")).unwrap_or_default();
        // git のブランチは位置の後ろに、時刻は終わりに（emacs の vc-mode と display-time と同じ所）
        let set = &self.views[&id].settings;
        let git = self.git_status(e.id);
        let vc = git.as_ref().filter(|_| set.mode_line_branch);
        let vc =
            vc.map(|(b, a, c, d)| format!("  Git{}{b}", if a + c + d > 0 { ':' } else { '-' })).unwrap_or_default();
        let function = e.syntax.as_ref().filter(|_| set.mode_line_function).and_then(|s| s.place_name(p, &e.buf));
        let time = Some(&set.mode_line_time).filter(|f| !f.is_empty()).and_then(|f| crate::config::clock_text(f).ok());
        let clock = time.as_deref().map(|t| format!("  {t}")).unwrap_or_default();
        let flags_command = match &e.file {
            Some(f) if f.conflict.is_some() => "resolve-external-conflict",
            Some(f) if f.missing => "",
            Some(_) if e.unreviewed_external => "diff-since-reviewed",
            Some(_) => "trust-project",
            None => "",
        };
        // 部品と、押したときに動かすコマンド（無ければ空）
        let parts: [(&str, &str); 18] = [
            ("-:", ""),
            (state, if modified && e.file.is_some() { "diff-buffer-with-file" } else { "" }),
            ("-  ", ""),
            (&e.name, "switch-to-buffer"),
            (&flags, flags_command),
            ("   ", ""),
            (&format!("{position}  L{} C{col}", line + 1), "goto-line"),
            (&vc, "vc-diff"),
            (&lang, "describe-mode"),
            (&function.as_deref().map(|f| format!("  [{f}]")).unwrap_or_default(), ""),
            (&self.lsp_label(e.id).unwrap_or_default(), "flymake-show-buffer-diagnostics"),
            (&self.overlay_label(e.id).unwrap_or_default(), "diff-overlay-mode"),
            (&cursors.map(|n| format!("  mc:{n}")).unwrap_or_default(), ""),
            (&self.comint_label(e.id).or_else(|| self.vterm_label(e.id)).unwrap_or_default(), ""),
            (&format, "revert-buffer-with-coding-system"),
            (&proj, "project-search"),
            (&clock, "calendar"),
            (" ", ""),
        ];
        let mut mode = String::new();
        let mut clicks = Vec::new();
        for (text, command) in parts {
            // 前の空白は、部品に含めない
            let from = mode.len() + (text.len() - text.trim_start().len());
            mode.push_str(text);
            if !command.is_empty() && from < mode.len() {
                clicks.push((from..mode.len(), command));
            }
        }
        let strip = |s: String| {
            let t = s.trim_start().trim_start_matches(['[', '(']).trim_end_matches([']', ')']).to_string();
            (!t.is_empty()).then_some(t)
        };
        let bid = e.id;
        let (errors, warnings) = match e.lsp {
            Some(_) => {
                let ds = self.diagnostics(bid);
                let count = |sev: u8| ds.iter().filter(|d| d.severity == sev).count();
                (Some(count(1)), Some(count(2)))
            }
            None => (None, None),
        };
        super::ext::ModeLineInfo {
            state,
            modified,
            read_only: e.read_only,
            buffer_name: e.name.clone(),
            flags: strip(flags.to_string()),
            position,
            line: line + 1,
            column: col,
            coding: e.file.as_ref().map(|f| f.format.label().to_string()),
            mode: mode_label.map(str::to_string),
            minor_modes: minor_modes.clone(),
            function: function.clone(),
            lsp: self.lsp_label(bid).and_then(strip),
            lsp_name: self.lsp_server_name(bid),
            errors,
            warnings,
            overlay: self.overlay_label(bid).and_then(strip),
            shell: self.comint_label(bid).or_else(|| self.vterm_label(bid)).and_then(strip),
            git,
            project: project.clone(),
            place,
            cursors,
            active,
            width: self.term_cols(id),
            time,
            default: mode.trim_end().to_string(),
            clicks,
        }
    }

    /// ポイントのあるウィンドウの、モードライン（`header` ならヘッダーライン）の `col` 桁目を押したときに動かす
    /// コマンド
    pub(super) fn line_command(&mut self, id: u32, header: bool, col: usize) -> Option<String> {
        let (info, m) = (self.mode_line_info(id, true), self.metrics(id));
        let (default, clicks) = (info.default.clone(), info.clicks.clone());
        let ext = if header { self.ext_header_line(id, info, m) } else { self.ext_mode_line(id, info, m) };
        match ext {
            Some(l) => l.clicks.into_iter().find(|(r, _)| r.contains(&col)).map(|(_, c)| c),
            None if header => None,
            None => {
                let at = |i: usize| width_of(&default[..i.min(default.len())], m);
                clicks.into_iter().find(|(r, _)| (at(r.start)..at(r.end)).contains(&col)).map(|(_, c)| c.to_string())
            }
        }
    }

    /// ヘッダーラインを出すかを決める（本文の行の数が変わるので、描く前に）
    fn header_sync(&mut self, id: u32, active: bool) {
        let v = &self.views[&id];
        let on = self.ext.has_header_line(v.buf) && v.win_rect().h >= super::window::MIN_HEADER_ROWS && {
            let (info, m) = (self.mode_line_info(id, active), self.metrics(id));
            self.ext_header_line(id, info, m).is_some()
        };
        self.views.get_mut(&id).expect("ある").header.line = on;
    }

    /// モードラインの時刻が変わる時刻（時刻を出しているビューが無ければ None）
    pub fn clock_tick(&self, now: std::time::Instant) -> Option<std::time::Instant> {
        let formats = self.views.values().map(|v| &v.settings.mode_line_time);
        let secs = formats.filter(|f| !f.is_empty()).map(|f| has_seconds(f)).max()?;
        let t = jiff::ZonedDateTime::now();
        let ms = i64::from(t.second()) * 1000 + i64::from(t.millisecond());
        let left = if secs { 1000 - ms % 1000 } else { 60_000 - ms };
        Some(now + std::time::Duration::from_millis(left.max(0) as u64 + 5))
    }

    /// 前回からの差分のフレームを作る。変化が無ければ None
    pub fn frame(&mut self, id: u32) -> Option<Frame> {
        let (rows, cursor) = self.render(id)?;
        let hint = self.vterm_frame(id);
        let v = self.views.get_mut(&id)?;
        let (full, changed) = match &v.last {
            None => (true, rows.iter().enumerate().map(|(y, r)| (y as u16, r.clone())).collect::<Vec<_>>()),
            Some(old) => (false, diff_rows(old, &rows)),
        };
        if !full && changed.is_empty() && v.ack == v.sent_ack && v.last_cursor == Some(cursor) && v.last_hint == hint {
            return None;
        }
        v.last = Some(rows);
        v.sent_ack = v.ack;
        v.last_cursor = Some(cursor);
        v.last_hint = hint;
        Some(Frame { ack: v.ack, full, cursor, look: hint.0, keys: hint.1, rows: changed })
    }

    /// 表示の先頭（テスト用）
    #[cfg(test)]
    pub(super) fn top(&self, id: u32) -> Top {
        self.views[&id].top
    }
}

/// 時刻の書式が、秒を含むか
fn has_seconds(format: &str) -> bool {
    let mut cs = format.chars();
    while let Some(c) = cs.next() {
        if c == '%' {
            // 飾り（`%-S`、`%03f`）を飛ばした、指定の文字
            let d = cs.by_ref().find(|c| !matches!(c, '-' | '_' | '^' | '#' | '.' | ':' | '0'..='9'));
            if d.is_some_and(|d| "SsTcXrfN".contains(d)) {
                return true;
            }
        }
    }
    false
}

/// 注記の字下げ（狭い画面では、文が読める幅を残す）
fn note_indent(n: &Note, cols: usize) -> usize {
    n.indent.min(cols / 2)
}

/// 注記の画面の行 `r`（ガターは空ける）
fn note_row(lay: &Layout, n: &Note, r: usize, gw: usize, cols: usize) -> Row {
    let mut spans: Vec<Span> = Vec::new();
    if gw > 0 {
        spans.push(Span::new(" ".repeat(gw), style::GUTTER));
    }
    let shown = &lay.cells[lay.rows[r].clone()];
    let indent = note_indent(n, cols);
    let w = indent + shown.iter().map(|c| c.width).sum::<usize>();
    let (face, st, attr) = n.look;
    let st = if st == 0 { style::TEXT } else { st };
    spans.push(Span::new(" ".repeat(indent), style::TEXT));
    let text: String = shown.iter().map(|c| c.text.as_str()).collect();
    spans.push(Span { attr, ..Span::with_face(text, st, face) });
    spans.push(Span::new(" ".repeat(cols.saturating_sub(w)), style::TEXT));
    spans
}

/// 挟んだ行（消した行）の画面の行 `r`。ガターは印の列に `-` だけを出し、背景に色を付ける
fn virt_row(
    lay: &Layout,
    r: usize,
    gut: Gutter,
    cols: usize,
    hscroll: Option<usize>,
    mt: Metrics,
    refine: bool,
) -> Row {
    let mut spans: Vec<Span> = Vec::new();
    let blank = gut.width() - if gut.mark { 2 } else { 0 };
    if blank > 0 {
        spans.push(Span::new(" ".repeat(blank), style::GUTTER));
    }
    if gut.mark {
        let g = if r == 0 { "- " } else { "  " };
        spans.push(Span::with_face(g, style::GUTTER, face::DIFF_REMOVED));
    }
    let is_word = |c: &Cell| refine && lay.words.iter().any(|w| w.contains(&c.byte));
    let cut = hscroll.map(|hs| super::csv::window(&lay.cells, hs, cols, mt));
    let shown = cut.as_deref().unwrap_or(&lay.cells[lay.rows[r].clone()]);
    let w: usize = shown.iter().map(|c| c.width).sum();
    for part in shown.chunk_by(|a, b| is_word(a) == is_word(b)) {
        let st = if is_word(&part[0]) { style::REMOVED_WORD } else { style::REMOVED_LINE };
        let text: String = part.iter().map(|c| c.text.as_str()).collect();
        spans.push(Span::with_face(text, st, face::DIFF_REMOVED));
    }
    if r + 1 < lay.rows.len() && lay.mark {
        spans.push(Span::new(" ".repeat(cols - 1 - w.min(cols - 1)), style::REMOVED_LINE));
        spans.push(Span::new("\\", style::DIM));
    } else {
        spans.push(Span::new(" ".repeat(cols.saturating_sub(w)), style::REMOVED_LINE));
    }
    spans
}

impl Editor {
    /// 見えている候補のアイコン（ファイルは種類ごと、バッファはその中身、ほかはカテゴリごと。§5-20）。
    /// 端末の設定で出さないか、そのカテゴリにアイコンが無ければ None
    fn cand_icons(&self, id: u32, rows: usize) -> Option<Vec<Option<Icon>>> {
        use super::complete::Source;
        let icons = self.view_icons(id)?;
        let m = self.views.get(&id)?.mini.as_ref()?;
        let super::minibuf::Kind::Read(r) = &m.kind else { return None };
        let c = m.comp.as_ref()?;
        let shown = (c.scroll..(c.scroll + rows).min(c.shown.len())).map(|i| c.cand(i));
        Some(match c.source {
            Source::Files => {
                shown.map(|x| if x.is_dir { icons.directory(&x.text) } else { icons.file(&x.text) }.cloned()).collect()
            }
            Source::Buffers => {
                shown.map(|x| self.buffer_by_name(&x.text).and_then(|b| self.buffer_icon(icons, b))).collect()
            }
            _ if matches!(r, super::minibuf::Read::RecentFile(_)) => {
                shown.map(|x| icons.file(&x.text).cloned()).collect()
            }
            _ => {
                let i = icons.kind(r.category())?;
                shown.map(|_| Some(i.clone())).collect()
            }
        })
    }
}

/// completion の候補の行。候補の右に説明を薄く出す（名前の幅をそろえる）
fn candidate_rows(
    c: &super::complete::Comp,
    h: usize,
    cols: usize,
    mt: Metrics,
    annots: Option<&[String]>,
    icons: Option<&[Option<Icon>]>,
) -> Vec<Row> {
    let range = c.scroll..(c.scroll + h).min(c.shown.len());
    let name = |i: usize| {
        let cand = c.cand(i);
        if cand.is_dir { format!("{}/", cand.text) } else { cand.text.clone() }
    };
    // 拡張の注記（set-annotation-function!）があれば、組み込みの注記の代わりに出す
    let annot = |i: usize| match annots.and_then(|a| a.get(i - c.scroll)) {
        Some(a) => a.clone(),
        None => c.cand(i).annot.clone(),
    };
    let name_w = range.clone().map(|i| width_of(&name(i), mt)).max().unwrap_or(0).min(cols / 2);
    let mut rows = Vec::with_capacity(h);
    for i in c.scroll..c.scroll + h {
        if i >= c.shown.len() {
            rows.push(vec![]);
            continue;
        }
        let cand = c.cand(i);
        let selected = c.sel == Some(i);
        let (plain, hit) =
            if selected { (style::SELECTED, style::SELECTED_MATCH) } else { (style::TEXT, style::CAND_MATCH) };
        let hits = &c.shown[i].1;
        let mut segs: Vec<(String, u8)> = Vec::new();
        for (b, ch) in cand.text.char_indices() {
            let st = if hits.iter().any(|r| r.contains(&b)) { hit } else { plain };
            match segs.last_mut() {
                Some((t, s)) if *s == st => t.push(ch),
                _ => segs.push((ch.to_string(), st)),
            }
        }
        if cand.is_dir {
            segs.push(("/".into(), plain));
        }
        let a = annot(i);
        if !a.is_empty() {
            let pad = name_w.saturating_sub(width_of(&name(i), mt)) + 2;
            segs.push((" ".repeat(pad), plain));
            segs.push((a, if selected { style::SELECTED } else { style::DIM }));
        }
        // アイコンの列（無い候補も、名前の始まりをそろえる）
        let mut row: Row = Vec::new();
        let mut iw = 0;
        if let Some(icons) = icons {
            let icon = icons.get(i - c.scroll).and_then(Option::as_ref);
            let glyph = icon.map_or(" ", |x| x.glyph.as_str());
            iw = width_of(glyph, mt) + 1;
            let attr = icon.and_then(|x| x.color).map(|c| Attr { fg: Some(c), ..Attr::default() });
            row.push(Span { attr, ..Span::new(glyph, plain) });
            row.push(Span::new(" ", plain));
        }
        let refs: Vec<(&str, u8)> = segs.iter().map(|(t, s)| (t.as_str(), *s)).collect();
        let (rest, w) = fit_spans(&refs, cols.saturating_sub(iw), mt);
        let w = w + iw;
        row.extend(rest);
        if selected && w < cols {
            row.push(Span::new(" ".repeat(cols - w), style::SELECTED));
        }
        rows.push(row);
    }
    rows
}

fn diff_rows(old: &[Row], new: &[Row]) -> Vec<(u16, Row)> {
    new.iter().enumerate().filter(|(y, r)| old.get(*y) != Some(*r)).map(|(y, r)| (y as u16, r.clone())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const M: Metrics = Metrics { tab: 8, cjk: false };

    #[test]
    fn 行に小窓を重ねる() {
        let text = |r: &Row| r.iter().map(|s| s.text.as_str()).collect::<String>();
        let ins = || vec![Span::new("[ab]", style::POPUP)];
        // 幅の広い文字が境目にかかれば、空白にする
        let mut r: Row = vec![Span::new("日本語です", style::TEXT)];
        splice(&mut r, 3, ins(), 4, M);
        assert_eq!(text(&r), "日 [ab] す");
        assert_eq!(r.iter().map(|s| s.style).collect::<Vec<_>>(), [style::TEXT, style::POPUP, style::TEXT]);
        // 行が短ければ空白で埋める
        let mut r: Row = vec![Span::new("ab", style::TEXT)];
        splice(&mut r, 4, ins(), 4, M);
        assert_eq!(text(&r), "ab  [ab]");
        let mut r: Row = Vec::new();
        splice(&mut r, 0, ins(), 4, M);
        assert_eq!(text(&r), "[ab]");
        // 色の違うスパンをまたぐ
        let mut r: Row = vec![Span::new("abc", style::DIM), Span::new("defgh", style::REGION)];
        splice(&mut r, 2, ins(), 4, M);
        assert_eq!(text(&r), "ab[ab]gh");
        assert_eq!(r.iter().map(|s| s.style).collect::<Vec<_>>(), [style::DIM, style::POPUP, style::REGION]);
    }

    #[test]
    fn タブと全角と制御文字() {
        assert_eq!(fit("a\tb", 20, M), ("a       b".into(), 9));
        assert_eq!(fit("日本語", 5, M), ("日本".into(), 4));
        assert_eq!(fit("a\rb", 10, M), ("a^Mb".into(), 4));
        assert_eq!(width_of("a\t", M), 8);
        assert_eq!(byte_at_col(&cells("a\tb", M), 3, 3), 1, "タブの途中はタブの位置");
        assert_eq!(byte_at_col(&cells("日本", M), 1, 6), 0);
        assert_eq!(byte_at_col(&cells("日本", M), 2, 6), 3);
        assert_eq!(fit_tail("abcdef", 3, M), "def");
        // タブの幅と、幅が曖昧な文字（設定）
        let m4 = Metrics { tab: 4, cjk: true };
        assert_eq!(width_of("a\t", m4), 4);
        assert_eq!(fit("○x", 10, M), ("○x".into(), 2));
        assert_eq!(fit("○x", 10, m4), ("○x".into(), 3));
    }

    #[test]
    fn 折り返し() {
        // 10 桁の端末では、テキストに 9 桁を使う
        let l = Layout::new("0123456789abcdefghij", 10, M, false);
        assert_eq!(l.rows, vec![0..9, 9..18, 18..20]);
        assert_eq!(l.pos_of(9), (1, 0));
        assert_eq!(l.pos_of(20), (2, 2));
        assert_eq!(l.byte_at(1, 3, 20), 12);
        // 全角が右端に入らなければ、次の行へ
        let l = Layout::new("12345678日", 10, M, false);
        assert_eq!(l.rows, vec![0..8, 8..9]);
        // ちょうど収まる行は折り返さない
        assert_eq!(Layout::new("123456789", 10, M, false).rows.len(), 1);
        assert_eq!(Layout::new("", 10, M, false).rows, vec![0..0]);
        // 単語の切れ目で
        let rows = |s: &str| {
            let l = Layout::new(s, 11, M, true);
            let text =
                |r: &std::ops::Range<usize>| l.cells[r.clone()].iter().map(|c| c.text.as_str()).collect::<String>();
            l.rows.iter().map(text).collect::<Vec<_>>()
        };
        assert_eq!(rows("the quick brown fox"), ["the quick ", "brown fox"]);
        assert_eq!(rows("0123456789 abc"), ["0123456789 ", "abc"], "区切りの空白は、右端の 1 桁に出てよい");
        assert_eq!(rows("ab 0123456789xyz"), ["ab ", "0123456789", "xyz"], "幅に収まらない語は、文字で切る");
        assert_eq!(rows("日本語の文章、です"), ["日本語の文", "章、です"]);
        assert_eq!(rows("日本語の文、です"), ["日本語の", "文、です"], "禁則");
        assert_eq!(rows("ab 日本語のab"), ["ab 日本語", "のab"]);
        assert_eq!(rows("a          b"), ["a          ", "b"]);
        assert_eq!(rows(""), [""]);
    }
}
