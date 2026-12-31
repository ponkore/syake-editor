//! 設定（TOML。docs/concept-r4.md §4-6）。
//!
//! - 読むファイル: ユーザーの設定（`<設定のフォルダ>/config.toml`）→ プロジェクトの設定（`<ルート>/.syake/config.toml`）
//! - 設定の一覧（[`SCHEMA`]）を唯一の情報源にする。検証、既定値、説明（M-x customize）、雛形をここから作る
//! - 検証に通らない設定は、どれも当てはめない（エラーの位置を `ファイル:行:桁` で示し、それまでの設定のままにする）
//! - プロファイル: `[profile.<名前>]` に `when = { os = "windows", term = "wezterm" }` と設定を書く。
//!   当てはめる順は、ユーザーの基本の設定 → 条件に合うユーザーのプロファイル → プロジェクトの基本の設定 →
//!   条件に合うプロジェクトのプロファイル（書いた順）。表は深くマージし、値は後のもので置き換える（§8 の B2）
//! - major mode ごとの設定: `[mode.<名前>]`（言語の名前か、`define-mode` のモードの名前）。`when` の `mode` に書いても
//!   同じ。基本の設定の後、プロファイルの前に当てはめる。書けるのは [`PER_MODE`] の設定だけ。使う所では、ビューの
//!   設定ではなく `Editor::local`（いまのバッファの設定）から読む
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
    /// 時刻の書式（strftime の `%H:%M` など）。空なら出さない
    TimeFormat,
    /// 対にする 2 文字（`"「」"`、`"$$"`）の配列
    Pairs,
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

/// いまの時刻を、書式 `format`（strftime）で書いたもの
pub fn clock_text(format: &str) -> Result<String, String> {
    jiff::fmt::strtime::format(format, &jiff::ZonedDateTime::now()).map_err(|e| e.to_string())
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
            Check::TimeFormat => match clock_text(s) {
                Ok(_) => Ok(s.to_string()),
                Err(e) => Err(tr!("\"{format}\" is not a time format: {error}", format = s, error = e)),
            },
            _ => Ok(s.to_string()),
        }
    }
    fn to_toml(&self) -> String {
        Value::from(self.as_str()).to_string().trim().to_string()
    }
}

impl SettingValue for Vec<String> {
    fn from_value(v: &Value, check: Check) -> Result<Self, String> {
        let a = v.as_array().ok_or_else(|| tr!("Write an array of strings (found: {found})", found = v.type_name()))?;
        a.iter()
            .map(|x| {
                let s = x
                    .as_str()
                    .ok_or_else(|| tr!("The array must have only strings (found: {found})", found = x.type_name()))?;
                let ok = |c: char| !c.is_alphanumeric() && !c.is_whitespace() && !c.is_control() && c != '\\';
                // 2 文字の記号か、空白で区切った、2 文字以上の開きと閉じ
                let part = |s: &str| !s.is_empty() && !s.chars().any(|c| c.is_whitespace() || c.is_control());
                let pair = match s.split_once(' ') {
                    Some((a, b)) => part(a) && part(b) && a.chars().count().max(b.chars().count()) > 1,
                    None => s.chars().count() == 2 && s.chars().all(ok),
                };
                if matches!(check, Check::Pairs) && !pair {
                    return Err(tr!(
                        "Write each pair as two symbols, such as \"<>\" or \"$$\", or as its opening and closing separated by a space, such as \"<% %>\" (found: \"{found}\")",
                        found = s
                    ));
                }
                Ok(s.to_string())
            })
            .collect()
    }
    fn to_toml(&self) -> String {
        let a: toml_edit::Array = self.iter().map(String::as_str).collect();
        Value::Array(a).to_string().trim().to_string()
    }
}

/// 長い行を折り返さないか（editor.truncate_lines）
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Truncate {
    Never,
    Always,
    /// 左右に分けて、端末より幅が狭いウィンドウだけ（emacs の truncate-partial-width-windows）
    Split,
}

