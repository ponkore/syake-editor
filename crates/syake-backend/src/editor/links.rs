//! 文書のリンク（プレビューの `TAB` と `RET`、元の文書の `C-c C-o`。docs/concept-r4.md §5-9）。
//!
//! - ここでするのは、リンクの場所と行き先を読むこと、行き先の種類を決めること、手元のファイルと見出しを開くこと、
//!   外のアプリに渡してよい URL かを確かめること。キーと動き（どのリンクへ移るか、いつ開くか）は、同梱の拡張
//!   `scheme/syake/browse-url.scm`
//! - 文書はほかの人が書いたものかもしれないので、外のアプリに渡すのは http、https、mailto だけにする。
//!   手元のファイルは、あるもの（ふつうのファイル）だけを syake の中で開く。シェルは通さない
//! - 見出しの名前（`#設定`）は、Markdown は GitHub の付け方、AsciiDoc は Asciidoctor の付け方と、書いてある ID、
//!   LaTeX は `\label` で探す
//! - 脚注は、参照（`#fn:1`）と本文の印（`#fnref:1`）を、互いに相手へ移るリンクにする

use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use syake_i18n::tr;

use pulldown_cmark::{Event, LinkType, Parser, Tag, TagEnd};
use regex::Regex;

use super::Editor;
use super::files::same_file;
use super::preview::{Doc, markdown_options, percent_decode};
use super::render::Top;

/// バッファの中のリンク（拡張に渡す値）
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    buf: u32,
    pub(super) url: String,
    /// 文字の範囲（折り返していれば、行ごと）
    pub(super) parts: Vec<Range<usize>>,
}

impl Link {
    pub(super) fn start(&self) -> usize {
        self.parts.first().map_or(0, |r| r.start)
    }

    pub(super) fn end(&self) -> usize {
        self.parts.last().map_or(0, |r| r.end)
    }
}

/// リンクの行き先
#[derive(Debug, PartialEq, Eq)]
enum Target {
    /// 外のアプリに渡す URL（確かめたもの）
    External(String),
    /// 手元のファイルと、その中の場所
    File(PathBuf, Option<String>),
    /// 同じ文書の中の場所（空なら先頭）
    Anchor(String),
}

macro_rules! re {
    ($s:expr) => {{
        static RE: LazyLock<Regex> = LazyLock::new(|| Regex::new($s).expect("正しい正規表現"));
        &*RE
    }};
}

/// 文章の中にそのまま書いてある URL の範囲。日本語の文に続けて書けるように、ASCII の文字までにする
pub(super) fn bare_urls(text: &str) -> Vec<Range<usize>> {
    let re = re!(r"(?:https?://|mailto:)[A-Za-z0-9\-._~:/?#\[\]@!$&'()*+,;=%]+");
    re.find_iter(text)
        .filter(|m| !text[..m.start()].ends_with(|c: char| c.is_ascii_alphanumeric()))
        .filter_map(|m| {
            let mut s = m.as_str();
            // 文の区切りと、対になっていない閉じ括弧は含めない
            while let Some(c) = s.chars().last() {
                let cut = match c {
                    '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '*' | '_' | '~' => true,
                    ')' => s.matches(')').count() > s.matches('(').count(),
                    ']' => s.matches(']').count() > s.matches('[').count(),
                    _ => false,
                };
                if !cut {
                    break;
                }
                s = &s[..s.len() - 1];
            }
            let rest = s.split_once(':').map_or("", |(_, r)| r.trim_start_matches('/'));
            (!rest.is_empty()).then(|| m.start()..m.start() + s.len())
        })
        .collect()
}

/// 行き先の `scheme:`（Windows のドライブの名前 `C:` は除く）
fn scheme_of(url: &str) -> Option<&str> {
    re!(r"^([A-Za-z][A-Za-z0-9+.\-]+):").captures(url).map(|c| c.get(1).expect("ある").as_str())
}

/// 外のアプリに渡してよい URL か確かめ、渡す形（URL に書けない文字は `%XX`）にする
pub(super) fn check_url(url: &str) -> Result<String, String> {
    let url = url.trim();
    if url.chars().any(char::is_control) {
        return Err(tr!("The URL has control characters, so it was not opened"));
    }
    match scheme_of(url) {
        Some(s) if ["http", "https", "mailto"].iter().any(|x| s.eq_ignore_ascii_case(x)) => {}
        _ => return Err(tr!("Only http, https and mailto links are opened: {url}", url)),
    }
    let mut out = String::with_capacity(url.len());
    for b in url.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~:/?#[]@!$&'()*+,;=%".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    Ok(out)
}

/// URL を OS の既定のアプリで開くコマンド
pub(super) fn open_command(url: String) -> Vec<String> {
    let program: &[&str] = if cfg!(target_os = "macos") {
        &["open"]
    } else if cfg!(windows) {
        // cmd の start は & などを特別に扱うので使わない
        &["rundll32", "url.dll,FileProtocolHandler"]
    } else {
        &["xdg-open"]
    };
    program.iter().map(|s| s.to_string()).chain([url]).collect()
}

