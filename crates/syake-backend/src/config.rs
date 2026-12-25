//! 設定（TOML。docs/concept-r4.md §4-6）。
//!
//! - 読むファイル: ユーザーの設定（`<設定のフォルダ>/config.toml`）→ プロジェクトの設定（`<ルート>/.syake/config.toml`）
//! - 設定の一覧（[`SCHEMA`]）を唯一の情報源にする。検証、既定値、説明（describe-settings）、雛形をここから作る
//! - 検証に通らない設定は、どれも当てはめない（エラーの位置を `ファイル:行:桁` で示し、それまでの設定のままにする）
//! - プロファイル: `[profile.<名前>]` に `when = { os = "windows", term = "wezterm" }` と設定を書く。
//!   当てはめる順は、ユーザーの基本の設定 → 条件に合うユーザーのプロファイル → プロジェクトの基本の設定 →
//!   条件に合うプロジェクトのプロファイル（書いた順）。表は深くマージし、値は後のもので置き換える（§8 の B2）
//! - `term` の条件はクライアントの端末（`TERM_PROGRAM`、大文字と小文字は区別しない）で判断するので、
//!   ビューごとに決まる。全体で 1 つの設定（自動保存など）とキーバインドは、`term` の条件のあるプロファイルに書けない

use std::ops::Range;
use std::path::{Path, PathBuf};
use syake_i18n::tr;

use syake_protocol::msg::KeyEv;
use toml_edit::{Item, Table, Value};

use crate::editor::keymap::{self, Bound, Keymap};
use crate::file;

/// 設定の効く範囲
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// バックエンド全体で 1 つ
    Global,
    /// ビュー（クライアント）ごと。端末のプロファイルで変えられる
    View,
}

/// 値の検証
#[derive(Clone, Copy, Debug)]
pub enum Check {
    Any,
    /// 整数の範囲（両端を含む）
    Range(i64, i64),
    /// 決まった文字列のどれか
    OneOf(&'static [&'static str]),
    /// 文字コードの名前（revert-buffer-with-coding-system と同じ名前）。空を許すか
    Coding {
        allow_empty: bool,
    },
    /// 色（`"#rrggbb"` か、256 色の番号 `"0"`〜`"255"`）。空ならテーマの色
    Color,
    /// テーマの名前（英数字と `-`、`_`。あるかどうかは、使うときに確かめる。§5-13）
    Theme,
    /// プログラムを動かす設定（実行ファイルの名前か、コマンドと引数の配列）。プロジェクトの設定に書いたものは、
    /// 信頼したときだけ使う（docs/concept-r4.md §5-10）
    Program,
    /// 守りに関わる設定（MCP で見せないファイルなど）。プロジェクトの設定に書いたものは、`Program` と同じく
    /// 信頼したときだけ使う（エージェントがプロジェクトの設定を書き換えて、守りを外せないように）
    Guarded,
}

impl Check {
    /// プロジェクトの設定に書いたとき、信頼が要る設定か（プログラムを動かすもの、守りに関わるもの）
    pub fn runs_program(self) -> bool {
        matches!(self, Check::Program | Check::Guarded)
    }
}

/// 設定の 1 つの値の型
pub trait SettingValue: Sized {
    fn from_value(v: &Value, check: Check) -> Result<Self, String>;
    /// TOML の表記
    fn to_toml(&self) -> String;
}

impl SettingValue for bool {
    fn from_value(v: &Value, _check: Check) -> Result<Self, String> {
        v.as_bool().ok_or_else(|| tr!("Write true or false (found: {found})", found = v.type_name()))
    }
    fn to_toml(&self) -> String {
        self.to_string()
    }
}

fn int_from(v: &Value, check: Check) -> Result<i64, String> {
    let n = v.as_integer().ok_or_else(|| tr!("Write an integer (found: {found})", found = v.type_name()))?;
    if let Check::Range(lo, hi) = check
        && !(lo..=hi).contains(&n)
    {
        return Err(tr!("Write an integer from {lo} to {hi} (found: {found})", lo, hi, found = n));
    }
    Ok(n)
}

impl SettingValue for usize {
    fn from_value(v: &Value, check: Check) -> Result<Self, String> {
        Ok(int_from(v, check)? as usize)
    }
    fn to_toml(&self) -> String {
        self.to_string()
    }
}

impl SettingValue for u64 {
    fn from_value(v: &Value, check: Check) -> Result<Self, String> {
        Ok(int_from(v, check)? as u64)
    }
    fn to_toml(&self) -> String {
        self.to_string()
    }
}

impl SettingValue for String {
    fn from_value(v: &Value, check: Check) -> Result<Self, String> {
        let s = v.as_str().ok_or_else(|| tr!("Write a string (found: {found})", found = v.type_name()))?;
        match check {
            Check::OneOf(xs) if !xs.contains(&s) => Err(tr!(
                "Write one of {choices} (found: \"{found}\")",
                choices = xs.iter().map(|x| format!("\"{x}\"")).collect::<Vec<_>>().join(&tr!(", ")),
                found = s
            )),
            Check::Coding { allow_empty } if !(allow_empty && s.is_empty()) && file::parse_coding(s).is_none() => {
                Err(tr!(
                    "There is no coding system named \"{name}\" (such as \"utf-8\", \"shift_jis\" or \"euc-jp\")",
                    name = s
                ))
            }
            Check::Theme if !crate::theme::valid_name(s) => {
                Err(tr!("A theme name can use only letters, digits, - and _ (found: \"{found}\")", found = s))
            }
            Check::Color if !s.is_empty() && syake_protocol::msg::Rgb::parse(s).is_none() => Err(tr!(
                "Write \"#rrggbb\", or a 256-color number from \"0\" to \"255\" (found: \"{found}\")",
                found = s
            )),
            _ => Ok(s.to_string()),
        }
    }
    fn to_toml(&self) -> String {
        Value::from(self.as_str()).to_string().trim().to_string()
    }
}

impl SettingValue for Vec<String> {
    fn from_value(v: &Value, _check: Check) -> Result<Self, String> {
        let a = v.as_array().ok_or_else(|| tr!("Write an array of strings (found: {found})", found = v.type_name()))?;
        a.iter()
            .map(|x| {
                x.as_str()
                    .map(str::to_string)
                    .ok_or_else(|| tr!("The array must have only strings (found: {found})", found = x.type_name()))
            })
            .collect()
    }
    fn to_toml(&self) -> String {
        let a: toml_edit::Array = self.iter().map(String::as_str).collect();
        Value::Array(a).to_string().trim().to_string()
    }
}

/// 設定の一覧の 1 項目
#[derive(Debug)]
pub struct Spec {
    /// `editor.tab_width` のような名前（表の名前と、その中の名前）
    pub key: &'static str,
    pub scope: Scope,
    pub check: Check,
    pub doc: &'static str,
}

