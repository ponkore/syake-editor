;; Org のブロックのハイライト（syake。emacs の org-mode の色の付け方に合わせた）。
;; 段落、見出し、表のセルの中（TODO、強調、リンク、日付）は、syake の側（syake-backend の org.rs）が色を付ける。
;; 同じ範囲に色がいくつも付けば、先に書いた方が勝つ。入れ子になれば内側が勝つ

(comment) @comment

;; 見出し（org-level-1〜8。`*` の印も同じ色）とタグ
;; 段ごとの色。7 段目からは、1 段目の色に戻る
((headline
  (stars) @_stars
  (item) @markup.heading.1)
  (#match? @_stars "^(\\*{6})*\\*{1}$"))

((headline
  (stars) @markup.heading.1)
  (#match? @markup.heading.1 "^(\\*{6})*\\*{1}$"))

((headline
  (stars) @_stars
  (item) @markup.heading.2)
  (#match? @_stars "^(\\*{6})*\\*{2}$"))

((headline
  (stars) @markup.heading.2)
  (#match? @markup.heading.2 "^(\\*{6})*\\*{2}$"))

((headline
  (stars) @_stars
  (item) @markup.heading.3)
  (#match? @_stars "^(\\*{6})*\\*{3}$"))

((headline
  (stars) @markup.heading.3)
  (#match? @markup.heading.3 "^(\\*{6})*\\*{3}$"))

((headline
  (stars) @_stars
  (item) @markup.heading.4)
  (#match? @_stars "^(\\*{6})*\\*{4}$"))

((headline
  (stars) @markup.heading.4)
  (#match? @markup.heading.4 "^(\\*{6})*\\*{4}$"))

((headline
  (stars) @_stars
  (item) @markup.heading.5)
  (#match? @_stars "^(\\*{6})*\\*{5}$"))

((headline
  (stars) @markup.heading.5)
  (#match? @markup.heading.5 "^(\\*{6})*\\*{5}$"))

((headline
  (stars) @_stars
  (item) @markup.heading.6)
  (#match? @_stars "^(\\*{6})*\\*{6}$"))

((headline
  (stars) @markup.heading.6)
  (#match? @markup.heading.6 "^(\\*{6})*\\*{6}$"))

(headline
  (stars) @markup.heading)

(headline
  (item) @markup.heading)

(tag_list) @attribute

;; `#+TITLE: 題` など。題は見出しの色、ほかの値は文字列の色
(directive
  "#+" @markup.delimiter
  name: (expr) @attribute)

(directive
  name: (expr) @_name
  value: (value) @markup.heading
  (#match? @_name "^[Tt][Ii][Tt][Ll][Ee]$"))

(directive
  value: (value) @string)

;; 予定（`SCHEDULED: <…>`）
(entry_name) @keyword

(timestamp) @type

;; 引き出し（`:PROPERTIES:`、`:LOGBOOK:` など）
(property_drawer
  [
    ":properties:"
    ":end:"
  ] @markup.delimiter)

(property
  name: (expr) @attribute)

(property
  value: (value) @string)

(drawer
  name: (expr) @attribute)

(drawer
  ":end:" @markup.delimiter)

;; リスト（印だけに色を付ける）
(bullet) @markup.list

((checkbox) @markup.list.checked
  (#match? @markup.list.checked "^\\[[Xx]\\]$"))

(checkbox) @markup.list.unchecked

;; 表
(cell
  "|" @markup.delimiter)

(row
  "|" @markup.delimiter)

(hr) @markup.delimiter

(formula) @attribute

;; ブロック。ソース、例、書き出しの中身は等幅の色（`#+begin_src rust` のように言語があれば、その言語の色に替える。
;; injections.scm）。引用などの中身は、ふつうの文章
(block
  "#+begin_" @markup.delimiter
  name: (expr) @markup.delimiter
  "#+end_" @markup.delimiter
  end_name: (expr) @markup.delimiter)

(block
  parameter: (expr) @attribute)

(block
  name: (expr) @_name
  contents: (contents) @markup.raw
  (#match? @_name "^([Ss][Rr][Cc]|[Ee][Xx][Aa][Mm][Pp][Ll][Ee]|[Ee][Xx][Pp][Oo][Rr][Tt])$"))

(block
  name: (expr) @_name
  contents: (contents) @comment
  (#match? @_name "^[Cc][Oo][Mm][Mm][Ee][Nn][Tt]$"))

(dynamic_block
  "#+begin:" @markup.delimiter
  name: (expr) @attribute
  "#+end:" @markup.delimiter)

(latex_env) @markup.raw

;; 脚注の定義
(fndef
  "[fn:" @markup.link
  label: (expr) @markup.link
  "]" @markup.link)
