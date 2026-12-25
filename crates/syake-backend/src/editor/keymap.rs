//! コマンドの一覧と、キーバインドの初期値（docs/concept-r4.md §5-2、§8 の B5）。
//!
//! キーバインドは emacs の標準に合わせる。従来のキー入力方式（kitty keyboard protocol なし）で
//! 区別できないキーは使わない。端末からは C-/ と C-_ が C-7 として、C-SPC と C-@ が C-SPC として届くので、
//! [`normalize`] でそろえてから引く。

use std::collections::HashMap;
use std::sync::Arc;

use syake_protocol::msg::{Key, KeyEv};

macro_rules! commands {
    ($($id:ident = $name:literal, $doc:literal;)*) => {
        /// コマンド。名前は emacs と同じにする（M-x で使う）
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum Cmd {
            $(#[doc = $doc] $id,)*
        }

        impl Cmd {
            pub const ALL: &[Cmd] = &[$(Cmd::$id,)*];

            pub fn name(self) -> &'static str {
                match self {
                    $(Cmd::$id => $name,)*
                }
            }

            pub fn doc(self) -> &'static str {
                match self {
                    $(Cmd::$id => $doc,)*
                }
            }

            pub fn by_name(name: &str) -> Option<Cmd> {
                Self::ALL.iter().copied().find(|c| c.name() == name)
            }
        }
    };
}

