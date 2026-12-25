;;; syake/csv — CSV / TSV のコマンド（docs/concept-r4.md §5-22）
;;;
;;; .csv / .tsv / .tab のファイルを開くと、列をそろえて見せる（見た目だけ。中身は変えない）。そろえて描くのは
;;; Rust の側で、ここにはコマンドを置く。名前は emacs の csv-mode に合わせた。
;;;
;;;   TAB / S-TAB              次の項目、前の項目へ（行の端なら、次の行の始め、前の行の終わりの項目へ）
;;;   M-x csv-align-mode       列をそろえるかを切り替える（ほかの名前のファイルでも使える）
;;;   M-x csv-header-line      1 行目を上に固定するかを切り替える
;;;   M-x csv-set-separator    区切りの文字を変える（始めは 1 行目から , TAB ; | のどれかを推測する）
;;;
;;; ホスト API: (csv-align? b) (set-csv-align! b #t) (csv-header? b) (set-csv-header! b #t)
;;; (csv-separator b)（CSV でなければ #f） (set-csv-separator! b ";")（#f なら推測し直す）
;;; (csv-fields 行)（いまのバッファの、行の項目の (始め 終わり) のリスト）

(provide csv-goto-field)

(define (csv-check!)
  (unless (csv-separator (current-buffer))
    (error (tr "Not a CSV buffer (M-x csv-align-mode aligns the columns)"))))

;; 行 `line` の `n` 番目（0 から。負なら最後）の項目の始めへ
(define (csv-goto-field line n)
  (let* ([fs (csv-fields line)]
         [last (- (length fs) 1)])
    (goto-char! (car (list-ref fs (if (or (< n 0) (> n last)) last n))))))

;; ポイントのある項目の番号（0 から）
(define (csv-field-index line)
  (let loop ([fs (csv-fields line)] [i 0])
    (if (or (null? (cdr fs)) (<= (point) (cadr (car fs))))
        i
        (loop (cdr fs) (+ i 1)))))

(define (csv-move dir)
  (csv-check!)
  (let* ([line (line-number-at-pos (point))]
         [i (csv-field-index line)]
         [n (length (csv-fields line))])
    (cond
      [(> dir 0)
       (cond [(< (+ i 1) n) (csv-goto-field line (+ i 1))]
             [(< line (line-count)) (csv-goto-field (+ line 1) 0)]
             [else (error (tr "Last field"))])]
      ;; 項目の途中なら、まずその項目の始めへ
      [(> (point) (car (list-ref (csv-fields line) i))) (csv-goto-field line i)]
      [(> i 0) (csv-goto-field line (- i 1))]
      [(> line 1) (csv-goto-field (- line 1) -1)]
      [else (error (tr "First field"))])))

;; 数引数の数だけ動く（負なら逆へ）
(define (csv-move-times dir)
  (let* ([n (or (prefix-arg) 1)] [d (if (< n 0) (- dir) dir)])
    (let loop ([k (abs n)])
      (when (> k 0)
        (csv-move d)
        (loop (- k 1))))))

;;;###autoload
(define-command! "csv-forward-field" "Go to the next CSV field (at the end of a row, to the first field of the next row)"
  (lambda () (csv-move-times 1)))

;;;###autoload
(define-command! "csv-backward-field" "Go to the previous CSV field (inside a field, to its beginning)"
  (lambda () (csv-move-times -1)))

;;;###autoload
(define-command! "csv-align-mode" "Toggle aligning CSV / TSV columns (display only; the text does not change)"
  (lambda ()
    (let* ([b (current-buffer)] [on (not (csv-align? b))])
      (set-csv-align! b on)
      (message (if on (tr "Aligning the columns") (tr "Not aligning the columns"))))))

;;;###autoload
(define-command! "csv-header-line" "Toggle keeping the first CSV row at the top of the window"
  (lambda ()
    (csv-check!)
    (let* ([b (current-buffer)] [on (not (csv-header? b))])
      (set-csv-header! b on)
      (message (if on (tr "Keeping the first line at the top") (tr "Not keeping the first line at the top"))))))

;;;###autoload
(define-command! "csv-set-separator" "Change the CSV separator (empty guesses it again from the first row)"
  (lambda ()
    (let ([b (current-buffer)])
      (read-string (tr "Delimiter (tab for TAB; empty: guess): ")
                   (lambda (s)
                     (set-csv-separator! b (cond [(equal? s "") #f]
                                                 [(equal? (string-downcase s) "tab") "\t"]
                                                 [else s]))
                     (let ([now (csv-separator b)])
                       (message (tr "Delimiter: {text}" 'text (if (equal? now "\t") "TAB" now)))))
                   '(category . "csv")))))
