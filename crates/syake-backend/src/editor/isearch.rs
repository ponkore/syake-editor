//! インクリメンタルサーチ（C-s / C-r。docs/concept-r4.md §5-1）。emacs の isearch に合わせる。
//!
//! - 文字を打つたびに探し、ポイントを一致したところへ動かす。前向きは一致の末尾、後ろ向きは先頭に置く
//! - C-s / C-r: 次（前）の一致へ。見つからなければ "Failing"、そこでもう一度押すと端から探し直す（"Wrapped"）。
//!   向きを変えたときは、まず同じ一致の反対の端へ動く（見つからない状態なら、いまの位置から新しい向きで探す）。
//!   何も打たずに押すと、前回の文字列で探す
//! - DEL: 1 つ前の状態に戻る。C-g: 見つからない部分があればそこを消し、無ければ検索をやめて元の位置に戻る
//! - C-s で始めて何も打たずに C-r: 検索の文字列の履歴を並べて選ぶ（C-M-s で始めたなら、正規表現の履歴）。
//!   打った後や、C-r で始めたときは M-p。履歴は、ミニバッファの履歴と同じようにファイルに残す
//! - RET: 検索を終える（始めた位置にマークを置く）。ほかのキーも検索を終え、そのキーのコマンドを実行する
//! - C-w: ポイントの後ろの単語（単語の文字でなければ 1 文字）を加える。C-y / M-y: kill ring の先頭を加える。
//!   C-j: 改行を加える。M-c: 大文字と小文字を区別するかを切り替える（既定は、大文字を打てば区別する）
//! - M-%: 検索の文字列を置き換える（[`super::replace`]。正規表現で探しているなら、正規表現で置き換える）。C-M-% は
//!   いつも正規表現で置き換える
//! - C-M-s / C-M-r: 正規表現で探す（Rust の regex の書き方。[`super::search`]）。検索の中の M-r で、文字列と正規表現を
//!   切り替える。書きかけの正規表現（`(` だけなど）は、理由を知らせて、ポイントを動かさない。長さ 0 の一致（`^` など）で
//!   止まらないように、続けて探すときは 1 文字進めてから探す。検索の文字列の履歴は、文字列と正規表現で分ける
//! - 見えている範囲の一致すべてに色を付ける（lazy highlight）
//! - ほかのクライアントや外部の変更でバッファが変わったら、覚えている位置を編集ログで動かす

use std::ops::Range;
use syake_i18n::tr;

use std::collections::HashMap;

use syake_buffer::{Bias, Version};
use syake_protocol::msg::{Key, KeyEv};

use super::Editor;
use super::search::{Pattern, smart_fold, smart_fold_regex};

/// 検索の文字列の履歴の名前（文字列と、正規表現）
const HISTORY: [&str; 2] = ["search", "search-regexp"];
/// これより大きいバッファでは、一致の数を数えない（キーを打つたびに全体を探すので）
const LAZY_COUNT_MAX: usize = 8 << 20;

#[derive(Clone, Debug)]
struct State {
    pat: String,
    forward: bool,
    /// いまの一致（見つからないときは、最後に見つかったもの）
    found: Option<Range<usize>>,
    failing: bool,
    wrapped: bool,
    point: usize,
    /// 正規表現が書きかけなら、その理由
    invalid: Option<String>,
}

pub struct Isearch {
    buf: u32,
    version: Version,
    /// 検索を始めた位置
    start: usize,
    /// 打ったキーごとの状態（DEL で戻る）。最後が、いまの状態
    stack: Vec<State>,
    /// 大文字と小文字を区別するか（M-c か、設定の search.case_fold で決めたもの。None なら打った文字から決める）
    case_sensitive: Option<bool>,
    /// 正規表現で探す（C-M-s、C-M-r、M-r）
    regex: bool,
    /// 一致の数（いまの一致が何番目か、全部でいくつか。emacs の isearch-lazy-count。設定の search.lazy_count）
    count: Option<(usize, usize)>,
    /// ローマ字で日本語を探す（migemo。設定の search.migemo と M-m。正規表現で探すときは使わない）
    migemo: bool,
    /// 打った文字列 → migemo の正規表現（None なら文字列のまま探す）
    migemo_cache: HashMap<String, Option<String>>,
}

