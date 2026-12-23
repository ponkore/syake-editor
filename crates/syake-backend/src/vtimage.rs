//! 埋め込みの端末（M-x vterm）のアプリが出した画像（kitty graphics）を、クライアントに送る形にする
//! （docs/concept-r4.md §5-23 の「画像」）。
//!
//! - アプリの置き方はさまざまで、1 枚の画像を、セル 1 つずつの数百の配置に分けて置くもの（yazi）もある。
//!   そのまま外の端末に写さずに、重なっているか隣り合っている配置を 1 枚の絵にまとめる（[`plan`]、[`compose`]）
//! - まとめた絵は、Markdown のプレビューの画像と同じ道（[`crate::image::Png`]、置き場の文字）でクライアントに送る
//! - 同じ絵は作り直さない。鍵は、画素の世代と、絵の左上から見た配置で決める（スクロールしても同じ絵のまま）

use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use syake_protocol::image::MAX_CELLS;
use syake_vt::{ImageFormat, ImageLayer, ImagePlacement, KittyImage, Terminal};

use crate::image::Png;

/// 1 枚の絵の画素の数の上限（超えるなら縮める。クライアントへの 1 つのメッセージの上限 16 MiB に収めるため）
const MAX_PIXELS: usize = 4_000_000;
/// 送る PNG の大きさの上限
const MAX_PNG: usize = 15 << 20;

/// 画面に見えている、1 枚の絵の 1 行の中の続き
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Run {
    /// 画面の行と桁
    pub y: usize,
    pub x: usize,
    /// 桁の数
    pub n: usize,
    /// 絵の中の行と桁
    pub row: usize,
    pub col: usize,
}

/// 画面に出す絵
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shown {
    pub png: Png,
    pub runs: Vec<Run>,
}

/// 画面のセルの中身（文字の下に置く画像を、見せるかを決める）
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Under {
    pub text: bool,
    pub bg: bool,
}

/// 1 枚にまとめる配置
pub struct Group {
    pub key: u64,
    /// 絵の左上のセル（行は、画面の上なら負）
    x: usize,
    y: i32,
    cols: usize,
    rows: usize,
    /// 描く順。位置は絵の左上から
    tiles: Vec<ImagePlacement>,
    runs: Vec<Run>,
}

/// セルの升目の上の、つながった組（union-find）
struct Sets(Vec<usize>);

impl Sets {
    fn find(&mut self, mut i: usize) -> usize {
        while self.0[i] != i {
            self.0[i] = self.0[self.0[i]];
            i = self.0[i];
        }
        i
    }

    fn join(&mut self, a: usize, b: usize) {
        let (a, b) = (self.find(a), self.find(b));
        self.0[a.max(b)] = a.min(b);
    }
}

