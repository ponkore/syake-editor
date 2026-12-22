//! CSV / TSV の列をそろえて見せる（§5-22。emacs の csv-align-mode と csv-header-line に当たる）。
//!
//! - **見た目だけ**をそろえる。バッファの中身は変えない。区切りの文字を「右の空白と区切りの線」として描くことで、
//!   次の列の始まりをそろえる（[`Fmt::cells`]）。カーソル、マウス、上下の移動、矩形の桁も、そろえた後の桁で数える
//! - 長い項目は `csv.max_width` で切って `…` を出す（最後の列は切らない）。ポイントが隠れた所に入ったら、その項目
//!   だけを全部見せる
//! - 折り返さない。右にはみ出した分は、ポイントに合わせて横にスクロールする（[`super::render`]）
//! - 列の幅は、先頭の [`SCAN_LIMIT`] バイトを見て決める。それより後ろの行は、画面に出たときに幅を広げる。編集したら
//!   見直すが、[`RESCAN_LIMIT`] を超えるバッファでは打つたびに待たせないよう、画面に出ている行で広げるだけにする
//!   （狭めるのは、列をそろえ直したとき）
//! - 引用符の中の区切りは分けない。引用符の中の改行（続きの行）は、始まりの項目の列の続きとして扱う。閉じていない
//!   引用符のために後ろがすべて続きにならないよう、[`QUOTE_LINES`] 行のうちに閉じなければ、ただの文字とみなす

use std::collections::HashMap;
use std::ops::Range;
use std::path::Path;

use syake_buffer::{Buffer, Version};

use super::Editor;
use super::render::{Cell, Metrics, cells, width_of};

/// 列の幅を決めるために見るバイト数（先頭から）
const SCAN_LIMIT: usize = 4 << 20;
/// 編集のたびに列の幅を見直す、バッファの大きさの上限
const RESCAN_LIMIT: usize = 256 << 10;
/// 引用符の中の改行を、何行先まで追うか
const QUOTE_LINES: usize = 100;
/// 固定の見出しを出す、ウィンドウの高さの下限（モードラインを含む）
const MIN_HEADER_ROWS: usize = 5;
/// 推測する区切りの候補（同じ数なら先のもの）
const SEPARATORS: [char; 4] = [',', '\t', ';', '|'];

/// バッファの、CSV / TSV としての状態
#[derive(Debug)]
pub(super) struct Csv {
    /// モードラインに出す名前
    pub label: &'static str,
    /// ファイルの名前から決めたもの（false なら、拡張から付けたもの）
    by_name: bool,
    /// 区切りの文字。None なら、描くときに 1 行目から推測する
    pub sep: Option<char>,
    pub align: bool,
    /// 1 行目を、ウィンドウの上に固定して出す
    pub header: bool,
    /// 列の幅（端末ごとに文字の幅の決め方が違うので、決め方ごと）
    caches: Vec<(Metrics, Cache)>,
}

#[derive(Debug)]
struct Cache {
    version: Version,
    /// 見たときの行の数（続きの行の番号がずれたかを知る）
    lines: usize,
    /// 列ごとの、いちばん長い項目の幅
    widths: Vec<usize>,
    /// 引用符の中から始まる行と、その列
    cont: HashMap<usize, usize>,
}

/// ファイルの名前から決まる名前と区切り（.csv の区切りは、中身から推測する）
fn by_path(path: &Path) -> Option<(&'static str, Option<char>)> {
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "csv" => Some(("CSV", None)),
        "tsv" | "tab" => Some(("TSV", Some('\t'))),
        _ => None,
    }
}

/// 引用符の中から始まる文字列の、引用符の終わりの後ろ（終わらなければ None）
fn quote_end(s: &str) -> Option<usize> {
    let b = s.as_bytes();
    let mut i = 0;
    while let Some(n) = b[i..].iter().position(|c| *c == b'"') {
        i += n + 1;
        if b.get(i) != Some(&b'"') {
            return Some(i);
        }
        // "" は引用符の文字
        i += 1;
    }
    None
}

