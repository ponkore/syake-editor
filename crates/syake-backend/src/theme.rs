//! カラーテーマ（docs/concept-r4.md §5-13）。設定の `colors.theme` で選び、`[colors]` の色で上書きする。
//!
//! - テーマは TOML のファイル。同梱のもの（リポジトリの `themes/`。build.rs が実行ファイルに埋め込む）と、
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
use syake_i18n::tr;

use syake_protocol::msg::{Look, Palette, Rgb, attr, face, style};
use toml_edit::Item;

mod bundled {
    include!(concat!(env!("OUT_DIR"), "/bundled_themes.rs"));
}

/// 同梱のテーマ（名前、中身）
pub use bundled::THEMES as BUNDLED;

/// 既定のテーマ（ファイルが無くてもある）
pub const DEFAULT: &str = "default";

/// 端末の背景の明暗で選ぶ（設定の `colors.theme_dark` と `colors.theme_light`）。ファイルは無い
pub const AUTO: &str = "auto";

/// 受け継ぐ深さの上限（輪になっているときに止める）
const MAX_DEPTH: usize = 8;

/// 構文の色の項目（`[syntax]`）: 名前、番号、説明
pub const SYNTAX: &[(&str, u8, &str)] = &[
    ("comment", face::COMMENT, "Comments"),
    ("string", face::STRING, "Strings and characters"),
    ("keyword", face::KEYWORD, "Keywords, self and so on"),
    ("function", face::FUNCTION, "Functions and methods"),
    ("type", face::TYPE, "Types, modules and JSON keys"),
    ("constant", face::CONSTANT, "Constants, numbers, booleans and escapes"),
    ("attribute", face::ATTRIBUTE, "Attributes, labels and macros"),
    ("diff_added", face::DIFF_ADDED, "Added lines in a diff, and the git markers"),
    ("diff_removed", face::DIFF_REMOVED, "Removed lines in a diff"),
    ("diff_hunk", face::DIFF_HUNK, "Hunk headers in a diff (@@ … @@)"),
    ("diff_header", face::DIFF_HEADER, "File headers in a diff (--- / +++)"),
    ("error", face::DIAG_ERROR, "Diagnostics: errors (the gutter mark; also the color of the underline)"),
    ("warning", face::DIAG_WARNING, "Diagnostics: warnings"),
    ("info", face::DIAG_INFO, "Diagnostics: information and hints"),
    ("heading", face::HEADING, "Headings in documents"),
    ("heading_2", face::HEADING_2, "Headings of the second level (without a color, that of type is used, in bold)"),
    ("heading_3", face::HEADING_3, "Headings of the third level (keyword)"),
    ("heading_4", face::HEADING_4, "Headings of the fourth level (string)"),
    ("heading_5", face::HEADING_5, "Headings of the fifth level (constant)"),
    ("heading_6", face::HEADING_6, "Headings of the sixth level (attribute)"),
    ("bold", face::STRONG, "Bold text in documents"),
    ("italic", face::EMPHASIS, "Italic text in documents"),
    ("link", face::LINK, "Links in documents"),
    ("strike", face::STRIKE, "Struck-out text in documents"),
    ("markup", face::MARKUP, "Markup in documents (# of headings, - of lists and so on)"),
];