impl SettingValue for Truncate {
    fn from_value(v: &Value, _check: Check) -> Result<Self, String> {
        match (v.as_bool(), v.as_str()) {
            (Some(on), _) => Ok(if on { Self::Always } else { Self::Never }),
            (_, Some("split")) => Ok(Self::Split),
            (_, Some(s)) => Err(tr!("Write true, false or \"split\" (found: {found})", found = format!("\"{s}\""))),
            _ => Err(tr!("Write true, false or \"split\" (found: {found})", found = v.type_name())),
        }
    }
    fn to_toml(&self) -> String {
        match self {
            Self::Never => "false",
            Self::Always => "true",
            Self::Split => "\"split\"",
        }
        .into()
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
            pub fn set(&mut self, key: &str, v: &Value) -> Result<(), String> {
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
        "Width of a tab, in columns";
    indent_width: usize = 0, "editor.indent_width", View, Check::Range(0, 16),
        "Width of one indentation level, in columns (editorconfig comes first). 0 decides it by the language (4 for Rust, Python, C#, PHP, SQL and shell, 2 for the others), or uses the tab width when indenting with tabs";
    indent_tabs: bool = false, "editor.indent_tabs", View, Check::Any,
        "Indent with tabs (editorconfig comes first)";
    electric_indent: bool = true, "editor.electric_indent", View, Check::Any,
        "In buffers with a language (except Markdown), RET indents the new line and TAB indents the current line (like electric-indent-mode and indent-for-tab-command in emacs). Typing a closing bracket indents the line again. The width of one level is editor.indent_width";
    smartparens: bool = true, "editor.smartparens", View, Check::Any,
        "Typing an opening bracket or a quotation mark inserts the closing one, typing a closing one skips over it, DEL in an empty pair deletes both, and with a region the pair surrounds it (like electric-pair-mode and smartparens in emacs). RET in a pair opens a line between. In buffers without a language (such as .txt), only brackets are paired";
    pairs: Vec<String> = Vec::new(), "editor.pairs", View, Check::Pairs,
        "More pairs for smartparens, each written as its two characters (such as \"<>\" or \"$$\") or, if longer, as its opening and closing separated by a space (such as \"<% %>\"), besides the brackets and the quotation marks of the language";
    strict_pairs: bool = false, "editor.strict_pairs", View, Check::Any,
        "Keep brackets and quotation marks balanced when deleting (like smartparens-strict-mode in emacs). DEL and C-d move over a bracket that is not empty, C-k stops before the closing bracket, and C-w, M-d and M-DEL do nothing if they would leave one without its match. C-u C-w kills anyway";
    show_paren: bool = true, "editor.show_paren", View, Check::Any,
        "Highlight the bracket at point (the opening one after point, or the closing one before it) and the matching one (like show-paren-mode in emacs). Unmatched brackets get another color";
    percent_match: bool = true, "editor.percent_match", View, Check::Any,
        "When a bracket (( ) [ ] { }) is right after point (under the cursor), % jumps to the matching one (like % in vim; the mark is set first, so C-u C-SPC returns). Elsewhere, % is inserted as usual. % with a prefix argument and C-q % always insert %";
    mouse: bool = true, "editor.mouse", View, Check::Any,
        "Use the mouse (click to set point and select a window, drag to select a region, drag a mode line or a dividing line to resize windows, and scroll with the wheel). To select text with the terminal itself, hold Shift";
    fill_column: usize = 70, "editor.fill_column", View, Check::Range(10, 1000),
        "Line width, in columns, when M-q fills a paragraph";
    truncate_lines: Truncate = Truncate::Never, "editor.truncate_lines", View, Check::Any,
        "Show each long line on one screen line instead of folding it (truncate-lines in emacs). The view scrolls sideways to keep point visible, and $ marks the side with more text. With \"split\", only in windows narrower than the terminal (split side by side). C-x x t changes it for one buffer";
    word_wrap: bool = false, "editor.word_wrap", View, Check::Any,
        "Fold long lines at word boundaries (word-wrap in emacs) instead of at the edge of the window. Japanese text can be folded between any characters, except where a line must not start or end";
    next_screen_context_lines: usize = 2, "editor.next_screen_context_lines", View, Check::Range(0, 100),
        "Number of lines kept from the previous screen when C-v / M-v turns a page (next-screen-context-lines in emacs)";
    scroll_error_top_bottom: bool = false, "editor.scroll_error_top_bottom", View, Check::Any,
        "When C-v / M-v cannot scroll any further, move point to the end / beginning of the buffer (scroll-error-top-bottom in emacs). With false, only a message is shown";
    kill_ring_max: usize = crate::editor::KILL_RING_MAX, "editor.kill_ring_max", Global, Check::Range(1, 10_000),
        "Number of entries kept in the kill ring";
    ambiguous_width: usize = 1, "display.ambiguous_width", View, Check::Range(1, 2),
        "Width of characters whose width is ambiguous (such as ○, ※, ① and Greek letters). Match it to the terminal";
    language: String = "auto".into(), "display.language", Global, Check::OneOf(&["auto", "en", "ja"]),
        "Language of messages (\"auto\": the language of the environment, \"en\", \"ja\"). auto checks the environment variables SYAKE_LANG, LC_ALL, LC_MESSAGES and LANG, then the OS settings; Japanese if they say so, otherwise English. messages/<language>.toml in the configuration directory can change the messages";
    nerd_font_available: bool = false, "display.nerd_font_available", View, Check::Any,
        "The font of the terminal has the icons of Nerd Font (v3). With true, minibuffer candidates (C-x C-f, C-x b, M-x and so on) and the buffer list (C-x C-b) show an icon for each kind of file. This cannot be detected, so set it for each terminal with [profile]. icons.toml in the configuration directory can change the icons";
    hyperlinks: bool = true, "display.hyperlinks", View, Check::Any,
        "Give the links of a preview, and those that a program in M-x vterm marked, to the terminal (OSC 8), so that the terminal can show where they lead and open them. While syake uses the mouse, hold Shift to click them. Only http, https and mailto links are given";
    mode_line_branch: bool = true, "display.mode_line_branch", View, Check::Any,
        "Show the git branch in the built-in mode line (Git-main, or Git:main if the file has changes from HEAD, like vc-mode in emacs)";
    mode_line_function: bool = false, "display.mode_line_function", View, Check::Any,
        "Show the name of the function, the class or the heading at point in the built-in mode line, such as [Editor::render] (like which-function-mode in emacs)";
    mode_line_time: String = String::new(), "display.mode_line_time", View, Check::TimeFormat,
        "Show the time in the mode line, in a format of strftime (such as \"%H:%M\" or \"%m/%d %H:%M\"). Empty: not shown";
    path_separator: String = "/".into(), "display.path_separator", Global, Check::OneOf(&["/", "\\"]),
        "On Windows, the path separator shown in the minibuffer and the echo area (\"/\" or \"\\\\\"). You can type either one. macOS and Linux always use /";
    color_theme: String = "default".into(), "colors.theme", View, Check::Theme,
        "Color theme (\"default\": only the 16 terminal colors; \"auto\": theme_dark or theme_light, by the background of the terminal; \"dark\" / \"light\": colors for terminals with a dark / light background, which is left as it is; \"solarized-dark\", \"solarized-light\", \"gruvbox-dark\", \"gruvbox-light\", \"nord\", \"dracula\": these fill the background too). themes/<name>.toml in the configuration directory also works. Try themes with M-x load-theme, and make one with M-x edit-theme. The other settings in [colors] change single colors of the theme";
    color_theme_dark: String = "dark".into(), "colors.theme_dark", View, Check::Theme,
        "The theme on a terminal with a dark background, if theme is \"auto\"";
    color_theme_light: String = "light".into(), "colors.theme_light", View, Check::Theme,
        "The theme on a terminal with a light background, if theme is \"auto\"";
    color_comment: String = String::new(), "colors.comment", View, Check::Color,
        "Color of comments (empty: the color of the theme)";
    color_string: String = String::new(), "colors.string", View, Check::Color,
        "Color of strings (empty: the color of the theme)";
    color_keyword: String = String::new(), "colors.keyword", View, Check::Color,
        "Color of keywords (empty: the color of the theme)";
    color_function: String = String::new(), "colors.function", View, Check::Color,
        "Color of function names (empty: the color of the theme)";
    color_type: String = String::new(), "colors.type", View, Check::Color,
        "Color of type names (empty: the color of the theme)";
    color_constant: String = String::new(), "colors.constant", View, Check::Color,
        "Color of constants such as numbers and booleans (empty: the color of the theme)";
    color_attribute: String = String::new(), "colors.attribute", View, Check::Color,
        "Color of attributes such as #[...] of Rust and macros (empty: the color of the theme)";
    color_region_bg: String = String::new(), "colors.region_bg", View, Check::Color,
        "Background of the region (empty: the color of the theme)";
    color_paren_match_bg: String = String::new(), "colors.paren_match_bg", View, Check::Color,
        "Background of matching brackets (empty: the color of the theme)";
    color_paren_mismatch_bg: String = String::new(), "colors.paren_mismatch_bg", View, Check::Color,
        "Background of unmatched brackets (empty: the color of the theme)";
    color_popup_bg: String = String::new(), "colors.popup_bg", View, Check::Color,
        "Background of the completion popup (empty: the color of the theme; \"#303030\" in default)";
    color_popup_selected_bg: String = String::new(), "colors.popup_selected_bg", View, Check::Color,
        "Background of the selected candidate in the completion popup (empty: the color of the theme; \"#264f78\" in default)";
    color_popup_selected_fg: String = String::new(), "colors.popup_selected_fg", View, Check::Color,
        "Text color of the selected candidate in the completion popup (empty: the color of the theme; \"15\" in default)";
    color_popup_annotation_fg: String = String::new(), "colors.popup_annotation_fg", View, Check::Color,
        "Text color of annotations, such as types, in the completion popup (empty: the color of the theme; \"246\" in default)";
    color_popup_match_fg: String = String::new(), "colors.popup_match_fg", View, Check::Color,
        "Text color of what matches the typed text in the completion popup, shown in bold (empty: the color of the theme; \"11\" in default)";
    color_snippet_field_bg: String = String::new(), "colors.snippet_field_bg", View, Check::Color,
        "Background of snippet fields, where TAB moves (empty: the color of the theme; \"#4a401c\" in default)";
    clipboard_os: bool = true, "clipboard.os", Global, Check::Any,
        "Connect the kill ring with the OS clipboard (killing writes to it, and C-y reads it first; text copied in another application goes to the front of the kill ring)";
    clipboard_osc52: bool = true, "clipboard.osc52", View, Check::Any,
        "Killing also writes to the clipboard of the terminal (OSC 52; it reaches your local terminal even over SSH. In tmux, turn on set-clipboard)";
    minibuffer_history_size: usize = 100, "minibuffer.history_size", Global, Check::Range(0, 100_000),
        "Number of minibuffer inputs (M-p / M-n) kept in a file for each kind (100, like history-length in emacs; 0 keeps none). Kinds that only choose from the candidates of the moment, such as locations and coding systems, are never kept";
    completion_rows: usize = crate::editor::complete::MAX_ROWS, "completion.max_rows", View, Check::Range(1, 50),
        "Maximum number of rows for minibuffer candidates (at most 1/4 of the height of the terminal)";
    completion_auto: bool = true, "completion.auto", Global, Check::Any,
        "Show LSP completions automatically (after characters that the server defines, and when you pause after typing a word). With false, M-TAB / C-M-i shows them";
    completion_auto_delay_ms: u64 = 150, "completion.auto_delay_ms", Global, Check::Range(0, 5000),
        "Milliseconds from typing a word to asking for completions automatically";
    completion_auto_prefix: usize = 2, "completion.auto_prefix", Global, Check::Range(1, 20),
        "Number of characters in a word needed to show completions automatically";
    hover_auto: bool = true, "hover.auto", Global, Check::Any,
        "When point rests on a symbol, show its type or signature (LSP hover) in the echo area (like eldoc in emacs)";
    hover_auto_delay_ms: u64 = 500, "hover.auto_delay_ms", Global, Check::Range(0, 10_000),
        "Milliseconds from the moment point rests to asking for the documentation automatically";
    which_key_enabled: bool = false, "which_key.enabled", Global, Check::Any,
        "After a prefix such as C-x, list the keys that can follow it and their commands (like which-key in emacs)";
    which_key_delay_ms: u64 = 1000, "which_key.delay_ms", Global, Check::Range(0, 60_000),
        "Milliseconds from typing a prefix to showing the list of the keys that can follow it";
    signature_auto: bool = true, "signature.auto", Global, Check::Any,
        "Show LSP argument hints automatically (when you type characters that the server defines, such as `(` and `,`). With false, M-x lsp-signature-activate shows them";
    search_migemo: bool = false, "search.migemo", Global, Check::Any,
        "Start incremental search with migemo (romaji also finds Japanese). It needs cmigemo and its dictionary (used by the bundled extension syake/migemo). M-m switches it during a search";
    search_lazy_count: bool = true, "search.lazy_count", Global, Check::Any,
        "Show the number of the current match and the total in the incremental search prompt (like 3/10 I-search:; isearch-lazy-count in emacs. Not shown in buffers larger than 8 MiB)";
    case_fold: String = "smart".into(), "search.case_fold", Global, Check::OneOf(&["smart", "ignore", "respect"]),
        "Case sensitivity of incremental search. smart is case-sensitive only when you type an uppercase letter";
    charset: String = String::new(), "files.charset", Global, Check::Coding { allow_empty: true },
        "Coding system to try when opening a file, before guessing from the contents (the BOM and editorconfig come first; a line ending in it is ignored). Empty: only guess";
    new_file_coding: String = "utf-8-unix".into(), "files.new_file_coding", Global, Check::Coding { allow_empty: false },
        "Coding system and line endings of new files (editorconfig comes first). utf-8-dos means CRLF";
    trim_trailing_whitespace: bool = false, "files.trim_trailing_whitespace", View, Check::Any,
        "Delete the spaces and tabs at the ends of lines when saving (trim_trailing_whitespace in .editorconfig comes first). In Markdown they can mean a line break, so set it for each language with [mode]";
    large_file_mib: u64 = file::LARGE_FILE >> 20, "files.large_file_mib", Global, Check::Range(1, 1 << 20),
        "Ask before opening a file larger than this (MiB)";
    delete_empty: bool = false, "files.delete_empty", Global, Check::Any,
        "After saving an empty buffer, ask whether to delete the file (y deletes it and kills the buffer)";
    recent_max: usize = 200, "files.recent_max", Global, Check::Range(0, 10_000),
        "Number of recently used files to keep for C-x C-r (like recentf-max-saved-items in emacs; 0 keeps none). All projects share the list";
    undo_history: bool = false, "files.undo_history", Global, Check::Any,
        "Keep the undo history in a file when saving, so that you can undo after opening the file again or restarting the backend. Deleted text stays on disk too (in undo/ of the state folder, readable only by you)";
    autosave: bool = true, "autosave.enabled", Global, Check::Any,
        "Auto-save unsaved changes";
    autosave_idle_secs: u64 = crate::autosave::IDLE.as_secs(), "autosave.idle_secs", Global, Check::Range(1, 3600),
        "Seconds from the last edit to auto-saving";
    autosave_edits: u64 = crate::autosave::EDITS, "autosave.edits", Global, Check::Range(1, 1_000_000),
        "Auto-save after this number of edits, even while you keep editing";
    syntax: bool = true, "syntax.enabled", Global, Check::Any,
        "Highlight syntax with tree-sitter (only for languages that have a grammar)";
    syntax_max_file_mib: u64 = 5, "syntax.max_file_mib", Global, Check::Range(1, 4096),
        "Do not highlight a file larger than this (MiB). Highlighting uses about 50 times as much memory as the file";
    gutter_git: bool = true, "gutter.git", View, Check::Any,
        "Show a column at the left of lines for changes from HEAD of git (+ added, ~ changed, - removed), for files in a git repository";
    gutter_line_numbers: bool = false, "gutter.line_numbers", View, Check::Any,
        "Show line numbers at the left of lines (M-x display-line-numbers-mode switches them for each buffer)";
    diff_refine: bool = true, "diff.refine", Global, Check::Any,
        "In diffs, and in changes shown in the buffer (C-c C-d), emphasize the words that changed within the lines";
    filer_yazi_ctrl_g: bool = true, "filer.yazi_ctrl_g", Global, Check::Any,
        "C-g in yazi closes it without choosing a file (syake makes a settings directory that adds C-g to your yazi settings and passes it in YAZI_CONFIG_HOME; ~/.config/yazi is used as it is)";
    filer_program: String = "yazi".into(), "filer.program", Global, Check::Program,
        "Executable of the file manager (yazi) for C-x d, looked up in PATH. It must accept --chooser-file like yazi";
    markdown_preview_split: String = "auto".into(), "markdown.preview_split", Global, Check::OneOf(&["right", "below", "auto"]),
        "Where M-x preview (also markdown-preview and so on; for Markdown, AsciiDoc and LaTeX) splits the window (\"right\", \"below\", or \"auto\": below if the terminal screen is tall, right if it is wide). With two or more windows, another window is used without splitting. M-x markdown-preview-toggle-split changes it afterwards";
    markdown_preview_follow: bool = true, "markdown.preview_follow", Global, Check::Any,
        "The preview of a document (Markdown, AsciiDoc or LaTeX) follows point in the original buffer (it scrolls so that the block at point is at the same height as the line of point in the original window). M-x markdown-preview-toggle-follow switches it for each preview";
    markdown_preview_margin: usize = 2, "markdown.preview_margin", Global, Check::Range(0, 40),
        "Left and right margins of the preview of a document (Markdown, AsciiDoc or LaTeX), in columns. In a narrow window they shrink so that the text keeps 20 columns";
    markdown_preview_table_margin: usize = 2, "markdown.preview_table_margin", Global, Check::Range(0, 40),
        "Extra left and right margins of tables in the preview of a document, inside markdown.preview_margin, in columns";
    markdown_preview_table_rules: bool = true, "markdown.preview_table_rules", Global, Check::Any,
        "Draw a line between the rows of tables in the preview of a document. With false, only under the header";
    markdown_preview_mermaid: bool = true, "markdown.preview_mermaid", Global, Check::Any,
        "Draw mermaid code blocks ([mermaid] blocks in AsciiDoc) as diagrams in the preview of a document (with line-drawing characters; diagrams that cannot be drawn or do not fit in the window stay as code)";
    markdown_preview_images: String = "auto".into(), "markdown.preview_images", Global, Check::OneOf(&["auto", "placeholder", "direct", "none"]),
        "Show mermaid diagrams and local image files as images in the preview of a document (\"auto\": depends on the terminal; the Unicode placeholders of kitty graphics if available (Rex, kitty, and tmux in them), or placed directly in WezTerm (outside tmux). \"placeholder\" and \"direct\": assume that the method is available. \"none\": no images). In tmux, turn on allow-passthrough";
    markdown_preview_delay_ms: u64 = 300, "markdown.preview_delay_ms", Global, Check::Range(0, 10_000),
        "Milliseconds from the last edit of the original buffer to redrawing the preview of a document";
    csv_align: bool = true, "csv.align", Global, Check::Any,
        "Align the columns of CSV / TSV files when they are opened (only the display; the contents do not change). M-x csv-align-mode switches it for each buffer";
    csv_header_line: bool = true, "csv.header_line", Global, Check::Any,
        "While the columns are aligned, keep the first line at the top of the window. M-x csv-header-line switches it for each buffer";
    csv_max_width: usize = 60, "csv.max_width", Global, Check::Range(4, 1000),
        "Maximum width of a column, in columns of the screen. Longer text is cut with … and shown when point enters it. The last column is never cut";
    csv_separator: String = " │ ".into(), "csv.separator", Global, Check::Any,
        "What is drawn instead of the delimiter while the columns are aligned. \"  \" draws only spaces";
    org_agenda_files: Vec<String> = Vec::new(), "org.agenda_files", Global, Check::Any,
        "Org files and folders (the .org files directly in them) for M-x org-agenda, such as [\"~/org\", \"~/todo.org\"]. Empty: the .org files that are open and those of the project";
    org_todo_keywords: Vec<String> = Vec::new(), "org.todo_keywords", Global, Check::Any,
        "TODO words for the Org files that have no #+TODO: line, written like that line (such as [\"TODO IN-PROGRESS | DONE\"]; the words after | are the done ones; a word cannot have spaces). C-c C-t and S-<right> go through them in this order. Empty: TODO and DONE";
    org_deadline_warning_days: usize = 14, "org.deadline_warning_days", Global, Check::Range(0, 365),
        "Days before a deadline from which M-x org-agenda shows it on today (a deadline can have its own, such as <2026-12-30 Wed -3d>)";
    org_bullets: String = "◉○✸✿".into(), "org.bullets", Global, Check::Any,
        "Characters drawn instead of the stars of headings in Org files, one for each level (after the last one, the first is used again; only the display, the contents do not change; like org-bullets in emacs). Empty: the stars are shown as they are";
    shell_program: Vec<String> = Vec::new(), "shell.program", Global, Check::Program,
        "Shell for M-! and so on, with the arguments before the command (such as [\"pwsh\", \"-NoProfile\", \"-Command\"]). Empty: $SHELL -c on Unix (/bin/sh -c if it is not set), and cmd.exe /d /s /c on Windows";
    shell_interactive: String = String::new(), "shell.interactive", Global, Check::Program,
        "Shell for M-x shell (such as \"zsh\" or \"pwsh\"; without arguments). Empty: $SHELL on Unix (/bin/sh if it is not set), and pwsh on Windows (cmd.exe if it is not in PATH). zsh, bash, pwsh and cmd read your usual settings, and shell integration (OSC 133 and OSC 7) is added";
    shell_color: bool = true, "shell.color", Global, Check::Any,
        "Keep the colors of the output (SGR) in M-x shell";
    shell_history_size: usize = 500, "shell.history_size", Global, Check::Range(0, 100_000),
        "Number of inputs of M-x shell kept in a file (500, like comint-input-ring-size in emacs; 0 keeps none)";
    shell_prompt_regexp: String = r"^[^#$%>\n]*[#$%>] *".to_string(), "shell.prompt_regexp", Global, Check::Any,
        "Regular expression for the prompt in M-x shell, for shells without the marks of shell integration (OSC 133) (like shell-prompt-pattern in emacs). Empty: not used";
    shell_error_buffer: String = "*Shell Command Errors*".into(), "shell.error_buffer", Global, Check::Any,
        "Buffer for the standard error of M-! and M-| (shell-command-default-error-buffer in emacs). Empty: mixed with the standard output";
    shell_coding: String = String::new(), "shell.coding", Global, Check::Coding { allow_empty: true },
        "Coding system for the input and output of shell commands. Empty: output is read as UTF-8 if it is valid, otherwise in the default of the OS (the OEM code page on Windows; CP932 for Japanese), and input is sent in UTF-8. Line endings of the input are CRLF on Windows and LF elsewhere (-unix / -dos decides them)";
    terminal_macos_shell: String = String::new(), "terminal.macos_shell", Global, Check::Program,
        "Default shell for M-x vterm on macOS (arguments are allowed, like \"zsh -l\"; put a path that has spaces in \\\"). Empty: the first of the choices, or $SHELL if there are none (zsh if it is not set)";
    terminal_macos_shells: Vec<String> = Vec::new(), "terminal.macos_shells", Global, Check::Program,
        "Shells to choose from with C-u M-x vterm on macOS (such as [\"zsh -l\", \"bash\", \"nu\"]). Empty: those in PATH (zsh, bash, fish, nu and sh)";
    terminal_linux_shell: String = String::new(), "terminal.linux_shell", Global, Check::Program,
        "Default shell for M-x vterm on Linux (and other Unix systems). Written like macos_shell, with the same meaning when empty";
    terminal_linux_shells: Vec<String> = Vec::new(), "terminal.linux_shells", Global, Check::Program,
        "Shells to choose from with C-u M-x vterm on Linux (and other Unix systems)";
    terminal_windows_shell: String = String::new(), "terminal.windows_shell", Global, Check::Program,
        "Default shell for M-x vterm on Windows. Empty: the first of the choices, or pwsh if there are none (cmd.exe if it is not in PATH)";
    terminal_windows_shells: Vec<String> = Vec::new(), "terminal.windows_shells", Global, Check::Program,
        "Shells to choose from with C-u M-x vterm on Windows. Empty: those in PATH (pwsh, powershell, cmd, nyagos and nu)";
    terminal_editor_keys: Vec<String> = ["C-c", "C-x", "C-u", "C-h", "M-x", "M-:"].map(String::from).to_vec(),
        "terminal.editor_keys", Global, Check::Any,
        "Keys that the editor receives in M-x vterm instead of the terminal (the editor receives C-c even if it is not listed)";
    terminal_scrollback: usize = 10_000, "terminal.scrollback", Global, Check::Range(100, 1_000_000),
        "Number of lines kept after they scroll off the screen in M-x vterm";
    terminal_kill_buffer_on_exit: bool = true, "terminal.kill_buffer_on_exit", Global, Check::Any,
        "Kill the buffer when the shell of M-x vterm ends (it is kept if the shell failed right after starting, and in copy mode)";
    terminal_images: bool = true, "terminal.images", Global, Check::Any,
        "Let applications in M-x vterm (such as yazi) show images (kitty graphics). It works only in terminals that can show images (Rex, kitty and WezTerm). The method follows markdown.preview_images (\"none\" is treated as \"auto\")";
    mcp_exclude: Vec<String> = [".env", ".env.*", "*.pem", "*.key", "*.p12", "*.pfx", "id_rsa*", "id_ecdsa*", "id_ed25519*", ".git/**"].map(String::from).to_vec(),
        "mcp.exclude", Global, Check::Guarded,
        "Patterns of files hidden from agents in MCP (syake mcp) (* does not match /, ** does. A pattern without / is compared with the names of files and directories)";
    lsp_enabled: bool = true, "lsp.enabled", Global, Check::Any,
        "Use LSP (if the command of the server for a language is in PATH, it starts when a file of that language is opened)";
    lsp_prestart: Vec<String> = vec!["rust".into()], "lsp.prestart", Global, Check::Any,
        "Languages whose servers start with the backend, before a file is opened (rust, typescript, python, php and csharp). Only when the project root has a sign of the language (Cargo.toml, package.json, pyproject.toml, composer.json, *.sln or *.csproj). For servers that need time to get ready, such as rust-analyzer";
    lsp_rust: Vec<String> = vec!["rust-analyzer".into()], "lsp.rust.command", Global, Check::Program,
        "Command and arguments of the LSP server for Rust. An empty array disables it";
    lsp_python: Vec<String> = vec!["ruff".into(), "server".into()], "lsp.python.command", Global, Check::Program,
        "Command and arguments of the LSP server for Python. An empty array disables it";
    lsp_toml: Vec<String> = vec!["taplo".into(), "lsp".into(), "stdio".into()], "lsp.toml.command", Global, Check::Program,
        "Command and arguments of the LSP server for TOML. An empty array disables it";
    lsp_json: Vec<String> = vec!["vscode-json-language-server".into(), "--stdio".into()], "lsp.json.command", Global,
        Check::Program, "Command and arguments of the LSP server for JSON. An empty array disables it";
    lsp_typescript: Vec<String> = vec!["tsc".into(), "--lsp".into(), "--stdio".into()], "lsp.typescript.command",
        Global, Check::Program,
        "Command and arguments of the LSP server for JavaScript and TypeScript (also JSX and TSX). The default is tsc of TypeScript 7. For TypeScript 6 and earlier, use [\"typescript-language-server\", \"--stdio\"]. One server handles all files with the same root. An empty array disables it";
    lsp_php: Vec<String> = vec!["intelephense".into(), "--stdio".into()], "lsp.php.command", Global, Check::Program,
        "Command and arguments of the LSP server for PHP. The default is intelephense (npm install -g intelephense). For phpactor, use [\"phpactor\", \"language-server\"]. An empty array disables it";
    lsp_csharp: Vec<String> = vec!["csharp-ls".into()], "lsp.csharp.command", Global, Check::Program,
        "Command and arguments of the LSP server for C#. The default is csharp-ls (dotnet tool install --global csharp-ls). For OmniSharp, use [\"OmniSharp\", \"-lsp\"]. An empty array disables it";
}

/// major mode ごと（`[mode.<名前>]`）と、バッファごと（拡張の `set-buffer-setting!`）に変えられる設定
pub const PER_MODE: &[&str] = &[
    "editor.tab_width",
    "editor.indent_width",
    "editor.indent_tabs",
    "editor.electric_indent",
    "editor.smartparens",
    "editor.pairs",
    "editor.strict_pairs",
    "editor.show_paren",
    "editor.percent_match",
    "editor.fill_column",
    "editor.truncate_lines",
    "editor.word_wrap",
    "files.trim_trailing_whitespace",
    "gutter.git",
    "gutter.line_numbers",
    "completion.auto",
    "completion.auto_delay_ms",
    "completion.auto_prefix",
    "hover.auto",
    "hover.auto_delay_ms",
    "signature.auto",
];

/// バッファだけの値を確かめる。設定の名前を返す
pub fn check_local(key: &str, v: &Value) -> Result<&'static str, String> {
    Settings::default().set(key, v)?;
    PER_MODE.iter().copied().find(|k| *k == key).ok_or_else(|| not_per_mode(key))
}

fn not_per_mode(key: &str) -> String {
    tr!("{key} cannot be changed for each mode (TAB on a setting in M-x customize shows whether it can)", key)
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
    /// 言語かモードの名前
    mode: Option<Vec<String>>,
}

/// 設定を当てはめるときの条件
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ctx {
    pub os: String,
    /// 端末（`TERM_PROGRAM`）。全体の設定では None
    pub term: Option<String>,
    /// バッファの言語とモード（後のものほど優先する）。バッファによらない設定では空
    pub modes: Vec<String>,
}

impl Ctx {
    /// 全体で 1 つの設定を当てはめるとき
    pub fn global() -> Self {
        Self { os: std::env::consts::OS.into(), term: None, modes: Vec::new() }
    }