/// 行を項目に分ける（区切りは含まない範囲）。`inside` なら引用符の中から始まる。`open_ok` は、行の終わりまで
/// 閉じない引用符を、次の行へ続くものとみなすか（そうでなければ、ただの文字とみなす）
pub(super) fn split(text: &str, sep: char, inside: bool, open_ok: bool) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut start = 0;
    loop {
        let quoted = if start == 0 && inside {
            Some(quote_end(text))
        } else {
            text[start..].starts_with('"').then(|| quote_end(&text[start + 1..]).map(|n| n + 1))
        };
        let from = match quoted {
            Some(Some(n)) => start + n,
            Some(None) if open_ok || (start == 0 && inside) => text.len(),
            _ => start,
        };
        match text[from..].find(sep) {
            Some(n) => {
                out.push(start..from + n);
                start = from + n + sep.len_utf8();
            }
            None => {
                out.push(start..text.len());
                return out;
            }
        }
    }
}

/// 行の終わりで引用符が開いたままか（`inside` は行の始まりで開いているか）
fn ends_open(text: &str, sep: char, inside: bool) -> bool {
    let last = split(text, sep, inside, true).pop().expect("1 つはある");
    if last.start == 0 && inside {
        return quote_end(text).is_none();
    }
    let s = &text[last];
    s.strip_prefix('"').is_some_and(|r| quote_end(r).is_none())
}

/// 項目の幅（ASCII だけなら数えるだけ）
fn field_width(s: &str, m: Metrics) -> usize {
    if s.bytes().all(|b| (b' '..0x7f).contains(&b)) { s.len() } else { width_of(s, m) }
}

/// 1 行目から区切りを推測する（引用符の外で、いちばん多いもの。どれも無ければ `,`）
fn guess(line: &str) -> char {
    let count = |c: char| split(line, c, false, false).len();
    SEPARATORS.into_iter().rev().max_by_key(|c| count(*c)).expect("空でない")
}

impl Cache {
    fn scan(b: &Buffer, sep: char, m: Metrics, old: Option<Cache>) -> Self {
        let whole = b.len_bytes() <= SCAN_LIMIT;
        let end = if whole { b.len_bytes() } else { b.line_start(b.line_of(SCAN_LIMIT)) };
        let text = b.slice(0..end);
        let mut c = Cache { version: b.version(), lines: b.line_count(), widths: Vec::new(), cont: HashMap::new() };
        // 後ろの行で広げた幅は、狭めない（見ていない行で決まったものなので）
        if let Some(old) = old.filter(|_| !whole) {
            c.widths = old.widths;
        }
        let lines: Vec<&str> = text.split('\n').collect();
        let mut i = 0;
        while i < lines.len() {
            c.merge(lines[i], i, sep, m);
            // 引用符が開いたままなら、閉じる行を探す
            let maybe = lines[i].contains('"') || c.cont.contains_key(&i);
            if maybe && ends_open(lines[i], sep, c.cont.contains_key(&i)) && !c.cont.contains_key(&(i + 1)) {
                let rest = &lines[i + 1..lines.len().min(i + 1 + QUOTE_LINES)];
                if let Some(n) = rest.iter().position(|l| quote_end(l).is_some()) {
                    let col = c.cont.get(&i).copied().unwrap_or(0)
                        + split(lines[i], sep, c.cont.contains_key(&i), true).len()
                        - 1;
                    c.cont.extend((i + 1..=i + 1 + n).map(|l| (l, col)));
                }
            }
            i += 1;
        }
        c
    }

    /// 行 `line` の項目の範囲と、最初の項目の列
    fn fields(&self, text: &str, line: usize, sep: char) -> (Vec<Range<usize>>, usize) {
        let col = self.cont.get(&line).copied();
        (split(text, sep, col.is_some(), self.cont.contains_key(&(line + 1))), col.unwrap_or(0))
    }

