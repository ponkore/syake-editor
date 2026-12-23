//! Kitty graphics の PNG（`f=100`）のデコーダ。libghostty-vt は PNG を読む手段を持たず、登録した関数に頼む（sys.h）。
//! EmbTerm は OS のもの（ImageIO、WIC）を使うが、ここではどの OS でも同じ png クレートにした

use std::ffi::c_void;
use std::io::Cursor;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Once;

use crate::ffi;

/// 展開した画素（RGBA）のバイト数の上限
const MAX_BYTES: usize = 256 << 20;

/// デコーダを登録する。プロセスで最初の端末を作る前に呼ぶ（sys.h の決まり）。2 回目以降は何もしない
pub(crate) fn install() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let f: ffi::GhosttySysDecodePngFn = decode_png;
        unsafe { ffi::ghostty_sys_set(ffi::GHOSTTY_SYS_OPT_DECODE_PNG, f as *const c_void) };
    });
}

unsafe extern "C" fn decode_png(
    _userdata: *mut c_void,
    allocator: *const ffi::GhosttyAllocator,
    data: *const u8,
    data_len: usize,
    out: *mut ffi::GhosttySysImage,
) -> bool {
    if data.is_null() || out.is_null() {
        return false;
    }
    let bytes = unsafe { std::slice::from_raw_parts(data, data_len) };
    // C に panic を伝えない
    let Ok(Some((width, height, rgba))) = catch_unwind(AssertUnwindSafe(|| decode(bytes))) else { return false };
    // 画素は libghostty-vt のアロケータで確保する（大きすぎる画像はここで断られる）
    let p = unsafe { ffi::ghostty_alloc(allocator, rgba.len()) };
    if p.is_null() {
        return false;
    }
    unsafe {
        std::ptr::copy_nonoverlapping(rgba.as_ptr(), p, rgba.len());
        *out = ffi::GhosttySysImage { width, height, data: p, data_len: rgba.len() };
    }
    true
}

/// PNG を 8 ビットの RGBA にする（幅、高さ、画素）。アニメーションなら最初の 1 枚
fn decode(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let mut d = png::Decoder::new_with_limits(Cursor::new(bytes), png::Limits { bytes: MAX_BYTES });
    d.set_transformations(png::Transformations::normalize_to_color8());
    let mut r = d.read_info().ok()?;
    let (w, h) = (r.info().width, r.info().height);
    let len = (w as usize).checked_mul(h as usize)?.checked_mul(4).filter(|n| (1..=MAX_BYTES).contains(n))?;
    let mut buf = vec![0; r.output_buffer_size()?];
    let info = r.next_frame(&mut buf).ok()?;
    let px = &buf[..info.buffer_size()];
    let mut out = Vec::with_capacity(len);
    match info.color_type {
        png::ColorType::Rgba => out.extend_from_slice(px),
        png::ColorType::Rgb => px.as_chunks::<3>().0.iter().for_each(|c| out.extend([c[0], c[1], c[2], 255])),
        png::ColorType::Grayscale => px.iter().for_each(|&g| out.extend([g, g, g, 255])),
        png::ColorType::GrayscaleAlpha => {
            px.as_chunks::<2>().0.iter().for_each(|c| out.extend([c[0], c[0], c[0], c[1]]))
        }
        // normalize_to_color8 で RGB になっている
        png::ColorType::Indexed => return None,
    }
    (out.len() == len).then_some((w, h, out))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode(color: png::ColorType, data: &[u8]) -> Vec<u8> {
        let mut v = Vec::new();
        let mut e = png::Encoder::new(&mut v, 2, 1);
        e.set_color(color);
        e.write_header().unwrap().write_image_data(data).unwrap();
        v
    }

    #[test]
    fn どの色の形式も_rgba_にする() {
        let of = |c, d: &[u8]| decode(&encode(c, d)).unwrap();
        assert_eq!(of(png::ColorType::Rgb, &[1, 2, 3, 4, 5, 6]), (2, 1, vec![1, 2, 3, 255, 4, 5, 6, 255]));
        assert_eq!(of(png::ColorType::Rgba, &[1, 2, 3, 9, 4, 5, 6, 8]).2, [1, 2, 3, 9, 4, 5, 6, 8]);
        assert_eq!(of(png::ColorType::Grayscale, &[7, 8]).2, [7, 7, 7, 255, 8, 8, 8, 255]);
        assert_eq!(of(png::ColorType::GrayscaleAlpha, &[7, 1, 8, 2]).2, [7, 7, 7, 1, 8, 8, 8, 2]);
        assert_eq!(decode(b"\x89PNG\r\n\x1a\nbroken"), None);
        assert_eq!(decode(b""), None);
    }
}
