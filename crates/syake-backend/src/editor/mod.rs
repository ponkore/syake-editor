//! 編集状態（docs/concept-r4.md §5-1、§5-2）。
//!
//! - バッファは全クライアントで共有する。ポイント（カーソル）、表示位置、ミニバッファ、エコー領域は
//!   クライアント（ビュー）ごとに持つ。ポイントはバッファの Anchor なので、ほかのクライアントが編集しても、
//!   同じ文字の前に留まる
//! - マークはバッファごと（emacs と同じ）。kill ring は全体で 1 つ
//! - 描画はバックエンドで行い、前に送った画面との差分（変わった行）だけを送る（§4-3-1）
//!
//! - [`keymap`] … コマンドの一覧とキーバインド
//! - [`commands`] … 移動と編集のコマンド
//! - [`minibuf`] … ミニバッファ（文字列の入力、y / n）
//! - [`complete`] … ミニバッファの completion（vertico ＋ orderless 相当）
//! - [`isearch`] … インクリメンタルサーチ
//! - [`recent`] … 最近使ったファイル（C-x C-r）
//! - [`replace`] … 尋ねながら置き換える（M-%）
//! - [`search`] … 文字列の検索
//! - [`files`] … ファイルを開く・保存する、外部変更（§5-14）
//! - [`diff`] … 差分の画面（「前回見た時点から」の差分、未保存の変更。§5-3 の 2）
//! - [`server`] … `$EDITOR` として待つクライアント（`syake --wait`。§5-3 の 4）
//! - [`send`] … 端末のほかのペインへ送る（`@path#L10-20` の文脈送り、リージョンの send。§5-3 の 3、§5-5）
//! - [`vc`] … git の差分マーカー、ファイルの履歴、blame（§5-7）
//! - [`marks`] … 基準といまの内容の差分の塊を Anchor に載せたもの（git の差分マーカーと、重ねる差分が使う）
//! - [`annot`] … 行の下に挟む注記（拡張の put-annotation!。§5-12）
//! - [`overlay`] … 差分をファイルの中に重ねる表示（§5-3 の 2）
//! - [`pair`] … 括弧と引用符の自動補完（smartparens。§5-1）
//! - [`sexp`] … S 式の移動と編集（C-M-f など。§5-1）
//! - [`filer`] … ファイラー（yazi）で選んだファイルを開く（§5-8）
//! - [`lsp`] … LSP をバッファにつなぐ（起動、同期、診断。§10-3 の 7）
//! - [`capf`] … ポイントの所の補完（LSP の補完を小窓に出す。§10-3 の 7-2）
//! - [`snippet`] … スニペットを読み、欄を TAB で順に移る
//! - [`xref`] … 定義へ移る、参照を選ぶ、戻る（LSP。§10-3 の 7-3）
//! - [`hover`] … ポイントの記号の説明（LSP の hover。エコー領域と小窓）
//! - [`trust`] … プロジェクトの設定を信頼する（§5-10）
//! - [`highlight`] … 構文のハイライト（tree-sitter。§7-1）
//! - [`kmacro`] … キーボードマクロ（C-x (、C-x )、C-x e）
//! - [`pipe`] … 行で問い合わせるプロセス（拡張の pipe-process-open。migemo が使う）
//! - [`preview`] … Markdown のプレビュー（M-x markdown-preview。§5-9）
//! - [`render`] … 折り返し、ガター、モードライン、差分の描画

mod annot;
mod capf;
mod changes;
mod comint;
mod commands;
pub(crate) mod complete;
mod csv;
mod cursors;
mod delim;
mod diff;
pub mod ext;
pub mod filer;
mod files;
mod fill;
mod folds;
mod highlight;
mod history;
#[cfg(test)]
mod host_api;
mod hover;
mod indent;
mod isearch;
pub mod keymap;
mod kmacro;
mod links;
mod loclist;
mod lsp;
mod marks;
mod mcp;
mod menu;
mod minibuf;
mod mouse;
mod orgagenda;
mod overlay;
mod pair;
mod paren;
mod pipe;
mod preview;
mod psearch;
mod recent;
mod rename;
mod render;
mod replace;
mod search;
mod send;
mod server;
mod settings;
mod sexp;
mod shell;
mod signature;
mod snippet;
mod steel_names;
#[cfg(test)]
mod tests;
mod truncate;
mod trust;
mod undo;
pub mod undofile;
mod vc;
mod vterm;
mod whichkey;
mod window;
mod xref;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Instant;
use syake_i18n::tr;

use syake_buffer::{AnchorId, Bias, Buffer, Version};
use syake_protocol::msg::{CursorLook, Key, KeyEv, KeyMode, Palette, Rgb, Row, Special, TermInfo, face};

pub use files::{FileState, Recheck};
use keymap::{Cmd, Keymap, Lookup};
use minibuf::Mini;
pub use preview::ImageMsg;
use render::Top;
pub(crate) use send::Targets;

use crate::autosave::{self, AutoSave};
use crate::config::{self, Config, Ctx, Settings};
use crate::syntax::{Highlighter, Lang, Syntax};
use crate::watch::DirWatcher;

const SCRATCH: &str = "*scratch*";
const MESSAGES: &str = "*Messages*";

/// *scratch* の初めの中身
fn welcome() -> String {
    let lines = [
        tr!("C-x C-f  Open a file        C-x C-s  Save      C-x b  Switch buffers"),
        tr!("C-x C-c  Quit (the backend keeps running)      C-g    Cancel"),
        tr!("C-/      Undo               C-M-_    Redo      M-x    Run a command by name"),
    ];
    format!("syake-editor\n\n  {}\n", lines.join("\n  "))
}

/// 続けて入力した文字を、undo の 1 つのまとまりにする上限（emacs と同じ）
const UNDO_RUN: usize = 20;

/// 読み取り専用の範囲を変えようとしたときの知らせ（emacs の `Text is read-only`）
fn read_only_text() -> String {
    tr!("Text is read-only")
}

/// kill ring に残す数の既定値（emacs の kill-ring-max。設定の editor.kill_ring_max）
pub(crate) const KILL_RING_MAX: usize = 120;

/// *Messages* に残す行数（emacs の message-log-max は 1000）
const MESSAGES_MAX: usize = 1000;

pub struct BufEntry {
    pub id: u32,
    pub name: String,
    pub buf: Buffer,
    pub file: Option<FileState>,
    /// このバッファを表示しているビューが無いときのポイント（emacs のバッファのポイント）
    point: AnchorId,
    mark: AnchorId,
    /// マークを置いたことがある
    mark_set: bool,
    /// リージョンが有効（transient-mark-mode）
    pub mark_active: bool,
    /// リージョンを矩形として扱う（rectangle-mark-mode。リージョンが有効な間だけ効く）
    pub rect_mark: bool,
    pub read_only: bool,
    /// 自動保存: 最後に書き出した（または未保存の変更が無かった）ときの版
    as_version: Version,
    /// 自動保存: 最後に見た版と、それが変わった時刻
    seen: Version,
    changed_at: Option<Instant>,
    /// このバッファの自動保存のファイルがある（このバックエンドが書いたか、復元した）
    has_autosave: bool,
    /// 最後に表示した順（C-x b の候補の並び）
    shown_at: u64,
    /// 言語（ファイル名から決める。モードラインに出す）
    pub lang: Option<&'static Lang>,
    /// 構文の解析の状態（色を付けるときだけ）
    syntax: Option<Syntax>,
    /// 差分のバッファなら、その情報
    diff: Option<diff::DiffBuf>,
    /// 確認済みにした時刻（autosave::now_ms）。None ならファイルを開いた時点のまま
    reviewed_at: Option<u64>,
    /// 確認済みにした回数（差分のバッファが古いかの判断に使う）
    reviewed_gen: u64,
    /// 確認済みにした後に、外部の変更を反映した（モードラインに出す）
    pub unreviewed_external: bool,
    /// git の状態（git のリポジトリのファイルだけ）
    git: Option<vc::GitInfo>,
    /// 履歴のバッファなら、その情報
    log: Option<vc::LogBuf>,
    /// このバッファだけの設定（拡張の `set-buffer-setting!`、display-line-numbers-mode）
    own_settings: Vec<(&'static str, toml_edit::Value)>,
    /// 当てはめた、このバッファの設定（端末ごと。言語、モード、設定が変わったら捨てる）
    local: std::cell::RefCell<Vec<(Option<String>, Rc<Settings>)>>,
    /// 重ねている差分（diff-overlay-mode）
    overlay: Option<overlay::Overlay>,
    /// LSP の文書としての状態（つないでいるファイルだけ）
    lsp: Option<lsp::LspDoc>,
    /// 定義へ移って開いた、サーバーのルートの外のファイル: つなぐサーバー（飛んできた元）
    lsp_foreign: Option<lsp::ServerKey>,
    /// comint（M-x shell）のバッファなら、その状態
    comint: Option<comint::ShellBuf>,
    /// 埋め込みの端末（M-x vterm）のバッファなら、その状態
    vterm: Option<vterm::TermBuf>,
    /// 拡張のモード（`set-buffer-mode!`。そのバッファだけのキーと、モードラインの名前）
    ext_mode: Option<String>,
    /// モードラインに出すモードの名前（`set-buffer-mode-line-name!`。無ければ、モードの名前）
    ext_label: Option<String>,
    /// モードのフックを動かしたモード（`add-mode-hook!`。同じモードで何度も動かさないため）
    mode_ran: Option<String>,
    /// 言語の名前で足したフックを動かした言語
    lang_ran: Option<&'static str>,
    /// 重ねて付けるモード（`define-minor-mode`）のうち、このバッファで付けた（true）か外した（false）もの。付けた順
    minor: Vec<(String, bool)>,
    /// フックを動かした、重ねているモード
    minor_ran: Vec<String>,
    /// モードが決めた、バッファを読む言語（`define-mode` の `grammar`。モードが変われば `lang` を決め直す）
    mode_grammar: Option<&'static Lang>,
    /// editorconfig の字下げ（言語を決めるときに読む）
    indent_ec: settings::IndentEc,
    /// 拡張が付けた色（`put-face!`）
    ext_faces: Option<ext::Faces>,
    /// 拡張が行の下に挟んだ注記（`put-annotation!`）
    notes: Option<annot::Notes>,
    /// 折りたたんでいる行（`fold-lines!`）
    folds: Option<folds::Folds>,
    /// 場所の一覧（`*xref*`、診断の一覧）なら、その項目
    locs: Option<loclist::LocList>,
    /// Markdown のプレビューなら、その状態
    preview: Option<preview::PreviewBuf>,
    /// CSV / TSV なら、その状態（列をそろえて見せる）
    csv: Option<csv::Csv>,
}

/// 数引数（C-u、M-数字）
#[derive(Clone, Copy, Debug, Default)]
struct Arg {
    value: Option<i64>,
    /// C-u の回数（数字が無いとき 4^n）
    universal: u32,
    neg: bool,
}

impl Arg {
    fn count(&self) -> i64 {
        // C-u - と M-- は -1（emacs と同じ）
        let v = self.value.unwrap_or(if self.universal > 0 && !self.neg { 4i64.pow(self.universal) } else { 1 });
        if self.neg { -v } else { v }
    }

