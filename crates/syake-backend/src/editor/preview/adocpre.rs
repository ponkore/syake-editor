//! AsciiDoc の、本文を読む前の処理（Asciidoctor の preprocessor）: `include::` でほかのファイルを読み込み、
//! `ifdef::`、`ifndef::`、`ifeval::` で行を選ぶ。どれも、行の並びから行の並びを作る。
//!
//! - 読むのは手元のファイルだけ（URL は取りに行かない）。相対パスは、書いてあるファイルのフォルダから。読めないものは
//!   行をそのまま残し、本文の側が `[include: パス]` と書く
//! - 読み込んだ行の元の位置は、`include::` の行とみなす（追従のため）

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use super::asciidoc::{attr_entry, heading_of, split_attrs, unquote};

/// 読み込みの入れ子、1 つのファイルの大きさ、全体の行の数の上限
const MAX_DEPTH: usize = 8;
const MAX_FILE: u64 = 2 << 20;
const MAX_LINES: usize = 50_000;

/// `include::` と条件を処理した行（中身、元の位置）
pub(super) fn expand(text: &str, base: Option<&Path>) -> Vec<(String, usize)> {
    let mut p = Pre { attrs: HashMap::new(), out: Vec::new(), skip: Vec::new() };
    let mut at = 0;
    let lines = text.split_inclusive('\n').map(|raw| {
        let line = (raw.trim_end_matches(['\n', '\r']).to_string(), at);
        at += raw.len();
        line
    });
    p.lines(lines.collect(), base, 0);
    p.out
}

struct Pre {
    attrs: HashMap<String, String>,
    out: Vec<(String, usize)>,
    /// 開いている条件（中の行を捨てるか）
    skip: Vec<bool>,
}

impl Pre {
    fn lines(&mut self, lines: Vec<(String, usize)>, base: Option<&Path>, depth: usize) {
        // 条件は、開いたファイルの中で閉じる
        let open = self.skip.len();
        for (s, at) in lines {
            if self.out.len() >= MAX_LINES {
                break;
            }
            if let Some((name, target, inner)) = directive(&s) {
                match name {
                    "endif" => {
                        if self.skip.len() > open {
                            self.skip.pop();
                        }
                        continue;
                    }
                    "ifdef" | "ifndef" | "ifeval" => {
                        let on = match name {
                            "ifeval" => self.eval(inner),
                            _ => self.defined(target) == (name == "ifdef"),
                        };
                        // ifdef::名前[文字] は、その行だけ
                        if name != "ifeval" && !inner.is_empty() {
                            if on && !self.skipping() {
                                self.out.push((inner.to_string(), at));
                            }
                        } else {
                            self.skip.push(!on);
                        }
                        continue;
                    }
                    _ if self.skipping() => continue,
                    _ => {
                        if depth < MAX_DEPTH && self.include(target, inner, at, base, depth) {
                            continue;
                        }
                        if inner.contains("optional") {
                            continue;
                        }
                    }
                }
            }
            if self.skipping() {
                continue;
            }
            if let Some((k, v)) = attr_entry(&s) {
                match v {
                    Some(v) => self.attrs.insert(k, v),
                    None => self.attrs.remove(&k),
                };
            }
            // \include:: は、そのままの文字
            let s = match s.strip_prefix('\\') {
                Some(rest) if directive(rest).is_some() => rest.to_string(),
                _ => s,
            };
            self.out.push((s, at));
        }
        self.skip.truncate(open);
    }

    fn skipping(&self) -> bool {
        self.skip.contains(&true)
    }

    /// `a,b` はどれか、`a+b` はすべて
    fn defined(&self, names: &str) -> bool {
        let has = |n: &str| self.attrs.contains_key(n.trim());
        if names.contains('+') { names.split('+').all(has) } else { names.split(',').any(has) }
    }

    /// `"{名前}" == "値"` のような比べ方
    fn eval(&self, cond: &str) -> bool {
        let ops = ["==", "!=", "<=", ">=", "<", ">"];
        let Some((i, op)) =
            ops.iter().filter_map(|o| cond.find(o).map(|i| (i, *o))).min_by_key(|(i, o)| (*i, 9 - o.len()))
        else {
            return false;
        };
        let side = |s: &str| unquote(&self.subst(s.trim()));
        let (a, b) = (side(&cond[..i]), side(&cond[i + op.len()..]));
        let ord = match (a.parse::<f64>(), b.parse::<f64>()) {
            (Ok(x), Ok(y)) => x.partial_cmp(&y),
            _ => Some(a.cmp(&b)),
        };
        let Some(o) = ord else { return false };
        match op {
            "==" => o.is_eq(),
            "!=" => o.is_ne(),
            "<=" => o.is_le(),
            ">=" => o.is_ge(),
            "<" => o.is_lt(),
            _ => o.is_gt(),
        }
    }