macro_rules! settings {
    ($($field:ident: $ty:ty = $default:expr, $key:literal, $scope:ident, $check:expr, $doc:literal;)*) => {
        /// 当てはめた設定
        #[derive(Clone, Debug, PartialEq, Eq)]
        pub struct Settings {
            $(#[doc = $doc] pub $field: $ty,)*
        }

        impl Default for Settings {
            fn default() -> Self {
                Self { $($field: $default,)* }
            }
        }

        /// 設定の一覧（唯一の情報源）
        pub const SCHEMA: &[Spec] = &[$(Spec { key: $key, scope: Scope::$scope, check: $check, doc: $doc },)*];

        impl Settings {
            /// 1 つの設定を当てはめる
            fn set(&mut self, key: &str, v: &Value) -> Result<(), String> {
                match key {
                    $($key => self.$field = <$ty as SettingValue>::from_value(v, $check)?,)*
                    _ => return Err(tr!("There is no setting named {key}", key)),
                }
                Ok(())
            }

            /// 設定の値の TOML の表記
            pub fn get(&self, key: &str) -> Option<String> {
                match key {
                    $($key => Some(self.$field.to_toml()),)*
                    _ => None,
                }
            }
        }
    };
}

settings! {
    tab_width: usize = 8, "editor.tab_width", View, Check::Range(1, 16),
        "タブの幅（桁）";
    electric_indent: bool = true, "editor.electric_indent", View, Check::Any,
        "言語の決まったバッファ（Markdown を除く）で、RET で次の行を字下げし、TAB で今の行を字下げする（emacs の electric-indent-mode と indent-for-tab-command）。閉じ括弧を打ったときも字下げし直す。1 段の幅は editorconfig の indent_size、無ければ言語ごとの既定（多くは 2、Rust、Python、C#、PHP、SQL、シェルは 4）";
    smartparens: bool = true, "editor.smartparens", View, Check::Any,
        "開き括弧や引用符を打つと対の閉じ括弧を入れ、閉じ括弧を打つと飛び越え、空の対の中の DEL で両方を消し、リージョンがあれば囲む（emacs の electric-pair-mode、smartparens）。対の中の RET は、間に行を開く。言語の無いバッファ（.txt など）では括弧だけ";
    show_paren: bool = true, "editor.show_paren", View, Check::Any,
        "ポイントの括弧（直後の開き括弧か、直前の閉じ括弧）と、対になる括弧に色を付ける（emacs の show-paren-mode）。対にならなければ別の色";
    percent_match: bool = true, "editor.percent_match", View, Check::Any,
        "ポイントの直後（カーソルの下）が括弧（( ) [ ] { }）のときに % を打つと、対になる括弧へ飛ぶ（vim の %。飛ぶ前にマークを置くので、C-u C-SPC で戻れる）。括弧の上でなければ、ふつうに % を入れる。数引数を付けた % と C-q % は、いつも % を入れる";
    mouse: bool = true, "editor.mouse", View, Check::Any,
        "マウスを使う（クリックでポイントを置いてウィンドウを選ぶ、ドラッグでリージョン、モードラインと区切りの線のドラッグでウィンドウの大きさを変える、ホイールでスクロール）。使うと、端末の文字の選択は Shift を押しながらになる";
    fill_column: usize = 70, "editor.fill_column", View, Check::Range(10, 1000),
        "M-q で段落を詰め直すときの、行の幅（桁）";
    next_screen_context_lines: usize = 2, "editor.next_screen_context_lines", View, Check::Range(0, 100),
        "C-v / M-v でページをめくったときに、前の画面から残す行の数（emacs の next-screen-context-lines）";
    scroll_error_top_bottom: bool = false, "editor.scroll_error_top_bottom", View, Check::Any,
        "C-v / M-v でこれ以上めくれないとき、ポイントをバッファの末尾 / 先頭へ移す（emacs の scroll-error-top-bottom）。false なら、動かさずに知らせるだけ";
    kill_ring_max: usize = crate::editor::KILL_RING_MAX, "editor.kill_ring_max", Global, Check::Range(1, 10_000),
        "kill ring に残す数";
    ambiguous_width: usize = 1, "display.ambiguous_width", View, Check::Range(1, 2),
        "幅が曖昧な文字（○、※、①、ギリシャ文字など）の幅。端末の設定に合わせる";
    language: String = "auto".into(), "display.language", Global, Check::OneOf(&["auto", "en", "ja"]),
        "画面のメッセージの言語（\"auto\": 環境の言語。\"en\"、\"ja\"）。auto では、環境変数の SYAKE_LANG、LC_ALL、LC_MESSAGES、LANG、OS の設定の順に見て、日本語なら日本語、ほかは英語にする。訳は、設定のフォルダの messages/<言語>.toml で変えられる";
    nerd_font_available: bool = false, "display.nerd_font_available", View, Check::Any,
        "端末のフォントに Nerd Font（v3）のアイコンがある。true なら、ミニバッファの候補（C-x C-f、C-x b、M-x など）とバッファの一覧（C-x C-b）に、ファイルの種類ごとのアイコンを出す。あるかどうかは調べられないので、端末ごとに [profile] で決める。アイコンは設定のフォルダの icons.toml で変えられる";
    path_separator: String = "/".into(), "display.path_separator", Global, Check::OneOf(&["/", "\\"]),
        "Windows で、ミニバッファやエコー領域に見せるパスの区切り（\"/\" か \"\\\\\"）。どちらで打っても開ける。macOS と Linux では、いつも /";
    color_theme: String = "default".into(), "colors.theme", View, Check::Theme,
        "カラーテーマ（\"default\": 端末の 16 色だけ、\"dark\" / \"light\": 暗い背景と明るい背景の端末に合わせた色（背景は端末のまま）、\"solarized-dark\"、\"solarized-light\"、\"gruvbox-dark\"、\"gruvbox-light\"、\"nord\"、\"dracula\"（背景も塗る）。設定のフォルダの themes/<名前>.toml も使える。M-x load-theme で試し、M-x edit-theme で作る）。[colors] のほかの色で、テーマの色を 1 つずつ変えられる";
    color_comment: String = String::new(), "colors.comment", View, Check::Color,
        "コメントの色（空ならテーマの色）";
    color_string: String = String::new(), "colors.string", View, Check::Color,
        "文字列の色（空ならテーマの色）";
    color_keyword: String = String::new(), "colors.keyword", View, Check::Color,
        "キーワードの色（空ならテーマの色）";
    color_function: String = String::new(), "colors.function", View, Check::Color,
        "関数の名前の色（空ならテーマの色）";
    color_type: String = String::new(), "colors.type", View, Check::Color,
        "型の名前の色（空ならテーマの色）";
    color_constant: String = String::new(), "colors.constant", View, Check::Color,
        "定数（数、真偽値など）の色（空ならテーマの色）";
    color_attribute: String = String::new(), "colors.attribute", View, Check::Color,
        "属性（Rust の #[...]、マクロなど）の色（空ならテーマの色）";
    color_region_bg: String = String::new(), "colors.region_bg", View, Check::Color,
        "リージョンの背景の色（空ならテーマの色）";
    color_paren_match_bg: String = String::new(), "colors.paren_match_bg", View, Check::Color,
        "対応する括弧の背景の色（空ならテーマの色）";
    color_paren_mismatch_bg: String = String::new(), "colors.paren_mismatch_bg", View, Check::Color,
        "対応しない括弧の背景の色（空ならテーマの色）";
    color_popup_bg: String = String::new(), "colors.popup_bg", View, Check::Color,
        "補完の小窓の背景の色（空ならテーマの色。default は \"#303030\"）";
    color_popup_selected_bg: String = String::new(), "colors.popup_selected_bg", View, Check::Color,
        "補完の小窓で、選んでいる候補の背景の色（空ならテーマの色。default は \"#264f78\"）";
    color_popup_selected_fg: String = String::new(), "colors.popup_selected_fg", View, Check::Color,
        "補完の小窓で、選んでいる候補の文字の色（空ならテーマの色。default は \"15\"）";
    color_popup_annotation_fg: String = String::new(), "colors.popup_annotation_fg", View, Check::Color,
        "補完の小窓の、候補の注釈（型など）の文字の色（空ならテーマの色。default は \"246\"）";
    color_popup_match_fg: String = String::new(), "colors.popup_match_fg", View, Check::Color,
        "補完の小窓で、打った文字に合った所の文字の色（太字にする。空ならテーマの色。default は \"11\"）";
    color_snippet_field_bg: String = String::new(), "colors.snippet_field_bg", View, Check::Color,
        "スニペットの欄（TAB で移る所）の背景の色（空ならテーマの色。default は \"#4a401c\"）";
    clipboard_os: bool = true, "clipboard.os", Global, Check::Any,
        "OS のクリップボードと kill ring をつなぐ（kill したら書き、C-y の前に読む。ほかのアプリでコピーしたものがあれば、kill ring の先頭に入れる）";
    clipboard_osc52: bool = true, "clipboard.osc52", View, Check::Any,
        "kill したら、端末のクリップボードにも書く（OSC 52。SSH 越しでも手元の端末に届く。tmux の中では set-clipboard を on にする）";
    minibuffer_history_size: usize = 100, "minibuffer.history_size", Global, Check::Range(0, 100_000),
        "ミニバッファの入力の履歴（M-p / M-n）を、種類ごとにいくつまでファイルに残すか（emacs の history-length と同じ 100。0 なら残さない。そのときの候補から選ぶだけの種類（場所、文字コードなど）は、もともと残さない）";
    completion_rows: usize = crate::editor::complete::MAX_ROWS, "completion.max_rows", View, Check::Range(1, 50),
        "completion の候補を並べる行の数の上限（端末の高さの 1/4 までに収める）";
    completion_auto: bool = true, "completion.auto", Global, Check::Any,
        "LSP の補完の候補を自動で出す（サーバーが決めた文字の後と、単語を打って止まったとき）。false なら M-TAB / C-M-i で出す";
    completion_auto_delay_ms: u64 = 150, "completion.auto_delay_ms", Global, Check::Range(0, 5000),
        "単語を打ってから、補完の候補を自動で頼むまでのミリ秒";
    completion_auto_prefix: usize = 2, "completion.auto_prefix", Global, Check::Range(1, 20),
        "補完の候補を自動で出す、単語の文字の数";
    hover_auto: bool = true, "hover.auto", Global, Check::Any,
        "ポイントが記号の上で止まったら、型や関数の形（LSP の hover）をエコー領域に出す（emacs の eldoc）";
    hover_auto_delay_ms: u64 = 500, "hover.auto_delay_ms", Global, Check::Range(0, 10_000),
        "ポイントが止まってから、説明を自動で頼むまでのミリ秒";
    signature_auto: bool = true, "signature.auto", Global, Check::Any,
        "LSP の引数のヒントを自動で出す（サーバーが決めた文字、`(` や `,` を打ったとき）。false なら M-x lsp-signature-activate で出す";
    search_migemo: bool = false, "search.migemo", Global, Check::Any,
        "インクリメンタルサーチを migemo（ローマ字で日本語も探す）で始める。cmigemo と辞書が要る（同梱の拡張 syake/migemo が使う）。検索の中の M-m で切り替える";
    search_lazy_count: bool = true, "search.lazy_count", Global, Check::Any,
        "インクリメンタルサーチのプロンプトに、いまの一致が何番目か、全部でいくつかを出す（3/10 I-search: のように。emacs の isearch-lazy-count。8 MiB より大きいバッファでは出さない）";
    case_fold: String = "smart".into(), "search.case_fold", Global, Check::OneOf(&["smart", "ignore", "respect"]),
        "インクリメンタルサーチで大文字と小文字を区別するか。smart は、大文字を打ったときだけ区別する";
    charset: String = String::new(), "files.charset", Global, Check::Coding { allow_empty: true },
        "ファイルを開くときに、中身から推測する前に試す文字コード（BOM と editorconfig の方が先。改行コードの指定は使わない）。空なら推測するだけ";
    new_file_coding: String = "utf-8-unix".into(), "files.new_file_coding", Global, Check::Coding { allow_empty: false },
        "新しいファイルの文字コードと改行コード（editorconfig の方が先）。utf-8-dos なら CRLF";
    large_file_mib: u64 = file::LARGE_FILE >> 20, "files.large_file_mib", Global, Check::Range(1, 1 << 20),
        "これより大きいファイル（MiB）は、開く前に尋ねる";
    autosave: bool = true, "autosave.enabled", Global, Check::Any,
        "未保存の変更を自動保存する";
    autosave_idle_secs: u64 = crate::autosave::IDLE.as_secs(), "autosave.idle_secs", Global, Check::Range(1, 3600),
        "編集が止まってから自動保存するまでの秒数";
    autosave_edits: u64 = crate::autosave::EDITS, "autosave.edits", Global, Check::Range(1, 1_000_000),
        "編集を続けていても、この回数ごとに自動保存する";
    syntax: bool = true, "syntax.enabled", Global, Check::Any,
        "tree-sitter で構文に色を付ける（文法のある言語だけ。いまは Rust、TOML、JSON、Python、JavaScript、TypeScript）";
    gutter_git: bool = true, "gutter.git", View, Check::Any,
        "行の左に、git の HEAD からの変更の印（+ 加えた、~ 変えた、- 消した）の列を出す（git のリポジトリのファイルだけ）";
    gutter_line_numbers: bool = false, "gutter.line_numbers", View, Check::Any,
        "行の左に、行番号の列を出す（M-x display-line-numbers-mode で、バッファごとに切り替えられる）";
    filer_yazi_ctrl_g: bool = true, "filer.yazi_ctrl_g", Global, Check::Any,
        "yazi の中の C-g で、選ばずに閉じる（利用者の yazi の設定に C-g を足した設定のフォルダを作り、YAZI_CONFIG_HOME で渡す。~/.config/yazi はそのまま使う）";
    filer_program: String = "yazi".into(), "filer.program", Global, Check::Program,
        "C-x d で使うファイラー（yazi）の実行ファイル。PATH から探す。yazi と同じく --chooser-file を受け付けるもの";
    markdown_preview_split: String = "auto".into(), "markdown.preview_split", Global, Check::OneOf(&["right", "below", "auto"]),
        "M-x preview（markdown-preview など。Markdown、AsciiDoc、LaTeX のプレビューに共通）で、ウィンドウを分けてプレビューを出す向き（\"right\": 右に、\"below\": 下に、\"auto\": 端末の画面が縦長なら下に、横長なら右に）。ウィンドウが 2 つ以上なら、分けずにほかのウィンドウに出す。出した後は M-x markdown-preview-toggle-split で切り替えられる";
    markdown_preview_follow: bool = true, "markdown.preview_follow", Global, Check::Any,
        "文書のプレビュー（Markdown、AsciiDoc、LaTeX）を、元のバッファのポイントに追従させる（ポイントのブロックが、元のウィンドウでのポイントの行と同じ高さに来るようにスクロールする）。M-x markdown-preview-toggle-follow で、プレビューごとに切り替えられる";
    markdown_preview_margin: usize = 2, "markdown.preview_margin", Global, Check::Range(0, 40),
        "文書のプレビュー（Markdown、AsciiDoc、LaTeX）の左右に空ける余白（桁）。ウィンドウが狭ければ、本文に 20 桁は残るように詰める";
    markdown_preview_table_margin: usize = 2, "markdown.preview_table_margin", Global, Check::Range(0, 40),
        "文書のプレビューで、表の左右に、markdown.preview_margin の内側でさらに空ける余白（桁）";
    markdown_preview_mermaid: bool = true, "markdown.preview_mermaid", Global, Check::Any,
        "文書のプレビューで、mermaid のコードブロック（AsciiDoc は [mermaid] のブロック）を図にする（罫線の文字で描く。描けない図や、ウィンドウに収まらない図は、コードのまま出す）";
    markdown_preview_images: String = "auto".into(), "markdown.preview_images", Global, Check::OneOf(&["auto", "placeholder", "direct", "none"]),
        "文書のプレビューで、mermaid の図と手元の画像のファイルを画像にする（\"auto\": 端末に合わせる。kitty graphics の Unicode の置き場の文字が使えれば（Rex、kitty、それらの上の tmux）それで、WezTerm（tmux の外）ならその場に置く。\"placeholder\" と \"direct\": その出し方を使えるものとする。\"none\": 画像にしない）。tmux の中では allow-passthrough を on にする";
    markdown_preview_delay_ms: u64 = 300, "markdown.preview_delay_ms", Global, Check::Range(0, 10_000),
        "元のバッファの編集が止まってから、文書のプレビューを描き直すまでのミリ秒";
    csv_align: bool = true, "csv.align", Global, Check::Any,
        "CSV / TSV のファイルを開いたら、列をそろえて見せる（見た目だけ。中身は変えない）。M-x csv-align-mode で、バッファごとに切り替えられる";
    csv_header_line: bool = true, "csv.header_line", Global, Check::Any,
        "列をそろえている間、1 行目をウィンドウの上に固定して出す。M-x csv-header-line で、バッファごとに切り替えられる";
    csv_max_width: usize = 60, "csv.max_width", Global, Check::Range(4, 1000),
        "列の幅の上限（桁）。超えた分は … にして、ポイントが入ったら見せる。最後の列は切らない";
    csv_separator: String = " │ ".into(), "csv.separator", Global, Check::Any,
        "列をそろえている間、区切りの文字の代わりに描くもの。\"  \" なら、空白だけにする";
    shell_program: Vec<String> = Vec::new(), "shell.program", Global, Check::Program,
        "M-! などで使うシェルと、コマンドの前に付ける引数（[\"pwsh\", \"-NoProfile\", \"-Command\"] など）。空なら、Unix は $SHELL -c（無ければ /bin/sh -c）、Windows は cmd.exe /d /s /c";
    shell_interactive: String = String::new(), "shell.interactive", Global, Check::Program,
        "M-x shell で動かすシェル（\"zsh\"、\"pwsh\" など。引数は付けない）。空なら、Unix は $SHELL（無ければ /bin/sh）、Windows は pwsh（PATH に無ければ cmd.exe）。zsh、bash、pwsh、cmd は、ふだんの設定を読んだうえでシェル統合（OSC 133、OSC 7）を足して起動する";
    shell_color: bool = true, "shell.color", Global, Check::Any,
        "M-x shell で、出力の色（SGR）も写す";
    shell_history_size: usize = 500, "shell.history_size", Global, Check::Range(0, 100_000),
        "M-x shell の入力の履歴を、いくつまでファイルに残すか（emacs の comint-input-ring-size と同じ 500。0 なら残さない）";
    shell_prompt_regexp: String = r"^[^#$%>\n]*[#$%>] *".to_string(), "shell.prompt_regexp", Global, Check::Any,
        "M-x shell で、シェル統合の印（OSC 133）の無いシェルのプロンプトの形（正規表現。emacs の shell-prompt-pattern と同じ）。空なら使わない";
    shell_error_buffer: String = "*Shell Command Errors*".into(), "shell.error_buffer", Global, Check::Any,
        "M-! と M-| の標準エラーを入れるバッファ（emacs の shell-command-default-error-buffer）。空なら、標準出力と混ぜる";
    shell_coding: String = String::new(), "shell.coding", Global, Check::Coding { allow_empty: true },
        "シェルのコマンドの入出力の文字コード。空なら、出力が UTF-8 として読めれば UTF-8、読めなければ OS の既定（Windows は OEM のコードページ。日本語なら CP932）で読み、入力は UTF-8 で渡す。入力の改行は Windows は CRLF、ほかは LF（-unix / -dos を付けるとそれに従う）";
    terminal_macos_shell: String = String::new(), "terminal.macos_shell", Global, Check::Program,
        "macOS の M-x vterm で動かす既定のシェル（\"zsh -l\" のように引数も書ける。空白を含むパスは \\\" で囲む）。空なら候補の最初のもの。候補も空なら $SHELL（無ければ zsh）";
    terminal_macos_shells: Vec<String> = Vec::new(), "terminal.macos_shells", Global, Check::Program,
        "macOS の C-u M-x vterm で選ぶ、シェルの候補（[\"zsh -l\", \"bash\", \"nu\"] など）。空なら、PATH にあるもの（zsh、bash、fish、nu、sh）";
    terminal_linux_shell: String = String::new(), "terminal.linux_shell", Global, Check::Program,
        "Linux（とほかの Unix）の M-x vterm で動かす既定のシェル。書き方と、空のときは macos_shell と同じ";
    terminal_linux_shells: Vec<String> = Vec::new(), "terminal.linux_shells", Global, Check::Program,
        "Linux（とほかの Unix）の C-u M-x vterm で選ぶ、シェルの候補";
    terminal_windows_shell: String = String::new(), "terminal.windows_shell", Global, Check::Program,
        "Windows の M-x vterm で動かす既定のシェル。空なら候補の最初のもの。候補も空なら pwsh（PATH に無ければ cmd.exe）";
    terminal_windows_shells: Vec<String> = Vec::new(), "terminal.windows_shells", Global, Check::Program,
        "Windows の C-u M-x vterm で選ぶ、シェルの候補。空なら、PATH にあるもの（pwsh、powershell、cmd、nyagos、nu）";
    terminal_editor_keys: Vec<String> = ["C-c", "C-x", "C-u", "C-h", "M-x", "M-:"].map(String::from).to_vec(),
        "terminal.editor_keys", Global, Check::Any,
        "M-x vterm で、端末に送らずにエディタが受けるキー（C-c は、一覧に無くてもエディタが受ける）";
    terminal_scrollback: usize = 10_000, "terminal.scrollback", Global, Check::Range(100, 1_000_000),
        "M-x vterm で、画面から流れた行をいくつまで残すか";
    terminal_kill_buffer_on_exit: bool = true, "terminal.kill_buffer_on_exit", Global, Check::Any,
        "M-x vterm のシェルが終わったら、バッファを閉じる（起動してすぐに失敗したときと、コピーモードの間は残す）";
    terminal_images: bool = true, "terminal.images", Global, Check::Any,
        "M-x vterm のアプリ（yazi など）に、画像（kitty graphics）を使わせる。画像を出せる端末（Rex、kitty、WezTerm）でだけ効く。出し方は markdown.preview_images に従う（\"none\" なら \"auto\" とみなす）";
    mcp_exclude: Vec<String> = [".env", ".env.*", "*.pem", "*.key", "*.p12", "*.pfx", "id_rsa*", "id_ecdsa*", "id_ed25519*", ".git/**"].map(String::from).to_vec(),
        "mcp.exclude", Global, Check::Guarded,
        "MCP（syake mcp）でエージェントに見せないファイルのパターン（* は / をまたがず、** はまたぐ。/ を含まないパターンはファイルやフォルダの名前と比べる）";
    lsp_enabled: bool = true, "lsp.enabled", Global, Check::Any,
        "LSP を使う（言語ごとのサーバーのコマンドが PATH にあれば、その言語のファイルを開いたときに起動する）";
    lsp_prestart: Vec<String> = vec!["rust".into()], "lsp.prestart", Global, Check::Any,
        "バックエンドを起動したら、ファイルを開く前にサーバーを起動しておく言語（rust、typescript、python、php、csharp）。プロジェクトのルートにその言語の印（Cargo.toml、package.json、pyproject.toml、composer.json、*.sln か *.csproj）があるときだけ。rust-analyzer のように準備に時間のかかるサーバーを、先に動かしておく";
    lsp_rust: Vec<String> = vec!["rust-analyzer".into()], "lsp.rust.command", Global, Check::Program,
        "Rust の LSP サーバーのコマンドと引数。空の配列なら使わない";
    lsp_python: Vec<String> = vec!["ruff".into(), "server".into()], "lsp.python.command", Global, Check::Program,
        "Python の LSP サーバーのコマンドと引数。空の配列なら使わない";
    lsp_toml: Vec<String> = vec!["taplo".into(), "lsp".into(), "stdio".into()], "lsp.toml.command", Global, Check::Program,
        "TOML の LSP サーバーのコマンドと引数。空の配列なら使わない";
    lsp_json: Vec<String> = vec!["vscode-json-language-server".into(), "--stdio".into()], "lsp.json.command", Global,
        Check::Program, "JSON の LSP サーバーのコマンドと引数。空の配列なら使わない";
    lsp_typescript: Vec<String> = vec!["tsc".into(), "--lsp".into(), "--stdio".into()], "lsp.typescript.command",
        Global, Check::Program,
        "JavaScript と TypeScript（JSX、TSX も）の LSP サーバーのコマンドと引数。既定は TypeScript 7 の tsc。TypeScript 6 までなら [\"typescript-language-server\", \"--stdio\"]。同じルートなら 1 つのサーバーで扱う。空の配列なら使わない";
    lsp_php: Vec<String> = vec!["intelephense".into(), "--stdio".into()], "lsp.php.command", Global, Check::Program,
        "PHP の LSP サーバーのコマンドと引数。既定は intelephense（npm install -g intelephense）。phpactor なら [\"phpactor\", \"language-server\"]。空の配列なら使わない";
    lsp_csharp: Vec<String> = vec!["csharp-ls".into()], "lsp.csharp.command", Global, Check::Program,
        "C# の LSP サーバーのコマンドと引数。既定は csharp-ls（dotnet tool install --global csharp-ls）。OmniSharp なら [\"OmniSharp\", \"-lsp\"]。空の配列なら使わない";
}

pub fn spec(key: &str) -> Option<&'static Spec> {
    SCHEMA.iter().find(|s| s.key == key)
}

