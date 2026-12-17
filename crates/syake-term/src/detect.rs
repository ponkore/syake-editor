//! どの端末の中にいるかを環境変数で判定する（構想書 §5-5）。
//!
//! 入れ子（WezTerm の中の tmux など）では内側を優先する。内側の判定には
//! TERM_PROGRAM を使う。tmux、WezTerm、Rex はどれも自分の名前を設定し、
//! 内側の端末が外側の値を上書きするため。TERM_PROGRAM が使えないときは、
//! マルチプレクサ（tmux）を先にする。外側の変数が残っていることがあるので、
//! 使う側は一覧で自分のペインがあるかを確かめる。

use crate::adapter::TermAdapter;
use crate::{Env, rex, tmux, wezterm};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    WezTerm,
    Tmux,
    Rex,
}

impl Kind {
    pub fn parse(s: &str) -> Option<Kind> {
        match s.to_ascii_lowercase().as_str() {
            "wezterm" => Some(Kind::WezTerm),
            "tmux" => Some(Kind::Tmux),
            "rex" => Some(Kind::Rex),
            _ => None,
        }
    }

    /// 記憶に使う名前（[`Kind::parse`] で戻せる）
    pub fn id(self) -> &'static str {
        match self {
            Kind::WezTerm => "wezterm",
            Kind::Tmux => "tmux",
            Kind::Rex => "rex",
        }
    }

    /// 利用者に見せる名前
    pub fn label(self) -> &'static str {
        match self {
            Kind::WezTerm => "WezTerm",
            Kind::Tmux => "tmux",
            Kind::Rex => "Rex",
        }
    }

    fn pane_var(self) -> &'static str {
        match self {
            Kind::WezTerm => "WEZTERM_PANE",
            Kind::Tmux => "TMUX_PANE",
            Kind::Rex => "REX_BLOCK",
        }
    }

    /// 端末の実体（GUI やサーバー）を表す環境変数。端末を起動し直すとペインの ID が使い回されることがあるので、
    /// 記憶したペインは、この値が同じときだけ使う。WezTerm と tmux の値にはプロセス ID が入っている
    fn instance_var(self) -> &'static str {
        match self {
            Kind::WezTerm => "WEZTERM_UNIX_SOCKET",
            Kind::Tmux => "TMUX",
            Kind::Rex => "REX_SERVER",
        }
    }

    pub fn make(self, env: &Env) -> Box<dyn TermAdapter> {
        match self {
            Kind::WezTerm => Box::new(wezterm::WezTerm::new(env)),
            Kind::Tmux => Box::new(tmux::Tmux::new(env)),
            Kind::Rex => Box::new(rex::Rex::new(env)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub kind: Kind,
    /// 自分のペイン
    pub pane: String,
    /// 端末の実体（[`Kind`] の `instance_var` の値。無ければ空）
    pub instance: String,
}

/// 好ましい順に並べた候補。ふつうは先頭を使う。
pub fn candidates(env: &Env) -> Vec<Candidate> {
    let get = |k: &str| env.get(k).filter(|v| !v.is_empty()).cloned();
    let mut out: Vec<Candidate> = Vec::new();
    let inner = get("TERM_PROGRAM").and_then(|t| Kind::parse(&t));
    let mut order = vec![Kind::Tmux, Kind::Rex, Kind::WezTerm];
    if let Some(k) = inner {
        order.retain(|x| *x != k);
        order.insert(0, k);
    }
    for kind in order {
        // tmux は TMUX（ソケット）も無いと操作できない
        if kind == Kind::Tmux && get("TMUX").is_none() {
            continue;
        }
        if let Some(pane) = get(kind.pane_var()) {
            out.push(Candidate { kind, pane, instance: get(kind.instance_var()).unwrap_or_default() });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> Env {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    fn kinds(e: &Env) -> Vec<Kind> {
        candidates(e).iter().map(|c| c.kind).collect()
    }

    #[test]
    fn wezterm_の中の_tmux_では_tmux_を先にする() {
        let e = env(&[
            ("TERM_PROGRAM", "tmux"),
            ("TMUX", "/tmp/tmux-501/default,1,0"),
            ("TMUX_PANE", "%3"),
            ("WEZTERM_PANE", "7"),
        ]);
        assert_eq!(kinds(&e), [Kind::Tmux, Kind::WezTerm]);
        let c = &candidates(&e)[0];
        assert_eq!((c.pane.as_str(), c.instance.as_str()), ("%3", "/tmp/tmux-501/default,1,0"));
    }

    #[test]
    fn tmux_が無ければ_tmux_pane_が残っていても候補にしない() {
        let e = env(&[("TERM_PROGRAM", "WezTerm"), ("TMUX_PANE", "%1"), ("WEZTERM_PANE", "2")]);
        assert_eq!(kinds(&e), [Kind::WezTerm]);
    }

    #[test]
    fn term_program_が無ければマルチプレクサを先にする() {
        let e = env(&[("TMUX", "x"), ("TMUX_PANE", "%1"), ("WEZTERM_PANE", "2"), ("REX_BLOCK", "block:a")]);
        assert_eq!(kinds(&e), [Kind::Tmux, Kind::Rex, Kind::WezTerm]);
        assert_eq!(kinds(&env(&[("TERM_PROGRAM", "rex"), ("REX_BLOCK", "b"), ("WEZTERM_PANE", "2")]))[0], Kind::Rex);
        assert!(candidates(&env(&[("TERM_PROGRAM", "Apple_Terminal")])).is_empty());
    }
}
