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
    Insert,
    /// F1〜F24（1 から）
    F(u8),
    /// マウスのボタン（1 が左、2 が中、3 が右）を続けて押した回数（1〜3）。クライアントは [`MouseEv`] で送り、
    /// バックエンドがキーの割り当てを引くのに使う
    Mouse {
        button: u8,
        clicks: u8,
    },
    /// マウスのホイール
    Wheel(Wheel),
    /// Shift を付けた、文字ではないキー（`S-<right>`）。クライアントは Shift を [`C2S::Key`] の `shift` で送り、
    /// バックエンドが、割り当てのあるときだけこの形にする（無ければ、Shift の無いキーとして扱う）
    Shift(Special),
}

/// Shift と組にできるキー（Shift ＋ TAB は [`Key::BackTab`]）
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Special {
    Enter,
    Backspace,
    Left,
    Right,
    Up,
    Down,
    PageUp,
    PageDown,
    Home,
    End,
    Delete,
    Insert,
    F(u8),
}

impl Special {
    pub fn of(key: Key) -> Option<Self> {
        Some(match key {
            Key::Enter => Self::Enter,
            Key::Backspace => Self::Backspace,
            Key::Left => Self::Left,
            Key::Right => Self::Right,
            Key::Up => Self::Up,
            Key::Down => Self::Down,
            Key::PageUp => Self::PageUp,
            Key::PageDown => Self::PageDown,
            Key::Home => Self::Home,
            Key::End => Self::End,
            Key::Delete => Self::Delete,
            Key::Insert => Self::Insert,
            Key::F(n) => Self::F(n),
            _ => return None,
        })
    }

    /// Shift を除いたキー
    pub fn key(self) -> Key {
        match self {
            Self::Enter => Key::Enter,
            Self::Backspace => Key::Backspace,
            Self::Left => Key::Left,
            Self::Right => Key::Right,
            Self::Up => Key::Up,
            Self::Down => Key::Down,
            Self::PageUp => Key::PageUp,
            Self::PageDown => Key::PageDown,
            Self::Home => Key::Home,
            Self::End => Key::End,
            Self::Delete => Key::Delete,
            Self::Insert => Key::Insert,
            Self::F(n) => Key::F(n),
        }
    }
}

