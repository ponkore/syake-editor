//! カラーテーマ（docs/concept-r4.md §5-13）。設定の `colors.theme` で選び、`[colors]` の色で上書きする。
//!
//! - テーマは TOML のファイル。同梱のもの（リポジトリの `runtime/themes/`。build.rs が実行ファイルに埋め込む）と、
//!   設定のフォルダの `themes/<名前>.toml`（同じ名前なら、同梱のものの代わりに使う）
//! - テーマは、文字の色と背景、構文の色（[`face`] の番号ごと）、画面のスタイルの色（[`style`] の番号ごと。
//!   モードライン、検索の一致、リージョン、ガター、補完の小窓など）を決める（[`Palette`]）。バックエンドが
//!   組み立てて、変わったときだけクライアントに送る
//! - `inherits` で、ほかのテーマを受け継ぐ（書いた項目だけを置き換える）。無ければ `default`（端末の 16 色だけを
//!   使う、これまでの色。[`Palette::base`]）を受け継ぐ
//! - `[palette]` で色に名前を付け、項目にはその名前を書ける

use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};

use syake_protocol::msg::{Look, Palette, Rgb, attr, face, style};
use toml_edit::Item;

mod bundled {
    include!(concat!(env!("OUT_DIR"), "/bundled_themes.rs"));
}

/// 同梱のテーマ（名前、中身）
pub use bundled::THEMES as BUNDLED;

/// 既定のテーマ（ファイルが無くてもある）
pub const DEFAULT: &str = "default";

/// 受け継ぐ深さの上限（輪になっているときに止める）
const MAX_DEPTH: usize = 8;

/// 構文の色の項目（`[syntax]`）: 名前、番号、説明
pub const SYNTAX: &[(&str, u8, &str)] = &[
    ("comment", face::COMMENT, "コメント"),
    ("string", face::STRING, "文字列、文字"),
    ("keyword", face::KEYWORD, "キーワード、self など"),
    ("function", face::FUNCTION, "関数、メソッド"),
    ("type", face::TYPE, "型、モジュール、JSON のキー"),
    ("constant", face::CONSTANT, "定数、数、真偽値、エスケープ"),
    ("attribute", face::ATTRIBUTE, "属性、ラベル、マクロ"),
    ("diff_added", face::DIFF_ADDED, "差分の加えた行、git の差分マーカー"),
    ("diff_removed", face::DIFF_REMOVED, "差分の消した行"),
    ("diff_hunk", face::DIFF_HUNK, "差分の塊の見出し（@@ … @@）"),
    ("diff_header", face::DIFF_HEADER, "差分のファイルの見出し（--- / +++）"),
    ("error", face::DIAG_ERROR, "診断のエラー（ガターの印。下線の色にもなる）"),
    ("warning", face::DIAG_WARNING, "診断の警告"),
    ("info", face::DIAG_INFO, "診断の情報とヒント"),
    ("heading", face::HEADING, "文書の見出し"),
    ("bold", face::STRONG, "文書の太字"),
    ("italic", face::EMPHASIS, "文書の斜体"),
    ("link", face::LINK, "文書のリンク"),
    ("strike", face::STRIKE, "文書の打ち消し"),
    ("markup", face::MARKUP, "文書の印（見出しの #、リストの - など）"),
];