/// 設定のエラー
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigError {
    pub path: PathBuf,
    /// 行と桁（1 から）
    pub line: usize,
    pub col: usize,
    pub msg: String,
}

impl ConfigError {
    /// エコー領域に出す短い形（フォルダの名前とファイル名。`syake/config.toml:2:13: …`）
    pub fn short(&self) -> String {
        let mut parts: Vec<String> = self.path.iter().rev().take(2).map(|c| c.to_string_lossy().into_owned()).collect();
        parts.reverse();
        format!("{}:{}:{}: {}", parts.join("/"), self.line, self.col, self.msg)
    }
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{}:{}: {}", self.path.display(), self.line, self.col, self.msg)
    }
}

/// プロファイルの条件
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct When {
    os: Option<Vec<String>>,
    term: Option<Vec<String>>,
}

/// 設定を当てはめるときの条件
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ctx {
    pub os: String,
    /// 端末（`TERM_PROGRAM`）。全体の設定では None
    pub term: Option<String>,
}

impl Ctx {
    /// 全体で 1 つの設定を当てはめるとき
    pub fn global() -> Self {
        Self { os: std::env::consts::OS.into(), term: None }
    }

    pub fn for_term(term_program: Option<&str>) -> Self {
        Self { os: std::env::consts::OS.into(), term: term_program.map(str::to_string) }
    }
}

