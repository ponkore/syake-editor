//! 設定のファイルを、コメントと並びを残したまま書き換える（docs/concept-r4.md §4-6）。
//!
//! 文字のまま、要る所だけを書き換える:
//!
//! - 書いてある設定は、値だけを替える（行の後ろのコメントも残る）
//! - 書いていない設定は、その表の中の `# 名前 = …`（雛形の行）があればそれを、無ければ表の終わりに書く。表も無ければ、
//!   雛形の `# [表]` のコメントを外すか、ファイルの終わりに表を足す
//! - 既定に戻すときは、行を消す。雛形の行だったら（すぐ上がコメントなら）、既定値のコメントに戻す
//!
//! 書き換えた後の中身を読んで、変えたい設定だけが変わったことを確かめる。違っていたら、toml_edit で書き換える。
//! 設定の名前は、表をたどる名前の並びで渡す（`["mode", "rust", "editor", "tab_width"]`、`["keys", "C-x ."]`）。名前の中に
//! `.` があってもよい

use std::collections::BTreeMap;
use std::ops::Range;

use syake_i18n::tr;
use toml_edit::{Document, DocumentMut, InlineTable, Item, Key, Table, Value};

/// 設定の名前（表をたどる名前の並び）→ 値の表記
type Flat = BTreeMap<Vec<String>, String>;

fn plain(v: &Value) -> String {
    let mut v = v.clone();
    v.decor_mut().clear();
    v.to_string()
}

fn flat(src: &str) -> Result<Flat, String> {
    fn walk(t: &dyn toml_edit::TableLike, prefix: &[String], out: &mut Flat) {
        for (k, item) in t.iter() {
            let path = [prefix, &[k.to_string()]].concat();
            match item.as_table_like() {
                Some(t) => walk(t, &path, out),
                None => {
                    out.insert(path, item.as_value().map_or_else(|| item.to_string(), plain));
                }
            }
        }
    }
    let doc: DocumentMut = src.parse().map_err(|e: toml_edit::TomlError| {
        let msg = e.message().trim().to_string();
        tr!("The configuration file is not valid TOML, so it was not changed: {error}", error = msg)
    })?;
    let mut out = Flat::new();
    walk(doc.as_table(), &[], &mut out);
    Ok(out)
}

/// 書いてある設定の、名前と値の範囲
fn place(src: &str, key: &[&str]) -> Option<(Range<usize>, Range<usize>)> {
    let doc = Document::parse(src).ok()?;
    let mut t: &dyn toml_edit::TableLike = doc.as_table();
    let mut parts = key.iter().peekable();
    while let Some(k) = parts.next() {
        let (name, item) = t.get_key_value(k)?;
        if parts.peek().is_none() {
            return Some((name.span()?, item.span()?));
        }
        t = item.as_table_like()?;
    }
    None
}

/// 行（始まり、改行を除いた中身、次の行の始まり）
fn lines(src: &str) -> Vec<(usize, &str, usize)> {
    let mut at = 0;
    src.split_inclusive('\n')
        .map(|raw| {
            let start = at;
            at += raw.len();
            (start, raw.trim_end_matches(['\n', '\r']), at)
        })
        .collect()
}

/// `key` の `i` 番目の名前の書き方（要れば引用符で囲む。キーの割り当ては、いつも囲む）
fn word(key: &[&str], i: usize) -> String {
    let binding = i > 0 && key[i - 1] == "keys" && (i == 1 || key[0] == "profile");
    if binding {
        plain(&key[i].into())
    } else {
        Key::new(key[i]).default_repr().as_raw().as_str().unwrap_or(key[i]).into()
    }
}

/// `key[from..to]` を `.` でつないだもの
fn dotted(key: &[&str], from: usize, to: usize) -> String {
    (from..to).map(|i| word(key, i)).collect::<Vec<_>>().join(".")
}

/// `[表]` の行なら、その名前。`off` なら、コメントにしたもの（`# [表]`）
fn header(line: &str, off: bool) -> Option<Vec<String>> {
    let t = line.trim();
    let t = if off { t.strip_prefix('#')?.trim_start() } else { t };
    let (name, rest) = t.strip_prefix('[')?.split_once(']')?;
    let rest = rest.trim_start();
    let ok = !name.is_empty() && (rest.is_empty() || (rest.starts_with('#') && !off));
    if !ok || name.starts_with('[') {
        return None;
    }
    Some(Key::parse(name.trim()).ok()?.iter().map(|k| k.get().to_string()).collect())
}

