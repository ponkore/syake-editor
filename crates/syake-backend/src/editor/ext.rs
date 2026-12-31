//! 拡張（Steel）とエディタをつなぐ（docs/concept-r4.md §4-5。Engine は [`crate::ext`]）。
//!
//! - 読むファイル: ユーザーの `<設定のフォルダ>/init.scm` と、プロジェクトの `.syake/init.scm`（信頼したものだけ。
//!   プログラムを動かすので、§5-10 の信頼モデルに従う）
//! - Engine は裏で作り、できたら編集スレッドでファイルを読む。ファイルの中身が変わったら、新しい Engine を作って
//!   読み直し、エラーが無ければ差し替える（エラーなら前の Engine のまま。2026-12-20 に決めた）。関数を 1 つだけ
//!   定義し直しても古い呼び出し元に効かない問題（§4-5）は、Engine ごと作り直すので起きない
//! - コマンドは `define-command!` で名前の表に登録し、M-x と設定の `[keys]` から名前で呼ぶ
//! - ホスト関数は、編集スレッドのスレッドローカル変数（[`CTX`]）からエディタに触れる。Steel を動かしている間だけ置く
//! - 位置はバイトのオフセット（`isize` で受けて、範囲と文字の境界を確かめる）
//! - 1 つのコマンドは 1 回の undo で戻る（コマンドの前で区切る。ほかのバッファは、最初に編集する前に区切る）
//! - フック（`add-hook!`）と非同期（`read-string`、`run-process`、`run-at-time` など）はコールバックで書く
//!   （§8 の C18）。コールバック、フック、タイマーは、作った Engine の世代を持ち、差し替えた後の古いものは動かさない
//! - プロセス（`run-process`、`start-process`）は [`crate::shell::ShellJobs`] で動かす（シェルを通さない）。
//!   `kill-process!` で止める。Engine を差し替えたら、古い世代のプロセスは止める
//! - ウィンドウ（`selected-window`、`split-window!` など）は、コマンドを実行したビューのウィンドウ
//! - モードは `define-mode` で、対象のファイル、キー、コマンド、説明、フックを 1 か所に並べて作る（中身は
//!   `define-mode*`）
//! - 言語の major mode とのつなぎ: `(set-language-mode! "rust" "my-rust-mode")` で、その言語のバッファに
//!   拡張のモード（キーとモードのフック）を付ける

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use regex::Regex;
use steel::SteelVal;
use steel::rerrs::{ErrorKind, SteelErr};
use steel::rvals::{Custom, IntoSteelVal};
use steel::steel_vm::engine::Engine;
use steel::steel_vm::register_fn::RegisterFn;
use syake_buffer::{AnchorId, AnchorSetId, Bias, Sticky};
use syake_i18n::tr;

use syake_term::detect;

use super::changes::Change;
use super::diff::DiffKind;
use super::keymap::{self, Bound, Cmd, Keymap};
use super::links::Link;
use super::psearch::{Attention, Match, Query, Results};
use super::{Arg, BufEntry, Buffer, Editor, SCRATCH, read_only_text};
use crate::ext::Ctl;
use crate::filer::Wait;
use crate::git::MarkKind;
use crate::grep;
use crate::syntax::Lang;
use syake_protocol::msg::{Attr, Rgb, Row, Span, attr, face, style};

/// 拡張のファイルの名前
pub const INIT: &str = "init.scm";

/// 同梱の拡張（リポジトリの `scheme/`。build.rs が実行ファイルに埋め込む）
mod bundled {
    include!(concat!(env!("OUT_DIR"), "/bundled_scheme.rs"));
}
pub use bundled::BUNDLED;

/// 同梱の拡張を差し替えるファイルを置くフォルダ（設定のフォルダの下。`scheme/syake/calendar.scm` など）
pub const SCHEME_DIR: &str = "scheme";

/// 起動のたびに読む同梱の拡張（ファイラーの出し方。§5-8）
const FILER_MODULE: &str = "syake/filer";
/// 日本語のローマ字での検索（cmigemo を使う）。初めて使うときに読む
const MIGEMO_MODULE: &str = "syake/migemo";

/// フックの名前（引数）
pub(super) const HOOKS: &[&str] = &[
    // 保存の前（バッファ）。ここでの編集も保存する
    "before-save",
    // 保存の後（バッファ）
    "after-save",
    // ファイルを開いた後（バッファ）
    "after-open",
    // バッファの言語（major mode）が変わった後（バッファ、言語の名前か #f）
    "after-mode-change",
    // ミニバッファを開いた後（カテゴリ、プロンプト）
    "minibuffer-setup",
    // ミニバッファの入力が変わった後（カテゴリ、いまの入力）
    "minibuffer-change",
    // ミニバッファを閉じた後（カテゴリ、決めた文字列か #f）
    "minibuffer-exit",
    // シェル（M-x shell）を起動した後（バッファ、プログラムの名前）
    "comint-start",
    // シェルに入力を送った後（バッファ、送った文字列）
    "comint-input",
    // シェルの出力が確定した後（バッファ、確定した文字列）
    "comint-output",
    // シェルが終わった後（バッファ、終了コードか #f）
    "comint-exit",
    // シェルのディレクトリが変わった後（バッファ、ディレクトリ）
    "comint-directory",
    // 埋め込みの端末（M-x vterm）を起動した後（バッファ、コマンド）
    "terminal-start",
    // 端末のコマンドが終わった後（バッファ、終了コードか #f）。この後でバッファを閉じる
    "terminal-exit",
    // 端末のタイトルが変わった後（バッファ、タイトル）
    "terminal-title",
    // 端末のシェルのディレクトリが変わった後（バッファ、ディレクトリ）
    "terminal-directory",
    // キーボードマクロの記録を始めた後（数引数か #f）
    "kmacro-start",
];

/// 待たせたフック
struct Hook {
    era: u64,
    view: Option<u32>,
    buf: u32,
    name: &'static str,
    args: Vec<SteelVal>,
    /// 名前で引かずに、この関数を動かす（モードのフック）
    func: Option<SteelVal>,
}

/// 拡張が動かしているプロセス（run-process、start-process）
struct ExtProc {
    era: u64,
    view: Option<u32>,
    /// 出力を少しずつ渡す関数（start-process）。無ければ溜めて、終わったら `done` に渡す（run-process）
    filter: Option<SteelVal>,
    /// 終わったら呼ぶ関数（run-process は出力と終了コード、start-process は終了コード）
    done: SteelVal,
    out: Vec<u8>,
    dec: crate::shell::StreamDecoder,
    enc: Option<&'static encoding_rs::Encoding>,
    /// kill-process! で止めた（終了コードの代わりに #f を渡す）
    killed: bool,
}

/// ウィンドウ（Steel の値）。ビューと、ビューの中のウィンドウの番号
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WinRef {
    view: u32,
    win: usize,
}
impl Custom for WinRef {
    fn fmt(&self) -> Option<Result<String, std::fmt::Error>> {
        Some(Ok(format!("#<window {}>", self.win)))
    }
    fn equality_hint(&self, other: &dyn steel::rvals::CustomType) -> bool {
        steel::rvals::as_underlying_type::<Self>(other) == Some(self)
    }
}

/// バッファ（Steel の値）
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BufRef(u32);
impl BufRef {
    /// バッファの番号（消されたバッファのこともある）
    fn id(&self) -> u32 {
        self.0
    }
}
impl Custom for BufRef {
    fn fmt(&self) -> Option<Result<String, std::fmt::Error>> {
        Some(Ok(format!("#<buffer {}>", self.0)))
    }
    // equal? で比べられるように（同じものを指していれば等しい）
    fn equality_hint(&self, other: &dyn steel::rvals::CustomType) -> bool {
        steel::rvals::as_underlying_type::<Self>(other) == Some(self)
    }
}

/// 編集してもずれない位置（Steel の値。§4-5 のハンドル）。番号で表に引く（消した Anchor の番号は使い回されるため）
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AnchorRef(u64);
impl Custom for AnchorRef {
    fn fmt(&self) -> Option<Result<String, std::fmt::Error>> {
        Some(Ok(format!("#<anchor {}>", self.0)))
    }
    // equal? で比べられるように（同じものを指していれば等しい）
    fn equality_hint(&self, other: &dyn steel::rvals::CustomType) -> bool {
        steel::rvals::as_underlying_type::<Self>(other) == Some(self)
    }
}

/// 検索で見つかった行（Steel の値）。中身は `grep-match-…` で読む
impl Custom for Match {
    fn fmt(&self) -> Option<Result<String, std::fmt::Error>> {
        Some(Ok(format!("#<grep-match {}:{}>", self.label(), self.line() + 1)))
    }
}

/// リンク（Steel の値）。中身は `link-…` で読む
impl Custom for Link {
    fn fmt(&self) -> Option<Result<String, std::fmt::Error>> {
        Some(Ok(format!("#<link {}>", self.url)))
    }
}

/// 変更の塊（Steel の値）。中身は `change-…` で読む
impl Custom for Change {
    fn fmt(&self) -> Option<Result<String, std::fmt::Error>> {
        Some(Ok(format!("#<change {}-{}>", self.lines.start + 1, self.lines.end)))
    }
}

struct ExtCmd {
    /// 説明の原文（`toggle` なら、付け外しするモードの説明の 1 行目）。見せるときに訳す（[`ExtCmd::doc`]）
    doc: String,
    /// 重ねて付けるモードの、付け外しのコマンド
    toggle: bool,
    /// 関数。無ければ autoload（初めて呼ばれたときに `module` を require する）
    func: Option<SteelVal>,
    module: Option<&'static str>,
}

impl ExtCmd {
    /// 説明（画面の言語で）
    fn doc(&self) -> String {
        let doc = syake_i18n::text(&self.doc);
        match (self.toggle, doc.is_empty()) {
            (false, _) => doc,
            (true, true) => tr!("Toggle the mode"),
            (true, false) => tr!("Toggle the mode: {doc}", doc),
        }
    }
}

/// ミニバッファの差し込み口（いまの Engine のもの。§5-1）
#[derive(Default)]
struct MiniExt {
    /// カテゴリ → 候補の注記を作る関数（`set-annotation-function!`）
    annotate: HashMap<String, SteelVal>,
    /// カテゴリ（全体は空の文字列） → モードの名前（`set-minibuffer-keymap!`）
    keymaps: HashMap<String, String>,
}

/// 拡張がミニバッファのコマンドの中で頼んだこと（Steel から戻ってから行う。ホスト関数の中からは
/// コールバックを動かせないため）
pub(super) enum MiniAct {
    /// RET（`as_input` なら M-RET。入力そのもので決める）
    Exit { as_input: bool },
    /// C-g
    Quit,
}

/// 拡張のモード（`define-mode`、`define-mode!`）。そのバッファだけのキーと、モードラインの名前
struct Mode {
    label: String,
    keymap: Keymap,
    /// ここから下は `define-mode` で書いたもの（`define-mode!` なら空）
    decl: ModeDecl,
    /// 作った順（`files` がいくつものモードに合えば、後から作ったものにする）
    order: u64,
    /// キーのコマンドがあるかを確かめた（無いことを、何度も知らせないため）
    checked: bool,
}

impl Mode {
    /// `files` のどれかに合うか（区切りを `/` にそろえたパス）
    fn matches_file(&self, path: &str) -> bool {
        self.decl.files.iter().any(|(_, re)| re.is_match(path))
    }
}

/// 区切りを `/` にそろえたパス（`files` に当てるもの）
fn slashed(path: &Path) -> Option<String> {
    let p = path.to_str()?;
    Some(if cfg!(windows) { p.replace('\\', "/") } else { p.to_string() })
}

/// `define-mode` と `define-minor-mode` の項目
#[derive(Default)]
struct ModeDecl {
    /// `define-mode` で作った（表示名を、言語の名前より先にモードラインに出す）
    declared: bool,
    doc: Option<String>,
    /// 対象のファイルの名前（書いた形と、それを正規表現にしたもの）
    files: Vec<(String, Regex)>,
    /// 対象の言語
    languages: Vec<&'static str>,
    /// どの言語として読むか（色付け、字下げ、括弧、LSP）
    grammar: Option<&'static Lang>,
    /// キーとコマンド（書いた順。describe-mode で見せる）
    keys: Vec<(String, String)>,
    /// `cmd` で作ったコマンド（書いた順）
    commands: Vec<String>,
    hooks: Vec<SteelVal>,
    /// 重ねて付けるモード（`define-minor-mode`）
    minor: bool,
    /// すべてのバッファにまとめて付け外しする（`global`）なら、いま付けているか
    global: Option<bool>,
    /// 外れたときに動かす関数（`off-hook`）
    off_hooks: Vec<SteelVal>,
    /// キー、フック、読む文法、読み取り専用を引き継ぐモード（`parent`）
    parent: Option<String>,
    /// このモードになったバッファを読み取り専用にする（`special-mode`）
    read_only: bool,
}

/// 項目を書いた所
#[derive(Clone, Copy, PartialEq)]
enum ModeForm {
    Major,
    Minor,
    Use,
}

impl ModeForm {
    fn name(self) -> &'static str {
        match self {
            ModeForm::Major => "define-mode",
            ModeForm::Minor => "define-minor-mode",
            ModeForm::Use => "use-mode",
        }
    }

    /// 使えない項目
    fn banned(self) -> &'static [&'static str] {
        match self {
            ModeForm::Major => &["global", "off-hook"],
            ModeForm::Minor => &["grammar", "parent"],
            ModeForm::Use => &["doc", "parent"],
        }
    }
}

/// 読んだ項目
struct ModeItems {
    decl: ModeDecl,
    /// キーとコマンド（`use-mode` の `#f` なら None で、割り当てを外す）
    keys: Vec<(String, Option<String>)>,
    cmds: Vec<(String, ExtCmd)>,
    options: Vec<ModeOption>,
}

/// 拡張の設定（`define-mode` の `option` と、`define-options`）
struct ModeOption {
    name: String,
    value: SteelVal,
    doc: String,
}

/// `use-mode`（モードを読む前に書いたものは、作ったときに当てはめる）
#[derive(Default)]
struct ModeUse {
    items: Vec<Arc<ModeItems>>,
    /// 無いモードだと知らせた
    reported: bool,
}

/// 一覧や結果を見せるバッファの、共通のモード（emacs の special-mode）
const SPECIAL_MODE: &str = "special-mode";
const SPECIAL_KEYS: &[(&str, Cmd)] = &[
    ("q", Cmd::QuitWindow),
    ("n", Cmd::NextLine),
    ("p", Cmd::PreviousLine),
    ("SPC", Cmd::ScrollUp),
    ("DEL", Cmd::ScrollDown),
    ("<", Cmd::BeginningOfBuffer),
    (">", Cmd::EndOfBuffer),
];

/// モードの項目の書き方（名前、書き方）。書き方が違うときに見せる
pub(super) const MODE_CLAUSES: &[(&str, &str)] = &[
    ("doc", "(doc \"text\")"),
    ("files", "(files \"*.extension\" \"name\" …)"),
    ("language", "(language name …)"),
    ("grammar", "(grammar name)"),
    ("keys", "(keys (\"key\" \"command\") …)"),
    ("cmd", "(cmd name \"key\" \"doc\" expression …). For several keys, write (\"C-f\" \"<right>\"); for none, #f"),
    ("hook", "(hook function …)"),
    ("global", "(global #t). (global #f) if it is off at first"),
    ("off-hook", "(off-hook function …)"),
    ("parent", "(parent mode)"),
    ("option", "(option name value \"doc\"). In use-mode, (option name value)"),
];

/// `files` の書き方（`*.ts`、`Makefile`、`.github/workflows/*.yml`）を正規表現にする。`*` と `?` はフォルダの
/// 区切りに合わない。区切りを含まなければファイルの名前に、含めばパスの終わりに当てる。大文字と小文字は区別しない
/// （言語の拡張子と同じ）
fn file_glob(glob: &str) -> Result<Regex, String> {
    if glob.is_empty() {
        return Err(tr!("A name in files is empty"));
    }
    let pat = regex::escape(glob).replace("\\*", "[^/]*").replace("\\?", "[^/]");
    Regex::new(&format!("(?i)(?:^|/){pat}$")).map_err(|e| tr!("{glob} in files: {error}", glob, error = e))
}

fn lang_named(name: &str) -> Result<&'static Lang, String> {
    crate::syntax::named(name).ok_or_else(|| {
        tr!("There is no language named {name} ({names})", name, names = crate::syntax::names().join(&tr!(", ")))
    })
}

/// 拡張がバッファに付けた色（`put-face!`。範囲は Anchor で、編集に追従する）
pub struct Faces {
    set: AnchorSetId,
    /// 始め、終わり、構文の色の番号、スタイルの番号（0 なら変えない）、直に決めた色
    items: Vec<(AnchorId, AnchorId, u8, u8, Option<Attr>)>,
}

impl Faces {
    /// `range` に重なるもの（バイトの範囲、色、スタイル、直に決めた色）。後から付けたものが勝つように、付けた順
    pub(super) fn visible(
        &self,
        buf: &Buffer,
        range: std::ops::Range<usize>,
    ) -> Vec<(std::ops::Range<usize>, u8, u8, Option<Attr>)> {
        self.items
            .iter()
            .map(|(a, b, f, st, at)| (buf.anchor(self.set, *a)..buf.anchor(self.set, *b), *f, *st, *at))
            .filter(|(r, ..)| r.start < range.end && r.end > range.start)
            .collect()
    }
}

/// 色の名前 → （構文の色の番号、スタイルの番号）。拡張は名前で指定する
fn face_named(name: &str) -> Option<(u8, u8)> {
    Some(match name {
        "comment" => (face::COMMENT, 0),
        "string" => (face::STRING, 0),
        "keyword" => (face::KEYWORD, 0),
        "function" => (face::FUNCTION, 0),
        "type" => (face::TYPE, 0),
        "constant" => (face::CONSTANT, 0),
        "attribute" => (face::ATTRIBUTE, 0),
        "error" => (face::DIAG_ERROR, 0),
        "warning" => (face::DIAG_WARNING, 0),
        "info" => (face::DIAG_INFO, 0),
        "added" => (face::DIFF_ADDED, 0),
        "removed" => (face::DIFF_REMOVED, 0),
        "heading" => (face::HEADING, 0),
        "heading-2" => (face::HEADING_2, 0),
        "heading-3" => (face::HEADING_3, 0),
        "heading-4" => (face::HEADING_4, 0),
        "heading-5" => (face::HEADING_5, 0),
        "heading-6" => (face::HEADING_6, 0),
        "bold" => (face::STRONG, 0),
        "italic" => (face::EMPHASIS, 0),
        "link" => (face::LINK, 0),
        "strike" => (face::STRIKE, 0),
        "markup" => (face::MARKUP, 0),
        "underline" => (0, style::UNDERLINE_INFO),
        "highlight" => (0, style::LAZY),
        "region" => (0, style::REGION),
        "dim" => (0, style::DIM),
        _ => return None,
    })
}

pub(super) const FACE_NAMES: &str = "comment, string, keyword, function, type, constant, attribute, error, warning, info, added, removed, heading, heading-2, heading-3, heading-4, heading-5, heading-6, bold, italic, link, strike, markup, underline, highlight, region, dim";