impl Isearch {
    fn cur(&self) -> &State {
        self.stack.last().expect("空にしない")
    }

    fn fold(&self, pat: &str) -> bool {
        let smart = if self.regex { smart_fold_regex(pat) } else { smart_fold(pat) };
        self.case_sensitive.map_or(smart, |s| !s)
    }

    /// 前向きに始めて、まだ何も打っていないか
    fn fresh(&self) -> bool {
        self.cur().pat.is_empty() && self.cur().forward
    }

    /// migemo で探しているか
    fn migemo_on(&self) -> bool {
        self.migemo && !self.regex
    }

    /// 探すもの（正規表現が書きかけなら、その理由）
    fn pattern(&self, pat: &str) -> Result<Pattern, String> {
        if let Some(Some(re)) = self.migemo_cache.get(pat).filter(|_| self.migemo_on()) {
            // ローマ字は大文字を区切りに使う（kanjiHenkan）ので、大文字があっても区別しない（M-c では区別する）
            let fold = self.case_sensitive.is_none_or(|s| !s);
            if let Ok(p) = Pattern::regex(re, fold) {
                return Ok(p);
            }
        }
        if self.regex { Pattern::regex(pat, self.fold(pat)) } else { Ok(Pattern::new(pat, self.fold(pat))) }
    }

    /// 書きかけの正規表現の知らせ（検索の文字列の後ろに出す）
    pub fn note(&self) -> Option<String> {
        self.cur().invalid.as_ref().map(|e| tr!("Incomplete regular expression: {error}", error = e))
    }

    /// エコー領域に出すプロンプトと、見つからない部分
    pub fn prompt(&self) -> (String, String, String) {
        let c = self.cur();
        let mut p = String::new();
        if let Some((i, n)) = self.count.filter(|_| !c.pat.is_empty()) {
            p.push_str(&format!("{i}/{n} "));
        }
        if c.failing {
            p.push_str("Failing ");
        }
        if c.wrapped {
            p.push_str("Wrapped ");
        }
        if self.migemo_on() {
            p.push_str("Migemo ");
        }
        p.push_str(if self.regex { "Regexp I-search" } else { "I-search" });
        if !c.forward {
            p.push_str(" backward");
        }
        p.push_str(": ");
        // 見つかった最も長い部分の後ろが、見つからない部分
        let ok = if c.failing {
            self.stack.iter().rev().find(|s| !s.failing && c.pat.starts_with(&s.pat)).map_or(0, |s| s.pat.len())
        } else {
            c.pat.len()
        };
        (p, c.pat[..ok].to_string(), c.pat[ok..].to_string())
    }

    /// 描画に使う: いまの一致と、見えている範囲の一致を探すための文字列
    pub fn highlight(&self) -> (Option<Range<usize>>, Option<Pattern>) {
        let c = self.cur();
        let lazy =
            (!c.pat.is_empty() && (self.regex || !c.pat.contains('\n'))).then(|| self.pattern(&c.pat).ok()).flatten();
        (c.found.clone(), lazy)
    }
}

impl Editor {
    /// C-s / C-r（`regex` なら C-M-s / C-M-r）: 検索を始める
    pub(super) fn isearch_start(&mut self, id: u32, forward: bool, regex: bool) {
        let p = self.point(id);
        let v = self.views.get_mut(&id).expect("ある");
        let b = v.buf;
        let version = self.bufs[&b].buf.version();
        let st =
            State { pat: String::new(), forward, found: None, failing: false, wrapped: false, point: p, invalid: None };
        let case_sensitive = match self.global.case_fold.as_str() {
            "ignore" => Some(false),
            "respect" => Some(true),
            _ => None,
        };
        let migemo = self.global.search_migemo;
        v.isearch = Some(Isearch {
            buf: b,
            version,
            start: p,
            stack: vec![st],
            case_sensitive,
            regex,
            count: None,
            migemo,
            migemo_cache: HashMap::new(),
        });
        v.echo.clear();
    }

