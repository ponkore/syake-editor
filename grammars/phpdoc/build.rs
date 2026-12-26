//! 取り込んだ文法の C のソース（`vendor/`）をコンパイルする

fn main() {
    let mut c = cc::Build::new();
    c.include("vendor").file("vendor/parser.c").file("vendor/scanner.c").warnings(false);
    // ソースの文字コード（MSVC の既定はシステムのもの）
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        c.flag("-utf-8");
    }
    c.compile("tree-sitter-phpdoc");
    println!("cargo:rerun-if-changed=vendor");
}
