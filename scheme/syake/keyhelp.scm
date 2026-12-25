;;; syake/keyhelp — キーバインドの一覧（emacs の describe-bindings に当たるもの）
;;;
;;; C-h b（M-x describe-bindings、M-x describe-binding）で *Key Bindings* に、いまのバッファで効くキーを
;;; 1 枚の表で出す。C-u を付けると、全体のキー（global）を除く。
;;;
;;;   Key | Command | Context | State
;;;
;;;   Context  そのキーを決めている表の名前。拡張のモード（calendar-mode など）、組み込みのモード（diff-mode など）、
;;;            全体（global）。先に引く表から順に並ぶ
;;;   State    shadowed なら、先に引く表に隠されて効かないキー（薄く出す）
;;;
;;; キー:
;;;
;;;   / C-s     絞り込む。1 文字打つたびに表が減る。TAB で対象の列を変える
;;;             （All → Key → Command → Context → State）。C-g で元に戻す
;;;   TAB       絞り込みの対象の列を変える          DEL   絞り込みをやめる
;;;   RET       この行のコマンドの説明を出す        w     この行のキーを kill ring に入れる
;;;   t         隠されたキーを出すかを切り替える    L     全体のキーを除くかを切り替える
;;;   S         ポイントのある列で並べ替える（もう一度で逆順、さらにもう一度で元の順）
;;;   n / p     次の行、前の行                      g     元のバッファから作り直す
;;;   q         閉じる
;;;
;;; 絞り込みの文字列は、打ったとおりに探す（空白で区切らないので、"C-x r" は C-x r で始まるキーなどに合う）。
;;; 先頭の ^ と末尾の $ だけが、始まりと終わりを表す。大文字を打ったときだけ、大文字と小文字を区別する。

(provide keyhelp-show)

