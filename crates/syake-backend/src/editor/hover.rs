//! ポイントの記号の説明（LSP の textDocument/hover。docs/concept-r4.md §10-3 の 7-3）。
//!
//! - 自動（emacs の eldoc と同じ）: ポイントが記号の上で `hover.auto_delay_ms` 止まったら頼み、型や関数の形の
//!   1 行をエコー領域に出す。エコー領域が空のときだけ（ポイントの所の診断があれば、診断が先）
//! - C-h .: 説明の全文をポイントの下（余地が無ければ上）の小窓に出す。次のコマンドで閉じる（C-g は閉じるだけ）。
//!   小窓を出したまま、もう一度 C-h . を押すと、全文を `*lsp-help*` バッファに出す（長い説明を読むため）
//! - 説明は markdown。コードの塊の囲み（```）を外し、`---` を区切りの線にし、文の中の飾り（`` ` ``、`**`、
//!   リンク、逃がしの `\`）を外して見せる
//! - Scheme のバッファでは、サーバーの代わりに、関数の一覧などから作る（[`super::steel_names`]）

use std::time::{Duration, Instant};
use syake_i18n::tr;

use serde_json::{Value, json};
use syake_buffer::Version;
use syake_protocol::msg::{Row, Span, style};

use super::Editor;
use super::capf::{PopupView, is_word};
use super::keymap::Cmd;
use super::lsp::ServerKey;
use super::render::{Metrics, cells, width_of};

/// 小窓の幅と高さの上限
const POPUP_WIDTH: usize = 80;
const POPUP_ROWS: usize = 16;

/// 返事を待っている頼み
pub(super) struct HoverReq {
    pub id: i64,
    pub key: ServerKey,
    buf: u32,
    version: Version,
    point: usize,
    /// C-h .（小窓に出す）。false なら自動（エコー領域に出す）
    popup: bool,
}

/// 出している小窓
pub(super) struct HoverPopup {
    buf: u32,
    point: usize,
    lines: Vec<Line>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Line {
    Text(String),
    Code(String),
    /// 区切りの線（`---`）
    Rule,
}

impl Line {
    fn text(&self) -> &str {
        match self {
            Line::Text(s) | Line::Code(s) => s,
            Line::Rule => "",
        }
    }
}

/// hover の contents（MarkupContent、MarkedString、その並び）を markdown にする
fn contents_markdown(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Array(a) => {
            a.iter().map(contents_markdown).filter(|s| !s.trim().is_empty()).collect::<Vec<_>>().join("\n\n---\n\n")
        }
        Value::Object(o) => {
            let value = o.get("value").and_then(Value::as_str).unwrap_or("");
            match o.get("language").and_then(Value::as_str) {
                // MarkedString のコード
                Some(lang) => format!("```{lang}\n{value}\n```"),
                None if o.get("kind").and_then(Value::as_str) == Some("plaintext") => {
                    // そのままの文。markdown として読まれないように、コードの塊にはしない
                    value.lines().map(|l| format!("{l}  ")).collect::<Vec<_>>().join("\n")
                }
                None => value.to_string(),
            }
        }
        _ => String::new(),
    }
}

/// 文の中の飾りを外す（`code`、**強調**、*強調*、__強調__、_強調_、[リンク](url)、\逃がし、見出しの #）
fn strip_inline(s: &str) -> String {
    let s = s.trim_end();
    let body = s.trim_start_matches('#');
    let s = if body.len() < s.len() && body.starts_with(' ') { body.trim_start() } else { s };
    let chars: Vec<char> = s.chars().collect();
    let drop = underscore_marks(&chars);
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if drop[i] {
            i += 1;
            continue;
        }
        match c {
            '\\' if chars.get(i + 1).is_some_and(|n| n.is_ascii_punctuation()) => {
                out.push(chars[i + 1]);
                i += 2;
                continue;
            }
            // `コード` の中は、そのまま（`*Messages*` の * も残す）
            '`' if chars[i + 1..].contains(&'`') => {
                let n = chars[i + 1..].iter().position(|&x| x == '`').expect("上で確かめた");
                out.extend(&chars[i + 1..i + 1 + n]);
                i += n + 2;
                continue;
            }
            '`' => {}
            '*' if chars.get(i + 1) == Some(&'*') => i += 1,
            '*' => {}
            '[' => {
                // [文字](url) は文字だけにする
                if let Some(close) = chars[i..].iter().position(|&x| x == ']').map(|p| i + p)
                    && chars.get(close + 1) == Some(&'(')
                    && let Some(end) = chars[close..].iter().position(|&x| x == ')').map(|p| close + p)
                {
                    out.extend(&chars[i + 1..close]);
                    i = end + 1;
                    continue;
                }
                out.push(c);
            }
            _ => out.push(c),
        }
        i += 1;
    }
    out
}

