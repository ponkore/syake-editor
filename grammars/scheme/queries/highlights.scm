; Scheme（Steel、R7RS）のハイライト。emacs の scheme-mode の色の付け方に合わせる:
; 特殊形式とマクロはキーワード、define で定義する名前は関数、文字列とコメント。関数の呼び出しには付けない。
; 同じノードにいくつも名前が付いたら、先に書いた方を採る（syake の決まり。§7-1）

; コメント（#; は次の式ごとコメントにする）
[
  (comment)
  (block_comment)
  (sexp_comment)
] @comment

; #!r6rs、#!fold-case など
(directive) @attribute

(string) @string
(escape_sequence) @escape

[
  (boolean)
  (character)
  (number)
] @constant

; #:key（Steel、Racket のキーワード引数）
(keyword) @constant

; 'sym（記号として使う名前。'fill、'bold など）
(quote
  .
  (symbol) @constant)

; (define (名前 引数 …) …)、(define 名前 …)、(define-syntax 名前 …)、(define-record-type 名前 …)
(list
  .
  (symbol) @_def
  .
  (list
    .
    (symbol) @function)
  (#match? @_def "^define"))

(list
  .
  (symbol) @_def
  .
  (symbol) @function
  (#match? @_def "^define(-syntax|-syntax-rule|-macro|-record-type|-values|-struct)?$"))

; 特殊形式と、よく使う構文（R7RS、Steel、SRFI の一部）。define で始まる名前（define-command! など）も
(list
  .
  (symbol) @keyword
  (#match? @keyword
    "^(define[^ ]*|lambda|λ|case-lambda|named-lambda|let|let\\*|letrec|letrec\\*|let-values|let\\*-values|let-syntax|letrec-syntax|fluid-let|if|cond|case|when|unless|else|=>|and|or|begin|do|while|delay|delay-force|parameterize|guard|assert|quote|quasiquote|unquote|unquote-splicing|syntax|quasisyntax|syntax-rules|syntax-case|er-macro-transformer|with-syntax|set!|import|export|library|include|include-ci|cond-expand|require|require-builtin|provide|module|struct|match|with-handlers|receive|and-let\\*)$"))