    fn describe(&self) -> String {
        match (self.value, self.neg) {
            (Some(v), true) => format!("C-u -{v}-"),
            (Some(v), false) => format!("C-u {v}-"),
            (None, true) => "C-u --".into(),
            (None, false) => format!("C-u {}-", 4i64.pow(self.universal.max(1))),
        }
    }
}

/// 端末の背景の明暗（テーマの "auto"）
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Background {
    Unknown,
    Asked,
    Known {
        dark: bool,
    },
    /// 分かっているが、尋ね直す
    Again {
        dark: bool,
    },
}

pub struct View {
    pub term: TermInfo,
    /// 表示しているバッファ
    pub buf: u32,
    /// バッファごとのポイント（そのバッファの Buffer::MARKS の Anchor）
    points: HashMap<u32, AnchorId>,
    /// C-n / C-p で保つ列（表示上の桁）
    goal: Option<usize>,
    top: Top,
    /// 横のスクロール（左に隠れている桁の数。折り返さずに描くウィンドウだけ）
    hscroll: usize,
    /// 横に送ったときのポイント。ここから動くまでは、ポイントが見えなくても、横のスクロールを合わせ直さない
    /// （短い行にポイントがあっても、右の方を読めるように）
    hscroll_held: Option<usize>,
    /// ウィンドウの上に出している、固定の行（描く前に決める）
    header: window::Header,
    /// マルチカーソルの、主のカーソル（ポイント）のほか
    cursors: cursors::Cursors,
    /// 前に送った画面。None なら次は全体を送る
    last: Option<Vec<Row>>,
    /// マウスでドラッグしているもの
    drag: Option<mouse::Drag>,
    /// マウスで指した所（ウィンドウ、ウィンドウの中の行と桁）。mouse-set-point などのコマンドが読む
    mouse_at: Option<(usize, usize, usize)>,
    /// 続けて押した回数を数えるための、前に押した時刻、所とボタン、回数
    clicks: Option<mouse::Clicks>,
    /// ウィンドウの外まで引いている間、続けてスクロールするための、次の時刻とマウスの所
    drag_scroll: Option<(Instant, usize, usize)>,
    /// 最後にマウスで押した所（画面の桁と行。メニューを出す所）
    menu_at: Option<(usize, usize)>,
    /// 右クリックのメニュー
    menu: Option<menu::Menu>,
    /// 補完の小窓を描いた所（画面の四角と、いちばん上の候補の番号）
    popup_at: Option<(window::Rect, usize)>,
    /// クライアントに送った「マウスを使うか」（送る前は None）
    mouse_sent: Option<bool>,
    /// 端末に送った画像（Markdown のプレビュー）
    imgs: preview::ImageSlots,
    pub ack: u64,
    sent_ack: u64,
    last_cursor: Option<(u16, u16)>,
    /// 前に送った、カーソルの見せ方とキーの行き先（埋め込みの端末）
    last_hint: (CursorLook, KeyMode),
    /// 打ちかけのキー（プレフィックス）
    keys: Vec<KeyEv>,
    /// ESC を押した（次のキーを M- にする）
    meta: bool,
    /// C-q を押した（次のキーをそのまま入れる）
    quoted: bool,
    /// 続けて打てるキーの一覧（待っているところか、出しているところ）
    which: Option<whichkey::WhichKey>,
    /// 次に打つ文字を受け取る、拡張のコマンド（`read-key!`）と、受け取った文字（`typed-key`）
    reading: Option<String>,
    typed: Option<char>,
    /// キーボードマクロの記録
    kmacro: kmacro::KmacroRec,
    /// C-h k を押した（次のキーのコマンドを見せる）
    describing: bool,
    arg: Option<Arg>,
    /// M-x に付けた数引数（選んだコマンドに渡す）
    mx_arg: Option<Arg>,
    /// 直前のコマンド（kill の追記、yank-pop、C-l の繰り返しなどに使う）
    last_cmd: Option<Cmd>,
    /// C-l を続けて押した回数
    recenter_cycle: u8,
    mini: Option<Mini>,
    /// インクリメンタルサーチ
    isearch: Option<isearch::Isearch>,
    /// ウィンドウの分割（buf、points、goal、top などは選んでいるウィンドウのもの）
    wins: window::Windows,
    /// 最後にキーを打った時（Editor の tick。MCP の「いま使っているクライアント」を決める）
    last_input: u64,
    /// 尋ねながら置き換えている途中（M-%）
    replace: Option<replace::Replace>,
    /// 置き換えの文字列を読んでいる間に見せる、一致と、置き換えた後の文字列
    replace_preview: Option<replace::Preview>,
    /// エコー領域
    pub echo: String,
    /// 直前に表示していたバッファ（C-x b の既定値）
    prev_buf: Option<u32>,
    /// このビューの設定（端末のプロファイルを当てはめたもの）
    pub settings: Settings,
    /// クライアントに送った色（クライアントは既定の色から始める）
    palette: Palette,
    /// M-x load-theme で選んだテーマ（設定の colors.theme より先に使う）
    theme: Option<String>,
    /// 端末の背景の色を尋ねたところ（テーマが "auto" のとき）
    background: Background,
    /// `--wait` で開いて、編集が終わるのを待っているファイル
    wait: Vec<server::WaitFile>,
    /// `--preview` で開いて、まだプレビューを出していないファイル（開くかを尋ねている間、待つ）
    want_preview: Vec<PathBuf>,
    /// ファイラーを動かして、終わるのを待っている（始めた場所。選んだパスが相対のときに使う）
    filer_pending: Option<PathBuf>,
    /// 補完の小窓
    popup: Option<capf::Popup>,
    /// 返事を待っている補完の頼み
    comp_req: Option<capf::Request>,
    /// 入れた候補の、ほかの所の編集の問い合わせ
    comp_resolve: Option<capf::Resolve>,
    /// 補完を頼む時刻（自動で出すとき）
    comp_at: Option<(std::time::Instant, capf::Trigger)>,
    /// スニペットの欄を移っている
    snippet: Option<snippet::Session>,
    /// 返事を待っている、定義や参照の頼み
    xref_req: Option<xref::XrefReq>,
    /// M-, で戻る場所（バッファと、その Buffer::MARKS の Anchor）
    xref_back: Vec<(u32, AnchorId)>,
    /// 返事を待っている、説明（hover）の頼み
    hover_req: Option<hover::HoverReq>,
    /// 説明を自動で頼む時刻
    hover_at: Option<std::time::Instant>,
    /// 説明の小窓（C-h .）
    hover_popup: Option<hover::HoverPopup>,
    /// 名前の変更の、返事を待っている頼み
    rename_req: Option<rename::RenameReq>,
    /// 引数のヒント: 返事を待っている頼み、出しているもの、頼んでいる間に変わったか
    sig_req: Option<signature::SigReq>,
    sig: Option<signature::Sig>,
    sig_dirty: bool,
}

impl View {
    fn text_rows(&self) -> usize {
        // 描いている（選んでいる）ウィンドウの高さから、モードラインの 1 行と、固定の見出しの行を引く
        self.win_rect().h.saturating_sub(1 + self.header_rows()).max(1)
    }

    /// 本文の上の、固定の行（ヘッダーラインと、CSV の見出し）の数
    fn header_rows(&self) -> usize {
        usize::from(self.header.line) + usize::from(self.header.csv)
    }