/// 同梱の拡張の `;;;###autoload` の付いたコマンド（名前、説明、付け外しのコマンドか）。emacs の autoload の印と同じ書き方。
/// `define-minor-mode` なら付け外しのコマンド（名前のすぐ後に、表示名と `(doc "…")` を書く）
fn autoloads(src: &str) -> Vec<(String, String, bool)> {
    let mark = r";;;###autoload[ \t]*\r?\n[ \t]*";
    let cmd = Regex::new(&format!(r#"{mark}\(define-command![ \t]+"([^"]+)"[ \t]+"([^"]*)""#)).expect("正しい正規表現");
    let minor =
        Regex::new(&format!(r#"{mark}\(define-minor-mode[ \t]+"?([^\s"]+)"?[ \t]+"[^"]*"\s+\(doc "([^"\r\n]*)"#))
            .expect("正しい正規表現");
    let cmds = cmd.captures_iter(src).map(|c| (c[1].to_string(), c[2].to_string(), false));
    cmds.chain(minor.captures_iter(src).map(|c| (c[1].to_string(), c[2].to_string(), true))).collect()
}

/// 拡張のファイルが作るモードの名前（行の頭にあるもの）
fn mode_names(src: &str) -> Vec<String> {
    let re = Regex::new(r#"(?m)^\(define-(?:minor-)?mode!?[ \t]+"?([^\s"]+)"#).expect("正しい正規表現");
    re.captures_iter(src).map(|c| c[1].to_string()).collect()
}

/// 決まった名前、define-face! で決めた名前、(face 文字の色 背景 飾り…) のどれか →
/// （構文の色の番号、スタイルの番号、直に決めた色）
fn look_of(ed: &Editor, name: &SteelVal) -> Result<super::annot::Look, String> {
    Ok(match name_of(name) {
        Some(n) => match (face_named(&n), ed.ext.ui_faces.get(&n)) {
            (Some((f, st)), _) => (f, st, None),
            (None, Some(a)) => (0, 0, Some(*a)),
            (None, None) => {
                return Err(tr!(
                    "There is no color named {name} ({names}, or a name made with define-face!)",
                    name = n,
                    names = FACE_NAMES
                ));
            }
        },
        None => match face_ref(name)? {
            FaceRef::Inline(a) => (0, 0, Some(a)),
            FaceRef::Named(_) => return Err(tr!("The name of a color must be a string or a symbol")),
        },
    })
}

/// 拡張の文字列の正規表現（regex-match など）。同じものを何度も使うので、コンパイルしたものを覚えておく
fn cached_regex(re: &str) -> Result<regex::Regex, String> {
    thread_local! {
        static CACHE: std::cell::RefCell<std::collections::HashMap<String, regex::Regex>> = Default::default();
    }
    CACHE.with_borrow_mut(|c| {
        if let Some(r) = c.get(re) {
            return Ok(r.clone());
        }
        let r = regex::Regex::new(re).map_err(|e| tr!("Invalid regular expression: {error}", error = e))?;
        if c.len() >= 200 {
            c.clear();
        }
        c.insert(re.to_string(), r.clone());
        Ok(r)
    })
}

/// 一致したグループ（0 が全体）の文字列のリスト。一致しなかったグループは #f
fn groups_of(c: &regex::Captures) -> Vec<SteelVal> {
    c.iter().map(|m| m.map_or(SteelVal::BoolV(false), |m| SteelVal::StringV(m.as_str().into()))).collect()
}

/// 拡張の状態（エディタに 1 つ）
#[derive(Default)]
pub struct Ext {
    /// いまの Engine（作っている間と、Steel を動かしている間は無い）
    engine: Option<Engine>,
    /// 一度でも読み込んだ（それまでの呼び出しは待たせる）
    ready: bool,
    /// Engine を作っている（できたら rx に届く）
    rx: Option<mpsc::Receiver<Result<Engine, String>>>,
    /// 作っている間にファイルが変わった（できたら、もう一度作る）
    again: bool,
    /// 起こしてもらう（Engine ができたとき）
    wake: Option<Arc<dyn Fn() + Send + Sync>>,
    /// 読むファイル（ユーザー、プロジェクトの順）
    files: Vec<PathBuf>,
    /// 最後に読んだときの、ファイルの中身のハッシュ（変わったら読み直す）
    seen: Vec<Option<u64>>,
    cmds: BTreeMap<String, ExtCmd>,
    /// C-g との取り決め（読み取りタスクと共有する）
    pub ctl: Arc<Ctl>,
    /// 準備ができる前に呼ばれたコマンド（ビュー、名前、数引数）
    pending: Vec<(u32, String, Option<Arg>)>,
    /// 次に実行する拡張のコマンドの名前（Cmd::ExtCommand で実行する）
    pub(super) next: Option<String>,
    /// 拡張の Anchor（番号 → バッファ、Anchor）と、バッファごとの集まり
    anchors: BTreeMap<u64, (u32, AnchorId)>,
    anchor_sets: HashMap<u32, AnchorSetId>,
    next_anchor: u64,
    /// 最後に合った正規表現の位置（バッファ、グループごとの範囲）
    last_match: Option<(u32, Groups)>,
    regexes: HashMap<String, Regex>,
    /// C-g で止めた（クライアント、C-g の番号、動かした ms）。編集スレッドのループがクライアントに答える
    interrupted: Vec<(u32, u64, u64)>,
    /// 次の ext_run はコマンドの中（ext_command が立てる）
    in_command: bool,
    /// 次の ext_run はモードラインの関数（ものを変えられない）
    pure: bool,
    /// 色（`define-face!`。名前 → 色と飾り。いまの Engine のもの）
    ui_faces: HashMap<String, Attr>,
    /// 続くキーの一覧に出す、まとまりの名前（`set-prefix-name!`）
    pub(super) prefix_names: HashMap<String, String>,
    /// 言語サーバーのコマンド（サーバーの単位の名前ごと。`set-language-server!` と `define-language` の `lsp`）
    pub(super) servers: HashMap<String, Vec<String>>,
    /// カーソルごとに動かす拡張のコマンド（`each-cursor-command!`）
    pub(super) each_cursor: HashMap<String, bool>,
    /// モードラインを作る関数（`set-mode-line!`。無ければ組み込みのモードライン）
    mode_line: Option<SteelVal>,
    /// ヘッダーラインを作る関数（`set-header-line!`）と、バッファごとのもの（`set-buffer-header-line!`。関数か、部品）
    header_line: Option<SteelVal>,
    headers: HashMap<u32, SteelVal>,
    /// 作ったモードラインとヘッダーライン（新しいものほど後ろ）。関数を呼ぶのは、要素などが変わったときだけ
    lines: Vec<(LineKey, Option<BuiltLine>)>,
    /// 拡張の処理を動かした回数など（変わったら、`lines` を作り直す）
    line_era: u64,
    /// ファイラーの出し方を決める関数（`set-filer-launcher!`。無ければ端末を明け渡す。§5-8）
    filer_launcher: Option<SteelVal>,
    /// インクリメンタルサーチの文字列（ローマ字）を正規表現に変える関数（`set-isearch-migemo-function!`。
    /// 無ければ、初めて使うときに同梱の syake/migemo を読む）
    migemo: Option<SteelVal>,
    /// 行で問い合わせるプロセス（`pipe-process-open`。番号 → プロセス）
    pipes: HashMap<u64, super::pipe::Pipe>,
    next_pipe: u64,
    /// その関数が `filer-run` / `filer-run-pane` で頼んだ起動（Steel から戻ってから動かす）
    filer_launch: Option<super::filer::FilerLaunch>,
    /// いま `filer_launcher` の関数を動かしている（`filer-run` はその中でだけ使える）
    in_filer_launcher: bool,
    /// モードラインの関数を呼んでいる間の、いまのウィンドウの要素
    ml: Option<ModeLineInfo>,
    /// 次の ext_run のいまのバッファ（フック。無ければビューのバッファ）
    run_buf: Option<u32>,
    /// プロジェクトの init.scm を、信頼していないので読まなかった（パス、中身）
    pub(super) untrusted: Option<(PathBuf, String)>,
    /// モード（名前 → モード。いまの Engine のもの）
    modes: HashMap<String, Mode>,
    next_mode: u64,
    /// 設定（モードか、まとまりの名前 → 書いた順。いまの Engine のもの）
    options: HashMap<String, Vec<ModeOption>>,
    /// `use-mode`（モードの名前 → 書いた順。いまの Engine のもの）
    uses: HashMap<String, ModeUse>,
    /// 同梱の拡張が作るモード（名前 → モジュール）と、`use-mode` で要ることになった、まだ読んでいないモジュール
    bundled_modes: HashMap<String, &'static str>,
    want_modules: BTreeSet<&'static str>,
    /// モードを作ったときに見つかった、後で知らせる誤り
    mode_errors: Vec<String>,
    /// ミニバッファの差し込み口（いまの Engine のもの）
    mini: MiniExt,
    /// ミニバッファのコマンドが頼んだこと（Steel から戻ってから行う）
    mini_act: Option<MiniAct>,
    /// autoload で読んだ同梱の拡張（Engine を作り直したら、また読む）
    required: BTreeSet<&'static str>,
    /// いまの Engine の世代（差し替えるたびに増やす）
    pub(super) era: u64,
    /// Scheme の名前の一覧（補完と説明。使うときに作る）
    pub(super) names: Option<Arc<super::steel_names::Catalog>>,
    /// フック（名前 → 関数。いまの Engine のもの）
    hooks: BTreeMap<String, Vec<SteelVal>>,
    /// 動かすのを待っているフック（世代、ビュー、バッファ、名前、引数）
    hook_queue: Vec<Hook>,
    /// ミニバッファの答えを待つコールバック（番号 → 世代、関数）
    callbacks: HashMap<u64, (u64, SteelVal)>,
    next_cb: u64,
    /// タイマー（番号 → 世代、時刻、ビュー、関数）
    timers: BTreeMap<u64, (u64, Instant, Option<u32>, SteelVal)>,
    /// プロセス（番号 → 状態）と、それを動かすもの（初めて使うときに作る）
    procs: HashMap<u64, ExtProc>,
    jobs: Option<crate::shell::ShellJobs>,
    /// HTTP の要求（番号 → 世代、ビュー、終わったら呼ぶ関数）と、それを動かすもの（初めて使うときに作る）
    http_cbs: HashMap<u64, (u64, Option<u32>, SteelVal)>,
    http: Option<crate::http::HttpJobs>,
    /// 文法を取ってきて作っているもの（番号 → 世代、ビュー、終わったら呼ぶ関数）と、それを動かすもの
    install_cbs: HashMap<u64, (u64, Option<u32>, SteelVal)>,
    installs: Option<crate::grammar::InstallJobs>,
    /// 言語の名前（`rust` など） → その言語のバッファに付けるモード（`set-language-mode!`。いまの Engine のもの）
    lang_modes: HashMap<String, String>,
    /// モードのフック（モードの名前 → 関数。`add-mode-hook!`。いまの Engine のもの）
    mode_hooks: HashMap<String, Vec<SteelVal>>,
    /// 言語とモードのつなぎが変わった（開いているバッファのモードのフックを確かめる）
    mode_dirty: bool,
}

impl Ext {
    /// いまの Engine と、その世代（Steel を動かしている間は無い）
    pub(super) fn steel_engine(&self) -> Option<(u64, &Engine)> {
        self.engine.as_ref().map(|e| (self.era, e))
    }

    /// 読んだ init.scm（信頼していないものは除く）
    pub(super) fn init_paths(&self) -> Vec<PathBuf> {
        let untrusted = self.untrusted.as_ref().map(|u| &u.0);
        self.files.iter().filter(|p| Some(*p) != untrusted).cloned().collect()
    }

    /// モードのキー（そのバッファだけのキー）
    pub(super) fn mode_keymap(&self, mode: &str) -> Option<&Keymap> {
        self.modes.get(mode).map(|m| &m.keymap)
    }

    /// ミニバッファのキー（`category` が None なら全体のもの）
    pub(super) fn mini_keymap(&self, category: Option<&str>) -> Option<&Keymap> {
        let m = self.mini.keymaps.get(category.unwrap_or(""))?;
        self.mode_keymap(m)
    }

    /// ミニバッファを開き直したので、前のコールバックは使わない
    pub(super) fn forget_callback(&mut self, n: u64) {
        self.callbacks.remove(&n);
    }

    /// ミニバッファのコマンドが頼んだことを受け取る
    pub(super) fn take_mini_action(&mut self) -> Option<MiniAct> {
        self.mini_act.take()
    }

    /// モードラインに出すモードの名前
    fn mode_label(&self, mode: &str) -> Option<&str> {
        self.modes.get(mode).map(|m| m.label.as_str())
    }

    /// バッファのモード: `set-buffer-mode!` で付けたもの、無ければファイルの名前で決まるもの（`define-mode` の
    /// `files`）、無ければ言語につないだもの（`language`、`set-language-mode!`）
    pub(super) fn buffer_mode<'a>(&'a self, e: &'a BufEntry) -> Option<&'a str> {
        self.named_mode(e).or_else(|| e.lang.and_then(|l| self.lang_modes.get(l.name)).map(String::as_str))
    }

    /// 言語によらずに決まるモード
    fn named_mode<'a>(&'a self, e: &'a BufEntry) -> Option<&'a str> {
        let own = e.ext_mode.as_deref().filter(|m| !self.is_minor(m));
        own.or_else(|| self.file_mode(&e.file.as_ref()?.path))
    }

    fn file_mode(&self, path: &Path) -> Option<&str> {
        let mut modes = self.modes.iter().filter(|(_, m)| !m.decl.minor && !m.decl.files.is_empty()).peekable();
        modes.peek()?;
        let path = slashed(path)?;
        modes.filter(|(_, m)| m.matches_file(&path)).max_by_key(|(_, m)| m.order).map(|(n, _)| n.as_str())
    }

    /// 重ねて付けるものを除いたモードがあるか（まだ読んでいない同梱の拡張のものも）
    pub(super) fn has_major_mode(&self, mode: &str) -> bool {
        self.modes.get(mode).map_or_else(|| self.bundled_modes.contains_key(mode), |m| !m.decl.minor)
    }

    /// 言語とメジャーモードの名前（言語が先。それぞれ名前の順）
    fn mode_names(&self) -> Vec<String> {
        let mut langs: Vec<String> = crate::syntax::names().into_iter().map(str::to_string).collect();
        langs.sort();
        let modes = self.modes.keys().chain(self.bundled_modes.keys()).filter(|m| self.has_major_mode(m));
        let modes: BTreeSet<&String> = modes.collect();
        langs.extend(modes.into_iter().cloned());
        langs
    }

    /// 拡張を読み終えたか
    pub(super) fn ready(&self) -> bool {
        self.ready
    }

    fn is_minor(&self, mode: &str) -> bool {
        self.modes.get(mode).is_some_and(|m| m.decl.minor)
    }

    /// バッファに重ねているモード（`define-minor-mode`）。キーを先に引くものから: そのバッファに付けたもの
    /// （後から付けたものが先）、`global`・`files`・`language` で付くもの（後から作ったものが先）
    pub(super) fn minor_modes(&self, e: &BufEntry) -> Vec<&str> {
        let mut auto: Vec<(&str, &Mode)> =
            self.modes.iter().filter(|(_, m)| m.decl.minor).map(|(n, m)| (n.as_str(), m)).collect();
        if auto.is_empty() {
            return Vec::new();
        }
        let set = |n: &str| e.minor.iter().find(|(m, _)| m == n).map(|(_, on)| *on);
        let path = e.file.as_ref().and_then(|f| slashed(&f.path));
        auto.retain(|(n, m)| {
            set(n).is_none()
                && (m.decl.global == Some(true)
                    || path.as_deref().is_some_and(|p| m.matches_file(p))
                    || e.lang.is_some_and(|l| m.decl.languages.contains(&l.name)))
        });
        auto.sort_by_key(|(_, m)| std::cmp::Reverse(m.order));
        let on = e.minor.iter().rev().filter(|(_, on)| *on);
        let own = on.filter_map(|(n, _)| self.modes.get_key_value(n)).filter(|(_, m)| m.decl.minor);
        let own = own.map(|(n, _)| n.as_str());
        own.chain(auto.into_iter().map(|(n, _)| n)).collect()
    }

    /// 重ねているモードの表示名（モードラインに出すもの。空のものは出さない）
    pub(super) fn minor_labels(&self, e: &BufEntry) -> Option<String> {
        let names = self.minor_modes(e);
        let ls: Vec<&str> = names.into_iter().filter_map(|m| self.mode_label(m)).filter(|l| !l.is_empty()).collect();
        (!ls.is_empty()).then(|| ls.join(" "))
    }

    /// モードと、その `parent` をたどったもの（自分が先）
    pub(super) fn mode_chain<'a>(&'a self, mode: &'a str) -> Vec<&'a str> {
        let mut chain = vec![mode];
        while let Some(p) = chain.last().and_then(|m| self.modes.get(*m)).and_then(|m| m.decl.parent.as_deref()) {
            // 作り直して輪になっても止まる
            if chain.contains(&p) {
                break;
            }
            chain.push(p);
        }
        chain
    }

    /// モードが決めた、バッファを読む言語（`grammar`。無ければ `parent` のもの）
    pub(super) fn mode_grammar(&self, e: &BufEntry) -> Option<&'static Lang> {
        self.mode_chain(self.named_mode(e)?).into_iter().find_map(|m| self.modes.get(m)?.decl.grammar)
    }

    /// モードラインとバッファの一覧に出す、バッファのモードの名前。`define-mode` で作ったモードは、言語の名前より
    /// 先に出す。`own` は、そのバッファだけ変えた名前（モードラインに出すとき）
    pub(super) fn buffer_label<'a>(&'a self, e: &'a BufEntry, own: Option<&'a str>) -> Option<&'a str> {
        if let Some(m) = self.buffer_mode(e).and_then(|m| self.modes.get(m)).filter(|m| m.decl.declared) {
            return own.or(Some(&m.label));
        }
        e.lang.map(|l| l.label).or(own).or_else(|| self.mode_label(e.ext_mode.as_deref()?))
    }

    /// モードと設定（option）の説明の原文（訳がそろっているかのテスト）
    #[cfg(test)]
    pub(super) fn mode_docs(&self) -> Vec<String> {
        let options = self.options.values().flatten().map(|o| o.doc.clone()).filter(|d| !d.is_empty());
        self.modes.values().filter_map(|m| m.decl.doc.clone()).chain(options).collect()
    }

    /// Engine を作っている（テスト用）
    #[cfg(test)]
    pub(super) fn building(&self) -> bool {
        self.rx.is_some()
    }
}

/// 正規表現の一致の、グループごとの範囲（合わなかったグループは None）
type Groups = Vec<Option<(usize, usize)>>;

/// Steel を動かしている間の、エディタへの道（ホスト関数が使う）
struct Ctx {
    ed: *mut Editor,
    /// コマンドを実行したビュー（読み込みのときは無い）
    view: Option<u32>,
    /// いまのバッファ（`set-buffer!` で変わる）
    buf: u32,
    arg: Option<i64>,
    /// この呼び出しで編集したバッファ（undo を区切った）
    touched: Vec<u32>,
    /// コマンドの中か（コマンドなら、表示しているバッファの undo はコマンドの前で区切ってある）
    in_command: bool,
    /// モードラインの関数の中（編集やポイントの移動など、ものを変えることはできない）
    pure: bool,
    /// 読み取り専用の範囲も変える（`with-inhibit-read-only`。emacs の `inhibit-read-only`。呼び出しごとに戻す）
    inhibit_read_only: bool,
    /// 使う人の操作への断り（`user-error`、検索の文字列の誤りなど）。拡張の誤りではないので、場所を付けずに知らせる
    user_error: Option<String>,
}

/// 使う人の操作への断りにする
fn user_err(ctx: &mut Ctx, msg: String) -> String {
    ctx.user_error = Some(msg.clone());
    msg
}

/// ものを変えるホスト関数の始めに確かめる
fn writable(ctx: &Ctx) -> Result<(), String> {
    if ctx.pure { Err(tr!("Functions for the mode line cannot change buffers or point")) } else { Ok(()) }
}

thread_local! {
    static CTX: RefCell<Option<Ctx>> = const { RefCell::new(None) };
}

fn err(msg: impl Into<String>) -> SteelErr {
    SteelErr::new(ErrorKind::Generic, msg.into())
}

/// エディタに触れる（Steel を動かしている間だけ）
fn with_ed<R>(f: impl FnOnce(&mut Editor, &mut Ctx) -> Result<R, String>) -> Result<R, SteelErr> {
    CTX.with(|c| {
        let mut g = c.borrow_mut();
        let ctx = g.as_mut().ok_or_else(|| err(tr!("Not available outside the editor")))?;
        // SAFETY: ctx.ed は ext_run が &mut self から作り、Steel を動かしている間だけ置く。その間 ext_run は
        // self に触れない。ホスト関数は Steel を呼び返さないので、ここが入れ子になることは無い
        let ed = unsafe { &mut *ctx.ed };
        f(ed, ctx).map_err(err)
    })
}

impl Editor {
    // -----------------------------------------------------------------------
    // 読み込み
    // -----------------------------------------------------------------------

    /// 拡張を始める: 裏で Engine を作り、できたら `wake` で起こしてもらう（poll_ext で読む）
    pub fn ext_start(&mut self, files: Vec<PathBuf>, ctl: Arc<Ctl>, wake: Arc<dyn Fn() + Send + Sync>) {
        self.ext.files = files;
        self.ext.ctl = ctl;
        self.ext.wake = Some(wake);
        self.ext_build();
    }

    /// 拡張をいまのスレッドで読む（テスト用。Engine を作るのに 0.1〜0.2 秒かかる）
    #[cfg(test)]
    pub(super) fn ext_start_now(&mut self, files: Vec<PathBuf>) {
        self.ext.files = files;
        match crate::ext::build(install) {
            Ok(e) => self.ext_load(e),
            Err(e) => panic!("Engine を作れない: {e}"),
        }
    }

    fn ext_build(&mut self) {
        if self.ext.rx.is_some() {
            self.ext.again = true;
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.ext.rx = Some(rx);
        let wake = self.ext.wake.clone();
        crate::ext::build_in_background(install, move |r| {
            let _ = tx.send(r);
            if let Some(w) = wake {
                w();
            }
        });
    }

    /// Engine ができていれば、ファイルを読む
    pub fn poll_ext(&mut self) {
        self.ext_poll_done();
        let Some(rx) = &self.ext.rx else { return };
        let r = match rx.try_recv() {
            Ok(r) => r,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => Err(tr!("The thread that makes the Engine has died")),
        };
        self.ext.rx = None;
        self.ext_poll_r(r);
        if std::mem::take(&mut self.ext.again) {
            self.ext_build();
        }
    }

    fn ext_poll_r(&mut self, r: Result<Engine, String>) {
        match r {
            Ok(engine) => self.ext_load(engine),
            Err(e) => {
                log!("拡張の Engine を作れない: {e}");
                self.log_message(&tr!("Cannot make the Engine for extensions: {error}", error = e));
                self.ext.ready = true;
            }
        }
    }

    /// ファイルの中身（ハッシュ）
    fn ext_hashes(&self) -> Vec<Option<u64>> {
        let shadows = BUNDLED.iter().filter_map(|(name, _)| self.ext_shadow(name));
        self.ext
            .files
            .iter()
            .cloned()
            .chain(shadows)
            .map(|p| std::fs::read(p).ok().map(|b| crate::file::hash(&b)))
            .collect()
    }

    /// 同梱の拡張を差し替えるファイル（`<設定のフォルダ>/scheme/syake/calendar.scm`）。設定のフォルダは init.scm の隣
    fn ext_shadow(&self, module: &str) -> Option<PathBuf> {
        let dir = self.ext.files.first()?.parent()?;
        Some(dir.join(SCHEME_DIR).join(format!("{module}.scm")))
    }

    /// 同梱の拡張を Engine に登録し（中身は require したときにコンパイルする）、autoload のコマンドを並べる
    fn ext_register_bundled(&mut self) {
        for (name, text) in BUNDLED {
            let shadow = self.ext_shadow(name).and_then(|p| std::fs::read_to_string(&p).ok().map(|s| (p, s)));
            let src = match shadow {
                Some((p, s)) => {
                    log!("同梱の拡張 {name} の代わりに {} を使う", p.display());
                    s
                }
                None => text.to_string(),
            };
            for m in mode_names(&src) {
                self.ext.bundled_modes.insert(m, name);
            }
            for (cmd, doc, toggle) in autoloads(&src) {
                self.ext.cmds.insert(cmd, ExtCmd { doc, toggle, func: None, module: Some(name) });
            }
            if let Some(e) = self.ext.engine.as_mut() {
                e.register_steel_module(name.to_string(), src);
            }
        }
    }

    /// 同梱の拡張を読む（require）。読んだものは、Engine を作り直したときにも読む
    fn ext_require(&mut self, view: Option<u32>, module: &'static str) -> Result<(), ExtError> {
        let src = format!("(require \"{module}\")");
        self.ext_run(view, None, move |e| e.compile_and_run_raw_program(src).map(|_| ()))?;
        self.ext.required.insert(module);
        Ok(())
    }

    /// 拡張のファイルが変わっていれば読み直す（設定と同じきっかけで）
    pub(super) fn ext_check(&mut self) {
        if !self.ext.files.is_empty() && self.ext.ready && self.ext_hashes() != self.ext.seen {
            self.ext_build();
        }
    }

    /// 読み直す（M-x reload-config）
    pub(super) fn ext_reload(&mut self) {
        if !self.ext.files.is_empty() {
            self.ext_build();
        }
    }

    /// 新しい Engine にファイルを読む。エラーが無ければ（初めてならエラーがあっても）差し替える
    fn ext_load(&mut self, engine: Engine) {
        let startup = !self.ext.ready;
        let old_engine = self.ext.engine.replace(engine);
        let old_cmds = std::mem::take(&mut self.ext.cmds);
        let old_hooks = std::mem::take(&mut self.ext.hooks);
        let old_modes = std::mem::take(&mut self.ext.modes);
        let old_options = std::mem::take(&mut self.ext.options);
        let old_uses = std::mem::take(&mut self.ext.uses);
        self.ext.bundled_modes.clear();
        self.ext.want_modules.clear();
        self.ext.mode_errors.clear();
        self.ext.add_special_mode();
        let old_mini = std::mem::take(&mut self.ext.mini);
        let old_lang_modes = std::mem::take(&mut self.ext.lang_modes);
        let old_mode_hooks = std::mem::take(&mut self.ext.mode_hooks);
        let old_faces = std::mem::take(&mut self.ext.ui_faces);
        let old_each = std::mem::take(&mut self.ext.each_cursor);
        let old_prefix = std::mem::take(&mut self.ext.prefix_names);
        let old_servers = std::mem::take(&mut self.ext.servers);
        let old_langs = crate::syntax::custom();
        if !old_langs.is_empty() {
            crate::syntax::set_custom(Vec::new());
        }
        let old_mode_line = self.ext.mode_line.take();
        let old_header_line = (self.ext.header_line.take(), std::mem::take(&mut self.ext.headers));
        let old_filer_launcher = self.ext.filer_launcher.take();
        let old_migemo = self.ext.migemo.take();
        let old_era = self.ext.era;
        self.ext.era += 1;
        let first_anchor = self.ext.next_anchor;
        self.ext.seen = self.ext_hashes();
        self.ext.untrusted = None;
        let mut errors = Vec::new();
        let mut loaded = Vec::new();
        // 同梱の拡張（init.scm より先。init.scm から require して設定できる）
        self.ext_register_bundled();
        // ファイラーの出し方は同梱の拡張が決める（init.scm の set-filer-launcher! で上書きできる。§5-8）
        self.ext.required.insert(FILER_MODULE);
        for m in std::mem::take(&mut self.ext.required) {
            if let Err(e) = self.ext_require(None, m) {
                errors.push(e);
            }
        }
        for (i, path) in self.ext.files.clone().into_iter().enumerate() {
            let Ok(src) = std::fs::read_to_string(&path) else { continue };
            // プロジェクトの init.scm は、信頼したものだけ読む
            if i > 0 && !self.trust.is_trusted(&path, &src) {
                self.ext.untrusted = Some((path, src));
                continue;
            }
            let p = path.clone();
            match self.ext_run(None, None, move |e| e.compile_and_run_raw_program_with_path(src, p).map(|_| ())) {
                Ok(()) => loaded.push(path),
                Err(e) => errors.push(e),
            }
        }
        let names = loaded.iter().map(|p| label(p)).collect::<Vec<_>>().join(&tr!(", "));
        // エラーがあれば前の Engine に戻す（初めて読むときは、エラーがあっても読めた所までを使う）
        let keep_old = !errors.is_empty() && old_engine.is_some();
        if !keep_old {
            // 前の Engine の Anchor を外す
            let old: Vec<u64> = self.ext.anchors.range(..first_anchor).map(|(k, _)| *k).collect();
            self.ext_remove_anchors(&old);
            self.ext_drop_era(old_era);
            drop(old_hooks);
            drop(old_modes);
            drop(old_options);
            drop(old_uses);
            drop(old_mini);
            drop(old_lang_modes);
            drop(old_mode_hooks);
            drop(old_faces);
            drop(old_mode_line);
            drop(old_header_line);
            drop(old_filer_launcher);
            drop(old_migemo);
            drop(old_cmds);
            drop(old_engine);
            // 言語につないだモードのフック（起動の後で拡張を読んだときの、開いているバッファにも）
            self.ext.mode_dirty = true;
            if !loaded.is_empty() {
                let n = self.ext.cmds.values().filter(|c| c.module.is_none()).count();
                log!("拡張を読んだ: {names}（コマンド {n} 個）");
            }
            if !startup && errors.is_empty() {
                let msg = if loaded.is_empty() {
                    tr!("Removed the extensions")
                } else {
                    tr!("Reloaded the extensions ({files})", files = names)
                };
                self.echo_all(msg);
            }
        } else {
            // 前の Engine に戻す（読みかけの Anchor は外す）
            let new: Vec<u64> = self.ext.anchors.range(first_anchor..).map(|(k, _)| *k).collect();
            self.ext_remove_anchors(&new);
            self.ext_drop_era(self.ext.era);
            self.ext.era = old_era;
            self.ext.engine = old_engine;
            self.ext.cmds = old_cmds;
            self.ext.hooks = old_hooks;
            self.ext.modes = old_modes;
            self.ext.options = old_options;
            self.ext.uses = old_uses;
            self.ext.mini = old_mini;
            self.ext.lang_modes = old_lang_modes;
            self.ext.mode_hooks = old_mode_hooks;
            self.ext.ui_faces = old_faces;
            self.ext.each_cursor = old_each;
            self.ext.prefix_names = old_prefix;
            self.ext.servers = old_servers.clone();
            crate::syntax::set_custom(old_langs.clone());
            self.ext.mode_line = old_mode_line;
            (self.ext.header_line, self.ext.headers) = old_header_line;
            self.ext.filer_launcher = old_filer_launcher;
            self.ext.migemo = old_migemo;
        }
        if let Some(first) = errors.first() {
            let short = first.short.clone();
            for e in &errors {
                log!("拡張のエラー: {}", e.full);
                self.log_message(&tr!("Error in an extension:\n{error}", error = e.full));
            }
            let msg = if keep_old {
                tr!("Error in an extension (the previous extensions are kept): {error} (see *Messages*)", error = short)
            } else {
                tr!("Error in an extension: {error} (see *Messages*)", error = short)
            };
            self.ext_notify(msg);
        }
        if self.ext.untrusted.is_some() {
            let notice = tr!(
                "The .syake/init.scm of the project is not loaded until you trust it (M-x trust-project shows the contents)"
            );
            log!("{notice}");
            if startup {
                self.ext_notify(notice);
            } else {
                self.log_message(&notice);
            }
        }
        self.ext.ready = true;
        self.forget_all_local();
        // 足した言語か、言語サーバーのコマンドが変わったら、開いているバッファにも当てる
        if !keep_old && (!old_langs.is_empty() || !crate::syntax::custom().is_empty()) {
            self.highlighter.forget_failed();
            self.redetect_languages();
        }
        if self.ext.servers != old_servers {
            self.lsp_reconfigure();
        }
        self.ext_check_bindings();
        if let Some(msg) = self.unknown_mode_notice() {
            log!("{msg}");
            self.ext_notify(msg);
        }
        for (id, name, arg) in std::mem::take(&mut self.ext.pending) {
            if self.views.contains_key(&id) {
                self.ext.next = Some(name);
                self.views.get_mut(&id).expect("上で確かめた").arg = arg;
                self.run_with(id, Cmd::ExtCommand, None);
            }
        }
    }

    /// 知らせる。まだクライアントがつないでいなければ、最初につないだクライアントに（設定のエラーと同じ）
    fn ext_notify(&mut self, msg: String) {
        if self.views.is_empty() {
            self.log_message(&msg);
            self.config_error.get_or_insert(msg);
        } else {
            self.echo_all(msg);
        }
    }

    /// 設定の `[keys]` で割り当てた拡張のコマンドが無ければ、*Messages* に残す
    fn ext_check_bindings(&mut self) {
        let missing: Vec<String> = self
            .keymap
            .ext_bindings()
            .into_iter()
            .filter(|(_, n)| !self.ext.cmds.contains_key(&**n))
            .map(|(k, n)| format!("{k} = \"{n}\""))
            .collect();
        if !missing.is_empty() {
            let msg = tr!(
                "{names} in [keys] of the settings is not a built-in command or a command of an extension (init.scm)",
                names = missing.join(&tr!(", "))
            );
            log!("{msg}");
            self.log_message(&msg);
        }
    }

    /// 設定を読み直した後（キーの割り当てが変わったかもしれない）
    pub(super) fn ext_after_config(&mut self) {
        if self.ext.ready {
            self.ext_check_bindings();
        }
    }

    /// 世代 `era` のコールバック、タイマー、待っているフックを捨てる
    fn ext_drop_era(&mut self, era: u64) {
        let x = &mut self.ext;
        x.callbacks.retain(|_, (g, _)| *g != era);
        x.timers.retain(|_, (g, ..)| *g != era);
        x.hook_queue.retain(|h| h.era != era);
        x.pipes.retain(|_, p| p.era != era);
        let old: Vec<u64> = x.procs.iter().filter(|(_, p)| p.era == era).map(|(k, _)| *k).collect();
        for k in old {
            x.procs.remove(&k);
            if let Some(j) = &mut x.jobs {
                j.cancel(k);
            }
        }
        x.install_cbs.retain(|_, (g, ..)| *g != era);
        let old: Vec<u64> = x.http_cbs.iter().filter(|(_, (g, ..))| *g == era).map(|(k, _)| *k).collect();
        for k in old {
            x.http_cbs.remove(&k);
            if let Some(h) = &mut x.http {
                h.cancel(k);
            }
        }
    }

    /// バックエンドを止めるとき: 拡張のプロセスを止める
    pub fn ext_shutdown(&mut self) {
        self.ext.procs.clear();
        self.ext.pipes.clear();
        self.ext.http_cbs.clear();
        self.ext.install_cbs.clear();
        if let Some(h) = &mut self.ext.http {
            h.cancel_all();
        }
        let Some(j) = &mut self.ext.jobs else { return };
        j.cancel_all();
        // 止まるのを少し待つ（プロセスグループを分けているので、放っておくと残る）
        let until = Instant::now() + Duration::from_millis(500);
        while j.running() > 0 && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
            j.take();
        }
    }

    fn ext_remove_anchors(&mut self, serials: &[u64]) {
        for s in serials {
            if let Some((b, a)) = self.ext.anchors.remove(s)
                && let (Some(e), Some(set)) = (self.bufs.get_mut(&b), self.ext.anchor_sets.get(&b))
            {
                e.buf.remove_anchor(*set, a);
            }
        }
    }

    /// バッファを消した
    pub(super) fn ext_buffer_killed(&mut self, b: u32) {
        self.ext.anchor_sets.remove(&b);
        self.ext.headers.remove(&b);
        self.ext.anchors.retain(|_, (x, _)| *x != b);
        if self.ext.last_match.as_ref().is_some_and(|(x, _)| *x == b) {
            self.ext.last_match = None;
        }
    }

    // -----------------------------------------------------------------------
    // 呼び出し
    // -----------------------------------------------------------------------

    /// Steel を動かす。エラーは整形した文字列（ファイル、行、桁つき）で返す
    fn ext_run<R>(
        &mut self,
        view: Option<u32>,
        arg: Option<Arg>,
        f: impl FnOnce(&mut Engine) -> Result<R, SteelErr>,
    ) -> Result<R, ExtError> {
        let Some(mut engine) = self.ext.engine.take() else {
            return Err(ExtError::plain(tr!(
                "A command of an extension cannot run another command of an extension (call it as a function)"
            )));
        };
        let buf = match (self.ext.run_buf.take().filter(|b| self.bufs.contains_key(b)), view) {
            (Some(b), _) => b,
            (None, Some(v)) => self.views[&v].buf,
            (None, None) => {
                self.buffer_by_name(SCRATCH).or_else(|| self.bufs.keys().next().copied()).unwrap_or_default()
            }
        };
        let ctl = self.ext.ctl.clone();
        let in_command = std::mem::take(&mut self.ext.in_command);
        let pure = std::mem::take(&mut self.ext.pure);
        if !pure {
            self.ext_lines_changed();
        }
        let ctx = Ctx {
            ed: self as *mut Editor,
            view,
            buf,
            arg: arg.map(|a| a.count()),
            touched: Vec::new(),
            in_command,
            pure,
            inhibit_read_only: false,
            user_error: None,
        };
        CTX.with(|c| *c.borrow_mut() = Some(ctx));
        ctl.begin(engine.get_thread_state_controller());
        let t = Instant::now();
        let r = f(&mut engine);
        let interrupted = ctl.end();
        let user_error = CTX.with(|c| c.borrow_mut().take()).and_then(|c| c.user_error);
        let ms = t.elapsed().as_millis() as u64;
        let r = r.map_err(|e| match interrupted {
            Some(_) => ExtError::plain(tr!("Interrupted with C-g (after {ms} ms)", ms)),
            // with-handler で拾われた後に、ほかの誤りで止まったのでないかを確かめる
            None if user_error.as_ref().is_some_and(|m| e.to_string().ends_with(m.as_str())) => {
                ExtError { user: true, ..ExtError::plain(user_error.unwrap_or_default()) }
            }
            None => {
                let full = engine.raise_error_to_string(e.clone()).unwrap_or_else(|| e.to_string());
                ExtError { short: short_error(&e, &full), full: full.trim_end().to_string(), user: false }
            }
        });
        self.ext.engine = Some(engine);
        if let Some((client, seq)) = interrupted {
            self.ext.interrupted.push((client, seq, ms));
        }
        r
    }

    /// C-g で止めた呼び出し（クライアント、C-g の番号、動かした ms）。編集スレッドのループが答える
    pub fn take_ext_interrupted(&mut self) -> Vec<(u32, u64, u64)> {
        std::mem::take(&mut self.ext.interrupted)
    }

    /// 拡張のコマンドがあるか（準備ができる前は、あるかもしれない）
    pub(super) fn ext_command_names(&self) -> Vec<(String, String)> {
        self.ext.cmds.iter().map(|(n, c)| (n.clone(), c.doc())).collect()
    }

    /// 一度でも読み込んだ（それまでは、名前の分からないコマンドも待たせる）
    pub(super) fn ext_ready(&self) -> bool {
        self.ext.ready || self.ext.files.is_empty()
    }

    pub(super) fn ext_has_command(&self, name: &str) -> bool {
        self.ext.cmds.contains_key(name)
    }

    pub(super) fn ext_doc(&self, name: &str) -> Option<String> {
        self.ext.cmds.get(name).map(ExtCmd::doc)
    }

    /// 拡張のコマンドを実行する（Cmd::ExtCommand から）
    pub(super) fn ext_command(&mut self, id: u32, arg: Option<Arg>) -> Result<(), String> {
        let name = self.ext.next.take().ok_or_else(|| tr!("The command of the extension has no name"))?;
        if !self.ext.ready {
            self.ext.pending.push((id, name, arg));
            self.echo(id, tr!("Loading the extensions. The command runs when they are ready"));
            return Ok(());
        }
        let func = match self.ext.cmds.get(&name).map(|c| (c.func.clone(), c.module)) {
            Some((Some(f), _)) => f,
            // autoload: 同梱の拡張を読んでから呼ぶ
            Some((None, Some(m))) => {
                self.ext_require(Some(id), m).map_err(|e| {
                    if e.full != e.short {
                        self.log_message(&e.full);
                    }
                    e.short
                })?;
                match self.ext.cmds.get(&name).and_then(|c| c.func.clone()) {
                    Some(f) => f,
                    None => {
                        return Err(tr!("{module} was loaded, but it has no command named {name}", module = m, name));
                    }
                }
            }
            _ => return Err(tr!("No command named {name}", name)),
        };
        // 動かしている間は Engine を見られないので、名前の一覧を先に作っておく（2 度目からは、C-h f のときだけ新しくする）
        if self.ext.names.is_none() || name == "describe-function" {
            self.steel_catalog();
        }
        self.ext.in_command = true;
        self.ext_run(Some(id), arg, move |e| e.call_function_with_args(func, Vec::new()).map(|_| ())).map_err(|e| {
            if e.full != e.short {
                self.log_message(&e.full);
            }
            e.short
        })
    }

    /// M-:（eval-expression）。式を評価して、値をエコー領域に出す
    pub(super) fn ext_eval(&mut self, id: u32, src: String) {
        if !self.ext.ready || self.ext.engine.is_none() {
            self.echo(id, tr!("Loading the extensions (try again in a moment)"));
            return;
        }
        let before = self.bufs[&self.views[&id].buf].buf.version();
        self.before_command(id, Cmd::EvalExpression);
        self.ext.in_command = true;
        let r = self.ext_run(Some(id), None, move |e| e.compile_and_run_raw_program(src));
        match r {
            Ok(vals) => {
                let v = vals.last().map(display).unwrap_or_default();
                // 値を出す（エコー領域が使われていなければ）
                if self.views.get(&id).is_some_and(|v| v.echo.is_empty()) || self.cur(id).buf.version() == before {
                    self.echo(id, v);
                }
            }
            Err(e) => {
                if e.full != e.short {
                    self.log_message(&e.full);
                }
                self.echo(id, e.short);
            }
        }
    }
}

/// 拡張のエラー: エコー領域に出す 1 行と、*Messages* に残す全体（ファイル、行、桁、下線つき）
struct ExtError {
    short: String,
    full: String,
    /// 使う人の操作への断り（`user-error`）
    user: bool,
}

impl ExtError {
    fn plain(msg: impl Into<String>) -> Self {
        let msg = msg.into();
        ExtError { short: msg.clone(), full: msg, user: false }
    }
}

/// 1 行の形: 「init.scm:3:5: 内容」（ホスト関数のエラーは、種類の Generic を付けない）
fn short_error(e: &SteelErr, full: &str) -> String {
    let s = e.to_string();
    let s = s.strip_prefix("Error: ").unwrap_or(&s);
    let s = s.strip_prefix("Generic: ").unwrap_or(s).trim().to_string();
    // 場所（報告の「┌─ /path/init.scm:3:5」）。ファイルの名前だけにする
    let at = full.lines().find_map(|l| l.split_once("┌─")).map(|(_, p)| p.trim().to_string());
    match at {
        // M-: の式にはファイルが無い（「:1:2」）ので、場所を付けない
        Some(p) if !p.starts_with(':') => {
            // 同梱の拡張はモジュールの名前（syake/calendar:3:5）のまま
            let bundled = BUNDLED.iter().any(|(n, _)| p.starts_with(&format!("{n}:")));
            let name = if bundled { p.clone() } else { p.rsplit(['/', '\\']).next().unwrap_or(&p).to_string() };
            format!("{name}: {s}")
        }
        _ => s,
    }
}

/// 値を見せる形（文字列は引用符を付けない。emacs の message と同じ）
fn display(v: &SteelVal) -> String {
    match v {
        SteelVal::StringV(s) => s.to_string(),
        SteelVal::Void => String::new(),
        v => v.to_string(),
    }
}

// ---------------------------------------------------------------------------
// ホスト API
// ---------------------------------------------------------------------------

/// バッファの位置（isize で受けて確かめる）
fn pos(ed: &Editor, b: u32, n: isize) -> Result<usize, String> {
    let buf = &ed.bufs.get(&b).ok_or_else(|| tr!("The buffer no longer exists"))?.buf;
    let len = buf.len_bytes();
    if n < 0 || n as usize > len {
        return Err(tr!("Position {pos} is outside the buffer (0 to {max})", pos = n, max = len));
    }
    if !buf.is_char_boundary(n as usize) {
        return Err(tr!("Position {pos} is not on a character boundary", pos = n));
    }
    Ok(n as usize)
}

/// 拡張を動かしたビューでの、いまのバッファの幅の決め方
fn ext_metrics(ed: &Editor, ctx: &Ctx) -> super::render::Metrics {
    super::render::Metrics::new(&ed.settings_of(ctx.view, ctx.buf))
}

/// 設定の値を Scheme の値にする
/// 設定に書く値。文字列は、文字列の設定ならそのまま、ほかの設定なら TOML の書き方（`4`、`["a", "b"]`）として読む
fn setting_value(key: &str, v: &SteelVal) -> Result<toml_edit::Value, String> {
    Ok(match v {
        SteelVal::BoolV(b) => (*b).into(),
        SteelVal::IntV(n) => (*n as i64).into(),
        SteelVal::StringV(s) => {
            let text: toml_edit::Value = s.as_str().into();
            let fits = |v: &toml_edit::Value| crate::config::Settings::default().set(key, v).is_ok();
            match s.trim().parse::<toml_edit::Value>() {
                Ok(v) if !fits(&text) && !v.is_str() => v,
                _ => text,
            }
        }
        SteelVal::ListV(l) => {
            let items: Option<toml_edit::Array> = l
                .iter()
                .map(|x| match x {
                    SteelVal::StringV(s) => Some(s.to_string()),
                    _ => None,
                })
                .collect();
            items.ok_or_else(|| tr!("The list must have only strings"))?.into()
        }
        _ => {
            return Err(tr!(
                "The value of a setting must be a number, a string, #t, #f, a list of strings or 'default"
            ));
        }
    })
}

fn from_setting(v: &toml_edit::Value) -> SteelVal {
    use toml_edit::Value;
    match v {
        Value::Boolean(b) => SteelVal::BoolV(*b.value()),
        Value::Integer(n) => SteelVal::IntV(*n.value() as isize),
        Value::Array(a) => SteelVal::ListV(a.iter().map(from_setting).collect()),
        v => SteelVal::StringV(v.as_str().unwrap_or_default().into()),
    }
}

fn int(n: usize) -> isize {
    n as isize
}

impl Editor {
    /// 拡張から見たバッファ `b` のポイント（コマンドのビューが表示していればそのポイント、無ければバッファのポイント）
    fn ext_point(&self, ctx: &Ctx, b: u32) -> usize {
        match ctx.view {
            Some(v) if self.views.get(&v).is_some_and(|v| v.buf == b) => self.point(v),
            _ => {
                let e = &self.bufs[&b];
                e.buf.anchor(syake_buffer::Buffer::MARKS, e.point)
            }
        }
    }

    fn ext_set_point(&mut self, ctx: &Ctx, b: u32, p: usize) {
        match ctx.view {
            Some(v) if self.views.get(&v).is_some_and(|v| v.buf == b) => self.set_point(v, p),
            _ => {
                let e = self.bufs.get_mut(&b).expect("確かめた");
                e.buf.move_anchor(syake_buffer::Buffer::MARKS, e.point, p);
            }
        }
    }

    /// 拡張からの編集（読み取り専用なら断る。この呼び出しで初めて編集するバッファは、undo を区切る）
    fn ext_edit(&mut self, ctx: &mut Ctx, range: std::ops::Range<usize>, text: &str) -> Result<(), String> {
        writable(ctx)?;
        let b = ctx.buf;
        let e = self.bufs.get_mut(&b).ok_or_else(|| tr!("The buffer no longer exists"))?;
        if e.read_only {
            return Err(tr!("{name} is read-only", name = e.name));
        }
        if !ctx.inhibit_read_only && e.buf.blocks(&range, text) {
            return Err(read_only_text());
        }
        let first = !ctx.touched.contains(&b);
        if first {
            ctx.touched.push(b);
            let command_buf =
                ctx.in_command && ctx.view.is_some_and(|v| self.views.get(&v).is_some_and(|v| v.buf == b));
            if !command_buf {
                e.buf.undo_boundary();
            }
        }
        let e = self.bufs.get_mut(&b).expect("上で確かめた");
        if ctx.inhibit_read_only {
            e.buf.edit_unguarded(range, text);
        } else {
            e.buf.edit(range, text);
        }
        Ok(())
    }

    fn ext_regex(&mut self, re: &str) -> Result<Regex, String> {
        if let Some(r) = self.ext.regexes.get(re) {
            return Ok(r.clone());
        }
        // ^ と $ は行の先頭と末尾に合う（emacs と同じ）
        let r = regex::RegexBuilder::new(re)
            .multi_line(true)
            .build()
            .map_err(|e| tr!("Not a valid regular expression: {error}", error = e))?;
        if self.ext.regexes.len() > 64 {
            self.ext.regexes.clear();
        }
        self.ext.regexes.insert(re.to_string(), r.clone());
        Ok(r)
    }

    /// 正規表現で探す（前へ / 後ろへ）。合えばポイントを動かし、合った所の端を返す
    fn ext_search(&mut self, ctx: &Ctx, re: &str, forward: bool) -> Result<Option<usize>, String> {
        writable(ctx)?;
        let r = self.ext_regex(re)?;
        let b = ctx.buf;
        let p = self.ext_point(ctx, b);
        let buf = &self.bufs[&b].buf;
        // 行の途中から切り出すと ^ と $ が切れ目に合ってしまうので、行の単位で切り出す
        let caps = if forward {
            let ls = buf.line_start(buf.line_of(p));
            let text = buf.slice(ls..buf.len_bytes());
            r.captures_at(&text, p - ls).map(|c| shift(&c, ls))
        } else {
            // 後ろへ: ポイントより前で終わる、最後の一致
            let le = buf.line_end(buf.line_of(p));
            let text = buf.slice(0..le);
            r.captures_iter(&text).filter(|c| c.get(0).is_some_and(|m| m.end() <= p)).last().map(|c| shift(&c, 0))
        };
        let Some(groups) = caps else { return Ok(None) };
        let (s, e) = groups[0].expect("全体は合っている");
        let to = if forward { e } else { s };
        self.ext.last_match = Some((b, groups));
        self.ext_set_point(ctx, b, to);
        Ok(Some(to))
    }

    fn ext_match(&self, n: isize) -> Result<Option<(u32, usize, usize)>, String> {
        let Some((b, groups)) = &self.ext.last_match else { return Err(tr!("Nothing has been searched for yet")) };
        if n < 0 || n as usize >= groups.len() {
            return Err(tr!("There is no group {n} (0 to {max})", n, max = groups.len() - 1));
        }
        Ok(groups[n as usize].map(|(s, e)| (*b, s, e)))
    }

    fn ext_anchor(&self, a: AnchorRef) -> Result<(u32, usize), String> {
        let (b, id) = *self.ext.anchors.get(&a.0).ok_or_else(|| tr!("This anchor was deleted"))?;
        let set = self.ext.anchor_sets.get(&b).ok_or_else(|| tr!("The buffer no longer exists"))?;
        let e = self.bufs.get(&b).ok_or_else(|| tr!("The buffer no longer exists"))?;
        Ok((b, e.buf.anchor(*set, id)))
    }

    fn ext_make_anchor(&mut self, b: u32, p: usize, bias: Bias) -> AnchorRef {
        let e = self.bufs.get_mut(&b).expect("確かめた");
        let set = *self.ext.anchor_sets.entry(b).or_insert_with(|| e.buf.add_anchor_set());
        let id = e.buf.create_anchor(set, p, bias);
        let n = self.ext.next_anchor;
        self.ext.next_anchor += 1;
        self.ext.anchors.insert(n, (b, id));
        AnchorRef(n)
    }

    fn ext_buffer(&self, b: BufRef) -> Result<u32, String> {
        self.bufs.contains_key(&b.0).then_some(b.0).ok_or_else(|| tr!("The buffer no longer exists"))
    }
}

/// 合った位置をバッファの位置にずらす
fn shift(c: &regex::Captures, base: usize) -> Groups {
    c.iter().map(|m| m.map(|m| (base + m.start(), base + m.end()))).collect()
}

/// 拡張の Scheme の部分（ホスト関数の上に作るもの）
const PRELUDE: &str = r#"
;; いまのバッファを b にして body を動かし、元に戻す
(define-syntax with-current-buffer
  (syntax-rules ()
    [(_ b body ...)
     (let ([%old (current-buffer)])
       (set-buffer! b)
       (let ([%r (begin body ...)])
         (set-buffer! %old)
         %r))]))

;; ポイントを動かしても、元に戻す
(define-syntax with-inhibit-read-only
  (syntax-rules ()
    [(_ body ...)
     (let ([%old (inhibit-read-only?)])
       (set-inhibit-read-only! #t)
       (let ([%r (begin body ...)])
         (set-inhibit-read-only! %old)
         %r))]))

(define-syntax save-excursion
  (syntax-rules ()
    [(_ body ...)
     (let ([%a (make-anchor (point))])
       (let ([%r (begin body ...)])
         (goto-char! (anchor-pos %a))
         (delete-anchor! %a)
         %r))]))

;; モードを、項目を並べて作る:
;;   (define-mode "todo-mode" "Todo"
;;     (doc "説明") (files "*.todo" "TODO") (language 言語 ...) (grammar 言語)
;;     (keys ("C-c C-n" "next-line") ...) (cmd todo-x "C-c x" "説明" 式 ...) (hook 関数 ...))
;; 名前は、記号（todo-mode）でも文字列でもよい。中身を確かめるのは define-mode* （どの項目の誤りかを知らせるため）
(define-syntax define-mode
  (syntax-rules ()
    [(_ name label clause ...)
     (define-mode* 'name label (list (mode-clause* clause) ...) #f)]))

;; 重ねて付けるモード。項目は define-mode と同じで、grammar の代わりに (global #t) と (off-hook 関数 ...) がある。
;; 名前と同じコマンドができ、M-x で付け外しする
(define-syntax define-minor-mode
  (syntax-rules ()
    [(_ name label clause ...)
     (define-mode* 'name label (list (mode-clause* clause) ...) (lambda () (toggle-minor-mode* 'name)))]))

;; あるモードを init.scm で調整する（キー、設定、フック、対象のファイルなどを足す）。同梱の拡張のモードは、読む前に
;; 書いてよい（読んだときに当てはめる）
(define-syntax use-mode
  (syntax-rules ()
    [(_ name clause ...) (use-mode* 'name (list (mode-clause* clause) ...))]))

;; 言語を足す。文法は ~/.config/syake/grammars/名前/ に置く:
;;   (define-language zig "Zig" (extensions "zig" "zon") (comment "//") (indent 4) (lsp "zls"))
(define-syntax define-language
  (syntax-rules ()
    [(_ name label clause ...) (define-language* 'name label (list (language-clause* clause) ...))]))
(define-syntax language-clause*
  (syntax-rules ()
    [(_ (key val ...)) (list 'key val ...)]))

;; モードの無い拡張の設定: (define-options plamo (timeout 180 "1 つの文章を待つ秒数") ...)。読み書きは
;; (option-ref 'plamo 'timeout)、(option-set! 'plamo 'timeout 60)。モードの option も、モードの名前で同じに読める
(define-syntax define-options
  (syntax-rules ()
    [(_ group (name value doc) ...) (define-options* 'group (list (list 'name value doc) ...))]))

;; 項目の名前が変数や関数の名前と重なっていると（モジュールの中では、Steel の組み込みの関数とも）、項目として
;; 読めない。そのため command と syntax（Steel にある）は使わず、cmd と grammar にした
(define-syntax mode-clause*
  (syntax-rules (doc files language grammar keys cmd hook global off-hook parent option)
    [(_ (doc s)) (list 'doc s)]
    [(_ (files f ...)) (list 'files f ...)]
    [(_ (language l ...)) '(language l ...)]
    [(_ (grammar l)) '(grammar l)]
    [(_ (keys k ...)) '(keys k ...)]
    [(_ (cmd c k d body0 body ...)) (list 'cmd 'c 'k d (lambda () body0 body ...))]
    [(_ (hook f ...)) (list 'hook f ...)]
    [(_ (off-hook f ...)) (list 'off-hook f ...)]
    [(_ (global x)) (list 'global x)]
    [(_ (parent m)) '(parent m)]
    [(_ (option n v)) (list 'option 'n v)]
    [(_ (option n v d)) (list 'option 'n v d)]
    [(_ (other x ...)) '(bad other x ...)]
    [(_ other) '(bad other)]))

;; 連想リストの値（(key . 値) でも (key 値) でもよい）。無ければ default
(define (minibuffer-option opts key default)
  (cond
    [(null? opts) default]
    [(not (pair? (car opts))) default]
    [(equal? (car (car opts)) key)
     (let ([v (cdr (car opts))])
       (if (and (pair? v) (null? (cdr v))) (car v) v))]
    [else (minibuffer-option (cdr opts) key default)]))

;; (start-process '("プログラム" "引数") 出力を受け取る関数 終わったら呼ぶ関数 ['(("環境変数" . "値") ...)])
(define (start-process argv filter sentinel . env)
  (start-process* argv filter sentinel (if (null? env) #f (car env))))

;; 文を画面の言語に訳し、{名前} に値を入れる: (tr "Copied {n} lines" 'n (length lines))
(define (tr source . args) (tr* source args))

;; URL を外のアプリで開く（http、https、mailto だけ）。開き方は set-browse-url-function! で変えられる
(define browse-url-function* #f)
(define (set-browse-url-function! f) (set! browse-url-function* f))
(define (browse-url url)
  (let ([u (browse-url-check* url)])
    (if browse-url-function*
        (browse-url-function* u)
        (run-process (browse-url-command* u)
                     (lambda (out code)
                       (unless (equal? code 0)
                         (message (tr "Cannot open {url}: {error}" 'url u 'error (trim out)))))))))

;; リンクを開く: 手元のファイルと見出しは syake の中で、ほかは browse-url で
(define (open-link! l)
  (let ([url (open-link* l)])
    (when url (browse-url url))))

;; 右クリックのメニューに並べるもの（((見せる文字 コマンドの名前) …) を返す関数。#f なら元に戻す）
(define context-menu-function* #f)
(define (set-context-menu! f) (set! context-menu-function* f))

;; カーソルを足す（マークを渡せば、そこまでを選んだ状態で）
(define (add-cursor! pos . mark) (add-cursor* pos (if (null? mark) #f (car mark))))

;; ポイントの桁（表示の幅）
(define (current-column) (column-at (point)))

;; (execute-kbd-macro "C-a C-k" [回数]): キーを送る（拡張を動かし終えてから。回数が 0 なら、エラーになるまで）
(define (execute-kbd-macro spec . n)
  (execute-kbd-macro* spec (if (null? n) 1 (car n))))
;; 答えを待つ時間（ms）は省ける（1 秒）
(define (filer-run command . cancel) (filer-run* command (if (null? cancel) #f (car cancel))))
(define (filer-run-pane command . cancel) (filer-run-pane* command (if (null? cancel) #f (car cancel))))
(define (pipe-process-query n line . ms)
  (pipe-process-query* n line (if (null? ms) 1000 (car ms))))

;; (read-string "プロンプト: " f '(initial . "") '(default . #f) '(history . "名前") '(category . "名前"))
(define (read-string prompt f . opts)
  (read-string* prompt f
                (minibuffer-option opts 'initial "")
                (minibuffer-option opts 'default #f)
                (minibuffer-option opts 'history "")
                (minibuffer-option opts 'category "")
                (minibuffer-option opts 'keymap "")))

;; (read-directory-name "プロンプト: " f '(initial . "~/") ...): フォルダの名前を尋ねる。TAB と RET で中へ進む
(define (read-directory-name prompt f . opts)
  (read-directory-name* prompt f
                        (minibuffer-option opts 'initial "")
                        (minibuffer-option opts 'default #f)
                        (minibuffer-option opts 'history "directory")
                        (minibuffer-option opts 'category "file")))

;; プロジェクトのファイルを裏で探し、終わったら f に結果のハッシュを渡す（C-g でやめたら呼ばない）:
;;   (project-grep "文字列" f '(regex . #t) '(to . "置き換えた後") '(root . "フォルダ") '(files . "*.rs"))
;; 設定の一覧。バッファを渡すと、そのバッファで効いている値も入れる
(define (settings-list . b) (settings-list* b))
;; 書く所（既定は基本の設定）は、'("mode" "rust") や '("profile" "web") の形で渡す
(define (save-setting! key v . place) (save-setting!* key v (if (null? place) '() (car place))))
(define (project-grep text f . opts) (project-grep* text f (grep-options opts)))
;; 探さずに、正規表現と範囲の書き方だけを確かめる（誤っていれば user-error）
(define (project-grep-check text . opts) (project-grep-check* text (grep-options opts)))
(define (grep-options opts)
  (list (minibuffer-option opts 'regex #f)
        (minibuffer-option opts 'to #f)
        (minibuffer-option opts 'root #f)
        (minibuffer-option opts 'files #f)
        (minibuffer-option opts 'progress #f)))

;; (completing-read "プロンプト: " 候補 f '(require-match . #f) ...)
;; 候補は "名前" でも ("名前" . "注記") でもよい
(define (completing-read prompt cands f . opts)
  (completing-read* prompt cands f
                    (minibuffer-option opts 'initial "")
                    (minibuffer-option opts 'default #f)
                    (if (minibuffer-option opts 'require-match #t) #t #f)
                    (minibuffer-option opts 'history "")
                    (minibuffer-option opts 'category "")))
"#;

/// Engine にホスト API を登録する（Engine を作るスレッドで）
fn install(e: &mut Engine) -> Result<(), String> {
    e.register_type::<BufRef>("buffer?");
    e.register_type::<AnchorRef>("anchor?");

    // --- コマンド
    e.register_fn("define-command!", |name: String, doc: String, func: SteelVal| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            if !is_function(&func) {
                return Err(tr!("{name}: the third argument must be a function (lambda)", name));
            }
            if Cmd::by_name(&name).is_some() {
                return Err(tr!("{name} is the name of a built-in command", name));
            }
            ed.ext.cmds.insert(name, ExtCmd { doc, toggle: false, func: Some(func), module: None });
            Ok(())
        })
    });
    e.register_fn("run-command", |name: String| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let cmd = Cmd::by_name(&name).ok_or_else(|| tr!("There is no built-in command named {name}", name))?;
            let id = ctx.view.ok_or_else(|| tr!("Available only in a command"))?;
            if ed.views.get(&id).map(|v| v.buf) != Some(ctx.buf) {
                return Err(tr!(
                    "run-command works only in the buffer where the command was run (not after set-buffer!)"
                ));
            }
            ed.exec(id, cmd, None, None)?;
            // コマンドがバッファを替えたら、続きの処理もそのバッファで動かす（emacs と同じ）
            if let Some(v) = ed.views.get(&id) {
                ctx.buf = v.buf;
            }
            Ok(())
        })
    });
    e.register_fn("prefix-arg", || with_ed(|_, ctx| Ok(ctx.arg.map(|n| n as isize))));
    // キーボードマクロ（kmacro.rs）
    e.register_fn("last-kbd-macro", || with_ed(|ed, _| Ok(ed.kmacro_last_spec())));
    e.register_fn("set-last-kbd-macro!", |spec: String| with_ed(|ed, _| ed.kmacro_set_last(&spec)));
    e.register_fn("kbd-macro-ring", || with_ed(|ed, _| Ok(ed.kmacro_ring_specs())));
    e.register_fn("set-kbd-macro-ring!", |specs: Vec<String>| with_ed(|ed, _| ed.kmacro_set_ring(&specs)));
    e.register_fn("kbd-macro-recording?", || {
        with_ed(|ed, ctx| Ok(ctx.view.and_then(|id| ed.views.get(&id)).is_some_and(|v| v.kmacro.keys.is_some())))
    });
    e.register_fn("execute-kbd-macro*", |spec: String, count: isize| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let id =
                ctx.view.filter(|id| ed.views.contains_key(id)).ok_or_else(|| tr!("No client to send the keys to"))?;
            ed.kmacro_request(id, &spec, count as i64)
        })
    });
    // 使う人の操作への断り（emacs と同じ名前）。コマンドはここで終わる。拡張の誤りではないので、場所を付けない
    e.register_fn("user-error", |msg: String| with_ed(|_, ctx| -> Result<(), String> { Err(user_err(ctx, msg)) }));
    // *Messages* にだけ残す（ミニバッファを使っている間に、裏の処理が終わったときなど）
    e.register_fn("log-message", |v: SteelVal| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            ed.log_message(&display(&v));
            Ok(())
        })
    });
    e.register_fn("message", |v: SteelVal| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let text = display(&v);
            match ctx.view {
                Some(id) if ed.views.contains_key(&id) => ed.echo(id, text),
                _ => {
                    log!("拡張: {text}");
                    ed.log_message(&text);
                }
            }
            Ok(())
        })
    });

    // --- 画面の言語（docs/internals/messages.adoc）
    e.register_fn("ui-language", || syake_i18n::lang().code().to_string());
    // 原文と、名前と値を交互に並べたリスト（値は、見せる形にしてから入れる）
    e.register_fn("tr*", |source: String, args: Vec<SteelVal>| -> Result<String, SteelErr> {
        let bad = || SteelErr::new(ErrorKind::Generic, "tr: write the arguments as 'name value 'name value ...".into());
        let pairs = args
            .chunks(2)
            .map(|c| match c {
                [k, v] => Some((name_of(k)?, display(v))),
                _ => None,
            })
            .collect::<Option<Vec<_>>>()
            .ok_or_else(bad)?;
        let refs: Vec<(&str, &dyn std::fmt::Display)> =
            pairs.iter().map(|(k, v)| (k.as_str(), v as &dyn std::fmt::Display)).collect();
        Ok(syake_i18n::format(&source, &refs))
    });

    // --- バッファ
    e.register_fn("current-buffer", || with_ed(|_, ctx| Ok(BufRef(ctx.buf))));
    e.register_fn("set-buffer!", |b: BufRef| {
        with_ed(|ed, ctx| {
            ctx.buf = ed.ext_buffer(b)?;
            Ok(())
        })
    });
    e.register_fn("switch-to-buffer!", |b: BufRef| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let b = ed.ext_buffer(b)?;
            let id = ctx.view.ok_or_else(|| tr!("Available only in a command"))?;
            ed.switch_to(id, b);
            ctx.buf = b;
            Ok(())
        })
    });
    e.register_fn("buffer-name", |b: BufRef| with_ed(|ed, _| Ok(ed.bufs[&ed.ext_buffer(b)?].name.clone())));
    e.register_fn("buffer-file-name", |b: BufRef| {
        with_ed(|ed, _| Ok(ed.bufs[&ed.ext_buffer(b)?].file.as_ref().map(|f| f.path.display().to_string())))
    });
    e.register_fn("buffer-modified?", |b: BufRef| with_ed(|ed, _| Ok(ed.bufs[&ed.ext_buffer(b)?].buf.is_modified())));
    // 最近表示した順（emacs と同じ。C-x b の候補の順）
    e.register_fn("recent-files", || {
        with_ed(|ed, ctx| {
            let files = ed.recent_files(ctx.view);
            Ok(files.into_iter().map(|p| p.to_string_lossy().into_owned()).collect::<Vec<String>>())
        })
    });
    e.register_fn("buffer-list", || {
        with_ed(|ed, _| {
            let mut ids: Vec<u32> = ed.bufs.keys().copied().collect();
            ids.sort_by_key(|b| std::cmp::Reverse(ed.bufs[b].shown_at));
            Ok(ids.into_iter().map(BufRef).collect::<Vec<_>>())
        })
    });
    e.register_fn("get-buffer", |name: String| with_ed(|ed, _| Ok(ed.buffer_by_name(&name).map(BufRef))));

    // --- 位置
    e.register_fn("point", || with_ed(|ed, ctx| Ok(int(ed.ext_point(ctx, ctx.buf)))));
    e.register_fn("point-min", || 0isize);
    e.register_fn("point-max", || with_ed(|ed, ctx| Ok(int(ed.bufs[&ctx.buf].buf.len_bytes()))));
    e.register_fn("goto-char!", |n: isize| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let p = pos(ed, ctx.buf, n)?;
            ed.ext_set_point(ctx, ctx.buf, p);
            Ok(n)
        })
    });
    e.register_fn("forward-chars", |n: isize, count: isize| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let mut p = pos(ed, ctx.buf, n)?;
            let buf = &ed.bufs[&ctx.buf].buf;
            for i in 0..count.unsigned_abs() {
                if i % 4096 == 4095 && ed.ext.ctl.cancelled() {
                    return Err(tr!("Interrupted with C-g"));
                }
                let q = if count > 0 { buf.next_char(p) } else { buf.prev_char(p) };
                if q == p {
                    return Err(if count > 0 {
                        tr!("Past the end of the buffer")
                    } else {
                        tr!("Past the beginning of the buffer")
                    });
                }
                p = q;
            }
            Ok(int(p))
        })
    });
    e.register_fn("mark", || {
        with_ed(|ed, ctx| {
            let e = &ed.bufs[&ctx.buf];
            Ok(e.mark_set.then(|| int(e.buf.anchor(syake_buffer::Buffer::MARKS, e.mark))))
        })
    });
    e.register_fn("deactivate-mark!", || {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let e = ed.bufs.get_mut(&ctx.buf).ok_or_else(|| tr!("The buffer no longer exists"))?;
            e.mark_active = false;
            e.rect_mark = false;
            Ok(())
        })
    });
    // 矩形の選択（rectangle-mark-mode。C-x SPC）をしているか
    e.register_fn("rectangle-mark-active?", || {
        with_ed(|ed, ctx| Ok(ed.bufs.get(&ctx.buf).is_some_and(|e| e.mark_active && e.rect_mark)))
    });
    // 上下に動いて保っている桁（C-n / C-p の goal。無ければ #f）
    e.register_fn("goal-column", || {
        with_ed(|ed, ctx| {
            Ok(ctx.view.and_then(|id| ed.views.get(&id)).filter(|v| v.buf == ctx.buf).and_then(|v| v.goal).map(int))
        })
    });
    e.register_fn("set-mark!", |n: isize| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let p = pos(ed, ctx.buf, n)?;
            let e = ed.bufs.get_mut(&ctx.buf).expect("確かめた");
            e.buf.move_anchor(syake_buffer::Buffer::MARKS, e.mark, p);
            e.mark_set = true;
            Ok(())
        })
    });
    // 範囲を選んだ状態にする
    e.register_fn("activate-mark!", || {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let e = ed.bufs.get_mut(&ctx.buf).expect("確かめた");
            if !e.mark_set {
                return Err(tr!("The mark is not set"));
            }
            (e.mark_active, e.rect_mark) = (true, false);
            Ok(())
        })
    });
    e.register_fn("region-active?", || with_ed(|ed, ctx| Ok(ed.bufs[&ctx.buf].mark_active)));
    for (name, end) in [("region-beginning", false), ("region-end", true)] {
        e.register_fn(name, move || {
            with_ed(move |ed, ctx| {
                let e = &ed.bufs[&ctx.buf];
                if !e.mark_set {
                    return Err(tr!("The mark is not set"));
                }
                let m = e.buf.anchor(syake_buffer::Buffer::MARKS, e.mark);
                let p = ed.ext_point(ctx, ctx.buf);
                Ok(int(if end { m.max(p) } else { m.min(p) }))
            })
        });
    }

    // --- テキスト
    e.register_fn("buffer-substring", |s: isize, t: isize| {
        with_ed(|ed, ctx| {
            let (a, b) = (pos(ed, ctx.buf, s)?, pos(ed, ctx.buf, t)?);
            Ok(ed.bufs[&ctx.buf].buf.slice(a.min(b)..a.max(b)))
        })
    });
    e.register_fn("buffer-string", || with_ed(|ed, ctx| Ok(ed.bufs[&ctx.buf].buf.text())));
    e.register_fn("char-after", |n: isize| {
        with_ed(|ed, ctx| {
            let p = pos(ed, ctx.buf, n)?;
            Ok(ed.bufs[&ctx.buf].buf.chars_from(p).next().map(|(_, c)| c))
        })
    });
    e.register_fn("char-before", |n: isize| {
        with_ed(|ed, ctx| {
            let p = pos(ed, ctx.buf, n)?;
            Ok(ed.bufs[&ctx.buf].buf.chars_before(p).next().map(|(_, c)| c))
        })
    });
    e.register_fn("insert!", |text: String| {
        with_ed(|ed, ctx| {
            let p = ed.ext_point(ctx, ctx.buf);
            ed.ext_edit(ctx, p..p, &text)?;
            ed.ext_set_point(ctx, ctx.buf, p + text.len());
            Ok(())
        })
    });
    // 色の付いた文字をまとめて入れる: 文字列か (文字列 色) のリスト。1 つずつ put-face! するより、ずっと速い
    e.register_fn("insert-styled!", |pieces: Vec<SteelVal>| {
        with_ed(|ed, ctx| {
            let (p, mut text, mut looks) = (ed.ext_point(ctx, ctx.buf), String::new(), Vec::new());
            for v in &pieces {
                match v {
                    SteelVal::StringV(s) => text.push_str(s),
                    SteelVal::ListV(l) => {
                        let v: Vec<&SteelVal> = l.iter().collect();
                        let [SteelVal::StringV(s), look] = v.as_slice() else {
                            return Err(tr!("insert-styled! needs a list of strings and (string color)"));
                        };
                        let at = p + text.len();
                        looks.push((at..at + s.len(), look_of(ed, look)?));
                        text.push_str(s);
                    }
                    _ => return Err(tr!("insert-styled! needs a list of strings and (string color)")),
                }
            }
            ed.ext_edit(ctx, p..p, &text)?;
            ed.ext_add_faces(ctx.buf, looks);
            ed.ext_set_point(ctx, ctx.buf, p + text.len());
            Ok(())
        })
    });
    e.register_fn("delete-region!", |s: isize, t: isize| {
        with_ed(|ed, ctx| {
            let (a, b) = (pos(ed, ctx.buf, s)?, pos(ed, ctx.buf, t)?);
            ed.ext_edit(ctx, a.min(b)..a.max(b), "")
        })
    });
    e.register_fn("replace-region!", |s: isize, t: isize, text: String| {
        with_ed(|ed, ctx| {
            let (a, b) = (pos(ed, ctx.buf, s)?, pos(ed, ctx.buf, t)?);
            ed.ext_edit(ctx, a.min(b)..a.max(b), &text)
        })
    });

    // --- 行（行の番号は 1 から。emacs と同じ）
    e.register_fn("line-count", || with_ed(|ed, ctx| Ok(int(ed.bufs[&ctx.buf].buf.line_count()))));
    e.register_fn("line-number-at-pos", |n: isize| {
        with_ed(|ed, ctx| {
            let p = pos(ed, ctx.buf, n)?;
            Ok(int(ed.bufs[&ctx.buf].buf.line_of(p) + 1))
        })
    });
    for (name, end) in [("line-start", false), ("line-end", true)] {
        e.register_fn(name, move |line: isize| {
            with_ed(move |ed, ctx| {
                let buf = &ed.bufs[&ctx.buf].buf;
                let n = buf.line_count();
                if line < 1 || line as usize > n {
                    return Err(tr!("There is no line {line} (1 to {max})", line, max = n));
                }
                let l = line as usize - 1;
                Ok(int(if end { buf.line_end(l) } else { buf.line_start(l) }))
            })
        });
    }
    // 桁（表示の幅。タブと全角の文字も数える。矩形編集の syake/rect が使う）
    e.register_fn("column-at", |n: isize| {
        with_ed(|ed, ctx| {
            let p = pos(ed, ctx.buf, n)?;
            let m = ext_metrics(ed, ctx);
            Ok(int(ed.column_at(ctx.buf, p, m)))
        })
    });
    e.register_fn("pos-at-column", |line: isize, col: isize| {
        with_ed(|ed, ctx| {
            let m = ext_metrics(ed, ctx);
            let buf = &ed.bufs[&ctx.buf].buf;
            let n = buf.line_count();
            if line < 1 || line as usize > n {
                return Err(tr!("There is no line {line} (1 to {max})", line, max = n));
            }
            let l = line as usize - 1;
            let (start, text) = (buf.line_start(l), buf.line(l));
            // 桁 col から始まる（または col をまたぐ文字の次の）文字。行が短ければ行末
            let mut c = 0;
            for cell in ed.line_cells(ctx.buf, l, m) {
                if c >= col.max(0) as usize {
                    return Ok(int(start + cell.byte));
                }
                c += cell.width;
            }
            Ok(int(start + text.len()))
        })
    });
    for (name, end) in [("line-beginning-position", false), ("line-end-position", true)] {
        e.register_fn(name, move || {
            with_ed(move |ed, ctx| {
                let p = ed.ext_point(ctx, ctx.buf);
                let buf = &ed.bufs[&ctx.buf].buf;
                let l = buf.line_of(p);
                Ok(int(if end { buf.line_end(l) } else { buf.line_start(l) }))
            })
        });
    }

    // --- 探す（正規表現は Rust の regex）
    e.register_fn("search-forward", |re: String| with_ed(|ed, ctx| Ok(ed.ext_search(ctx, &re, true)?.map(int))));
    e.register_fn("search-backward", |re: String| with_ed(|ed, ctx| Ok(ed.ext_search(ctx, &re, false)?.map(int))));
    e.register_fn("looking-at?", |re: String| {
        with_ed(|ed, ctx| {
            let r = ed.ext_regex(&format!(r"\A(?:{re})"))?;
            let p = ed.ext_point(ctx, ctx.buf);
            let buf = &ed.bufs[&ctx.buf].buf;
            let end = buf.len_bytes();
            // 行をまたぐ表現もあるので末尾まで渡す（大きなバッファでは重い。必要になったら範囲を絞る）
            let text = buf.slice(p..end);
            match r.captures(&text) {
                Some(c) => {
                    let groups = shift(&c, p);
                    ed.ext.last_match = Some((ctx.buf, groups));
                    Ok(true)
                }
                None => Ok(false),
            }
        })
    });
    e.register_fn("match-beginning", |n: isize| with_ed(|ed, _| Ok(ed.ext_match(n)?.map(|(_, s, _)| int(s)))));
    e.register_fn("match-end", |n: isize| with_ed(|ed, _| Ok(ed.ext_match(n)?.map(|(_, _, e)| int(e)))));
    e.register_fn("match-string", |n: isize| {
        with_ed(|ed, _| Ok(ed.ext_match(n)?.and_then(|(b, s, e)| ed.bufs.get(&b).map(|x| x.buf.slice(s..e)))))
    });

    // --- Anchor（編集してもずれない位置）
    for (name, bias) in [("make-anchor", Bias::Left), ("make-anchor-after", Bias::Right)] {
        e.register_fn(name, move |n: isize| {
            with_ed(move |ed, ctx| {
                writable(ctx)?;
                let p = pos(ed, ctx.buf, n)?;
                Ok(ed.ext_make_anchor(ctx.buf, p, bias))
            })
        });
    }
    e.register_fn("anchor-pos", |a: AnchorRef| with_ed(|ed, _| Ok(int(ed.ext_anchor(a)?.1))));
    e.register_fn("anchor-buffer", |a: AnchorRef| with_ed(|ed, _| Ok(BufRef(ed.ext_anchor(a)?.0))));
    e.register_fn("move-anchor!", |a: AnchorRef, n: isize| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let (b, _) = ed.ext_anchor(a)?;
            let p = pos(ed, b, n)?;
            let (_, id) = ed.ext.anchors[&a.0];
            let set = ed.ext.anchor_sets[&b];
            ed.bufs.get_mut(&b).expect("確かめた").buf.move_anchor(set, id, p);
            Ok(())
        })
    });
    e.register_fn("delete-anchor!", |a: AnchorRef| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            ed.ext_remove_anchors(&[a.0]);
            Ok(())
        })
    });

    install_async(e);
    install_modes(e);
    install_windows(e);
    install_mode_line(e);
    install_filer(e);
    install_more(e);
    install_search(e);
    e.compile_and_run_raw_program(PRELUDE)
        .map_err(|e| tr!("Cannot prepare the extensions (prelude): {error}", error = e))?;
    Ok(())
}

/// 知らせるときのファイルの呼び名（init.scm、.syake/init.scm）
fn label(p: &Path) -> String {
    match p.parent().and_then(|d| d.file_name()) {
        Some(d) if d == ".syake" => format!(".syake/{INIT}"),
        _ => INIT.to_string(),
    }
}

/// ファイルのパス（ユーザーの設定のフォルダ、プロジェクトのルート）
pub fn init_files(config_dir: &Path, project: Option<&Path>) -> Vec<PathBuf> {
    let mut v = vec![config_dir.join(INIT)];
    if let Some(root) = project {
        v.push(root.join(".syake").join(INIT));
    }
    v
}

// ---------------------------------------------------------------------------
// フックと非同期（コールバック。§8 の C18）
// ---------------------------------------------------------------------------

impl Editor {
    /// フックを、いま動かせるなら動かし、動かせなければ待たせる（保存の前のフックは、その場で動かす）
    pub(super) fn ext_hook(&mut self, view: Option<u32>, b: u32, name: &'static str, args: Vec<SteelVal>) {
        if !self.ext.hooks.contains_key(name) {
            return;
        }
        self.ext.hook_queue.push(Hook { era: self.ext.era, view, buf: b, name, args, func: None });
    }

    /// バッファの言語が変わった（after-mode-change。言語につないだモードがあれば、そのフックも）
    pub(super) fn ext_mode_changed(&mut self, b: u32) {
        let lang = self.bufs[&b].lang.map_or(SteelVal::BoolV(false), |l| SteelVal::StringV(l.name.into()));
        self.ext_hook(None, b, "after-mode-change", vec![buf_val(b), lang]);
        self.ext_mode_hooks(b);
    }

    /// バッファの言語のフックを積む（`add-mode-hook!` に言語の名前を書いたもの）。その言語で一度動かしたバッファには
    /// 動かさない。拡張を読む前なら、読んだ後で動かす
    fn ext_lang_hooks(&mut self, b: u32) {
        if !self.ext.ready {
            return;
        }
        let Some(e) = self.bufs.get_mut(&b) else { return };
        let lang = e.lang.map(|l| l.name);
        if e.lang_ran == lang {
            return;
        }
        e.lang_ran = lang;
        // 同じ名前のモードがあれば、そのフックとして動かす
        let Some(lang) = lang.filter(|l| !self.ext.modes.contains_key(*l)) else { return };
        let era = self.ext.era;
        for f in self.ext.mode_hooks.get(lang).into_iter().flatten().cloned() {
            let h = Hook { era, view: None, buf: b, name: "mode hook", args: vec![buf_val(b)], func: Some(f) };
            self.ext.hook_queue.push(h);
        }
    }

    /// バッファのモードのフックを積む。そのモードで一度動かしたバッファには動かさない
    /// （読み直したときや、起動の後で拡張を読んだときに、言語につないだモードのフックを動かすため）
    ///
    /// 言語かモードが変わったら、ここを通る。バッファの設定も決め直す
    pub(super) fn ext_mode_hooks(&mut self, b: u32) {
        self.forget_local(b);
        self.ext_lang_hooks(b);
        let Some(e) = self.bufs.get(&b) else { return };
        let mode = self.ext.buffer_mode(e).map(str::to_string);
        if mode.is_none() || e.mode_ran == mode {
            if mode.is_none() {
                self.bufs.get_mut(&b).expect("ある").mode_ran = None;
            }
            return;
        }
        let mode = mode.expect("確かめた");
        self.bufs.get_mut(&b).expect("ある").mode_ran = Some(mode.clone());
        let era = self.ext.era;
        // 引き継いだモードのものを先に
        let mut fs: Vec<SteelVal> = Vec::new();
        let mut read_only = false;
        for m in self.ext.mode_chain(&mode).into_iter().rev() {
            if let Some(m) = self.ext.modes.get(m) {
                fs.extend(m.decl.hooks.iter().cloned());
                read_only |= m.decl.read_only;
            }
            fs.extend(self.ext.mode_hooks.get(m).into_iter().flatten().cloned());
        }
        if read_only {
            self.bufs.get_mut(&b).expect("ある").read_only = true;
        }
        for f in fs {
            let h = Hook { era, view: None, buf: b, name: "mode hook", args: vec![buf_val(b)], func: Some(f) };
            self.ext.hook_queue.push(h);
        }
    }

    /// 重ねているモードの付け外しに合わせて、フックを積む（`hook` と `off-hook`）。付くかどうかは、言語や名前や
    /// global でも変わるので、まとめて前と見比べる
    fn ext_sync_minors(&mut self) {
        if self.ext.engine.is_none() || !self.ext.modes.values().any(|m| m.decl.minor) {
            return;
        }
        let era = self.ext.era;
        for (b, e) in &mut self.bufs {
            let now: Vec<String> = self.ext.minor_modes(e).into_iter().map(str::to_string).collect();
            if now == e.minor_ran {
                continue;
            }
            let was = std::mem::replace(&mut e.minor_ran, now);
            let off = was.iter().filter(|m| !e.minor_ran.contains(m)).map(|m| (m, true));
            let on = e.minor_ran.iter().filter(|m| !was.contains(m)).map(|m| (m, false));
            for (m, off) in off.chain(on) {
                let Some(d) = self.ext.modes.get(m).map(|m| &m.decl) else { continue };
                let mut fs = if off { d.off_hooks.clone() } else { d.hooks.clone() };
                if !off {
                    fs.extend(self.ext.mode_hooks.get(m).cloned().unwrap_or_default());
                }
                self.ext.hook_queue.extend(fs.into_iter().map(|f| Hook {
                    era,
                    view: None,
                    buf: *b,
                    name: "mode hook",
                    args: vec![buf_val(*b)],
                    func: Some(f),
                }));
            }
        }
    }

    /// `define-language` の中身
    fn ext_define_language(&mut self, name: &str, label: String, clauses: &[SteelVal]) -> Result<(), String> {
        let mut c = crate::syntax::Custom { name: name.to_string(), label, quotes: vec!['"'], ..Default::default() };
        let mut server = None;
        for cl in clauses {
            let v = list_of(cl).unwrap_or_default();
            let Some((key, vals)) = v.split_first().and_then(|(k, v)| Some((name_of(k)?, v))) else {
                return Err(tr!("Write each item as (name value …)"));
            };
            let texts = || {
                vals.iter()
                    .map(string_of)
                    .collect::<Option<Vec<String>>>()
                    .ok_or_else(|| tr!("The values of {item} must be strings", item = key))
            };
            match key.as_str() {
                "extensions" => c.exts = texts()?,
                "files" => c.files = texts()?,
                "interpreters" => c.interpreters = texts()?,
                "comment" => c.comments = texts()?,
                "block-comment" => match <[String; 2]>::try_from(texts()?) {
                    Ok([a, b]) if !a.is_empty() && !b.is_empty() => c.block_comment = Some((a, b)),
                    _ => return Err(tr!("Write block-comment as (block-comment \"/*\" \"*/\")")),
                },
                "block-quotes" => c.block_quotes = texts()?.into_iter().filter(|q| !q.is_empty()).collect(),
                "quotes" => c.quotes = texts()?.concat().chars().collect(),
                "symbols" => c.symbols = texts()?.concat(),
                "source" => match texts()? {
                    v if (1..=3).contains(&v.len()) => c.source = v,
                    _ => {
                        return Err(tr!(
                            "Write source as (source \"URL\" \"revision\" \"folder\"); the last two are optional"
                        ));
                    }
                },
                "lsp" => server = Some(texts()?),
                "grammar" => match vals {
                    [v] => c.grammar = Some(name_of(v).ok_or_else(|| tr!("The value of grammar must be a name"))?),
                    _ => return Err(tr!("The value of grammar must be a name")),
                },
                "indent" => match vals {
                    [SteelVal::IntV(n)] if (1..=16).contains(n) => c.indent = Some(*n as usize),
                    _ => return Err(tr!("The value of indent must be a number from 1 to 16")),
                },
                _ => {
                    return Err(tr!(
                        "There is no item named {item} in define-language ({items})",
                        item = key,
                        items = "extensions, files, interpreters, grammar, source, comment, block-comment, block-quotes, quotes, symbols, indent, lsp"
                    ));
                }
            }
        }
        let l = crate::syntax::define(c)?;
        if let Some(cmd) = server {
            self.ext.servers.insert(l.server.to_string(), cmd);
        }
        // 起動の後で評価したとき（M-: など）は、開いているバッファにすぐ当てる
        if self.ext.ready {
            self.highlighter.forget_failed();
            self.redetect_languages();
        }
        Ok(())
    }

    /// バッファの言語を、モードの `grammar` に合わせる（モードを付け外ししたとき、モードが変わったとき）
    fn ext_sync_grammar(&mut self, b: u32) {
        let Some(e) = self.bufs.get_mut(&b) else { return };
        let want = self.ext.mode_grammar(e);
        if e.mode_grammar == want {
            return;
        }
        if e.file.is_none() {
            e.mode_grammar = want;
            self.set_scratch_language(b, want);
            return;
        }
        let old = e.lang;
        self.set_language(b);
        if self.bufs[&b].lang != old {
            self.lsp_attach(b);
        }
    }

    /// モードのキーに割り当てた拡張のコマンドや、`use-mode` のモードが無ければ知らせる（名前の打ち間違いなど。
    /// モードごとに 1 度だけ）
    fn ext_check_modes(&mut self) {
        let mut missing = std::mem::take(&mut self.ext.mode_errors);
        let (cmds, modes, bundled) = (&self.ext.cmds, &self.ext.modes, &self.ext.bundled_modes);
        for (name, u) in self.ext.uses.iter_mut().filter(|(_, u)| !u.reported) {
            if !modes.contains_key(name) && !bundled.contains_key(name) {
                u.reported = true;
                missing.push(tr!("There is no mode named {name} (in use-mode)", name));
            }
        }
        for (name, m) in self.ext.modes.iter_mut().filter(|(_, m)| !m.checked) {
            m.checked = true;
            let bad = m.keymap.ext_bindings().into_iter().filter(|(_, c)| !cmds.contains_key(&**c));
            missing.extend(bad.map(|(k, c)| {
                tr!("There is no command named {command}, bound to {key} in {mode}", mode = name, key = k, command = c)
            }));
        }
        missing.sort();
        for msg in &missing {
            log!("{msg}");
        }
        if !missing.is_empty() {
            self.ext_notify(missing.join("\n"));
        }
    }

    /// 保存の前のフック（その場で動かす。拡張のコマンドの中から保存したときは動かせないので、飛ばす）
    pub(super) fn ext_before_save(&mut self, id: u32, b: u32) {
        let Some(fs) = self.ext.hooks.get("before-save").cloned() else { return };
        if self.ext.engine.is_none() {
            log!("拡張のコマンドの中から保存したので、before-save のフックは動かさない");
            return;
        }
        for f in fs {
            let arg = buf_val(b);
            self.ext_call(Some(id), Some(b), f, vec![arg], "before-save");
        }
    }

    /// 待たせたフックと、時刻の来たタイマーを動かす。次のタイマーの時刻を返す（編集スレッドのループが呼ぶ）
    pub fn ext_tick(&mut self, now: Instant) -> Option<Instant> {
        self.ext_flush();
        // タイマーやフックから頼まれたキーボードマクロ
        self.kmacro_flush();
        let due: Vec<u64> = self.ext.timers.iter().filter(|(_, t)| t.1 <= now).map(|(k, _)| *k).collect();
        for k in due {
            if let Some((era, _, view, f)) = self.ext.timers.remove(&k)
                && era == self.ext.era
            {
                self.ext_call(view, None, f, Vec::new(), "timer");
            }
        }
        self.ext_flush();
        self.ext.timers.values().map(|t| t.1).min()
    }

    /// 待たせたフックを動かす（コマンドの後と、編集スレッドのループで）
    pub(super) fn ext_flush(&mut self) {
        if self.ext.engine.is_some() {
            for m in std::mem::take(&mut self.ext.want_modules) {
                if let Err(e) = self.ext_require(None, m) {
                    self.log_message(&e.full);
                    self.ext_notify(e.short);
                }
            }
        }
        if self.ext.engine.is_some() && std::mem::take(&mut self.ext.mode_dirty) {
            let bs: Vec<u32> = self.bufs.keys().copied().collect();
            for b in bs {
                self.ext_sync_grammar(b);
                self.ext_mode_hooks(b);
            }
            self.ext_check_modes();
        }
        // フックの中で保存すれば、またフックが積まれる。限りなく続かないように打ち切る
        for _ in 0..100 {
            self.ext_sync_minors();
            if self.ext.hook_queue.is_empty() || self.ext.engine.is_none() {
                return;
            }
            for Hook { era, view, buf: b, name, args, func } in std::mem::take(&mut self.ext.hook_queue) {
                if era != self.ext.era || !self.bufs.contains_key(&b) {
                    continue;
                }
                let fs = match func {
                    Some(f) => vec![f],
                    None => self.ext.hooks.get(name).cloned().unwrap_or_default(),
                };
                for f in fs {
                    self.ext_call(view, Some(b), f, args.clone(), name);
                }
            }
        }
        log!("拡張のフックが続くので打ち切った");
        self.ext.hook_queue.clear();
    }

    /// プロセス（run-process、start-process）の出力と終わりを、コールバックに渡す（poll_ext から）
    fn ext_poll_done(&mut self) {
        self.ext_poll_http();
        self.ext_poll_installs();
        let Some(jobs) = &mut self.ext.jobs else { return };
        for (job, ev) in jobs.take() {
            let Some(p) = self.ext.procs.get_mut(&job) else { continue };
            match ev {
                crate::shell::ShellEv::Out(bytes) | crate::shell::ShellEv::Err(bytes) => match &p.filter {
                    Some(f) => {
                        let text = p.dec.push(&bytes, false);
                        if !text.is_empty() {
                            let (f, view) = (f.clone(), p.view);
                            self.ext_call(view, None, f, vec![SteelVal::StringV(text.into())], "start-process");
                        }
                    }
                    None => p.out.extend_from_slice(&bytes),
                },
                crate::shell::ShellEv::Done(r) => {
                    let mut p = self.ext.procs.remove(&job).expect("ある");
                    let code = match r {
                        Err(e) => {
                            self.ext_report(p.view, e);
                            continue;
                        }
                        Ok(_) if p.killed => SteelVal::BoolV(false),
                        Ok(c) => SteelVal::IntV(c.map_or(-1, |c| c as isize)),
                    };
                    match p.filter.take() {
                        Some(f) => {
                            let rest = p.dec.push(&[], true);
                            if !rest.is_empty() {
                                self.ext_call(p.view, None, f, vec![SteelVal::StringV(rest.into())], "start-process");
                            }
                            self.ext_call(p.view, None, p.done, vec![code], "start-process");
                        }
                        None => {
                            let text = crate::shell::decode_all(&p.out, p.enc);
                            let args = vec![SteelVal::StringV(text.into()), code];
                            self.ext_call(p.view, None, p.done, args, "run-process");
                        }
                    }
                }
            }
        }
    }

    /// 終わった HTTP の要求の関数を呼ぶ（状態の番号と本文。届かなければ #f と理由）
    fn ext_poll_http(&mut self) {
        let Some(h) = &mut self.ext.http else { return };
        for (job, r) in h.take() {
            let Some((era, view, f)) = self.ext.http_cbs.remove(&job) else { continue };
            if era != self.ext.era {
                continue;
            }
            let args = match r {
                crate::http::HttpResult::Ok { status, body } => vec![
                    SteelVal::IntV(status as isize),
                    SteelVal::StringV(String::from_utf8_lossy(&body).into_owned().into()),
                ],
                crate::http::HttpResult::Err(e) => vec![SteelVal::BoolV(false), SteelVal::StringV(e.into())],
            };
            self.ext_call(view, None, f, args, "http-request");
        }
    }

    /// 作り終わった文法を当てて、関数を呼ぶ（#t か 'restart か #f と、理由）
    fn ext_poll_installs(&mut self) {
        let Some(j) = &mut self.ext.installs else { return };
        for (job, name, r) in j.take() {
            let (ok, why) = match r {
                // 前の文法を読み込んでいれば、起動し直すまでは前のものを使う
                Ok(()) if self.highlighter.is_loaded(&name) => (SteelVal::SymbolV("restart".into()), String::new()),
                Ok(()) => (SteelVal::BoolV(true), String::new()),
                Err(e) => (SteelVal::BoolV(false), e),
            };
            if why.is_empty() {
                self.highlighter.forget_failed();
                self.redetect_languages();
            }
            let Some((era, view, f)) = self.ext.install_cbs.remove(&job) else { continue };
            if era == self.ext.era {
                self.ext_call(view, None, f, vec![ok, SteelVal::StringV(why.into())], "install-grammar!");
            }
        }
    }

    /// 文法を取ってきて作り始める（番号を返す）
    fn ext_install(
        &mut self,
        view: Option<u32>,
        [name, url, rev, subdir]: [Option<String>; 4],
        f: SteelVal,
    ) -> Result<isize, String> {
        let dir = self.highlighter.user_dir().ok_or_else(|| tr!("There is no folder for grammars"))?.to_path_buf();
        let name = name.unwrap_or_default();
        if crate::syntax::LANGS.iter().any(|l| l.grammar == name) {
            return Err(tr!("{name} is a built-in language", name));
        }
        let wake = self.ext.wake.clone();
        let jobs = self.ext.installs.get_or_insert_with(|| {
            let mut j = crate::grammar::InstallJobs::default();
            if let Some(w) = wake {
                j.set_wake(w);
            }
            j
        });
        let job = jobs.start(crate::grammar::Install { name, url: url.unwrap_or_default(), rev, subdir, dir })?;
        self.ext.install_cbs.insert(job, (self.ext.era, view, f));
        Ok(job as isize)
    }

    /// HTTP の要求を始める（番号を返す）
    fn ext_http(&mut self, view: Option<u32>, req: crate::http::HttpReq, f: SteelVal) -> isize {
        let wake = self.ext.wake.clone();
        let h = self.ext.http.get_or_insert_with(|| {
            let mut h = crate::http::HttpJobs::default();
            if let Some(w) = wake {
                h.set_wake(w);
            }
            h
        });
        let job = h.start(req);
        self.ext.http_cbs.insert(job, (self.ext.era, view, f));
        job as isize
    }

    /// プロセスを動かし始める（番号を返す）
    fn ext_spawn(
        &mut self,
        view: Option<u32>,
        argv: Vec<String>,
        filter: Option<SteelVal>,
        done: SteelVal,
        env: Vec<(String, String)>,
    ) -> Result<isize, String> {
        let dir = match view {
            Some(v) if self.views.contains_key(&v) => self.default_directory(v),
            _ => self.default_dir.clone(),
        };
        let enc = crate::shell::encoding_of(crate::file::parse_coding(&self.global.shell_coding));
        let wake = self.ext.wake.clone();
        let jobs = self.ext.jobs.get_or_insert_with(|| {
            let mut j = crate::shell::ShellJobs::default();
            if let Some(w) = wake {
                j.set_wake(w);
            }
            j
        });
        let req = crate::shell::ShellReq {
            program: argv,
            command: String::new(),
            cwd: dir,
            input: None,
            split_stderr: false,
            direct: true,
            env,
        };
        let job = jobs.start(req);
        let p = ExtProc {
            era: self.ext.era,
            view,
            filter,
            done,
            out: Vec::new(),
            dec: crate::shell::StreamDecoder::new(enc),
            enc,
            killed: false,
        };
        self.ext.procs.insert(job, p);
        Ok(job as isize)
    }

    /// コールバックやフックを動かす（エラーは知らせる）
    fn ext_call(&mut self, view: Option<u32>, buf: Option<u32>, f: SteelVal, args: Vec<SteelVal>, what: &str) {
        let view = view.filter(|v| self.views.contains_key(v));
        let r = self.ext_run_in(view, buf, move |e| e.call_function_with_args(f, args).map(|_| ()));
        if let Err(e) = r {
            if e.full != e.short {
                self.log_message(&e.full);
            }
            self.ext_report(
                view,
                if e.user {
                    e.short
                } else {
                    tr!("Error in an extension ({what}): {error}", what = syake_i18n::text(what), error = e.short)
                },
            );
        }
        // フックやコールバックの中で頼まれた minibuffer-exit! など（Steel から戻ってから行う）
        if let Some(v) = view {
            self.mini_take_action(v);
        }
    }

    fn ext_report(&mut self, view: Option<u32>, msg: String) {
        match view {
            Some(v) if self.views.contains_key(&v) => self.echo(v, msg),
            _ => {
                log!("{msg}");
                self.log_message(&msg);
            }
        }
    }

    /// ext_run と同じ。いまのバッファを `buf` にして動かす
    fn ext_run_in<R>(
        &mut self,
        view: Option<u32>,
        buf: Option<u32>,
        f: impl FnOnce(&mut Engine) -> Result<R, SteelErr>,
    ) -> Result<R, ExtError> {
        self.ext.run_buf = buf;
        self.ext_run(view, None, f)
    }

    /// コールバックを覚える（ミニバッファの答えを待つ）
    fn ext_keep_callback(&mut self, f: SteelVal) -> u64 {
        let n = self.ext.next_cb;
        self.ext.next_cb += 1;
        self.ext.callbacks.insert(n, (self.ext.era, f));
        n
    }

    /// ミニバッファの答え（read-string、completing-read、y-or-n-p）
    pub(super) fn ext_answer(&mut self, id: u32, n: u64, v: SteelVal) {
        match self.ext.callbacks.remove(&n) {
            Some((era, f)) if era == self.ext.era => self.ext_call(Some(id), None, f, vec![v], "callback"),
            _ => self.echo(id, tr!("Canceled, because the extensions were reloaded")),
        }
    }

    /// プロジェクトを探し終わった（`project-grep` の関数に、結果のハッシュを渡す）
    pub(super) fn ext_search_tell(&mut self, id: u32, era: u64, f: SteelVal, r: Results) {
        if era != self.ext.era {
            self.echo(id, tr!("Canceled, because the extensions were reloaded"));
            return;
        }
        let state = match r.attention {
            Attention::Idle => "idle",
            Attention::Moved => "moved",
            Attention::Busy => "busy",
        };
        let matches = r.matches.into_iter().map(|m| m.into_steelval().expect("Custom の型は値にできる"));
        let v = symbol_hash(vec![
            ("matches", SteelVal::ListV(matches.collect())),
            ("count", SteelVal::IntV(int(r.count))),
            ("files", SteelVal::IntV(int(r.files))),
            ("searched", SteelVal::IntV(int(r.searched))),
            ("skipped", SteelVal::IntV(int(r.end.skipped))),
            ("stopped", SteelVal::BoolV(r.stopped)),
            ("limit", if r.end.truncated { SteelVal::IntV(int(grep::MAX_LINES)) } else { SteelVal::BoolV(false) }),
            ("state", SteelVal::SymbolV(state.into())),
        ]);
        self.ext_call(Some(id), None, f, vec![v], "project-grep");
    }

    /// いまのバッファに色を付ける（拡張の色）
    fn ext_add_faces(&mut self, b: u32, items: Vec<(std::ops::Range<usize>, super::annot::Look)>) {
        if items.is_empty() {
            return;
        }
        let e = self.bufs.get_mut(&b).expect("呼んだ側で確かめた");
        let faces = match &mut e.ext_faces {
            Some(fs) => fs,
            none => none.insert(Faces { set: e.buf.add_anchor_set(), items: Vec::new() }),
        };
        let ends: Vec<_> = items.iter().flat_map(|(r, _)| [(r.start, Bias::Right), (r.end, Bias::Left)]).collect();
        let ids = e.buf.create_anchors(faces.set, &ends);
        let looks = items.into_iter().map(|(_, l)| l);
        faces.items.extend(ids.chunks(2).zip(looks).map(|(i, (f, st, at))| (i[0], i[1], f, st, at)));
    }
}

/// 記号をキーにしたハッシュ
#[allow(clippy::mutable_key_type)] // キーは記号だけ
fn symbol_hash(items: Vec<(&str, SteelVal)>) -> SteelVal {
    let m: HashMap<SteelVal, SteelVal> = items.into_iter().map(|(k, v)| (SteelVal::SymbolV(k.into()), v)).collect();
    m.into_steelval().expect("ハッシュは値にできる")
}

/// 一致の文字を、`insert-styled!` に渡す形（文字列か、(文字列 色) のリスト）にする。`face` が #f なら色を付けない
fn styled(text: &str, marks: &[std::ops::Range<usize>], face: &SteelVal) -> Vec<SteelVal> {
    let s = |r: std::ops::Range<usize>| SteelVal::StringV(text[r].into());
    if matches!(face, SteelVal::BoolV(false)) {
        return vec![s(0..text.len())];
    }
    let (mut out, mut at) = (Vec::new(), 0);
    for m in marks {
        if at < m.start {
            out.push(s(at..m.start));
        }
        out.push(SteelVal::ListV(vec![s(m.clone()), face.clone()].into()));
        at = m.end;
    }
    if at < text.len() {
        out.push(s(at..text.len()));
    }
    out
}

/// 拡張の `project-grep` に渡されたもの（`root` が空なら、いまのバッファのプロジェクトか、フォルダ）
fn grep_query(ed: &Editor, ctx: &Ctx, text: String, q: &[SteelVal]) -> Result<Query, String> {
    let [regex, to, root, files, _] = q else { return Err(tr!("Wrong options for project-grep")) };
    let root = match text_opt(root).filter(|r| !r.is_empty()) {
        Some(r) => ed.ext_path(ctx, &r),
        None => {
            let dir = ctx.view.filter(|v| ed.views.contains_key(v)).map(|v| ed.default_directory(v));
            let dir = dir.unwrap_or_else(|| ed.default_dir.clone());
            let p = syake_protocol::project::Project::detect(&dir);
            p.root().map(Path::to_path_buf).or_else(|| ed.project.clone()).unwrap_or(dir)
        }
    };
    let regex = !matches!(regex, SteelVal::BoolV(false));
    Ok(Query { text, regex, root, files: text_opt(files).unwrap_or_default(), to: text_opt(to) })
}

/// バッファの Steel の値（フックの引数）
pub fn buffer_value(b: u32) -> SteelVal {
    buf_val(b)
}

fn buf_val(b: u32) -> SteelVal {
    BufRef(b).into_steelval().expect("Custom の型は値にできる")
}

/// 文字列か記号（フックの名前）
fn name_of(v: &SteelVal) -> Option<String> {
    match v {
        SteelVal::StringV(s) => Some(s.to_string()),
        // モジュールの中のマクロで引用した名前は、そのモジュールの関数や組み込みの関数と同じだと、Steel が前に
        // 印（##mm123__%#__）を付ける
        SteelVal::SymbolV(s) => Some(s.rsplit("__%#__").next().unwrap_or(s).to_string()),
        _ => None,
    }
}

fn string_of(v: &SteelVal) -> Option<String> {
    match v {
        SteelVal::StringV(s) => Some(s.to_string()),
        _ => None,
    }
}

pub(super) fn is_function(f: &SteelVal) -> bool {
    matches!(f, SteelVal::Closure(_) | SteelVal::FuncV(_) | SteelVal::BoxedFunction(_) | SteelVal::MutFunc(_))
}

/// フックと非同期のホスト API
fn install_async(e: &mut Engine) {
    e.register_fn("add-hook!", |name: SteelVal, f: SteelVal| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let n = name_of(&name).ok_or_else(|| tr!("The name of a hook must be a string or a symbol"))?;
            let n = n.strip_suffix("-hook").unwrap_or(&n).to_string();
            if !HOOKS.contains(&n.as_str()) {
                return Err(tr!("There is no hook named {name} ({names})", name = n, names = HOOKS.join(&tr!(", "))));
            }
            if !is_function(&f) {
                return Err(tr!("The second argument of add-hook! must be a function"));
            }
            ed.ext.hooks.entry(n).or_default().push(f);
            Ok(())
        })
    });
    // read-string / completing-read は、PRELUDE が既定値を付けて包む（引数が多いので）
    e.register_fn(
        "read-string*",
        |prompt: String,
         f: SteelVal,
         initial: String,
         default: SteelVal,
         history: String,
         category: String,
         keymap: SteelVal| {
            with_ed(|ed, ctx| {
                let keymap = name_of(&keymap).ok_or_else(|| tr!("The name of a mode must be a symbol or a string"))?;
                let (id, cb) = mini_start(ed, ctx, "read-string", f)?;
                let kind = super::minibuf::Read::Ext(Box::new(super::minibuf::ExtRead {
                    cb,
                    cands: Vec::new(),
                    require_match: false,
                    directory: false,
                    history: mini_history(&history),
                    category: mini_category(&category),
                    keymap,
                }));
                ed.read(id, prompt, &initial, text_opt(&default), kind);
                Ok(())
            })
        },
    );
    #[allow(clippy::too_many_arguments)]
    e.register_fn(
        "completing-read*",
        |prompt: String,
         cands: Vec<SteelVal>,
         f: SteelVal,
         initial: String,
         default: SteelVal,
         require_match: bool,
         history: String,
         category: String| {
            with_ed(|ed, ctx| {
                let cands = cands_of(&cands)?;
                let (id, cb) = mini_start(ed, ctx, "completing-read", f)?;
                let kind = super::minibuf::Read::Ext(Box::new(super::minibuf::ExtRead {
                    cb,
                    cands,
                    require_match,
                    directory: false,
                    history: mini_history(&history),
                    category: mini_category(&category),
                    keymap: String::new(),
                }));
                ed.read(id, prompt, &initial, text_opt(&default), kind);
                Ok(())
            })
        },
    );
    // フォルダの名前を読む（C-x C-f と同じ動き。候補はフォルダだけ）
    e.register_fn(
        "read-directory-name*",
        |prompt: String, f: SteelVal, initial: String, default: SteelVal, history: String, category: String| {
            with_ed(|ed, ctx| {
                let (id, cb) = mini_start(ed, ctx, "read-directory-name", f)?;
                let kind = super::minibuf::Read::Ext(Box::new(super::minibuf::ExtRead {
                    cb,
                    cands: Vec::new(),
                    require_match: false,
                    directory: true,
                    history: mini_history(&history),
                    category: mini_category(&category),
                    keymap: String::new(),
                }));
                ed.read(id, prompt, &initial, text_opt(&default), kind);
                Ok(())
            })
        },
    );
    // 候補の注記（marginalia 相当）。描くときに、見えている候補のぶんだけ呼ぶ（バッファは変えられない）
    e.register_fn("set-annotation-function!", |category: SteelVal, f: SteelVal| {
        with_ed(|ed, _| {
            let cat = name_of(&category).ok_or_else(|| tr!("The category must be a symbol or a string"))?;
            match f {
                SteelVal::BoolV(false) => {
                    ed.ext.mini.annotate.remove(&cat);
                }
                f if is_function(&f) => {
                    ed.ext.mini.annotate.insert(cat, f);
                }
                _ => return Err(tr!("The second argument of set-annotation-function! must be a function or #f")),
            }
            Ok(())
        })
    });
    // ミニバッファのキー（カテゴリごと。#f なら全体）。define-mode! で作ったモードの名前を渡す
    e.register_fn("set-minibuffer-keymap!", |category: SteelVal, mode: SteelVal| {
        with_ed(|ed, _| {
            let cat = if matches!(category, SteelVal::BoolV(false)) {
                String::new()
            } else {
                name_of(&category).ok_or_else(|| tr!("The category must be a symbol or a string"))?
            };
            match &mode {
                SteelVal::BoolV(false) => {
                    ed.ext.mini.keymaps.remove(&cat);
                }
                _ => {
                    let m = name_of(&mode).ok_or_else(|| tr!("The name of a mode must be a symbol or a string"))?;
                    if !ed.ext.modes.contains_key(&m) {
                        return Err(tr!("There is no mode named {name} (make it with define-mode! first)", name = m));
                    }
                    ed.ext.mini.keymaps.insert(cat, m);
                }
            }
            Ok(())
        })
    });
    // いま開いているミニバッファ（§5-1）
    e.register_fn("minibuffer-active?", || with_ed(|ed, ctx| Ok(mini_read(ed, ctx).is_some())));
    e.register_fn("minibuffer-prompt", || {
        with_ed(|ed, ctx| Ok(mini(ed, ctx).map(|m| m.prompt.clone()).filter(|_| mini_read(ed, ctx).is_some())))
    });
    e.register_fn("minibuffer-category", || {
        with_ed(|ed, ctx| Ok(mini_read(ed, ctx).map(|r| r.category().to_string())))
    });
    e.register_fn("minibuffer-contents", || with_ed(|ed, ctx| Ok(mini(ed, ctx).map(|m| m.text.clone()))));
    e.register_fn("set-minibuffer-contents!", |text: String| {
        with_ed(|ed, ctx| {
            let id = mini_view(ed, ctx)?;
            ed.mini_set_contents(id, &text);
            Ok(())
        })
    });
    // 入力の中のカーソル（先頭からのバイト。#f なら開いていない）
    e.register_fn("minibuffer-point", || with_ed(|ed, ctx| Ok(mini(ed, ctx).map(|m| int(m.cursor)))));
    e.register_fn("set-minibuffer-point!", |n: usize| {
        with_ed(|ed, ctx| {
            let id = mini_view(ed, ctx)?;
            ed.mini_set_cursor(id, n);
            Ok(())
        })
    });
    // 絞り込んだ後の候補（見えている順。多いときは max_rows の 10 倍まで）
    e.register_fn("minibuffer-candidates", || with_ed(|ed, ctx| Ok(mini_cands(ed, ctx))));
    e.register_fn("minibuffer-selected", || {
        with_ed(|ed, ctx| Ok(mini(ed, ctx).and_then(|m| m.comp.as_ref()).and_then(|c| c.selected()).map(|(t, _)| t)))
    });
    e.register_fn("minibuffer-select!", |n: SteelVal| {
        with_ed(|ed, ctx| {
            let id = mini_view(ed, ctx)?;
            let n = match n {
                SteelVal::BoolV(false) => None,
                SteelVal::IntV(i) if i >= 0 => Some(i as usize),
                _ => return Err(tr!("The argument of minibuffer-select! must be an integer of 0 or more, or #f")),
            };
            ed.mini_select(id, n)
        })
    });
    // RET / M-RET / C-g（コマンドから戻ってから行う）
    e.register_fn("minibuffer-exit!", || {
        with_ed(|ed, ctx| {
            mini_view(ed, ctx)?;
            ed.ext.mini_act = Some(MiniAct::Exit { as_input: false });
            Ok(())
        })
    });
    e.register_fn("minibuffer-exit-input!", || {
        with_ed(|ed, ctx| {
            mini_view(ed, ctx)?;
            ed.ext.mini_act = Some(MiniAct::Exit { as_input: true });
            Ok(())
        })
    });
    e.register_fn("minibuffer-quit!", || {
        with_ed(|ed, ctx| {
            mini_view(ed, ctx)?;
            ed.ext.mini_act = Some(MiniAct::Quit);
            Ok(())
        })
    });
    // Scheme の名前（関数、マクロ、変数）の一覧: (名前 . 引数) のリスト（M-x describe-function が使う）
    e.register_fn("function-names", || {
        with_ed(|ed, _| {
            let c = ed.steel_catalog();
            let row = |(n, e): (&String, &super::steel_names::Entry)| {
                let pair = [SteelVal::StringV(n.clone().into()), SteelVal::StringV(e.args(n).trim().into())];
                SteelVal::ListV(pair.into_iter().collect())
            };
            Ok(SteelVal::ListV(c.entries.iter().map(row).collect()))
        })
    });
    // 名前の説明（形と説明。飾りを外した文字列）。無ければ #f
    e.register_fn("function-documentation", |name: String| {
        with_ed(|ed, _| {
            let c = ed.steel_catalog();
            Ok(c.entries.get(&name).and_then(|e| e.markdown()).map(|md| super::hover::plain(&md)))
        })
    });
    // ポイントの所の、説明のある名前。無ければ #f
    e.register_fn("function-at-point", || {
        with_ed(|ed, ctx| Ok(ctx.view.filter(|v| ed.views[v].buf == ctx.buf).and_then(|v| ed.steel_name_at_point(v))))
    });
    // ポイントの所の単語（ミニバッファに入れるときに使う。無ければ #f）
    e.register_fn("word-at-point", || {
        with_ed(|ed, ctx| {
            let p = ed.ext_point(ctx, ctx.buf);
            let buf = &ed.bufs[&ctx.buf].buf;
            let s = buf.chars_before(p).take_while(|(_, c)| super::capf::is_word(*c)).last().map_or(p, |(o, _)| o);
            let t = buf
                .chars_from(p)
                .take_while(|(_, c)| super::capf::is_word(*c))
                .last()
                .map_or(p, |(o, c)| o + c.len_utf8());
            Ok(if s < t { Some(buf.slice(s..t)) } else { None })
        })
    });
    e.register_fn("y-or-n-p", |prompt: String, f: SteelVal| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let id = ctx.view.ok_or_else(|| tr!("The minibuffer is available only in a command"))?;
            if !is_function(&f) {
                return Err(tr!("The second argument of y-or-n-p must be a function"));
            }
            let n = ed.ext_keep_callback(f);
            ed.ask(id, format!("{prompt} (y / n) "), super::minibuf::YesNo::Ext(n));
            Ok(())
        })
    });
    e.register_fn("run-process", |argv: Vec<String>, f: SteelVal| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            if argv.is_empty() {
                return Err(
                    tr!("The first argument of run-process must be a list of the program and its arguments (such as '(\"git\" \"status\"))")
                );
            }
            if !is_function(&f) {
                return Err(tr!("The second argument of run-process must be a function"));
            }
            ed.ext_spawn(ctx.view, argv, None, f, Vec::new())
        })
    });
    // 4 つ目は、足す環境変数（(("名前" . "値") ...) か #f）。start-process は prelude で、これに #f を渡す
    e.register_fn("start-process*", |argv: Vec<String>, filter: SteelVal, sentinel: SteelVal, env: SteelVal| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            if argv.is_empty() {
                return Err(tr!("The first argument of start-process must be a list of the program and its arguments"));
            }
            if !is_function(&filter) || !is_function(&sentinel) {
                return Err(tr!("The second and third arguments of start-process must be functions (one receives the output, the other is called at the end)"));
            }
            let env = string_pairs(&env, &tr!("The environment variables"))?;
            ed.ext_spawn(ctx.view, argv, Some(filter), sentinel, env)
        })
    });
    e.register_fn("kill-process!", |n: isize| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let Some(p) = ed.ext.procs.get_mut(&(n.max(0) as u64)) else { return Ok(false) };
            if p.killed {
                return Ok(false);
            }
            p.killed = true;
            if let Some(j) = &mut ed.ext.jobs {
                j.cancel(n as u64);
            }
            Ok(true)
        })
    });
    e.register_fn("process-live?", |n: isize| with_ed(|ed, _| Ok(ed.ext.procs.contains_key(&(n.max(0) as u64)))));
    e.register_fn("run-at-time", |secs: SteelVal, f: SteelVal| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let secs = match secs {
                SteelVal::IntV(n) => n as f64,
                SteelVal::NumV(x) => x,
                _ => return Err(tr!("The first argument of run-at-time must be seconds (a number)")),
            };
            if !is_function(&f) {
                return Err(tr!("The second argument of run-at-time must be a function"));
            }
            if !(0.0..=86_400.0).contains(&secs) {
                return Err(tr!("The seconds must be from 0 to 86400 (found: {secs})", secs));
            }
            let n = ed.ext.next_cb;
            ed.ext.next_cb += 1;
            let at = Instant::now() + Duration::from_secs_f64(secs);
            ed.ext.timers.insert(n, (ed.ext.era, at, ctx.view, f));
            Ok(n as isize)
        })
    });
    e.register_fn("cancel-timer!", |n: isize| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            Ok(n >= 0 && ed.ext.timers.remove(&(n as u64)).is_some())
        })
    });
}

// ---------------------------------------------------------------------------
// ウィンドウ（コマンドを実行したビューのウィンドウ）
// ---------------------------------------------------------------------------

/// コマンドを実行したビュー（フックやタイマーで、ビューが無ければエラー）
fn view_of(ed: &Editor, ctx: &Ctx) -> Result<u32, String> {
    ctx.view.filter(|v| ed.views.contains_key(v)).ok_or_else(|| tr!("Windows are available only in a command"))
}

/// ウィンドウが生きていれば、そのビュー
fn win_of(ed: &Editor, ctx: &Ctx, w: WinRef) -> Result<u32, String> {
    let v = view_of(ed, ctx)?;
    if w.view != v || !ed.window_ids(v).contains(&w.win) {
        return Err(tr!("#<window {id}> no longer exists", id = w.win));
    }
    Ok(v)
}

/// 計算機の数（[`crate::calc::exact`] の文字列）
fn calc_numbers(ns: &[String]) -> Result<Vec<crate::calc::Num>, String> {
    let read = |s: &String| crate::calc::parse_number(s).ok_or_else(|| tr!("Cannot read the number: {text}", text = s));
    ns.iter().map(read).collect()
}

fn calc_angle(v: &SteelVal) -> crate::calc::Angle {
    match v {
        SteelVal::SymbolV(s) if s.as_str() == "rad" => crate::calc::Angle::Rad,
        _ => crate::calc::Angle::Deg,
    }
}

/// 予定の一覧の項目のハッシュ（見出しのハッシュに、ファイルと、載せる日などを足したもの）
fn org_entry(f: &super::orgagenda::OrgFile, h: &crate::orgdoc::Headline, e: Option<&crate::orgdoc::Entry>) -> SteelVal {
    use crate::orgdoc::Kind;
    let text = |s: Option<String>| s.map_or(SteelVal::BoolV(false), |s| SteelVal::StringV(s.into()));
    let mut items = headline_items(h.clone());
    items.extend([("file", text(Some(f.path.display().to_string()))), ("category", text(Some(f.category.clone())))]);
    if let Some(e) = e {
        let kind = match e.kind {
            Kind::Scheduled => "scheduled",
            Kind::Deadline => "deadline",
            Kind::Stamp => "timestamp",
        };
        items.extend([
            ("date", text(Some(e.date.iso()))),
            ("kind", SteelVal::SymbolV(kind.into())),
            ("late", SteelVal::IntV(e.late as isize)),
            ("time", text(e.time.clone())),
        ]);
    }
    symbol_hash(items)
}

/// Org の見出しのハッシュ
fn org_headline(h: crate::orgdoc::Headline) -> SteelVal {
    symbol_hash(headline_items(h))
}

fn headline_items(h: crate::orgdoc::Headline) -> Vec<(&'static str, SteelVal)> {
    let text = |s: Option<String>| s.map_or(SteelVal::BoolV(false), |s| SteelVal::StringV(s.into()));
    vec![
        ("line", SteelVal::IntV(int(h.line + 1))),
        ("last", SteelVal::IntV(int(h.last + 1))),
        ("level", SteelVal::IntV(int(h.level))),
        ("todo", text(h.todo)),
        ("done", SteelVal::BoolV(h.done)),
        ("priority", text(h.priority.map(|c| c.to_string()))),
        ("title", SteelVal::StringV(h.title.into())),
        ("tags", SteelVal::ListV(h.tags.into_iter().map(|t| SteelVal::StringV(t.into())).collect())),
    ]
}

/// 拡張の行の番号（1 から）を、0 からのものに
fn line_arg(ed: &Editor, b: u32, line: isize) -> Result<usize, String> {
    let max = ed.bufs[&b].buf.line_count();
    usize::try_from(line)
        .ok()
        .filter(|l| (1..=max).contains(l))
        .map(|l| l - 1)
        .ok_or_else(|| tr!("There is no line {line} (1 to {max})", line, max))
}

/// マルチカーソルを扱うビュー（いまのバッファを、選んでいるウィンドウに出していること）
fn cursor_view(ed: &Editor, ctx: &Ctx) -> Result<u32, String> {
    let v = view_of(ed, ctx)?;
    if ed.views[&v].buf != ctx.buf {
        return Err(tr!("Cursors can be used only in the buffer of the selected window"));
    }
    Ok(v)
}

fn install_windows(e: &mut Engine) {
    e.register_fn("selected-window", || {
        with_ed(|ed, ctx| {
            let v = view_of(ed, ctx)?;
            Ok(WinRef { view: v, win: ed.views[&v].wins.sel })
        })
    });
    e.register_fn("window-list", || {
        with_ed(|ed, ctx| {
            let v = view_of(ed, ctx)?;
            Ok(ed.window_ids(v).into_iter().map(|win| WinRef { view: v, win }).collect::<Vec<_>>())
        })
    });
    e.register_fn("window-live?", |w: WinRef| with_ed(|ed, ctx| Ok(win_of(ed, ctx, w).is_ok())));
    e.register_fn("window-buffer", |w: WinRef| {
        with_ed(|ed, ctx| {
            let v = win_of(ed, ctx, w)?;
            Ok(BufRef(ed.in_window(v, w.win, |ed, v| ed.views[&v].buf)))
        })
    });
    e.register_fn("set-window-buffer!", |w: WinRef, b: BufRef| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let v = win_of(ed, ctx, w)?;
            let b = ed.ext_buffer(b)?;
            ed.in_window(v, w.win, |ed, v| ed.switch_to(v, b));
            Ok(())
        })
    });
    e.register_fn("window-point", |w: WinRef| {
        with_ed(|ed, ctx| {
            let v = win_of(ed, ctx, w)?;
            Ok(ed.in_window(v, w.win, |ed, v| ed.point(v)) as isize)
        })
    });
    e.register_fn("set-window-point!", |w: WinRef, p: isize| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let v = win_of(ed, ctx, w)?;
            let b = ed.in_window(v, w.win, |ed, v| ed.views[&v].buf);
            let p = pos(ed, b, p)?;
            ed.in_window(v, w.win, |ed, v| ed.set_point(v, p));
            Ok(())
        })
    });
    // 見えている初めの行の頭（emacs の window-start）
    e.register_fn("window-start", |w: WinRef| {
        with_ed(|ed, ctx| {
            let v = win_of(ed, ctx, w)?;
            Ok(ed.in_window(v, w.win, |ed, v| {
                let (v, b) = (&ed.views[&v], &ed.bufs[&ed.views[&v].buf].buf);
                int(b.line_start(v.top.line.min(b.line_count() - 1)))
            }))
        })
    });
    e.register_fn("set-window-start!", |w: WinRef, p: isize| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let v = win_of(ed, ctx, w)?;
            let b = ed.in_window(v, w.win, |ed, v| ed.views[&v].buf);
            let line = ed.bufs[&b].buf.line_of(pos(ed, b, p)?);
            ed.in_window(v, w.win, |ed, v| {
                ed.views.get_mut(&v).expect("ある").top = super::render::Top { line, row: 0 };
            });
            Ok(())
        })
    });
    e.register_fn("window-width", |w: WinRef| {
        with_ed(|ed, ctx| Ok(ed.window_size(win_of(ed, ctx, w)?, w.win).map_or(0, |s| s.0)))
    });
    e.register_fn("window-height", |w: WinRef| {
        with_ed(|ed, ctx| Ok(ed.window_size(win_of(ed, ctx, w)?, w.win).map_or(0, |s| s.1)))
    });
    // 長い行を折り返さずに描いているか
    e.register_fn("window-truncates?", |w: WinRef| {
        with_ed(|ed, ctx| {
            let v = win_of(ed, ctx, w)?;
            Ok(ed.in_window(v, w.win, |ed, v| ed.truncates(v)))
        })
    });
    // 横のスクロール（左に隠れている桁の数。折り返していれば、いつも 0）
    e.register_fn("window-hscroll", |w: WinRef| {
        with_ed(|ed, ctx| {
            let v = win_of(ed, ctx, w)?;
            Ok(int(ed.in_window(v, w.win, |ed, v| if ed.truncates(v) { ed.views[&v].hscroll } else { 0 })))
        })
    });
    // 横に送る。決まった桁（見えている行の右端より先へは送らない）を返す
    e.register_fn("set-window-hscroll!", |w: WinRef, n: isize| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let v = win_of(ed, ctx, w)?;
            Ok(int(ed.in_window(v, w.win, |ed, v| ed.set_hscroll(v, n.max(0) as usize))))
        })
    });
    // (split-window! w 'below) / (split-window! w 'right): 分けて、新しいウィンドウを返す（選ぶものは変えない）
    e.register_fn("split-window!", |w: WinRef, side: SteelVal| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let v = win_of(ed, ctx, w)?;
            let side = match name_of(&side).as_deref() {
                Some("below") => false,
                Some("right") => true,
                _ => return Err(tr!("The direction to split must be 'below or 'right")),
            };
            ed.in_window(v, w.win, |ed, v| ed.split_window(v, side))?;
            Ok(WinRef { view: v, win: ed.newest_window(v) })
        })
    });
    e.register_fn("select-window!", |w: WinRef| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let v = win_of(ed, ctx, w)?;
            ed.select_window(v, w.win);
            // いまのバッファも、選んだウィンドウのバッファにする（emacs と同じ）
            ctx.buf = ed.views[&v].buf;
            Ok(())
        })
    });
    e.register_fn("delete-window!", |w: WinRef| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let v = win_of(ed, ctx, w)?;
            if w.win == ed.views[&v].wins.sel {
                ed.delete_window(v)?;
                ctx.buf = ed.views[&v].buf;
            } else {
                ed.in_window(v, w.win, |ed, v| ed.delete_window(v))?;
            }
            Ok(())
        })
    });
    e.register_fn("delete-other-windows!", |w: WinRef| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let v = win_of(ed, ctx, w)?;
            ed.select_window(v, w.win);
            ctx.buf = ed.views[&v].buf;
            let _ = ed.delete_other_windows(v);
            Ok(())
        })
    });
    // バッファを、ほかのウィンドウに出す（C-x 4 C-o と同じ。選ぶものは変えない）。出したウィンドウを返す
    e.register_fn("display-buffer", |b: BufRef| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let v = view_of(ed, ctx)?;
            let b = ed.ext_buffer(b)?;
            ed.display_buffer(v, b);
            let win = if ed.views[&v].buf == b {
                ed.views[&v].wins.sel
            } else {
                ed.views[&v].other_window_showing(b).unwrap_or(ed.views[&v].wins.sel)
            };
            Ok(WinRef { view: v, win })
        })
    });
    // バッファを、ほかのウィンドウに出して選ぶ（C-x 4 b と同じ）
    e.register_fn("pop-to-buffer!", |b: BufRef| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let v = view_of(ed, ctx)?;
            let b = ed.ext_buffer(b)?;
            if let Some(w) = ed.views[&v].other_window_showing(b) {
                ed.select_window(v, w);
            } else if ed.views[&v].buf != b {
                ed.pop_to_other_window(v);
                ed.switch_to(v, b);
            }
            ctx.buf = b;
            Ok(WinRef { view: v, win: ed.views[&v].wins.sel })
        })
    });
    // ほかのウィンドウを選ぶ（1 つしか無ければ分ける。小さくて分けられなければ、そのまま）
    e.register_fn("pop-to-other-window!", || {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let v = view_of(ed, ctx)?;
            ed.pop_to_other_window(v);
            ctx.buf = ed.views[&v].buf;
            Ok(WinRef { view: v, win: ed.views[&v].wins.sel })
        })
    });
    // いまの場所を、M-, で戻る場所として覚える
    e.register_fn("xref-push-point!", || {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let v = view_of(ed, ctx)?;
            let (b, p) = (ed.views[&v].buf, ed.point(v));
            ed.xref_push_at(v, b, p);
            Ok(())
        })
    });
    e.register_fn("get-buffer-window", |b: BufRef| {
        with_ed(|ed, ctx| {
            let v = view_of(ed, ctx)?;
            let b = ed.ext_buffer(b)?;
            let view = &ed.views[&v];
            let win = if view.buf == b { Some(view.wins.sel) } else { view.other_window_showing(b) };
            Ok(win.map(|win| WinRef { view: v, win }))
        })
    });
}