/// 画面のスタイルの項目（`[ui]`）: 名前、番号、説明
pub const UI: &[(&str, u8, &str)] = &[
    ("text", style::TEXT, "文字（すべての文字の下の色。背景を決めると、画面全体の背景になる）"),
    ("mode_line", style::MODE_LINE, "選んでいるウィンドウのモードライン"),
    ("mode_line_inactive", style::MODE_LINE_INACTIVE, "ほかのウィンドウのモードラインと、左右の区切りの線"),
    ("echo", style::ECHO, "エコー領域の知らせ"),
    ("prompt", style::PROMPT, "ミニバッファのプロンプト"),
    ("dim", style::DIM, "目立たない文字（折り返しの印、制御文字、拡張の dim）"),
    ("region", style::REGION, "リージョン"),
    ("isearch", style::MATCH, "インクリメンタルサーチの、いまの一致"),
    ("isearch_lazy", style::LAZY, "インクリメンタルサーチの、ほかの一致（拡張の highlight も）"),
    ("isearch_fail", style::FAIL, "インクリメンタルサーチの、見つからない部分"),
    ("completion_selected", style::SELECTED, "ミニバッファの候補の、選んでいる候補"),
    ("completion_match", style::CAND_MATCH, "ミニバッファの候補の、入力と一致した文字"),
    ("completion_selected_match", style::SELECTED_MATCH, "選んでいる候補の、入力と一致した文字"),
    ("diff_added_line", style::ADDED_LINE, "差分を重ねる表示の、加えた行（背景）"),
    ("diff_removed_line", style::REMOVED_LINE, "差分を重ねる表示の、消した行（背景）"),
    ("underline_error", style::UNDERLINE_ERROR, "診断のエラーの範囲（下線。色を書かなければ [syntax] の error）"),
    ("underline_warning", style::UNDERLINE_WARNING, "診断の警告の範囲"),
    ("underline_info", style::UNDERLINE_INFO, "診断の情報とヒントの範囲"),
    ("popup", style::POPUP, "補完の小窓"),
    ("popup_selected", style::POPUP_SELECTED, "補完の小窓の、選んでいる候補"),
    ("popup_annotation", style::POPUP_ANNOT, "補完の小窓の、候補の説明（背景を書かなければ popup の背景）"),
    ("popup_match", style::POPUP_MATCH, "補完の小窓の、打った文字に合った所"),
    ("popup_selected_match", style::POPUP_SELECTED_MATCH, "選んでいる候補の、打った文字に合った所"),
    ("snippet_field", style::SNIPPET_FIELD, "スニペットの、いまの欄"),
    ("gutter", style::GUTTER, "ガター（行の左の帯）"),
    ("gutter_number", style::GUTTER_NUMBER, "ガターの行番号"),
    ("gutter_current", style::GUTTER_CURRENT, "ガターの、ポイントのある行の番号"),
    ("paren_match", style::PAREN_MATCH, "対応する括弧"),
    ("paren_mismatch", style::PAREN_MISMATCH, "対応しない括弧"),
];

/// 端末の 16 色の名前（番号の順）
const ANSI: [&str; 16] = [
    "black",
    "red",
    "green",
    "yellow",
    "blue",
    "magenta",
    "cyan",
    "white",
    "bright-black",
    "bright-red",
    "bright-green",
    "bright-yellow",
    "bright-blue",
    "bright-magenta",
    "bright-cyan",
    "bright-white",
];

/// テーマの名前に使える文字か（ファイルの名前にするので、英数字と `-`、`_` だけ）
pub fn valid_name(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// 設定のフォルダのテーマのファイル
pub fn user_file(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!("{name}.toml"))
}

/// 使えるテーマの名前（default、同梱のもの、設定のフォルダのもの。default の後は名前の順）
pub fn names(user_dir: Option<&Path>) -> Vec<String> {
    let mut v: Vec<String> = BUNDLED.iter().map(|(n, _)| n.to_string()).collect();
    if let Some(rd) = user_dir.and_then(|d| std::fs::read_dir(d).ok()) {
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().is_some_and(|x| x == "toml")
                && let Some(n) = p.file_stem().and_then(|s| s.to_str())
                && valid_name(n)
            {
                v.push(n.to_string());
            }
        }
    }
    v.retain(|n| n != DEFAULT);
    v.sort();
    v.dedup();
    v.insert(0, DEFAULT.to_string());
    v
}

/// 同梱のテーマの中身
pub fn bundled_source(name: &str) -> Option<&'static str> {
    BUNDLED.iter().find(|(n, _)| *n == name).map(|(_, s)| *s)
}

/// 設定のフォルダのテーマのファイルの、名前と中身の印（変わったら読み直す）
pub fn stamp(user_dir: Option<&Path>) -> Vec<(String, u64)> {
    use std::hash::{Hash, Hasher};
    let mut v = Vec::new();
    if let Some(rd) = user_dir.and_then(|d| std::fs::read_dir(d).ok()) {
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().is_some_and(|x| x == "toml") {
                let mut h = std::collections::hash_map::DefaultHasher::new();
                std::fs::read(&p).unwrap_or_default().hash(&mut h);
                v.push((p.display().to_string(), h.finish()));
            }
        }
    }
    v.sort();
    v
}