    /// 検索を migemo で探すかどうかを決める（M-x isearch-forward-migemo など。始めたばかりの検索に使う）
    pub(super) fn isearch_set_migemo(&mut self, id: u32, on: bool) {
        if let Some(is) = self.views.get_mut(&id).and_then(|v| v.isearch.as_mut()) {
            is.migemo = on;
        }
    }

    /// バッファが変わっていれば、覚えている位置を動かす。続けられなければ検索を終える
    pub(super) fn isearch_sync(&mut self, id: u32) {
        let Some(v) = self.views.get_mut(&id) else { return };
        let Some(is) = &mut v.isearch else { return };
        let Some(e) = self.bufs.get(&is.buf).filter(|_| is.buf == v.buf) else {
            v.isearch = None;
            return;
        };
        let now = e.buf.version();
        if now == is.version {
            return;
        }
        let log = e.buf.log();
        let from = is.version;
        let ok = (|| {
            is.start = log.transform(is.start, Bias::Left, from)?;
            for s in &mut is.stack {
                s.point = log.transform(s.point, Bias::Left, from)?;
                s.found = s.found.clone().and_then(|r| log.transform_range(r, from));
            }
            Some(())
        })();
        is.version = now;
        if ok.is_none() {
            v.isearch = None;
        }
    }