commands! {
    // 移動
    ForwardChar = "forward-char", "1 文字進む";
    BackwardChar = "backward-char", "1 文字戻る";
    NextLine = "next-line", "次の行へ（列を保つ）";
    PreviousLine = "previous-line", "前の行へ（列を保つ）";
    BeginningOfLine = "move-beginning-of-line", "行の先頭へ";
    EndOfLine = "move-end-of-line", "行の末尾へ";
    BackToIndentation = "back-to-indentation", "行の最初の空白でない文字へ";
    ForwardWord = "forward-word", "単語の末尾へ進む";
    BackwardWord = "backward-word", "単語の先頭へ戻る";
    ForwardParagraph = "forward-paragraph", "段落の後ろへ";
    BackwardParagraph = "backward-paragraph", "段落の前へ";
    BeginningOfBuffer = "beginning-of-buffer", "バッファの先頭へ（マークを置く）";
    EndOfBuffer = "end-of-buffer", "バッファの末尾へ（マークを置く）";
    ScrollUp = "scroll-up-command", "1 画面先へ";
    ScrollDown = "scroll-down-command", "1 画面前へ";
    ScrollOtherWindow = "scroll-other-window", "ほかのウィンドウを 1 画面先へ（数引数は行数）";
    ScrollOtherWindowDown = "scroll-other-window-down", "ほかのウィンドウを 1 画面前へ（数引数は行数）";
    Recenter = "recenter-top-bottom", "ポイントの行を画面の中央、上、下へ";
    ShellCommand = "shell-command", "シェルのコマンドを動かし、出力を見せる（C-u なら出力をポイントに入れる。末尾が & なら非同期）";
    ShellCommandOnRegion = "shell-command-on-region", "リージョンを標準入力にしてシェルのコマンドを動かす（C-u ならリージョンを出力で置き換える）";
    AsyncShellCommand = "async-shell-command", "シェルのコマンドを裏で動かし、出力を *Async Shell Command* に足していく";
    Shell = "shell", "シェルを *shell* で動かす（comint。あれば表示し、終わっていれば起動し直す。C-u なら新しいバッファで）";
    ComintSendInput = "comint-send-input", "入力をシェルに送る（前の行で押したら、その行の入力を末尾に写して送る）";
    ComintInterruptSubjob = "comint-interrupt-subjob", "シェルで動いているコマンドを止める（C-c を送る）";
    ComintStopSubjob = "comint-stop-subjob", "シェルで動いているコマンドを一時停止する（C-z を送る）";
    ComintQuitSubjob = "comint-quit-subjob", "シェルで動いているコマンドを終わらせる（C-\\ を送る）";
    ComintSendEof = "comint-send-eof", "入力を（改行を付けずに）送り、EOF（C-d）を送る";
    ComintDelcharOrMaybeEof = "comint-delchar-or-maybe-eof", "文字を消す。入力が空で末尾にいれば EOF（C-d）を送る";
    ComintPreviousInput = "comint-previous-input", "入力を、履歴の前のものに置き換える";
    ComintNextInput = "comint-next-input", "入力を、履歴の後のものに置き換える";
    ComintKillInput = "comint-kill-input", "入力を消す（kill ring に入れる）";
    ComintBol = "comint-bol", "プロンプトの後ろへ移る（そこにいれば行の先頭へ）";
    ComintPreviousPrompt = "comint-previous-prompt", "前のプロンプトの後ろへ移る";
    ComintNextPrompt = "comint-next-prompt", "次のプロンプトの後ろへ移る";
    ConsultHistory = "consult-history", "入力の履歴をミニバッファで絞り込んで選び、入力にする（consult の consult-history と同じ）";
    ComintDeleteOutput = "comint-delete-output", "直前のコマンドの出力を消す（C-u なら kill ring に入れる）";
    ComintShowOutput = "comint-show-output", "直前のコマンドの出力の始まりを、ウィンドウの先頭に出す";
    ComintClearBuffer = "comint-clear-buffer", "いまのプロンプトより前を、すべて消す";
    VtermSemiChar = "vterm-semi-char-mode", "端末: 決まったキー（terminal.editor_keys と C-c）のほかを、端末に送る（ふだんのモード）";
    VtermChar = "vterm-char-mode", "端末: すべてのキーを端末に送る（M-RET で戻る）";
    VtermEmacs = "vterm-emacs-mode", "端末: キーを送らず、ふつうのバッファとして読む（出力は写し続ける）";
    VtermCopy = "vterm-copy-mode", "端末: 出力を止めて、選んで写す（もう一度で端末に戻る）";
    VtermCopyDone = "vterm-copy-mode-done", "端末: リージョンを kill ring に入れて、コピーモードを終える";
    VtermSendKey = "vterm-send-key", "端末: 最後に打ったキー（C-c C-z なら C-z）を、端末に送る";
    VtermSendNextKey = "vterm-send-next-key", "端末: 次のキーを、そのまま端末に送る";
    VtermYank = "vterm-yank", "端末: kill ring の先頭を、端末に貼り付ける";
    VtermClear = "vterm-clear", "端末: スクロールバックと画面を消す";
    VtermPreviousPrompt = "vterm-previous-prompt", "端末: 前のプロンプトへ（コピーモードに入る）";
    VtermNextPrompt = "vterm-next-prompt", "端末: 次のプロンプトへ";
    VtermCopyOutput = "vterm-copy-last-output", "端末: 直前のコマンドの出力を kill ring に入れる";
    VtermCopyAll = "vterm-copy-all", "端末: スクロールバックと画面のすべてを kill ring に入れる";
    SplitWindowBelow = "split-window-below", "ウィンドウを上下に分ける";
    SplitWindowRight = "split-window-right", "ウィンドウを左右に分ける";
    OtherWindow = "other-window", "次のウィンドウを選ぶ（数引数で、その数だけ先へ。負なら前へ）";
    DeleteWindow = "delete-window", "選んでいるウィンドウを消す";
    DeleteOtherWindows = "delete-other-windows", "ほかのウィンドウをすべて消す";
    EnlargeWindow = "enlarge-window", "選んでいるウィンドウを高くする（数引数の行だけ。負なら低くする）";
    ShrinkWindow = "shrink-window", "選んでいるウィンドウを低くする（数引数の行だけ）";
    EnlargeWindowHorizontally = "enlarge-window-horizontally", "選んでいるウィンドウを広くする（数引数の桁だけ）";
    ShrinkWindowHorizontally = "shrink-window-horizontally", "選んでいるウィンドウを狭くする（数引数の桁だけ）";
    BalanceWindows = "balance-windows", "ウィンドウの大きさをそろえる";
    FindFileOtherWindow = "find-file-other-window", "ファイルを、ほかのウィンドウで開く";
    SwitchToBufferOtherWindow = "switch-to-buffer-other-window", "バッファを、ほかのウィンドウに切り替える";
    DisplayBuffer = "display-buffer", "バッファを、ほかのウィンドウに出す（選ぶウィンドウは変えない）";
    KillBufferAndWindow = "kill-buffer-and-window", "いまのバッファを閉じ、ウィンドウも消す";
    GotoLine = "goto-line", "指定した行へ";
    // 検索
    IsearchForward = "isearch-forward", "インクリメンタルサーチ（前へ）";
    IsearchBackward = "isearch-backward", "インクリメンタルサーチ（後ろへ）";
    QueryReplace = "query-replace", "尋ねながら置き換える（リージョンがあればその中、無ければポイントから末尾まで）";
    MarkdownPreview = "markdown-preview", "Markdown のプレビューを隣のウィンドウに出す（打つたびに描き直す。分ける向きは markdown.preview_split）";
    MarkdownPreviewToggleFollow = "markdown-preview-toggle-follow", "Markdown のプレビューが、元のバッファのポイントに追従するかを切り替える";
    MarkdownPreviewToggleSplit = "markdown-preview-toggle-split", "Markdown のプレビューのウィンドウの分け方を、左右と上下で切り替える（既定は markdown.preview_split）";
    MarkdownPreviewGotoSource = "markdown-preview-goto-source", "プレビューのポイントの所を、元のバッファで見せる";
    Preview = "preview", "文書（Markdown、AsciiDoc、LaTeX）のプレビューを隣のウィンドウに出す（打つたびに描き直す。設定は markdown.preview_* を共に使う）";
    AsciidocPreview = "asciidoc-preview", "AsciiDoc のプレビューを隣のウィンドウに出す（M-x preview と同じ）";
    LatexPreview = "latex-preview", "LaTeX のプレビューを隣のウィンドウに出す（組版はせず、文章の形を見せる。M-x preview と同じ）";
    PreviewToggleFollow = "preview-toggle-follow", "プレビューが、元のバッファのポイントに追従するかを切り替える（markdown-preview-toggle-follow と同じ）";
    PreviewToggleSplit = "preview-toggle-split", "プレビューのウィンドウの分け方を、左右と上下で切り替える（markdown-preview-toggle-split と同じ）";
    FillParagraph = "fill-paragraph", "段落を詰め直す（editor.fill_column の桁に収める。リージョンがあれば、その中の段落をすべて）";
    IsearchForwardRegexp = "isearch-forward-regexp", "正規表現のインクリメンタルサーチ（前へ）";
    IsearchBackwardRegexp = "isearch-backward-regexp", "正規表現のインクリメンタルサーチ（後ろへ）";
    IsearchForwardMigemo = "isearch-forward-migemo", "migemo（ローマ字で日本語も探す）のインクリメンタルサーチ（前へ。設定の search.migemo によらない）";
    IsearchBackwardMigemo = "isearch-backward-migemo", "migemo（ローマ字で日本語も探す）のインクリメンタルサーチ（後ろへ。設定の search.migemo によらない）";
    QueryReplaceRegexp = "query-replace-regexp", "正規表現で、尋ねながら置き換える（\\1 などで括弧の中を使える）";
    // 編集
    SelfInsert = "self-insert-command", "打った文字を入れる";
    Newline = "newline", "改行を入れる（言語の決まったバッファでは、次の行を字下げする）";
    OpenLine = "open-line", "ポイントの後ろに改行を入れる（ポイントは動かない）";
    InsertTab = "indent-for-tab-command", "言語の決まったバッファでは今の行（リージョンがあれば、その行すべて）を字下げし、ほかではタブを入れる（C-u ならタブ）";
    QuotedInsert = "quoted-insert", "次に打つ文字をそのまま入れる";
    DeleteChar = "delete-char", "ポイントの文字を消す";
    DeleteBackwardChar = "delete-backward-char", "ポイントの前の文字を消す";
    DeleteHorizontalSpace = "delete-horizontal-space", "ポイントの前後の空白を消す";
    JustOneSpace = "just-one-space", "ポイントの前後の空白を 1 つにする";
    DeleteIndentation = "delete-indentation", "前の行とつなげる";
    TransposeChars = "transpose-chars", "前後の文字を入れ替える";
    // S 式（括弧の組、文字列、記号）
    ForwardSexp = "forward-sexp", "次の S 式の後ろへ（括弧の組、文字列、記号を 1 つ飛び越える）";
    BackwardSexp = "backward-sexp", "前の S 式の先頭へ";
    ForwardList = "forward-list", "次の括弧の組の後ろへ（記号や文字列は飛ばす）";
    BackwardList = "backward-list", "前の括弧の組の先頭へ";
    DownList = "down-list", "次の括弧の中へ入る";
    BackwardUpList = "backward-up-list", "いまの括弧の外（開き括弧の前）へ出る";
    KillSexp = "kill-sexp", "次の S 式を kill する（数引数が負なら前の S 式）";
    MarkSexp = "mark-sexp", "次の S 式をリージョンにする（続けて押すと伸ばす）";
    TransposeSexps = "transpose-sexps", "前後の S 式を入れ替える";
    GotoMatchingParen = "goto-matching-paren",
        "ポイントの直後（カーソルの下）の括弧と対になる括弧へ飛ぶ（vim の %。マークを置く）。括弧の上で % を打っても呼ばれる";
    UpcaseWord = "upcase-word", "単語を大文字にする";
    DowncaseWord = "downcase-word", "単語を小文字にする";
    CapitalizeWord = "capitalize-word", "単語の先頭を大文字にする";
    // kill と yank
    KillLine = "kill-line", "行の末尾まで kill する";
    KillWord = "kill-word", "単語の末尾まで kill する";
    BackwardKillWord = "backward-kill-word", "単語の先頭まで kill する";
    KillRegion = "kill-region", "リージョンを kill する";
    KillRingSave = "kill-ring-save", "リージョンを kill ring に入れる（消さない）";
    Yank = "yank", "最後に kill したテキストを入れる";
    YankPop = "yank-pop", "yank したテキストを、kill ring の 1 つ前のものに替える";
    // マーク
    SetMark = "set-mark-command", "マークを置く";
    ExchangePointAndMark = "exchange-point-and-mark", "ポイントとマークを入れ替える";
    MarkWholeBuffer = "mark-whole-buffer", "バッファ全体をリージョンにする";
    MouseSetPoint = "mouse-set-point", "マウスで押した所にポイントを置く（そのウィンドウを選ぶ）";
    MouseDragRegion = "mouse-drag-region", "マウスで押した所から、ドラッグした所までをリージョンにする";
    // undo
    Undo = "undo", "1 まとまり戻す";
    UndoRedo = "undo-redo", "undo したものをやり直す";
    // ファイルとバッファ
    FindFile = "find-file", "ファイルを開く";
    SaveBuffer = "save-buffer", "保存する";
    WriteFile = "write-file", "別の名前で保存する";
    SaveSomeBuffers = "save-some-buffers", "未保存のバッファを、尋ねながら保存する";
    SwitchToBuffer = "switch-to-buffer", "バッファを切り替える";
    KillBuffer = "kill-buffer", "バッファを閉じる";
    RevertBuffer = "revert-buffer", "ファイルから読み直す";
    RevertBufferWithCodingSystem = "revert-buffer-with-coding-system", "文字コードを指定してファイルから読み直す";
    QuitWindow = "quit-window", "このバッファの表示をやめて、前のバッファに戻る";
    // $EDITOR として待つクライアント（§5-3 の 4）
    ServerEdit = "server-edit", "--wait で開いたファイルを保存して、編集を終える";
    ServerEditAbort = "server-edit-abort", "--wait で開いたファイルの編集を、保存せずに取りやめる";
    SaveBuffersKillTerminal = "save-buffers-kill-terminal", "クライアントを終える（--wait では、編集を取りやめるか尋ねる）。ふだんの C-x C-c はクライアントだけで処理する";
    KillSyake = "kill-syake", "syake を終える（C-x C-c と同じ。バックエンドは残る）。C-x を打てない所（M-x vterm の中で動かした syake など）で使う";
    // 端末のほかのペインへ送る（§5-3 の 3、§5-5）
    SendContextToAgent = "send-context-to-agent", "ファイルとリージョンの行を @path#L10-20 の形でエージェントの入力欄に置き、エージェントのペインへ移る。C-u を付けると、リージョンの中身を貼り付ける（send-region-to-agent）";
    SendRegionToAgent = "send-region-to-agent", "リージョン（無ければ今の行）をエージェントの入力欄に貼り付け、エージェントのペインへ移る";
    SendRegion = "send-region", "リージョン（無ければ今の行）をシェルのペインに送って実行する";
    SelectSendTarget = "select-send-target", "送り先（エージェント、シェル）のペインを選び直す";
    // 差分（§5-3 の 2）
    DiffSinceReviewed = "diff-since-reviewed", "前回見た時点（確認済みにした時点）からの変更を見せる";
    DiffBufferWithFile = "diff-buffer-with-file", "未保存の変更（ディスクの内容との差分）を見せる";
    ResolveExternalConflict = "resolve-external-conflict", "外部の変更との衝突をどうするかを選ぶ（印を入れてマージ、バッファのまま、ディスクの内容、差分を見る）";
    MarkReviewed = "mark-reviewed", "いまの内容を確認済みにする（前回見た時点を、いまにする）";
    DiffHunkNext = "diff-hunk-next", "差分の、次の変更の塊へ";
    DiffHunkPrev = "diff-hunk-prev", "差分の、前の変更の塊へ";
    DiffGotoSource = "diff-goto-source", "差分の行の、元のバッファの位置へ";
    // git（§5-7）
    VcDiff = "vc-diff", "git の HEAD からの変更を見せる";
    VcNextChange = "diff-hl-next-hunk", "git の差分マーカーの、次の変更へ";
    VcPreviousChange = "diff-hl-previous-hunk", "git の差分マーカーの、前の変更へ";
    VcPrintLog = "vc-print-log", "ファイルの履歴（git log --follow）を見せる";
    VcLogShow = "log-view-diff", "履歴の、ポイントの行のコミットの変更を見せる";
    VcAnnotate = "vc-annotate", "blame（行ごとのコミット、日付、作者）の列を出す / 消す";
    DisplayLineNumbersMode = "display-line-numbers-mode", "このバッファの行番号の列を出す / 消す";
    DiffOverlayMode = "diff-overlay-mode", "前回見た時点からの差分を、バッファの中に重ねる / やめる（C-u で HEAD から）";
    FlymakeGotoNextError = "flymake-goto-next-error", "LSP の次の診断へ";
    FlymakeGotoPrevError = "flymake-goto-prev-error", "LSP の前の診断へ";
    LspRestart = "lsp-restart", "このバッファの LSP のサーバーを起動し直す（つないでいなければ、つなぐ）";
    TrustProject = "trust-project", "プロジェクトの設定の内容を見て信頼する（プログラムを動かす設定も使う）";
    UntrustProject = "untrust-project", "プロジェクトの設定の信頼をやめる";
    XrefFindDefinitions = "xref-find-definitions", "ポイントの記号の定義へ移る（LSP）";
    XrefFindReferences = "xref-find-references", "ポイントの記号の参照を選んで移る（LSP）";
    XrefGoBack = "xref-go-back", "定義や参照へ移る前の場所へ戻る";
    LspFindTypeDefinition = "lsp-find-type-definition", "ポイントの記号の型の定義へ移る（LSP）";
    LspRename = "lsp-rename", "ポイントの記号の名前を変える（LSP。ほかのファイルも。保存はしない）";
    LspSignatureActivate = "lsp-signature-activate", "ポイントの所の関数の引数のヒントをエコー領域に出す（LSP）";
    LspFindImplementation = "lsp-find-implementation", "ポイントの記号の実装へ移る（LSP。いくつかあれば選ぶ）";
    FlymakeShowBufferDiagnostics = "flymake-show-buffer-diagnostics", "このバッファの LSP の診断を一覧にする";
    FlymakeShowProjectDiagnostics = "flymake-show-project-diagnostics", "LSP をつないでいるすべてのバッファの診断を一覧にする";
    XrefGotoXref = "xref-goto-xref", "一覧の、この行の場所へ移る（ほかのウィンドウで）";
    XrefShowLocation = "xref-show-location-at-point", "一覧の、この行の場所をほかのウィンドウに見せる";
    XrefNextLine = "xref-next-line", "一覧の次の項目へ移り、その場所を見せる";
    XrefPrevLine = "xref-prev-line", "一覧の前の項目へ移り、その場所を見せる";
    DisplayLocalHelp = "display-local-help", "ポイントの記号の説明（LSP の hover）を小窓に出す。もう一度押すと *lsp-help* に全文";
    CompletionAtPoint = "completion-at-point", "ポイントの所の補完の候補を出す（LSP）";
    CompletionAccept = "completion-accept", "補完の小窓で選んでいる候補を入れる（小窓の TAB / RET）";
    SnippetNextField = "snippet-next-field", "スニペットの次の欄へ（欄を移っている間の TAB）";
    SnippetPrevField = "snippet-prev-field", "スニペットの前の欄へ（欄を移っている間の S-TAB）";
    Filer = "filer", "ファイラー（yazi）で選んだファイルを開く（C-u ならプロジェクトのルートから）";
    // その他
    ExecuteExtendedCommand = "execute-extended-command", "名前でコマンドを実行する（M-x）";
    KeyboardQuit = "keyboard-quit", "やめる（C-g）";
    RectangleMarkMode = "rectangle-mark-mode", "リージョンを矩形として選ぶ（もう一度でやめる）。選んでいる間、C-w / M-w / DEL / C-t / C-o などは矩形に効く";
    KmacroStartMacro = "kmacro-start-macro", "キーボードマクロの記録を始める";
    KmacroEndMacro = "kmacro-end-macro", "キーボードマクロの記録を終える";
    KmacroEndAndCallMacro = "kmacro-end-and-call-macro", "最後のキーボードマクロを動かす（記録の途中なら終えてから。続けて e でまた動かす。数引数は回数、0 ならエラーになるまで）";
    UniversalArgument = "universal-argument", "数引数（4 倍ずつ）";
    DigitArgument = "digit-argument", "数引数（数字）";
    NegativeArgument = "negative-argument", "数引数（負）";
    WhatCursorPosition = "what-cursor-position", "ポイントの文字と位置を見せる";
    // 設定
    DescribeSettings = "describe-settings", "設定の一覧と、いまの値を見せる";
    FindConfigFile = "find-config-file", "ユーザーの設定のファイルを開く（無ければ雛形を入れる）";
    FindProjectConfigFile = "find-project-config-file", "プロジェクトの設定のファイルを開く（無ければ雛形を入れる）";
    ReloadConfig = "reload-config", "設定と拡張（init.scm）を読み直す（ふだんは保存すれば読み直す）";
    // 拡張（Steel。§4-5）
    EvalExpression = "eval-expression", "Steel の式を評価して、値を見せる";
    ExtCommand = "extension-command", "拡張のコマンドを実行する（キーや M-x から。名前で呼ぶ）";
    DescribeKey = "describe-key", "次に打つキーのコマンドを見せる";
}