/// 行き先の種類を決める。`base` は相対パスの基準、`root` は `/` で始まるパスの基準（プロジェクトのルート）
fn target(url: &str, base: Option<&Path>, root: Option<&Path>) -> Result<Target, String> {
    let url = url.trim();
    if url.is_empty() {
        return Err(tr!("The link has no address"));
    }
    if let Some(a) = url.strip_prefix('#') {
        return Ok(Target::Anchor(percent_decode(a)));
    }
    if url.starts_with("//") {
        return Ok(Target::External(check_url(&format!("https:{url}"))?));
    }
    if scheme_of(url).is_some() {
        return Ok(Target::External(check_url(url)?));
    }
    let (path, frag) = url.split_once('#').map_or((url, None), |(p, f)| (p, Some(percent_decode(f))));
    let plain = path.split('?').next().unwrap_or(path);
    for p in [path.to_string(), percent_decode(path), plain.to_string(), percent_decode(plain)] {
        // 共有フォルダ（\\srv\share）には、つなぎに行かない
        if p.starts_with("\\\\") || p.starts_with("//") {
            break;
        }
        let q = Path::new(&p);
        let from_root = p.strip_prefix('/').and_then(|r| Some(root?.join(r)));
        let from_base = if q.is_absolute() { Some(q.to_path_buf()) } else { base.map(|b| b.join(q)) };
        for q in [from_root, from_base].into_iter().flatten() {
            if q.is_file() {
                return Ok(Target::File(syake_protocol::project::canonical(&q), frag));
            }
        }
    }
    Err(tr!("There is no file named {path}", path))
}

/// 元の文書の中のリンク（範囲、行き先）。`doc` が無ければ、そのまま書いてある URL だけ
fn source_links(doc: Option<Doc>, text: &str) -> Vec<(Range<usize>, String)> {
    let mut out: Vec<(Range<usize>, String)> = Vec::new();
    match doc {
        Some(Doc::Markdown) => {
            for (ev, r) in Parser::new_ext(text, markdown_options()).into_offset_iter() {
                match ev {
                    Event::Start(Tag::Link { link_type, dest_url, .. }) => {
                        out.push((r, link_url(link_type, &dest_url)));
                    }
                    // 脚注の参照と、本文の印（[^1]: ）
                    Event::FootnoteReference(l) => out.push((r, format!("#fn:{l}"))),
                    Event::Start(Tag::FootnoteDefinition(l)) => {
                        let end = text[r.clone()].find("]:").map_or(r.end, |i| r.start + i + 1);
                        out.push((r.start..end, format!("#fnref:{l}")));
                    }
                    _ => {}
                }
            }
        }
        Some(Doc::Asciidoc) => {
            for c in re!(r"<<([^<>,\n]+)(?:,[^<>]*)?>>").captures_iter(text) {
                out.push((c.get(0).expect("ある").range(), xref_dest(&c[1], false)));
            }
            for c in re!(r"\b(link|xref):([^\s\[\]:][^\s\[\]]*)\[[^\]\n]*\]").captures_iter(text) {
                let url = if &c[1] == "xref" { xref_dest(&c[2], true) } else { c[2].to_string() };
                out.push((c.get(0).expect("ある").range(), url));
            }
            for c in re!(r#"((?:https?://|mailto:)[^\s\[\]<>"]+)\[[^\]\n]*\]"#).captures_iter(text) {
                out.push((c.get(0).expect("ある").range(), c[1].to_string()));
            }
        }
        Some(Doc::Latex) => {
            for c in re!(r"\\(?:url|nolinkurl|href)\s*\{([^{}\n]*)\}(?:\{[^{}]*\})?").captures_iter(text) {
                out.push((c.get(0).expect("ある").range(), latex_url(&c[1])));
            }
            for c in re!(r"\\(?:ref|pageref|autoref|cref|Cref|nameref|vref|eqref)\*?\{([^{}\n]*)\}").captures_iter(text)
            {
                out.push((c.get(0).expect("ある").range(), latex_ref(&c[1])));
            }
            for c in re!(r"\\[a-zA-Z]*cite[a-z]*\*?(?:\[[^\]\n]*\]){0,2}\{([^{}\n]*)\}").captures_iter(text) {
                let key = c[1].split(',').next().unwrap_or("").trim();
                out.push((c.get(0).expect("ある").range(), format!("#bib:{key}")));
            }
            for c in re!(r"\\bibitem\s*(?:\[[^\]\n]*\])?\{([^{}\n]*)\}").captures_iter(text) {
                out.push((c.get(0).expect("ある").range(), format!("#cite:{}", c[1].trim())));
            }
        }
        Some(Doc::Org) => {
            for c in re!(r"\[\[([^\[\]\n]+)\](?:\[[^\]\n]*\])?\]").captures_iter(text) {
                out.push((c.get(0).expect("ある").range(), org_url(c[1].trim())));
            }
            for c in re!(r"(?m)(^)?\[fn:([^\[\]:\s]+)\]").captures_iter(text) {
                let kind = if c.get(1).is_some() { "fnref" } else { "fn" };
                out.push((c.get(0).expect("ある").range(), format!("#{kind}:{}", &c[2])));
            }
        }
        None => {}
    }
    for r in bare_urls(text) {
        if !out.iter().any(|(q, _)| q.start < r.end && r.start < q.end) {
            out.push((r.clone(), text[r].to_string()));
        }
    }
    out.sort_by_key(|(r, _)| r.start);
    out
}

