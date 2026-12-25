//! ファイルの種類ごとのアイコン（Nerd Font。docs/concept-r4.md §5-20）。
//!
//! - 表は TOML。同梱の `icons.toml`（リポジトリのルート） に、設定のフォルダの `icons.toml` を重ねる（書いた項目だけを置き換える）
//! - 出すのは、設定の `display.nerd_font_available` が true の端末だけ（呼ぶ側で確かめる）。Nerd Font が
//!   あるかどうかは端末に尋ねられないので、端末ごとの設定にしてある
//! - 名前はどれも小文字で比べる

use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use syake_i18n::tr;

use syake_protocol::msg::Rgb;
use toml_edit::Item;

/// 同梱の表
const BUNDLED: &str = include_str!("../../../icons.toml");

/// 設定のフォルダの表のファイルの名前
pub const FILE: &str = "icons.toml";

/// 1 つのアイコン（文字と色）
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Icon {
    pub glyph: String,
    /// 色（無ければ、ふだんの文字の色）
    pub color: Option<Rgb>,
}

type Section = HashMap<String, Option<Icon>>;

/// アイコンの表（値が None なら、出さないと書いたもの）
#[derive(Clone, Debug, Default)]
pub struct Icons {
    colors: HashMap<String, Rgb>,
    kinds: Section,
    files: Section,
    extensions: Section,
    directories: Section,
    modes: Section,
}

/// 設定のフォルダの表のファイル
pub fn user_file(config_dir: &Path) -> PathBuf {
    config_dir.join(FILE)
}

impl Icons {
    /// 同梱の表に、`user` の表を重ねる。`user` が読めなければ、同梱のものだけにして、その理由も返す
    pub fn load(user: Option<&Path>) -> (Icons, Option<String>) {
        let mut base = Icons::default();
        base.merge(BUNDLED, &tr!("the bundled icons.toml")).expect("同梱の表は正しい（テストで確かめている）");
        let Some(p) = user.filter(|p| p.is_file()) else { return (base, None) };
        let label = tr!("the icon table ({path})", path = p.display());
        let mut icons = base.clone();
        let r = std::fs::read_to_string(p)
            .map_err(|e| tr!("Cannot read {file}: {error}", file = label, error = e))
            .and_then(|t| icons.merge(&t, &label));
        match r {
            Ok(()) => (icons, None),
            Err(e) => (base, Some(e)),
        }
    }

    /// 表を重ねる
    fn merge(&mut self, text: &str, label: &str) -> Result<(), String> {
        let doc = toml_edit::Document::parse(text.to_string())
            .map_err(|e| tr!("{file}: not valid TOML: {error}", file = label, error = e))?;
        let err = |span: Option<Range<usize>>, msg: String| {
            let line = span.map_or(String::new(), |s| {
                tr!("line {line}: ", line = text[..s.start.min(text.len())].matches('\n').count() + 1)
            });
            format!("{label}: {line}{msg}")
        };
        if let Some(item) = doc.get("colors") {
            let t = item.as_table_like().ok_or_else(|| err(item.span(), tr!("[colors] must be a table")))?;
            for (k, v) in t.iter() {
                let c = v.as_str().and_then(Rgb::parse).ok_or_else(|| {
                    err(v.span(), tr!("{key} in [colors] must be a color (\"#rrggbb\" or \"0\" to \"255\")", key = k))
                })?;
                self.colors.insert(k.to_string(), c);
            }
        }
        let colors = self.colors.clone();
        for (name, item) in doc.iter() {
            let section = match name {
                "colors" => continue,
                "kinds" => &mut self.kinds,
                "files" => &mut self.files,
                "extensions" => &mut self.extensions,
                "directories" => &mut self.directories,
                "modes" => &mut self.modes,
                _ => {
                    return Err(err(
                        item.span(),
                        tr!(
                            "There is no table named {name} (colors, kinds, files, extensions, directories, modes)",
                            name
                        ),
                    ));
                }
            };
            let t = item.as_table_like().ok_or_else(|| err(item.span(), tr!("[{name}] must be a table", name)))?;
            for (k, v) in t.iter() {
                let icon = icon(v, &colors)
                    .map_err(|m| err(v.span(), tr!("{key} in [{name}]: {message}", name, key = k, message = m)))?;
                section.insert(k.trim_start_matches(if name == "extensions" { "." } else { "" }).to_lowercase(), icon);
            }
        }
        Ok(())
    }

