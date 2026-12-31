//! 文書のプレビュー（M-x preview、markdown-preview、asciidoc-preview、latex-preview。docs/concept-r4.md §5-9、
//! §10-6 の 1、§10-7）。
//!
//! - 元のバッファの Markdown を pulldown-cmark で読み、端末の文字と色だけで描いた読み取り専用のバッファ
//!   （`*Preview: 名前*`）を、隣のウィンドウに出す（分ける向きは設定の `markdown.preview_split`。
//!   M-x markdown-preview-toggle-split で切り替え）。GUI のプレビューは作らない（§5-9）
//! - AsciiDoc（[`asciidoc`]）と LaTeX（[`latex`]）は、pulldown-cmark と同じイベントに直して、同じ描き方で描く。
//!   設定（`markdown.preview_*`）も共に使う
//! - 段落はウィンドウの幅で折り返す（全角の文字の前後でも折り返し、行頭と行末の禁則は M-q と同じ）。
//!   ウィンドウの幅が変われば描き直す
//! - 元のバッファを編集すると、止まってから `markdown.preview_delay_ms` だけ待って描き直す
//! - 追従（`markdown.preview_follow`。M-x markdown-preview-toggle-follow で切り替え）: 元のバッファのポイントの
//!   ブロック（段落、見出し、項目、コードの行、表の行）が、元のウィンドウでのポイントの行と同じ高さに来るように、
//!   プレビューをスクロールする
//! - 表の幅は、ウィンドウの中身の幅から左右の余白を除いた幅（収まらないセルは、セルの中で折り返す）
//! - コードブロックは、その言語の文法で色を付ける（Markdown のハイライトの埋め込みと同じ文法）
//! - mermaid のコードブロックは、mmdflux で罫線の文字の図にする（設定の `markdown.preview_mermaid`）。
//!   描けない図（mmdflux が知らない種類、書き誤り）と、ウィンドウの幅に収まらない図は、コードのまま出し、
//!   その前に理由を 1 行書く。幅が曖昧な文字を 2 桁にする端末では、罫線の代わりに ASCII で描く
//! - 画像を出せる端末（kitty graphics の置き場の文字。設定の `markdown.preview_images`）では、mermaid の図と、
//!   段落と表の中の手元の画像のファイル（`![代替](相対パス)`。URL は取りに行かない）を画像にする（[`crate::image`]）。
//!   画像は、その行の数だけ空の行を取り、描くとき（render.rs）に置き場の文字を置く。作れなければ、これまでの
//!   文字の図か `[画像: 代替]` にする。作った画像は覚えておき、変わらなければ作り直さない

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use syake_i18n::tr;

use pulldown_cmark::{Alignment, BlockQuoteKind, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use syake_buffer::{Buffer, Version};
use syake_protocol::msg::face;

mod adocpre;
mod asciidoc;
mod bib;
mod latex;
mod org;
mod sink;
mod texpre;

use super::fill::{NO_END, NO_START, is_wide};
use super::render::{Metrics, Top, width_of};
use super::{BufEntry, Editor};
use crate::image::Png;
use crate::syntax::{Highlighter, injection_grammar};
pub(super) use asciidoc::heading_of as asciidoc_heading;
pub(super) use latex::place_in_files;

/// プレビューのバッファの状態
pub(super) struct PreviewBuf {
    /// 元のバッファ
    pub source: u32,
    /// 最後に描いたときの、元のバッファの版と幅（と、画像を出したならセルの画素）
    drawn: Option<(Version, Layout)>,
    /// 作った画像（描き直しても、変わらなければ作り直さない）
    images: ImageCache,
    /// 元のバッファの最後に見た版と、それが変わった時刻（止まってから描き直すため）
    seen: Option<Version>,
    changed_at: Option<Instant>,
    /// 追従する
    pub follow: bool,
    /// 最後に追従したときの（元のポイント、元のウィンドウの先頭の行、描いた回）。ビューごと。
    /// 変わらなければ追従しない（プレビューを自分でスクロールしたのを戻さないため）
    followed: HashMap<u32, (usize, usize, u64)>,
    /// 描いた回
    generation: u64,
    out: Rendered,
    /// 外の行き先のリンク（文字の範囲、確かめた URL）。前から順
    web: Vec<(Range<usize>, String)>,
}

impl PreviewBuf {
    pub(super) fn new(source: u32, follow: bool) -> Self {
        Self {
            source,
            drawn: None,
            seen: None,
            changed_at: None,
            follow,
            followed: HashMap::new(),
            images: ImageCache::default(),
            generation: 0,
            out: Rendered::default(),
            web: Vec::new(),
        }
    }

    /// 範囲 `range` に掛かる、外の行き先のリンク
    pub(super) fn web_links(&self, range: Range<usize>) -> &[(Range<usize>, String)] {
        let a = self.web.partition_point(|(r, _)| r.end <= range.start);
        let b = self.web.partition_point(|(r, _)| r.start < range.end);
        &self.web[a..b.max(a)]
    }

    /// 範囲 `range` の、バイトごとの色（描画で使う。コードブロックは、文法を読み込んであればその色）
    pub(super) fn faces(&mut self, hl: &mut Highlighter, range: Range<usize>) -> Vec<u8> {
        let mut faces = vec![face::NONE; range.len()];
        let spans = &self.out.spans;
        let from = spans.partition_point(|(r, _)| r.end <= range.start);
        for (r, f) in spans[from..].iter().take_while(|(r, _)| r.start < range.end) {
            for i in r.start.max(range.start)..r.end.min(range.end) {
                faces[i - range.start] = *f;
            }
        }
        for b in &mut self.out.code {
            let (Some(first), Some(last)) = (b.lines.first(), b.lines.last()) else { continue };
            if first.0 >= range.end || last.0 + last.2 <= range.start {
                continue;
            }
            if b.faces.is_none() {
                b.faces = hl.snippet(b.grammar, &b.code);
            }
            let Some(fs) = &b.faces else { continue };
            for &(at, code, len) in &b.lines {
                for k in 0..len {
                    let i = at + k;
                    if range.contains(&i) {
                        faces[i - range.start] = fs.get(code + k).copied().unwrap_or(face::NONE);
                    }
                }
            }
        }
        faces
    }

    /// リンク（前から）
    pub(super) fn links(&self) -> &[LinkText] {
        &self.out.links
    }

    /// 脚注の参照と本文のように、プレビューの中で対になるリンク `url` の相手の位置
    pub(super) fn counterpart(&self, url: &str) -> Option<usize> {
        const PAIRS: [(&str, &str); 2] = [("#fn:", "#fnref:"), ("#bib:", "#cite:")];
        let to = PAIRS.iter().flat_map(|(a, b)| [(a, b), (b, a)]).find_map(|(from, to)| {
            let id = url.strip_prefix(from)?;
            Some(format!("{to}{id}"))
        })?;
        self.out.links.iter().find(|(u, _)| *u == to).map(|(_, parts)| parts[0].start)
    }

    /// ID が `id` の見出しの位置
    pub(super) fn head(&self, id: &str) -> Option<usize> {
        self.out.heads.iter().find(|h| h.0 == id).map(|h| h.1)
    }

    /// 元の位置 `src` の所の、プレビューの行
    pub(super) fn line_for(&self, src: usize) -> usize {
        let i = self.out.map.partition_point(|(s, _)| *s <= src);
        i.checked_sub(1).map_or(0, |i| self.out.map[i].1)
    }

    /// `line_for` と同じ。`src` のある行（`bol` から）から出たものがいくつもあれば（`\input` で読み込んだ章など）、その初め
    fn first_line_for(&self, src: usize, bol: usize) -> usize {
        let i = self.out.map.partition_point(|(s, _)| *s < bol);
        self.out.map.get(i).filter(|m| m.0 <= src).map_or_else(|| self.line_for(src), |m| m.1)
    }

    /// プレビューの行 `line` の所の、元の位置
    fn source_for(&self, line: usize) -> Option<usize> {
        let i = self.out.map.partition_point(|(_, l)| *l <= line);
        i.checked_sub(1).map(|i| self.out.map[i].0)
    }
}

/// 描いた結果
#[derive(Default)]
pub(super) struct Rendered {
    pub text: String,
    /// 色（バイトの範囲、色の番号）。前から順で、重ならない
    pub spans: Vec<(Range<usize>, u8)>,
    /// 元の位置 → プレビューの行（どちらも前から順）
    pub map: Vec<(usize, usize)>,
    pub code: Vec<CodeBlock>,
    /// 画像（前から順）
    pub images: Vec<PreviewImage>,
    /// リンク（前から順）: 行き先と、文字の範囲（折り返していれば、行ごと）
    pub links: Vec<LinkText>,
    /// 見出しの ID と位置
    pub heads: Vec<(String, usize)>,
}

/// リンクの行き先と、文字の範囲
type LinkText = (String, Vec<Range<usize>>);

/// 段落の中の文字の見た目（色と、リンクの番号）
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Look {
    face: u8,
    /// `Writer::dests` の番号
    link: Option<usize>,
}

impl From<u8> for Look {
    fn from(face: u8) -> Self {
        Look { face, link: None }
    }
}

/// プレビューの中の画像。`line` 行目から `png.rows` 行の、`col` 桁目から `png.cols` 桁を取る（文字の上では空白か
/// 行の終わり。そこに置き場の文字を置く）
#[derive(Clone, Debug)]
pub(super) struct PreviewImage {
    pub line: usize,
    pub col: usize,
    pub png: Png,
}

/// 画像の 1 行分の、置く所
pub(super) struct ImageRow {
    /// 画像の ID
    pub slot: u8,
    /// 画像の中の行
    pub row: usize,
    /// 行の中の桁（バッファの行の先頭から）
    pub col: usize,
    pub cols: usize,
}

/// 画像を出すときの、端末のセルの画素（出さなければ None）
type ImgCell = Option<(u16, u16)>;

/// 作った画像の見出し（中身のハッシュ、桁の上限、セルの画素）
type CacheKey = (u64, usize, (u16, u16));

/// 作った画像（見出し → 画像か、作れなかった理由）
#[derive(Default)]
pub(super) struct ImageCache {
    made: HashMap<CacheKey, Result<Png, String>>,
    used: HashSet<CacheKey>,
    /// 割り付けだけの回（[`render_with`]）なら、まだ作っていない画像のファイル
    plan: Option<HashMap<CacheKey, PathBuf>>,
}

impl ImageCache {
    fn get(&mut self, key: CacheKey, make: impl FnOnce() -> Result<Png, String>) -> Result<Png, String> {
        self.used.insert(key);
        self.made.entry(key).or_insert_with(make).clone()
    }

    /// 画像のファイル（大きさ `size`）。割り付けだけの回なら、作らずに、大きさだけの画像を返す
    fn file(&mut self, key: CacheKey, path: &Path, size: (f32, f32)) -> Result<Png, String> {
        let (_, cols, cell) = key;
        match &mut self.plan {
            Some(plan) if !self.made.contains_key(&key) => {
                plan.insert(key, path.to_path_buf());
                let (cols, rows) = crate::image::fit(size.0, size.1, cols, cell);
                Ok(Png { data: Default::default(), cols, rows, key: 0 })
            }
            _ => self.get(key, || crate::image::file(path, cols, cell)),
        }
    }

    /// 画像のファイルを作る。1 枚に数十ミリ秒かかるので、並べて作る（編集のスレッドで待つ）
    fn make(&mut self, plan: HashMap<CacheKey, PathBuf>) {
        let plan: Vec<(CacheKey, PathBuf)> = plan.into_iter().collect();
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(8).min(plan.len());
        let next = std::sync::atomic::AtomicUsize::new(0);
        let work = || {
            let mut made = Vec::new();
            while let Some((key, path)) = plan.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                made.push((*key, crate::image::file(path, key.1, key.2)));
            }
            made
        };
        std::thread::scope(|s| {
            let hs: Vec<_> = (0..threads).map(|_| s.spawn(work)).collect();
            // 途中で panic したスレッドの分は、使うときに作る
            self.made.extend(hs.into_iter().filter_map(|h| h.join().ok()).flatten());
        });
    }

    /// この回に使わなかったものを捨てる
    fn sweep(&mut self) {
        let used = std::mem::take(&mut self.used);
        self.made.retain(|k, _| used.contains(k));
    }
}

fn hash_of(x: impl std::hash::Hash) -> u64 {
    use std::hash::Hasher;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    x.hash(&mut h);
    h.finish()
}

/// 文法で色を付けるコードブロック
pub(super) struct CodeBlock {
    pub grammar: &'static str,
    /// 中身（元のまま）
    pub code: String,
    /// 行ごとの（プレビューの中の位置、中身の中の位置、長さ）
    pub lines: Vec<(usize, usize, usize)>,
    /// 色（文法を読み込めたら入れる）
    pub faces: Option<Vec<u8>>,
}

// ---------------------------------------------------------------------------
// 描く
// ---------------------------------------------------------------------------

/// 段落の中の 1 片
enum Piece {
    Text(String, Look),
    /// 途中で折り返さないもの（インラインのコード）
    Word(String, Look),
    /// 元の改行（空白にする。全角の文字どうしの間なら何も入れない）
    Soft,
    /// 強制の改行
    Hard,
    /// 画像（表のセルの中だけ）
    Image(ImageFile),
}

/// 画像のファイル。表のセルの中では、列の幅が決まってから、その幅で作る
struct ImageFile {
    path: PathBuf,
    /// 画像の大きさ（画素）
    size: (f32, f32),
    /// 縮めないときの桁の数
    cols: usize,
    /// 作れなかったときの文字（`[画像: 代替]`）
    alt: Vec<Atom>,
}

/// 語の前の空白
#[derive(Clone, Copy, PartialEq, Eq)]
enum Sp {
    None,
    Space,
    Soft,
}

/// 折り返しの単位（語か全角の 1 文字）
struct Atom {
    text: String,
    look: Look,
    sp: Sp,
    /// 強制の改行（text は空）
    hard: bool,
    /// 長い語を切ったものの続き（表のセルの中。この前で必ず折り返せる）
    cut: bool,
}

impl Atom {
    fn starts_wide(&self) -> bool {
        self.text.chars().next().is_some_and(is_wide)
    }

    fn ends_wide(&self) -> bool {
        self.text.chars().last().is_some_and(is_wide)
    }
}

/// 段落の中の片を、折り返しの単位に分ける
fn atoms_of(pieces: &[Piece]) -> Vec<Atom> {
    let mut out: Vec<Atom> = Vec::new();
    let mut sp = Sp::None;
    // 前の片の続き（空白で切れていない）
    let mut open = false;
    for p in pieces {
        match p {
            Piece::Soft => {
                if sp == Sp::None {
                    sp = Sp::Soft;
                }
                open = false;
            }
            Piece::Hard => {
                out.push(Atom { text: String::new(), look: face::NONE.into(), sp: Sp::None, hard: true, cut: false });
                sp = Sp::None;
                open = false;
            }
            // セルに分けるとき（cell_parts）に除いてある
            Piece::Image(_) => open = false,
            Piece::Word(s, f) => {
                let at_start = out.is_empty() || out.last().is_some_and(|a| a.hard);
                let sp_here = if at_start { Sp::None } else { sp };
                out.push(Atom { text: s.clone(), look: *f, sp: sp_here, hard: false, cut: false });
                sp = Sp::None;
                open = false;
            }
            Piece::Text(s, f) => {
                for c in s.chars() {
                    if c.is_whitespace() {
                        sp = Sp::Space;
                        open = false;
                        continue;
                    }
                    // 全角の文字は 1 文字ずつ。続きの語なら、同じ片の同じ色のうちは同じ単位に足す
                    let glue =
                        open && !is_wide(c) && out.last().is_some_and(|a| a.look == *f && !a.hard && !a.ends_wide());
                    if glue {
                        out.last_mut().expect("上で確かめた").text.push(c);
                    } else {
                        let at_start = out.is_empty() || out.last().is_some_and(|a| a.hard);
                        let sp_here = if at_start { Sp::None } else { sp };
                        out.push(Atom { text: c.to_string(), look: *f, sp: sp_here, hard: false, cut: false });
                    }
                    sp = Sp::None;
                    open = true;
                }
                // 色が変わる所は、続きの語でも別の単位（`foo**bar**`）
            }
        }
    }
    out
}

/// 単位 `a` の前に、空白を入れるか
fn space_before(prev: Option<&Atom>, a: &Atom) -> bool {
    match a.sp {
        Sp::None => false,
        Sp::Space => prev.is_some(),
        Sp::Soft => prev.is_some_and(|p| !(p.ends_wide() && a.starts_wide())),
    }
}

/// 単位 `a` の前で折り返せるか（`prev` は同じ行の前の単位）
fn can_break_before(prev: &Atom, a: &Atom) -> bool {
    let joint = a.sp != Sp::None || prev.ends_wide() || a.starts_wide();
    let no_start = a.text.chars().count() == 1 && a.text.chars().all(|c| NO_START.contains(c));
    let no_end = prev.text.chars().count() == 1 && prev.text.chars().all(|c| NO_END.contains(c));
    a.cut || (joint && !no_start && !no_end)
}

