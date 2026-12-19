//! libghostty-vt の静的ライブラリをリンクする。
//!
//! 探す場所: 環境変数 `GHOSTTY_VT_PREFIX` → ワークスペースの `.tools/ghostty-vt/<版>/<CPU>-<OS>`
//! （`cargo xtask ghostty-vt` で作る。例: `1.1.0/aarch64-macos`）。
//! ライブラリの名前は OS で違う（Windows は `lib/ghostty-vt-static.lib`、ほかは `lib/libghostty-vt.a`）。

/// xtask/src/main.rs の GHOSTTY_VT_VERSION とそろえる
const GHOSTTY_VT_VERSION: &str = "1.1.0";

fn main() {
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let (file, link_name) = match target_os.as_str() {
        "windows" => ("ghostty-vt-static.lib", "ghostty-vt-static"),
        _ => ("libghostty-vt.a", "ghostty-vt"),
    };
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let host = format!("{}-{target_os}", std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default());
    let prefix = std::env::var_os("GHOSTTY_VT_PREFIX")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| root.join(".tools").join("ghostty-vt").join(GHOSTTY_VT_VERSION).join(host));
    let lib = prefix.join("lib");
    println!("cargo:rerun-if-env-changed=GHOSTTY_VT_PREFIX");
    println!("cargo:rerun-if-changed={}", lib.join(file).display());
    if !lib.join(file).exists() {
        panic!(
            "libghostty-vt {GHOSTTY_VT_VERSION} が無い（{}）。`cargo xtask ghostty-vt` でビルドする（zig 0.17 が要る）。\
             ほかの場所にあれば環境変数 GHOSTTY_VT_PREFIX で示す",
            lib.join(file).display()
        );
    }
    println!("cargo:rustc-link-search=native={}", lib.display());
    println!("cargo:rustc-link-lib=static={link_name}");
}
