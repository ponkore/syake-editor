;;; syake/multiple-cursors — いくつもの所を、同時に編集する
;;;
;;; カーソルの位置を持つことと、コマンドをカーソルごとに動かすことは Rust が受け持つ。どこにカーソルを足すかと
;;; キーは、このファイルで決めている。コマンドの名前は、emacs の multiple-cursors に合わせた。
;;;
;;;   M-n / M-p   次（前）の同じ文字列に、カーソルを足す。範囲を選んでいなければ、まずポイントの語を選ぶ
;;;   C-x m s     いまの所には残さずに、次を選ぶ
;;;   C-x m u     最後に足したカーソルを外す
;;;   C-x m a     同じ文字列のすべてに
;;;   C-x m l     リージョンの各行に 1 つずつ（ポイントと同じ桁に。短い行では行末に）
;;;   C-g         カーソルを 1 つに戻す（範囲を選んでいれば、まずそれを解く）
;;;
;;; 語から始めたときは、語全体が同じものだけを選ぶ。範囲を選んで始めたときは、語の途中のものも選ぶ。
;;;
;;; 文字を打つ、動く、消すなどの組み込みのコマンドは、カーソルごとに動く。拡張のコマンドは 1 回だけ動く。
;;; 自分で作ったコマンドをカーソルごとに動かすには、init.scm にこう書く:
;;;
;;;   (each-cursor-command! "my-command" #t)
;;;
;;; 足し方も作れる。たとえば、TODO の前のすべてに:
;;;
;;;   (define-command! "cursors-at-todo" "TODO の前のすべてにカーソルを置く"
;;;     (lambda ()
;;;       (let ([ms (buffer-matches "TODO" #t)])
;;;         (when (null? ms) (user-error "TODO は無い"))
;;;         (clear-cursors!)
;;;         (goto-char! (car (car ms)))
;;;         (for-each (lambda (m) (add-cursor! (car m))) (cdr ms)))))

;; 語から始めたときの、選んだ文字列（範囲を選んで始めたのなら #f）
(define mc-word #f)
;; 最後に足した向き（1 か -1）
(define mc-dir 1)

(define (mc-text) (buffer-substring (region-beginning) (region-end)))

;; 範囲 m（(始め 終わり)）を選ぶ。ポイントは、いまの範囲と同じ側に置く
(define (mc-select! m at-start)
  (set-mark! (if at-start (cadr m) (car m)))
  (goto-char! (if at-start (car m) (cadr m)))
  (activate-mark!))

;; 探す文字列と同じもの（(始め 終わり) のリスト）。範囲を選んでいなければ、ポイントの語を選んで #f を返す
(define (mc-matches)
  (if (region-active?)
      (let ([text (mc-text)])
        (when (equal? text "") (user-error (tr "The region is empty")))
        (unless (equal? text mc-word) (set! mc-word #f))
        (buffer-matches text (and mc-word #t)))
      (begin
        (when (> (cursor-count) 1) (user-error (tr "Select text first (C-g goes back to one cursor)")))
        (let* ([w (or (word-at-point) (user-error (tr "No word at point")))]
               [p (point)]
               [here (filter (lambda (m) (<= (car m) p (cadr m))) (buffer-matches w #t))])
          (set! mc-word w)
          (mc-select! (car here) #f)
          #f))))

;; 選んでいる範囲の、端の位置（主のカーソルも含めて、いちばん前の始めと、いちばん後ろの終わり）
(define (mc-first) (apply min (region-beginning) (mc-ends)))
(define (mc-last) (apply max (region-end) (mc-ends)))
(define (mc-ends)
  (apply append (map (lambda (c) (if (cadr c) (list (car c) (cadr c)) (list (car c)))) (cursors))))

;; 次（dir が 1）か前（-1）の同じ文字列を選ぶ。keep なら、いまの所にもカーソルを残す
(define (mc-next! dir keep)
  (let ([ms (mc-matches)])
    (when ms
      (let* ([at-start (= (point) (region-beginning))]
             [found (if (> dir 0)
                        (let ([end (mc-last)]) (filter (lambda (m) (>= (car m) end)) ms))
                        (let ([start (mc-first)]) (reverse (filter (lambda (m) (<= (cadr m) start)) ms))))])
        (when (null? found)
          (user-error (if (> dir 0) (tr "No more matches below") (tr "No more matches above"))))
        (set! mc-dir dir)
        (when keep (push-cursor!))
        (mc-select! (car found) at-start)
        (mc-report)))))

(define (mc-report) (message (tr "{n} cursors" 'n (cursor-count))))

;; 数引数の数だけ繰り返す
(define (mc-times f)
  (let loop ([k (abs (or (prefix-arg) 1))])
    (when (> k 0) (f) (loop (- k 1)))))

;;;###autoload
(define-command! "mc/mark-next-like-this" "Add a cursor at the next match of the region (without a region, select the word at point)"
  (lambda () (mc-times (lambda () (mc-next! 1 #t)))))

;;;###autoload
(define-command! "mc/mark-previous-like-this" "Add a cursor at the previous match of the region (without a region, select the word at point)"
  (lambda () (mc-times (lambda () (mc-next! -1 #t)))))

;;;###autoload
(define-command! "mc/skip-to-next-like-this" "Move the cursor added last to the next match (in the direction it was added)"
  (lambda () (mc-times (lambda () (mc-next! mc-dir #f)))))

;;;###autoload
(define-command! "mc/unmark-last" "Remove the cursor added last"
  (lambda ()
    (unless (pop-cursor!) (user-error (tr "There is only one cursor")))
    (mc-report)))

;;;###autoload
(define-command! "mc/mark-all-like-this" "Add a cursor at every match of the region (without a region, of the word at point)"
  (lambda ()
    (let* ([ms (or (mc-matches) (mc-matches))]
           [at-start (= (point) (region-beginning))]
           [here (region-beginning)])
      (clear-cursors!)
      (mc-add-all! (map (lambda (m) (if at-start m (reverse m)))
                        (filter (lambda (m) (not (= (car m) here))) ms)))
      (mc-report))))

;; カーソルをまとめて足す（(ポイント マーク) か (ポイント) のリスト）。多すぎれば、1 つに戻して知らせる
(define (mc-add-all! places)
  (with-handler (lambda (e) (clear-cursors!) (user-error (error-object-message e)))
    (for-each (lambda (p) (apply add-cursor! p)) places)))

;;;###autoload
(define-command! "mc/edit-lines" "Put a cursor on every line of the region (at the column of point)"
  (lambda ()
    (unless (region-active?) (user-error (tr "Select the lines first")))
    (let* ([col (if (rectangle-mark-active?) (or (goal-column) (current-column)) (current-column))]
           [from (line-number-at-pos (region-beginning))]
           [end (line-number-at-pos (region-end))]
           ;; 行の頭で終わっていれば、その行は含めない
           [to (if (and (> end from) (= (line-start end) (region-end)) (not (rectangle-mark-active?))) (- end 1) end)]
           [here (max from (min to (line-number-at-pos (point))))])
      (clear-cursors!)
      (deactivate-mark!)
      (goto-char! (pos-at-column here col))
      (mc-add-all! (map (lambda (l) (list (pos-at-column l col)))
                        (filter (lambda (l) (not (= l here))) (range from (+ to 1)))))
      (mc-report))))
