//! プロトコルの文書（docs/internals/protocol.adoc）が、ソースと合っているかのテスト。
//!
//! 失敗したら、メッセージの形が変わっている。`PROTO_VERSION` を上げ、文書を直して「版ごとの変更」に書く

use crate::PROTO_VERSION;
use crate::frame::write_msg;
use crate::msg::{C2S, KeyEv};

const DOC: &str = include_str!("../../../docs/internals/protocol.adoc");
const MSG: &str = include_str!("msg.rs");

/// 空白をそろえ、最後の項目の後ろのコンマを除く
fn squeeze(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ").replace(", }", " }")
}

/// `pub enum` と `pub struct` の（種類、名前、項目）。項目の説明と属性は除く
fn types() -> Vec<(&'static str, &'static str, Vec<String>)> {
    let mut out = Vec::new();
    for (kind, head) in [("enum", "\npub enum "), ("struct", "\npub struct ")] {
        for part in MSG.split(head).skip(1) {
            let (name, rest) = part.split_once(" {\n").expect("型の始め");
            let body = rest.split("\n}").next().expect("型の終わり");
            let code: Vec<&str> =
                body.lines().map(str::trim).filter(|l| !l.starts_with("//") && !l.starts_with("#[")).collect();
            let code = squeeze(&code.join(" ")).replace("pub ", "");
            let (mut items, mut depth, mut item) = (Vec::new(), 0, String::new());
            for c in code.chars() {
                match c {
                    '{' | '(' | '<' => depth += 1,
                    '}' | ')' | '>' => depth -= 1,
                    _ => {}
                }
                if c == ',' && depth == 0 {
                    items.push(squeeze(&std::mem::take(&mut item)));
                } else {
                    item.push(c);
                }
            }
            items.extend(Some(squeeze(&item)).filter(|s| !s.is_empty()));
            out.push((kind, name, items));
        }
    }
    out
}

#[test]
fn 文書の版が合っている() {
    assert!(DOC.contains(&format!("プロトコルの版は **{PROTO_VERSION}** です")), "冒頭の版を {PROTO_VERSION} に直す");
    let (_, log) = DOC.split_once("\n== 版ごとの変更\n").expect("版ごとの変更の節");
    // 書き方の例（---- の中）を除いた、いちばん上の版
    let log = log.splitn(3, "\n----\n").nth(2).expect("書き方の例");
    let first = log.lines().find_map(|l| l.strip_prefix("=== 版 ")).expect("版の見出し");
    let n = first.split('（').next().unwrap().trim();
    assert_eq!(n, PROTO_VERSION.to_string(), "「版ごとの変更」の先頭に、版 {PROTO_VERSION} の節を足す");
}

#[test]
fn 文書のメッセージと型が合っている() {
    let doc = squeeze(DOC);
    let types = types();
    assert!(types.len() > 15, "{}", types.len());
    for (kind, name, items) in types {
        if !matches!(name, "C2S" | "S2C") {
            let want = format!("{kind} {name} {{ {} }}", items.join(", "));
            assert!(doc.contains(&want), "型が文書と違う: {want}");
            continue;
        }
        let section = DOC.split_once(&format!("（`{name}`）\n")).expect("メッセージの節").1;
        let table = section.split("|===").nth(1).expect("表");
        let rows: Vec<&str> = table.lines().filter_map(|l| l.strip_prefix("|`+")?.strip_suffix("+`")).collect();
        assert_eq!(rows, items, "{name} の表が違う");
        let nums: Vec<usize> = table.lines().filter_map(|l| l.strip_prefix('|')?.parse().ok()).collect();
        assert_eq!(nums, (0..items.len()).collect::<Vec<_>>(), "{name} の番号が違う");
    }
}

#[test]
fn 文書の色の番号が合っている() {
    for (module, end) in [("style", "==== 構文の色"), ("face", "=== 画像\n"), ("attr", "[#colors]")] {
        let body = MSG.split_once(&format!("pub mod {module} {{\n")).unwrap().1.split_once("\n}").unwrap().0;
        let want: Vec<String> = body
            .lines()
            .filter_map(|l| l.trim().strip_prefix("pub const ")?.strip_suffix(';')?.split_once(": u8 = "))
            .map(|(name, n)| format!("|{n} |`+{name}+` "))
            .collect();
        assert!(want.len() > 3, "{module}: {}", want.len());
        let section = DOC.split_once(end).expect("節の終わり").0;
        let table = section.rsplit("|===").nth(1).expect("表");
        let have: Vec<&str> = table.lines().filter(|l| l.contains("|`+")).collect();
        assert_eq!(have.len(), want.len(), "{module} の数が違う");
        for (h, w) in have.iter().zip(&want) {
            assert!(h.starts_with(w.as_str()), "{module}: 文書 {h}、ソース {w}");
        }
    }
}

#[tokio::test]
async fn 文書のバイト列の例が合っている() {
    let mut buf = Vec::new();
    write_msg(&mut buf, &C2S::Key { seq: 42, ev: KeyEv::ctrl('g'), shift: false }).await.unwrap();
    let hex: Vec<String> = buf.iter().map(|b| format!("{b:02x}")).collect();
    assert!(squeeze(DOC).contains(&hex.join(" ")), "{hex:?}");
}
