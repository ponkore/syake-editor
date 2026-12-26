;; AsciiDoc のブロックのハイライト（syake。emacs の adoc-mode の色の付け方に合わせた）。
;; 段落の中（強調、等幅、リンク）は asciidoc_inline の文法を埋め込む（injections.scm）。
;; 同じ範囲に色がいくつも付けば、先に書いた方が勝つ。入れ子になれば内側が勝つ

;; コメント（`//` と `////` で囲んだもの）
[
  (line_comment)
  (block_comment)
] @comment

;; 見出し（adoc-title-0〜5。`=` の印も同じ色）。文書の題（document_title）は下の著者と版の行と属性も含むので、
;; 印と題の行だけにする
(document_title
  (title_h0_marker) @markup.heading
  (line) @markup.heading)

(title1) @markup.heading.2
(title2) @markup.heading.3
(title3) @markup.heading.4
(title4) @markup.heading.5
(title5) @markup.heading.6

;; 文書の題の下の、著者と版の行（adoc-mode の meta の色）
(author_line) @attribute

(revision_line) @attribute

(email) @markup.link.url

;; 文書の属性（`:toc: left`）。名前は属性の色、値は文字列の色
(document_attr
  (attr_name) @attribute)

(document_attr
  (line) @string)

[
  (document_attr_marker)
  (element_attr_marker)
] @markup.delimiter

;; ブロックの属性（`[source,rust]`、`[NOTE]`）とブロックの題（`.題`）
(element_attr
  (attr_value) @attribute)

(block_title
  (block_title_marker) @markup.delimiter)

(block_title
  (line) @markup.strong)

;; リスト（markdown-list-face と同じく、印だけに色を付ける）。定義のリストの語は太字
[
  (list_marker_star)
  (list_marker_hyphen)
  (list_marker_dot)
  (list_marker_digit)
  (list_marker_geek)
  (list_marker_alpha)
  (description_marker)
  (callout_marker)
  (callout_list_marker)
] @markup.list

(checked_list_marker_checked) @markup.list.checked

(checked_list_marker_unchecked) @markup.list.unchecked

(description_list_item
  (term) @markup.strong)

;; リテラル、ソースのブロック（adoc-mode の等幅の色。Markdown のコードブロックと同じく定数の色）。
;; `[source,rust]` の付いたものは、その言語の色に替える（injections.scm）
[
  (listing_block_body)
  (ident_block)
] @markup.raw

;; ブロックの区切り（`----`、`====`、`****`、`____`、`++++`、`|===`）、改ページ、続きの `+`
[
  (listing_block_start_marker)
  (listing_block_end_marker)
  (literal_block_marker)
  (passthrough_block_marker)
  (open_block_marker)
  (quoted_block_start_marker)
  (quoted_block_end_marker)
  (quoted_block_md_marker)
  (quoted_paragraph_marker)
  (sidebar_block_start_marker)
  (sidebar_block_end_marker)
  (delimited_block_start_marker)
  (delimited_block_end_marker)
  (table_block_marker)
  (csv_table_block_marker)
  (dsv_table_block_marker)
  (ntable_block_marker)
  (breaks)
  (hard_wrap)
  (list_continuation)
] @markup.delimiter

;; 表のセルの区切りと、セルの指定
(table_cell
  "|" @markup.delimiter)

(ntable_cell
  "!" @markup.delimiter)

(table_cell_attr) @attribute

;; ブロックのマクロ（`image::a.png[題]`、`include::b.adoc[]`）。名前はキーワード、対象はリンクの色
(block_macro
  (block_macro_name) @keyword
  "::" @markup.delimiter)

(block_macro
  (target) @markup.link.url)

(block_macro
  (block_macro_attr) @attribute)
