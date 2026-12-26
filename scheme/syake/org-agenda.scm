;;; syake/org-agenda — Org の予定の一覧（emacs の org-agenda のうち、よく使うもの）
;;;
;;; M-x org-agenda で、a（1 週間の予定）か t（TODO の一覧）を選ぶ。集めるファイルは、設定の org.agenda_files（空なら、
;;; 開いている .org と、プロジェクトの中の .org）。ファイルを読んで予定を集めることは Rust（org-agenda-entries と
;;; org-todo-entries）、並べ方と色とキーは、このファイルで決めている。キーは emacs の org-agenda に合わせた:
;;;
;;;   n / p     次（前）の項目           RET   その見出しへ移る（M-, で戻る）
;;;   SPC       ほかのウィンドウに見せるだけ
;;;   f / b     次（前）の週か日         .     今日を含む所へ      j   日付を打って移る
;;;   d / w     1 日だけ / 1 週間        g     集め直す            q   閉じる
;;;   t         TODO の語を次のものに（C-u で選ぶ）        ,     優先度
;;;   C-c C-s / C-c C-d   予定の日 / 締め切り（C-u で外す）
;;;   /         タグで絞り込む（何も打たなければ、すべて）
;;;   a / T     予定 / TODO の一覧に替える
;;;
;;; 変えたファイルは保存しない（C-x s で保存する）。
;;;
;;; キーには割り当てていない。emacs でよく使うキーにするなら、config.toml の [keys] に "C-c a" = "org-agenda" と書く。

(require "syake/org")

(provide org-agenda-set-week-start!)

(define oa-buffer-name "*Org Agenda*")

