//! クライアントが重い依存を引き込まないことを確かめる（docs/concept-r4.md §10-2）。
//!
//! クライアントと、クライアントが依存するクレートの Cargo.toml に、
//! syake-buffer と syake-backend が出てこないこと。

const FORBIDDEN: [&str; 2] = ["syake-buffer", "syake-backend"];

fn check(name: &str, manifest: &str) {
    for line in manifest.lines() {
        let line = line.trim();
        if line.starts_with('#') {
            continue;
        }
        for f in FORBIDDEN {
            assert!(!line.contains(f), "{name} の Cargo.toml が {f} に依存している: {line}");
        }
    }
}

#[test]
fn クライアントはバッファ層とバックエンドに依存しない() {
    check("syake-client", include_str!("../Cargo.toml"));
    check("syake-protocol", include_str!("../../syake-protocol/Cargo.toml"));
}