    /// completion の候補に使う行の数
    fn mini_rows(&self) -> usize {
        let avail = complete::available_rows(self.term.rows as usize);
        self.mini.as_ref().and_then(|m| m.comp.as_ref()).map_or(0, |c| c.height.min(avail))
    }
}

pub struct Editor {
    pub bufs: BTreeMap<u32, BufEntry>,
    next_buf: u32,
    pub views: BTreeMap<u32, View>,
    keymap: Keymap,
    /// 差分のバッファの中だけで使うキー
    diff_keymap: Keymap,
    /// 履歴のバッファの中だけで使うキー
    log_keymap: Keymap,
    /// comint（M-x shell）のバッファの中だけで使うキー
    shell_keymap: Keymap,
    /// 埋め込みの端末のバッファのキー（いつも、コピーモード、終わった後）
    vterm_keymaps: [Keymap; 3],
    /// 埋め込みの端末: いま届いたキーに Shift が付いているかと、最後に届いたキー
    vterm_shift: bool,
    vterm_last: (KeyEv, bool),
    /// 場所の一覧（`*xref*`、診断の一覧）のバッファの中だけで使うキー
    locs_keymap: Keymap,
    preview_keymap: Keymap,
    /// CSV / TSV のバッファのキー
    csv_keymap: Keymap,
    document_keymap: Keymap,
    scheme_keymap: Keymap,
    org_keymap: Keymap,
    /// 矩形の選択の間のキー
    rect_keymap: Keymap,
    /// 拡張（Steel。§4-5）
    pub ext: ext::Ext,
    /// comint: 出力が届いたら起こしてもらう口（lib.rs が設定する）
    comint_wake: Option<crate::comint::Wake>,
    /// comint: 起こしてから poll_comint を呼ぶまでの間（何度も起こさない）
    comint_pending: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// comint: シェル統合のファイルを置くフォルダ
    comint_files: PathBuf,
    /// comint: シェルに足す環境変数（テストで HOME を差し替える）
    comint_env: Vec<(std::ffi::OsString, Option<std::ffi::OsString>)>,
    /// 中の端末とシェルに付けた番号と、そのバッファ（`syake --edit` が、どの端末から来たかを知る）
    inside: HashMap<u64, u32>,
    /// 中の端末の `syake --edit` が、編集が終わるのを待っているファイル
    outer_edits: Vec<server::OuterEdit>,
    /// comint: 入力の履歴のフォルダ（lib.rs が設定する。テストでは無いか、一時的なフォルダ）
    pub(crate) comint_history_dir: Option<PathBuf>,
    kill_ring: Vec<String>,
    /// キーボードマクロ
    kmacro: kmacro::Kmacro,
    /// yank-pop で次に使う kill ring の位置
    yank_idx: usize,
    /// コマンドをカーソルごとに動かしている間
    each_cursor: bool,
    /// 直前のコマンドが文字の入力なら、そのビューとバッファと、続けて入力した数
    typing: Option<(u32, u32, usize)>,
    /// ディレクトリの監視（テストでは None）
    pub watcher: Option<DirWatcher>,
    /// ファイルを開くときの既定のディレクトリ（ファイルの無いバッファで使う。プロジェクトのルート）
    default_dir: PathBuf,
    /// ミニバッファの履歴（入力の種類ごと。ファイルから読んだ種類は [`Editor::history_loaded`] に入れる）
    history: HashMap<String, Vec<String>>,
    /// 履歴をファイルから読んだ種類
    history_loaded: std::collections::HashSet<String>,
    /// ミニバッファの履歴のフォルダ（lib.rs が設定する。テストでは無いか、一時的なフォルダ）
    pub(crate) minibuffer_history_dir: Option<PathBuf>,
    /// 最近使ったファイル（古い順。まだ読んでいなければ None）
    recent: Option<Vec<String>>,
    /// 最近使ったファイルを残すファイル（lib.rs が設定する。テストでは無いか、一時的なファイル）
    pub(crate) recent_file: Option<PathBuf>,
    /// undo の履歴を残すフォルダ（lib.rs が設定する。テストでは無いか、一時的なフォルダ）
    pub(crate) undo_dir: Option<PathBuf>,
    /// いまは最近使ったファイルに数えない（`--wait` のファイルを開いている間）
    recent_hold: bool,
    /// 自動保存（テストでは None のことが多い）
    pub autosave: Option<AutoSave>,
    /// バッファを表示するたびに増やす（BufEntry::shown_at）
    tick: u64,
    /// 前回の置き換えの組（M-% で何も打たずに RET したときに使う）
    /// 前回の置き換えの組（0 は文字列、1 は正規表現）
    replace_last: [Option<(String, String)>; 2],
    /// 設定のファイル（ユーザー、プロジェクトの順。テストでは空）
    config_paths: Vec<PathBuf>,
    config: Config,
    /// 最後に読もうとしたときの、設定のファイルの中身のハッシュ（エラーでも、同じ中身なら読み直さない）
    config_seen: Vec<(PathBuf, Option<u64>)>,
    /// 読んだテーマ（名前 → 色か、読めない理由。設定のフォルダのテーマが変われば捨てる）
    themes: HashMap<String, Result<Palette, String>>,
    /// 設定のフォルダのテーマのファイルの印（[`crate::theme::stamp`]）
    themes_seen: Vec<(String, u64)>,
    /// 読めないことを知らせたテーマ（同じことを描くたびに知らせない）
    themes_reported: HashSet<String>,
    /// ファイルの種類ごとのアイコン（同梱の表に、設定のフォルダの icons.toml を重ねたもの）
    icons: crate::icons::Icons,
    /// 使っている画面の言語と、設定のフォルダの訳のファイルの中身（ハッシュ）
    language_seen: Option<(syake_i18n::Lang, Option<u64>)>,
    /// 設定のフォルダの icons.toml の中身のハッシュ（変わったら読み直す）
    icons_seen: Option<u64>,
    /// 起動のときの設定のエラー（最初につないだクライアントに知らせる）
    config_error: Option<String>,
    /// 全体の設定（term の条件の無いプロファイルまでを当てはめたもの）
    pub global: Settings,
    /// このバックエンドのプロジェクトのルート（残っている自動保存を知らせるときに使う）
    pub project: Option<PathBuf>,
    /// フォルダごとの、プロジェクトの名前（ルートのフォルダの名前。モードラインに出す。探すのは 1 度だけ）
    project_names: HashMap<PathBuf, Option<(String, PathBuf)>>,
    /// 構文のハイライト（文法を探す場所は、編集スレッドが決める。テストでは探さない）
    pub(crate) highlighter: Highlighter,
    /// `--wait` の編集が終わったビューと、取りやめたか（編集スレッドがクライアントに知らせる）
    pub finished: Vec<(u32, bool)>,
    /// クライアントに頼むファイラーの起動（ビューと頼み。編集スレッドがクライアントに送る）
    pub filer_requests: Vec<(u32, filer::FilerRequest)>,
    /// いま出そうとしているファイラーに足す環境変数（拡張の `filer-env` で読む）
    filer_env: Vec<(String, String)>,
    /// テストで、yazi に C-g を足した設定のフォルダを作る場所（無ければ作らない）
    #[cfg(test)]
    pub test_yazi_config: Option<std::path::PathBuf>,
    /// 端末のペインで動かすファイラー（拡張の `filer-run`。専用のスレッドで動かす。§5-8）
    pub filer_jobs: crate::filer::FilerJobs,
    /// OS のクリップボード（kill ring とつなぐ）
    pub clipboard: crate::clipboard::Clipboard,
    /// 端末のクリップボードに書いてもらう内容（OSC 52。クライアントごとに最後のものだけ）
    pub osc52: Vec<(u32, String)>,
    /// シェルのコマンド（M-!、M-|、M-&。裏のスレッドで動かす）と、動いているものの出力の受け先
    pub shell: crate::shell::ShellJobs,
    shell_runs: HashMap<u64, shell::ShellRun>,
    /// プロジェクト全体の検索（C-x p g。裏のスレッドで探す）と、待っているもの
    pub(crate) grep: crate::grep::GrepJobs,
    search_run: Option<psearch::SearchRun>,
    /// 途中でやめたので、そのことを拡張に知らせるもの
    search_stopped: Vec<psearch::SearchRun>,
    /// MCP の保存の承認を待っているもの（届いた順）
    approvals: Vec<mcp::Approval>,
    next_approval: u64,
    /// ターミナルアダプタの呼び出し（編集スレッドが用意する。テストでは偽物の端末を使う）
    pub(crate) term: crate::term::TermJobs,
    /// 送り先のペインの記憶（テストでは書き出さない）
    pub(crate) send_targets: send::Targets,
    /// git の処理（編集スレッドが用意する。テストでは、指定しなければ使わない）
    pub(crate) git: crate::git::GitJobs,
    /// LSP のサーバーの起動と、届いたもの（編集スレッドが起こしてもらう関数を付ける）
    pub(crate) lsp: crate::lsp::Hub,
    /// 動かしている LSP のサーバー
    servers: HashMap<lsp::ServerKey, lsp::Server>,
    /// 見つからなかった LSP のサーバーのコマンド（*Messages* に 1 度だけ知らせる）
    lsp_missing: HashSet<String>,
    /// サーバーを先に起動した（lsp.prestart。1 度だけ）
    lsp_prestarted: bool,
    /// 定義へ移ってファイルを開いている間だけ: ルートの外のファイルをつなぐサーバー
    lsp_foreign: Option<lsp::ServerKey>,
    /// 信頼したプロジェクトの設定（テストでは書き出さない）
    pub(crate) trust: crate::trust::TrustStore,
}

/// キーを、表の順に引く（見つかった表の番号と、引いた結果）。そのバッファだけのキーの途中（calendar-mode の `g d`
/// など）も、全体より先に引く
fn lookup_in(maps: &[(String, &Keymap)], keys: &[KeyEv]) -> (usize, Lookup) {
    maps.iter()
        .enumerate()
        .find_map(|(i, (_, m))| match m.lookup(keys) {
            Lookup::None => None,
            r => Some((i, r)),
        })
        .unwrap_or((maps.len(), Lookup::None))
}

impl Editor {
    pub fn new(default_dir: PathBuf) -> Self {
        let mut ed = Self {
            bufs: BTreeMap::new(),
            next_buf: 1,
            views: BTreeMap::new(),
            keymap: Keymap::default(),
            diff_keymap: Keymap::from_table(keymap::DIFF_KEYS).with_ext_table(keymap::DIFF_EXT_KEYS),
            log_keymap: Keymap::from_table(keymap::LOG_KEYS),
            locs_keymap: Keymap::from_table(keymap::LOCS_KEYS),
            preview_keymap: Keymap::from_table(keymap::PREVIEW_KEYS).with_ext_table(keymap::PREVIEW_EXT_KEYS),
            csv_keymap: Keymap::from_ext_table(keymap::CSV_KEYS),
            document_keymap: Keymap::from_table(keymap::DOCUMENT_CMDS).with_ext_table(keymap::DOCUMENT_KEYS),
            scheme_keymap: Keymap::from_ext_table(keymap::SCHEME_KEYS),
            org_keymap: Keymap::from_ext_table(keymap::ORG_KEYS),
            rect_keymap: Keymap::from_ext_table(keymap::RECT_MARK_KEYS),
            shell_keymap: Keymap::from_table(keymap::SHELL_KEYS),
            vterm_keymaps: [
                Keymap::from_table(keymap::VTERM_KEYS),
                Keymap::from_table(keymap::VTERM_COPY_KEYS).with_ext_table(keymap::VTERM_COPY_EXT_KEYS),
                Keymap::from_table(keymap::VTERM_EXITED_KEYS),
            ],
            vterm_shift: false,
            vterm_last: (KeyEv::ch(' '), false),
            ext: ext::Ext::default(),
            comint_wake: None,
            comint_pending: Default::default(),
            comint_files: syake_protocol::dirs::runtime_dir().join("shell-integration"),
            comint_env: Vec::new(),
            inside: HashMap::new(),
            outer_edits: Vec::new(),
            comint_history_dir: None,
            kill_ring: Vec::new(),
            kmacro: Default::default(),
            yank_idx: 0,
            each_cursor: false,
            typing: None,
            watcher: None,
            default_dir,
            history: HashMap::new(),
            history_loaded: std::collections::HashSet::new(),
            minibuffer_history_dir: None,
            recent: None,
            recent_file: None,
            recent_hold: false,
            undo_dir: None,
            autosave: None,
            tick: 0,
            replace_last: [None, None],
            config_paths: Vec::new(),
            config: Config::default(),
            config_seen: Vec::new(),
            themes: HashMap::new(),
            themes_seen: Vec::new(),
            icons: crate::icons::Icons::load(None).0,
            icons_seen: None,
            language_seen: None,
            themes_reported: HashSet::new(),
            config_error: None,
            global: Settings::default(),
            project: None,
            project_names: HashMap::new(),
            highlighter: Highlighter::new(Vec::new()),
            finished: Vec::new(),
            filer_requests: Vec::new(),
            filer_env: Vec::new(),
            #[cfg(test)]
            test_yazi_config: None,
            filer_jobs: Default::default(),
            clipboard: Default::default(),
            osc52: Vec::new(),
            shell: Default::default(),
            shell_runs: HashMap::new(),
            grep: Default::default(),
            search_run: None,
            search_stopped: Vec::new(),
            approvals: Vec::new(),
            next_approval: 0,
            term: Default::default(),
            send_targets: Default::default(),
            git: Default::default(),
            lsp: Default::default(),
            servers: HashMap::new(),
            lsp_missing: HashSet::new(),
            lsp_prestarted: false,
            lsp_foreign: None,
            trust: Default::default(),
        };
        ed.language_check();
        ed.create_buffer(SCRATCH, Buffer::from_text(&welcome()));
        ed
    }

