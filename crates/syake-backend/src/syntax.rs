//! 構文のハイライト（tree-sitter。docs/concept-r4.md §7-1）。
//!
//! - 文法は動的ライブラリ（`grammars/` の下。取り決めは syake-grammar）で、実行時に読み込む。読み込みと
//!   ハイライトの問い合わせのコンパイル（Rust で 20〜30 ms）は、言語ごとに 1 度だけ、裏のスレッドで行う
//! - ファイルを開いたときの全体の解析も、裏のスレッドで行う（本文はハイライトを待たずに先に描画する）。
//!   その間の編集は、行と桁つきの編集としてバッファに溜めておき、解析が済んだら構文木に当ててから、差分の再解析をする
//! - 編集の後は、描画の前には構文木の位置をずらすだけ（[`Highlighter::shift`]）にして、画面に見えている範囲だけを
//!   問い合わせる。差分の再解析（[`Highlighter::sync`]。編集スレッドで。続けて打てば 0.5 ms 前後だが、キーの間が
//!   空くと CPU が遅い状態から始まるので数 ms かかる）は、描画を送った後に行う。ファイル全体の解析や問い合わせは、
//!   キー入力のたびにはしない
//! - 大きなファイルや、文法の苦手な書き方では、差分の再解析にも時間がかかる（2 MB の Rust で、書きかけの 1 文字に
//!   1 秒など）。編集スレッドでは [`EDIT_BUDGET`] で打ち切り、続きは裏で行う（[`Syntax::pending`]）。裏でも
//!   [`PARSE_BUDGET`] で終わらなければ、そのバッファの色付けをやめる
//! - ハイライトの名前（`@keyword` など）は、いくつかの色の番号（[`face`]）にまとめる。同じノードに
//!   いくつも名前が付いたら、問い合わせの中で先に書いた方を採る（色を付けない名前は数えない）。
//!   入れ子になったら内側の色が勝つ
//! - 埋め込み（injection。Markdown の段落の中と、```rust のコードブロックなど）: 文法の埋め込みの問い合わせで
//!   見つけた所のうち、画面に見えている所だけを、その言語の文法で解析して色を重ねる。解析した構文木は、中身
//!   （文法、文字列、解析する範囲）ごとにバッファに覚えておき、中身が変わらなければ使い回す（[`InjCache`]）。
//!   埋め込む言語の文法は、要るようになったときに裏で読み込む（済むまでは元の色のまま）

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::ops::ControlFlow;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, mpsc};
use std::time::{Duration, Instant};
use syake_i18n::tr;

use syake_buffer::{Buffer, PointEdit, Snapshot, Version};
use syake_grammar::{AbiFn, HighlightsFn, InjectionsFn, LanguageFn};
use syake_protocol::msg::face;
use tree_sitter::{InputEdit, Language, Node, Parser, Point, Query, QueryCursor, StreamingIterator, Tree};

/// 言語（major mode の代わり。major mode を宣言的に定義できるようにするのは §5-9）
#[derive(Debug, PartialEq, Eq)]
pub struct Lang {
    /// 言語の名前。LSP の languageId にも使う（`typescriptreact` など）
    pub name: &'static str,
    /// モードラインに出す名前
    pub label: &'static str,
    /// 文法のライブラリの名前（`syake_grammar_<grammar>`）。JSX は JavaScript の文法を使う
    pub grammar: &'static str,
    /// LSP のサーバーの単位（設定の `lsp.<server>.command`）。JavaScript と TypeScript は 1 つのサーバーを共有する
    pub server: &'static str,
    /// 拡張子（小文字）
    exts: &'static [&'static str],
    /// ファイル名
    files: &'static [&'static str],
    /// 使う人が足した言語（拡張の `define-language`）の、編集の規則。同梱の言語では None（それぞれの所の表で決める）
    pub rules: Option<Rules>,
}

/// 使う人が足した言語の、編集の規則
#[derive(Debug, PartialEq, Eq)]
pub struct Rules {
    /// 行の末尾のコメントの印
    pub comments: &'static [&'static str],
    /// ブロックのコメントの、始まりと終わり
    pub block_comment: Option<(&'static str, &'static str)>,
    /// 行をまたげる文字列の引用符（`"""` など）
    pub block_quotes: &'static [&'static str],
    /// 対にする引用符
    pub quotes: &'static [char],
    /// 1 段の字下げの幅
    pub indent: usize,
    /// 語の文字のほかに、記号に使う文字
    pub symbols: &'static str,
    /// `#!` の行のプログラムの名前
    interpreters: &'static [&'static str],
    /// 文法を取ってくる所（git の URL、版、リポジトリの中のフォルダ。後ろの 2 つは無くてもよい）
    pub source: &'static [&'static str],
}

/// 使う人が足した言語の書き方（`define-language` の項目）
#[derive(Debug, Default)]
pub struct Custom {
    pub name: String,
    pub label: String,
    pub grammar: Option<String>,
    pub exts: Vec<String>,
    pub files: Vec<String>,
    pub interpreters: Vec<String>,
    pub comments: Vec<String>,
    pub block_comment: Option<(String, String)>,
    pub block_quotes: Vec<String>,
    pub quotes: Vec<char>,
    pub indent: Option<usize>,
    pub symbols: String,
    pub source: Vec<String>,
}

/// 使う人が足した言語。言語は `&'static` で持ち回るので、作ったものは捨てない（拡張を読み直したときに、中身が同じなら
/// 前のものを使い回す）
#[derive(Default)]
struct Registry {
    /// いま使うもの（後から足したものが先）
    now: Vec<&'static Lang>,
    /// これまでに作ったもの
    made: Vec<&'static Lang>,
}

#[cfg(not(test))]
fn registry<T>(f: impl FnOnce(&mut Registry) -> T) -> T {
    static R: std::sync::Mutex<Registry> = std::sync::Mutex::new(Registry { now: Vec::new(), made: Vec::new() });
    f(&mut R.lock().unwrap_or_else(|e| e.into_inner()))
}

/// テストでは、同時に動くほかのテストと混ざらないように、スレッドごとに持つ
#[cfg(test)]
fn registry<T>(f: impl FnOnce(&mut Registry) -> T) -> T {
    thread_local!(static R: std::cell::RefCell<Registry> = std::cell::RefCell::default());
    R.with(|r| f(&mut r.borrow_mut()))
}

/// 使う人が足した言語（後から足したものが先）
pub fn custom() -> Vec<&'static Lang> {
    registry(|r| r.now.clone())
}

/// 使う人が足した言語を入れ替える（拡張を読み直すとき）
pub fn set_custom(v: Vec<&'static Lang>) {
    registry(|r| r.now = v);
}

/// 言語を足す。同じ名前のものがあれば置き換える
pub fn define(c: Custom) -> Result<&'static Lang, String> {
    let plain = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    let grammar = c.grammar.unwrap_or_else(|| c.name.clone());
    // 文法の名前はフォルダの名前になるので、区切りや `..` を使わせない
    for n in [&c.name, &grammar] {
        if !plain(n) {
            return Err(tr!(
                "Use only letters, digits, - and _ in the name of a language or a grammar: {name}",
                name = n
            ));
        }
    }
    if LANGS.iter().any(|l| l.name == c.name) {
        return Err(tr!("{name} is a built-in language", name = c.name));
    }
    let text = |s: String| -> &'static str { Box::leak(s.into_boxed_str()) };
    let texts = |v: Vec<String>| -> &'static [&'static str] { Box::leak(v.into_iter().map(text).collect()) };
    let new = Lang {
        name: text(c.name.clone()),
        label: text(c.label),
        grammar: text(grammar),
        server: text(c.name),
        exts: texts(c.exts.iter().map(|e| e.trim_start_matches('.').to_ascii_lowercase()).collect()),
        files: texts(c.files),
        rules: Some(Rules {
            comments: texts(c.comments),
            block_comment: c.block_comment.map(|(a, b)| (text(a), text(b))),
            block_quotes: texts(c.block_quotes),
            quotes: Box::leak(c.quotes.into_boxed_slice()),
            indent: c.indent.unwrap_or(2),
            symbols: text(c.symbols),
            interpreters: texts(c.interpreters),
            source: texts(c.source),
        }),
    };
    Ok(registry(|r| {
        let lang = match r.made.iter().find(|l| ***l == new) {
            Some(l) => *l,
            None => {
                let l: &'static Lang = Box::leak(Box::new(new));
                r.made.push(l);
                l
            }
        };
        r.now.retain(|l| l.name != lang.name);
        r.now.insert(0, lang);
        lang
    }))
}

/// 大きなファイルでも色を付けられる言語か（画面に見えている行だけを読むもの）
pub fn any_size(lang: &Lang) -> bool {
    crate::plainlang::reader(lang.grammar).is_some()
}

/// 名前の言語（足したものも）
pub fn named(name: &str) -> Option<&'static Lang> {
    LANGS.iter().find(|l| l.name == name).or_else(|| custom().into_iter().find(|l| l.name == name))
}

/// 使う人が足した言語の、編集の規則（同梱の言語なら None）
pub fn rules(name: &str) -> Option<&'static Rules> {
    if LANGS.iter().any(|l| l.name == name) {
        return None;
    }
    custom().into_iter().find(|l| l.name == name)?.rules.as_ref()
}

/// 言語サーバーの単位の名前の言語（足したものも）
pub fn server_lang(server: &str) -> Option<&'static Lang> {
    LANGS.iter().find(|l| l.server == server).or_else(|| custom().into_iter().find(|l| l.server == server))
}

/// すべての言語の名前（足したものも）
pub fn names() -> Vec<&'static str> {
    LANGS.iter().map(|l| l.name).chain(custom().into_iter().rev().map(|l| l.name)).collect()
}

/// 文法を同梱している言語（`grammars/` の下と同じ）
pub static LANGS: &[Lang] = &[
    lang("rust", "Rust", "rust", "rust", &["rs"], &[]),
    lang("toml", "TOML", "toml", "toml", &["toml"], &["Cargo.lock"]),
    lang("json", "JSON", "json", "json", &["json"], &[]),
    lang("python", "Python", "python", "python", &["py", "pyi", "pyw"], &[]),
    lang("javascript", "JavaScript", "javascript", "typescript", &["js", "mjs", "cjs"], &[]),
    lang("javascriptreact", "JSX", "javascript", "typescript", &["jsx"], &[]),
    lang("typescript", "TypeScript", "typescript", "typescript", &["ts", "mts", "cts"], &[]),
    lang("typescriptreact", "TSX", "tsx", "typescript", &["tsx"], &[]),
    // Steel の init.scm と同梱の拡張（リポジトリの scheme/）も Scheme。R6RS と R7RS のライブラリ（.sls、.sld）も
    lang("scheme", "Scheme", "scheme", "scheme", &["scm", "ss", "sls", "sld", "sps"], &[]),
    lang("emacs-lisp", "Emacs-Lisp", "elisp", "elisp", &["el"], &[".emacs", "_emacs"]),
    lang("commonlisp", "Lisp", "commonlisp", "commonlisp", &["lisp", "lsp", "cl", "asd"], &[".sbclrc", ".clisprc"]),
    lang("racket", "Racket", "racket", "racket", &["rkt", "rktd", "rktl"], &[]),
    // ClojureScript と EDN、Babashka も
    lang("clojure", "Clojure", "clojure", "clojure", &["clj", "cljs", "cljc", "cljd", "edn", "bb"], &[]),
    // 段落の中（強調、コード、リンク）は markdown_inline の文法を、コードブロックはその言語の文法を埋め込む
    lang("markdown", "Markdown", "markdown", "markdown", &["md", "markdown", "mkd", "mdown"], &[]),
    // シェル。LSP の languageId は shellscript。sh と zsh も bash の文法で（ほとんど同じ書き方なので）
    lang(
        "shellscript",
        "Shell",
        "bash",
        "bash",
        &["sh", "bash", "zsh"],
        &[
            ".bashrc",
            ".bash_profile",
            ".bash_aliases",
            ".bash_logout",
            ".profile",
            ".zshrc",
            ".zshenv",
            ".zprofile",
            ".zlogin",
        ],
    ),
    // `<?php` の外は HTML（埋め込む）。Markdown のコードブロックには PHP だけの文法（php_only）を使う
    lang("php", "PHP", "php", "php", &["php", "phtml"], &[]),
    // `<script>` の中は JavaScript（埋め込む）
    lang("html", "HTML", "html", "html", &["html", "htm", "xhtml"], &[]),
    // HTML の `<style>` の中にも埋め込む
    lang("css", "CSS", "css", "css", &["css"], &[]),
    // C#。LSP の languageId は csharp。文法のライブラリは c_sharp
    lang("csharp", "C#", "c_sharp", "csharp", &["cs", "csx"], &[]),
    // SCSS の文法は CSS の文法を広げたもの（問い合わせも CSS の分を重ねる）。LSP の languageId は scss
    lang("scss", "SCSS", "scss", "css", &["scss"], &[]),
    // Less も、CSS の文法を広げたもの
    lang("less", "Less", "less", "css", &["less"], &[]),
    // YAML。Markdown の front matter にも埋め込む
    lang("yaml", "YAML", "yaml", "yaml", &["yaml", "yml"], &[".clang-format", ".clang-tidy"]),
    lang("sql", "SQL", "sql", "sql", &["sql"], &[]),
    // AsciiDoc。段落の中（強調、等幅、リンク）は asciidoc_inline の文法を、`[source,rust]` のブロックはその言語の
    // 文法を埋め込む
    lang("asciidoc", "AsciiDoc", "asciidoc", "asciidoc", &["adoc", "asciidoc"], &[]),
    // LaTeX（tex）。LSP の languageId は latex。パッケージ（.sty）と文書クラス（.cls）も
    lang("latex", "LaTeX", "latex", "latex", &["tex", "sty", "cls", "ltx"], &[]),
    // Org。段落の中（強調、リンク、日付）は crate::org が読み、`#+begin_src rust` のブロックはその言語の文法を埋め込む
    lang("org", "Org", "org", "org", &["org"], &[]),
    // Dockerfile。`RUN` の中はシェル（埋め込む）。`Dockerfile.dev` のような名前は [`detect`] で見る
    lang("dockerfile", "Dockerfile", "dockerfile", "dockerfile", &["dockerfile", "containerfile"], DOCKERFILES),
    // Vim script（vimrc）。IdeaVim などの、vimrc と同じ書き方のものも
    lang(
        "vim",
        "Vim",
        "vim",
        "vim",
        &["vim"],
        &[
            ".vimrc",
            "_vimrc",
            "vimrc",
            ".gvimrc",
            "_gvimrc",
            "gvimrc",
            ".exrc",
            "_exrc",
            ".nvimrc",
            ".ideavimrc",
            ".vsvimrc",
            ".vrapperrc",
        ],
    ),
    // 差分とログは、文法のライブラリを使わずに 1 行ずつ読む（[`crate::plainlang`]）
    lang("diff", "Diff", "diff", "diff", &["diff", "patch", "rej"], &[]),
    lang("log", "Log", "log", "log", &["log"], &["syslog", "catalina.out", "nohup.out"]),
];

