; Racket のハイライト。emacs の racket-mode の色の付け方に合わせる: 特殊形式と構文はキーワード、define と struct で
; 定義する名前は関数と型。関数の呼び出しには付けない（grammars/scheme と同じ考え方）。文法のクレートの問い合わせは、
; リストの先頭をすべて関数の呼び出しとして色を付けるので使わない。
; 同じノードにいくつも名前が付いたら、先に書いた方を採る（syake の決まり。§7-1）

[
  (comment)
  (block_comment)
  (sexp_comment)
] @comment

; #lang racket/base
(lang_name) @type
(extension) @keyword

(escape_sequence) @escape
[
  (string)
  (byte_string)
  (here_string)
  (regex)
] @string

; #:key も
[
  (boolean)
  (character)
  (number)
  (keyword)
] @constant

(quote
  .
  (symbol) @constant)

; (define (名前 引数 …) …) と (define ((名前 …) …) …)、(define 名前 …)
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
  (list
    .
    (list
      .
      (symbol) @function))
  (#match? @_def "^define"))

; (struct 名前 …)、(define-struct 名前 …)、(module 名前 …)
(list
  .
  (symbol) @_def
  .
  (symbol) @type
  (#match? @_def "^(struct|define-struct|struct/contract|module[*+]?|define-signature|define-type)$"))
(list
  .
  (symbol) @_def
  .
  (symbol) @function
  (#match? @_def "^define"))

; 特殊形式と、よく使う構文。define と for と with- と syntax で始まる名前も
(list
  .
  (symbol) @keyword
  (#match? @keyword
    "^(define[^ ]*|lambda|λ|case-lambda|let|let\\*|letrec|let-values|let\\*-values|letrec-values|let-syntax|letrec-syntax|let/cc|let/ec|let-syntaxes|if|cond|case|when|unless|else|=>|and|or|begin|begin0|begin-for-syntax|do|delay|delay/sync|delay/thread|lazy|for[*/][^ ]*|for|set!|set!-values|quote|quasiquote|unquote|unquote-splicing|syntax[^ ]*|quasisyntax[^ ]*|unsyntax[^ ]*|with-[^ ]+|parameterize|parameterize\\*|parameterize-break|match[^ ]*|struct|struct-copy|struct-out|module|module\\*|module\\+|require|provide|only-in|except-in|prefix-in|rename-in|combine-in|relative-in|for-syntax|for-template|for-label|all-defined-out|all-from-out|contract-out|rename-out|except-out|prefix-out|class|class\\*|interface|mixin|new|super-new|send|send\\*|inherit|inherit-field|init|init-field|field|public|private|override|augment|unit|import|export|shared|local|local-require|thunk|thunk\\*|const|curry|raise|raise-syntax-error|error|assert|time|provide/contract|->|->\\*|->i|case->|test-case|test-suite|check-[^ ]+)$"))