/// キーバインドの初期値（【案】。§8 の B5）
const DEFAULT: &[(&str, Cmd)] = &[
    ("C-f", Cmd::ForwardChar),
    ("<right>", Cmd::ForwardChar),
    ("C-b", Cmd::BackwardChar),
    ("<left>", Cmd::BackwardChar),
    ("C-n", Cmd::NextLine),
    ("<down>", Cmd::NextLine),
    ("C-p", Cmd::PreviousLine),
    ("<up>", Cmd::PreviousLine),
    ("C-a", Cmd::BeginningOfLine),
    ("<home>", Cmd::BeginningOfLine),
    ("C-e", Cmd::EndOfLine),
    ("<end>", Cmd::EndOfLine),
    ("M-m", Cmd::BackToIndentation),
    ("M-f", Cmd::ForwardWord),
    ("M-<right>", Cmd::ForwardWord),
    ("C-<right>", Cmd::ForwardWord),
    ("M-b", Cmd::BackwardWord),
    ("M-<left>", Cmd::BackwardWord),
    ("C-<left>", Cmd::BackwardWord),
    ("M-}", Cmd::ForwardParagraph),
    ("C-<down>", Cmd::ForwardParagraph),
    ("M-{", Cmd::BackwardParagraph),
    ("C-<up>", Cmd::BackwardParagraph),
    ("M-<", Cmd::BeginningOfBuffer),
    ("C-<home>", Cmd::BeginningOfBuffer),
    ("M->", Cmd::EndOfBuffer),
    ("C-<end>", Cmd::EndOfBuffer),
    ("C-v", Cmd::ScrollUp),
    ("<next>", Cmd::ScrollUp),
    ("M-v", Cmd::ScrollDown),
    ("<prior>", Cmd::ScrollDown),
    ("C-l", Cmd::Recenter),
    ("M-g g", Cmd::GotoLine),
    ("M-g M-g", Cmd::GotoLine),
    ("M-g n", Cmd::FlymakeGotoNextError),
    ("M-g p", Cmd::FlymakeGotoPrevError),
    ("M-.", Cmd::XrefFindDefinitions),
    ("M-?", Cmd::XrefFindReferences),
    ("M-,", Cmd::XrefGoBack),
    ("C-h .", Cmd::DisplayLocalHelp),
    ("M-TAB", Cmd::CompletionAtPoint),
    ("C-M-i", Cmd::CompletionAtPoint),
    ("C-s", Cmd::IsearchForward),
    ("M-%", Cmd::QueryReplace),
    ("M-q", Cmd::FillParagraph),
    ("C-M-s", Cmd::IsearchForwardRegexp),
    ("C-M-r", Cmd::IsearchBackwardRegexp),
    ("C-M-%", Cmd::QueryReplaceRegexp),
    ("M-!", Cmd::ShellCommand),
    ("M-|", Cmd::ShellCommandOnRegion),
    ("M-&", Cmd::AsyncShellCommand),
    ("C-x 2", Cmd::SplitWindowBelow),
    ("C-x 3", Cmd::SplitWindowRight),
    ("C-x o", Cmd::OtherWindow),
    ("C-x 0", Cmd::DeleteWindow),
    ("C-x 1", Cmd::DeleteOtherWindows),
    ("C-x ^", Cmd::EnlargeWindow),
    ("C-x }", Cmd::EnlargeWindowHorizontally),
    ("C-x {", Cmd::ShrinkWindowHorizontally),
    ("C-x +", Cmd::BalanceWindows),
    ("C-x 4 f", Cmd::FindFileOtherWindow),
    ("C-x 4 C-f", Cmd::FindFileOtherWindow),
    ("C-x 4 b", Cmd::SwitchToBufferOtherWindow),
    ("C-x 4 C-o", Cmd::DisplayBuffer),
    ("C-x 4 0", Cmd::KillBufferAndWindow),
    ("C-r", Cmd::IsearchBackward),
    ("RET", Cmd::Newline),
    ("C-m", Cmd::Newline),
    ("C-j", Cmd::Newline),
    ("C-o", Cmd::OpenLine),
    ("TAB", Cmd::InsertTab),
    ("C-i", Cmd::InsertTab),
    ("C-q", Cmd::QuotedInsert),
    ("C-d", Cmd::DeleteChar),
    ("<delete>", Cmd::DeleteChar),
    ("DEL", Cmd::DeleteBackwardChar),
    ("M-\\", Cmd::DeleteHorizontalSpace),
    ("M-SPC", Cmd::JustOneSpace),
    ("M-^", Cmd::DeleteIndentation),
    ("C-t", Cmd::TransposeChars),
    // S 式（emacs と同じキー）
    ("C-M-f", Cmd::ForwardSexp),
    ("C-M-b", Cmd::BackwardSexp),
    ("C-M-n", Cmd::ForwardList),
    ("C-M-p", Cmd::BackwardList),
    ("C-M-d", Cmd::DownList),
    ("C-M-u", Cmd::BackwardUpList),
    ("C-M-k", Cmd::KillSexp),
    ("C-M-SPC", Cmd::MarkSexp),
    ("C-M-t", Cmd::TransposeSexps),
    ("M-u", Cmd::UpcaseWord),
    ("M-l", Cmd::DowncaseWord),
    ("M-c", Cmd::CapitalizeWord),
    ("C-k", Cmd::KillLine),
    ("M-d", Cmd::KillWord),
    ("M-DEL", Cmd::BackwardKillWord),
    ("C-w", Cmd::KillRegion),
    ("M-w", Cmd::KillRingSave),
    ("C-y", Cmd::Yank),
    ("M-y", Cmd::YankPop),
    ("C-SPC", Cmd::SetMark),
    ("C-x C-x", Cmd::ExchangePointAndMark),
    ("C-x h", Cmd::MarkWholeBuffer),
    ("C-/", Cmd::Undo),
    ("C-x u", Cmd::Undo),
    ("C-M-/", Cmd::UndoRedo),
    ("C-x C-f", Cmd::FindFile),
    ("C-x C-s", Cmd::SaveBuffer),
    ("C-x C-w", Cmd::WriteFile),
    ("C-x s", Cmd::SaveSomeBuffers),
    ("C-x b", Cmd::SwitchToBuffer),
    ("C-x d", Cmd::Filer),
    ("C-x k", Cmd::KillBuffer),
    ("C-x x g", Cmd::RevertBuffer),
    ("C-x RET r", Cmd::RevertBufferWithCodingSystem),
    // emacs の C-x C-d（list-directory）は作らないので、差分に使う
    ("C-x C-d", Cmd::DiffSinceReviewed),
    // git（emacs の vc と diff-hl のキー）
    ("C-x v =", Cmd::VcDiff),
    ("C-x v ]", Cmd::VcNextChange),
    ("C-x v [", Cmd::VcPreviousChange),
    ("C-x v l", Cmd::VcPrintLog),
    ("C-x v g", Cmd::VcAnnotate),
    ("C-x #", Cmd::ServerEdit),
    // --wait のクライアントだけが送ってくる（ほかのクライアントは自分で終わる）
    ("C-x C-c", Cmd::SaveBuffersKillTerminal),
    ("C-c C-a", Cmd::SendContextToAgent),
    ("C-c C-r", Cmd::SendRegion),
    ("C-c C-s", Cmd::SelectSendTarget),
    ("C-c C-d", Cmd::DiffOverlayMode),
    ("M-x", Cmd::ExecuteExtendedCommand),
    ("M-:", Cmd::EvalExpression),
    ("C-g", Cmd::KeyboardQuit),
    ("C-M-v", Cmd::ScrollOtherWindow),
    ("M-<next>", Cmd::ScrollOtherWindow),
    ("M-<prior>", Cmd::ScrollOtherWindowDown),
    ("C-x SPC", Cmd::RectangleMarkMode),
    ("C-x (", Cmd::KmacroStartMacro),
    ("C-x )", Cmd::KmacroEndMacro),
    ("C-x e", Cmd::KmacroEndAndCallMacro),
    ("C-u", Cmd::UniversalArgument),
    ("M--", Cmd::NegativeArgument),
    ("C-x =", Cmd::WhatCursorPosition),
    ("C-h k", Cmd::DescribeKey),
];

