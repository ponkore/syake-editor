;;; syake/help — いまのモードの説明（emacs の describe-mode に当たるもの）
;;;
;;; C-h m（M-x describe-mode）で *Help* に、いまのバッファのモードの説明、対象のファイルと言語、キーとコマンドを
;;; 出す。中身は、define-mode に書いたもの（doc、files、language、grammar、keys、cmd）から作る。define-mode を
;;; 使っていないモード（組み込みの差分や CSV など）では、キーとコマンドだけを出す。

(provide help-describe-mode)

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
                                        (or (command-doc (car r)) "（コマンドが無い）") "\n")))
              rows)))

(define (help-insert-list! title xs)
  (unless (null? xs) (insert! (string-append title ": " (help-join xs "、") "\n"))))

;; バッファで効くキーの、表の名前（全体のキーを除く。先に引く順）
(define (help-contexts bindings)
  (let loop ([bs bindings] [acc '()])
    (cond [(null? bs) (reverse acc)]
          [(or (equal? (list-ref (car bs) 2) "global") (member (list-ref (car bs) 2) acc)) (loop (cdr bs) acc)]
          [else (loop (cdr bs) (cons (list-ref (car bs) 2) acc))])))

;; バッファ b のモードを説明する
(define (help-describe-mode b)
  (let* ([mode (buffer-mode b)]
         [label (buffer-mode-name b)]
         [lang (buffer-language b)]
         [info (lambda (what) (and mode (mode-info mode what)))]
         ;; 効いているキーだけ
         [bindings (filter (lambda (r) (list-ref r 3)) (key-bindings b))]
         [contexts (help-contexts bindings)]
         [out (get-buffer-create help-buffer-name)])
    (with-current-buffer out
      (begin
        (buffer-disable-undo! out)
        (set-buffer-read-only! out #f)
        (clear-faces!)
        (delete-region! (point-min) (point-max))
        (goto-char! 0)
        (help-insert-heading! (if mode (string-append label "（" mode "）") label))
        (when (info 'doc) (insert! (string-append (info 'doc) "\n")))
        (insert! "\n")
        (help-insert-list! "対象のファイル" (or (info 'files) '()))
        (help-insert-list! "対象の言語" (or (info 'languages) '()))
        (when lang (insert! (string-append "このバッファの言語: " lang "\n")))
        (when (null? contexts) (insert! "このモードだけのキーは無い。\n"))
        (for-each
         (lambda (c)
           (let* ([rows (filter (lambda (r) (equal? (list-ref r 2) c)) bindings)]
                  ;; define-mode で作ったモードは、書いた順に並べる
                  [own (or (and (equal? c mode) (info 'keys)) '())]
                  [shown (map car rows)])
             (insert! "\n")
             (help-insert-heading! (string-append "キー（" c "）"))
             (help-insert-keys!
              (help-by-command (if (null? own) rows (filter (lambda (k) (member (car k) shown)) own))))))
         contexts)
        ;; キーの無いコマンド
        (let* ([keyed (map cadr (or (info 'keys) '()))]
               [rest (filter (lambda (c) (not (member c keyed))) (or (info 'commands) '()))])
          (unless (null? rest)
            (insert! "\n")
            (help-insert-heading! "キーの無いコマンド")
            (help-insert-keys! (map (lambda (c) (list c "M-x")) rest))))
        (insert! "\n全体のキーを含む一覧は C-h b で見られる。\n")
        (goto-char! 0)
        (set-buffer-read-only! out #t)
        (set-buffer-modified! out #f)
        (set-buffer-mode! out 'help-mode)))
    (pop-to-buffer! out)))

;;;###autoload
(define-command! "describe-mode" "いまのモードの説明と、キーとコマンドの一覧を出す"
  (lambda () (help-describe-mode (current-buffer))))

(define-mode help-mode "Help"
  (doc "説明を読むバッファ。")
  (keys ("q" "quit-window")
        ("n" "next-line") ("p" "previous-line")
        ("SPC" "scroll-up-command") ("DEL" "scroll-down-command")))