/// 幅 `width` に収まらない語を、収まる長さに切る（表のセルの中。URL や長い名前など）
fn cut_long(atoms: Vec<Atom>, width: usize, m: Metrics) -> Vec<Atom> {
    let mut out = Vec::with_capacity(atoms.len());
    for a in atoms {
        if a.hard || width_of(&a.text, m) <= width {
            out.push(a);
            continue;
        }
        let (mut text, mut w, mut first) = (String::new(), 0, true);
        for c in a.text.chars() {
            let cw = width_of(c.encode_utf8(&mut [0; 4]), m);
            if w > 0 && w + cw > width {
                let sp = if first { a.sp } else { Sp::None };
                out.push(Atom { text: std::mem::take(&mut text), look: a.look, sp, hard: false, cut: !first });
                (w, first) = (0, false);
            }
            text.push(c);
            w += cw;
        }
        let sp = if first { a.sp } else { Sp::None };
        out.push(Atom { text, look: a.look, sp, hard: false, cut: !first });
    }
    out
}

/// 単位を行に分ける（単位の番号の範囲）。`avail(i)` は i 行目に使える幅。折り返せる所が無ければ、はみ出したまま
fn break_lines(atoms: &[Atom], m: Metrics, avail: impl Fn(usize) -> usize) -> Vec<Range<usize>> {
    let mut lines: Vec<Range<usize>> = Vec::new();
    let mut start = 0;
    let mut width = 0;
    let mut i = 0;
    while i < atoms.len() {
        let a = &atoms[i];
        let avail_now = avail(lines.len());
        if a.hard {
            lines.push(start..i);
            start = i + 1;
            width = 0;
            i += 1;
            continue;
        }
        let prev = (i > start).then(|| &atoms[i - 1]);
        let w = width_of(&a.text, m) + usize::from(space_before(prev, a));
        if i > start && width + w > avail_now {
            // 折り返せる所まで戻る（同じ行の中で）
            let mut k = i;
            while k > start + 1 && !can_break_before(&atoms[k - 1], &atoms[k]) {
                k -= 1;
            }
            if k > start && can_break_before(&atoms[k - 1], &atoms[k]) {
                lines.push(start..k);
                start = k;
                i = k;
                width = 0;
                continue;
            }
        }
        width += w;
        i += 1;
    }
    lines.push(start..atoms.len());
    lines
}

/// 単位 `a` の前の空白の見た目（リンクの中の空白は、リンクのうち）
fn space_look(prev: &Atom, a: &Atom) -> Look {
    Look { face: face::NONE, link: a.look.link.filter(|_| prev.look.link == a.look.link) }
}

/// 1 行の単位を、色の付いた文字の並びにする（間の空白も）
fn line_runs(atoms: &[Atom], r: Range<usize>) -> Vec<(String, Look)> {
    let mut out: Vec<(String, Look)> = Vec::new();
    let mut add = |s: &str, f: Look| match out.last_mut() {
        Some((t, g)) if *g == f => t.push_str(s),
        _ => out.push((s.to_string(), f)),
    };
    for k in r.clone() {
        let a = &atoms[k];
        if k > r.start && space_before(Some(&atoms[k - 1]), a) {
            add(" ", space_look(&atoms[k - 1], a));
        }
        add(&a.text, a.look);
    }
    out
}

fn runs_width(runs: &[(String, Look)], m: Metrics) -> usize {
    runs.iter().map(|(s, _)| width_of(s, m)).sum()
}

/// 表の列の、いちばん狭い幅（桁）
const MIN_COL: usize = 4;

/// 幅の合計が `total` に収まるように、広い列だけを同じ幅まで詰める（狭い列はそのまま）
fn shrink(min: &[usize], total: usize) -> Vec<usize> {
    let cap = (MIN_COL..=total.max(MIN_COL))
        .rev()
        .find(|c| min.iter().map(|w| (*w).min(*c)).sum::<usize>() <= total)
        .unwrap_or(MIN_COL);
    min.iter().map(|w| (*w).min(cap)).collect()
}

/// 表の列の幅を決める（中身の合計を `total` にする）。収まるなら、中身の幅に比べて広げる。収まらなければ、
/// 長い語の幅（`min`）までは残し、足りない分を中身の幅に比べて配る。`min` でも収まらなければ、広い列から
/// 同じ幅まで詰める（長い語は [`cut_long`] で切る）。[`MIN_COL`] より狭くはしない（それでも収まらなければ、はみ出す）
fn col_widths(nat: &[usize], min: &[usize], total: usize) -> Vec<usize> {
    let n = nat.len();
    let min: &[usize] = &if min.iter().sum::<usize>() > total { shrink(min, total) } else { min.to_vec() };
    let sum: usize = nat.iter().sum();
    let (mut w, rest, weight): (Vec<usize>, usize, Vec<usize>) = if sum <= total {
        (nat.to_vec(), total - sum, nat.to_vec())
    } else {
        let smin: usize = min.iter().sum();
        if smin >= total {
            return min.to_vec();
        }
        (min.to_vec(), total - smin, nat.iter().zip(min).map(|(a, b)| a - b).collect())
    };
    let wsum: usize = weight.iter().sum();
    let mut given = 0;
    for i in 0..n {
        let add = (rest * weight[i]).checked_div(wsum).unwrap_or(rest / n);
        w[i] += add;
        given += add;
    }
    // 割り切れなかった分は、後ろの列から 1 桁ずつ
    let mut i = n;
    while given < rest {
        i = if i == 0 { n - 1 } else { i - 1 };
        w[i] += 1;
        given += 1;
    }
    w
}

/// 入れ物（引用、リストの項目、脚注）。行の頭に付けるもの
struct Container {
    first: Vec<(String, Look)>,
    rest: Vec<(String, Look)>,
    /// 最初の行を出した
    used: bool,
    item: bool,
}

/// 表の 1 つのセル
struct Cell {
    parts: Vec<Part>,
    span: Span,
}

/// セルの中身。上から順に積む（画像は、前後の文字と行を分ける）
enum Part {
    /// 折り返しの単位
    Text(Vec<Atom>),
    Image(ImageFile),
}

/// 画像を、縮めてもこれより狭くはしない幅（桁。元が狭ければ、その幅）
const MIN_IMAGE_COLS: usize = 8;

impl Part {
    /// 折り返さず、縮めないときの幅と、いちばん狭い幅
    fn widths(&self, m: Metrics) -> (usize, usize) {
        match self {
            Part::Image(im) => (im.cols, im.cols.min(MIN_IMAGE_COLS)),
            Part::Text(atoms) => {
                let lines = break_lines(atoms, m, |_| usize::MAX);
                let w = lines.into_iter().map(|l| runs_width(&line_runs(atoms, l), m)).max().unwrap_or(0);
                let longest = atoms.iter().filter(|a| !a.hard).map(|a| width_of(&a.text, m)).max().unwrap_or(0);
                (w, longest)
            }
        }
    }
}

/// セルの中の片を、文字と画像に分ける
fn cell_parts(pieces: Vec<Piece>) -> Vec<Part> {
    let mut out = Vec::new();
    let mut text = Vec::new();
    let add = |out: &mut Vec<Part>, text: &mut Vec<Piece>| {
        let atoms = atoms_of(text);
        text.clear();
        if atoms.iter().any(|a| !a.hard) {
            out.push(Part::Text(atoms));
        }
    };
    for p in pieces {
        match p {
            Piece::Image(im) => {
                add(&mut out, &mut text);
                out.push(Part::Image(im));
            }
            p => text.push(p),
        }
    }
    add(&mut out, &mut text);
    out
}

/// セルの結合と、そのセルだけのそろえ
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Span {
    pub cols: usize,
    pub rows: usize,
    pub align: Option<Alignment>,
}

impl Default for Span {
    fn default() -> Self {
        Span { cols: 1, rows: 1, align: None }
    }
}

impl Span {
    /// 描き方のイベント（pulldown-cmark）には結合が無いので、セルの中の、文書には書けない文字で始まる HTML で渡す
    const MARK: &str = "\u{1}span ";

    pub(super) fn event(self) -> Event<'static> {
        let a = match self.align {
            Some(Alignment::Left) => 'l',
            Some(Alignment::Center) => 'c',
            Some(Alignment::Right) => 'r',
            _ => '-',
        };
        Event::InlineHtml(format!("{}{} {} {a}", Self::MARK, self.cols, self.rows).into())
    }

    fn parse(s: &str) -> Option<Self> {
        let mut w = s.strip_prefix(Self::MARK)?.split(' ');
        let mut n = || Some(w.next()?.parse::<usize>().ok()?.clamp(1, 1000));
        let (cols, rows) = (n()?, n()?);
        let align = match w.next()? {
            "l" => Some(Alignment::Left),
            "c" => Some(Alignment::Center),
            "r" => Some(Alignment::Right),
            _ => None,
        };
        Some(Span { cols, rows, align })
    }
}

/// 表の升目に置いたセル
struct Placed {
    row: usize,
    col: usize,
    span: Span,
    head: bool,
    parts: Vec<Part>,
    /// 折り返した行（画像の所は、画像の行の数だけの空の行）
    lines: Vec<Vec<(String, Look)>>,
    /// 画像と、その始まりの行（`lines` の番号）
    images: Vec<(usize, Png)>,
}

/// 結合を考えて、セルを升目に置く。升目ごとの、置いたセルの番号を返す（空いた所には空のセルを置く）
fn place(rows: Vec<(bool, Vec<Cell>)>, ncol: usize) -> (Vec<Placed>, Vec<Vec<usize>>) {
    let nrow = rows.len();
    let mut cells: Vec<Placed> = Vec::new();
    let mut grid: Vec<Vec<Option<usize>>> = vec![vec![None; ncol]; nrow];
    for (r, (head, row)) in rows.into_iter().enumerate() {
        let empty = |row, col| Placed {
            row,
            col,
            span: Span::default(),
            head,
            parts: Vec::new(),
            lines: Vec::new(),
            images: Vec::new(),
        };
        let mut c = 0;
        for cell in row {
            while c < ncol && grid[r][c].is_some() {
                c += 1;
            }
            if c >= ncol {
                break;
            }
            // 右と下にはみ出す分と、上から延びたセルに当たる分は詰める
            let cols = (c..ncol).take(cell.span.cols).take_while(|k| grid[r][*k].is_none()).count();
            let span = Span { cols, rows: cell.span.rows.min(nrow - r), ..cell.span };
            for line in &mut grid[r..r + span.rows] {
                line[c..c + cols].fill(Some(cells.len()));
            }
            cells.push(Placed { span, parts: cell.parts, ..empty(r, c) });
            c += cols;
        }
        for (c, slot) in grid[r].iter_mut().enumerate().filter(|(_, s)| s.is_none()) {
            *slot = Some(cells.len());
            cells.push(empty(r, c));
        }
    }
    (cells, grid.into_iter().map(|r| r.into_iter().flatten().collect()).collect())
}

/// 罫線の交わる所の文字（上、下、左、右に線があるか）
fn junction(up: bool, down: bool, left: bool, right: bool) -> char {
    match (up, down, left, right) {
        (true, true, true, true) => '┼',
        (true, true, false, true) => '├',
        (true, true, true, false) => '┤',
        (false, true, true, true) => '┬',
        (true, false, true, true) => '┴',
        (false, true, false, true) => '┌',
        (false, true, true, false) => '┐',
        (true, false, false, true) => '└',
        (true, false, true, false) => '┘',
        (_, _, false, false) => '│',
        _ => '─',
    }
}

struct Table {
    aligns: Vec<Alignment>,
    /// 元の位置、見出しの行か、セル
    rows: Vec<(usize, bool, Vec<Cell>)>,
    /// いま読んでいるセルの結合
    span: Span,
}

struct Code {
    lang: Option<&'static str>,
    /// mermaid の図
    mermaid: bool,
    text: String,
    /// 中身の中の位置 → 元の位置
    src: Vec<(usize, usize)>,
}

/// 段落か表のセルの中の画像（終わったときに、画像にできれば文字から外す）
struct PendingImage {
    dest: String,
    /// 画像にしてみる（画像を出せて、見出しの中ではない）
    draw: bool,
    /// 段落の中身の、`[画像: ` の位置
    at: usize,
}

struct Writer<'a> {
    /// 元の行の始まりの位置（覚える元の位置は、行の先頭にそろえる。字下げやリストの印の上にポイントがあっても、
    /// その行のブロックにするため）
    line_starts: Vec<usize>,
    width: usize,
    /// 表の左右の余白（桁。本文の余白の内側）
    table_margin: usize,
    table_rules: bool,
    m: Metrics,
    out: Rendered,
    line: usize,
    containers: Vec<Container>,
    /// リストの番号（順序なしなら None）と、そのリストの深さ
    lists: Vec<Option<u64>>,
    pieces: Vec<Piece>,
    faces: Vec<u8>,
    /// 次のブロックの前に空の行を入れる
    blank: bool,
    /// 次に出す行の元の位置
    src: Option<usize>,
    table: Option<Table>,
    code: Option<Code>,
    html: Option<String>,
    heading: Option<HeadingLevel>,
    heading_id: Option<String>,
    /// 次に書く行を行き先にする名前（[`sink::ANCHOR`]）
    anchors: Vec<String>,
    /// front matter（読み飛ばす）
    skip: bool,
    /// mermaid のコードブロックを図にする
    mermaid: bool,
    /// 画像を出す（セルの画素、画像のファイルの相対パスの基準）
    images: Option<ImageOpts>,
    cache: &'a mut ImageCache,
    image: Option<PendingImage>,
    /// 見つけたリンク（描いた順ではないことがある）
    dests: Vec<LinkText>,
    /// いま読んでいるリンク（`dests` の番号）
    link: Option<usize>,
}

/// 元の文書の種類
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(super) enum Doc {
    #[default]
    Markdown,
    Asciidoc,
    Latex,
    Org,
}

impl Doc {
    /// 言語の名前から（プレビューできなければ None）
    pub(super) fn of_lang(name: &str) -> Option<Self> {
        Some(match name {
            "markdown" => Doc::Markdown,
            "asciidoc" => Doc::Asciidoc,
            "latex" => Doc::Latex,
            "org" => Doc::Org,
            _ => return None,
        })
    }
}

/// 描き方の選択
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Opts {
    /// 元の文書の種類
    pub doc: Doc,
    /// mermaid のコードブロックを図にする
    pub mermaid: bool,
    /// 画像を出す（出せない端末なら None）
    pub images: Option<ImageOpts>,
    /// 左右の余白（桁）
    pub margins: Margins,
    /// ほかのファイルを読み込むとき（AsciiDoc の `include::` など）の、相対パスの基準（元のファイルのフォルダ）
    pub base: Option<PathBuf>,
}

/// 左右の余白（桁。`markdown.preview_margin` と `markdown.preview_table_margin`）と、表の罫線
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Margins {
    /// 本文（表も図も）の左右
    pub body: usize,
    /// 表の左右（本文の余白の内側）
    pub table: usize,
    /// 表の行の間に罫線を引く（`markdown.preview_table_rules`）
    pub rules: bool,
}

/// 描いたときの大きさや出し方（変われば描き直す）
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Layout {
    width: usize,
    m: Metrics,
    img: ImgCell,
    margins: Margins,
}

/// 余白を取っても、本文に残す幅（桁）
const MIN_BODY: usize = 20;

/// 画像の出し方
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ImageOpts {
    /// セルの画素（分からなければ 0）
    pub cell: (u16, u16),
    /// 画像のファイルの相対パスの基準（元のファイルのフォルダ）
    pub base: Option<PathBuf>,
}

impl Default for Opts {
    fn default() -> Self {
        Self {
            doc: Doc::Markdown,
            mermaid: true,
            images: None,
            margins: Margins { body: 0, table: 2, rules: false },
            base: None,
        }
    }
}

/// Markdown の、CommonMark に足す書き方
pub(super) fn markdown_options() -> Options {
    let mut opts = Options::empty();
    for o in [
        Options::ENABLE_TABLES,
        Options::ENABLE_FOOTNOTES,
        Options::ENABLE_STRIKETHROUGH,
        Options::ENABLE_TASKLISTS,
        Options::ENABLE_HEADING_ATTRIBUTES,
        Options::ENABLE_YAML_STYLE_METADATA_BLOCKS,
        Options::ENABLE_PLUSES_DELIMITED_METADATA_BLOCKS,
        Options::ENABLE_MATH,
        Options::ENABLE_GFM,
    ] {
        opts.insert(o);
    }
    opts
}

/// Markdown の `text` を、幅 `width` で描く
#[cfg(test)]
pub(super) fn render(text: &str, width: usize, m: Metrics, how: Opts) -> Rendered {
    render_with(text, width, m, how, &mut ImageCache::default())
}

/// [`render`] の、作った画像を覚えておくもの
pub(super) fn render_with(text: &str, width: usize, m: Metrics, how: Opts, cache: &mut ImageCache) -> Rendered {
    // まず大きさだけで割り付け、まだ無い画像があれば、まとめて作ってから描く（割り付けは数ミリ秒で済む）
    cache.plan = Some(HashMap::new());
    let mut out = render_once(text, width, m, how.clone(), cache);
    if let Some(plan) = cache.plan.take().filter(|p| !p.is_empty()) {
        cache.make(plan);
        out = render_once(text, width, m, how, cache);
    }
    cache.sweep();
    out
}

