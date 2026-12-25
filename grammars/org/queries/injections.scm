;; Org の埋め込み（syake）。tree-sitter の流儀に、syake の `injection.replace` を足したもの（grammars/abi の説明）。
;; org_inline、org_item、org_headline は文法ではなく、syake の側（syake-backend の org.rs）の読み取り

;; `#+begin_src rust` と `#+begin_export html`。言語の色だけにする（ブロックの等幅の色を消す）
(block
  name: (expr) @_name
  .
  parameter: (expr) @injection.language
  contents: (contents) @injection.content
  (#match? @_name "^([Ss][Rr][Cc]|[Ee][Xx][Pp][Oo][Rr][Tt])$")
  (#set! injection.include-children)
  (#set! injection.replace))

((latex_env) @injection.content
  (#set! injection.language "latex")
  (#set! injection.include-children)
  (#set! injection.replace))

;; 見出し（TODO、優先度も）
(headline
  (item) @injection.content
  (#set! injection.language "org_headline")
  (#set! injection.include-children))

;; リストの項目の段落（`語 :: 説明` も）
(listitem
  (paragraph) @injection.content
  (#set! injection.language "org_item")
  (#set! injection.include-children))

;; 段落、表のセル、脚注、引き出しの中
([
  (paragraph) @injection.content
  (cell
    (contents) @injection.content)
  (fndef
    (description) @injection.content)
  (drawer
    (contents) @injection.content)
  (dynamic_block
    (contents) @injection.content)
 ]
 (#set! injection.language "org_inline")
 (#set! injection.include-children))

;; 引用など、文章のブロックの中
(block
  name: (expr) @_name
  contents: (contents) @injection.content
  (#not-match? @_name "^([Ss][Rr][Cc]|[Ee][Xx][Aa][Mm][Pp][Ll][Ee]|[Ee][Xx][Pp][Oo][Rr][Tt]|[Cc][Oo][Mm][Mm][Ee][Nn][Tt])$")
  (#set! injection.language "org_inline")
  (#set! injection.include-children))
