//! Markdown のプレビューに出す画像を作る（mermaid の図と、手元の画像のファイル。docs/concept-r4.md §5-9 の
//! 「画像と mermaid の図」）。
//!
//! - mermaid の図は mmdflux で SVG にし、resvg で PNG にする（背景は白）
//! - 画像のファイルは、SVG はそのまま、PNG、JPEG、GIF、WebP は SVG の `<image>` に包んで resvg で描く
//!   （どの形式も同じ道で縮める）
//! - 大きさは、ウィンドウの桁（`max_cols`）と [`MAX_ROWS`] 行に収まるように決め、その桁と行の箱の画素
//!   （セルの画素 × 2。端末が縮めて出すので、粗くならないように）で描く。縦横の比は保ち、箱の中で左上にそろえる
//! - 文字のフォントは OS のもの（最初に使うときに 1 度だけ読む）

use std::hash::{Hash, Hasher};
use std::path::Path;
use std::sync::{Arc, LazyLock};
use syake_i18n::tr;

use resvg::{tiny_skia, usvg};

/// 画像の行の数の上限（これより高い画像は縮める）
pub const MAX_ROWS: usize = 40;
/// 読む画像のファイルの大きさの上限
const MAX_FILE: u64 = 50 << 20;
/// 読む画像の画素の数の上限（展開すると大きくなりすぎるもの）
const MAX_PIXELS: u64 = 40_000_000;
/// 描く PNG の 1 辺の画素の上限
const MAX_SIDE: f32 = 4096.0;

/// 端末に送る画像
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Png {
    pub data: Arc<Vec<u8>>,
    pub cols: usize,
    pub rows: usize,
    /// 中身と大きさのハッシュ（同じ画像を送り直さないため）
    pub key: u64,
}

/// OS のフォント（最初に文字を描くときに読む）
static FONTS: LazyLock<usvg::FontdbResolver> = LazyLock::new(usvg::FontdbResolver::system);

/// 日本語を描ける、OS ごとの既定のフォント（SVG が決めていないとき。無ければ usvg が代わりを探す）
fn default_family() -> &'static str {
    if cfg!(target_os = "macos") {
        "Hiragino Sans"
    } else if cfg!(windows) {
        "Yu Gothic UI"
    } else {
        "Noto Sans CJK JP"
    }
}

/// mermaid の図を PNG にする
pub fn mermaid(src: &str, max_cols: usize, cell: (u16, u16)) -> Result<Png, String> {
    let svg = std::panic::catch_unwind(|| {
        mmdflux::render_diagram(src, mmdflux::OutputFormat::Svg, &mmdflux::RenderConfig::default())
    })
    .map_err(|_| tr!("Cannot draw the diagram (mmdflux stopped)"))?
    .map_err(|e| tr!("Cannot draw the diagram ({error})", error = e.to_string().lines().next().unwrap_or("").trim()))?;
    svg_to_png(&svg, None, max_cols, cell, Some(tiny_skia::Color::WHITE))
}

/// 画像のファイルの大きさ（画素。SVG は、書いてある大きさ）。中身を描かずに、桁の数を決めるのに使う
pub fn size(path: &Path) -> Result<(f32, f32), String> {
    let meta = std::fs::metadata(path).map_err(|e| tr!("cannot read it ({error})", error = e))?;
    if !meta.is_file() {
        return Err(tr!("not a file"));
    }
    if meta.len() > MAX_FILE {
        return Err(tr!("too large ({size} MB)", size = meta.len() >> 20));
    }
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    if ext == "svg" || ext == "svgz" {
        let data = std::fs::read(path).map_err(|e| tr!("cannot read it ({error})", error = e))?;
        let size = parse_data(&data, path.parent())?.size();
        return Ok((size.width(), size.height()));
    }
    let (w, h) = raster_size(path)?;
    Ok((w as f32, h as f32))
}

/// SVG ではない画像の画素（大きすぎれば Err）
fn raster_size(path: &Path) -> Result<(u64, u64), String> {
    let size = imagesize::size(path).map_err(|e| tr!("unknown image format ({error})", error = e))?;
    let (w, h) = (size.width as u64, size.height as u64);
    if w == 0 || h == 0 || w * h > MAX_PIXELS {
        return Err(tr!("too many pixels ({width}×{height})", width = w, height = h));
    }
    Ok((w, h))
}

