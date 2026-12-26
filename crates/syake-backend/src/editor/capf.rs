//! ポイントの所の補完（completion-at-point。LSP の textDocument/completion。docs/concept-r4.md §10-3 の 7-2）。
//!
//! - 候補はポイントの下（余地が無ければ上）に小窓で出す（corfu と同じ）。バックエンドが画面の行に重ねて描く
//! - 自動で出す（corfu-auto と同じ）: サーバーが決めた文字（`.` や `:` など）を打ったらすぐに、単語を
//!   `completion.auto_prefix` 文字打って `completion.auto_delay_ms` 止まったら頼む。M-TAB / C-M-i でいつでも出せる
//! - 打ち続けると、手元で絞り込む（文字がその順に現れるもの。最初の文字は候補の先頭と同じ。大文字と小文字は
//!   区別しない）。並びは、先頭が一致するもの、サーバーの sortText の順。サーバーが「まだ途中」（isIncomplete）と
//!   言えば、打つたびに頼み直す
//! - 小窓のキー: C-n / C-p と上下の矢印で選ぶ、TAB / RET で入れる、C-g で閉じる。ほかのキーは閉じてから動かす
//!   （文字を打つと絞り込む）
//! - 入れるもの: textEdit（無ければ insertText、ラベル）。範囲は、頼んだときの版から編集ログでいまの版に合わせ、
//!   その後に打った文字も置き換える。additionalTextEdits（use の追加など）も当てる。スニペットなら欄を移り始める
//!   （[`super::snippet`]）
//! - Scheme のバッファでは、サーバーの代わりに、Steel の名前の一覧から候補を作る（[`super::steel_names`]）

use std::ops::Range;
use std::time::{Duration, Instant};
use syake_i18n::tr;

use serde_json::{Value, json};
use syake_buffer::{Bias, Snapshot};
use syake_protocol::msg::{Key, KeyEv, Row, Span, style};

use super::Editor;
use super::keymap::Cmd;
use super::lsp::ServerKey;
use super::render::{Metrics, clip, width_of};

/// 補完の単語の文字（識別子）
pub(super) fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// 頼むきっかけ
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Trigger {
    /// 単語を打って止まった
    Auto,
    /// サーバーが決めた文字を打った
    Char(char),
    /// M-TAB
    Manual,
    /// 「まだ途中」の候補を、打った文字で頼み直す
    Incomplete,
}

/// 返事を待っている頼み
pub(super) struct Request {
    pub id: i64,
    pub key: ServerKey,
    buf: u32,
    snap: Snapshot,
    point: usize,
    utf8: bool,
    trigger: Trigger,
}

/// 候補
#[derive(Clone, Debug)]
struct Item {
    label: String,
    /// ラベルの後ろに続けて出す（labelDetails.detail。引数など）
    label_detail: String,
    /// 右に薄く出す（labelDetails.description か detail）
    annot: String,
    kind: u8,
    filter: String,
    sort: String,
    new_text: String,
    snippet: bool,
    /// 置き換える範囲（頼んだときのスナップショットの位置）
    edit: Option<Range<usize>>,
    /// ほかの所の編集（頼んだときのスナップショットの位置）
    extra: Vec<(Range<usize>, String)>,
    /// サーバーから届いたままの候補（入れるときに completionItem/resolve で、ほかの所の編集を問い合わせる）
    raw: Value,
}

/// 入れた候補の、ほかの所の編集（use の追加など）の問い合わせ（completionItem/resolve）
pub(super) struct Resolve {
    pub id: i64,
    pub key: ServerKey,
    buf: u32,
    /// 問い合わせたときにサーバーに送ってあった内容（返事の位置はこれに対するもの）
    snap: Snapshot,
    utf8: bool,
}

/// 出している小窓（ビューごと）
pub(super) struct Popup {
    pub buf: u32,
    snap: Snapshot,
    /// 絞り込む文字の始まり（頼んだときのスナップショットの位置）
    start: usize,
    items: Vec<Item>,
    /// 絞り込んだ候補（items の添字と、ラベルの中の一致した範囲）
    shown: Vec<(usize, Vec<Range<usize>>)>,
    sel: usize,
    scroll: usize,
    incomplete: bool,
}

/// 小窓の描画（行、幅、絞り込む文字の幅）
pub(super) struct PopupView {
    pub rows: Vec<Row>,
    pub width: usize,
    pub query_width: usize,
    /// いちばん上の候補の番号
    pub top: usize,
}