fn render_once(text: &str, width: usize, m: Metrics, how: Opts, cache: &mut ImageCache) -> Rendered {
    let line_starts = std::iter::once(0).chain(text.match_indices('\n').map(|(i, _)| i + 1)).collect();
    // 左の余白は、いちばん外の入れ物の印（空白）にする（折り返し、図、画像、表のどれにも効く）。
    // 狭いウィンドウでは、本文の幅が残るように余白を詰める
    let width = width.max(MIN_BODY);
    let body = how.margins.body.min((width - MIN_BODY) / 2);
    let pad = vec![(" ".repeat(body), face::NONE.into())];
    let outer = Container { first: pad.clone(), rest: pad, used: false, item: false };
    let mut w = Writer {
        line_starts,
        width: width - body,
        table_margin: how.margins.table,
        table_rules: how.margins.rules,
        m,
        out: Rendered::default(),
        line: 0,
        containers: if body > 0 { vec![outer] } else { Vec::new() },
        lists: Vec::new(),
        pieces: Vec::new(),
        faces: Vec::new(),
        blank: false,
        src: None,
        table: None,
        code: None,
        html: None,
        heading: None,
        heading_id: None,
        anchors: Vec::new(),
        skip: false,
        mermaid: how.mermaid,
        images: how.images,
        cache,
        image: None,
        dests: Vec::new(),
        link: None,
    };
    match how.doc {
        Doc::Markdown => {
            for (ev, range) in Parser::new_ext(text, markdown_options()).into_offset_iter() {
                w.event(ev, range);
            }
        }
        Doc::Asciidoc | Doc::Latex | Doc::Org => {
            let evs = match how.doc {
                Doc::Asciidoc => asciidoc::events(text, how.base.as_deref()),
                Doc::Org => org::events(text),
                _ => latex::events(text, how.base.as_deref()),
            };
            for (ev, range) in evs {
                w.event(ev, range);
            }
        }
    }
    w.flush();
    w.out.links = std::mem::take(&mut w.dests);
    w.out.links.retain(|(_, parts)| !parts.is_empty());
    w.out.links.sort_by_key(|(_, parts)| parts[0].start);
    w.out
}

/// 端末に送った画像（ビューごと。画像の ID は 1〜255。置き場の文字の色の 256 色の番号で伝えるため）
#[derive(Default)]
pub(super) struct ImageSlots {
    /// 画像の key → （ID、最後に使った回）
    by_key: HashMap<u64, (u8, u64)>,
    clock: u64,
    /// 最後に割り当てた ID
    last: u8,
    /// 埋め込みの端末の画像の key → 最後に使った回（見えなくなったら、すぐに消す）
    terminal: HashMap<u64, u64>,
    /// その場に置く出し方で送った
    direct: bool,
    /// まだ送っていない命令
    pending: Vec<ImageMsg>,
}

/// クライアントに送る画像の命令
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImageMsg {
    Data { id: u8, png: std::sync::Arc<Vec<u8>>, cols: u16, rows: u16, direct: bool },
    Delete(u8),
}

impl ImageSlots {
    /// 出し方が変わったら（設定を変えたとき）、送った画像を消して送り直す
    pub(super) fn set_direct(&mut self, direct: bool) {
        if self.direct != direct {
            self.direct = direct;
            self.terminal.clear();
            let ids: Vec<u8> = self.by_key.drain().map(|(_, e)| e.0).collect();
            self.pending.extend(ids.into_iter().map(ImageMsg::Delete));
        }
    }

    /// 埋め込みの端末の画像の ID
    pub(super) fn slot_for_terminal(&mut self, png: &Png) -> u8 {
        let id = self.slot(png);
        self.terminal.insert(png.key, self.clock);
        id
    }

    /// 画面を描き始める（描き終わったら、返した値を [`ImageSlots::sweep_terminal`] に渡す）
    pub(super) fn clock(&self) -> u64 {
        self.clock
    }

    /// `since` の後に使わなかった、埋め込みの端末の画像を消す（アプリが次々に出すので、溜めない）
    pub(super) fn sweep_terminal(&mut self, since: u64) {
        let old: Vec<u64> = self.terminal.iter().filter(|(_, used)| **used <= since).map(|(k, _)| *k).collect();
        for k in old {
            self.terminal.remove(&k);
            if let Some((id, _)) = self.by_key.remove(&k) {
                self.pending.push(ImageMsg::Delete(id));
            }
        }
    }

    /// 画像の ID（まだ送っていなければ、送る命令を溜める。空きが無ければ、いちばん長く使っていないものを消す）
    fn slot(&mut self, png: &Png) -> u8 {
        self.clock += 1;
        if let Some(e) = self.by_key.get_mut(&png.key) {
            e.1 = self.clock;
            return e.0;
        }
        let used: HashSet<u8> = self.by_key.values().map(|e| e.0).collect();
        // 消したばかりの ID は、なるべく使い直さない（同じ ID の置き場が画面に残っていると、描き直されない）
        let next = (1..=255u8).map(|i| ((u16::from(self.last) + u16::from(i) - 1) % 255 + 1) as u8);
        let id = match next.clone().find(|i| !used.contains(i)) {
            Some(id) => id,
            None => {
                let (&k, &(id, _)) = self.by_key.iter().min_by_key(|(_, e)| e.1).expect("255 個ある");
                self.by_key.remove(&k);
                self.pending.push(ImageMsg::Delete(id));
                id
            }
        };
        self.last = id;
        self.by_key.insert(png.key, (id, self.clock));
        let n = |x: usize| u16::try_from(x).unwrap_or(u16::MAX);
        let direct = self.direct;
        self.pending.push(ImageMsg::Data { id, png: png.data.clone(), cols: n(png.cols), rows: n(png.rows), direct });
        id
    }
}

/// 行き先が手元の画像のファイルなら、名前（拡張子なし。Org の、説明の無いリンク）
fn local_image_name(url: &str) -> Option<String> {
    let name = url.rsplit(['/', '\\']).next()?;
    let (stem, ext) = name.rsplit_once('.')?;
    let image = ["png", "jpg", "jpeg", "svg", "gif", "webp"].iter().any(|e| ext.eq_ignore_ascii_case(e));
    (image && !url.contains("://")).then(|| stem.to_string())
}

/// 代替の文字の無い画像の、代わりに見せる名前（リンク先のファイルの名前）
fn image_label(dest: &str) -> String {
    let d = dest.trim();
    if d.starts_with("data:") {
        return String::new();
    }
    let d = percent_decode(d.split(['?', '#']).next().unwrap_or(d));
    d.rsplit(['/', '\\']).next().unwrap_or("").to_string()
}

/// 画像のリンク先を、手元のファイルのパスにする（URL と data: は None。相対パスは `base` から。`%20` などは戻す）
fn local_image_path(dest: &str, base: Option<&Path>) -> Option<PathBuf> {
    let d = dest.trim();
    if d.is_empty() || d.starts_with('#') || d.starts_with("data:") {
        return None;
    }
    let d = match d.strip_prefix("file://") {
        Some(rest) => rest,
        None if d.contains("://") => return None,
        None => d,
    };
    // ? と # の後ろは使わない
    let d = d.split(['?', '#']).next().unwrap_or(d);
    let candidates = [d.to_string(), percent_decode(d)];
    for c in candidates {
        let p = Path::new(&c);
        let p = if p.is_absolute() { p.to_path_buf() } else { base?.join(p) };
        if p.is_file() {
            return Some(p);
        }
        // 拡張子の無いもの（LaTeX の \includegraphics{fig}）は、画像の拡張子を足してみる
        if p.extension().is_none() {
            for ext in ["png", "jpg", "jpeg", "svg", "gif", "webp"] {
                let q = p.with_extension(ext);
                if q.is_file() {
                    return Some(q);
                }
            }
        }
    }
    None
}

/// `%XX` を戻す（UTF-8 として読めなければ元のまま）
pub(super) fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Some(v) = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(v);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_string())
}

/// mermaid の図を罫線の文字で描く（行ごと。後ろの空白は除く）。幅 `avail` に収まらなければ、描けない図と同じく Err
fn draw_mermaid(src: &str, avail: usize, m: Metrics) -> Result<Vec<String>, String> {
    // 罫線が 2 桁になる端末（幅が曖昧な文字を 2 桁にする）では、ASCII で描く
    let format = if width_of("─", m) == 1 { mmdflux::OutputFormat::Text } else { mmdflux::OutputFormat::Ascii };
    // 知らない入力でパニックしても、プレビューごと落ちないように
    let drawn = std::panic::catch_unwind(|| mmdflux::render_diagram(src, format, &mmdflux::RenderConfig::default()))
        .map_err(|_| tr!("Cannot draw the diagram (mmdflux stopped)"))?
        .map_err(|e| {
            tr!("Cannot draw the diagram ({error})", error = e.to_string().lines().next().unwrap_or("").trim())
        })?;
    let mut lines: Vec<String> = drawn.lines().map(|l| l.trim_end().to_string()).collect();
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    while lines.first().is_some_and(|l| l.is_empty()) {
        lines.remove(0);
    }
    if lines.is_empty() {
        return Err(tr!("The diagram is empty"));
    }
    let wide = lines.iter().map(|l| width_of(l, m)).max().unwrap_or(0);
    if wide > avail {
        return Err(tr!(
            "The diagram is {width} columns wide and does not fit in the window ({available} columns)",
            width = wide,
            available = avail
        ));
    }
    Ok(lines)
}

