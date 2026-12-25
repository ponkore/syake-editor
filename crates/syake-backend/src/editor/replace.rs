//! 尋ねながら置き換える（M-%。emacs の query-replace。docs/concept-r4.md §5-1）。
//!
//! - ミニバッファで、置き換える文字列と、置き換えた後の文字列を読む。何も打たずに RET なら、前回の組を使う
//! - リージョンがあればその中だけ、無ければポイントから末尾までを置き換える
//! - 一致ごとに尋ねる: `y` / `SPC` で置き換えて次へ、`n` / `DEL` で飛ばして次へ、`!` で残りをすべて置き換える、
//!   `.` で置き換えて終える、`q` / `RET` で終える、`?` でキーの説明。ほかのキーは置き換えを終え、そのキーを実行する。
//!   C-g でも終える（置き換えたものは残す）
//! - 大文字と小文字: インクリメンタルサーチと同じ（設定の `search.case_fold`。既定は、大文字を打てば区別する）。
//!   区別しないときは、置き換えた後の文字列が小文字だけなら、一致の形に合わせる（すべて大文字なら大文字に、
//!   先頭が大文字なら先頭を大文字に。emacs の case-replace と同じ）
//! - 置き換えた全体を、1 回の undo で戻せる（emacs は 1 つずつ戻す）
//! - 終えたら、始めた位置にマークを置き、置き換えた数を知らせる
//! - C-M-%: 正規表現で置き換える（emacs の query-replace-regexp）。置き換えた後の文字列では、`\&` が一致全体、
//!   `\1`〜`\9` がその番号の括弧、`\\` が `\` になる。長さ 0 の一致（`^` など）も置き換え、その後は 1 文字進めて探す。
//!   前回の組と履歴は、文字列と正規表現で分ける

use std::ops::Range;
use syake_i18n::tr;

use syake_buffer::{Bias, Version};
use syake_protocol::msg::{Key, KeyEv};

use super::Editor;
use super::minibuf::Read;
use super::search::{Pattern, smart_fold, smart_fold_regex};

/// 置き換えの途中の状態
pub struct Replace {
    buf: u32,
    version: Version,
    from: String,
    to: String,
    fold: bool,
    /// 正規表現で置き換える（C-M-%）
    regex: bool,
    /// いま尋ねている一致
    cur: Range<usize>,
    /// ここまで（リージョンの終わり。無ければバッファの末尾まで）
    end: Option<usize>,
    /// 始めた位置（終えたらマークを置く）
    start: usize,
    count: usize,
}

impl Replace {
    /// エコー領域に出す問い
    pub fn prompt(&self) -> String {
        let (from, to) = (&self.from, &self.to);
        if self.regex {
            tr!("Replace regexp {from} with {to}? (y / n / ! / . / q / ?)", from, to)
        } else {
            tr!("Replace {from} with {to}? (y / n / ! / . / q / ?)", from, to)
        }
    }

    /// 探すもの（正規表現は、始めるときに確かめてある）
    fn pattern(&self) -> Pattern {
        if self.regex {
            Pattern::regex(&self.from, self.fold).unwrap_or_else(|_| Pattern::new(&self.from, self.fold))
        } else {
            Pattern::new(&self.from, self.fold)
        }
    }

    /// 描画に使う: いまの一致と、見えている範囲の一致を探すための文字列
    pub fn highlight(&self) -> (Option<Range<usize>>, Option<Pattern>) {
        let lazy = (self.regex || !self.from.contains('\n')).then(|| self.pattern());
        (Some(self.cur.clone()), lazy)
    }
}

/// 置き換えた後の文字列を、一致の大文字と小文字に合わせる（区別しないとき、置き換えた後の文字列が小文字だけなら）
pub(super) fn match_case(matched: &str, to: &str, fold: bool) -> String {
    if !fold || to.chars().any(char::is_uppercase) {
        return to.to_string();
    }
    let letters: Vec<char> = matched.chars().filter(|c| c.is_alphabetic()).collect();
    if letters.len() >= 2 && letters.iter().all(|c| c.is_uppercase()) {
        return to.to_uppercase();
    }
    match matched.chars().find(|c| c.is_alphabetic()) {
        Some(c) if c.is_uppercase() => {
            let mut it = to.chars();
            it.next().map_or_else(String::new, |f| f.to_uppercase().collect::<String>() + it.as_str())
        }
        _ => to.to_string(),
    }
}