/// LSP の CompletionItemKind の短い名前
fn kind_name(k: u8) -> &'static str {
    match k {
        1 => "text",
        2 => "meth",
        3 => "fn",
        4 => "ctor",
        5 => "fld",
        6 => "var",
        7 => "cls",
        8 => "intf",
        9 => "mod",
        10 => "prop",
        11 => "unit",
        12 => "val",
        13 => "enum",
        14 => "kw",
        15 => "snip",
        16 => "col",
        17 => "file",
        18 => "ref",
        19 => "dir",
        20 => "mem",
        21 => "const",
        22 => "st",
        23 => "ev",
        24 => "op",
        25 => "tp",
        _ => "",
    }
}

/// 絞り込み: 文字がその順に現れる（最初の文字は先頭と同じ）。大文字と小文字は区別しない。
/// 一致したら（先頭が一致したか、一致した範囲）
fn flex(q: &str, cand: &str) -> Option<(u8, Vec<Range<usize>>)> {
    if q.is_empty() {
        return Some((0, Vec::new()));
    }
    let lower = |c: char| c.to_lowercase().next().unwrap_or(c);
    let mut ranges: Vec<Range<usize>> = Vec::new();
    let mut qs = q.chars().peekable();
    for (i, c) in cand.char_indices() {
        let Some(&want) = qs.peek() else { break };
        if lower(c) == lower(want) {
            qs.next();
            match ranges.last_mut() {
                Some(r) if r.end == i => r.end = i + c.len_utf8(),
                _ => ranges.push(i..i + c.len_utf8()),
            }
        } else if i == 0 {
            return None;
        }
    }
    if qs.peek().is_some() {
        return None;
    }
    let score = if cand.starts_with(q) {
        0
    } else if ranges.len() == 1 && ranges[0].start == 0 {
        1
    } else {
        2
    };
    Some((score, ranges))
}

/// 編集の並び（TextEdit[]）を読む（位置は `snap` の位置にする）
pub(super) fn parse_edits(v: Option<&Value>, snap: &Snapshot, utf8: bool) -> Vec<(Range<usize>, String)> {
    let range = |r: &Value| -> Option<Range<usize>> {
        let s = super::lsp::offset(snap, r.get("start")?, utf8)?;
        let e = super::lsp::offset(snap, r.get("end")?, utf8)?;
        Some(s..e.max(s))
    };
    v.and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|e| Some((range(e.get("range")?)?, e.get("newText")?.as_str()?.to_string())))
        .collect()
}

/// 返事の候補を読む（位置は `snap` の位置にする）
fn parse_items(result: &Value, snap: &Snapshot, utf8: bool) -> (Vec<Item>, bool) {
    let (list, incomplete, defaults) = match result {
        Value::Array(a) => (a.as_slice(), false, None),
        Value::Object(o) => (
            o.get("items").and_then(Value::as_array).map_or(&[][..], Vec::as_slice),
            o.get("isIncomplete").and_then(Value::as_bool).unwrap_or(false),
            o.get("itemDefaults"),
        ),
        _ => (&[][..], false, None),
    };
    let range = |r: &Value| -> Option<Range<usize>> {
        let s = super::lsp::offset(snap, r.get("start")?, utf8)?;
        let e = super::lsp::offset(snap, r.get("end")?, utf8)?;
        Some(s..e.max(s))
    };
    let str_of = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
    let default_range = defaults.and_then(|d| d.get("editRange")).and_then(|r| range(r.get("insert").unwrap_or(r)));
    let default_format = defaults.and_then(|d| d.get("insertTextFormat")).and_then(Value::as_u64);
    let mut items = Vec::with_capacity(list.len());
    for it in list {
        let Some(label) = str_of(it, "label") else { continue };
        let first_line = |s: String| s.lines().next().unwrap_or("").to_string();
        let ld = it.get("labelDetails");
        let label_detail = ld.and_then(|d| str_of(d, "detail")).unwrap_or_default();
        let annot = ld.and_then(|d| str_of(d, "description")).or_else(|| str_of(it, "detail")).map(first_line);
        let te = it.get("textEdit");
        // InsertReplaceEdit なら insert の範囲を使う
        let edit = te.and_then(|t| range(t.get("range").or_else(|| t.get("insert"))?)).or(default_range.clone());
        let new_text = te
            .and_then(|t| str_of(t, "newText"))
            .or_else(|| str_of(it, "textEditText"))
            .or_else(|| str_of(it, "insertText"))
            .unwrap_or_else(|| label.clone());
        let format = it.get("insertTextFormat").and_then(Value::as_u64).or(default_format);
        let extra = parse_edits(it.get("additionalTextEdits"), snap, utf8);
        items.push(Item {
            filter: str_of(it, "filterText").unwrap_or_else(|| label.clone()),
            sort: str_of(it, "sortText").unwrap_or_else(|| label.clone()),
            label,
            label_detail,
            annot: annot.unwrap_or_default(),
            kind: it.get("kind").and_then(Value::as_u64).map_or(0, |k| k.min(255) as u8),
            new_text,
            snippet: format == Some(2),
            edit,
            extra,
            raw: it.clone(),
        });
    }
    (items, incomplete)
}

