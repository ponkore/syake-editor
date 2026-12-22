;; AsciiDoc の段落の中のハイライト（syake。emacs の adoc-mode の色の付け方に合わせた）。
;; ブロック（見出し、リスト、表）の色の上に重ねる。同じ範囲に色がいくつも付けば、先に書いた方が勝つ。
;; 入れ子になれば内側が勝つ

;; 等幅（`code`）とそのままの文字（`+pass+`）。adoc-mode の等幅の色（Markdown のインラインのコードと同じ定数の色）
[
  (monospace)
  (passthrough)
] @markup.raw

;; 強調。AsciiDoc の `*x*` は太字、`_x_` は斜体（文法のノードの名前は emphasis と ltalic）。`#x#` の目立たせも斜体の色
(emphasis) @markup.strong

[
  (ltalic)
  (highlight)
] @markup.italic

;; 強調の印（`*`、`_`、`` ` ``、`#`）は、中身と同じ色のまま（文法は閉じる側の印しかノードにしないので、
;; 印の色を変えると、閉じる側だけが変わる）

;; リンク（URL と、`[題]`）、メールアドレス、相互参照（`<<id>>`）
[
  (link_url)
  (email)
] @markup.link.url

(uri_label) @markup.link

(xref) @markup.link

;; 属性の参照（`{toc}`）
(attribute_reference) @attribute

;; マクロ（`image:a.png[]`、`kbd:[C-x]`、`footnote:[注]`）。名前はキーワード、対象はリンクの色
(inline_macro
  (macro_name) @keyword)

(inline_macro
  (target) @markup.link.url)

(footnote
  (macro_name) @keyword)

;; `\*` などのエスケープ
(escaped_sequence) @escape
