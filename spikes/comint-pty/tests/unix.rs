//! Unix（bash）での回帰テスト。Windows のシェルは `cargo run --release` のシナリオで確かめる。
#![cfg(unix)]

use std::time::Duration;

use comint_pty::session::Session;
use comint_pty::shells::ShellSpec;
use comint_pty::transcript;

fn start() -> Session {
    let spec = ShellSpec::new("bash", false).unwrap();
    let s = Session::spawn(&spec, 80, 24).unwrap();
    assert!(s.wait_until(Duration::from_secs(10), |s| s.mark().prompt.starts_with("bash")));
    s
}

fn run(s: &Session, cmd: &str) -> Option<Option<i32>> {
    let n = s.command_end_count();
    s.send_line(cmd);
    let r = s.wait_command_end(n, Duration::from_secs(20));
    s.wait_idle(Duration::from_millis(100), Duration::from_secs(2));
    r
}

#[test]
fn osc133_splits_prompt_input_output() {
    let s = start();
    run(&s, "echo 日本語; echo second");
    assert_eq!(run(&s, "(exit 7)"), Some(Some(7)));
    let blocks = transcript::blocks(&s.rows());
    let b = blocks.iter().find(|b| b.input == "echo 日本語; echo second").expect("ブロックが無い");
    assert!(b.prompt.starts_with("bash"), "{b:?}");
    assert_eq!(b.output, "日本語\nsecond");
}

#[test]
fn committed_rows_survive_scrollback_limit() {
    let s = start();
    run(&s, "seq 1 5000");
    let blocks = transcript::blocks(&s.rows());
    let b = blocks.iter().find(|b| b.input == "seq 1 5000").unwrap();
    let lines: Vec<&str> = b.output.lines().collect();
    assert_eq!(lines.len(), 5000);
    assert_eq!((lines[0], lines[4999]), ("1", "5000"));
    assert_eq!(s.with_vt(|v| v.committer.lost), 0);
}

#[test]
fn ctrl_c_returns_to_prompt() {
    let s = start();
    let n = s.command_end_count();
    s.send_line("sleep 30");
    std::thread::sleep(Duration::from_millis(500));
    s.interrupt();
    assert_eq!(s.wait_command_end(n, Duration::from_secs(5)), Some(Some(130)));
    assert_eq!(run(&s, "echo ok"), Some(Some(0)));
}

#[test]
fn wrapped_line_is_joined() {
    let s = start();
    let long = "x".repeat(200);
    run(&s, &format!("echo {long}"));
    let blocks = transcript::blocks(&s.rows());
    assert!(blocks.iter().any(|b| b.output == long));
}