/// テーマを読む（受け継いだものも。[`Palette::derive`] の前の形）。`default` はファイルが無くてもある
pub fn load(name: &str, user_dir: Option<&Path>) -> Result<Palette, String> {
    load_depth(name, user_dir, 0, false)
}

/// `skip_user` なら、設定のフォルダのファイルを見ない（設定のフォルダの nord.toml が `inherits = "nord"` と書けば、
/// 同梱の nord を受け継ぐ）
fn load_depth(name: &str, user_dir: Option<&Path>, depth: usize, skip_user: bool) -> Result<Palette, String> {
    if depth > MAX_DEPTH {
        return Err(format!("テーマ {name}: inherits が深すぎる（輪になっている？）"));
    }
    if !valid_name(name) {
        return Err(format!("テーマの名前 {name:?} には、英数字と - と _ だけを使う"));
    }
    let user = user_dir.filter(|_| !skip_user).map(|d| user_file(d, name)).filter(|p| p.is_file());
    let (text, label) = match &user {
        Some(p) => {
            let t =
                std::fs::read_to_string(p).map_err(|e| format!("テーマ {name}（{}）を読めない: {e}", p.display()))?;
            (t, format!("テーマ {name}（{}）", p.display()))
        }
        None => match bundled_source(name) {
            Some(s) => (s.to_string(), format!("テーマ {name}（同梱）")),
            None if name == DEFAULT => return Ok(Palette::base()),
            None => {
                let hint = names(user_dir).join("、");
                return Err(format!("テーマ {name} は無い（あるのは {hint}）"));
            }
        },
    };
    parse(&text, &label, |parent| load_depth(parent, user_dir, depth + 1, parent == name))
}

/// テーマのファイルを読む。`inherit` は受け継ぐテーマを読む
pub fn parse(
    text: &str,
    label: &str,
    inherit: impl FnOnce(&str) -> Result<Palette, String>,
) -> Result<Palette, String> {
    // 行を知らせるため、位置を残す Document で読む
    let doc = toml_edit::Document::parse(text.to_string()).map_err(|e| format!("{label}: TOML として読めない: {e}"))?;
    let at = |span: Option<Range<usize>>| span.map_or(String::new(), |s| format!("{} 行目: ", line_of(text, s.start)));
    let err = |span: Option<Range<usize>>, msg: String| format!("{label}: {}{msg}", at(span));
    for (k, _) in doc.iter() {
        if !matches!(k, "inherits" | "description" | "background" | "palette" | "syntax" | "ui") {
            let span = doc.key(k).and_then(|k| k.span());
            return Err(err(
                span,
                format!("{k} というキーは無い（inherits、description、background、[palette]、[syntax]、[ui]）"),
            ));
        }
    }
    let parent = match doc.get("inherits") {
        None => DEFAULT.to_string(),
        Some(i) => {
            i.as_str().ok_or_else(|| err(i.span(), "inherits にはテーマの名前（文字列）を書く".into()))?.to_string()
        }
    };
    if let Some(b) = doc.get("background")
        && !matches!(b.as_str(), Some("dark" | "light"))
    {
        return Err(err(b.span(), "background には \"dark\" か \"light\" を書く".into()));
    }
    // 色の名前
    let mut names: HashMap<String, Rgb> = HashMap::new();
    if let Some(item) = doc.get("palette") {
        let t = item.as_table_like().ok_or_else(|| err(item.span(), "[palette] は表にする".into()))?;
        for (k, v) in t.iter() {
            let c = v.as_str().and_then(|s| plain_color(s, &HashMap::new()).flatten()).ok_or_else(|| {
                err(
                    v.span(),
                    format!("[palette] の {k} には色（\"#rrggbb\"、\"0\"〜\"255\"、端末の 16 色の名前）を書く"),
                )
            })?;
            names.insert(k.to_string(), c);
        }
    }
    let mut p = inherit(&parent)?;
    for (section, table) in [("syntax", SYNTAX), ("ui", UI)] {
        let Some(item) = doc.get(section) else { continue };
        let t = item.as_table_like().ok_or_else(|| err(item.span(), format!("[{section}] は表にする")))?;
        for (k, v) in t.iter() {
            let Some(&(_, n, _)) = table.iter().find(|(name, ..)| *name == k) else {
                let list: Vec<&str> = table.iter().map(|(n, ..)| *n).collect();
                return Err(err(v.span(), format!("[{section}] に {k} という項目は無い（{}）", list.join("、"))));
            };
            let mut l = look(v, &names).map_err(|m| err(v.span(), format!("[{section}] の {k}: {m}")))?;
            if section == "ui" && matches!(n, style::UNDERLINE_ERROR | style::UNDERLINE_WARNING | style::UNDERLINE_INFO)
            {
                l.flags |= attr::UNDERLINE;
            }
            let slot = if section == "syntax" { &mut p.faces[n as usize] } else { &mut p.styles[n as usize] };
            *slot = l;
        }
    }
    Ok(p)
}