    /// 種類のアイコン（`file`、`directory`、ミニバッファのカテゴリの `command` など）
    pub fn kind(&self, name: &str) -> Option<&Icon> {
        self.kinds.get(name)?.as_ref()
    }

    /// ファイルのアイコン（名前の全体 → 拡張子（長い方から） → 「.」で始まるもの → ふつうのファイル）
    pub fn file(&self, name: &str) -> Option<&Icon> {
        let n = base_name(name).to_lowercase();
        if let Some(i) = self.files.get(&n) {
            return i.as_ref();
        }
        // 「.」で始まる名前の、始めの点は拡張子の区切りではない
        for (i, _) in n.match_indices('.').filter(|(i, _)| *i > 0) {
            if let Some(x) = self.extensions.get(&n[i + 1..]) {
                return x.as_ref();
            }
        }
        self.kind(if n.starts_with('.') { "dotfile" } else { "file" })
    }

    /// フォルダのアイコン
    pub fn directory(&self, name: &str) -> Option<&Icon> {
        match self.directories.get(&base_name(name).to_lowercase()) {
            Some(i) => i.as_ref(),
            None => self.kind("directory"),
        }
    }

    /// ファイルを開いていないバッファの、モードのアイコン
    pub fn mode(&self, name: &str) -> Option<&Icon> {
        match self.modes.get(&name.to_lowercase()) {
            Some(i) => i.as_ref(),
            None => self.kind("buffer"),
        }
    }
}

/// パスの最後の名前（後ろの区切りは除く）
fn base_name(path: &str) -> &str {
    let p = path.trim_end_matches(['/', '\\']);
    p.rsplit(['/', '\\']).next().unwrap_or(p)
}