/// `_強調_` と `__強調__` の、外す `_` の位置（intelephense が使う）。語の中の `_`（`$my_var`）と、
/// 閉じる側の無いもの（`__construct`）は外さない
fn underscore_marks(chars: &[char]) -> Vec<bool> {
    let word = |c: Option<&char>| c.is_some_and(|c| c.is_alphanumeric() || *c == '_' || *c == '\\');
    let run_at = |j: usize| chars[j..].iter().take_while(|&&c| c == '_').count();
    let mut drop = vec![false; chars.len()];
    let mut i = 0;
    while i < chars.len() {
        if chars[i] != '_' {
            i += 1;
            continue;
        }
        let run = run_at(i);
        let opens = run <= 2
            && !word(i.checked_sub(1).and_then(|p| chars.get(p)))
            && chars.get(i + run).is_some_and(|c| !c.is_whitespace());
        if opens {
            let mut j = i + run;
            while j < chars.len() {
                if chars[j] != '_' {
                    j += 1;
                    continue;
                }
                let r = run_at(j);
                if r == run && !chars[j - 1].is_whitespace() && !word(chars.get(j + r)) {
                    drop[i..i + run].fill(true);
                    drop[j..j + run].fill(true);
                    break;
                }
                j += r;
            }
            if drop[i] {
                i = j + run;
                continue;
            }
        }
        i += run;
    }
    drop
}

/// markdown を行に分ける（空行は続けない。前後の空行は捨てる）
fn md_lines(md: &str) -> Vec<Line> {
    let mut out: Vec<Line> = Vec::new();
    let mut code = false;
    for l in md.lines() {
        let t = l.trim();
        if t.starts_with("```") {
            code = !code;
            continue;
        }
        let line = if code {
            Line::Code(l.trim_end().to_string())
        } else if t == "---" || t == "***" || t == "___" {
            Line::Rule
        } else {
            Line::Text(strip_inline(l))
        };
        let blank = |x: &Line| matches!(x, Line::Text(s) if s.is_empty());
        if (blank(&line) || line == Line::Rule) && out.last().is_none_or(|p| blank(p) || *p == Line::Rule) {
            // 続く空行と、先頭の区切りは捨てる（区切りの後の空行も）
            if line == Line::Rule
                && let Some(p) = out.last_mut()
                && blank(p)
            {
                *p = Line::Rule;
            }
            continue;
        }
        out.push(line);
    }
    while out.last().is_some_and(|l| matches!(l, Line::Text(s) if s.is_empty()) || *l == Line::Rule) {
        out.pop();
    }
    out
}

/// 飾りを外した全文
pub(super) fn plain(md: &str) -> String {
    text_of(&md_lines(md))
}

fn text_of(lines: &[Line]) -> String {
    let text = |l: &Line| if *l == Line::Rule { "----".to_string() } else { l.text().to_string() };
    lines.iter().map(text).collect::<Vec<_>>().join("\n")
}

/// エコー領域に出す 1 行（最初の区切りの前の、最後のコードの塊の、impl や where でない最初の行。
/// コードが無ければ最初の文）
fn summary(md: &str) -> Option<String> {
    let lines = md_lines(md);
    let head_end = lines.iter().position(|l| *l == Line::Rule).unwrap_or(lines.len());
    let head = &lines[..head_end];
    // 最後のコードの塊
    let last_code_end = head.iter().rposition(|l| matches!(l, Line::Code(_)));
    if let Some(end) = last_code_end {
        let start = head[..=end].iter().rposition(|l| !matches!(l, Line::Code(_))).map_or(0, |i| i + 1);
        let pick = head[start..=end].iter().map(Line::text).map(str::trim).find(|t| {
            !t.is_empty()
                && !t.starts_with("impl")
                && !t.starts_with("where")
                && !t.starts_with("//")
                && !t.starts_with("#[")
                // intelephense は、コードの塊を `<?php` と名前空間から書く
                && !t.starts_with("<?php")
                && *t != "?>"
                && !t.starts_with("namespace ")
        });
        if let Some(t) = pick {
            return Some(t.to_string());
        }
    }
    lines.iter().map(Line::text).map(str::trim).find(|t| !t.is_empty()).map(str::to_string)
}

