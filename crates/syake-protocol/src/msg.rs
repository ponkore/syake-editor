//! クライアントとバックエンドのメッセージ。形を変えたら [`crate::PROTO_VERSION`] を上げる。
//!
//! 画面の表現（[`Frame`]、[`Span`]）は、行ごとの差分と、スタイルの番号（[`style`]）と構文の色の番号（[`face`]）。
//! 実際の色はクライアントが決める。テーマ（§5-13）はまだ無い

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Key {
    Char(char),
    Enter,
    Backspace,
    Tab,
    Left,
    Right,
    Up,
    Down,
    PageUp,
    PageDown,
    Home,
    End,
    Esc,
    /// 前方削除のキー（Delete）
    Delete,
    /// Shift ＋ TAB（S-TAB。emacs の表記は `<backtab>`）
    BackTab,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct KeyEv {
    pub key: Key,
    pub ctrl: bool,
    pub alt: bool,
}

impl KeyEv {
    pub fn plain(key: Key) -> Self {
        Self { key, ctrl: false, alt: false }
    }
    pub fn ch(c: char) -> Self {
        Self::plain(Key::Char(c))
    }
    pub fn ctrl(c: char) -> Self {
        Self { key: Key::Char(c), ctrl: true, alt: false }
    }
    pub fn alt(c: char) -> Self {
        Self { key: Key::Char(c), ctrl: false, alt: true }
    }
}

/// マウスの操作の種類（ボタンを押した、押したまま動かした、離した、ホイール）
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseKind {
    Down,
    Drag,
    Up,
    WheelUp,
    WheelDown,
}

/// マウスの操作。`x`、`y` は端末の桁と行（0 から）。`button` は 0 が左、1 が中、2 が右（ホイールは 0）
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub struct MouseEv {
    pub kind: MouseKind,
    pub button: u8,
    pub x: u16,
    pub y: u16,
}

/// クライアントが検出した端末の情報（§4-3-1）。描画はバックエンドで行うので、ビューごとに持つ。
///
/// 色数、曖昧幅の文字の幅、背景色（OSC 11）、kitty keyboard protocol の有無は、
/// 端末に問い合わせて調べる必要があるので、描画を作り込むときに加える。
#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq, Eq)]
pub struct TermInfo {
    pub cols: u16,
    pub rows: u16,
    /// 環境変数 `TERM_PROGRAM`（WezTerm など）
    pub term_program: Option<String>,
    /// 環境変数 `COLORTERM`（truecolor など）
    pub colorterm: Option<String>,
    /// ターミナルアダプタが使う環境変数（[`TERM_ENV_VARS`] のうち、設定されているもの。§5-5）。
    /// バックエンドは端末を持たず、クライアントごとに入っている端末が違うので、クライアントから受け取る
    pub env: Vec<(String, String)>,
    /// 画像を出す手段（クライアントが端末を見て決める。§5-9 の「画像と mermaid の図」）
    pub image: ImageCaps,
}

/// 端末に画像を出す手段
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ImageCaps {
    /// kitty graphics の Unicode の置き場の文字が使える（Rex、kitty、それらの上の tmux）
    pub placeholder: bool,
    /// kitty graphics で画像をその場に置ける（WezTerm。置き場の文字は使えない。行ごとに帯に切って置く）
    pub direct: bool,
    /// セルの画素の大きさ（幅、高さ）。分からなければ 0
    pub cell: (u16, u16),
}

/// ターミナルアダプタが使う環境変数（どの端末の中にいるか、どのペインか、端末の CLI がどこにつなぐか。§5-5）
pub const TERM_ENV_VARS: &[&str] = &[
    "TERM_PROGRAM",
    "WEZTERM_PANE",
    "WEZTERM_UNIX_SOCKET",
    "WEZTERM_EXECUTABLE",
    "TMUX",
    "TMUX_PANE",
    "REX_BLOCK",
    "REX_SERVER",
    "REX_SESSION",
    "REX_BIN_DIR",
];

impl TermInfo {
    /// 大きさ以外を環境変数から埋める。
    pub fn from_env(cols: u16, rows: u16) -> Self {
        let var = |k: &str| std::env::var(k).ok().filter(|s| !s.is_empty());
        let env = TERM_ENV_VARS.iter().filter_map(|k| Some((k.to_string(), var(k)?))).collect();
        Self {
            cols,
            rows,
            term_program: var("TERM_PROGRAM"),
            colorterm: var("COLORTERM"),
            env,
            image: ImageCaps::default(),
        }
    }
}

/// クライアント → バックエンド
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub enum C2S {
    Hello {
        version: String,
        pid: u32,
        term: TermInfo,
    },
    Open {
        path: String,
        /// `$EDITOR` として、このファイルの編集が終わるまで待つ（`syake --wait`。§5-3 の 4）。
        /// 終われば [`S2C::WaitDone`] が届く
        wait: bool,
    },
    Key {
        seq: u64,
        ev: KeyEv,
    },
    /// C-g。バックエンドは受け取ったタスクの中ですぐに中断フラグを立てる（編集スレッドを待たない。§4-3）
    Interrupt {
        seq: u64,
    },
    /// マウスの操作（バックエンドが [`S2C::Mouse`] でマウスを使うと言ったときだけ送る）
    Mouse {
        seq: u64,
        ev: MouseEv,
    },
    Resize {
        cols: u16,
        rows: u16,
    },
    /// 名前でコマンドを実行する（M-x 相当）。今は試験用の `debug-busy`（arg ミリ秒、中断フラグを見ながら
    /// CPU を使い続ける）だけ
    Command {
        seq: u64,
        name: String,
        arg: u64,
    },
    Stats,
    Shutdown,
    Detach,
    /// 端末がフォーカスを得た（外部変更を確かめるきっかけ。§5-14）
    Focus,
    /// [`S2C::RunFiler`] のファイラーが終わった。`paths` は選んだファイル（絶対パス。選ばなければ空）。
    /// 起動できなかったら `error`
    FilerDone {
        paths: Vec<String>,
        error: Option<String>,
    },
    /// MCP の道具を呼ぶ（`syake mcp` が送る。Hello は要らない。docs/concept-r4.md §5-4）。`args` は JSON の文字列。
    /// 答えは [`S2C::McpResult`]（保存は、利用者が承認するまで返さない）
    Mcp {
        req: u64,
        tool: String,
        args: String,
    },
}

/// [`Span`] のスタイルの番号
pub mod style {
    pub const TEXT: u8 = 0;
    pub const MODE_LINE: u8 = 1;
    pub const ECHO: u8 = 2;
    /// 折り返しの印（`\`）、制御文字（`^M`）など
    pub const DIM: u8 = 3;
    /// リージョン（マークとポイントの間）
    pub const REGION: u8 = 4;
    /// ミニバッファのプロンプト
    pub const PROMPT: u8 = 5;
    /// インクリメンタルサーチの、いまの一致
    pub const MATCH: u8 = 6;
    /// インクリメンタルサーチの、ほかの一致（lazy highlight）
    pub const LAZY: u8 = 7;
    /// completion の、選んでいる候補
    pub const SELECTED: u8 = 8;
    /// completion の候補の、入力と一致した文字
    pub const CAND_MATCH: u8 = 9;
    /// 選んでいる候補の、入力と一致した文字
    pub const SELECTED_MATCH: u8 = 10;
    /// インクリメンタルサーチの、見つからない部分
    pub const FAIL: u8 = 11;
    /// 差分を重ねる表示の、加えた行（背景に色を付ける。§5-3 の 2）
    pub const ADDED_LINE: u8 = 12;
    /// 差分を重ねる表示の、挟んだ消した行
    pub const REMOVED_LINE: u8 = 13;
    /// LSP の診断の範囲（下線。文字の色は構文の色のまま、下線に診断の色を付ける）。エラー、警告、情報とヒント
    pub const UNDERLINE_ERROR: u8 = 14;
    pub const UNDERLINE_WARNING: u8 = 15;
    pub const UNDERLINE_INFO: u8 = 16;
    /// 補完の小窓（背景に色を付ける）。選んでいる候補、右の説明、一致した文字
    pub const POPUP: u8 = 17;
    pub const POPUP_SELECTED: u8 = 18;
    pub const POPUP_ANNOT: u8 = 19;
    pub const POPUP_MATCH: u8 = 20;
    pub const POPUP_SELECTED_MATCH: u8 = 21;
    /// スニペットの、いまの欄
    pub const SNIPPET_FIELD: u8 = 22;
    /// ガター（行の左の帯）。背景に暗い灰色を付ける（印の色は構文の色の番号で付ける）
    pub const GUTTER: u8 = 23;
    /// ガターの行番号（灰色の文字）
    pub const GUTTER_NUMBER: u8 = 24;
    /// ガターの、ポイントのある行の行番号（明るい文字）
    pub const GUTTER_CURRENT: u8 = 25;
    /// 選んでいないウィンドウのモードラインと、左右に分けたウィンドウの区切りの線
    pub const MODE_LINE_INACTIVE: u8 = 26;
    /// 対応する括弧（ポイントの括弧と、その相手。emacs の show-paren-match）
    pub const PAREN_MATCH: u8 = 27;
    /// 対応しない括弧（emacs の show-paren-mismatch）
    pub const PAREN_MISMATCH: u8 = 28;
    /// 画像の置き場の文字（[`crate::image`]）。`face` は画像の ID（文字の色の 256 色の番号で端末に伝える）
    pub const IMAGE: u8 = 29;
    /// 画像をその場に置く所（WezTerm）。中身は [`IMAGE`] と同じ置き場の文字（画像の行と桁を伝えるため）で、
    /// クライアントは空白を書いてから、画像のその行の帯を置く
    pub const IMAGE_DIRECT: u8 = 30;
}

/// [`Span`] の構文の色の番号（tree-sitter のハイライトの名前をまとめたもの）。
///
/// [`style`] と重ねて使う。クライアントは構文の色を付けてから、スタイルの色で上書きする
/// （リージョンは背景だけを変えるので、構文の色が残る）。
pub mod face {
    pub const NONE: u8 = 0;
    /// comment
    pub const COMMENT: u8 = 1;
    /// string、character
    pub const STRING: u8 = 2;
    /// keyword、variable.builtin（self など）
    pub const KEYWORD: u8 = 3;
    /// function、method
    pub const FUNCTION: u8 = 4;
    /// type、constructor、module。JSON のキー（string.special.key）
    pub const TYPE: u8 = 5;
    /// constant、number、boolean、escape、string.special（TOML の日時など）
    pub const CONSTANT: u8 = 6;
    /// attribute、label、function.macro
    pub const ATTRIBUTE: u8 = 7;
    /// 差分の、加えた行（§5-3 の 2。git の差分マーカーにも使う）
    pub const DIFF_ADDED: u8 = 8;
    /// 差分の、消した行
    pub const DIFF_REMOVED: u8 = 9;
    /// 差分の、変更の塊の見出し（`@@ -1,3 +1,4 @@`）
    pub const DIFF_HUNK: u8 = 10;
    /// 差分の、ファイルの見出し（`---` / `+++`）
    pub const DIFF_HEADER: u8 = 11;
    /// LSP の診断の、エラー（ガターの印と下線の色）
    pub const DIAG_ERROR: u8 = 12;
    /// LSP の診断の、警告
    pub const DIAG_WARNING: u8 = 13;
    /// LSP の診断の、情報とヒント
    pub const DIAG_INFO: u8 = 14;
    /// 文書の見出し（markup.heading。Markdown の `#`。関数の色の太字）
    pub const HEADING: u8 = 15;
    /// 太字（markup.strong。`**x**`）
    pub const STRONG: u8 = 16;
    /// 斜体（markup.italic。`*x*`）
    pub const EMPHASIS: u8 = 17;
    /// リンクの文字（markup.link。下線）
    pub const LINK: u8 = 18;
    /// 打ち消し（markup.strikethrough。`~~x~~`）
    pub const STRIKE: u8 = 19;
    /// 文書の印（markup.delimiter など。見出しの `#`、リストの `-`、強調の `*`。目立たない灰色）
    pub const MARKUP: u8 = 20;
    /// 色の番号の数（[`super::Palette::faces`] の長さ）
    pub const COUNT: usize = 21;
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct Span {
    pub text: String,
    /// [`style`] の番号
    pub style: u8,
    /// [`face`] の番号
    pub face: u8,
    /// 色と飾りを直に決める（拡張のモードラインなど）。構文の色とスタイルの後に重ねる
    pub attr: Option<Attr>,
}

impl Span {
    /// 構文の色の無い Span
    pub fn new(text: impl Into<String>, style: u8) -> Self {
        Self { text: text.into(), style, face: face::NONE, attr: None }
    }

    /// 色と飾りはそのままで、文字の無い Span
    pub fn clone_empty(&self) -> Self {
        Self { text: String::new(), style: self.style, face: self.face, attr: self.attr }
    }

    /// 構文の色の付いた Span
    pub fn with_face(text: impl Into<String>, style: u8, face: u8) -> Self {
        Self { text: text.into(), style, face, attr: None }
    }
}

/// 色と文字の飾り（拡張の `define-face!`。§4-5）。決めていないものは、下の色（構文の色とスタイル）のまま
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Attr {
    pub fg: Option<Rgb>,
    pub bg: Option<Rgb>,
    /// [`attr`] の組み合わせ
    pub flags: u8,
}

/// [`Attr`] の飾り
pub mod attr {
    pub const BOLD: u8 = 1;
    pub const ITALIC: u8 = 2;
    pub const UNDERLINE: u8 = 4;
    pub const REVERSE: u8 = 8;
}

pub type Row = Vec<Span>;

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    /// このクライアントのキー入力を、どの seq まで処理したか
    pub ack: u64,
    /// true なら画面全体（rows はすべての行）
    pub full: bool,
    pub cursor: (u16, u16),
    /// 変わった行だけ（行番号、内容）
    pub rows: Vec<(u16, Row)>,
}

#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq, Eq)]
pub struct Stats {
    pub pid: u32,
    pub proto: u32,
    pub version: String,
    /// プロジェクトのルート。プロジェクトなしのバックエンドは空
    pub project: String,
    pub clients: u32,
    pub lines: u64,
    pub uptime_ms: u64,
    /// 現在のメモリ（バイト）
    pub rss: u64,
}

/// バックエンド → クライアント
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub enum S2C {
    HelloOk {
        version: String,
        client_id: u32,
        pid: u32,
    },
    Frame(Frame),
    /// C-g を受けて中断した。busy: 実行中のコマンドを止めたか
    Interrupted {
        seq: u64,
        busy: bool,
        busy_ms: u64,
    },
    Stats(Stats),
    Bye,
    /// `--wait` で開いたファイルの編集が、すべて終わった（C-x #）。aborted なら取りやめた
    /// （M-x server-edit-abort。クライアントは 0 でない終了コードで終わる）
    WaitDone {
        aborted: bool,
    },
    /// ファイラー（yazi）を、このクライアントの端末で動かす（§5-8）。クライアントは画面を明け渡して
    /// `program --chooser-file <一時ファイル> <start>` を実行し、終わったら [`C2S::FilerDone`] を返す
    RunFiler {
        program: String,
        /// 始める場所（ファイルなら、そのフォルダでそのファイルにカーソルを置く）
        start: String,
        /// ファイラーに足す環境変数（名前、値。yazi の中の C-g で閉じるための `YAZI_CONFIG_HOME` など。版 22）
        env: Vec<(String, String)>,
    },
    /// 描くときに使う色（設定で変えられるもの）。最初の描画の前と、設定で変わったときに送る
    Palette(Palette),
    /// マウスを使うか（設定の `editor.mouse`）。使うなら、クライアントは端末のマウスの報告を有効にして、
    /// 操作を [`C2S::Mouse`] で送る。最初の描画の前と、設定で変わったときに送る（クライアントは使わないで始める）
    Mouse {
        enabled: bool,
    },
    /// kill した内容を、端末のクリップボードに書く（OSC 52。SSH 越しでも手元の端末に届く）
    SetClipboard {
        text: String,
    },
    /// [`C2S::Mcp`] の答え。`ok` でなければ `text` は利用者に見せる失敗の理由
    McpResult {
        req: u64,
        ok: bool,
        text: String,
    },
    /// 画像を端末に送る（kitty graphics の `a=T,U=1`。置き場の文字の並びで置く。[`crate::image`]）。
    /// `direct` なら送るだけ（`a=t`）で、置くのは描画の [`style::IMAGE_DIRECT`] の所。
    /// `id` は 1〜255（置き場の文字の色の番号）。同じ ID を使い直すときは、先に [`S2C::ImageDelete`] が来る
    ImageData {
        id: u8,
        png: Vec<u8>,
        cols: u16,
        rows: u16,
        direct: bool,
    },
    /// 送った画像を端末から消す
    ImageDelete {
        id: u8,
    },
}

/// 色（設定では `"#rrggbb"` か、256 色の番号 `"0"`〜`"255"`）
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rgb {
    /// 24 ビットの色（端末が使えなければ、クライアントが 256 色の近い色にする）
    Rgb(u8, u8, u8),
    /// 256 色の番号
    Index(u8),
}

impl Rgb {
    /// 設定の表記を読む（`"#rrggbb"` か `"0"`〜`"255"`）
    pub fn parse(s: &str) -> Option<Rgb> {
        let s = s.trim();
        if let Some(h) = s.strip_prefix('#') {
            if h.len() != 6 || !h.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            let c = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok();
            return Some(Rgb::Rgb(c(0)?, c(2)?, c(4)?));
        }
        s.parse().ok().map(Rgb::Index)
    }

    /// 256 色の番号にする（24 ビットの色なら、6x6x6 の色のうち、いちばん近いもの。灰色に近い色（成分の差が 16 未満）
    /// だけは、24 段の灰色も比べる。暗い黄土色などが灰色になって色合いを失わないように）
    pub fn to_index(self) -> u8 {
        let (r, g, b) = match self {
            Rgb::Index(i) => return i,
            Rgb::Rgb(r, g, b) => (i32::from(r), i32::from(g), i32::from(b)),
        };
        const LEVELS: [i32; 6] = [0, 95, 135, 175, 215, 255];
        let near = |v: i32| (0..6).min_by_key(|&i| (LEVELS[i] - v).abs()).unwrap_or(0);
        let (ri, gi, bi) = (near(r), near(g), near(b));
        let cube = (LEVELS[ri], LEVELS[gi], LEVELS[bi]);
        // 灰色は 8, 18, …, 238（232〜255）
        let avg = (r + g + b) / 3;
        let gi_ = ((avg - 8 + 5) / 10).clamp(0, 23);
        let gv = 8 + gi_ * 10;
        let dist = |(x, y, z): (i32, i32, i32)| (x - r).pow(2) + (y - g).pow(2) + (z - b).pow(2);
        let spread = r.max(g).max(b) - r.min(g).min(b);
        if spread < 16 && dist((gv, gv, gv)) < dist(cube) {
            232 + gi_ as u8
        } else {
            16 + (ri * 36 + gi * 6 + bi) as u8
        }
    }
}

/// 描くときに使う色のうち、設定で変えられるもの（§5-13 のテーマ。設定の `display.theme` と `[colors]`）
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    /// 構文の色（[`face`] の番号ごと。None なら色を付けない）
    pub faces: [Option<Rgb>; face::COUNT],
    /// リージョンの背景
    pub region_bg: Rgb,
    /// 対応する括弧と、対応しない括弧の背景
    pub paren_match_bg: Rgb,
    pub paren_mismatch_bg: Rgb,
    /// 補完の小窓の背景
    pub popup_bg: Rgb,
    /// 選んでいる候補の背景と文字
    pub popup_selected_bg: Rgb,
    pub popup_selected_fg: Rgb,
    /// 候補の注釈（型など）の文字
    pub popup_annotation_fg: Rgb,
    /// 打った文字に合った所の文字
    pub popup_match_fg: Rgb,
    /// スニペットの欄の背景
    pub snippet_field_bg: Rgb,
}