/// 差分のバッファの中だけで使うキー（emacs の diff-mode と special-mode に合わせる）。
/// ほかのキーは、ふつうのキーバインドで引く
/// 履歴のバッファのキー（emacs の log-view-mode に合わせる）
pub const LOG_KEYS: &[(&str, Cmd)] = &[
    ("n", Cmd::NextLine),
    ("p", Cmd::PreviousLine),
    ("RET", Cmd::VcLogShow),
    ("d", Cmd::VcLogShow),
    ("=", Cmd::VcLogShow),
    ("g", Cmd::RevertBuffer),
    ("q", Cmd::QuitWindow),
    ("SPC", Cmd::ScrollUp),
    ("DEL", Cmd::ScrollDown),
];

/// comint（M-x shell）のバッファのキー（emacs の comint-mode と shell-mode に合わせる）
pub const SHELL_KEYS: &[(&str, Cmd)] = &[
    ("RET", Cmd::ComintSendInput),
    ("C-c C-c", Cmd::ComintInterruptSubjob),
    ("C-c C-z", Cmd::ComintStopSubjob),
    ("C-c C-\\", Cmd::ComintQuitSubjob),
    ("C-c C-d", Cmd::ComintSendEof),
    ("C-d", Cmd::ComintDelcharOrMaybeEof),
    ("M-p", Cmd::ComintPreviousInput),
    ("M-n", Cmd::ComintNextInput),
    ("C-c C-u", Cmd::ComintKillInput),
    ("C-a", Cmd::ComintBol),
    ("C-c C-p", Cmd::ComintPreviousPrompt),
    ("C-c C-n", Cmd::ComintNextPrompt),
    ("M-r", Cmd::ConsultHistory),
    ("C-c C-o", Cmd::ComintDeleteOutput),
    ("C-c C-r", Cmd::ComintShowOutput),
    ("C-c M-o", Cmd::ComintClearBuffer),
];

