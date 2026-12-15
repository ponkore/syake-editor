//! どの端末の中にいるかを環境変数で判定する（構想書 §5-5）。
//!
//! 入れ子（WezTerm の中の tmux など）では内側を優先する。内側の判定には
//! TERM_PROGRAM を使う。tmux、WezTerm、Rex はどれも自分の名前を設定し、
//! 内側の端末が外側の値を上書きするため。TERM_PROGRAM が使えないときは、
//! マルチプレクサ（tmux）を先にする。

use std::collections::HashMap;

use crate::adapter::TermAdapter;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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

    fn pane_var(self) -> &'static str {
        match self {
            Kind::WezTerm => "WEZTERM_PANE",
            Kind::Tmux => "TMUX_PANE",
            Kind::Rex => "REX_BLOCK",
        }
    }

    pub fn make(self) -> Box<dyn TermAdapter> {
        match self {
            Kind::WezTerm => Box::new(crate::wezterm::WezTerm::new()),
            Kind::Tmux => Box::new(crate::tmux::Tmux::new()),
            Kind::Rex => Box::new(crate::rex::Rex::new()),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Candidate {
    pub kind: Kind,
    pub pane: String,
    pub reason: String,
}

/// 好ましい順に並べた候補。先頭を使う。
pub fn candidates(env: &HashMap<String, String>) -> Vec<Candidate> {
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
            let reason = if Some(kind) == inner {
                format!("TERM_PROGRAM と {} から（内側）", kind.pane_var())
            } else {
                format!("{} から", kind.pane_var())
            };
            out.push(Candidate { kind, pane, reason });
        }
    }
    out
}

pub fn current_env() -> HashMap<String, String> {
    std::env::vars().collect()
}