impl When {
    fn matches(&self, ctx: &Ctx) -> bool {
        let os_ok = self.os.as_ref().is_none_or(|xs| xs.iter().any(|x| x.eq_ignore_ascii_case(&ctx.os)));
        let term_ok = self
            .term
            .as_ref()
            .is_none_or(|xs| ctx.term.as_ref().is_some_and(|t| xs.iter().any(|x| x.eq_ignore_ascii_case(t))));
        os_ok && term_ok
    }
}

#[derive(Clone, Debug)]
enum Entry {
    Set { key: &'static str, value: Value, at: String },
    Key { keys: Vec<KeyEv>, cmd: Option<Bound> },
}

/// 1 つのファイルの基本の設定、または 1 つのプロファイル
#[derive(Clone, Debug)]
struct Layer {
    when: When,
    entries: Vec<Entry>,
}

/// 読み込んだ設定（ファイルの中身と、当てはめる前の設定の並び）
#[derive(Clone, Debug, Default)]
pub struct Config {
    layers: Vec<Layer>,
    /// 読んだファイルと、その中身のハッシュ（無いファイルは None）
    pub files: Vec<(PathBuf, Option<u64>)>,
    /// 信頼していないので外した、プログラムを動かす設定（名前と、書いた場所）と、そのファイルと中身
    pub untrusted: Vec<(&'static str, String)>,
    pub untrusted_file: Option<(PathBuf, String)>,
}

/// 読んだファイルの中身のハッシュ（変わったかどうかを確かめる）
pub fn file_hashes(paths: &[PathBuf]) -> Vec<(PathBuf, Option<u64>)> {
    paths.iter().map(|p| (p.clone(), std::fs::read(p).ok().map(|b| file::hash(&b)))).collect()
}

/// バイトの位置を (行, 桁) にする（1 から。桁は文字で数える）
fn line_col(src: &str, at: usize) -> (usize, usize) {
    let at = at.min(src.len());
    let before = &src[..at];
    let line = before.matches('\n').count() + 1;
    let col = before.rsplit('\n').next().unwrap_or("").chars().count() + 1;
    (line, col)
}

struct Reader<'a> {
    path: &'a Path,
    src: &'a str,
    errors: Vec<ConfigError>,
}

impl Reader<'_> {
    fn error(&mut self, span: Option<Range<usize>>, msg: impl Into<String>) {
        let (line, col) = line_col(self.src, span.map_or(0, |r| r.start));
        self.errors.push(ConfigError { path: self.path.to_path_buf(), line, col, msg: msg.into() });
    }