/// `w` 桁で折り返す
fn wrap(s: &str, w: usize, m: Metrics) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut used = 0;
    for c in cells(s, m) {
        if used + c.width > w {
            out.push(std::mem::take(&mut cur));
            used = 0;
        }
        cur.push_str(&c.text);
        used += c.width;
    }
    out.push(cur);
    out
}

impl Editor {
    /// C-h .（小窓を出していれば、全文を *lsp-help* に出す）
    pub(super) fn display_local_help(&mut self, id: u32) -> Result<(), String> {
        let v = &self.views[&id];
        if let Some(pop) = v.hover_popup.as_ref().filter(|p| p.buf == v.buf && p.point == self.point(id)) {
            let text = text_of(&pop.lines);
            self.views.get_mut(&id).expect("ある").hover_popup = None;
            self.show_text(id, "*lsp-help*", &(text + "\n"));
            return Ok(());
        }
        if self.steel_names_on(v.buf) {
            let md = self.steel_doc_at_point(id).unwrap_or_default();
            self.hover_show(id, &md, true);
            return Ok(());
        }
        let (rid, key, _) = self.lsp_point_request(id, "textDocument/hover", "hoverProvider", json!({}))?;
        self.hover_set_req(id, rid, key, true);
        Ok(())
    }

    fn hover_set_req(&mut self, id: u32, rid: i64, key: ServerKey, popup: bool) {
        let p = self.point(id);
        let v = &self.views[&id];
        let b = v.buf;
        let version = self.bufs[&b].buf.version();
        let v = self.views.get_mut(&id).expect("ある");
        v.hover_req = Some(HoverReq { id: rid, key, buf: b, version, point: p, popup });
    }

    /// 返事が届いた（hover の頼みでなければ false）
    pub(super) fn hover_response(&mut self, key: &ServerKey, rid: i64, result: &Result<Value, String>) -> bool {
        let Some(id) = self
            .views
            .iter()
            .find(|(_, v)| v.hover_req.as_ref().is_some_and(|r| r.id == rid && r.key == *key))
            .map(|(id, _)| *id)
        else {
            return false;
        };
        let req = self.views.get_mut(&id).expect("上で見つけた").hover_req.take().expect("上で確かめた");
        // 頼んだ後にポイントを動かしたり編集したりしていれば、捨てる
        let v = &self.views[&id];
        let same = v.buf == req.buf
            && self.bufs.get(&req.buf).is_some_and(|e| e.buf.version() == req.version)
            && self.point(id) == req.point;
        if !same {
            return true;
        }
        let md = match result {
            Ok(r) => r.get("contents").map(contents_markdown).unwrap_or_default(),
            Err(e) => {
                log!("hover の頼みが失敗した: {e}");
                if req.popup {
                    self.echo(id, tr!("Could not ask for the documentation: {error}", error = e));
                }
                return true;
            }
        };
        self.hover_show(id, &md, req.popup);
        true
    }

    /// 説明を、小窓（`popup`）か、エコー領域の 1 行に出す
    fn hover_show(&mut self, id: u32, md: &str, popup: bool) {
        if popup {
            let lines = md_lines(md);
            if lines.is_empty() {
                self.echo(id, tr!("No documentation"));
                return;
            }
            let point = self.point(id);
            let v = self.views.get_mut(&id).expect("ある");
            v.hover_popup = Some(HoverPopup { buf: v.buf, point, lines });
            return;
        }
        let v = self.views.get_mut(&id).expect("ある");
        if v.echo.is_empty()
            && v.mini.is_none()
            && v.popup.is_none()
            && v.hover_popup.is_none()
            && let Some(s) = summary(md)
        {
            v.echo = s;
        }
    }