    /// 行の項目の幅で、列の幅を広げる。区切りの無い行（表の前の題など）は、列の幅に数えない
    fn merge(&mut self, text: &str, line: usize, sep: char, m: Metrics) {
        if !text.contains(sep) {
            return;
        }
        // 引用符が無ければ、区切りで分けるだけ（ほとんどの行。大きなファイルのため）
        if !text.contains('"') && !self.cont.contains_key(&line) {
            for (i, f) in text.split(sep).enumerate() {
                let w = field_width(f, m);
                match self.widths.get_mut(i) {
                    Some(slot) => *slot = w.max(*slot),
                    None => self.widths.push(w),
                }
            }
            return;
        }
        let (fields, first) = self.fields(text, line, sep);
        if fields.len() == 1 {
            return;
        }
        if self.widths.len() < first + fields.len() {
            self.widths.resize(first + fields.len(), 0);
        }
        for (i, r) in fields.into_iter().enumerate() {
            let w = field_width(&text[r], m);
            let slot = &mut self.widths[first + i];
            *slot = w.max(*slot);
        }
    }
}

/// 列をそろえて描くためのもの（1 つのバッファと、幅の決め方の組）
pub(super) struct Fmt<'a> {
    cache: &'a Cache,
    sep: char,
    m: Metrics,
    /// 区切りの代わりに描く文字と、その幅
    rule: String,
    rule_w: usize,
    max: usize,
    /// 列の始まりの桁
    starts: Vec<usize>,
}

impl Fmt<'_> {
    /// 列 `k` の幅（最後の列は切らない）
    fn width(&self, k: usize) -> usize {
        match self.cache.widths.get(k) {
            Some(w) if k + 1 < self.cache.widths.len() => (*w).min(self.max),
            _ => usize::MAX / 4,
        }
    }

    /// 行 `line`（中身は `text`）の表示の単位。`point` は、行の中のポイント（隠れた所にあれば、その項目を全部見せる）
    pub fn cells(&self, text: &str, line: usize, point: Option<usize>) -> Vec<Cell> {
        let (fields, first) = self.cache.fields(text, line, self.sep);
        if fields.len() == 1 && first == 0 {
            return cells(text, self.m);
        }
        let mut out = Vec::with_capacity(text.len().min(4096));
        let mut col = 0;
        let n = fields.len();
        for (i, r) in fields.into_iter().enumerate() {
            let k = first + i;
            // この項目の右端の上限。前の項目を全部見せて後ろにずれていれば、その分だけ右へ
            let right = self.starts.get(k).copied().unwrap_or(col).max(col).saturating_add(self.width(k));
            let mut fs = cells(&text[r.clone()], self.m);
            for c in &mut fs {
                c.byte += r.start;
            }
            let w: usize = fs.iter().map(|c| c.width).sum();
            if col + w > right {
                let dots = width_of("…", self.m);
                let mut at = col;
                let keep = fs
                    .iter()
                    .position(|c| {
                        at += c.width;
                        at + dots > right
                    })
                    .unwrap_or(fs.len());
                let hidden = fs.get(keep).map_or(r.end, |c| c.byte);
                if !point.is_some_and(|p| p > hidden && p <= r.end) {
                    fs.truncate(keep);
                    fs.push(Cell { text: "…".into(), width: dots, byte: hidden, dim: true });
                }
            }
            col += fs.iter().map(|c| c.width).sum::<usize>();
            out.append(&mut fs);
            if i + 1 < n {
                let next = self.starts.get(k + 1).copied().unwrap_or(0);
                let pad = next.saturating_sub(col + self.rule_w);
                let width = pad + self.rule_w;
                out.push(Cell { text: format!("{}{}", " ".repeat(pad), self.rule), width, byte: r.end, dim: true });
                col += width;
            }
        }
        out
    }
}

