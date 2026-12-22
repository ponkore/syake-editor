;;; syake/kmacro — キーボードマクロに名前を付ける（emacs の kmacro-name-last-macro と insert-kbd-macro。
;;; docs/concept-r4.md §5-1、§10-6 の 2）
;;;
;;; 記録と実行（C-x (、C-x )、C-x e）は組み込み。ここでは、最後のマクロをコマンドにする:
;;;
;;;   C-x C-k n  kmacro-name-last-macro  名前を入れてコマンドにする（M-x で呼べる。このセッションの間だけ）。
;;;                                      init.scm に書く形を kill ring にも入れる（C-y で init.scm に貼れば残る）
;;;   M-x insert-kbd-macro               名前を入れ、init.scm に書く形をポイントに入れる
;;;
;;; 書く形は、組み込みの execute-kbd-macro を呼ぶコマンド（数引数は回数）:
;;;
;;;   (define-command! "my-macro" "キーボードマクロ: C-a C-k C-n"
;;;     (lambda () (execute-kbd-macro "C-a C-k C-n" (or (prefix-arg) 1))))
;;;
;;; ほかに組み込みの (last-kbd-macro)、(set-last-kbd-macro! "C-a C-k")、(kbd-macro-recording?) も使える。

(provide kmacro-form)

;; 文字列の中の " と \ を逃がす
(define (kmacro-quote s)
  (let loop ([cs (string->list s)] [acc '()])
    (cond
      [(null? cs) (list->string (reverse acc))]
      [(or (char=? (car cs) #\") (char=? (car cs) #\\)) (loop (cdr cs) (cons (car cs) (cons #\\ acc)))]
      [else (loop (cdr cs) (cons (car cs) acc))])))

;; init.scm に書く形
(define (kmacro-form name keys)
  (let ([n (kmacro-quote name)]
        [k (kmacro-quote keys)])
    (string-append "(define-command! \"" n "\" \"キーボードマクロ: " k "\"\n"
                   "  (lambda () (execute-kbd-macro \"" k "\" (or (prefix-arg) 1))))\n")))

(define (kmacro-last-or-error)
  (let ([keys (last-kbd-macro)])
    (when (not keys)
      (error "キーボードマクロが無い（C-x ( で記録する）"))
    keys))

;;;###autoload
(define-command! "kmacro-name-last-macro" "最後のキーボードマクロに名前を付けてコマンドにする（init.scm に書く形を kill ring に入れる）"
  (lambda ()
    (let ([keys (kmacro-last-or-error)])
      (read-string "マクロの名前（M-x で呼ぶ名前）: "
                   (lambda (name)
                     (when (equal? name "")
                       (error "名前が空"))
                     (define-command! name (string-append "キーボードマクロ: " keys)
                       (lambda () (execute-kbd-macro keys (or (prefix-arg) 1))))
                     (kill-new (kmacro-form name keys))
                     (message (string-append "M-x " name " で動かせる（init.scm に書く形を kill ring に入れた。C-y で貼る）")))
                   '(history . "kmacro-name")))))

;;;###autoload
(define-command! "insert-kbd-macro" "最後のキーボードマクロを、init.scm に書く形でポイントに入れる"
  (lambda ()
    (let ([keys (kmacro-last-or-error)])
      (read-string "マクロの名前（M-x で呼ぶ名前）: "
                   (lambda (name) (insert! (kmacro-form name keys)))
                   '(history . "kmacro-name")))))