    /// 検索中のキー。検索で扱わないキーなら false を返す（検索を終えて、そのキーをふつうに扱う）
    pub(super) fn isearch_key(&mut self, id: u32, ev: KeyEv) -> bool {
        self.isearch_sync(id);
        let Some(v) = self.views.get_mut(&id) else { return true };
        if v.isearch.is_none() {
            return false;
        }
        v.echo.clear();
        match ev {
            KeyEv { key: Key::Char(c), ctrl: false, alt: false } => self.isearch_add(id, c.encode_utf8(&mut [0; 4])),
            KeyEv { key: Key::Tab, ctrl: false, alt: false } => self.isearch_add(id, "\t"),
            KeyEv { key: Key::Char('j'), ctrl: true, alt: false } => self.isearch_add(id, "\n"),
            // C-M-s / C-M-r も同じ（正規表現の検索を始めたキーで続けられる）
            KeyEv { key: Key::Char('s'), ctrl: true, .. } => self.isearch_repeat(id, true),
            // C-s で始めてすぐの C-r: 履歴から選ぶ（向きを変えるだけなら C-M-r）
            KeyEv { key: Key::Char('r'), ctrl: true, alt: false } if v.isearch.as_ref().is_some_and(Isearch::fresh) => {
                self.isearch_history(id)
            }
            KeyEv { key: Key::Char('p'), ctrl: false, alt: true } => self.isearch_history(id),
            KeyEv { key: Key::Char('r'), ctrl: true, .. } => self.isearch_repeat(id, false),
            KeyEv { key: Key::Backspace, ctrl: false, alt: false } => {
                let is = self.views.get_mut(&id).and_then(|v| v.isearch.as_mut()).expect("ある");
                if is.stack.len() > 1 {
                    is.stack.pop();
                }
                self.isearch_apply(id);
            }
            KeyEv { key: Key::Char('g'), ctrl: true, alt: false } => self.isearch_quit(id),
            KeyEv { key: Key::Enter, ctrl: false, alt: false } => self.isearch_exit(id),
            KeyEv { key: Key::Char('w'), ctrl: true, alt: false } => {
                let is = self.views[&id].isearch.as_ref().expect("ある");
                let from = is.cur().found.as_ref().map_or(is.cur().point, |r| r.end);
                let b = &self.cur(id).buf;
                let to = match b.chars_from(from).next() {
                    Some((_, c)) if super::commands::word_class(c) != 0 => self.forward_word_from(id, from),
                    Some(_) => b.next_char(from),
                    None => from,
                };
                let s = b.slice(from..to);
                if !s.is_empty() {
                    self.isearch_add(id, &s);
                }
            }
            KeyEv { key: Key::Char('y'), ctrl: true, alt: false }
            | KeyEv { key: Key::Char('y'), ctrl: false, alt: true } => {
                if let Some(s) = self.kill_ring.first().cloned() {
                    self.isearch_add(id, &s);
                }
            }
            // M-%: 検索の文字列を置き換える（emacs の isearch-query-replace）。C-M-% は正規表現で
            KeyEv { key: Key::Char('%'), ctrl, alt: true } => {
                let is = self.views[&id].isearch.as_ref().expect("ある");
                let c = is.cur().clone();
                // migemo で探していれば、その正規表現で置き換える
                let mig = is.migemo_cache.get(&c.pat).cloned().flatten().filter(|_| is.migemo_on() && !ctrl);
                let regex = ctrl || is.regex || mig.is_some();
                let pat = mig.unwrap_or(c.pat.clone());
                self.isearch_exit(id);
                // いまの一致の先頭から置き換える（emacs と同じ）
                if let Some(r) = c.found.filter(|_| !c.failing) {
                    self.set_point(id, r.start);
                }
                if pat.is_empty() {
                    self.query_replace(id, regex);
                } else {
                    self.replace_from_read(id, pat, regex);
                }
            }
            // M-m: migemo（ローマ字で日本語を探す）を切り替える（emacs の migemo-isearch-toggle-migemo）
            KeyEv { key: Key::Char('m'), ctrl: false, alt: true } => {
                let is = self.views.get_mut(&id).and_then(|v| v.isearch.as_mut()).expect("ある");
                is.migemo = !is.migemo;
                let msg = match (is.migemo, is.regex) {
                    (true, true) => tr!(
                        "Turned on migemo (not used while searching by regular expression; M-r switches to plain text)"
                    ),
                    (true, false) => tr!("Searching with migemo (romaji also finds Japanese)"),
                    (false, _) => tr!("Turned off migemo"),
                };
                self.isearch_add(id, "");
                let v = self.views.get_mut(&id).expect("ある");
                if v.echo.is_empty() {
                    v.echo = msg;
                }
            }
            // M-r: 文字列と正規表現を切り替える（emacs の isearch-toggle-regexp）
            KeyEv { key: Key::Char('r'), ctrl: false, alt: true } => {
                let is = self.views.get_mut(&id).and_then(|v| v.isearch.as_mut()).expect("ある");
                is.regex = !is.regex;
                let msg =
                    if is.regex { tr!("Searching by regular expression") } else { tr!("Searching for plain text") };
                self.isearch_add(id, "");
                let v = self.views.get_mut(&id).expect("ある");
                if v.echo.is_empty() {
                    v.echo = msg;
                }
            }
            KeyEv { key: Key::Char('c'), ctrl: false, alt: true } => {
                let is = self.views.get_mut(&id).and_then(|v| v.isearch.as_mut()).expect("ある");
                let sensitive = !is.fold(&is.cur().pat);
                is.case_sensitive = Some(!sensitive);
                self.isearch_add(id, "");
                let msg = if sensitive { tr!("Case-insensitive") } else { tr!("Case-sensitive") };
                self.views.get_mut(&id).expect("ある").echo = msg;
            }
            _ => {
                self.isearch_exit(id);
                return false;
            }
        }
        true
    }

    /// migemo で探すなら、その文字列の正規表現を拡張に作ってもらう（覚えておく）。拡張がエラーになれば、
    /// この検索では migemo をやめて知らせる
    fn isearch_migemo_prepare(&mut self, id: u32, pat: &str) {
        let is = self.views[&id].isearch.as_ref().expect("ある");
        if !is.migemo_on() || pat.is_empty() || is.migemo_cache.contains_key(pat) {
            return;
        }
        let r = self.ext_migemo(id, pat);
        let is = self.views.get_mut(&id).and_then(|v| v.isearch.as_mut()).expect("ある");
        match r {
            Ok(re) => {
                is.migemo_cache.insert(pat.to_string(), re);
            }
            Err(e) => {
                is.migemo = false;
                let msg = tr!("Turned off migemo (searching for plain text): {error}", error = e);
                self.log_message(&msg);
                self.views.get_mut(&id).expect("ある").echo = msg;
            }
        }
    }

