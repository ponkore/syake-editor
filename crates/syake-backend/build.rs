//! 同梱の拡張（リポジトリの `runtime/scheme/` の下の `.scm`）と、同梱のテーマ（`runtime/themes/` の `.toml`）を、
//! 実行ファイルに埋め込む表を作る（docs/concept-r4.md §4-5 の「同梱の拡張」、§5-13）。
//!
//! `runtime/scheme/syake/calendar.scm` は、モジュールの名前 `syake/calendar` になる。埋め込むので、
//! 配布するときに別のファイルは要らず、Scheme の側とホスト API の版がずれない。

use std::path::{Path, PathBuf};

fn main() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../runtime/scheme");
    println!("cargo::rerun-if-changed={}", root.display());
    let mut files = Vec::new();
    collect(&root, &mut files);
    files.sort();
    let mut out = String::from(
        "/// 同梱の拡張（モジュールの名前、中身）。build.rs が作る\npub const BUNDLED: &[(&str, &str)] = &[\n",
    );
    for f in &files {
        let rel = f.strip_prefix(&root).expect("root の下").with_extension("");
        let name = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/");
        let abs = f.canonicalize().expect("ある");
        out.push_str(&format!("    ({name:?}, include_str!({:?})),\n", abs.display().to_string()));
    }
    out.push_str("];\n");
    let dest = PathBuf::from(std::env::var("OUT_DIR").expect("cargo が渡す")).join("bundled_scheme.rs");
    std::fs::write(dest, out).expect("書ける");
    themes();
}

/// 同梱のテーマ（`runtime/themes/<名前>.toml`。docs/concept-r4.md §5-13）
fn themes() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../runtime/themes");
    println!("cargo::rerun-if-changed={}", root.display());
    let mut files: Vec<PathBuf> = std::fs::read_dir(&root)
        .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "toml")).collect())
        .unwrap_or_default();
    files.sort();
    let mut out =
        String::from("/// 同梱のテーマ（名前、中身）。build.rs が作る\npub const THEMES: &[(&str, &str)] = &[\n");
    for f in &files {
        let name = f.file_stem().expect("ファイル").to_string_lossy().into_owned();
        let abs = f.canonicalize().expect("ある");
        out.push_str(&format!("    ({name:?}, include_str!({:?})),\n", abs.display().to_string()));
    }
    out.push_str("];\n");
    let dest = PathBuf::from(std::env::var("OUT_DIR").expect("cargo が渡す")).join("bundled_themes.rs");
    std::fs::write(dest, out).expect("書ける");
}

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            collect(&p, out);
        } else if p.extension().is_some_and(|x| x == "scm") {
            out.push(p);
        }
    }
}