impl Popup {
    fn new(buf: u32, snap: Snapshot, start: usize, items: Vec<Item>, incomplete: bool) -> Self {
        Self { buf, snap, start, items, shown: Vec::new(), sel: 0, scroll: 0, incomplete }
    }

    #[cfg(test)]
    pub(super) fn selected(&self) -> usize {
        self.sel
    }

    /// `i` 番目の候補を選ぶ
    pub(super) fn select(&mut self, i: usize) {
        self.sel = i.min(self.shown.len().saturating_sub(1));
    }
}

impl Editor {
    /// 補完の小窓を閉じ、待っている頼みもやめる
    pub(super) fn capf_close(&mut self, id: u32) {
        let Some(v) = self.views.get_mut(&id) else { return };
        v.popup = None;
        v.comp_at = None;
        if let Some(r) = v.comp_req.take()
            && let Some(s) = self.servers.get(&r.key)
        {
            s.notify("$/cancelRequest", json!({ "id": r.id }));
        }
    }

    /// サーバーが補完を受け付けていれば、その区切りの文字
    fn capf_server(&self, b: u32) -> Option<(&ServerKey, &[String])> {
        let doc = self.bufs.get(&b)?.lsp.as_ref()?;
        let s = self.servers.get(&doc.key)?;
        Some((&doc.key, s.completion_triggers()?))
    }

    /// ポイントの前の単語の始まり
    fn word_start(&self, id: u32, p: usize) -> usize {
        let buf = self.buf(id);
        let is_word = self.word_char(self.views[&id].buf);
        buf.chars_before(p).take_while(|(_, c)| is_word(*c)).last().map_or(p, |(o, _)| o)
    }

    /// M-TAB / C-M-i
    pub(super) fn completion_at_point(&mut self, id: u32) -> Result<(), String> {
        let b = self.views[&id].buf;
        if self.steel_names_on(b) {
            self.capf_close(id);
            self.capf_steel(id, true);
            return Ok(());
        }
        if self.bufs[&b].lsp.is_none() {
            return Err(tr!("Completion is not available in {name} (no language server)", name = self.bufs[&b].name));
        }
        if self.capf_server(b).is_none() {
            return Err(tr!(
                "The language server does not accept completion requests yet (it is starting, or does not support completion)"
            ));
        }
        self.capf_close(id);
        self.capf_request(id, Trigger::Manual);
        Ok(())
    }

    /// Scheme の名前の候補を出す（サーバーに頼まずに、すぐに作れる）
    fn capf_steel(&mut self, id: u32, manual: bool) {
        let (b, p) = (self.views[&id].buf, self.point(id));
        let start = self.word_start(id, p);
        let items = self
            .steel_completions(id, !manual)
            .into_iter()
            .map(|(name, e, sort)| Item {
                label_detail: e.args(&name),
                annot: e.from.to_string(),
                kind: e.kind,
                filter: name.clone(),
                sort,
                new_text: name.clone(),
                snippet: false,
                edit: None,
                extra: Vec::new(),
                raw: Value::Null,
                label: name,
            })
            .collect();
        let snap = self.bufs.get_mut(&b).expect("ある").buf.snapshot();
        self.capf_show(id, Popup::new(b, snap, start, items, false), manual);
    }

    /// サーバーに頼む
    fn capf_request(&mut self, id: u32, trigger: Trigger) {
        let b = self.views[&id].buf;
        if self.steel_names_on(b) {
            return self.capf_steel(id, trigger == Trigger::Manual);
        }
        let Some((key, _)) = self.capf_server(b) else { return };
        let key = key.clone();
        // 打った文字を先に送る
        self.lsp_tick();
        let p = self.point(id);
        let doc = self.bufs[&b].lsp.as_ref().expect("上で確かめた");
        let Some(snap) = doc.sent.clone() else { return };
        let uri = doc.uri.clone();
        let s = self.servers.get_mut(&key).expect("上で確かめた");
        let utf8 = s.utf8;
        let context = match trigger {
            Trigger::Auto | Trigger::Manual => json!({ "triggerKind": 1 }),
            Trigger::Char(c) => json!({ "triggerKind": 2, "triggerCharacter": c.to_string() }),
            Trigger::Incomplete => json!({ "triggerKind": 3 }),
        };
        let params = json!({
            "textDocument": { "uri": uri },
            "position": super::lsp::position(&snap, p, utf8),
            "context": context
        });
        let rid = s.request("textDocument/completion", params);
        let v = self.views.get_mut(&id).expect("ある");
        if let Some(old) =
            v.comp_req.replace(Request { id: rid, key: key.clone(), buf: b, snap, point: p, utf8, trigger })
        {
            s.notify("$/cancelRequest", json!({ "id": old.id }));
        }
    }