/// 埋め込みの端末（M-x vterm）のバッファのキー（ghostel に合わせる。C-c C-k、C-c C-o は EmbTerm と同じ）
pub const VTERM_KEYS: &[(&str, Cmd)] = &[
    ("C-c C-c", Cmd::VtermSendKey),
    ("C-c C-z", Cmd::VtermSendKey),
    ("C-c C-d", Cmd::VtermSendKey),
    ("C-c C-\\", Cmd::VtermSendKey),
    ("C-c C-x", Cmd::VtermSendKey),
    ("C-c C-u", Cmd::VtermSendKey),
    ("C-c C-h", Cmd::VtermSendKey),
    ("C-c ESC", Cmd::VtermSendKey),
    ("C-c C-q", Cmd::VtermSendNextKey),
    ("C-c C-j", Cmd::VtermSemiChar),
    ("C-c M-d", Cmd::VtermChar),
    ("C-c C-e", Cmd::VtermEmacs),
    ("C-c C-t", Cmd::VtermCopy),
    ("C-c C-k", Cmd::VtermCopy),
    ("C-c C-y", Cmd::VtermYank),
    ("C-c M-w", Cmd::VtermCopyAll),
    ("C-c C-o", Cmd::VtermCopyOutput),
    ("C-c M-l", Cmd::VtermClear),
    ("C-c C-p", Cmd::VtermPreviousPrompt),
    ("C-c C-n", Cmd::VtermNextPrompt),
];

