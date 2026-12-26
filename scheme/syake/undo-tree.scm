;;; syake/undo-tree — undo の履歴を木で見せて、どの時点の内容にも移る（C-x u）
;;;
;;; 履歴を持つことと、時点の間を移ることは Rust が受け持つ（undo-states、undo-goto!）。並べ方と色、キーは、
;;; このファイルで決めている。
;;;
;;; 新しいものが上で、1 行が 1 つの時点。戻ってから編集した所で、枝が分かれる。
;;;
;;;   n / p     1 つ古い（新しい）時点へ。元のバッファも、すぐその内容になる
;;;   f / b     枝が分かれていれば、隣の枝（の先）へ
;;;   l         最後に保存した時点へ
;;;   d         一覧を開いたときの内容との差分を見る
;;;   RET       ポイントの行の時点にして閉じる         q    いまの内容のまま閉じる
;;;   C-g       一覧を開いたときの内容に戻して閉じる   g    一覧を作り直す
;;;
;;; 並べる数は、init.scm で変えられる（古いものは、並べないだけで、残っている）:
;;;
;;;   (use-mode undo-tree-mode (option limit 3000))

(define ut-buffer-name "*undo-tree*")

;; 元のバッファ、一覧を開いたときの時点、いまの時点（一覧を作った後に、ほかで編集していないかを確かめる）
(define ut-source #f)
(define ut-origin #f)
(define ut-current #f)
;; 時点のハッシュのリスト（古い順）と、番号 → 時点のハッシュ
(define ut-list '())
(define ut-states (hash))
;; 並べた時点の番号（上から）、番号 → 行、番号 → 木の絵（印の前と後ろ）
(define ut-ids (vector))
(define ut-lines (hash))
(define ut-graphs (hash))

(define (ut-ref id key) (hash-ref (hash-ref ut-states id) key))
(define (ut-parent id) (ut-ref id 'parent))
;; 子の番号（古い順）
(define (ut-children id)
  (map (lambda (s) (hash-ref s 'id)) (filter (lambda (s) (equal? (hash-ref s 'parent) id)) ut-list)))

;; ---------------------------------------------------------------------------
;; 木の絵
;; ---------------------------------------------------------------------------

;; 列は、次に出るのを待っている時点の番号（空いていれば #f）のリスト。

;; 罫線の幅（幅が曖昧な文字を 2 桁にする設定なら 2）に合わせた空白
(define ut-blank " ")

(define (ut-index-of x ls)
  (let loop ([ls ls] [i 0])
    (cond [(null? ls) #f] [(equal? (car ls) x) i] [else (loop (cdr ls) (+ i 1))])))

(define (ut-set ls i x)
  (if (= i 0) (cons x (if (null? ls) '() (cdr ls))) (cons (car ls) (ut-set (cdr ls) (- i 1) x))))

;; 後ろの空いた列を除く
(define (ut-trim ls)
  (let loop ([r (reverse ls)]) (if (and (pair? r) (not (car r))) (loop (cdr r)) (reverse r))))

(define (ut-bars lanes)
  (apply string-append (map (lambda (x) (string-append (if x "│" ut-blank) " ")) lanes)))

;; 時点 id を待つ列が 2 つ以上あれば、まとめる行（├─┴─╯）
(define (ut-join-row lanes id)
  (let* ([first (ut-index-of id lanes)]
         [last (- (length lanes) 1 (ut-index-of id (reverse lanes)))])
    (let loop ([ls lanes] [i 0] [acc ""])
      (if (null? ls)
          acc
          (let ([here (equal? (car ls) id)] [bar (car ls)])
            (loop (cdr ls)
                  (+ i 1)
                  (string-append
                   acc
                   (cond [(= i first) "├"]
                         [(= i last) "╯"]
                         [(and (> i first) (< i last)) (cond [here "┴"] [bar "┼"] [else "─"])]
                         [bar "│"]
                         [else ut-blank])
                   (if (and (>= i first) (< i last)) "─" " "))))))))

;; ---------------------------------------------------------------------------
;; 描く
;; ---------------------------------------------------------------------------

(define (ut-clip s)
  (if (> (string-length s) 40) (string-append (substring s 0 40) "…") s))

;; 加えた（消した）文字のあらまし
(define (ut-text sign head n)
  (string-append sign " "
                 (if (= n 1) "" (tr "{n} lines" 'n n))
                 (if (or (= n 1) (equal? head "")) "" " ")
                 (cond [(not (equal? head "")) (string-append "\"" (ut-clip head) "\"")]
                       [(= n 1) (tr "(space or newline)")]
                       [else ""])))

;; 時点の行（insert-styled! に渡す形）
(define (ut-pieces id)
  (let* ([s (hash-ref ut-states id)]
         [here (equal? id ut-current)]
         [graph (hash-ref ut-graphs id)]
         [added (hash-ref s 'added-lines)]
         [removed (hash-ref s 'removed-lines)]
         [label (or (hash-ref s 'time) (tr "The beginning"))])
    (append
     (list (list (car graph) 'dim)
           (if here (list "●" 'heading) "○")
           (list (cdr graph) 'dim)
           " "
           (if here (list label 'heading) label))
     (if (> removed 0) (list "  " (list (ut-text "-" (hash-ref s 'removed) removed) 'removed)) '())
     (if (> added 0) (list "  " (list (ut-text "+" (hash-ref s 'added) added) 'added)) '())
     (if (> (hash-ref s 'places) 1) (list (tr " ({n} places)" 'n (hash-ref s 'places))) '())
     (if (hash-ref s 'saved) (list "  " (list (tr "[saved]") 'keyword)) '())
     (if here (list "  " (list (tr "← now") 'heading)) '())
     (list "\n"))))

;; 並べる時点（新しい順）。多ければ、新しいものだけ（いまの時点の少し後ろまでは、いつも並べる）
(define (ut-shown states)
  (let ([limit (option-ref 'undo-tree-mode 'limit)])
    (let loop ([ls (reverse states)] [n 0] [after #f] [acc '()])
      (cond
        [(or (null? ls) (and (>= n limit) after (>= after 100))) (reverse acc)]
        [else
         (loop (cdr ls)
               (+ n 1)
               (cond [after (+ after 1)] [(equal? (hash-ref (car ls) 'id) ut-current) 0] [else #f])
               (cons (hash-ref (car ls) 'id) acc))]))))

(define (ut-title-lines omitted)
  (append
   (list (tr "Undo history of {name}" 'name (buffer-name ut-source))
         (tr "n / p: older / newer  f / b: other branch  l: last saved  d: diff")
         (tr "RET: use this line  q: close  C-g: put it back and close"))
   (if (> omitted 0) (list (tr "{n} older states are not listed" 'n omitted)) '())))

;; 番号 → 時点のハッシュ。ハッシュを 1 つずつ別の関数で育てる（ほかの変数と一緒に育てると、足すたびに全体を写して、
;; 多いときに遅い）
(define (ut-index states)
  (let loop ([ls states] [acc (hash)])
    (if (null? ls) acc (loop (cdr ls) (hash-insert acc (hash-ref (car ls) 'id) (car ls))))))

;; 一覧を作り直して、いまの時点の行にポイントを置く
(define (ut-fill! b)
  (let ([states (undo-states ut-source)])
    (set! ut-current (undo-current ut-source))
    (set! ut-blank (make-string (buffer-setting b "display.ambiguous_width") #\space))
    (set! ut-list states)
    (set! ut-states (ut-index states))
    (let* ([ids (ut-shown states)]
           [title (ut-title-lines (- (length states) (length ids)))])
      (set! ut-ids (list->vector ids))
      (let loop ([ids ids]
                 [lanes '()]
                 [line (+ (length title) 1)]
                 [lines (hash)]
                 [graphs (hash)]
                 ;; 描くもの（逆の順）: 番号か、枝をまとめる行の文字列
                 [rows '()])
        (if (null? ids)
            (begin
              (set! ut-lines lines)
              (set! ut-graphs graphs)
              (ut-write! b title (reverse rows)))
            (let* ([id (car ids)]
                   [waiting (length (filter (lambda (x) (equal? x id)) lanes))]
                   [join (and (> waiting 1) (ut-join-row lanes id))]
                   ;; まとめた後の列（待っていなければ、空いた列か、いちばん右）
                   [col (or (ut-index-of id lanes) (ut-index-of #f lanes) (length lanes))]
                   [rest (map (lambda (x) (if (equal? x id) #f x)) lanes)]
                   [now (ut-trim (ut-set rest col id))]
                   [line (if join (+ line 1) line)])
              (loop (cdr ids)
                    (ut-trim (ut-set now col (hash-ref (hash-ref ut-states id) 'parent)))
                    (+ line 1)
                    (hash-insert lines id line)
                    (hash-insert graphs id
                                 (cons (ut-bars (take now col))
                                       (let ([after (drop now (+ col 1))])
                                         (if (null? after) "" (string-append " " (trim-end (ut-bars after)))))))
                    (if join (cons id (cons join rows)) (cons id rows)))))))))

(define (ut-write! b title rows)
  (with-current-buffer b
    (set-buffer-read-only! b #f)
    (delete-region! (point-min) (point-max))
    (clear-faces!)
    (goto-char! 0)
    (insert-styled!
     (append (list (list (car title) 'heading) "\n")
             (map (lambda (l) (list (string-append l "\n") 'comment)) (cdr title))
             (apply append
                    (map (lambda (r) (if (string? r) (list (list (string-append (trim-end r) "\n") 'dim)) (ut-pieces r)))
                         rows))))
    (set-buffer-read-only! b #t)
    (set-buffer-modified! b #f))
  (ut-show-line! b))

;; 一覧を出しているウィンドウのポイントを、いまの時点の行の頭に置く
(define (ut-show-line! b)
  (let ([pos (with-current-buffer b (line-start (hash-ref ut-lines ut-current)))])
    (for-each (lambda (w) (when (equal? (window-buffer w) b) (set-window-point! w pos))) (window-list))
    (when (equal? (current-buffer) b) (goto-char! pos))))

;; 時点 id の行だけを描き直す（並べていなければ何もしない）
(define (ut-redraw! b id)
  (let ([line (hash-try-get ut-lines id)])
    (when line
      (with-current-buffer b
        (let ([s (line-start line)])
          (set-buffer-read-only! b #f)
          (remove-faces! s (line-start (+ line 1)))
          (delete-region! s (line-start (+ line 1)))
          (goto-char! s)
          (insert-styled! (ut-pieces id))
          (set-buffer-read-only! b #t)
          (set-buffer-modified! b #f))))))

;; ---------------------------------------------------------------------------
;; 移る
;; ---------------------------------------------------------------------------

;; 一覧の中で動かしているかを確かめる。ほかで編集していれば、一覧を作り直す
(define (ut-check!)
  (unless (equal? (buffer-name (current-buffer)) ut-buffer-name) (user-error (tr "Not an undo history")))
  (unless ut-source (user-error (tr "The extensions were reloaded, so the history no longer works (open it again)")))
  (unless (buffer-live? ut-source) (user-error (tr "The original buffer was killed")))
  (unless (equal? ut-current (undo-current ut-source)) (ut-fill! (current-buffer))))

;; 元のバッファがどこにも出ていなければ、ほかのウィンドウに出す（選ぶウィンドウは変えない）
(define (ut-show-source!)
  (unless (get-buffer-window ut-source)
    (let ([here (selected-window)])
      (pop-to-other-window!)
      (unless (equal? (selected-window) here)
        (switch-to-buffer! ut-source)
        (select-window! here)))))

;; 時点 id の内容にして、一覧の印を移す
(define (ut-goto! id)
  (let ([b (current-buffer)] [old ut-current])
    (ut-show-source!)
    (undo-goto! ut-source id)
    (set! ut-current id)
    (if (hash-contains? ut-lines id)
        (begin
          (ut-redraw! b old)
          (ut-redraw! b id)
          (ut-show-line! b))
        (ut-fill! b))))

;; 古い方（step が 'parent）か新しい方へ、n 個移る。1 つも移れなければ知らせる
(define (ut-move! n older)
  (ut-check!)
  (let loop ([k (abs n)] [id ut-current])
    (let ([to (and (> k 0) (if (equal? older (> n 0)) (ut-parent id) (undo-next ut-source id)))])
      (cond [to (loop (- k 1) to)]
            [(equal? id ut-current)
             (user-error (if (equal? older (> n 0)) (tr "No older state") (tr "No newer state")))]
            [else (ut-goto! id)]))))

;; 隣の枝（step が 1 なら新しい方、-1 なら古い方。端まで行ったら、反対の端から）の先へ。分かれ目にいるときは、
;; redo で進む枝の隣へ
(define (ut-branch! step)
  (ut-check!)
  (let loop ([id (if (> (length (ut-children ut-current)) 1) (undo-next ut-source ut-current) ut-current)])
    (let* ([p (ut-parent id)] [ls (if p (ut-children p) '())])
      (cond
        [(not p) (user-error (tr "No other branches here"))]
        [(null? (cdr ls)) (loop p)]
        [else
         (let ([i (+ (ut-index-of id ls) step)] [n (length ls)])
           (ut-goto! (ut-tip (list-ref ls (cond [(< i 0) (- n 1)] [(>= i n) 0] [else i])))))]))))

;; 枝の先（redo で進める所まで）
(define (ut-tip id)
  (let ([next (undo-next ut-source id)]) (if next (ut-tip next) id)))

;; ポイントの行の時点（無ければ #f）
(define (ut-at-point)
  (let ([line (line-number-at-pos (point))])
    (let loop ([ids (vector->list ut-ids)])
      (cond [(null? ids) #f]
            [(= (hash-ref ut-lines (car ids)) line) (car ids)]
            [else (loop (cdr ids))]))))

;; 一覧を閉じて、元のバッファへ
(define (ut-close!)
  (run-command "quit-window")
  (when (and ut-source (buffer-live? ut-source))
    (let ([w (get-buffer-window ut-source)])
      (if w (select-window! w) (switch-to-buffer! ut-source)))))

;; ---------------------------------------------------------------------------
;; モードとコマンド
;; ---------------------------------------------------------------------------

(define-mode undo-tree-mode "Undo-Tree"
  (parent special-mode)
  (doc "The undo history of a buffer (C-x u). Moving in the list changes the buffer to that state at once.")
  (option limit 1000 "Number of states to list (older ones are kept, but not listed)")
  (hook (lambda (b) (set-buffer-setting! b "editor.truncate_lines" #t)))
  (cmd undo-tree-older "n" "Change the buffer to the state one step older" (ut-move! (or (prefix-arg) 1) #t))
  (cmd undo-tree-newer "p" "Change the buffer to the state one step newer (on the branch last used)"
    (ut-move! (or (prefix-arg) 1) #f))
  (cmd undo-tree-next-branch "f" "Change the buffer to the end of the next branch" (ut-branch! 1))
  (cmd undo-tree-previous-branch "b" "Change the buffer to the end of the previous branch" (ut-branch! -1))
  (cmd undo-tree-saved "l" "Change the buffer to the state that was last saved"
    (ut-check!)
    ;; 一覧を作った後に、保存しているかもしれない
    (ut-fill! (current-buffer))
    (let ([saved (filter (lambda (s) (hash-ref s 'saved)) ut-list)])
      (when (null? saved) (user-error (tr "The saved state is not in the history")))
      (ut-goto! (hash-ref (car saved) 'id))))
  (cmd undo-tree-diff "d" "Show the changes since the undo history was opened"
    (ut-check!)
    (when (equal? ut-origin ut-current) (user-error (tr "No changes since the history was opened")))
    (ut-show-source!)
    (let ([w (get-buffer-window ut-source)])
      (unless w (user-error (tr "The window is too small to show it")))
      (select-window! w)
      (undo-diff! ut-source ut-origin)))
  (cmd undo-tree-accept "RET" "Change the buffer to the state on this line and close the history"
    (ut-check!)
    (let ([id (ut-at-point)])
      (when (and id (not (equal? id ut-current))) (ut-goto! id))
      (ut-close!)))
  (cmd undo-tree-quit "q" "Close the undo history, and keep the buffer as it is now" (ut-close!))
  (cmd undo-tree-abort "C-g" "Close the undo history, and put the buffer back to what it was when the history was opened"
    (ut-check!)
    (undo-goto! ut-source ut-origin)
    (ut-close!)
    (message (tr "Put back to what it was when the history was opened")))
  (cmd undo-tree-refresh "g" "List the undo history again" (ut-check!) (ut-fill! (current-buffer))))

;;;###autoload
(define-command! "undo-tree" "Show the undo history of this buffer as a tree, to go back to any state (also after editing what was undone)"
  (lambda ()
    (let ([b (current-buffer)])
      (if (equal? (buffer-name b) ut-buffer-name)
          (begin (ut-check!) (ut-fill! b))
          (begin
            (when (null? (cdr (undo-states b)))
              (user-error (tr "{name} has no undo history" 'name (buffer-name b))))
            (set! ut-source b)
            (set! ut-origin (undo-current b))
            (let ([tree (get-buffer-create ut-buffer-name)])
              (buffer-disable-undo! tree)
              (set-buffer-mode! tree 'undo-tree-mode)
              (let ([w (get-buffer-window tree)])
                (if w (select-window! w) (pop-to-other-window!)))
              (switch-to-buffer! tree)
              (ut-fill! tree)))))))