/// 配置を、重なっているか、同じ画像で隣り合っているものごとにまとめる。`size` は画面の桁と行、`under` は
/// 画面のセル（行、桁）の中身
pub fn plan(
    mut list: Vec<ImagePlacement>,
    size: (usize, usize),
    cell: (u32, u32),
    under: impl Fn(usize, usize) -> Under,
) -> Vec<Group> {
    let (cw, ch) = (cell.0.max(1), cell.1.max(1));
    // 絵の行と桁の数には上限があるので、画面の上に隠れた分は、そこから数えて入るところまで
    let (cols, vis) = (size.0.min(MAX_CELLS), size.1.min(MAX_CELLS));
    let above = vis.min(MAX_CELLS - vis);
    let (lo, height) = (-(above as i32), above + vis);
    // 端末から受け取る順は決まっていないので、いつも同じ順にする（kitty は、z が同じなら画像の ID の順に重ねる）
    list.sort_by_key(|p| (p.layer, p.z, p.image_id, p.row, p.col, p.offset_y, p.offset_x));
    // 配置が覆うセル（升目の中の、行と桁の範囲）
    let rect = |p: &ImagePlacement| {
        let wide = (p.offset_x.saturating_add(p.width)).div_ceil(cw).min(1 << 20) as i32;
        let high = (p.offset_y.saturating_add(p.height)).div_ceil(ch).min(1 << 20) as i32;
        let span = |from: i32, n: i32, min: i32, len: usize| {
            let clip = |v: i32| v.saturating_sub(min).clamp(0, len as i32) as usize;
            clip(from)..clip(from.saturating_add(n))
        };
        (span(p.row, high, lo, height), span(p.col, wide, 0, cols))
    };
    list.retain(|p| {
        let (r, c) = rect(p);
        !r.is_empty() && !c.is_empty() && p.source_width > 0 && p.source_height > 0
    });
    if list.is_empty() {
        return Vec::new();
    }

    let mut sets = Sets((0..height * cols).collect());
    // セルのいちばん上の配置（画像と層）
    let mut top: Vec<Option<(u32, ImageLayer)>> = vec![None; height * cols];
    for p in &list {
        let (r, c) = rect(p);
        let first = r.start * cols + c.start;
        for y in r {
            let line = y * cols + c.start..y * cols + c.end;
            line.clone().for_each(|i| sets.join(first, i));
            top[line].fill(Some((p.image_id, p.layer)));
        }
    }
    let same = |a: usize, b: usize| matches!((top[a], top[b]), (Some(x), Some(y)) if x.0 == y.0);
    for i in 0..height * cols {
        if i % cols > 0 && same(i, i - 1) {
            sets.join(i, i - 1);
        }
        if i >= cols && same(i, i - cols) {
            sets.join(i, i - cols);
        }
    }

    let mut groups: Vec<(usize, Group)> = Vec::new();
    for p in list {
        let (r, c) = rect(&p);
        let root = sets.find(r.start * cols + c.start);
        let g = match groups.iter_mut().position(|g| g.0 == root) {
            Some(i) => &mut groups[i].1,
            None => {
                let g = Group { key: 0, x: c.start, y: r.start as i32, cols: 0, rows: 0, tiles: vec![], runs: vec![] };
                groups.push((root, g));
                &mut groups.last_mut().expect("足した").1
            }
        };
        let (x1, y1) = ((g.x + g.cols).max(c.end), (g.y as usize + g.rows).max(r.end));
        g.x = g.x.min(c.start);
        g.y = g.y.min(r.start as i32);
        (g.cols, g.rows) = (x1 - g.x, y1 - g.y as usize);
        g.tiles.push(p);
    }
    for (root, g) in &mut groups {
        let y0 = g.y as usize;
        for y in y0.max(above)..y0 + g.rows {
            let mut open = false;
            for x in g.x..g.x + g.cols {
                let i = y * cols + x;
                let show = top[i].is_some_and(|(_, layer)| {
                    let u = under(y - above, x);
                    sets.find(i) == *root
                        && match layer {
                            ImageLayer::AboveText => true,
                            ImageLayer::BelowText => !u.text,
                            ImageLayer::BelowBackground => !u.text && !u.bg,
                        }
                });
                match g.runs.last_mut().filter(|_| open && show) {
                    Some(r) => r.n += 1,
                    None if show => g.runs.push(Run { y: y - above, x, n: 1, row: y - y0, col: x - g.x }),
                    None => {}
                }
                open = show;
            }
        }
        g.y += lo;
        let mut h = DefaultHasher::new();
        (cw, ch, g.cols, g.rows).hash(&mut h);
        for t in &mut g.tiles {
            t.row -= g.y;
            t.col -= g.x as i32;
            (t.generation, t.image_id, t.row, t.col, t.offset_x, t.offset_y, t.width, t.height).hash(&mut h);
            (t.source_x, t.source_y, t.source_width, t.source_height).hash(&mut h);
        }
        g.key = h.finish();
    }
    groups.into_iter().map(|g| g.1).filter(|g| !g.runs.is_empty()).collect()
}

impl Group {
    pub fn shown(self, png: Png) -> Shown {
        Shown { png, runs: self.runs }
    }
}