// ---------------------------------------------------------------------------
// バッファを作る、モード、色（同梱の拡張のカレンダーなどで使う）
// ---------------------------------------------------------------------------

/// モードの引数（名前か #f）。無い名前ならエラー
fn mode_arg(ed: &Editor, mode: &SteelVal) -> Result<Option<String>, String> {
    if let SteelVal::BoolV(false) = mode {
        return Ok(None);
    }
    let m = name_of(mode).ok_or_else(|| tr!("The mode must be a name (a string or a symbol) or #f"))?;
    if !ed.ext.modes.contains_key(&m) {
        return Err(tr!("There is no mode named {name} (make it with define-mode)", name = m));
    }
    if ed.ext.is_minor(&m) {
        return Err(tr!("{name} is a minor mode, so turn it on with set-minor-mode!", name = m));
    }
    Ok(Some(m))
}

/// 重ねて付けるモードの引数
fn minor_arg(ed: &Editor, mode: &SteelVal) -> Result<String, String> {
    let m = name_of(mode).ok_or_else(|| tr!("The name of a mode must be a symbol or a string"))?;
    if !ed.ext.is_minor(&m) {
        return Err(tr!("There is no minor mode named {name} (make it with define-minor-mode)", name = m));
    }
    Ok(m)
}

impl Ext {
    /// モードを加える（同じ名前なら置き換える。前の `language` のつなぎは外す）
    fn add_mode(&mut self, name: String, label: String, keymap: Keymap, decl: ModeDecl) {
        if let Some(old) = self.modes.get(&name) {
            for l in &old.decl.languages {
                if self.lang_modes.get(*l) == Some(&name) {
                    self.lang_modes.remove(*l);
                }
            }
        }
        for l in decl.languages.iter().filter(|_| !decl.minor) {
            self.lang_modes.insert(l.to_string(), name.clone());
        }
        self.next_mode += 1;
        self.modes.insert(name, Mode { label, keymap, decl, order: self.next_mode, checked: false });
        // 開いているバッファにも当てはめる
        self.mode_dirty = true;
    }

