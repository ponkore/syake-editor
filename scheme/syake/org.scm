;;; syake/org — Org のファイルの、見出しの折りたたみと編集（emacs の org-mode のうち、よく使うもの）
;;;
;;; 見出し、日付、表を読むことは Rust が受け持つ（org-headlines、org-read-date、org-format-table など）。どう動かすか
;;; とキーは、このファイルで決めている。コマンドの名前とキーは org に合わせた。
;;;
;;;   TAB         見出しで: 畳む → 下の段の見出しだけ → すべて。表で: そろえて次のセルへ。ほか: 字下げ
;;;   S-TAB       全体を: いちばん上の段だけ → 見出しだけ → すべて。表で: 前のセルへ
;;;   C-c C-n / C-c C-p   次 / 前の見出し        C-c C-f / C-c C-b   同じ段の次 / 前
;;;   C-c C-u     上の段の見出し
;;;   M-RET       同じ段の見出し、リストの次の項目、表の次の行を加える
;;;   M-<left> / M-<right>   段を上げる / 下げる（C-u を付けるか、畳んでいれば、下の段も）。リストなら字下げ。表なら列を動かす
;;;   M-<up> / M-<down>      まとまりごと上 / 下へ。リストの項目、表の行も
;;;   C-c C-t     TODO → DONE → 無し（C-u を付けると選ぶ）
;;;   C-c ,       優先度（A、B、C か、空白で外す）      C-c C-q   タグ
;;;   C-c C-s / C-c C-d      予定の日 / 締め切り       C-c . / C-c !   日付を入れる（! は予定の一覧に出ない日付）
;;;   C-c C-c     チェックボックスを切り替える。表ならそろえる
;;;   C-c -       表なら横線を入れる。リストなら印を替える（- + 1.）
;;;
;;; 日付は「2026-12-30」「12/30」「+3」「fri」「明日」のように打ち、後ろに時刻（15:30）を付けられる。

;; 予定の一覧（syake/org-agenda）が使うもの
(provide org-line org-h org-need-head org-with org-set-todo! org-next-todo org-todo-words org-typed-priority org-plan! org-ask-date)

;; ---------------------------------------------------------------------------
;; 行と見出し
;; ---------------------------------------------------------------------------

(define (org-line) (line-number-at-pos (point)))
(define (org-text line) (buffer-substring (line-start line) (line-end line)))
;; 見出しの行なら段（でなければ #f）
(define (org-level line)
  (let ([m (regex-match "^(\\*+) " (org-text line))]) (and m (string-length (list-ref m 1)))))

(define (org-heads) (org-headlines (current-buffer)))
(define (org-h h key) (hash-ref h key))