/// 画面のスタイルの項目（`[ui]`）: 名前、番号、説明
pub const UI: &[(&str, u8, &str)] = &[
    ("text", style::TEXT, "Text (under all other colors; a background here fills the whole screen)"),
    ("mode_line", style::MODE_LINE, "The mode line of the selected window"),
    (
        "mode_line_inactive",
        style::MODE_LINE_INACTIVE,
        "The mode lines of other windows, and the lines between windows side by side",
    ),
    ("echo", style::ECHO, "Messages in the echo area"),
    ("prompt", style::PROMPT, "The minibuffer prompt"),
    ("dim", style::DIM, "Dimmed text (wrap marks, control characters, dim in extensions)"),
    ("region", style::REGION, "The region"),
    ("multiple_cursor", style::CURSOR, "Multiple cursors: the other cursors"),
    (
        "cursor",
        style::POINT,
        "The cursor (only the text color is used; without one, the color of the terminal is kept)",
    ),
    ("isearch", style::MATCH, "Incremental search: the current match"),
    ("isearch_lazy", style::LAZY, "Incremental search: other matches (also highlight in extensions)"),
    ("isearch_fail", style::FAIL, "Incremental search: the part that was not found"),
    ("completion_selected", style::SELECTED, "Minibuffer candidates: the selected one"),
    ("completion_match", style::CAND_MATCH, "Minibuffer candidates: the characters that match the input"),
    ("completion_selected_match", style::SELECTED_MATCH, "The selected candidate: the characters that match the input"),
    ("diff_added_line", style::ADDED_LINE, "Added lines when changes are shown in the buffer (background)"),
    ("diff_removed_line", style::REMOVED_LINE, "Removed lines when changes are shown in the buffer (background)"),
    (
        "diff_added_word",
        style::ADDED_WORD,
        "The changed words within added lines, in diffs and in the buffer (background)",
    ),
    (
        "diff_removed_word",
        style::REMOVED_WORD,
        "The changed words within removed lines, in diffs and in the buffer (background)",
    ),
    (
        "underline_error",
        style::UNDERLINE_ERROR,
        "The range of an error (underline; without a color, error in [syntax] is used)",
    ),
    ("underline_warning", style::UNDERLINE_WARNING, "The range of a warning"),
    ("underline_info", style::UNDERLINE_INFO, "The range of information and hints"),
    ("popup", style::POPUP, "The completion popup"),
    ("popup_selected", style::POPUP_SELECTED, "The completion popup: the selected candidate"),
    (
        "popup_annotation",
        style::POPUP_ANNOT,
        "The completion popup: descriptions (without a background, that of popup is used)",
    ),
    ("popup_match", style::POPUP_MATCH, "The completion popup: what matches the typed text"),
    (
        "popup_selected_match",
        style::POPUP_SELECTED_MATCH,
        "The completion popup: what matches the typed text in the selected candidate",
    ),
    ("snippet_field", style::SNIPPET_FIELD, "Snippets: the current field"),
    ("gutter", style::GUTTER, "The gutter (the strip at the left of lines)"),
    ("gutter_number", style::GUTTER_NUMBER, "Line numbers in the gutter"),
    ("gutter_current", style::GUTTER_CURRENT, "The line number of the line at point"),
    ("paren_match", style::PAREN_MATCH, "Matching parentheses"),
    ("paren_mismatch", style::PAREN_MISMATCH, "Unmatched parentheses"),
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
        return Err(tr!("Theme {name}: inherits is nested too deeply (a loop?)", name));
    }
    if !valid_name(name) {
        return Err(tr!("A theme name can use only letters, digits, - and _: {name}", name = format!("{name:?}")));
    }
    let user = user_dir.filter(|_| !skip_user).map(|d| user_file(d, name)).filter(|p| p.is_file());
    let (text, label) = match &user {
        Some(p) => {
            let t = std::fs::read_to_string(p).map_err(|e| {
                tr!("Cannot read the theme {name} ({path}): {error}", name, path = p.display(), error = e)
            })?;
            (t, tr!("Theme {name} ({path})", name, path = p.display()))
        }
        None => match bundled_source(name) {
            Some(s) => (s.to_string(), tr!("Theme {name} (bundled)", name)),
            None if name == DEFAULT => return Ok(Palette::base()),
            None => {
                let hint = names(user_dir).join(&tr!(", "));
                return Err(tr!("There is no theme named {name} (available: {names})", name, names = hint));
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
    let doc = toml_edit::Document::parse(text.to_string())
        .map_err(|e| tr!("{file}: not valid TOML: {error}", file = label, error = e))?;
    let at = |span: Option<Range<usize>>| {
        span.map_or(String::new(), |s| tr!("line {line}: ", line = line_of(text, s.start)))
    };
    let err = |span: Option<Range<usize>>, msg: String| format!("{label}: {}{msg}", at(span));
    for (k, _) in doc.iter() {
        if !matches!(k, "inherits" | "description" | "background" | "palette" | "syntax" | "ui") {
            let span = doc.key(k).and_then(|k| k.span());
            return Err(err(
                span,
                tr!(
                    "There is no key named {key} (inherits, description, background, [palette], [syntax], [ui])",
                    key = k
                ),
            ));
        }
    }
    let parent = match doc.get("inherits") {
        None => DEFAULT.to_string(),
        Some(i) => {
            i.as_str().ok_or_else(|| err(i.span(), tr!("inherits must be a theme name (a string)")))?.to_string()
        }
    };
    if let Some(b) = doc.get("background")
        && !matches!(b.as_str(), Some("dark" | "light"))
    {
        return Err(err(b.span(), tr!("background must be \"dark\" or \"light\"")));
    }
    // 色の名前
    let mut names: HashMap<String, Rgb> = HashMap::new();
    if let Some(item) = doc.get("palette") {
        let t = item.as_table_like().ok_or_else(|| err(item.span(), tr!("[palette] must be a table")))?;
        for (k, v) in t.iter() {
            let c = v.as_str().and_then(|s| plain_color(s, &HashMap::new()).flatten()).ok_or_else(|| {
                err(
                    v.span(),
                    tr!("{key} in [palette] must be a color (\"#rrggbb\", \"0\" to \"255\", or one of the 16 terminal color names)", key = k),
                )
            })?;
            names.insert(k.to_string(), c);
        }
    }
    let mut p = inherit(&parent)?;
    for (section, table) in [("syntax", SYNTAX), ("ui", UI)] {
        let Some(item) = doc.get(section) else { continue };
        let t = item.as_table_like().ok_or_else(|| err(item.span(), tr!("[{section}] must be a table", section)))?;
        for (k, v) in t.iter() {
            let Some(&(_, n, _)) = table.iter().find(|(name, ..)| *name == k) else {
                let list: Vec<&str> = table.iter().map(|(n, ..)| *n).collect();
                return Err(err(
                    v.span(),
                    tr!(
                        "There is no item named {key} in [{section}] ({names})",
                        section,
                        key = k,
                        names = list.join(&tr!(", "))
                    ),
                ));
            };
            let mut l = look(v, &names)
                .map_err(|m| err(v.span(), tr!("{key} in [{section}]: {message}", section, key = k, message = m)))?;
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
    let t = v
        .as_table_like()
        .ok_or_else(|| tr!("Write a color (a string), or a table like {{ fg = color, bg = color, bold = true }}"))?;
    let mut l = Look::default();
    for (k, x) in t.iter() {
        let s = || x.as_str().ok_or_else(|| tr!("{key} must be a color (a string)", key = k));
        let b = || x.as_bool().ok_or_else(|| tr!("{key} must be true or false", key = k));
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
            _ => {
                return Err(tr!(
                    "{key} is not allowed (fg, bg, underline, bold, italic, underlined, reverse, strike)",
                    key = k
                ));
            }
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
        tr!("Unknown color {color} (\"#rrggbb\", \"0\" to \"255\", one of the 16 terminal color names, a name in [palette], or \"none\")", color = format!("{s:?}"))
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

/// 拡張が色として書く、テーマの項目（`keyword`、`region`、`mode_line.fg`）。`.fg` も `.bg` も無ければ、構文の色は
/// 文字の色、画面の色は使う所（`bg` なら背景）に合わせる
pub fn item_color(name: &str, bg: bool) -> Option<Rgb> {
    let (name, bg) = match name.rsplit_once('.') {
        Some((n, "fg")) => (n, false),
        Some((n, "bg")) => (n, true),
        Some(_) => return None,
        None => (name, bg),
    };
    let find = |table: &[(&str, u8, &str)]| table.iter().find(|(n, ..)| *n == name).map(|t| t.1);
    let ui = |n| if bg { Rgb::Bg(n) } else { Rgb::Fg(n) };
    find(SYNTAX).map(Rgb::Face).or_else(|| find(UI).map(ui))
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
        // テーマのファイルには無い（拡張の色だけ）
        Rgb::Face(_) | Rgb::Fg(_) | Rgb::Bg(_) => "\"none\"".into(),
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
    let head = [
        tr!("Theme {name} of syake (docs/concept-r4.md §5-13). Saving applies it at once.", name),
        tr!(
            "Choose it with M-x load-theme. To use it always, write theme = \"{name}\" in [colors] of config.toml.",
            name
        ),
        String::new(),
        tr!(
            "A color is \"#rrggbb\", a 256-color number (\"0\" to \"255\"), one of the 16 terminal color names (such as \"red\" and \"bright-black\","
        ),
        tr!("which follow the colors of the terminal), a name in [palette], or \"none\" (no color)."),
        tr!(
            "An item is a color (of the text), or {{ fg = color, bg = color, underline = color, bold = true, italic = true,"
        ),
        tr!(
            "underlined = true, reverse = true, strike = true }}. An item written here replaces the whole inherited item."
        ),
        tr!(
            "Items not written here stay as in the theme of inherits. The comments below are the colors of {inherits}.",
            inherits
        ),
    ];
    let mut s: String = head.iter().map(|l| format!("{}\n", format!("# {l}").trim_end())).collect();
    s.push_str(&format!(
        "\ninherits = \"{inherits}\"\ndescription = \"\"\n# background = \"dark\"  # {}\n\
         \n[palette]\n# accent = \"#7fc8f8\"\n\n[syntax]\n",
        tr!("\"dark\" or \"light\" (only a description for now)")
    ));
    for (k, n, doc) in SYNTAX {
        let doc = syake_i18n::text(doc);
        s.push_str(&format!("# {k} = {}  # {doc}\n", fmt_look(&base.faces[*n as usize])));
    }
    s.push_str("\n[ui]\n");
    for (k, n, doc) in UI {
        let doc = syake_i18n::text(doc);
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
        crate::test_ja();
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
        crate::test_ja();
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
        crate::test_ja();
        let t = template("mine", "dark", None);
        assert!(t.contains("inherits = \"dark\""));
        assert!(t.contains("# keyword = \"#c5a3ff\"  # キーワード"), "{t}");
        assert!(t.contains("# mode_line = { reverse = true }"), "{t}");
        let p = parse(&t, "t", |n| load(n, None)).unwrap();
        assert_eq!(p, load("dark", None).unwrap());
        // 英語でも同じ
        let en = syake_i18n::with(Default::default(), || template("mine", "dark", None));
        assert!(en.starts_with("# Theme mine of syake") && en.contains("  # Keywords, self and so on\n"), "{en}");
        assert!(en.contains("or { fg = color,"), "{en}");
        assert_eq!(parse(&en, "t", |n| load(n, None)).unwrap(), p);
        // 項目の書き方を読み戻せる
        for l in [Look::fg(Rgb::Index(3)), Look::bg(Rgb::Rgb(1, 2, 3)).with_flags(attr::BOLD | attr::STRIKE)] {
            let src = format!("[ui]\nregion = {}\n", fmt_look(&l));
            assert_eq!(parse(&src, "t", no_parent).unwrap().styles[style::REGION as usize], l);
        }
    }
}