impl Default for Palette {
    fn default() -> Self {
        // 構文の色は端末の 16 色のうち、どの配色でも読みやすい通常の 8 色（テーマの "default"）
        let mut faces = [None; face::COUNT];
        for (f, c) in [
            (face::COMMENT, 8),
            (face::STRING, 2),
            (face::KEYWORD, 5),
            (face::FUNCTION, 6),
            (face::TYPE, 3),
            (face::CONSTANT, 1),
            (face::ATTRIBUTE, 12),
            (face::DIFF_ADDED, 10),
            (face::DIFF_REMOVED, 9),
            (face::DIFF_HUNK, 14),
            (face::DIAG_ERROR, 9),
            (face::DIAG_WARNING, 11),
            (face::DIAG_INFO, 14),
            (face::HEADING, 6),
            (face::LINK, 12),
            (face::MARKUP, 8),
        ] {
            faces[f as usize] = Some(Rgb::Index(c));
        }
        Palette {
            faces,
            region_bg: Rgb::Index(4),
            // emacs の show-paren-match（steelblue3）と show-paren-mismatch（purple）
            paren_match_bg: Rgb::Rgb(0x4f, 0x94, 0xcd),
            paren_mismatch_bg: Rgb::Rgb(0xa0, 0x20, 0xf0),
            popup_bg: Rgb::Rgb(0x30, 0x30, 0x30),
            popup_selected_bg: Rgb::Rgb(0x26, 0x4f, 0x78),
            popup_selected_fg: Rgb::Index(15),
            popup_annotation_fg: Rgb::Index(246),
            popup_match_fg: Rgb::Index(11),
            snippet_field_bg: Rgb::Rgb(0x4a, 0x40, 0x1c),
        }
    }
}

#[cfg(test)]
mod palette_tests {
    use super::Rgb;

    #[test]
    fn 色を読み_256_色にする() {
        assert_eq!(Rgb::parse("#264F78"), Some(Rgb::Rgb(0x26, 0x4f, 0x78)));
        assert_eq!(Rgb::parse("236"), Some(Rgb::Index(236)));
        assert_eq!(Rgb::parse("#12345"), None);
        assert_eq!(Rgb::parse("256"), None);
        assert_eq!(Rgb::parse("red"), None);
        // これまで手で選んでいた 256 色と同じになる
        assert_eq!(Rgb::Rgb(0x30, 0x30, 0x30).to_index(), 236);
        assert_eq!(Rgb::Rgb(0x26, 0x4f, 0x78).to_index(), 24);
        assert_eq!(Rgb::Rgb(0x4a, 0x40, 0x1c).to_index(), 58);
        assert_eq!(Rgb::Rgb(0x1e, 0x1e, 0x1e).to_index(), 234);
        assert_eq!(Rgb::Rgb(0x1d, 0x3b, 0x24).to_index(), 22);
        assert_eq!(Rgb::Rgb(0xff, 0, 0).to_index(), 196);
        assert_eq!(Rgb::Index(7).to_index(), 7);
    }
}
