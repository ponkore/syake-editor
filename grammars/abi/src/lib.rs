//! syake と、実行時に読み込む tree-sitter の文法のライブラリとの取り決め（docs/concept-r4.md §7-1）。
//!
//! 文法は 1 つずつ動的ライブラリ（cdylib）にする。`grammars/` の下のクレートが [`export!`] で次の関数を書き出し、
//! バックエンドが実行時に読み込んで呼ぶ。
//!
//! | 関数 | 返すもの |
//! |---|---|
//! | `syake_grammar_abi` | この取り決めの版（[`ABI`]）。違えば読み込まない |
//! | `syake_grammar_language` | tree-sitter の言語（`TSLanguage` へのポインタ） |
//! | `syake_grammar_highlights` | ハイライトの問い合わせ（`highlights.scm`。UTF-8 の文字列とその長さ） |
//! | `syake_grammar_injections` | 埋め込みの問い合わせ（`injections.scm`）。**無くてもよい**（無ければ埋め込まない） |
//!
//! 埋め込みの問い合わせは、tree-sitter の流儀（`@injection.content`、`@injection.language`、
//! `#set! injection.language`、`#set! injection.include-children`、`#set! injection.combined`）に、syake の `#set! injection.replace`
//! （埋め込んだ範囲の、元の言語の色を消す。Markdown のコードブロックの定数の色など）を足したもの。
//! 埋め込みの関数を足したときに版は上げていない（無いライブラリも、そのまま読める）。
//!
//! ライブラリのファイル名は `syake_grammar_<言語の名前>`（OS の流儀で `lib` と拡張子が付く）。
//! 文法の C のコードは、それぞれの文法のクレートの build.rs がコンパイルする。

/// 取り決めの版。関数を変えたら上げる
pub const ABI: u32 = 1;

/// 書き出す関数の名前（終わりの NUL を含む。dlsym に渡す）
pub const SYM_ABI: &[u8] = b"syake_grammar_abi\0";
pub const SYM_LANGUAGE: &[u8] = b"syake_grammar_language\0";
pub const SYM_HIGHLIGHTS: &[u8] = b"syake_grammar_highlights\0";
pub const SYM_INJECTIONS: &[u8] = b"syake_grammar_injections\0";

/// `syake_grammar_abi` の型
pub type AbiFn = unsafe extern "C" fn() -> u32;
/// `syake_grammar_language` の型（tree-sitter-language の `LanguageFn` の中身と同じ）
pub type LanguageFn = unsafe extern "C" fn() -> *const ();
/// `syake_grammar_highlights` の型（長さを `len` に書き、文字列の先頭を返す）
pub type HighlightsFn = unsafe extern "C" fn(len: *mut usize) -> *const u8;
/// `syake_grammar_injections` の型（`syake_grammar_highlights` と同じ）
pub type InjectionsFn = HighlightsFn;

/// いくつかのハイライトの問い合わせを、この順につなげる（1 度だけ作る）。TypeScript のように、ほかの言語の
/// 問い合わせに重ねて使う文法のため。同じ範囲に色がいくつも付けば、先に書いた方が勝つ
pub fn join(cell: &'static std::sync::OnceLock<String>, parts: &[&str]) -> &'static str {
    cell.get_or_init(|| parts.join("\n")).as_str()
}

/// 文法のライブラリの関数を書き出す。`$lang` は tree-sitter-language の `LanguageFn`、`$highlights` は
/// ハイライトの問い合わせ（`&'static str`）。3 つ目を渡すと、埋め込みの問い合わせ（`&'static str`）も書き出す
#[macro_export]
macro_rules! export {
    ($lang:expr, $highlights:expr, $injections:expr) => {
        $crate::export!($lang, $highlights);

        /// # Safety
        /// `len` は書き込める `usize` を指すこと
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn syake_grammar_injections(len: *mut usize) -> *const u8 {
            let q: &'static str = $injections;
            // SAFETY: 呼ぶ側が、書き込める len を渡す
            unsafe { *len = q.len() };
            q.as_ptr()
        }
    };
    ($lang:expr, $highlights:expr) => {
        #[unsafe(no_mangle)]
        pub extern "C" fn syake_grammar_abi() -> u32 {
            $crate::ABI
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn syake_grammar_language() -> *const () {
            // SAFETY: tree-sitter の CLI が作った言語の関数を呼ぶだけ（引数は無い）
            unsafe { ($lang).into_raw()() }
        }

        /// # Safety
        /// `len` は書き込める `usize` を指すこと
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn syake_grammar_highlights(len: *mut usize) -> *const u8 {
            let q: &'static str = $highlights;
            // SAFETY: 呼ぶ側が、書き込める len を渡す
            unsafe { *len = q.len() };
            q.as_ptr()
        }
    };
}