impl Writer<'_> {
    fn face(&self) -> u8 {
        self.faces.last().copied().unwrap_or(face::NONE)
    }

    /// 画像の行を取る（各行は、入れ物の印と `indent` だけ。置き場の文字は描くときに置く）
    fn emit_image(&mut self, png: Png, indent: &str) {
        let col = self.prefix(true).1 + width_of(indent, self.m);
        let mut first = None;
        for _ in 0..png.rows {
            self.begin_line();
            first.get_or_insert(self.line);
            self.push(indent, face::NONE);
            self.newline();
        }
        if let Some(line) = first {
            self.out.images.push(PreviewImage { line, col, png });
        }
    }

    /// 段落の中の画像のファイルを画像にする（手元のファイルだけ。作れなければ None）
    fn image_file(&mut self, dest: &str) -> Option<Png> {
        let avail = self.width.saturating_sub(self.prefix(true).1).max(10);
        let im = self.find_image(dest)?;
        self.image_png(&im, avail)
    }

    /// 画像のファイルを、`avail` 桁に収まる画像にする（作ったものは覚えておく。収まっていれば、幅が変わっても同じもの）
    fn image_png(&mut self, im: &ImageFile, avail: usize) -> Option<Png> {
        let cell = self.images.as_ref()?.cell;
        let meta = std::fs::metadata(&im.path).ok()?;
        let key = (hash_of((&im.path, meta.len(), meta.modified().ok())), im.cols.min(avail), cell);
        self.cache.file(key, &im.path, im.size).ok()
    }

    /// 手元の画像のファイル（大きさが分からなければ None）
    fn find_image(&self, dest: &str) -> Option<ImageFile> {
        let io = self.images.as_ref()?;
        let path = local_image_path(dest, io.base.as_deref())?;
        let (w, h) = crate::image::size(&path).ok().filter(|(w, h)| *w > 0.0 && *h > 0.0)?;
        let cols = crate::image::fit(w, h, usize::MAX, io.cell).0;
        Some(ImageFile { path, size: (w, h), cols, alt: Vec::new() })
    }

    fn text(&mut self, s: &str) {
        let f = self.look(self.face());
        self.pieces.push(Piece::Text(s.to_string(), f));
    }

    /// 色 `face` の文字の見た目（リンクの中なら、そのリンクのもの）
    fn look(&self, face: u8) -> Look {
        Look { face, link: self.link }
    }

    /// 行き先 `url` のリンクを作る（文字は、返した見た目で書く）
    fn new_link(&mut self, url: String) -> Look {
        self.dests.push((url, Vec::new()));
        Look { face: face::LINK, link: Some(self.dests.len() - 1) }
    }

    /// 段落の中身を取り出す。そのまま書いてある URL はリンクにする
    fn take_pieces(&mut self) -> Vec<Piece> {
        let mut out: Vec<Piece> = Vec::new();
        for p in std::mem::take(&mut self.pieces) {
            // 文字は記号の所で分かれて届くので、つないでから探す
            match (out.last_mut(), p) {
                (Some(Piece::Text(s, f)), Piece::Text(t, g)) if *f == g => s.push_str(&t),
                (_, p) => out.push(p),
            }
        }
        let mut split = Vec::with_capacity(out.len());
        for p in out {
            match p {
                Piece::Text(s, f) if f.link.is_none() && ![face::COMMENT, face::CONSTANT].contains(&f.face) => {
                    let mut at = 0;
                    for r in super::links::bare_urls(&s) {
                        if at < r.start {
                            split.push(Piece::Text(s[at..r.start].to_string(), f));
                        }
                        let look = self.new_link(s[r.clone()].to_string());
                        split.push(Piece::Text(s[r.clone()].to_string(), look));
                        at = r.end;
                    }
                    if at < s.len() {
                        split.push(Piece::Text(s[at..].to_string(), f));
                    }
                }
                p => split.push(p),
            }
        }
        split
    }

    /// 文字を足す（色があれば、色の範囲も）
    fn push(&mut self, s: &str, look: impl Into<Look>) {
        let Look { face: f, link } = look.into();
        let a = self.out.text.len();
        self.out.text.push_str(s);
        let b = self.out.text.len();
        if let Some(parts) = link.and_then(|l| self.dests.get_mut(l)).map(|d| &mut d.1).filter(|_| a < b) {
            match parts.last_mut() {
                Some(r) if r.end == a => r.end = b,
                _ => parts.push(a..b),
            }
        }
        if f == face::NONE || a == b {
            return;
        }
        match self.out.spans.last_mut() {
            Some((r, g)) if r.end == a && *g == f => r.end = b,
            _ => self.out.spans.push((a..b, f)),
        }
    }

    fn newline(&mut self) {
        self.out.text.push('\n');
        self.line += 1;
    }

    /// 行の頭（入れ物の印）と、その幅。`first` なら、まだ最初の行を出していない入れ物は最初の行の印
    fn prefix(&self, first: bool) -> (Vec<(String, Look)>, usize) {
        let parts: Vec<(String, Look)> = self
            .containers
            .iter()
            .flat_map(|c| if first && !c.used { c.first.clone() } else { c.rest.clone() })
            .collect();
        let w = parts.iter().map(|(s, _)| width_of(s, self.m)).sum();
        (parts, w)
    }

    /// 中身の行を始める（空の行を入れ、元の位置を覚え、行の頭を書く）。中身に使える幅を返す
    fn begin_line(&mut self) -> usize {
        self.emit_blank();
        for id in std::mem::take(&mut self.anchors) {
            self.out.heads.push((id, self.out.text.len()));
        }
        if let Some(s) = self.src.take().map(|s| self.line_start_of(s))
            && self.out.map.last().is_none_or(|(p, _)| *p <= s)
        {
            self.out.map.push((s, self.line));
        }
        let (parts, w) = self.prefix(true);
        for (s, f) in &parts {
            self.push(s, *f);
        }
        for c in &mut self.containers {
            c.used = true;
        }
        self.width.saturating_sub(w).max(10)
    }

    /// 入れると決めた空の行を書く（入れ物の印は、その後ろの空白を除いて書く。引用の中なら │）。
    /// 入れ物を始める前にも呼ぶ（引用の前の空の行に │ を書かないため）
    fn emit_blank(&mut self) {
        if self.blank && !self.out.text.is_empty() {
            let (parts, _) = self.prefix(false);
            let s: String = parts.iter().map(|(s, _)| s.as_str()).collect();
            let t = s.trim_end().to_string();
            // 印の色（引用の │）
            let f = parts.iter().find(|(s, _)| !s.trim().is_empty()).map_or(face::NONE.into(), |p| p.1);
            self.push(&t, f);
            self.newline();
        }
        self.blank = false;
    }

    /// 元の位置 `at` の行の始まり
    fn line_start_of(&self, at: usize) -> usize {
        let i = self.line_starts.partition_point(|s| *s <= at);
        self.line_starts[i.saturating_sub(1)]
    }

    /// 次のブロックの元の位置（もう決まっていれば、そのまま。入れ物の始めの方が前）
    fn mark_src(&mut self, at: usize) {
        self.src.get_or_insert(at);
    }

    /// 溜めた段落の中身を折り返して書く
    fn flush(&mut self) {
        if self.pieces.is_empty() {
            return;
        }
        let atoms = atoms_of(&self.take_pieces());
        if atoms.is_empty() {
            return;
        }
        // 行の頭の幅は、まだ出していない最初の行の印か、その後の印か
        let first = self.width.saturating_sub(self.prefix(true).1).max(10);
        let rest = self.width.saturating_sub(self.prefix(false).1).max(10);
        let lines = break_lines(&atoms, self.m, |i| if i == 0 { first } else { rest });
        for r in lines {
            self.begin_line();
            for k in r.clone() {
                let a = &atoms[k];
                if k > r.start && space_before(Some(&atoms[k - 1]), a) {
                    self.push(" ", space_look(&atoms[k - 1], a));
                }
                self.push(&a.text, a.look);
            }
            self.newline();
        }
    }

    /// 横線（幅は桁）
    fn rule(&self, ch: char, ascii: char, cols: usize) -> String {
        let cw = width_of(&ch.to_string(), self.m);
        if cw == 1 { std::iter::repeat_n(ch, cols).collect() } else { std::iter::repeat_n(ascii, cols).collect() }
    }

    /// ブロックが終わった（次のブロックの前に空の行を入れる）
    fn end_block(&mut self) {
        self.flush();
        self.blank = true;
    }

    fn event(&mut self, ev: Event, range: Range<usize>) {
        if self.skip {
            if matches!(ev, Event::End(TagEnd::MetadataBlock(_))) {
                self.skip = false;
            }
            return;
        }
        if let Some(c) = &mut self.code {
            match ev {
                Event::Text(t) => {
                    c.src.push((c.text.len(), range.start));
                    c.text.push_str(&t);
                }
                Event::End(TagEnd::CodeBlock) => self.end_code(),
                _ => {}
            }
            return;
        }
        if let Some(h) = &mut self.html {
            match ev {
                Event::Html(t) | Event::Text(t) => h.push_str(&t),
                Event::End(TagEnd::HtmlBlock) => self.end_html(),
                _ => {}
            }
            return;
        }
        match ev {
            Event::Start(tag) => self.start(tag, range),
            Event::End(tag) => self.end(tag),
            Event::Text(t) => self.text(&t),
            Event::Code(t) => self.pieces.push(Piece::Word(t.to_string(), self.look(face::CONSTANT))),
            Event::InlineMath(t) | Event::DisplayMath(t) => {
                self.pieces.push(Piece::Text(t.to_string(), self.look(face::CONSTANT)))
            }
            Event::Html(t) | Event::InlineHtml(t) => {
                if let (Some(table), Some(span)) = (&mut self.table, Span::parse(&t)) {
                    table.span = span;
                    return;
                }
                if let Some(id) = t.strip_prefix(sink::ANCHOR) {
                    self.anchors.push(id.to_string());
                    return;
                }
                let tag = t.trim().to_ascii_lowercase().replace(' ', "");
                if matches!(tag.as_str(), "<br>" | "<br/>") {
                    self.pieces.push(Piece::Hard);
                } else {
                    self.pieces.push(Piece::Text(t.to_string(), self.look(face::COMMENT)));
                }
            }
            Event::FootnoteReference(l) => {
                let look = self.new_link(format!("#fn:{l}"));
                self.pieces.push(Piece::Text(format!("[{l}]"), look));
            }
            Event::SoftBreak => self.pieces.push(Piece::Soft),
            Event::HardBreak => self.pieces.push(Piece::Hard),
            Event::Rule => {
                self.flush();
                self.mark_src(range.start);
                let avail = self.begin_line();
                let r = self.rule('─', '-', avail);
                self.push(&r, face::MARKUP);
                self.newline();
                self.blank = true;
            }
            Event::TaskListMarker(done) => {
                if let Some(c) = self.containers.last_mut().filter(|c| c.item && !c.used) {
                    let mark = if done { "[x] " } else { "[ ] " };
                    c.first = vec![(mark.into(), face::KEYWORD.into())];
                    c.rest = vec![(" ".repeat(mark.len()), face::NONE.into())];
                }
            }
        }
    }

    fn start(&mut self, tag: Tag, range: Range<usize>) {
        match tag {
            Tag::Paragraph => {
                self.flush();
                self.mark_src(range.start);
            }
            Tag::Heading { level, id, .. } => {
                self.heading_id = id.map(|i| i.to_string());
                self.flush();
                self.mark_src(range.start);
                self.heading = Some(level);
                self.faces.push(face::heading(level as usize));
            }
            Tag::BlockQuote(kind) => {
                self.flush();
                self.mark_src(range.start);
                self.emit_blank();
                let bar = self.rule('│', '|', 1);
                let p = vec![(format!("{bar} "), face::MARKUP.into())];
                self.containers.push(Container { first: p.clone(), rest: p, used: false, item: false });
                if let Some(k) = kind {
                    let label = match k {
                        BlockQuoteKind::Note => "Note",
                        BlockQuoteKind::Tip => "Tip",
                        BlockQuoteKind::Important => "Important",
                        BlockQuoteKind::Warning => "Warning",
                        BlockQuoteKind::Caution => "Caution",
                    };
                    self.begin_line();
                    self.push(label, face::KEYWORD);
                    self.newline();
                }
            }
            Tag::CodeBlock(kind) => {
                self.flush();
                self.mark_src(range.start);
                let name = match &kind {
                    CodeBlockKind::Fenced(info) => {
                        info.split(|c: char| c.is_whitespace() || c == ',' || c == '{').next().unwrap_or("")
                    }
                    CodeBlockKind::Indented => "",
                };
                let name = name.trim_start_matches('.');
                let lang = if name.is_empty() { None } else { injection_grammar(name) };
                let mermaid = name.eq_ignore_ascii_case("mermaid");
                self.code = Some(Code { lang, mermaid, text: String::new(), src: Vec::new() });
            }
            Tag::HtmlBlock => {
                self.flush();
                self.mark_src(range.start);
                self.html = Some(String::new());
            }
            Tag::List(n) => {
                self.flush();
                self.lists.push(n);
            }
            Tag::Item => {
                self.flush();
                self.mark_src(range.start);
                let depth = self.lists.iter().filter(|l| l.is_none()).count();
                let bullet = match self.lists.last_mut() {
                    Some(Some(n)) => {
                        let b = format!("{n}.");
                        *n += 1;
                        b
                    }
                    _ => ["•", "◦", "▪"][depth.saturating_sub(1) % 3].to_string(),
                };
                let first = format!("{bullet} ");
                let w = width_of(&first, self.m);
                self.containers.push(Container {
                    first: vec![(first, face::MARKUP.into())],
                    rest: vec![(" ".repeat(w), face::NONE.into())],
                    used: false,
                    item: true,
                });
            }
            Tag::FootnoteDefinition(label) => {
                self.flush();
                self.mark_src(range.start);
                let mark = format!("[{label}]");
                let w = width_of(&mark, self.m) + 1;
                // 印から、本文の参照へ戻れる
                let look = self.new_link(format!("#fnref:{label}"));
                self.containers.push(Container {
                    first: vec![(mark, look), (" ".into(), face::NONE.into())],
                    rest: vec![(" ".repeat(w), face::NONE.into())],
                    used: false,
                    item: false,
                });
            }
            Tag::Table(aligns) => {
                self.flush();
                self.table = Some(Table { aligns, rows: Vec::new(), span: Span::default() });
            }
            Tag::TableHead => {
                if let Some(t) = &mut self.table {
                    t.rows.push((range.start, true, Vec::new()));
                }
            }
            Tag::TableRow => {
                if let Some(t) = &mut self.table {
                    t.rows.push((range.start, false, Vec::new()));
                }
            }
            Tag::TableCell => {}
            Tag::Emphasis => self.faces.push(face::EMPHASIS),
            Tag::Strong => self.faces.push(face::STRONG),
            Tag::Strikethrough => self.faces.push(face::STRIKE),
            Tag::Link { link_type, dest_url, .. } => {
                self.faces.push(face::LINK);
                self.dests.push((super::links::link_url(link_type, &dest_url), Vec::new()));
                self.link = Some(self.dests.len() - 1);
            }
            Tag::Image { dest_url, .. } => {
                // 画像を出せれば、終わったときに作ってみる（見出しの中は文字のまま）
                let draw = self.images.is_some() && self.heading.is_none();
                self.image = Some(PendingImage { dest: dest_url.to_string(), draw, at: self.pieces.len() });
                self.pieces.push(Piece::Text(tr!("[Image: "), self.look(face::MARKUP)));
                self.faces.push(face::COMMENT);
            }
            Tag::MetadataBlock(_) => self.skip = true,
            Tag::Superscript | Tag::Subscript => self.faces.push(self.face()),
            Tag::DefinitionList => self.flush(),
            // 説明のリスト: 語は太字、説明は 4 桁下げる
            Tag::DefinitionListTitle => {
                self.flush();
                self.mark_src(range.start);
                self.faces.push(face::STRONG);
            }
            Tag::DefinitionListDefinition => {
                self.flush();
                let p = vec![("    ".to_string(), face::NONE.into())];
                self.containers.push(Container { first: p.clone(), rest: p, used: false, item: false });
            }
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph => self.end_block(),
            TagEnd::Heading(_) => {
                self.faces.pop();
                // 見出しの文字の幅（下線の長さ）
                let w: usize = self
                    .pieces
                    .iter()
                    .map(|p| match p {
                        Piece::Text(s, _) | Piece::Word(s, _) => width_of(s, self.m),
                        _ => 1,
                    })
                    .sum();
                let level = self.heading.take();
                self.emit_blank();
                let at = self.out.text.len();
                self.flush();
                if let Some(id) = self.heading_id.take() {
                    self.out.heads.push((id, at));
                }
                let under = match level {
                    Some(HeadingLevel::H1) => Some(('═', '=')),
                    Some(HeadingLevel::H2) => Some(('─', '-')),
                    _ => None,
                };
                if let Some((ch, ascii)) = under {
                    let avail = self.begin_line();
                    let r = self.rule(ch, ascii, w.clamp(1, avail));
                    self.push(&r, face::MARKUP);
                    self.newline();
                }
                self.blank = true;
            }
            TagEnd::BlockQuote(_) => {
                self.flush();
                self.containers.pop();
                self.blank = true;
            }
            TagEnd::List(_) => {
                self.flush();
                self.lists.pop();
                // 項目の中の（入れ子の）リストの後ろは空けない
                if !self.containers.iter().any(|c| c.item) {
                    self.blank = true;
                }
            }
            TagEnd::Item | TagEnd::FootnoteDefinition => {
                self.flush();
                self.containers.pop();
                if matches!(tag, TagEnd::FootnoteDefinition) {
                    self.blank = true;
                }
            }
            TagEnd::TableCell => {
                let parts = cell_parts(self.take_pieces());
                if let Some(t) = &mut self.table {
                    let span = std::mem::take(&mut t.span);
                    if let Some(row) = t.rows.last_mut() {
                        row.2.push(Cell { parts, span });
                    }
                }
            }
            TagEnd::Table => self.end_table(),
            TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough | TagEnd::Link => {
                if tag == TagEnd::Link {
                    self.link = None;
                }
                self.faces.pop();
            }
            TagEnd::Superscript | TagEnd::Subscript => {
                self.faces.pop();
            }
            TagEnd::Image => {
                self.faces.pop();
                let pi = self.image.take();
                // 代替の文字が無ければ、ファイルの名前を見せる
                if let Some(pi) = pi.as_ref().filter(|pi| self.pieces.len() == pi.at + 1) {
                    self.pieces.push(Piece::Text(image_label(&pi.dest), self.look(face::COMMENT)));
                }
                self.pieces.push(Piece::Text("]".into(), self.look(face::MARKUP)));
                let Some(pi) = pi.filter(|pi| pi.draw) else { return };
                if self.table.is_some() {
                    // 列の幅が決まってから作る（end_table）
                    if let Some(im) = self.find_image(&pi.dest) {
                        let alt = atoms_of(&self.pieces.split_off(pi.at));
                        self.pieces.push(Piece::Image(ImageFile { alt, ..im }));
                    }
                } else if let Some(png) = self.image_file(&pi.dest) {
                    // 段落の前の部分を書き、画像を置く（後ろの部分は、画像の下の行に続ける）
                    self.pieces.truncate(pi.at);
                    self.flush();
                    self.emit_image(png, "");
                }
            }
            TagEnd::DefinitionList => self.end_block(),
            TagEnd::DefinitionListTitle => {
                self.faces.pop();
                self.flush();
            }
            TagEnd::DefinitionListDefinition => {
                self.flush();
                self.containers.pop();
                self.blank = true;
            }
            TagEnd::CodeBlock | TagEnd::HtmlBlock | TagEnd::TableHead | TagEnd::TableRow | TagEnd::MetadataBlock(_) => {
            }
        }
    }

    /// コードブロックを書く（2 桁下げる。文法があれば、その色は描くときに付ける）
    fn end_code(&mut self) {
        let Some(c) = self.code.take() else { return };
        if c.mermaid && self.mermaid {
            // 中身に使える幅（2 桁下げる）
            let avail = self.width.saturating_sub(self.prefix(true).1).max(10).saturating_sub(2);
            // 画像を出せれば画像（作れなければ文字の図）
            if let Some(io) = self.images.clone() {
                let key = (hash_of(("mermaid", &c.text)), avail, io.cell);
                if let Ok(png) = self.cache.get(key, || crate::image::mermaid(&c.text, avail, io.cell)) {
                    self.src = c.src.first().map(|&(_, s)| s);
                    self.emit_image(png, "  ");
                    self.blank = true;
                    return;
                }
            }
            match draw_mermaid(&c.text, avail, self.m) {
                Ok(lines) => {
                    self.src = c.src.first().map(|&(_, s)| s);
                    for l in lines {
                        self.begin_line();
                        self.push("  ", face::NONE);
                        self.push(&l, face::NONE);
                        self.newline();
                    }
                    self.blank = true;
                    return;
                }
                Err(why) => {
                    // 理由を書いてから、コードのまま出す
                    self.src = c.src.first().map(|&(_, s)| s);
                    self.begin_line();
                    self.push(&format!("[mermaid: {why}]"), face::COMMENT);
                    self.newline();
                }
            }
        }
        let mut text = c.text.as_str();
        if let Some(t) = text.strip_suffix('\n') {
            text = t;
        }
        let mut lines = Vec::new();
        let mut off = 0;
        for raw in text.split('\n') {
            // この行の元の位置
            let i = c.src.partition_point(|(k, _)| *k <= off);
            if let Some(&(k, s)) = i.checked_sub(1).map(|i| &c.src[i]) {
                self.src = Some(s + (off - k));
            }
            self.begin_line();
            self.push("  ", face::NONE);
            let at = self.out.text.len();
            let l = raw.strip_suffix('\r').unwrap_or(raw);
            // 文法の無い言語は、定数の色（文法があれば、描くときに文法の色で上書きする）
            self.push(l, face::CONSTANT);
            lines.push((at, off, l.len()));
            self.newline();
            off += raw.len() + 1;
        }
        if let Some(g) = c.lang {
            self.out.code.push(CodeBlock { grammar: g, code: c.text, lines, faces: None });
        }
        self.blank = true;
    }

    fn end_html(&mut self) {
        let Some(h) = self.html.take() else { return };
        for l in h.trim_end_matches('\n').split('\n') {
            self.begin_line();
            self.push(l.trim_end_matches('\r'), face::COMMENT);
            self.newline();
        }
        self.blank = true;
    }

    /// 表を書く（罫線で囲む）。表の幅は、中身に使える幅から左右の余白を除いた幅（ウィンドウの幅が変われば、
    /// 描き直して合わせる）。列の幅は中身の幅に比べて配り、収まらないセルは、セルの中で折り返す
    fn end_table(&mut self) {
        let Some(t) = self.table.take() else { return };
        let width_in = |r: &Vec<Cell>| r.iter().map(|c| c.span.cols).sum::<usize>();
        let first = t.rows.first().map_or(0, |r| width_in(&r.2));
        let single = |r: &Vec<Cell>| r.iter().all(|c| c.span == Span::default());
        // 列の数は、いちばん長い行（結合があれば、最初の行）
        let ncol = if t.rows.iter().all(|r| single(&r.2)) {
            t.rows.iter().map(|r| r.2.len()).max().unwrap_or(0)
        } else {
            first
        };
        let ncol = ncol.max(t.aligns.len());
        if ncol == 0 {
            return;
        }
        let m = self.m;
        let srcs: Vec<usize> = t.rows.iter().map(|r| r.0).collect();
        let heads: Vec<bool> = t.rows.iter().map(|r| r.1).collect();
        let n = srcs.len();
        let (mut cells, grid) = place(t.rows.into_iter().map(|r| (r.1, r.2)).collect(), ncol);
        // 列ごとの、中身の幅（折り返さないとき）と、長い語の幅
        let (mut nat, mut min) = (vec![1usize; ncol], vec![1usize; ncol]);
        // 1 列のセルから先に決め、いくつもの列にまたがるセルは、足りない分を配る
        let mut order: Vec<&Placed> = cells.iter().collect();
        order.sort_by_key(|c| c.span.cols);
        for c in order {
            let parts = c.parts.iter().map(|p| p.widths(m));
            let (w, longest) = parts.fold((0, 0), |a, b| (a.0.max(b.0), a.1.max(b.1)));
            let k = c.span.cols;
            for (cols, need) in [(&mut nat, w), (&mut min, longest)] {
                let cols = &mut cols[c.col..c.col + k];
                let lack = need.saturating_sub(cols.iter().sum::<usize>() + 3 * (k - 1));
                for (i, x) in cols.iter_mut().enumerate() {
                    *x += lack / k + usize::from(i < lack % k);
                }
            }
        }
        for (a, b) in nat.iter_mut().zip(&min) {
            *a = (*a).max(*b);
        }
        let avail = self.width.saturating_sub(self.prefix(true).1).max(10);
        // 狭ければ、表の余白も詰める
        let margin = self.table_margin.min(avail.saturating_sub(MIN_BODY - 4) / 2);
        let total = avail.saturating_sub(2 * margin);
        let widths = col_widths(&nat, &min, total.saturating_sub(1 + 3 * ncol));
        // セルの中身の幅（またぐ列の間の罫線も使う）
        let inner = |c: &Placed| widths[c.col..c.col + c.span.cols].iter().sum::<usize>() + 3 * (c.span.cols - 1);
        for c in &mut cells {
            let w = inner(c);
            for part in std::mem::take(&mut c.parts) {
                let atoms = match part {
                    Part::Text(atoms) => atoms,
                    Part::Image(im) => match self.image_png(&im, w) {
                        Some(png) => {
                            let line = c.lines.len();
                            c.lines.resize(line + png.rows, Vec::new());
                            c.images.push((line, png));
                            continue;
                        }
                        None => im.alt,
                    },
                };
                let atoms = cut_long(atoms, w, m);
                c.lines.extend(break_lines(&atoms, m, |_| w).into_iter().map(|l| line_runs(&atoms, l)));
            }
        }
        let rule_after = |r: usize| r + 1 < n && (heads[r] || self.table_rules);
        // 行の高さ。いくつもの行にまたがるセルが収まらなければ、最後の行を伸ばす
        let mut height = vec![1usize; n];
        let mut order: Vec<&Placed> = cells.iter().collect();
        order.sort_by_key(|c| c.span.rows);
        for c in order {
            let last = c.row + c.span.rows - 1;
            let room = height[c.row..=last].iter().sum::<usize>() + (c.row..last).filter(|r| rule_after(*r)).count();
            height[last] += c.lines.len().saturating_sub(room);
        }
        // 行の始まりの、表の中の行の番号（罫線の行も数える）
        let mut at = vec![0usize; n];
        for r in 1..n {
            at[r] = at[r - 1] + height[r - 1] + usize::from(rule_after(r - 1));
        }
        let boxed = width_of("─", m) == 1 && width_of("│", m) == 1;
        let (h, v) = if boxed { ("─", "│") } else { ("-", "|") };
        // セルの幅から、幅 `w` の中身の左右の空き
        let pads = |c: &Placed, w: usize| {
            let pad = inner(c).saturating_sub(w);
            match c.span.align.or(t.aligns.get(c.col).copied()) {
                Some(Alignment::Right) => (pad, 0),
                Some(Alignment::Center) => (pad / 2, pad - pad / 2),
                _ => (0, pad),
            }
        };
        // セルの画像の、表の中の行と桁
        let mut images: Vec<(usize, usize, Png)> = Vec::new();
        for c in &cells {
            // 上の罫線、左の罫線と空白の分だけずれる
            let x = widths[..c.col].iter().map(|w| w + 3).sum::<usize>() + 2;
            images.extend(c.images.iter().map(|(k, p)| (1 + at[c.row] + k, x + pads(c, p.cols).0, p.clone())));
        }
        images.sort_by_key(|i| (i.0, i.1));
        // セルの、表の中の行 `y` に出る分（左右の空白も）
        let content = |c: &Placed, y: usize| -> Vec<(String, Look)> {
            let empty = Vec::new();
            let line = c.lines.get(y - at[c.row]).unwrap_or(&empty);
            let (l, r) = pads(c, runs_width(line, m));
            let mut out = vec![(" ".repeat(l + 1), face::NONE.into())];
            for (s, f) in line {
                let bold = c.head && f.face == face::NONE && !s.trim().is_empty();
                out.push((s.clone(), if bold { Look { face: face::STRONG, ..*f } } else { *f }));
            }
            out.push((" ".repeat(r + 1), face::NONE.into()));
            out
        };
        // 行 `r` と次の行の間の罫線（None は表の上と下の端）。またがるセルの所には、その中身を出す
        let rule = |above: Option<usize>, below: Option<usize>| -> Vec<(String, Look)> {
            let edge =
                |r: Option<usize>, c: usize| r.is_some_and(|r| c == 0 || c == ncol || grid[r][c - 1] != grid[r][c]);
            let line_at = |c: usize| match (above, below) {
                (Some(a), Some(b)) => grid[a][c] != grid[b][c],
                _ => true,
            };
            let mut out = Vec::new();
            let mut c = 0;
            while c <= ncol {
                let j = junction(edge(above, c), edge(below, c), c > 0 && line_at(c - 1), c < ncol && line_at(c));
                let j = if boxed {
                    j.to_string()
                } else {
                    let plain = match j {
                        '─' => "-",
                        '│' => "|",
                        _ => "+",
                    };
                    plain.to_string()
                };
                out.push((j, face::MARKUP.into()));
                if c == ncol {
                    break;
                }
                if line_at(c) {
                    out.push((h.repeat(widths[c] + 2), face::MARKUP.into()));
                    c += 1;
                } else {
                    let a = above.expect("端ではない");
                    let cell = &cells[grid[a][c]];
                    out.extend(content(cell, at[a] + height[a]));
                    c += cell.span.cols;
                }
            }
            out
        };
        let mut lines = vec![(None, rule(None, (n > 0).then_some(0)))];
        for r in 0..n {
            for k in 0..height[r] {
                let mut out = Vec::new();
                let mut c = 0;
                while c < ncol {
                    let cell = &cells[grid[r][c]];
                    out.push((v.to_string(), face::MARKUP.into()));
                    out.extend(content(cell, at[r] + k));
                    c += cell.span.cols;
                }
                out.push((v.to_string(), face::MARKUP.into()));
                lines.push(((k == 0).then_some(srcs[r]), out));
            }
            if rule_after(r) {
                lines.push((None, rule(Some(r), Some(r + 1))));
            }
        }
        lines.push((None, rule(n.checked_sub(1), None)));
        let left = self.prefix(true).1 + margin;
        let mut images = images.into_iter().peekable();
        for (y, (src, runs)) in lines.into_iter().enumerate() {
            if src.is_some() {
                self.src = src;
            }
            self.begin_line();
            while let Some((_, x, png)) = images.next_if(|i| i.0 == y) {
                self.out.images.push(PreviewImage { line: self.line, col: left + x, png });
            }
            self.push(&" ".repeat(margin), face::NONE);
            for (s, f) in runs {
                self.push(&s, f);
            }
            self.newline();
        }
        self.blank = true;
    }
}

