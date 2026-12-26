//! 文法のライブラリを使わずに、1 行ずつ読んで色を付ける言語（差分とログ。docs/concept-r4.md §7-1）。
//!
//! どちらも行の頭やいくつかの形を見れば足りるので、構文木を作らない。画面に見えている行だけを読むので、ログのような
//! 大きなファイルでも、大きさの上限（`syntax.max_file_mib`）なしに色を付けられる。Markdown の ```` ```diff ```` などの
//! 中にも使う。

use std::ops::Range;
use std::sync::LazyLock;

use regex::Regex;
use syake_protocol::msg::face;

/// 1 行ずつ読むもの: (テキスト, 行の範囲, バイトごとの色)。色の並びの長さはテキストと同じ
pub type Reader = fn(&str, Range<usize>, &mut [u8]);

/// 名前（言語の表の `grammar`）のもの
pub fn reader(name: &str) -> Option<Reader> {
    match name {
        "diff" => Some(diff),
        "log" => Some(log),
        _ => None,
    }
}

/// テキスト全体の、バイトごとの色
pub fn faces(read: Reader, text: &str) -> Vec<u8> {
    let mut out = vec![face::NONE; text.len()];
    let mut at = 0;
    for l in text.split_inclusive('\n') {
        let end = at + l.trim_end_matches(['\n', '\r']).len();
        read(text, at..end, &mut out);
        at += l.len();
    }
    out
}

/// 差分（unified、context、ふつうの diff、git の拡張の見出し、`git format-patch` のメール）
fn diff(text: &str, r: Range<usize>, out: &mut [u8]) {
    static HUNK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^@@+ .*? @@+").expect("正しい"));
    // ふつうの diff の `3,4c5`、context diff の `*** 1,5 ****` と `--- 1,5 ----`
    static PLACE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:\d+(?:,\d+)?[acd]\d+(?:,\d+)?|\*{3} \d+(?:,\d+)? \*{4}|-{3} \d+(?:,\d+)? -{4}|\*{15}.*)$")
            .expect("正しい")
    });
    static HEADER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"^(?:diff |index [0-9a-f]+|Index: |={20,}$|(?:old|new|deleted file|new file) mode \d|",
            r"(?:dis)?similarity index |(?:rename|copy) (?:from|to) |Binary files |GIT binary patch|",
            r"Only in |From [0-9a-f]{40} |\*\*\* )"
        ))
        .expect("正しい")
    });
    static MAIL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:From|Date|Subject|To|Cc|Message-I[Dd]|In-Reply-To|[A-Z][a-z]+(?:-[a-z]+)*-by): ")
            .expect("正しい")
    });
    let line = &text[r.clone()];
    let next = text[r.end..].trim_start_matches(['\r', '\n']);
    let before = text[..r.start].trim_end_matches(['\r', '\n']);
    let prev = &before[before.rfind('\n').map_or(0, |i| i + 1)..];
    // `--- a/x` と `+++ b/x` は、並んでいるときだけ見出し（`-- x` を消した行や `++ x` を加えた行と分ける）。
    // context diff では `*** a/x` と `--- b/x` が並ぶ
    let old = line.starts_with("--- ") && (next.is_empty() || next.starts_with("+++ ") || prev.starts_with("*** "));
    let new = line.starts_with("+++ ") && (prev.is_empty() || prev.starts_with("--- "));
    let all = match line.as_bytes().first() {
        _ if PLACE.is_match(line) => face::DIFF_HUNK,
        _ if old || new || HEADER.is_match(line) => face::DIFF_HEADER,
        Some(b'@') => {
            if let Some(m) = HUNK.find(line) {
                out[r.start..r.start + m.end()].fill(face::DIFF_HUNK);
                // 後ろは、変更のある関数の名前など
                out[r.start + m.end()..r.end].fill(face::FUNCTION);
            }
            return;
        }
        // ふつうの diff の、消した行と加えた行の区切り。メールの署名の区切り
        _ if matches!(line, "---" | "-- ") => face::COMMENT,
        Some(b'+' | b'>') => face::DIFF_ADDED,
        Some(b'-' | b'<') => face::DIFF_REMOVED,
        // context diff の、変わった行
        Some(b'!') => face::DIAG_WARNING,
        Some(b'\\') => face::COMMENT,
        _ => {
            if let Some(m) = MAIL.find(line) {
                out[r.start..r.start + m.end()].fill(face::ATTRIBUTE);
            }
            return;
        }
    };
    out[r].fill(all);
}