    fn add_special_mode(&mut self) {
        let decl = ModeDecl {
            declared: true,
            read_only: true,
            doc: Some("The common mode of buffers that show lists and results. It makes the buffer read-only.".into()),
            keys: SPECIAL_KEYS.iter().map(|(k, c)| (k.to_string(), c.name().to_string())).collect(),
            ..Default::default()
        };
        self.add_mode(SPECIAL_MODE.into(), "Special".into(), Keymap::from_table(SPECIAL_KEYS), decl);
    }

    fn option(&mut self, group: &str, name: &str) -> Result<&mut ModeOption, String> {
        let os = self.options.get_mut(group);
        let os = os.ok_or_else(|| tr!("{group} has no options (for a bundled extension, require it first)", group))?;
        let names = os.iter().map(|o| o.name.as_str()).collect::<Vec<_>>().join(&tr!(", "));
        os.iter_mut()
            .find(|o| o.name == name)
            .ok_or_else(|| tr!("{group} has no option named {name} ({names})", group, name, names))
    }

    /// `use-mode` を、あるモードに当てはめる。誤りがあれば何も変えない
    fn apply_use(&mut self, name: &str, u: &ModeItems) -> Result<(), String> {
        for o in &u.options {
            self.option(name, &o.name)?;
        }
        let m = self.modes.get_mut(name).ok_or_else(|| tr!("The mode does not exist"))?;
        let form = if m.decl.minor { ModeForm::Minor } else { ModeForm::Major };
        let d = &u.decl;
        let given =
            [("grammar", d.grammar.is_some()), ("global", d.global.is_some()), ("off-hook", !d.off_hooks.is_empty())];
        if let Some((k, _)) = given.iter().find(|(k, on)| *on && form.banned().contains(k)) {
            return Err(tr!("{clause} is not available for a mode made with {form}", clause = k, form = form.name()));
        }
        let mut keymap = m.keymap.clone();
        bind_keys(&mut keymap, &u.keys)?;
        m.keymap = keymap;
        m.checked = false;
        m.decl.keys.retain(|(k, _)| !u.keys.iter().any(|(k2, _)| k == k2));
        m.decl.keys.extend(u.keys.iter().filter_map(|(k, c)| Some((k.clone(), c.clone()?))));
        m.decl.commands.extend(d.commands.iter().cloned());
        m.decl.files.extend(d.files.iter().cloned());
        m.decl.languages.extend(&d.languages);
        m.decl.hooks.extend(d.hooks.iter().cloned());
        m.decl.off_hooks.extend(d.off_hooks.iter().cloned());
        m.decl.grammar = d.grammar.or(m.decl.grammar);
        m.decl.global = d.global.or(m.decl.global);
        if form == ModeForm::Major {
            self.lang_modes.extend(d.languages.iter().map(|l| (l.to_string(), name.to_string())));
        }
        for o in &u.options {
            self.option(name, &o.name)?.value = o.value.clone();
        }
        self.mode_dirty = true;
        Ok(())
    }
}