/// 端末のアプリが付けたリンク（OSC 8）の行き先。この計算機の `file://` は、手元のファイルのパス（と `#L行`）にする
fn terminal_url(uri: &str) -> String {
    let Some((host, _)) = uri.strip_prefix("file://").and_then(|r| r.split_once('/')) else { return uri.to_string() };
    // ほかの計算機（SSH の先など）のファイルは、手元では開けない
    let short = |h: &str| h.split('.').next().unwrap_or("").to_lowercase();
    if !host.is_empty() && !host.eq_ignore_ascii_case("localhost") && short(host) != short(&host_name()) {
        return uri.to_string();
    }
    let (path, frag) = uri.split_once('#').map_or((uri, None), |(p, f)| (p, Some(f)));
    let Some(path) = crate::comint::pwd_path(path) else { return uri.to_string() };
    let path = path.to_string_lossy().replace('%', "%25").replace('#', "%23").replace('?', "%3F");
    match frag {
        Some(f) if f.parse::<usize>().is_ok() => format!("{path}#L{f}"),
        Some(f) => format!("{path}#{f}"),
        None => path,
    }
}

/// この計算機の名前（分からなければ空）
fn host_name() -> String {
    #[cfg(unix)]
    {
        let mut buf = [0u8; 256];
        // 終わりの 0 が残るように、1 バイト少なく渡す
        let ok = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len() - 1) } == 0;
        let n = buf.iter().position(|b| *b == 0).unwrap_or(0);
        if ok { String::from_utf8_lossy(&buf[..n]).into_owned() } else { String::new() }
    }
    #[cfg(not(unix))]
    std::env::var("COMPUTERNAME").unwrap_or_default()
}

/// Markdown のリンクの行き先（`<foo@example.com>` は mailto: にする）
pub(super) fn link_url(kind: LinkType, dest: &str) -> String {
    if kind == LinkType::Email { format!("mailto:{dest}") } else { dest.to_string() }
}

/// AsciiDoc の相互参照の行き先（`<<id>>`、`xref:id[]`、`xref:other.adoc#id[]`）
pub(super) fn xref_dest(id: &str, is_macro: bool) -> String {
    let id = id.trim();
    if id.contains('#') || (is_macro && id.contains('.')) { id.to_string() } else { format!("#{id}") }
}

/// Org のリンクの行き先（`file:a.org::*見出し`、`./a.png`、`#名前`、`*見出し`、`id:…`、見出しか `<<場所>>` の文字）を、
/// ほかの文書と同じ形（パスと `#場所`）にする
pub(super) fn org_url(dest: &str) -> String {
    // URL の書き方と間違えないように
    let quote = |s: &str| s.replace('%', "%25").replace('#', "%23").replace('?', "%3F");
    let file = dest.strip_prefix("file:");
    if file.is_none() && scheme_of(dest).is_some() && !dest.starts_with("id:") {
        return dest.to_string();
    }
    let starts = |p: &[&str]| p.iter().any(|x| dest.starts_with(x));
    let drive = re!(r"^[A-Za-z]:[/\\]").is_match(dest);
    if file.is_none() && !drive && !starts(&["./", "../", "/", "~/", ".\\", "..\\"]) {
        return format!("#{}", quote(dest));
    }
    let path = file.unwrap_or(dest);
    let (path, place) = path.split_once("::").map_or((path, None), |(p, a)| (p, Some(a)));
    let path = match path.strip_prefix("~/") {
        Some(rest) => std::env::home_dir().unwrap_or_default().join(rest).to_string_lossy().into_owned(),
        None => path.to_string(),
    };
    let place = place.map(|a| if a.parse::<usize>().is_ok() { format!("#L{a}") } else { format!("#{}", quote(a)) });
    quote(&path) + &place.unwrap_or_default()
}

