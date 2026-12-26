;; Markdown の段落の中のハイライト（syake。emacs の markdown-mode の色の付け方に合わせた）。
;; ブロック（見出し、引用、コードブロック）の色の上に重ねる。同じ範囲に色がいくつも付けば、先に書いた方が勝つ。
;; 入れ子になれば内側が勝つ（`***x***` は太字だけになる）

;; インラインのコード（markdown-inline-code-face。定数の色）
(code_span) @markup.raw

;; 数式（`$…$`、`$$…$$`。markdown-math-face）。`$5 と $6` のような金額を数式とみなさないよう、印の内側が空白の
;; ものは除く
((latex_block) @markup.raw
  (#match? @markup.raw "^\\$+\\S(?s:.*\\S)?\\$+$"))

;; 強調（markdown-italic-face、markdown-bold-face、markdown-strike-through-face）
(emphasis) @markup.italic

(strong_emphasis) @markup.strong

(strikethrough) @markup.strikethrough

;; 印（markdown-markup-face）
[
  (code_span_delimiter)
  (emphasis_delimiter)
  (backslash_escape)
] @markup.delimiter

;; リンクと画像（markdown-link-face。URL は markdown-url-face、題は markdown-link-title-face）
[
  (link_text)
  (image_description)
] @markup.link

[
  (link_destination)
  (uri_autolink)
  (email_autolink)
] @markup.link.url

(link_label) @markup.link.label

(link_title) @comment

(image
  [
    "!"
    "["
    "]"
    "("
    ")"
  ] @markup.delimiter)

(inline_link
  [
    "["
    "]"
    "("
    ")"
  ] @markup.delimiter)

[
  (full_reference_link
    [
      "["
      "]"
    ] @markup.delimiter)
  (collapsed_reference_link
    [
      "["
      "]"
    ] @markup.delimiter)
  (shortcut_link
    [
      "["
      "]"
    ] @markup.delimiter)
]

;; HTML のコメント（markdown-comment-face）。ほかのタグは HTML の文法で色を付ける（injections.scm）
((html_tag) @comment
  (#match? @comment "^<!--"))