/// キーを割り当てる（コマンドが None なら外す）
fn bind_keys(keymap: &mut Keymap, keys: &[(String, Option<String>)]) -> Result<(), String> {
    for (spec, cmd) in keys {
        let ks = keymap::parse_keys(spec)?;
        keymap
            .set(&ks, cmd.as_deref().map(Bound::from_name))
            .map_err(|e| tr!("Key {key}: {error}", key = spec, error = e))?;
    }
    Ok(())
}

impl Editor {
    /// 重ねて付けるモードを、バッファに付けるか外す
    fn ext_set_minor(&mut self, b: u32, mode: String, on: bool) {
        let Some(e) = self.bufs.get_mut(&b) else { return };
        e.minor.retain(|(m, _)| *m != mode);
        e.minor.push((mode, on));
    }

    /// `global` のモードを、すべてのバッファに付けるか外す（バッファごとの付け外しは忘れる）
    fn ext_set_global_minor(&mut self, mode: &str, on: bool) -> Result<(), String> {
        let m = self.ext.modes.get_mut(mode).filter(|m| m.decl.global.is_some());
        m.ok_or_else(|| tr!("{mode} is not a mode with (global …)", mode))?.decl.global = Some(on);
        for e in self.bufs.values_mut() {
            e.minor.retain(|(m, _)| m != mode);
        }
        Ok(())
    }
}

impl Editor {
    /// `define-mode` と `define-minor-mode`（`toggle` は付け外しのコマンドの関数）: 項目を確かめて、モードと
    /// コマンドと設定を登録する
    fn ext_define_mode(
        &mut self,
        name: &str,
        label: String,
        clauses: &[SteelVal],
        toggle: Option<SteelVal>,
    ) -> Result<(), String> {
        let form = if toggle.is_some() { ModeForm::Minor } else { ModeForm::Major };
        let ModeItems { mut decl, keys, mut cmds, options } = mode_items(form, clauses)?;
        if let Some(p) = &decl.parent
            && (p == name || self.ext.modes.get(p).is_none_or(|m| m.decl.minor))
        {
            return Err(tr!("There is no mode named {name} for parent (make it with define-mode first)", name = p));
        }
        let mut keymap = Keymap::from_table(&[]);
        bind_keys(&mut keymap, &keys)?;
        decl.keys = keys.into_iter().filter_map(|(k, c)| Some((k, c?))).collect();
        (decl.declared, decl.minor) = (true, form == ModeForm::Minor);
        if let Some(f) = toggle {
            if Cmd::by_name(name).is_some() {
                return Err(tr!("The name of a built-in command"));
            }
            // 説明の 1 行目を、M-x で見せる説明にする
            let what = decl.doc.as_deref().and_then(|s| s.lines().next()).unwrap_or_default();
            cmds.push((name.to_string(), ExtCmd { doc: what.to_string(), toggle: true, func: Some(f), module: None }));
        }
        self.ext.cmds.extend(cmds);
        self.ext.options.insert(name.to_string(), options);
        self.ext.add_mode(name.to_string(), label, keymap, decl);
        for u in self.ext.uses.get(name).map(|u| u.items.clone()).unwrap_or_default() {
            if let Err(e) = self.ext.apply_use(name, &u) {
                self.ext.mode_errors.push(format!("use-mode {name}: {e}"));
            }
        }
        Ok(())
    }

    /// `use-mode`: あるモードなら当てはめ、まだ無ければ作ったときに当てはめる。まだ読んでいない同梱の拡張のモードを
    /// 自動で付けるなら（`files`、`language`、`(global #t)`）、その拡張を読む
    fn ext_use_mode(&mut self, name: &str, clauses: &[SteelVal]) -> Result<(), String> {
        let mut u = mode_items(ModeForm::Use, clauses)?;
        if self.ext.modes.contains_key(name) {
            self.ext.apply_use(name, &u)?;
        } else if let Some(m) = self.ext.bundled_modes.get(name)
            && (!u.decl.files.is_empty() || !u.decl.languages.is_empty() || u.decl.global == Some(true))
        {
            self.ext.want_modules.insert(m);
        }
        self.ext.cmds.extend(std::mem::take(&mut u.cmds));
        self.ext.uses.entry(name.to_string()).or_default().items.push(Arc::new(u));
        self.ext.mode_dirty = true;
        Ok(())
    }
}

/// モードの項目（`(項目の名前 値 …)`。書き方が違えば `(bad 項目の名前 値 …)`）を読む
fn mode_items(form: ModeForm, clauses: &[SteelVal]) -> Result<ModeItems, String> {
    let mut d = ModeDecl::default();
    let (mut keys, mut cmds, mut options) = (Vec::new(), Vec::new(), Vec::new());
    let banned = form.banned();
    for c in clauses {
        let c = list_of(c).ok_or_else(|| tr!("A clause must be a list like (doc …)"))?;
        let (Some(head), rest) = (c.first().and_then(name_of), &c[1.min(c.len())..]) else {
            return Err(tr!("A clause must be a list like (doc …)"));
        };
        let usage = |k: &str| {
            let u = MODE_CLAUSES.iter().find(|(n, _)| *n == k).map_or(String::new(), |(_, u)| syake_i18n::text(u));
            tr!("{clause} is written in a wrong way. Write {usage}", clause = k, usage = u)
        };
        let wrong = || usage(&head);
        if banned.contains(&head.as_str()) {
            return Err(tr!("{clause} is not available in {form}", clause = head, form = form.name()));
        }
        let names = || rest.iter().map(|v| name_of(v).ok_or_else(wrong)).collect::<Result<Vec<_>, _>>();
        match (head.as_str(), rest) {
            ("doc", [SteelVal::StringV(s)]) => d.doc = Some(s.to_string()),
            ("parent", [m]) => d.parent = Some(name_of(m).ok_or_else(wrong)?),
            ("files", [_, ..]) => {
                for g in names()? {
                    let re = file_glob(&g)?;
                    d.files.push((g, re));
                }
            }
            ("language", [_, ..]) => {
                for l in names()? {
                    d.languages.push(lang_named(&l)?.name);
                }
            }
            ("grammar", [l]) => d.grammar = Some(lang_named(&name_of(l).ok_or_else(wrong)?)?),
            ("hook", [_, ..]) if rest.iter().all(is_function) => d.hooks.extend(rest.iter().cloned()),
            ("off-hook", [_, ..]) if rest.iter().all(is_function) => d.off_hooks.extend(rest.iter().cloned()),
            ("global", [SteelVal::BoolV(on)]) => d.global = Some(*on),
            ("option", [name, value]) => {
                let name = name_of(name).ok_or_else(wrong)?;
                options.push(ModeOption { name, value: value.clone(), doc: String::new() });
            }
            ("option", [name, value, SteelVal::StringV(doc)]) if form != ModeForm::Use => {
                let name = name_of(name).ok_or_else(wrong)?;
                options.push(ModeOption { name, value: value.clone(), doc: doc.to_string() });
            }
            ("keys", _) => {
                for k in rest {
                    let k = list_of(k).ok_or_else(wrong)?;
                    let [SteelVal::StringV(spec), cmd] = k.as_slice() else { return Err(wrong()) };
                    let cmd = match cmd {
                        // 割り当てを外す
                        SteelVal::BoolV(false) if form == ModeForm::Use => None,
                        c => Some(name_of(c).ok_or_else(wrong)?),
                    };
                    keys.push((spec.to_string(), cmd));
                }
            }
            ("cmd", [cmd, specs, SteelVal::StringV(doc), f]) => {
                let cmd = name_of(cmd).ok_or_else(wrong)?;
                if Cmd::by_name(&cmd).is_some() {
                    return Err(tr!("{name} is the name of a built-in command", name = cmd));
                }
                let specs = match specs {
                    SteelVal::StringV(s) => vec![s.to_string()],
                    SteelVal::BoolV(false) => Vec::new(),
                    v => {
                        let string =
                            |v: &SteelVal| if let SteelVal::StringV(s) = v { Some(s.to_string()) } else { None };
                        list_of(v).and_then(|l| l.iter().map(string).collect()).ok_or_else(wrong)?
                    }
                };
                keys.extend(specs.into_iter().map(|s| (s, Some(cmd.clone()))));
                d.commands.push(cmd.clone());
                cmds.push((cmd, ExtCmd { doc: doc.to_string(), toggle: false, func: Some(f.clone()), module: None }));
            }
            ("bad", [v, args @ ..]) => {
                let k = name_of(v).unwrap_or_else(|| v.to_string());
                let shape = match k.as_str() {
                    "doc" | "grammar" | "global" | "parent" => args.len() == 1,
                    "option" => (2..=3).contains(&args.len()),
                    "cmd" => args.len() >= 4,
                    _ => true,
                };
                return Err(match MODE_CLAUSES.iter().any(|(n, _)| *n == k) {
                    // 書き方は合っているのに項目として読めなかった
                    true if shape => tr!(
                        "{name} is also a variable or a function, so it cannot be read as a clause. Rename it",
                        name = k
                    ),
                    true => usage(&k),
                    false => {
                        let all: Vec<&str> =
                            MODE_CLAUSES.iter().map(|(n, _)| *n).filter(|n| !banned.contains(n)).collect();
                        tr!("There is no clause named {name} ({names})", name = k, names = all.join(&tr!(", ")))
                    }
                });
            }
            _ => return Err(wrong()),
        }
    }
    // key-bindings と同じ書き方にそろえる
    for (spec, _) in &mut keys {
        *spec = keymap::keys_name(&keymap::parse_keys(spec)?);
    }
    Ok(ModeItems { decl: d, keys, cmds, options })
}

/// リストの中身
fn list_of(v: &SteelVal) -> Option<Vec<SteelVal>> {
    match v {
        SteelVal::ListV(l) => Some(l.iter().cloned().collect()),
        _ => None,
    }
}