    fn at(&self, span: Option<Range<usize>>) -> String {
        let (line, _) = line_col(self.src, span.map_or(0, |r| r.start));
        let name = self.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        format!("{name}:{line}")
    }

    /// 表をたどって、設定を集める
    fn walk(&mut self, t: &Table, prefix: &str, layer: &mut Layer, term_profile: bool) {
        for (k, item) in t.iter() {
            let key_span = t.key(k).and_then(|k| k.span());
            let path = if prefix.is_empty() { k.to_string() } else { format!("{prefix}.{k}") };
            match item {
                Item::Table(sub) => self.walk(sub, &path, layer, term_profile),
                Item::Value(Value::InlineTable(it)) => {
                    let sub = it.clone().into_table();
                    let before = self.errors.len();
                    self.walk(&sub, &path, layer, term_profile);
                    // 写した表は位置を持たないので、インラインの表の位置にする
                    let span = item.span();
                    for e in &mut self.errors[before..] {
                        let (line, col) = line_col(self.src, span.clone().map_or(0, |r| r.start));
                        (e.line, e.col) = (line, col);
                    }
                }
                Item::Value(v) => match spec(&path) {
                    Some(s) => {
                        if let Err(e) = Settings::default().set(s.key, v) {
                            self.error(item.span(), format!("{path}: {e}"));
                        } else if term_profile && s.scope == Scope::Global {
                            self.error(
                                key_span,
                                tr!("{key} applies to the whole editor, so it cannot be in a profile that has a term condition", key = path),
                            );
                        } else {
                            let at = self.at(item.span());
                            layer.entries.push(Entry::Set { key: s.key, value: v.clone(), at });
                        }
                    }
                    None => self.error(key_span, tr!("There is no setting named {key}", key = path)),
                },
                Item::ArrayOfTables(_) => {
                    self.error(key_span, tr!("{key}: an array of tables ([[...]]) is not allowed", key = path))
                }
                Item::None => {}
            }
        }
    }