/// 埋め込みの端末の、コピーモードの間のキー
pub const VTERM_COPY_KEYS: &[(&str, Cmd)] =
    &[("M-w", Cmd::VtermCopyDone), ("C-w", Cmd::VtermCopyDone), ("q", Cmd::VtermSemiChar)];

/// 埋め込みの端末の、コマンドが終わった後のキー
pub const VTERM_EXITED_KEYS: &[(&str, Cmd)] = &[("q", Cmd::QuitWindow)];

pub const DIFF_KEYS: &[(&str, Cmd)] = &[
    ("n", Cmd::DiffHunkNext),
    ("p", Cmd::DiffHunkPrev),
    ("RET", Cmd::DiffGotoSource),
    ("r", Cmd::MarkReviewed),
    ("g", Cmd::RevertBuffer),
    ("q", Cmd::QuitWindow),
    ("SPC", Cmd::ScrollUp),
    ("DEL", Cmd::ScrollDown),
];

/// 矩形の選択（rectangle-mark-mode）の間のキー。拡張のコマンド（同梱の syake/rect）に割り当てる（emacs の
/// rectangle-mark-mode-map と、リージョンに効くコマンドを矩形にしたもの）
pub const RECT_MARK_KEYS: &[(&str, &str)] = &[
    ("C-w", "kill-rectangle"),
    ("M-w", "copy-rectangle-as-kill"),
    ("DEL", "delete-rectangle"),
    ("C-d", "delete-rectangle"),
    ("<delete>", "delete-rectangle"),
    ("C-t", "string-rectangle"),
    ("C-o", "open-rectangle"),
];

/// Markdown のプレビューのバッファのキー（special-mode に合わせる）
pub const PREVIEW_KEYS: &[(&str, Cmd)] = &[
    ("RET", Cmd::MarkdownPreviewGotoSource),
    ("n", Cmd::NextLine),
    ("p", Cmd::PreviousLine),
    ("g", Cmd::RevertBuffer),
    ("q", Cmd::QuitWindow),
    ("SPC", Cmd::ScrollUp),
    ("DEL", Cmd::ScrollDown),
];

/// CSV / TSV のバッファのキー（コマンドは同梱の拡張 `syake/csv`。emacs の csv-mode に合わせる）
pub const CSV_KEYS: &[(&str, &str)] = &[("TAB", "csv-forward-field"), ("S-TAB", "csv-backward-field")];

/// 場所の一覧（`*xref*`、診断の一覧）のバッファのキー（emacs の xref と flymake の一覧に合わせる）
pub const LOCS_KEYS: &[(&str, Cmd)] = &[
    ("RET", Cmd::XrefGotoXref),
    ("C-o", Cmd::XrefShowLocation),
    ("n", Cmd::XrefNextLine),
    ("p", Cmd::XrefPrevLine),
    ("g", Cmd::RevertBuffer),
    ("q", Cmd::QuitWindow),
    ("SPC", Cmd::ScrollUp),
    ("DEL", Cmd::ScrollDown),
];

/// 端末の違いをそろえる（C-/ と C-_ は C-7 として、C-@ は C-SPC として届くことがある）
pub fn normalize(ev: KeyEv) -> KeyEv {
    match ev {
        KeyEv { key: Key::Char('7' | '_'), ctrl: true, alt } => KeyEv { key: Key::Char('/'), ctrl: true, alt },
        KeyEv { key: Key::Char('@' | '2'), ctrl: true, alt } => KeyEv { key: Key::Char(' '), ctrl: true, alt },
        // C-[ は ESC（端末によっては、Windows のコンソールなどで C-[ として届く）
        KeyEv { key: Key::Char('['), ctrl: true, alt } => KeyEv { key: Key::Esc, ctrl: false, alt },
        ev => ev,
    }
}

/// キーの表記（`C-x`、`M-<`、`RET` など）
pub fn key_name(ev: &KeyEv) -> String {
    let base = match ev.key {
        Key::Char(' ') => "SPC".into(),
        Key::Char(c) => c.to_string(),
        Key::Enter => "RET".into(),
        Key::Backspace => "DEL".into(),
        Key::Tab => "TAB".into(),
        Key::Esc => "ESC".into(),
        Key::Left => "<left>".into(),
        Key::Right => "<right>".into(),
        Key::Up => "<up>".into(),
        Key::Down => "<down>".into(),
        Key::PageUp => "<prior>".into(),
        Key::PageDown => "<next>".into(),
        Key::Home => "<home>".into(),
        Key::End => "<end>".into(),
        Key::Delete => "<delete>".into(),
        Key::BackTab => "<backtab>".into(),
        Key::Insert => "<insert>".into(),
        Key::F(n) => format!("<f{n}>"),
    };
    format!("{}{}{base}", if ev.ctrl { "C-" } else { "" }, if ev.alt { "M-" } else { "" })
}

pub fn keys_name(keys: &[KeyEv]) -> String {
    keys.iter().map(key_name).collect::<Vec<_>>().join(" ")
}

/// キーの表記を読む（`C-x C-f` の 1 つ分）。表記が不正なら panic する（組み込みの表記に使う）
pub(super) fn parse_key(s: &str) -> KeyEv {
    try_parse_key(s).unwrap_or_else(|| panic!("キーの表記が不正: {s}"))
}

/// キーの並びの表記（`C-x C-f`）を読む。端末の違いもそろえる（`C-_` は `C-/`）
pub fn parse_keys(spec: &str) -> Result<Vec<KeyEv>, String> {
    let keys: Option<Vec<KeyEv>> = spec.split_whitespace().map(|k| try_parse_key(k).map(normalize)).collect();
    match keys {
        Some(k) if !k.is_empty() => Ok(k),
        _ => Err(format!("キーの表記が不正: \"{spec}\"（例: \"C-x C-f\"、\"M-<\"、\"<f5>\"）")),
    }
}