const DOCKERFILES: &[&str] = &["Dockerfile", "dockerfile", "Containerfile", "containerfile"];

/// 埋め込む言語の名前（```rust の `rust`、問い合わせの `markdown_inline` など）から、文法の名前を決める。
/// 言語の名前、文法の名前、モードラインの名前、拡張子のどれでもよい（大文字と小文字は区別しない）
pub fn injection_grammar(name: &str) -> Option<&'static str> {
    let name = name.trim().to_ascii_lowercase();
    let name = match name.as_str() {
        "markdown_inline" => return Some("markdown_inline"),
        "asciidoc_inline" => return Some("asciidoc_inline"),
        // PHP の `/** … */` の中（grammars/php が埋め込む）
        "phpdoc" => return Some("phpdoc"),
        // コードブロックの PHP は `<?php` を書かないことが多いので、PHP だけの文法（`<?php` があっても読める）
        "php" | "php_only" => return Some("php_only"),
        "shell" => "bash",
        "jsonc" | "json5" => "json",
        "python3" | "py3" => "python",
        "node" => "javascript",
        "latexmath" => "latex",
        "docker" => "dockerfile",
        "viml" | "vimscript" => "vim",
        // AsciiDoc の `[source,rust]`（`[source,rust,linenums]` も）は、2 つ目の項目が言語（`php`、`python3` などの
        // 言い換えも同じく読む）
        n => match n.strip_prefix("source,") {
            Some(rest) => {
                let lang = rest.split(',').next().unwrap_or("").trim();
                return if lang.is_empty() { None } else { injection_grammar(lang) };
            }
            None => n,
        },
    };
    let hit =
        |l: &Lang| l.name == name || l.grammar == name || l.label.eq_ignore_ascii_case(name) || l.exts.contains(&name);
    LANGS.iter().find(|l| hit(l)).or_else(|| custom().into_iter().find(|l| hit(l))).map(|l| l.grammar)
}

const fn lang(
    name: &'static str,
    label: &'static str,
    grammar: &'static str,
    server: &'static str,
    exts: &'static [&'static str],
    files: &'static [&'static str],
) -> Lang {
    Lang { name, label, grammar, server, exts, files, rules: None }
}

/// Lisp の仲間（括弧とコメントと記号の書き方が同じもの）
pub fn is_lisp(name: &str) -> bool {
    matches!(name, "scheme" | "emacs-lisp" | "commonlisp" | "racket" | "clojure")
}

/// ファイル名から言語を決める。使う人が足した言語を先に見る（同じ拡張子なら、そちらにする）
pub fn detect(path: &Path) -> Option<&'static Lang> {
    let name = path.file_name()?.to_str()?;
    let ext = path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase);
    let hit = |l: &Lang| l.files.contains(&name) || ext.as_deref().is_some_and(|e| l.exts.contains(&e));
    let found = custom().into_iter().find(|l| hit(l)).or_else(|| LANGS.iter().find(|l| hit(l)));
    found.or_else(|| {
        // Dockerfile.dev、app.log.1、app.log.2026-12-27、app.log-20261227
        let docker = DOCKERFILES.iter().any(|d| name.strip_prefix(d).is_some_and(|r| r.starts_with(['.', '-'])));
        let rotated = name.to_ascii_lowercase().rsplit_once(".log").is_some_and(|(_, r)| {
            r.starts_with(['.', '-', '_']) && r.chars().all(|c| c.is_ascii_digit() || ".-_".contains(c))
        });
        LANGS.iter().find(|l| (docker && l.name == "dockerfile") || (rotated && l.name == "log"))
    })
}

/// `#!` の行の、動かすプログラムの名前から言語を決める（ファイル名で決まらないとき。emacs の
/// interpreter-mode-alist と同じ）。`#!/usr/bin/env -S python3 -u` のような env も読む
pub fn detect_shebang(line: &str) -> Option<&'static Lang> {
    let rest = line.strip_prefix("#!")?.trim();
    let mut words = rest.split_whitespace();
    let mut prog = words.next()?.rsplit('/').next()?;
    if prog == "env" {
        // env の後の、- で始まる引数（-S など）と、NAME=値 は飛ばす
        prog = words.find(|w| !w.starts_with('-') && !w.contains('='))?;
        prog = prog.rsplit('/').next()?;
    }
    // python3.12 → python、node22 → node
    let base = prog.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
    let runs =
        |l: &&'static Lang| l.rules.as_ref().is_some_and(|r| r.interpreters.iter().any(|i| *i == prog || *i == base));
    if let Some(l) = custom().into_iter().find(runs) {
        return Some(l);
    }
    let name = match base {
        "sh" | "bash" | "zsh" | "dash" | "ksh" | "mksh" | "ash" => "shellscript",
        "python" | "pypy" => "python",
        "node" | "nodejs" | "deno" | "bun" => "javascript",
        "ts-node" | "tsx" => "typescript",
        "php" => "php",
        "guile" | "chibi-scheme" | "gosh" | "csi" | "steel" => "scheme",
        "racket" => "racket",
        "sbcl" | "clisp" | "ecl" | "ros" => "commonlisp",
        "bb" | "clojure" | "clj" => "clojure",
        "emacs" => "emacs-lisp",
        _ => return None,
    };
    LANGS.iter().find(|l| l.name == name)
}

/// ハイライトの名前を色の番号にまとめる。色を付けない名前（variable、property、operator、punctuation など）は NONE
pub fn face_of(name: &str) -> u8 {
    let mut parts = name.split('.');
    let head = parts.next().unwrap_or("");
    let sub: Vec<&str> = parts.collect();
    match (head, sub.as_slice()) {
        ("comment", _) => face::COMMENT,
        ("string", ["special", "key", ..]) => face::TYPE,
        ("string", ["special", ..]) => face::CONSTANT,
        ("string" | "character", _) => face::STRING,
        ("keyword" | "conditional" | "repeat" | "include" | "exception", _) => face::KEYWORD,
        ("variable", ["builtin", ..]) => face::KEYWORD,
        ("function" | "method", ["macro", ..]) => face::ATTRIBUTE,
        ("function" | "method", _) => face::FUNCTION,
        ("type" | "constructor" | "module" | "namespace", _) => face::TYPE,
        ("constant" | "number" | "boolean" | "float" | "escape", _) => face::CONSTANT,
        ("attribute" | "label", _) => face::ATTRIBUTE,
        // JSX のタグの名前（コンポーネントは型のようなもの）
        ("tag", _) => face::TYPE,
        // 文書（Markdown。emacs の markdown-mode に合わせる）
        ("markup", ["heading", n, ..]) => face::heading(n.parse().unwrap_or(1)),
        ("markup", ["heading"]) => face::HEADING,
        ("markup", ["strong", ..]) => face::STRONG,
        ("markup", ["italic", ..]) => face::EMPHASIS,
        ("markup", ["strikethrough", ..]) => face::STRIKE,
        ("markup", ["link", "url", ..]) => face::STRING,
        ("markup", ["link", "label", ..]) => face::MARKUP,
        ("markup", ["link", ..]) => face::LINK,
        ("markup", ["raw", ..]) => face::CONSTANT,
        ("markup", ["quote", ..]) => face::STRING,
        ("markup", ["list", "checked" | "unchecked", ..]) => face::KEYWORD,
        ("markup", ["list" | "delimiter", ..]) => face::MARKUP,
        _ => face::NONE,
    }
}

/// 文法が、この tree-sitter で読めるか
fn check_abi(language: &Language) -> Result<(), String> {
    let range = tree_sitter::MIN_COMPATIBLE_LANGUAGE_VERSION..=tree_sitter::LANGUAGE_VERSION;
    if range.contains(&language.abi_version()) {
        return Ok(());
    }
    Err(tr!(
        "It does not match this version of tree-sitter (ABI of the grammar: {abi}, supported: {min} to {max})",
        abi = language.abi_version(),
        min = range.start(),
        max = range.end()
    ))
}

/// 文法を探す場所
#[derive(Clone, Default)]
pub struct Dirs {
    /// 同梱の文法のライブラリ（`syake_grammar_<名前>`）のあるフォルダ
    libs: Vec<PathBuf>,
    /// 使う人が置いた文法のフォルダ（`~/.config/syake/grammars`。その下の `<名前>/`）
    user: Option<PathBuf>,
}

/// 読み込んだ文法と、コンパイルしたハイライトの問い合わせ
pub struct Grammar {
    language: Language,
    query: Query,
    /// 問い合わせの capture の番号 → 色の番号
    faces: Vec<u8>,
    /// 埋め込みの問い合わせ（無ければ埋め込まない）
    injections: Option<Injections>,
}

/// 文法のライブラリの返す文字列（問い合わせ）を読む
///
/// # Safety
/// 関数は syake-grammar の取り決めのとおりのものであること
unsafe fn query_text(f: HighlightsFn, what: &str) -> Result<&'static str, String> {
    let mut len = 0usize;
    // SAFETY: 書き込める len を渡す。返る文字列はライブラリの中にあり、ライブラリは閉じない
    let src = unsafe { std::slice::from_raw_parts(f(&mut len), len) };
    std::str::from_utf8(src)
        .map_err(|e| tr!("The {what} query is not UTF-8: {error}", what = syake_i18n::text(what), error = e))
}

impl Grammar {
    /// 文法のライブラリが書き出した関数から作る（問い合わせのコンパイルに数十 ms かかる）。
    ///
    /// # Safety
    /// 関数は syake-grammar の取り決めのとおりのものであること
    pub unsafe fn from_exports(
        abi: AbiFn,
        lang: LanguageFn,
        highlights: HighlightsFn,
        injections: Option<InjectionsFn>,
    ) -> Result<Self, String> {
        // SAFETY: 取り決めのとおりの関数（引数は無い）
        let v = unsafe { abi() };
        if v != syake_grammar::ABI {
            return Err(tr!(
                "The version of the interface does not match (library: {library}, syake: {syake})",
                library = v,
                syake = syake_grammar::ABI
            ));
        }
        // SAFETY: tree-sitter の CLI が作った言語の関数
        let language = Language::new(unsafe { tree_sitter_language::LanguageFn::from_raw(lang) });
        check_abi(&language)?;
        // SAFETY: 取り決めのとおりの関数
        let src = unsafe { query_text(highlights, "highlight") }?;
        let inj = match injections {
            // SAFETY: 取り決めのとおりの関数
            Some(f) => Some(unsafe { query_text(f, "injection") }?),
            None => None,
        };
        Self::from_parts(language, src, inj)
    }

    /// 言語と問い合わせの文字列から作る
    pub fn from_parts(language: Language, highlights: &str, injections: Option<&str>) -> Result<Self, String> {
        let query =
            Query::new(&language, highlights).map_err(|e| tr!("Error in the highlight query: {error}", error = e))?;
        let faces = query.capture_names().iter().map(|n| face_of(n)).collect();
        let injections = injections.map(|src| Injections::new(&language, src)).transpose()?;
        Ok(Self { language, query, faces, injections })
    }

    /// 文法のライブラリを `dirs` から探して読み込む。同梱のものに無ければ、使う人のフォルダから
    pub fn load(name: &str, dirs: &Dirs) -> Result<Self, String> {
        let file = libloading::library_filename(format!("syake_grammar_{name}"));
        let Some(path) = dirs.libs.iter().map(|d| d.join(&file)).find(|p| p.is_file()) else {
            if let Some(user) = &dirs.user
                && !LANGS.iter().any(|l| l.grammar == name)
            {
                return Self::load_user(name, &user.join(name));
            }
            let dirs: Vec<String> = dirs.libs.iter().map(|d| d.display().to_string()).collect();
            return Err(tr!(
                "{file} was not found (looked in: {dirs})",
                file = file.to_string_lossy(),
                dirs = dirs.join(&tr!(", "))
            ));
        };
        let err = |e: libloading::Error| format!("{}: {e}", path.display());
        // SAFETY: 文法のライブラリは実行ファイルと一緒に置いたもの（読み込むと、その初期化のコードが動く）。
        // 関数の型は取り決めのとおり
        unsafe {
            let lib = libloading::Library::new(&path).map_err(err)?;
            let abi = *lib.get::<AbiFn>(syake_grammar::SYM_ABI).map_err(err)?;
            let lang = *lib.get::<LanguageFn>(syake_grammar::SYM_LANGUAGE).map_err(err)?;
            let highlights = *lib.get::<HighlightsFn>(syake_grammar::SYM_HIGHLIGHTS).map_err(err)?;
            // 埋め込みの問い合わせは無くてもよい
            let injections = lib.get::<InjectionsFn>(syake_grammar::SYM_INJECTIONS).ok().map(|f| *f);
            let g = Self::from_exports(abi, lang, highlights, injections)
                .map_err(|e| format!("{}: {e}", path.display()))?;
            // 言語の表と問い合わせの文字列はライブラリの中にあり、構文木が使い続けるので、ライブラリは閉じない
            std::mem::forget(lib);
            Ok(g)
        }
    }