    /// コマンドの後で: 小窓を閉じる（C-h . のほか）、止まったら説明を頼む時刻を決める
    pub(super) fn hover_after_command(&mut self, id: u32, cmd: Cmd) {
        let Some(v) = self.views.get_mut(&id) else { return };
        if cmd != Cmd::DisplayLocalHelp {
            v.hover_popup = None;
        }
        v.hover_at = None;
        if v.hover_req.as_ref().is_some_and(|r| !r.popup) {
            v.hover_req = None;
        }
        // 小窓に出す頼み（C-h .）を待っている間と、引数のヒントを出している間も、自動では頼まない（上書きしないように）
        let sig = self.signature_shown(id);
        let auto = self.local(id).hover_auto;
        let Some(v) = self.views.get_mut(&id) else { return };
        if sig || !auto || v.mini.is_some() || v.popup.is_some() || v.hover_popup.is_some() || v.hover_req.is_some() {
            return;
        }
        let b = v.buf;
        // Scheme では、式の中ならどこでも（呼んでいる関数の形を出す）
        if self.steel_names_on(b) {
            let delay = Duration::from_millis(self.local(id).hover_auto_delay_ms);
            self.views.get_mut(&id).expect("ある").hover_at = Some(Instant::now() + delay);
            return;
        }
        let Some(doc) = self.bufs.get(&b).and_then(|e| e.lsp.as_ref()) else { return };
        if !self.servers.get(&doc.key).is_some_and(|s| s.has("hoverProvider")) {
            return;
        }
        // 記号の上（記号の直後も）にいるときだけ
        let p = self.point(id);
        let buf = &self.bufs[&b].buf;
        let on = buf.chars_from(p).next().is_some_and(|(_, c)| is_word(c))
            || buf.chars_before(p).next().is_some_and(|(_, c)| is_word(c));
        if !on {
            return;
        }
        let delay = Duration::from_millis(self.local(id).hover_auto_delay_ms);
        self.views.get_mut(&id).expect("ある").hover_at = Some(Instant::now() + delay);
    }

    /// 説明を頼む時刻が来たら頼む。次に頼む時刻を返す
    pub fn hover_tick(&mut self, now: Instant) -> Option<Instant> {
        let due: Vec<u32> =
            self.views.iter().filter(|(_, v)| v.hover_at.is_some_and(|t| t <= now)).map(|(id, _)| *id).collect();
        for id in due {
            self.views.get_mut(&id).expect("ある").hover_at = None;
            if self.steel_names_on(self.views[&id].buf) {
                if let Some(md) = self.steel_doc_at_point(id) {
                    self.hover_show(id, &md, false);
                }
                continue;
            }
            if let Ok((rid, key, _)) = self.lsp_point_request(id, "textDocument/hover", "hoverProvider", json!({})) {
                self.hover_set_req(id, rid, key, false);
            }
        }
        self.views.values().filter_map(|v| v.hover_at).min()
    }

