//! 続けて打てるキーの一覧（emacs の which-key。設定の `which_key.enabled`。docs/concept-r4.md §5-2）。
//!
//! - `C-x` などを打って少し待つと、続くキーとコマンドの名前を、画面の下（エコー領域の上）に重ねる。次のキーを打てば
//!   消える。一覧は出すだけで、キーを受け取らない
//! - その先も続くキーは、まとまりの名前（組み込みのものか、拡張の `set-prefix-name!`）を `+` を付けて出す

use std::collections::HashSet;
use std::time::{Duration, Instant};

use syake_i18n::tr;
use syake_protocol::msg::{Key, KeyEv, Row, Span, style};

use super::Editor;
use super::keymap;
use super::render::{Metrics, clip, splice, width_of};

/// コマンドの名前の幅の上限（which-key-max-description-length と同じ）
const NAME_WIDTH: usize = 27;

/// 待っているところか、出しているところ
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WhichKey {
    Wait(Instant),
    Shown,
}

/// 続くキーの 1 つ
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct NextKey {
    pub key: String,
    /// コマンドの名前か、まとまりの名前
    pub name: String,
    /// この先も続く
    pub prefix: bool,
}

/// 組み込みのまとまりの名前
fn group_name(keys: &str) -> Option<String> {
    Some(match keys {
        "C-x *" => tr!("calculator"),
        "C-x 4" => tr!("other window"),
        "C-x RET" => tr!("coding system"),
        "C-x j" => tr!("brackets"),
        "C-x m" => tr!("multiple cursors"),
        "C-x p" => tr!("project"),
        "C-x r" => tr!("rectangle"),
        "C-x v" => tr!("version control"),
        "C-x x" => tr!("buffer"),
        "C-c T" => tr!("translation"),
        "C-h" => tr!("help"),
        "M-g" => tr!("go to"),
        _ => return None,
    })
}

/// 並びの順: 文字のキー（大文字は小文字の後）、名前のあるキー、C-、M-
fn order(k: &KeyEv) -> (bool, bool, bool, String, String) {
    let name = keymap::key_name(k);
    (k.alt, k.ctrl, !matches!(k.key, Key::Char(_)), name.to_lowercase(), name.chars().rev().collect())
}

impl Editor {
    /// 打ちかけの `typed` に続くキー（先に引く表のものを優先する）
    pub(super) fn next_keys(&self, b: u32, typed: &[KeyEv]) -> Vec<NextKey> {
        let mut seen = HashSet::new();
        let mut out: Vec<(KeyEv, NextKey)> = Vec::new();
        for (_, map) in self.active_keymaps(b) {
            // 1 つの表の中では、同じキーがコマンドにもまとまりにもなることは無い
            let mut here = HashSet::new();
            for (keys, cmd) in map.entries() {
                let Some(k) = keys.strip_prefix(typed).and_then(|r| r.first()).copied() else { continue };
                if seen.contains(&k) || !here.insert(k) {
                    continue;
                }
                let prefix = keys.len() > typed.len() + 1;
                let name = if prefix {
                    let full = keymap::keys_name(&keys[..=typed.len()]);
                    self.ext.prefix_names.get(&full).cloned().or_else(|| group_name(&full)).unwrap_or_default()
                } else {
                    cmd
                };
                out.push((k, NextKey { key: keymap::key_name(&k), name, prefix }));
            }
            seen.extend(here);
        }
        out.sort_by_cached_key(|(k, _)| order(k));
        out.into_iter().map(|x| x.1).collect()
    }

    /// プレフィックスのキーを打った（一覧を出す時刻を決める）
    pub(super) fn which_key_start(&mut self, id: u32) {
        let s = &self.global;
        let wait = s.which_key_enabled.then(|| Duration::from_millis(s.which_key_delay_ms));
        let v = self.views.get_mut(&id).expect("ある");
        v.which = wait.map(|d| WhichKey::Wait(Instant::now() + d));
    }

    /// 時刻になったら一覧を出す。次に出す時刻を返す
    pub fn which_key_tick(&mut self, now: Instant) -> Option<Instant> {
        let mut next = None;
        for v in self.views.values_mut() {
            match v.which {
                Some(_) if v.keys.is_empty() => v.which = None,
                Some(WhichKey::Wait(at)) if at <= now => v.which = Some(WhichKey::Shown),
                Some(WhichKey::Wait(at)) => next = Some(next.map_or(at, |n: Instant| n.min(at))),
                _ => {}
            }
        }
        next
    }

    /// 一覧を画面に重ねる（`bottom` はエコー領域の行）
    pub(super) fn which_key_overlay(&self, id: u32, out: &mut [Row], bottom: usize, mt: Metrics) {
        let v = &self.views[&id];
        if v.which != Some(WhichKey::Shown) || v.keys.is_empty() {
            return;
        }
        let cols = v.term.cols as usize;
        let keys = self.next_keys(v.buf, &v.keys);
        let name = |k: &NextKey| {
            let n =
                if k.prefix { format!("+{}", if k.name.is_empty() { "…" } else { &k.name }) } else { k.name.clone() };
            clip(&n, NAME_WIDTH, mt)
        };
        let kw = keys.iter().map(|k| width_of(&k.key, mt)).max().unwrap_or(0);
        let cw = (kw + 1 + keys.iter().map(|k| width_of(&name(k), mt)).max().unwrap_or(0)).min(cols.saturating_sub(2));
        // 縦に並べる。画面の半分まで
        let ncol = ((cols.saturating_sub(1)) / (cw + 2)).max(1);
        let nrow = keys.len().div_ceil(ncol).min((bottom / 2).max(1));
        if nrow == 0 || bottom < nrow {
            return;
        }
        let shown = (nrow * ncol).min(keys.len());
        let hidden = keys.len() - shown;
        for r in 0..nrow {
            let mut row: Row = vec![Span::new(" ", style::POPUP)];
            for c in 0..ncol {
                let i = c * nrow + r;
                let Some(k) = keys.get(i).filter(|_| i < shown) else { break };
                // 入りきらなければ、最後の所に残りの数を出す
                if hidden > 0 && i + 1 == shown {
                    row.push(Span::new(tr!("… {n} more (C-h b)", n = hidden + 1), style::POPUP_ANNOT));
                    break;
                }
                let n = name(k);
                let pad = " ".repeat(kw - width_of(&k.key, mt));
                row.push(Span::new(format!("{pad}{} ", k.key), style::POPUP_MATCH));
                let fill = " ".repeat((cw - kw - 1).saturating_sub(width_of(&n, mt)) + 2);
                row.push(Span::new(n + &fill, if k.prefix { style::POPUP_ANNOT } else { style::POPUP }));
            }
            let used: usize = row.iter().map(|s| width_of(&s.text, mt)).sum();
            row.push(Span::new(" ".repeat(cols.saturating_sub(used)), style::POPUP));
            splice(&mut out[bottom - nrow + r], 0, row, cols, mt);
        }
    }
}