    /// 返事が届いた（補完の頼みでなければ false）
    pub(super) fn capf_response(&mut self, key: &ServerKey, rid: i64, result: &Result<Value, String>) -> bool {
        if let Some(id) = self
            .views
            .iter()
            .find(|(_, v)| v.comp_resolve.as_ref().is_some_and(|r| r.id == rid && r.key == *key))
            .map(|(id, _)| *id)
        {
            let r = self.views.get_mut(&id).expect("上で見つけた").comp_resolve.take().expect("上で確かめた");
            self.capf_resolved(r, result);
            return true;
        }
        let Some(id) = self
            .views
            .iter()
            .find(|(_, v)| v.comp_req.as_ref().is_some_and(|r| r.id == rid && r.key == *key))
            .map(|(id, _)| *id)
        else {
            return false;
        };
        let req = self.views.get_mut(&id).expect("上で見つけた").comp_req.take().expect("上で確かめた");
        let manual = req.trigger == Trigger::Manual;
        let result = match result {
            Ok(r) => r,
            Err(e) => {
                log!("補完の頼みが失敗した: {e}");
                if manual {
                    self.echo(id, tr!("The completion request failed: {error}", error = e));
                }
                return true;
            }
        };
        if self.views[&id].buf != req.buf {
            return true;
        }
        let (items, incomplete) = parse_items(result, &req.snap, req.utf8);
        let start = req.snap_word_start(self.word_char(req.buf));
        self.capf_show(id, Popup::new(req.buf, req.snap, start, items, incomplete), manual);
        true
    }

    /// 届いた候補を、小窓に出す
    fn capf_show(&mut self, id: u32, popup: Popup, manual: bool) {
        // 頼み直したときは、選んでいた候補を保たない（候補が変わるので）
        self.views.get_mut(&id).expect("ある").popup = Some(popup);
        if !self.capf_refilter(id) {
            if manual {
                self.echo(id, tr!("No completions"));
            }
            return;
        }
        let p = self.views[&id].popup.as_ref().expect("上で作った");
        let single = (p.shown.len() == 1).then(|| p.items[p.shown[0].0].filter.clone());
        match single {
            // 候補が 1 つなら、そのまま入れる（emacs の completion-at-point と同じ）
            Some(_) if manual => self.run_with(id, Cmd::CompletionAccept, None),
            // 打った文字と同じ候補だけなら、出さない
            Some(f) if self.capf_query(id).as_deref() == Some(f.as_str()) => {
                self.views.get_mut(&id).expect("ある").popup = None;
            }
            _ => {}
        }
    }

    /// 絞り込む文字（ポイントが、始まりと同じ行で単語の中にいなければ None）
    fn capf_query(&self, id: u32) -> Option<String> {
        let v = &self.views[&id];
        let pop = v.popup.as_ref()?;
        let buf = &self.bufs.get(&pop.buf)?.buf;
        let start = buf.log().transform(pop.start, Bias::Left, pop.snap.version())?;
        let p = self.point(id);
        if v.buf != pop.buf || p < start || buf.line_of(p) != buf.line_of(start) {
            return None;
        }
        let q = buf.slice(start..p);
        q.chars().all(self.word_char(pop.buf)).then_some(q)
    }

    /// 打った文字で絞り込み直す（候補が無くなったら閉じて false）
    fn capf_refilter(&mut self, id: u32) -> bool {
        let Some(q) = self.capf_query(id) else {
            self.views.get_mut(&id).expect("ある").popup = None;
            return false;
        };
        let pop = self.views.get_mut(&id).expect("ある").popup.as_mut().expect("capf_query で確かめた");
        let mut hits: Vec<(u8, usize, Vec<Range<usize>>)> = pop
            .items
            .iter()
            .enumerate()
            .filter_map(|(i, it)| {
                let (score, ranges) = flex(&q, &it.filter)?;
                // 一致した所の色は、ラベルと絞り込みの文字が同じときだけ付ける
                Some((score, i, if it.filter == it.label { ranges } else { Vec::new() }))
            })
            .collect();
        // 打った文字と同じものを、いちばん上に
        let key = |h: &(u8, usize, Vec<Range<usize>>)| (h.0, pop.items[h.1].filter != q);
        hits.sort_by(|a, b| (key(a), &pop.items[a.1].sort, a.1).cmp(&(key(b), &pop.items[b.1].sort, b.1)));
        pop.shown = hits.into_iter().map(|(_, i, r)| (i, r)).collect();
        pop.sel = 0;
        pop.scroll = 0;
        if pop.shown.is_empty() {
            self.views.get_mut(&id).expect("ある").popup = None;
            return false;
        }
        true
    }