// ---------------------------------------------------------------------------
// エディタ
// ---------------------------------------------------------------------------

/// プレビューの名前
fn preview_name(source: &str) -> String {
    format!("*Preview: {source}*")
}

impl Editor {
    /// M-x preview（と markdown-preview、asciidoc-preview、latex-preview）: いまの文書のバッファ（Markdown、
    /// AsciiDoc、LaTeX）のプレビューを隣のウィンドウに出す。`want` はそのコマンドが扱う言語（None ならどれでも）
    pub(super) fn doc_preview(&mut self, id: u32, want: Option<Doc>) -> Result<(), String> {
        let cur = self.views[&id].buf;
        // プレビューの中なら、描き直すだけ
        let source = match &self.bufs[&cur].preview {
            Some(p) => p.source,
            None => cur,
        };
        let src = self.bufs.get(&source).ok_or_else(|| tr!("The original buffer does not exist"))?;
        let doc = src.lang.and_then(|l| Doc::of_lang(l.name));
        if src.preview.is_none() && (doc.is_none() || want.is_some_and(|w| Some(w) != doc)) {
            let what = match want {
                Some(Doc::Markdown) => "Markdown".into(),
                Some(Doc::Asciidoc) => "AsciiDoc".into(),
                Some(Doc::Latex) => "LaTeX".into(),
                Some(Doc::Org) => "Org".into(),
                None => tr!("Markdown, AsciiDoc, LaTeX or Org"),
            };
            return Err(tr!("{name} is not a {what} buffer", name = src.name, what));
        }
        let p = self.preview_buffer(source);
        if !self.views[&id].shows(p) {
            if self.views[&id].wins.others.is_empty() {
                let side = self.preview_side(id);
                if self.split_window(id, side).is_ok() || (side && self.split_window(id, false).is_ok()) {
                    self.mark_popped(id);
                }
            }
            self.show_in_other_window(id, p);
        }
        if let Some(pv) = self.bufs.get_mut(&p).and_then(|e| e.preview.as_mut()) {
            pv.drawn = None;
            pv.followed.clear();
        }
        self.preview_tick(Instant::now());
        Ok(())
    }

    /// 元のバッファ `source` のプレビューのバッファ（無ければ作る。描くのは、出してから）
    fn preview_buffer(&mut self, source: u32) -> u32 {
        match self.preview_of(source) {
            Some(p) => p,
            None => {
                let name = preview_name(&self.bufs[&source].name);
                let p = self.create_buffer(&name, Buffer::new());
                let follow = self.global.markdown_preview_follow;
                let e = self.bufs.get_mut(&p).expect("作った");
                e.read_only = true;
                e.preview = Some(PreviewBuf::new(source, follow));
                p
            }
        }
    }

    /// `syake --preview`: 開いたファイルのプレビューを、画面いっぱいに出す。開くかや、自動保存から戻すかを尋ねて
    /// いれば、答えを待つ
    pub fn want_preview(&mut self, id: u32, path: &Path) {
        if let Some(v) = self.views.get_mut(&id) {
            v.want_preview.push(path.to_path_buf());
            self.show_wanted_preview(id);
        }
    }

    pub fn show_wanted_preview(&mut self, id: u32) {
        while let Some(v) = self.views.get_mut(&id)
            && v.mini.is_none()
            && !v.want_preview.is_empty()
        {
            let path = v.want_preview.remove(0);
            // 開かないと答えた、開けなかった
            let Some(b) = self.buffer_of_path(&path) else { continue };
            self.switch_to(id, b);
            let e = &self.bufs[&b];
            if e.lang.and_then(|l| Doc::of_lang(l.name)).is_none() {
                self.echo(
                    id,
                    tr!(
                        "{name} is opened without a preview (only Markdown, AsciiDoc, LaTeX and Org have one)",
                        name = e.name
                    ),
                );
                continue;
            }
            let _ = self.delete_other_windows(id);
            self.show_preview_here(id, b);
        }
    }

    /// 選んでいるウィンドウに、`source` のプレビューを出す
    pub(super) fn show_preview_here(&mut self, id: u32, source: u32) {
        let p = self.preview_buffer(source);
        self.switch_to(id, p);
        self.preview_tick(Instant::now());
    }

    /// プレビューを右に出すか（false なら下に）。設定の `markdown.preview_split` が `"auto"` なら、端末の画面全体が
    /// 縦長なら下に、横長（正方形も）なら右に。セルの画素の大きさが分からなければ、縦が横の 2 倍とみなす
    fn preview_side(&self, id: u32) -> bool {
        match self.global.markdown_preview_split.as_str() {
            "auto" => {
                let t = &self.views[&id].term;
                let (w, h) = match t.image.cell {
                    (0, _) | (_, 0) => (1, 2),
                    cell => cell,
                };
                u32::from(t.cols) * u32::from(w) >= u32::from(t.rows) * u32::from(h)
            }
            s => s == "right",
        }
    }

    /// 元のバッファ `source` のプレビュー
    pub(super) fn preview_of(&self, source: u32) -> Option<u32> {
        self.bufs.values().find(|e| e.preview.as_ref().is_some_and(|p| p.source == source)).map(|e| e.id)
    }

    /// M-x markdown-preview-toggle-follow: プレビューの追従を切り替える（元のバッファでもプレビューでも）
    pub(super) fn markdown_preview_toggle_follow(&mut self, id: u32) -> Result<(), String> {
        let cur = self.views[&id].buf;
        let p = if self.bufs[&cur].preview.is_some() { Some(cur) } else { self.preview_of(cur) };
        let p = p.ok_or_else(|| tr!("This buffer has no preview (M-x preview shows it)"))?;
        let pv = self.bufs.get_mut(&p).and_then(|e| e.preview.as_mut()).expect("プレビュー");
        pv.follow = !pv.follow;
        pv.followed.clear();
        let msg = if pv.follow { tr!("Preview follow mode: on") } else { tr!("Preview follow mode: off") };
        self.echo(id, msg);
        self.preview_tick(Instant::now());
        Ok(())
    }

    /// M-x markdown-preview-toggle-split: プレビューのウィンドウの分け方を、左右と上下で切り替える
    /// （元のバッファでもプレビューでも。分けた大きさは半分に戻す）
    pub(super) fn markdown_preview_toggle_split(&mut self, id: u32) -> Result<(), String> {
        let cur = self.views[&id].buf;
        let p = if self.bufs[&cur].preview.is_some() { Some(cur) } else { self.preview_of(cur) };
        let p = p.ok_or_else(|| tr!("This buffer has no preview (M-x preview shows it)"))?;
        let v = &self.views[&id];
        let w = if v.buf == p { Some(v.wins.sel) } else { v.other_window_showing(p) };
        let w = w.ok_or_else(|| tr!("No preview is shown (M-x preview shows it)"))?;
        let v = self.views.get_mut(&id).expect("ある");
        let side = v.wins.layout.flip(w).ok_or_else(|| tr!("The preview window is not split"))?;
        v.last = None;
        self.echo(id, if side { tr!("Placed the preview side by side") } else { tr!("Placed the preview below") });
        // 幅が変わったので描き直す
        self.preview_tick(Instant::now());
        Ok(())
    }

    /// プレビューの RET: その所を元のバッファで見せる
    pub(super) fn markdown_preview_goto_source(&mut self, id: u32) -> Result<(), String> {
        let cur = self.views[&id].buf;
        let line = self.cur(id).buf.line_of(self.point(id));
        let pv = self.bufs[&cur].preview.as_ref().ok_or_else(|| tr!("Not a preview"))?;
        let source = pv.source;
        let at = pv.source_for(line).unwrap_or(0);
        if !self.bufs.contains_key(&source) {
            return Err(tr!("The original buffer does not exist"));
        }
        // 元のバッファを出しているウィンドウがあれば、そこへ移る
        let w = self.views[&id].other_window_showing(source);
        match w {
            Some(w) => self.select_window(id, w),
            None => self.switch_to(id, source),
        }
        let at = at.min(self.cur(id).buf.len_bytes());
        self.set_point(id, at);
        self.recenter_if_needed(id, at);
        Ok(())
    }

    /// プレビューの g: 描き直す
    pub(super) fn preview_refresh(&mut self, id: u32) -> bool {
        let cur = self.views[&id].buf;
        let Some(pv) = self.bufs.get_mut(&cur).and_then(|e| e.preview.as_mut()) else { return false };
        pv.drawn = None;
        self.preview_tick(Instant::now());
        true
    }

    /// プレビューを描き直す（元が変わって止まってから少し経った、幅が変わった）、追従する。
    /// 次に呼んでほしい時刻を返す
    pub fn preview_tick(&mut self, now: Instant) -> Option<Instant> {
        let delay = Duration::from_millis(self.global.markdown_preview_delay_ms);
        let ps: Vec<u32> = self.bufs.values().filter(|e| e.preview.is_some()).map(|e| e.id).collect();
        let mut next: Option<Instant> = None;
        for p in ps {
            let source = self.bufs[&p].preview.as_ref().expect("上で選んだ").source;
            let Some(ver) = self.bufs.get(&source).map(|e| e.buf.version()) else { continue };
            // 出しているウィンドウの幅（どのビューにも出ていなければ描かない）
            let Some(layout) = self.preview_layout(p) else { continue };
            let pv = self.bufs.get_mut(&p).and_then(|e| e.preview.as_mut()).expect("ある");
            if pv.seen != Some(ver) {
                pv.seen = Some(ver);
                pv.changed_at = Some(now);
            }
            let redraw = match pv.drawn {
                None => true,
                Some((_, l)) if l != layout => true,
                Some((v, _)) if v == ver => false,
                Some(_) => {
                    let due = pv.changed_at.unwrap_or(now) + delay;
                    if now >= due {
                        true
                    } else {
                        next = Some(next.map_or(due, |n| n.min(due)));
                        false
                    }
                }
            };
            if redraw {
                self.preview_draw(p, source, layout);
            }
            self.preview_follow(p, source);
        }
        next
    }

    /// プレビューを出しているウィンドウの、中身の幅と、幅の決め方（最初に見つけたもの）
    /// 画像を出すなら、そのビューの端末のセルの画素（出さなければ None）
    fn preview_layout(&mut self, p: u32) -> Option<Layout> {
        let margins = Margins {
            body: self.global.markdown_preview_margin,
            table: self.global.markdown_preview_table_margin,
            rules: self.global.markdown_preview_table_rules,
        };
        let ids: Vec<u32> = self.views.keys().copied().collect();
        for id in ids {
            let v = &self.views[&id];
            let w = if v.buf == p { Some(v.wins.sel) } else { v.other_window_showing(p) };
            if let Some(w) = w {
                let width = self.in_window(id, w, |ed, id| ed.cols(id));
                return Some(Layout {
                    width: width.saturating_sub(1),
                    m: self.metrics(id),
                    img: self.view_images(id),
                    margins,
                });
            }
        }
        None
    }

    /// ビューの選んでいるウィンドウに見えている、プレビューの画像の行。見えている画像を、まだ送っていなければ
    /// 送る命令を溜める
    pub(super) fn preview_image_rows(&mut self, id: u32) -> (bool, HashMap<usize, Vec<ImageRow>>) {
        let mut map: HashMap<usize, Vec<ImageRow>> = HashMap::new();
        let Some((direct, _)) = self.view_image_mode(id) else { return (false, map) };
        let v = &self.views[&id];
        let (buf, top, h) = (v.buf, v.top.line, v.text_rows());
        let Some(pv) = self.bufs.get(&buf).and_then(|e| e.preview.as_ref()) else { return (direct, map) };
        let shown: Vec<PreviewImage> =
            pv.out.images.iter().filter(|im| im.line < top + h && im.line + im.png.rows > top).cloned().collect();
        let slots = &mut self.views.get_mut(&id).expect("ある").imgs;
        slots.set_direct(direct);
        for im in shown {
            let slot = slots.slot(&im.png);
            for r in 0..im.png.rows {
                map.entry(im.line + r).or_default().push(ImageRow { slot, row: r, col: im.col, cols: im.png.cols });
            }
        }
        (direct, map)
    }