/// 設定 `key` を値 `v` にした、ファイルの中身
pub fn set(src: &str, key: &[&str], v: &Value) -> Result<String, String> {
    let text = plain(v);
    let mut want = flat(src)?;
    let had = want.insert(owned(key), text.clone()).is_some();
    let good = |new: &String| flat(new).is_ok_and(|f| f == want);
    if had {
        if let Some((_, r)) = place(src, key) {
            let mut new = src.to_string();
            new.replace_range(r, &text);
            if good(&new) {
                return Ok(new);
            }
        }
    } else if let Some(new) = insert(src, key, &text).into_iter().find(good) {
        return Ok(new);
    }
    let new = by_toml_edit(src, key, Some(v))?;
    if good(&new) { Ok(new) } else { Err(cannot(key)) }
}

fn owned(key: &[&str]) -> Vec<String> {
    key.iter().map(|k| k.to_string()).collect()
}

/// 新しいプロファイル `name` を、終わりに足した中身。`when` は、条件の名前と値
pub fn add_profile(src: &str, name: &str, when: &[(&str, Value)]) -> Result<String, String> {
    let mut want = flat(src)?;
    let mut t = InlineTable::new();
    for (k, v) in when {
        t.insert(*k, v.clone());
        want.insert(owned(&["profile", name, "when", k]), plain(v));
    }
    let eol = if src.contains("\r\n") { "\r\n" } else { "\n" };
    let gap = if src.is_empty() || src.ends_with('\n') { "" } else { eol };
    let head = dotted(&["profile", name], 0, 2);
    let new = format!("{src}{gap}{eol}[{head}]{eol}when = {}{eol}", plain(&t.into()));
    if flat(&new).is_ok_and(|f| f == want) { Ok(new) } else { Err(cannot(&["profile", name])) }
}

/// 設定 `key` を書いていない形にした、ファイルの中身。`default` は、雛形の行に戻すときの値（戻さないなら空）
pub fn unset(src: &str, key: &[&str], default: &str) -> Result<String, String> {
    let mut want = flat(src)?;
    if want.remove(&owned(key)).is_none() {
        return Ok(src.to_string());
    }
    let good = |new: &String| flat(new).is_ok_and(|f| f == want);
    if let Some((k, v)) = place(src, key) {
        let from = src[..k.start].rfind('\n').map_or(0, |i| i + 1);
        let to = src[v.end..].find('\n').map_or(src.len(), |i| v.end + i + 1);
        let after = src[v.end..to].trim();
        // 行の頭からの名前（`rust.command` のように、ドットでつないだ形も）
        let name = src[from..k.end].trim();
        if !name.contains(['=', '{', '[', ',']) && (after.is_empty() || after.starts_with('#')) {
            let above = src[..from].trim_end_matches(['\n', '\r']).rsplit('\n').next().unwrap_or("").trim_start();
            let sample = above.starts_with('#') && !src[..from].ends_with("\n\n") && default.lines().count() == 1;
            let eol = &src[src[from..to].trim_end_matches(['\n', '\r']).len() + from..to];
            let line = if sample { format!("# {name} = {default}{eol}") } else { String::new() };
            let new = format!("{}{line}{}", &src[..from], &src[to..]);
            if good(&new) {
                return Ok(new);
            }
        }
    }
    let new = by_toml_edit(src, key, None)?;
    if good(&new) { Ok(new) } else { Err(cannot(key)) }
}

fn cannot(key: &[&str]) -> String {
    let key = dotted(key, 0, key.len());
    tr!("Cannot change {key} in the configuration file (edit it with M-x find-config-file)", key)
}