    // -----------------------------------------------------------------------
    // バッファ
    // -----------------------------------------------------------------------

    /// バッファを作る（名前は重ならないようにする）
    fn create_buffer(&mut self, name: &str, mut buf: Buffer) -> u32 {
        let id = self.next_buf;
        self.next_buf += 1;
        let point = buf.create_anchor(Buffer::MARKS, 0, Bias::Left);
        let mark = buf.create_anchor(Buffer::MARKS, 0, Bias::Left);
        let name = self.unique_name(name);
        let version = buf.version();
        let e = BufEntry {
            id,
            name,
            buf,
            file: None,
            point,
            mark,
            mark_set: false,
            mark_active: false,
            rect_mark: false,
            read_only: false,
            as_version: version,
            seen: version,
            changed_at: None,
            has_autosave: false,
            shown_at: 0,
            lang: None,
            syntax: None,
            diff: None,
            reviewed_at: None,
            reviewed_gen: 0,
            unreviewed_external: false,
            git: None,
            log: None,
            own_settings: Vec::new(),
            local: Default::default(),
            overlay: None,
            lsp: None,
            lsp_foreign: None,
            comint: None,
            vterm: None,
            ext_mode: None,
            ext_label: None,
            mode_ran: None,
            lang_ran: None,
            minor: Vec::new(),
            minor_ran: Vec::new(),
            mode_grammar: None,
            indent_ec: Default::default(),
            locs: None,
            preview: None,
            csv: None,
            ext_faces: None,
            notes: None,
            folds: None,
        };
        self.bufs.insert(id, e);
        id
    }

    /// 重ならない名前（`a.txt`、`a.txt<2>` …）
    fn unique_name(&self, name: &str) -> String {
        let taken = |n: &str| self.bufs.values().any(|b| b.name == n);
        if !taken(name) {
            return name.to_string();
        }
        (2..).map(|i| format!("{name}<{i}>")).find(|n| !taken(n)).expect("いつかは空く")
    }

    pub fn buffer_by_name(&self, name: &str) -> Option<u32> {
        self.bufs.values().find(|b| b.name == name).map(|b| b.id)
    }

    /// ビューが表示しているバッファ
    pub fn cur(&self, id: u32) -> &BufEntry {
        &self.bufs[&self.views[&id].buf]
    }

    fn cur_mut(&mut self, id: u32) -> &mut BufEntry {
        let b = self.views[&id].buf;
        self.bufs.get_mut(&b).expect("ビューは生きているバッファを表示する")
    }

    /// ビュー `id` にバッファ `b` を表示する
    fn switch_to(&mut self, id: u32, b: u32) {
        let old = self.views[&id].buf;
        if old == b {
            return;
        }
        // 離れるバッファのポイントを、バッファのポイントとして覚える
        let p = self.point(id);
        let e = self.bufs.get_mut(&old).expect("生きている");
        e.buf.move_anchor(Buffer::MARKS, e.point, p);
        let e = self.bufs.get_mut(&b).expect("呼んだ側で確かめた");
        let start = e.buf.anchor(Buffer::MARKS, e.point);
        let v = self.views.get_mut(&id).expect("呼んだ側で確かめた");
        v.points.entry(b).or_insert_with(|| e.buf.create_anchor(Buffer::MARKS, start, Bias::Left));
        v.prev_buf = Some(old);
        v.buf = b;
        v.goal = None;
        v.top = Top::default();
        v.hscroll = 0;
        v.hscroll_held = None;
        v.isearch = None;
        v.replace = None;
        self.typing = None;
        self.tick += 1;
        e.shown_at = self.tick;
        let p = self.point(id);
        self.csv_sync(id);
        self.recenter_if_needed(id, p);
        self.vterm_shown(id);
        self.note_recent(id, b);
    }

    /// 別のバッファ（直前に表示していたもの、無ければ最近作ったもの。文書のプレビューは、ほかに無いときだけ）
    fn other_buffer(&self, id: u32, except: u32) -> Option<u32> {
        let v = &self.views[&id];
        v.prev_buf
            .filter(|b| *b != except && self.bufs.contains_key(b))
            .or_else(|| {
                let plain = |b: &u32| self.bufs[b].name != MESSAGES && self.bufs[b].preview.is_none();
                self.bufs.keys().rev().copied().find(|b| *b != except && plain(b))
            })
            .or_else(|| self.bufs.keys().rev().copied().find(|b| *b != except))
    }

    /// バッファを閉じる（未保存かどうかは呼んだ側で確かめる）
    fn kill_buffer_now(&mut self, b: u32) {
        // その出力を受けているシェルのコマンドを止める
        self.shell_buffer_killed(b);
        // comint のシェルを止める
        self.comint_buffer_killed(b);
        self.vterm_buffer_killed(b);
        self.ext_buffer_killed(b);
        // そのファイルを --wait で待っているクライアントには、終わったことにする
        self.wait_buffer_killed(b);
        // 最後の 1 つなら *scratch* を作る（名前は閉じた後で付ける）
        let new = (self.bufs.len() == 1).then(|| self.create_buffer("", Buffer::new()));
        let ids: Vec<u32> = self.views.keys().copied().collect();
        for id in ids {
            // どのウィンドウでも
            self.for_each_window(id, |ed, id| {
                if ed.views[&id].buf == b {
                    let other = ed.other_buffer(id, b).expect("ほかにもある");
                    ed.switch_to(id, other);
                }
                let v = ed.views.get_mut(&id).expect("ある");
                v.points.remove(&b);
                if v.prev_buf == Some(b) {
                    v.prev_buf = None;
                }
            });
        }
        self.lsp_detach(b, true);
        let e = self.bufs.remove(&b).expect("呼んだ側で確かめた");
        // 変更を捨てたので、自動保存も消す
        if let (true, Some(f), Some(a)) = (e.has_autosave, &e.file, &self.autosave) {
            a.remove(&f.path);
        }
        if let Some(n) = new {
            let name = self.unique_name(SCRATCH);
            self.bufs.get_mut(&n).expect("作った").name = name;
        }
        self.update_watch();
    }

    pub fn total_lines(&self) -> usize {
        self.bufs.values().map(|b| b.buf.line_count()).sum()
    }

    // -----------------------------------------------------------------------
    // ビュー
    // -----------------------------------------------------------------------

    pub fn add_view(&mut self, id: u32, term: TermInfo) {
        let settings = self.config.resolve(&Ctx::for_term(term.term_program.as_deref())).0;
        let b = self.buffer_by_name(SCRATCH).or_else(|| self.bufs.keys().next().copied()).expect("1 つはある");
        let e = self.bufs.get_mut(&b).expect("ある");
        let start = e.buf.anchor(Buffer::MARKS, e.point);
        let point = e.buf.create_anchor(Buffer::MARKS, start, Bias::Left);
        let v = View {
            term,
            buf: b,
            points: HashMap::from([(b, point)]),
            goal: None,
            top: Top::default(),
            hscroll: 0,
            hscroll_held: None,
            header: Default::default(),
            cursors: Default::default(),
            last: None,
            drag: None,
            mouse_at: None,
            clicks: None,
            drag_scroll: None,
            menu_at: None,
            menu: None,
            popup_at: None,
            mouse_sent: None,
            imgs: preview::ImageSlots::default(),
            ack: 0,
            sent_ack: 0,
            palette: Palette::default(),
            theme: None,
            background: Background::Unknown,
            last_cursor: None,
            last_hint: Default::default(),
            keys: Vec::new(),
            meta: false,
            quoted: false,
            which: None,
            reading: None,
            typed: None,
            kmacro: Default::default(),
            describing: false,
            arg: None,
            mx_arg: None,
            last_cmd: None,
            recenter_cycle: 0,
            mini: None,
            isearch: None,
            wins: window::Windows::default(),
            last_input: 0,
            replace: None,
            replace_preview: None,
            echo: String::new(),
            prev_buf: None,
            settings,
            wait: Vec::new(),
            want_preview: Vec::new(),
            filer_pending: None,
            popup: None,
            comp_req: None,
            comp_resolve: None,
            comp_at: None,
            snippet: None,
            xref_req: None,
            xref_back: Vec::new(),
            hover_req: None,
            hover_at: None,
            hover_popup: None,
            rename_req: None,
            sig_req: None,
            sig: None,
            sig_dirty: false,
        };
        self.tick += 1;
        self.bufs.get_mut(&b).expect("ある").shown_at = self.tick;
        self.views.insert(id, v);
        let pending = self.pending_autosaves();
        if !pending.is_empty() {
            let names: Vec<String> = pending.iter().map(|p| files::file_name(p)).collect();
            for p in &pending {
                self.log_message(&tr!("An auto-save file exists: {path}", path = self.show_path(p)));
            }
            let msg = tr!(
                "Auto-save files exist: {names} (open the file to be asked whether to recover it)",
                names = names.join(&tr!(", "))
            );
            self.views.get_mut(&id).expect("加えた").echo = msg;
        }
        if let Some(msg) = self.config_error.take() {
            self.views.get_mut(&id).expect("加えた").echo = msg;
        }
    }

    /// 描画の幅の決め方（ビューの設定から）
    pub(super) fn metrics(&self, id: u32) -> render::Metrics {
        render::Metrics::new(&self.local(id))
    }

    // -----------------------------------------------------------------------
    // 設定（§4-6）
    // -----------------------------------------------------------------------

    /// 設定のファイルを決めて読む（バックエンドの起動のとき）
    pub fn set_config_paths(&mut self, paths: Vec<PathBuf>) {
        self.config_paths = paths;
        self.reload_config(None);
        self.icons_check();
        self.update_watch();
    }