impl Editor {
    /// M-%（`regex` なら C-M-%）: 置き換える文字列を読む
    pub(super) fn query_replace(&mut self, id: u32, regex: bool) {
        let what = if regex { tr!("Query replace regexp") } else { tr!("Query replace") };
        let prompt = match &self.replace_last[regex as usize] {
            Some((from, to)) => tr!("{what} (default {from} → {to}): ", what, from, to),
            None => format!("{what}: "),
        };
        self.read(id, prompt, "", None, Read::ReplaceFrom(regex));
    }

    /// 置き換える文字列を読んだ。置き換えた後の文字列を読む（空なら、前回の組ですぐに始める）
    pub(super) fn replace_from_read(&mut self, id: u32, from: String, regex: bool) {
        if from.is_empty() {
            match self.replace_last[regex as usize].clone() {
                Some((f, t)) => self.replace_start(id, f, t, regex),
                None => self.echo(id, tr!("No string to replace")),
            }
            return;
        }
        if regex && let Err(e) = Pattern::regex(&from, true) {
            self.echo(id, tr!("Invalid regular expression: {error}", error = e));
            return;
        }
        let prompt = if regex {
            tr!("Query replace regexp {from} with: ", from)
        } else {
            tr!("Query replace {from} with: ", from)
        };
        self.read(id, prompt, "", None, Read::ReplaceTo(from, regex));
    }

    /// 置き換えを始める（リージョンがあればその中、無ければポイントから末尾まで）
    pub(super) fn replace_start(&mut self, id: u32, from: String, to: String, regex: bool) {
        if self.cur(id).read_only {
            let name = self.cur(id).name.clone();
            self.echo(id, tr!("{name} is read-only", name));
            return;
        }
        self.replace_last[regex as usize] = Some((from.clone(), to.clone()));
        let p = self.point(id);
        let region = (self.cur(id).mark_active && self.cur(id).mark_set).then(|| {
            let m = self.mark(id).expect("上で確かめた");
            m.min(p)..m.max(p)
        });
        let (from_pos, end) = match &region {
            Some(r) => (r.start, Some(r.end)),
            None => (p, None),
        };
        let fold = match self.global.case_fold.as_str() {
            "ignore" => true,
            "respect" => false,
            _ if regex => smart_fold_regex(&from),
            _ => smart_fold(&from),
        };
        if regex && let Err(e) = Pattern::regex(&from, fold) {
            self.echo(id, tr!("Invalid regular expression: {error}", error = e));
            return;
        }
        // 置き換え全体を 1 つの undo にする
        let b = self.views[&id].buf;
        self.typing = None;
        let e = self.bufs.get_mut(&b).expect("生きている");
        e.mark_active = false;
        e.buf.undo_boundary();
        e.buf.set_undo_point(p);
        let version = e.buf.version();
        let st = Replace { buf: b, version, from, to, fold, regex, cur: from_pos..from_pos, end, start: p, count: 0 };
        self.views.get_mut(&id).expect("ある").replace = Some(st);
        self.replace_next(id, from_pos);
    }

    /// バッファが変わっていれば（ほかのクライアントや外部の変更）、覚えている位置を動かす。続けられなければ終える
    pub(super) fn replace_sync(&mut self, id: u32) {
        let Some(v) = self.views.get_mut(&id) else { return };
        let Some(r) = &mut v.replace else { return };
        let Some(e) = self.bufs.get(&r.buf).filter(|_| r.buf == v.buf) else {
            v.replace = None;
            return;
        };
        let now = e.buf.version();
        if now == r.version {
            return;
        }
        let log = e.buf.log();
        let from = r.version;
        let ok = (|| {
            r.start = log.transform(r.start, Bias::Left, from)?;
            r.cur = log.transform_range(r.cur.clone(), from)?;
            if let Some(end) = r.end {
                r.end = Some(log.transform(end, Bias::Right, from)?);
            }
            Some(())
        })();
        r.version = now;
        if ok.is_none() {
            v.replace = None;
        }
    }

    /// `from` 以降の次の一致を尋ねる。無ければ終える
    fn replace_next(&mut self, id: u32, from: usize) {
        let r = self.views[&id].replace.as_ref().expect("ある");
        let b = &self.cur(id).buf;
        let found = r.pattern().search_forward(b, from).filter(|m| r.end.is_none_or(|e| m.end <= e));
        match found {
            Some(m) => {
                let end = m.end;
                self.views.get_mut(&id).and_then(|v| v.replace.as_mut()).expect("ある").cur = m;
                self.set_point(id, end);
            }
            None => self.replace_finish(id),
        }
    }