    fn subst(&self, s: &str) -> String {
        let mut out = s.to_string();
        for (k, v) in &self.attrs {
            let r = format!("{{{k}}}");
            if out.contains(&r) {
                out = out.replace(&r, v);
            }
        }
        out
    }

    /// ファイルを読み込む。読めなければ false
    fn include(&mut self, target: &str, inner: &str, at: usize, base: Option<&Path>, depth: usize) -> bool {
        let target = self.subst(target);
        let Some(path) = local_file(&target, base) else { return false };
        let Ok(text) = std::fs::read(&path).map(|b| String::from_utf8_lossy(&b).into_owned()) else { return false };
        let mut opt = HashMap::new();
        for a in split_attrs(inner) {
            if let Some((k, v)) = a.split_once('=') {
                opt.insert(k.trim().to_string(), unquote(v.trim()));
            }
        }
        let all: Vec<&str> = text.lines().collect();
        let mut picked: Vec<String> = if let Some(spec) = opt.get("lines") {
            let want = line_ranges(spec, all.len());
            all.iter().enumerate().filter(|(i, _)| want.iter().any(|r| r.contains(&(i + 1)))).map(|x| *x.1).collect()
        } else {
            tagged(&all, opt.get("tags").or(opt.get("tag")).map(String::as_str))
        }
        .into_iter()
        .map(str::to_string)
        .collect();
        if let Some(n) = opt.get("indent").and_then(|n| n.parse::<usize>().ok()) {
            let blank = |l: &str| l.trim().is_empty();
            let now = picked.iter().filter(|l| !blank(l)).map(|l| l.len() - l.trim_start().len()).min().unwrap_or(0);
            for l in &mut picked {
                *l = if blank(l) {
                    String::new()
                } else {
                    format!("{}{}", " ".repeat(n), l.get(now..).unwrap_or(l.trim_start()))
                };
            }
        }
        let is_adoc =
            path.extension().is_some_and(|e| ["adoc", "asciidoc", "asc"].iter().any(|x| e.eq_ignore_ascii_case(x)));
        if let Some(n) = opt.get("leveloffset").and_then(|n| n.trim_start_matches('+').parse::<isize>().ok()) {
            shift_headings(&mut picked, n);
        }
        if is_adoc {
            let lines = picked.into_iter().map(|l| (l, at)).collect();
            self.lines(lines, path.parent(), depth + 1);
        } else {
            // 文書でないもの（コードなど）は、中の行をそのまま
            let room = MAX_LINES.saturating_sub(self.out.len());
            self.out.extend(picked.into_iter().take(room).map(|l| (l, at)));
        }
        true
    }
}

/// `include::対象[中身]` のような行
fn directive(s: &str) -> Option<(&str, &str, &str)> {
    let (name, rest) = s.split_once("::")?;
    if !["include", "ifdef", "ifndef", "ifeval", "endif"].contains(&name) {
        return None;
    }
    let rest = rest.trim_end();
    let b = rest.find('[')?;
    let inner = rest[b + 1..].strip_suffix(']')?;
    Some((name, &rest[..b], inner))
}

/// 手元の、大きすぎないふつうのファイル
pub(super) fn local_file(target: &str, base: Option<&Path>) -> Option<PathBuf> {
    // 共有フォルダ（\\srv\share）には、つなぎに行かない
    if target.is_empty() || target.contains("://") || target.starts_with("\\\\") || target.starts_with("//") {
        return None;
    }
    let p = Path::new(target);
    let p = if p.is_absolute() { p.to_path_buf() } else { base?.join(p) };
    let m = std::fs::metadata(&p).ok()?;
    (m.is_file() && m.len() <= MAX_FILE).then_some(p)
}

/// `1..3;7`、`5..-1`、`5..` の行の範囲（1 から）
fn line_ranges(spec: &str, n: usize) -> Vec<std::ops::RangeInclusive<usize>> {
    spec.split([',', ';'])
        .filter_map(|p| {
            let p = p.trim();
            let Some((a, b)) = p.split_once("..") else { return p.parse().ok().map(|x| x..=x) };
            let b = b.trim();
            let to = if b.is_empty() || b.starts_with('-') { n } else { b.parse().ok()? };
            Some(a.trim().parse().ok()?..=to)
        })
        .collect()
}