/// 書いていない設定を加えた中身の候補（よい順）
fn insert(src: &str, key: &[&str], text: &str) -> Vec<String> {
    let eol = if src.contains("\r\n") { "\r\n" } else { "\n" };
    let ls = lines(src);
    // 表の名前と、その中の名前の分け方（`lsp.rust` と `command`、`lsp` と `rust.command`）
    let n = key.len();
    let splits: Vec<(Vec<String>, String, String)> =
        (1..n).rev().map(|i| (owned(&key[..i]), dotted(key, 0, i), dotted(key, i, n))).collect();
    let mut out = Vec::new();
    for off in [false, true] {
        for (path, sec, name) in &splits {
            for (h, l) in ls.iter().enumerate().filter(|(_, l)| header(l.1, off).as_ref() == Some(path)) {
                let body = &ls[h + 1..];
                let n = body
                    .iter()
                    .position(|l| header(l.1, false).is_some() || header(l.1, true).is_some())
                    .unwrap_or(body.len());
                let body = &body[..n];
                let line = format!("{name} = {text}");
                // 雛形の行（# 名前 = 値）
                let sample = body.iter().find(|l| {
                    let t = l.1.trim_start().strip_prefix('#').map(str::trim_start);
                    let rest = t.and_then(|t| t.strip_prefix(name.as_str())).map(str::trim_start);
                    rest.is_some_and(|r| r.starts_with('='))
                });
                // 表の、最後に書いてある行の後ろ
                let last = body.iter().rfind(|l| !l.1.trim().is_empty() && !l.1.trim_start().starts_with('#'));
                let (a, b, add) = match (sample, last) {
                    (Some(s), _) => (s.0, s.0 + s.1.len(), line.clone()),
                    (None, last) => {
                        let at = last.unwrap_or(l).2;
                        let nl = if src[..at].ends_with('\n') { "" } else { eol };
                        (at, at, format!("{nl}{line}{eol}"))
                    }
                };
                let mut new = String::with_capacity(src.len() + add.len());
                new.push_str(&src[..l.0]);
                if off {
                    new.push_str(&format!("[{sec}]"));
                } else {
                    new.push_str(l.1);
                }
                new.push_str(&src[l.0 + l.1.len()..a.max(l.0 + l.1.len())]);
                new.push_str(&add);
                new.push_str(&src[b..]);
                out.push(new);
            }
        }
    }
    // 新しい表: [mode.rust.editor] のように、いちばん内側の表にする。基本の設定は、外側の表（[lsp]）に
    let inner = matches!(key[0], "mode" | "profile");
    let Some((_, sec, name)) = (if inner { splits.first() } else { splits.last() }) else { return out };
    let gap = match src {
        "" => "",
        s if s.ends_with('\n') => eol,
        _ => &format!("{eol}{eol}"),
    };
    out.push(format!("{src}{gap}[{sec}]{eol}{name} = {text}{eol}"));
    out
}