/// まとめた配置を 1 枚の PNG に描く。1 桁と 1 行の画素は整数にする（行ごとの帯に切って置く端末のため）
pub fn compose(term: &Terminal, g: &Group, cell: (u32, u32)) -> Option<Png> {
    let (cw, ch) = (cell.0.max(1), cell.1.max(1));
    let area = (g.cols * g.rows) as f64 * f64::from(cw) * f64::from(ch);
    let k = (MAX_PIXELS as f64 / area).sqrt().min(1.0);
    let unit = (((f64::from(cw) * k) as usize).max(1), ((f64::from(ch) * k) as usize).max(1));
    let scale = (unit.0 as f64 / f64::from(cw), unit.1 as f64 / f64::from(ch));
    let mut canvas = Canvas::new(g.cols * unit.0, g.rows * unit.1);
    for t in &g.tiles {
        let Some(im) = term.kitty_image(t.image_id) else { continue };
        let at = (
            f64::from(t.col) * unit.0 as f64 + f64::from(t.offset_x) * scale.0,
            f64::from(t.row) * unit.1 as f64 + f64::from(t.offset_y) * scale.1,
        );
        let size = (f64::from(t.width) * scale.0, f64::from(t.height) * scale.1);
        canvas.draw(&im, (t.source_x, t.source_y, t.source_width, t.source_height), at, size);
    }
    let data = canvas.encode()?;
    if data.len() > MAX_PNG {
        log!("vterm: 画像が大きすぎるので出さない（{} MB）", data.len() >> 20);
        return None;
    }
    Some(Png { data: Arc::new(data), cols: g.cols, rows: g.rows, key: g.key })
}

/// 描く先（RGBA。透明から始める）
struct Canvas {
    w: usize,
    h: usize,
    px: Vec<u8>,
}

/// 描く先の 1 画素が、元の画像のどこに当たるか（始まりと、縮めるときの終わり、広げるときの次の画素との混ぜ方）
struct Axis {
    from: usize,
    to: usize,
    mix: f32,
}

/// 描く先の範囲と、その 1 画素ずつの元の位置。`src` は元の始まりと長さ、`limit` は元の画像の長さ
fn axis(at: f64, size: f64, max: usize, src: (u32, u32), limit: u32) -> (usize, Vec<Axis>) {
    let (s0, s1) = (src.0.min(limit) as usize, src.0.saturating_add(src.1).min(limit) as usize);
    if s0 >= s1 || size <= 0.0 {
        return (0, Vec::new());
    }
    let step = f64::from(src.1) / size;
    let start = at.round().clamp(0.0, max as f64) as usize;
    let end = (at + size).round().clamp(0.0, max as f64) as usize;
    let list = (start..end)
        .map(|d| {
            let clip = |v: f64| (s0 + v.max(0.0) as usize).min(s1 - 1);
            let from = (d as f64 - at) * step;
            if step > 1.0 {
                let to = (from + step).ceil();
                Axis { from: clip(from), to: clip(to - 1.0) + 1, mix: 0.0 }
            } else if step == 1.0 {
                Axis { from: clip(from.round()), to: clip(from.round()) + 1, mix: 0.0 }
            } else {
                // 画素の中心どうしを合わせて、隣と混ぜる
                let c = (from + step / 2.0 - 0.5).max(0.0);
                let mix = c.fract() as f32;
                Axis { from: clip(c), to: clip(if mix > 0.0 { c + 1.0 } else { c }) + 1, mix }
            }
        })
        .collect();
    (start, list)
}

impl Canvas {
    fn new(w: usize, h: usize) -> Canvas {
        Canvas { w, h, px: vec![0; w * h * 4] }
    }

    /// 画像の `src`（x、y、幅、高さ）の部分を、`at` から `size` の大きさに描く
    fn draw(&mut self, im: &KittyImage<'_>, src: (u32, u32, u32, u32), at: (f64, f64), size: (f64, f64)) {
        let bpp = match im.format {
            ImageFormat::Rgb => 3,
            ImageFormat::Rgba => 4,
            ImageFormat::GrayAlpha => 2,
            ImageFormat::Gray => 1,
        };
        let stride = im.width as usize * bpp;
        if im.pixels.len() < stride * im.height as usize {
            return;
        }
        let get = |x: usize, y: usize| -> [u8; 4] {
            let p = &im.pixels[y * stride + x * bpp..][..bpp];
            match *p {
                [r, g, b, a] => [r, g, b, a],
                [r, g, b] => [r, g, b, 255],
                [v, a] => [v, v, v, a],
                [v] => [v, v, v, 255],
                _ => [0; 4],
            }
        };
        let (x0, xs) = axis(at.0, size.0, self.w, (src.0, src.2), im.width);
        let (y0, ys) = axis(at.1, size.1, self.h, (src.1, src.3), im.height);
        for (dy, ay) in ys.iter().enumerate() {
            let row = (y0 + dy) * self.w;
            for (dx, ax) in xs.iter().enumerate() {
                let c = if ax.to - ax.from == 1 && ay.to - ay.from == 1 {
                    get(ax.from, ay.from)
                } else {
                    sample(&get, ax, ay)
                };
                over(&mut self.px[(row + x0 + dx) * 4..][..4], c);
            }
        }
    }

