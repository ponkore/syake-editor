//! コマンドの一覧と、キーバインドの初期値（docs/concept-r4.md §5-2、§8 の B5）。
//!
//! キーバインドは emacs の標準に合わせる。従来のキー入力方式（kitty keyboard protocol なし）で
//! 区別できないキーは使わない。端末からは C-/ と C-_ が C-7 として、C-SPC と C-@ が C-SPC として届くので、
//! [`normalize`] でそろえてから引く。

use std::collections::HashMap;
use std::sync::Arc;
use syake_i18n::tr;

use syake_protocol::msg::{Key, KeyEv, Special, Wheel};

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

            /// 説明（画面の言語で）。原文は英語で、訳は messages/<言語>.toml の [commands] に、名前で書く
            pub fn doc(self) -> String {
                let source = match self {
                    $(Cmd::$id => $doc,)*
                };
                syake_i18n::command(self.name(), source)
            }

            pub fn by_name(name: &str) -> Option<Cmd> {
                Self::ALL.iter().copied().find(|c| c.name() == name)
            }
        }
    };
}

commands! {
    // 移動
    ForwardChar = "forward-char", "Move point forward one character";
    BackwardChar = "backward-char", "Move point backward one character";
    NextLine = "next-line", "Move to the next line (keeping the column)";
    PreviousLine = "previous-line", "Move to the previous line (keeping the column)";
    BeginningOfLine = "move-beginning-of-line", "Move to the beginning of the line";
    EndOfLine = "move-end-of-line", "Move to the end of the line";
    BackToIndentation = "back-to-indentation", "Move to the first non-blank character on the line";
    ForwardWord = "forward-word", "Move forward to the end of a word";
    BackwardWord = "backward-word", "Move backward to the beginning of a word";
    ForwardParagraph = "forward-paragraph", "Move forward to the end of the paragraph";
    BackwardParagraph = "backward-paragraph", "Move backward to the start of the paragraph";
    BeginningOfBuffer = "beginning-of-buffer", "Move to the beginning of the buffer (setting the mark)";
    EndOfBuffer = "end-of-buffer", "Move to the end of the buffer (setting the mark)";
    ScrollUp = "scroll-up-command", "Scroll forward one screen";
    ScrollDown = "scroll-down-command", "Scroll backward one screen";
    ScrollOtherWindow = "scroll-other-window",
        "Scroll the other window forward one screen (a prefix argument is the number of lines)";
    ScrollOtherWindowDown = "scroll-other-window-down",
        "Scroll the other window backward one screen (a prefix argument is the number of lines)";
    Recenter = "recenter-top-bottom", "Move the current line to the center, top, then bottom of the window";
    ShellCommand = "shell-command",
        "Run a shell command and show its output (C-u inserts the output at point; a trailing & runs it asynchronously)";
    ShellCommandOnRegion = "shell-command-on-region",
        "Run a shell command with the region as its standard input (C-u replaces the region with the output)";
    AsyncShellCommand = "async-shell-command",
        "Run a shell command in the background, appending its output to *Async Shell Command*";
    Shell = "shell",
        "Run a shell in *shell* (comint; shows it if it exists, restarts it if it has exited; C-u uses a new buffer)";
    ComintSendInput = "comint-send-input",
        "Send the input to the shell (on an earlier line, copy that line's input to the end and send it)";
    ComintInterruptSubjob = "comint-interrupt-subjob", "Interrupt the command running in the shell (send C-c)";
    ComintStopSubjob = "comint-stop-subjob", "Suspend the command running in the shell (send C-z)";
    ComintQuitSubjob = "comint-quit-subjob", "Quit the command running in the shell (send C-\\)";
    ComintSendEof = "comint-send-eof", "Send the input (without a newline), then EOF (C-d)";
    ComintDelcharOrMaybeEof = "comint-delchar-or-maybe-eof",
        "Delete a character, or send EOF (C-d) at the end of the buffer if the input is empty";
    ComintPreviousInput = "comint-previous-input", "Replace the input with the previous one in the history";
    ComintNextInput = "comint-next-input", "Replace the input with the next one in the history";
    ComintKillInput = "comint-kill-input", "Kill the input";
    ComintBol = "comint-bol", "Move to just after the prompt (if already there, to the beginning of the line)";
    ComintPreviousPrompt = "comint-previous-prompt", "Move to just after the previous prompt";
    ComintNextPrompt = "comint-next-prompt", "Move to just after the next prompt";
    ConsultHistory = "consult-history",
        "Choose an input from the history in the minibuffer (like consult-history in consult)";
    ComintDeleteOutput = "comint-delete-output", "Delete the output of the last command (C-u kills it instead)";
    ComintShowOutput = "comint-show-output", "Put the start of the last command's output at the top of the window";
    ComintClearBuffer = "comint-clear-buffer", "Delete everything before the current prompt";
    VtermSemiChar = "vterm-semi-char-mode",
        "Terminal: send all keys except a few (terminal.editor_keys and C-c) to the terminal (the usual mode)";
    VtermChar = "vterm-char-mode", "Terminal: send every key to the terminal (M-RET to go back)";
    VtermEmacs = "vterm-emacs-mode", "Terminal: read the buffer as usual without sending keys (output keeps coming)";
    VtermCopy = "vterm-copy-mode",
        "Terminal: freeze the output to select and copy it (again to return to the terminal)";
    VtermCopyDone = "vterm-copy-mode-done", "Terminal: copy the region to the kill ring and leave copy mode";
    VtermSendKey = "vterm-send-key", "Terminal: send the last key typed (C-z for C-c C-z) to the terminal";
    VtermSendNextKey = "vterm-send-next-key", "Terminal: send the next key to the terminal as is";
    VtermYank = "vterm-yank", "Terminal: paste the latest kill into the terminal";
    VtermClear = "vterm-clear", "Terminal: clear the scrollback and the screen";
    VtermPreviousPrompt = "vterm-previous-prompt", "Terminal: go to the previous prompt (entering copy mode)";
    VtermNextPrompt = "vterm-next-prompt", "Terminal: go to the next prompt";
    VtermCopyOutput = "vterm-copy-last-output", "Terminal: copy the last command's output to the kill ring";
    VtermCopyAll = "vterm-copy-all", "Terminal: copy the whole scrollback and screen to the kill ring";
    SplitWindowBelow = "split-window-below", "Split the window into two, one above the other";
    SplitWindowRight = "split-window-right", "Split the window into two, side by side";
    OtherWindow = "other-window",
        "Select the next window (a prefix argument moves that many windows; negative goes backward)";
    DeleteWindow = "delete-window", "Delete the selected window";
    DeleteOtherWindows = "delete-other-windows", "Delete all the other windows";
    EnlargeWindow = "enlarge-window",
        "Make the selected window taller (by the prefix argument in lines; negative makes it shorter)";
    ShrinkWindow = "shrink-window", "Make the selected window shorter (by the prefix argument in lines)";
    EnlargeWindowHorizontally = "enlarge-window-horizontally",
        "Make the selected window wider (by the prefix argument in columns)";
    ShrinkWindowHorizontally = "shrink-window-horizontally",
        "Make the selected window narrower (by the prefix argument in columns)";
    BalanceWindows = "balance-windows", "Make all windows the same size";
    FindFileOtherWindow = "find-file-other-window", "Open a file in another window";
    SwitchToBufferOtherWindow = "switch-to-buffer-other-window", "Switch to a buffer in another window";
    DisplayBuffer = "display-buffer", "Show a buffer in another window (without selecting it)";
    KillBufferAndWindow = "kill-buffer-and-window", "Kill the current buffer and delete its window";
    GotoLine = "goto-line", "Go to a line by number";
    // 検索
    IsearchForward = "isearch-forward", "Search forward incrementally";
    IsearchBackward = "isearch-backward", "Search backward incrementally";
    QueryReplace = "query-replace",
        "Replace, asking about each match (in the region if there is one, otherwise from point to the end)";
    MarkdownPreview = "markdown-preview",
        "Show a Markdown preview in the next window (updated as you type; markdown.preview_split sets the split)";
    MarkdownPreviewToggleFollow = "markdown-preview-toggle-follow",
        "Toggle whether the Markdown preview follows point in the source buffer";
    MarkdownPreviewToggleSplit = "markdown-preview-toggle-split",
        "Toggle the Markdown preview between side by side and below (markdown.preview_split is the default)";
    MarkdownPreviewGotoSource = "markdown-preview-goto-source",
        "Show the place at point in the preview in the source buffer";
    Preview = "preview",
        "Show a preview of the document (Markdown, AsciiDoc, LaTeX, Org) in the next window (updated as you type; uses the markdown.preview_* settings)";
    AsciidocPreview = "asciidoc-preview", "Show an AsciiDoc preview in the next window (same as M-x preview)";
    LatexPreview = "latex-preview",
        "Show a LaTeX preview in the next window (the shape of the text, not typeset; same as M-x preview)";
    OrgPreview = "org-preview", "Show an Org preview in the next window (same as M-x preview)";
    PreviewToggleFollow = "preview-toggle-follow",
        "Toggle whether the preview follows point in the source buffer (same as markdown-preview-toggle-follow)";
    PreviewToggleSplit = "preview-toggle-split",
        "Toggle the preview between side by side and below (same as markdown-preview-toggle-split)";
    FillParagraph = "fill-paragraph", "Refill the paragraph to editor.fill_column (or every paragraph in the region)";
    IsearchForwardRegexp = "isearch-forward-regexp", "Search forward incrementally for a regular expression";
    IsearchBackwardRegexp = "isearch-backward-regexp", "Search backward incrementally for a regular expression";
    IsearchForwardMigemo = "isearch-forward-migemo",
        "Search forward incrementally with migemo (finds Japanese from romaji; ignores search.migemo)";
    IsearchBackwardMigemo = "isearch-backward-migemo",
        "Search backward incrementally with migemo (finds Japanese from romaji; ignores search.migemo)";
    QueryReplaceRegexp = "query-replace-regexp",
        "Replace a regular expression, asking about each match (\\1 etc. stand for the groups)";
    // 編集
    SelfInsert = "self-insert-command", "Insert the character you type";
    Newline = "newline", "Insert a newline (and indent the next line if the buffer has a language)";
    OpenLine = "open-line", "Insert a newline after point (point does not move)";
    InsertTab = "indent-for-tab-command",
        "Indent the line, or all lines in the region, if the buffer has a language; otherwise insert a tab (C-u always inserts a tab)";
    QuotedInsert = "quoted-insert", "Insert the next character you type as is";
    DeleteChar = "delete-char", "Delete the character at point";
    DeleteBackwardChar = "delete-backward-char", "Delete the character before point";
    DeleteTrailingWhitespace = "delete-trailing-whitespace",
        "Delete the spaces and tabs at the ends of lines (in the region, or in the whole buffer)";
    DeleteHorizontalSpace = "delete-horizontal-space", "Delete the spaces and tabs around point";
    JustOneSpace = "just-one-space", "Leave just one space around point";
    DeleteIndentation = "delete-indentation", "Join this line to the previous one";
    TransposeChars = "transpose-chars", "Swap the characters around point";
    // S 式（括弧の組、文字列、記号）
    ForwardSexp = "forward-sexp", "Move forward over one expression (a balanced group, string or symbol)";
    BackwardSexp = "backward-sexp", "Move backward to the start of the previous expression";
    ForwardList = "forward-list", "Move forward over the next balanced group (skipping symbols and strings)";
    BackwardList = "backward-list", "Move backward to the start of the previous balanced group";
    DownList = "down-list", "Move into the next group of parentheses";
    BackwardUpList = "backward-up-list", "Move out of the enclosing parentheses (before the opening one)";
    KillSexp = "kill-sexp", "Kill the next expression (the previous one with a negative argument)";
    MarkSexp = "mark-sexp", "Put the next expression in the region (repeat to extend it)";
    TransposeSexps = "transpose-sexps", "Swap the expressions around point";
    GotoMatchingParen = "goto-matching-paren",
        "Jump to the bracket matching the one after point (vim's %; sets the mark). Typing % on a bracket also runs this";
    UpcaseWord = "upcase-word", "Convert the word to upper case";
    DowncaseWord = "downcase-word", "Convert the word to lower case";
    CapitalizeWord = "capitalize-word", "Capitalize the word";
    // kill と yank
    KillLine = "kill-line", "Kill to the end of the line";
    KillWord = "kill-word", "Kill to the end of the word";
    BackwardKillWord = "backward-kill-word", "Kill back to the beginning of the word";
    KillRegion = "kill-region", "Kill the region";
    KillRingSave = "kill-ring-save", "Copy the region to the kill ring";
    Yank = "yank", "Insert the last killed text";
    YankPop = "yank-pop", "Replace the yanked text with the previous one in the kill ring";
    // マーク
    SetMark = "set-mark-command", "Set the mark";
    ExchangePointAndMark = "exchange-point-and-mark", "Exchange point and mark";
    MarkWholeBuffer = "mark-whole-buffer", "Put the whole buffer in the region";
    MouseSelectWord = "mouse-select-word",
        "Select the word (or the brackets and what is in them) where the mouse was pressed; dragging extends it by words. In a list, the same as RET";
    MouseSelectLine = "mouse-select-line", "Select the line where the mouse was pressed; dragging extends it by lines";
    MouseYank = "mouse-yank-at-click", "Yank the latest kill where the mouse was pressed";
    MwheelScroll = "mwheel-scroll", "Scroll the window under the mouse with the wheel";
    MouseSetPoint = "mouse-set-point", "Put point where the mouse was pressed (selecting that window)";
    MouseDragRegion = "mouse-drag-region", "Set the region from where the mouse was pressed to where it was dragged";
    // undo
    Undo = "undo", "Undo one group of changes";
    UndoRedo = "undo-redo", "Redo what was undone";
    // ファイルとバッファ
    FindFile = "find-file", "Open a file";
    RecentFile = "recent-file", "Open one of the files you used recently, in any project";
    SaveBuffer = "save-buffer", "Save the buffer";
    WriteFile = "write-file", "Save under another name";
    SaveSomeBuffers = "save-some-buffers", "Save modified buffers, asking about each one";
    SwitchToBuffer = "switch-to-buffer", "Switch to another buffer";
    KillBuffer = "kill-buffer", "Kill a buffer";
    RevertBuffer = "revert-buffer", "Reread the buffer from its file";
    RevertBufferWithCodingSystem = "revert-buffer-with-coding-system",
        "Reread the buffer from its file using a given character encoding";
    QuitWindow = "quit-window", "Stop showing this buffer and go back to the previous one";
    // $EDITOR として待つクライアント（§5-3 の 4）
    ServerEdit = "server-edit", "Save a file opened with --wait and finish editing it";
    ServerEditAbort = "server-edit-abort", "Give up editing a file opened with --wait, without saving it";
    SaveBuffersKillTerminal = "save-buffers-kill-terminal",
        "Quit the client (with --wait, ask whether to give up the edit). The usual C-x C-c is handled by the client alone";
    KillSyake = "kill-syake",
        "Quit syake (same as C-x C-c; the backend keeps running). For places where C-x cannot be typed, such as syake inside M-x vterm";
    // 端末のほかのペインへ送る（§5-3 の 3、§5-5）
    SendContextToAgent = "send-context-to-agent",
        "Put the file and region lines, as @path#L10-20, in the agent's input and go to the agent's pane. C-u pastes the text of the region (send-region-to-agent)";
    SendRegionToAgent = "send-region-to-agent",
        "Paste the region (or the current line) into the agent's input and go to the agent's pane";
    SendRegion = "send-region", "Send the region (or the current line) to the shell's pane and run it";
    SelectSendTarget = "select-send-target", "Choose again which pane to send to (agent or shell)";
    // 差分（§5-3 の 2）
    DiffSinceReviewed = "diff-since-reviewed",
        "Show the changes since your last review (when you marked the file reviewed)";
    DiffBufferWithFile = "diff-buffer-with-file", "Show the unsaved changes (the difference from the file on disk)";
    ResolveExternalConflict = "resolve-external-conflict",
        "Choose how to resolve a conflict with an external change (merge with markers, keep the buffer, use the file on disk, or show the diff)";
    MarkReviewed = "mark-reviewed", "Mark the current contents as reviewed";
    DiffHunkNext = "diff-hunk-next", "Go to the next hunk in the diff";
    DiffHunkPrev = "diff-hunk-prev", "Go to the previous hunk in the diff";
    DiffGotoSource = "diff-goto-source", "Go to the place in the source buffer for this diff line";
    // git（§5-7）
    VcDiff = "vc-diff", "Show the changes since git HEAD";
    VcNextChange = "diff-hl-next-hunk", "Go to the next git change marker";
    VcPreviousChange = "diff-hl-previous-hunk", "Go to the previous git change marker";
    VcPrintLog = "vc-print-log", "Show the history of the file (git log --follow)";
    VcLogShow = "log-view-diff", "Show the changes of the commit on this line of the history";
    VcAnnotate = "vc-annotate", "Show or hide the blame column (commit, date and author of each line)";
    DisplayLineNumbersMode = "display-line-numbers-mode", "Show or hide line numbers in this buffer";
    DiffOverlayMode = "diff-overlay-mode",
        "Show or hide the changes since your last review inside the buffer (C-u: since HEAD)";
    FlymakeGotoNextError = "flymake-goto-next-error", "Go to the next LSP diagnostic";
    FlymakeGotoPrevError = "flymake-goto-prev-error", "Go to the previous LSP diagnostic";
    LspRestart = "lsp-restart", "Restart the LSP server for this buffer (or connect to one if there is none)";
    TrustProject = "trust-project",
        "Review the project's settings and trust them (allowing settings that run programs)";
    UntrustProject = "untrust-project", "Stop trusting the project's settings";
    XrefFindDefinitions = "xref-find-definitions", "Go to the definition of the symbol at point (LSP)";
    XrefFindReferences = "xref-find-references", "Choose a reference to the symbol at point and go to it (LSP)";
    XrefGoBack = "xref-go-back", "Go back to where you were before jumping to a definition or reference";
    LspFindTypeDefinition = "lsp-find-type-definition", "Go to the type definition of the symbol at point (LSP)";
    LspRename = "lsp-rename", "Rename the symbol at point (LSP; in other files too; nothing is saved)";
    LspSignatureActivate = "lsp-signature-activate",
        "Show the parameters of the function call at point in the echo area (LSP)";
    LspFindImplementation = "lsp-find-implementation",
        "Go to the implementation of the symbol at point (LSP; choose if there are several)";
    FlymakeShowBufferDiagnostics = "flymake-show-buffer-diagnostics", "List the LSP diagnostics of this buffer";
    FlymakeShowProjectDiagnostics = "flymake-show-project-diagnostics",
        "List the diagnostics of all buffers connected to LSP";
    XrefGotoXref = "xref-goto-xref", "Go to the place on this line of the list (in another window)";
    XrefShowLocation = "xref-show-location-at-point", "Show the place on this line of the list in another window";
    XrefNextLine = "xref-next-line", "Move to the next item in the list and show its place";
    XrefPrevLine = "xref-prev-line", "Move to the previous item in the list and show its place";
    DisplayLocalHelp = "display-local-help",
        "Show help for the symbol at point in a popup (from the language server; in Scheme, for the function); press again for the full text in *lsp-help*";
    CompletionAtPoint = "completion-at-point", "Show completions at point (from the language server; in Scheme, the functions of syake and Steel)";
    CompletionAccept = "completion-accept", "Insert the selected completion (TAB / RET in the popup)";
    SnippetNextField = "snippet-next-field", "Go to the next field of the snippet (TAB while in the fields)";
    SnippetPrevField = "snippet-prev-field", "Go to the previous field of the snippet (S-TAB while in the fields)";
    Filer = "filer", "Open a file chosen in the file manager (yazi; C-u starts at the project root)";
    // その他
    ExecuteExtendedCommand = "execute-extended-command", "Run a command by name (M-x)";
    KeyboardQuit = "keyboard-quit", "Quit what you are doing (C-g)";
    RectangleMarkMode = "rectangle-mark-mode",
        "Select the region as a rectangle (again to stop). Meanwhile C-w / M-w / DEL / C-t / C-o etc. work on the rectangle";
    KmacroStartMacro = "kmacro-start-macro", "Start recording a keyboard macro";
    KmacroEndMacro = "kmacro-end-macro", "Finish recording the keyboard macro";
    KmacroEndAndCallMacro = "kmacro-end-and-call-macro",
        "Run the last keyboard macro (finishing the recording first; then e runs it again; a prefix argument is a repeat count, 0 means until an error)";
    UniversalArgument = "universal-argument", "Prefix argument (multiplies by 4)";
    DigitArgument = "digit-argument", "Prefix argument (digit)";
    NegativeArgument = "negative-argument", "Prefix argument (negative)";
    WhatCursorPosition = "what-cursor-position", "Show the character and position at point";
    // 設定
    FindConfigFile = "find-config-file", "Open your settings file (starting from a template if there is none)";
    FindProjectConfigFile = "find-project-config-file",
        "Open the project's settings file (starting from a template if there is none)";
    ReloadConfig = "reload-config", "Reload the settings and extensions (init.scm); saving them usually does this";
    // 拡張（Steel。§4-5）
    EvalExpression = "eval-expression", "Evaluate a Steel expression and show its value";
    ExtCommand = "extension-command", "Run an extension command (called by name, from a key or M-x)";
    DescribeKey = "describe-key", "Show the command bound to the next key you type";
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
    ("C-M-/", Cmd::UndoRedo),
    ("C-x C-f", Cmd::FindFile),
    // emacs の C-x C-r（find-file-read-only）は作らないので、最近使ったファイルに使う
    ("C-x C-r", Cmd::RecentFile),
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
    ("<mouse-1>", Cmd::MouseSetPoint),
    ("<double-mouse-1>", Cmd::MouseSelectWord),
    ("<triple-mouse-1>", Cmd::MouseSelectLine),
    ("<mouse-2>", Cmd::MouseYank),
    ("<wheel-up>", Cmd::MwheelScroll),
    ("<wheel-down>", Cmd::MwheelScroll),
    ("<wheel-left>", Cmd::MwheelScroll),
    ("<wheel-right>", Cmd::MwheelScroll),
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

/// コピーモードの間の、拡張のコマンドのキー（リンクをたどる。syake/browse-url）
pub const VTERM_COPY_EXT_KEYS: &[(&str, &str)] =
    &[("RET", "open-link-at-point"), ("TAB", "preview-next-link"), ("<backtab>", "preview-previous-link")];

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

/// 差分のバッファのキーのうち、拡張のコマンド（同梱の syake/changes）に割り当てるもの
pub const DIFF_EXT_KEYS: &[(&str, &str)] = &[("u", "diff-revert-hunk")];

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
    ("o", Cmd::MarkdownPreviewGotoSource),
    ("n", Cmd::NextLine),
    ("p", Cmd::PreviousLine),
    ("g", Cmd::RevertBuffer),
    ("q", Cmd::QuitWindow),
    ("SPC", Cmd::ScrollUp),
    ("DEL", Cmd::ScrollDown),
];