    /// 設定のファイルが変わっていれば読み直す（ファイルの監視、フォーカス、保存をきっかけに）
    pub fn check_config(&mut self) {
        if !self.config_paths.is_empty() && config::file_hashes(&self.config_paths) != self.config_seen {
            self.reload_config(None);
            // 設定のフォルダが後から作られたら、そこも監視する
            self.update_watch();
        }
        // テーマ（設定のフォルダの themes/）と、アイコンの表
        self.themes_check();
        self.icons_check();
        self.language_check();
        // 拡張（init.scm。設定と同じフォルダにある）
        self.ext_check();
    }

    /// 設定のファイルの呼び名（`i` は 0 が全体の設定、1 がプロジェクトの設定）。例: 「プロジェクトの設定（.syake/config.toml）」
    fn config_label(&self, i: usize) -> String {
        let p = &self.config_paths[i];
        if i == 0 {
            let home = std::env::home_dir().filter(|h| !h.as_os_str().is_empty());
            let shown = match home.and_then(|h| p.strip_prefix(&h).ok().map(Path::to_path_buf)) {
                Some(rest) => Path::new("~").join(rest),
                None => p.clone(),
            };
            tr!("the configuration ({path})", path = self.show_path(&shown))
        } else {
            let rest: PathBuf = p.components().rev().take(2).collect::<Vec<_>>().into_iter().rev().collect();
            tr!("the project configuration ({path})", path = self.show_path(&rest))
        }
    }

    /// マウスを使うかが、クライアントに送ったものから変わっていれば返す（描画の前に送る。設定の `editor.mouse`）
    pub fn mouse_update(&mut self, id: u32) -> Option<bool> {
        let v = self.views.get_mut(&id)?;
        let on = v.settings.mouse;
        (v.mouse_sent != Some(on)).then(|| {
            v.mouse_sent = Some(on);
            on
        })
    }

    /// 設定のフォルダのテーマの置き場（`<設定のフォルダ>/themes`。テストで設定のファイルが無ければ無い）
    pub(super) fn theme_dir(&self) -> Option<PathBuf> {
        Some(self.config_paths.first()?.parent()?.join("themes"))
    }

    /// テーマを読む（読んだものは覚えておく）
    pub(super) fn theme_palette(&mut self, name: &str) -> Result<Palette, String> {
        if let Some(r) = self.themes.get(name) {
            return r.clone();
        }
        let r = crate::theme::load(name, self.theme_dir().as_deref());
        self.themes.insert(name.to_string(), r.clone());
        r
    }

    /// ビューで使うテーマの名前（M-x load-theme で選んだものか、設定の colors.theme）。"auto" なら、端末の背景の
    /// 明暗で決めたもの
    pub(super) fn theme_name(&self, id: u32) -> Option<String> {
        let v = self.views.get(&id)?;
        let name = v.theme.as_ref().unwrap_or(&v.settings.color_theme);
        Some(match v.background {
            _ if name != crate::theme::AUTO => name.clone(),
            Background::Known { dark: false } | Background::Again { dark: false } => {
                v.settings.color_theme_light.clone()
            }
            _ => v.settings.color_theme_dark.clone(),
        })
    }

    fn theme_is_auto(&self, id: u32) -> bool {
        self.views.get(&id).is_some_and(|v| v.theme.as_ref().unwrap_or(&v.settings.color_theme) == crate::theme::AUTO)
    }

    /// 端末の背景の色を、いま尋ねるか（尋ねたことを覚える）
    pub fn background_ask(&mut self, id: u32) -> bool {
        let auto = self.theme_is_auto(id);
        let Some(v) = self.views.get_mut(&id).filter(|_| auto) else { return false };
        match v.background {
            Background::Unknown => v.background = Background::Asked,
            Background::Again { dark } => v.background = Background::Known { dark },
            Background::Asked | Background::Known { .. } => return false,
        }
        true
    }

    /// 初めの答えを待っているか（待つ間は描かない）
    pub fn background_pending(&self, id: u32) -> bool {
        self.theme_is_auto(id) && self.views.get(&id).is_some_and(|v| v.background == Background::Asked)
    }

    /// 端末の背景の色が分かった（分からなければ、暗いとみなす）
    pub fn set_background(&mut self, id: u32, color: Option<(u8, u8, u8)>) {
        let dark = color.is_none_or(|(r, g, b)| 299 * u32::from(r) + 587 * u32::from(g) + 114 * u32::from(b) < 128_000);
        if let Some(v) = self.views.get_mut(&id) {
            v.background = Background::Known { dark };
        }
    }

    /// 次に描くときに、尋ね直す
    pub fn background_recheck(&mut self, id: u32) {
        if let Some(v) = self.views.get_mut(&id)
            && let Background::Known { dark } = v.background
        {
            v.background = Background::Again { dark };
        }
    }

    /// 設定のフォルダのテーマのファイルが変わっていれば、読み直す（描く前に色を組み立て直す）
    fn themes_check(&mut self) {
        let now = crate::theme::stamp(self.theme_dir().as_deref());
        if now != self.themes_seen {
            self.themes_seen = now;
            self.themes.clear();
            self.themes_reported.clear();
        }
    }

    /// 設定のフォルダのアイコンの表（テストで設定のファイルが無ければ無い）
    fn icons_file(&self) -> Option<PathBuf> {
        Some(crate::icons::user_file(self.config_paths.first()?.parent()?))
    }

    /// 設定のフォルダのアイコンの表が変わっていれば、読み直す（読めなければ知らせて、同梱のものだけにする）
    fn icons_check(&mut self) {
        let file = self.icons_file();
        let now = file.as_ref().and_then(|p| std::fs::read(p).ok()).map(|b| crate::file::hash(&b));
        if now == self.icons_seen {
            return;
        }
        self.icons_seen = now;
        let (icons, err) = crate::icons::Icons::load(file.as_deref());
        self.icons = icons;
        if let Some(msg) = err {
            self.log_message(&msg);
            if self.views.is_empty() {
                self.config_error.get_or_insert(msg);
            } else {
                self.echo_all(msg);
            }
        }
    }

    /// 設定のフォルダの訳のフォルダ（`messages/`）
    pub(super) fn messages_dir(&self) -> Option<PathBuf> {
        Some(self.config_paths.first()?.parent()?.join("messages"))
    }

    /// 画面の言語（設定の display.language）か、設定のフォルダの訳が変わっていれば、読み直す
    pub(super) fn language_check(&mut self) {
        #[cfg(test)]
        if self.language_seen.is_none() {
            crate::test_ja();
        }
        // テストは、動かす環境の言語によらず日本語にする
        let setting = if cfg!(test) && self.global.language == "auto" { "ja" } else { &self.global.language };
        let lang = syake_i18n::Lang::from_setting(setting);
        let file = self.config_paths.first().and_then(|p| p.parent()).map(|d| syake_i18n::user_file(d, lang));
        let now = file.as_ref().and_then(|p| std::fs::read(p).ok()).map(|b| crate::file::hash(&b));
        if self.language_seen == Some((lang, now)) {
            return;
        }
        self.language_seen = Some((lang, now));
        let (catalog, err) = syake_i18n::Catalog::load(lang, file.as_deref());
        if cfg!(test) {
            syake_i18n::set_in_thread(catalog)
        } else {
            syake_i18n::set(catalog)
        }
        if let Some(e) = err {
            let msg = syake_i18n::tr!("Cannot read the translations: {error}", error = e);
            self.log_message(&msg);
            if self.views.is_empty() {
                self.config_error.get_or_insert(msg);
            } else {
                self.echo_all(msg);
            }
        }
    }

    /// ビューの端末でアイコンを出せるなら、その表（設定の display.nerd_font_available）
    pub(super) fn view_icons(&self, id: u32) -> Option<&crate::icons::Icons> {
        self.views.get(&id).filter(|v| v.settings.nerd_font_available).map(|_| &self.icons)
    }

    /// バッファのアイコン（ファイルならその種類、ほかはモード）
    pub(super) fn buffer_icon(&self, icons: &crate::icons::Icons, b: u32) -> Option<crate::icons::Icon> {
        match self.bufs.get(&b)?.file.as_ref() {
            Some(f) => icons.file(&files::file_name(&f.path)),
            None => icons.mode(&self.ext_mode_name(b)),
        }
        .cloned()
    }

    /// 描くときの色が、クライアントに送ったものから変わっていれば返す（描画の前に送る。設定の `colors.*`）
    pub fn palette_update(&mut self, id: u32) -> Option<Palette> {
        let name = self.theme_name(id)?;
        let mut p = match self.theme_palette(&name) {
            Ok(p) => p,
            Err(msg) => {
                // 読めなければ default にして、1 度だけ知らせる
                if self.themes_reported.insert(name.clone()) {
                    self.log_message(&msg);
                    self.echo(id, msg);
                }
                Palette::base()
            }
        };
        let v = self.views.get_mut(&id)?;
        let s = &v.settings;
        // テーマの色を、[colors] の色で 1 つずつ上書きする
        for (f, t) in [
            (face::COMMENT, &s.color_comment),
            (face::STRING, &s.color_string),
            (face::KEYWORD, &s.color_keyword),
            (face::FUNCTION, &s.color_function),
            (face::TYPE, &s.color_type),
            (face::CONSTANT, &s.color_constant),
            (face::ATTRIBUTE, &s.color_attribute),
        ] {
            if let Some(rgb) = Rgb::parse(t) {
                p.faces[f as usize].fg = Some(rgb);
            }
        }
        use syake_protocol::msg::style;
        for (st, t, bg) in [
            (style::REGION, &s.color_region_bg, true),
            (style::PAREN_MATCH, &s.color_paren_match_bg, true),
            (style::PAREN_MISMATCH, &s.color_paren_mismatch_bg, true),
            (style::POPUP, &s.color_popup_bg, true),
            (style::POPUP_SELECTED, &s.color_popup_selected_bg, true),
            (style::POPUP_SELECTED, &s.color_popup_selected_fg, false),
            (style::POPUP_ANNOT, &s.color_popup_annotation_fg, false),
            (style::POPUP_MATCH, &s.color_popup_match_fg, false),
            (style::POPUP_SELECTED_MATCH, &s.color_popup_match_fg, false),
            (style::SNIPPET_FIELD, &s.color_snippet_field_bg, true),
        ] {
            if let Some(rgb) = Rgb::parse(t) {
                let l = &mut p.styles[st as usize];
                if bg { l.bg = Some(rgb) } else { l.fg = Some(rgb) }
            }
        }
        // 小窓の背景を変えたら、説明と一致した文字の背景も合わせる（derive が埋める）
        if Rgb::parse(&s.color_popup_bg).is_some() {
            p.styles[style::POPUP_ANNOT as usize].bg = None;
            p.styles[style::POPUP_MATCH as usize].bg = None;
        }
        if Rgb::parse(&s.color_popup_selected_bg).is_some() {
            p.styles[style::POPUP_SELECTED_MATCH as usize].bg = None;
        }
        p.derive();
        (p != v.palette).then(|| {
            v.palette = p.clone();
            // 色が変われば、画面全体を描き直す（変わらない行も、新しい色で）
            v.last = None;
            p
        })
    }

