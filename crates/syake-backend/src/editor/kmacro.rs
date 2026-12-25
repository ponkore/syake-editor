//! キーボードマクロ（emacs の kmacro。docs/concept-r4.md §5-1、§10-6 の 2）。
//!
//! - `C-x (` で記録を始め、`C-x )` で終える。`C-x e` で最後のマクロを動かし（記録の途中なら、終えてから動かす）、
//!   続けて `e` を押すと、また動かす。数引数で回数を決める（`C-u 0 C-x e` はエラーになるまで）
//! - 記録するのはキーそのもの（ミニバッファの入力、インクリメンタルサーチ、数引数も）。動かすときは、同じキーを
//!   同じビューに順に送る。コマンドがエラーになれば、そこで止める
//! - `C-g` で記録をやめる（ミニバッファの中の C-g は、ミニバッファをやめるだけ）
//! - Steel から: `(last-kbd-macro)`（キーの表記。無ければ #f）、`(set-last-kbd-macro! "C-a C-k")`、
//!   `(execute-kbd-macro "C-a C-k" [回数])`、`(kbd-macro-recording?)`。名前を付けて残すのは、同梱の
//!   syake/kmacro の `M-x kmacro-name-last-macro`（init.scm に書く形を、そのまま入れる）
//! - 前に記録したマクロは、リング（emacs の kmacro-ring）に 8 つまで残す。回すのは同梱の syake/kmacro
//!   （`C-x C-k C-n` / `C-p` など）。Steel から `(kbd-macro-ring)`、`(set-kbd-macro-ring! '("C-a" …))`
//! - 記録を始めたら、拡張のフック `kmacro-start`（数引数か #f）を動かす（syake/kmacro がカウンタを戻す）

use syake_i18n::tr;
use syake_protocol::msg::{Key, KeyEv};

use super::Editor;
use super::keymap;

/// 入れ子で動かせる深さ（マクロの中で、マクロを動かす拡張のコマンドを呼ぶなど）
const MAX_DEPTH: usize = 8;
/// `C-u 0 C-x e`（エラーになるまで）の上限の回数
const MAX_REPEAT: usize = 10_000;
/// リングに残す数（emacs の kmacro-ring-max）
const RING_MAX: usize = 8;

/// キーボードマクロの状態（エディタに 1 つ。マクロはクライアントで共有する。emacs と同じく 1 つだけ）
#[derive(Default)]
pub(super) struct Kmacro {
    /// 最後に記録したマクロ
    pub last: Option<Vec<KeyEv>>,
    /// その前に記録したもの（新しい順）
    ring: Vec<Vec<KeyEv>>,
    /// 動かしている深さ（動かしている間は記録しない）
    playing: usize,
    /// 動かしている間に、コマンドがエラーになった
    failed: bool,
    /// 拡張から頼まれたもの（ビュー、キー、回数）。拡張を動かし終えてから動かす
    pending: Vec<(u32, Vec<KeyEv>, i64)>,
}

/// ビューごとの記録の状態
#[derive(Default)]
pub(super) struct KmacroRec {
    /// 記録している
    pub keys: Option<Vec<KeyEv>>,
    /// いまのキーの並び（コマンド 1 つ分）の始まり（`C-x )` を記録から除くため）
    start: usize,
    /// 直前に動かした（`e` で、もう一度動かす）
    repeat: bool,
}

impl Editor {
    /// キーを受けたとき（マクロを動かす `e` と、記録）。`e` で動かしたら true
    pub(super) fn kmacro_key(&mut self, id: u32, ev: KeyEv) -> bool {
        let v = self.views.get_mut(&id).expect("呼んだ側で確かめた");
        if std::mem::take(&mut v.kmacro.repeat) && ev == KeyEv::ch('e') && self.kmacro.playing == 0 {
            self.kmacro_call(id, 1);
            if let Some(v) = self.views.get_mut(&id) {
                v.kmacro.repeat = true;
            }
            return true;
        }
        if self.kmacro.playing > 0 {
            return false;
        }
        let v = self.views.get_mut(&id).expect("呼んだ側で確かめた");
        let Some(rec) = v.kmacro.keys.as_mut() else { return false };
        let at_start = v.mini.is_none()
            && v.keys.is_empty()
            && v.arg.is_none()
            && !v.meta
            && !v.quoted
            && v.isearch.is_none()
            && v.replace.is_none();
        // C-g（ミニバッファの外）は記録をやめる
        if at_start && ev == (KeyEv { key: Key::Char('g'), ctrl: true, alt: false }) {
            v.kmacro.keys = None;
            v.echo = tr!("Stopped recording the keyboard macro");
            return false;
        }
        if at_start {
            v.kmacro.start = rec.len();
        }
        rec.push(ev);
        false
    }

    /// コマンドがエラーになった（動かしているマクロを止める）
    pub(super) fn kmacro_error(&mut self) {
        if self.kmacro.playing > 0 {
            self.kmacro.failed = true;
        }
    }