    /// 使う人が置いた文法を、フォルダ `dir`（`grammars/zig` など）から読み込む。tree-sitter の文法のリポジトリを
    /// 写して `tree-sitter build` した形のまま読めるように、ライブラリは `tree_sitter_<名前>` を書き出すふつうの
    /// もの、問い合わせは `highlights.scm` と `injections.scm`（無くてもよい）の、フォルダの直下か `queries/` の
    /// もの（直下が先）を使う
    pub fn load_user(name: &str, dir: &Path) -> Result<Self, String> {
        let ext = std::env::consts::DLL_EXTENSION;
        let files = [
            format!("{name}.{ext}"),
            format!("libtree-sitter-{name}.{ext}"),
            format!("tree-sitter-{name}.{ext}"),
            format!("parser.{ext}"),
            // macOS でも .so で作る道具がある（nvim など）
            format!("{name}.so"),
            "parser.so".to_string(),
        ];
        let Some(path) = files.iter().map(|f| dir.join(f)).find(|p| p.is_file()) else {
            return Err(tr!(
                "There is no grammar library in {dir} (put {file} there)",
                dir = dir.display(),
                file = files[0]
            ));
        };
        let query = |file: &str| {
            [dir.join(file), dir.join("queries").join(file)]
                .into_iter()
                .find(|p| p.is_file())
                .map(|p| std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display())))
                .transpose()
        };
        let highlights = query("highlights.scm")?
            .ok_or_else(|| tr!("There is no highlights.scm in {dir} or its queries folder", dir = dir.display()))?;
        let injections = query("injections.scm")?;
        let symbol = format!("tree_sitter_{}\0", name.replace('-', "_"));
        let err = |e: libloading::Error| format!("{}: {e}", path.display());
        // SAFETY: 使う人が自分の設定のフォルダに置き、init.scm で名前を書いたもの（init.scm と同じく信じる）。
        // 関数の型は tree-sitter の CLI の決まり
        let language = unsafe {
            let lib = libloading::Library::new(&path).map_err(err)?;
            let f = *lib.get::<LanguageFn>(symbol.as_bytes()).map_err(err)?;
            // 言語の表はライブラリの中にあるので、閉じない
            std::mem::forget(lib);
            Language::new(tree_sitter_language::LanguageFn::from_raw(f))
        };
        check_abi(&language)?;
        Self::from_parts(language, &highlights, injections.as_deref()).map_err(|e| format!("{}: {e}", dir.display()))
    }

    /// 解析する（`old` があれば、それを使って差分だけ）。`budget` で終わらなければ None
    fn parse<'a>(
        &self,
        parser: &mut Parser,
        mut chunk: impl FnMut(usize) -> &'a [u8],
        old: Option<&Tree>,
        budget: Duration,
    ) -> Result<Option<Tree>, String> {
        parser.set_language(&self.language).map_err(|e| e.to_string())?;
        let end = Instant::now() + budget;
        let mut progress = |_: &tree_sitter::ParseState| {
            if Instant::now() < end { ControlFlow::Continue(()) } else { ControlFlow::Break(()) }
        };
        let opts = tree_sitter::ParseOptions::new().progress_callback(&mut progress);
        let tree = parser.parse_with_options(&mut |b, _| chunk(b), old, Some(opts));
        if tree.is_none() {
            // 打ち切った解析の続きから始めないように
            parser.reset();
        }
        Ok(tree)
    }

    /// 範囲 `range` の、バイトごとの色の番号（埋め込みは含まない）
    fn highlight(&self, tree: &Tree, src: Src, range: Range<usize>) -> Vec<u8> {
        let mut cursor = QueryCursor::new();
        cursor.set_byte_range(range.clone());
        // #match? などの述語が、ノードの文字列を求める
        let text = |n: Node| std::iter::once(src.bytes(n.byte_range()));
        let mut caps = cursor.captures(&self.query, tree.root_node(), text);
        // (先頭, 末尾, パターンの番号, 色)
        let mut items: Vec<(usize, usize, usize, u8)> = Vec::new();
        while let Some((m, i)) = caps.next() {
            let c = m.captures()[*i];
            let f = self.faces[c.index as usize];
            if f != face::NONE {
                items.push((c.node.start_byte(), c.node.end_byte(), m.pattern_index, f));
            }
        }
        // 外側から内側へ塗る（内側の色が勝つ）。同じ範囲なら、問い合わせの中で先に書いた方だけを使う
        items.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)).then(a.2.cmp(&b.2)));
        let mut faces = vec![face::NONE; range.len()];
        let mut last = None;
        for (s, e, _, f) in items {
            if last == Some((s, e)) {
                continue;
            }
            last = Some((s, e));
            let (s, e) = (s.clamp(range.start, range.end) - range.start, e.clamp(range.start, range.end) - range.start);
            faces[s..e].fill(f);
        }
        faces
    }
}

/// 解析した文字列（バッファか、埋め込んだ所の中身）
#[derive(Clone, Copy)]
enum Src<'a> {
    Buf(&'a Buffer),
    Bytes(&'a [u8]),
}

impl<'a> Src<'a> {
    fn bytes(self, r: Range<usize>) -> Cow<'a, [u8]> {
        match self {
            Src::Buf(b) => Cow::Owned(b.slice(r).into_bytes()),
            Src::Bytes(s) => Cow::Borrowed(&s[r.start.min(s.len())..r.end.min(s.len())]),
        }
    }
}

/// 埋め込みの問い合わせ（tree-sitter の injections.scm の流儀。grammars/abi の説明）
struct Injections {
    query: Query,
    /// `@injection.content` と `@injection.language` の capture の番号
    content: Option<u32>,
    language: Option<u32>,
    /// パターンごとの設定（`#set!`）
    patterns: Vec<InjSettings>,
}

#[derive(Default)]
struct InjSettings {
    /// 決まった言語（`#set! injection.language "名前"`）
    language: Option<String>,
    /// 子のノードも含めて解析する（`#set! injection.include-children`。無ければ、名前のある子を除く）
    include_children: bool,
    /// 埋め込んだ所の、元の言語の色を消す（`#set! injection.replace`。syake の取り決め）
    replace: bool,
    /// 見つけた所をまとめて 1 つとして解析する（`#set! injection.combined`。PHP の `<?php` の外の HTML など）。
    /// syake では、画面に見えている範囲の分をまとめる
    combined: bool,
}

/// 埋め込む所
struct Site {
    language: String,
    /// 中身のノードの範囲
    range: Range<usize>,
    /// 解析する範囲（子を除いたもの。`range` の中）
    ranges: Vec<Range<usize>>,
    replace: bool,
}

impl Injections {
    fn new(language: &Language, src: &str) -> Result<Self, String> {
        let query = Query::new(language, src).map_err(|e| tr!("Error in the injection query: {error}", error = e))?;
        let patterns = (0..query.pattern_count())
            .map(|i| {
                let mut s = InjSettings::default();
                for p in query.property_settings(i) {
                    match &*p.key {
                        "injection.language" => s.language = p.value.as_deref().map(str::to_string),
                        "injection.include-children" => s.include_children = true,
                        "injection.replace" => s.replace = true,
                        "injection.combined" => s.combined = true,
                        _ => {}
                    }
                }
                s
            })
            .collect();
        Ok(Self {
            content: query.capture_index_for_name("injection.content"),
            language: query.capture_index_for_name("injection.language"),
            query,
            patterns,
        })
    }

    /// 範囲 `range` に重なる、埋め込む所
    fn sites(&self, tree: &Tree, src: Src, range: Range<usize>) -> Vec<Site> {
        let mut cursor = QueryCursor::new();
        cursor.set_byte_range(range);
        let text = |n: Node| std::iter::once(src.bytes(n.byte_range()));
        let mut ms = cursor.matches(&self.query, tree.root_node(), text);
        let mut out: Vec<Site> = Vec::new();
        // まとめる所（パターンの番号と言語 → out の中の位置）
        let mut combined: HashMap<(usize, String), usize> = HashMap::new();
        while let Some(m) = ms.next() {
            let set = &self.patterns[m.pattern_index];
            let mut language = set.language.clone();
            let mut nodes = Vec::new();
            for c in m.captures() {
                if Some(c.index) == self.language {
                    language = Some(String::from_utf8_lossy(&src.bytes(c.node.byte_range())).into_owned());
                } else if Some(c.index) == self.content {
                    nodes.push(c.node);
                }
            }
            let Some(language) = language else { continue };
            for n in nodes {
                let ranges = if set.include_children { vec![n.byte_range()] } else { without_children(n) };
                if ranges.is_empty() {
                    continue;
                }
                if set.combined
                    && let Some(&i) = combined.get(&(m.pattern_index, language.clone()))
                {
                    let site = &mut out[i];
                    site.range = site.range.start.min(n.start_byte())..site.range.end.max(n.end_byte());
                    site.ranges.extend(ranges);
                    continue;
                }
                if set.combined {
                    combined.insert((m.pattern_index, language.clone()), out.len());
                }
                out.push(Site { language: language.clone(), range: n.byte_range(), ranges, replace: set.replace });
            }
        }
        // まとめた所の範囲は、前から順に（解析する範囲は重ならず、並んでいること）
        for i in combined.into_values() {
            let r = &mut out[i].ranges;
            r.sort_by_key(|r| r.start);
            r.dedup();
        }
        out
    }
}

/// ノードの範囲から、名前のある子（Markdown の段落の中の、引用の `> ` など）を除いた範囲
fn without_children(n: Node) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut at = n.start_byte();
    let mut c = n.walk();
    for ch in n.named_children(&mut c) {
        if ch.start_byte() > at {
            out.push(at..ch.start_byte());
        }
        at = at.max(ch.end_byte());
    }
    if n.end_byte() > at {
        out.push(at..n.end_byte());
    }
    out
}

/// 埋め込みの入れ子の深さの上限（Markdown の中の ```markdown の中の段落、まで）
const MAX_DEPTH: usize = 3;

/// 埋め込んだ所の構文木を、使わなくなってから覚えておく回数（問い合わせの回数。ウィンドウごとに数える）
const INJ_KEEP: u64 = 32;

/// 埋め込んだ所の中身（文法、文字列、解析する範囲。範囲は中身の先頭から）
#[derive(PartialEq, Eq, Hash)]
struct InjKey {
    grammar: &'static str,
    text: Arc<[u8]>,
    ranges: Vec<Range<usize>>,
}

/// 埋め込んだ所の構文木（バッファごと）。中身が同じなら使い回し、しばらく使わなければ捨てる。
/// 中身が変われば、その所だけを解析し直す（差分の再解析はしない。段落やコードブロックは小さいので）
#[derive(Default)]
struct InjCache {
    /// 構文木と、最後に使った回
    map: HashMap<InjKey, (Tree, u64)>,
    tick: u64,
}

impl InjCache {
    fn tree(&mut self, parser: &mut Parser, g: &Grammar, key: InjKey) -> Option<Tree> {
        if let Some((t, used)) = self.map.get_mut(&key) {
            *used = self.tick;
            return Some(t.clone());
        }
        parser.set_language(&g.language).ok()?;
        let whole = key.ranges.len() == 1 && key.ranges[0] == (0..key.text.len());
        let ranges: Vec<tree_sitter::Range> =
            if whole { Vec::new() } else { key.ranges.iter().map(|r| ts_range(&key.text, r)).collect() };
        parser.set_included_ranges(&ranges).ok()?;
        let t = parser.parse(&*key.text, None)?;
        self.map.insert(key, (t.clone(), self.tick));
        Some(t)
    }

    fn sweep(&mut self) {
        let tick = self.tick;
        self.map.retain(|_, (_, used)| *used + INJ_KEEP >= tick);
    }
}

fn ts_range(text: &[u8], r: &Range<usize>) -> tree_sitter::Range {
    tree_sitter::Range {
        start_byte: r.start,
        end_byte: r.end,
        start_point: point_in(text, r.start),
        end_point: point_in(text, r.end),
    }
}

/// 文字列の中のバイトの位置の、行と桁（バイト）
fn point_in(text: &[u8], at: usize) -> Point {
    let before = &text[..at];
    let row = before.iter().filter(|&&b| b == b'\n').count();
    let column = at - before.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
    Point { row, column }
}

/// 読み込んだ文法（言語ごとに 1 度だけ読み込む。読めなかったことも覚えておく）
type Cell = Arc<OnceLock<Result<Arc<Grammar>, String>>>;

/// 編集スレッドで、差分の再解析に使ってよい時間。超えたら裏で行う
const EDIT_BUDGET: Duration = Duration::from_millis(50);
/// 裏での 1 度の解析に使ってよい時間。超えたら、そのバッファの色付けをやめる
const PARSE_BUDGET: Duration = Duration::from_secs(20);

/// 裏のスレッドでの解析の結果
pub struct Parsed {
    pub buf: u32,
    round: u64,
    /// 構文木（None なら、時間がかかりすぎた）
    result: Result<(Arc<Grammar>, Option<Tree>), String>,
    /// 解析にかかった時間
    took: Duration,
}

/// バッファの構文の状態
pub struct Syntax {
    pub lang: &'static Lang,
    buf: u32,
    /// 解析を始めるたびに変える（古い解析の結果を捨てるため）
    round: u64,
    state: State,
    /// 差分の再解析に時間がかかるので、裏で行う
    slow: bool,
    /// 裏で差分の再解析をしている間の編集（済んだら、新しい構文木に当てる）。その間の色は、前の構文木の位置を
    /// ずらして付ける
    pending: Option<Vec<PointEdit>>,
    /// 埋め込んだ所の構文木
    inj: InjCache,
    /// Org の文書の TODO の語（読んだときの版と）
    org: Option<(Version, crate::org::Words)>,
}