    /// 設定を読み直して当てはめる。エラーがあれば、どれも当てはめずに知らせる（`id` が無ければ全員に）
    pub(super) fn reload_config(&mut self, id: Option<u32>) {
        self.themes.clear();
        self.themes_reported.clear();
        self.ext_lines_changed();
        let before = std::mem::replace(&mut self.config_seen, config::file_hashes(&self.config_paths));
        // 変わったファイル（M-x reload-config などで変わっていなければ、あるファイルすべて）
        let mut changed: Vec<usize> =
            (0..self.config_seen.len()).filter(|&i| before.get(i) != self.config_seen.get(i)).collect();
        if changed.is_empty() {
            changed = (0..self.config_seen.len()).filter(|&i| self.config_seen[i].1.is_some()).collect();
        }
        let startup = self.views.is_empty();
        let loaded = Config::load_with_trust(&self.config_paths, |p, src| self.config_trusted(p, src));
        let msg = match loaded {
            Ok(cfg) => {
                self.keymap = cfg.keymap().expect("読み込むときに確かめた");
                let untrusted_before = std::mem::take(&mut self.config.untrusted);
                self.config = cfg;
                self.apply_settings();
                self.ext_after_config();
                self.lsp_reconfigure();
                // 信頼していないので外した設定が変わったら知らせる（起動のときは、最初のビューに）
                if self.config.untrusted != untrusted_before
                    && let Some(notice) = self.untrusted_notice()
                {
                    log!("{notice}");
                    self.log_message(&notice);
                    if startup {
                        self.config_error = Some(notice);
                        return;
                    }
                    match id {
                        Some(id) => self.echo(id, notice),
                        None => self.echo_all(notice),
                    }
                    return;
                }
                let files: Vec<String> = self
                    .config
                    .files
                    .iter()
                    .filter(|(_, h)| h.is_some())
                    .map(|(p, _)| p.display().to_string())
                    .collect();
                log!("設定を読んだ: {}", if files.is_empty() { tr!("(no file)") } else { files.join(", ") });
                if startup {
                    return;
                }
                let unknown = self.unknown_mode_notice().filter(|_| self.ext.ready());
                if let Some(m) = &unknown {
                    self.log_message(m);
                }
                let what: Vec<String> = changed.iter().map(|&i| self.config_label(i)).collect();
                if let Some(m) = unknown {
                    m
                } else if what.is_empty() {
                    tr!("Reloaded the configuration")
                } else {
                    tr!("Reloaded {files}", files = what.join(&tr!(" and ")))
                }
            }
            Err(errs) => {
                for e in &errs {
                    log!("設定のエラー: {e}");
                    self.log_message(&tr!("Configuration error: {error}", error = e));
                }
                let more = if errs.len() > 1 {
                    tr!(" (and {count} more; see *Messages*)", count = errs.len() - 1)
                } else {
                    String::new()
                };
                let msg = tr!(
                    "Configuration error (the previous settings are kept): {error}{more}",
                    error = errs[0].short(),
                    more
                );
                if startup {
                    self.config_error = Some(msg);
                    return;
                }
                msg
            }
        };
        match id {
            Some(id) => self.echo(id, msg),
            None => self.echo_all(msg),
        }
    }

    /// 設定のファイルを開く。無ければフォルダを作り、雛形を入れる（保存するまでファイルは作らない）
    fn find_config_file(&mut self, id: u32, path: &std::path::Path) {
        let existed = path.exists();
        if let Some(dir) = path.parent()
            && let Err(e) = std::fs::create_dir_all(dir)
        {
            self.echo(id, tr!("Cannot create {dir}: {error}", dir = self.show_path(dir), error = e));
            return;
        }
        self.find_file(id, path, false);
        let e = self.cur(id);
        if !existed && e.file.as_ref().is_some_and(|f| f.path == path) && e.buf.is_empty() {
            self.cur_mut(id).buf.edit(0..0, &config::template());
            self.set_point(id, 0);
            let name = files::file_name(path);
            self.echo(id, tr!("{name} does not exist, so a template was inserted (saving creates the file)", name));
        }
        self.update_watch();
    }

    /// 設定を、全体とそれぞれのビューに当てはめる
    fn apply_settings(&mut self) {
        self.global = self.config.resolve(&Ctx::global()).0;
        self.language_check();
        for v in self.views.values_mut() {
            v.settings = self.config.resolve(&Ctx::for_term(v.term.term_program.as_deref())).0;
            // タブの幅などが変われば、画面全体を描き直す
            v.last = None;
        }
        self.forget_all_local();
        self.kill_ring.truncate(self.global.kill_ring_max);
        self.apply_syntax_setting();
    }

    // -----------------------------------------------------------------------
    // 自動保存
    // -----------------------------------------------------------------------

    /// 未保存のファイルのバッファを、必要なら自動保存する。次に確かめる時刻を返す（無ければ None）
    pub fn autosave_tick(&mut self, now: Instant) -> Option<Instant> {
        let a = self.autosave.as_ref()?;
        let enabled = self.global.autosave;
        let idle = std::time::Duration::from_secs(self.global.autosave_idle_secs);
        let edits = self.global.autosave_edits;
        let mut next: Option<Instant> = None;
        for e in self.bufs.values_mut() {
            let Some(f) = &e.file else { continue };
            let v = e.buf.version();
            if v != e.seen {
                e.seen = v;
                e.changed_at = Some(now);
            }
            if !e.buf.is_modified() {
                // 保存した、または変更を戻した
                if std::mem::take(&mut e.has_autosave) {
                    a.remove(&f.path);
                }
                (e.as_version, e.changed_at) = (v, None);
                continue;
            }
            if v == e.as_version || !enabled {
                continue;
            }
            let due = e.changed_at.unwrap_or(now) + idle;
            if now >= due || v - e.as_version >= edits {
                a.write(&f.path, f.disk_hash, e.buf.snapshot());
                (e.as_version, e.has_autosave) = (v, true);
            } else {
                next = Some(next.map_or(due, |n| n.min(due)));
            }
        }
        next
    }

    /// 未保存の変更をすべて待たずに書き出し、書き終わるまで待つ（バックエンドを止めるとき）。書き出した数を返す
    pub fn autosave_all(&mut self) -> usize {
        let Some(a) = &self.autosave else { return 0 };
        let mut n = 0;
        for e in self.bufs.values_mut() {
            let Some(f) = &e.file else { continue };
            if e.buf.is_modified() && (e.buf.version() != e.as_version || !e.has_autosave) {
                a.write(&f.path, f.disk_hash, e.buf.snapshot());
                (e.as_version, e.has_autosave) = (e.buf.version(), true);
                n += 1;
            }
        }
        a.flush();
        n
    }

    /// 残っている自動保存のうち、このプロジェクトのファイルで、まだ開いていないもの
    fn pending_autosaves(&self) -> Vec<PathBuf> {
        let Some(a) = &self.autosave else { return Vec::new() };
        let canon = syake_protocol::project::canonical;
        let ours = self.project.as_deref().map(canon);
        let open: Vec<PathBuf> =
            self.bufs.values().filter_map(|e| Some(autosave::key_path(&e.file.as_ref()?.path))).collect();
        a.list()
            .into_iter()
            .map(|r| r.path)
            .filter(|p| !open.contains(p))
            .filter(|p| {
                let proj = syake_protocol::project::Project::for_file(p).ok();
                proj.as_ref().and_then(|x| x.root()).map(canon) == ours
            })
            .collect()
    }

    pub fn remove_view(&mut self, id: u32) {
        self.shell_view_removed(id);
        self.mcp_view_removed(id);
        let Some(mut v) = self.views.remove(&id) else { return };
        self.drop_other_windows(&mut v);
        for (b, a) in v.points {
            if let Some(e) = self.bufs.get_mut(&b) {
                if b == v.buf {
                    let p = e.buf.anchor(Buffer::MARKS, a);
                    e.buf.move_anchor(Buffer::MARKS, e.point, p);
                }
                e.buf.remove_anchor(Buffer::MARKS, a);
            }
        }
        if self.typing.is_some_and(|t| t.0 == id) {
            self.typing = None;
        }
    }

    pub fn resize(&mut self, id: u32, cols: u16, rows: u16) {
        if let Some(v) = self.views.get_mut(&id) {
            (v.term.cols, v.term.rows) = (cols, rows);
            v.last = None;
        }
    }

    pub fn ack(&mut self, id: u32, seq: u64) {
        if let Some(v) = self.views.get_mut(&id) {
            v.ack = v.ack.max(seq);
        }
    }

    /// ビューのポイント（バイトのオフセット）
    pub fn point(&self, id: u32) -> usize {
        let v = &self.views[&id];
        self.bufs[&v.buf].buf.anchor(Buffer::MARKS, v.points[&v.buf])
    }

    fn set_point(&mut self, id: u32, offset: usize) {
        let v = &self.views[&id];
        let a = v.points[&v.buf];
        self.bufs.get_mut(&v.buf).expect("生きている").buf.move_anchor(Buffer::MARKS, a, offset);
    }

    /// (行, 行の中の文字の位置)
    pub fn line_col(&self, id: u32, offset: usize) -> (usize, usize) {
        let b = &self.cur(id).buf;
        let line = b.line_of(offset);
        (line, b.slice(b.line_start(line)..offset).chars().count())
    }

    // -----------------------------------------------------------------------
    // メッセージ
    // -----------------------------------------------------------------------

    /// ビュー `id` のエコー領域に出し、*Messages* にも残す
    pub fn echo(&mut self, id: u32, text: impl Into<String>) {
        let text = text.into();
        self.log_message(&text);
        if let Some(v) = self.views.get_mut(&id) {
            v.echo = text;
        }
    }

    /// すべてのビューのエコー領域に出す（外部変更など、どのクライアントの操作でもないもの）
    pub fn echo_all(&mut self, text: impl Into<String>) {
        let text = text.into();
        self.log_message(&text);
        for v in self.views.values_mut() {
            v.echo = text.clone();
        }
    }