/// ログ（log4j、logback、java.util.logging、syslog、Apache、`key=value`、JSON の行など）
fn log(text: &str, r: Range<usize>, out: &mut [u8]) {
    /// 名前（正規表現のグループ）と色
    const FACES: &[(&str, u8)] = &[
        ("time", face::COMMENT),
        ("error", face::DIAG_ERROR),
        ("error2", face::DIAG_ERROR),
        ("warn", face::DIAG_WARNING),
        ("warn2", face::DIAG_WARNING),
        ("info", face::DIAG_INFO),
        ("info2", face::DIAG_INFO),
        ("debug", face::COMMENT),
        ("debug2", face::COMMENT),
        ("cause", face::DIAG_ERROR),
        ("url", face::LINK),
        ("string", face::STRING),
        ("string2", face::STRING),
        ("key", face::ATTRIBUTE),
        ("logger", face::TYPE),
        ("method", face::KEYWORD),
        ("value", face::CONSTANT),
        ("ansi", face::MARKUP),
    ];
    // 前から見て、同じ所では先に書いた形が勝つ
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?x)",
            // 日時: 2026-12-27 10:00:00,123、2026-12-27T10:00:00.123Z、27/Dec/2026:10:00:00 +0900、
            // 27-Dec-2026 10:00:00.123、Dec 27 10:00:00、10:00:00.123
            r"(?P<time>\b\d{4}[-/]\d\d[-/]\d\d(?:[T\ ]+\d\d:\d\d(?::\d\d(?:[.,:]\d+)?)?(?:\ ?(?:Z|[+-]\d\d:?\d\d)\b)?)?",
            r"|\b\d\d[-/][A-Z][a-z]{2}[-/]\d{4}[:\ ]\d\d:\d\d:\d\d(?:[.,]\d+)?(?:\ [+-]\d{4})?",
            r"|\b[A-Z][a-z]{2}\ [\ \d]\d(?:,\ \d{4})?\ \d\d?:\d\d:\d\d(?:\ [AP]M)?",
            r"|\b\d\d:\d\d:\d\d(?:[.,]\d+)?\b)",
            // 重さ。大文字の語と、`level=error`、`"level":"error"`、`[error]` の形
            r"|\b(?:(?P<error>FATAL|SEVERE|ERROR|ERR|CRITICAL|CRIT|ALERT|EMERG|EMERGENCY|PANIC)",
            r"|(?P<warn>WARN|WARNING)|(?P<info>INFO|NOTICE|CONFIG)",
            r"|(?P<debug>DEBUG|TRACE|VERBOSE|FINE|FINER|FINEST))\b",
            r#"|(?:\b(?:level|lvl|severity)=|(?P<string2>"(?:level|lvl|severity|log\.level)")\s*:\s*|\[)"?"#,
            r"(?i:(?P<error2>fatal|error|err|critical|crit|alert|emerg|panic)|(?P<warn2>warn|warning)",
            r#"|(?P<info2>info|notice)|(?P<debug2>debug|trace))(?:["\]]|\b)"#,
            // 例外の名前
            r"|(?P<cause>\bCaused\ by:|\b(?:[\w$]+\.)*[A-Z][\w$]*(?:Exception|Error|Throwable)\b)",
            r#"|(?P<url>\b(?:https?|ftp|wss?|jdbc(?::\w+)+)://[^\s"'<>)\]}]+)"#,
            r#"|(?P<string>"(?:\\.|[^"\\])*")"#,
            r"|(?P<key>\b[A-Za-z_][\w.-]*=)",
            // ロガーの名前（org.example.Foo、o.a.c.core.StandardService）
            r"|(?P<logger>\b[a-z][\w$]*(?:\.[\w$]+)*\.[A-Z][\w$]*|\b[a-z]\w*(?:\.[a-z]\w*){2,})",
            r"|(?P<method>\b(?:GET|POST|PUT|DELETE|PATCH|HEAD|OPTIONS)\b)",
            // UUID、IP アドレス、16 進、数
            r"|(?P<value>\b[0-9a-fA-F]{8}(?:-[0-9a-fA-F]{4}){3}-[0-9a-fA-F]{12}\b|\b\d{1,3}(?:\.\d{1,3}){3}(?::\d+)?\b",
            r"|\b0x[0-9a-fA-F]+\b|\b\d+(?:\.\d+)?(?:ns|us|µs|ms|s|m|h|[KMGT]i?B|B)?\b|%|\b(?:true|false|null|nil|None)\b)",
            r"|(?P<ansi>\x1b\[[\d;]*[A-Za-z])",
        ))
        .expect("正しい")
    });
    static INDEX: LazyLock<Vec<(usize, u8)>> = LazyLock::new(|| {
        let names: Vec<Option<&str>> = RE.capture_names().collect();
        FACES.iter().map(|(n, f)| (names.iter().position(|x| *x == Some(*n)).expect("ある"), *f)).collect()
    });
    // スタックトレースの行（Java の `at …`、`... 12 more`、Python の `File "…", line 1`）は、ファイルと行だけを目立たせる
    static TRACE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"^\s+(?:at .*?(?:\(([^()]*:\d+)\))?|\.\.\. \d+ .*|File ("[^"]*", line \d+).*)$"#).expect("正しい")
    });
    let line = &text[r.clone()];
    if let Some(c) = TRACE.captures(line) {
        out[r.clone()].fill(face::COMMENT);
        for m in [c.get(1), c.get(2)].into_iter().flatten() {
            out[r.start + m.start()..r.start + m.end()].fill(face::CONSTANT);
        }
        return;
    }
    for c in RE.captures_iter(line) {
        for (i, f) in INDEX.iter() {
            if let Some(m) = c.get(*i) {
                out[r.start + m.start()..r.start + m.end()].fill(*f);
            }
        }
    }
    // 日時の後の、スレッドの名前（`[main]`、`[http-nio-8080-exec-1]`）
    static THREAD: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^\W*[\d/T:.,\sA-Za-z+-]*?\d\d:\d\d:\d\d\S*\s+(?:\w+\s+)?(?:\d+\s+)?(?:---\s+)?\[\s*([^\]]+)\]")
            .expect("正しい")
    });
    if let Some(m) = THREAD.captures(line).and_then(|c| c.get(1))
        && reader_level(m.as_str()).is_none()
    {
        out[r.start + m.start()..r.start + m.end()].fill(face::ATTRIBUTE);
    }
}