/// 表示の単位の並びから、桁 `from` から `cols` 桁を切り出す。左右にはみ出していれば、端の桁に `$` を出す
pub(super) fn window(cs: &[Cell], from: usize, cols: usize, m: Metrics) -> Vec<Cell> {
    let end: usize = cs.iter().map(|c| c.width).sum();
    let lo = from + usize::from(from > 0);
    let hi = from + cols - usize::from(end > from + cols);
    let mark = |byte: usize| Cell { text: "$".into(), width: 1, byte, dim: true };
    let mut out = Vec::new();
    if from > 0 && end > 0 {
        out.push(mark(0));
    }
    let mut col = 0;
    for c in cs {
        let (a, z) = (col, col + c.width);
        col = z;
        if z > hi && a >= hi {
            break;
        }
        if a >= lo && z <= hi {
            out.push(c.clone());
        } else if z > lo && a < hi {
            // 境目にかかる（列の間の空白、タブ、全角の文字）
            let mut cell = Cell { text: String::new(), width: 0, byte: c.byte, dim: c.dim };
            let mut at = a;
            for p in cells(&c.text, m) {
                let (s, e) = (at, at + p.width);
                at = e;
                if s >= lo && e <= hi {
                    cell.text.push_str(&p.text);
                } else {
                    cell.text.push_str(&" ".repeat(e.min(hi).saturating_sub(s.max(lo))));
                }
            }
            cell.width = z.min(hi) - a.max(lo);
            out.push(cell);
        }
    }
    if end > from + cols {
        let byte = out.last().map_or(0, |c| c.byte);
        out.push(mark(byte));
    }
    out
}

impl Editor {
    /// ファイルの名前から、CSV / TSV かを決める（開いたときと、名前を変えて保存したとき）
    pub(super) fn set_csv_by_name(&mut self, b: u32) {
        let (align, header) = (self.global.csv_align, self.global.csv_header_line);
        let Some(e) = self.bufs.get_mut(&b) else { return };
        let want = e.file.as_ref().and_then(|f| by_path(&f.path));
        match (&e.csv, want) {
            (Some(c), Some((label, _))) if c.by_name && c.label == label => {}
            (Some(c), None) if !c.by_name => {}
            (_, want) => {
                e.csv = want.map(|(label, sep)| Csv { label, by_name: true, sep, align, header, caches: Vec::new() });
            }
        }
    }

    /// CSV としての状態（無ければ作る。拡張から、ほかの名前のファイルを CSV として見るとき）
    pub(super) fn csv_mut(&mut self, b: u32) -> Option<&mut Csv> {
        let header = self.global.csv_header_line;
        let e = self.bufs.get_mut(&b)?;
        let new = || Csv { label: "CSV", by_name: false, sep: None, align: false, header, caches: Vec::new() };
        Some(e.csv.get_or_insert_with(new))
    }

    /// 列をそろえるか（列の幅も決め直す）
    pub(super) fn set_csv_align(&mut self, b: u32, on: bool) {
        if let Some(c) = self.csv_mut(b) {
            c.align = on;
            c.caches.clear();
        }
    }

    /// 区切りを変える（None なら、1 行目から推測し直す）
    pub(super) fn set_csv_separator(&mut self, b: u32, sep: Option<char>) {
        if let Some(c) = self.csv_mut(b) {
            c.sep = sep;
            c.caches.clear();
        }
    }

    /// 区切り（決まっていなければ 1 行目から推測する）
    pub(super) fn csv_sep(&self, b: u32) -> Option<char> {
        let e = &self.bufs[&b];
        let c = e.csv.as_ref()?;
        Some(c.sep.unwrap_or_else(|| guess(&e.buf.line(0))))
    }

    /// 行の項目の範囲（バッファの中の位置）。CSV でなければ空
    pub(super) fn csv_fields(&self, b: u32, line: usize) -> Vec<Range<usize>> {
        let Some(sep) = self.csv_sep(b) else { return Vec::new() };
        let e = &self.bufs[&b];
        let (text, start) = (e.buf.line(line), e.buf.line_start(line));
        let cache = e.csv.as_ref().and_then(|c| c.caches.first());
        let fields = match cache {
            Some((_, c)) => c.fields(&text, line, sep).0,
            None => split(&text, sep, false, false),
        };
        fields.into_iter().map(|r| start + r.start..start + r.end).collect()
    }