/// Org の場所: `*見出し`、`#名前`（CUSTOM_ID の属性）、`id:…`（ID の属性）、`<<場所>>` か `#+NAME:` か見出し
fn org_anchor(text: &str, id: &str) -> Option<usize> {
    let words = crate::org::Words::of(text.lines());
    let heads = crate::orgdoc::outline(text, &words);
    let starts: Vec<usize> = std::iter::once(0).chain(text.match_indices('\n').map(|(i, _)| i + 1)).collect();
    let title = |t: &str| {
        let t = t.trim().to_lowercase();
        heads.iter().find(|h| h.title.to_lowercase() == t).map(|h| starts[h.line])
    };
    // 属性の行と、その見出し
    let property = |key: &str, value: &str| {
        let line = text.lines().position(|l| {
            let kv = l.trim().strip_prefix(':').and_then(|l| l.split_once(':'));
            kv.is_some_and(|(k, v)| k.eq_ignore_ascii_case(key) && v.trim() == value)
        })?;
        Some(starts[heads.iter().rev().find(|h| h.line <= line).map_or(line, |h| h.line)])
    };
    if let Some(t) = id.strip_prefix('*') {
        return title(t);
    }
    if let Some(t) = id.strip_prefix('#') {
        return property("CUSTOM_ID", t);
    }
    if let Some(t) = id.strip_prefix("id:") {
        return property("ID", t);
    }
    let target = text.find(&format!("<<{id}>>")).map(|i| text[..i].rfind('\n').map_or(0, |n| n + 1));
    let named = || {
        let name = |l: &str| {
            let (k, v) = l.trim().split_once(':')?;
            (k.eq_ignore_ascii_case("#+name") && v.trim() == id).then_some(())
        };
        text.lines().position(|l| name(l).is_some()).map(|n| starts[n])
    };
    target.or_else(named).or_else(|| title(id))
}

/// LaTeX の URL の中の `\%` などを戻す
pub(super) fn latex_url(s: &str) -> String {
    re!(r"\\([%#&_~{}])").replace_all(s.trim(), "$1").into_owned()
}

/// LaTeX の `\ref{a}` の行き先（`\cref{a,b}` は最初のもの）
pub(super) fn latex_ref(keys: &str) -> String {
    format!("#{}", keys.split(',').next().unwrap_or("").trim())
}

/// 見出しの文字から GitHub が作る名前（小文字にし、記号を除き、空白を `-` に）
fn github_slug(title: &str) -> String {
    title
        .trim()
        .to_lowercase()
        .chars()
        .filter_map(|c| match c {
            ' ' => Some('-'),
            c if c.is_alphanumeric() || c == '-' || c == '_' => Some(c),
            _ => None,
        })
        .collect()
}

/// 見出しの文字から Asciidoctor が作る名前（`_` で始め、空白と `.` と `-` を `_` に）
pub(super) fn asciidoc_slug(title: &str) -> String {
    let mut out = String::from("_");
    for c in title.trim().to_lowercase().chars() {
        match c {
            ' ' | '.' | '-' if !out.ends_with('_') => out.push('_'),
            c if c.is_alphanumeric() || c == '_' => out.push(c),
            _ => {}
        }
    }
    let n = out.trim_end_matches('_').len().max(1);
    out.truncate(n);
    out
}

