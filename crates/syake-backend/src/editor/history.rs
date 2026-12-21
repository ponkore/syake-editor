//! 入力の履歴をファイルに残す（ミニバッファは §5-1、`M-x shell` は §5-6）。
//!
//! - 1 行が 1 つの入力。`\` と改行は逃がす（`\\`、`\n`）ので、何行かにわたる入力も 1 行に収まる
//! - 新しいものほど後ろ。送る（決める）たびに末尾に 1 行足す
//! - 読むときに多すぎれば、古いものを捨てて書き直す
//! - 置き場所は状態のフォルダの下（`minibuffer-history/`、`shell-history/`）。入力には秘密が入ることが
//!   あるので、状態のフォルダは本人だけが読めるようにする（§7-2）

use std::path::Path;

/// 履歴のファイルの 1 行にする（`\` と改行を逃がす）
pub(super) fn escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\r', "").replace('\n', "\\n")
}

/// [`escape`] の逆
pub(super) fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('n') => out.push('\n'),
            Some(x) => out.push(x),
            None => out.push('\\'),
        }
    }
    out
}

/// ファイルの名前に使える形（英数字と `-` `_` `.` だけ。拡張が決めた履歴の名前も通す）。空なら None
pub(super) fn file_name(key: &str) -> Option<String> {
    let name: String =
        key.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')).collect::<String>();
    let name = name.trim_matches('.').to_string();
    (!name.is_empty()).then_some(name)
}

/// 履歴を読む（古い順）。`dedup` なら同じものは新しい 1 つだけ残す（ミニバッファ。追記するだけなので、
/// ファイルには同じものが重なる）。`max` より多いか、重なりを除いたら、書き直す
pub(super) fn load(path: &Path, max: usize, dedup: bool) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(path) else { return Vec::new() };
    let mut v: Vec<String> = text.lines().filter(|l| !l.is_empty()).map(unescape).collect();
    let n = v.len();
    if dedup {
        dedup_keep_last(&mut v);
    }
    if v.len() > max {
        v.drain(..v.len() - max);
    }
    if v.len() != n {
        let body: String = v.iter().map(|h| escape(h) + "\n").collect();
        if let Err(err) = std::fs::write(path, body) {
            log!("{} に書けない: {err}", path.display());
        }
    }
    v
}

/// 同じものは、いちばん新しい（後ろの）1 つだけ残す
pub(super) fn dedup_keep_last(v: &mut Vec<String>) {
    let mut seen = std::collections::HashSet::new();
    let mut out: Vec<String> = v.drain(..).rev().filter(|x| seen.insert(x.clone())).collect();
    out.reverse();
    *v = out;
}

/// 履歴の 1 つをファイルの末尾に足す（フォルダが無ければ作る）
pub(super) fn append(path: &Path, item: &str) {
    let res = (|| {
        // 状態のフォルダは本人だけが読める（入力には秘密が入ることがある。§7-2）
        syake_protocol::dirs::ensure_state_dir()?;
        std::fs::create_dir_all(path.parent().expect("フォルダの下"))?;
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(path)?;
        writeln!(f, "{}", escape(item))
    })();
    if let Err(err) = res {
        log!("入力の履歴を {} に書けない: {err}", path.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 履歴の逃がしと_ファイルの名前() {
        assert_eq!(escape("a\\b\nc\r\nd"), "a\\\\b\\nc\\nd");
        assert_eq!(unescape("a\\\\b\\nc"), "a\\b\nc");
        assert_eq!(unescape(&escape("a\\nb\n\nc")), "a\\nb\n\nc");
        assert_eq!(file_name("replace-regexp-from").as_deref(), Some("replace-regexp-from"));
        assert_eq!(file_name("my/色 ext").as_deref(), Some("myext"));
        assert_eq!(file_name("../../etc/passwd").as_deref(), Some("etcpasswd"));
        assert_eq!(file_name(".."), None);
        assert_eq!(file_name("日本語"), None);
        let mut v: Vec<String> = ["a", "b", "a", "c", "b"].iter().map(|s| s.to_string()).collect();
        dedup_keep_last(&mut v);
        assert_eq!(v, ["a", "c", "b"]);
    }
}