    /// *Messages* の末尾に加える
    fn log_message(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        let b = match self.buffer_by_name(MESSAGES) {
            Some(b) => b,
            None => {
                let b = self.create_buffer(MESSAGES, Buffer::new());
                self.bufs.get_mut(&b).expect("作った").read_only = true;
                b
            }
        };
        let e = &mut self.bufs.get_mut(&b).expect("ある").buf;
        let end = e.len_bytes();
        e.edit(end..end, &format!("{text}\n"));
        if e.line_count() > MESSAGES_MAX + 100 {
            let cut = e.line_start(e.line_count() - MESSAGES_MAX);
            e.edit(0..cut, "");
        }
        // *Messages* の編集は undo しない
        e.clear_undo();
    }

    // -----------------------------------------------------------------------
    // キー入力
    // -----------------------------------------------------------------------

    /// Shift の付いたキーなら、`S-<right>` のような割り当てを探す。あればその形に、無ければ Shift の無いキーにする
    /// （emacs と同じ）
    fn shifted(&self, id: u32, ev: KeyEv) -> KeyEv {
        let v = &self.views[&id];
        let Some(key) = Special::of(ev.key).filter(|_| self.vterm_shift && v.mini.is_none()) else { return ev };
        let with = KeyEv { key: Key::Shift(key), ..ev };
        let mut typed = v.keys.clone();
        typed.push(KeyEv { alt: ev.alt || v.meta, ..with });
        match lookup_in(&self.active_keymaps(v.buf), &typed).1 {
            Lookup::None => ev,
            _ => with,
        }
    }

    pub fn key(&mut self, id: u32, seq: u64, ev: &KeyEv) {
        if !self.views.contains_key(&id) {
            return;
        }
        self.ack(id, seq);
        self.tick += 1;
        self.views.get_mut(&id).expect("上で確かめた").last_input = self.tick;
        self.views.get_mut(&id).expect("上で確かめた").which = None;
        let mut raw = *ev;
        // キーボードマクロから来る形
        if let Key::Shift(s) = raw.key {
            raw.key = s.key();
            self.vterm_shift = true;
        }
        let ev = self.shifted(id, keymap::normalize(raw));
        // キーボードマクロ（直前に動かしたマクロの `e` と、記録）
        if self.kmacro_key(id, ev) {
            return;
        }
        // メニューを出していれば、そのキー
        if self.menu_key(id, ev) {
            return;
        }
        // 埋め込みの端末に送るキー
        if self.vterm_key(id, raw, ev) {
            return;
        }
        let v = self.views.get_mut(&id).expect("上で確かめた");
        if v.quoted {
            v.quoted = false;
            let c = match ev.key {
                Key::Char(c) if ev.ctrl => char::from_u32(c.to_ascii_uppercase() as u32 & 0x1F),
                Key::Char(c) => Some(c),
                Key::Enter => Some('\r'),
                Key::Tab => Some('\t'),
                Key::Esc => Some('\x1b'),
                Key::Backspace => Some('\x7f'),
                _ => None,
            };
            if let Some(c) = c {
                self.run_with(id, Cmd::SelfInsert, Some(c));
            }
            return;
        }
        if let Some(cmd) = v.reading.take() {
            match ev {
                KeyEv { key: Key::Char(c), ctrl: false, alt: false } => {
                    v.typed = Some(c);
                    self.ext.next = Some(cmd);
                    self.run_with(id, Cmd::ExtCommand, None);
                }
                _ => self.echo(id, "Quit"),
            }
            return;
        }
        // ESC は次のキーを M- にする（端末によっては Alt を ESC として送る）
        if ev.key == Key::Esc && !ev.ctrl && !ev.alt && !v.meta {
            v.meta = true;
            v.echo = format!("{}ESC-", prefix_echo(v));
            return;
        }
        let ev = if std::mem::take(&mut v.meta) { KeyEv { alt: true, ..ev } } else { ev };
        if v.mini.is_some() {
            self.mini_key(id, ev);
            self.mini_change_hook(id);
            // 待たせたフック（minibuffer-change、C-g や RET の minibuffer-exit）を、描く前に動かす
            self.ext_flush();
            // 定義や参照を選んでいれば、選んでいる場所を本文に見せる
            self.xref_preview(id);
            // --preview で開いたファイルのことを尋ねていたなら、答えが済んだ
            self.show_wanted_preview(id);
            return;
        }
        // 補完の小窓のキー、スニペットの欄を移るキー（打ちかけのキーが無いとき）
        if v.keys.is_empty()
            && v.arg.is_none()
            && (self.capf_key(id, ev) || self.snippet_key(id, ev.key, ev.ctrl, ev.alt))
        {
            return;
        }
        let v = self.views.get_mut(&id).expect("上で確かめた");
        if v.replace.is_some() && self.replace_key(id, ev) {
            return;
        }
        let v = self.views.get_mut(&id).expect("上で確かめた");
        if v.isearch.is_some() && self.isearch_key(id, ev) {
            return;
        }
        let v = self.views.get_mut(&id).expect("上で確かめた");
        // 数引数の続き（C-u の後の数字と -、M-数字）
        if v.keys.is_empty() {
            let digit = match ev {
                KeyEv { key: Key::Char(c @ '0'..='9'), ctrl: false, alt } if alt || v.arg.is_some() => Some(c),
                _ => None,
            };
            if let Some(c) = digit {
                let a = v.arg.get_or_insert_default();
                a.value = Some(a.value.unwrap_or(0) * 10 + c.to_digit(10).expect("数字") as i64);
                v.echo = a.describe();
                return;
            }
            if ev == KeyEv::ch('-') && v.arg.is_some_and(|a| a.value.is_none() && !a.neg) {
                let a = v.arg.as_mut().expect("上で確かめた");
                a.neg = true;
                v.echo = a.describe();
                return;
            }
        }
        v.keys.push(ev);
        let (buf, typed) = (v.buf, v.keys.clone());
        let found = lookup_in(&self.active_keymaps(buf), &typed).1;
        let v = self.views.get_mut(&id).expect("上で確かめた");
        match found {
            Lookup::Prefix => {
                v.echo = prefix_echo(v);
                self.which_key_start(id);
            }
            found if std::mem::take(&mut v.describing) => {
                let keys = std::mem::take(&mut v.keys);
                let name = keymap::keys_name(&keys);
                let cmd = match found {
                    Lookup::Command(c) => Some((c.name().to_string(), c.doc())),
                    Lookup::Ext(n) => {
                        let doc = self.ext_doc(&n).unwrap_or_else(|| tr!("(command of an extension; not in init.scm)"));
                        Some((n.to_string(), doc))
                    }
                    _ if matches!(ev, KeyEv { key: Key::Char(_), ctrl: false, alt: false }) => {
                        Some((Cmd::SelfInsert.name().into(), Cmd::SelfInsert.doc()))
                    }
                    _ => None,
                };
                let msg = match cmd {
                    Some((n, doc)) => tr!("{name} is on {keys}: {doc}", name, keys = n, doc),
                    None => tr!("{name} is undefined", name),
                };
                self.echo(id, msg);
            }
            Lookup::Command(c) => {
                v.keys.clear();
                self.run_with(id, c, None);
            }
            Lookup::Ext(n) => {
                v.keys.clear();
                // 1 つのコマンドを、いくつかの文字のキーに割り当てられるように（`typed-key`）
                v.typed = ev.plain_char();
                self.ext.next = Some(n.to_string());
                self.run_with(id, Cmd::ExtCommand, None);
            }
            Lookup::None => {
                let keys = std::mem::take(&mut v.keys);
                match ev {
                    KeyEv { key: Key::Char(c), ctrl: false, alt: false } if keys.len() == 1 => {
                        // % は、カーソルの下が括弧なら対になる括弧へ飛ぶ（vim の %。数引数を付ければ文字を入れる）
                        if c == '%' && self.views[&id].arg.is_none() && self.at_matching_paren(id) {
                            self.run_with(id, Cmd::GotoMatchingParen, None);
                        } else {
                            self.run_with(id, Cmd::SelfInsert, Some(c));
                        }
                    }
                    _ => {
                        v.arg = None;
                        let name = keymap::keys_name(&keys);
                        self.kmacro_error();
                        self.echo(id, tr!("{name} is undefined", name));
                    }
                }
            }
        }
    }

    /// バッファで効くキーの表（先に引くものから。名前は describe-bindings の Context）。矩形の選択の間のキー、
    /// 重ねているモード、拡張のモード（言語につないだモードも。組み込みのバッファにも付けられる）、組み込みのモード（差分、履歴、
    /// comint、xref、プレビュー）、全体のキーの順（§4-5 の「モード」）
    pub(super) fn active_keymaps(&self, b: u32) -> Vec<(String, &Keymap)> {
        let e = &self.bufs[&b];
        let mut maps = Vec::new();
        // 矩形の選択の間は、その間だけのキー（C-w で矩形を kill するなど）を先に引く
        if e.mark_active && e.rect_mark {
            maps.push(("rectangle-mark-mode".to_string(), &self.rect_keymap));
        }
        // 重ねているモード（後から付けたものが先）
        for m in self.ext.minor_modes(e) {
            maps.extend(self.ext.mode_keymap(m).map(|k| (m.to_string(), k)));
        }
        // 引き継いだモード（parent）のキーは、その後に
        for m in self.ext.buffer_mode(e).map(|m| self.ext.mode_chain(m)).unwrap_or_default() {
            maps.extend(self.ext.mode_keymap(m).map(|k| (m.to_string(), k)));
        }
        if e.diff.is_some() {
            maps.push(("diff-mode".into(), &self.diff_keymap));
        } else if e.log.is_some() {
            maps.push(("log-mode".into(), &self.log_keymap));
        } else if e.comint.is_some() {
            maps.push(("comint-mode".into(), &self.shell_keymap));
        } else if let Some(t) = &e.vterm {
            let [term, copy, exited] = &self.vterm_keymaps;
            if !self.vterm_running(b) {
                maps.push(("vterm-exited".into(), exited));
            } else {
                if matches!(t.mode, vterm::Mode::Copy { .. }) {
                    maps.push(("vterm-copy-mode".into(), copy));
                }
                maps.push(("vterm-mode".into(), term));
            }
        } else if e.locs.is_some() {
            maps.push(("xref-mode".into(), &self.locs_keymap));
        } else if e.preview.is_some() {
            maps.push(("preview-mode".into(), &self.preview_keymap));
        } else if e.csv.is_some() {
            maps.push(("csv-mode".into(), &self.csv_keymap));
        } else if e.lang.is_some_and(|l| preview::Doc::of_lang(l.name).is_some()) {
            if e.lang.is_some_and(|l| l.name == "org") {
                maps.push(("org-mode".into(), &self.org_keymap));
            }
            maps.push(("document".into(), &self.document_keymap));
        } else if e.lang.is_some_and(|l| l.name == "scheme") {
            maps.push(("scheme-mode".into(), &self.scheme_keymap));
        }
        maps.push(("global".into(), &self.keymap));
        maps
    }