    /// 小窓の描画（出していなければ None）
    pub(super) fn hover_view(&self, id: u32, room: usize, max_rows: usize, mt: Metrics) -> Option<PopupView> {
        let v = &self.views[&id];
        let pop = v.hover_popup.as_ref().filter(|p| p.buf == v.buf && p.point == self.point(id))?;
        let inner = room.min(POPUP_WIDTH).saturating_sub(2);
        if inner < 10 || max_rows == 0 {
            return None;
        }
        // 区切りの線は、いちばん長い行に合わせる
        let widest = pop.lines.iter().map(|l| width_of(l.text(), mt).min(inner)).max().unwrap_or(0).max(10);
        let mut wrapped: Vec<(String, u8)> = Vec::new();
        for l in &pop.lines {
            match l {
                Line::Rule => wrapped.push(("-".repeat(widest), style::POPUP_ANNOT)),
                Line::Code(s) => wrapped.extend(wrap(s, inner, mt).into_iter().map(|t| (t, style::POPUP_MATCH))),
                Line::Text(s) => wrapped.extend(wrap(s, inner, mt).into_iter().map(|t| (t, style::POPUP))),
            }
        }
        let rows = max_rows.min(POPUP_ROWS);
        if wrapped.len() > rows {
            let rest = wrapped.len() - (rows - 1);
            wrapped.truncate(rows - 1);
            wrapped.push((tr!("… {rest} more lines (C-h . shows all)", rest), style::POPUP_ANNOT));
        }
        let width = wrapped.iter().map(|(t, _)| width_of(t, mt)).max().unwrap_or(0) + 2;
        let rows = wrapped
            .into_iter()
            .map(|(t, st)| {
                let pad = width - 2 - width_of(&t, mt);
                let row: Row =
                    vec![Span::new(" ", style::POPUP), Span::new(t, st), Span::new(" ".repeat(pad + 1), style::POPUP)];
                row
            })
            .collect();
        Some(PopupView { rows, width, query_width: 0, top: 0 })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RA: &str = "\n```rust\nalloc::vec::Vec\n```\n\n```rust\nimpl<T, A> Vec<T, A>\npub fn push(&mut self, value: T)\nwhere\n    A: Allocator,\n```\n\n---\n\n`T` = `i32`\n\n---\n\nAppends an **element** to the [back](https://x) of a \\*collection\\*.\n\n# Panics\n\nPanics.";

    #[test]
    fn 説明の_1_行を選ぶ() {
        assert_eq!(summary(RA).as_deref(), Some("pub fn push(&mut self, value: T)"));
        let helper =
            "\n```rust\ndemo\n```\n\n```rust\nfn helper(x: i32) -> i32\n```\n\n---\n\n説明の 1 行目\n\n2 段落目";
        assert_eq!(summary(helper).as_deref(), Some("fn helper(x: i32) -> i32"));
        assert_eq!(summary("ただの **文**。\n\n続き").as_deref(), Some("ただの 文。"));
        assert_eq!(summary("").as_deref(), None);
        // intelephense
        let php = "__Demo\\add__\n\n```php\n<?php\nfunction add(int $a, int $b): int { }\n```\n\n_@param_ `int $a`";
        assert_eq!(summary(php).as_deref(), Some("function add(int $a, int $b): int { }"));
        let class = "__Demo\\Square__\n\n```php\n<?php\nnamespace Demo;\nclass Square implements Shape { }\n```";
        assert_eq!(summary(class).as_deref(), Some("class Square implements Shape { }"));
    }

    #[test]
    fn 下線の強調を外す() {
        assert_eq!(strip_inline("__Demo\\add__"), "Demo\\add");
        assert_eq!(strip_inline("_@param_ int $a"), "@param int $a");
        assert_eq!(strip_inline("call __construct() and $my_var_name"), "call __construct() and $my_var_name");
        assert_eq!(strip_inline("snake_case と _a b_ と __x"), "snake_case と a b と __x");
        assert_eq!(strip_inline("_ a_ と x_y_"), "_ a_ と x_y_");
        assert_eq!(strip_inline("**太字** と _斜体_。"), "太字 と 斜体。");
    }

    #[test]
    fn markdown_を行に分ける() {
        let l = md_lines(RA);
        assert_eq!(l[0], Line::Code("alloc::vec::Vec".into()));
        assert_eq!(l[1], Line::Text(String::new()));
        assert_eq!(l[2], Line::Code("impl<T, A> Vec<T, A>".into()));
        assert!(l.contains(&Line::Text("T = i32".into())), "{l:?}");
        assert!(l.contains(&Line::Text("Appends an element to the back of a *collection*.".into())), "{l:?}");
        assert!(l.contains(&Line::Text("Panics".into())), "見出しの # を外す: {l:?}");
        // 区切りの前後の空行はまとめる
        let i = l.iter().position(|x| *x == Line::Rule).unwrap();
        assert_ne!(l[i + 1], Line::Text(String::new()), "{l:?}");
        assert_ne!(l[i - 1], Line::Text(String::new()), "{l:?}");
        // 古い形（MarkedString の並び）
        let md = contents_markdown(&json!([{ "language": "python", "value": "def f()" }, "説明"]));
        assert_eq!(md_lines(&md), [Line::Code("def f()".into()), Line::Rule, Line::Text("説明".into())]);
    }
}