    /// 選んでいる候補を入れる（TAB / RET）
    pub(super) fn capf_accept(&mut self, id: u32) -> Result<(), String> {
        let Some(pop) = self.views.get_mut(&id).and_then(|v| v.popup.take()) else {
            return Err(tr!("No completions are shown"));
        };
        let item = pop.items[pop.shown[pop.sel].0].clone();
        let b = pop.buf;
        // ほかの所の編集を、サーバーに問い合わせる（入れる前に。返事の位置は、いまサーバーに送ってある内容に対するもの）
        if item.extra.is_empty() {
            self.capf_resolve(id, b, &item.raw);
        }
        let from = pop.snap.version();
        let p = self.point(id);
        let is_word = self.word_char(b);
        let buf = &self.bufs[&b].buf;
        let log = buf.log();
        let lost = || tr!("The text changed too much after the completions were shown. Ask for them again");
        let tr = |o: usize, bias: Bias| log.transform(o, bias, from);
        let (mut s, mut e) = match &item.edit {
            Some(r) => (tr(r.start, Bias::Left).ok_or_else(lost)?, tr(r.end, Bias::Right).ok_or_else(lost)?),
            None => (tr(pop.start, Bias::Left).ok_or_else(lost)?, p),
        };
        // 範囲の後ろに打った単語の文字も置き換える
        if e < p && buf.slice(e..p).chars().all(is_word) {
            e = p;
        }
        s = s.min(e);
        let mut edits: Vec<(Range<usize>, String, bool)> = Vec::new();
        for (r, t) in &item.extra {
            let (Some(a), Some(z)) = (tr(r.start, Bias::Left), tr(r.end, Bias::Right)) else { return Err(lost()) };
            // 入れる所と重なるものは当てない
            if z <= s || a >= e {
                edits.push((a..z.max(a), t.clone(), false));
            }
        }
        let parsed = item.snippet.then(|| super::snippet::parse(&item.new_text));
        // マルチカーソル: ほかのカーソルの前にも同じ文字があれば、同じように置き換える（欄を移るのは、1 つのときだけ）
        let others: Vec<usize> = self.other_cursors(id).into_iter().map(|c| c.0).collect();
        let (typed, rest) = (buf.slice(s..p.max(s)), buf.slice(p.max(s)..e.max(p)));
        let same = |q: usize| {
            let a = q.checked_sub(typed.len()).filter(|a| buf.is_char_boundary(*a) && buf.slice(*a..q) == typed)?;
            let z = q + rest.len();
            let z = if z <= buf.len_bytes() && buf.is_char_boundary(z) && buf.slice(q..z) == rest { z } else { q };
            Some(a..z)
        };
        let spots: Vec<Option<Range<usize>>> = others.iter().map(|q| same(*q)).collect();
        let text = parsed.as_ref().map_or(item.new_text.clone(), |p| p.text.clone());
        for r in spots.iter().flatten() {
            if edits.iter().all(|(o, ..)| r.end <= o.start || r.start >= o.end) && (r.end <= s || r.start >= e) {
                edits.push((r.clone(), text.clone(), false));
            }
        }
        edits.push((s..e, text.clone(), true));
        edits.sort_by_key(|(r, _, main)| (std::cmp::Reverse(r.start), !main));
        // 入れる所より前の編集の分だけ、入れる所がずれる
        let moved = |o: usize| -> usize {
            let ds = edits.iter().filter(|(r, ..)| r.end <= o && r.start < o.max(1) && *r != (o..o));
            let by: isize = ds.map(|(r, t, _)| t.len() as isize - r.len() as isize).sum();
            (o as isize + by) as usize
        };
        let shift: isize = edits
            .iter()
            .filter(|(r, _, main)| !main && r.end <= s)
            .map(|(r, t, _)| t.len() as isize - r.len() as isize)
            .sum();
        // ほかのカーソルは、入れた文字の後ろへ（置き換えなかったものは、ずれた分だけ動かす）
        let places: Vec<usize> = others
            .iter()
            .zip(&spots)
            .map(|(q, r)| match r {
                Some(r) => moved(r.start) + text.len(),
                None => moved(*q),
            })
            .collect();
        let e = &mut self.bufs.get_mut(&b).expect("ある").buf;
        for (r, t, _) in &edits {
            e.edit(r.clone(), t);
        }
        let at = (s as isize + shift) as usize;
        match &parsed {
            Some(sn) if others.is_empty() => self.snippet_start(id, at, sn),
            _ => self.set_point(id, at + text.len()),
        }
        self.move_cursors(id, &places);
        Ok(())
    }

