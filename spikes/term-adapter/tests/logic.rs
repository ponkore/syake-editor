//! 端末を使わずに確かめられる部分（検出の順番、送り方の変換）。

use std::collections::HashMap;
use std::time::Duration;

use term_adapter::adapter::Delivery;
use term_adapter::detect::{Kind, candidates};
use term_adapter::send::{Op, SendPolicy, expected_bytes, sanitize_paste};

fn env(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

#[test]
fn tmux_inside_wezterm_prefers_tmux() {
    let e = env(&[
        ("TERM_PROGRAM", "tmux"),
        ("TMUX", "/tmp/tmux-501/default,1,0"),
        ("TMUX_PANE", "%3"),
        ("WEZTERM_PANE", "7"),
    ]);
    let c = candidates(&e);
    assert_eq!(c.iter().map(|c| c.kind).collect::<Vec<_>>(), vec![Kind::Tmux, Kind::WezTerm]);
    assert_eq!(c[0].pane, "%3");
}

#[test]
fn wezterm_with_stale_tmux_pane_var() {
    // TMUX が無ければ TMUX_PANE だけ残っていても tmux は候補にしない
    let e = env(&[("TERM_PROGRAM", "WezTerm"), ("TMUX_PANE", "%1"), ("WEZTERM_PANE", "2")]);
    let c = candidates(&e);
    assert_eq!(c.iter().map(|c| c.kind).collect::<Vec<_>>(), vec![Kind::WezTerm]);
}

#[test]
fn without_term_program_multiplexer_first() {
    let e = env(&[("TMUX", "x"), ("TMUX_PANE", "%1"), ("WEZTERM_PANE", "2"), ("REX_BLOCK", "block:a")]);
    let c = candidates(&e);
    assert_eq!(c.iter().map(|c| c.kind).collect::<Vec<_>>(), vec![Kind::Tmux, Kind::Rex, Kind::WezTerm]);
}

#[test]
fn rex_inner() {
    let e = env(&[("TERM_PROGRAM", "rex"), ("REX_BLOCK", "block:a"), ("WEZTERM_PANE", "2")]);
    assert_eq!(candidates(&e)[0].kind, Kind::Rex);
}

#[test]
fn agent_policy_pastes_then_enter() {
    let ops = SendPolicy::agent().plan("@a.rs#L1-2 見て\r\n");
    assert_eq!(
        ops,
        vec![
            Op::Send("@a.rs#L1-2 見て".into(), Delivery::Paste),
            Op::Sleep(Duration::from_millis(100)),
            Op::Send("\r".into(), Delivery::Raw),
        ]
    );
    assert_eq!(expected_bytes(&ops, true), "\x1b[200~@a.rs#L1-2 見て\x1b[201~\r");
    assert_eq!(expected_bytes(&ops, false), "@a.rs#L1-2 見て\r");
}

#[test]
fn sqlplus_policy_sends_lines_and_terminator() {
    let ops = SendPolicy::sqlplus().plan("begin\r\n  null;\nend;\n");
    let sends: Vec<&str> = ops
        .iter()
        .filter_map(|o| if let Op::Send(t, _) = o { Some(t.as_str()) } else { None })
        .collect();
    assert_eq!(sends, vec!["begin\r", "  null;\r", "end;\r", "/\r"]);
    assert!(ops.iter().all(|o| !matches!(o, Op::Send(_, Delivery::Paste))));
}

#[test]
fn sanitize_removes_nested_markers() {
    assert_eq!(sanitize_paste("a\x1b[201~b"), "ab");
    // 取り除いた結果、新しいマーカーができる場合も残さない
    assert_eq!(sanitize_paste("\x1b[20\x1b[201~1~x"), "x");
    let ops = SendPolicy::shell().plan("safe\x1b[201~INJECTED\r");
    assert_eq!(ops[0], Op::Send("safeINJECTED".into(), Delivery::Paste));
}