/// プレビューのキーのうち、拡張のコマンド（同梱の syake/browse-url）に割り当てるもの
pub const PREVIEW_EXT_KEYS: &[(&str, &str)] = &[
    ("TAB", "preview-next-link"),
    ("S-TAB", "preview-previous-link"),
    ("RET", "preview-open-link"),
    ("w", "preview-copy-link"),
];

/// プレビューできる文書（Markdown、AsciiDoc、LaTeX）のキー（emacs の markdown-mode に合わせる）
pub const DOCUMENT_CMDS: &[(&str, Cmd)] = &[("C-c C-c p", Cmd::Preview)];

/// 文書のキーのうち、拡張のコマンド（同梱の `syake/browse-url`）に割り当てるもの
pub const DOCUMENT_KEYS: &[(&str, &str)] = &[("C-c C-o", "open-link-at-point")];

/// Org のバッファのキー（コマンドは同梱の拡張 `syake/org`。emacs の org に合わせる）
pub const ORG_KEYS: &[(&str, &str)] = &[
    ("TAB", "org-cycle"),
    ("S-TAB", "org-shifttab"),
    ("C-c C-n", "org-next-visible-heading"),
    ("C-c C-p", "org-previous-visible-heading"),
    ("C-c C-f", "org-forward-heading-same-level"),
    ("C-c C-b", "org-backward-heading-same-level"),
    ("C-c C-u", "org-up-heading"),
    ("M-RET", "org-meta-return"),
    ("M-<left>", "org-metaleft"),
    ("M-<right>", "org-metaright"),
    ("M-<up>", "org-metaup"),
    ("M-<down>", "org-metadown"),
    ("S-<right>", "org-shiftright"),
    ("S-<left>", "org-shiftleft"),
    ("S-<up>", "org-shiftup"),
    ("S-<down>", "org-shiftdown"),
    ("C-c C-t", "org-todo"),
    ("C-c ,", "org-priority"),
    ("C-c C-q", "org-set-tags-command"),
    ("C-c C-s", "org-schedule"),
    ("C-c C-d", "org-deadline"),
    ("C-c .", "org-time-stamp"),
    ("C-c !", "org-time-stamp-inactive"),
    ("C-c C-c", "org-ctrl-c-ctrl-c"),
    ("C-c -", "org-cycle-list-bullet"),
];