/// キーの表記を読む（`C-x C-f` の 1 つ分）
fn try_parse_key(s: &str) -> Option<KeyEv> {
    let (mut ctrl, mut alt, mut rest) = (false, false, s);
    loop {
        if let Some(r) = rest.strip_prefix("C-").filter(|r| !r.is_empty()) {
            (ctrl, rest) = (true, r);
        } else if let Some(r) = rest.strip_prefix("M-").filter(|r| !r.is_empty()) {
            (alt, rest) = (true, r);
        } else {
            break;
        }
    }
    let key = match rest {
        "RET" => Key::Enter,
        "DEL" => Key::Backspace,
        "TAB" => Key::Tab,
        "SPC" => Key::Char(' '),
        "ESC" => Key::Esc,
        "<left>" => Key::Left,
        "<right>" => Key::Right,
        "<up>" => Key::Up,
        "<down>" => Key::Down,
        "<prior>" => Key::PageUp,
        "<next>" => Key::PageDown,
        "<home>" => Key::Home,
        "<end>" => Key::End,
        "<delete>" => Key::Delete,
        "<backtab>" | "S-TAB" => Key::BackTab,
        "<insert>" => Key::Insert,
        s if s.starts_with("<f") && s.ends_with('>') => match s[2..s.len() - 1].parse() {
            Ok(n @ 1..=24) => Key::F(n),
            _ => return None,
        },
        s => {
            let mut cs = s.chars();
            match (cs.next(), cs.next()) {
                (Some(c), None) => Key::Char(c),
                _ => return None,
            }
        }
    };
    Some(KeyEv { key, ctrl, alt })
}

/// キーに割り当てたもの: 組み込みのコマンドか、拡張（Steel の `define-command!`）のコマンドの名前
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Bound {
    Cmd(Cmd),
    Ext(Arc<str>),
}

impl Bound {
    /// 設定に書いた名前から。組み込みに無い名前は拡張のコマンドとみなす（拡張を読んだ後で、無ければ知らせる）
    pub fn from_name(name: &str) -> Bound {
        match Cmd::by_name(name) {
            Some(c) => Bound::Cmd(c),
            None => Bound::Ext(name.into()),
        }
    }
}

/// 引いた結果
#[derive(Debug, PartialEq, Eq)]
pub enum Lookup {
    Command(Cmd),
    /// 拡張のコマンド（名前）
    Ext(Arc<str>),
    /// プレフィックス（続きを待つ）
    Prefix,
    None,
}

#[derive(Clone)]
pub struct Keymap {
    bindings: HashMap<Vec<KeyEv>, Bound>,
    prefixes: HashMap<Vec<KeyEv>, ()>,
}

/// 既定で拡張のコマンドに割り当てるキー（同梱の拡張の autoload のコマンド）
const DEFAULT_EXT: &[(&str, &str)] = &[
    // バッファの一覧（syake/buffer-list）
    ("C-x C-b", "list-buffers"),
    // キーバインドの一覧（syake/keyhelp）
    ("C-h b", "describe-bindings"),
    // いまのモードの説明（syake/help）
    ("C-h m", "describe-mode"),
    // 翻訳（syake/translate）
    ("C-c T t", "translate-dwim"),
    ("C-c T c", "translate-comments"),
    ("C-c T m", "translate-markdown"),
    ("C-c T x", "translate-clear"),
    ("C-c T q", "translate-cancel"),
    ("C-c T p", "translate-select-provider"),
    ("C-c T s", "translate-status"),
    ("C-c T k", "translate-stop-server"),
    // 矩形編集（syake/rect。emacs の rect.el と同じキー）
    ("C-x r k", "kill-rectangle"),
    ("C-x r d", "delete-rectangle"),
    ("C-x r y", "yank-rectangle"),
    ("C-x r M-w", "copy-rectangle-as-kill"),
    ("C-x r o", "open-rectangle"),
    ("C-x r c", "clear-rectangle"),
    ("C-x r t", "string-rectangle"),
    ("C-x r N", "rectangle-number-lines"),
    // キーボードマクロに名前を付ける（syake/kmacro）
    ("C-x C-k n", "kmacro-name-last-macro"),
    ("C-x C-k C-i", "kmacro-insert-counter"),
    ("C-x C-k C-c", "kmacro-set-counter"),
    ("C-x C-k C-a", "kmacro-add-counter"),
    ("C-x C-k C-f", "kmacro-set-format"),
    ("C-x C-k C-n", "kmacro-cycle-ring-next"),
    ("C-x C-k C-p", "kmacro-cycle-ring-previous"),
    ("C-x C-k C-v", "kmacro-view-macro"),
    ("C-x C-k C-d", "kmacro-delete-ring-head"),
    ("C-x C-k C-t", "kmacro-swap-ring"),
    ("C-x C-k e", "kmacro-edit-macro"),
    ("C-x C-k RET", "kmacro-edit-macro"),
];

impl Default for Keymap {
    fn default() -> Self {
        let mut m = Self::from_table(DEFAULT);
        for (spec, name) in DEFAULT_EXT {
            let keys: Vec<KeyEv> = spec.split(' ').map(parse_key).collect();
            m.set(&keys, Some(Bound::Ext((*name).into()))).expect("既定の割り当ては重ならない");
        }
        m
    }
}

impl Keymap {
    /// 拡張のコマンドの表から作る（矩形の選択のキー）
    pub fn from_ext_table(table: &[(&str, &str)]) -> Self {
        let mut m = Keymap { bindings: HashMap::new(), prefixes: HashMap::new() };
        for (spec, name) in table {
            let keys: Vec<KeyEv> = spec.split(' ').map(parse_key).collect();
            m.set(&keys, Some(Bound::Ext((*name).into()))).expect("表の割り当ては重ならない");
        }
        m
    }

    /// 表から作る（差分のバッファのキーなど）
    pub fn from_table(table: &[(&str, Cmd)]) -> Self {
        let mut m = Keymap { bindings: HashMap::new(), prefixes: HashMap::new() };
        for (spec, cmd) in table {
            m.bind(spec, *cmd);
        }
        m
    }

    pub fn bind(&mut self, spec: &str, cmd: Cmd) {
        let keys: Vec<KeyEv> = spec.split(' ').map(parse_key).collect();
        for n in 1..keys.len() {
            self.prefixes.insert(keys[..n].to_vec(), ());
        }
        self.bindings.insert(keys, Bound::Cmd(cmd));
    }

    /// 設定からの割り当て（`cmd` が None なら外す）。プレフィックスと重なるものは受け付けない
    /// （`C-x` にコマンドを割り当てると `C-x C-f` などが使えなくなるため。emacs と同じ）
    pub fn set(&mut self, keys: &[KeyEv], cmd: Option<Bound>) -> Result<(), String> {
        let Some(cmd) = cmd else {
            self.bindings.remove(keys);
            self.rebuild_prefixes();
            return Ok(());
        };
        if let Some(n) = (1..keys.len()).find(|n| self.bindings.contains_key(&keys[..*n])) {
            return Err(format!(
                "{} はコマンドなので、{} はプレフィックスにできない",
                keys_name(&keys[..n]),
                keys_name(keys)
            ));
        }
        if self.prefixes.contains_key(keys) {
            return Err(format!("{} はプレフィックスなので、コマンドを割り当てられない", keys_name(keys)));
        }
        self.bindings.insert(keys.to_vec(), cmd);
        self.rebuild_prefixes();
        Ok(())
    }