    /// C-x (: 記録を始める
    pub(super) fn kmacro_start(&mut self, id: u32, arg: Option<i64>) -> Result<(), String> {
        if self.kmacro.playing > 0 {
            return Ok(());
        }
        let v = self.views.get_mut(&id).expect("ある");
        if v.kmacro.keys.is_some() {
            return Err(tr!("Already recording a keyboard macro (C-x ) ends it)"));
        }
        v.kmacro.keys = Some(Vec::new());
        v.kmacro.start = 0;
        let b = v.buf;
        self.echo(id, tr!("Recording a keyboard macro (C-x ) ends it)"));
        let arg = arg.map_or(steel::SteelVal::BoolV(false), |n| steel::SteelVal::IntV(n as isize));
        self.ext_hook(Some(id), b, "kmacro-start", vec![arg]);
        Ok(())
    }

    /// C-x ): 記録を終える（このコマンドのキーは除く）
    pub(super) fn kmacro_end(&mut self, id: u32) -> Result<(), String> {
        if self.kmacro.playing > 0 {
            return Ok(());
        }
        let v = self.views.get_mut(&id).expect("ある");
        let mut keys = v.kmacro.keys.take().ok_or_else(|| tr!("Not recording a keyboard macro (C-x ( starts it)"))?;
        keys.truncate(v.kmacro.start);
        if keys.is_empty() {
            return Err(tr!("No keys were recorded, so the previous macro is kept"));
        }
        let n = keys.len();
        if let Some(old) = self.kmacro.last.replace(keys) {
            self.kmacro.ring.insert(0, old);
            self.kmacro.ring.truncate(RING_MAX);
        }
        self.echo(id, tr!("Recorded a keyboard macro ({n} keys; C-x e runs it)", n));
        Ok(())
    }

    /// C-x e: 最後のマクロを動かす（記録の途中なら、終えてから）。続けて `e` で、また動かす
    pub(super) fn kmacro_end_and_call(&mut self, id: u32, count: i64) -> Result<(), String> {
        if self.kmacro.playing > 0 {
            return Ok(());
        }
        if self.views[&id].kmacro.keys.is_some() {
            self.kmacro_end(id)?;
        }
        if self.kmacro.last.is_none() {
            return Err(tr!("No keyboard macro (C-x ( records one)"));
        }
        self.kmacro_call(id, count);
        if let Some(v) = self.views.get_mut(&id) {
            v.kmacro.repeat = true;
            if v.echo.is_empty() {
                v.echo = tr!("Press e to run it again");
            }
        }
        Ok(())
    }

    fn kmacro_call(&mut self, id: u32, count: i64) {
        if let Some(keys) = self.kmacro.last.clone() {
            self.kmacro_play(id, &keys, count);
        }
    }

    /// キーの並びを `count` 回、ビュー `id` に送る（0 以下ならエラーになるまで）
    pub(super) fn kmacro_play(&mut self, id: u32, keys: &[KeyEv], count: i64) {
        if self.kmacro.playing >= MAX_DEPTH || keys.is_empty() {
            return;
        }
        self.kmacro.playing += 1;
        let outer_failed = std::mem::take(&mut self.kmacro.failed);
        let n = if count <= 0 { MAX_REPEAT } else { count as usize };
        'outer: for _ in 0..n {
            for ev in keys {
                if !self.views.contains_key(&id) {
                    break 'outer;
                }
                self.key(id, 0, ev);
                if self.kmacro.failed {
                    break 'outer;
                }
            }
        }
        let failed = std::mem::replace(&mut self.kmacro.failed, outer_failed);
        self.kmacro.playing -= 1;
        // 入れ子の中のエラーは、外のマクロも止める
        if failed && self.kmacro.playing > 0 {
            self.kmacro.failed = true;
        }
    }

    /// 拡張から頼まれたマクロを動かす（拡張を動かし終えた後に呼ぶ）
    pub(super) fn kmacro_flush(&mut self) {
        for (id, keys, count) in std::mem::take(&mut self.kmacro.pending) {
            self.kmacro_play(id, &keys, count);
        }
    }

    /// 拡張の `execute-kbd-macro`
    pub(super) fn kmacro_request(&mut self, id: u32, spec: &str, count: i64) -> Result<(), String> {
        let keys = keymap::parse_keys(spec)?;
        self.kmacro.pending.push((id, keys, count));
        Ok(())
    }

    /// 拡張の `last-kbd-macro`（キーの表記）
    pub(super) fn kmacro_last_spec(&self) -> Option<String> {
        self.kmacro.last.as_ref().map(|k| keymap::keys_name(k))
    }

    /// 拡張の `kbd-macro-ring`（新しい順のキーの表記）
    pub(super) fn kmacro_ring_specs(&self) -> Vec<String> {
        self.kmacro.ring.iter().map(|k| keymap::keys_name(k)).collect()
    }

    /// 拡張の `set-kbd-macro-ring!`（空のものは除く。多ければ切り詰める）
    pub(super) fn kmacro_set_ring(&mut self, specs: &[String]) -> Result<(), String> {
        let mut ring = specs.iter().map(|s| keymap::parse_keys(s)).collect::<Result<Vec<_>, _>>()?;
        ring.retain(|k| !k.is_empty());
        ring.truncate(RING_MAX);
        self.kmacro.ring = ring;
        Ok(())
    }

    /// 拡張の `set-last-kbd-macro!`
    pub(super) fn kmacro_set_last(&mut self, spec: &str) -> Result<(), String> {
        // 空ならマクロを無くす
        if spec.trim().is_empty() {
            self.kmacro.last = None;
            return Ok(());
        }
        let keys = keymap::parse_keys(spec)?;
        self.kmacro.last = (!keys.is_empty()).then_some(keys);
        Ok(())
    }
}