/// 1 つの項目（色だけなら文字の色。表なら fg、bg、underline と飾り）
fn look(v: &Item, names: &HashMap<String, Rgb>) -> Result<Look, String> {
    if let Some(s) = v.as_str() {
        return Ok(Look { fg: color(s, names)?, ..Look::default() });
    }
    let t = v.as_table_like().ok_or("色（文字列）か、{ fg = 色, bg = 色, bold = true } の形の表を書く")?;
    let mut l = Look::default();
    for (k, x) in t.iter() {
        let s = || x.as_str().ok_or_else(|| format!("{k} には色（文字列）を書く"));
        let b = || x.as_bool().ok_or_else(|| format!("{k} には true か false を書く"));
        let flag = match k {
            "fg" => {
                l.fg = color(s()?, names)?;
                continue;
            }
            "bg" => {
                l.bg = color(s()?, names)?;
                continue;
            }
            "underline" => {
                l.underline = color(s()?, names)?;
                continue;
            }
            "bold" => attr::BOLD,
            "italic" => attr::ITALIC,
            "underlined" => attr::UNDERLINE,
            "reverse" => attr::REVERSE,
            "strike" => attr::STRIKE,
            _ => return Err(format!("{k} は書けない（fg、bg、underline、bold、italic、underlined、reverse、strike）")),
        };
        if b()? {
            l.flags |= flag;
        } else {
            l.flags &= !flag;
        }
    }
    Ok(l)
}

/// 色（`"none"` なら色を付けない）
fn color(s: &str, names: &HashMap<String, Rgb>) -> Result<Option<Rgb>, String> {
    plain_color(s, names).ok_or_else(|| {
        format!("色 {s:?} が分からない（\"#rrggbb\"、\"0\"〜\"255\"、端末の 16 色の名前、[palette] の名前、\"none\"）")
    })
}

fn plain_color(s: &str, names: &HashMap<String, Rgb>) -> Option<Option<Rgb>> {
    let s = s.trim();
    if s == "none" {
        return Some(None);
    }
    if let Some(c) = names.get(s) {
        return Some(Some(*c));
    }
    if let Some(i) = ANSI.iter().position(|n| *n == s) {
        return Some(Some(Rgb::Index(i as u8)));
    }
    Rgb::parse(s).map(Some)
}

fn line_of(text: &str, offset: usize) -> usize {
    text[..offset.min(text.len())].bytes().filter(|&b| b == b'\n').count() + 1
}

/// 色の TOML の書き方
fn fmt_color(c: Rgb) -> String {
    match c {
        Rgb::Rgb(r, g, b) => format!("\"#{r:02x}{g:02x}{b:02x}\""),
        Rgb::Index(i) if i < 16 => format!("\"{}\"", ANSI[i as usize]),
        Rgb::Index(i) => format!("\"{i}\""),
    }
}

/// 項目の TOML の書き方（色だけなら文字列）
pub fn fmt_look(l: &Look) -> String {
    if l.bg.is_none() && l.underline.is_none() && l.flags == 0 {
        return l.fg.map_or("\"none\"".into(), fmt_color);
    }
    let mut parts = Vec::new();
    for (k, c) in [("fg", l.fg), ("bg", l.bg), ("underline", l.underline)] {
        if let Some(c) = c {
            parts.push(format!("{k} = {}", fmt_color(c)));
        }
    }
    for (k, f) in [
        ("bold", attr::BOLD),
        ("italic", attr::ITALIC),
        ("underlined", attr::UNDERLINE),
        ("reverse", attr::REVERSE),
        ("strike", attr::STRIKE),
    ] {
        if l.flags & f != 0 {
            parts.push(format!("{k} = true"));
        }
    }
    format!("{{ {} }}", parts.join(", "))
}