    pub fn for_term(term_program: Option<&str>) -> Self {
        Self { os: std::env::consts::OS.into(), term: term_program.map(str::to_string), modes: Vec::new() }
    }

    pub fn with_modes(self, modes: Vec<String>) -> Self {
        Self { modes, ..self }
    }
}

impl When {
    fn matches(&self, ctx: &Ctx) -> bool {
        let os_ok = self.os.as_ref().is_none_or(|xs| xs.iter().any(|x| x.eq_ignore_ascii_case(&ctx.os)));
        let term_ok = self
            .term
            .as_ref()
            .is_none_or(|xs| ctx.term.as_ref().is_some_and(|t| xs.iter().any(|x| x.eq_ignore_ascii_case(t))));
        let mode_ok = self.mode.as_ref().is_none_or(|xs| xs.iter().any(|x| ctx.modes.contains(x)));
        os_ok && term_ok && mode_ok
    }
}

#[derive(Clone, Debug)]
enum Entry {
    Set {
        key: &'static str,
        value: Value,
        at: String,
    },
    /// `text` は、書いてあるとおりのキー
    Key {
        keys: Vec<KeyEv>,
        cmd: Option<Bound>,
        text: String,
        at: String,
    },
}

/// 1 つのファイルの基本の設定、または 1 つのプロファイル
#[derive(Clone, Debug)]
struct Layer {
    when: When,
    /// `[mode.<名前>]` の表なら、その名前
    table_mode: Option<String>,
    entries: Vec<Entry>,
    /// 書いてある表（基本の設定は空、`["mode", "rust"]`、`["profile", "web"]`）と、何番目のファイルか
    place: Vec<String>,
    file: usize,
}

impl Layer {
    fn new(when: When, place: &[&str]) -> Self {
        let table_mode = (place.first() == Some(&"mode")).then(|| place[1].to_string());
        let place = place.iter().map(|p| p.to_string()).collect();
        Self { when, table_mode, entries: Vec::new(), place, file: 0 }
    }
}

/// 設定のファイルの中の、設定を書く所（M-x customize で選ぶ）
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub path: Vec<String>,
    /// 条件（`os`、`term`、`mode`）と、その値
    pub when: Vec<(&'static str, Vec<String>)>,
    /// 書いてある設定（名前、TOML の値、場所）
    pub settings: Vec<(&'static str, String, String)>,
    /// 書いてあるキー（書いてあるとおりのキー、コマンド（外すなら空）、場所）
    pub keys: Vec<(String, String, String)>,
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
    /// `[mode.<名前>]` と `when` の `mode` に書いた名前と、書いた場所（あるかは、拡張を読んだ後で確かめる）
    pub modes: Vec<(String, String)>,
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
    modes: Vec<(String, String)>,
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
    fn walk(&mut self, t: &Table, prefix: &str, layer: &mut Layer) {
        for (k, item) in t.iter() {
            let key_span = t.key(k).and_then(|k| k.span());
            let path = if prefix.is_empty() { k.to_string() } else { format!("{prefix}.{k}") };
            match item {
                Item::Table(sub) => self.walk(sub, &path, layer),
                Item::Value(Value::InlineTable(it)) => {
                    let sub = it.clone().into_table();
                    let before = self.errors.len();
                    self.walk(&sub, &path, layer);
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
                        } else if layer.when.mode.is_some() && !PER_MODE.contains(&s.key) {
                            self.error(key_span, not_per_mode(&path));
                        } else if layer.when.term.is_some() && s.scope == Scope::Global {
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
    fn keys(&mut self, t: &Table, layer: &mut Layer) {
        if layer.when.mode.is_some() {
            self.error(
                t.span(),
                tr!("Key bindings cannot be set for each mode here (use use-mode or define-mode in init.scm)"),
            );
            return;
        }
        if layer.when.term.is_some() {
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
            let at = self.at(item.span());
            layer.entries.push(Entry::Key { keys, cmd, text: k.to_string(), at });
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
                "mode" => {
                    let at = self.at(item.span());
                    self.modes.extend(list.iter().map(|m| (m.clone(), at.clone())));
                    w.mode = Some(list);
                }
                _ => {
                    self.error(item.span(), tr!("There is no condition named {key} in when (os, term, mode)", key = k))
                }
            }
        }
        w
    }

    /// ファイルの中身を、基本の設定とプロファイルに分ける
    fn document(&mut self, root: &Table) -> Vec<Layer> {
        let mut base = Layer::new(When::default(), &[]);
        let mut modes = Vec::new();
        let mut profiles = Vec::new();
        for (k, item) in root.iter() {
            match (k, item) {
                ("keys", Item::Table(t)) => self.keys(t, &mut base),
                ("mode", Item::Table(t)) => {
                    for (name, m) in t.iter() {
                        let Some(mt) = m.as_table() else {
                            self.error(m.span(), tr!("mode.{name} must be a table ([mode.{name}])", name));
                            continue;
                        };
                        let span = t.key(name).and_then(|k| k.span());
                        self.modes.push((name.to_string(), self.at(span)));
                        let when = When { mode: Some(vec![name.to_string()]), ..When::default() };
                        let mut layer = Layer::new(when, &["mode", name]);
                        let mut body = mt.clone();
                        if let Some(Item::Table(keys)) = mt.get("keys") {
                            body.remove("keys");
                            self.keys(keys, &mut layer);
                        }
                        self.walk(&body, "", &mut layer);
                        modes.push(layer);
                    }
                }
                ("profile", Item::Table(t)) => {
                    for (name, p) in t.iter() {
                        let Some(pt) = p.as_table() else {
                            self.error(p.span(), tr!("profile.{name} must be a table ([profile.{name}])", name));
                            continue;
                        };
                        let when = pt.get("when").map(|w| self.when(w)).unwrap_or_default();
                        let mut layer = Layer::new(when, &["profile", name]);
                        let mut body = pt.clone();
                        body.remove("when");
                        if let Some(Item::Table(keys)) = pt.get("keys") {
                            body.remove("keys");
                            self.keys(keys, &mut layer);
                        }
                        // 写した表でも、中の値の位置は残る
                        self.walk(&body, "", &mut layer);
                        profiles.push(layer);
                    }
                }
                _ => {}
            }
        }
        self.walk_root(root, &mut base);
        let mut out = vec![base];
        out.extend(modes);
        out.extend(profiles);
        out
    }

    /// 最上位の、keys と mode と profile 以外の表
    fn walk_root(&mut self, root: &Table, base: &mut Layer) {
        let mut t = root.clone();
        t.remove("keys");
        // 表でない mode と profile は、知らない設定として知らせる
        for k in ["mode", "profile"] {
            if t.get(k).is_some_and(Item::is_table) {
                t.remove(k);
            }
        }
        // 写しても、中の値と名前の位置は残る
        self.walk(&t, "", base);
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
        let mut modes = Vec::new();
        for (file, path) in paths.iter().enumerate() {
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
            let mut r = Reader { path, src: &src, errors: Vec::new(), modes: Vec::new() };
            let mut doc_layers = r.document(doc.as_table());
            errors.extend(r.errors);
            modes.extend(r.modes);
            doc_layers.iter_mut().for_each(|l| l.file = file);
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
        let cfg = Self { layers, files: file_hashes(paths), untrusted, untrusted_file, modes };
        // キーバインドの重なり（プレフィックスとコマンド）も確かめる
        if let Err(e) = cfg.keymap() {
            errors.push(ConfigError { path: paths.first().cloned().unwrap_or_default(), line: 1, col: 1, msg: e });
        }
        if errors.is_empty() { Ok(cfg) } else { Err(errors) }
    }

    /// 設定を足す（テスト用）
    #[cfg(test)]
    pub fn add(&mut self, src: &str) {
        let doc = toml_edit::Document::parse(src.to_string()).unwrap();
        let mut r = Reader { path: Path::new("test.toml"), src, errors: Vec::new(), modes: Vec::new() };
        self.layers.extend(r.document(doc.as_table()));
        assert_eq!(r.errors, []);
    }

    /// 条件に合うものを、当てはめる順に返す。`[mode.<名前>]` は、書いた順ではなく、`ctx.modes` の順（言語、
    /// モードの順）に並べる
    fn layers_for<'a>(&'a self, ctx: &Ctx) -> Vec<&'a Layer> {
        let mut ls: Vec<&Layer> = self.layers.iter().filter(|l| l.when.matches(ctx)).collect();
        // ファイルごとに続けて並んでいる（間に基本の設定が入る）
        for run in ls.chunk_by_mut(|a, b| a.table_mode.is_some() && b.table_mode.is_some()) {
            run.sort_by_key(|l| ctx.modes.iter().position(|m| Some(m) == l.table_mode.as_ref()));
        }
        ls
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

    /// `file` 番目のファイルの、設定を書いてある所（書いてある順。基本の設定は、いつも入れる）
    pub fn places(&self, file: usize) -> Vec<Place> {
        let mut out = vec![Place { path: Vec::new(), when: Vec::new(), settings: Vec::new(), keys: Vec::new() }];
        for l in self.layers.iter().filter(|l| l.file == file) {
            if !l.place.is_empty() {
                let when = match l.table_mode {
                    Some(_) => Vec::new(),
                    None => [("os", &l.when.os), ("term", &l.when.term), ("mode", &l.when.mode)]
                        .into_iter()
                        .filter_map(|(k, v)| Some((k, v.clone()?)))
                        .collect(),
                };
                out.push(Place { path: l.place.clone(), when, settings: Vec::new(), keys: Vec::new() });
            }
            let p = out.last_mut().expect("ある");
            for e in &l.entries {
                match e {
                    Entry::Set { key, value, at } => {
                        let mut v = value.clone();
                        v.decor_mut().clear();
                        p.settings.push((key, v.to_string(), at.clone()));
                    }
                    Entry::Key { cmd, text, at, .. } => {
                        let name = match cmd {
                            Some(Bound::Cmd(c)) => c.name(),
                            Some(Bound::Ext(n)) => n,
                            None => "",
                        };
                        p.keys.push((text.clone(), name.to_string(), at.clone()));
                    }
                }
            }
        }
        out
    }

    /// 既定のキーバインドに、設定の割り当てを重ねる
    pub fn keymap(&self) -> Result<Keymap, String> {
        let mut m = Keymap::default();
        let ctx = Ctx::global();
        for l in self.layers_for(&ctx) {
            for e in &l.entries {
                if let Entry::Key { keys, cmd, .. } = e {
                    m.set(keys, cmd.clone())?;
                }
            }
        }
        Ok(m)
    }
}

/// 設定のファイルの中身 `src` を読んで、エラーを集める（書き込む前に確かめる）
pub fn check_text(path: &Path, src: &str) -> Vec<ConfigError> {
    let error = |msg: String| ConfigError { path: path.to_path_buf(), line: 1, col: 1, msg };
    let doc = match toml_edit::Document::parse(src.to_string()) {
        Ok(d) => d,
        Err(e) => return vec![error(tr!("Not valid TOML: {error}", error = e.message().trim()))],
    };
    let mut r = Reader { path, src, errors: Vec::new(), modes: Vec::new() };
    let layers = r.document(doc.as_table());
    let mut errors = r.errors;
    errors.extend(Config { layers, ..Config::default() }.keymap().err().map(error));
    errors
}

/// 設定のファイルの雛形（設定の一覧から作る。どれもコメントにしておく）
pub fn template() -> String {
    let mut out = format!(
        "# {}\n# {}\n# {}\n",
        tr!(
            "Settings of syake-editor. Remove the # at the beginning of a line to enable it. Saving applies them at once"
        ),
        tr!("(if there is an error, nothing is applied and the previous settings are kept)."),
        tr!("M-x customize lists all the settings with their current values, and changes them.")
    );
    let mut section = "";
    for s in SCHEMA {
        let (sec, name) = s.key.split_once('.').expect("表の名前と、その中の名前");
        if sec != section {
            out.push_str(&format!("\n# [{sec}]\n"));
            section = sec;
        }
        let def = Settings::default().get(s.key).expect("一覧にある");
        let mut scope = if s.scope == Scope::View { tr!(" (terminal profiles can change it)") } else { String::new() };
        if PER_MODE.contains(&s.key) {
            scope.push_str(&tr!(" ([mode.<name>] can change it)"));
        }
        out.push_str(&format!("# {}{scope}\n# {name} = {def}\n", syake_i18n::text(s.doc)));
    }
    out.push_str(&format!(
        "\n# {}\n\
         # [keys]\n\
         # \"C-x C-g\" = \"keyboard-quit\"\n\
         # \"C-z\" = \"undo\"\n\
         \n\
         # {}\n\
         # [mode.python.editor]\n\
         # fill_column = 88\n\
         \n\
         # {}\n\
         # [profile.wezterm-win]\n\
         # when = {{ os = \"windows\", term = \"wezterm\" }}\n\
         # [profile.wezterm-win.display]\n\
         # ambiguous_width = 2\n",
        tr!("Key bindings (the key at the left, the command name at the right; \"\" removes a binding. Commands defined in init.scm also work)"),
        tr!("Settings for a language or a mode (such as rust, python or markdown, or the name of a mode made with define-mode)"),
        tr!("Settings for a terminal or an OS (profiles). term is TERM_PROGRAM of the terminal (such as WezTerm)")
    ));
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
    fn モードごとの設定は_言語_モードの順に重ねる() {
        let d = Dir::new("mode");
        let user = d.write(
            "user.toml",
            // 書いた順では、my-rust-mode が先
            "[mode.my-rust-mode.editor]\nindent_width = 3\n\n\
             [mode.rust.editor]\nindent_width = 2\nfill_column = 100\n[mode.rust.completion]\nauto = false\n\n\
             [profile.web]\nwhen = { mode = [\"javascript\", \"typescript\"] }\n[profile.web.editor]\nindent_width = 6\n\n\
             [profile.wez]\nwhen = { mode = \"javascript\", term = \"WezTerm\" }\n[profile.wez.editor]\ntab_width = 5\n\n\
             [editor]\nindent_width = 1\n",
        );
        let cfg = Config::load(std::slice::from_ref(&user)).unwrap();
        let get = |cfg: &Config, term: Option<&str>, modes: &[&str]| {
            cfg.resolve(&Ctx::for_term(term).with_modes(modes.iter().map(|m| m.to_string()).collect())).0
        };
        let s = get(&cfg, None, &["rust"]);
        assert_eq!((s.indent_width, s.fill_column, s.completion_auto), (2, 100, false));
        let s = get(&cfg, None, &["rust", "my-rust-mode"]);
        assert_eq!((s.indent_width, s.fill_column), (3, 100), "モードが後");
        assert_eq!(get(&cfg, None, &["typescript"]).indent_width, 6, "条件のどれかに合えばよい");
        assert_eq!(get(&cfg, None, &["javascript"]).tab_width, 8);
        assert_eq!(get(&cfg, Some("WezTerm"), &["javascript"]).tab_width, 5, "端末とモードの両方に合うとき");
        let s = cfg.resolve(&Ctx::global()).0;
        assert_eq!((s.indent_width, s.completion_auto), (1, true), "バッファによらない設定には当てはめない");
        assert_eq!(cfg.modes.len(), 5);
        assert_eq!(cfg.modes[1], ("rust".to_string(), "user.toml:4".to_string()));
        // プロジェクトの基本の設定は、ユーザーの [mode.…] より後
        let proj = d.write("proj.toml", "[editor]\nindent_width = 7\n");
        let cfg = Config::load(&[user, proj]).unwrap();
        assert_eq!(get(&cfg, None, &["rust"]).indent_width, 7);
        assert_eq!(get(&cfg, None, &["rust"]).fill_column, 100);
    }

    #[test]
    fn モードごとに変えられない設定は断る() {
        let d = Dir::new("mode-err");
        let p = d.write(
            "c.toml",
            "[mode.rust.editor]\nmouse = false\ntab_width = 99\n[mode.rust.keys]\n\"C-z\" = \"undo\"\n\n\
             [profile.x]\nwhen = { mode = \"rust\", color = \"x\" }\n[profile.x.search]\nmigemo = true\n\n\
             [mode]\ntoml = 1\n",
        );
        assert_eq!(
            errors(&[p]),
            [
                "2:1: editor.mouse は、モードごとには変えられない（変えられるかどうかは、M-x customize の TAB の説明で見られる）",
                "3:13: editor.tab_width: 1 から 16 までの整数を書く（99 が書いてある）",
                "4:1: キーバインドは、ここではモードごとに書けない（init.scm の use-mode か define-mode を使う）",
                "8:8: when に color という条件は無い（os、term、mode）",
                "10:1: search.migemo は、モードごとには変えられない（変えられるかどうかは、M-x customize の TAB の説明で見られる）",
                "13:8: mode.toml は表（[mode.toml]）にする",
            ]
        );
        for k in PER_MODE {
            assert!(spec(k).is_some(), "{k}");
        }
        // プロファイルと同じ名前の、表でない値は、知らない設定にする
        let p = d.write("d.toml", "mode = 1\n");
        assert_eq!(errors(&[p]), ["1:1: mode という設定は無い"]);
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
        crate::test_ja();
        let ja = template();
        assert!(
            ja.contains(
                "# タブの幅（桁）（端末のプロファイルで変えられる）（[mode.<名前>] で変えられる）\n# tab_width = 8\n"
            ),
            "{ja}"
        );
        template_ok("template-ja", &ja);
        let en = syake_i18n::with(Default::default(), template);
        assert!(
            en.contains("# Width of a tab, in columns (terminal profiles can change it) ([mode.<name>] can change it)\n# tab_width = 8\n"),
            "{en}"
        );
        template_ok("template-en", &en);
    }

    fn template_ok(name: &str, t: &str) {
        let uncommented: String = t
            .lines()
            .filter(|l| l.starts_with("# [") || l.contains(" = "))
            .map(|l| l.trim_start_matches("# ").to_string() + "\n")
            .collect();
        let d = Dir::new(name);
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