    /// 描く前に、ビューのバッファの列の幅を、いまの中身に合わせる。固定の見出しを出すかも決める
    pub(super) fn csv_sync(&mut self, id: u32) {
        let m = self.metrics(id);
        let v = &self.views[&id];
        let (buf, top, h, tall) = (v.buf, v.top.line, v.text_rows(), v.win_rect().h >= MIN_HEADER_ROWS);
        let sep = self.csv_sep(buf);
        let e = self.bufs.get_mut(&buf).expect("生きている");
        let on = e.csv.as_ref().is_some_and(|c| c.align);
        let header = on && tall && e.csv.as_ref().is_some_and(|c| c.header);
        let v = self.views.get_mut(&id).expect("ある");
        v.header = header;
        if !on {
            v.hscroll = 0;
            return;
        }
        let (c, sep) = (e.csv.as_mut().expect("上で確かめた"), sep.expect("CSV なら決まる"));
        c.sep = (e.buf.len_bytes() > 0).then_some(sep);
        let i = match c.caches.iter().position(|(cm, _)| *cm == m) {
            Some(i) if c.caches[i].1.version == e.buf.version() => i,
            // 大きければ、下で画面の行の分だけ広げる（行が増減して、続きの行の番号がずれたときは見直す）
            Some(i)
                if e.buf.len_bytes() > RESCAN_LIMIT
                    && (c.caches[i].1.cont.is_empty() || c.caches[i].1.lines == e.buf.line_count()) =>
            {
                i
            }
            at => {
                let old = at.map(|i| c.caches.remove(i).1);
                c.caches.push((m, Cache::scan(&e.buf, sep, m, old)));
                c.caches.len() - 1
            }
        };
        // 幅を決めるときに見ていない行が画面に出ていれば、その分だけ広げる
        let cache = &mut c.caches[i].1;
        if cache.version != e.buf.version() || e.buf.len_bytes() > SCAN_LIMIT {
            for l in top..(top + h).min(e.buf.line_count()) {
                cache.merge(&e.buf.line(l), l, sep, m);
            }
            cache.version = e.buf.version();
            cache.lines = e.buf.line_count();
        }
    }