/// toml_edit で書き換える（行の書き方が変わった形のとき。`editor = { … }` など）
fn by_toml_edit(src: &str, key: &[&str], v: Option<&Value>) -> Result<String, String> {
    let mut doc: DocumentMut = src.parse().map_err(|_| cannot(key))?;
    let (name, path) = key.split_last().ok_or_else(|| cannot(key))?;
    let mut t: &mut dyn toml_edit::TableLike = doc.as_table_mut();
    let mut inline = false;
    for k in path {
        inline |= t.get(k).is_some_and(Item::is_inline_table);
        t = t.entry(k).or_insert(Item::Table(Table::new())).as_table_like_mut().ok_or_else(|| cannot(key))?;
    }
    match v {
        Some(v) => t.insert(name, Item::Value(v.clone())),
        None => t.remove(name),
    };
    if inline {
        t.fmt();
    }
    Ok(doc.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config;

    fn put(src: &str, key: &str, v: &str) -> String {
        set(src, &parts(key), &v.parse().unwrap()).unwrap()
    }

    fn parts(key: &str) -> Vec<&str> {
        key.split('.').collect()
    }

    fn unset(src: &str, key: &str, default: &str) -> Result<String, String> {
        super::unset(src, &parts(key), default)
    }

    #[test]
    fn モードとプロファイルとキーを書く() {
        assert_eq!(put("", "mode.rust.editor.tab_width", "2"), "[mode.rust.editor]\ntab_width = 2\n");
        let src = "[mode.rust.editor]\ntab_width = 2 # 幅\n\n[editor]\ntab_width = 8\n";
        assert_eq!(put(src, "mode.rust.editor.tab_width", "3"), src.replace("= 2", "= 3"));
        assert_eq!(unset(src, "mode.rust.editor.tab_width", "").unwrap(), src.replace("tab_width = 2 # 幅\n", ""));
        let key = |src: &str, k: &str, v: &str| set(src, &["keys", k], &v.into()).unwrap();
        // `.` と `=` のあるキー
        let src = key("", "C-x .", "undo");
        assert_eq!(src, "[keys]\n\"C-x .\" = \"undo\"\n");
        assert_eq!(key(&src, "C-=", ""), format!("{src}\"C-=\" = \"\"\n"));
        assert_eq!(super::unset(&key(&src, "C-=", ""), &["keys", "C-="], "").unwrap(), src);
        assert_eq!(key("# [keys]\n# \"C-z\" = \"undo\"\n", "C-z", "x"), "[keys]\n\"C-z\" = \"x\"\n");
        // プロファイル
        let p = add_profile("a.b = 1", "my web", &[("os", "linux".into())]).unwrap();
        assert_eq!(p, "a.b = 1\n\n[profile.\"my web\"]\nwhen = { os = \"linux\" }\n");
        let add = |src: &str, k: &[&str], v: Value| set(src, &[&["profile", "my web"], k].concat(), &v).unwrap();
        assert_eq!(add(&p, &["when", "term"], "rex".into()), p.replace("\"linux\" }", "\"linux\", term = \"rex\" }"));
        assert_eq!(add(&p, &["editor", "mouse"], true.into()), format!("{p}editor.mouse = true\n"));
        assert!(add_profile(&p, "my web", &[("os", "linux".into())]).is_err());
    }

    #[test]
    fn 書いてある値だけを替える() {
        let src = "# 頭\n[editor]\ntab_width=4   # 幅\n\n[lsp]\nrust.command = [\n  \"a\", # x\n]\n";
        assert_eq!(put(src, "editor.tab_width", "2"), src.replace("=4", "=2"));
        assert_eq!(
            put(src, "lsp.rust.command", "[\"b\"]"),
            "# 頭\n[editor]\ntab_width=4   # 幅\n\n[lsp]\nrust.command = [\"b\"]\n"
        );
        assert_eq!(put("editor = { tab_width = 4 }\n", "editor.tab_width", "2"), "editor = { tab_width = 2 }\n");
        // 同じ名前でも、ほかの表のものは変えない
        let src = "[mode.python.editor]\ntab_width = 4\n";
        assert_eq!(put(src, "editor.tab_width", "2"), format!("{src}\n[editor]\ntab_width = 2\n"));
    }

    #[test]
    fn 書いていない設定を加える() {
        assert_eq!(put("", "editor.tab_width", "2"), "[editor]\ntab_width = 2\n");
        assert_eq!(put("[editor]\nmouse = true", "editor.tab_width", "2"), "[editor]\nmouse = true\ntab_width = 2\n");
        // 表の終わり（後ろの説明と、次の表の前）
        let src = "[editor] # 編集\nmouse = true\n\n# 表示\n[display]\nlanguage = \"ja\"\n";
        assert_eq!(put(src, "editor.tab_width", "2"), src.replace("true\n", "true\ntab_width = 2\n"));
        // 雛形の行
        let src = "# [editor]\n# 幅\n# tab_width = 8\n# mouse = true\n\n# [display]\n# language = \"auto\"\n";
        let one = src.replace("# [editor]", "[editor]").replace("# tab_width = 8", "tab_width = 2");
        assert_eq!(put(src, "editor.tab_width", "2"), one);
        // CRLF
        assert_eq!(
            put("[editor]\r\nmouse = true\r\n", "editor.tab_width", "2"),
            "[editor]\r\nmouse = true\r\ntab_width = 2\r\n"
        );
        // ドットで書いてある表
        let new = put("editor.mouse = true\n", "editor.tab_width", "2");
        assert_eq!(flat(&new).unwrap().len(), 2, "{new}");
        // 表の行の下に、別の表の設定が続いていれば、コメントは外さない
        let src = "[display]\n# [editor]\nlanguage = \"ja\"\n";
        assert_eq!(put(src, "editor.tab_width", "2"), format!("{src}\n[editor]\ntab_width = 2\n"));
    }

    #[test]
    fn 既定に戻す() {
        assert_eq!(
            unset("[editor]\ntab_width = 2 # 幅\nmouse = true\n", "editor.tab_width", "8").unwrap(),
            "[editor]\nmouse = true\n"
        );
        // 雛形の行はコメントに戻す
        let src = "[editor]\n# 幅\ntab_width = 2\n";
        assert_eq!(unset(src, "editor.tab_width", "8").unwrap(), "[editor]\n# 幅\n# tab_width = 8\n");
        assert_eq!(unset(src, "editor.mouse", "true").unwrap(), src);
        let new = unset("editor = { tab_width = 4, mouse = true }\n", "editor.tab_width", "8").unwrap();
        assert_eq!(flat(&new).unwrap().keys().collect::<Vec<_>>(), [&["editor", "mouse"]]);
        assert!(set("[editor\n", &["editor", "tab_width"], &2.into()).is_err());
    }

    #[test]
    fn 雛形に_すべての設定を書いて戻せる() {
        let start = config::template();
        let mut src = start.clone();
        let def = config::Settings::default();
        for s in config::SCHEMA {
            src = put(&src, s.key, &def.get(s.key).unwrap());
        }
        assert_eq!(flat(&src).unwrap().len(), config::SCHEMA.len());
        assert_eq!(src.lines().count(), start.lines().count(), "雛形の行に書く");
        for s in config::SCHEMA {
            src = unset(&src, s.key, &def.get(s.key).unwrap()).unwrap();
        }
        // 残るのは、コメントを外した表の行だけ
        for (a, b) in src.replace("\n[", "\n# [").lines().zip(start.lines()) {
            assert_eq!(a, b);
        }
    }
}