    /// 溜めた画像の命令（描画の前に送る）
    pub fn take_image_msgs(&mut self, id: u32) -> Vec<ImageMsg> {
        self.views.get_mut(&id).map(|v| std::mem::take(&mut v.imgs.pending)).unwrap_or_default()
    }

    /// このビューに画像を出せるなら、端末のセルの画素（設定の `markdown.preview_images`）
    pub(super) fn view_images(&self, id: u32) -> Option<(u16, u16)> {
        self.view_image_mode(id).map(|(_, cell)| cell)
    }

    /// このビューの画像の出し方（その場に置くか、セルの画素）。設定が "auto" なら、置き場の文字を先に選ぶ
    fn view_image_mode(&self, id: u32) -> Option<(bool, (u16, u16))> {
        self.image_mode(id, &self.global.markdown_preview_images)
    }

    /// 埋め込みの端末の画像の出し方（プレビューと同じ。プレビューで切っていれば "auto"）
    pub(super) fn terminal_image_mode(&self, id: u32) -> Option<(bool, (u16, u16))> {
        let how = self.global.markdown_preview_images.as_str();
        self.image_mode(id, if how == "none" { "auto" } else { how })
    }

    fn image_mode(&self, id: u32, how: &str) -> Option<(bool, (u16, u16))> {
        let caps = self.views.get(&id)?.term.image;
        let direct = match how {
            "placeholder" => false,
            "direct" => true,
            "none" => return None,
            _ if caps.placeholder => false,
            _ if caps.direct => true,
            _ => return None,
        };
        Some((direct, caps.cell))
    }

    fn preview_draw(&mut self, p: u32, source: u32, layout: Layout) {
        let Layout { width, m, img, margins } = layout;
        let text = self.bufs[&source].buf.text();
        let ver = self.bufs[&source].buf.version();
        let base = self.bufs[&source].file.as_ref().and_then(|f| f.path.parent().map(Path::to_path_buf));
        let doc = self.bufs[&source].lang.and_then(|l| Doc::of_lang(l.name)).unwrap_or_default();
        let how = Opts {
            doc,
            mermaid: self.global.markdown_preview_mermaid,
            images: img.map(|cell| ImageOpts { cell, base: base.clone() }),
            margins,
            base,
        };
        let e = self.bufs.get_mut(&p).expect("ある");
        let pv = e.preview.as_mut().expect("ある");
        // 描く所で万一 panic しても、編集のスレッドは止めない（その旨を書く）
        let cache = &mut pv.images;
        let out = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| render_with(&text, width, m, how, cache)))
            .unwrap_or_else(|_| Rendered {
                text: tr!("(The preview could not be drawn. Check the syntax of the document)\n"),
                ..Rendered::default()
            });
        let ours = e.buf.text();
        set_text(e, &ours, &out.text);
        let pv = e.preview.as_mut().expect("ある");
        // 端末に渡す URL は、syake が開くものと同じ決まりで確かめる
        let web = out.links.iter().filter_map(|(u, parts)| Some((super::links::check_url(u).ok()?, parts)));
        pv.web = web.flat_map(|(u, parts)| parts.iter().map(move |r| (r.clone(), u.clone()))).collect();
        pv.web.sort_by_key(|(r, _)| r.start);
        pv.out = out;
        pv.drawn = Some((ver, layout));
        pv.generation += 1;
    }

    /// 追従: 元のポイントのブロックを、元のウィンドウでのポイントの行と同じ高さに
    fn preview_follow(&mut self, p: u32, source: u32) {
        // 元を編集して、まだ描き直していなければ追従しない（元の位置と描いたときの位置がずれているので。
        // 描き直したら追従する）
        let ver = self.bufs[&source].buf.version();
        if !self.bufs[&p].preview.as_ref().is_some_and(|pv| pv.follow && pv.drawn.is_some_and(|d| d.0 == ver)) {
            return;
        }
        let ids: Vec<u32> = self.views.keys().copied().collect();
        for id in ids {
            let v = &self.views[&id];
            // 元のバッファを出しているウィンドウ（選んでいるものを先に）と、プレビューのウィンドウ
            let sw = if v.buf == source { Some(v.wins.sel) } else { v.other_window_showing(source) };
            let pw = if v.buf == p { Some(v.wins.sel) } else { v.other_window_showing(p) };
            let (Some(sw), Some(pw)) = (sw, pw) else { continue };
            // 元のウィンドウでの、ポイントの画面の行（折り返した分も数える）
            let (point, top, row) = self.in_window(id, sw, |ed, id| {
                let pt = ed.point(id);
                let (line, r, _) = ed.screen_pos(id, pt);
                let v = &ed.views[&id];
                let (top, h) = (v.top, v.text_rows());
                (pt, top.line, ed.rows_between(id, top, Top { line, row: r }, h))
            });
            let sb = &self.bufs[&source].buf;
            let bol = sb.line_start(sb.line_of(point));
            let pv = self.bufs.get_mut(&p).and_then(|e| e.preview.as_mut()).expect("ある");
            let key = (point, top, pv.generation);
            if pv.followed.get(&id) == Some(&key) {
                continue;
            }
            pv.followed.insert(id, key);
            let target = pv.first_line_for(point, bol);
            self.in_window(id, pw, |ed, id| {
                let h = ed.views[&id].text_rows();
                let b = &ed.cur(id).buf;
                let target = target.min(b.line_count().saturating_sub(1));
                let off = b.line_start(target);
                ed.set_point(id, off);
                let top = ed.retreat(id, Top { line: target, row: 0 }, row.min(h.saturating_sub(1)));
                ed.views.get_mut(&id).expect("ある").top = top;
                ed.recenter_if_needed(id, off);
            });
        }
    }
}

