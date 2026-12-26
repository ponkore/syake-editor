;; Markdown のブロックのハイライト（syake。emacs の markdown-mode の色の付け方に合わせた）。
;; 段落の中（強調、コード、リンク）は markdown-inline の文法で色を付ける（injections.scm）。
;; 同じ範囲に色がいくつも付けば、先に書いた方が勝つ。入れ子になれば内側が勝つ

;; 見出し（markdown-header-face。印は markdown-markup-face）
;; 見出しの段ごとの色
(atx_heading
  (atx_h1_marker)
  (inline) @markup.heading.1)

(atx_heading
  (atx_h2_marker)
  (inline) @markup.heading.2)

(atx_heading
  (atx_h3_marker)
  (inline) @markup.heading.3)

(atx_heading
  (atx_h4_marker)
  (inline) @markup.heading.4)

(atx_heading
  (atx_h5_marker)
  (inline) @markup.heading.5)

(atx_heading
  (atx_h6_marker)
  (inline) @markup.heading.6)

(setext_heading
  (paragraph) @markup.heading.1
  (setext_h1_underline))

(setext_heading
  (paragraph) @markup.heading.2
  (setext_h2_underline))

(atx_heading
  (inline) @markup.heading)

(setext_heading
  (paragraph) @markup.heading)

[
  (atx_h1_marker)
  (atx_h2_marker)
  (atx_h3_marker)
  (atx_h4_marker)
  (atx_h5_marker)
  (atx_h6_marker)
  (setext_h1_underline)
  (setext_h2_underline)
] @markup.delimiter

;; コード（markdown-pre-face。定数の色）。言語の分かるコードブロックは、その言語の色にする（injections.scm）
(indented_code_block) @markup.raw.block

(fenced_code_block
  (code_fence_content) @markup.raw.block)

(fenced_code_block_delimiter) @markup.delimiter

;; ```rust の言語の名前（markdown-language-keyword-face。型の色）
(info_string) @type

;; 引用（markdown-blockquote-face。文字列の色）
(block_quote) @markup.quote

[
  (block_quote_marker)
  (block_continuation)
] @markup.delimiter

;; リスト（markdown-list-face）とタスクの印（markdown-gfm-checkbox-face）
[
  (list_marker_plus)
  (list_marker_minus)
  (list_marker_star)
  (list_marker_dot)
  (list_marker_parenthesis)
] @markup.list

(task_list_marker_checked) @markup.list.checked

(task_list_marker_unchecked) @markup.list.unchecked

;; 区切りの線（markdown-hr-face）
(thematic_break) @markup.delimiter

;; 表。区切りの `|` と、2 行目の `|---|` は目立たなくし、見出しの行は太字にする
(pipe_table_header
  (pipe_table_cell) @markup.strong)

(pipe_table_delimiter_row) @markup.delimiter

[
  (pipe_table_header
    "|" @markup.delimiter)
  (pipe_table_row
    "|" @markup.delimiter)
]

;; リンクの定義（[a]: https://... "題"）
(link_reference_definition
  (link_label) @markup.link.label)

(link_destination) @markup.link.url

(link_title) @comment

;; HTML のコメント（markdown-comment-face）
((html_block) @comment
  (#match? @comment "^<!--"))

;; 文書の先頭のメタデータ（--- と +++ で囲んだ YAML と TOML。markdown-metadata-*-face）
[
  (minus_metadata)
  (plus_metadata)
] @markup.raw.block

(backslash_escape) @markup.delimiter