/// 1 つの項目: `"文字"` か `["文字", "色"]`。文字が空なら、出さない
fn icon(v: &Item, colors: &HashMap<String, Rgb>) -> Result<Option<Icon>, String> {
    let how = tr!("Write \"character\" or [\"character\", \"color\"]");
    let (glyph, color) = match (v.as_str(), v.as_array()) {
        (Some(s), _) => (s, None),
        (_, Some(a)) => match (a.len(), a.get(0).and_then(|x| x.as_str()), a.get(1).and_then(|x| x.as_str())) {
            (2, Some(g), Some(c)) => (g, Some(c)),
            _ => return Err(how),
        },
        _ => return Err(how),
    };
    let color = match color {
        None => None,
        Some(c) => Some(colors.get(c).copied().or_else(|| Rgb::parse(c)).ok_or_else(|| {
            tr!(
                "Unknown color {color} (a name in [colors], \"#rrggbb\", or \"0\" to \"255\")",
                color = format!("{c:?}")
            )
        })?),
    };
    match glyph.chars().count() {
        0 => Ok(None),
        1 if !glyph.chars().any(char::is_control) => Ok(Some(Icon { glyph: glyph.into(), color })),
        _ => Err(tr!("An icon must be one character")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn glyph(i: Option<&Icon>) -> &str {
        i.map_or("", |i| i.glyph.as_str())
    }

    #[test]
    fn 同梱の表を名前と拡張子で引く() {
        let (t, err) = Icons::load(None);
        assert_eq!(err, None);
        assert_eq!(glyph(t.file("main.rs")), "\u{e7a8}");
        assert_eq!(t.file("/a/b/MAIN.RS"), t.file("main.rs"), "パスと大文字");
        // 名前の全体は、拡張子より先
        assert_ne!(t.file("Cargo.toml"), t.file("a.toml"));
        // 点がいくつあっても、知っている拡張子を引く
        assert_eq!(t.file("a.tar.gz"), t.file("a.gz"));
        assert_eq!(t.file("a.test.ts"), t.file("a.ts"));
        // 知らないもの
        assert_eq!(t.file("noext"), t.kind("file"));
        assert_eq!(t.file("a.unknown"), t.kind("file"));
        assert_eq!(t.file(".rs"), t.kind("dotfile"), "始めの点は拡張子ではない");
        assert_eq!(t.file(".foo.json"), t.file("a.json"));
        // フォルダ、モード
        assert_ne!(t.directory("src/"), t.kind("directory"));
        assert_eq!(t.directory("nosuch"), t.kind("directory"));
        assert_ne!(t.mode("Shell"), t.kind("buffer"));
        assert_eq!(t.mode("Fundamental"), t.kind("buffer"));
        assert_eq!(t.kind("no-such-category"), None);
        // どれも私用領域の 1 文字（Nerd Fonts）
        for s in [&t.kinds, &t.files, &t.extensions, &t.directories, &t.modes] {
            for i in s.values().flatten() {
                let c = i.glyph.chars().next().unwrap() as u32;
                assert!((0xE000..=0xF8FF).contains(&c) || (0xF0000..=0xFFFFD).contains(&c), "{i:?}");
                assert!(i.color.is_some(), "{i:?}");
            }
        }
    }

    #[test]
    fn 設定のフォルダの表を重ねる() {
        crate::test_ja();
        let dir = std::env::temp_dir().join(format!("syake-icons-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = user_file(&dir);
        std::fs::write(
            &p,
            "[colors]\nmine = \"#010203\"\n[extensions]\n\".RS\" = [\"R\", \"mine\"]\nlog = \"\"\nfoo = \"F\"\nd.ts = [\"D\", \"5\"]\n",
        )
        .unwrap();
        // d.ts は、引用符が無ければ入れ子の表になるので断る
        let (t, err) = Icons::load(Some(&p));
        let err = err.unwrap();
        assert!(err.contains("[extensions] の d") && err.contains("行目"), "{err}");
        assert_eq!(glyph(t.file("a.rs")), "\u{e7a8}", "読めなければ同梱のもの");
        std::fs::write(
            &p,
            "[colors]\nmine = \"#010203\"\n[extensions]\n\".RS\" = [\"R\", \"mine\"]\nlog = \"\"\nfoo = \"F\"\n\"d.ts\" = [\"D\", \"5\"]\n",
        )
        .unwrap();
        let (t, err) = Icons::load(Some(&p));
        assert_eq!(err, None);
        assert_eq!(t.file("a.rs"), Some(&Icon { glyph: "R".into(), color: Some(Rgb::Rgb(1, 2, 3)) }));
        assert_eq!(t.file("a.foo"), Some(&Icon { glyph: "F".into(), color: None }));
        assert_eq!(glyph(t.file("a.d.ts")), "D");
        assert_eq!(t.file("a.log"), None, "空なら出さない");
        assert_eq!(glyph(t.file("a.toml")), "\u{e6b2}", "書いていないものは同梱のまま");
        for (src, want) in [
            ("[nosuch]\na = \"x\"\n", "nosuch という表は無い"),
            ("[files]\na = [\"x\", \"nocolor\"]\n", "2 行目: [files] の a: 色 \"nocolor\" が分からない"),
            ("[files]\na = \"xy\"\n", "1 文字"),
            ("[files\n", "TOML として読めない"),
        ] {
            std::fs::write(&p, src).unwrap();
            let e = Icons::load(Some(&p)).1.unwrap();
            assert!(e.contains(want), "{e}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