    /// 入れる候補の、ほかの所の編集を問い合わせる（サーバーが受け付けていれば）
    fn capf_resolve(&mut self, id: u32, b: u32, raw: &Value) {
        let Some(key) = self.bufs[&b].lsp.as_ref().map(|d| d.key.clone()) else { return };
        if !self.servers.get(&key).is_some_and(|s| s.completion_resolve()) {
            return;
        }
        self.lsp_tick();
        let Some(snap) = self.bufs[&b].lsp.as_ref().and_then(|d| d.sent.clone()) else { return };
        let s = self.servers.get_mut(&key).expect("上で確かめた");
        let utf8 = s.utf8;
        let rid = s.request("completionItem/resolve", raw.clone());
        self.views.get_mut(&id).expect("ある").comp_resolve = Some(Resolve { id: rid, key, buf: b, snap, utf8 });
    }

    /// 問い合わせの返事が届いた: ほかの所の編集を当てる（入れた候補と重なるものは当てない）
    fn capf_resolved(&mut self, r: Resolve, result: &Result<Value, String>) {
        let item = match result {
            Ok(v) => v,
            Err(e) => {
                log!("補完の候補の問い合わせが失敗した: {e}");
                return;
            }
        };
        let edits = parse_edits(item.get("additionalTextEdits"), &r.snap, r.utf8);
        let Some(e) = self.bufs.get_mut(&r.buf) else { return };
        let from = r.snap.version();
        let mut now: Vec<(Range<usize>, String)> = edits
            .into_iter()
            .filter_map(|(rg, t)| {
                let s = e.buf.log().transform_range(rg, from)?;
                Some((s, t))
            })
            .collect();
        now.sort_by_key(|(rg, _)| std::cmp::Reverse(rg.start));
        for (rg, t) in now {
            e.buf.edit(rg, &t);
        }
    }

    /// 小窓を出している間のキー（処理したら true）
    pub(super) fn capf_key(&mut self, id: u32, ev: KeyEv) -> bool {
        let v = &self.views[&id];
        let Some(pop) = v.popup.as_ref().filter(|p| p.buf == v.buf) else { return false };
        let n = pop.shown.len();
        let rows = self.capf_rows(id);
        let delta: isize = match ev {
            KeyEv { key: Key::Char('n'), ctrl: true, alt: false }
            | KeyEv { key: Key::Down, ctrl: false, alt: false } => 1,
            KeyEv { key: Key::Char('p'), ctrl: true, alt: false } | KeyEv { key: Key::Up, ctrl: false, alt: false } => {
                -1
            }
            KeyEv { key: Key::PageDown, ctrl: false, alt: false }
            | KeyEv { key: Key::Char('v'), ctrl: true, alt: false } => rows as isize,
            KeyEv { key: Key::PageUp, ctrl: false, alt: false }
            | KeyEv { key: Key::Char('v'), ctrl: false, alt: true } => -(rows as isize),
            KeyEv { key: Key::Tab | Key::Enter, ctrl: false, alt: false } => {
                self.run_with(id, Cmd::CompletionAccept, None);
                return true;
            }
            KeyEv { key: Key::Char('g'), ctrl: true, alt: false } => {
                self.capf_close(id);
                self.echo(id, tr!("Quit (completion)"));
                return true;
            }
            _ => return false,
        };
        let pop = self.views.get_mut(&id).expect("ある").popup.as_mut().expect("上で確かめた");
        pop.sel = (pop.sel as isize + delta).clamp(0, n as isize - 1) as usize;
        if pop.sel < pop.scroll {
            pop.scroll = pop.sel;
        } else if pop.sel >= pop.scroll + rows {
            pop.scroll = pop.sel + 1 - rows;
        }
        true
    }

    /// 小窓の行の数（候補の数と設定の上限の小さい方）
    pub(super) fn capf_rows(&self, id: u32) -> usize {
        let v = &self.views[&id];
        v.popup.as_ref().map_or(0, |p| p.shown.len().min(v.settings.completion_rows).max(1))
    }

