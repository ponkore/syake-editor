;; Markdown の埋め込み（syake）。tree-sitter の流儀に、syake の `injection.replace` を足したもの
;; （grammars/abi の説明）。埋め込む言語の文法が無ければ、元の色（コードブロックなら定数の色）のまま

;; ```rust のコードブロック。言語の色だけにする（コードブロックの定数の色を消す）
(fenced_code_block
  (info_string
    (language) @injection.language)
  (code_fence_content) @injection.content
  (#set! injection.replace))

;; 段落、見出し、表の中の強調、コード、リンク。子（引用の `> `、リストの字下げ）は除いて解析する
((inline) @injection.content
  (#set! injection.language "markdown_inline"))

((pipe_table_cell) @injection.content
  (#set! injection.language "markdown_inline"))

;; HTML のブロック（コメントは highlights.scm でもコメントの色にする）。`<details>` と `</details>` の間に Markdown を
;; 書くことがあるので、見えている HTML のブロックをまとめて 1 つの HTML として解析する
((html_block) @injection.content
  (#set! injection.language "html")
  (#set! injection.combined))

;; 先頭の front matter（`---` で囲んだ YAML）
((minus_metadata) @injection.content
  (#set! injection.language "yaml"))