    /// 列をそろえて描くバッファなら、そのためのもの
    pub(super) fn csv_fmt(&self, b: u32, m: Metrics) -> Option<Fmt<'_>> {
        let c = self.bufs[&b].csv.as_ref().filter(|c| c.align)?;
        let cache = &c.caches.iter().find(|(cm, _)| *cm == m)?.1;
        let rule: String = self.global.csv_separator.chars().filter(|c| !c.is_control()).collect();
        let (rule_w, max) = (width_of(&rule, m), self.global.csv_max_width);
        let mut at = 0;
        let starts = cache
            .widths
            .iter()
            .map(|w| {
                let s = at;
                at += (*w).min(max) + rule_w;
                s
            })
            .collect();
        Some(Fmt { cache, sep: c.sep?, m, rule, rule_w, max, starts })
    }

    /// 行の表示の単位（桁を数えるため。列をそろえていれば、そろえた後のもの。隠れた項目は隠れたまま）
    pub(super) fn line_cells(&self, b: u32, line: usize, m: Metrics) -> Vec<Cell> {
        let text = self.bufs[&b].buf.line(line);
        match self.csv_fmt(b, m) {
            Some(f) => f.cells(&text, line, None),
            None => cells(&text, m),
        }
    }

    /// 位置 `offset` の、行の中の桁
    pub(super) fn column_at(&self, b: u32, offset: usize, m: Metrics) -> usize {
        let buf = &self.bufs[&b].buf;
        let line = buf.line_of(offset);
        let byte = offset - buf.line_start(line);
        self.line_cells(b, line, m).iter().take_while(|c| c.byte < byte).map(|c| c.width).sum()
    }

    /// 横のスクロールを、ポイントの桁 `col` が見える所に合わせる（`cols` は本文の幅）
    pub(super) fn hscroll_to(&mut self, id: u32, col: usize, cols: usize) {
        let v = self.views.get_mut(&id).expect("ある");
        let h = v.hscroll;
        // 端の桁は `$` に使うことがある
        if col < h + usize::from(h > 0) || col + 2 > h + cols {
            v.hscroll = if col + 2 <= cols { 0 } else { col - cols / 2 };
        }
    }

    /// モードラインの名前（`CSV F3` の F3 は、ポイントのある列の番号。emacs の csv-field-index-mode と同じ）
    pub(super) fn csv_label(&self, id: u32) -> Option<String> {
        let b = self.views[&id].buf;
        let label = self.bufs[&b].csv.as_ref()?.label;
        let p = self.point(id);
        let line = self.bufs[&b].buf.line_of(p);
        let first = match self.csv_fmt(b, self.metrics(id)) {
            Some(f) => f.cache.cont.get(&line).copied().unwrap_or(0),
            None => 0,
        };
        let i = self.csv_fields(b, line).iter().position(|r| p <= r.end)?;
        Some(format!("{label} F{}", first + i + 1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parts(s: &str, sep: char) -> Vec<&str> {
        split(s, sep, false, false).into_iter().map(|r| &s[r]).collect()
    }

    #[test]
    fn 項目に分ける() {
        assert_eq!(parts("a,b,,c", ','), ["a", "b", "", "c"]);
        assert_eq!(parts("", ','), [""]);
        assert_eq!(parts("a,", ','), ["a", ""]);
        assert_eq!(parts(r#""x,1",日本,"a""b,c"z,d"#, ','), [r#""x,1""#, "日本", r#""a""b,c"z"#, "d"]);
        // 項目の途中の引用符と、閉じていない引用符は、ただの文字
        assert_eq!(parts(r#"5" x,6" y,"z,w"#, ','), [r#"5" x"#, r#"6" y"#, r#""z"#, "w"]);
        assert_eq!(split(r#"a,"b,c"#, ',', false, true), [0..1, 2..6]);
        assert_eq!(split(r#"b,c",d"#, ',', true, false), [0..4, 5..6]);
    }

    #[test]
    fn 区切りを推測する() {
        assert_eq!(guess("a,b;c,d"), ',');
        assert_eq!(guess("a;b;c,5"), ';');
        assert_eq!(guess("a\tb"), '\t');
        assert_eq!(guess(r#""a;b;c",d"#), ',');
        assert_eq!(guess("abc"), ',');
    }

    #[test]
    fn 続きの行と_閉じない引用符() {
        let m = Metrics::default();
        let scan = |s: &str| Cache::scan(&Buffer::from_text(s), ',', m, None);
        let c = scan("a,\"x\ny,\nz\",b\nc,d\n");
        assert_eq!((c.cont.get(&1), c.cont.get(&2), c.cont.get(&3)), (Some(&1), Some(&1), None));
        assert_eq!(c.widths.len(), 3);
        // 閉じる行が無ければ、続きにしない
        let c = scan("a,\"x\nb,c\n");
        assert!(c.cont.is_empty());
    }

    #[test]
    fn 桁の範囲を切り出す() {
        let m = Metrics::default();
        let cut = |s: &str, from, cols| {
            let w = window(&cells(s, m), from, cols, m);
            let t: String = w.iter().map(|c| c.text.as_str()).collect();
            assert_eq!(w.iter().map(|c| c.width).sum::<usize>(), width_of(&t, m), "{t}");
            t
        };
        assert_eq!(cut("abcdef", 0, 6), "abcdef");
        assert_eq!(cut("abcdef", 0, 5), "abcd$");
        assert_eq!(cut("abcdef", 2, 3), "$d$");
        assert_eq!(cut("abcdef", 2, 4), "$def");
        assert_eq!(cut("あいう", 0, 5), "あい$");
        assert_eq!(cut("あいう", 0, 4), "あ $");
        assert_eq!(cut("あいう", 1, 5), "$いう");
        assert_eq!(cut("ab", 5, 5), "$");
        assert_eq!(cut("", 5, 5), "");
    }
}