/// `tag::名前[]` と `end::名前[]` で囲んだ所（`want` は `a;b`、`*`、`!a`。None なら全部）。印の行は、いつも除く
fn tagged<'a>(lines: &[&'a str], want: Option<&str>) -> Vec<&'a str> {
    fn mark(l: &str) -> Option<(bool, &str)> {
        for (key, open) in [("tag::", true), ("end::", false)] {
            if let Some(i) = l.find(key)
                && let Some(e) = l[i..].find("[]")
                && !l[..i].ends_with(|c: char| c.is_alphanumeric())
            {
                let name = &l[i + key.len()..i + e];
                return (!name.is_empty() && !name.contains(char::is_whitespace)).then_some((open, name));
            }
        }
        None
    }
    let wants: Vec<&str> = want.unwrap_or("").split([',', ';']).map(str::trim).filter(|s| !s.is_empty()).collect();
    let picks = |name: &str| {
        if wants.contains(&format!("!{name}").as_str()) {
            return Some(false);
        }
        (wants.contains(&name) || wants.contains(&"*") || wants.contains(&"**")).then_some(true)
    };
    // 印の外の行: タグを選んでいなければ全部。`**` か、除くタグだけ（!a）を書いたときも
    let outside = wants.is_empty() || wants.contains(&"**") || wants.iter().all(|w| w.starts_with('!'));
    let mut open: Vec<(&str, bool)> = Vec::new();
    let mut out = Vec::new();
    for l in lines {
        if let Some((start, name)) = mark(l) {
            if start {
                let now = open.last().map_or(outside, |x| x.1);
                open.push((name, picks(name).unwrap_or(now)));
            } else if let Some(i) = open.iter().rposition(|x| x.0 == name) {
                open.truncate(i);
            }
            continue;
        }
        if open.last().map_or(outside, |x| x.1) {
            out.push(*l);
        }
    }
    out
}

/// 見出しの段を `n` だけ深くする（コードなどの中は除く）
fn shift_headings(lines: &mut [String], n: isize) {
    let mut block: Option<String> = None;
    for l in lines {
        let t = l.trim_end();
        if let Some(b) = &block {
            if t == b {
                block = None;
            }
            continue;
        }
        if t.len() >= 4 && ["-", ".", "+", "/"].iter().any(|c| t.replace(c, "").is_empty()) {
            block = Some(t.to_string());
            continue;
        }
        if let Some((level, _)) = heading_of(l) {
            let c = &l[..1];
            let want = (level as isize + n).clamp(1, 6) as usize;
            *l = format!("{}{}", c.repeat(want), &l[level..]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(src: &str, base: Option<&Path>) -> String {
        expand(src, base).into_iter().map(|x| x.0 + "\n").collect()
    }

    #[test]
    fn 条件で行を選ぶ() {
        let src = ":a: 1\nifdef::a[]\nA\nifndef::a[]\nX\nendif::[]\nB\nendif::[]\nifdef::b[]\nX\nendif::[]\nifdef::a[一行]\nifndef::a[X]\nifdef::a+b[X]\nifdef::b,a[C]\nifeval::[\"{a}\" == \"1\"]\nD\nendif::[]\nifeval::[{a} > 2]\nX\nendif::[]\n\\include::x[]\nE\n";
        assert_eq!(text(src, None), ":a: 1\nA\nB\n一行\nC\nD\ninclude::x[]\nE\n");
    }

    #[test]
    fn ほかのファイルを読み込む() {
        let dir = std::env::temp_dir().join(format!("syake-adoc-include-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("sub/b.adoc"), "== 節\n:x: 1\n\ninclude::c.rs[tag=f]\n").unwrap();
        std::fs::write(dir.join("sub/c.rs"), "use a;\n// tag::f[]\n  fn f() {}\n// end::f[]\nuse b;\n").unwrap();
        std::fs::write(dir.join("loop.adoc"), "x\ninclude::loop.adoc[]\n").unwrap();
        let t = |s: &str| text(s, Some(&dir));
        assert_eq!(t("a\ninclude::sub/b.adoc[leveloffset=+1]\n{x}\n"), "a\n=== 節\n:x: 1\n\n  fn f() {}\n{x}\n");
        assert_eq!(t("include::sub/c.rs[lines=\"1..2;5\",indent=0]\n"), "use a;\n// tag::f[]\nuse b;\n");
        assert_eq!(t("include::sub/c.rs[]\n"), "use a;\n  fn f() {}\nuse b;\n");
        assert_eq!(t("include::sub/c.rs[tags=!f]\n"), "use a;\nuse b;\n");
        assert_eq!(t(":d: sub\ninclude::{d}/c.rs[tag=f,indent=0]\n"), ":d: sub\nfn f() {}\n");
        // 読めないものは残す
        assert_eq!(
            t("include::none.adoc[]\ninclude::https://a.b/c.adoc[]\n"),
            "include::none.adoc[]\ninclude::https://a.b/c.adoc[]\n"
        );
        assert_eq!(t("include::none.adoc[opts=optional]\n"), "");
        // 自分を読み込んでも止まる
        assert_eq!(t("include::loop.adoc[]\n").matches('x').count(), MAX_DEPTH);
        // 位置は include:: の行
        assert_eq!(expand("a\ninclude::sub/c.rs[tag=f]\n", Some(&dir))[1].1, 2);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