/// ホイールの向き
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Wheel {
    Up,
    Down,
    Left,
    Right,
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
    /// C- も M- も付いていない文字のキーなら、その文字
    pub fn plain_char(self) -> Option<char> {
        match self {
            Self { key: Key::Char(c), ctrl: false, alt: false } => Some(c),
            _ => None,
        }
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
    Wheel(Wheel),
}

/// マウスの操作。`x`、`y` は端末の桁と行（0 から）。`button` は 0 が左、1 が中、2 が右（ホイールは 0）
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub struct MouseEv {
    pub kind: MouseKind,
    pub button: u8,
    pub x: u16,
    pub y: u16,
    pub ctrl: bool,
    pub alt: bool,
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
        /// プレビューを、画面いっぱいに出す（`syake --preview`）
        preview: bool,
    },
    /// キー。`shift` は、文字ではないキー（矢印、PageUp など）に Shift が付いていたか。キーの割り当て（`S-<right>`）と、
    /// 埋め込みの端末（M-x vterm）に送るときに見る
    Key {
        seq: u64,
        ev: KeyEv,
        shift: bool,
    },
    /// 端末からの貼り付け（ブラケットペースト）。[`Frame::keys`] が端末のときだけ、クライアントが有効にする
    Paste {
        seq: u64,
        text: String,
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
    /// syake の中の端末から、外側の syake の画面にファイルを出してもらう（`syake --edit`。Hello は要らない）。
    /// `token` は、どの端末かの番号（[`crate::endpoint::INSIDE_ENV`]）。編集が終われば [`S2C::WaitDone`] が届く
    Edit {
        token: u64,
        paths: Vec<String>,
    },
    /// [`S2C::AskBackground`] の答え。端末の背景の色（赤、緑、青）。分からなければ None
    Background {
        color: Option<(u8, u8, u8)>,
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
    /// 差分の、加えた行と消した行の中の変わった所（背景に色を付ける。差分の画面と、差分を重ねる表示）
    pub const ADDED_WORD: u8 = 31;
    pub const REMOVED_WORD: u8 = 32;
    /// マルチカーソルの、主のカーソルのほか（主のカーソルは、端末のカーソル）
    pub const CURSOR: u8 = 33;
    /// 端末のカーソル（文字の色だけを使う。決めていなければ、端末の設定のまま）
    pub const POINT: u8 = 34;
    /// スタイルの番号の数（[`super::Palette::styles`] の長さ）
    pub const COUNT: usize = 35;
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
    /// 文書の見出し（markup.heading。Markdown の `#`。関数の色の太字）。2 段目からは [`HEADING_2`] から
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
    /// 2 段目から 6 段目の見出し（番号は続いている。決めなければ、ほかの構文の色を太字にしたもの）
    pub const HEADING_2: u8 = 21;
    pub const HEADING_3: u8 = 22;
    pub const HEADING_4: u8 = 23;
    pub const HEADING_5: u8 = 24;
    pub const HEADING_6: u8 = 25;
    /// 色の番号の数（[`super::Palette::faces`] の長さ）
    pub const COUNT: usize = 26;

    /// `level` 段目（1 から）の見出しの色。7 段目からは、1 段目の色に戻って繰り返す（emacs の org と同じ）
    pub fn heading(level: usize) -> u8 {
        match level.saturating_sub(1) % 6 {
            0 => HEADING,
            n => HEADING_2 + n as u8 - 1,
        }
    }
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
    /// リンクの行き先（端末のリンクの機能 OSC 8 で出す）。http、https、mailto だけで、URL に書ける ASCII の文字だけ
    pub link: Option<String>,
}

impl Span {
    /// 構文の色の無い Span
    pub fn new(text: impl Into<String>, style: u8) -> Self {
        Self { text: text.into(), style, face: face::NONE, attr: None, link: None }
    }

    /// 色と飾りはそのままで、文字の無い Span
    pub fn clone_empty(&self) -> Self {
        Self { text: String::new(), ..self.clone() }
    }

    /// 構文の色の付いた Span
    pub fn with_face(text: impl Into<String>, style: u8, face: u8) -> Self {
        Self { text: text.into(), style, face, attr: None, link: None }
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
    /// 打ち消し線（テーマの色と飾りだけ）
    pub const STRIKE: u8 = 16;
    /// 暗い文字（SGR 2。埋め込みの端末の出力だけ）
    pub const DIM: u8 = 32;
}

pub type Row = Vec<Span>;

/// カーソルの見せ方（埋め込みの端末のアプリが決めたもの。ふだんは端末の既定のまま）
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CursorLook {
    #[default]
    Default,
    Hidden,
    Block,
    Bar,
    Underline,
}

/// キーの行き先
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum KeyMode {
    /// エディタ
    #[default]
    Editor,
    /// 埋め込みの端末（C-x などの例外のキーは、エディタが受ける）
    Term,
    /// 埋め込みの端末にすべてのキーを送る。クライアントは C-g と C-x C-c を特別に扱わず、ただのキーとして送る
    TermRaw,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    /// このクライアントのキー入力を、どの seq まで処理したか
    pub ack: u64,
    /// true なら画面全体（rows はすべての行）
    pub full: bool,
    pub cursor: (u16, u16),
    pub look: CursorLook,
    pub keys: KeyMode,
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
    /// 端末の背景の色を尋ねる（テーマが "auto" のとき）。クライアントは [`C2S::Background`] を返す
    AskBackground,
}

/// 色（設定では `"#rrggbb"` か、256 色の番号 `"0"`〜`"255"`）
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rgb {
    /// 24 ビットの色（端末が使えなければ、クライアントが 256 色の近い色にする）
    Rgb(u8, u8, u8),
    /// 256 色の番号
    Index(u8),
    /// テーマの構文の色（[`face`] の番号）の、文字の色。拡張の `define-face!` で使う
    Face(u8),
    /// テーマの画面の色（[`style`] の番号）の、文字の色と背景
    Fg(u8),
    Bg(u8),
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
            // テーマの色は、先に決めてある（[`Palette::resolve`]）
            Rgb::Face(_) | Rgb::Fg(_) | Rgb::Bg(_) => return 0,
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

/// テーマの 1 つの項目の色と飾り（[`Palette`]）。`None` の色は変えない（その下の色のまま）
#[derive(Serialize, Deserialize, Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Look {
    pub fg: Option<Rgb>,
    pub bg: Option<Rgb>,
    /// 下線の色（下線を引くのは `flags` の [`attr::UNDERLINE`]）
    pub underline: Option<Rgb>,
    /// [`attr`] の飾り（太字、斜体、下線、反転、打ち消し線）
    pub flags: u8,
}

impl Look {
    pub const fn fg(c: Rgb) -> Look {
        Look { fg: Some(c), bg: None, underline: None, flags: 0 }
    }
    pub const fn bg(c: Rgb) -> Look {
        Look { fg: None, bg: Some(c), underline: None, flags: 0 }
    }
    pub const fn with_bg(mut self, c: Rgb) -> Look {
        self.bg = Some(c);
        self
    }
    pub const fn with_fg(mut self, c: Rgb) -> Look {
        self.fg = Some(c);
        self
    }
    pub const fn with_flags(mut self, f: u8) -> Look {
        self.flags |= f;
        self
    }
}

/// 描くときの色（§5-13 のテーマ。設定の `colors.theme` と `[colors]`）。バックエンドがテーマから組み立てて送る。
/// クライアントは、文字（[`style::TEXT`]）の色の上に、構文の色、スタイルの色、拡張の色の順に重ねる
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct Palette {
    /// 構文の色（[`face`] の番号ごと。長さは [`face::COUNT`]）
    pub faces: Vec<Look>,
    /// スタイルの色（[`style`] の番号ごと。長さは [`style::COUNT`]。[`style::TEXT`] は、すべての文字の下の色。
    /// 背景を決めれば、画面の空いた所もその色にする）
    pub styles: Vec<Look>,
}

impl Palette {
    pub fn face(&self, f: u8) -> Look {
        self.faces.get(f as usize).copied().unwrap_or_default()
    }

    pub fn style(&self, s: u8) -> Look {
        self.styles.get(s as usize).copied().unwrap_or_default()
    }

    /// テーマの色を指すものなら、その色にする（テーマが決めていなければ None）
    pub fn resolve(&self, c: Rgb) -> Option<Rgb> {
        match c {
            Rgb::Face(n) => self.face(n).fg,
            Rgb::Fg(n) => self.style(n).fg,
            Rgb::Bg(n) => self.style(n).bg,
            c => Some(c),
        }
    }

    /// 決めていない色を、関わりのある項目の色から決める（テーマで 1 つを変えれば、関わりのあるものも変わるように）。
    /// 診断の下線の色は、診断の構文の色。補完の小窓の説明と一致した文字の背景は、小窓（選んでいる候補）の背景。
    /// 候補の一致した文字の背景は、選んでいる候補の背景。2 段目からの見出しは、型、キーワード、文字列などの色。ガターの行番号の背景は、ガターの背景
    pub fn derive(&mut self) {
        self.faces.resize(face::COUNT, Look::default());
        self.styles.resize(style::COUNT, Look::default());
        for (h, f) in [
            (face::HEADING_2, face::TYPE),
            (face::HEADING_3, face::KEYWORD),
            (face::HEADING_4, face::STRING),
            (face::HEADING_5, face::CONSTANT),
            (face::HEADING_6, face::ATTRIBUTE),
        ] {
            if self.faces[h as usize] == Look::default() {
                let from = self.faces[f as usize];
                self.faces[h as usize] = Look { fg: from.fg, ..Look::default() }.with_flags(attr::BOLD);
            }
        }
        for (s, f) in [
            (style::UNDERLINE_ERROR, face::DIAG_ERROR),
            (style::UNDERLINE_WARNING, face::DIAG_WARNING),
            (style::UNDERLINE_INFO, face::DIAG_INFO),
        ] {
            let l = &mut self.styles[s as usize];
            if l.underline.is_none() {
                l.underline = self.faces[f as usize].fg;
            }
        }
        for (s, from) in [
            (style::POPUP_ANNOT, style::POPUP),
            (style::POPUP_MATCH, style::POPUP),
            (style::POPUP_SELECTED_MATCH, style::POPUP_SELECTED),
            (style::SELECTED_MATCH, style::SELECTED),
            (style::GUTTER_NUMBER, style::GUTTER),
            (style::GUTTER_CURRENT, style::GUTTER),
        ] {
            if self.styles[s as usize].bg.is_none() {
                self.styles[s as usize].bg = self.styles[from as usize].bg;
            }
        }
    }

    /// 既定の色（テーマの "default"）を、[`Palette::derive`] する前の形で
    pub fn base() -> Palette {
        use attr::{BOLD, ITALIC, REVERSE, STRIKE, UNDERLINE};
        let i = Rgb::Index;
        let h = |v: u32| Rgb::Rgb((v >> 16) as u8, (v >> 8) as u8, v as u8);
        // 構文の色は端末の 16 色のうち、どの配色でも読みやすい通常の 8 色
        let mut faces = vec![Look::default(); face::COUNT];
        for (f, l) in [
            (face::COMMENT, Look::fg(i(8))),
            (face::STRING, Look::fg(i(2))),
            (face::KEYWORD, Look::fg(i(5))),
            (face::FUNCTION, Look::fg(i(6))),
            (face::TYPE, Look::fg(i(3))),
            (face::CONSTANT, Look::fg(i(1))),
            (face::ATTRIBUTE, Look::fg(i(12))),
            (face::DIFF_ADDED, Look::fg(i(10))),
            (face::DIFF_REMOVED, Look::fg(i(9))),
            (face::DIFF_HUNK, Look::fg(i(14))),
            (face::DIFF_HEADER, Look::default().with_flags(BOLD)),
            (face::DIAG_ERROR, Look::fg(i(9))),
            (face::DIAG_WARNING, Look::fg(i(11))),
            (face::DIAG_INFO, Look::fg(i(14))),
            (face::HEADING, Look::fg(i(6)).with_flags(BOLD)),
            (face::STRONG, Look::default().with_flags(BOLD)),
            (face::EMPHASIS, Look::default().with_flags(ITALIC)),
            (face::LINK, Look::fg(i(12)).with_flags(UNDERLINE)),
            (face::STRIKE, Look::default().with_flags(STRIKE)),
            (face::MARKUP, Look::fg(i(8))),
        ] {
            faces[f as usize] = l;
        }
        let mut styles = vec![Look::default(); style::COUNT];
        for (s, l) in [
            (style::MODE_LINE, Look::default().with_flags(REVERSE)),
            (style::CURSOR, Look::default().with_flags(REVERSE)),
            (style::MODE_LINE_INACTIVE, Look::bg(i(8)).with_fg(i(7))),
            (style::ECHO, Look::fg(i(14))),
            (style::DIM, Look::fg(i(8))),
            (style::REGION, Look::bg(i(4))),
            (style::PROMPT, Look::fg(i(14)).with_flags(BOLD)),
            (style::MATCH, Look::bg(i(13)).with_fg(i(15))),
            (style::LAZY, Look::bg(i(6)).with_fg(i(0))),
            (style::FAIL, Look::bg(i(1)).with_fg(i(15))),
            (style::SELECTED, Look::bg(i(8))),
            (style::CAND_MATCH, Look::fg(i(11)).with_flags(BOLD)),
            (style::SELECTED_MATCH, Look::fg(i(11)).with_flags(BOLD)),
            // 差分を重ねる表示。背景を暗い緑と赤にする
            (style::ADDED_LINE, Look::bg(h(0x1d3b24))),
            (style::REMOVED_LINE, Look::bg(h(0x4a1f24))),
            // 行の中の変わった所は、同じ色を明るくする（256 色の端末でも、行の色と別の色になるもの）
            (style::ADDED_WORD, Look::bg(h(0x2c6338))),
            (style::REMOVED_WORD, Look::bg(h(0x7d2f38)).with_fg(i(15))),
            // 診断の範囲は下線を引き、下線の色を診断の色にする（文字の色は構文の色のまま）
            (style::UNDERLINE_ERROR, Look::default().with_flags(UNDERLINE)),
            (style::UNDERLINE_WARNING, Look::default().with_flags(UNDERLINE)),
            (style::UNDERLINE_INFO, Look::default().with_flags(UNDERLINE)),
            // 補完の小窓。暗い灰色の背景に、選んでいる候補は青い背景
            (style::POPUP, Look::bg(h(0x303030))),
            (style::POPUP_SELECTED, Look::bg(h(0x264f78)).with_fg(i(15))),
            (style::POPUP_ANNOT, Look::fg(i(246))),
            (style::POPUP_MATCH, Look::fg(i(11)).with_flags(BOLD)),
            (style::POPUP_SELECTED_MATCH, Look::fg(i(11)).with_flags(BOLD)),
            (style::SNIPPET_FIELD, Look::bg(h(0x4a401c))),
            // ガター（emacs の line-number に合わせる）。印の色（構文の色）は残し、背景だけを変える
            (style::GUTTER, Look::bg(h(0x1e1e1e))),
            (style::GUTTER_NUMBER, Look::fg(h(0x989898))),
            // emacs の show-paren-match（steelblue3）と show-paren-mismatch（purple）
            (style::PAREN_MATCH, Look::bg(h(0x4f94cd))),
            (style::PAREN_MISMATCH, Look::bg(h(0xa020f0)).with_fg(i(15))),
        ] {
            styles[s as usize] = l;
        }
        Palette { faces, styles }
    }
}

impl Default for Palette {
    fn default() -> Self {
        let mut p = Palette::base();
        p.derive();
        p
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