    /// いまの一致を置き換える。置き換えた後の末尾を返す
    fn replace_current(&mut self, id: u32) -> usize {
        let r = self.views[&id].replace.as_ref().expect("ある");
        let cur = r.cur.clone();
        let b = &self.cur(id).buf;
        let matched = b.slice(cur.clone());
        let to = r.pattern().expand(b, &cur, &r.to);
        let text = match_case(&matched, &to, r.fold);
        self.edit(id, cur.clone(), &text);
        // 自分の編集の分だけ、覚えている位置を動かす（いまの一致は置き換えたので、編集ログでは動かせない）
        let v = self.views.get_mut(&id).expect("ある");
        let r = v.replace.as_mut().expect("ある");
        let e = &self.bufs[&r.buf];
        let (log, from) = (e.buf.log(), r.version);
        r.start = log.transform(r.start, Bias::Left, from).unwrap_or(cur.start);
        // リージョンの終わりは、いつもいまの一致の後ろにある
        r.end = r.end.map(|end| end - cur.len() + text.len());
        r.cur = cur.start..cur.start + text.len();
        r.version = e.buf.version();
        r.count += 1;
        cur.start + text.len()
    }

    /// 次を探す位置（長さ 0 の一致の後ろは、1 文字進める。末尾なら None）
    fn replace_after(&self, id: u32, end: usize, empty: bool) -> Option<usize> {
        if !empty {
            return Some(end);
        }
        let b = &self.cur(id).buf;
        (end < b.len_bytes()).then(|| b.next_char(end))
    }

    /// いまの一致を置き換えて、次を尋ねる
    fn replace_and_next(&mut self, id: u32) {
        let empty = self.views[&id].replace.as_ref().expect("ある").cur.is_empty();
        let end = self.replace_current(id);
        match self.replace_after(id, end, empty) {
            Some(next) => self.replace_next(id, next),
            None => {
                self.set_point(id, end);
                self.replace_finish(id);
            }
        }
    }

    /// 終える: 始めた位置にマークを置き、置き換えた数を知らせる
    pub(super) fn replace_finish(&mut self, id: u32) {
        let Some(r) = self.views.get_mut(&id).and_then(|v| v.replace.take()) else { return };
        if self.point(id) != r.start {
            self.set_mark(id, r.start, false);
        }
        self.echo(id, tr!("Replaced {count} occurrences", count = r.count));
    }

    /// 置き換えの途中のキー。置き換えで扱わないキーなら false を返す（終えて、そのキーをふつうに扱う）
    pub(super) fn replace_key(&mut self, id: u32, ev: KeyEv) -> bool {
        self.replace_sync(id);
        if self.views.get(&id).is_none_or(|v| v.replace.is_none()) {
            return false;
        }
        self.views.get_mut(&id).expect("ある").echo.clear();
        let plain = !ev.ctrl && !ev.alt;
        match ev.key {
            Key::Char('y' | ' ') if plain => self.replace_and_next(id),
            Key::Char('n') | Key::Backspace if plain => {
                let cur = self.views[&id].replace.as_ref().expect("ある").cur.clone();
                match self.replace_after(id, cur.end, cur.is_empty()) {
                    Some(next) => self.replace_next(id, next),
                    None => self.replace_finish(id),
                }
            }
            Key::Char('!') if plain => {
                // 残りをすべて置き換える
                while self.views[&id].replace.is_some() {
                    self.replace_and_next(id);
                }
            }
            Key::Char('.') if plain => {
                let end = self.replace_current(id);
                self.set_point(id, end);
                self.replace_finish(id);
            }
            Key::Char('q') | Key::Enter if plain => self.replace_finish(id),
            Key::Char('?') if plain => {
                self.views.get_mut(&id).expect("ある").echo = tr!(
                    "y / SPC: replace and go on, n / DEL: skip, !: replace all the rest, .: replace and stop, q / RET: stop"
                );
            }
            _ => {
                self.replace_finish(id);
                return false;
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::match_case;

    #[test]
    fn 一致の大文字と小文字に合わせる() {
        assert_eq!(match_case("foo", "bar", true), "bar");
        assert_eq!(match_case("Foo", "bar", true), "Bar");
        assert_eq!(match_case("FOO", "bar", true), "BAR");
        assert_eq!(match_case("FOO", "bAr", true), "bAr", "置き換えた後の文字列に大文字があれば、そのまま");
        assert_eq!(match_case("Foo", "bar", false), "bar", "区別するときは、そのまま");
        assert_eq!(match_case("F", "bar", true), "Bar", "1 文字の大文字は先頭を大文字に");
        assert_eq!(match_case("日本", "にほん", true), "にほん");
    }
}