    fn rebuild_prefixes(&mut self) {
        self.prefixes.clear();
        for keys in self.bindings.keys() {
            for n in 1..keys.len() {
                self.prefixes.insert(keys[..n].to_vec(), ());
            }
        }
    }

    pub fn lookup(&self, keys: &[KeyEv]) -> Lookup {
        if let Some(c) = self.bindings.get(keys) {
            match c {
                Bound::Cmd(c) => Lookup::Command(*c),
                Bound::Ext(n) => Lookup::Ext(n.clone()),
            }
        } else if self.prefixes.contains_key(keys) {
            Lookup::Prefix
        } else {
            Lookup::None
        }
    }

    /// コマンドに割り当てたキー（M-x で実行したときに知らせる）
    pub fn keys_for(&self, cmd: Cmd) -> Option<String> {
        self.keys_for_bound(&Bound::Cmd(cmd))
    }

    /// 拡張のコマンドに割り当てたキー
    pub fn keys_for_ext(&self, name: &str) -> Option<String> {
        self.keys_for_bound(&Bound::Ext(name.into()))
    }

    fn keys_for_bound(&self, b: &Bound) -> Option<String> {
        let mut v: Vec<_> = self.bindings.iter().filter(|(_, c)| *c == b).map(|(k, _)| keys_name(k)).collect();
        v.sort_by_key(|s| s.len());
        v.into_iter().next()
    }

    /// すべての割り当て（キー、コマンドの名前）。キーの表記の順
    pub fn entries(&self) -> Vec<(Vec<KeyEv>, String)> {
        let mut v: Vec<_> = self
            .bindings
            .iter()
            .map(|(k, b)| {
                let name = match b {
                    Bound::Cmd(c) => c.name().to_string(),
                    Bound::Ext(n) => n.to_string(),
                };
                (k.clone(), name)
            })
            .collect();
        v.sort_by_cached_key(|(k, _)| keys_name(k));
        v
    }

    /// 拡張のコマンドの割り当て（キー、名前）
    pub fn ext_bindings(&self) -> Vec<(String, Arc<str>)> {
        let mut v: Vec<_> = self
            .bindings
            .iter()
            .filter_map(|(k, b)| match b {
                Bound::Ext(n) => Some((keys_name(k), n.clone())),
                Bound::Cmd(_) => None,
            })
            .collect();
        v.sort();
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 表記を読んで引く() {
        let m = Keymap::default();
        let k = |s: &str| s.split(' ').map(parse_key).collect::<Vec<_>>();
        assert_eq!(m.lookup(&k("C-x")), Lookup::Prefix);
        assert_eq!(m.lookup(&k("C-x C-f")), Lookup::Command(Cmd::FindFile));
        assert_eq!(m.lookup(&k("M-g")), Lookup::Prefix);
        assert_eq!(m.lookup(&k("M-g M-g")), Lookup::Command(Cmd::GotoLine));
        assert_eq!(m.lookup(&k("C-x C-z")), Lookup::None);
        assert_eq!(parse_key("C-M-/"), KeyEv { key: Key::Char('/'), ctrl: true, alt: true });
        assert_eq!(parse_key("M--"), KeyEv { key: Key::Char('-'), ctrl: false, alt: true });
        assert_eq!(keys_name(&k("C-x C-f")), "C-x C-f");
        assert_eq!(m.keys_for(Cmd::FindFile).as_deref(), Some("C-x C-f"));
    }

    #[test]
    fn 設定からの割り当て() {
        let mut m = Keymap::default();
        let k = |s: &str| parse_keys(s).unwrap();
        m.set(&k("C-x C-g"), Some(Bound::Cmd(Cmd::KeyboardQuit))).unwrap();
        assert_eq!(m.lookup(&k("C-x C-g")), Lookup::Command(Cmd::KeyboardQuit));
        m.set(&k("C-x C-f"), None).unwrap();
        assert_eq!(m.lookup(&k("C-x C-f")), Lookup::None);
        assert!(m.set(&k("C-x"), Some(Bound::Cmd(Cmd::Undo))).unwrap_err().contains("プレフィックス"));
        assert!(m.set(&k("C-f C-g"), Some(Bound::Cmd(Cmd::Undo))).unwrap_err().contains("C-f はコマンド"));
        // 組み込みに無い名前は、拡張のコマンド
        m.set(&k("C-c t"), Some(Bound::from_name("my-command"))).unwrap();
        assert_eq!(m.lookup(&k("C-c t")), Lookup::Ext("my-command".into()));
        assert_eq!(m.keys_for_ext("my-command").as_deref(), Some("C-c t"));
        // M-g の割り当てを全部外せば、M-g はプレフィックスでなくなる
        for keys in ["M-g g", "M-g M-g", "M-g n", "M-g p"] {
            m.set(&k(keys), None).unwrap();
        }
        assert_eq!(m.lookup(&k("M-g")), Lookup::None);
        assert_eq!(parse_keys("C-_").unwrap(), k("C-/"));
        assert_eq!(parse_keys("<f5>").unwrap(), vec![KeyEv::plain(Key::F(5))]);
        assert!(parse_keys("C-x <f99>").is_err());
        assert!(parse_keys("").is_err());
    }

    #[test]
    fn 端末の違いをそろえる() {
        assert_eq!(normalize(KeyEv::ctrl('7')), KeyEv::ctrl('/'));
        assert_eq!(normalize(KeyEv::ctrl('_')), KeyEv::ctrl('/'));
        assert_eq!(normalize(KeyEv::ctrl('@')), KeyEv::ctrl(' '));
        assert_eq!(normalize(KeyEv::ctrl('[')), KeyEv::plain(Key::Esc));
        // S-TAB
        assert_eq!(parse_keys("<backtab>").unwrap(), parse_keys("S-TAB").unwrap());
        assert_eq!(keys_name(&parse_keys("S-TAB").unwrap()), "<backtab>");
        assert_eq!(parse_keys("C-M-i").unwrap(), vec![KeyEv { key: Key::Char('i'), ctrl: true, alt: true }]);
    }

    #[test]
    fn コマンドの名前は重ならない() {
        let mut names: Vec<_> = Cmd::ALL.iter().map(|c| c.name()).collect();
        names.sort();
        let n = names.len();
        names.dedup();
        assert_eq!(names.len(), n);
        assert_eq!(Cmd::by_name("find-file"), Some(Cmd::FindFile));
    }
}
