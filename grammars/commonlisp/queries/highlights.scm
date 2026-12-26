; Common Lisp のハイライト。emacs の lisp-mode の色の付け方に合わせる: 特殊形式とマクロはキーワード、def で始まる
; 定義の名前は関数、キーワード（:foo）は定数。関数の呼び出しには付けない（grammars/scheme と同じ考え方）。
; 同じノードにいくつも名前が付いたら、先に書いた方を採る（syake の決まり。§7-1）

[
  (comment)
  (block_comment)
  (dis_expr)
] @comment

; (format t "~a~%") の ~a など
(format_specifier) @escape

(str_lit) @string

[
  (num_lit)
  (complex_num_lit)
  (char_lit)
  (nil_lit)
  (kwd_lit)
] @constant

; defun、defmacro、defmethod、defgeneric、lambda は、文法が見分ける
(defun_keyword) @keyword
(defun_header
  function_name: (_) @function)

; loop の中の語
[
  (for_clause_word)
  (accumulation_verb)
] @keyword
(loop_macro
  "loop" @keyword)

; 'sym と #'fn
(quoting_lit
  value: (sym_lit) @constant)
(var_quoting_lit
  value: (sym_lit) @function)

; &optional、&key など
((sym_lit) @type
  (#match? @type "^&[a-zA-Z-]+$"))

; (defvar 名前 …)、(defstruct 名前 …)、(defclass 名前 …)、(define-condition 名前 …) など
(list_lit
  .
  value: (sym_lit) @_def
  .
  value: (_) @type
  (#match? @_def "^(?i:defclass|defstruct|deftype|defpackage|define-condition|in-package)$"))
(list_lit
  .
  value: (sym_lit) @_def
  .
  value: (sym_lit) @function
  (#match? @_def "^(?i:def[a-z0-9*+/-]*)$"))

; 特殊形式とよく使うマクロ（大文字と小文字は区別しない）
(list_lit
  .
  value: (sym_lit) @keyword
  (#match? @keyword
    "^(?i:def[a-z0-9*+/-]*|let|let\\*|flet|labels|macrolet|symbol-macrolet|if|when|unless|cond|case|ccase|ecase|typecase|ctypecase|etypecase|progn|prog1|prog2|prog|prog\\*|progv|block|return|return-from|tagbody|go|catch|throw|unwind-protect|do|do\\*|dolist|dotimes|do-symbols|do-external-symbols|do-all-symbols|loop|loop-finish|lambda|function|quote|setq|psetq|the|locally|declare|declaim|proclaim|eval-when|load-time-value|multiple-value-bind|multiple-value-call|multiple-value-list|multiple-value-prog1|multiple-value-setq|destructuring-bind|handler-case|handler-bind|restart-case|restart-bind|ignore-errors|with-[a-z0-9-]+|and|or|in-package|check-type|assert|error|warn|cerror|signal|print-unreadable-object|step|time|trace|untrace)$"))
