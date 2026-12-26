;; LaTeX のハイライト（syake。emacs の AUCTeX（font-latex）の色の付け方に合わせた）。
;; 同じ範囲に色がいくつも付けば、先に書いた方が勝つ。入れ子になれば内側が勝つ（数式の中のコマンドはコマンドの色）

;; コメント（`%`、`\iffalse … \fi`、`\begin{comment}`）
[
  (line_comment)
  (block_comment)
  (comment_environment)
] @comment

;; 見出し（font-latex-sectioning-N-face）。題の引数だけを見出しの色にする
[
  (part
    text: (curly_group) @markup.heading)
  (chapter
    text: (curly_group) @markup.heading)
  (section
    text: (curly_group) @markup.heading.2)
  (subsection
    text: (curly_group) @markup.heading.3)
  (subsubsection
    text: (curly_group) @markup.heading.4)
  (paragraph
    text: (curly_group) @markup.heading.5)
  (subparagraph
    text: (curly_group) @markup.heading.6)
  (title_declaration
    text: (curly_group) @markup.heading)
]

;; 強調（font-latex-italic-face、font-latex-bold-face）
(generic_command
  command: (command_name) @_name
  arg: (curly_group) @markup.italic
  (#any-of? @_name "\\emph" "\\textit" "\\textsl" "\\mathit"))

(generic_command
  command: (command_name) @_name
  arg: (curly_group) @markup.strong
  (#any-of? @_name "\\textbf" "\\mathbf" "\\bm"))

;; 等幅（font-latex-verbatim-face）。verbatim などの環境の中身も
(generic_command
  command: (command_name) @_name
  arg: (curly_group) @markup.raw
  (#any-of? @_name "\\texttt" "\\verb" "\\path"))

[
  (verbatim_environment
    verbatim: (comment) @markup.raw)
  (listing_environment
    code: (source_code) @markup.raw)
  (minted_environment
    code: (source_code) @markup.raw)
  (pycode_environment
    code: (source_code) @markup.raw)
  (luacode_environment
    code: (source_code) @markup.raw)
]

;; 数式（font-latex-math-face。`$…$`、`\(…\)`、`\[…\]`、equation などの環境）
[
  (inline_formula)
  (displayed_equation)
  (math_environment)
] @markup.raw

;; 環境の名前（`\begin{itemize}` の `itemize`。font-lock-function-name-face）
(begin
  name: (curly_group_text) @function)

(end
  name: (curly_group_text) @function)

(environment_definition
  name: (curly_group_text) @function)

;; 定義するコマンドの名前（`\newcommand{\foo}`、`\newcommand\foo`）
(new_command_definition
  declaration: (command_name) @function)

(new_command_definition
  declaration: (curly_group_command_name
    (command_name) @function))

;; ラベル、参照、引用のキー（font-lock-constant-face）
[
  (label_definition
    name: (curly_group_label) @constant)
  (label_reference
    names: (curly_group_label_list) @constant)
  (citation
    keys: (curly_group_text_list) @constant)
]

;; パッケージ、文書クラス、読み込むファイルの名前
[
  (package_include
    paths: (curly_group_path_list) @constant)
  (class_include
    path: (curly_group_path) @constant)
  (latex_include
    path: (curly_group_path) @constant)
  (graphics_include
    path: (curly_group_path) @constant)
]

;; URL
(hyperlink
  uri: (curly_group_uri) @markup.link.url)

;; 文法が知らないコマンド（`\foo`。font-latex-sedate-face の代わりに属性の色）。下の組み込みのコマンドより先に書く
;; （generic_command の command の欄も、下の形に当たるので）
(generic_command
  command: (command_name) @function.macro)

;; 組み込みのコマンド（`\begin`、`\section`、`\usepackage`、`\label`、`\item` など。font-lock-keyword-face）。
;; 文法が知っているコマンドは command の欄にある
(_
  command: _ @keyword)

;; そのほかの所のコマンドの名前
(command_name) @function.macro

;; 引数の番号（`#1`）
(placeholder) @constant