    /// `[keys]` の表（"C-x C-f" = "find-file"。"" なら割り当てを外す）
    fn keys(&mut self, t: &Table, layer: &mut Layer, term_profile: bool) {
        if term_profile {
            self.error(t.span(), tr!("Key bindings cannot be in a profile that has a term condition"));
            return;
        }
        for (k, item) in t.iter() {
            let key_span = t.key(k).and_then(|k| k.span());
            let keys = match keymap::parse_keys(k) {
                Ok(keys) => keys,
                Err(e) => {
                    self.error(key_span, e);
                    continue;
                }
            };
            let Some(name) = item.as_str() else {
                self.error(item.span(), tr!("\"{key}\" must be a command name (a string)", key = k));
                continue;
            };
            // 組み込みに無い名前は、拡張（init.scm）のコマンドとみなす。拡張を読んだ後で、無ければ知らせる
            let cmd = (!name.is_empty()).then(|| Bound::from_name(name));
            layer.entries.push(Entry::Key { keys, cmd });
        }
    }

    fn when(&mut self, item: &Item) -> When {
        let mut w = When::default();
        let Some(t) = item.as_table_like() else {
            self.error(item.span(), tr!("when must be a table like {{ os = \"...\", term = \"...\" }}"));
            return w;
        };
        for (k, v) in t.iter() {
            let list = match v {
                Item::Value(Value::String(s)) => Some(vec![s.value().clone()]),
                Item::Value(Value::Array(a)) => a.iter().map(|x| x.as_str().map(str::to_string)).collect(),
                _ => None,
            };
            let Some(list) = list else {
                self.error(item.span(), tr!("{key} in when must be a string or an array of strings", key = k));
                continue;
            };
            match k {
                "os" => w.os = Some(list),
                "term" => w.term = Some(list),
                _ => self.error(item.span(), tr!("There is no condition named {key} in when (os, term)", key = k)),
            }
        }
        w
    }

    /// ファイルの中身を、基本の設定とプロファイルに分ける
    fn document(&mut self, root: &Table) -> Vec<Layer> {
        let mut base = Layer { when: When::default(), entries: Vec::new() };
        let mut profiles = Vec::new();
        for (k, item) in root.iter() {
            match (k, item) {
                ("keys", Item::Table(t)) => self.keys(t, &mut base, false),
                ("profile", Item::Table(t)) => {
                    for (name, p) in t.iter() {
                        let Some(pt) = p.as_table() else {
                            self.error(p.span(), tr!("profile.{name} must be a table ([profile.{name}])", name));
                            continue;
                        };
                        let when = pt.get("when").map(|w| self.when(w)).unwrap_or_default();
                        let term_profile = when.term.is_some();
                        let mut layer = Layer { when, entries: Vec::new() };
                        let mut body = pt.clone();
                        body.remove("when");
                        if let Some(Item::Table(keys)) = pt.get("keys") {
                            body.remove("keys");
                            self.keys(keys, &mut layer, term_profile);
                        }
                        // 写した表でも、中の値の位置は残る
                        self.walk(&body, "", &mut layer, term_profile);
                        profiles.push(layer);
                    }
                }
                _ => {}
            }
        }
        self.walk_root(root, &mut base);
        let mut out = vec![base];
        out.extend(profiles);
        out
    }