fn install_modes(e: &mut Engine) {
    e.register_fn("get-buffer-create", |name: String| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            if name.is_empty() {
                return Err(tr!("The buffer name is empty"));
            }
            Ok(BufRef(match ed.buffer_by_name(&name) {
                Some(b) => b,
                None => ed.create_buffer(&name, Buffer::from_text("")),
            }))
        })
    });
    e.register_fn("kill-buffer!", |b: BufRef| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let b = ed.ext_buffer(b)?;
            let e = &ed.bufs[&b];
            if e.file.is_some() && e.buf.is_modified() {
                return Err(tr!("{name} has unsaved changes, so it is not killed", name = e.name));
            }
            if e.comint.is_some() {
                return Err(tr!("{name} is a shell buffer, so it is not killed (C-x k kills it)", name = e.name));
            }
            if ed.vterm_running(b) {
                return Err(tr!(
                    "The terminal of {name} is running, so it is not killed (C-x k kills it)",
                    name = e.name
                ));
            }
            ed.kill_buffer_now(b);
            // いまのバッファを閉じたら、ビューのバッファにする
            if ctx.buf == b {
                ctx.buf = match ctx.view {
                    Some(v) if ed.views.contains_key(&v) => ed.views[&v].buf,
                    _ => ed.buffer_by_name(SCRATCH).or_else(|| ed.bufs.keys().next().copied()).unwrap_or_default(),
                };
            }
            Ok(())
        })
    });
    e.register_fn("other-buffer", || {
        with_ed(|ed, ctx| {
            let id = ctx.view.filter(|v| ed.views.contains_key(v)).ok_or_else(|| tr!("Available only in a command"))?;
            Ok(ed.other_buffer(id, ctx.buf).map(BufRef))
        })
    });
    e.register_fn("buffer-read-only?", |b: BufRef| with_ed(|ed, _| Ok(ed.bufs[&ed.ext_buffer(b)?].read_only)));
    e.register_fn("set-buffer-read-only!", |b: BufRef, ro: bool| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let b = ed.ext_buffer(b)?;
            ed.bufs.get_mut(&b).expect("確かめた").read_only = ro;
            Ok(())
        })
    });
    // --- テーマ（§5-13）
    e.register_fn("theme-names", || with_ed(|ed, _| Ok(crate::theme::names(ed.theme_dir().as_deref()))));
    e.register_fn("current-theme", || {
        with_ed(|ed, ctx| {
            let id = ctx.view.ok_or_else(|| tr!("There is no window"))?;
            ed.theme_name(id).ok_or_else(|| tr!("There is no window"))
        })
    });
    e.register_fn("load-theme!", |name: String| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let id = ctx.view.ok_or_else(|| tr!("Available only in a command"))?;
            if name != crate::theme::AUTO {
                ed.theme_palette(&name)?;
            }
            ed.views.get_mut(&id).ok_or_else(|| tr!("There is no window"))?.theme = Some(name);
            Ok(())
        })
    });
    e.register_fn("theme-file", |name: String| {
        with_ed(|ed, _| {
            if !crate::theme::valid_name(&name) {
                return Err(tr!(
                    "A theme name can use only letters, digits, - and _: {name}",
                    name = format!("{name:?}")
                ));
            }
            // 置き場が無ければ作る（そのまま保存できるように）
            let dir = ed.theme_dir().ok_or_else(|| tr!("There is no configuration directory"))?;
            std::fs::create_dir_all(&dir)
                .map_err(|e| tr!("Cannot create {dir}: {error}", dir = dir.display(), error = e))?;
            Ok(crate::theme::user_file(&dir, &name).display().to_string())
        })
    });
    e.register_fn("theme-template", |name: String, inherits: String| {
        with_ed(|ed, _| Ok(crate::theme::template(&name, &inherits, ed.theme_dir().as_deref())))
    });
    // `~` と相対パスは、read-file と同じく絶対パスにする（相対のまま開くと、バッファのフォルダが決まらない）
    e.register_fn("find-file!", |path: String| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let id = ctx.view.ok_or_else(|| tr!("Available only in a command"))?;
            let path = ed.ext_path(ctx, &path);
            ed.find_file(id, &path, false);
            ctx.buf = ed.views[&id].buf;
            Ok(())
        })
    });

    // ファイルを、画面を切り替えずに開く（開いていれば、そのバッファ）
    e.register_fn("find-file-noselect", |path: String| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let path = ed.ext_path(ctx, &path);
            let b = match ed.buffer_of_path(&path) {
                Some(b) => b,
                None => ed.open_quietly(&path)?,
            };
            Ok(BufRef(b))
        })
    });

    // --- 読み取り専用の範囲（いまのバッファ。emacs の text property の read-only）
    e.register_fn("put-read-only!", |s: isize, t: isize| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let (a, b) = (pos(ed, ctx.buf, s)?, pos(ed, ctx.buf, t)?);
            ed.bufs.get_mut(&ctx.buf).expect("確かめた").buf.protect(a.min(b)..a.max(b), Sticky::default());
            Ok(())
        })
    });
    e.register_fn("remove-read-only!", |s: isize, t: isize| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let (a, b) = (pos(ed, ctx.buf, s)?, pos(ed, ctx.buf, t)?);
            ed.bufs.get_mut(&ctx.buf).expect("確かめた").buf.unprotect(a.min(b)..a.max(b));
            Ok(())
        })
    });
    e.register_fn("clear-read-only!", || {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            ed.bufs.get_mut(&ctx.buf).expect("確かめた").buf.clear_protected();
            Ok(())
        })
    });
    e.register_fn("read-only-at?", |s: isize| {
        with_ed(|ed, ctx| {
            let p = pos(ed, ctx.buf, s)?;
            Ok(ed.bufs[&ctx.buf].buf.is_protected(p))
        })
    });
    e.register_fn("set-inhibit-read-only!", |on: bool| {
        with_ed(|_, ctx| {
            ctx.inhibit_read_only = on;
            Ok(())
        })
    });
    e.register_fn("inhibit-read-only?", || with_ed(|_, ctx| Ok(ctx.inhibit_read_only)));
    e.register_fn("buffer-disable-undo!", |b: BufRef| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let b = ed.ext_buffer(b)?;
            let buf = &mut ed.bufs.get_mut(&b).expect("確かめた").buf;
            buf.set_undo_limit(0);
            buf.clear_undo();
            Ok(())
        })
    });

    // --- モード
    e.register_fn("define-mode!", |name: String, label: String, keys: Vec<Vec<String>>| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let mut keymap = Keymap::from_table(&[]);
            for k in &keys {
                let [spec, cmd] = k.as_slice() else {
                    return Err(tr!("{name}: keys must be a list of (\"key\" \"command name\")", name));
                };
                let ks = keymap::parse_keys(spec)?;
                keymap.set(&ks, Some(Bound::from_name(cmd)))?;
            }
            ed.ext.add_mode(name, label, keymap, ModeDecl::default());
            Ok(())
        })
    });
    // define-mode と define-minor-mode（PRELUDE）の中身。項目をすべて確かめてから登録する。4 つ目は、
    // define-minor-mode なら付け外しのコマンドの関数、define-mode なら #f
    e.register_fn("define-mode*", |name: SteelVal, label: SteelVal, clauses: Vec<SteelVal>, toggle: SteelVal| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let toggle = is_function(&toggle).then_some(toggle);
            let name =
                name_of(&name).ok_or_else(|| tr!("The mode name of define-mode must be a symbol or a string"))?;
            let r = match label {
                SteelVal::StringV(l) => ed.ext_define_mode(&name, l.to_string(), &clauses, toggle),
                _ => Err(tr!("The second argument must be the name for the mode line (a string)")),
            };
            r.map_err(|e| format!("{name}: {e}"))
        })
    });
    // define-language（PRELUDE）の中身。項目は (名前 値 …) のリスト
    e.register_fn("define-language*", |name: SteelVal, label: SteelVal, clauses: Vec<SteelVal>| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let name = name_of(&name).ok_or_else(|| tr!("The name of a language must be a symbol or a string"))?;
            let r = match label {
                SteelVal::StringV(l) => ed.ext_define_language(&name, l.to_string(), &clauses),
                _ => Err(tr!("The second argument must be the name for the mode line (a string)")),
            };
            r.map_err(|e| format!("{name}: {e}"))
        })
    });
    // define-language で足した言語（ハッシュのリスト。後から足したものが先）
    e.register_fn("custom-languages", || {
        with_ed(|ed, _| {
            let dir = ed.highlighter.user_dir().map(Path::to_path_buf);
            let text = |s: &str| SteelVal::StringV(s.into());
            let one = |l: &'static crate::syntax::Lang| {
                let source = l.rules.as_ref().map_or(&[][..], |r| r.source);
                let there = dir.as_ref().is_some_and(|d| d.join(l.grammar).is_dir());
                symbol_hash(vec![
                    ("name", text(l.name)),
                    ("label", text(l.label)),
                    ("grammar", text(l.grammar)),
                    ("source", SteelVal::ListV(source.iter().map(|s| text(s)).collect())),
                    ("installed", SteelVal::BoolV(there)),
                ])
            };
            Ok(crate::syntax::custom().into_iter().map(one).collect::<Vec<_>>())
        })
    });
    // 文法を取ってきて作り、設定のフォルダの grammars/ に置く。終わったら f に #t（すぐ使える）か 'restart（起動し直すと
    // 使える）か #f と、できなかった理由を渡す
    e.register_fn("install-grammar!", |name: SteelVal, url: String, rev: SteelVal, sub: SteelVal, f: SteelVal| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            if !is_function(&f) {
                return Err(tr!("The fifth argument of install-grammar! must be a function"));
            }
            ed.ext_install(ctx.view, [name_of(&name), Some(url), string_of(&rev), string_of(&sub)], f)
                .map_err(|e| user_err(ctx, e))
        })
    });
    // 言語サーバーのコマンド（空のリストか #f で使わない）。設定に無い言語にも付けられる
    e.register_fn("set-language-server!", |lang: String, cmd: SteelVal| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let l = lang_named(&lang)?;
            let cmd = match &cmd {
                SteelVal::BoolV(false) => Vec::new(),
                v => list_of(v)
                    .and_then(|v| v.iter().map(string_of).collect::<Option<Vec<String>>>())
                    .ok_or_else(|| tr!("The command must be a list of strings, or #f"))?,
            };
            ed.ext.servers.insert(l.server.to_string(), cmd);
            // 起動の途中なら、読み終えてから当てる
            if ed.ext.ready {
                ed.lsp_reconfigure();
            }
            Ok(())
        })
    });
    // use-mode（PRELUDE）の中身
    e.register_fn("use-mode*", |name: SteelVal, clauses: Vec<SteelVal>| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let name = name_of(&name).ok_or_else(|| tr!("The mode name of use-mode must be a symbol or a string"))?;
            ed.ext_use_mode(&name, &clauses).map_err(|e| format!("use-mode {name}: {e}"))
        })
    });
    // 設定のまとまり（define-options の中身。(名前 値 "説明") のリスト）と、読み書き。モードの option も同じ
    e.register_fn("define-options*", |group: SteelVal, items: Vec<SteelVal>| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let group =
                name_of(&group).ok_or_else(|| tr!("The name of the option group must be a symbol or a string"))?;
            let read = |v: &SteelVal| match list_of(v)?.as_slice() {
                [n, value, SteelVal::StringV(doc)] => {
                    Some(ModeOption { name: name_of(n)?, value: value.clone(), doc: doc.to_string() })
                }
                _ => None,
            };
            let os: Option<Vec<ModeOption>> = items.iter().map(read).collect();
            let os = os.ok_or_else(|| tr!("{group}: write an option as (name value \"doc\")", group))?;
            ed.ext.options.insert(group, os);
            Ok(())
        })
    });
    e.register_fn("option-ref", |group: SteelVal, name: SteelVal| {
        with_ed(|ed, _| {
            let (g, n) = name_of(&group)
                .zip(name_of(&name))
                .ok_or_else(|| tr!("The name of an option must be a symbol or a string"))?;
            Ok(ed.ext.option(&g, &n)?.value.clone())
        })
    });
    e.register_fn("option-set!", |group: SteelVal, name: SteelVal, value: SteelVal| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let (g, n) = name_of(&group)
                .zip(name_of(&name))
                .ok_or_else(|| tr!("The name of an option must be a symbol or a string"))?;
            ed.ext.option(&g, &n)?.value = value;
            Ok(())
        })
    });
    // 重ねて付けるモード
    e.register_fn("set-minor-mode!", |b: BufRef, mode: SteelVal, on: bool| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let (b, m) = (ed.ext_buffer(b)?, minor_arg(ed, &mode)?);
            ed.ext_set_minor(b, m, on);
            Ok(())
        })
    });
    e.register_fn("set-global-minor-mode!", |mode: SteelVal, on: bool| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let m = minor_arg(ed, &mode)?;
            ed.ext_set_global_minor(&m, on)
        })
    });
    e.register_fn("minor-modes", |b: BufRef| {
        with_ed(|ed, _| {
            let e = &ed.bufs[&ed.ext_buffer(b)?];
            Ok(ed.ext.minor_modes(e).into_iter().map(str::to_string).collect::<Vec<String>>())
        })
    });
    // 付け外しのコマンド（M-x <モードの名前>）。数引数が正なら付け、0 か負なら外す（emacs と同じ）
    e.register_fn("toggle-minor-mode*", |mode: SteelVal| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let m = minor_arg(ed, &mode)?;
            let global = ed.ext.modes[&m].decl.global;
            let now = global.unwrap_or_else(|| ed.ext.minor_modes(&ed.bufs[&ctx.buf]).contains(&m.as_str()));
            let on = ctx.arg.map_or(!now, |n| n > 0);
            let msg = match (global.is_some(), on) {
                (true, true) => tr!("Turned on {mode} in all buffers", mode = m),
                (true, false) => tr!("Turned off {mode} in all buffers", mode = m),
                (false, true) => tr!("Turned on {mode}", mode = m),
                (false, false) => tr!("Turned off {mode}", mode = m),
            };
            if global.is_some() {
                ed.ext_set_global_minor(&m, on)?;
            } else {
                ed.ext_set_minor(ctx.buf, m, on);
            }
            if let Some(id) = ctx.view.filter(|id| ed.views.contains_key(id)) {
                ed.echo(id, msg);
            }
            Ok(())
        })
    });
    // モードの項目: (mode-info "calendar-mode" 'doc)。モードか項目が無ければ #f
    e.register_fn("mode-info", |name: SteelVal, what: SteelVal| {
        with_ed(|ed, _| {
            let name = name_of(&name).ok_or_else(|| tr!("The name of a mode must be a symbol or a string"))?;
            let what = name_of(&what).ok_or_else(|| tr!("The name of an item must be a symbol or a string"))?;
            let s = |x: &str| SteelVal::StringV(x.to_string().into());
            let list = |v: Vec<SteelVal>| SteelVal::ListV(v.into());
            let none = SteelVal::BoolV(false);
            let Some(m) = ed.ext.modes.get(&name) else { return Ok(none) };
            Ok(match what.as_str() {
                "label" => s(&m.label),
                "doc" => m.decl.doc.as_deref().map_or(none, |d| s(&syake_i18n::text(d))),
                "files" => list(m.decl.files.iter().map(|(g, _)| s(g)).collect()),
                "languages" => {
                    let mut ls: Vec<&str> = if m.decl.minor {
                        m.decl.languages.clone()
                    } else {
                        ed.ext.lang_modes.iter().filter(|(_, m)| **m == name).map(|(l, _)| l.as_str()).collect()
                    };
                    ls.sort_unstable();
                    list(ls.into_iter().map(s).collect())
                }
                "grammar" => m.decl.grammar.map_or(none, |l| s(l.name)),
                "keys" => list(m.decl.keys.iter().map(|(k, c)| list(vec![s(k), s(c)])).collect()),
                "commands" => list(m.decl.commands.iter().map(|c| s(c)).collect()),
                "parent" => m.decl.parent.as_deref().map_or(none, s),
                // (名前 値 説明) のリスト
                "options" => {
                    let os = ed.ext.options.get(&name).map(Vec::as_slice).unwrap_or_default();
                    list(os.iter().map(|o| list(vec![s(&o.name), o.value.clone(), s(&syake_i18n::text(&o.doc))])).collect())
                }
                "minor?" => SteelVal::BoolV(m.decl.minor),
                "global" => SteelVal::BoolV(m.decl.global == Some(true)),
                _ => {
                    return Err(tr!("There is no item named {name} (label, doc, files, languages, grammar, keys, commands, parent, options, minor?, global)", name = what));
                }
            })
        })
    });
    e.register_fn("set-buffer-mode!", |b: BufRef, mode: SteelVal| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let b = ed.ext_buffer(b)?;
            let m = mode_arg(ed, &mode)?;
            let e = ed.bufs.get_mut(&b).expect("確かめた");
            // 同じモードを付け直したときも、フックを動かす
            (e.ext_mode, e.ext_label, e.mode_ran) = (m, None, None);
            ed.ext_sync_grammar(b);
            ed.ext_mode_hooks(b);
            Ok(())
        })
    });
    // モードラインに出すモードの名前を、そのバッファだけ変える（#f なら戻す。emacs の mode-name と mode-line-process）
    e.register_fn("set-buffer-mode-line-name!", |b: BufRef, name: SteelVal| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let b = ed.ext_buffer(b)?;
            ed.bufs.get_mut(&b).expect("確かめた").ext_label = match name {
                SteelVal::StringV(s) => Some(s.to_string()),
                SteelVal::BoolV(false) => None,
                _ => return Err(tr!("The name for the mode line must be a string or #f")),
            };
            Ok(())
        })
    });
    e.register_fn("buffer-mode", |b: BufRef| {
        with_ed(|ed, _| {
            let e = &ed.bufs[&ed.ext_buffer(b)?];
            Ok(ed.ext.buffer_mode(e).map(str::to_string))
        })
    });
    e.register_fn("buffer-language", |b: BufRef| {
        with_ed(|ed, _| Ok(ed.bufs[&ed.ext_buffer(b)?].lang.map(|l| l.name.to_string())))
    });
    // バッファで効いている設定の値（端末ごとに変わるものは、コマンドを実行した端末のもの）
    e.register_fn("buffer-setting", |b: BufRef, key: SteelVal| {
        with_ed(|ed, ctx| {
            let b = ed.ext_buffer(b)?;
            let key = name_of(&key).ok_or_else(|| tr!("The name of a setting must be a string or a symbol"))?;
            let v = ed.settings_of(ctx.view, b).get(&key);
            let v = v.ok_or_else(|| tr!("There is no setting named {key}", key))?;
            Ok(from_setting(&v.parse().expect("設定の値は TOML で書ける")))
        })
    });
    // そのバッファだけの値にする（'default なら、設定のファイルの値に戻す）
    e.register_fn("set-buffer-setting!", |b: BufRef, key: SteelVal, v: SteelVal| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let b = ed.ext_buffer(b)?;
            let key = name_of(&key).ok_or_else(|| tr!("The name of a setting must be a string or a symbol"))?;
            let v: Option<toml_edit::Value> = match &v {
                SteelVal::SymbolV(_) if name_of(&v).as_deref() == Some("default") => None,
                SteelVal::BoolV(x) => Some((*x).into()),
                SteelVal::IntV(n) => Some((*n as i64).into()),
                SteelVal::StringV(s) => Some(s.as_str().into()),
                _ => return Err(tr!("The value of a setting must be a number, a string, #t, #f or 'default")),
            };
            ed.set_own_setting(b, &key, v).map_err(|e| format!("{key}: {e}"))
        })
    });
    // --- 設定の一覧と、設定のファイルの書き換え（見せ方とキーは、同梱の syake/customize）
    e.register_fn("settings-list*", |b: Vec<BufRef>| {
        with_ed(|ed, ctx| {
            let term = ctx.view.and_then(|id| ed.views.get(&id)?.term.term_program.clone());
            let (now, origins) = ed.config.resolve(&crate::config::Ctx::for_term(term.as_deref()));
            // バッファを渡したら、そのバッファで効いている値（モードごとの値、editorconfig、バッファだけの値）も
            let b = b.first().map(|b| ed.ext_buffer(*b)).transpose()?;
            let local = b.map(|b| ed.resolve_settings(term.as_deref(), &ed.bufs[&b]));
            let def = crate::config::Settings::default();
            let value = |s: &crate::config::Settings, key: &str| {
                from_setting(&s.get(key).expect("一覧にある").parse().expect("設定の値は TOML で書ける"))
            };
            let strings =
                |xs: Vec<String>| -> Vec<SteelVal> { xs.into_iter().map(|x| SteelVal::StringV(x.into())).collect() };
            let one = |spec: &crate::config::Spec| {
                use crate::config::Check;
                let choices = match spec.check {
                    Check::OneOf(xs) => strings(xs.iter().map(|x| x.to_string()).collect()),
                    Check::Theme => strings(crate::theme::names(ed.theme_dir().as_deref())),
                    Check::Coding { .. } => strings(crate::file::coding_names().into_iter().map(|c| c.0).collect()),
                    // 真偽値のほかに "split" を書ける設定
                    _ if def.clone().set(spec.key, &"split".into()).is_ok()
                        && def.clone().set(spec.key, &true.into()).is_ok() =>
                    {
                        vec![SteelVal::BoolV(false), SteelVal::BoolV(true), SteelVal::StringV("split".into())]
                    }
                    _ => Vec::new(),
                };
                let origin = |origins: &[(&str, String)]| match origins.iter().find(|(k, _)| *k == spec.key) {
                    Some((_, at)) => SteelVal::StringV(at.as_str().into()),
                    None => SteelVal::BoolV(false),
                };
                let symbol = |s: &str| SteelVal::SymbolV(s.into());
                let range = match spec.check {
                    Check::Range(lo, hi) => vec![SteelVal::IntV(lo as isize), SteelVal::IntV(hi as isize)],
                    _ => Vec::new(),
                };
                let scopes = [
                    ("terminal", spec.scope == crate::config::Scope::View),
                    ("mode", crate::config::PER_MODE.contains(&spec.key)),
                ];
                let trust = match spec.check {
                    Check::Program => symbol("program"),
                    Check::Guarded => symbol("safety"),
                    _ => SteelVal::BoolV(false),
                };
                let (here, here_origins) = local.as_ref().map_or((&now, &origins), |(s, o)| (s, o));
                symbol_hash(vec![
                    ("key", SteelVal::StringV(spec.key.into())),
                    ("doc", SteelVal::StringV(syake_i18n::text(spec.doc).to_string().into())),
                    ("value", value(&now, spec.key)),
                    ("default", value(&def, spec.key)),
                    ("origin", origin(&origins)),
                    ("buffer-value", value(here, spec.key)),
                    ("buffer-origin", origin(here_origins)),
                    ("choices", SteelVal::ListV(choices.into_iter().collect())),
                    ("range", SteelVal::ListV(range.into_iter().collect())),
                    ("color", SteelVal::BoolV(matches!(spec.check, Check::Color))),
                    ("scopes", SteelVal::ListV(scopes.iter().filter(|s| s.1).map(|s| symbol(s.0)).collect())),
                    ("trust", trust),
                ])
            };
            Ok(crate::config::SCHEMA.iter().map(one).collect::<Vec<_>>())
        })
    });
    // 設定を決めているもの: 読むファイルと、当てはめる条件（OS、端末、バッファの言語とモード）
    e.register_fn("settings-context", |b: BufRef| {
        with_ed(|ed, ctx| {
            let b = ed.ext_buffer(b)?;
            let text = |s: &str| SteelVal::StringV(s.into());
            let term = ctx.view.and_then(|id| ed.views.get(&id)?.term.term_program.clone());
            let modes = ed.mode_names(&ed.bufs[&b]);
            let file = |p: &std::path::PathBuf| text(&p.to_string_lossy());
            Ok(symbol_hash(vec![
                ("os", text(std::env::consts::OS)),
                ("terminal", term.map_or(SteelVal::BoolV(false), |t| text(&t))),
                ("modes", SteelVal::ListV(modes.iter().map(|m| text(m)).collect())),
                ("files", SteelVal::ListV(ed.config_paths.iter().map(file).collect())),
            ]))
        })
    });
    // 値を設定のファイルに書き込んで反映する（'default なら消す）。ほかの所で決めた値が勝っていれば #f
    e.register_fn("save-setting!*", |key: SteelVal, v: SteelVal, place: Vec<String>| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let key = name_of(&key).ok_or_else(|| tr!("The name of a setting must be a string or a symbol"))?;
            let default = matches!(&v, SteelVal::SymbolV(_)) && name_of(&v).as_deref() == Some("default");
            let value = if default { None } else { Some(setting_value(&key, &v)?) };
            let term = ctx.view.and_then(|id| ed.views.get(&id)?.term.term_program.clone());
            ed.save_setting(term.as_deref(), &place, &key, value).map_err(|e| user_err(ctx, format!("{key}: {e}")))
        })
    });
    // キーの割り当てを設定のファイルに書き込んで反映する（"" なら割り当てを外す、'default なら消す）
    e.register_fn("save-key-binding!", |keys: String, cmd: SteelVal, place: Vec<String>| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let name = name_of(&cmd).ok_or_else(|| tr!("The name of a command must be a string or a symbol"))?;
            let default = matches!(&cmd, SteelVal::SymbolV(_)) && name == "default";
            ed.save_key_binding(&place, &keys, (!default).then_some(name.as_str()))
                .map_err(|e| user_err(ctx, format!("{keys}: {e}")))
        })
    });
    // プロファイルの条件を書き込む（空のリストの条件は消す。無いプロファイルなら作る）
    e.register_fn("save-profile!", |name: String, os: Vec<String>, term: Vec<String>, mode: Vec<String>| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            ed.save_profile(&name, &[("os", os), ("term", term), ("mode", mode)])
                .map_err(|e| user_err(ctx, format!("{name}: {e}")))
        })
    });
    // ユーザーの設定のファイルの、設定を書いてある所（基本の設定、[mode.…]、[profile.…]）と、その中身
    e.register_fn("settings-places", || {
        with_ed(|ed, _| {
            let s = |x: &str| SteelVal::StringV(x.into());
            let list = |v: Vec<SteelVal>| SteelVal::ListV(v.into());
            let builtin = super::keymap::Keymap::default();
            let one = |p: crate::config::Place| {
                let when = p.when.iter().map(|(k, v)| {
                    list(std::iter::once(SteelVal::SymbolV((*k).into())).chain(v.iter().map(|x| s(x))).collect())
                });
                let settings = p.settings.iter().map(|(k, v, at)| {
                    list(vec![s(k), from_setting(&v.parse().expect("設定の値は TOML で書ける")), s(at)])
                });
                let keys = p.keys.iter().map(|(k, c, at)| {
                    let keys = super::keymap::parse_keys(k).unwrap_or_default();
                    let default = match builtin.lookup(&keys) {
                        super::keymap::Lookup::Command(c) => s(c.name()),
                        super::keymap::Lookup::Ext(n) => s(&n),
                        _ => SteelVal::BoolV(false),
                    };
                    list(vec![s(k), s(c), s(at), default])
                });
                symbol_hash(vec![
                    ("place", list(p.path.iter().map(|x| s(x)).collect())),
                    ("when", list(when.collect())),
                    ("settings", list(settings.collect())),
                    ("keys", list(keys.collect())),
                ])
            };
            Ok(ed.config.places(0).into_iter().map(one).collect::<Vec<_>>())
        })
    });
    // すべてのコマンド: (名前 説明) のリスト
    e.register_fn("command-list", || {
        with_ed(|ed, _| {
            let builtin = Cmd::ALL.iter().filter(|c| !matches!(c, Cmd::SelfInsert | Cmd::ExtCommand));
            let mut all: Vec<(String, String)> = builtin.map(|c| (c.name().to_string(), c.doc())).collect();
            all.extend(ed.ext_command_names());
            all.sort();
            let s = |x: String| SteelVal::StringV(x.into());
            Ok(all.into_iter().map(|(n, d)| SteelVal::ListV(vec![s(n), s(d)].into())).collect::<Vec<_>>())
        })
    });
    // 言語とメジャーモードの名前
    e.register_fn("mode-names", || with_ed(|ed, _| Ok(ed.ext.mode_names())));
    e.register_fn("set-language-mode!", |lang: String, mode: SteelVal| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let lang = lang_named(&lang)?.name.to_string();
            match mode_arg(ed, &mode)? {
                Some(m) => ed.ext.lang_modes.insert(lang, m),
                None => ed.ext.lang_modes.remove(&lang),
            };
            // もう開いているバッファにも、モードのフックを動かす（読み込みの後で add-mode-hook! したものも
            // 動かすように、すぐには動かさずに、次に待たせたフックを動かすときに）
            ed.ext.mode_dirty = true;
            Ok(())
        })
    });
    e.register_fn("add-mode-hook!", |mode: SteelVal, f: SteelVal| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let mode = name_of(&mode).ok_or_else(|| tr!("The name of a mode must be a symbol or a string"))?;
            if !is_function(&f) {
                return Err(tr!("The second argument of add-mode-hook! must be a function (it receives the buffer)"));
            }
            ed.ext.mode_hooks.entry(mode).or_default().push(f);
            Ok(())
        })
    });

    // --- 色（いまのバッファ）
    e.register_fn("put-face!", |s: isize, t: isize, name: SteelVal| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let (a, b) = (pos(ed, ctx.buf, s)?, pos(ed, ctx.buf, t)?);
            let look = look_of(ed, &name)?;
            ed.ext_add_faces(ctx.buf, vec![(a.min(b)..a.max(b), look)]);
            Ok(())
        })
    });
    // 範囲に重なる色を外す
    e.register_fn("remove-faces!", |s: isize, t: isize| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let (a, b) = (pos(ed, ctx.buf, s)?, pos(ed, ctx.buf, t)?);
            let (a, b) = (a.min(b), a.max(b));
            let e = ed.bufs.get_mut(&ctx.buf).expect("確かめた");
            if let Some(fs) = &mut e.ext_faces {
                let buf = &mut e.buf;
                fs.items.retain(|(s, t, ..)| {
                    let keep = buf.anchor(fs.set, *s) >= b || buf.anchor(fs.set, *t) <= a;
                    if !keep {
                        buf.remove_anchor(fs.set, *s);
                        buf.remove_anchor(fs.set, *t);
                    }
                    keep
                });
            }
            Ok(())
        })
    });
    e.register_fn("clear-faces!", || {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let e = ed.bufs.get_mut(&ctx.buf).expect("確かめた");
            if let Some(fs) = e.ext_faces.take() {
                e.buf.remove_anchor_set(fs.set);
            }
            Ok(())
        })
    });
}

// ---------------------------------------------------------------------------
// モードライン（`set-mode-line!`）と色（`define-face!`）
// ---------------------------------------------------------------------------

/// モードラインに出す要素（いまの組み込みのモードラインが出しているもの）。`mode-line-element` で読む
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct ModeLineInfo {
    /// `--`、`**`（変更あり）、`%%`（読み取り専用）、`%*`
    pub state: &'static str,
    pub modified: bool,
    pub read_only: bool,
    pub buffer_name: String,
    /// 外部の変更と衝突、など（括弧を除いたもの）
    pub flags: Option<String>,
    /// All / Top / Bot / NN%
    pub position: String,
    /// 1 から
    pub line: usize,
    pub column: usize,
    /// 文字コードと改行コード（UTF-8 LF）
    pub coding: Option<String>,
    /// 言語かモードの名前（Rust、Calendar）
    pub mode: Option<String>,
    /// 重ねているモードの表示名（空白でつないだもの）
    pub minor_modes: Option<String>,
    /// ポイントのある関数や見出しの名前（`display.mode_line_function` が無効なら None）
    pub function: Option<String>,
    /// LSP の表示（rust-analyzer E1 W2 など。括弧を除いたもの）と、サーバーの名前、エラーと警告の数
    pub lsp: Option<String>,
    pub lsp_name: Option<String>,
    pub errors: Option<usize>,
    pub warnings: Option<usize>,
    /// 差分を重ねる表示（差分: HEAD）
    pub overlay: Option<String>,
    /// シェル（Shell:run）
    pub shell: Option<String>,
    /// git のブランチと、HEAD から加えた、変えた、消した行の数（git の外なら None）
    pub git: Option<(String, usize, usize, usize)>,
    /// プロジェクトの名前（ルートのフォルダの名前。プロジェクトの外なら None）
    pub project: Option<String>,
    /// ファイルの場所（プロジェクトの名前、フォルダ、ファイルの名前。ファイルのバッファでなければ None）
    pub place: Option<Vec<String>>,
    /// マルチカーソルの数（1 つなら None）
    pub cursors: Option<usize>,
    /// 時刻（`display.mode_line_time` の書式。出さない設定なら None）
    pub time: Option<String>,
    /// 選んでいるウィンドウか
    pub active: bool,
    /// モードラインの幅（桁）
    pub width: usize,
    /// 組み込みのモードライン（そのまま出すときの文字列。右の `-` の埋めは除く）
    pub default: String,
    /// 組み込みのモードラインの部品を押したときのコマンド（`default` のバイトの範囲と、コマンドの名前）
    pub clicks: Vec<(std::ops::Range<usize>, &'static str)>,
}

/// 作ったモードラインかヘッダーライン
#[derive(Clone, Debug)]
pub(super) struct BuiltLine {
    pub row: Row,
    /// 押したときのコマンド（桁の範囲と、コマンドの名前）
    pub clicks: Vec<(std::ops::Range<usize>, String)>,
}

pub(super) const ML_ELEMENTS: &str = "state, modified?, read-only?, buffer-name, flags, position, line, column, coding, mode, minor-modes, function, lsp, lsp-name, errors, warnings, overlay, shell, git-branch, git-added, git-changed, git-removed, project, path, cursors, time, active?, width, default";

impl ModeLineInfo {
    fn get(&self, name: &str) -> Result<SteelVal, String> {
        let s = |v: &Option<String>| v.clone().map_or(SteelVal::BoolV(false), |s| SteelVal::StringV(s.into()));
        let n = |v: Option<usize>| v.map_or(SteelVal::BoolV(false), |n| SteelVal::IntV(n as isize));
        Ok(match name {
            "state" => SteelVal::StringV(self.state.into()),
            "modified?" | "modified" => SteelVal::BoolV(self.modified),
            "read-only?" | "read-only" => SteelVal::BoolV(self.read_only),
            "buffer-name" => SteelVal::StringV(self.buffer_name.clone().into()),
            "flags" => s(&self.flags),
            "position" => SteelVal::StringV(self.position.clone().into()),
            "line" => SteelVal::IntV(self.line as isize),
            "column" => SteelVal::IntV(self.column as isize),
            "coding" => s(&self.coding),
            "mode" => s(&self.mode),
            "minor-modes" => s(&self.minor_modes),
            "function" => s(&self.function),
            "lsp" => s(&self.lsp),
            "lsp-name" => s(&self.lsp_name),
            "errors" => n(self.errors),
            "warnings" => n(self.warnings),
            "overlay" => s(&self.overlay),
            "shell" => s(&self.shell),
            "git-branch" => s(&self.git.as_ref().map(|g| g.0.clone())),
            "git-added" => n(self.git.as_ref().map(|g| g.1)),
            "git-changed" => n(self.git.as_ref().map(|g| g.2)),
            "git-removed" => n(self.git.as_ref().map(|g| g.3)),
            "project" => s(&self.project),
            "path" => match &self.place {
                Some(p) => SteelVal::ListV(p.iter().map(|s| SteelVal::StringV(s.as_str().into())).collect()),
                None => SteelVal::BoolV(false),
            },
            "cursors" => n(self.cursors),
            "time" => s(&self.time),
            "active?" | "active" => SteelVal::BoolV(self.active),
            "width" => SteelVal::IntV(self.width as isize),
            "default" => SteelVal::StringV(self.default.clone().into()),
            _ => return Err(tr!("The mode line has no element named {name} ({names})", name, names = ML_ELEMENTS)),
        })
    }
}

/// 色の表記（"#rrggbb"、"0"〜"255"、0〜255 の数、テーマの項目の名前、#f）。`bg` は、背景の色か
fn color_of(v: &SteelVal, bg: bool) -> Result<Option<Rgb>, String> {
    if let Some(c) = name_of(v).and_then(|n| crate::theme::item_color(&n, bg)) {
        return Ok(Some(c));
    }
    match v {
        SteelVal::BoolV(false) => Ok(None),
        SteelVal::IntV(n) if (0..=255).contains(n) => Ok(Some(Rgb::Index(*n as u8))),
        SteelVal::StringV(s) => Rgb::parse(s).map(Some).ok_or_else(|| {
            tr!("{value} is not a color (\"#rrggbb\", 0 to 255, or an item of the theme such as keyword)", value = s)
        }),
        v => Err(tr!(
            "{value} is not a color (\"#rrggbb\", 0 to 255, an item of the theme such as 'keyword, or #f for none)",
            value = v
        )),
    }
}

/// 部品の色（名前か、その場で決めた色）
enum FaceRef {
    Named(String),
    Inline(Attr),
}

/// モードラインの部品
enum Seg {
    Text(String, Option<FaceRef>),
    /// ここから次の `Click` まで、押したときのコマンド（None なら無し）
    Click(Option<String>),
    /// 残りの幅を埋める（埋める文字、色）
    Fill(String, Option<FaceRef>),
}

/// 飾りの名前
fn attr_flag(v: &SteelVal) -> Result<u8, String> {
    Ok(match name_of(v).as_deref() {
        Some("bold") => attr::BOLD,
        Some("italic") => attr::ITALIC,
        Some("underline") => attr::UNDERLINE,
        Some("reverse") => attr::REVERSE,
        _ => return Err(tr!("There is no attribute named {name} (bold, italic, underline, reverse)", name = v)),
    })
}

/// 部品の色。'名前 か (face 文字の色 背景 飾り…)（色は "#rrggbb"、0〜255、#f）
fn face_ref(v: &SteelVal) -> Result<FaceRef, String> {
    match v {
        SteelVal::SymbolV(n) => Ok(FaceRef::Named(n.to_string())),
        SteelVal::ListV(l) => {
            let items: Vec<&SteelVal> = l.iter().collect();
            match items.as_slice() {
                [SteelVal::SymbolV(k), rest @ ..] if k.as_str() == "face" => {
                    let mut a = Attr::default();
                    for (i, x) in rest.iter().enumerate() {
                        match i {
                            0 => a.fg = color_of(x, false)?,
                            1 => a.bg = color_of(x, true)?,
                            _ => a.flags |= attr_flag(x)?,
                        }
                    }
                    Ok(FaceRef::Inline(a))
                }
                _ => Err(tr!("{value} is not a color ('name, or (face foreground background attribute…))", value = v)),
            }
        }
        v => Err(tr!("{value} is not a color ('name, or (face foreground background attribute…))", value = v)),
    }
}

/// (face …) の形か
fn is_inline_face(v: &SteelVal) -> bool {
    matches!(v, SteelVal::ListV(l) if matches!(l.iter().next(), Some(SteelVal::SymbolV(k)) if k.as_str() == "face"))
}

/// 関数の返したリストを部品にする。文字列、(文字列 '色)、'fill、('fill "─" '色)、#f や '()（何も出さない）、
/// (click "コマンド" 部品…)（押すとコマンドを動かす）、部品のリスト（入れ子にできる）
fn segments(v: &SteelVal, out: &mut Vec<Seg>, depth: usize) -> Result<(), String> {
    if depth > 16 {
        return Err(tr!("The parts of the mode line are nested too deeply"));
    }
    match v {
        SteelVal::StringV(s) => out.push(Seg::Text(s.to_string(), None)),
        SteelVal::IntV(_) | SteelVal::NumV(_) | SteelVal::CharV(_) => out.push(Seg::Text(display(v), None)),
        SteelVal::SymbolV(s) if s.as_str() == "fill" => out.push(Seg::Fill(" ".into(), None)),
        SteelVal::BoolV(false) | SteelVal::Void => {}
        SteelVal::ListV(l) => {
            let items: Vec<&SteelVal> = l.iter().collect();
            match items.as_slice() {
                [SteelVal::StringV(t), f @ SteelVal::SymbolV(_)] => {
                    out.push(Seg::Text(t.to_string(), Some(face_ref(f)?)))
                }
                [SteelVal::StringV(t), f] if is_inline_face(f) => {
                    out.push(Seg::Text(t.to_string(), Some(face_ref(f)?)))
                }
                [SteelVal::SymbolV(k), command, rest @ ..] if k.as_str() == "click" => {
                    let name = name_of(command).ok_or_else(|| {
                        tr!("Write a clickable part as (click \"command\" part…): {value}", value = v)
                    })?;
                    // 入れ子なら、内側のコマンドにして、終わったら外側のものに戻す
                    let outer =
                        out.iter().rev().find_map(|s| if let Seg::Click(c) = s { Some(c.clone()) } else { None });
                    out.push(Seg::Click(Some(name)));
                    for x in rest {
                        segments(x, out, depth + 1)?;
                    }
                    out.push(Seg::Click(outer.flatten()));
                }
                [SteelVal::SymbolV(k), rest @ ..] if k.as_str() == "fill" => {
                    let mut ch = " ".to_string();
                    let mut face = None;
                    for r in rest {
                        match r {
                            SteelVal::StringV(c) if !c.is_empty() => ch = c.to_string(),
                            f if matches!(f, SteelVal::SymbolV(_)) || is_inline_face(f) => face = Some(face_ref(f)?),
                            v => {
                                return Err(tr!(
                                    "Unknown {value} in fill (write it like ('fill \"─\" 'color))",
                                    value = v
                                ));
                            }
                        }
                    }
                    out.push(Seg::Fill(ch, face));
                }
                _ => {
                    for x in items {
                        segments(x, out, depth + 1)?;
                    }
                }
            }
        }
        v => {
            return Err(tr!(
                "{value} cannot be a part of the mode line (a string, (string 'color), 'fill, or a list)",
                value = v
            ));
        }
    }
    Ok(())
}

/// 色を重ねる（上の色で決めたものが勝ち、飾りは足す）
fn merge(base: Option<Attr>, top: Option<Attr>) -> Option<Attr> {
    match (base, top) {
        (b, None) => b,
        (None, t) => t,
        (Some(b), Some(t)) => Some(Attr { fg: t.fg.or(b.fg), bg: t.bg.or(b.bg), flags: b.flags | t.flags }),
    }
}

/// ウィンドウの上下の行
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LineKind {
    Mode,
    Header,
}

/// 同じなら、作った行をそのまま使えるもの
#[derive(Debug, PartialEq)]
struct LineKey {
    kind: LineKind,
    view: u32,
    buf: u32,
    version: u64,
    point: usize,
    era: u64,
    cjk: bool,
    info: ModeLineInfo,
}

/// 覚えておく行の数（ウィンドウの数の、モードラインとヘッダーラインより多ければよい）
const LINE_CACHE: usize = 32;

impl Ext {
    pub(super) fn has_header_line(&self, buf: u32) -> bool {
        self.header_line.is_some() || self.headers.contains_key(&buf)
    }
}

impl Editor {
    /// 候補の注記（`set-annotation-function!`）。見えている候補のぶんだけ呼ぶ。関数がエラーになったら外す。
    /// 返すのは、ミニバッファの候補の `scroll` から `rows` 行ぶん（§5-1）
    pub(super) fn ext_annotations(&mut self, id: u32, rows: usize) -> Option<Vec<String>> {
        // Steel を使っている間（描くのがコマンドの中なら）は、組み込みの注記のまま
        self.ext.engine.as_ref()?;
        if self.ext.mini.annotate.is_empty() {
            return None;
        }
        let (cat, names) = {
            let m = self.views.get(&id)?.mini.as_ref()?;
            let super::minibuf::Kind::Read(r) = &m.kind else { return None };
            let c = m.comp.as_ref()?;
            let last = (c.scroll + rows).min(c.shown.len());
            (r.category().to_string(), (c.scroll..last).map(|i| c.cand(i).text.clone()).collect::<Vec<_>>())
        };
        let f = self.ext.mini.annotate.get(&cat)?.clone();
        self.ext.pure = true;
        let r = self.ext_run_in(Some(id), None, move |e| {
            names
                .into_iter()
                .map(|n| e.call_function_with_args(f.clone(), vec![SteelVal::StringV(n.into())]))
                .collect::<Result<Vec<_>, _>>()
        });
        self.ext.pure = false;
        match r {
            Ok(vs) => Some(
                vs.iter()
                    .map(|v| if matches!(v, SteelVal::BoolV(false)) { String::new() } else { display(v) })
                    .collect(),
            ),
            Err(e) => {
                self.ext.mini.annotate.remove(&cat);
                if e.full != e.short {
                    self.log_message(&e.full);
                }
                let msg = tr!(
                    "Error in the annotation function (the annotations of {category} were removed): {error}",
                    category = cat,
                    error = e.short
                );
                log!("{msg}");
                self.log_message(&msg);
                self.echo_all(msg);
                None
            }
        }
    }

    /// 拡張のモードラインとヘッダーラインを、次に描くときに作り直す
    pub(super) fn ext_lines_changed(&mut self) {
        self.ext.line_era += 1;
    }

    /// 拡張のモードラインを作る（`set-mode-line!` が無いか、Engine が使えなければ None で、組み込みのもの）。
    /// 関数がエラーになったら、知らせて組み込みのものに戻す
    pub(super) fn ext_mode_line(
        &mut self,
        id: u32,
        info: ModeLineInfo,
        m: super::render::Metrics,
    ) -> Option<BuiltLine> {
        let f = self.ext.mode_line.clone()?;
        self.ext_line(id, LineKind::Mode, f, info, m)
    }

    /// ヘッダーラインを作る（バッファごとのものが先。関数が何も返さなければ None で、出さない）
    pub(super) fn ext_header_line(
        &mut self,
        id: u32,
        info: ModeLineInfo,
        m: super::render::Metrics,
    ) -> Option<BuiltLine> {
        let own = self.ext.headers.get(&self.views[&id].buf);
        let f = own.or(self.ext.header_line.as_ref())?.clone();
        self.ext_line(id, LineKind::Header, f, info, m)
    }

    fn ext_line(
        &mut self,
        id: u32,
        kind: LineKind,
        f: SteelVal,
        info: ModeLineInfo,
        m: super::render::Metrics,
    ) -> Option<BuiltLine> {
        // コマンドの中から描くことは無いが、Engine を使っている間は組み込みのもの
        self.ext.engine.as_ref()?;
        let e = self.cur(id);
        let key = LineKey {
            kind,
            view: id,
            buf: e.id,
            version: e.buf.version(),
            point: self.point(id),
            era: self.ext.line_era,
            cjk: m.cjk,
            info,
        };
        if let Some(i) = self.ext.lines.iter().position(|(k, _)| *k == key) {
            let hit = self.ext.lines.remove(i);
            let row = hit.1.clone();
            self.ext.lines.push(hit);
            return row;
        }
        let (width, active, buf) = (key.info.width, key.info.active, key.buf);
        let r = if is_function(&f) {
            self.ext.ml = Some(key.info.clone());
            self.ext.pure = true;
            let r = self.ext_run_in(Some(id), Some(buf), move |e| e.call_function_with_args(f, Vec::new()));
            self.ext.ml = None;
            self.ext.pure = false;
            r
        } else {
            Ok(f)
        };
        let built = match r {
            Ok(v) => {
                let mut segs = Vec::new();
                segments(&v, &mut segs, 0).and_then(|()| match kind {
                    LineKind::Header if segs.is_empty() => Ok(None),
                    _ => self.ext_layout_mode_line(&segs, width, active, m, kind).map(Some),
                })
            }
            Err(e) => {
                if e.full != e.short {
                    self.log_message(&e.full);
                }
                Err(e.short)
            }
        };
        match built {
            Ok(row) => {
                if self.ext.lines.len() >= LINE_CACHE {
                    self.ext.lines.remove(0);
                }
                self.ext.lines.push((key, row.clone()));
                row
            }
            Err(msg) => {
                let msg = match kind {
                    LineKind::Mode => {
                        self.ext.mode_line = None;
                        tr!("Error in the mode line function (back to the built-in mode line): {error}", error = msg)
                    }
                    LineKind::Header => {
                        if self.ext.headers.remove(&buf).is_none() {
                            self.ext.header_line = None;
                        }
                        tr!("Error in the header line (it was removed): {error}", error = msg)
                    }
                };
                log!("{msg}");
                self.log_message(&msg);
                self.echo_all(msg);
                None
            }
        }
    }

    fn ext_layout_mode_line(
        &self,
        segs: &[Seg],
        width: usize,
        active: bool,
        m: super::render::Metrics,
        kind: LineKind,
    ) -> Result<BuiltLine, String> {
        use super::render::{clip, width_of};
        let (base_name, base_style) = match (kind, active) {
            (LineKind::Header, _) => ("header-line", style::MODE_LINE_INACTIVE),
            (LineKind::Mode, true) => ("mode-line", style::MODE_LINE),
            (LineKind::Mode, false) => ("mode-line-inactive", style::MODE_LINE_INACTIVE),
        };
        let base = self.ext.ui_faces.get(base_name).copied();
        let face_attr = |f: &Option<FaceRef>| -> Result<Option<Attr>, String> {
            match f {
                None => Ok(base),
                Some(FaceRef::Inline(a)) => Ok(merge(base, Some(*a))),
                Some(FaceRef::Named(n)) => match self.ext.ui_faces.get(n.as_str()) {
                    Some(a) => Ok(merge(base, Some(*a))),
                    None => Err(tr!("There is no color named {name} (make it with define-face!)", name = n)),
                },
            }
        };
        // 埋める幅（fill が無ければ、右を空白で埋める）
        let fixed: usize = segs.iter().map(|s| if let Seg::Text(t, _) = s { width_of(t, m) } else { 0 }).sum();
        let fills = segs.iter().filter(|s| matches!(s, Seg::Fill(..))).count();
        let free = width.saturating_sub(fixed);
        let mut row: Row = Vec::new();
        let mut used = 0;
        let push = |text: String, a: Option<Attr>, row: &mut Row, used: &mut usize| {
            let room = width.saturating_sub(*used);
            if room == 0 || text.is_empty() {
                return;
            }
            let text = if width_of(&text, m) > room { clip(&text, room, m) } else { text };
            *used += width_of(&text, m);
            match row.last_mut() {
                Some(s) if s.attr == a => s.text.push_str(&text),
                _ => row.push(Span { attr: a, ..Span::new(text, base_style) }),
            }
        };
        let mut nth_fill = 0;
        let mut clicks = Vec::new();
        let mut open: Option<(usize, String)> = None;
        for s in segs {
            match s {
                Seg::Click(c) => {
                    if let Some((from, name)) = open.take().filter(|(from, _)| *from < used) {
                        clicks.push((from..used, name));
                    }
                    open = c.clone().map(|c| (used, c));
                }
                Seg::Text(t, f) => push(t.clone(), face_attr(f)?, &mut row, &mut used),
                Seg::Fill(ch, f) => {
                    // 余りは前の fill に回す
                    let n = free / fills + usize::from(nth_fill < free % fills);
                    nth_fill += 1;
                    let cw = width_of(ch, m).max(1);
                    let text = ch.repeat(n / cw) + &" ".repeat(n % cw);
                    push(text, face_attr(f)?, &mut row, &mut used);
                }
            }
        }
        if used < width {
            push(" ".repeat(width - used), base, &mut row, &mut used);
        }
        Ok(BuiltLine { row, clicks })
    }
}

fn install_mode_line(e: &mut Engine) {
    e.register_fn("define-face!", |name: SteelVal, fg: SteelVal, bg: SteelVal, flags: Vec<SteelVal>| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let n = name_of(&name).ok_or_else(|| tr!("The name of a color must be a symbol or a string"))?;
            let mut a = Attr { fg: color_of(&fg, false)?, bg: color_of(&bg, true)?, flags: 0 };
            for f in &flags {
                a.flags |= attr_flag(f)?;
            }
            ed.ext.ui_faces.insert(n, a);
            Ok(())
        })
    });
    e.register_fn("set-mode-line!", |f: SteelVal| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            ed.ext.mode_line = match f {
                SteelVal::BoolV(false) => None,
                f if is_function(&f) => Some(f),
                _ => return Err(tr!("The argument of set-mode-line! must be a function without arguments, or #f (back to the built-in mode line)")),
            };
            Ok(())
        })
    });
    e.register_fn("set-header-line!", |f: SteelVal| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            ed.ext.header_line = match f {
                SteelVal::BoolV(false) => None,
                f if is_function(&f) => Some(f),
                _ => {
                    return Err(tr!(
                        "The argument of set-header-line! must be a function without arguments, or #f (no header line)"
                    ));
                }
            };
            Ok(())
        })
    });
    // そのバッファだけのヘッダーライン。関数か、部品のリスト（#f なら、set-header-line! のものに戻す）
    e.register_fn("set-buffer-header-line!", |b: BufRef, v: SteelVal| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let b = ed.ext_buffer(b)?;
            match v {
                SteelVal::BoolV(false) => ed.ext.headers.remove(&b),
                v => ed.ext.headers.insert(b, v),
            };
            Ok(())
        })
    });
    // 要素に出ないもの（外の状態など）が変わったとき、モードラインとヘッダーラインを作り直す（emacs と同じ名前）
    e.register_fn("force-mode-line-update!", || {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            ed.ext_lines_changed();
            Ok(())
        })
    });
    e.register_fn("mode-line-element", |name: SteelVal| {
        with_ed(|ed, _| {
            let n = name_of(&name).ok_or_else(|| tr!("The name of an element must be a symbol or a string"))?;
            ed.ext
                .ml
                .as_ref()
                .ok_or_else(|| tr!("mode-line-element is available only in the function for the mode line"))?
                .get(&n)
        })
    });
}