    /// 文字列を加えて探す（空なら、いまの文字列で同じ位置から探し直す）
    fn isearch_add(&mut self, id: u32, s: &str) {
        let pat = self.views[&id].isearch.as_ref().expect("ある").cur().pat.clone() + s;
        self.isearch_migemo_prepare(id, &pat);
        let is = self.views[&id].isearch.as_ref().expect("ある");
        let c = is.cur().clone();
        let p = match is.pattern(&pat) {
            Ok(p) => p,
            Err(e) => {
                // 書きかけの正規表現: ポイントを動かさずに、理由を知らせる
                let is = self.views.get_mut(&id).and_then(|v| v.isearch.as_mut()).expect("ある");
                is.stack.push(State { pat, invalid: Some(e), ..c });
                self.isearch_apply(id);
                return;
            }
        };
        // 見つからない文字列を延ばしても見つからない（正規表現は `a|` のように見つかることがある）
        let found = if c.failing && !s.is_empty() && !is.regex && !is.migemo_on() {
            None
        } else {
            let b = &self.cur(id).buf;
            let anchor = c.found.as_ref().map_or(c.point, |r| r.start);
            if c.forward {
                p.search_forward(b, anchor)
            } else if c.found.is_some() {
                p.search_backward(b, anchor, None)
            } else {
                p.search_backward(b, anchor, Some(anchor))
            }
        };
        self.isearch_push(id, State { pat, invalid: None, ..c }, found);
    }

    /// 検索の文字列の履歴を並べて選ぶ（打ってある文字列で絞り込む）
    fn isearch_history(&mut self, id: u32) {
        let is = self.views[&id].isearch.as_ref().expect("ある");
        let (key, pat) = (HISTORY[is.regex as usize], is.cur().pat.clone());
        self.history_open(id, key, pat);
    }

    /// 履歴から選んだ文字列で、始めた位置から探し直す
    pub(super) fn isearch_set(&mut self, id: u32, pat: &str) {
        self.isearch_sync(id);
        let Some(is) = self.views.get_mut(&id).and_then(|v| v.isearch.as_mut()) else { return };
        let forward = is.cur().forward;
        is.stack.truncate(1);
        is.stack[0].forward = forward;
        self.isearch_add(id, pat);
    }

    /// C-s / C-r
    fn isearch_repeat(&mut self, id: u32, forward: bool) {
        let regex = self.views[&id].isearch.as_ref().expect("ある").regex;
        self.load_history(HISTORY[regex as usize]);
        let is = self.views[&id].isearch.as_ref().expect("ある");
        let ring_last = self.history.get(HISTORY[regex as usize]).and_then(|h| h.last()).cloned();
        let c = is.cur().clone();
        if c.invalid.is_some() {
            return;
        }
        if c.forward != forward {
            // 向きを変える。見つからない状態なら、いまの位置から新しい向きで探す
            if c.failing {
                let Ok(p) = is.pattern(&c.pat) else { return };
                let b = &self.cur(id).buf;
                let found =
                    if forward { p.search_forward(b, c.point) } else { p.search_backward(b, c.point, Some(c.point)) };
                self.isearch_push(id, State { forward, wrapped: false, ..c }, found);
                return;
            }
            // 一致があれば、その反対の端へ動くだけ
            let point = match &c.found {
                Some(r) if !c.failing => {
                    if forward {
                        r.end
                    } else {
                        r.start
                    }
                }
                _ => c.point,
            };
            let st = State { forward, point, ..c };
            let is = self.views.get_mut(&id).and_then(|v| v.isearch.as_mut()).expect("ある");
            is.stack.push(st);
            self.isearch_apply(id);
            return;
        }
        if c.pat.is_empty() {
            // 前回の文字列で探す
            match ring_last {
                Some(s) => self.isearch_add(id, &s),
                None => self.views.get_mut(&id).expect("ある").echo = tr!("No previous search string"),
            }
            return;
        }
        let Ok(p) = is.pattern(&c.pat) else { return };
        let b = &self.cur(id).buf;
        let (found, wrapped) = if c.failing {
            // 端から探し直す
            let f = if forward { p.search_forward(b, 0) } else { p.search_backward(b, b.len_bytes(), None) };
            (f, true)
        } else {
            let f = match &c.found {
                // 長さ 0 の一致（`^` など）からは、1 文字進めてから探す
                Some(r) if forward && r.is_empty() && r.end < b.len_bytes() => p.search_forward(b, b.next_char(r.end)),
                Some(r) if forward && r.is_empty() => None,
                Some(r) if forward => p.search_forward(b, r.end),
                Some(r) if r.start == 0 => None,
                Some(r) => p.search_backward(b, b.prev_char(r.start), None),
                None if forward => p.search_forward(b, c.point),
                None => p.search_backward(b, c.point, Some(c.point)),
            };
            (f, c.wrapped)
        };
        self.isearch_push(id, State { wrapped, ..c }, found);
    }

