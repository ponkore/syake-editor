//! ホスト API の一覧（docs/internals/host-api.adoc）の表を、ソースから作り、文書と比べるテスト。
//!
//! 名前と引数の型は ext.rs の登録から、働きと並べ方は、使う人向けの一覧（docs/extend/functions.adoc）から取る。
//! 合わなければ、`SYAKE_UPDATE_DOCS=1` を付けてこのテストを動かすと、文書の表を書き直す

use std::collections::BTreeMap;

use regex::Regex;

const EXT: &str = include_str!("ext.rs");
const LINKS: &str = include_str!("links.rs");
const MANUAL: &str = include_str!("../../../../docs/extend/functions.adoc");
const DOC: &str = include_str!("../../../../docs/internals/host-api.adoc");
/// 文書の、この行から下を作る
const MARK: &str = "// ここから下は自動で作る（crates/syake-backend/src/editor/host_api.rs）\n";

fn re(s: &str) -> Regex {
    Regex::new(s).unwrap()
}

/// `s: isize, f: SteelVal` を（名前、型）に分ける
fn params(s: &str) -> Vec<(String, String)> {
    let (mut out, mut depth, mut from) = (Vec::new(), 0, 0);
    let mut push = |p: &str| {
        if let Some((n, t)) = p.split_once(':') {
            out.push((n.trim().to_string(), t.split_whitespace().collect::<Vec<_>>().join(" ")));
        }
    };
    for (i, c) in s.char_indices() {
        match c {
            '<' | '(' => depth += 1,
            '>' | ')' => depth -= 1,
            ',' if depth == 0 => {
                push(&s[from..i]);
                from = i + 1;
            }
            _ => {}
        }
    }
    push(&s[from..]);
    out
}

/// Rust で登録した関数と、その引数
fn host_functions() -> BTreeMap<String, Vec<(String, String)>> {
    let mut out = BTreeMap::new();
    let mut add = |n: &str, p| assert!(out.insert(n.to_string(), p).is_none(), "{n} を 2 度登録している");
    let mut calls = 0;
    // e.register_fn("名前", |引数| …)
    for c in re(r#"register_fn\(\s*"([^"]+)",\s*(?:move )?\|([^|]*)\|"#).captures_iter(EXT) {
        add(&c[1], params(&c[2]));
        calls += 1;
    }
    // e.register_fn("名前", super::links::関数)
    for c in re(r#"register_fn\(\s*"([^"]+)",\s*super::links::(\w+)\)"#).captures_iter(EXT) {
        let f = re(&format!(r"fn {}\(([^)]*)\)", &c[2])).captures(LINKS).expect("links.rs にある");
        add(&c[1], params(&f[1]));
        calls += 1;
    }
    // for (name, …) in [("名前", …), …] { e.register_fn(name, |引数| …) }
    for c in
        re(r"for \(name, \w+\) in \[([^\]]*)\] \{\s*e\.register_fn\(name, (?:move )?\|([^|]*)\|").captures_iter(EXT)
    {
        for n in re(r#"\("([^"]+)","#).captures_iter(&c[1]) {
            add(&n[1], params(&c[2]));
        }
        calls += 1;
    }
    assert_eq!(calls, EXT.matches("e.register_fn(").count(), "読めない形の登録がある");
    // 値の種類を確かめる関数
    for c in re(r#"register_type::<\w+>\("([^"]+)"\)"#).captures_iter(EXT) {
        add(&c[1], vec![("値".into(), "SteelVal".into())]);
    }
    out
}

/// PRELUDE（Scheme で書いた部分）の、いちばん外の定義（名前、中身）
fn prelude() -> Vec<(String, String)> {
    let s = EXT.split_once("const PRELUDE: &str = r#\"").unwrap().1.split_once("\"#;").unwrap().0;
    let starts: Vec<usize> = re(r"(?m)^\(define").find_iter(s).map(|m| m.start()).collect();
    let name = re(r"^\(define(?:-syntax)? \(?([^\s()]+)");
    let ends = starts.iter().skip(1).copied().chain([s.len()]);
    starts
        .iter()
        .zip(ends)
        .map(|(&a, b)| (name.captures(&s[a..b]).unwrap()[1].to_string(), s[a..b].to_string()))
        .collect()
}

/// 説明の最初の文（表の中のリンクは、文字だけにする）
fn first_sentence(s: &str) -> String {
    let s = re(r"(?:link|xref):[^\s\[\]]+\[([^\]]*)\]").replace_all(s, "$1");
    let s = re(r"<<[^<>,]+,([^<>]*)>>").replace_all(&s, "$1");
    let (mut depth, mut code) = (0, false);
    for (i, c) in s.char_indices() {
        match c {
            '`' => code = !code,
            '（' | '「' => depth += 1,
            '）' | '」' => depth -= 1,
            '。' if depth == 0 && !code => return s[..i].to_string(),
            _ => {}
        }
    }
    s.to_string()
}

/// functions.adoc の表の 1 行（関数の形、説明）と、見出し
enum Item {
    Head(usize, String),
    Row(Vec<String>, String),
}