;; いまの一覧: 種類（'agenda か 'todo）、始めの日（"2026-12-30"）、日数、絞り込むタグ（無ければ #f）、集めるファイル、
;; 行（0 から）ごとの項目（項目でなければ #f）
(define oa-kind 'agenda)
(define oa-from #f)
(define oa-span 7)
(define oa-tag #f)
(define oa-files '())
(define oa-rows (vector))

;; 週の始まりの曜日（英語の 3 文字。#f なら、今日から）
(define oa-week-start "Mon")
(define (org-agenda-set-week-start! name) (set! oa-week-start name))

(define (oa-day date) (substring date 0 10))
(define (oa-weekday date) (substring date 11 14))
(define (oa-add date n) (org-date-add date n))
(define (oa-today) (org-read-date ""))

;; 日 date を含む週の、始めの日
(define (oa-week-of date)
  (if oa-week-start
      (let loop ([d date] [k 0]) (if (or (= k 7) (equal? (oa-weekday d) oa-week-start)) d (loop (oa-add d -1) (+ k 1))))
      date))

(define (oa-weekday-name w)
  (cond [(equal? w "Sun") (tr "Sun")]
        [(equal? w "Mon") (tr "Mon")]
        [(equal? w "Tue") (tr "Tue")]
        [(equal? w "Wed") (tr "Wed")]
        [(equal? w "Thu") (tr "Thu")]
        [(equal? w "Fri") (tr "Fri")]
        [else (tr "Sat")]))

;; ---------------------------------------------------------------------------
;; 描く
;; ---------------------------------------------------------------------------

(define (oa-pad s w)
  (let ([n (string-width s)]) (if (< n w) (string-append s (make-string (- w n) #\space)) s)))

;; 予定の種類と、過ぎた日数（emacs の「Sched. 3x:」に当たるもの）
(define (oa-label e)
  (let ([kind (hash-ref e 'kind)] [late (hash-ref e 'late)])
    (cond
      [(equal? kind 'scheduled)
       (if (> late 0) (list (tr "Scheduled {n}d ago" 'n late) 'warning) (list (tr "Scheduled") 'function))]
      [(equal? kind 'deadline)
       (cond [(> late 0) (list (tr "Due {n}d ago" 'n late) 'error)]
             [(< late 0) (list (tr "Due in {n}d" 'n (- 0 late)) 'warning)]
             [else (list (tr "Deadline") 'error)])]
      [else (list "" 'function)])))

;; 見出しの部分（TODO、優先度、題、タグ）
(define (oa-heading e)
  (let ([done (hash-ref e 'done)] [todo (hash-ref e 'todo)] [pri (hash-ref e 'priority)] [tags (hash-ref e 'tags)])
    (append
     (if todo (list (list todo (if done 'string 'keyword)) " ") '())
     (if pri (list (list (string-append "[#" pri "]") 'attribute) " ") '())
     (list (if done (list (hash-ref e 'title) 'comment) (hash-ref e 'title)))
     (if (null? tags) '() (list "  " (list (string-append ":" (string-join tags ":") ":") 'attribute))))))

(define (oa-category e) (oa-pad (string-append "  " (hash-ref e 'category) ":") 14))

(define (oa-entry-line e)
  (let ([label (oa-label e)] [time (or (hash-ref e 'time) "")])
    (append (list (list (oa-category e) 'comment) (oa-pad time 12) (list (oa-pad (car label) 16) (cadr label)))
            (oa-heading e)
            (list "\n"))))

(define (oa-todo-line e) (append (list (list (oa-category e) 'comment)) (oa-heading e) (list "\n")))

(define (oa-visible es)
  (if oa-tag (filter (lambda (e) (member oa-tag (hash-ref e 'tags))) es) es))

;; 行のリスト: (項目か #f . insert-styled! に渡すもの)
(define (oa-lines)
  (let* ([filtered (if oa-tag (tr "  (tag: {tag})" 'tag oa-tag) "")]
         [title (lambda (s) (cons #f (list (list (string-append s filtered) 'heading) "\n")))])
    (if (equal? oa-kind 'todo)
        (let ([es (oa-visible (org-todo-entries oa-files))])
          (cons (title (tr "TODO items ({n})" 'n (length es)))
                (map (lambda (e) (cons e (oa-todo-line e))) es)))
        (let* ([to (oa-add oa-from (- oa-span 1))]
               [today (oa-today)]
               [es (oa-visible (org-agenda-entries oa-files (oa-day oa-from) (oa-day to)))])
          (cons
           (title (if (= oa-span 1)
                      (tr "Agenda of the day")
                      (tr "Agenda: {from} to {to}" 'from (oa-day oa-from) 'to (oa-day to))))
           (let loop ([k 0] [acc '()])
             (if (= k oa-span)
                 (reverse acc)
                 (let* ([d (oa-add oa-from k)]
                        [head (string-append (oa-day d) " (" (oa-weekday-name (oa-weekday d)) ")")]
                        [now (equal? d today)]
                        [line (cons #f (list (list (if now (string-append head (tr "  today")) head) (if now 'heading-2 'bold)) "\n"))]
                        [items (filter (lambda (e) (equal? (hash-ref e 'date) (oa-day d))) es)])
                   (loop (+ k 1) (append (reverse (map (lambda (e) (cons e (oa-entry-line e))) items)) (cons line acc)))))))))))

;; 一覧を描き直す。ポイントは同じ見出しの行（無ければ同じ行）に置く
(define (oa-draw!)
  (let* ([b (get-buffer-create oa-buffer-name)]
         [here (equal? (current-buffer) b)]
         [line (if here (line-number-at-pos (point)) 1)]
         [was (and here (oa-row line))]
         [lines (oa-lines)])
    (buffer-disable-undo! b)
    (set-buffer-mode! b 'org-agenda-mode)
    (with-current-buffer b
      (set-buffer-read-only! b #f)
      (delete-region! (point-min) (point-max))
      (clear-faces!)
      (goto-char! 0)
      (set! oa-rows (list->vector (map car lines)))
      (insert-styled!
       (append (apply append (map cdr lines))
               (if (null? oa-files) (list "\n" (tr "No Org files (set org.agenda_files, or open a .org file)") "\n") '())))
      (set-buffer-read-only! b #t)
      (set-buffer-modified! b #f))
    (when here
      (let ([same (and was (oa-find 1 1 (lambda (e) (oa-same? e was))))])
        (goto-char! (line-start (or same (max 1 (min line (line-count))))))))))

(define (oa-same? a b)
  (and (equal? (hash-ref a 'title) (hash-ref b 'title))
       (equal? (hash-ref a 'file) (hash-ref b 'file))
       (equal? (hash-try-get a 'date) (hash-try-get b 'date))
       (equal? (hash-try-get a 'kind) (hash-try-get b 'kind))))

(define (oa-row line) (and (<= 1 line (vector-length oa-rows)) (vector-ref oa-rows (- line 1))))

;; 行 line から step ずつ進んで、(ok? 項目) が真になる行（無ければ #f）
(define (oa-find line step ok?)
  (cond [(or (< line 1) (> line (vector-length oa-rows))) #f]
        [(and (oa-row line) (ok? (oa-row line))) line]
        [else (oa-find (+ line step) step ok?)]))

;; 一覧を開く
(define (oa-open! kind)
  (set! oa-kind kind)
  (unless (equal? (buffer-name (current-buffer)) oa-buffer-name)
    (set! oa-files (org-agenda-files))
    (set! oa-tag #f))
  (unless oa-from (oa-to-today!))
  (oa-draw!)
  (unless (equal? (buffer-name (current-buffer)) oa-buffer-name)
    (switch-to-buffer! (get-buffer-create oa-buffer-name))
    ;; 今日の所から
    (goto-char! (line-start (or (oa-first-line) 1)))))

(define (oa-first-line)
  (let ([today (oa-day (oa-today))])
    (or (oa-find 1 1 (lambda (e) (equal? (hash-try-get e 'date) today))) (oa-find 1 1 (lambda (e) #t)))))

(define (oa-to-today!)
  (let ([t (oa-today)]) (set! oa-from (if (= oa-span 7) (oa-week-of t) t))))

;; ---------------------------------------------------------------------------
;; 項目
;; ---------------------------------------------------------------------------

(define (oa-check!)
  (unless (equal? (buffer-name (current-buffer)) oa-buffer-name) (user-error (tr "Not in the agenda"))))

(define (oa-item)
  (oa-check!)
  (or (oa-row (line-number-at-pos (point))) (user-error (tr "No item on this line"))))

;; 項目の見出しの (バッファ . 位置)。集めた後に行が動いていたら、同じ題の見出しを探す
(define (oa-place e)
  (let* ([b (find-file-noselect (hash-ref e 'file))]
         [hs (filter (lambda (h) (equal? (hash-ref h 'title) (hash-ref e 'title))) (org-headlines b))]
         [same (filter (lambda (h) (= (hash-ref h 'line) (hash-ref e 'line))) hs)]
         [h (cond [(pair? same) (car same)]
                  [(pair? hs) (car hs)]
                  [else (user-error (tr "The heading is gone (g collects the items again)"))])])
    (cons b (with-current-buffer b (line-start (hash-ref h 'line))))))

(define (oa-goto! e)
  (let ([p (oa-place e)])
    (xref-push-point!)
    (switch-to-buffer! (car p))
    (goto-char! (cdr p))))

(define (oa-show! e)
  (let ([p (oa-place e)] [here (selected-window)])
    (pop-to-other-window!)
    (when (equal? (selected-window) here) (user-error (tr "The window is too small to show it")))
    (switch-to-buffer! (car p))
    (goto-char! (cdr p))
    (select-window! here)))

(define (oa-move! n)
  (oa-check!)
  (let ([step (if (< n 0) -1 1)])
    (let loop ([k (abs n)] [line (line-number-at-pos (point))])
      (if (= k 0)
          (goto-char! (line-start line))
          (loop (- k 1)
                (or (oa-find (+ line step) step (lambda (e) #t))
                    (user-error (if (< n 0) (tr "First item") (tr "Last item")))))))))

;; 項目 e の見出しを (f 見出し) で変えて、一覧を描き直す
(define (oa-change! e f)
  (let ([p (oa-place e)])
    (with-current-buffer (car p)
      (save-excursion
       (goto-char! (cdr p))
       (f (org-need-head (org-line)))))
    (oa-draw!)))

(define (oa-plan! key what)
  (let ([e (oa-item)])
    (if (prefix-arg)
        (oa-change! e (lambda (h) (org-plan! h key #f)))
        (org-ask-date what (lambda (d) (oa-change! e (lambda (h) (org-plan! h key d))))))))

(define (oa-shift! n)
  (oa-check!)
  (when (equal? oa-kind 'todo) (user-error (tr "The list of TODO items has no dates")))
  (set! oa-from (oa-add oa-from (* n oa-span)))
  (oa-draw!))

(define (oa-set-span! n)
  (oa-check!)
  (let* ([e (oa-row (line-number-at-pos (point)))] [d (and e (hash-try-get e 'date))] [d (if d (org-read-date d) (oa-today))])
    (set! oa-kind 'agenda)
    (set! oa-span n)
    (set! oa-from (if (= n 7) (oa-week-of d) d))
    (oa-draw!)))

(define-mode org-agenda-mode "Org-Agenda"
  (parent special-mode)
  (doc "The agenda (M-x org-agenda). Changes are made in the Org files, which are not saved; C-x s saves them.")
  (cmd org-agenda-next-item "n" "Org agenda: go to the next item" (oa-move! (or (prefix-arg) 1)))
  (cmd org-agenda-previous-item "p" "Org agenda: go to the previous item" (oa-move! (- 0 (or (prefix-arg) 1))))
  (cmd org-agenda-goto ("RET" "TAB") "Org agenda: go to the heading of this item" (oa-goto! (oa-item)))
  (cmd org-agenda-show "SPC" "Org agenda: show the heading of this item in another window" (oa-show! (oa-item)))
  (cmd org-agenda-later "f" "Org agenda: go to the next week or day" (oa-shift! (or (prefix-arg) 1)))
  (cmd org-agenda-earlier "b" "Org agenda: go to the previous week or day" (oa-shift! (- 0 (or (prefix-arg) 1))))
  (cmd org-agenda-goto-today "." "Org agenda: go to today"
    (oa-check!)
    (set! oa-kind 'agenda)
    (oa-to-today!)
    (oa-draw!)
    (goto-char! (line-start (or (oa-first-line) 1))))
  (cmd org-agenda-goto-date "j" "Org agenda: go to a date"
    (oa-check!)
    (org-ask-date (tr "Date (2026-12-30, 12/30, +3, fri 15:00…): ")
                  (lambda (d)
                    (set! oa-kind 'agenda)
                    (let ([d (substring d 0 14)]) (set! oa-from (if (= oa-span 7) (oa-week-of d) d)))
                    (oa-draw!))))
  (cmd org-agenda-day-view "d" "Org agenda: show one day" (oa-set-span! 1))
  (cmd org-agenda-week-view "w" "Org agenda: show a week" (oa-set-span! 7))
  (cmd org-agenda-redo ("g" "r") "Org agenda: collect the items again"
    (oa-check!)
    (set! oa-files (org-agenda-files))
    (oa-draw!)
    (message (tr "Collected from {n} files" 'n (length oa-files))))
  (cmd org-agenda-todo "t" "Org agenda: change the TODO word of this item to the next one (with a prefix argument, choose it)"
    (let ([e (oa-item)])
      (if (prefix-arg)
          (completing-read (tr "TODO word: ") (org-todo-words (car (oa-place e)))
                           (lambda (w) (oa-change! e (lambda (h) (org-set-todo! h (if (equal? w "-") #f w))))))
          (oa-change! e (lambda (h) (org-set-todo! h (org-next-todo (org-h h 'todo))))))))
  (cmd org-agenda-priority "," "Org agenda: set the priority of this item (type A, B or C, or SPC to remove it)"
    (oa-item)
    (read-key! (tr "Priority (A, B, C, or SPC for none): ") "org-agenda-priority-with"))
  (cmd org-agenda-priority-with #f "Org agenda: set the priority of this item to the character just typed (used by org-agenda-priority)"
    (let ([p (org-typed-priority)]) (oa-change! (oa-item) (lambda (h) (org-with h 'priority p)))))
  (cmd org-agenda-schedule "C-c C-s" "Org agenda: schedule this item for a date (with a prefix argument, remove it)"
    (oa-plan! "SCHEDULED" (tr "Schedule for (2026-12-30, 12/30, +3, fri 15:00…): ")))
  (cmd org-agenda-deadline "C-c C-d" "Org agenda: set the deadline of this item (with a prefix argument, remove it)"
    (oa-plan! "DEADLINE" (tr "Deadline (2026-12-30, 12/30, +3, fri 15:00…): ")))
  (cmd org-agenda-filter-by-tag "/" "Org agenda: show only the items with a tag (nothing: all the items)"
    (oa-check!)
    (read-string (tr "Tag: ")
                 (lambda (s) (set! oa-tag (if (equal? (trim s) "") #f (trim s))) (oa-draw!))
                 '(history . "org-tags")))
  (cmd org-agenda-to-list "a" "Org agenda: show the agenda" (oa-check!) (oa-open! 'agenda))
  (cmd org-agenda-to-todo "T" "Org agenda: show the list of TODO items" (oa-check!) (oa-open! 'todo)))

;;;###autoload
(define-command! "org-agenda" "Org: choose the agenda of the week (a) or the list of TODO items (t)"
  (lambda () (read-key! (tr "a: agenda of the week, t: TODO items ") "org-agenda-with")))

;;;###autoload
(define-command! "org-agenda-with" "Org: show the list for the character just typed (used by org-agenda)"
  (lambda ()
    (let ([c (or (typed-key) "")])
      (cond [(equal? c "a") (oa-open! 'agenda)]
            [(equal? c "t") (oa-open! 'todo)]
            [else (user-error (tr "a or t, please"))]))))

;;;###autoload
(define-command! "org-agenda-list" "Org: show the agenda of the week (scheduled items, deadlines and dates in the Org files)"
  (lambda () (oa-open! 'agenda)))

;;;###autoload
(define-command! "org-todo-list" "Org: list the TODO items of the Org files"
  (lambda () (oa-open! 'todo)))
