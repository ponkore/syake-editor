;;; syake/changes — 変更の塊を元に戻す（C-x v n と、差分の画面の u）
;;;
;;; 差分を作ることと、安全に戻すこと（途中で変わったバッファや、読み取り専用のものは戻さない）は Rust が受け持つ
;;; （buffer-changes、diff-line-changes、change-revert!）。どの塊を戻すかは、このファイルで決めている。
;;;
;;;   C-x v n   （ファイルの中で）ポイントの行の変更か、リージョンにかかる変更のすべてを戻す。戻す先は、C-c C-d で
;;;             差分を重ねていればその相手、ほかは HEAD
;;;   u         （差分の画面で）この行の変更を戻す。@@ の行では、その下のすべて。戻す先は、その差分の相手
;;;
;;; どちらもバッファを変えるだけで、保存しない。1 回の C-/ で取り消せるので、尋ねない。
;;;
;;; init.scm から、たとえばファイルのすべての変更を HEAD に戻すコマンドを作れる:
;;;
;;;   (define-command! "revert-to-head" "すべての変更を HEAD に戻す"
;;;     (lambda () (change-revert! (buffer-changes (current-buffer) 'head))))

(provide changes-in-lines)

;; 行 from から to（1 から。両端を含む）にかかる変更
(define (changes-in-lines changes from to)
  (filter (lambda (c) (and (<= (change-first-line c) to) (>= (change-last-line c) from))) changes))

;; リージョンの行（行の先頭で終わっていれば、その行は含めない）。選んでいなければ、ポイントの行
(define (ch-lines)
  (if (region-active?)
      (let* ([s (min (mark) (point))]
             [t (max (mark) (point))]
             [last (line-number-at-pos t)])
        (cons (line-number-at-pos s)
              (if (and (< s t) (= (line-start last) t)) (- last 1) last)))
      (let ([l (line-number-at-pos (point))]) (cons l l))))

;;;###autoload
(define-command! "diff-hl-revert-hunk" "Undo the change on this line, or all the changes in the region (back to HEAD, or to what C-c C-d compares with)"
  (lambda ()
    (let* ([b (current-buffer)]
           [base (or (diff-overlay-base b) 'head)]
           [lines (ch-lines)]
           [cs (changes-in-lines (buffer-changes b base) (car lines) (cdr lines))])
      (when (null? cs)
        (user-error (if (region-active?) (tr "No changes in the region") (tr "Not on a changed line"))))
      (let ([start (change-start (car cs))])
        (change-revert! cs)
        (deactivate-mark!)
        (goto-char! start))
      (message (if (equal? base 'head)
                   (tr "Undid {n} changes, back to HEAD (not saved; C-/ brings them back)" 'n (length cs))
                   (tr "Undid {n} changes, back to when it was last viewed (not saved; C-/ brings them back)"
                       'n (length cs)))))))

;;;###autoload
(define-command! "diff-revert-hunk" "Undo the change on this line of the diff (on a @@ line, all the changes below it)"
  (lambda ()
    (let* ([b (current-buffer)]
           [line (line-number-at-pos (point))]
           [cs (diff-line-changes b line)])
      (when (null? cs) (user-error (tr "Not on a line of a change (n and p move between changes)")))
      (change-revert! cs)
      (run-command "revert-buffer")
      (ch-goto-near! b line)
      (message (tr "Undid {n} changes (not saved; C-/ in the file brings them back)" 'n (length cs))))))

;; 差分の画面で、行 line から後ろの最初の変更へ（無ければ、前の最後の変更へ）移る
(define (ch-goto-near! b line)
  (let* ([last (line-count)]
         [next (ch-scan b line 1 last)]
         [to (or next (ch-scan b (min line last) -1 last))])
    (when to (goto-char! (line-start to)))))

(define (ch-scan b line step last)
  (cond [(or (< line 1) (> line last)) #f]
        [(diff-change-line? b line) line]
        [else (ch-scan b (+ line step) step last)]))