    /// 最上位の、keys と profile 以外の表
    fn walk_root(&mut self, root: &Table, base: &mut Layer) {
        let mut t = root.clone();
        t.remove("keys");
        t.remove("profile");
        // 写しても、中の値と名前の位置は残る
        self.walk(&t, "", base, false);
    }
}

impl Config {
    /// 設定のファイルを順に読む（無いファイルは飛ばす）。エラーがあれば、すべてのエラーを返す
    #[cfg(test)]
    pub fn load(paths: &[PathBuf]) -> Result<Self, Vec<ConfigError>> {
        Self::load_with_trust(paths, |_, _| true)
    }

    /// [`Config::load`] と同じ。ただし `trusted(ファイル, 中身)` が偽のファイルからは、プログラムを動かす設定
    /// （[`Check::Program`]）を外す（外したものは [`Config::untrusted`] に残す）
    pub fn load_with_trust(paths: &[PathBuf], trusted: impl Fn(&Path, &str) -> bool) -> Result<Self, Vec<ConfigError>> {
        let mut layers = Vec::new();
        let mut errors = Vec::new();
        let mut untrusted = Vec::new();
        let mut untrusted_file = None;
        for path in paths {
            let src = match std::fs::read_to_string(path) {
                Ok(s) => s,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => {
                    errors.push(ConfigError {
                        path: path.clone(),
                        line: 1,
                        col: 1,
                        msg: tr!("Cannot read it: {error}", error = e),
                    });
                    continue;
                }
            };
            let doc = match toml_edit::Document::parse(src.clone()) {
                Ok(d) => d,
                Err(e) => {
                    let (line, col) = line_col(&src, e.span().map_or(0, |r| r.start));
                    let msg = e.message().trim().to_string();
                    errors.push(ConfigError {
                        path: path.clone(),
                        line,
                        col,
                        msg: tr!("Not valid TOML: {error}", error = msg),
                    });
                    continue;
                }
            };
            let mut r = Reader { path, src: &src, errors: Vec::new() };
            let mut doc_layers = r.document(doc.as_table());
            errors.extend(r.errors);
            if !trusted(path, &src) {
                let before = untrusted.len();
                for l in &mut doc_layers {
                    l.entries.retain(|e| match e {
                        Entry::Set { key, at, .. } if spec(key).is_some_and(|s| s.check.runs_program()) => {
                            untrusted.push((*key, at.clone()));
                            false
                        }
                        _ => true,
                    });
                }
                if untrusted.len() > before {
                    untrusted_file = Some((path.clone(), src.clone()));
                }
            }
            layers.extend(doc_layers);
        }
        errors.sort_by(|a, b| (&a.path, a.line, a.col).cmp(&(&b.path, b.line, b.col)));
        let cfg = Self { layers, files: file_hashes(paths), untrusted, untrusted_file };
        // キーバインドの重なり（プレフィックスとコマンド）も確かめる
        if let Err(e) = cfg.keymap() {
            errors.push(ConfigError { path: paths.first().cloned().unwrap_or_default(), line: 1, col: 1, msg: e });
        }
        if errors.is_empty() { Ok(cfg) } else { Err(errors) }
    }