    /// PNG にする（透けていなければ RGB で。速さを優先する）
    fn encode(&self) -> Option<Vec<u8>> {
        let opaque = self.px.as_chunks::<4>().0.iter().all(|p| p[3] == 255);
        let mut out = Vec::new();
        let mut e = png::Encoder::new(&mut out, self.w as u32, self.h as u32);
        e.set_color(if opaque { png::ColorType::Rgb } else { png::ColorType::Rgba });
        e.set_compression(png::Compression::Fast);
        let mut w = e.write_header().ok()?;
        if opaque {
            let rgb: Vec<u8> = self.px.as_chunks::<4>().0.iter().flat_map(|p| [p[0], p[1], p[2]]).collect();
            w.write_image_data(&rgb).ok()?;
        } else {
            w.write_image_data(&self.px).ok()?;
        }
        w.finish().ok()?;
        Some(out)
    }
}

/// 元の範囲の平均（縮めるとき）か、隣り合う画素を混ぜたもの（広げるとき）。色は透け方で重みを付ける
fn sample(get: &impl Fn(usize, usize) -> [u8; 4], ax: &Axis, ay: &Axis) -> [u8; 4] {
    let weight = |a: &Axis, i: usize| match a.mix {
        m if m > 0.0 && a.to - a.from == 2 => {
            if i == a.from {
                1.0 - m
            } else {
                m
            }
        }
        _ => 1.0,
    };
    let (mut sum, mut alpha, mut total) = ([0f32; 3], 0f32, 0f32);
    for y in ay.from..ay.to {
        for x in ax.from..ax.to {
            let (p, w) = (get(x, y), weight(ax, x) * weight(ay, y));
            let a = f32::from(p[3]) * w;
            for (s, c) in sum.iter_mut().zip(p) {
                *s += f32::from(c) * a;
            }
            alpha += a;
            total += w;
        }
    }
    if alpha <= 0.0 {
        return [0; 4];
    }
    let c = |v: f32| (v / alpha).round() as u8;
    [c(sum[0]), c(sum[1]), c(sum[2]), (alpha / total).round() as u8]
}