impl Syntax {
    /// Org の文書の TODO の語（変わったときだけ読み直す）
    fn org_words(&mut self, buf: &Buffer) -> crate::org::Words {
        let v = buf.version();
        if let Some((at, w)) = &self.org
            && *at == v
        {
            return w.clone();
        }
        let text = buf.text();
        let w = crate::org::Words::of(text.lines());
        self.org = Some((v, w.clone()));
        w
    }
}

enum State {
    /// 構文木を作らずに、1 行ずつ読む（差分とログ）
    Lines(crate::plainlang::Reader),
    /// 裏で文法を読み込み、全体を解析している
    Loading,
    Ready {
        grammar: Arc<Grammar>,
        tree: Tree,
        /// 編集を当てて位置をずらしただけで、まだ再解析していない
        stale: bool,
    },
    /// 文法を読み込めなかった
    Failed,
    /// 解析に時間がかかりすぎるので、やめた
    TooSlow,
}

/// 構文のハイライトの全体（編集スレッドが持つ）
pub struct Highlighter {
    /// 文法のライブラリを探す場所
    dirs: Dirs,
    grammars: HashMap<&'static str, Cell>,
    /// 差分の再解析に使う（編集スレッドで）
    parser: Parser,
    /// 埋め込んだ所の解析に使う（解析する範囲を変えるので、`parser` とは分ける）
    inj_parser: Parser,
    /// 埋め込むために、裏で読み込み始めた文法
    loading: HashSet<&'static str>,
    loads: Vec<std::thread::JoinHandle<()>>,
    round: u64,
    tx: mpsc::Sender<Parsed>,
    rx: mpsc::Receiver<Parsed>,
    /// 裏で動いている解析の数
    jobs: usize,
    /// 裏の解析が済んだら、編集スレッドを起こす
    wake: Option<Arc<dyn Fn() + Send + Sync>>,
    /// 文法を読み込めなかったことを知らせた言語
    reported: HashSet<&'static str>,
    /// いま色を付けている Org の文書の TODO の語
    org: crate::org::Words,
    /// 解析に使ってよい時間（編集スレッド、裏）
    budgets: (Duration, Duration),
}

/// 実行ファイルのあるフォルダ。リンクはたどる（Homebrew は `bin/` にリンクを張り、macOS の `current_exe` は
/// リンクの側のパスを返す）
fn dir_of(exe: &Path) -> Option<PathBuf> {
    let real = exe.canonicalize().map(|p| syake_protocol::project::simplify(&p));
    real.as_deref().unwrap_or(exe).parent().map(Path::to_path_buf)
}

/// 文法のライブラリを探すフォルダ。配布物では実行ファイルの隣の `grammars/`、`cargo build` では実行ファイルと同じフォルダ
fn grammar_dirs(exe: &Path) -> Vec<PathBuf> {
    dir_of(exe).map(|d| vec![d.join("grammars"), d]).unwrap_or_default()
}

impl Highlighter {
    /// 文法のライブラリを `libs` から探す
    pub fn new(libs: Vec<PathBuf>) -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            dirs: Dirs { libs, user: None },
            grammars: HashMap::new(),
            parser: Parser::new(),
            inj_parser: Parser::new(),
            loading: HashSet::new(),
            loads: Vec::new(),
            round: 0,
            tx,
            rx,
            jobs: 0,
            wake: None,
            reported: HashSet::new(),
            org: Default::default(),
            budgets: (EDIT_BUDGET, PARSE_BUDGET),
        }
    }

    /// テスト用: 解析に使ってよい時間（編集スレッド、裏）を変える
    #[cfg(test)]
    pub fn set_budgets(&mut self, edit: Duration, parse: Duration) {
        self.budgets = (edit, parse);
    }

    /// 文法のライブラリの置き場所
    pub fn default_dirs() -> Vec<PathBuf> {
        std::env::current_exe().map(|p| grammar_dirs(&p)).unwrap_or_default()
    }

    /// 使う人が置いた文法のフォルダ
    pub fn set_user_dir(&mut self, dir: PathBuf) {
        self.dirs.user = Some(dir);
    }

    /// 使う人が置いた文法のフォルダ
    pub fn user_dir(&self) -> Option<&Path> {
        self.dirs.user.as_deref()
    }

    /// 文法を読み込んである（作り直しても、起動し直すまでは前のものを使う）
    pub fn is_loaded(&self, name: &str) -> bool {
        self.grammars.get(name).is_some_and(|c| matches!(c.get(), Some(Ok(_))))
    }

    /// 読み込めなかった文法を忘れる（置き直してから、拡張を読み直したとき）
    pub fn forget_failed(&mut self) {
        self.grammars.retain(|_, c| !matches!(c.get(), Some(Err(_))));
        let left = &self.grammars;
        self.loading.retain(|n| left.contains_key(n));
        self.reported.clear();
    }

    pub fn set_wake(&mut self, wake: Arc<dyn Fn() + Send + Sync>) {
        self.wake = Some(wake);
    }

    /// 言語の文法を使えるかもしれない（探す場所があるか、読み込んである）。テストのエディタは探す場所を持たない
    pub fn available(&self, lang: &Lang) -> bool {
        crate::plainlang::reader(lang.grammar).is_some()
            || !self.dirs.libs.is_empty()
            || self.grammars.contains_key(lang.grammar)
            || (lang.rules.is_some() && self.dirs.user.is_some())
    }

    /// 文法を読み込めなかったことを、まだ知らせていなければ true（言語ごとに 1 度だけ知らせる）
    pub fn report_once(&mut self, lang: &'static Lang) -> bool {
        self.reported.insert(lang.grammar)
    }

    /// テスト用: 文法を読み込んだことにする
    #[cfg(test)]
    pub fn insert(&mut self, name: &'static str, g: Grammar) {
        let cell = OnceLock::new();
        let _ = cell.set(Ok(Arc::new(g)));
        self.grammars.insert(name, Arc::new(cell));
    }

    /// バッファの解析を裏で始める。済んだら [`Highlighter::poll`] で受け取る
    pub fn start(&mut self, lang: &'static Lang, buf_id: u32, buf: &mut Buffer) -> Syntax {
        self.round += 1;
        let lines = crate::plainlang::reader(lang.grammar);
        // スナップショットから後の編集を溜めておき、解析が済んだら構文木に当てる
        buf.track_points(lines.is_none());
        let mut syn = Syntax {
            lang,
            buf: buf_id,
            round: self.round,
            state: lines.map_or(State::Loading, State::Lines),
            slow: false,
            pending: None,
            inj: InjCache::default(),
            org: None,
        };
        if lines.is_none() {
            self.spawn(&mut syn, buf.snapshot(), None);
        }
        syn
    }

    /// 裏で解析する（`old` があれば、それを使って差分だけ）
    fn spawn(&mut self, syn: &mut Syntax, snap: Snapshot, old: Option<Tree>) {
        let (lang, buf, round) = (syn.lang, syn.buf, syn.round);
        let cell = self.grammars.entry(lang.grammar).or_default().clone();
        let dirs = self.dirs.clone();
        let tx = self.tx.clone();
        let wake = self.wake.clone();
        let budget = self.budgets.1;
        self.jobs += 1;
        let job = move || {
            let g = cell.get_or_init(|| Grammar::load(lang.grammar, &dirs).map(Arc::new)).clone();
            let at = Instant::now();
            let result = g.and_then(|g| {
                let tree = g.parse(&mut Parser::new(), |b| snap.chunk_at(b), old.as_ref(), budget)?;
                Ok((g, tree))
            });
            let _ = tx.send(Parsed { buf, round, result, took: at.elapsed() });
            if let Some(w) = wake {
                w();
            }
        };
        if let Err(e) = std::thread::Builder::new().name("syntax".into()).spawn(job) {
            log!("構文の解析のスレッドを作れない: {e}");
        }
    }

    /// 済んだ解析の結果（無ければ空）
    pub fn poll(&mut self) -> Vec<Parsed> {
        let out: Vec<Parsed> = self.rx.try_iter().collect();
        self.jobs -= out.len();
        out
    }

    /// テスト用: 裏の解析と、埋め込むための文法の読み込みが、すべて済むまで待つ
    #[cfg(test)]
    pub fn wait(&mut self) -> Vec<Parsed> {
        for h in self.loads.drain(..) {
            h.join().expect("文法の読み込みのスレッド");
        }
        let mut out = Vec::new();
        while self.jobs > 0 {
            let p = self.rx.recv_timeout(std::time::Duration::from_secs(10)).expect("解析が終わらない");
            self.jobs -= 1;
            out.push(p);
        }
        out
    }

    /// 解析の結果を構文の状態に入れる（解析の後の編集を当てて、差分の再解析をする）。
    /// 古い解析の結果なら何もせずに Ok(false)。文法を読めなければ Err（理由）
    pub fn finish(&mut self, syn: &mut Syntax, p: Parsed, buf: &mut Buffer) -> Result<bool, String> {
        if p.round != syn.round {
            return Ok(false);
        }
        match p.result {
            Ok((grammar, Some(mut tree))) => {
                // 裏で差分の再解析をしていた間の編集を、新しい構文木にも当てる
                let edits = syn.pending.take().unwrap_or_default();
                for e in &edits {
                    tree.edit(&input_edit(e));
                }
                // 速く済むようになったら（書きかけの所を閉じたなど）、編集スレッドに戻す
                syn.slow &= p.took > self.budgets.0;
                syn.state = State::Ready { grammar, tree, stale: !edits.is_empty() };
                self.sync(syn, buf);
                Ok(true)
            }
            Ok((_, None)) => {
                syn.state = State::TooSlow;
                syn.pending = None;
                buf.track_points(false);
                Err(tr!("parsing takes too long"))
            }
            Err(e) => {
                syn.state = State::Failed;
                buf.track_points(false);
                Err(e)
            }
        }
    }

    /// 溜まった編集を構文木に当てて、位置をずらすだけ（再解析はしない。描画の前に）。
    /// キー入力から描画までを短くするため、色は古い構文木のまま（ずらした位置で）付け、
    /// 再解析は描画を送った後に `sync` で行う（§7-1）
    pub fn shift(&mut self, syn: &mut Syntax, buf: &mut Buffer) {
        let State::Ready { tree, stale, .. } = &mut syn.state else { return };
        let edits = buf.take_point_edits();
        for e in &edits {
            tree.edit(&input_edit(e));
        }
        *stale |= !edits.is_empty();
        if let Some(p) = &mut syn.pending {
            p.extend(edits);
        }
    }

    /// 溜まった編集を構文木に当てて、差分の再解析をする。再解析したら true。時間がかかるなら、裏で始めて false
    /// （済んだら [`Highlighter::poll`] で受け取る）
    pub fn sync(&mut self, syn: &mut Syntax, buf: &mut Buffer) -> bool {
        self.shift(syn, buf);
        if syn.pending.is_some() {
            return false;
        }
        let State::Ready { grammar, tree, stale } = &mut syn.state else { return false };
        if !*stale {
            return false;
        }
        if !syn.slow {
            match grammar.parse(&mut self.parser, |b| buf.chunk_at(b), Some(tree), self.budgets.0) {
                Ok(Some(t)) => {
                    *tree = t;
                    *stale = false;
                    return true;
                }
                Ok(None) => syn.slow = true,
                Err(_) => {
                    *stale = false;
                    return false;
                }
            }
        }
        let old = tree.clone();
        syn.pending = Some(Vec::new());
        self.spawn(syn, buf.snapshot(), Some(old));
        false
    }

    /// 範囲 `range` の、バイトごとの色の番号（構文木がまだ無ければ None）。埋め込んだ所の色も重ねる
    pub fn highlight(&mut self, syn: &mut Syntax, buf: &Buffer, range: Range<usize>) -> Option<Vec<u8>> {
        if let State::Lines(read) = &syn.state {
            return Some(line_faces(*read, buf, range));
        }
        let State::Ready { grammar, tree, .. } = &syn.state else { return None };
        // 構文木の複製は参照を数えるだけ
        let (g, t) = (grammar.clone(), tree.clone());
        syn.inj.tick += 1;
        self.org = if syn.lang.name == "org" { syn.org_words(buf) } else { Default::default() };
        let faces = self.layer(&mut syn.inj, &g, &t, Src::Buf(buf), range, 0);
        syn.inj.sweep();
        Some(faces)
    }

    /// 1 つの言語の分の色に、範囲に重なる埋め込みの色を重ねる（入れ子にも）
    fn layer(
        &mut self,
        cache: &mut InjCache,
        g: &Grammar,
        tree: &Tree,
        src: Src,
        range: Range<usize>,
        depth: usize,
    ) -> Vec<u8> {
        let mut faces = g.highlight(tree, src, range.clone());
        let Some(inj) = &g.injections else { return faces };
        if depth >= MAX_DEPTH {
            return faces;
        }
        for site in inj.sites(tree, src, range.clone()) {
            let (lo, hi) = (site.range.start.max(range.start), site.range.end.min(range.end));
            if lo >= hi {
                continue;
            }
            // 文法ではなく、自分で読むもの（Org の段落の中）
            if site.language.starts_with("org_") {
                let text = src.bytes(site.range.clone());
                let own =
                    std::str::from_utf8(&text).ok().and_then(|t| crate::org::highlight(&site.language, t, &self.org));
                for (i, f) in own.iter().flatten().enumerate().map(|(i, f)| (site.range.start + i, *f)) {
                    if f != face::NONE && (lo..hi).contains(&i) {
                        faces[i - range.start] = f;
                    }
                }
                continue;
            }
            let Some(name) = injection_grammar(&site.language) else { continue };
            if let Some(read) = crate::plainlang::reader(name) {
                let text = src.bytes(site.range.clone());
                let own = std::str::from_utf8(&text).map(|t| crate::plainlang::faces(read, t)).unwrap_or_default();
                for r in &site.ranges {
                    for i in r.start.max(lo)..r.end.min(hi) {
                        let f = own.get(i - site.range.start).copied().unwrap_or(face::NONE);
                        // 色の無い所も、コードブロックの色ではなく地の色に
                        faces[i - range.start] = f;
                    }
                }
                continue;
            }
            let Some(sub) = self.injected(name) else { continue };
            // 中身を取り出して、その中の位置で解析する（中身が同じなら、前の構文木を使い回す）
            let base = site.range.start;
            let text: Arc<[u8]> = src.bytes(site.range.clone()).into();
            let ranges = site.ranges.iter().map(|r| r.start - base..r.end - base).collect();
            let key = InjKey { grammar: name, text: text.clone(), ranges };
            let Some(sub_tree) = cache.tree(&mut self.inj_parser, &sub, key) else { continue };
            let sub_faces = self.layer(cache, &sub, &sub_tree, Src::Bytes(&text), lo - base..hi - base, depth + 1);
            // 解析した範囲（子を除いた所）にだけ重ねる。replace なら、色の無い所も元の色を消す
            for r in &site.ranges {
                for i in r.start.max(lo)..r.end.min(hi) {
                    let f = sub_faces[i - lo];
                    if site.replace || f != face::NONE {
                        faces[i - range.start] = f;
                    }
                }
            }
        }
        faces
    }

    /// 文字列 `text` を言語 `name` の文法で色付けする（Markdown のプレビューのコードブロック）。文法をまだ
    /// 読み込んでいなければ None（裏で読み込み始め、済んだら編集スレッドを起こす。描き直すと色が付く）
    pub fn snippet(&mut self, name: &'static str, text: &str) -> Option<Vec<u8>> {
        if let Some(read) = crate::plainlang::reader(name) {
            return Some(crate::plainlang::faces(read, text));
        }
        let g = self.injected(name)?;
        let mut cache = InjCache::default();
        let bytes: Arc<[u8]> = text.as_bytes().into();
        let key = InjKey { grammar: name, text: bytes.clone(), ranges: std::iter::once(0..text.len()).collect() };
        let tree = cache.tree(&mut self.inj_parser, &g, key)?;
        Some(self.layer(&mut cache, &g, &tree, Src::Bytes(&bytes), 0..text.len(), 0))
    }

    /// 埋め込む言語の文法（読み込んであれば）。まだなら裏で読み込み始め、済んだら編集スレッドを起こす
    /// （描き直すと色が付く）
    fn injected(&mut self, name: &'static str) -> Option<Arc<Grammar>> {
        if let Some(r) = self.grammars.get(name).and_then(|c| c.get()) {
            return r.as_ref().ok().cloned();
        }
        // テストのエディタは探す場所を持たない。読み込み始めていれば待つ
        if (self.dirs.libs.is_empty() && self.dirs.user.is_none()) || !self.loading.insert(name) {
            return None;
        }
        let cell = self.grammars.entry(name).or_default().clone();
        let dirs = self.dirs.clone();
        let wake = self.wake.clone();
        let job = move || {
            if let Err(e) = cell.get_or_init(|| Grammar::load(name, &dirs).map(Arc::new)) {
                log!("埋め込む言語の文法 {name} を読み込めない: {e}");
            }
            if let Some(w) = wake {
                w();
            }
        };
        match std::thread::Builder::new().name("syntax".into()).spawn(job) {
            Ok(h) => self.loads.push(h),
            Err(e) => log!("文法を読み込むスレッドを作れない: {e}"),
        }
        None
    }
}