    /// 探した結果を新しい状態として積み、ポイントを動かす
    fn isearch_push(&mut self, id: u32, mut st: State, found: Option<Range<usize>>) {
        match found {
            Some(r) => {
                st.point = if st.forward { r.end } else { r.start };
                st.found = Some(r);
                st.failing = false;
            }
            None => st.failing = !st.pat.is_empty(),
        }
        // 見つからなければ、動かしているキーボードマクロを止める（emacs と同じ）
        if st.failing {
            self.kmacro_error();
        }
        let is = self.views.get_mut(&id).and_then(|v| v.isearch.as_mut()).expect("ある");
        is.stack.push(st);
        self.isearch_apply(id);
    }

    /// いまの状態のポイントにする
    fn isearch_apply(&mut self, id: u32) {
        let p = self.views[&id].isearch.as_ref().expect("ある").cur().point;
        self.set_point(id, p);
        self.isearch_count(id);
    }

    /// 一致の数を数え直す（設定の search.lazy_count。大きいバッファでは数えない）
    fn isearch_count(&mut self, id: u32) {
        let v = &self.views[&id];
        let is = v.isearch.as_ref().expect("ある");
        let b = &self.bufs[&v.buf].buf;
        let (pat, found) = (is.highlight().1, is.cur().found.clone().filter(|_| !is.cur().failing));
        let count = match pat {
            Some(pat) if self.global.search_lazy_count && b.len_bytes() <= LAZY_COUNT_MAX => {
                let text = b.text();
                let mut total = 0;
                let mut at = 0;
                for r in pat.find_all_in(&text) {
                    total += 1;
                    if found.as_ref().is_some_and(|f| r.start <= f.start) {
                        at = total;
                    }
                }
                Some((at, total))
            }
            _ => None,
        };
        self.views.get_mut(&id).and_then(|v| v.isearch.as_mut()).expect("ある").count = count;
    }

    /// RET（とほかのキー）: 検索を終える。動いたなら、始めた位置にマークを置く
    pub(super) fn isearch_exit(&mut self, id: u32) {
        let Some(is) = self.views.get_mut(&id).and_then(|v| v.isearch.take()) else { return };
        let pat = is.cur().pat.clone();
        if !pat.is_empty() {
            let key = HISTORY[is.regex as usize];
            self.load_history(key);
            self.push_history(key, &pat);
        }
        if self.point(id) != is.start {
            self.set_mark(id, is.start, false);
            self.views.get_mut(&id).expect("ある").echo = tr!("Mark set where the search started");
        }
    }

    /// C-g: 見つからない部分を消す。無ければ検索をやめ、始めた位置に戻る
    fn isearch_quit(&mut self, id: u32) {
        let is = self.views.get_mut(&id).and_then(|v| v.isearch.as_mut()).expect("ある");
        if is.cur().failing {
            while is.stack.len() > 1 && is.cur().failing {
                is.stack.pop();
            }
            self.isearch_apply(id);
            return;
        }
        let start = is.start;
        self.views.get_mut(&id).expect("ある").isearch = None;
        self.set_point(id, start);
        self.echo(id, "Quit");
    }
}