    /// コマンドの後で: 打った文字で絞り込む、頼む時刻を決める、関係の無いコマンドなら閉じる
    pub(super) fn capf_after_command(&mut self, id: u32, cmd: Cmd, ch: Option<char>, changed: bool) {
        if matches!(cmd, Cmd::CompletionAccept | Cmd::CompletionAtPoint) {
            return;
        }
        let Some(v) = self.views.get(&id) else { return };
        let b = v.buf;
        let open = v.popup.as_ref().is_some_and(|p| p.buf == b);
        let typed = if cmd == Cmd::SelfInsert && changed { ch } else { None };
        let is_word = self.word_char(b);
        let steel = self.steel_names_on(b).then(Vec::new);
        let triggers = self.capf_server(b).map(|(_, t)| t.to_vec()).or(steel);
        let Some(triggers) = triggers else {
            if open || v.comp_at.is_some() || v.comp_req.is_some() {
                self.capf_close(id);
            }
            return;
        };
        let now = Instant::now();
        // サーバーが決めた文字を打った
        if let Some(c) = typed.filter(|c| triggers.iter().any(|t| t.ends_with(*c)) && !is_word(*c)) {
            self.views.get_mut(&id).expect("ある").popup = None;
            if self.local(id).completion_auto {
                self.views.get_mut(&id).expect("ある").comp_at = Some((now, Trigger::Char(c)));
            }
            return;
        }
        let word = typed.is_some_and(is_word);
        if open && (word || (cmd == Cmd::DeleteBackwardChar && changed)) && self.capf_refilter(id) {
            if word && self.views[&id].popup.as_ref().is_some_and(|p| p.incomplete) {
                self.views.get_mut(&id).expect("ある").comp_at = Some((now, Trigger::Incomplete));
            }
            return;
        }
        if word && self.local(id).completion_auto {
            // 小窓を出していない（絞り込んで候補が無くなった）ときは、止まってから頼む
            let p = self.point(id);
            let len = self.buf(id).slice(self.word_start(id, p)..p).chars().count();
            if len >= self.local(id).completion_auto_prefix {
                let delay = Duration::from_millis(self.local(id).completion_auto_delay_ms);
                let v = self.views.get_mut(&id).expect("ある");
                v.popup = None;
                v.comp_at = Some((now + delay, Trigger::Auto));
                return;
            }
        }
        // 補完と関係の無いコマンド（打った文字も、短い単語なら）
        let v = &self.views[&id];
        if v.popup.is_some() || v.comp_at.is_some() || v.comp_req.is_some() {
            self.capf_close(id);
        }
    }

    /// 頼む時刻が来たら頼む。次に頼む時刻を返す
    pub fn completion_tick(&mut self, now: Instant) -> Option<Instant> {
        let due: Vec<(u32, Trigger)> = self
            .views
            .iter()
            .filter_map(|(id, v)| v.comp_at.filter(|(t, _)| *t <= now).map(|(_, tr)| (*id, tr)))
            .collect();
        for (id, tr) in due {
            self.views.get_mut(&id).expect("ある").comp_at = None;
            self.capf_request(id, tr);
        }
        self.views.values().filter_map(|v| v.comp_at.map(|(t, _)| t)).min()
    }

    /// 小窓の描画（出していなければ None）。`room` は小窓に使える幅
    pub(super) fn capf_view(&self, id: u32, room: usize, max_rows: usize, mt: Metrics) -> Option<PopupView> {
        let v = &self.views[&id];
        let pop = v.popup.as_ref().filter(|p| p.buf == v.buf)?;
        let query = self.capf_query(id)?;
        let rows = self.capf_rows(id).min(max_rows);
        if rows == 0 || room < 8 {
            return None;
        }
        // 選んでいる候補が見えるように
        let mut top = pop.scroll.min(pop.shown.len().saturating_sub(rows));
        if pop.sel >= top + rows {
            top = pop.sel + 1 - rows;
        }
        let range = top..(top + rows).min(pop.shown.len());
        let label = |i: usize| {
            let it = &pop.items[pop.shown[i].0];
            format!("{}{}", it.label, it.label_detail)
        };
        let label_len = |i: usize| pop.items[pop.shown[i].0].label.len();
        let annot = |i: usize| {
            let it = &pop.items[pop.shown[i].0];
            match (it.annot.is_empty(), kind_name(it.kind)) {
                (_, "") => it.annot.clone(),
                (true, k) => k.to_string(),
                (false, k) => format!("{}  {k}", it.annot),
            }
        };
        let scrollbar = pop.shown.len() > rows;
        // 幅: 前後に 1 桁空け、ラベルと説明の間に 2 桁空ける。スクロールバーに 1 桁
        let lw = range.clone().map(|i| width_of(&label(i), mt)).max().unwrap_or(0).min(50);
        let aw = range.clone().map(|i| width_of(&annot(i), mt)).max().unwrap_or(0).min(40);
        let fixed = 2 + usize::from(scrollbar);
        let avail = room.saturating_sub(fixed);
        let (lw, aw) = if lw + if aw > 0 { aw + 2 } else { 0 } <= avail {
            (lw, aw)
        } else {
            // 説明を先に削る
            let lw = lw.min(avail);
            let rest = avail - lw;
            (lw, if rest >= 6 { rest - 2 } else { 0 })
        };
        let width = fixed + lw + if aw > 0 { aw + 2 } else { 0 };
        let (thumb_start, thumb_len) = if scrollbar {
            let n = pop.shown.len();
            let len = (rows * rows).div_ceil(n).max(1);
            let start = (top * rows / n).min(rows - len);
            (start, len)
        } else {
            (0, 0)
        };
        let mut out = Vec::with_capacity(rows);
        for (r, i) in range.enumerate() {
            let selected = i == pop.sel;
            let (base, hit, dim) = if selected {
                (style::POPUP_SELECTED, style::POPUP_SELECTED_MATCH, style::POPUP_SELECTED)
            } else {
                (style::POPUP, style::POPUP_MATCH, style::POPUP_ANNOT)
            };
            let mut row: Row = vec![Span::new(" ", base)];
            let text = clip(&label(i), lw, mt);
            // 一致した文字に色を付ける（ラベルの部分だけ）
            let ranges = &pop.shown[i].1;
            let mut last = 0;
            for rg in ranges.iter().filter(|rg| rg.end <= text.len()) {
                if rg.start > last {
                    row.push(Span::new(&text[last..rg.start], base));
                }
                row.push(Span::new(&text[rg.clone()], hit));
                last = rg.end;
            }
            // ラベルの後ろの説明（labelDetails.detail）は薄く
            let cut = label_len(i).clamp(last, text.len());
            let cut = (cut..=text.len()).find(|c| text.is_char_boundary(*c)).unwrap_or(text.len());
            row.push(Span::new(&text[last..cut], base));
            row.push(Span::new(&text[cut..], dim));
            let pad = lw - width_of(&text, mt);
            if aw > 0 {
                let a = clip(&annot(i), aw, mt);
                let gap = 2 + pad + aw - width_of(&a, mt);
                row.push(Span::new(" ".repeat(gap), base));
                row.push(Span::new(a, dim));
            } else {
                row.push(Span::new(" ".repeat(pad), base));
            }
            row.push(Span::new(" ", base));
            if scrollbar {
                let on = (thumb_start..thumb_start + thumb_len).contains(&r);
                row.push(Span::new(" ", if on { style::POPUP_SELECTED } else { style::POPUP }));
            }
            row.retain(|s| !s.text.is_empty());
            out.push(row);
        }
        Some(PopupView { rows: out, width, query_width: width_of(&query, mt), top })
    }
}