/// 新しいテーマのひな形（`inherits` を受け継ぎ、すべての項目を、受け継ぐ色でコメントにして並べる）
pub fn template(name: &str, inherits: &str, user_dir: Option<&Path>) -> String {
    let base = load(inherits, user_dir).unwrap_or_else(|_| Palette::base());
    let mut s = format!(
        "# syake のテーマ {name}（docs/concept-r4.md §5-13）。保存すると、すぐに反映する。\n\
         # M-x load-theme で選ぶ。いつも使うなら、config.toml の [colors] に theme = \"{name}\" と書く。\n\
         #\n\
         # 色は \"#rrggbb\"、256 色の番号（\"0\"〜\"255\"）、端末の 16 色の名前（\"red\"、\"bright-black\" など。\n\
         # 端末の配色に従う）、[palette] で付けた名前、\"none\"（色を付けない）。\n\
         # 項目は、色だけ（文字の色）か、{{ fg = 色, bg = 色, underline = 色, bold = true, italic = true,\n\
         # underlined = true, reverse = true, strike = true }}。書いた項目は、受け継いだ項目をまるごと置き換える。\n\
         # 書かない項目は inherits のテーマのまま。下のコメントは {inherits} の色。\n\
         \n\
         inherits = \"{inherits}\"\n\
         description = \"\"\n\
         # background = \"dark\"  # \"dark\" か \"light\"（いまは説明のため）\n\
         \n\
         [palette]\n\
         # accent = \"#7fc8f8\"\n\
         \n\
         [syntax]\n"
    );
    for (k, n, doc) in SYNTAX {
        s.push_str(&format!("# {k} = {}  # {doc}\n", fmt_look(&base.faces[*n as usize])));
    }
    s.push_str("\n[ui]\n");
    for (k, n, doc) in UI {
        s.push_str(&format!("# {k} = {}  # {doc}\n", fmt_look(&base.styles[*n as usize])));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no_parent(_: &str) -> Result<Palette, String> {
        Ok(Palette::base())
    }

    #[test]
    fn 同梱のテーマはどれも読め_default_はこれまでの色() {
        assert_eq!(load(DEFAULT, None), Ok(Palette::base()));
        let mut p = Palette::base();
        p.derive();
        assert_eq!(p, Palette::default());
        assert!(BUNDLED.len() >= 8, "{}", BUNDLED.len());
        for (name, _) in BUNDLED {
            let p = load(name, None).unwrap_or_else(|e| panic!("{e}"));
            assert_eq!((p.faces.len(), p.styles.len()), (face::COUNT, style::COUNT));
        }
        let d = load("dark", None).unwrap();
        assert_eq!(d.faces[face::KEYWORD as usize].fg, Some(Rgb::Rgb(0xc5, 0xa3, 0xff)));
        assert_eq!(d.styles[style::TEXT as usize], Look::default(), "dark は端末の背景のまま");
        let s = load("solarized-dark", None).unwrap();
        assert_eq!(s.styles[style::TEXT as usize].bg, Some(Rgb::Rgb(0x00, 0x2b, 0x36)));
        assert!(names(None).starts_with(&["default".to_string()]));
    }

    #[test]
    fn 色の名前と表と受け継ぎ() {
        let src = r##"
inherits = "x"
[palette]
blue1 = "#112233"
[syntax]
keyword = "blue1"
comment = { fg = "bright-black", italic = true }
[ui]
region = { bg = "#445566" }
underline_error = { underline = "red" }
text = { fg = "none", bg = "17" }
"##;
        let mut asked = String::new();
        let p = parse(src, "t", |n| {
            asked = n.to_string();
            no_parent(n)
        })
        .unwrap();
        assert_eq!(asked, "x");
        assert_eq!(p.faces[face::KEYWORD as usize], Look::fg(Rgb::Rgb(0x11, 0x22, 0x33)));
        assert_eq!(p.faces[face::COMMENT as usize], Look::fg(Rgb::Index(8)).with_flags(attr::ITALIC));
        assert_eq!(p.styles[style::REGION as usize], Look::bg(Rgb::Rgb(0x44, 0x55, 0x66)));
        let u = p.styles[style::UNDERLINE_ERROR as usize];
        assert_eq!((u.underline, u.flags), (Some(Rgb::Index(1)), attr::UNDERLINE));
        assert_eq!(p.styles[style::TEXT as usize], Look::bg(Rgb::Index(17)));
        // 書かない項目は受け継いだまま
        assert_eq!(p.faces[face::STRING as usize], Palette::base().faces[face::STRING as usize]);
    }

    #[test]
    fn 書き誤りは行と項目を知らせる() {
        let e = |src: &str| parse(src, "テーマ t", no_parent).unwrap_err();
        assert!(e("[syntax]\nkeyword = \"blu\"\n").contains("2 行目: [syntax] の keyword: 色 \"blu\" が分からない"));
        assert!(e("[syntax]\nkeywrd = \"red\"\n").contains("keywrd という項目は無い"));
        assert!(e("[ui]\nregion = { bgg = \"red\" }\n").contains("bgg は書けない"));
        assert!(e("colors = 1\n").contains("colors というキーは無い"));
        assert!(e("background = \"dim\"\n").contains("\"dark\" か \"light\""));
        assert!(e("[syntax\n").contains("TOML として読めない"));
        assert!(load("no-such", None).unwrap_err().contains("テーマ no-such は無い"));
        assert!(load("../x", None).unwrap_err().contains("英数字"));
    }

    #[test]
    fn 設定のフォルダのテーマは同梱のものより先で_輪は止める() {
        let d = std::env::temp_dir().join(format!("syake-theme-test-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("dark.toml"), "[syntax]\nkeyword = \"#010203\"\n").unwrap();
        std::fs::write(d.join("mine.toml"), "inherits = \"dark\"\n").unwrap();
        std::fs::write(d.join("a.toml"), "inherits = \"b\"\n").unwrap();
        // 同じ名前を受け継げば、同梱のものを受け継ぐ
        std::fs::write(d.join("nord.toml"), "inherits = \"nord\"\n[syntax]\nstring = \"red\"\n").unwrap();
        let n = load("nord", Some(&d)).unwrap();
        assert_eq!(n.faces[face::STRING as usize].fg, Some(Rgb::Index(1)));
        assert_eq!(n.styles[style::TEXT as usize], load("nord", None).unwrap().styles[style::TEXT as usize]);
        std::fs::write(d.join("b.toml"), "inherits = \"a\"\n").unwrap();
        let p = load("mine", Some(&d)).unwrap();
        assert_eq!(p.faces[face::KEYWORD as usize].fg, Some(Rgb::Rgb(1, 2, 3)));
        assert!(load("a", Some(&d)).unwrap_err().contains("深すぎる"));
        let n = names(Some(&d));
        assert!(n.contains(&"mine".to_string()) && n.contains(&"nord".to_string()), "{n:?}");
        assert_eq!(n.iter().filter(|x| *x == "dark").count(), 1);
        let s1 = stamp(Some(&d));
        std::fs::write(d.join("mine.toml"), "inherits = \"light\"\n").unwrap();
        assert_ne!(stamp(Some(&d)), s1);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn ひな形はそのまま読め_受け継ぐ色をコメントに並べる() {
        let t = template("mine", "dark", None);
        assert!(t.contains("inherits = \"dark\""));
        assert!(t.contains("# keyword = \"#c5a3ff\"  # キーワード"), "{t}");
        assert!(t.contains("# mode_line = { reverse = true }"), "{t}");
        let p = parse(&t, "t", |n| load(n, None)).unwrap();
        assert_eq!(p, load("dark", None).unwrap());
        // 項目の書き方を読み戻せる
        for l in [Look::fg(Rgb::Index(3)), Look::bg(Rgb::Rgb(1, 2, 3)).with_flags(attr::BOLD | attr::STRIKE)] {
            let src = format!("[ui]\nregion = {}\n", fmt_look(&l));
            assert_eq!(parse(&src, "t", no_parent).unwrap().styles[style::REGION as usize], l);
        }
    }
}
