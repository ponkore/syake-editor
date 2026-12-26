;;; syake/help — いまのモードの説明（emacs の describe-mode に当たるもの）
;;;
;;; C-h m（M-x describe-mode）で *Help* に、いまのバッファのモードと、重ねているモード（define-minor-mode）の
;;; 説明、対象のファイルと言語、キーとコマンドを出す。中身は、define-mode に書いたもの（doc、files、language、
;;; grammar、keys、cmd）から作る。define-mode を使っていないモード（組み込みの差分や CSV など）では、キーと
;;; コマンドだけを出す。設定（option）があれば、いまの値も出す。
;;;
;;; C-h f（M-x describe-function）では、init.scm や拡張で使える関数の名前を尋ねて、その説明を出す。

(provide help-describe-mode help-describe-function)

(define help-buffer-name "*Help*")

(define (help-pad s w) (string-append s (make-string (max 0 (- w (string-width s))) #\space)))

(define (help-join strs sep)
  (if (null? strs)
      ""
      (let loop ([xs (cdr strs)] [acc (car strs)])
        (if (null? xs) acc (loop (cdr xs) (string-append acc sep (car xs)))))))

;; (キー コマンド) のリストを、コマンドごとにまとめる: (コマンド "C-f, <right>") のリスト（出てきた順）
(define (help-by-command keys)
  (let loop ([ks keys] [order '()] [table (hash)])
    (if (null? ks)
        (map (lambda (c) (list c (help-join (reverse (hash-ref table c)) ", "))) (reverse order))
        (let* ([key (car (car ks))] [cmd (cadr (car ks))] [old (hash-try-get table cmd)])
          (loop (cdr ks)
                (if old order (cons cmd order))
                (hash-insert table cmd (cons key (or old '()))))))))

(define (help-insert-heading! text)
  (let ([s (point)])
    (insert! text)
    (put-face! s (point) 'heading)
    (insert! "\n")))

;; キーの表。rows は (コマンド キー) のリスト
(define (help-insert-keys! rows)
  (let ([kw (apply max (map (lambda (r) (string-width (cadr r))) rows))]
        [cw (apply max (map (lambda (r) (string-width (car r))) rows))])
    (for-each (lambda (r)
                (insert! "  ")
                (let ([s (point)])
                  (insert! (cadr r))
                  (put-face! s (point) 'keyword))
                (insert! (string-append (help-pad "" (- kw (string-width (cadr r)))) "  "
                                        (help-pad (car r) cw) "  "
                                        (or (command-doc (car r)) (tr "(no such command)")) "\n")))
              rows)))

(define (help-insert-list! title xs)
  (unless (null? xs) (insert! (string-append title ": " (help-join xs (tr ", ")) "\n"))))

;; バッファで効くキーの、表の名前（全体のキーを除く。先に引く順）
(define (help-contexts bindings)
  (let loop ([bs bindings] [acc '()])
    (cond [(null? bs) (reverse acc)]
          [(or (equal? (list-ref (car bs) 2) "global") (member (list-ref (car bs) 2) acc)) (loop (cdr bs) acc)]
          [else (loop (cdr bs) (cons (list-ref (car bs) 2) acc))])))

;; モードの名前。表示名があれば「表示名（名前）」
(define (help-title label mode)
  (cond [(not mode) label]
        [(or (not label) (equal? label "")) mode]
        [else (tr "{label} ({mode})" 'label label 'mode mode)]))

;; モード mode（#f なら組み込みのモード）の、説明と対象
(define (help-insert-about! mode)
  (when mode
    (let ([d (mode-info mode 'doc)] [fs (mode-info mode 'files)] [ls (mode-info mode 'languages)])
      (when d (insert! (string-append d "\n")))
      (help-insert-list! (tr "Files") (or fs '()))
      (help-insert-list! (tr "Languages") (or ls '())))))

;; 設定と、いまの値
(define (help-insert-options! mode)
  (let ([os (or (and mode (mode-info mode 'options)) '())])
    (unless (null? os)
      (insert! "\n")
      (help-insert-heading! (tr "Options"))
      (let* ([value (lambda (o) (let ([v (cadr o)]) (if (string? v) (string-append "\"" v "\"") (to-string v))))]
             [nw (apply max (map (lambda (o) (string-width (car o))) os))]
             [vw (min 24 (apply max (map (lambda (o) (string-width (value o))) os)))])
        (for-each (lambda (o)
                    (insert! "  ")
                    (let ([s (point)])
                      (insert! (car o))
                      (put-face! s (point) 'attribute))
                    (insert! (string-append (help-pad "" (- nw (string-width (car o)))) "  "
                                            (help-pad (value o) vw) "  " (list-ref o 2) "\n")))
                  os)))))

;; 表 context のキー（bindings は、効いているもの）と、キーの無いコマンド
(define (help-insert-context! context bindings)
  (let* ([rows (filter (lambda (r) (equal? (list-ref r 2) context)) bindings)]
         [shown (map car rows)]
         ;; define-mode で作ったモードは、書いた順に並べる
         [own (or (mode-info context 'keys) '())]
         [keyed (map cadr own)]
         [rest (filter (lambda (c) (not (member c keyed))) (or (mode-info context 'commands) '()))]
         [keys (if (null? own) rows (filter (lambda (k) (member (car k) shown)) own))])
    (unless (null? keys)
      (insert! "\n")
      (help-insert-heading! (tr "Keys ({context})" 'context context))
      (help-insert-keys! (help-by-command keys)))
    (unless (null? rest)
      (insert! "\n")
      (help-insert-heading! (tr "Commands without keys"))
      (help-insert-keys! (map (lambda (c) (list c "M-x")) rest)))))

;; *Help* を空にし、fill で中身を入れてから見せる
(define (help-show! fill)
  (let ([out (get-buffer-create help-buffer-name)])
    (with-current-buffer out
      (begin
        (buffer-disable-undo! out)
        (set-buffer-read-only! out #f)
        (clear-faces!)
        (delete-region! (point-min) (point-max))
        (goto-char! 0)
        (fill)
        (goto-char! 0)
        (set-buffer-read-only! out #t)
        (set-buffer-modified! out #f)
        (set-buffer-mode! out 'help-mode)))
    (pop-to-buffer! out)))

;; 関数 name を説明する
(define (help-describe-function name)
  (let ([doc (or (function-documentation name) (user-error (tr "No documentation for {name}" 'name name)))])
    (help-show! (lambda ()
                  (help-insert-heading! name)
                  (insert! (string-append "\n" doc "\n"))))))

;; バッファ b のモードを説明する
(define (help-describe-mode b)
  (let* ([mode (buffer-mode b)]
         [label (buffer-mode-name b)]
         [lang (buffer-language b)]
         [minors (minor-modes b)]
         ;; 効いているキーだけ
         [bindings (filter (lambda (r) (list-ref r 3)) (key-bindings b))]
         [contexts (filter (lambda (c) (not (member c minors))) (help-contexts bindings))])
    (help-show!
      (lambda ()
        (help-insert-heading! (help-title label mode))
        (help-insert-about! mode)
        (when lang (insert! (string-append (tr "Language of this buffer: {language}" 'language lang) "\n")))
        (when (and mode (mode-info mode 'parent))
          (insert! (string-append (tr "Parent mode: {mode}" 'mode (mode-info mode 'parent)) "\n")))
        (help-insert-options! mode)
        (if (null? contexts)
            (insert! (string-append (tr "This mode has no keys of its own.") "\n"))
            (for-each (lambda (c) (help-insert-context! c bindings)) contexts))
        ;; 重ねているモード（キーを先に引く順）
        (for-each (lambda (m)
                    (insert! "\n")
                    (help-insert-heading! (tr "Minor mode: {mode}" 'mode (help-title (mode-info m 'label) m)))
                    (help-insert-about! m)
                    (help-insert-options! m)
                    (help-insert-context! m bindings))
                  minors)
        (insert! (string-append "\n" (tr "C-h b lists all the keys, including the global ones.") "\n"))))))

;;;###autoload
(define-command! "describe-mode" "Describe the current mode and list its keys and commands"
  (lambda () (help-describe-mode (current-buffer))))

;;;###autoload
(define-command! "describe-function" "Describe a Scheme function you can use in init.scm and extensions"
  (lambda ()
    (let ([at (function-at-point)])
      (completing-read (if at (tr "Describe function (default {name}): " 'name at) (tr "Describe function: "))
                       (map (lambda (r) (cons (car r) (cadr r))) (function-names))
                       help-describe-function
                       (cons 'default (or at ""))
                       '(history . "function")))))

(define-mode help-mode "Help"
  (parent special-mode)
  (doc "A buffer to read help in."))