/// 1 行ずつ読む言語の、範囲 `range` の色。前後の行も見る（差分の見出しを見分けるため）。とても長い行では、近くだけ
fn line_faces(read: crate::plainlang::Reader, buf: &Buffer, range: Range<usize>) -> Vec<u8> {
    const NEAR: usize = 16 << 10;
    let (first, last) = (buf.line_of(range.start), buf.line_of(range.end));
    let mut from = buf.line_start(first.saturating_sub(1)).max(range.start.saturating_sub(NEAR));
    let mut to = buf.line_end(last + 1).min(range.end + NEAR);
    while !buf.is_char_boundary(from) {
        from += 1;
    }
    while !buf.is_char_boundary(to) {
        to -= 1;
    }
    crate::plainlang::faces(read, &buf.slice(from..to))[range.start - from..range.end - from].to_vec()
}

/// [`Syntax::place_name`] の名前の長さの上限（文字）
const NAME_LIMIT: usize = 48;

fn children(n: Node<'_>) -> Vec<Node<'_>> {
    (0..n.child_count()).filter_map(|i| n.child(i as _)).collect()
}

/// 関数やクラスなどを定義している節なら、その名前の節
fn definition_name(n: Node<'_>) -> Option<Node<'_>> {
    let kind = n.kind();
    let is_function = |v: Node| v.kind().contains("function");
    match kind {
        "impl_item" => return n.child_by_field_name("type"),
        // const f = () => {} と { f: () => {} }
        "variable_declarator" => {
            return n.child_by_field_name("name").filter(|_| n.child_by_field_name("value").is_some_and(is_function));
        }
        "pair" => {
            return n.child_by_field_name("key").filter(|_| n.child_by_field_name("value").is_some_and(is_function));
        }
        _ => {}
    }
    const DEFINES: &[&str] = &[
        "function",
        "method",
        "class",
        "struct",
        "enum",
        "union",
        "trait",
        "interface",
        "module",
        "mod_item",
        "namespace",
        "macro",
        "constructor",
        "destructor",
        "record",
        "property_decl",
        "procedure",
        "trigger",
    ];
    if !DEFINES.iter().any(|k| kind.contains(k))
        || ["call", "expression", "invocation"].iter().any(|k| kind.contains(k))
    {
        return None;
    }
    if let Some(name) = n.child_by_field_name("name") {
        return Some(name);
    }
    // 名前に印の無い文法（SQL と Vim script）
    let first = |n, kind: &str| children(n).into_iter().find(|c| c.kind() == kind);
    match kind {
        "create_function" | "create_procedure" | "create_trigger" => first(n, "object_reference"),
        "function_definition" => first(n, "function_declaration")?.child(0),
        _ => None,
    }
}

impl Syntax {
    /// `pos` の 1 バイトの括弧と対になる括弧の位置（構文木で、その括弧を最初か最後の子に持つノードの、反対の端の子）。
    /// 構文木が無いか、括弧が構文木の 1 つの字句でなければ（文字列やコメントの中など）None
    pub fn bracket_pair(&self, pos: usize) -> Option<usize> {
        let State::Ready { tree, .. } = &self.state else { return None };
        let node = tree.root_node().descendant_for_byte_range(pos, pos + 1)?;
        if node.byte_range() != (pos..pos + 1) {
            return None;
        }
        let parent = node.parent()?;
        let n = parent.child_count();
        if n < 2 {
            return None;
        }
        let (first, last) = (parent.child(0)?, parent.child(n - 1)?);
        let other = if first.id() == node.id() {
            last
        } else if last.id() == node.id() {
            first
        } else {
            return None;
        };
        (other.byte_range().len() == 1).then_some(other.start_byte())
    }

    /// `pos` が文字列（文字リテラルも）やコメントの中か（引用符やコメントの印そのものは外と見る）。
    /// 構文木が無いか、その辺りが構文木で読めていなければ（書きかけの文字列など）None
    pub fn in_string_or_comment(&self, pos: usize) -> Option<bool> {
        let State::Ready { tree, .. } = &self.state else { return None };
        let mut node = Some(tree.root_node().descendant_for_byte_range(pos, pos)?);
        while let Some(n) = node {
            if n.is_error() || n.is_missing() {
                return None;
            }
            let kind = n.kind();
            if (kind.contains("string") || kind.contains("comment") || kind.contains("char"))
                && n.start_byte() < pos
                && pos < n.end_byte()
            {
                return Some(true);
            }
            node = n.parent();
        }
        Some(false)
    }

    /// `pos` のある関数、クラス、見出しなどの名前（`Editor::render`、`3.1 設定` など。emacs の which-function-mode）。
    /// 定義は外側のものから順につなぎ、見出しはいちばん内側のものだけにする
    pub fn place_name(&self, pos: usize, buf: &Buffer) -> Option<String> {
        let State::Ready { tree, .. } = &self.state else { return None };
        let root = tree.root_node();
        let point = pos;
        let mut pos = pos.min(root.end_byte().saturating_sub(1));
        // 行の終わりは、その行の最後の文字の所とみなす
        if pos > 0 && buf.slice(pos..buf.next_char(pos)) == "\n" {
            let before = buf.prev_char(pos);
            pos = if buf.slice(before..pos) == "\n" { pos } else { before };
        }
        let text = |n: Node| {
            let s = buf.slice(n.start_byte()..n.end_byte().min(n.start_byte() + NAME_LIMIT * 4).min(buf.len_bytes()));
            s.lines().next().unwrap_or("").trim().to_string()
        };
        let mut chain = Vec::new();
        let mut node = Some(root.descendant_for_byte_range(pos, pos)?);
        while let Some(n) = node {
            chain.push(n);
            node = n.parent();
        }
        // いちばん外（文書の全体）は除く
        chain.pop();
        let name = match self.lang.name {
            "markdown" => {
                let section = chain.iter().find(|n| n.kind() == "section")?;
                // 下線の見出しは、節を作らない
                let mut heads =
                    children(*section).into_iter().filter(|c| c.kind().ends_with("_heading") && c.start_byte() <= pos);
                heads.next_back().map(text)?.trim_matches(['#', ' ']).to_string()
            }
            "org" => {
                let section = chain.iter().find(|n| n.kind() == "section")?;
                let head = section.child_by_field_name("headline")?;
                let item = head.child_by_field_name("item").map(text)?;
                // TODO などの語を除く
                let todo =
                    item.split_once(' ').filter(|(w, _)| w.len() > 3 && w.chars().all(|c| c.is_ascii_uppercase()));
                todo.map_or(item.clone(), |(_, rest)| rest.trim().to_string())
            }
            "latex" => {
                let kinds = ["part", "chapter", "section", "subsection", "subsubsection", "paragraph", "subparagraph"];
                let n = chain.iter().find(|n| kinds.contains(&n.kind()))?;
                text(n.child_by_field_name("text")?).trim_matches(['{', '}']).to_string()
            }
            // 節は入れ子にならないので、前の見出しを探す
            "asciidoc" => {
                let mut n = chain.last().copied();
                loop {
                    let s = text(n?);
                    let rest = s.trim_start_matches('=');
                    if rest.len() < s.len() && rest.starts_with(' ') {
                        break rest.trim().to_string();
                    }
                    n = n?.prev_sibling();
                }
            }
            "toml" => {
                let n = chain.iter().find(|n| n.kind().starts_with("table"))?;
                text(*n).trim_matches(['[', ']']).to_string()
            }
            l if is_lisp(l) => {
                let form = chain.last().filter(|n| point <= n.end_byte())?;
                let s = buf.slice(form.start_byte()..form.end_byte().min(form.start_byte() + NAME_LIMIT * 4));
                let mut words = s.strip_prefix('(')?.split(|c: char| c.is_whitespace() || "()[]".contains(c));
                let head = words.next().filter(|w| w.starts_with("def") || w.contains("/def"))?;
                let name = words.find(|w| !w.is_empty() && !w.starts_with('^'))?.trim_start_matches('\'').to_string();
                // 名前の無いもの（`(define-values (a b) …)` など）でも、始めの語を出す
                Some(name).filter(|n| *n != head)?
            }
            l => {
                let names: Vec<String> = chain
                    .iter()
                    .rev()
                    .filter(|n| point <= n.end_byte())
                    .filter_map(|n| definition_name(*n).map(text))
                    .collect();
                // 型の引数は除く（`Vec<T>` は `Vec`）
                let plain = names.iter().map(|n| n.split('<').next().unwrap_or(n).trim()).filter(|n| !n.is_empty());
                plain.collect::<Vec<_>>().join(if matches!(l, "rust" | "php") { "::" } else { "." })
            }
        };
        let mut short: String = name.chars().take(NAME_LIMIT).collect();
        if short.len() < name.len() {
            short.push('…');
        }
        (!short.is_empty()).then_some(short)
    }

    /// `pos` を含む文字列やコメントの始まり（外なら `Some(None)`）。構文木が無いか、その辺りが読めていなければ None
    pub fn string_or_comment_start(&self, pos: usize) -> Option<Option<usize>> {
        if !self.in_string_or_comment(pos)? {
            return Some(None);
        }
        let State::Ready { tree, .. } = &self.state else { return None };
        let mut node = Some(tree.root_node().descendant_for_byte_range(pos, pos)?);
        let mut start = None;
        while let Some(n) = node {
            let k = n.kind();
            if (k.contains("string") || k.contains("comment") || k.contains("char")) && n.start_byte() < pos {
                start = Some(n.start_byte());
            }
            node = n.parent();
        }
        Some(start)
    }

    /// `range` に掛かるコメントの範囲（前から順に）。構文木が無ければ None。
    /// 節の名前は文法ごとに違う（Go は `comment`、Rust は `line_comment` と `block_comment`）ので、`comment` を
    /// 含むかで見る。中の節（Rust の `doc_comment` など）には降りない
    pub fn comments(&self, range: Range<usize>) -> Option<Vec<Range<usize>>> {
        let State::Ready { tree, .. } = &self.state else { return None };
        let mut out = Vec::new();
        let mut cur = tree.walk();
        'walk: loop {
            let n = cur.node();
            let hit = n.start_byte() < range.end && n.end_byte() > range.start;
            let comment = n.is_named() && n.kind().contains("comment");
            if hit && comment {
                out.push(n.byte_range());
            }
            if hit && !comment && cur.goto_first_child() {
                continue;
            }
            while !cur.goto_next_sibling() {
                if !cur.goto_parent() {
                    break 'walk;
                }
            }
        }
        Some(out)
    }

    /// 解析に時間がかかりすぎるので、やめた
    pub fn too_slow(&self) -> bool {
        matches!(self.state, State::TooSlow)
    }

    /// 文法を読み込めなかった
    pub fn failed(&self) -> bool {
        matches!(self.state, State::Failed)
    }

    /// 構文木がある（テスト用）
    #[cfg(test)]
    pub fn is_ready(&self) -> bool {
        matches!(self.state, State::Ready { .. })
    }

    /// 構文木の S 式（テスト用。差分の再解析が全体の解析と同じになるかを確かめる）
    #[cfg(test)]
    pub fn sexp(&self) -> Option<String> {
        match &self.state {
            State::Ready { tree, .. } => Some(tree.root_node().to_sexp()),
            _ => None,
        }
    }
}

fn point(p: (usize, usize)) -> Point {
    Point { row: p.0, column: p.1 }
}

fn input_edit(e: &PointEdit) -> InputEdit {
    InputEdit {
        start_byte: e.start,
        old_end_byte: e.old_end,
        new_end_byte: e.new_end,
        start_position: point(e.start_point),
        old_end_position: point(e.old_end_point),
        new_end_position: point(e.new_end_point),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// テスト用: Rust の文法（動的ライブラリではなく、テストに直接リンクしたもの）
    pub(crate) fn rust_grammar() -> Grammar {
        // SAFETY: syake-grammar-rust が取り決めのとおりに書き出した関数
        unsafe {
            Grammar::from_exports(
                syake_grammar_rust::syake_grammar_abi,
                syake_grammar_rust::syake_grammar_language,
                syake_grammar_rust::syake_grammar_highlights,
                None,
            )
        }
        .unwrap()
    }

    fn rust_highlighter() -> Highlighter {
        let mut h = Highlighter::new(vec![]);
        h.insert("rust", rust_grammar());
        h
    }

    fn rust() -> &'static Lang {
        detect(Path::new("a.rs")).unwrap()
    }

    /// 範囲の色を、(文字列, 色) の並びにする（色の無いところは除く）
    fn spans(text: &str, faces: &[u8]) -> Vec<(String, u8)> {
        let mut out: Vec<(String, u8)> = Vec::new();
        let mut start = 0;
        for i in 1..=faces.len() {
            if i == faces.len() || faces[i] != faces[start] {
                if faces[start] != face::NONE {
                    out.push((text[start..i].to_string(), faces[start]));
                }
                start = i;
            }
        }
        out
    }

    #[test]
    fn 言語の判定() {
        let name = |p: &str| detect(Path::new(p)).map(|l| l.name);
        assert_eq!(name("src/main.rs"), Some("rust"));
        assert_eq!(name("A.RS"), Some("rust"));
        assert_eq!(name("Cargo.toml"), Some("toml"));
        assert_eq!(name("Cargo.lock"), Some("toml"));
        assert_eq!(name("x/package.json"), Some("json"));
        assert_eq!(name("t.py"), Some("python"));
        assert_eq!(name("a.js"), Some("javascript"));
        assert_eq!(name("a.MJS"), Some("javascript"));
        assert_eq!(name("a.jsx"), Some("javascriptreact"));
        assert_eq!(name("a.ts"), Some("typescript"));
        assert_eq!(name("a.d.ts"), Some("typescript"));
        assert_eq!(name("a.tsx"), Some("typescriptreact"));
        assert_eq!(name("a.scss"), Some("scss"));
        assert_eq!(name(".github/workflows/ci.yml"), Some("yaml"));
        assert_eq!(name("q.SQL"), Some("sql"));
        assert_eq!(name("README.adoc"), Some("asciidoc"));
        assert_eq!(name("paper.tex"), Some("latex"));
        assert_eq!(name("my.sty"), Some("latex"));
        assert_eq!(name("notes.org"), Some("org"));
        // ファイル名で決まらなければ、先頭の #! から
        let sb = |line: &str| detect_shebang(line).map(|l| l.name);
        assert_eq!(sb("#!/bin/sh"), Some("shellscript"));
        assert_eq!(sb("#!/usr/bin/env bash"), Some("shellscript"));
        assert_eq!(sb("#!/usr/bin/env -S python3.12 -u"), Some("python"));
        assert_eq!(sb("#! /usr/local/bin/node"), Some("javascript"));
        assert_eq!(sb("#!/usr/bin/env FOO=1 php"), Some("php"));
        assert_eq!(sb("#!/usr/bin/perl"), None);
        assert_eq!(sb("echo hi"), None);
        // JSX は JavaScript の文法を使い、JavaScript と TypeScript は 1 つのサーバーを共有する
        let l = detect(Path::new("a.jsx")).unwrap();
        assert_eq!((l.grammar, l.server), ("javascript", "typescript"));
        assert_eq!(name("init.scm"), Some("scheme"));
        assert_eq!(name("lib.SLD"), Some("scheme"));
        assert_eq!(name("init.el"), Some("emacs-lisp"));
        assert_eq!(name(".emacs"), Some("emacs-lisp"));
        assert_eq!(name("README.md"), Some("markdown"));
        assert_eq!(name("install.sh"), Some("shellscript"));
        assert_eq!(name("a.zsh"), Some("shellscript"));
        assert_eq!(name(".zshrc"), Some("shellscript"));
        assert_eq!(name("x/.bashrc"), Some("shellscript"));
        assert_eq!(name("index.php"), Some("php"));
        assert_eq!(name("index.html"), Some("html"));
        assert_eq!(name("a.HTM"), Some("html"));
        assert_eq!(name("style.css"), Some("css"));
        assert_eq!(name("Program.cs"), Some("csharp"));
        assert_eq!(name("a.markdown"), Some("markdown"));
        assert_eq!(name("Makefile"), None);
        for (file, want) in [
            ("a.diff", "diff"),
            ("0001-x.patch", "diff"),
            ("Dockerfile", "dockerfile"),
            ("Dockerfile.dev", "dockerfile"),
            ("api.Dockerfile", "dockerfile"),
            ("Containerfile", "dockerfile"),
            (".vimrc", "vim"),
            ("_vimrc", "vim"),
            ("a.vim", "vim"),
            ("app.log", "log"),
            ("app.log.1", "log"),
            ("app.LOG.2026-12-27", "log"),
            ("app.log-20261227", "log"),
        ] {
            assert_eq!(name(file), Some(want), "{file}");
        }
        assert_eq!(name("app.log.gz"), None);
        assert_eq!(name("a.login"), None);
        assert_eq!(name("Dockerfiles"), None);
    }

    #[test]
    fn ハイライトの名前と色() {
        assert_eq!(face_of("keyword"), face::KEYWORD);
        assert_eq!(face_of("keyword.function"), face::KEYWORD);
        assert_eq!(face_of("variable.builtin"), face::KEYWORD);
        assert_eq!(face_of("variable"), face::NONE);
        assert_eq!(face_of("variable.parameter"), face::NONE);
        assert_eq!(face_of("function.macro"), face::ATTRIBUTE);
        assert_eq!(face_of("function.method"), face::FUNCTION);
        assert_eq!(face_of("string.special.key"), face::TYPE);
        assert_eq!(face_of("string.special"), face::CONSTANT);
        assert_eq!(face_of("comment.documentation"), face::COMMENT);
        assert_eq!(face_of("punctuation.bracket"), face::NONE);
        assert_eq!(face_of("markup.heading"), face::HEADING);
        assert_eq!(face_of("markup.strong"), face::STRONG);
        assert_eq!(face_of("markup.italic"), face::EMPHASIS);
        assert_eq!(face_of("markup.strikethrough"), face::STRIKE);
        assert_eq!(face_of("markup.link"), face::LINK);
        assert_eq!(face_of("markup.link.url"), face::STRING);
        assert_eq!(face_of("markup.link.label"), face::MARKUP);
        assert_eq!(face_of("markup.raw.block"), face::CONSTANT);
        assert_eq!(face_of("markup.quote"), face::STRING);
        assert_eq!(face_of("markup.list"), face::MARKUP);
        assert_eq!(face_of("markup.list.checked"), face::KEYWORD);
        assert_eq!(face_of("markup.delimiter"), face::MARKUP);
    }

    #[test]
    fn 埋め込む言語の名前から文法を決める() {
        for (name, want) in [
            ("rust", Some("rust")),
            ("rs", Some("rust")),
            ("Rust", Some("rust")),
            ("py", Some("python")),
            ("python3", Some("python")),
            ("js", Some("javascript")),
            ("jsx", Some("javascript")),
            ("ts", Some("typescript")),
            ("tsx", Some("tsx")),
            ("jsonc", Some("json")),
            ("toml", Some("toml")),
            ("scheme", Some("scheme")),
            ("elisp", Some("elisp")),
            ("emacs-lisp", Some("elisp")),
            ("lisp", Some("commonlisp")),
            ("racket", Some("racket")),
            ("clj", Some("clojure")),
            ("less", Some("less")),
            ("phpdoc", Some("phpdoc")),
            ("md", Some("markdown")),
            ("markdown_inline", Some("markdown_inline")),
            ("bash", Some("bash")),
            ("sh", Some("bash")),
            ("shell", Some("bash")),
            ("zsh", Some("bash")),
            ("shellscript", Some("bash")),
            ("php", Some("php_only")),
            ("PHP", Some("php_only")),
            ("phtml", Some("php")),
            ("html", Some("html")),
            ("HTML", Some("html")),
            ("css", Some("css")),
            ("csharp", Some("c_sharp")),
            ("cs", Some("c_sharp")),
            ("C#", Some("c_sharp")),
            ("scss", Some("scss")),
            ("sql", Some("sql")),
            ("yaml", Some("yaml")),
            ("yml", Some("yaml")),
            ("toml", Some("toml")),
            ("asciidoc_inline", Some("asciidoc_inline")),
            ("adoc", Some("asciidoc")),
            ("latex", Some("latex")),
            ("tex", Some("latex")),
            ("latexmath", Some("latex")),
            // AsciiDoc の `[source,rust]` の属性の値
            ("source,rust", Some("rust")),
            ("source, Python ,linenums", Some("python")),
            ("source,php", Some("php_only")),
            ("source,", None),
        ] {
            assert_eq!(injection_grammar(name), want, "{name}");
        }
    }

    /// テスト用: Markdown の文法（ブロックと段落の中）。問い合わせは grammars/markdown* のもの
    fn markdown_highlighter() -> Highlighter {
        let mut h = rust_highlighter();
        let md = Grammar::from_parts(
            tree_sitter_md::LANGUAGE.into(),
            include_str!("../../../grammars/markdown/queries/highlights.scm"),
            Some(include_str!("../../../grammars/markdown/queries/injections.scm")),
        );
        let inline = Grammar::from_parts(
            tree_sitter_md::INLINE_LANGUAGE.into(),
            include_str!("../../../grammars/markdown-inline/queries/highlights.scm"),
            Some(include_str!("../../../grammars/markdown-inline/queries/injections.scm")),
        );
        h.insert("markdown", md.unwrap());
        h.insert("markdown_inline", inline.unwrap());
        h
    }

    /// `text` の中の `word`（`nth` 番目）の色がすべて `want` か
    fn face_of_word(text: &str, faces: &[u8], word: &str, nth: usize) -> Vec<u8> {
        let at = text.match_indices(word).nth(nth).unwrap_or_else(|| panic!("{word} が無い")).0;
        faces[at..at + word.len()].to_vec()
    }

    #[test]
    fn markdown_の段落の中とコードブロックに_埋め込んだ言語の色を付ける() {
        let mut h = markdown_highlighter();
        let text = "# 見出し *強調*

本文の `code` と **太字**

> 引用の **太
> 字**

| 列 | `x` |
|---|---|

```rust
fn main() {}
```

```php
echo 1;
```
";
        let mut buf = Buffer::from_text(text);
        let md = detect(Path::new("a.md")).unwrap();
        let mut syn = h.start(md, 1, &mut buf);
        for p in h.wait() {
            assert_eq!(h.finish(&mut syn, p, &mut buf), Ok(true));
        }
        let all = h.highlight(&mut syn, &buf, 0..buf.len_bytes()).unwrap();
        let is = |word: &str, nth: usize, want: u8| {
            let got = face_of_word(text, &all, word, nth);
            assert!(got.iter().all(|f| *f == want), "{word} の色が {want} でない: {got:?}");
        };
        is("#", 0, face::MARKUP);
        // 見出しの中の強調は斜体、ほかは見出しの色のまま（ブロックの色に、段落の中の色を重ねる）
        is("見出し", 0, face::HEADING);
        is("強調", 0, face::EMPHASIS);
        is("本文の", 0, face::NONE);
        is("code", 0, face::CONSTANT);
        is("`", 0, face::MARKUP);
        is("太字", 0, face::STRONG);
        // 行をまたぐ太字。引用の `> ` は段落の中の文法では解析しない（印の色のまま）
        is("太", 1, face::STRONG);
        is("字", 1, face::STRONG);
        is("> ", 1, face::MARKUP);
        is("引用の", 0, face::STRING);
        // 表のセルの中も
        is("列", 0, face::STRONG);
        is("x", 0, face::CONSTANT);
        // 言語の分かるコードブロックは、その言語の色だけになる（コードブロックの定数の色を消す）
        is("rust", 0, face::TYPE);
        is("fn", 0, face::KEYWORD);
        is("main", 0, face::FUNCTION);
        is("()", 0, face::NONE);
        // 文法の無い言語（テストでは PHP の文法を読み込んでいない）は、コードブロックの定数の色
        is("echo 1;", 0, face::CONSTANT);
        // 範囲を限っても、その範囲の分は同じ
        let at = text.find("fn main").unwrap();
        let r = at + 3..at + 9;
        assert_eq!(h.highlight(&mut syn, &buf, r.clone()).unwrap(), all[r]);
    }

    #[test]
    fn combined_の埋め込みは_見えている所をまとめて1つとして解析する() {
        // 段落の中の文法を、段落をまとめて埋め込むようにした Markdown（PHP の `<?php` の外の HTML と同じ形）
        let mut h = markdown_highlighter();
        let md = Grammar::from_parts(
            tree_sitter_md::LANGUAGE.into(),
            include_str!("../../../grammars/markdown/queries/highlights.scm"),
            Some(
                "((inline) @injection.content (#set! injection.language \"markdown_inline\") (#set! injection.combined))",
            ),
        );
        h.insert("markdown", md.unwrap());
        let text = "a *b\n\nc* d\n\n> e\n> f *g*\n";
        let mut buf = Buffer::from_text(text);
        let mut syn = h.start(detect(Path::new("a.md")).unwrap(), 1, &mut buf);
        for p in h.wait() {
            h.finish(&mut syn, p, &mut buf).unwrap();
        }
        let faces = h.highlight(&mut syn, &buf, 0..buf.len_bytes()).unwrap();
        assert_eq!(syn.inj.map.len(), 1, "3 つの段落を 1 つとして解析する");
        let key = syn.inj.map.keys().next().unwrap();
        assert_eq!(key.ranges.len(), 4, "段落 3 つ（引用の 2 行目の `> ` を除く）: {:?}", key.ranges);
        // 段落をまたいだ強調（まとめて解析したので）。引用の `> ` は除いたまま
        assert_eq!(face_of_word(text, &faces, "b", 0), vec![face::EMPHASIS]);
        assert_eq!(face_of_word(text, &faces, "c", 0), vec![face::EMPHASIS]);
        assert_eq!(face_of_word(text, &faces, "> ", 1), vec![face::MARKUP; 2]);
        assert_eq!(face_of_word(text, &faces, "g", 0), vec![face::EMPHASIS]);
    }

    #[test]
    fn 埋め込んだ所の構文木は_中身が同じなら使い回し_使わなくなれば捨てる() {
        let mut h = markdown_highlighter();
        let text = "a *b*

```rust
fn f() {}
```
";
        let mut buf = Buffer::from_text(text);
        let mut syn = h.start(detect(Path::new("a.md")).unwrap(), 1, &mut buf);
        for p in h.wait() {
            h.finish(&mut syn, p, &mut buf).unwrap();
        }
        let all = 0..buf.len_bytes();
        h.highlight(&mut syn, &buf, all.clone()).unwrap();
        assert_eq!(syn.inj.map.len(), 2, "段落とコードブロック");
        h.highlight(&mut syn, &buf, all).unwrap();
        assert_eq!(syn.inj.map.len(), 2, "中身が同じなら使い回す");
        // コードブロックの中を変えると、その所だけ解析し直す（古いものはしばらく残る）
        let at = text.find("{}").unwrap();
        buf.edit(at..at, " 1 ");
        h.sync(&mut syn, &mut buf);
        let faces = h.highlight(&mut syn, &buf, 0..buf.len_bytes()).unwrap();
        assert_eq!(syn.inj.map.len(), 3);
        let t = buf.text();
        assert_eq!(face_of_word(&t, &faces, "1", 0), vec![face::CONSTANT]);
        for _ in 0..=INJ_KEEP {
            h.highlight(&mut syn, &buf, 0..buf.len_bytes()).unwrap();
        }
        assert_eq!(syn.inj.map.len(), 2, "使わなくなったものは捨てる");
        // 画面に見えていない所は解析しない
        let mut syn2 = h.start(detect(Path::new("a.md")).unwrap(), 2, &mut buf);
        for p in h.wait() {
            h.finish(&mut syn2, p, &mut buf).unwrap();
        }
        h.highlight(&mut syn2, &buf, 0..3).unwrap();
        assert_eq!(syn2.inj.map.len(), 1, "見えている段落だけ");
    }

    #[test]
    fn 全体を裏で解析し_画面の範囲だけ色を付ける() {
        let mut h = rust_highlighter();
        let text = "// c\nfn main() {\n    let s = \"x\";\n    println!(\"{s}\");\n}\n";
        let mut buf = Buffer::from_text(text);
        let mut syn = h.start(rust(), 1, &mut buf);
        assert!(h.highlight(&mut syn, &buf, 0..buf.len_bytes()).is_none(), "解析が済むまでは色が無い");
        for p in h.wait() {
            assert_eq!(h.finish(&mut syn, p, &mut buf), Ok(true));
        }
        let all = h.highlight(&mut syn, &buf, 0..buf.len_bytes()).unwrap();
        let got = spans(text, &all);
        for want in [
            ("// c".to_string(), face::COMMENT),
            ("fn".into(), face::KEYWORD),
            ("main".into(), face::FUNCTION),
            ("let".into(), face::KEYWORD),
            ("\"x\"".into(), face::STRING),
            ("println!".into(), face::ATTRIBUTE),
        ] {
            assert!(got.contains(&want), "{want:?} が無い: {got:?}");
        }
        // 範囲を限ると、その範囲の分だけ（2 行目）
        let r = buf.line_start(1)..buf.line_end(1);
        let part = h.highlight(&mut syn, &buf, r.clone()).unwrap();
        assert_eq!(part.len(), r.len());
        assert_eq!(part, all[r]);
    }

    #[test]
    fn 差分の再解析に時間がかかれば_裏で行う() {
        let mut h = rust_highlighter();
        let mut buf = Buffer::from_text(&"fn a() { b(1); }\n".repeat(2000));
        let mut syn = h.start(rust(), 1, &mut buf);
        let done = |h: &mut Highlighter, syn: &mut Syntax, buf: &mut Buffer| {
            for p in h.wait() {
                h.finish(syn, p, buf).unwrap();
            }
        };
        done(&mut h, &mut syn, &mut buf);
        // 編集スレッドでは時間が足りない
        h.set_budgets(Duration::ZERO, PARSE_BUDGET);
        buf.edit(0..0, "struct S;\n");
        assert!(!h.sync(&mut syn, &mut buf), "裏で始める");
        assert!(syn.slow && syn.pending.is_some());
        // その間の編集と色（前の構文木の位置をずらしたもの）
        buf.edit(0..0, "// c\n");
        assert!(!h.sync(&mut syn, &mut buf), "裏の解析は 1 つだけ");
        let at = buf.text().find("fn").unwrap();
        assert_eq!(h.highlight(&mut syn, &buf, at..at + 2).unwrap(), [face::KEYWORD; 2]);
        while h.jobs > 0 {
            done(&mut h, &mut syn, &mut buf);
        }
        let mut h2 = rust_highlighter();
        let mut syn2 = h2.start(rust(), 2, &mut buf);
        done(&mut h2, &mut syn2, &mut buf);
        assert_eq!(syn.sexp(), syn2.sexp());
        // 裏でも終わらなければ、やめる
        h2.set_budgets(Duration::ZERO, Duration::ZERO);
        let mut syn = h2.start(rust(), 3, &mut buf);
        let p = h2.wait().pop().unwrap();
        assert!(h2.finish(&mut syn, p, &mut buf).is_err() && syn.too_slow());
    }

    #[test]
    fn 解析の間の編集も_差分の再解析も_全体の解析と同じ構文木になる() {
        let mut h = rust_highlighter();
        let mut buf = Buffer::from_text("fn a() {}\n");
        let mut syn = h.start(rust(), 1, &mut buf);
        // 解析が済む前の編集（2 行にまたがる置き換え、日本語を含む）
        buf.edit(3..4, "bc");
        buf.edit(buf.len_bytes()..buf.len_bytes(), "// 日本語\nstruct S;\n");
        for p in h.wait() {
            h.finish(&mut syn, p, &mut buf).unwrap();
        }
        let fresh = |buf: &mut Buffer| {
            let mut h2 = rust_highlighter();
            let mut s2 = h2.start(rust(), 2, buf);
            for p in h2.wait() {
                h2.finish(&mut s2, p, buf).unwrap();
            }
            s2.sexp().unwrap()
        };
        assert_eq!(syn.sexp(), Some(fresh(&mut buf)));
        // 構文木ができた後の編集（差分の再解析）
        let at = buf.text().find("struct").unwrap();
        buf.edit(at..at, "enum E { A }\n");
        buf.undo();
        buf.edit(0..0, "/* x\n */\n");
        h.sync(&mut syn, &mut buf);
        assert_eq!(syn.sexp(), Some(fresh(&mut buf)));
    }

    #[test]
    fn 古い解析の結果は捨てる() {
        let mut h = rust_highlighter();
        let mut buf = Buffer::from_text("fn a() {}\n");
        let old = h.start(rust(), 1, &mut buf);
        let mut new = h.start(rust(), 1, &mut buf);
        for p in h.wait() {
            let stale = p.round == old.round;
            assert_eq!(h.finish(&mut new, p, &mut buf), Ok(!stale), "古い方の結果は使わない");
        }
        assert!(new.is_ready());
    }

    #[cfg(unix)]
    #[test]
    fn 実行ファイルのリンクをたどって文法を探す() {
        let t = std::env::temp_dir().join(format!("syake-exe-link-{}", std::process::id()));
        let (cellar, bin) = (t.join("cellar"), t.join("bin"));
        std::fs::create_dir_all(&cellar).unwrap();
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(cellar.join("syake"), "").unwrap();
        std::os::unix::fs::symlink("../cellar/syake", bin.join("syake")).unwrap();
        assert_eq!(dir_of(&bin.join("syake")), Some(cellar.canonicalize().unwrap()));
        assert_eq!(dir_of(&t.join("nai").join("syake")), Some(t.join("nai")), "たどれなければそのまま");
        let real = cellar.canonicalize().unwrap();
        assert_eq!(grammar_dirs(&bin.join("syake")), [real.join("grammars"), real], "grammars/ を先に探す");
        let _ = std::fs::remove_dir_all(&t);
    }

    /// `cargo build` で作った文法のライブラリ（target/debug など）を、テストの実行ファイルの上のフォルダから探す
    fn built_grammar_dir() -> PathBuf {
        let file = libloading::library_filename("syake_grammar_rust");
        let exe = std::env::current_exe().unwrap();
        exe.ancestors()
            .map(Path::to_path_buf)
            .find(|d| d.join(&file).is_file())
            .unwrap_or_else(|| panic!("{} が無い。先に cargo build で文法のライブラリを作る", file.to_string_lossy()))
    }

    /// 全体の色。埋め込む言語の文法は裏で読み込むので、入れ子の分だけ、読み込みを待っては色を付け直す
    fn highlight_loaded(h: &mut Highlighter, file: &str, text: &str) -> Vec<u8> {
        let mut buf = Buffer::from_text(text);
        let mut syn = h.start(detect(Path::new(file)).unwrap(), 1, &mut buf);
        for p in h.wait() {
            h.finish(&mut syn, p, &mut buf).unwrap_or_else(|e| panic!("{file}: {e}"));
        }
        for _ in 0..MAX_DEPTH {
            h.highlight(&mut syn, &buf, 0..buf.len_bytes()).unwrap();
            h.wait();
        }
        h.highlight(&mut syn, &buf, 0..buf.len_bytes()).unwrap()
    }

    #[test]
    #[ignore = "先に cargo build で文法のライブラリを作る（CI では作ってから --include-ignored で実行する）"]
    fn 動的ライブラリの文法を読み込んで色を付ける() {
        let mut h = Highlighter::new(vec![built_grammar_dir()]);
        let samples = [
            ("a.rs", "fn main() {}\n", "fn", face::KEYWORD),
            ("a.toml", "[a]\nb = 1 # c\n", "# c", face::COMMENT),
            ("a.json", "{\"a\": true}\n", "true", face::CONSTANT),
            ("a.py", "def f():\n    return 1\n", "return", face::KEYWORD),
            ("a.js", "const a = 1; // c\n", "// c", face::COMMENT),
            ("a.jsx", "const a = <Foo x={1} />;\n", "Foo", face::TYPE),
            ("a.ts", "let a: number = 1;\n", "number", face::TYPE),
            ("a.tsx", "interface I {}\nconst a = <div />;\n", "interface", face::KEYWORD),
            ("a.scm", "(define (sq x) \"s\") ; c\n", "sq", face::FUNCTION),
            ("a.el", "(defun f (x) (when x 1))\n", "when", face::KEYWORD),
            ("a.lisp", "(defun f (x) (when x 1))\n", "when", face::KEYWORD),
            ("a.rkt", "#lang racket\n(define (sq x) x)\n", "sq", face::FUNCTION),
            ("a.clj", "(defn f [x] (when x :k))\n", ":k", face::CONSTANT),
            // 埋め込んだ Rust の色（埋め込む言語の文法は、裏で読み込む）
            ("a.md", "# 見出し\n\n```rust\nfn main() {}\n```\n", "fn", face::KEYWORD),
            ("a.sh", "local a=1\n", "local", face::KEYWORD),
            ("a.php", "<?php function f() {}\n", "function", face::KEYWORD),
            ("a.html", "<p class=\"a\">x</p>\n", "class", face::ATTRIBUTE),
            ("a.css", ".box { color: red; }\n", "box", face::FUNCTION),
            ("a.cs", "class Greeter { void Run() {} }\n", "Greeter", face::TYPE),
            ("a.scss", ".nav { &:hover { color: $c; } }\n", "$c", face::ATTRIBUTE),
            ("a.less", ".nav { &:hover { color: @c; } }\n", "@c", face::ATTRIBUTE),
            ("a.yaml", "name: ci # c\n", "name", face::TYPE),
            ("a.sql", "SELECT 1 FROM t;\n", "SELECT", face::KEYWORD),
            // 段落の中（埋め込んだ asciidoc_inline）の太字
            ("a.adoc", "= Title\n\nSome *bold* text.\n", "*bold*", face::STRONG),
            ("a.tex", "\\section{Intro} % c\n", "% c", face::COMMENT),
            ("a.org", "# c\n\nSome *bold* text.\n", "*bold*", face::STRONG),
            ("Dockerfile", "FROM alpine:3 AS b\n", "FROM", face::KEYWORD),
            (".vimrc", "set number\n", "number", face::ATTRIBUTE),
            ("a.diff", " a\n-b\n+c\n", "+c", face::DIFF_ADDED),
            ("a.log", "10:00:00 ERROR x\n", "ERROR", face::DIAG_ERROR),
        ];
        assert_eq!(samples.len(), LANGS.len(), "同梱するすべての言語を確かめる");
        for (file, text, word, want) in samples {
            let faces = highlight_loaded(&mut h, file, text);
            let at = text.find(word).unwrap();
            assert!(faces[at..at + word.len()].iter().all(|f| *f == want), "{file}: {word} の色 {faces:?}");
        }
    }

    /// `tree-sitter build` が作る形の文法（grammars/org に取り込んだ C のソースから、テストの中で作る）
    #[cfg(unix)]
    #[test]
    #[ignore = "C コンパイラーが要る（CI では --include-ignored で実行する）"]
    fn 使う人が置いた文法を読み込んで色を付ける() {
        let vendor = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../grammars/org/vendor");
        let user = std::env::temp_dir().join(format!("syake-user-grammar-{}", std::process::id()));
        // 文法の名前は、書き出す関数（tree_sitter_org）に合わせる。同梱の org は無いことにする
        let dir = user.join("org");
        std::fs::create_dir_all(dir.join("queries")).unwrap();
        std::fs::write(dir.join("queries/highlights.scm"), "(comment) @comment\n(headline) @keyword\n").unwrap();
        let ok = std::process::Command::new("cc")
            .args(["-shared", "-fPIC", "-w", "-O0", "-I"])
            .arg(&vendor)
            .args([vendor.join("parser.c"), vendor.join("scanner.c")])
            .arg("-o")
            .arg(dir.join(format!("org.{}", std::env::consts::DLL_EXTENSION)))
            .status()
            .unwrap();
        assert!(ok.success());
        let g = Grammar::load_user("org", &dir).unwrap();
        // 同梱の文法が見つからない名前で、使う人のフォルダを見に行く
        let e = Grammar::load("zzz", &Dirs { libs: vec![], user: Some(user.clone()) }).err().unwrap();
        assert!(e.contains("zzz"), "{e}");
        let mut h = Highlighter::new(vec![]);
        h.insert("org", g);
        let text = "* Head\n# c\n";
        let faces = highlight_loaded(&mut h, "a.org", text);
        assert_eq!(faces[2], face::KEYWORD, "{faces:?}");
        assert_eq!(faces[text.find("# c").unwrap()], face::COMMENT, "{faces:?}");
        std::fs::remove_dir_all(&user).unwrap();
    }

    #[test]
    #[ignore = "先に cargo build で文法のライブラリを作る（CI では作ってから --include-ignored で実行する）"]
    fn 関数や見出しの名前を出す() {
        let mut h = Highlighter::new(vec![built_grammar_dir()]);
        // `@` がポイント
        for (file, text, want) in [
            ("a.rs", "mod m { impl<T> Vec<T> { fn f() { g(@); } } }\n", "m::Vec::f"),
            ("a.rs", "use a;@\nfn f() {}\n", ""),
            ("a.md", "# A\n\n## B c ##\n\ny@\n\n## C\n", "B c"),
            ("a.md", "# A\n\nB\n---\n\ny@\n", "B"),
            ("a.adoc", "= A\n\nx\n\n== B c\n\n----\n= y\n----\n\ny@\n\n== C\n", "B c"),
            ("a.org", "* A\nx\n** TODO B c :t:\ny@\n", "B c"),
            ("a.tex", "\\section{A}\nx\n\\subsection{B c}\ny@\n", "B c"),
            ("a.py", "class A:\n  def b(self):\n    x = 1@\n", "A.b"),
            ("a.ts", "class A { b() { return 1@ } }\n", "A.b"),
            ("a.tsx", "const f = () => { return 1@ }\n", "f"),
            ("a.js", "x = { g: function () { return 1@ } }\n", "g"),
            ("a.php", "<?php class A { function b() { return 1@; } }", "A::b"),
            ("a.cs", "namespace N { class A { int B() { return 1@; } } }", "N.A.B"),
            ("a.scm", "(define (f x)\n  (let ((y 1)) y@))\n", "f"),
            ("a.scm", "(f 1@)\n", ""),
            ("a.el", "(defun f (x)\n  (let ((y 1)) y@))\n", "f"),
            ("a.lisp", "(defvar *x* 1@)\n", "*x*"),
            ("a.clj", "(defn ^:a f [x]\n  (let [y 1] y@))\n", "f"),
            ("a.sh", "f() {\n  echo a@\n}\n", "f"),
            ("a.toml", "[a.b]\nx = 1@\n", "a.b"),
            ("a.sql", "CREATE FUNCTION f() RETURNS int AS $$ SELECT 1@; $$ LANGUAGE sql;", "f"),
            ("a.vim", "function! F()\n  let x = 1@\nendfunction\n", "F"),
            ("a.json", "{\"a\": 1@}", ""),
        ] {
            let at = text.find('@').unwrap();
            let mut buf = Buffer::from_text(&text.replace('@', ""));
            let mut syn = h.start(detect(Path::new(file)).unwrap(), 1, &mut buf);
            for p in h.wait() {
                h.finish(&mut syn, p, &mut buf).unwrap();
            }
            assert_eq!(syn.place_name(at, &buf).unwrap_or_default(), want, "{file}: {text}");
        }
    }

    #[test]
    #[ignore = "先に cargo build で文法のライブラリを作る（CI では作ってから --include-ignored で実行する）"]
    fn 動的ライブラリの文法で_ほかの言語を埋め込む() {
        let mut h = Highlighter::new(vec![built_grammar_dir()]);
        // （ファイル名、中身、確かめる言葉と色）
        type Sample<'a> = (&'a str, &'a str, &'a [(&'a str, u8)]);
        let samples: &[Sample] = &[
            // Markdown の中のシェル、PHP（`<?php` が無くても）、HTML（ブロックと段落の中）
            (
                "a.md",
                "```sh\nif true; then echo 1; fi\n```\n\n```php\nforeach ($a as $b) {}\n```\n\n<details class=\"x\">\n\n段落の <kbd id=\"k\">C-x</kbd>\n\n</details>\n",
                &[
                    ("if", face::KEYWORD),
                    ("echo", face::FUNCTION),
                    ("foreach", face::KEYWORD),
                    ("class", face::ATTRIBUTE),
                    ("id", face::ATTRIBUTE),
                    ("\"k\"", face::STRING),
                    // 閉じるタグも（開くタグとまとめて 1 つの HTML として解析するので）。`|` の間を確かめる
                    ("</|kbd|>", face::TYPE),
                    ("</|details|>", face::TYPE),
                ],
            ),
            // PHP の中の HTML（`<?php` の外を、まとめて 1 つの HTML として）
            (
                "a.php",
                "<ul>\n<?php foreach ($xs as $x): ?>\n<li class=\"i\"><?= $x ?></li>\n<?php endforeach; ?>\n</ul>\n",
                &[
                    ("ul", face::TYPE),
                    ("foreach", face::KEYWORD),
                    ("class", face::ATTRIBUTE),
                    ("\"i\"", face::STRING),
                    ("li", face::TYPE),
                ],
            ),
            // PHP の `/** … */` の中の PHPDoc（`/* … */` は、ふつうのコメントのまま）
            (
                "a.php",
                "<?php\n/**\n * 説明\n * @param int $n 数\n */\nfunction f($n) {}\n/* @return */\n",
                &[
                    ("@param", face::ATTRIBUTE),
                    ("int", face::TYPE),
                    ("説明", face::COMMENT),
                    ("function", face::KEYWORD),
                    ("@return", face::COMMENT),
                ],
            ),
            // HTML の中の JavaScript と CSS。Markdown の中の CSS
            (
                "a.html",
                "<script>\nconst a = 1;\n</script>\n<style>\n#main { margin: 0; }\n</style>\n",
                &[
                    ("script", face::TYPE),
                    ("const", face::KEYWORD),
                    ("main", face::FUNCTION),
                    ("margin", face::ATTRIBUTE),
                ],
            ),
            (
                "a.md",
                "```css\n.box:hover { color: red; }\n```\n",
                &[("box", face::FUNCTION), ("hover", face::ATTRIBUTE)],
            ),
            // AsciiDoc の `[source,rust]` のブロックと、リストの項目の中の等幅。Markdown の中の LaTeX
            (
                "a.adoc",
                "* item `code`\n\n[source,rust]\n----\nfn main() {}\n----\n",
                &[("`code`", face::CONSTANT), ("fn", face::KEYWORD), ("main", face::FUNCTION)],
            ),
            (
                "a.md",
                "```latex\n\\section{Intro}\n```\n",
                &[("\\section", face::KEYWORD), ("{Intro}", face::HEADING_2)],
            ),
            // 見出しの段ごとの色
            (
                "a.md",
                "# One\n\n## Two\n\n###### Six\n\nUnder\n=====\n\nLine\n----\n",
                &[
                    ("One", face::HEADING),
                    ("Two", face::HEADING_2),
                    ("Six", face::HEADING_6),
                    ("Under", face::HEADING),
                    ("Line", face::HEADING_2),
                ],
            ),
            (
                "a.adoc",
                "= Zero\n\n== One\n\n=== Two\n",
                &[("Zero", face::HEADING), ("One", face::HEADING_2), ("Two", face::HEADING_3)],
            ),
            (
                "a.org",
                "* One\n** Two\n****** Six\n******* Seven\n",
                &[("One", face::HEADING), ("Two", face::HEADING_2), ("Six", face::HEADING_6), ("Seven", face::HEADING)],
            ),
            // 数式と、文書で決めた TODO の語
            (
                "a.md",
                "a $\\alpha^2$ b, $5 and $6\n",
                &[("\\alpha", face::ATTRIBUTE), ("^2", face::CONSTANT), ("$5 and", face::NONE)],
            ),
            (
                "a.org",
                "#+TODO: OPEN | SHUT\n* OPEN a $x$\n* SHUT b\n* TODO c\n",
                &[
                    ("* |OPEN| a", face::KEYWORD),
                    ("$x$", face::CONSTANT),
                    ("|SHUT| b", face::STRING),
                    ("TODO c", face::HEADING),
                ],
            ),
            // Dockerfile と、その RUN の中のシェル
            (
                "Dockerfile.dev",
                "# c\nFROM alpine:3.20 AS build\nARG V=1\nRUN if true; then echo \"a\"; fi\nCOPY --from=build /a /b\n",
                &[
                    ("# c", face::COMMENT),
                    ("FROM", face::KEYWORD),
                    ("alpine", face::TYPE),
                    ("3.20", face::CONSTANT),
                    ("build", face::FUNCTION),
                    ("V|=|1", face::NONE),
                    ("if", face::KEYWORD),
                    ("echo", face::FUNCTION),
                    ("--from", face::ATTRIBUTE),
                ],
            ),
            (
                ".vimrc",
                "\" c\nset ts=4\nlet g:x = 'v'\nnnoremap <leader>w :w<CR>\nfunction! s:F(a) abort\n  return 1\nendfunction\n",
                &[
                    ("\" c", face::COMMENT),
                    ("set", face::KEYWORD),
                    ("ts", face::ATTRIBUTE),
                    ("let", face::KEYWORD),
                    ("'v'", face::STRING),
                    ("nnoremap", face::KEYWORD),
                    ("<leader>", face::CONSTANT),
                    ("function", face::KEYWORD),
                    ("s:|F|(a)", face::FUNCTION),
                    ("1", face::CONSTANT),
                ],
            ),
            // 1 行ずつ読む言語（Markdown の中でも）
            ("a.md", "```diff\n@@ -1 +1 @@\n-a\n+b\n```\n", &[("-a", face::DIFF_REMOVED), ("+b", face::DIFF_ADDED)]),
            // LaTeX の minted の中の Python
            ("a.tex", "\\begin{minted}{python}\ndef f(): pass\n\\end{minted}\n", &[("def", face::KEYWORD)]),
            // Org の `#+begin_src` のブロックと、見出しの中
            (
                "a.org",
                "* TODO Head /i/ :tag:\n- [X] =v=\n\n#+begin_src emacs-lisp :results none\n(defun f (x) x)\n#+end_src\n\n#+begin_src nolang\nraw\n#+end_src\n\n| *c* |\n",
                &[
                    ("TODO", face::KEYWORD),
                    ("Head", face::HEADING),
                    ("/i/", face::EMPHASIS),
                    (":tag:", face::ATTRIBUTE),
                    ("=v=", face::CONSTANT),
                    ("defun", face::KEYWORD),
                    (" (x) ", face::NONE),
                    ("raw", face::CONSTANT),
                    ("*c*", face::STRONG),
                ],
            ),
        ];
        for (file, text, words) in samples {
            let faces = highlight_loaded(&mut h, file, text);
            for (word, want) in *words {
                // `</|kbd|>` は `</kbd>` の中の `kbd` を確かめる
                let (pre, mid) = match word.split('|').collect::<Vec<_>>()[..] {
                    [pre, mid, _] => (pre, mid),
                    _ => ("", *word),
                };
                let at = text.find(&word.replace('|', "")).unwrap() + pre.len();
                assert!(
                    faces[at..at + mid.len()].iter().all(|f| f == want),
                    "{file}: {word} の色が {want} でない: {:?}",
                    &faces[at..at + mid.len()]
                );
            }
        }
    }

    #[test]
    fn 文法のライブラリが無ければ理由を返す() {
        let mut h = Highlighter::new(vec![PathBuf::from("/無い/フォルダ")]);
        let mut buf = Buffer::from_text("{}");
        let mut syn = h.start(detect(Path::new("a.json")).unwrap(), 1, &mut buf);
        let p = h.wait().pop().unwrap();
        let e = h.finish(&mut syn, p, &mut buf).unwrap_err();
        assert!(e.contains("syake_grammar_json") && e.contains("無い"), "{e}");
        assert_eq!(buf.pending_point_edits(), 0, "失敗したら編集を溜めない");
        buf.edit(0..0, " ");
        assert_eq!(buf.pending_point_edits(), 0);
    }
}