/// 画像のファイルを PNG にする
pub fn file(path: &Path, max_cols: usize, cell: (u16, u16)) -> Result<Png, String> {
    let meta = std::fs::metadata(path).map_err(|e| tr!("cannot read it ({error})", error = e))?;
    if !meta.is_file() {
        return Err(tr!("not a file"));
    }
    if meta.len() > MAX_FILE {
        return Err(tr!("too large ({size} MB)", size = meta.len() >> 20));
    }
    let dir = path.parent().map(Path::to_path_buf);
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    if ext == "svg" || ext == "svgz" {
        let data = std::fs::read(path).map_err(|e| tr!("cannot read it ({error})", error = e))?;
        let svg = if ext == "svgz" {
            // usvg に任せる（gzip を開く）
            let tree = parse_data(&data, dir.as_deref())?;
            return tree_to_png(&tree, max_cols, cell, None);
        } else {
            String::from_utf8(data).map_err(|_| tr!("not UTF-8"))?
        };
        return svg_to_png(&svg, dir.as_deref(), max_cols, cell, None);
    }
    let (w, h) = raster_size(path)?;
    let name = path.file_name().and_then(|n| n.to_str()).ok_or_else(|| tr!("cannot read the file name"))?;
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="{w}" height="{h}"><image width="{w}" height="{h}" xlink:href="{}"/></svg>"#,
        xml_escape(name)
    );
    svg_to_png(&svg, dir.as_deref(), max_cols, cell, None)
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn options(dir: Option<&Path>) -> usvg::Options {
    usvg::Options {
        resources_dir: dir.map(Path::to_path_buf),
        font_family: default_family().into(),
        ..Default::default()
    }
}

fn parse_data(data: &[u8], dir: Option<&Path>) -> Result<usvg::Tree, String> {
    let resolvers = usvg::Resolvers { font: &*FONTS, ..Default::default() };
    usvg::Tree::from_data(data, &options(dir), &resolvers).map_err(|e| tr!("cannot read the SVG ({error})", error = e))
}

fn svg_to_png(
    svg: &str,
    dir: Option<&Path>,
    max_cols: usize,
    cell: (u16, u16),
    bg: Option<tiny_skia::Color>,
) -> Result<Png, String> {
    let resolvers = usvg::Resolvers { font: &*FONTS, ..Default::default() };
    let tree = usvg::Tree::from_str(svg, &options(dir), &resolvers)
        .map_err(|e| tr!("cannot read the SVG ({error})", error = e))?;
    tree_to_png(&tree, max_cols, cell, bg)
}

/// 桁と行の箱の大きさを決める（縦横の比を保ち、`max_cols` 桁と [`MAX_ROWS`] 行に収める。元の大きさより
/// 大きくはしない）
pub fn fit(w: f32, h: f32, max_cols: usize, cell: (u16, u16)) -> (usize, usize) {
    let (cw, ch) = cell_px(cell);
    let max_cols = max_cols.clamp(1, syake_protocol::image::MAX_CELLS);
    let mut cols = ((w / cw).ceil() as usize).clamp(1, max_cols);
    let mut rows = ((cols as f32 * cw * h / w) / ch).ceil().max(1.0) as usize;
    if rows > MAX_ROWS {
        rows = MAX_ROWS;
        cols = ((rows as f32 * ch * w / h) / cw).floor().max(1.0) as usize;
    }
    (cols.min(max_cols), rows)
}

/// セルの画素（分からなければ 8×16）
fn cell_px(cell: (u16, u16)) -> (f32, f32) {
    if cell.0 > 0 && cell.1 > 0 { (f32::from(cell.0), f32::from(cell.1)) } else { (8.0, 16.0) }
}