/// 角括弧の中が重さ（`[ERROR]`、`[warn]`）か
fn reader_level(s: &str) -> Option<()> {
    let s = s.trim().to_ascii_uppercase();
    let levels = "FATAL SEVERE ERROR ERR CRITICAL CRIT ALERT EMERG PANIC WARN WARNING INFO NOTICE CONFIG DEBUG TRACE";
    levels.split(' ').any(|l| l == s).then_some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(name: &str, text: &str, want: &[(&str, u8)]) {
        let got = faces(reader(name).unwrap(), text);
        for (w, f) in want {
            // `[|main|]` は `[main]` の中の `main`
            let (pre, mid) = match w.split('|').collect::<Vec<_>>()[..] {
                [a, b, _] => (a, b),
                _ => ("", *w),
            };
            let at = text.find(&w.replace('|', "")).unwrap_or_else(|| panic!("{w}")) + pre.len();
            assert!(got[at..at + mid.len()].iter().all(|x| x == f), "{w}: {:?}", &got[at..at + mid.len()]);
        }
    }

    #[test]
    fn 差分の色() {
        use face::*;
        check(
            "diff",
            concat!(
                "From 0123456789012345678901234567890123456789 Mon Sep 17 00:00:00 2001\nSubject: [PATCH] 題\n",
                "diff --git a/x b/x\nindex 12ab..34cd 100644\n--- a/x\n+++ b/x\n@@ -1,3 +1,4 @@ fn main() {\n ctx\n",
                "--- not a header\n-old\n+new\n+++ also new\n\\ No newline at end of file\n-- \n2.50\n",
            ),
            &[
                ("From 0123", DIFF_HEADER),
                ("Subject: ", ATTRIBUTE),
                ("[PATCH] 題", NONE),
                ("diff --git a/x b/x", DIFF_HEADER),
                ("index 12ab", DIFF_HEADER),
                ("--- a/x", DIFF_HEADER),
                ("+++ b/x", DIFF_HEADER),
                ("@@ -1,3 +1,4 @@", DIFF_HUNK),
                (" fn main() {", FUNCTION),
                (" ctx", NONE),
                ("--- not a header", DIFF_REMOVED),
                ("-old", DIFF_REMOVED),
                ("+new", DIFF_ADDED),
                ("+++ also new", DIFF_ADDED),
                ("\\ No newline", COMMENT),
                ("|-- |\n2.50", COMMENT),
            ],
        );
        check(
            "diff",
            "3,4c5\n< a\n---\n> b\n",
            &[("3,4c5", DIFF_HUNK), ("< a", DIFF_REMOVED), ("---", COMMENT), ("> b", DIFF_ADDED)],
        );
        check(
            "diff",
            "*** a/x\t2026\n--- b/x\t2026\n***************\n*** 1,5 ****\n! c\n--- 1,5 ----\n",
            &[
                ("*** a/x", DIFF_HEADER),
                ("--- b/x", DIFF_HEADER),
                ("***************", DIFF_HUNK),
                ("*** 1,5 ****", DIFF_HUNK),
                ("! c", DIAG_WARNING),
                ("--- 1,5 ----", DIFF_HUNK),
            ],
        );
    }

    #[test]
    fn ログの色() {
        use face::*;
        check(
            "log",
            concat!(
                "2026-12-27 10:00:00,123 ERROR [main] org.example.Foo - 失敗: id=42 took 15ms \"x y\"\n",
                "java.lang.IllegalStateException: bad\n\tat org.example.Foo.run(Foo.java:12)\n\t... 3 more\n",
                "Caused by: java.io.IOException: no\n",
            ),
            &[
                ("2026-12-27 10:00:00,123", COMMENT),
                ("ERROR", DIAG_ERROR),
                ("[|main|]", ATTRIBUTE),
                ("org.example.Foo", TYPE),
                ("失敗", NONE),
                ("id=", ATTRIBUTE),
                ("42", CONSTANT),
                ("15ms", CONSTANT),
                ("\"x y\"", STRING),
                ("java.lang.IllegalStateException", DIAG_ERROR),
                ("\tat org.example", COMMENT),
                ("Foo.java:12", CONSTANT),
                ("\t... 3 more", COMMENT),
                ("Caused by:", DIAG_ERROR),
            ],
        );
        check(
            "log",
            concat!(
                "2026-12-27T10:00:00.123+09:00  WARN 1234 --- [nio-8080-exec-1] o.a.c.core.Standard : slow\n",
                "Dec 27 10:00:01 host sshd[99]: ok from 192.168.0.1:22\n",
                "10.0.0.2 - - [27/Dec/2026:10:00:02 +0900] \"GET /a HTTP/1.1\" 200 12\n",
                "[2026-12-27 10:00:03] [warn] careful https://example.com/a?b=1\n",
                "{\"level\":\"error\",\"msg\":\"m\"}\ntime=x level=info msg=y\nINFOrmation is not a level\n",
            ),
            &[
                ("2026-12-27T10:00:00.123+09:00", COMMENT),
                ("WARN", DIAG_WARNING),
                ("[|nio-8080-exec-1|]", ATTRIBUTE),
                ("o.a.c.core.Standard", TYPE),
                ("Dec 27 10:00:01", COMMENT),
                ("192.168.0.1:22", CONSTANT),
                ("27/Dec/2026:10:00:02 +0900", COMMENT),
                ("\"GET /a HTTP/1.1\"", STRING),
                ("[|warn|]", DIAG_WARNING),
                ("https://example.com/a?b=1", LINK),
                ("\"level\"", STRING),
                (":\"|error|\"", DIAG_ERROR),
                ("level=|info| msg", DIAG_INFO),
                ("INFOrmation", NONE),
            ],
        );
    }
}