(define kh-buffer-name "*Key Bindings*")
(define kh-fields '(all key command context state))

;; どのバッファのキーか、集めた全部の行（(キー コマンド Context 効いているか) のリスト）
(define kh-source #f)
(define kh-all '())
;; 絞り込みの文字列と対象の列、隠されたキーも出すか、全体のキーを除くか
(define kh-query "")
(define kh-field 'all)
(define kh-shadowed #t)
(define kh-local-only #f)
;; 並べ替える列（#f なら集めた順）と、逆順か
(define kh-sort #f)
(define kh-sort-reverse #f)
;; 表の行（2 行目から） → 行の中身、列の幅（key command context）
(define kh-lines (hash))
(define kh-widths '(8 12 10))
;; 絞り込みを始めたときの文字列と列（C-g で戻す）
(define kh-saved #f)

;; ---------------------------------------------------------------------------
;; 文字列
;; ---------------------------------------------------------------------------

(define (kh-spaces n) (if (> n 0) (make-string n #\space) ""))

;; 幅 w に切り詰める（全角は 2 桁と数える）
(define (kh-truncate s w)
  (if (<= (string-width s) w)
      s
      (let loop ([cs (string->list s)] [acc '()] [used 0])
        (let ([cw (if (null? cs) 0 (string-width (string (car cs))))])
          (if (or (null? cs) (> (+ used cw) (- w 1)))
              (string-append (list->string (reverse acc)) "…")
              (loop (cdr cs) (cons (car cs) acc) (+ used cw)))))))

;; 後ろを空白で埋めて幅 w に
(define (kh-pad s w) (string-append s (kh-spaces (- w (string-width s)))))

;; ---------------------------------------------------------------------------
;; 行と絞り込み
;; ---------------------------------------------------------------------------

(define (kh-active? row) (list-ref row 3))
(define (kh-state row) (if (kh-active? row) "" "shadowed"))

(define (kh-value row field)
  (cond [(equal? field 'key) (car row)]
        [(equal? field 'command) (cadr row)]
        [(equal? field 'context) (list-ref row 2)]
        [(equal? field 'state) (kh-state row)]
        ;; all は 4 つの列をつないだものに当てる（"shadowed" で、隠されたキーだけを引ける）
        [else (string-append (car row) " " (cadr row) " " (list-ref row 2) " " (kh-state row))]))

(define (kh-label field)
  (cond [(equal? field 'key) "Key"]
        [(equal? field 'command) "Command"]
        [(equal? field 'context) "Context"]
        [(equal? field 'state) "State"]
        [else "All"]))

(define (kh-next-field field)
  (let loop ([fs kh-fields])
    (cond [(null? fs) 'all]
          [(equal? (car fs) field) (if (null? (cdr fs)) (car kh-fields) (cadr fs))]
          [else (loop (cdr fs))])))

;; 絞り込みの文字列から、行に合うかを調べる関数を作る
(define (kh-matcher query field)
  (let* ([n (string-length query)]
         [head (starts-with? query "^")]
         [tail (and (> n 1) (ends-with? query "$"))]
         [body (substring query (if head 1 0) (if tail (- n 1) n))]
         [fold (equal? query (string-downcase query))])
    (lambda (row)
      (let* ([v (kh-value row field)] [v (if fold (string-downcase v) v)])
        (cond [(and head tail) (equal? v body)]
              [head (starts-with? v body)]
              [tail (ends-with? v body)]
              [else (string-contains? v body)])))))

;; 2 つの並んだリストを合わせる（同じなら a が先）
(define (kh-merge less? a b)
  (let loop ([a a] [b b] [acc '()])
    (cond [(null? a) (append (reverse acc) b)]
          [(null? b) (append (reverse acc) a)]
          [(less? (car b) (car a)) (loop a (cdr b) (cons (car b) acc))]
          [else (loop (cdr a) b (cons (car a) acc))])))

(define (kh-sort-list less? xs)
  (let ([n (length xs)])
    (if (< n 2)
        xs
        (let ([h (quotient n 2)])
          (kh-merge less? (kh-sort-list less? (take xs h)) (kh-sort-list less? (drop xs h)))))))

;; いま見せる行
(define (kh-rows)
  (let* ([match? (kh-matcher kh-query kh-field)]
         [rows (filter (lambda (r) (and (or kh-shadowed (kh-active? r)) (match? r))) kh-all)])
    (if kh-sort
        (let ([sorted (kh-sort-list (lambda (a b) (string<? (kh-value a kh-sort) (kh-value b kh-sort))) rows)])
          (if kh-sort-reverse (reverse sorted) sorted))
        rows)))

;; ---------------------------------------------------------------------------
;; 集める、描く
;; ---------------------------------------------------------------------------

(define (kh-collect!)
  (when (and kh-source (buffer-live? kh-source))
    (set! kh-all
          (filter (lambda (r) (not (and kh-local-only (equal? (list-ref r 2) "global"))))
                  (key-bindings kh-source)))))

;; 列に要る幅（lo から hi まで）
(define (kh-column-width field lo hi)
  (let loop ([rs kh-all] [w lo])
    (if (null? rs)
        (min w hi)
        (loop (cdr rs) (max w (string-width (kh-value (car rs) field)))))))

;; 列の幅は、絞り込む前のすべての行から決める（絞り込むたびに列が動かないように）
(define (kh-measure!)
  (let* ([k (kh-column-width 'key 8 24)]
         [x (kh-column-width 'context 10 26)]
         ;; 列の間の空白、State の 8 桁、折り返しの印の 1 桁
         [avail (max 16 (- (window-width (selected-window)) k x 8 6 1))])
    (set! kh-widths (list k (kh-column-width 'command 12 avail) x))))

;; 見出し（並べ替えている列には印）
(define (kh-heading field w)
  (kh-pad (string-append (kh-label field)
                         (if (equal? kh-sort field) (if kh-sort-reverse " ^" " v") ""))
          w))

;; 描き直す。ポイントは `line` 行目に置く（1 行目は見出し）
(define (kh-draw! line)
  (let* ([b (get-buffer kh-buffer-name)]
         [rows (kh-rows)]
         [kw (car kh-widths)] [cw (cadr kh-widths)] [xw (list-ref kh-widths 2)])
    (with-current-buffer b
      (begin
        (set-buffer-read-only! b #f)
        (clear-faces!)
        (delete-region! (point-min) (point-max))
        (goto-char! 0)
        (insert! (string-append (kh-heading 'key kw) "  " (kh-heading 'command cw) "  "
                                (kh-heading 'context xw) "  " (kh-heading 'state 0) "\n"))
        (put-face! 0 (- (point) 1) 'heading)
        (set! kh-lines (hash))
        (let loop ([rs rows] [n 2])
          (unless (null? rs)
            (let* ([r (car rs)]
                   [key (kh-truncate (car r) kw)]
                   [context (kh-truncate (list-ref r 2) xw)]
                   [rest (string-append (kh-spaces (- kw (string-width key))) "  "
                                        (kh-pad (kh-truncate (cadr r) cw) cw) "  ")]
                   [s (point)])
              ;; 位置はバイトで数えるので、文字の数を足さずに、入れた後のポイントを使う
              (if (kh-active? r)
                  (begin
                    (insert! key)
                    (put-face! s (point) 'keyword)
                    (insert! rest)
                    (let ([c (point)])
                      (insert! context)
                      (put-face! c (point) 'type)))
                  (begin
                    (insert! (string-append key rest (kh-pad context xw) "  shadowed"))
                    (put-face! s (point) 'dim)))
              (insert! "\n")
              (set! kh-lines (hash-insert kh-lines n r))
              (loop (cdr rs) (+ n 1)))))
        (set-buffer-read-only! b #t)
        (set-buffer-modified! b #f)
        (set-buffer-mode-line-name! b (kh-mode-line-name (length rows)))
        (goto-char! (line-start (max 1 (min line (line-count)))))))))

(define (kh-mode-line-name n)
  (string-append "KeyHelp:" (kh-label kh-field)
                 (if (equal? kh-query "")
                     ""
                     (string-append " [" kh-query " " (number->string n) "/" (number->string (length kh-all)) "]"))
                 (if kh-local-only " [local]" "")))

;; ---------------------------------------------------------------------------
;; 開く
;; ---------------------------------------------------------------------------

(define (keyhelp-show local-only)
  (let ([src (current-buffer)] [b (get-buffer-create kh-buffer-name)])
    (set! kh-source src)
    (set! kh-local-only local-only)
    (set! kh-shadowed #t)
    (set! kh-query "")
    (set! kh-field 'all)
    (set! kh-sort #f)
    (set! kh-sort-reverse #f)
    (buffer-disable-undo! b)
    (set-buffer-mode! b 'keyhelp-mode)
    (kh-collect!)
    (pop-to-buffer! b)
    ;; 列の幅は、出したウィンドウの幅で決める
    (kh-measure!)
    (kh-draw! 2)))

;;;###autoload
(define-command! "describe-bindings" "List the keys that work in this buffer (/ to filter; C-u leaves out the global keys)"
  (lambda () (keyhelp-show (and (prefix-arg) #t))))

;;;###autoload
(define-command! "describe-binding" "Same as describe-bindings"
  (lambda () (keyhelp-show (and (prefix-arg) #t))))

;; ---------------------------------------------------------------------------
;; コマンド
;; ---------------------------------------------------------------------------

(define (kh-current-line) (line-number-at-pos (point)))

(define (kh-check!)
  (unless (equal? (buffer-name (current-buffer)) kh-buffer-name)
    (error (tr "Available only in the list of key bindings (C-h b)"))))

;; ポイントの行の中身。無ければ知らせて #f
(define (kh-row)
  (kh-check!)
  (let ([r (hash-try-get kh-lines (kh-current-line))])
    (unless r (message (tr "Not on the line of a key")))
    r))

;; ポイントのある列（列の後ろの空白は、その列）
(define (kh-field-at-point)
  (let* ([c (current-column)]
         [k (+ (car kh-widths) 2)]
         [m (+ k (cadr kh-widths) 2)]
         [x (+ m (list-ref kh-widths 2) 2)])
    (cond [(< c k) 'key] [(< c m) 'command] [(< c x) 'context] [else 'state])))

;; ---------------------------------------------------------------------------
;; 絞り込み
;; ---------------------------------------------------------------------------

(define (kh-ours? category) (and (equal? category "keyhelp") (get-buffer kh-buffer-name) #t))

(add-hook! 'minibuffer-change
  (lambda (category text)
    (when (kh-ours? category)
      (set! kh-query text)
      (kh-draw! 2))))

(add-hook! 'minibuffer-exit
  (lambda (category result)
    (when (and (kh-ours? category) kh-saved)
      ;; C-g なら、始める前の絞り込みに戻す
      (unless result
        (set! kh-query (car kh-saved))
        (set! kh-field (cadr kh-saved))
        (kh-draw! 2))
      (set! kh-saved #f))))

(define-mode keyhelp-filter-mode ""
  (doc "Keys while typing a filter for the list of key bindings.")
  (cmd keyhelp-filter-cycle-field "TAB" "Change the column to filter (while filtering)"
    (set! kh-field (kh-next-field kh-field))
    (kh-draw! 2)
    (message (kh-label kh-field))))
(set-minibuffer-keymap! 'keyhelp "keyhelp-filter-mode")

(define-mode keyhelp-mode "KeyHelp"
  (parent special-mode)
  (doc "The list of key bindings (C-h b). Context is the name of the table that decides the key. If State is shadowed,
another table that is looked up first hides the key, so it has no effect.")
  (cmd keyhelp-filter ("/" "C-s") "Filter the list as you type (TAB changes the column, C-g restores the list)"
    (kh-check!)
    (set! kh-saved (list kh-query kh-field))
    (read-string (tr "Filter [{column}] (TAB: column): " 'column (kh-label kh-field))
                 ;; 打つたびに当てはめてあるので、決めたときにすることは無い
                 (lambda (s) #t)
                 (cons 'initial kh-query) '(history . "keyhelp") '(category . "keyhelp")))
  (cmd keyhelp-cycle-field "TAB" "Change the column to filter"
    (kh-check!)
    (set! kh-field (kh-next-field kh-field))
    (kh-draw! (kh-current-line))
    (message (tr "Column to filter: {column}" 'column (kh-label kh-field))))
  (cmd keyhelp-clear-filter "DEL" "Clear the filter"
    (kh-check!)
    (set! kh-query "")
    (kh-draw! 2))
  (cmd keyhelp-describe "RET" "Describe the command on this line"
    (let ([r (kh-row)])
      (when r
        (message (string-append
                  (tr "{key} runs {command}: {doc}"
                      'key (car r) 'command (cadr r) 'doc (or (command-doc (cadr r)) (tr "(no description)")))
                  (if (kh-active? r) "" (tr " (shadowed by another table, so it has no effect)")))))))
  (cmd keyhelp-copy-key "w" "Copy the key on this line to the kill ring"
    (let ([r (kh-row)])
      (when r
        (kill-new (car r))
        (message (car r)))))
  (cmd keyhelp-toggle-shadowed "t" "Toggle showing shadowed keys that have no effect"
    (kh-check!)
    (set! kh-shadowed (not kh-shadowed))
    (kh-draw! (kh-current-line))
    (message (if kh-shadowed (tr "Showing shadowed keys") (tr "Hiding shadowed keys"))))
  (cmd keyhelp-toggle-local-only "L" "Toggle leaving out the global keys"
    (kh-check!)
    (set! kh-local-only (not kh-local-only))
    (kh-collect!)
    (kh-measure!)
    (kh-draw! 2)
    (message (if kh-local-only (tr "Hiding global keys") (tr "Showing global keys"))))
  (cmd keyhelp-sort "S" "Sort by the column at point (again to reverse, once more for the original order)"
    (kh-check!)
    (let ([f (kh-field-at-point)] [col (current-column)])
      (cond [(not (equal? kh-sort f)) (set! kh-sort f) (set! kh-sort-reverse #f)]
            [(not kh-sort-reverse) (set! kh-sort-reverse #t)]
            [else (set! kh-sort #f) (set! kh-sort-reverse #f)])
      (kh-draw! 2)
      ;; 続けて押せるように、同じ列に置く
      (goto-char! (pos-at-column (kh-current-line) col))))
  (cmd keyhelp-revert "g" "Rebuild the list from the original buffer"
    (kh-check!)
    (if (and kh-source (buffer-live? kh-source))
        (begin
          (kh-collect!)
          (kh-measure!)
          (kh-draw! (kh-current-line)))
        (message (tr "The original buffer does not exist")))))
