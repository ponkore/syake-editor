;; AsciiDoc の埋め込み（syake）。tree-sitter の流儀に、syake の `injection.replace` を足したもの
;; （grammars/abi の説明）。埋め込む言語の文法が無ければ、元の色（ソースのブロックなら定数の色）のまま

;; `[source,rust]` の付いたソースのブロック。言語の色だけにする（ブロックの定数の色を消す）。
;; 属性の値（`source,rust`）から言語を取り出すのは、syake の側（syntax.rs の injection_grammar）
(section_block
  (element_attr
    (attr_value) @injection.language)
  (listing_block
    (listing_block_body) @injection.content)
  (#match? @injection.language "^[Ss][Oo][Uu][Rr][Cc][Ee],")
  (#set! injection.replace))

;; `[latexmath]` の付いた `++++` のブロック
(section_block
  (element_attr
    (attr_value) @_attr)
  (passthrough_block
    (listing_block_body) @injection.content)
  (#eq? @_attr "latexmath")
  (#set! injection.language "latex")
  (#set! injection.replace))

;; 段落の中の強調、等幅、リンク。段落は行（line）を子に持つので、子も含めて解析する
((paragraph) @injection.content
  (#set! injection.language "asciidoc_inline")
  (#set! injection.include-children))

;; リストの項目、定義、表のセル、注意書きの行
([
  (unordered_list_item
    (line) @injection.content)
  (ordered_list_item
    (line) @injection.content)
  (checked_list_item
    (line) @injection.content)
  (description_list_item
    (line) @injection.content)
  (admonition
    (line) @injection.content)
  (table_cell_content) @injection.content
 ]
 (#set! injection.language "asciidoc_inline"))