    /// バッファで効くキーの割り当てのすべて（先に引く表から。キー、コマンド、表の名前、効いているか）。
    /// 先の表に同じキーがあるか、途中のキーが先の表でコマンドになっていれば、効かない
    pub(super) fn key_bindings(&self, b: u32) -> Vec<(String, String, String, bool)> {
        let maps = self.active_keymaps(b);
        let mut rows = Vec::new();
        for (i, (context, map)) in maps.iter().enumerate() {
            for (keys, cmd) in map.entries() {
                let active = (1..keys.len()).all(|n| lookup_in(&maps, &keys[..n]).1 == Lookup::Prefix)
                    && lookup_in(&maps, &keys).0 == i;
                rows.push((keymap::keys_name(&keys), cmd, context.clone(), active));
            }
        }
        rows
    }

    /// コマンドを実行する。`ch` は self-insert-command で入れる文字
    fn run_with(&mut self, id: u32, cmd: Cmd, ch: Option<char>) {
        let v = self.views.get_mut(&id).expect("呼んだ側で確かめた");
        let is_arg_cmd = matches!(cmd, Cmd::UniversalArgument | Cmd::DigitArgument | Cmd::NegativeArgument);
        let arg = if is_arg_cmd { v.arg } else { v.arg.take() };
        if !is_arg_cmd {
            v.echo.clear();
        }
        let b = v.buf;
        let version = self.bufs[&b].buf.version();
        let term_live = self.vterm_live(b);
        self.before_command(id, cmd);
        let point = self.point(id);
        let others: Vec<usize> = self.other_cursors(id).into_iter().map(|c| c.0).collect();
        // 読み取り専用の範囲（buffer の guard）: コマンドの編集を確かめ、範囲を変えたなら、そのコマンドの編集を
        // すべて戻す（emacs の Text is read-only。途中までの編集も残さない）
        for e in self.bufs.values_mut() {
            e.buf.begin_guard();
        }
        // スニペットの欄の既定の文字を、打った文字で置き換える
        let result = if self.snippet_before(id, cmd) { Ok(()) } else { self.exec_all(id, cmd, arg, ch) };
        let mut hit = false;
        for e in self.bufs.values_mut() {
            hit |= e.buf.end_guard();
        }
        if hit {
            if self.views.get(&id).is_some_and(|v| v.buf == b) {
                self.set_point(id, point);
                self.move_cursors(id, &others);
            }
            self.kmacro_error();
            self.echo(id, read_only_text());
        } else if let Err(msg) = result {
            self.kmacro_error();
            self.echo(id, msg);
        }
        let Some(v) = self.views.get_mut(&id) else { return };
        if !is_arg_cmd {
            if cmd != Cmd::Recenter {
                v.recenter_cycle = 0;
            }
            v.last_cmd = Some(cmd);
        }
        if !matches!(cmd, Cmd::NextLine | Cmd::PreviousLine | Cmd::ScrollUp | Cmd::ScrollDown) {
            v.goal = None;
        }
        // テキストを変えたらリージョンを解く（transient-mark-mode）
        if let Some(e) = self.bufs.get_mut(&b)
            && e.buf.version() != version
            && !matches!(cmd, Cmd::MarkWholeBuffer)
        {
            e.mark_active = false;
        }
        self.leave_fold(id, cmd);
        self.vterm_after_command(id, b, term_live);
        let changed = self.bufs.get(&b).is_some_and(|e| e.buf.version() != version);
        self.snippet_after(id);
        self.check_cursors(id);
        // 自動の補完と引数のヒントは、カーソルが 1 つのときだけ
        if self.has_cursors(id) {
            // 自動では出さない。C-M-i で出したものは、打った文字で絞り込む
            if self.views[&id].popup.is_some() {
                self.capf_after_command(id, cmd, ch, changed);
            }
            if cmd != Cmd::CompletionAtPoint && self.views[&id].popup.is_none() {
                self.capf_close(id);
            }
        } else {
            self.capf_after_command(id, cmd, ch, changed);
            self.signature_after_command(id, cmd, ch);
        }
        self.hover_after_command(id, cmd);
        // ポイントの所に診断があれば、エコー領域に出す
        self.echo_diagnostic_at_point(id);
        self.echo_link_at_point(id);
        // 拡張のフック（保存の後など）
        self.ext_flush();
        // 拡張から頼まれたキーボードマクロ
        self.kmacro_flush();
    }

    /// コマンドの前に undo を区切る。続けて入力した文字は UNDO_RUN 文字まで 1 つにまとめる
    fn before_command(&mut self, id: u32, cmd: Cmd) {
        let b = self.views[&id].buf;
        let run = match (cmd, self.typing) {
            (Cmd::SelfInsert, Some((v, tb, n))) if v == id && tb == b && n < UNDO_RUN => n + 1,
            (Cmd::SelfInsert, _) => {
                self.bufs.get_mut(&b).expect("生きている").buf.undo_boundary();
                1
            }
            _ => {
                self.bufs.get_mut(&b).expect("生きている").buf.undo_boundary();
                0
            }
        };
        self.typing = (run > 0).then_some((id, b, run));
        let p = self.point(id);
        self.bufs.get_mut(&b).expect("生きている").buf.set_undo_point(p);
    }

    /// C-g: 打ちかけのキー、数引数、ミニバッファ、リージョンをやめる
    pub fn keyboard_quit(&mut self, id: u32) {
        // 端末のペインのファイラーを出していれば、閉じる
        if self.filer_cancel(id) {
            return;
        }
        // メニューを出していれば、閉じる
        if self.views.get_mut(&id).is_some_and(|v| v.menu.take().is_some()) {
            self.echo(id, "Quit");
            return;
        }
        // シェルのコマンド（M-! と M-|）を待っていれば、止める
        if self.shell_cancel_view(id) {
            self.echo(id, tr!("Stopped the shell command"));
            return;
        }
        // プロジェクト全体の検索を待っていれば、やめる
        if self.search_cancel(id) {
            self.echo(id, tr!("Stopped searching"));
            return;
        }
        // 置き換えの途中なら終える（置き換えたものは残す）
        if self.views.get(&id).is_some_and(|v| v.replace.is_some()) {
            self.replace_finish(id);
            return;
        }
        let Some(v) = self.views.get_mut(&id) else { return };
        // 補完の小窓を出していれば、閉じるだけ（クライアントは C-g を優先の経路で送る）
        if v.popup.is_some() && v.keys.is_empty() && v.mini.is_none() {
            self.capf_close(id);
            self.echo(id, tr!("Quit (completion)"));
            return;
        }
        // 履歴から選んでいれば、元の入力に戻るだけ
        if self.history_close(id, None) {
            return;
        }
        // 埋め込みの端末にキーを送っていれば、C-g も送る
        if self.vterm_quit(id) {
            return;
        }
        // カーソルがいくつもあれば、まずリージョンを解き、次に 1 つに戻す
        if self.has_cursors(id) && self.nothing_to_quit(id) && self.quit_cursors(id) {
            self.views.get_mut(&id).expect("ある").last_cmd = Some(Cmd::KeyboardQuit);
            self.echo(id, tr!("Back to one cursor"));
            return;
        }
        // やめるものが無ければ、モードのキーの C-g（クライアントは C-g を、キーではなく優先の経路で送る）
        if let Some(cmd) = self.mode_quit_command(id) {
            self.ext.next = Some(cmd);
            self.run_with(id, Cmd::ExtCommand, None);
            return;
        }
        let Some(v) = self.views.get_mut(&id) else { return };
        v.keys.clear();
        v.arg = None;
        v.meta = false;
        v.quoted = false;
        v.reading = None;
        v.which = None;
        v.describing = false;
        v.isearch = None;
        v.last_cmd = Some(Cmd::KeyboardQuit);
        let mini = v.mini.take();
        let had_mini = mini.is_some();
        v.hover_popup = None;
        // 定義や参照を選んでいれば、元の場所に戻す
        if let Some(minibuf::Mini { kind: minibuf::Kind::Read(minibuf::Read::Xref(p)), .. }) = &mini {
            self.xref_cancel(id, p);
        }
        // エージェントの保存の承認を尋ねていれば、断ったことにする
        if let Some(minibuf::Mini { kind: minibuf::Kind::YesNo(minibuf::YesNo::McpSave(a)), .. }) = &mini {
            self.mcp_answer(id, *a, false);
        }
        // 拡張のフック（取りやめたので #f を渡す）
        if let Some(minibuf::Mini { kind: minibuf::Kind::Read(r), .. }) = &mini {
            let cat = r.category().to_string();
            self.mini_exit_hook(id, &cat, None);
        }
        self.capf_close(id);
        self.snippet_end(id);
        self.cur_mut(id).mark_active = false;
        self.echo(id, if had_mini { tr!("Quit (minibuffer)") } else { "Quit".into() });
    }
}

impl Editor {
    /// 打ちかけのもの（キー、数引数、検索、ミニバッファ）が無いか
    fn nothing_to_quit(&self, id: u32) -> bool {
        let v = &self.views[&id];
        let typing = !v.keys.is_empty() || v.arg.is_some() || v.meta || v.quoted || v.describing || v.reading.is_some();
        !(typing || v.isearch.is_some() || v.mini.is_some())
    }

    /// 打ちかけのものもリージョンも無いときに、いまのモードが C-g に割り当てている、拡張のコマンド
    fn mode_quit_command(&self, id: u32) -> Option<String> {
        let v = self.views.get(&id)?;
        let e = &self.bufs[&v.buf];
        let busy = !self.nothing_to_quit(id) || e.mark_active;
        let mode = self.ext.buffer_mode(e).filter(|_| !busy)?;
        let key = [keymap::parse_key("C-g")];
        self.ext.mode_chain(mode).into_iter().find_map(|m| match self.ext.mode_keymap(m)?.lookup(&key) {
            Lookup::Ext(n) => Some(n.to_string()),
            _ => None,
        })
    }
}

/// 打ちかけのキーの表示（`C-u 4- C-x-`）
fn prefix_echo(v: &View) -> String {
    let mut s = v.arg.map(|a| a.describe() + " ").unwrap_or_default();
    if !v.keys.is_empty() {
        s.push_str(&keymap::keys_name(&v.keys));
        s.push('-');
    }
    s
}
