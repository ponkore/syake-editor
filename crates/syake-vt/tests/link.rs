//! libghostty-vt がリンクでき、VT の列を解釈して文字を取り出せるか（各 OS の CI で確かめる。§8 の C1）

use syake_vt::{NoEffects, Terminal, codepoint_width, version};

#[test]
fn 版と文字の幅() {
    assert_eq!(version(), "1.1.0");
    assert_eq!(codepoint_width('a'), 1);
    assert_eq!(codepoint_width('あ'), 2);
    // 曖昧幅は 1 桁（docs/concept-r4.md §5-11）
    assert_eq!(codepoint_width('①'), 1);
}

#[test]
fn 書いたものを取り出す() {
    let mut t = Terminal::new(10, 4, Box::new(NoEffects)).unwrap();
    // 色（SGR）は文字には残らない。10 桁を超える行は折り返す
    t.vt_write("abc\r\n\x1b[31m日本語\x1b[0m\r\n0123456789xyz".as_bytes());
    assert_eq!(t.size(), (10, 4));
    assert_eq!(t.text_rows(0, 1, false).as_deref(), Some("abc\n日本語"));
    assert_eq!(t.text_rows(2, 3, true).as_deref(), Some("0123456789xyz"), "折り返した行をつなぐ");
    assert_eq!(t.cursor(), (3, 3));
}