/// Scheme のバッファのキー（コマンドは同梱の拡張 `syake/interaction`。emacs の lisp のモードに合わせる）
pub const SCHEME_KEYS: &[(&str, &str)] = &[("C-x C-e", "eval-last-sexp"), ("C-M-x", "eval-defun")];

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
    if let Key::Shift(s) = ev.key {
        let base = key_name(&KeyEv::plain(s.key()));
        return format!("{}{}S-{base}", if ev.ctrl { "C-" } else { "" }, if ev.alt { "M-" } else { "" });
    }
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
        Key::Shift(_) => unreachable!("上で済ませた"),
        // 修飾は、emacs と同じく括弧の中に書く（`<C-mouse-1>`）
        Key::Mouse { .. } | Key::Wheel(_) => {
            let name = match ev.key {
                Key::Mouse { button, clicks } => {
                    let n = ["", "double-", "triple-"][clicks.clamp(1, 3) as usize - 1];
                    format!("{n}mouse-{button}")
                }
                Key::Wheel(Wheel::Up) => "wheel-up".into(),
                Key::Wheel(Wheel::Down) => "wheel-down".into(),
                Key::Wheel(Wheel::Left) => "wheel-left".into(),
                _ => "wheel-right".into(),
            };
            return format!("<{}{}{name}>", if ev.ctrl { "C-" } else { "" }, if ev.alt { "M-" } else { "" });
        }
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
        _ => Err(tr!("Invalid key: \"{key}\" (write it like \"C-x C-f\", \"M-<\" or \"<f5>\")", key = spec)),
    }
}