/// 検索（migemo）と、行で問い合わせるプロセス
fn install_search(e: &mut Engine) {
    e.register_fn("set-isearch-migemo-function!", |f: SteelVal| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            ed.ext.migemo = match f {
                SteelVal::BoolV(false) => None,
                f if is_function(&f) => Some(f),
                _ => {
                    return Err(
                        tr!("The argument of set-isearch-migemo-function! must be a function that takes a string and returns a regular expression (or #f), or #f"),
                    );
                }
            };
            Ok(())
        })
    });
    // 正規表現の中で、そのままの文字として探す形にする
    e.register_fn("regex-quote", |s: String| regex::escape(&s));
    // PATH から実行ファイルを探す（Windows では PATHEXT の拡張子も試す）。無ければ #f
    e.register_fn("executable-find", |name: String| {
        crate::lsp::which(&name).map_or(SteelVal::BoolV(false), |p| SteelVal::StringV(p.display().to_string().into()))
    });
    // プロセスを動かしたままにして、行で問い合わせる（モードラインや migemo の関数の中でも使える）
    e.register_fn("pipe-process-open", |argv: Vec<String>| {
        with_ed(|ed, ctx| {
            if argv.is_empty() {
                return Err(tr!("The argument of pipe-process-open must be a list of the program and its arguments"));
            }
            let dir = match ctx.view {
                Some(v) if ed.views.contains_key(&v) => ed.default_directory(v),
                _ => ed.default_dir.clone(),
            };
            let p = super::pipe::Pipe::open(&argv, &dir, ed.ext.era)?;
            ed.ext.next_pipe += 1;
            let n = ed.ext.next_pipe;
            ed.ext.pipes.insert(n, p);
            Ok(n as isize)
        })
    });
    e.register_fn("pipe-process-query*", |n: isize, line: String, ms: isize| {
        with_ed(|ed, _| {
            let p = ed
                .ext
                .pipes
                .get_mut(&(n.max(0) as u64))
                .ok_or_else(|| tr!("The process does not exist (closed or finished)"))?;
            match p.query(&line, Duration::from_millis(ms.clamp(1, 60_000) as u64)) {
                Ok(Some(s)) => Ok(SteelVal::StringV(s.into())),
                Ok(None) => Ok(SteelVal::BoolV(false)),
                Err(e) => {
                    ed.ext.pipes.remove(&(n as u64));
                    Err(e)
                }
            }
        })
    });
    e.register_fn("pipe-process-live?", |n: isize| {
        with_ed(|ed, _| Ok(ed.ext.pipes.get_mut(&(n.max(0) as u64)).is_some_and(|p| p.live())))
    });
    e.register_fn("pipe-process-close!", |n: isize| {
        with_ed(|ed, _| {
            ed.ext.pipes.remove(&(n.max(0) as u64));
            Ok(())
        })
    });
}

/// ファイラーの出し方（§5-8）と、クライアントの端末（§5-5）
fn install_filer(e: &mut Engine) {
    e.register_fn("set-filer-launcher!", |f: SteelVal| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            ed.ext.filer_launcher = match f {
                SteelVal::BoolV(false) => None,
                f if is_function(&f) => Some(f),
                _ => {
                    return Err(
                        tr!("The argument of set-filer-launcher! must be a function that takes (program start chooser dir), or #f (gives the terminal to the file manager)"),
                    );
                }
            };
            Ok(())
        })
    });
    e.register_fn("filer-run*", |command: Vec<String>, cancel: SteelVal| filer_run(command, Wait::Exit, cancel));
    e.register_fn("filer-run-pane*", |command: Vec<String>, cancel: SteelVal| filer_run(command, Wait::Pane, cancel));
    // ファイラーに足す環境変数（((名前 値) …)。yazi の中の C-g で閉じるための YAZI_CONFIG_HOME など）
    e.register_fn("filer-env", || {
        with_ed(|ed, _| Ok(ed.filer_env.iter().map(|(k, v)| vec![k.clone(), v.clone()]).collect::<Vec<_>>()))
    });
    // コマンドを、ファイラーに足す環境変数を付けて動かす形にする（syake exec-env 名前=値 … -- コマンド。
    // 環境変数を渡す手段の無い端末（WezTerm の split-pane など）のため。足すものが無ければ、そのまま）
    e.register_fn("filer-wrap-env", |command: Vec<String>| {
        with_ed(|ed, _| {
            if ed.filer_env.is_empty() {
                return Ok(command);
            }
            let exe =
                std::env::current_exe().map_err(|e| tr!("Cannot find the syake executable: {error}", error = e))?;
            let mut out = vec![exe.display().to_string(), "exec-env".into()];
            out.extend(ed.filer_env.iter().map(|(k, v)| format!("{k}={v}")));
            out.push("--".into());
            out.extend(command);
            Ok(out)
        })
    });
    e.register_fn("term-kind", || {
        with_ed(|ed, ctx| {
            let Some(id) = ctx.view.filter(|v| ed.views.contains_key(v)) else {
                return Ok(SteelVal::BoolV(false));
            };
            Ok(match detect::candidates(&ed.term_env(id)).first() {
                Some(c) => SteelVal::StringV(c.kind.id().into()),
                None => SteelVal::BoolV(false),
            })
        })
    });
    e.register_fn("term-pane", || {
        with_ed(|ed, ctx| {
            let Some(id) = ctx.view.filter(|v| ed.views.contains_key(v)) else {
                return Ok(SteelVal::BoolV(false));
            };
            Ok(match detect::candidates(&ed.term_env(id)).first() {
                Some(c) => SteelVal::StringV(c.pane.clone().into()),
                None => SteelVal::BoolV(false),
            })
        })
    });
    e.register_fn("term-env", |name: String| {
        with_ed(|ed, ctx| {
            let Some(id) = ctx.view.filter(|v| ed.views.contains_key(v)) else {
                return Ok(SteelVal::BoolV(false));
            };
            Ok(match ed.term_env(id).get(&name).filter(|v| !v.is_empty()) {
                Some(v) => SteelVal::StringV(v.clone().into()),
                None => SteelVal::BoolV(false),
            })
        })
    });
    e.register_fn("shell-quote", |text: String| syake_term::sh_quote(&text));
    // JSON の文字列にする（`rex api call` に渡す JSON を組み立てるため。Windows のパスの `\` も囲める）
    e.register_fn("json-quote", |text: String| serde_json::Value::String(text).to_string());
}

/// `filer-run` / `filer-run-pane`（ファイラーの出し方を決める関数の中でだけ使える）。`cancel` は C-g で閉じる
/// コマンド（プログラムと引数のリスト）か #f
fn filer_run(command: Vec<String>, wait: Wait, cancel: SteelVal) -> Result<(), SteelErr> {
    let cancel = match cancel {
        SteelVal::BoolV(false) => None,
        SteelVal::ListV(l) => Some(
            l.iter()
                .map(|v| match v {
                    SteelVal::StringV(s) => Ok(s.to_string()),
                    _ => Err(err(tr!(
                        "The second argument of filer-run (the command to close it) must be a list of strings, or #f"
                    ))),
                })
                .collect::<Result<Vec<_>, _>>()?,
        )
        .filter(|c| !c.is_empty()),
        _ => {
            return Err(err(tr!(
                "The second argument of filer-run (the command to close it) must be a list of strings, or #f"
            )));
        }
    };
    with_ed(|ed, _| {
        if !ed.ext.in_filer_launcher {
            return Err(tr!("filer-run is available only in the function given to set-filer-launcher!"));
        }
        if command.is_empty() {
            return Err(tr!(
                "Give filer-run a list of the program and its arguments (such as '(\"yazi\" \"--chooser-file\" f))"
            ));
        }
        ed.ext.filer_launch = Some(super::filer::FilerLaunch { command, wait, cancel });
        Ok(())
    })
}

impl Editor {
    /// インクリメンタルサーチの文字列を、migemo の関数で正規表現にする（#f なら None で、文字列のまま探す）。
    /// 関数が無ければ、同梱の syake/migemo を読んでから呼ぶ
    pub(super) fn ext_migemo(&mut self, id: u32, pat: &str) -> Result<Option<String>, String> {
        if !self.ext.ready || self.ext.engine.is_none() {
            return Ok(None);
        }
        if self.ext.migemo.is_none() {
            self.ext_require(Some(id), MIGEMO_MODULE).map_err(|e| {
                if e.full != e.short {
                    self.log_message(&e.full);
                }
                e.short
            })?;
        }
        let f = self
            .ext
            .migemo
            .clone()
            .ok_or_else(|| tr!("{module} did not register a migemo function", module = MIGEMO_MODULE))?;
        let arg = SteelVal::StringV(pat.into());
        self.ext.pure = true;
        let r = self.ext_run_in(Some(id), None, move |e| e.call_function_with_args(f, vec![arg]));
        self.ext.pure = false;
        match r {
            Ok(SteelVal::StringV(s)) => Ok(Some(s.to_string())),
            Ok(SteelVal::BoolV(false)) => Ok(None),
            Ok(v) => Err(tr!("The migemo function returned neither a string nor #f: {value}", value = display(&v))),
            Err(e) => {
                if e.full != e.short {
                    self.log_message(&e.full);
                }
                Err(e.short)
            }
        }
    }

    /// ファイラーの出し方を決める関数（`set-filer-launcher!`。無ければ端末を明け渡す）
    pub(super) fn ext_filer_launcher(&self) -> Option<&SteelVal> {
        self.ext.engine.as_ref()?;
        self.ext.filer_launcher.as_ref()
    }

    /// その関数を呼び、`filer-run` で頼まれた起動を返す（何も頼まなければ None）
    pub(super) fn ext_filer_launch(
        &mut self,
        id: u32,
        program: &str,
        start: &Path,
        chooser: &Path,
        dir: &Path,
    ) -> Option<super::filer::FilerLaunch> {
        let f = self.ext.filer_launcher.clone()?;
        let args = vec![
            SteelVal::StringV(program.into()),
            SteelVal::StringV(start.display().to_string().into()),
            SteelVal::StringV(chooser.display().to_string().into()),
            SteelVal::StringV(dir.display().to_string().into()),
        ];
        self.ext.filer_launch = None;
        self.ext.in_filer_launcher = true;
        let r = self.ext_run_in(Some(id), None, move |e| e.call_function_with_args(f, args).map(|_| ()));
        self.ext.in_filer_launcher = false;
        if let Err(e) = r {
            if e.full != e.short {
                self.log_message(&e.full);
            }
            self.echo(
                id,
                tr!(
                    "Error in the function that shows the file manager (the terminal is given to it): {error}",
                    error = e.short
                ),
            );
        }
        self.ext.filer_launch.take()
    }
}

/// 文字列の base64（標準の表、`=` で埋める）
fn base64(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= c.len() {
                out.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// XML の要素を `(名前 ((属性 値) ...) 子 ...)` にする（名前は名前空間の接頭辞を除いたもの。文字は文字列、
/// CDATA も文字列。コメントと処理命令は除く）
fn xml_value(n: roxmltree::Node) -> SteelVal {
    let attrs: Vec<SteelVal> = n
        .attributes()
        .map(|a| SteelVal::ListV(vec![SteelVal::StringV(a.name().into()), SteelVal::StringV(a.value().into())].into()))
        .collect();
    let mut items = vec![SteelVal::StringV(n.tag_name().name().into()), SteelVal::ListV(attrs.into())];
    for c in n.children() {
        if c.is_element() {
            items.push(xml_value(c));
        } else if c.is_text()
            && let Some(t) = c.text()
        {
            items.push(SteelVal::StringV(t.into()));
        }
    }
    SteelVal::ListV(items.into())
}

/// ヘッダーの並び（`(("名前" . "値") ...)` か `(("名前" "値") ...)`）
fn string_pairs(v: &SteelVal, what: &str) -> Result<Vec<(String, String)>, String> {
    let bad = || tr!("{what} must be written like ((\"name\" . \"value\") ...)", what);
    let SteelVal::ListV(l) = v else {
        return if matches!(v, SteelVal::BoolV(false)) { Ok(Vec::new()) } else { Err(bad()) };
    };
    let s = |v: &SteelVal| match v {
        SteelVal::StringV(s) => Ok(s.to_string()),
        _ => Err(bad()),
    };
    l.iter()
        .map(|h| match h {
            SteelVal::Pair(p) => Ok((s(p.car_ref())?, s(p.cdr_ref())?)),
            SteelVal::ListV(x) if x.len() == 2 => {
                let mut it = x.iter();
                Ok((s(it.next().expect("2 つ"))?, s(it.next().expect("2 つ"))?))
            }
            _ => Err(bad()),
        })
        .collect()
}

/// シェルの入力をいじるホスト関数の、ビューの番号（いまのバッファが、そのビューのシェルのとき）
fn comint_view(ed: &Editor, ctx: &Ctx) -> Result<u32, String> {
    let id = ctx.view.ok_or_else(|| tr!("The input of a shell can be changed only in a command"))?;
    if ed.views.get(&id).map(|v| v.buf) != Some(ctx.buf) {
        return Err(tr!("The current buffer is not shown in that window (not available after set-buffer!)"));
    }
    if !ed.bufs.get(&ctx.buf).is_some_and(|e| e.comint.is_some()) {
        return Err(tr!("Not a shell buffer"));
    }
    Ok(id)
}

/// `completing-read` の候補（`"名前"`、`("名前" . "注記")`、`("名前" "注記")`）
fn cands_of(v: &[SteelVal]) -> Result<Vec<(String, String)>, String> {
    let bad = || tr!("The candidates must be strings, or pairs like (\"name\" . \"note\")");
    let s = |v: &SteelVal| match v {
        SteelVal::StringV(s) => Ok(s.to_string()),
        _ => Err(bad()),
    };
    v.iter()
        .map(|c| match c {
            SteelVal::StringV(t) => Ok((t.to_string(), String::new())),
            SteelVal::Pair(p) => Ok((s(p.car_ref())?, s(p.cdr_ref())?)),
            SteelVal::ListV(x) if x.len() == 2 => {
                let mut it = x.iter();
                Ok((s(it.next().expect("2 つ"))?, s(it.next().expect("2 つ"))?))
            }
            _ => Err(bad()),
        })
        .collect()
}

/// 既定値（#f なら無し）
fn text_opt(v: &SteelVal) -> Option<String> {
    match v {
        SteelVal::StringV(s) => Some(s.to_string()),
        _ => None,
    }
}

/// 拡張が使う履歴の名前（空なら `ext`。組み込みの種類と混ざらないように `ext-` を付ける）
fn mini_history(name: &str) -> String {
    if name.is_empty() || name == "ext" { "ext".to_string() } else { format!("ext-{name}") }
}

/// 拡張が使うカテゴリの名前（空なら `ext`）
fn mini_category(name: &str) -> String {
    if name.is_empty() { "ext".to_string() } else { name.to_string() }
}

/// ミニバッファを開く前の確かめ（コマンドの中か、関数か）
fn mini_start(ed: &mut Editor, ctx: &Ctx, who: &str, f: SteelVal) -> Result<(u32, u64), String> {
    writable(ctx)?;
    let id = ctx.view.ok_or_else(|| tr!("The minibuffer is available only in a command"))?;
    if !is_function(&f) {
        return Err(tr!("{name} needs a function", name = who));
    }
    Ok((id, ed.ext_keep_callback(f)))
}

/// いま開いているミニバッファ
fn mini<'a>(ed: &'a Editor, ctx: &Ctx) -> Option<&'a super::minibuf::Mini> {
    ed.views.get(&ctx.view?)?.mini.as_ref()
}

/// いま開いているミニバッファの入力の種類（y / n を尋ねているときは None）
fn mini_read<'a>(ed: &'a Editor, ctx: &Ctx) -> Option<&'a super::minibuf::Read> {
    match &mini(ed, ctx)?.kind {
        super::minibuf::Kind::Read(r) => Some(r),
        super::minibuf::Kind::YesNo(_) => None,
    }
}

/// ミニバッファを変えるホスト関数の、ビューの番号
fn mini_view(ed: &Editor, ctx: &Ctx) -> Result<u32, String> {
    let id = ctx.view.ok_or_else(|| tr!("The minibuffer is available only in a command"))?;
    if mini_read(ed, ctx).is_none() {
        return Err(tr!("The minibuffer is not open (check with minibuffer-active?)"));
    }
    Ok(id)
}

/// 絞り込んだ後の候補（見えている順。多すぎないように上限を付ける）
fn mini_cands(ed: &Editor, ctx: &Ctx) -> Option<Vec<String>> {
    let c = mini(ed, ctx)?.comp.as_ref()?;
    let max = c.max_rows * 10;
    Some((0..c.shown.len().min(max)).map(|i| c.cand(i).text.clone()).collect())
}

impl Editor {
    /// 拡張から見たパス（`~` を展開し、相対パスはビューの既定のディレクトリから）
    fn ext_path(&self, ctx: &Ctx, path: &str) -> PathBuf {
        match ctx.view.filter(|v| self.views.contains_key(v)) {
            Some(v) => self.expand_path(v, path),
            None => {
                let p = match path.strip_prefix('~') {
                    Some(rest) if rest.is_empty() || rest.starts_with(['/', '\\']) => {
                        std::env::home_dir().unwrap_or_default().join(rest.trim_start_matches(['/', '\\']))
                    }
                    _ => PathBuf::from(path),
                };
                if p.is_absolute() { p } else { self.default_dir.join(p) }
            }
        }
    }

    /// バッファのモードの名前（バッファの一覧に出すもの。Rust、Shell、Calendar、Fundamental など）
    pub(super) fn ext_mode_name(&self, b: u32) -> String {
        let e = &self.bufs[&b];
        // そのバッファだけ変えた名前は、モードラインだけに出す（絞り込みの状態などが入るため）
        if let Some(l) = self.ext.buffer_label(e, None) {
            return l.to_string();
        }
        let name = if e.comint.is_some() {
            "Shell"
        } else if e.vterm.is_some() {
            "VTerm"
        } else if e.diff.is_some() {
            "Diff"
        } else if e.log.is_some() {
            "Log"
        } else if e.locs.is_some() {
            "Xref"
        } else if e.preview.is_some() {
            "Preview"
        } else if let Some(c) = &e.csv {
            c.label
        } else {
            "Fundamental"
        };
        name.to_string()
    }
}

/// アイコンの値: (文字 色)。色は "#rrggbb" か番号か #f
fn icon_val(icon: Option<&crate::icons::Icon>) -> SteelVal {
    let Some(i) = icon else { return SteelVal::BoolV(false) };
    let color = match i.color {
        Some(Rgb::Rgb(r, g, b)) => SteelVal::StringV(format!("#{r:02x}{g:02x}{b:02x}").into()),
        Some(Rgb::Index(n)) => SteelVal::IntV(n.into()),
        _ => SteelVal::BoolV(false),
    };
    SteelVal::ListV(vec![SteelVal::StringV(i.glyph.clone().into()), color].into())
}

