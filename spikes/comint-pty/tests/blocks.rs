//! ブロック分けの単体テスト（端末を使わず、行の内容を直接与える）。

use comint_pty::transcript::{RowData, blocks};
use et_vt::CellSemantic::{self, Input, Output, Prompt};

fn row(runs: &[(CellSemantic, &str)], wraps: bool) -> RowData {
    RowData { runs: runs.iter().map(|(k, t)| (*k, 0, 0, t.to_string())).collect(), wraps }
}

#[test]
fn shell_with_command_start_mark() {
    let rows = vec![
        row(&[(Prompt, "$ "), (Input, "echo a; echo b")], false),
        row(&[(Output, "a")], false),
        row(&[(Output, "b")], false),
        row(&[(Prompt, "$ ")], false),
    ];
    let b = blocks(&rows);
    assert_eq!((b[0].input.as_str(), b[0].output.as_str()), ("echo a; echo b", "a\nb"));
    assert_eq!(b.len(), 2);
}

/// cmd.exe（Windows の実測）: C を出せないので、出力の行も「入力」の印のまま。行末の空のセルは「出力」
#[test]
fn shell_without_command_start_mark() {
    let rows = vec![
        row(&[(Prompt, "C:\\>"), (Input, "echo hello"), (Output, "")], false),
        row(&[(Input, "hello"), (Output, "")], false),
        row(&[(Input, "world")], false),
        row(&[(Prompt, "C:\\>")], false),
    ];
    let b = blocks(&rows);
    assert_eq!(b[0].input, "echo hello");
    assert_eq!(b[0].output, "hello\nworld");
}

#[test]
fn wrapped_input_stays_input() {
    let rows = vec![
        row(&[(Prompt, "C:\\>"), (Input, "echo abc")], true),
        row(&[(Input, "def")], false),
        row(&[(Input, "abcdef")], false),
        row(&[(Prompt, "C:\\>")], false),
    ];
    let b = blocks(&rows);
    assert_eq!(b[0].input, "echo abcdef");
    assert_eq!(b[0].output, "abcdef");
}