fn tree_to_png(
    tree: &usvg::Tree,
    max_cols: usize,
    cell: (u16, u16),
    bg: Option<tiny_skia::Color>,
) -> Result<Png, String> {
    let size = tree.size();
    let (w, h) = (size.width(), size.height());
    if !(w > 0.0 && h > 0.0) {
        return Err(tr!("the size is 0"));
    }
    let (cols, rows) = fit(w, h, max_cols, cell);
    let (cw, ch) = cell_px(cell);
    // 箱の画素（細かく描いて、端末に縮めてもらう）
    let k = (2.0f32).min(MAX_SIDE / (cols as f32 * cw)).min(MAX_SIDE / (rows as f32 * ch));
    // 1 桁と 1 行の画素は整数にする（行ごとの帯に切って置く端末で、帯の境がずれないように）
    let (ckw, ckh) = ((cw * k).floor().max(1.0) as u32, (ch * k).floor().max(1.0) as u32);
    let (bw, bh) = (cols as u32 * ckw, rows as u32 * ckh);
    let mut pm = tiny_skia::Pixmap::new(bw.max(1), bh.max(1)).ok_or_else(|| tr!("cannot allocate the pixels"))?;
    // 縦横の比を保って箱に収める（左上にそろえる）
    let s = (bw as f32 / w).min(bh as f32 / h);
    if let Some(c) = bg {
        let mut paint = tiny_skia::Paint::default();
        paint.set_color(c);
        if let Some(r) = tiny_skia::Rect::from_xywh(0.0, 0.0, w * s, h * s) {
            pm.fill_rect(r, &paint, tiny_skia::Transform::identity(), None);
        }
    }
    resvg::render(tree, tiny_skia::Transform::from_scale(s, s), &mut pm.as_mut());
    let data = pm.encode_png().map_err(|e| tr!("cannot convert to PNG ({error})", error = e))?;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    (&data, cols, rows).hash(&mut hasher);
    Ok(Png { data: Arc::new(data), cols, rows, key: hasher.finish() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 桁と行の箱に収める() {
        // 320×160 の画像、8×16 のセル → 40 桁、10 行
        assert_eq!(fit(320.0, 160.0, 80, (8, 16)), (40, 10));
        // 幅で縮める
        assert_eq!(fit(1600.0, 800.0, 50, (8, 16)), (50, 13));
        // 高すぎれば行で縮める
        let (c, r) = fit(100.0, 2000.0, 80, (8, 16));
        assert_eq!(r, MAX_ROWS);
        assert!(c <= 13, "{c}");
        // セルが分からなければ 8×16
        assert_eq!(fit(320.0, 160.0, 80, (0, 0)), (40, 10));
    }

    #[test]
    fn mermaid_の図と画像のファイルを_png_にする() {
        crate::test_ja();
        let p = mermaid("flowchart TD\n  A[エディタ] --> B[保存]\n", 60, (8, 16)).unwrap();
        assert!(p.data.starts_with(b"\x89PNG"));
        assert!(p.cols > 0 && p.cols <= 60 && p.rows > 0 && p.rows <= MAX_ROWS, "{} {}", p.cols, p.rows);
        assert!(mermaid("not a diagram ((", 60, (8, 16)).unwrap_err().starts_with("図を描けなかった"));
        // PNG のファイル（作った図を書いて読む）。同じものは同じ key
        let dir = std::env::temp_dir().join(format!("syake-image-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("a b&c.png");
        std::fs::write(&f, &*p.data).unwrap();
        let q = file(&f, 20, (8, 16)).unwrap();
        assert!(q.cols <= 20 && q.data.starts_with(b"\x89PNG"));
        assert_eq!(q.key, file(&f, 20, (8, 16)).unwrap().key);
        assert_ne!(q.key, file(&f, 10, (8, 16)).unwrap().key);
        let svg = dir.join("x.svg");
        std::fs::write(&svg, r#"<svg xmlns="http://www.w3.org/2000/svg" width="80" height="40"><rect width="80" height="40" fill="red"/></svg>"#).unwrap();
        assert_eq!((file(&svg, 80, (8, 16)).unwrap().cols, file(&svg, 80, (8, 16)).unwrap().rows), (10, 3));
        assert!(file(&dir.join("無い.png"), 20, (8, 16)).unwrap_err().starts_with("読めない"));
        std::fs::write(dir.join("t.txt"), "text").unwrap();
        assert!(file(&dir.join("t.txt"), 20, (8, 16)).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