impl Request {
    /// 頼んだ位置の前の単語の始まり（スナップショットの位置）
    fn snap_word_start(&self, is_word: fn(char) -> bool) -> usize {
        let line = self.snap.line_of(self.point);
        let ls = self.snap.line_start(line);
        let before = self.snap.slice(ls..self.point);
        let n: usize = before.chars().rev().take_while(|c| is_word(*c)).map(char::len_utf8).sum();
        self.point - n
    }
}

#[cfg(test)]
#[allow(clippy::single_range_in_vec_init)]
mod tests {
    use super::*;

    #[test]
    fn 文字がその順に現れる候補に絞る() {
        assert_eq!(flex("pu", "push"), Some((0, vec![0..2])));
        assert_eq!(flex("Pu", "push"), Some((1, vec![0..2])));
        assert_eq!(flex("ps", "push_str"), Some((2, vec![0..1, 2..3])));
        assert_eq!(flex("us", "push"), None, "最初の文字は先頭と同じ");
        assert_eq!(flex("pushx", "push"), None);
        assert_eq!(flex("", "push"), Some((0, vec![])));
        assert_eq!(flex("にほ", "日本語にほんご"), None);
        assert_eq!(flex("にご", "にほんご"), Some((2, vec![0..3, 9..12])));
    }

    #[test]
    fn 返事の候補を読む() {
        let mut b = syake_buffer::Buffer::from_text("let x = vec.pu\n");
        let snap = b.snapshot();
        let r = json!({ "isIncomplete": true, "items": [
            { "label": "push", "kind": 2, "labelDetails": { "detail": "(…)", "description": "fn(&mut self, T)" },
              "insertTextFormat": 2,
              "textEdit": { "range": { "start": { "line": 0, "character": 12 }, "end": { "line": 0, "character": 14 } },
                            "newText": "push(${1:value})$0" },
              "additionalTextEdits": [{ "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 0 } },
                                        "newText": "use std::vec;\n" }] },
            { "label": "pop", "detail": "fn(&mut self) -> Option<T>\n2 行目", "sortText": "a" }
        ]});
        let (items, incomplete) = parse_items(&r, &snap, true);
        assert!(incomplete);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].edit, Some(12..14));
        assert!(items[0].snippet);
        assert_eq!(items[0].annot, "fn(&mut self, T)");
        assert_eq!(items[0].label_detail, "(…)");
        assert_eq!(items[0].extra, [(0..0, "use std::vec;\n".to_string())]);
        assert_eq!(items[1].annot, "fn(&mut self) -> Option<T>");
        assert_eq!(items[1].new_text, "pop");
        assert_eq!(items[1].sort, "a");
        // 配列だけの返事
        let (items, incomplete) = parse_items(&json!([{ "label": "a" }]), &snap, true);
        assert_eq!((items.len(), incomplete), (1, false));
        let (items, _) = parse_items(&Value::Null, &snap, true);
        assert!(items.is_empty());
    }
}