/// バッファの一覧（同梱の syake/buffer-list）と、HTTP を使う拡張のために足したもの:
/// バッファのモードの名前、保存、変更の印、kill ring、ファイル、base64、HTTP、XML
fn install_more(e: &mut Engine) {
    e.register_fn("buffer-mode-name", |b: BufRef| with_ed(|ed, _| Ok(ed.ext_mode_name(ed.ext_buffer(b)?))));
    e.register_fn("buffer-live?", |b: BufRef| with_ed(|ed, _| Ok(ed.bufs.contains_key(&b.0))));
    // --- キーバインドの一覧（syake/keyhelp。§5-21）
    // バッファで効くキーの割り当て: (キー コマンド 表の名前 効いているか) のリスト。先に引く表から
    e.register_fn("key-bindings", |b: BufRef| {
        with_ed(|ed, _| {
            let b = ed.ext_buffer(b)?;
            let s = |x: String| SteelVal::StringV(x.into());
            let row = |(k, c, m, on)| SteelVal::ListV(vec![s(k), s(c), s(m), SteelVal::BoolV(on)].into());
            Ok(ed.key_bindings(b).into_iter().map(row).collect::<Vec<SteelVal>>())
        })
    });
    // コマンドの説明（組み込みも拡張も。無ければ #f）
    e.register_fn("command-doc", |name: String| {
        with_ed(|ed, _| Ok(Cmd::by_name(&name).map(Cmd::doc).or_else(|| ed.ext_doc(&name))))
    });
    // --- CSV / TSV（syake/csv。§5-22）
    e.register_fn("csv-align?", |b: BufRef| {
        with_ed(|ed, _| Ok(ed.bufs[&ed.ext_buffer(b)?].csv.as_ref().is_some_and(|c| c.align)))
    });
    e.register_fn("csv-header?", |b: BufRef| {
        with_ed(|ed, _| Ok(ed.bufs[&ed.ext_buffer(b)?].csv.as_ref().is_some_and(|c| c.header)))
    });
    e.register_fn("set-csv-align!", |b: BufRef, on: bool| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let b = ed.ext_buffer(b)?;
            ed.set_csv_align(b, on);
            Ok(())
        })
    });
    e.register_fn("set-csv-header!", |b: BufRef, on: bool| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let b = ed.ext_buffer(b)?;
            ed.csv_mut(b).expect("確かめた").header = on;
            Ok(())
        })
    });
    // 区切りの文字（CSV でなければ #f）
    e.register_fn("csv-separator", |b: BufRef| {
        with_ed(|ed, _| {
            let b = ed.ext_buffer(b)?;
            Ok(ed.csv_sep(b).map_or(SteelVal::BoolV(false), |c| SteelVal::StringV(c.to_string().into())))
        })
    });
    e.register_fn("set-csv-separator!", |b: BufRef, sep: SteelVal| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let b = ed.ext_buffer(b)?;
            let sep = match &sep {
                SteelVal::BoolV(false) => None,
                SteelVal::StringV(s) => {
                    let mut cs = s.chars();
                    match (cs.next(), cs.next()) {
                        (Some(c), None) if !matches!(c, '"' | '\n' | '\r') => Some(c),
                        _ => {
                            return Err(tr!(
                                "The delimiter must be one character (not a quotation mark or a newline): {value}",
                                value = format!("{s:?}")
                            ));
                        }
                    }
                }
                _ => return Err(tr!("The delimiter must be a string of one character, or #f")),
            };
            ed.set_csv_separator(b, sep);
            Ok(())
        })
    });
    // いまのバッファの、行（1 から）の項目の (始め 終わり) のリスト
    e.register_fn("csv-fields", |line: isize| {
        with_ed(|ed, ctx| {
            let n = ed.bufs[&ctx.buf].buf.line_count();
            if line < 1 || line as usize > n {
                return Err(tr!("There is no line {line} (1 to {max})", line, max = n));
            }
            let fields = ed.csv_fields(ctx.buf, line as usize - 1);
            Ok(fields.into_iter().map(|r| vec![int(r.start), int(r.end)]).collect::<Vec<Vec<isize>>>())
        })
    });
    // --- アイコン（§5-20）: どれも (文字 色) か、出さないなら #f（色は put-face! に渡せる形。無ければ #f）
    e.register_fn("nerd-font-available?", || {
        with_ed(|ed, ctx| Ok(ctx.view.is_some_and(|id| ed.view_icons(id).is_some())))
    });
    // ファイルの名前から（後ろが / ならフォルダ）
    e.register_fn("file-icon", |name: String| {
        with_ed(|ed, ctx| {
            let icon = ctx
                .view
                .and_then(|id| ed.view_icons(id))
                .and_then(|t| if name.ends_with(['/', '\\']) { t.directory(&name) } else { t.file(&name) });
            Ok(icon_val(icon))
        })
    });
    e.register_fn("buffer-icon", |b: BufRef| {
        with_ed(|ed, ctx| {
            let b = ed.ext_buffer(b)?;
            let icon = ctx.view.and_then(|id| ed.view_icons(id)).and_then(|t| ed.buffer_icon(t, b));
            Ok(icon_val(icon.as_ref()))
        })
    });
    // 端末での表示の幅（全角は 2 桁）
    e.register_fn("string-width", |s: String| unicode_width::UnicodeWidthStr::width(s.as_str()) as isize);
    e.register_fn("save-buffer!", |b: BufRef| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let b = ed.ext_buffer(b)?;
            let id = ctx.view.filter(|v| ed.views.contains_key(v)).ok_or_else(|| tr!("Available only in a command"))?;
            if ed.bufs[&b].file.is_none() {
                return Err(tr!("{name} is not visiting a file", name = ed.bufs[&b].name));
            }
            ed.save_buffer(id, b, false);
            Ok(())
        })
    });
    // 変更の印を外す（emacs の (set-buffer-modified-p nil)。付けることはできない）
    e.register_fn("set-buffer-modified!", |b: BufRef, modified: bool| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let b = ed.ext_buffer(b)?;
            if modified {
                return Err(tr!("set-buffer-modified! can only clear the mark of changes (#f)"));
            }
            ed.bufs.get_mut(&b).expect("確かめた").buf.set_base();
            Ok(())
        })
    });
    // --- シェル（M-x shell。§5-6。根っこは Rust のまま、操作とキーを拡張から）
    e.register_fn("shell-buffer?", |b: BufRef| {
        with_ed(|ed, _| Ok(ed.bufs.get(&b.id()).is_some_and(|e| e.comint.is_some())))
    });
    e.register_fn("comint-running?", |b: BufRef| with_ed(|ed, _| Ok(ed.comint_running(ed.ext_buffer(b)?))));
    e.register_fn("comint-program", |b: BufRef| with_ed(|ed, _| Ok(ed.comint_program(ed.ext_buffer(b)?))));
    e.register_fn("comint-directory", |b: BufRef| {
        with_ed(|ed, _| Ok(ed.comint_dir(ed.ext_buffer(b)?).map(|d| d.display().to_string())))
    });
    // 終わっていれば終了コード（分からなければ #f）。動いていればエラーではなく #f
    e.register_fn("comint-exit-code", |b: BufRef| with_ed(|ed, _| Ok(ed.comint_exit_code(ed.ext_buffer(b)?))));
    // 入力中の文字列（プロンプトの後ろ）。いまのバッファのシェルに効く
    e.register_fn("comint-input", || {
        with_ed(|ed, ctx| {
            let id = comint_view(ed, ctx)?;
            ed.comint_ext_input(id)
        })
    });
    e.register_fn("set-comint-input!", |text: String| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let id = comint_view(ed, ctx)?;
            ed.comint_ext_set_input(id, &text)
        })
    });
    // RET と同じ（入力を送る）
    e.register_fn("comint-send-input", || {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let id = comint_view(ed, ctx)?;
            ed.comint_send_input(id)
        })
    });
    // そのまま書く（改行は付けない）。フックやタイマーの中からも使える
    e.register_fn("comint-send-string", |b: BufRef, text: String| {
        with_ed(|ed, _| ed.comint_ext_send(ed.ext_buffer(b)?, text.as_bytes()))
    });
    // Ctrl-<文字>（C-c C-c の Ctrl-C は (comint-send-control b #\c)）
    e.register_fn("comint-send-control", |b: BufRef, c: char| {
        with_ed(|ed, _| {
            // a〜z は 1〜26。@ [ \ ] ^ _ も（Unix の Ctrl-\ は SIGQUIT）
            let byte = match c.to_ascii_lowercase() {
                c if c.is_ascii_lowercase() => c as u8 - b'a' + 1,
                c @ ('@' | '[' | '\\' | ']' | '^' | '_') => c as u8 - b'@',
                _ => return Err(tr!("{char} cannot be combined with Ctrl (a to z, @ [ \\ ] ^ _)", char = c)),
            };
            ed.comint_ext_send(ed.ext_buffer(b)?, &[byte])
        })
    });
    // 入力の履歴（古い順。M-p / M-n と M-r が使うもの）
    e.register_fn("comint-history", |b: BufRef| with_ed(|ed, _| Ok(ed.comint_history_list(ed.ext_buffer(b)?))));
    // M-x shell と同じ（#t なら新しいシェル）。開いたバッファを返す
    e.register_fn("start-shell!", |new: bool| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let id = ctx.view.ok_or_else(|| tr!("A shell can be opened only in a command"))?;
            ed.shell(id, new)?;
            // いまのバッファもシェルにする（続けて set-comint-input! などを使えるように。switch-to-buffer! と同じ）
            ctx.buf = ed.views[&id].buf;
            Ok(BufRef(ctx.buf))
        })
    });
    // --- 埋め込みの端末（M-x vterm。§5-23）
    // シェルの候補（コマンドの行。先頭が既定のもの。設定の [terminal] の、この OS の分）
    e.register_fn("terminal-shells", || with_ed(|ed, _| Ok(ed.vterm_shells().0)));
    e.register_fn("terminal-buffer?", |b: BufRef| {
        with_ed(|ed, _| Ok(ed.bufs.get(&b.id()).is_some_and(|e| e.vterm.is_some())))
    });
    e.register_fn("terminal-running?", |b: BufRef| with_ed(|ed, _| Ok(ed.vterm_running(ed.ext_buffer(b)?))));
    e.register_fn("terminal-command", |b: BufRef| with_ed(|ed, _| ed.vterm_command_line(ed.ext_buffer(b)?)));
    e.register_fn("terminal-title", |b: BufRef| with_ed(|ed, _| ed.vterm_title(ed.ext_buffer(b)?)));
    e.register_fn("terminal-directory", |b: BufRef| {
        with_ed(|ed, _| Ok(ed.vterm_dir(ed.ext_buffer(b)?).map(|d| d.display().to_string())))
    });
    e.register_fn("terminal-exit-code", |b: BufRef| with_ed(|ed, _| ed.vterm_exit_code(ed.ext_buffer(b)?)));
    // "semi-char"、"char"、"emacs"、"copy"
    e.register_fn("terminal-mode", |b: BufRef| with_ed(|ed, _| ed.vterm_mode_name(ed.ext_buffer(b)?)));
    e.register_fn("set-terminal-mode!", |mode: String| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let id = ctx.view.filter(|v| ed.views.get(v).is_some_and(|v| v.buf == ctx.buf));
            ed.vterm_ext_mode(
                id.ok_or_else(|| tr!("Available only in a command, in a window that shows a terminal buffer"))?,
                &mode,
            )
        })
    });
    // そのまま書く、貼り付ける（ブラケットペースト）、キーを送る（"C-c"、"<up>"、"RET" など）
    e.register_fn("terminal-send-string", |b: BufRef, text: String| {
        with_ed(|ed, _| ed.vterm_ext_send(ed.ext_buffer(b)?, &text, false))
    });
    e.register_fn("terminal-paste", |b: BufRef, text: String| {
        with_ed(|ed, _| ed.vterm_ext_send(ed.ext_buffer(b)?, &text, true))
    });
    e.register_fn("terminal-send-key", |b: BufRef, keys: String| {
        with_ed(|ed, _| ed.vterm_ext_key(ed.ext_buffer(b)?, &keys))
    });
    // (start-terminal! 名前 コマンド ディレクトリか #f 終わったら閉じるか)。コマンドは "zsh -l" か ("zsh" "-l")。
    // 最後は #t / #f / 'default（設定に従う）。いまのウィンドウに出して、バッファを返す
    e.register_fn("start-terminal!", |name: String, command: SteelVal, dir: SteelVal, kill: SteelVal| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let id = ctx.view.ok_or_else(|| tr!("A terminal can be opened only in a command"))?;
            let argv = match &command {
                SteelVal::StringV(s) => crate::vterm::split_command(s),
                SteelVal::ListV(l) => l
                    .iter()
                    .map(|v| match v {
                        SteelVal::StringV(s) => Ok(s.to_string()),
                        _ => Err(tr!("The command must be a string or a list of strings")),
                    })
                    .collect::<Result<_, _>>()?,
                _ => return Err(tr!("The command must be a string or a list of strings")),
            };
            let dir = match &dir {
                SteelVal::StringV(s) => Some(ed.ext_path(ctx, s)),
                _ => None,
            };
            let kill = match kill {
                SteelVal::BoolV(k) => Some(k),
                _ => None,
            };
            ctx.buf = ed.vterm_open(id, &name, &argv, dir, kill)?;
            Ok(BufRef(ctx.buf))
        })
    });
    // kill ring の先頭に入れる（OS と端末のクリップボードにも書く。emacs の kill-new）
    e.register_fn("kill-new", |text: String| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            ed.kill_new(ctx.view.filter(|v| ed.views.contains_key(v)), text);
            Ok(())
        })
    });
    // C-y で貼り付ける文字列（OS のクリップボードのほうが新しければ、それ。無ければ #f）
    e.register_fn("current-kill", || {
        with_ed(|ed, _| {
            ed.clipboard_in();
            Ok(ed.kill_ring.first().cloned())
        })
    });
    // 計算機（同梱の syake/calc）。数は、丸めていない分数の文字列（"7/2"）で渡す
    // 式を計算する。stack は、式の中の $ で使う数のリスト（一番上が先頭）
    e.register_fn("calc-eval", |text: String, stack: Vec<String>, angle: SteelVal| {
        with_ed(|_, ctx| {
            let r = calc_numbers(&stack).and_then(|ns| crate::calc::eval(&text, &ns, calc_angle(&angle)));
            r.map(|n| crate::calc::exact(&n)).map_err(|m| user_err(ctx, m))
        })
    });
    // 名前の決まった演算（"+" や "sqrt"）を行う
    e.register_fn("calc-apply", |op: String, args: Vec<String>, angle: SteelVal| {
        with_ed(|_, ctx| {
            let r = calc_numbers(&args).and_then(|ns| crate::calc::apply(&op, &ns, calc_angle(&angle)));
            r.map(|n| crate::calc::exact(&n)).map_err(|m| user_err(ctx, m))
        })
    });
    // 数を見せる文字列にする（基数、桁数、桁を区切るか、"normal" "fix" "sci" "frac"、fix の桁数）
    e.register_fn(
        "calc-format",
        |n: String,
         radix: usize,
         digits: usize,
         group: bool,
         style: String,
         places: usize|
         -> Result<String, SteelErr> {
            use crate::calc::{Format, Style};
            let style = match style.as_str() {
                "fix" => Style::Fix(places.min(1000)),
                "sci" => Style::Sci,
                "frac" => Style::Frac,
                _ => Style::Normal,
            };
            let f = Format { radix: (radix as u32).clamp(2, 36), digits: digits.clamp(1, 1000), group, style };
            let n = calc_numbers(&[n]).map_err(|m| err(&m))?;
            Ok(crate::calc::format(&n[0], &f))
        },
    );
    // 既定のディレクトリ（ファイルのフォルダ、シェルや端末のカレントディレクトリ）と、そのプロジェクトのルート（無ければ #f）
    e.register_fn("default-directory", || {
        with_ed(|ed, ctx| {
            let d = ctx.view.filter(|v| ed.views.contains_key(v)).map(|v| ed.default_directory(v));
            Ok(d.unwrap_or_else(|| ed.default_dir.clone()).display().to_string())
        })
    });
    e.register_fn("project-root", || {
        with_ed(|ed, ctx| {
            let d = ctx.view.filter(|v| ed.views.contains_key(v)).map(|v| ed.default_directory(v));
            let p = syake_protocol::project::Project::detect(&d.unwrap_or_else(|| ed.default_dir.clone()));
            Ok(p.root().map(|r| r.display().to_string()))
        })
    });
    // バックエンドを起動したプロジェクトのルート（プロジェクトの外なら #f）
    e.register_fn("backend-project-root", || with_ed(|ed, _| Ok(ed.project.as_ref().map(|p| p.display().to_string()))));

    // --- リンク（キーと動きは、同梱の syake/browse-url）
    e.register_type::<Link>("link?");
    e.register_fn("links", |b: BufRef| with_ed(|ed, _| Ok(ed.buffer_links(ed.ext_buffer(b)?))));
    e.register_fn("link-at", |b: BufRef, at: isize| {
        with_ed(|ed, _| {
            let b = ed.ext_buffer(b)?;
            Ok(ed.link_at(b, pos(ed, b, at)?))
        })
    });
    e.register_fn("link-url", |l: Link| l.url.clone());
    e.register_fn("link-start", |l: Link| int(l.start()));
    e.register_fn("link-end", |l: Link| int(l.end()));
    // open-link!（PRELUDE）の中身。外のアプリで開くものなら URL を返す
    e.register_fn("open-link*", |l: Link| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let id = ctx.view.ok_or_else(|| tr!("open-link! can be called only from a command"))?;
            let r = ed.open_link(id, &l).map_err(|e| user_err(ctx, e))?;
            ctx.buf = ed.views[&id].buf;
            Ok(r)
        })
    });
    // browse-url（PRELUDE）の中身。URL を確かめる（開いてよいものだけ）
    e.register_fn("browse-url-check*", |url: String| {
        with_ed(|_, ctx| super::links::check_url(&url).map_err(|e| user_err(ctx, e)))
    });
    e.register_fn("browse-url-command*", super::links::open_command);

    // --- 括弧の構造編集（組み替え方とキーは、同梱の syake/structural-edit）
    let range = |r: std::ops::Range<usize>| vec![int(r.start), int(r.end)];
    // pos を囲んでいる、いちばん内側の対の (開きの始め 終わり 閉じの始め 終わり)（無ければ #f）
    e.register_fn("enclosing-pair", move |at: isize| {
        with_ed(|ed, ctx| {
            let (id, at) = (cursor_view(ed, ctx)?, pos(ed, ctx.buf, at)?);
            Ok(ed.enclosing_pair(id, at).map(|e| [range(e.open), range(e.close)].concat()))
        })
    });
    // 次（前）の項目の (始め 終わり)（空白か区切りまでの、つながったもの。無ければ #f）
    for (name, fwd) in [("next-item", true), ("previous-item", false)] {
        e.register_fn(name, move |at: isize| {
            with_ed(|ed, ctx| {
                let (id, at) = (cursor_view(ed, ctx)?, pos(ed, ctx.buf, at)?);
                Ok(ed.item(id, at, fwd).map(range))
            })
        });
    }
    // 次の S 式の後ろ、前の S 式の始め（C-M-f と C-M-b の行き先。無ければ #f）
    for (name, fwd) in [("forward-sexp-end", true), ("backward-sexp-start", false)] {
        e.register_fn(name, move |at: isize| {
            with_ed(|ed, ctx| {
                let (id, at) = (cursor_view(ed, ctx)?, pos(ed, ctx.buf, at)?);
                Ok(ed.sexp_edge(id, at, fwd).map(int))
            })
        });
    }
    // 行の字下げの桁と、TAB を押したときの桁（字下げしない言語と、字下げで意味の変わる言語では #f）
    e.register_fn("line-indentation", |l: isize| {
        with_ed(|ed, ctx| {
            let (id, l) = (cursor_view(ed, ctx)?, line_arg(ed, ctx.buf, l)?);
            Ok(int(ed.indentation(id, l).0))
        })
    });
    e.register_fn("wanted-indentation", |l: isize| {
        with_ed(|ed, ctx| {
            let (id, l) = (cursor_view(ed, ctx)?, line_arg(ed, ctx.buf, l)?);
            Ok(ed.indentation(id, l).1.map(int))
        })
    });
    // 行 from から to までの字下げを、by 桁ずらす
    e.register_fn("shift-lines!", |from: isize, to: isize, by: isize| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let id = cursor_view(ed, ctx)?;
            let (from, to) = (line_arg(ed, ctx.buf, from)?, line_arg(ed, ctx.buf, to)?);
            if ed.bufs[&ctx.buf].read_only {
                return Err(tr!("{name} is read-only", name = ed.bufs[&ctx.buf].name));
            }
            ed.shift_lines(id, from, to, by);
            Ok(())
        })
    });
    // 文字を開きか閉じに持つ対の (開き 閉じ)（無ければ #f）
    e.register_fn("pair-of", |c: String| {
        with_ed(|ed, ctx| {
            let pairs = ed.pairs(cursor_view(ed, ctx)?);
            let mut cs = c.chars();
            let c = cs.next().filter(|_| cs.next().is_none());
            let one = c.and_then(|c| pairs.with(c)).map(|(a, b)| vec![a.to_string(), b.to_string()]);
            // 2 文字以上の対は、始めの文字で選ぶ
            let wide =
                || pairs.wide.iter().find(|(a, _)| a.chars().next() == c).map(|(a, b)| vec![a.clone(), b.clone()]);
            Ok(one.or_else(wide))
        })
    });
    // 次に打つ文字を待ち、打ったらコマンドを動かす。文字は typed-key で読む
    e.register_fn("read-key!", |prompt: String, command: String| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let v = ed.views.get_mut(&view_of(ed, ctx)?).expect("確かめた");
            v.reading = Some(command);
            v.echo = prompt;
            Ok(())
        })
    });
    e.register_fn("typed-key", || with_ed(|ed, ctx| Ok(ed.views[&view_of(ed, ctx)?].typed.map(|c| c.to_string()))));

    // --- マウス（同梱の syake/mouse）
    // 押した所のウィンドウと位置（マウスで動かしたコマンドの中でなければ #f）
    e.register_fn("mouse-window", || {
        with_ed(|ed, ctx| {
            let view = view_of(ed, ctx)?;
            Ok(ed.mouse_position(view).map(|(win, _)| WinRef { view, win }))
        })
    });
    e.register_fn("mouse-position", || {
        with_ed(|ed, ctx| {
            let v = view_of(ed, ctx)?;
            Ok(ed.mouse_position(v).map(|(_, p)| int(p)))
        })
    });
    // 押した所のウィンドウを選び、ポイントをそこへ動かす
    e.register_fn("mouse-set-point!", || {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let id = view_of(ed, ctx)?;
            let at = ed.views[&id].mouse_at;
            ed.mouse_set_point(id).map_err(|e| user_err(ctx, e))?;
            let v = ed.views.get_mut(&id).expect("確かめた");
            // 続けて mouse-position を読めるように
            (v.mouse_at, v.drag) = (at, None);
            ctx.buf = v.buf;
            Ok(())
        })
    });
    // ((見せる文字 コマンドの名前) …) のメニューを出す
    e.register_fn("popup-menu!", |items: Vec<Vec<String>>| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let id = view_of(ed, ctx)?;
            let items: Option<Vec<(String, String)>> =
                items.into_iter().map(|i| <[String; 2]>::try_from(i).ok().map(|[a, b]| (a, b))).collect();
            let items = items.ok_or_else(|| tr!("popup-menu! needs a list of (label command)"))?;
            ed.popup_menu(id, items);
            Ok(())
        })
    });
    // LSP につながっているか
    e.register_fn("lsp-connected?", |b: BufRef| with_ed(|ed, _| Ok(ed.bufs[&ed.ext_buffer(b)?].lsp.is_some())));

    // --- undo の履歴（見せ方とキーは、同梱の syake/undo-tree）
    // 時点のハッシュのリスト（古い順）
    e.register_fn("undo-states", |b: BufRef| {
        with_ed(|ed, _| {
            let b = ed.ext_buffer(b)?;
            let states = ed.bufs.get_mut(&b).expect("確かめた").buf.undo_states();
            let or_false = |n: Option<u64>| n.map_or(SteelVal::BoolV(false), |n| SteelVal::IntV(n as isize));
            let hash = |s: syake_buffer::UndoState| {
                let time = if s.time == 0 {
                    SteelVal::BoolV(false)
                } else {
                    SteelVal::StringV(crate::autosave::clock(s.time).into())
                };
                symbol_hash(vec![
                    ("id", SteelVal::IntV(s.id as isize)),
                    ("parent", or_false(s.parent)),
                    ("time", time),
                    ("saved", SteelVal::BoolV(s.saved)),
                    ("places", SteelVal::IntV(int(s.places))),
                    ("added", SteelVal::StringV(s.added.head.into())),
                    ("added-lines", SteelVal::IntV(int(s.added.lines))),
                    ("removed", SteelVal::StringV(s.removed.head.into())),
                    ("removed-lines", SteelVal::IntV(int(s.removed.lines))),
                ])
            };
            Ok(states.into_iter().map(hash).collect::<Vec<_>>())
        })
    });
    // いまの時点の番号
    e.register_fn("undo-current", |b: BufRef| {
        with_ed(|ed, _| {
            let b = ed.ext_buffer(b)?;
            Ok(ed.bufs.get_mut(&b).expect("確かめた").buf.undo_current() as isize)
        })
    });
    // redo で移る時点（無ければ #f）
    e.register_fn("undo-next", |b: BufRef, n: isize| {
        with_ed(|ed, _| {
            let next = ed.bufs[&ed.ext_buffer(b)?].buf.undo_next(n as u64);
            Ok(next.map_or(SteelVal::BoolV(false), |n| SteelVal::IntV(n as isize)))
        })
    });
    e.register_fn("undo-goto!", |b: BufRef, n: isize| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let b = ed.ext_buffer(b)?;
            let view = ctx.view.filter(|v| ed.views.contains_key(v));
            ed.undo_goto(view, b, n as u64).map_err(|e| user_err(ctx, e))
        })
    });
    // 時点 n からいまの内容への差分を、選んでいるウィンドウに見せる
    e.register_fn("undo-diff!", |b: BufRef, n: isize| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let id = view_of(ed, ctx)?;
            let b = ed.ext_buffer(b)?;
            ed.show_diff_of(id, b, DiffKind::Undo(n as u64)).map_err(|e| user_err(ctx, e))?;
            ctx.buf = ed.views[&id].buf;
            Ok(())
        })
    });

    // --- マルチカーソル（どこに足すかとキーは、同梱の syake/multiple-cursors）
    e.register_fn("cursor-count", || with_ed(|ed, ctx| Ok(int(ed.cursor_count(cursor_view(ed, ctx)?)))));
    // ほかのカーソルの (ポイント マーク) のリスト（足した順。選んでいなければ、マークは #f）
    e.register_fn("cursors", || {
        with_ed(|ed, ctx| {
            let or_false = |m: Option<usize>| m.map_or(SteelVal::BoolV(false), |m| SteelVal::IntV(int(m)));
            let one = |(p, m)| SteelVal::ListV([SteelVal::IntV(int(p)), or_false(m)].into_iter().collect());
            Ok(ed.other_cursors(cursor_view(ed, ctx)?).into_iter().map(one).collect::<Vec<_>>())
        })
    });
    // add-cursor!（PRELUDE）の中身
    e.register_fn("add-cursor*", |p: isize, m: SteelVal| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let id = cursor_view(ed, ctx)?;
            let p = pos(ed, ctx.buf, p)?;
            let m = match m {
                SteelVal::IntV(m) => Some(pos(ed, ctx.buf, m)?),
                _ => None,
            };
            ed.add_cursor(id, p, m).map_err(|e| user_err(ctx, e))
        })
    });
    e.register_fn("push-cursor!", || {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            ed.push_cursor(cursor_view(ed, ctx)?).map_err(|e| user_err(ctx, e))
        })
    });
    e.register_fn("pop-cursor!", || {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            Ok(ed.pop_cursor(cursor_view(ed, ctx)?))
        })
    });
    e.register_fn("clear-cursors!", || {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            ed.clear_cursors(cursor_view(ed, ctx)?);
            Ok(())
        })
    });
    // いまのバッファの、同じ文字列の (始め 終わり) のリスト。語の途中のものを除くか
    e.register_fn("buffer-matches", |text: String, word: bool| {
        with_ed(|ed, ctx| {
            let found = super::cursors::matches(&ed.bufs[&ctx.buf].buf.text(), &text, word);
            Ok(found.into_iter().map(|r| vec![int(r.start), int(r.end)]).collect::<Vec<_>>())
        })
    });
    // 続くキーの一覧（which_key.enabled）に出す、まとまりの名前
    e.register_fn("set-prefix-name!", |keys: String, name: String| {
        with_ed(|ed, _| {
            let keys = keymap::keys_name(&keymap::parse_keys(&keys)?);
            ed.ext.prefix_names.insert(keys, name);
            Ok(())
        })
    });
    // 拡張のコマンドを、カーソルごとに動かすか
    e.register_fn("each-cursor-command!", |name: String, on: bool| {
        with_ed(|ed, _| {
            ed.ext.each_cursor.insert(name, on);
            Ok(())
        })
    });

    // --- 変更の塊（どれを戻すかとキーは、同梱の syake/changes）
    e.register_type::<Change>("change?");
    e.register_fn("buffer-changes", |b: BufRef, base: SteelVal| {
        with_ed(|ed, ctx| {
            let b = ed.ext_buffer(b)?;
            let kind = match name_of(&base).as_deref() {
                Some("head") => DiffKind::Head,
                Some("reviewed") => DiffKind::Reviewed,
                Some("saved") => DiffKind::File,
                _ => return Err(tr!("The base of the changes must be 'head, 'reviewed or 'saved")),
            };
            ed.buffer_changes(b, kind).map_err(|e| user_err(ctx, e))
        })
    });
    // 差分の画面の行（1 から）の変更。変更の行かだけなら diff-change-line?（塊を作らないので速い）
    e.register_fn("diff-line-changes", |b: BufRef, line: usize| {
        with_ed(|ed, ctx| ed.diff_line_changes(ed.ext_buffer(b)?, line.wrapping_sub(1)).map_err(|e| user_err(ctx, e)))
    });
    e.register_fn("diff-change-line?", |b: BufRef, line: usize| {
        with_ed(|ed, _| {
            let d = ed.bufs[&ed.ext_buffer(b)?].diff.as_ref();
            Ok(d.and_then(|d| d.changes.get(line.wrapping_sub(1))).is_some_and(|r| !r.is_empty()))
        })
    });
    // バッファに重ねている差分の相手（重ねていなければ #f）
    e.register_fn("diff-overlay-base", |b: BufRef| {
        with_ed(|ed, _| {
            let o = ed.bufs[&ed.ext_buffer(b)?].overlay.as_ref();
            Ok(o.map_or(SteelVal::BoolV(false), |o| SteelVal::SymbolV(if o.head { "head" } else { "reviewed" }.into())))
        })
    });
    e.register_fn("change-kind", |c: Change| {
        SteelVal::SymbolV(
            match c.kind {
                MarkKind::Added => "added",
                MarkKind::Changed => "changed",
                MarkKind::Removed => "removed",
            }
            .into(),
        )
    });
    e.register_fn("change-start", |c: Change| int(c.range.start));
    e.register_fn("change-end", |c: Change| int(c.range.end));
    e.register_fn("change-first-line", |c: Change| int(c.lines.start + 1));
    e.register_fn("change-last-line", |c: Change| int(c.lines.end));
    e.register_fn("change-old-text", |c: Change| c.old.to_string());
    e.register_fn("change-revert!", |items: Vec<Change>| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            ed.revert_changes(items).map_err(|e| user_err(ctx, e))
        })
    });

    // --- プロジェクト全体の検索と置き換え（一覧は同梱の syake/project-search）
    e.register_type::<Match>("grep-match?");
    e.register_fn("project-grep*", |text: String, f: SteelVal, opts: Vec<SteelVal>| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let id = ctx
                .view
                .filter(|v| ed.views.contains_key(v))
                .ok_or_else(|| tr!("{name} is available only in a command", name = "project-grep"))?;
            if !is_function(&f) {
                return Err(tr!("{name} needs a function", name = "project-grep"));
            }
            let q = grep_query(ed, ctx, text, &opts)?;
            // 途中の結果を受け取る関数（無ければ、終わってからまとめて渡す）
            let g = opts.last().filter(|g| !matches!(g, SteelVal::BoolV(false))).cloned();
            if g.as_ref().is_some_and(|g| !is_function(g)) {
                return Err(tr!("{name} needs a function", name = "progress"));
            }
            ed.search_start(id, q, f, g).map_err(|e| user_err(ctx, e))
        })
    });
    e.register_fn("project-grep-check*", |text: String, opts: Vec<SteelVal>| {
        with_ed(|ed, ctx| {
            let q = grep_query(ed, ctx, text, &opts)?;
            ed.search_check(&q).map_err(|e| user_err(ctx, e))
        })
    });
    // 探している途中のものをやめる（やめたら #t）
    e.register_fn("project-grep-cancel!", || {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            Ok(ctx.view.is_some_and(|v| ed.search_cancel(v)))
        })
    });
    e.register_fn("grep-match-file", |m: Match| m.path().display().to_string());
    e.register_fn("grep-match-label", |m: Match| m.label().to_string());
    e.register_fn("grep-match-line", |m: Match| int(m.line() + 1));
    e.register_fn("grep-match-column", |m: Match| int(m.found().chars + 1));
    e.register_fn("grep-match-count", |m: Match| int(m.found().count));
    e.register_fn("grep-match-before?", |a: Match, b: Match| a.before(&b));
    // ファイルと行の中身が同じなら、同じ文字列（探し直しても、同じ行かを見分ける）
    e.register_fn("grep-match-key", |m: Match| format!("{:016x} {}", m.found().hash, m.path().display()));
    e.register_fn("grep-match-text", |m: Match, face: SteelVal| styled(&m.found().text, &m.found().marks, &face));
    // 置き換えた後の行（置き換えを渡さずに探したなら #f）
    e.register_fn("grep-match-replacement", |m: Match, face: SteelVal| {
        m.found().change.as_ref().map(|c| styled(&c.text, &c.marks, &face))
    });
    // いまのバッファの中での、一致の位置（行が短くなっていれば、その行の終わりまで）
    e.register_fn("grep-match-point", |m: Match| {
        with_ed(|ed, ctx| {
            let buf = &ed.bufs[&ctx.buf].buf;
            let line = m.line().min(buf.line_count() - 1);
            let mut p = (buf.line_start(line) + m.found().col).min(buf.line_end(line));
            while !buf.is_char_boundary(p) {
                p -= 1;
            }
            Ok(int(p))
        })
    });
    e.register_fn("grep-replace!", |items: Vec<Match>| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let r = ed.search_replace(items)?;
            let done: Vec<SteelVal> = r.done.into_iter().map(SteelVal::BoolV).collect();
            Ok(symbol_hash(vec![
                ("done", SteelVal::ListV(done.into())),
                ("count", SteelVal::IntV(int(r.n))),
                ("files", SteelVal::IntV(int(r.files))),
                ("skipped", SteelVal::IntV(int(r.skipped))),
                ("reason", r.why.map_or(SteelVal::BoolV(false), |w| SteelVal::StringV(w.into()))),
            ]))
        })
    });
    // 最後の区切りより後ろ（emacs と同じ名前）
    e.register_fn("file-name-nondirectory", |path: String| {
        let cut = path.rfind(|c| c == '/' || (cfg!(windows) && c == '\\')).map_or(0, |i| i + 1);
        path[cut..].to_string()
    });
    // 画面に見せる短いパス
    e.register_fn("abbreviate-file-name", |path: String| with_ed(|ed, _| Ok(ed.short_path(Path::new(&path)))));
    // 末尾の区切りは、渡したものに付いていたときだけ残す（"~" → "/home/me"。emacs と同じ）
    e.register_fn("expand-file-name", |path: String| {
        with_ed(|ed, ctx| {
            let s = ed.ext_path(ctx, &path).display().to_string();
            let trimmed = s.trim_end_matches(['/', '\\']);
            Ok(if path.ends_with(['/', '\\']) || trimmed.is_empty() || trimmed.ends_with(':') {
                s
            } else {
                trimmed.to_string()
            })
        })
    });
    // ファイルの中身（UTF-8。読めなければエラー）
    e.register_fn("read-file", |path: String| {
        with_ed(|ed, ctx| {
            let p = ed.ext_path(ctx, &path);
            let bytes =
                std::fs::read(&p).map_err(|e| tr!("Cannot read {path}: {error}", path = p.display(), error = e))?;
            String::from_utf8(bytes).map_err(|_| tr!("{path} is not UTF-8", path = p.display()))
        })
    });
    e.register_fn("base64-encode", |s: String| base64(s.as_bytes()));
    // 環境変数（無ければ #f）
    e.register_fn("getenv", |name: String| std::env::var(name).ok());
    // OS の名前（"macos"、"linux"、"windows"）
    e.register_fn("system-type", || std::env::consts::OS.to_string());
    // --- 文字列の正規表現（書き方は Rust の regex。search-forward と同じ）
    // 初めの一致のグループのリスト（0 が全体。一致しなかったグループは #f）。一致しなければ #f
    e.register_fn("regex-match", |re: String, s: String| -> Result<SteelVal, SteelErr> {
        let re = cached_regex(&re).map_err(|m| err(&m))?;
        Ok(re.captures(&s).map_or(SteelVal::BoolV(false), |c| SteelVal::ListV(groups_of(&c).into())))
    });
    // すべての一致（グループのリストのリスト）
    e.register_fn("regex-match-all", |re: String, s: String| -> Result<SteelVal, SteelErr> {
        let re = cached_regex(&re).map_err(|m| err(&m))?;
        let v: Vec<SteelVal> = re.captures_iter(&s).map(|c| SteelVal::ListV(groups_of(&c).into())).collect();
        Ok(SteelVal::ListV(v.into()))
    });
    // すべての一致を置き換える（$1 や ${name} でグループを使える。$ そのものは $$）
    e.register_fn("regex-replace-all", |re: String, s: String, to: String| -> Result<String, SteelErr> {
        let re = cached_regex(&re).map_err(|m| err(&m))?;
        Ok(re.replace_all(&s, to.as_str()).into_owned())
    });
    // --- 構文木から: 範囲に掛かるコメントの (始め 終わり) のリスト（後ろの空白と改行は除く）。構文木が無ければ #f
    e.register_fn("comment-ranges", |s: isize, t: isize| {
        with_ed(|ed, ctx| {
            let (a, b) = (pos(ed, ctx.buf, s)?, pos(ed, ctx.buf, t)?);
            let e = &ed.bufs[&ctx.buf];
            let Some(cs) = e.syntax.as_ref().and_then(|x| x.comments(a.min(b)..a.max(b))) else {
                return Ok(SteelVal::BoolV(false));
            };
            let v: Vec<SteelVal> = cs
                .into_iter()
                .map(|r| {
                    let n = e.buf.slice(r.clone()).trim_end().len();
                    let (s, t) = (int(r.start), int(r.start + n));
                    SteelVal::ListV(vec![SteelVal::IntV(s), SteelVal::IntV(t)].into())
                })
                .collect();
            Ok(SteelVal::ListV(v.into()))
        })
    });
    // ファイルではないバッファの言語（ハイライト、プレビューなど）。#f ならやめる
    e.register_fn("set-buffer-language!", |b: BufRef, lang: SteelVal| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let b = ed.ext_buffer(b)?;
            if ed.bufs[&b].file.is_some() {
                return Err(tr!("The language of {name} is decided by the file name", name = ed.bufs[&b].name));
            }
            let lang = match &lang {
                SteelVal::BoolV(false) => None,
                SteelVal::StringV(s) => Some(
                    crate::syntax::named(s.as_str())
                        .ok_or_else(|| tr!("There is no language named {name}", name = s))?,
                ),
                _ => return Err(tr!("The language must be a name (a string) or #f")),
            };
            ed.set_scratch_language(b, lang);
            Ok(())
        })
    });
    // --- 行の下に挟む注記（見せるだけで、中身は変えない。emacs のオーバーレイの after-string）
    // (put-annotation! 始め 終わり 文字列 色 字下げの桁): 終わりのある行の下に出す
    e.register_fn("put-annotation!", |s: isize, t: isize, text: String, name: SteelVal, indent: isize| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let (a, b) = (pos(ed, ctx.buf, s)?, pos(ed, ctx.buf, t)?);
            if a >= b {
                return Err(tr!("The range of put-annotation! is empty"));
            }
            let look = look_of(ed, &name)?;
            let note = super::annot::Note { text: text.replace('\n', " "), indent: indent.max(0) as usize, look };
            let e = ed.bufs.get_mut(&ctx.buf).expect("確かめた");
            let mut notes = e.notes.take().unwrap_or_else(|| super::annot::Notes::new(&mut e.buf));
            notes.add(&mut e.buf, a..b, note);
            e.notes = Some(notes);
            Ok(())
        })
    });
    // 範囲に重なる注記を消す（消した数を返す）
    e.register_fn("remove-annotations!", |s: isize, t: isize| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let (a, b) = (pos(ed, ctx.buf, s)?, pos(ed, ctx.buf, t)?);
            let e = ed.bufs.get_mut(&ctx.buf).expect("確かめた");
            let Some(mut notes) = e.notes.take() else { return Ok(0) };
            let n = notes.remove(&mut e.buf, a.min(b)..a.max(b));
            if notes.is_empty() {
                notes.release(&mut e.buf);
            } else {
                e.notes = Some(notes);
            }
            Ok(int(n))
        })
    });
    // 行 header の下から last までを隠す（畳む）
    e.register_fn("fold-lines!", |header: isize, last: isize| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let (h, l) = (line_arg(ed, ctx.buf, header)?, line_arg(ed, ctx.buf, last)?);
            ed.fold_lines(ctx.buf, h, l);
            Ok(())
        })
    });
    // 見出しの行が from から to までにあるものを開く
    e.register_fn("unfold-lines!", |from: isize, to: isize| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let (a, z) = (line_arg(ed, ctx.buf, from)?, line_arg(ed, ctx.buf, to)?);
            ed.unfold_lines(ctx.buf, a..z + 1);
            Ok(())
        })
    });
    // 行を隠しているものを開く
    e.register_fn("reveal-line!", |line: isize| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let l = line_arg(ed, ctx.buf, line)?;
            ed.reveal_line(ctx.buf, l);
            Ok(())
        })
    });
    // 隠している行か、下を畳んでいる見出しの行か
    e.register_fn("line-hidden?", |line: isize| {
        with_ed(|ed, ctx| {
            let l = line_arg(ed, ctx.buf, line)?;
            Ok(ed.hidden(ctx.buf).is_some_and(|h| h.contains(l)))
        })
    });
    e.register_fn("line-folded?", |line: isize| {
        with_ed(|ed, ctx| {
            let l = line_arg(ed, ctx.buf, line)?;
            Ok(ed.hidden(ctx.buf).is_some_and(|h| h.is_header(l)))
        })
    });
    // --- Org（操作は、同梱の syake/org）
    // 見出しのハッシュのリスト（前から）。行は 1 から
    e.register_fn("org-headlines", |b: BufRef| {
        with_ed(|ed, _| {
            let text = ed.bufs[&ed.ext_buffer(b)?].buf.text();
            let words = crate::org::Words::of(text.lines());
            Ok(crate::orgdoc::outline(&text, &words).into_iter().map(org_headline).collect::<Vec<_>>())
        })
    });
    // TODO の語の並び（(済んでいないもの 済んだもの) のリスト）
    e.register_fn("org-todo-keywords", |b: BufRef| {
        with_ed(|ed, _| {
            let text = ed.bufs[&ed.ext_buffer(b)?].buf.text();
            let seqs = crate::org::Words::of(text.lines()).cycle();
            Ok(seqs.into_iter().map(|s| vec![s.todo, s.done]).collect::<Vec<_>>())
        })
    });
    // 打った日付を `2026-12-30 Wed 15:00` の形に（読めなければ #f）
    e.register_fn("org-read-date", |text: String| {
        crate::orgdoc::read_date(&text, crate::orgdoc::Date::today())
            .map(|(d, t)| t.map_or(d.stamp(), |t| format!("{} {t}", d.stamp())))
    });
    // 日付の印の繰り返し（+1w など）を 1 つ進める（繰り返しが無ければ #f）
    e.register_fn("org-shift-stamp", |text: String| crate::orgdoc::shift_stamp(&text, crate::orgdoc::Date::today()));
    // 位置 p の日付の印を、日で n だけ（by-field なら、p の所の年、月、日、時、分で）動かしたもの:
    // (始め 終わり 文字列)。印の上でなければ #f
    e.register_fn("org-move-stamp", |p: isize, n: isize, by_field: bool| {
        with_ed(|ed, ctx| {
            let buf = &ed.bufs[&ctx.buf].buf;
            let p = (p.max(0) as usize).min(buf.len_bytes());
            let l = buf.line_of(p);
            let start = buf.line_start(l);
            let new = crate::orgdoc::move_stamp(&buf.line(l), p - start, n as i64, by_field);
            Ok(new.map_or(SteelVal::BoolV(false), |(r, s)| {
                let at = |o: usize| SteelVal::IntV(int(start + o));
                SteelVal::ListV([at(r.start), at(r.end), SteelVal::StringV(s.into())].into_iter().collect())
            }))
        })
    });
    // 予定を集めるファイルのパス（設定の org.agenda_files。空なら、開いている .org と、プロジェクトの中の .org）
    e.register_fn("org-agenda-files", || {
        with_ed(|ed, ctx| {
            let d = ctx.view.filter(|v| ed.views.contains_key(v)).map(|v| ed.default_directory(v));
            let p = syake_protocol::project::Project::detect(&d.unwrap_or_else(|| ed.default_dir.clone()));
            let files = ed.org_agenda_files(p.root());
            Ok(files.iter().map(|p| p.display().to_string()).collect::<Vec<_>>())
        })
    });
    // ファイルの予定（始めの日と終わりの日は "2026-12-30" の形）。日、時刻、優先度の順のハッシュのリスト
    e.register_fn("org-agenda-entries", |files: Vec<String>, from: String, to: String| {
        with_ed(|ed, _| {
            let date =
                |s: &str| crate::orgdoc::Date::parse(s).ok_or_else(|| tr!("Cannot read the date: {text}", text = s));
            let (today, from, to) = (crate::orgdoc::Date::today(), date(&from)?, date(&to)?);
            let warn = ed.global.org_deadline_warning_days as i64;
            let mut out = Vec::new();
            for f in files.iter().filter_map(|f| ed.read_org(Path::new(f))) {
                for e in f.entries(today, from, to, warn) {
                    let h = &f.heads[e.head];
                    // 時刻のあるものを先に、時刻の順で
                    let time = e.time.as_deref().map(|t| format!("{:0>5}", t.split('-').next().unwrap_or(t)));
                    let key = (e.date, time.is_none(), time, h.done, h.priority.unwrap_or('B'), -e.late);
                    out.push((key, org_entry(&f, h, Some(&e))));
                }
            }
            out.sort_by(|a, b| a.0.cmp(&b.0));
            Ok(out.into_iter().map(|x| x.1).collect::<Vec<_>>())
        })
    });
    // ファイルの、済んでいない TODO のある見出し（優先度の順。同じ優先度なら、ファイルの順）
    e.register_fn("org-todo-entries", |files: Vec<String>| {
        with_ed(|ed, _| {
            let mut out = Vec::new();
            for f in files.iter().filter_map(|f| ed.read_org(Path::new(f))) {
                for h in f.heads.iter().filter(|h| h.todo.is_some() && !h.done) {
                    out.push((h.priority.unwrap_or('B'), org_entry(&f, h, None)));
                }
            }
            out.sort_by_key(|x| x.0);
            Ok(out.into_iter().map(|x| x.1).collect::<Vec<_>>())
        })
    });
    // 日付 "2026-12-30" の n 日後（負なら前）。曜日も付けて `2026-12-30 Wed`
    e.register_fn("org-date-add", |date: String, n: isize| -> Result<String, SteelErr> {
        let d = crate::orgdoc::Date::parse(date.get(..10).unwrap_or(&date))
            .ok_or_else(|| err(&tr!("Cannot read the date: {text}", text = date)))?;
        Ok(d.add_days(n as i64).stamp())
    });
    // 表の行を桁でそろえる（表でなければ #f）
    e.register_fn("org-format-table", |text: String| {
        with_ed(|ed, ctx| {
            let m = ctx.view.filter(|v| ed.views.contains_key(v)).map(|v| ed.metrics(v)).unwrap_or_default();
            Ok(crate::orgdoc::format_table(&text, |s| super::render::width_of(s, m)))
        })
    });
    // XML を読む（読めなければ #f）
    e.register_fn("xml-parse", |s: String| match roxmltree::Document::parse(&s) {
        Ok(d) => xml_value(d.root_element()),
        Err(_) => SteelVal::BoolV(false),
    });
    // HTTP（HTTPS）の要求を裏で送る。終わったら f に状態の番号と本文（届かなければ #f と理由）を渡す。番号を返す
    e.register_fn(
        "http-request",
        |method: String, url: String, headers: SteelVal, body: SteelVal, timeout: SteelVal, f: SteelVal| {
            with_ed(|ed, ctx| {
                writable(ctx)?;
                if !url.starts_with("https://") && !url.starts_with("http://") {
                    return Err(tr!("{url} is not a URL that starts with http:// or https://", url));
                }
                if !is_function(&f) {
                    return Err(tr!("The sixth argument of http-request must be a function"));
                }
                let headers = string_pairs(&headers, &tr!("The headers"))?;
                let body = match body {
                    SteelVal::StringV(s) => Some(s.as_bytes().to_vec()),
                    SteelVal::BoolV(false) => None,
                    _ => return Err(tr!("The body must be a string or #f")),
                };
                let secs = match timeout {
                    SteelVal::IntV(n) if n > 0 => n as f64,
                    SteelVal::NumV(x) if x > 0.0 => x,
                    SteelVal::BoolV(false) => 30.0,
                    _ => return Err(tr!("The timeout must be seconds (a positive number) or #f (30 seconds)")),
                };
                let req = crate::http::HttpReq {
                    method: method.to_ascii_uppercase(),
                    url,
                    headers,
                    body,
                    timeout: Duration::from_secs_f64(secs.min(3600.0)),
                };
                Ok(ed.ext_http(ctx.view, req, f))
            })
        },
    );
    e.register_fn("http-live?", |n: isize| {
        with_ed(|ed, _| Ok(ed.ext.http.as_ref().is_some_and(|h| h.is_running(n.max(0) as u64))))
    });
    e.register_fn("http-cancel!", |n: isize| {
        with_ed(|ed, ctx| {
            writable(ctx)?;
            let n = n.max(0) as u64;
            ed.ext.http_cbs.remove(&n);
            Ok(ed.ext.http.as_mut().is_some_and(|h| h.cancel(n)))
        })
    });
}