/// 文書の中の、名前 `id` の場所（見出しの行、`\label` など）。無ければ None
fn anchor_pos(doc: Doc, text: &str, id: &str) -> Option<usize> {
    // 脚注（LaTeX は文献）の本文と、最初の参照
    let pair = match (doc, id.split_once(':')) {
        (Doc::Markdown | Doc::Org, Some(("fn", k))) => Some(("fnref", k)),
        (Doc::Markdown | Doc::Org, Some(("fnref", k))) => Some(("fn", k)),
        (Doc::Latex, Some(("bib", k))) => Some(("cite", k)),
        (Doc::Latex, Some(("cite", k))) => Some(("bib", k)),
        _ => None,
    };
    if let Some((other, k)) = pair {
        let want = format!("#{other}:{k}");
        return source_links(Some(doc), text).into_iter().find(|(_, u)| *u == want).map(|(r, _)| r.start);
    }
    match doc {
        Doc::Markdown => {
            let mut seen: HashMap<String, usize> = HashMap::new();
            // 見出し（元の位置、文字、書いてある ID）
            let mut head: Option<(usize, String, Option<String>)> = None;
            // 大文字と小文字だけが違うもの（書いてあるとおりのものが無ければ使う）
            let mut near = None;
            for (ev, r) in Parser::new_ext(text, markdown_options()).into_offset_iter() {
                match ev {
                    Event::Start(Tag::Heading { id, .. }) => {
                        head = Some((r.start, String::new(), id.map(|i| i.to_string())));
                    }
                    Event::Text(t) | Event::Code(t) => {
                        if let Some(h) = &mut head {
                            h.1.push_str(&t);
                        }
                    }
                    Event::End(TagEnd::Heading(_)) => {
                        let Some((at, title, own)) = head.take() else { continue };
                        let slug = github_slug(&title);
                        // 同じ名前の 2 つ目からは -1、-2 が付く
                        let n = seen.entry(slug.clone()).and_modify(|n| *n += 1).or_insert(0);
                        let slug = if *n > 0 { format!("{slug}-{n}") } else { slug };
                        for name in own.into_iter().chain([slug]) {
                            if name == id {
                                return Some(at);
                            }
                            if near.is_none() && name.to_lowercase() == id.to_lowercase() {
                                near = Some(at);
                            }
                        }
                    }
                    Event::Html(t) | Event::InlineHtml(t) => {
                        let mut ids = re!(r#"(?i)\b(?:id|name)\s*=\s*["']([^"']+)["']"#).captures_iter(&t);
                        if ids.any(|c| &c[1] == id) {
                            return Some(r.start);
                        }
                    }
                    _ => {}
                }
            }
            near
        }
        Doc::Asciidoc => {
            let mut at = 0;
            // コードなどのブロックの中（区切りの行）
            let mut block: Option<&str> = None;
            for raw in text.split_inclusive('\n') {
                let (start, line) = (at, raw.trim_end());
                at += raw.len();
                if let Some(d) = block {
                    if line == d {
                        block = None;
                    }
                    continue;
                }
                if line.len() >= 4
                    && ["-", ".", "+", "/"].iter().any(|c| line.trim_matches(|x| c.contains(x)).is_empty())
                {
                    block = Some(line);
                    continue;
                }
                let own = re!(
                    r"\[\[([^\],\s]+)(?:,[^\]]*)?\]\]|^\[#([^\],.%\s]+)|^\[(?:[^\]]*,)?\s*id=([^\],\s]+)|\banchor:([^\s\[\]]+)\["
                );
                if own
                    .captures_iter(line)
                    .any(|c| c.iter().skip(1).flatten().any(|m| m.as_str().trim_matches('"') == id))
                {
                    return Some(start);
                }
                if let Some((_, title)) = super::preview::asciidoc_heading(line)
                    && (asciidoc_slug(title) == id || title == id)
                {
                    return Some(start);
                }
            }
            None
        }
        Doc::Org => org_anchor(text, id),
        Doc::Latex => re!(r"\\label\s*\{([^{}]*)\}").captures_iter(text).find(|c| c[1].trim() == id).map(|c| {
            let at = c.get(0).expect("ある").start();
            text[..at].rfind('\n').map_or(0, |i| i + 1)
        }),
    }
}

/// `L10`、`L10-L20`、`L10C5` の行（1 から）
fn line_of_fragment(f: &str) -> Option<usize> {
    re!(r"^L(\d+)(?:C\d+)?(?:-L?\d+(?:C\d+)?)?$").captures(f)?[1].parse().ok().filter(|n| *n > 0)
}

impl Editor {
    fn doc_of(&self, b: u32) -> Option<Doc> {
        self.bufs.get(&b)?.lang.and_then(|l| Doc::of_lang(l.name))
    }

    /// バッファ `b` のリンク（前から）。プレビューなら描いたもの、文書ならその書き方、ほかは書いてある URL
    pub(super) fn buffer_links(&self, b: u32) -> Vec<Link> {
        let e = &self.bufs[&b];
        let make = |url: String, parts| Link { buf: b, url, parts };
        match &e.preview {
            Some(p) => p.links().iter().map(|(u, ps)| make(u.clone(), ps.clone())).collect(),
            None => {
                let mut all = source_links(self.doc_of(b), &e.buf.text());
                if self.is_vterm(b) {
                    // 端末では、アプリが付けたリンクを先にする（文字が URL でも、行き先が違うことがある）
                    let own = self.vterm_links(b, 0..e.buf.line_count());
                    all.retain(|(r, _)| own.iter().all(|(o, _)| o.end <= r.start || r.end <= o.start));
                    all.extend(own.into_iter().map(|(r, u)| (r, terminal_url(&u))));
                    all.sort_by_key(|(r, _)| r.start);
                }
                all.into_iter().map(|(r, u)| make(u, vec![r])).collect()
            }
        }
    }

    /// 位置 `at` の文字のリンク
    pub(super) fn link_at(&self, b: u32, at: usize) -> Option<Link> {
        let hit = |parts: &[Range<usize>]| parts.iter().any(|r| r.contains(&at));
        // カーソルを動かすたびに呼ぶので、プレビューでは写さない
        if let Some(p) = &self.bufs[&b].preview {
            let (url, parts) = p.links().iter().find(|(_, ps)| hit(ps))?;
            return Some(Link { buf: b, url: url.clone(), parts: parts.clone() });
        }
        self.buffer_links(b).into_iter().find(|l| hit(&l.parts))
    }

    /// プレビューか、端末（キーを送っていない間）のリンクの上なら、行き先をエコー領域に出す（コマンドの後で、エコー領域が空のとき）
    pub(super) fn echo_link_at_point(&mut self, id: u32) {
        let Some(v) = self.views.get(&id) else { return };
        let b = v.buf;
        if !v.echo.is_empty() || v.mini.is_some() || v.isearch.is_some() {
            return;
        }
        let at = self.point(id);
        let url = if self.bufs[&b].preview.is_some() {
            self.link_at(b, at).map(|l| l.url)
        } else if self.is_vterm(b) && !self.vterm_live(b) {
            let line = self.bufs[&b].buf.line_of(at);
            let mut own = self.vterm_links(b, line..line + 1).into_iter();
            own.find(|(r, _)| r.contains(&at)).map(|(_, u)| u.to_string())
        } else {
            None
        };
        if let Some(url) = url.filter(|u| !u.is_empty()) {
            let url: String = url.chars().map(|c| if c.is_control() { '?' } else { c }).collect();
            self.views.get_mut(&id).expect("ある").echo = url;
        }
    }

    /// リンクを開く。手元のファイルと見出しは、ここで開く。外のアプリで開くものは、確かめた URL を返す
    pub(super) fn open_link(&mut self, id: u32, link: &Link) -> Result<Option<String>, String> {
        let e = self.bufs.get(&link.buf).ok_or_else(|| tr!("The original buffer was killed"))?;
        // プレビューの中の、脚注の行き来
        if let Some(at) = e.preview.as_ref().and_then(|p| p.counterpart(&link.url)) {
            let (cur, p) = (self.views[&id].buf, self.point(id));
            self.xref_push_at(id, cur, p);
            self.set_point(id, at);
            self.recenter_if_needed(id, at);
            return Ok(None);
        }
        // 相対パスと見出しは、プレビューなら元の文書で決める
        let source = e.preview.as_ref().map_or(link.buf, |p| p.source);
        let e = self.bufs.get(&source).ok_or_else(|| tr!("The original buffer does not exist"))?;
        let base = e.file.as_ref().and_then(|f| f.path.parent().map(Path::to_path_buf));
        let root = base.as_deref().and_then(|b| {
            let p = syake_protocol::project::Project::detect(b);
            p.root().map(Path::to_path_buf)
        });
        match target(&link.url, base.as_deref(), root.as_deref())? {
            Target::External(url) => return Ok(Some(url)),
            Target::Anchor(a) => {
                // この文書に無い文献と `\label` は、BibTeX のファイルか、`\input` で分けたファイルを開く
                let cur = self.views[&id].buf;
                if self.doc_of(source) == Some(Doc::Latex)
                    && self.bufs[&cur].preview.as_ref().and_then(|p| p.head(&a)).is_none()
                    && let text = self.bufs[&source].buf.text()
                    && anchor_pos(Doc::Latex, &text, &a).is_none()
                    && let Some((path, line)) = super::preview::place_in_files(&text, base.as_deref(), &a)
                {
                    self.open_linked_file(id, source, &path, Some(format!("L{line}")))?;
                    return Ok(None);
                }
                self.goto_anchor(id, source, &a)?;
            }
            Target::File(path, frag) => self.open_linked_file(id, source, &path, frag)?,
        }
        Ok(None)
    }

    /// 文書 `source` の中の場所 `a`
    fn find_anchor(&self, source: u32, a: &str) -> Result<usize, String> {
        let e = &self.bufs[&source];
        if a.is_empty() {
            return Ok(0);
        }
        self.doc_of(source)
            .and_then(|d| anchor_pos(d, &e.buf.text(), a))
            .or_else(|| line_of_fragment(a).map(|n| e.buf.line_start((n - 1).min(e.buf.line_count() - 1))))
            .ok_or_else(|| {
                let a = a.strip_prefix("bib:").or(a.strip_prefix("cite:")).unwrap_or(a);
                tr!("There is no heading named {anchor} in {name}", anchor = a, name = e.name)
            })
    }

    /// 見出しへ移る（プレビューの中なら、プレビューの中で）
    fn goto_anchor(&mut self, id: u32, source: u32, a: &str) -> Result<(), String> {
        // プレビューに描いた見出し（目次から。読み込んだファイルの見出しも）
        let cur = self.views[&id].buf;
        if let Some(at) = self.bufs[&cur].preview.as_ref().and_then(|p| p.head(a)) {
            let p = self.point(id);
            self.xref_push_at(id, cur, p);
            let line = self.cur(id).buf.line_of(at);
            self.show_line_on_top(id, line);
            return Ok(());
        }
        let at = self.find_anchor(source, a)?;
        let (cur, p) = (self.views[&id].buf, self.point(id));
        self.xref_push_at(id, cur, p);
        if self.bufs[&cur].preview.is_some() {
            self.preview_goto(id, at);
        } else {
            self.set_point(id, at);
            self.recenter_if_needed(id, at);
        }
        Ok(())
    }

    /// 選んでいるウィンドウのプレビューで、元の位置 `at` の所を先頭にする
    fn preview_goto(&mut self, id: u32, at: usize) {
        let e = self.cur(id);
        let Some(line) = e.preview.as_ref().map(|p| p.line_for(at)) else { return };
        self.show_line_on_top(id, line);
    }

    /// `line` の行を、選んでいるウィンドウの先頭にして、そこへ移る
    fn show_line_on_top(&mut self, id: u32, line: usize) {
        let b = &self.cur(id).buf;
        let line = line.min(b.line_count().saturating_sub(1));
        let off = b.line_start(line);
        self.set_point(id, off);
        self.views.get_mut(&id).expect("ある").top = Top { line, row: 0 };
        self.recenter_if_needed(id, off);
    }

    /// 手元のファイルを開く。プレビューから開いたときは、元の文書のウィンドウに開き、プレビューも開いた文書のものに
    /// 替える（文書でなければ、ファイルを選ぶ）
    fn open_linked_file(&mut self, id: u32, source: u32, path: &Path, frag: Option<String>) -> Result<(), String> {
        let (cur, p) = (self.views[&id].buf, self.point(id));
        let reading = self.bufs[&cur].preview.is_some();
        let beside = if reading { self.views[&id].other_window_showing(source) } else { None };
        let from = self.views[&id].wins.sel;
        if let Some(w) = beside {
            self.select_window(id, w);
        }
        self.find_file(id, path, false);
        // 開けなかった（知らせは出ている）か、尋ねている
        let b = self.views[&id].buf;
        if !self.bufs[&b].file.as_ref().is_some_and(|f| same_file(&f.path, path)) {
            return Ok(());
        }
        self.xref_push_at(id, cur, p);
        let at = frag.as_deref().map(|f| self.find_anchor(b, f)).transpose();
        if let Ok(Some(at)) = at {
            self.set_point(id, at);
            self.recenter_if_needed(id, at);
        }
        if beside.is_some() && self.doc_of(b).is_some() {
            self.select_window(id, from);
            self.show_preview_here(id, b);
            if let Ok(at) = at {
                self.preview_goto(id, at.unwrap_or(0));
            }
        }
        at.map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 文章の中の_url_を見つける() {
        let get = |s: &str| bare_urls(s).into_iter().map(|r| s[r].to_string()).collect::<Vec<_>>();
        assert_eq!(get("見る https://example.com/a?b=1&c=2#d。"), ["https://example.com/a?b=1&c=2#d"]);
        assert_eq!(get("https://example.com/を見る。"), ["https://example.com/"], "日本語は含めない");
        assert_eq!(get("(see http://a.b/c_(d)), http://x.y."), ["http://a.b/c_(d)", "http://x.y"]);
        assert_eq!(get("mailto:a@example.com, xhttp://no, http://"), ["mailto:a@example.com"]);
    }

    #[test]
    fn 外のアプリに渡す_url_を確かめる() {
        assert_eq!(check_url("https://example.com/a b\"c").unwrap(), "https://example.com/a%20b%22c");
        assert_eq!(check_url("HTTP://example.com/日").unwrap(), "HTTP://example.com/%E6%97%A5");
        for bad in ["javascript:alert(1)", "file:///etc/passwd", "vscode://x", "-a", "x", "https://a\u{7}b"] {
            assert!(check_url(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn 端末のリンクの行き先() {
        assert_eq!(terminal_url("https://a.b/#c"), "https://a.b/#c");
        assert_eq!(terminal_url("file:///a/b%20c.rs#12"), "/a/b c.rs#L12");
        assert_eq!(terminal_url("file://localhost/a%23b"), "/a%23b");
        assert_eq!(terminal_url(&format!("file://{}/a#L3", host_name())), "/a#L3");
        assert_eq!(terminal_url("file://no-such-host.example/a"), "file://no-such-host.example/a");
    }

    #[test]
    fn 行き先の種類を決める() {
        let d = std::env::temp_dir().join(format!("syake-links-{}", std::process::id()));
        std::fs::create_dir_all(d.join("docs")).unwrap();
        for f in ["docs/a b.md", "docs/c.rs", "top.md"] {
            std::fs::write(d.join(f), "x").unwrap();
        }
        let get = |u: &str| target(u, Some(&d.join("docs")), Some(&d));
        let file = |f: &str, a: Option<&str>| {
            Ok(Target::File(syake_protocol::project::canonical(&d.join(f)), a.map(str::to_string)))
        };
        assert_eq!(get("a%20b.md#%E8%A8%AD%E5%AE%9A"), file("docs/a b.md", Some("設定")));
        assert_eq!(get("c.rs#L10"), file("docs/c.rs", Some("L10")));
        assert_eq!(get("../top.md?x=1"), file("top.md", None));
        assert_eq!(get("/top.md"), file("top.md", None), "/ はプロジェクトのルートから");
        assert_eq!(get("#x"), Ok(Target::Anchor("x".into())));
        assert_eq!(get("//example.com/a"), Ok(Target::External("https://example.com/a".into())));
        for bad in ["", "none.md", ".", "file:///etc/hosts", "\\\\srv\\share\\a", "%5C%5Csrv%5Ca", "javascript:x"] {
            assert!(get(bad).is_err(), "{bad}");
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn 元の文書のリンクを読む() {
        let get = |d, s: &str| source_links(d, s).into_iter().map(|(r, u)| (s[r].to_string(), u)).collect::<Vec<_>>();
        let want = |xs: &[(&str, &str)]| xs.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect::<Vec<_>>();
        assert_eq!(
            get(Some(Doc::Markdown), "[a](b.md) <x@example.com> https://c.d/ [r][k]\n\n[k]: http://k\n"),
            want(&[
                ("[a](b.md)", "b.md"),
                ("<x@example.com>", "mailto:x@example.com"),
                ("https://c.d/", "https://c.d/"),
                ("[r][k]", "http://k"),
                ("http://k", "http://k"),
            ])
        );
        assert_eq!(
            get(Some(Doc::Asciidoc), "<<id,x>> xref:id[] xref:o.adoc#i[y] link:a.md[A] https://e.f/g[E] http://h"),
            want(&[
                ("<<id,x>>", "#id"),
                ("xref:id[]", "#id"),
                ("xref:o.adoc#i[y]", "o.adoc#i"),
                ("link:a.md[A]", "a.md"),
                ("https://e.f/g[E]", "https://e.f/g"),
                ("http://h", "http://h"),
            ])
        );
        assert_eq!(
            get(Some(Doc::Latex), r"\href{http://a/\%20}{x} \url{http://b} \cref{s:a,s:b}"),
            want(&[
                (r"\href{http://a/\%20}{x}", "http://a/%20"),
                (r"\url{http://b}", "http://b"),
                (r"\cref{s:a,s:b}", "#s:a"),
            ])
        );
        assert_eq!(
            get(
                Some(Doc::Org),
                "[[https://a.b][x]] [[file:a b.org::*題 #1]] [[./c.rs::12]] [[*節]] [[#id]] [[id:x-1]] [[場所]]"
            ),
            want(&[
                ("[[https://a.b][x]]", "https://a.b"),
                ("[[file:a b.org::*題 #1]]", "a b.org#*題 %231"),
                ("[[./c.rs::12]]", "./c.rs#L12"),
                ("[[*節]]", "#*節"),
                ("[[#id]]", "#%23id"),
                ("[[id:x-1]]", "#id:x-1"),
                ("[[場所]]", "#場所"),
            ])
        );
        assert_eq!(get(None, "// see http://x.y/z"), want(&[("http://x.y/z", "http://x.y/z")]));
    }

    #[test]
    fn 見出しの場所を探す() {
        let line = |d, s: &str, id: &str| anchor_pos(d, s, id).map(|p| s[..p].matches('\n').count() + 1);
        let md =
            "# A b, `c`!\n\n## 設定 (その 1)\n\n```\n# no\n```\n\n## Same\n## Same\n## X {#own}\n\n<a id=\"h\"></a>\n";
        let get = |id| line(Doc::Markdown, md, id);
        assert_eq!((get("a-b-c"), get("設定-その-1"), get("no")), (Some(1), Some(3), None));
        assert_eq!((get("same"), get("same-1"), get("own"), get("h")), (Some(9), Some(10), Some(11), Some(13)));
        assert_eq!(get("A-B-C"), Some(1), "大文字と小文字だけの違いは許す");
        let ad = "= T\n\n[#one]\n== 見出し 1\n\n----\n== no\n----\n\n[[two]]\n== First-step. Go\n\n[id=three]\n== Z\n";
        let get = |id| line(Doc::Asciidoc, ad, id);
        assert_eq!((get("one"), get("two"), get("three"), get("_no")), (Some(3), Some(10), Some(13), None));
        assert_eq!((get("_見出し_1"), get("_first_step_go"), get("Z")), (Some(4), Some(11), Some(14)));
        assert_eq!(line(Doc::Latex, "a\n\\section{B}\\label{s:b}\n", "s:b"), Some(2));
        let og = "* TODO A :x:\n:PROPERTIES:\n:CUSTOM_ID: a\n:ID: 1-2\n:END:\n* B\nx <<t>>\n#+NAME: tbl\n";
        let get = |id| line(Doc::Org, og, id);
        assert_eq!((get("*A"), get("b"), get("#a"), get("id:1-2")), (Some(1), Some(6), Some(1), Some(1)));
        assert_eq!((get("t"), get("tbl"), get("*t"), get("no")), (Some(7), Some(8), None, None));
        assert_eq!(
            (line_of_fragment("L10-L20"), line_of_fragment("L3C1"), line_of_fragment("Lx")),
            (Some(10), Some(3), None)
        );
    }
}
