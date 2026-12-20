//! カラーテーマ（docs/concept-r4.md §5-13）。設定の `colors.theme` で選び、`[colors]` の色で上書きする。
//!
//! - テーマは、構文の色（[`face`] の番号ごと）と、リージョン、括弧の強調、補完の小窓などの色を決める
//!   （[`Palette`]）。バックエンドが組み立てて、変わったときだけクライアントに送る
//! - `default`: 端末の 16 色だけを使う（端末の配色に従う。これまでの色）
//! - `dark` / `light`: 暗い背景と明るい背景の端末に合わせた 24 ビットの色（端末が 24 ビットの色を使えなければ、
//!   クライアントが 256 色の近い色にする）。背景の色は変えない（端末の背景のまま）

use syake_protocol::msg::{Palette, Rgb, face};

/// テーマの名前
pub const THEMES: &[&str] = &["default", "dark", "light"];

/// `"#rrggbb"` の色（定数の表のため）
const fn hex(v: u32) -> Rgb {
    Rgb::Rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

/// テーマの色（名前が無ければ default）
pub fn palette(name: &str) -> Palette {
    let d = Palette::default();
    let (faces, ui): (&[(u8, u32)], Ui) = match name {
        "dark" => (DARK, DARK_UI),
        "light" => (LIGHT, LIGHT_UI),
        _ => return d,
    };
    let mut p = d;
    p.faces = [None; face::COUNT];
    for &(f, c) in faces {
        p.faces[f as usize] = Some(hex(c));
    }
    p.region_bg = hex(ui.region_bg);
    p.paren_match_bg = hex(ui.paren_match_bg);
    p.paren_mismatch_bg = hex(ui.paren_mismatch_bg);
    p.popup_bg = hex(ui.popup_bg);
    p.popup_selected_bg = hex(ui.popup_selected_bg);
    p.popup_selected_fg = hex(ui.popup_selected_fg);
    p.popup_annotation_fg = hex(ui.popup_annotation_fg);
    p.popup_match_fg = hex(ui.popup_match_fg);
    p.snippet_field_bg = hex(ui.snippet_field_bg);
    p
}

/// 構文のほかの色
struct Ui {
    region_bg: u32,
    paren_match_bg: u32,
    paren_mismatch_bg: u32,
    popup_bg: u32,
    popup_selected_bg: u32,
    popup_selected_fg: u32,
    popup_annotation_fg: u32,
    popup_match_fg: u32,
    snippet_field_bg: u32,
}

/// 暗い背景の端末に合わせた色（落ち着いた明るさで、コメントだけ沈める）
const DARK: &[(u8, u32)] = &[
    (face::COMMENT, 0x7c8a99),
    (face::STRING, 0xa5d6a7),
    (face::KEYWORD, 0xc5a3ff),
    (face::FUNCTION, 0x7fc8f8),
    (face::TYPE, 0xf2c879),
    (face::CONSTANT, 0xff9e80),
    (face::ATTRIBUTE, 0x80cbc4),
    (face::DIFF_ADDED, 0x8bd49c),
    (face::DIFF_REMOVED, 0xf28b82),
    (face::DIFF_HUNK, 0x7fc8f8),
    (face::DIAG_ERROR, 0xf28b82),
    (face::DIAG_WARNING, 0xf2c879),
    (face::DIAG_INFO, 0x7fc8f8),
    (face::HEADING, 0x7fc8f8),
    (face::LINK, 0x82aaff),
    (face::MARKUP, 0x7c8a99),
];

const DARK_UI: Ui = Ui {
    region_bg: 0x2f4a6d,
    paren_match_bg: 0x3d6a8c,
    paren_mismatch_bg: 0x8e44ad,
    popup_bg: 0x2b2f36,
    popup_selected_bg: 0x2f4a6d,
    popup_selected_fg: 0xffffff,
    popup_annotation_fg: 0x8b949e,
    popup_match_fg: 0xf2c879,
    snippet_field_bg: 0x4a401c,
};

/// 明るい背景の端末に合わせた色（白地で読めるように濃くする）
const LIGHT: &[(u8, u32)] = &[
    (face::COMMENT, 0x6e7781),
    (face::STRING, 0x116329),
    (face::KEYWORD, 0x8250df),
    (face::FUNCTION, 0x0550ae),
    (face::TYPE, 0x953800),
    (face::CONSTANT, 0xcf222e),
    (face::ATTRIBUTE, 0x0a6e6e),
    (face::DIFF_ADDED, 0x1a7f37),
    (face::DIFF_REMOVED, 0xcf222e),
    (face::DIFF_HUNK, 0x0550ae),
    (face::DIAG_ERROR, 0xcf222e),
    (face::DIAG_WARNING, 0x9a6700),
    (face::DIAG_INFO, 0x0550ae),
    (face::HEADING, 0x0550ae),
    (face::LINK, 0x0969da),
    (face::MARKUP, 0x6e7781),
];

const LIGHT_UI: Ui = Ui {
    region_bg: 0xb6d6fd,
    paren_match_bg: 0x9fc5e8,
    paren_mismatch_bg: 0xd7a6f0,
    popup_bg: 0xeaeef2,
    popup_selected_bg: 0xb6d6fd,
    popup_selected_fg: 0x1f2328,
    popup_annotation_fg: 0x57606a,
    popup_match_fg: 0x953800,
    snippet_field_bg: 0xfff1b3,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn テーマの色() {
        assert_eq!(palette("default"), Palette::default());
        assert_eq!(palette("no-such"), Palette::default());
        let d = palette("dark");
        assert_eq!(d.faces[face::KEYWORD as usize], Some(Rgb::Rgb(0xc5, 0xa3, 0xff)));
        assert_eq!(d.faces[face::NONE as usize], None, "色を付けない番号は付けない");
        let l = palette("light");
        assert_ne!(l.region_bg, d.region_bg);
        // どのテーマも、構文の色を付ける番号は同じ
        let colored = |p: &Palette| p.faces.iter().map(Option::is_some).collect::<Vec<_>>();
        assert_eq!(colored(&d), colored(&Palette::default()));
        assert_eq!(colored(&l), colored(&Palette::default()));
    }
}
