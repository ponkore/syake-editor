;;; syake/interaction — バッファに書いた Scheme の式を、その場で評価する（emacs の Lisp Interaction モード）
;;;
;;;   M-x steel-interaction   *steel* を開く。書いた式の後ろで C-j を打つと、値を次の行に入れる
;;;
;;;   C-j       （*steel* で）ポイントの前の式を評価して、画面への出力と値を、次の行に入れる
;;;   C-x C-e   （Scheme のバッファならどこでも）ポイントの前の式を評価して、値をエコー領域に出す。C-u を付けると、
;;;             ポイントの所に入れる
;;;   C-M-x     （同じく）ポイントのある、いちばん外側の式を評価する
;;;   M-x eval-region / M-x eval-buffer   リージョン、バッファの全体を評価する
;;;
;;; 評価するのは M-: と同じ所（init.scm の関数や変数が見える）。誤りは、何も入れずにエコー領域に出す。
;;;
;;; 気をつけること: Steel では、関数を定義し直すと、新しい別の束縛になる。すでにある関数の中からは、前のものが
;;; 呼ばれる。コマンドは、define-command! の式を評価し直せば替わる。評価したものは、拡張を読み直すと消える。

;; 文字列を評価する。(画面への出力 . 値)。誤りなら、理由を知らせて終わる
(define (si-eval text)
  (let* ([value #f]
         [out (with-handler
               (lambda (e) (user-error (si-error-text e)))
               (with-output-to-string (lambda () (set! value (eval-string text)))))])
    (cons out value)))

(define (si-error-text e)
  (let ([s (to-string e)]) (if (starts-with? s "Error: ") (substring s 7 (string-length s)) s)))

;; 値の見せ方（読み戻せる形。値の無いものは空）
(define (si-show v) (if (void? v) "" (value->string v)))

;; 位置 p の前の式の (始め 終わり)。前に付いた ' や ` なども含める
(define (si-before p)
  (let ([s (or (backward-sexp-start p) (user-error (tr "No expression before point")))])
    (let loop ([s s])
      (if (and (> s (point-min)) (member (char-before s) (list #\' #\` #\, #\@ #\#)))
          (loop (- s 1))
          (list s (forward-sexp-end s))))))

;; 位置 p を含む、いちばん外側の式（どの括弧の中でもなければ、ポイントの所の式）
(define (si-outermost p)
  (let loop ([p p] [found #f])
    (let ([e (enclosing-pair p)])
      (cond [e (loop (list-ref e 0) (list (list-ref e 0) (list-ref e 3)))]
            [found found]
            [else (or (next-item p) (previous-item p) (user-error (tr "No expression at point")))]))))

(define (si-text r) (buffer-substring (car r) (cadr r)))

;; 結果をエコー領域に出す
(define (si-report r)
  (let ([out (trim (car r))] [v (si-show (cdr r))])
    (message (cond [(equal? out "") (if (equal? v "") (tr "Evaluated") v)]
                   [(equal? v "") out]
                   [else (string-append out "  => " v)]))))

;;;###autoload
(define-command! "eval-last-sexp" "Evaluate the Scheme expression before point and show its value (with a prefix argument, insert it)"
  (lambda ()
    (let ([r (si-eval (si-text (si-before (point))))])
      (if (prefix-arg) (insert! (si-show (cdr r))) (si-report r)))))

;;;###autoload
(define-command! "eval-defun" "Evaluate the outermost Scheme expression around point and show its value"
  (lambda () (si-report (si-eval (si-text (si-outermost (point)))))))

;;;###autoload
(define-command! "eval-region" "Evaluate the Scheme expressions in the region"
  (lambda ()
    (let ([text (buffer-substring (region-beginning) (region-end))])
      (deactivate-mark!)
      (si-report (si-eval text)))))

;;;###autoload
(define-command! "eval-buffer" "Evaluate the Scheme expressions in this buffer"
  (lambda () (si-report (si-eval (buffer-string)))))

(define-mode steel-interaction-mode "Steel Interaction"
  (doc "Type Scheme expressions and evaluate them in place: C-j after an expression inserts its value on the next line.")
  (grammar scheme)
  (cmd eval-print-last-sexp "C-j" "Evaluate the Scheme expression before point and insert what it prints and its value on the next line"
    (let* ([end (cadr (si-before (point)))]
           [r (si-eval (si-text (si-before (point))))]
           [out (car r)]
           [v (si-show (cdr r))]
           [lines (string-append (if (or (equal? out "") (ends-with? out "\n")) out (string-append out "\n"))
                                 (if (equal? v "") "" (string-append v "\n")))])
      ;; 式がほかのバッファへ移っていれば、そこには書かない
      (when (equal? (buffer-mode-name (current-buffer)) "Steel Interaction")
        ;; 式の後ろの空白は、次の行に残さない
        (delete-region! end (point))
        (insert! (string-append "\n" lines))))))

;;;###autoload
(define-command! "steel-interaction" "Open *steel*, a buffer to try Scheme expressions in (C-j inserts the value)"
  (lambda ()
    (let ([new (not (get-buffer "*steel*"))])
      (switch-to-buffer! (get-buffer-create "*steel*"))
      (when new
        (set-buffer-mode! (current-buffer) 'steel-interaction-mode)
        (insert! (tr ";; Type a Scheme expression and press C-j after it to insert its value.\n;; Functions: docs/extend/functions.adoc\n\n"))
        (set-buffer-modified! (current-buffer) #f)))))
