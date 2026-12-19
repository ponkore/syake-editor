//! インクリメンタルサーチ（C-s / C-r。docs/concept-r4.md §5-1）。emacs の isearch に合わせる。
//!
//! - 文字を打つたびに探し、ポイントを一致したところへ動かす。前向きは一致の末尾、後ろ向きは先頭に置く
//! - C-s / C-r: 次（前）の一致へ。見つからなければ "Failing"、そこでもう一度押すと端から探し直す（"Wrapped"）。
//!   向きを変えたときは、まず同じ一致の反対の端へ動く（見つからない状態なら、いまの位置から新しい向きで探す）。
//!   何も打たずに押すと、前回の文字列で探す
//! - DEL: 1 つ前の状態に戻る。C-g: 見つからない部分があればそこを消し、無ければ検索をやめて元の位置に戻る
//! - RET: 検索を終える（始めた位置にマークを置く）。ほかのキーも検索を終え、そのキーのコマンドを実行する
//! - C-w: ポイントの後ろの単語（単語の文字でなければ 1 文字）を加える。C-y / M-y: kill ring の先頭を加える。
//!   C-j: 改行を加える。M-c: 大文字と小文字を区別するかを切り替える（既定は、大文字を打てば区別する）
//! - M-%: 検索の文字列を置き換える（[`super::replace`]）
//! - 見えている範囲の一致すべてに色を付ける（lazy highlight）
//! - ほかのクライアントや外部の変更でバッファが変わったら、覚えている位置を編集ログで動かす

use std::ops::Range;

use syake_buffer::{Bias, Version};
use syake_protocol::msg::{Key, KeyEv};

use super::Editor;
use super::search::{Pattern, smart_fold};

/// 検索の文字列の履歴に残す数（emacs の search-ring-max）
const RING_MAX: usize = 16;

#[derive(Clone, Debug)]
struct State {
    pat: String,
    forward: bool,
    /// いまの一致（見つからないときは、最後に見つかったもの）
    found: Option<Range<usize>>,
    failing: bool,
    wrapped: bool,
    point: usize,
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
}

impl Isearch {
    fn cur(&self) -> &State {
        self.stack.last().expect("空にしない")
    }

    fn fold(&self, pat: &str) -> bool {
        self.case_sensitive.map_or_else(|| smart_fold(pat), |s| !s)
    }

    /// エコー領域に出すプロンプトと、見つからない部分
    pub fn prompt(&self) -> (String, String, String) {
        let c = self.cur();
        let mut p = String::new();
        if c.failing {
            p.push_str("Failing ");
        }
        if c.wrapped {
            p.push_str("Wrapped ");
        }
        p.push_str("I-search");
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
        let lazy = (!c.pat.is_empty() && !c.pat.contains('\n')).then(|| Pattern::new(&c.pat, self.fold(&c.pat)));
        (c.found.clone(), lazy)
    }
}

impl Editor {
    /// C-s / C-r: 検索を始める
    pub(super) fn isearch_start(&mut self, id: u32, forward: bool) {
        let p = self.point(id);
        let v = self.views.get_mut(&id).expect("ある");
        let b = v.buf;
        let version = self.bufs[&b].buf.version();
        let st = State { pat: String::new(), forward, found: None, failing: false, wrapped: false, point: p };
        let case_sensitive = match self.global.case_fold.as_str() {
            "ignore" => Some(false),
            "respect" => Some(true),
            _ => None,
        };
        v.isearch = Some(Isearch { buf: b, version, start: p, stack: vec![st], case_sensitive });
        v.echo.clear();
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
            KeyEv { key: Key::Char('s'), ctrl: true, alt: false } => self.isearch_repeat(id, true),
            KeyEv { key: Key::Char('r'), ctrl: true, alt: false } => self.isearch_repeat(id, false),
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
            // M-%: 検索の文字列を置き換える（emacs の isearch-query-replace）
            KeyEv { key: Key::Char('%'), ctrl: false, alt: true } => {
                let c = self.views[&id].isearch.as_ref().expect("ある").cur().clone();
                let pat = c.pat;
                self.isearch_exit(id);
                // いまの一致の先頭から置き換える（emacs と同じ）
                if let Some(r) = c.found.filter(|_| !c.failing) {
                    self.set_point(id, r.start);
                }
                if pat.is_empty() {
                    self.query_replace(id);
                } else {
                    self.replace_from_read(id, pat);
                }
            }
            KeyEv { key: Key::Char('c'), ctrl: false, alt: true } => {
                let is = self.views.get_mut(&id).and_then(|v| v.isearch.as_mut()).expect("ある");
                let sensitive = !is.fold(&is.cur().pat);
                is.case_sensitive = Some(!sensitive);
                self.isearch_add(id, "");
                let msg = if sensitive {
                    "大文字と小文字を区別しない"
                } else {
                    "大文字と小文字を区別する"
                };
                self.views.get_mut(&id).expect("ある").echo = msg.into();
            }
            _ => {
                self.isearch_exit(id);
                return false;
            }
        }
        true
    }

    /// 文字列を加えて探す（空なら、いまの文字列で同じ位置から探し直す）
    fn isearch_add(&mut self, id: u32, s: &str) {
        let is = self.views[&id].isearch.as_ref().expect("ある");
        let c = is.cur().clone();
        let pat = c.pat.clone() + s;
        let p = Pattern::new(&pat, is.fold(&pat));
        // 見つからない文字列を延ばしても見つからない
        let found = if c.failing && !s.is_empty() {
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
        self.isearch_push(id, State { pat, ..c }, found);
    }

    /// C-s / C-r
    fn isearch_repeat(&mut self, id: u32, forward: bool) {
        let ring_last = self.search_ring.last().cloned();
        let is = self.views[&id].isearch.as_ref().expect("ある");
        let c = is.cur().clone();
        if c.forward != forward {
            // 向きを変える。見つからない状態なら、いまの位置から新しい向きで探す
            if c.failing {
                let p = Pattern::new(&c.pat, is.fold(&c.pat));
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
                None => self.views.get_mut(&id).expect("ある").echo = "前回の検索の文字列が無い".into(),
            }
            return;
        }
        let p = Pattern::new(&c.pat, is.fold(&c.pat));
        let b = &self.cur(id).buf;
        let (found, wrapped) = if c.failing {
            // 端から探し直す
            let f = if forward { p.search_forward(b, 0) } else { p.search_backward(b, b.len_bytes(), None) };
            (f, true)
        } else {
            let f = match &c.found {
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
        let is = self.views.get_mut(&id).and_then(|v| v.isearch.as_mut()).expect("ある");
        is.stack.push(st);
        self.isearch_apply(id);
    }

    /// いまの状態のポイントにする
    fn isearch_apply(&mut self, id: u32) {
        let p = self.views[&id].isearch.as_ref().expect("ある").cur().point;
        self.set_point(id, p);
    }

    /// RET（とほかのキー）: 検索を終える。動いたなら、始めた位置にマークを置く
    fn isearch_exit(&mut self, id: u32) {
        let Some(is) = self.views.get_mut(&id).and_then(|v| v.isearch.take()) else { return };
        let pat = is.cur().pat.clone();
        if !pat.is_empty() {
            self.search_ring.retain(|s| *s != pat);
            self.search_ring.push(pat);
            if self.search_ring.len() > RING_MAX {
                self.search_ring.remove(0);
            }
        }
        if self.point(id) != is.start {
            self.set_mark(id, is.start, false);
            self.views.get_mut(&id).expect("ある").echo = "検索を始めた位置にマークを置いた".into();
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