fn manual() -> Vec<Item> {
    let sig = |l: &str| {
        Some(l.trim_start_matches('|').trim_end_matches(" +").strip_prefix("`+(")?.strip_suffix(")+`")?.to_string())
    };
    let (mut out, mut lines) = (Vec::new(), MANUAL.lines().peekable());
    while let Some(l) = lines.next() {
        let level = l.bytes().take_while(|&b| b == b'=').count();
        if level >= 2 && l[level..].starts_with(' ') {
            out.push(Item::Head(level, l[level + 1..].to_string()));
        }
        let Some(first) = l.starts_with('|').then(|| sig(l)).flatten() else { continue };
        let mut sigs = vec![first];
        while let Some(s) = lines.next_if(|l| !l.starts_with('|') && sig(l).is_some()) {
            sigs.push(sig(s).unwrap());
        }
        let doc = lines.peek().and_then(|l| l.strip_prefix('|')).unwrap_or("");
        out.push(Item::Row(sigs, first_sentence(doc)));
    }
    out
}

/// 文書の、[`MARK`] から下
fn tables() -> String {
    let mut host = host_functions();
    let total = host.len();
    let prelude = prelude();
    let word = |s: &str| s.split_whitespace().next().unwrap_or("").to_string();
    let types = |p: &[(String, String)]| match p {
        [] => "なし".to_string(),
        p => format!("`+{}+`", p.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>().join(", ")),
    };
    // 表の行。関数ごとに、見出しと合わせて並べる
    let (mut out, mut heads, mut open) = (String::new(), Vec::<(usize, String)>::new(), false);
    let mut row = |heads: &mut Vec<(usize, String)>, open: &mut bool, cells: [String; 3]| {
        for (level, h) in heads.drain(..) {
            if std::mem::take(open) {
                out.push_str("|===\n");
            }
            out.push_str(&format!("\n{} {h}\n", "=".repeat(level + 1)));
        }
        if !std::mem::replace(open, true) {
            out.push_str("\n[cols=\"5,4,6\"]\n|===\n|関数 |引数の型 |働き\n");
        }
        out.push_str(&format!("\n|{}\n|{}\n|{}\n", cells[0], cells[1], cells[2]));
    };
    for item in manual() {
        let (sigs, doc) = match item {
            Item::Head(level, h) => {
                heads.retain(|(l, _)| *l < level);
                heads.push((level, h));
                continue;
            }
            Item::Row(sigs, doc) => (sigs, doc),
        };
        let (mut names, mut args) = (Vec::new(), Vec::new());
        for s in &sigs {
            // 同じ関数の形が 2 つ以上あれば、並べて書く
            let n = word(s);
            let again = names.iter().any(|x: &String| word(x.trim_start_matches("`+(").trim_end_matches(")+`")) == n);
            if let Some(p) = host.remove(&n) {
                args.push(types(&p));
            } else if !again {
                continue;
            } else {
                args.push("同じ".to_string());
            }
            names.push(format!("`+({s})+`"));
        }
        if !names.is_empty() {
            row(&mut heads, &mut open, [names.join(" +\n"), args.join(" +\n"), doc]);
        }
        // Scheme の定義が包んでいるもの
        for s in &sigs {
            for (_, body) in prelude.iter().filter(|(n, _)| *n == word(s)) {
                let inner = re(r"\(([a-z!?-]+\*)[ )]");
                for c in inner.captures_iter(body) {
                    let Some(p) = host.remove(&c[1]) else { continue };
                    let users: Vec<String> = prelude
                        .iter()
                        .filter(|(_, b)| inner.captures_iter(b).any(|d| d[1] == c[1]))
                        .map(|(n, _)| format!("`{n}`"))
                        .collect();
                    let form = [c[1].to_string()].into_iter().chain(p.iter().map(|(n, _)| n.clone()));
                    let form = format!("`+({})+`", form.collect::<Vec<_>>().join(" "));
                    row(&mut heads, &mut open, [form, types(&p), format!("{} の中身です", users.join("、"))]);
                }
            }
        }
    }
    assert!(host.is_empty(), "functions.adoc から見つからない: {host:?}");
    out.push_str("|===\n");
    let scheme: Vec<String> = prelude
        .iter()
        .filter(|(n, _)| !n.ends_with('*') && !["minibuffer-option", "grep-options"].contains(&n.as_str()))
        .map(|(n, _)| format!("* `{n}`\n"))
        .collect();
    format!(
        "\n== Rust で定義している関数\n\n全部で {total} 個です。\n{out}\n[#prelude]\n== Scheme で定義している関数\n\n\
         `ext.rs` の `PRELUDE` にある {} 個です。Rust の関数を組み合わせたもので、上の表には入っていません。\n\n{}",
        scheme.len(),
        scheme.concat()
    )
}

#[test]
fn ホスト_api_の一覧の文書がソースと合っている() {
    let (head, old) = DOC.split_once(MARK).expect("印の行がある");
    let new = tables();
    if std::env::var_os("SYAKE_UPDATE_DOCS").is_some() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/internals/host-api.adoc");
        std::fs::write(path, format!("{head}{MARK}{new}")).unwrap();
        return;
    }
    let diff = old.lines().zip(new.lines()).find(|(a, b)| a != b);
    assert!(
        old == new,
        "docs/internals/host-api.adoc がソースと合わない（文書、ソース）: {diff:?}\n\
         SYAKE_UPDATE_DOCS=1 cargo test -p syake-backend ホスト_api で書き直せる"
    );
}