;; 行 line を含む見出し（いちばん内側。無ければ #f）
(define (org-head-at line)
  (let loop ([hs (org-heads)] [found #f])
    (cond [(null? hs) found]
          [(> (org-h (car hs) 'line) line) found]
          [else (loop (cdr hs) (car hs))])))

(define (org-need-head line)
  (or (org-head-at line) (user-error (tr "Not under a heading"))))

(define (org-replace-line! line text)
  (let ([col (- (point) (line-start line))] [here (= line (org-line))])
    (replace-region! (line-start line) (line-end line) text)
    (when here (goto-char! (org-clip (+ (line-start line) col) line)))))
;; 位置を、行の中の文字の境目に収める
(define (org-clip pos line)
  (let ([end (line-end line)])
    (let loop ([p (line-start line)])
      (if (or (>= p pos) (>= p end)) p (loop (forward-chars p 1))))))

;; ---------------------------------------------------------------------------
;; 折りたたみ
;; ---------------------------------------------------------------------------

;; まとまりを畳む（中の、別に畳んだものは外す）
(define (org-fold-subtree! h)
  (unfold-lines! (org-h h 'line) (org-h h 'last))
  (fold-lines! (org-h h 'line) (org-h h 'last)))

;; 見出し h の下の見出し（すべての段）
(define (org-inside h hs)
  (filter (lambda (x) (and (> (org-h x 'line) (org-h h 'line)) (<= (org-h x 'line) (org-h h 'last)))) hs))
;; そのうち、すぐ下の段のもの
(define (org-children h hs)
  (let loop ([xs (org-inside h hs)] [next 0] [acc '()])
    (cond [(null? xs) (reverse acc)]
          [(< (org-h (car xs) 'line) next) (loop (cdr xs) next acc)]
          [else (loop (cdr xs) (+ (org-h (car xs) 'last) 1) (cons (car xs) acc))])))

(define (org-empty? h) (= (org-h h 'line) (org-h h 'last)))

(define (org-cycle-heading! h)
  (let* ([line (org-h h 'line)]
         [hs (org-heads)]
         [children (org-children h hs)]
         [show (lambda () (unfold-lines! line (org-h h 'last)))])
    (cond
      [(org-empty? h) (message (tr "Nothing under this heading"))]
      ;; 畳んでいる → 下の段の見出し（無ければ、すべて）
      [(line-folded? line)
       (show)
       (for-each org-fold-subtree! children)
       (message (if (null? children) (tr "Showing the whole subtree") (tr "Showing the headings below")))]
      ;; 中に畳んだものがある → すべて
      [(not (null? (filter (lambda (x) (line-folded? (org-h x 'line))) (org-inside h hs))))
       (show)
       (message (tr "Showing the whole subtree"))]
      [else
       (org-fold-subtree! h)
       (message (tr "Folded"))])))

;; 全体の状態（バッファ → 'overview か 'contents。無ければ、すべて見せている）
(define org-global (hash))

(define (org-cycle-all!)
  (let* ([b (current-buffer)] [hs (org-heads)] [state (hash-try-get org-global (buffer-name b))]
         [any (not (null? (filter (lambda (h) (line-folded? (org-h h 'line))) hs)))]
         [next (cond [(null? hs) (user-error (tr "No headings"))]
                     [(not any) 'overview]
                     [(equal? state 'overview) 'contents]
                     [else 'all])])
    (unfold-lines! 1 (line-count))
    (cond
      [(equal? next 'overview)
       (let loop ([hs hs] [from 0])
         (unless (null? hs)
           (if (< (org-h (car hs) 'line) from)
               (loop (cdr hs) from)
               (begin (org-fold-subtree! (car hs)) (loop (cdr hs) (+ (org-h (car hs) 'last) 1))))))]
      [(equal? next 'contents)
       ;; 見出しの本文（次の見出しの前まで）だけを畳む
       (let loop ([hs hs])
         (unless (null? hs)
           (fold-lines! (org-h (car hs) 'line)
                        (if (null? (cdr hs)) (org-h (car hs) 'last) (- (org-h (cadr hs) 'line) 1)))
           (loop (cdr hs))))])
    (set! org-global (hash-insert org-global (buffer-name b) next))
    (message (cond [(equal? next 'overview) (tr "Overview")]
                   [(equal? next 'contents) (tr "Contents")]
                   [else (tr "Show all")]))))

;;;###autoload
(define-command! "org-cycle" "Org: on a heading, fold or unfold it; in a table, align it and go to the next cell; elsewhere, indent"
  (lambda ()
    (let ([line (org-line)])
      (cond [(org-level line) (org-cycle-heading! (org-head-at line))]
            [(org-table-line? line) (org-table-move! 1)]
            [else (run-command "indent-for-tab-command")]))))

;;;###autoload
(define-command! "org-shifttab" "Org: cycle the whole buffer between the top headings, all the headings, and everything; in a table, go to the previous cell"
  (lambda () (if (org-table-line? (org-line)) (org-table-move! -1) (org-cycle-all!))))

;; ---------------------------------------------------------------------------
;; 見出しの間を移る
;; ---------------------------------------------------------------------------

;; 行 line から dir の向きの、(ok? 見出し) で見えている、最初の見出しへ
(define (org-goto-head! dir ok?)
  (let* ([line (org-line)]
         [hs (if (> dir 0) (org-heads) (reverse (org-heads)))]
         [found (filter (lambda (h)
                          (let ([l (org-h h 'line)])
                            (and (if (> dir 0) (> l line) (< l line)) (ok? h) (not (line-hidden? l)))))
                        hs)])
    (when (null? found) (user-error (tr "No more headings")))
    (goto-char! (line-start (org-h (car found) 'line)))))

(define (org-times f)
  (let loop ([k (abs (or (prefix-arg) 1))]) (when (> k 0) (f) (loop (- k 1)))))

;;;###autoload
(define-command! "org-next-visible-heading" "Org: go to the next heading"
  (lambda () (org-times (lambda () (org-goto-head! 1 (lambda (h) #t))))))

;;;###autoload
(define-command! "org-previous-visible-heading" "Org: go to the previous heading"
  (lambda () (org-times (lambda () (org-goto-head! -1 (lambda (h) #t))))))

;; 同じ段の見出しへ。上の段の見出しは越えない
(define (org-same-level! dir)
  (let* ([h (org-need-head (org-line))]
         [level (org-h h 'level)]
         [hs (org-heads)]
         [side (filter (lambda (x) (if (> dir 0) (> (org-h x 'line) (org-h h 'line)) (< (org-h x 'line) (org-h h 'line))))
                       (if (> dir 0) hs (reverse hs)))])
    (let loop ([xs side])
      (cond [(or (null? xs) (< (org-h (car xs) 'level) level)) (user-error (tr "No more headings on this level"))]
            [(= (org-h (car xs) 'level) level) (goto-char! (line-start (org-h (car xs) 'line)))]
            [else (loop (cdr xs))]))))

;;;###autoload
(define-command! "org-forward-heading-same-level" "Org: go to the next heading on the same level"
  (lambda () (org-times (lambda () (org-same-level! 1)))))

;;;###autoload
(define-command! "org-backward-heading-same-level" "Org: go to the previous heading on the same level"
  (lambda () (org-times (lambda () (org-same-level! -1)))))

;;;###autoload
(define-command! "org-up-heading" "Org: go to the heading one level up"
  (lambda ()
    (let* ([line (org-line)] [h (org-need-head line)])
      (if (> line (org-h h 'line))
          (goto-char! (line-start (org-h h 'line)))
          (org-goto-head! -1 (lambda (x) (< (org-h x 'level) (org-h h 'level))))))))

;; ---------------------------------------------------------------------------
;; リスト
;; ---------------------------------------------------------------------------

;; リストの項目の行なら (字下げ 印 チェックボックス 中身)（でなければ #f）。印の後ろの空白は含めない
(define (org-item line)
  (let ([m (regex-match "^(\\s*)([-+]|\\d+[.)]|(?:\\s)\\*)(?:\\s+(\\[[ Xx-]\\]))?(?:\\s+(.*)|\\s*)$" (org-text line))])
    (and m (list (list-ref m 1) (list-ref m 2) (list-ref m 3) (or (list-ref m 4) "")))))

(define (org-indent-of line) (string-length (list-ref (regex-match "^( *)" (org-text line)) 1)))
(define (org-blank? line) (equal? (trim (org-text line)) ""))

;; 項目の最後の行（字下げの深い行が続く間）
(define (org-item-last line)
  (let ([in (org-indent-of line)])
    (let loop ([l (+ line 1)] [last line])
      (cond [(or (> l (line-count)) (org-level l)) last]
            [(org-blank? l) (if (and (< l (line-count)) (org-blank? (+ l 1))) last (loop (+ l 1) last))]
            [(> (org-indent-of l) in) (loop (+ l 1) l)]
            [else last]))))

;; ポイントの所の項目の行（続きの行なら、さかのぼる。無ければ #f）
(define (org-item-line line)
  (let loop ([l line] [in (org-indent-of line)])
    (cond [(or (< l 1) (org-level l)) #f]
          [(and (org-item l) (or (= l line) (< (org-indent-of l) in))) l]
          [(and (org-blank? l) (not (= l line))) (loop (- l 1) in)]
          [(= l 1) #f]
          [else (loop (- l 1) (if (org-blank? l) in (min in (org-indent-of l))))])))

;; 同じ字下げの、並んでいる項目の行（line を含む。前から）
(define (org-siblings line)
  (let* ([in (org-indent-of line)]
         [same? (lambda (l) (and (org-item l) (= (org-indent-of l) in)))]
         [first (let loop ([l line] [top line])
                  (cond [(< l 1) top]
                        [(or (org-level l) (and (not (org-blank? l)) (< (org-indent-of l) in))) top]
                        [(and (not (org-blank? l)) (= (org-indent-of l) in) (not (org-item l))) top]
                        [else (loop (- l 1) (if (same? l) l top))]))])
    (let loop ([l first] [acc '()])
      (if (and (<= l (line-count)) (same? l))
          (loop (org-next-line (org-item-last l)) (cons l acc))
          (reverse acc)))))
;; 空の行 1 つまでを飛ばした次の行
(define (org-next-line l)
  (let ([n (+ l 1)]) (if (and (< n (line-count)) (org-blank? n)) (+ n 1) n)))

;; 番号のリストなら、1 から振り直す
(define (org-renumber! line)
  (let ([ls (org-siblings line)])
    (when (and (pair? ls) (regex-match "^\\d" (list-ref (org-item (car ls)) 1)))
      (let loop ([ls ls] [n 1])
        (unless (null? ls)
          (let* ([l (car ls)] [t (org-text l)] [new (regex-replace-all "^(\\s*)\\d+([.)])" t (string-append "${1}" (number->string n) "${2}"))])
            (unless (equal? t new) (org-replace-line! l new))
            (loop (cdr ls) (+ n 1))))))))

(define (org-new-item! line)
  (let* ([it (org-item line)]
         [last (org-item-last line)]
         [num (regex-match "^(\\d+)([.)])" (list-ref it 1))]
         [bullet (if num (string-append (number->string (+ (string->number (list-ref num 1)) 1)) (list-ref num 2)) (list-ref it 1))])
    (goto-char! (line-end last))
    (insert! (string-append "\n" (list-ref it 0) (trim-start bullet) (if (list-ref it 2) " [ ] " " ")))
    (org-renumber! line)
    (org-update-cookies! line)
    (goto-char! (line-end (org-line)))))

;;;###autoload
(define-command! "org-cycle-list-bullet" "Org: change the bullets of this list (- to + to 1.); in a table, insert a horizontal line"
  (lambda ()
    (let ([line (org-line)])
      (if (org-table-line? line)
          (org-table-hline!)
          (org-cycle-bullet! (or (org-item-line line) (user-error (tr "Not in a list or a table"))) 1)))))

;; 項目 at のあるリストの印を、dir だけ先（前）のものに替える
(define (org-cycle-bullet! at dir)
  (let* ([b (list-ref (org-item at) 1)]
         [i (cond [(equal? b "-") 0] [(equal? b "+") 1] [else 2])]
         [new (list-ref (list "-" "+" "1.") (modulo (+ i dir) 3))])
    (for-each (lambda (l) (org-replace-line! l (regex-replace-all "^(\\s*)(?:[-+*]|\\d+[.)])" (org-text l) (string-append "${1}" new))))
              (org-siblings at))
    (org-renumber! at)))

;; 見出しとリストの進み具合（[1/3]、[33%]）を直す
(define (org-update-cookies! line)
  (let ([h (org-head-at line)])
    (when h
      (let* ([from (org-h h 'line)]
             [boxes (let loop ([l (+ from 1)] [done 0] [all 0] [top #f])
                      (if (or (> l (line-count)) (org-level l))
                          (cons done all)
                          (let ([it (org-item l)])
                            ;; いちばん浅いチェックボックスだけを数える
                            (if (and it (list-ref it 2) (or (not top) (<= (string-length (list-ref it 0)) top)))
                                (loop (+ l 1)
                                      (if (regex-match "[Xx]" (list-ref it 2)) (+ done 1) done)
                                      (+ all 1)
                                      (or top (string-length (list-ref it 0))))
                                (loop (+ l 1) done all top)))))]
             [kids (org-children h (org-heads))]
             [todos (filter (lambda (k) (org-h k 'todo)) kids)]
             [n (if (> (cdr boxes) 0) boxes (cons (length (filter (lambda (k) (org-h k 'done)) todos)) (length todos)))]
             [t (org-text from)]
             [new (regex-replace-all "\\[\\d*%\\]"
                                     (regex-replace-all "\\[\\d*/\\d*\\]" t
                                                        (string-append "[" (number->string (car n)) "/" (number->string (cdr n)) "]"))
                                     (string-append "[" (number->string (if (= (cdr n) 0) 0 (quotient (* 100 (car n)) (cdr n)))) "%]"))])
        (unless (equal? t new) (org-replace-line! from new))))))

;;;###autoload
(define-command! "org-ctrl-c-ctrl-c" "Org: toggle the check box of this item, or align this table"
  (lambda ()
    (let ([line (org-line)])
      (if (org-table-line? line)
          (org-table-align!)
          (let* ([at (or (org-item-line line) (user-error (tr "Nothing to do here (C-c C-c works on check boxes and tables)")))]
                 [box (list-ref (org-item at) 2)]
                 [t (org-text at)])
            (org-replace-line!
             at
             (cond [(not box) (regex-replace-all "^(\\s*(?:[-+*]|\\d+[.)]))\\s*" t "${1} [ ] ")]
                   [(regex-match "[Xx]" box) (regex-replace-all "\\[[Xx]\\]" t "[ ]")]
                   [else (regex-replace-all "^(\\s*(?:[-+*]|\\d+[.)])\\s+)\\[[ -]\\]" t "${1}[X]")]))
            (org-update-cookies! at))))))

;; ---------------------------------------------------------------------------
;; 見出しを加える、段を変える、動かす
;; ---------------------------------------------------------------------------

;;;###autoload
(define-command! "org-meta-return" "Org: add a heading on the same level, the next list item, or a table row"
  (lambda ()
    (let* ([line (org-line)] [item (and (not (org-level line)) (org-item-line line))])
      (cond
        [(org-table-line? line) (org-table-new-row!)]
        [item (org-new-item! item)]
        [else
         (let* ([h (org-head-at line)]
                [stars (make-string (if h (org-h h 'level) 1) #\*)]
                ;; 見出しの行なら、そのまとまりの後ろに。本文なら、その行の下に
                [at (if (and h (= line (org-h h 'line))) (org-h h 'last) line)]
                [at (if (and (= at (line-count)) (> at 1) (org-blank? at)) (- at 1) at)])
           (reveal-line! at)
           (goto-char! (line-end at))
           (insert! (if (org-blank? at) (string-append stars " ") (string-append "\n" stars " "))))]))))

;; 見出しの段を by だけ変える。subtree なら、下の段も
(define (org-shift-heading! h by subtree)
  (when (< (+ (org-h h 'level) by) 1) (user-error (tr "Already on the top level")))
  (for-each (lambda (x)
              (let* ([l (org-h x 'line)] [t (org-text l)])
                (org-replace-line! l (if (> by 0) (string-append "*" t) (substring t 1 (string-length t))))))
            (cons h (if subtree (org-inside h (org-heads)) '()))))

(define (org-shift! by)
  (let* ([line (org-line)] [level (org-level line)])
    (cond
      [(org-table-line? line) (org-table-move-column! by)]
      [level
       (let ([h (org-head-at line)])
         (org-shift-heading! h by (or (prefix-arg) (line-folded? line))))]
      [(org-item-line line)
       => (lambda (at)
            (when (and (< by 0) (< (org-indent-of at) 2)) (user-error (tr "Already on the top level")))
            (shift-text! at (org-item-last at) (* 2 by))
            (org-renumber! at))]
      [else (user-error (tr "Not on a heading, a list item or a table"))])))

;; 行 from から to までを、空白 by 個だけ字下げする（負なら戻す）
(define (shift-text! from to by)
  (for-each (lambda (l)
              (unless (org-blank? l)
                (org-replace-line! l (if (> by 0)
                                         (string-append (make-string by #\space) (org-text l))
                                         (let ([t (org-text l)]) (substring t (min (- by) (org-indent-of l)) (string-length t)))))))
            (range from (+ to 1))))

;;;###autoload
(define-command! "org-metaleft" "Org: promote this heading (with a prefix argument or when folded, the whole subtree), outdent this list item, or move this column left"
  (lambda () (org-shift! -1)))

;;;###autoload
(define-command! "org-metaright" "Org: demote this heading (with a prefix argument or when folded, the whole subtree), indent this list item, or move this column right"
  (lambda () (org-shift! 1)))

;; 行 a1 から a2 までと、すぐ後ろの b1 から b2 までを入れ替える。ポイントは、動かしたほう（who が 1 なら前、2 なら後ろ）
;; の同じ所に置く
(define (org-swap! a1 a2 b1 b2 who)
  (let* ([p (- (point) (line-start (if (= who 1) a1 b1)))]
         [folded (filter line-folded? (range a1 (+ b2 1)))]
         [at-end (= b2 (line-count))]
         [text (lambda (x y) (buffer-substring (line-start x) (if (= y (line-count)) (point-max) (line-start (+ y 1)))))]
         [a (text a1 a2)] [b (text b1 b2)]
         [b (if (ends-with? b "\n") b (string-append b "\n"))]
         [n (- (+ a2 1) a1)] [m (- (+ b2 1) b1)]
         [folds (map (lambda (l) (if (< l b1) (+ l m) (- l n))) folded)]
         [new (string-append b a)])
    (unfold-lines! a1 b2)
    (replace-region! (line-start a1) (if at-end (point-max) (line-start (+ b2 1)))
                     (if (and at-end (not (org-blank? b2))) (substring new 0 (- (string-length new) 1)) new))
    (goto-char! (+ (line-start (if (= who 1) (+ a1 m) a1)) p))
    folds))

(define (org-move-subtree! dir)
  (let* ([h (org-need-head (org-line))]
         [level (org-h h 'level)]
         [hs (org-heads)]
         [same (filter (lambda (x) (= (org-h x 'level) level)) hs)]
         [other (if (> dir 0)
                    (filter (lambda (x) (= (org-h x 'line) (+ (org-h h 'last) 1))) same)
                    (filter (lambda (x) (= (+ (org-h x 'last) 1) (org-h h 'line))) same))])
    (when (null? other) (user-error (tr "Cannot move any further on this level")))
    (goto-char! (line-start (org-h h 'line)))
    (let* ([x (car other)]
           [folds (if (> dir 0)
                      (org-swap! (org-h h 'line) (org-h h 'last) (org-h x 'line) (org-h x 'last) 1)
                      (org-swap! (org-h x 'line) (org-h x 'last) (org-h h 'line) (org-h h 'last) 2))])
      ;; 畳んでいたものは、畳んだまま
      (for-each (lambda (y) (when (member (org-h y 'line) folds) (org-fold-subtree! y))) (org-heads)))))

(define (org-move-item! at dir)
  (let* ([ls (org-siblings at)]
         [other (if (> dir 0)
                    (filter (lambda (l) (> l at)) ls)
                    (reverse (filter (lambda (l) (< l at)) ls)))])
    (when (null? other) (user-error (tr "Cannot move any further on this level")))
    (let ([x (car other)])
      (if (> dir 0)
          (org-swap! at (- x 1) x (org-item-last x) 1)
          (org-swap! x (- at 1) at (org-item-last at) 2))
      (org-renumber! (org-line)))))

(define (org-move! dir)
  (let* ([line (org-line)] [item (and (not (org-level line)) (org-item-line line))])
    (cond [(org-table-line? line) (org-table-move-row! dir)]
          [item (org-move-item! item dir)]
          [else (org-move-subtree! dir)])))

;;;###autoload
(define-command! "org-metaup" "Org: move this subtree, list item or table row up" (lambda () (org-move! -1)))

;;;###autoload
(define-command! "org-metadown" "Org: move this subtree, list item or table row down" (lambda () (org-move! 1)))

;; ---------------------------------------------------------------------------
;; TODO、優先度、タグ
;; ---------------------------------------------------------------------------

;; 見出しの行を作り直す（変えないものは、いまのまま）
(define (org-set-heading! h todo priority title tags)
  (org-replace-line!
   (org-h h 'line)
   (trim-end
    (string-append (make-string (org-h h 'level) #\*) " "
                   (if todo (string-append todo " ") "")
                   (if priority (string-append "[#" priority "] ") "")
                   title
                   (if (null? tags) "" (string-append " :" (string-join tags ":") ":")))))
  ;; 中身が空なら、見出しのままにする空白を残す
  (when (not (org-level (org-h h 'line)))
    (org-replace-line! (org-h h 'line) (string-append (make-string (org-h h 'level) #\*) " "))))

(define (org-with h key value)
  (let ([g (lambda (k) (if (equal? k key) value (org-h h k)))])
    (org-set-heading! h (g 'todo) (g 'priority) (g 'title) (g 'tags))))

;; いまの語の次の語（最後なら #f）
(define (org-next-todo word)
  (let loop ([seqs (org-todo-keywords (current-buffer))])
    (if (null? seqs)
        (if word #f "TODO")
        (let* ([all (append (car (car seqs)) (cadr (car seqs)))] [rest (if word (member word all) (cons #f all))])
          (cond [(not rest) (loop (cdr seqs))]
                [(null? (cdr rest)) #f]
                [else (cadr rest)])))))

(define (org-done-word? word)
  (and word (not (null? (filter (lambda (s) (member word (cadr s))) (org-todo-keywords (current-buffer)))))))

;; 語を付ける。繰り返しの予定を済ませたら、日付を進めて、始めの語に戻す
(define (org-set-todo! h word)
  (let* ([plan (+ (org-h h 'line) 1)]
         [t (if (and (org-done-word? word) (<= plan (line-count))) (org-text plan) "")]
         [stamps (if (regex-match "^\\s*(SCHEDULED|DEADLINE):" t) (map car (regex-match-all "<[^>]*>" t)) '())]
         [new (let loop ([ss stamps] [t t])
                (if (null? ss) t
                    (let ([next (org-shift-stamp (car ss))])
                      (loop (cdr ss) (if next (regex-replace-all (regex-quote (car ss)) t next) t)))))])
    (if (equal? new t)
        (begin (org-with h 'todo word) (message (or word (tr "No TODO word"))))
        (begin
          (org-replace-line! plan new)
          (org-with h 'todo (car (car (car (org-todo-keywords (current-buffer))))))
          (message (tr "Done; the next one is {when}" 'when (trim new)))))
    ;; 上の見出しの進み具合
    (let ([up (filter (lambda (x) (and (< (org-h x 'line) (org-h h 'line)) (>= (org-h x 'last) (org-h h 'line)))) (org-heads))])
      (unless (null? up) (org-update-cookies! (org-h (car (reverse up)) 'line))))))

;; 選べる語（- は外す）
(define (org-todo-words b)
  (append (apply append (map (lambda (s) (append (car s) (cadr s))) (org-todo-keywords b))) (list "-")))

;;;###autoload
(define-command! "org-todo" "Org: change the TODO word of this heading to the next one (with a prefix argument, choose it)"
  (lambda ()
    (let ([h (org-need-head (org-line))])
      (if (prefix-arg)
          (completing-read (tr "TODO word: ") (org-todo-words (current-buffer))
                           (lambda (w) (org-set-todo! h (if (equal? w "-") #f w))))
          (org-set-todo! h (org-next-todo (org-h h 'todo)))))))

;; ---------------------------------------------------------------------------
;; Shift と矢印（ポイントの所で、働きが変わる。emacs の org-shiftright などと同じ）
;; ---------------------------------------------------------------------------

;; 語 word から、dir だけ先（前）の語。語の無いものも 1 つに数えて、ひと回りする
(define (org-todo-step word dir)
  (let* ([ring (cons #f (filter (lambda (w) (not (equal? w "-"))) (org-todo-words (current-buffer))))]
         [n (length ring)]
         [at (let loop ([ls ring] [i 0]) (cond [(null? ls) 0] [(equal? (car ls) word) i] [else (loop (cdr ls) (+ i 1))]))])
    (list-ref ring (modulo (+ at dir) n))))

;; 日付の印の上なら、動かして #t
(define (org-stamp-step! n by-field)
  (let* ([p (point)] [new (org-move-stamp p n by-field)])
    (and new
         (begin
           (replace-region! (car new) (cadr new) (list-ref new 2))
           (goto-char! (org-clip p (org-line)))
           #t))))

;; 優先度を 1 つ上げ下げする（無いものは B から始める。端を越えたら外す）
(define (org-priority-step now dir)
  (let ([ring (if (> dir 0) (list "C" "B" "A") (list "A" "B" "C"))])
    (if now
        (let ([rest (member now ring)]) (if (or (not rest) (null? (cdr rest))) #f (cadr rest)))
        "B")))

;; リストの、次（前）の項目へ
(define (org-item-step! at dir)
  (let* ([ls (org-siblings at)]
         [rest (member at (if (> dir 0) ls (reverse ls)))])
    (if (or (not rest) (null? (cdr rest)))
        (user-error (if (> dir 0) (tr "No next item") (tr "No previous item")))
        (goto-char! (line-start (cadr rest))))))

(define (org-shift-side! dir)
  (let ([line (org-line)] [n (* dir (or (prefix-arg) 1))])
    (cond [(org-stamp-step! n #f) #t]
          [(org-level line)
           (let ([h (org-need-head line)]) (org-set-todo! h (org-todo-step (org-h h 'todo) dir)))]
          [(and (org-item line) (not (org-table-line? line))) (org-cycle-bullet! line dir)]
          [else (run-command (if (> dir 0) "forward-char" "backward-char"))])))

(define (org-shift-vertical! dir)
  (let ([line (org-line)])
    (cond [(org-stamp-step! (* dir (or (prefix-arg) 1)) #t) #t]
          [(org-level line)
           (let* ([h (org-need-head line)] [new (org-priority-step (org-h h 'priority) dir)])
             (org-with h 'priority new)
             (message (if new (tr "Priority {priority}" 'priority new) (tr "Priority removed"))))]
          [(org-item line) (org-item-step! line (- dir))]
          [else (run-command (if (> dir 0) "previous-line" "next-line"))])))

;;;###autoload
(define-command! "org-shiftright" "Org: next TODO word of this heading, one day later on a date, or the next kind of bullet; elsewhere, move right"
  (lambda () (org-shift-side! 1)))

;;;###autoload
(define-command! "org-shiftleft" "Org: previous TODO word of this heading, one day earlier on a date, or the previous kind of bullet; elsewhere, move left"
  (lambda () (org-shift-side! -1)))

;;;###autoload
(define-command! "org-shiftup" "Org: raise the priority of this heading, move the part of a date at point later, or go to the previous list item; elsewhere, move up"
  (lambda () (org-shift-vertical! 1)))

;;;###autoload
(define-command! "org-shiftdown" "Org: lower the priority of this heading, move the part of a date at point earlier, or go to the next list item; elsewhere, move down"
  (lambda () (org-shift-vertical! -1)))

;; 打った優先度（空白なら #f）
(define (org-typed-priority)
  (let ([c (or (typed-key) "")])
    (unless (regex-match "^[A-Za-z0-9 ]$" c) (user-error (tr "Not a priority: {key}" 'key c)))
    (if (equal? c " ") #f (string-upcase c))))

;;;###autoload
(define-command! "org-priority" "Org: set the priority of this heading (type A, B or C, or SPC to remove it)"
  (lambda ()
    (org-need-head (org-line))
    (read-key! (tr "Priority (A, B, C, or SPC for none): ") "org-priority-with")))

;;;###autoload
(define-command! "org-priority-with" "Org: set the priority of this heading to the character just typed (used by org-priority)"
  (lambda ()
    (let ([p (org-typed-priority)]) (org-with (org-need-head (org-line)) 'priority p))))

;;;###autoload
(define-command! "org-set-tags-command" "Org: set the tags of this heading (separate them with colons)"
  (lambda ()
    (let ([h (org-need-head (org-line))])
      (read-string (tr "Tags: ")
                   (lambda (s) (org-with h 'tags (filter (lambda (t) (not (equal? t ""))) (split-many (trim s) ":"))))
                   (cons 'initial (string-join (org-h h 'tags) ":"))
                   '(history . "org-tags")))))

;; ---------------------------------------------------------------------------
;; 日付
;; ---------------------------------------------------------------------------

;; 日付を尋ねて、`2026-12-30 Wed` の形で f に渡す
(define (org-ask-date prompt f)
  (read-string prompt
               (lambda (s) (f (or (org-read-date s) (user-error (tr "Cannot read the date: {text}" 'text s)))))
               '(history . "org-date")))

;; 予定（SCHEDULED か DEADLINE）を付ける。date が #f なら外す
(define (org-plan! h key date)
  (let* ([line (org-h h 'line)]
         [next (+ line 1)]
         [old (if (and (<= next (line-count)) (regex-match "^\\s*(SCHEDULED|DEADLINE|CLOSED):" (org-text next))) (org-text next) #f)]
         ;; 前の印の繰り返しと知らせ（+1w、-3d）は残す
         [was (and old (regex-match (string-append key ":\\s*<[^>]*?((?:\\s+[.+-]+\\d+[hdwmy])*)\\s*>") old))]
         [stamp (and date (string-append key ": <" date (if was (list-ref was 1) "") ">"))]
         [rest (if old (trim (regex-replace-all (string-append key ":\\s*<[^>]*>\\s*") old "")) "")]
         [new (trim (string-append (or stamp "") (if (equal? rest "") "" (string-append " " rest))))])
    (cond [(and old (equal? new "")) (delete-region! (line-end line) (line-end next))]
          [old (org-replace-line! next new)]
          [(not (equal? new "")) (save-excursion (goto-char! (line-end line)) (insert! (string-append "\n" new)))])))

(define (org-plan-command key what)
  (let ([h (org-need-head (org-line))])
    (if (prefix-arg)
        (begin (org-plan! h key #f) (message (tr "Removed {what}" 'what key)))
        (org-ask-date what (lambda (d) (org-plan! h key d) (message (string-append key ": <" d ">")))))))

;;;###autoload
(define-command! "org-schedule" "Org: schedule this heading for a date (with a prefix argument, remove it)"
  (lambda () (org-plan-command "SCHEDULED" (tr "Schedule for (2026-12-30, 12/30, +3, fri 15:00…): "))))

;;;###autoload
(define-command! "org-deadline" "Org: set the deadline of this heading (with a prefix argument, remove it)"
  (lambda () (org-plan-command "DEADLINE" (tr "Deadline (2026-12-30, 12/30, +3, fri 15:00…): "))))

;;;###autoload
(define-command! "org-time-stamp" "Org: insert a date (it appears in the agenda)"
  (lambda () (org-ask-date (tr "Date (2026-12-30, 12/30, +3, fri 15:00…): ") (lambda (d) (insert! (string-append "<" d ">"))))))

;;;###autoload
(define-command! "org-time-stamp-inactive" "Org: insert a date that does not appear in the agenda"
  (lambda () (org-ask-date (tr "Date (2026-12-30, 12/30, +3, fri 15:00…): ") (lambda (d) (insert! (string-append "[" d "]"))))))

;; ---------------------------------------------------------------------------
;; 表
;; ---------------------------------------------------------------------------

(define (org-table-line? line) (and (regex-match "^\\s*\\|" (org-text line)) #t))
(define (org-table-hline? line) (and (regex-match "^\\s*\\|-" (org-text line)) #t))

(define (org-table-range)
  (let* ([here (org-line)]
         [first (let loop ([l here]) (if (and (> l 1) (org-table-line? (- l 1))) (loop (- l 1)) l))]
         [last (let loop ([l here]) (if (and (< l (line-count)) (org-table-line? (+ l 1))) (loop (+ l 1)) l))])
    (cons first last)))

;; ポイントのセルの番号（0 から）
(define (org-table-column)
  (max 0 (- (length (split-many (buffer-substring (line-start (org-line)) (point)) "|")) 2)))

(define (org-table-cells line)
  (let ([t (trim (org-text line))])
    (map trim (split-many (let ([b (substring t 1 (string-length t))]) (if (ends-with? b "|") (substring b 0 (- (string-length b) 1)) b)) "|"))))

;; 行 line のセル col の頭へ
(define (org-table-goto! line col)
  (let loop ([p (line-start line)] [k (+ col 1)])
    (cond [(>= p (line-end line)) (goto-char! p)]
          [(equal? (char-after p) #\|)
           (if (= k 1) (goto-char! (min (+ p 2) (line-end line))) (loop (+ p 1) (- k 1)))]
          [else (loop (forward-chars p 1) k)])))

;; 表をそろえる（ポイントは同じセルに）
(define (org-table-align!)
  (let* ([r (org-table-range)] [line (org-line)] [col (org-table-column)]
         [s (line-start (car r))] [t (line-end (cdr r))]
         [old (buffer-substring s t)] [new (org-format-table old)])
    (unless (equal? old new) (replace-region! s t new))
    (org-table-goto! line col)))

(define (org-table-move! dir)
  (org-table-align!)
  (let* ([r (org-table-range)])
    (let loop ([line (org-line)] [col (+ (if (org-table-hline? (org-line)) (if (> dir 0) 1000 -1) (org-table-column)) dir)])
      (cond
        [(org-table-hline? line) (org-table-step! r (+ line dir) dir loop)]
        [(< col 0) (org-table-step! r (- line 1) dir loop)]
        [(>= col (length (org-table-cells line))) (org-table-step! r (+ line 1) dir loop)]
        [else (org-table-goto! line col)]))))
(define (org-table-step! r line dir loop)
  (cond [(< line (car r)) (user-error (tr "First cell"))]
        [(> line (cdr r)) (org-table-new-row!)]
        [else (loop line (if (> dir 0) 0 (- (length (org-table-cells line)) 1)))]))

;; 下に空の行を加える
(define (org-table-new-row!)
  (let* ([line (org-line)] [col (org-table-column)] [in (list-ref (regex-match "^(\\s*)" (org-text line)) 1)])
    (goto-char! (line-end line))
    (insert! (string-append "\n" in "|"))
    (org-table-align!)
    (org-table-goto! (+ line 1) 0)))

(define (org-table-hline!)
  (let ([line (org-line)] [col (org-table-column)] [in (list-ref (regex-match "^(\\s*)" (org-text (org-line))) 1)])
    (goto-char! (line-end line))
    (insert! (string-append "\n" in "|-"))
    (goto-char! (line-start line))
    (org-table-align!)
    (org-table-goto! line col)))

(define (org-table-move-row! dir)
  (let* ([r (org-table-range)] [line (org-line)] [to (+ line dir)])
    (when (or (< to (car r)) (> to (cdr r))) (user-error (tr "Cannot move any further on this level")))
    (let ([col (org-table-column)])
      (if (> dir 0) (org-swap! line line to to 1) (org-swap! to to line line 2))
      (org-table-goto! to col))))

(define (org-table-move-column! dir)
  (org-table-align!)
  (let* ([r (org-table-range)] [line (org-line)] [col (org-table-column)] [to (+ col dir)])
    (when (or (< to 0) (>= to (length (org-table-cells line)))) (user-error (tr "Cannot move any further on this level")))
    (for-each
     (lambda (l)
       (unless (org-table-hline? l)
         (let* ([cs (org-table-cells l)] [a (list-ref cs col)] [b (list-ref cs to)] [in (list-ref (regex-match "^(\\s*)" (org-text l)) 1)])
           (org-replace-line!
            l
            (string-append in "|"
                           (string-join (map (lambda (i) (cond [(= i col) b] [(= i to) a] [else (list-ref cs i)])) (range 0 (length cs))) "|")
                           "|")))))
     (range (car r) (+ (cdr r) 1)))
    (goto-char! (line-start line))
    (org-table-align!)
    (org-table-goto! line to)))
