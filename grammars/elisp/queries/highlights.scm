; Emacs Lisp のハイライトの、文法のクレートの問い合わせに足す分（こちらを先に書いて勝たせる）。
; 文法は特殊形式と defun / defmacro だけを区別するので、よく使うマクロと、def で始まる定義を足す（emacs の
; lisp-mode の色の付け方に合わせる）

; (defcustom 名前 …)、(defface 名前 …)、(cl-defun 名前 …) など。名前は関数の色（emacs は変数の色）
(list
  .
  (symbol) @_def
  .
  (symbol) @function
  (#match? @_def "^(cl-)?def(custom|face|group|alias|subst|generic|method|ine-[a-z-]+|struct|class|theme)$"))

(list
  .
  (symbol) @keyword
  (#match? @keyword
    "^(when|unless|dolist|dotimes|pcase|pcase-let|pcase-let\\*|pcase-dolist|if-let|if-let\\*|when-let|when-let\\*|and-let\\*|while-let|cl-loop|cl-case|cl-flet|cl-labels|cl-letf|cl-block|cl-return|cl-defun|cl-defmacro|cl-defgeneric|cl-defmethod|cl-defstruct|ignore-errors|with-current-buffer|with-temp-buffer|with-eval-after-load|with-no-warnings|eval-when-compile|eval-and-compile|declare-function|lambda|push|pop|require|provide|use-package|defcustom|defface|defgroup|defalias|define-[a-z-]+|setq-local|defvar-local|error|user-error|signal|throw)$"))