    fn layers_for<'a>(&'a self, ctx: &'a Ctx) -> impl Iterator<Item = &'a Layer> + 'a {
        self.layers.iter().filter(move |l| l.when.matches(ctx))
    }

    /// 条件に合う設定を当てはめる。それぞれの設定をどこで決めたか（`config.toml:3`）も返す
    pub fn resolve(&self, ctx: &Ctx) -> (Settings, Vec<(&'static str, String)>) {
        let mut s = Settings::default();
        let mut origins: Vec<(&'static str, String)> = Vec::new();
        for l in self.layers_for(ctx) {
            for e in &l.entries {
                if let Entry::Set { key, value, at } = e {
                    // 読み込んだときに確かめた
                    let _ = s.set(key, value);
                    origins.retain(|(k, _)| k != key);
                    origins.push((key, at.clone()));
                }
            }
        }
        (s, origins)
    }

    /// 既定のキーバインドに、設定の割り当てを重ねる
    pub fn keymap(&self) -> Result<Keymap, String> {
        let mut m = Keymap::default();
        let ctx = Ctx::global();
        for l in self.layers_for(&ctx) {
            for e in &l.entries {
                if let Entry::Key { keys, cmd } = e {
                    m.set(keys, cmd.clone())?;
                }
            }
        }
        Ok(m)
    }
}

/// 設定のファイルの雛形（設定の一覧から作る。どれもコメントにしておく）
pub fn template() -> String {
    let mut out = String::from(
        "# syake-editor の設定。行頭の # を外すと有効になる。保存すると、すぐに反映する\n\
         # （エラーがあれば、どの設定も当てはめず、前の設定のままにする）。\n\
         # 設定の一覧と、いまの値は M-x describe-settings で見られる。\n",
    );
    let mut section = "";
    for s in SCHEMA {
        let (sec, name) = s.key.split_once('.').expect("表の名前と、その中の名前");
        if sec != section {
            out.push_str(&format!("\n# [{sec}]\n"));
            section = sec;
        }
        let def = Settings::default().get(s.key).expect("一覧にある");
        let scope = if s.scope == Scope::View { "（端末のプロファイルで変えられる）" } else { "" };
        out.push_str(&format!("# {}{scope}\n# {name} = {def}\n", s.doc));
    }
    out.push_str(
        "\n# キーバインド（左にキー、右にコマンドの名前。\"\" で割り当てを外す。init.scm で定義したコマンドも書ける）\n\
         # [keys]\n\
         # \"C-x C-g\" = \"keyboard-quit\"\n\
         # \"C-z\" = \"undo\"\n\
         \n\
         # 端末や OS ごとの設定（プロファイル）。term は端末の TERM_PROGRAM（WezTerm など）\n\
         # [profile.wezterm-win]\n\
         # when = { os = \"windows\", term = \"wezterm\" }\n\
         # [profile.wezterm-win.display]\n\
         # ambiguous_width = 2\n",
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Dir(PathBuf);
    impl Dir {
        fn new(name: &str) -> Self {
            let p = std::env::temp_dir().join(format!("syake-config-test-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p).unwrap();
            Dir(p)
        }
        fn write(&self, name: &str, text: &str) -> PathBuf {
            let p = self.0.join(name);
            std::fs::write(&p, text).unwrap();
            p
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn errors(paths: &[PathBuf]) -> Vec<String> {
        crate::test_ja();
        Config::load(paths).unwrap_err().iter().map(|e| format!("{}:{}: {}", e.line, e.col, e.msg)).collect()
    }

    #[test]
    fn 読んで当てはめる() {
        let d = Dir::new("basic");
        let user = d.write(
            "user.toml",
            "[editor]\ntab_width = 4\n\n[autosave]\nenabled = false\n\n[keys]\n\"C-z\" = \"undo\"\n\"C-x C-f\" = \"\"\n",
        );
        let proj = d.write("proj.toml", "editor.tab_width = 2\nsearch = { case_fold = \"ignore\" }\n");
        let cfg = Config::load(&[user.clone(), proj, d.0.join("none.toml")]).unwrap();
        let (s, origins) = cfg.resolve(&Ctx::global());
        assert_eq!((s.tab_width, s.autosave, s.case_fold.as_str()), (2, false, "ignore"), "プロジェクトが後");
        assert_eq!(s.kill_ring_max, 120, "書いていないものは既定値");
        assert!(origins.contains(&("editor.tab_width", "proj.toml:1".into())), "{origins:?}");
        let m = cfg.keymap().unwrap();
        let k = |s: &str| keymap::parse_keys(s).unwrap();
        assert_eq!(m.lookup(&k("C-z")), keymap::Lookup::Command(keymap::Cmd::Undo));
        assert_eq!(m.lookup(&k("C-x C-f")), keymap::Lookup::None);
        assert_eq!(cfg.files[2].1, None, "無いファイルも覚える（作られたら読む）");
    }

    #[test]
    fn プロファイルは条件に合うものだけ() {
        let d = Dir::new("profile");
        let p = d.write(
            "c.toml",
            "[display]\nambiguous_width = 1\n\n\
             [profile.wez]\nwhen = { term = [\"WezTerm\", \"kitty\"] }\n[profile.wez.display]\nambiguous_width = 2\n\n\
             [profile.other-os]\nwhen = { os = \"no-such-os\" }\n[profile.other-os.editor]\ntab_width = 3\n",
        );
        let cfg = Config::load(&[p]).unwrap();
        assert_eq!(cfg.resolve(&Ctx::for_term(Some("wezterm"))).0.ambiguous_width, 2, "大文字と小文字は区別しない");
        assert_eq!(cfg.resolve(&Ctx::for_term(Some("Apple_Terminal"))).0.ambiguous_width, 1);
        assert_eq!(cfg.resolve(&Ctx::global()).0.ambiguous_width, 1);
        assert_eq!(cfg.resolve(&Ctx::global()).0.tab_width, 8);
    }

    #[test]
    fn エラーは位置を示し_どれも当てはめない() {
        let d = Dir::new("errors");
        let p = d.write(
            "c.toml",
            "[editor]\ntab_width = 99\nno_such = 1\n\n[files]\ncharset = \"sjis-x\"\n\n[keys]\n\"C-x <f99>\" = \"undo\"\n\"C-z\" = \"no-such-command\"\n\n\
             [profile.p]\nwhen = { term = \"wezterm\" }\n[profile.p.autosave]\nenabled = false\n",
        );
        let e = errors(&[p]);
        assert_eq!(
            e,
            [
                "2:13: editor.tab_width: 1 から 16 までの整数を書く（99 が書いてある）",
                "3:1: editor.no_such という設定は無い",
                "6:11: files.charset: \"sjis-x\" という文字コードは無い（\"utf-8\"、\"shift_jis\"、\"euc-jp\" など）",
                "9:1: キーの表記が不正: \"C-x <f99>\"（例: \"C-x C-f\"、\"M-<\"、\"<f5>\"）",
                "15:1: autosave.enabled は全体で 1 つの設定なので、term の条件のあるプロファイルには書けない",
            ]
        );
        let p = d.write("bad.toml", "[editor\ntab_width = 4\n");
        assert!(errors(&[p])[0].starts_with("1:8: TOML として読めない"), "{:?}", errors(&[d.0.join("bad.toml")]));
        let p = d.write("prefix.toml", "[keys]\n\"C-x\" = \"undo\"\n");
        assert!(errors(&[p])[0].contains("C-x はプレフィックスなので"));
    }

    #[test]
    fn 雛形は_toml_として読め_コメントを外しても通る() {
        let t = template();
        let uncommented: String = t
            .lines()
            .filter(|l| l.starts_with("# [") || l.contains(" = "))
            .map(|l| l.trim_start_matches("# ").to_string() + "\n")
            .collect();
        let d = Dir::new("template");
        let p = d.write("c.toml", &uncommented);
        let cfg = Config::load(&[p]).unwrap_or_else(|e| panic!("{e:?}\n{uncommented}"));
        assert_eq!(cfg.resolve(&Ctx::global()).0, Settings::default());
    }

    /// リポジトリのルートの config-sample.toml（設定を足したり既定値を変えたりしたら、こちらも直す）
    const SAMPLE: &str = include_str!("../../../config-sample.toml");

    #[test]
    fn 設定のサンプルは読め_すべての設定を既定値で載せている() {
        let d = Dir::new("sample");
        // そのままなら、既定と同じ
        let cfg = Config::load(&[d.write("as-is.toml", SAMPLE)]).unwrap_or_else(|e| panic!("{e:?}"));
        assert_eq!(cfg.resolve(&Ctx::global()).0, Settings::default());
        // 値の行（表の名前、設定、キーバインド）のコメントを外しても通る
        let value_line = |l: &str| {
            let b = l.strip_prefix("# ").unwrap_or("");
            (b.starts_with('[') && b.ends_with(']'))
                || b.split_once(" = ").is_some_and(|(k, _)| {
                    k.chars().all(|c| c.is_ascii_lowercase() || c == '_') || (k.starts_with('"') && k.ends_with('"'))
                })
        };
        let uncommented: String = SAMPLE.lines().filter(|l| value_line(l)).map(|l| l[2..].to_string() + "\n").collect();
        let cfg = Config::load(&[d.write("uncommented.toml", &uncommented)])
            .unwrap_or_else(|e| panic!("{e:?}\n{uncommented}"));
        assert!(cfg.keymap().is_ok());
        assert!(!cfg.layers.is_empty());
        // すべての設定が、その表の中に既定値で載っている
        let mut section = String::new();
        let mut found = Vec::new();
        for l in SAMPLE.lines() {
            let Some(b) = l.strip_prefix("# ") else { continue };
            if b.starts_with("[profile") {
                section.clear();
            } else if let Some(t) = b.strip_prefix('[').and_then(|b| b.strip_suffix(']')) {
                section = t.to_string();
            } else if let Some((k, v)) = b.split_once(" = ")
                && !section.is_empty()
            {
                found.push((format!("{section}.{k}"), v.to_string()));
            }
        }
        for s in SCHEMA {
            let def = Settings::default().get(s.key).expect("一覧にある");
            assert!(found.contains(&(s.key.to_string(), def.clone())), "{} = {def} がサンプルに無い", s.key);
        }
    }
}