/// キーの表記を読む（`C-x C-f` の 1 つ分）
fn try_parse_key(s: &str) -> Option<KeyEv> {
    if let Some(ev) = parse_mouse(s) {
        return Some(ev);
    }
    let (mut ctrl, mut alt, mut shift, mut rest) = (false, false, false, s);
    loop {
        if let Some(r) = rest.strip_prefix("C-").filter(|r| !r.is_empty()) {
            (ctrl, rest) = (true, r);
        } else if let Some(r) = rest.strip_prefix("M-").filter(|r| !r.is_empty()) {
            (alt, rest) = (true, r);
        } else if let Some(r) = rest.strip_prefix("S-").filter(|r| !r.is_empty()) {
            (shift, rest) = (true, r);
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
        "<backtab>" => Key::BackTab,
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
    // Shift を付けられるのは、文字ではないキーだけ（文字は、打った文字そのもので書く）
    let key = match key {
        k if !shift => k,
        Key::Tab => Key::BackTab,
        k => Key::Shift(Special::of(k)?),
    };
    Some(KeyEv { key, ctrl, alt })
}

/// マウスの操作の表記（`<mouse-1>`、`<C-double-mouse-1>`、`<wheel-left>`）を読む
fn parse_mouse(s: &str) -> Option<KeyEv> {
    let mut rest = s.strip_prefix('<')?.strip_suffix('>')?;
    let (mut ctrl, mut alt) = (false, false);
    loop {
        if let Some(r) = rest.strip_prefix("C-") {
            (ctrl, rest) = (true, r);
        } else if let Some(r) = rest.strip_prefix("M-") {
            (alt, rest) = (true, r);
        } else {
            break;
        }
    }
    let wheel = [("up", Wheel::Up), ("down", Wheel::Down), ("left", Wheel::Left), ("right", Wheel::Right)];
    let key = if let Some(w) = rest.strip_prefix("wheel-") {
        Key::Wheel(wheel.iter().find(|x| x.0 == w)?.1)
    } else {
        let (clicks, rest) = [("double-", 2), ("triple-", 3)]
            .iter()
            .find_map(|(p, n)| Some((*n, rest.strip_prefix(p)?)))
            .unwrap_or((1, rest));
        let button = rest.strip_prefix("mouse-")?.parse().ok().filter(|b| (1..=3).contains(b))?;
        Key::Mouse { button, clicks }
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
    // プロジェクト全体の検索と置き換え（syake/project-search）
    ("C-x p g", "project-search"),
    ("C-x p r", "project-replace"),
    // 変更の塊を戻す（syake/changes。emacs の diff-hl と同じキー）
    ("C-x v n", "diff-hl-revert-hunk"),
    // undo の履歴（syake/undo-tree。emacs の undo-tree と同じキー）
    ("C-x u", "undo-tree"),
    // マルチカーソル（syake/multiple-cursors。emacs の multiple-cursors の C-> は、多くの端末で届かない）
    ("M-n", "mc/mark-next-like-this"),
    ("M-p", "mc/mark-previous-like-this"),
    ("C-x m s", "mc/skip-to-next-like-this"),
    ("C-x m u", "mc/unmark-last"),
    ("C-x m a", "mc/mark-all-like-this"),
    ("C-x m l", "mc/edit-lines"),
    // 括弧の構造編集（syake/structural-edit。emacs の smartparens の C-<right> は、単語の移動に使っている）
    ("C-x j s", "sp-forward-slurp-sexp"),
    ("C-x j b", "sp-forward-barf-sexp"),
    ("C-x j S", "sp-backward-slurp-sexp"),
    ("C-x j B", "sp-backward-barf-sexp"),
    ("C-x j u", "sp-unwrap-sexp"),
    ("C-x j r", "sp-rewrap-sexp"),
    ("C-x j w", "sp-wrap-sexp"),
    ("C-x j x", "sp-raise-sexp"),
    ("C-M-<right>", "sp-forward-slurp-sexp"),
    ("C-M-<left>", "sp-forward-barf-sexp"),
    // マウス（syake/mouse）
    ("<mouse-3>", "mouse-context-menu"),
    ("<M-mouse-1>", "mouse-add-cursor"),
    ("<C-mouse-1>", "mouse-follow-link-or-definition"),
    // 計算機（syake/calc。emacs の calc と同じキー）
    ("C-x * c", "calc"),
    ("C-x * q", "quick-calc"),
    ("C-x * g", "calc-grab-region"),
    // 長い行の折り返しと、横送り（syake/truncate）
    ("C-x x t", "toggle-truncate-lines"),
    ("C-x <", "scroll-left"),
    ("C-x >", "scroll-right"),
    // キーバインドの一覧（syake/keyhelp）
    ("C-h b", "describe-bindings"),
    // いまのモードの説明（syake/help）
    ("C-h m", "describe-mode"),
    // 関数の説明（syake/help）
    ("C-h f", "describe-function"),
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
        Keymap { bindings: HashMap::new(), prefixes: HashMap::new() }.with_ext_table(table)
    }

    /// 拡張のコマンドの割り当てを足す
    pub fn with_ext_table(mut self, table: &[(&str, &str)]) -> Self {
        for (spec, name) in table {
            let keys: Vec<KeyEv> = spec.split(' ').map(parse_key).collect();
            self.set(&keys, Some(Bound::Ext((*name).into()))).expect("表の割り当ては重ならない");
        }
        self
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
            return Err(tr!(
                "{key} runs a command, so {keys} cannot use it as a prefix",
                key = keys_name(&keys[..n]),
                keys = keys_name(keys)
            ));
        }
        if self.prefixes.contains_key(keys) {
            return Err(tr!("{keys} is a prefix key, so a command cannot be bound to it", keys = keys_name(keys)));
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

    pub(super) fn keys_for_bound(&self, b: &Bound) -> Option<String> {
        let mut v: Vec<_> = self.bindings.iter().filter(|(_, c)| *c == b).map(|(k, _)| keys_name(k)).collect();
        // マウスの操作より、キーを先に
        v.sort_by_key(|s| (s.contains("mouse-"), s.len()));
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
        crate::test_ja();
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
        assert_eq!(keys_name(&parse_keys("S-<right> S-C-<f5> M-S-RET").unwrap()), "S-<right> C-S-<f5> M-S-RET");
        assert!(parse_keys("S-a").is_err(), "文字は、打った文字で書く");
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