/// 上に重ねる
fn over(dst: &mut [u8], c: [u8; 4]) {
    match (c[3], dst[3]) {
        (0, _) => {}
        (255, _) | (_, 0) => dst.copy_from_slice(&c),
        (a, b) => {
            let (a, b) = (f32::from(a) / 255.0, f32::from(b) / 255.0);
            let o = a + b * (1.0 - a);
            for (d, s) in dst.iter_mut().zip(&c[..3]) {
                *d = ((f32::from(*s) * a + f32::from(*d) * b * (1.0 - a)) / o).round() as u8;
            }
            dst[3] = (o * 255.0).round() as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(image_id: u32, col: i32, row: i32, w: u32, h: u32) -> ImagePlacement {
        ImagePlacement {
            image_id,
            generation: u64::from(image_id),
            layer: ImageLayer::BelowText,
            z: -1,
            col,
            row,
            offset_x: 0,
            offset_y: 0,
            width: w,
            height: h,
            source_x: 0,
            source_y: 0,
            source_width: w,
            source_height: h,
        }
    }

    fn blank(_: usize, _: usize) -> Under {
        Under::default()
    }

    #[test]
    fn セルずつの配置を_1_枚にまとめる() {
        let tiles = |dy: i32| -> Vec<ImagePlacement> {
            (0..12)
                .map(|i| ImagePlacement { source_x: i % 4 * 8, ..place(7, 5 + i as i32 % 4, dy + i as i32 / 4, 8, 16) })
                .collect()
        };
        let g = plan(tiles(2), (20, 10), (8, 16), blank);
        assert_eq!(g.len(), 1);
        assert_eq!((g[0].x, g[0].y, g[0].cols, g[0].rows), (5, 2, 4, 3));
        assert_eq!(g[0].runs[1], Run { y: 3, x: 5, n: 4, row: 1, col: 0 });
        // 受け取る順が違っても、上に流れても、同じ絵
        let mut rev = tiles(-1);
        rev.reverse();
        let up = plan(rev, (20, 10), (8, 16), blank);
        assert_eq!(up[0].key, g[0].key);
        assert_eq!(up[0].runs, [Run { y: 0, x: 5, n: 4, row: 1, col: 0 }, Run { y: 1, x: 5, n: 4, row: 2, col: 0 }]);
        // すべて画面の外なら出さない
        assert!(plan(tiles(-3), (20, 10), (8, 16), blank).is_empty());
        assert!(plan(tiles(10), (20, 10), (8, 16), blank).is_empty());
    }

    #[test]
    fn 離れた画像と_違う画像は分け_重なれば_1_枚にする() {
        let n = |l: Vec<ImagePlacement>| plan(l, (40, 20), (8, 16), blank).len();
        assert_eq!(n(vec![place(1, 0, 0, 16, 32), place(1, 5, 0, 16, 32)]), 2);
        assert_eq!(n(vec![place(1, 0, 0, 16, 32), place(2, 2, 0, 16, 32)]), 2, "隣の別の画像");
        assert_eq!(n(vec![place(1, 0, 0, 16, 32), place(2, 1, 1, 16, 32)]), 1);
    }

    #[test]
    fn 文字の下の画像は_文字を避ける() {
        let under = |y: usize, x: usize| Under { text: (y, x) == (0, 1), bg: (y, x) == (1, 2) };
        let row = |layer, y| -> Vec<(usize, usize)> {
            let g = plan(vec![ImagePlacement { layer, ..place(1, 0, 0, 32, 32) }], (10, 5), (8, 16), under);
            g[0].runs.iter().filter(|r| r.y == y).map(|r| (r.x, r.n)).collect()
        };
        assert_eq!(row(ImageLayer::BelowText, 0), [(0, 1), (2, 2)]);
        assert_eq!(row(ImageLayer::BelowText, 1), [(0, 4)]);
        assert_eq!(row(ImageLayer::BelowBackground, 1), [(0, 2), (3, 1)]);
        assert_eq!(row(ImageLayer::AboveText, 0), [(0, 4)]);
    }

    #[test]
    fn 画面の右と下からはみ出す分は切る() {
        let g = plan(vec![place(1, 8, 4, 800, 1600)], (10, 5), (8, 16), blank);
        assert_eq!((g[0].cols, g[0].rows, g[0].runs.len()), (2, 1, 1));
        // おかしな値でも止まらない
        let wild = ImagePlacement { col: i32::MIN, row: i32::MIN, ..place(1, 0, 0, u32::MAX, u32::MAX) };
        plan(vec![wild, ImagePlacement { col: i32::MAX, row: i32::MAX, ..wild }], (10, 5), (8, 16), blank);
        assert!(plan(vec![place(1, 0, 0, 8, 16)], (0, 0), (0, 0), blank).is_empty());
    }

    fn draw(px: &[u8], w: u32, format: ImageFormat, size: (f64, f64)) -> Vec<u8> {
        let bpp = if format == ImageFormat::Rgba { 4 } else { 1 };
        let h = px.len() as u32 / bpp / w;
        let im = KittyImage { width: w, height: h, format, generation: 1, pixels: px };
        let mut c = Canvas::new(size.0 as usize, size.1 as usize);
        c.draw(&im, (0, 0, w, h), (0.0, 0.0), size);
        c.px
    }

    #[test]
    fn 縮めて_広げて_重ねる() {
        let gray = |v: Vec<u8>| v.chunks(4).map(|p| p[0]).collect::<Vec<_>>();
        assert_eq!(gray(draw(&[0, 100, 200, 100], 4, ImageFormat::Gray, (4.0, 1.0))), [0, 100, 200, 100]);
        assert_eq!(gray(draw(&[0, 100, 200, 100], 4, ImageFormat::Gray, (2.0, 1.0))), [50, 150]);
        assert_eq!(gray(draw(&[0, 200], 2, ImageFormat::Gray, (4.0, 1.0))), [0, 50, 150, 200]);
        // 透けた画素の色は混ぜない
        assert_eq!(draw(&[10, 10, 10, 255, 200, 0, 0, 0], 2, ImageFormat::Rgba, (1.0, 1.0)), [10, 10, 10, 128]);
        let mut d = [0, 0, 0, 255];
        over(&mut d, [255, 255, 255, 128]);
        assert_eq!(d, [128, 128, 128, 255]);
        over(&mut d, [9, 9, 9, 0]);
        assert_eq!(d, [128, 128, 128, 255]);
    }
}