/// プレビューの中身を入れ替える（変わった所だけ。ポイントを留めておくため）。undo には残さない
fn set_text(e: &mut BufEntry, ours: &str, target: &str) {
    if ours != target {
        super::files::apply_diff(e, ours, target);
    }
    e.buf.clear_undo();
    e.buf.set_base();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asciidoc_の目次() {
        let how = Opts { doc: Doc::Asciidoc, ..Opts::default() };
        let r = |t: &str| render(t, 40, Metrics::default(), how.clone());
        let out = r(
            "= 題\n:toc:\n:toc-title: もくじ\n\n前。\n\n== 一 *強*\n\n----\n== コード\n----\n\n=== 一の一\n\n==== 深い\n\n== 二\n",
        );
        assert!(out.text.starts_with("題\n══\n\nもくじ\n\n• 一 強\n  ◦ 一の一\n• 二\n\n前。\n"), "{}", out.text);
        assert_eq!(out.links.iter().map(|l| l.0.as_str()).collect::<Vec<_>>(), ["#_一_強", "#_一の一", "#_二"]);
        // 置く所を決めたもの
        let out = r("= 題\n:toc: macro\n:toclevels: 1\n:toc-title: T\n\n前。\n\ntoc::[]\n\n== 一\n\n=== 一の一\n");
        assert_eq!(
            out.heads.iter().map(|h| &out.text[h.1..]).map(|t| t.lines().next().unwrap()).collect::<Vec<_>>(),
            ["一", "一の一"]
        );
        assert!(out.text.contains("前。\n\nT\n\n• 一\n\n一\n"), "{}", out.text);
        assert_eq!(r("= 題\n\n== 一\n").text, "題\n══\n\n一\n──\n");
    }

    fn r(md: &str) -> Rendered {
        render(md, 40, Metrics::default(), Opts::default())
    }

    /// `needle` の色
    fn face_of(out: &Rendered, needle: &str) -> u8 {
        let at = out.text.find(needle).unwrap_or_else(|| panic!("{needle} が無い:\n{}", out.text));
        out.spans.iter().find(|(r, _)| r.contains(&at)).map_or(face::NONE, |s| s.1)
    }

    #[test]
    fn 見出しと段落と強調() {
        let out = r("# Title\n\nSome *em* and **strong** and `code` and [link](http://x).\n\n## Sub\n\ntext\n");
        assert_eq!(
            out.text, "Title\n═════\n\nSome em and strong and code and link.\n\nSub\n───\n\ntext\n",
            "{}",
            out.text
        );
        assert_eq!(face_of(&out, "Title"), face::HEADING);
        assert_eq!(face_of(&out, "═"), face::MARKUP);
        assert_eq!(face_of(&out, "em "), face::EMPHASIS);
        assert_eq!(face_of(&out, "strong"), face::STRONG);
        assert_eq!(face_of(&out, "code"), face::CONSTANT);
        assert_eq!(face_of(&out, "link"), face::LINK);
        assert_eq!(face_of(&out, "Some"), face::NONE);
    }

    #[test]
    fn 段落は幅で折り返し_日本語の改行には空白を入れない() {
        let out = render("aaa bbb ccc ddd eee fff ggg hhh iii jjj\n", 20, Metrics::default(), Opts::default());
        assert_eq!(out.text, "aaa bbb ccc ddd eee\nfff ggg hhh iii jjj\n");
        let out = render("これは日本語の\n文章です。\n", 40, Metrics::default(), Opts::default());
        assert_eq!(out.text, "これは日本語の文章です。\n");
        // 全角の文字の前後で折り返し、句読点は行頭に置かない
        let out = render("あいうえおかきくけこさしすせ。そたちつてと\n", 20, Metrics::default(), Opts::default());
        assert_eq!(out.text, "あいうえおかきくけこ\nさしすせ。そたちつて\nと\n", "{}", out.text);
        let out = render("あいうえおかきくけこ。さしすせ\n", 20, Metrics::default(), Opts::default());
        assert_eq!(out.text, "あいうえおかきくけ\nこ。さしすせ\n", "{}", out.text);
    }

    #[test]
    fn リストと引用とタスク() {
        let out = r("- a\n- b\n  - c\n- [x] done\n- [ ] todo\n\n1. one\n2. two\n\n> quote\n> more\n");
        assert_eq!(out.text, "• a\n• b\n  ◦ c\n[x] done\n[ ] todo\n\n1. one\n2. two\n\n│ quote more\n", "{}", out.text);
        assert_eq!(face_of(&out, "[x]"), face::KEYWORD);
        assert_eq!(face_of(&out, "│"), face::MARKUP);
        // 長い項目は、印の後ろにそろえて折り返す
        let out = render("- aaaa bbbb cccc dddd eeee ffff\n", 20, Metrics::default(), Opts::default());
        assert_eq!(out.text, "• aaaa bbbb cccc\n  dddd eeee ffff\n");
        // インラインのコードは途中で折り返さない
        let out = render("aaaa bbbb cccc d `C-h k`\n", 20, Metrics::default(), Opts::default());
        assert_eq!(out.text, "aaaa bbbb cccc d\nC-h k\n");
    }

    #[test]
    fn コードブロックと表と横線と画像() {
        crate::test_ja();
        let out = r("```rust\nfn main() {}\n```\n\n---\n\n![alt](x.png)\n");
        assert_eq!(
            out.text, "  fn main() {}\n\n────────────────────────────────────────\n\n[画像: alt]\n",
            "{}",
            out.text
        );
        assert_eq!(out.code.len(), 1);
        assert_eq!(out.code[0].grammar, "rust");
        assert_eq!(out.code[0].lines, vec![(2, 0, 12)]);
        assert_eq!(face_of(&out, "alt"), face::COMMENT);
    }

    #[test]
    fn 表のセルを結合する() {
        let doc = |t: &str| {
            let how =
                Opts { doc: Doc::Asciidoc, margins: Margins { body: 0, table: 0, rules: true }, ..Opts::default() };
            render(t, 25, Metrics::default(), how).text
        };
        assert_eq!(
            doc("|===\n|A |B |C\n\n2+^|横 .2+|縦に長い文章がここに入ります\n|x |y\n3+|全部\n|===\n"),
            "\
┌───┬───┬───────────────┐
│ A │ B │ C             │
├───┴───┼───────────────┤
│  横   │ 縦に長い文章  │
├───┬───┤ がここに入り  │
│ x │ y │ ます          │
├───┴───┴───────────────┤
│ 全部                  │
└───────────────────────┘
"
        );
        // 列の数が合わない、書きかけの表でも落ちない
        for t in ["|===\n5+|a .9+|b\n|===", "|===\n.3+|a\n|===", "|===\n|a|b\n3+|c\n|===", "|===\n2+|\n|==="] {
            doc(t);
        }
    }

    #[test]
    fn 広い表では長い語を切って折り返す() {
        let out = r("| a | URL | c |\n|---|---|---|\n| x | https://example.com/a/very/long/path/to/page.html | yy |\n");
        for l in out.text.lines() {
            assert!(width_of(l, Metrics::default()) <= 40, "{}", out.text);
        }
        // 切っても 1 つのリンク
        let (url, parts) = &out.links[0];
        assert_eq!(url, "https://example.com/a/very/long/path/to/page.html");
        assert!(parts.len() > 1);
        assert_eq!(parts.iter().map(|p| &out.text[p.clone()]).collect::<String>(), *url);
        // 短い語の列は切らない
        assert!(out.text.contains(" yy "), "{}", out.text);
        assert_eq!(shrink(&[3, 50, 8], 30), [3, 19, 8]);
        assert_eq!(shrink(&[9, 9], 2), [4, 4], "これより狭くはしない");
    }

    #[test]
    fn 表はウィンドウの幅に広げ_狭ければセルの中で折り返す() {
        // 幅 30: 左右に 2 桁ずつ空け、表は 26 桁。列は中身の幅に比べて広げる（1 : 2）
        let md = "| a | bb |\n|---|---:|\n| 1 | 2 |\n";
        let out = render(md, 30, Metrics::default(), Opts::default());
        assert_eq!(
            out.text,
            "  ┌────────┬───────────────┐\n  │ a      │            bb │\n  ├────────┼───────────────┤\n  │ 1      │             2 │\n  └────────┴───────────────┘\n",
            "\n{}",
            out.text
        );
        assert!(out.text.lines().all(|l| width_of(l, Metrics::default()) == 28));
        assert_eq!(face_of(&out, "bb"), face::STRONG);
        // 狭ければ、長いセルを折り返す（語の途中では切らない）
        let out = render("| aaaa bbbb cccc | x |\n|---|---|\n| 1 | 2 |\n", 21, Metrics::default(), Opts::default());
        assert_eq!(
            out.text,
            "  ┌───────────┬───┐\n  │ aaaa bbbb │ x │\n  │ cccc      │   │\n  ├───────────┼───┤\n  │ 1         │ 2 │\n  └───────────┴───┘\n",
            "\n{}",
            out.text
        );
        // 幅が曖昧な文字を 2 桁にする端末では、表は ASCII の罫線
        let out = render("| a |\n|---|\n| 1 |\n", 20, Metrics { tab: 8, cjk: true }, Opts::default());
        assert!(out.text.starts_with("  +--------------+\n  | a            |\n  +--------------+\n"), "{}", out.text);
        // 行の間の罫線（折り返したセルの途中には引かない）
        let opts = Opts { margins: Margins { body: 0, table: 0, rules: true }, ..Opts::default() };
        let md = "| a | b |\n|---|---|\n| 1 | aaaaaaa bbbbbbb ccc |\n| 2 | y |\n";
        assert_eq!(
            render_with(md, 22, Metrics::default(), opts, &mut ImageCache::default()).text,
            "┌───┬────────────────┐\n│ a │ b              │\n├───┼────────────────┤\n│ 1 │ aaaaaaa        │\n\
             │   │ bbbbbbb ccc    │\n├───┼────────────────┤\n│ 2 │ y              │\n└───┴────────────────┘\n",
        );
    }

    #[test]
    fn 左右の余白をあけ_表はその内側に描く() {
        let how = |body, table| Opts { margins: Margins { body, table, rules: false }, ..Opts::default() };
        let md = "# T\n\naaa bbb ccc ddd eee fff ggg\n\n- x\n\n> q\n>\n> r\n\n---\n\n```\ncode\n```\n\n| a |\n|---|\n| 1 |\n";
        let out = render(md, 28, Metrics::default(), how(2, 3));
        assert_eq!(
            out.text,
            "  T\n  ═\n\n  aaa bbb ccc ddd eee fff\n  ggg\n\n  • x\n\n  │ q\n  │\n  │ r\n\n  ────────────────────────\n\n    code\n\n     ┌────────────────┐\n     │ a              │\n     ├────────────────┤\n     │ 1              │\n     └────────────────┘\n",
            "\n{}",
            out.text
        );
        // 0 なら空けない
        assert!(render(md, 28, Metrics::default(), how(0, 0)).text.contains("\n┌──────────────────────────┐\n"));
        // 狭ければ、本文の幅が残るように詰める
        let out = render(md, 22, Metrics::default(), how(10, 10));
        assert!(out.text.starts_with(" T\n"), "{}", out.text);
        assert!(out.text.lines().all(|l| width_of(l, Metrics::default()) <= 21), "{}", out.text);
    }

    #[test]
    fn 元の位置からプレビューの行を引く() {
        let md = "# T\n\npara\n\n```\nx\ny\n```\n";
        let out = r(md);
        let pv = PreviewBuf { out, ..PreviewBuf::new(0, true) };
        assert_eq!(pv.line_for(0), 0);
        assert_eq!(pv.line_for(md.find("para").unwrap()), 3);
        assert_eq!(pv.line_for(md.find("y").unwrap()), 6);
        assert_eq!(pv.source_for(6), Some(md.find("y").unwrap()));
        // リストの項目は、行の先頭（字下げの上）でも、その項目
        let md = "- a\n  - b\n  - c\n";
        let pv = PreviewBuf { out: r(md), ..PreviewBuf::new(0, true) };
        assert_eq!(pv.line_for(md.find("  - c").unwrap()), 2);
    }

    #[test]
    fn mermaid_は罫線の文字の図にする() {
        let md = "前\n\n```mermaid\nflowchart TD\n  A[エディタ] --> B[保存]\n```\n\n後\n";
        let out = r(md);
        assert!(
            out.text.contains("│ エディタ │") && out.text.contains("│ 保存 │") && out.text.contains("▼"),
            "{}",
            out.text
        );
        assert!(!out.text.contains("flowchart"), "{}", out.text);
        // 図の行は 2 桁下げ、前後に空の行
        assert!(out.text.starts_with("前\n\n  "), "{}", out.text);
        assert!(out.text.ends_with("\n\n後\n"), "{}", out.text);
        // 図の行から元の位置（コードブロックの中身の始まり）を引ける
        let at = md.find("flowchart").unwrap();
        let line = out.text[..out.text.find("エディタ").unwrap()].matches('\n').count();
        assert!(out.map.iter().any(|&(s, l)| s == at && l <= line), "{:?}", out.map);
        // 幅が曖昧な文字を 2 桁にする端末では ASCII で描く
        let cjk = render(md, 40, Metrics { tab: 8, cjk: true }, Opts::default());
        assert!(cjk.text.contains("エディタ") && !cjk.text.contains('│') && cjk.text.contains('|'), "{}", cjk.text);
        // 設定で切れば、コードのまま
        let off = render(md, 40, Metrics::default(), Opts { mermaid: false, ..Opts::default() });
        assert!(off.text.contains("  flowchart TD"), "{}", off.text);
    }

    #[test]
    fn 描けない_mermaid_と収まらない図はコードのまま出す() {
        crate::test_ja();
        let out = r("```mermaid\nnot a diagram ((\n```\n");
        assert!(out.text.starts_with("[mermaid: 図を描けなかった"), "{}", out.text);
        assert!(out.text.contains("  not a diagram (("), "{}", out.text);
        assert_eq!(face_of(&out, "[mermaid"), face::COMMENT);
        let wide = "```mermaid\nflowchart LR\n  A[とても長い名前の箱] --> B[もうひとつの長い名前の箱] --> C[三つ目の長い名前の箱]\n```\n";
        let out = r(wide);
        assert!(out.text.starts_with("[mermaid: 図の幅が "), "{}", out.text);
        assert!(out.text.contains("ウィンドウ（38 桁）に収まらない]"), "{}", out.text);
        assert!(out.text.contains("  flowchart LR"), "{}", out.text);
    }

    #[test]
    fn 手元の画像のファイルを画像にし_作れなければ文字のまま() {
        crate::test_ja();
        let dir = std::env::temp_dir().join(format!("syake-preview-image-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("img")).unwrap();
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="160" height="64"><rect width="160" height="64" fill="blue"/></svg>"#;
        std::fs::write(dir.join("img/a b.svg"), svg).unwrap();
        let how = Opts { images: Some(ImageOpts { cell: (8, 16), base: Some(dir.clone()) }), ..Opts::default() };
        let md = "前の文 ![青](img/a%20b.svg) 後の文\n\n![無い](img/none.png)\n\n![外](https://example.com/x.png)\n";
        let mut cache = ImageCache::default();
        let out = render_with(md, 40, Metrics::default(), how.clone(), &mut cache);
        // 160×64 の画像 → 20 桁、4 行。前の文、画像の行、後の文
        assert_eq!(out.images.len(), 1);
        assert_eq!((out.images[0].line, out.images[0].png.cols, out.images[0].png.rows), (1, 20, 4));
        assert!(out.text.starts_with("前の文\n\n\n\n\n後の文\n"), "{:?}", out.text);
        assert!(out.text.contains("[画像: 無い]") && out.text.contains("[画像: 外]"), "{}", out.text);
        // 作った画像は覚えておく（同じものは作り直さない）
        assert_eq!(cache.made.len(), 1);
        let again = render_with(md, 40, Metrics::default(), how, &mut cache);
        assert_eq!(again.images[0].png.key, out.images[0].png.key);
        // 画像を出さなければ、これまでどおり
        assert!(r(md).text.contains("[画像: 青]"));
        assert_eq!(local_image_path("data:image/png;base64,xx", Some(&dir)), None);
        assert_eq!(local_image_path("img/a b.svg", Some(&dir)), Some(dir.join("img/a b.svg")));
        assert_eq!(percent_decode("a%20b%E3%81%82"), "a bあ");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// 画像の置き場（行、桁、桁の数、行の数）。置き場が、文字の上でも空いていることを確かめる
    fn image_boxes(out: &Rendered) -> Vec<(usize, usize, usize, usize)> {
        let lines: Vec<Vec<char>> = out.text.lines().map(|l| l.chars().collect()).collect();
        let boxes = out.images.iter().map(|im| (im.line, im.col, im.png.cols, im.png.rows));
        boxes
            .inspect(|&(l, c, w, h)| {
                for line in &lines[l..l + h] {
                    assert!((c..c + w).all(|x| line.get(x).is_none_or(|c| *c == ' ')), "{}", out.text);
                }
            })
            .collect()
    }

    #[test]
    fn 表のセルの中の画像() {
        crate::test_ja();
        let dir = std::env::temp_dir().join(format!("syake-preview-cell-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let svg = |w: u32, h: u32| {
            format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}"><rect width="{w}" height="{h}" fill="blue"/></svg>"#
            )
        };
        std::fs::write(dir.join("a.svg"), svg(80, 48)).unwrap();
        std::fs::write(dir.join("b.svg"), svg(160, 32)).unwrap();
        std::fs::write(dir.join("壊.png"), "x").unwrap();
        let how = |doc| Opts {
            doc,
            images: Some(ImageOpts { cell: (8, 16), base: Some(dir.clone()) }),
            margins: Margins { body: 0, table: 0, rules: true },
            ..Opts::default()
        };
        let draw = |s: &str, w| render(s, w, Metrics::default(), how(Doc::Markdown));
        // 80×48 は 10 桁 3 行、160×32 は 20 桁 2 行。幅が足りれば、元の大きさのまま。文字は画像の下に続ける
        let md = "|A|B|\n|-|-:|\n|![](a.svg)|![](b.svg)|\n|x|![](a.svg) 後|\n";
        let out = draw(md, 37);
        assert_eq!(
            out.text,
            "\
┌────────────┬──────────────────────┐
│ A          │                    B │
├────────────┼──────────────────────┤
│            │                      │
│            │                      │
│            │                      │
├────────────┼──────────────────────┤
│ x          │                      │
│            │                      │
│            │                      │
│            │                   後 │
└────────────┴──────────────────────┘
"
        );
        assert_eq!(image_boxes(&out), [(3, 2, 10, 3), (3, 15, 20, 2), (7, 25, 10, 3)]);
        // 狭ければ、縦横の比を保って縮める
        let boxes = image_boxes(&draw(md, 27));
        assert_eq!(boxes.len(), 3);
        assert!(boxes[1].2 < 20 && boxes.iter().all(|b| b.1 + b.2 <= 25), "{boxes:?}");
        // 引用の中でも、桁が合う
        assert_eq!(image_boxes(&draw("> |A|\n> |-|\n> |![](a.svg)|\n", 40))[0].1, 4);
        // 作れなければ文字のまま。代替の文字が無ければ、ファイルの名前
        let out = draw("|A|\n|-|\n|![](壊.png)|\n|![](x/無%20い.png?a)|\n|![代替](https://e.com/x.png)|\n", 60);
        assert!(out.images.is_empty());
        for s in ["[画像: 壊.png]", "[画像: 無 い.png]", "[画像: 代替]"] {
            assert!(out.text.contains(s), "{s}: {}", out.text);
        }
        // 見出しの中は文字のまま
        let out = draw("# 題 ![](a.svg)\n", 60);
        assert!(out.images.is_empty() && out.text.starts_with("題 [画像: a.svg]\n"), "{}", out.text);
        // ほかの文書の表。行をまたぐセルの画像は、行の間の罫線の所にも続く
        let draw = |doc, s: &str| image_boxes(&render(s, 40, Metrics::default(), how(doc)));
        let src = "[cols=\"1,1\"]\n|===\n.3+|image:a.svg[]\n|x\n|y\n|image:b.svg[]\n|===\n";
        assert_eq!(draw(Doc::Asciidoc, src), [(1, 2, 10, 3), (5, 16, 20, 2)]);
        let src = "\\begin{tabular}{ll}a & \\includegraphics{a}\\\\\\end{tabular}\n";
        assert_eq!(draw(Doc::Latex, src).len(), 1);
        assert_eq!(draw(Doc::Org, "| A | [[file:a.svg]] |\n").len(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn adoc(s: &str) -> Rendered {
        render(s, 40, Metrics::default(), Opts { doc: Doc::Asciidoc, ..Opts::default() })
    }

    fn org(s: &str) -> Rendered {
        render(s, 40, Metrics::default(), Opts { doc: Doc::Org, ..Opts::default() })
    }

    #[test]
    fn org_の見出しと段落と書式() {
        let out = org(
            "#+TITLE: 題\n#+AUTHOR: 人\n#+STARTUP: x\n# コメント\n\n* TODO [#A] 節 :a:b:\nSCHEDULED: <2026-12-30 Wed>\n:PROPERTIES:\n:CUSTOM_ID: s\n:END:\nこれは *太字 /斜め/* と =x= と +消す+ 。\\\\\n次の行 $x^2$ \\alpha{}線 x_{i} snake_case -- [fn:1] [fn:: 文中]\n** COMMENT 出さない\nx\n** 出さない :noexport:\n*** y\n* DONE 終わり\n[[https://a.b][名前]] [[*節]] <2026-12-30 Wed> https://c.d/。\n\n[fn:1] 注。\n",
        );
        assert_eq!(
            out.text,
            "題\n══\n\n人\n\nTODO [#A] 節 :a:b:\n───────────────────\n\nSCHEDULED: <2026-12-30 Wed>\n\nこれは 太字 斜め と x と 消す 。\n次の行 x² α線 xᵢ snake_case – [1] [*1]\n\nDONE 終わり\n───────────\n\n名前 *節 <2026-12-30 Wed> https://c.d/。\n\n[1] 注。\n\n[*1] 文中\n"
        );
        assert_eq!((face_of(&out, "太字"), face_of(&out, "名前")), (face::STRONG, face::LINK));
        assert_eq!(
            out.links.iter().map(|l| l.0.as_str()).collect::<Vec<_>>(),
            ["#fn:1", "#fn:*1", "https://a.b", "#*節", "https://c.d/", "#fnref:1", "#fnref:*1"]
        );
    }

    #[test]
    fn org_のリストと表とブロック() {
        let out = org(
            "- [X] 一\n  続き\n  1. 子\n  2. 子\n\n- [ ] 二\n- 語 :: 説明\n\n\n| a | 数 |\n|---+---|\n| x | 1 |\n#+TBLFM: x\n\n#+begin_src rust\n  fn a() {}\n  ,* b\n#+end_src\n#+BEGIN_QUOTE\n引用\n#+END_QUOTE\n: 等幅\n#+begin_comment\nx\n#+end_comment\n-----\n#+begin_x 閉じない\n",
        );
        assert!(out.text.starts_with("[x] 一続き\n    1. 子\n    2. 子\n[ ] 二\n• 語 — 説明\n"), "{}", out.text);
        for s in ["fn a() {}", "* b", "引用", "等幅", "#+begin_x 閉じない"] {
            assert!(out.text.contains(s), "{s}: {}", out.text);
        }
        assert!(!out.text.contains("comment") && !out.text.contains("TBLFM") && !out.text.contains(",*"));
        let row = out.text.lines().find(|l| l.contains('x') && l.contains('1') && l.contains('│')).unwrap();
        assert!(row.trim_end().ends_with("1 │"), "数の列は右に: {row}");
    }

    #[test]
    fn 書きかけの_org_でも落ちない() {
        let src = "#+TITLE: t\n* TODO [#A] x :a:\n:P:\nx\n:END:\n*b /i* ~c~ [[a][b]] [fn:: x [y]] [fn:n:d] <<t>> <2026-12-30 Wed> @@html:x@@ x^{2} $a$ \\[b\\] \\to \\\\\n- a\n  - [ ] b :: c\n\n    d\n1) x\n|a|b\n|-\n|<r>|\n|\n#+begin_src c\nd\n#+end_src\n#+begin_verse\nあ\n#+end_verse\n\\begin{align}\na\n\\end{align}\n: f\n[fn:n] z\n#+INCLUDE: a\n#+CAPTION: c\n[[./a.png]]\n";
        for (i, _) in src.char_indices() {
            let part = &src[..i];
            assert!(std::panic::catch_unwind(|| org(part)).is_ok(), "{i} 文字目まで: {part:?}");
        }
    }

    fn tex(s: &str) -> Rendered {
        render(s, 40, Metrics::default(), Opts { doc: Doc::Latex, ..Opts::default() })
    }

    #[test]
    fn asciidoc_の見出しと段落と書式と属性() {
        let out = adoc(
            "= 題\n著者 <a@example.com>\n:p: syake\n\nこれは *{p}* と _強調_ と `x` と **語の途**中。\n行の終わり +\n次の行\n\n== 節 [[a]]\n\n// コメント\n本文 https://example.com[サイト] と <<a,節>>。footnote:[注。]\n",
        );
        assert_eq!(
            out.text,
            "題\n══\n\n著者 <a@example.com>\n\nこれは syake と 強調 と x と 語の途中。\n行の終わり\n次の行\n\n節\n──\n\n本文 サイト と 節。[1]\n\n[1] 注。\n"
        );
        assert_eq!(face_of(&out, "syake"), face::STRONG);
        assert_eq!(face_of(&out, "強調"), face::EMPHASIS);
        assert_eq!(face_of(&out, "x と 語"), face::CONSTANT);
        assert_eq!(face_of(&out, "サイト"), face::LINK);
    }

    #[test]
    fn asciidoc_の_csv_などの表() {
        let same = |a: &str, b: &str| assert_eq!(adoc(a).text, adoc(b).text, "{a}");
        let psv = "[%header]\n|===\n|名前 |値\n\n|りんご, 赤 |5\"\n|\"み\" かん |*2*\n|===\n";
        let csv = "名前,値\n\"りんご, 赤\",5\"\n\"\"\"み\"\" かん\", *2*\n";
        same(&format!("[%header,format=csv]\n|===\n{csv}|===\n"), psv);
        same(&format!("[%header]\n,===\n{csv},===\n"), psv);
        same(
            &format!("[%header,format=csv,separator=;]\n|===\n{}|===\n", csv.replace(',', ";").replace("; 赤", ", 赤")),
            psv,
        );
        same(&format!("[%header,format=tsv]\n|===\n{}|===\n", csv.replace(',', "\t").replace("\t 赤", ", 赤")), psv);
        let two = "|===\n|a |b:c\n\n|d |e\n|===\n";
        same("[format=dsv]\n|===\na:b\\:c\n\nd:e\n|===\n", two);
        same(":===\na:b\\:c\n\nd:e\n:===\n", two);
        same("[separator=¦]\n|===\n¦a ¦b:c\n\n¦d ¦e\n|===\n", two);
        // 引用符の中の改行と、閉じない引用符
        let t = adoc("[format=csv]\n|===\n\"x\n\ny\",1\nz,2\n|===\n").text;
        assert!(["x", "y", "z", "1", "2"].iter().all(|w| t.contains(w)), "{t}");
        assert!(adoc("[format=csv]\n|===\n\"x,1\nz,2\n|===\n").text.contains("z,2"));
    }

    #[test]
    fn asciidoc_のリストと説明のリストと注意書き() {
        let out = adoc(
            "* 一\n** 入れ子\n* [x] 済み\n\n//\n\n. 番号\n. 次\n\nCPU:: 中央\nメモリ::\n  主記憶\n\nNOTE: 注意。\n\n[TIP]\n====\nヒント。\n====\n",
        );
        assert_eq!(
            out.text,
            "• 一\n  ◦ 入れ子\n[x] 済み\n\n1. 番号\n2. 次\n\nCPU\n    中央\n\nメモリ\n    主記憶\n\n│ Note\n│ 注意。\n\n│ Tip\n│ ヒント。\n"
        );
        assert_eq!(face_of(&out, "CPU"), face::STRONG);
    }

    #[test]
    fn asciidoc_のコードと表と引用と画像() {
        crate::test_ja();
        let out = adoc(
            ".例\n[source,rust]\n----\nfn main() {}\n----\n\n[cols=\"1,>1\",options=\"header\"]\n|===\n|名前 |値\n|a |1\n|===\n\n[quote, 漱石]\n____\n智に働けば。\n____\n\nimage::img/logo.png[ロゴ]\n\ninclude::b.adoc[]\n\n[stem]\n++++\n\\alpha^2\n++++\n",
        );
        assert!(out.text.starts_with("例\n\n  fn main() {}\n\n  ┌"), "{}", out.text);
        assert_eq!(out.code.len(), 1);
        assert_eq!(out.code[0].grammar, "rust");
        assert!(out.text.contains("│ 名前") && out.text.contains("1 │"), "{}", out.text);
        assert!(out.text.contains("│ 智に働けば。\n│\n│ — 漱石\n"), "{}", out.text);
        assert!(out.text.contains("[画像: ロゴ]\n\n[include: b.adoc]\n\n  α²\n"), "{}", out.text);
        // 表の見出しの行（%header）と、文書のほかの所の見出しの行の決まり（最初の行の後ろが空の行）
        let t = adoc("|===\n|a |b\n\n|c |d\n|===\n");
        assert!(t.text.contains("├"), "{}", t.text);
        let t = adoc("|===\n|a |b\n|c |d\n|===\n");
        assert!(!t.text.contains("├"), "{}", t.text);
    }

    #[test]
    fn asciidoc_の_mermaid_のブロックは図にする() {
        let out = adoc("[mermaid]\n----\nflowchart LR\n  A --> B\n----\n");
        assert!(out.text.contains('┌'), "{}", out.text);
    }

    #[test]
    fn latex_のプリアンブルと見出しと段落() {
        let out = tex(concat!(
            "\\documentclass{article}\n\\usepackage{amsmath}\n\\title{題}\n\\author{A \\and B}\n",
            "\\begin{document}\n\\maketitle\n\\section{はじめに}\n",
            "これは \\textbf{太字} と \\emph{強調} と \\texttt{x} と {\\bfseries 切り替え}。\n",
            "日本語の\n文章。% コメント\n次の行は改行\\\\ここから。``引用''--と---\\footnote{注。}\n\n",
            "段落~2。\\LaTeX{} と \\'e。\n\\end{document}\n無視する\n",
        ));
        assert_eq!(
            out.text,
            "題\n══\n\nA, B\n\n1 はじめに\n──────────\n\nこれは 太字 と 強調 と x と 切り替え。日\n本語の文章。次の行は改行\nここから。“引用”–と—[1]\n\n段落 2。LaTeX と é。\n\n[1] 注。\n"
        );
        assert_eq!(face_of(&out, "太字"), face::STRONG);
        assert_eq!(face_of(&out, "切り替え"), face::STRONG);
        assert_eq!(face_of(&out, "強調"), face::EMPHASIS);
        // \begin{document} が無ければ、全体を本文として読む
        assert_eq!(tex("\\subsection{節}\n本文\n").text, "節\n\n本文\n");
    }

    #[test]
    fn latex_の番号と参照と目次() {
        let out = tex(concat!(
            "\\documentclass{article}\\newtheorem{thm}{定理}[section]\\newtheorem{lem}[thm]{補題}\\newcommand{\\R}{\\mathbb{R}}\n",
            "\\begin{document}\n\\tableofcontents\n\\section{一}\\label{s}\n\\subsection{中 $\\R$}\n\\section*{無し}\n\\section{二}\\label{t}\n",
            "節 \\ref{t}、\\ref{s}、式 \\eqref{b}、\\eqref{c}、\\ref{l}、\\ref{f}、\\ref{i}、\\ref{zz}、\\nameref{t}。\n",
            "\\begin{align}\na &= \\begin{cases}1\\\\2\\end{cases} \\\\\nb &= \\R \\label{b} \\\\\nc \\notag \\\\\nd \\label{c}\n\\end{align}\n",
            "\\begin{thm}あ\\end{thm}\\begin{lem}[名]\\label{l}い\\end{lem}\n",
            "\\begin{figure}\\caption{絵}\\label{f}\\end{figure}\n",
            "\\begin{enumerate}\\item x\\begin{enumerate}\\item y\\item\\label{i} z\\end{enumerate}\\end{enumerate}\n",
            "\\appendix\\section{付録}\n\\end{document}\n",
        ));
        let has = |t: &str| assert!(out.text.contains(t), "{t} が無い:\n{}", out.text);
        has("• 1 一\n  ◦ 1.1 中 ℝ\n• 2 二\n• A 付録\n\n1 一\n");
        has("\n無し\n────\n");
        has("節 2、1、式 (2)、(3)、2.2、1、1.2、\n[zz]、二。");
        assert!(!out.text.contains('{') || out.text.contains("{ 1"), "{}", out.text);
        // 言葉の付く参照（表示の言語による）
        let t = tex("\\begin{document}\\section{一}\\label{s}\\autoref{s} \\Cref{s,s}\\end{document}").text;
        assert!(t.contains("\nSection 1 Section 1, Section 1\n") || t.contains("\n1 節 1 節, 1 節\n"), "{t}");
        has("  2 (1)\n  b = ℝ (2)\n  c\n  d (3)\n");
        has("定理 2.1. あ\n\n補題 2.2 (名). い\n");
        has(" 1: 絵\n");
        // 目次から見出しへ
        assert_eq!(&out.text[out.heads.iter().find(|h| h.0 == "2 二").unwrap().1..][..5], "2 二");
        // 章のある文書と、断片
        let out = tex(
            "\\documentclass{jsbook}\\begin{document}\\chapter{甲}\\section{乙}\\begin{equation}x\\end{equation}\\end{document}",
        );
        assert_eq!(out.text, "1 甲\n════\n\n1.1 乙\n──────\n\n  x (1.1)\n");
        assert_eq!(tex("\\section{乙}\\ref{a}").text, "乙\n──\n\n[a]\n");
    }

    #[test]
    fn latex_の文献と画像の場所() {
        let dir = std::env::temp_dir().join(format!("syake-tex-bib-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("img")).unwrap();
        std::fs::write(dir.join("img/a.png"), "").unwrap();
        std::fs::write(
            dir.join("r.bib"),
            "@book{k, author={Donald Knuth}, title={{T}ex}, year=1984}\n@misc{a, author={Ann B and C D}, title={X}, year=2001}\n@misc{u, title={使わない}}\n",
        )
        .unwrap();
        let how = Opts { doc: Doc::Latex, base: Some(dir.clone()), ..Opts::default() };
        let r = |t: &str| render(t, 60, Metrics::default(), how.clone());
        let src = "\\graphicspath{{fig/}{img/}}\\cite{k}、\\cite[p.~3]{k,a}、\\citet{a}、\\cite{zz}\n\n\\includegraphics{a}\n\n\\bibliographystyle{STYLE}\\bibliography{r}\n";
        let out = r(&src.replace("STYLE", "plain"));
        assert!(out.text.starts_with("[2]、[2, 1, p. 3]、B and D [1]、[zz]\n"), "{}", out.text);
        assert!(out.text.ends_with("• [1] Ann B and C D. X. 2001.\n• [2] Donald Knuth. Tex. 1984.\n"), "{}", out.text);
        assert_eq!(face_of(&out, "Tex"), face::EMPHASIS);
        let out = r(&src.replace("STYLE", "unsrt"));
        assert!(out.text.contains("• [1] Donald Knuth"), "{}", out.text);
        assert_eq!(out.links.iter().filter(|l| l.0 == "#bib:k").count(), 2);
        // 文書の中の文献
        let out =
            r("\\cite{x,y}\n\\begin{thebibliography}{9}\\bibitem{x} あ\\bibitem[Y20]{y} い\\end{thebibliography}");
        assert!(out.text.starts_with("[1, Y20]\n"), "{}", out.text);
        assert!(out.text.ends_with("• [1] あ\n• [Y20] い\n"), "{}", out.text);
        assert_eq!(latex::place_in_files("\\bibliography{r}", Some(&dir), "bib:a"), Some((dir.join("r.bib"), 2)));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn latex_の分けたファイルと図の一覧と文献の体裁() {
        let dir = std::env::temp_dir().join(format!("syake-tex-split-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("ch")).unwrap();
        let w = |n: &str, t: &str| std::fs::write(dir.join(n), t).unwrap();
        w("pre.tex", "\\newcommand{\\R}{\\mathbb{R}}\\usepackage[round]{natbib}\n");
        w(
            "ch/a.tex",
            "\\section{甲}\\label{a}\nあ。\n\n\\begin{figure}\\caption[短い]{長い題}\\label{fa}\\end{figure}\n\nい。\n",
        );
        w(
            "ch/b.tex",
            "\\section{乙}\\label{b}\n$\\R$ と \\ref{a}。\\begin{table}\\caption{表の $x^2$}\\end{table}\\begin{figure}\\caption*{無番号}\\caption{二}\\end{figure}\n",
        );
        w(
            "r.bib",
            "@book{k, author={Donald Knuth}, title={T}, year=1984}\n@book{l, author={Donald Knuth}, title={U}, year=1984}\n@misc{a, author={Ann B and C D}, title={X}, year=2001}\n",
        );
        let how = Opts { doc: Doc::Latex, base: Some(dir.clone()), ..Opts::default() };
        let r = |t: &str| render(t, 60, Metrics::default(), how.clone());
        let src = "\\documentclass{article}\\input{pre}\n\\begin{document}\n\\listoffigures\\listoftables\n\\input{ch/a}\n\n\\include{ch/b}\n\\input{none}\n末。\n\\end{document}\n";
        let out = r(src);
        for t in [
            "• 1 短い\n• 2 二\n",
            "• 1 表の x²\n",
            "\n1 甲\n",
            "\n2 乙\n",
            "ℝ と 1。",
            " 1: 長い題\n",
            "\n無番号\n",
            " 2: 二\n",
            "[input: none]\n\n末。\n",
        ] {
            assert!(out.text.contains(t), "{t:?} が無い:\n{}", out.text);
        }
        // 一覧と参照の行き先
        let line = |id: &str| out.text[out.heads.iter().find(|h| h.0 == id).unwrap().1..].lines().next().unwrap();
        assert!(line("figure:2").ends_with(" 2: 二") && line("fa").ends_with(" 1: 長い題"), "{:?}", out.heads);
        assert_eq!((line("a"), line("b")), ("1 甲", "2 乙"));
        assert!(out.links.iter().any(|l| l.0 == "#figure:2"));
        // 分けたファイルから出たものは、\\input の行にある
        let at = src.find("\\input{ch/a}").unwrap();
        assert!(out.map.iter().filter(|m| m.0 == at).count() > 2, "{:?}", out.map);
        assert_eq!(latex::place_in_files(src, Some(&dir), "fa"), Some((dir.join("ch/a.tex"), 4)));

        // 文献の体裁
        let cite = |pre: &str, style: &str| {
            let t = r(&format!("{pre}\\cite{{k}}|\\cite[p.~3]{{l,a}}|\\citep{{k,a}}|\\citet{{k,a}}\n\n\\bibliographystyle{{{style}}}\\bibliography{{r}}\n")).text;
            t.replace('\n', " ")
        };
        let has = |t: String, want: &str| assert!(t.contains(want), "{want:?} が無い: {t}");
        has(cite("", "plain"), "[2]|[3, 1, p. 3]|[2, 1]|Knuth [2], B and D [1]");
        has(cite("", "alpha"), "[Knu84a]|[Knu84b, BD01, p. 3]|[Knu84a, BD01]|Knuth [Knu84a], B and D [BD01]");
        has(cite("", "apalike"), "[Knuth, 1984a]|[Knuth, 1984b; B and D, 2001, p. 3]|");
        let nat = cite("\\usepackage{natbib}", "plainnat");
        has(
            nat,
            "Knuth (1984a)|Knuth (1984b); B and D (2001, p. 3)|(Knuth, 1984a; B and D, 2001)|Knuth (1984a); B and D (2001)",
        );
        has(cite("\\usepackage[numbers]{natbib}", "plainnat"), "[2]|[3, 1, p. 3]|[2, 1]|Knuth [2], B and D [1]");
        has(cite("", "ieeetr"), "• [1] D. Knuth, T. 1984.");
        has(cite("", "apalike"), "• [Knuth, 1984a] Knuth, D. (1984a). T.");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn latex_の表のセルを結合する() {
        let out = tex(
            "\\begin{tabular}{lll}\\multicolumn{2}{c}{横} & c\\\\\\multirow{2}{*}{縦} & a & b\\\\ & d & e\\end{tabular}",
        );
        let cell = |l: usize| out.text.lines().nth(l).unwrap().matches('│').count();
        assert_eq!([cell(1), cell(2), cell(3)], [3, 4, 4], "{}", out.text);
    }

    #[test]
    fn latex_のリストと数式と表とコード() {
        let out = tex(concat!(
            "\\begin{itemize}\n  \\item 一\n  \\begin{enumerate}\\item 入れ子\\end{enumerate}\n  \\item 二\n\\end{itemize}\n",
            "\\begin{description}\\item[CPU] 中央\\end{description}\n",
            "式 $x_i^2$ と\n\\begin{equation}\n\\frac{a+b}{2} \\le \\sqrt{x} \\label{e}\n\\end{equation}\n",
            "\\begin{tabular}{|l|r|}\n\\hline\n名前 & 値 \\\\\n\\hline\na & 1 \\\\\n\\end{tabular}\n",
            "\\begin{lstlisting}[language=Python]\nprint(1)\n\\end{lstlisting}\n",
            "\\begin{quote}\n引用。\n\\end{quote}\n",
        ));
        assert!(
            out.text.starts_with("• 一\n  1. 入れ子\n• 二\n\nCPU\n    中央\n\n式 xᵢ² と\n\n  (a+b)/2 ≤ √x\n\n  ┌"),
            "{}",
            out.text
        );
        assert!(out.text.contains("│ 名前") && out.text.contains("├") && out.text.contains("1 │"), "{}", out.text);
        assert!(out.text.contains("\n  print(1)\n\n│ 引用。\n"), "{}", out.text);
        assert_eq!(out.code[0].grammar, "python");
        // 定理と証明（\newtheorem の見出し）。項目の中の空の行は改行
        let out = tex(concat!(
            "\\newtheorem{thm}{定理}\n\\begin{thm}[名前]\n本文。\n\\end{thm}\n",
            "\\begin{proof}\n明らか。\n\\end{proof}\n",
            "\\begin{itemize}\\item 一\n\n続き\n\n\\end{itemize}\n",
        ));
        assert_eq!(out.text, "定理 (名前). 本文。\n\nProof. 明らか。 ∎\n\n• 一\n  続き\n");
        assert_eq!(face_of(&out, "定理"), face::STRONG);
    }

    #[test]
    fn 書きかけの_asciidoc_と_latex_でも落ちない() {
        let adoc_src = "= 題\n:a: b\n\n*x _y `z` **w** #h# ^s^ ~t~ +p+ {a} \\* https://e.com[l] <<i,t>> footnote:[n] kbd:[C-x] menu:A[B>C] stem:[x^2] image:i.png[a]\n\n. a\n.. b\n* [x] c\n+\n----\nd\n----\n\nT:: d\n\n[cols=\"2*^\",%header]\n|===\n|a 2+|b\n|c\nd\n|===\n\n[NOTE]\n====\nn\n====\n\n[quote,a,b]\n____\nq\n____\n\n[stem]\n++++\n\\frac{a}{b}\n++++\n\n////\nc\n////\n";
        let tex_src = "\\documentclass{a}\\title{t}\\begin{document}\\maketitle\\section*{s}\\textbf{b \\emph{e}} {\\bf x} $a_{i}^{2}$ \\[ \\frac{1}{2} \\] \\footnote{f}\\newcommand{\\q}[2][z]{#1#2}\\q{a}\\cite[b]{c}\\tableofcontents\\begin{align}a\\\\b\\label{x}\\end{align}\\ref{x}\\multicolumn{2}{c}{d}\n\\begin{itemize}\\item a\\item[b] c\\end{itemize}\\begin{tabular}{lc}a&b\\\\\\hline c&d\\end{tabular}\\verb|x| \\begin{verbatim}\nv\n\\end{verbatim}\\'e~\\\\% c\n\\end{document}";
        for (src, doc) in [(adoc_src, Doc::Asciidoc), (tex_src, Doc::Latex)] {
            for (i, _) in src.char_indices() {
                let part = &src[..i];
                let r =
                    std::panic::catch_unwind(|| render(part, 30, Metrics::default(), Opts { doc, ..Opts::default() }));
                assert!(r.is_ok(), "{doc:?} の {i} 文字目まで: {part:?}");
            }
        }
    }

    #[test]
    fn 数式を読める文字にする() {
        use latex::math_text;
        assert_eq!(math_text("E = mc^2"), "E = mc²");
        assert_eq!(math_text("\\int_0^\\infty e^{-x^2} dx"), "∫₀^∞ e⁻ˣ² dx");
        assert_eq!(math_text("\\sum_{i=1}^{n} i = \\frac{n(n+1)}{2}"), "∑ᵢ₌₁ⁿ i = (n(n+1))/2");
        assert_eq!(math_text("\\alpha \\to \\beta, x \\in \\mathbb{R}"), "α → β, x ∈ ℝ");
        assert_eq!(math_text("a &= b \\\\ c &= d"), "a = b\nc = d");
        assert_eq!(math_text("\\left( x_{max} \\right)"), "( xₘₐₓ )");
        assert_eq!(math_text("\\unknown{x}"), "\\unknownx");
    }

    #[test]
    fn front_matter_は出さない() {
        let out = r("---\ntitle: x\n---\n\nbody\n");
        assert_eq!(out.text, "body\n");
    }
}
