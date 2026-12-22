;;; syake/buffer-list — バッファの一覧（emacs の C-x C-b、list-buffers と Buffer-menu-mode に当たるもの）
;;;
;;; C-x C-b（M-x list-buffers）で *Buffer List* に、最近表示した順にバッファを並べる。C-u C-x C-b なら
;;; ファイルのバッファだけ。列は emacs と同じ:
;;;
;;;   C  . は一覧を開く前のバッファ、D は消す印
;;;   R  % は読み取り専用
;;;   M  * は未保存（ファイルのバッファ）、S は保存する印
;;;   Buffer、Size（バイト）、Mode、File
;;;
;;; 端末の設定の display.nerd_font_available が true なら、Buffer の前にファイルの種類のアイコンを出す（§5-20）。
;;;
;;; キーは emacs の Buffer-menu-mode に合わせた:
;;;
;;;   RET / f   この行のバッファを、このウィンドウに出す
;;;   o         ほかのウィンドウに出して選ぶ        C-o   ほかのウィンドウに出す（選ばない）
;;;   1         このウィンドウだけにして出す
;;;   n / SPC   次の行                              p     前の行
;;;   d / k     消す印を付けて次の行へ              C-d   消す印を付けて前の行へ
;;;   s         保存する印を付けて次の行へ          u     印を外して次の行へ
;;;   DEL       前の行の印を外す                    U     すべての印を外す
;;;   x         印のとおりに保存し、消す
;;;   ~         未保存の印を外す                    %     読み取り専用を切り替える
;;;   T         ファイルのバッファだけを見せるかを切り替える
;;;   g         作り直す                            q     一覧を開く前のバッファに戻る
;;;
;;; init.scm から (require "syake/buffer-list") すると、buffer-list-show を使える。

(provide buffer-list-show)

(define bl-buffer-name "*Buffer List*")

;; 行（2 行目から） → バッファ
(define bl-rows (hash))
;; 印（バッファの名前 → 'delete か 'save）
(define bl-marks (hash))
;; 一覧を開く前のバッファ（q で戻る）と、ファイルのバッファだけを見せるか
(define bl-return #f)
(define bl-files-only #f)

;; 列の幅（emacs と同じ）
(define bl-name-width 19)
(define bl-size-width 7)
(define bl-mode-width 16)

;; ---------------------------------------------------------------------------
;; 文字列
;; ---------------------------------------------------------------------------

(define (bl-spaces n) (if (> n 0) (make-string n #\space) ""))

;; 幅 w に切り詰める（全角は 2 桁と数える）
(define (bl-truncate s w)
  (if (<= (string-width s) w)
      s
      (let loop ([cs (string->list s)] [acc '()] [used 0])
        (let ([cw (if (null? cs) 0 (string-width (string (car cs))))])
          (if (or (null? cs) (> (+ used cw) (- w 1)))
              (string-append (list->string (reverse acc)) "…")
              (loop (cdr cs) (cons (car cs) acc) (+ used cw)))))))

;; 左寄せで幅 w に（足りなければ空白で埋める）
(define (bl-pad s w)
  (let ([t (bl-truncate s w)]) (string-append t (bl-spaces (- w (string-width t))))))

;; 右寄せ
(define (bl-lpad s w) (string-append (bl-spaces (- w (string-width s))) s))

;; ホームのフォルダを ~ にする
(define (bl-abbrev path)
  (let ([home (expand-file-name "~")])
    ;; /home/me2 は /home/me の中ではない（続きが区切りのときだけ）
    (if (and (> (string-length path) (string-length home))
             (equal? (substring path 0 (string-length home)) home)
             (member (string-ref path (string-length home)) '(#\/ #\\)))
        (string-append "~" (substring path (string-length home) (string-length path)))
        path)))

;; ---------------------------------------------------------------------------
;; 描く
;; ---------------------------------------------------------------------------

(define (bl-entries)
  (filter (lambda (b)
            (and (not (equal? (buffer-name b) bl-buffer-name))
                 (or (not bl-files-only) (buffer-file-name b))))
          (buffer-list)))

(define (bl-line b current)
  (let* ([name (buffer-name b)]
         [file (buffer-file-name b)]
         [mark (hash-try-get bl-marks name)]
         [c (cond [(equal? mark 'delete) "D"] [(equal? b current) "."] [else " "])]
         [r (if (buffer-read-only? b) "%" " ")]
         [m (cond [(equal? mark 'save) "S"] [(and file (buffer-modified? b)) "*"] [else " "])]
         [size (number->string (with-current-buffer b (point-max)))])
    (list (string-append " " c r m " ")
          (buffer-icon b)
          (bl-pad name bl-name-width)
          (string-append " " (bl-lpad size bl-size-width) " " (bl-pad (buffer-mode-name b) bl-mode-width) " "
                         (if file (bl-abbrev file) "")))))

;; アイコンの列（(文字 色) か、無ければ #f）
(define (bl-insert-icon! icon)
  (let ([s (point)])
    (insert! (if icon (string-append (car icon) " ") "  "))
    (when (and icon (cadr icon))
      ;; 位置はバイトで数えるので、文字の数を足さずに、入れた後のポイントまで（後ろの空白に色は見えない）
      (put-face! s (point) (list 'face (cadr icon))))))

;; 一覧を描き直す。ポイントは `focus` のバッファの行（無ければ `line` 行目）に置く
(define (bl-draw! current focus line)
  (let ([b (current-buffer)])
    (set-buffer-read-only! b #f)
    (delete-region! (point-min) (point-max))
    (clear-faces!)
    (goto-char! 0)
    (insert! (string-append " CRM " (if (nerd-font-available?) "  " "") (bl-pad "Buffer" bl-name-width) " " (bl-lpad "Size" bl-size-width) " "
                            (bl-pad "Mode" bl-mode-width) " File"))
    (put-face! 0 (point) 'heading)
    (set! bl-rows (hash))
    (let loop ([bs (bl-entries)] [n 2])
      (unless (null? bs)
        (let* ([parts (bl-line (car bs) current)] [s (begin (insert! "\n") (point))])
          (insert! (car parts))
          (when (nerd-font-available?) (bl-insert-icon! (cadr parts)))
          (let ([name-start (point)])
            (insert! (list-ref parts 2))
            ;; ここも、文字の数ではなくポイントまで（名前が日本語でもずれない）
            (put-face! name-start (point) 'bold))
          (insert! (list-ref parts 3))
          (set! bl-rows (hash-insert bl-rows n (car bs)))
          (loop (cdr bs) (+ n 1)))))
    (insert! "\n")
    (set-buffer-read-only! b #t)
    (set-buffer-modified! b #f)
    (let ([target (or (bl-line-of focus) line)])
      (goto-char! (line-start (max 1 (min target (- (line-count) 1))))))))

;; バッファの行（無ければ #f）
(define (bl-line-of b)
  (let loop ([n 2])
    (let ([x (hash-try-get bl-rows n)])
      (cond [(not x) #f] [(equal? x b) n] [else (loop (+ n 1))]))))

(define (bl-current-line) (line-number-at-pos (point)))

;; ポイントの行のバッファ（消えていれば #f）
(define (bl-buffer-at-point)
  (let ([b (hash-try-get bl-rows (bl-current-line))])
    (and b (buffer-live? b) b)))

(define (bl-check!)
  (unless (equal? (buffer-name (current-buffer)) bl-buffer-name)
    (error "バッファの一覧（C-x C-b）の中で使う")))

;; ポイントの行のバッファ。無ければ知らせて #f
(define (bl-target)
  (bl-check!)
  (let ([b (bl-buffer-at-point)])
    (unless b (message "バッファの行ではない（消えたバッファかもしれない。g で作り直す）"))
    b))

(define (bl-redraw! line)
  (bl-draw! bl-return #f line))

;; ---------------------------------------------------------------------------
;; 開く
;; ---------------------------------------------------------------------------

(define (buffer-list-show files-only)
  (let ([cur (current-buffer)] [b (get-buffer-create bl-buffer-name)])
    (unless (equal? cur b) (set! bl-return cur))
    (when (and bl-return (not (buffer-live? bl-return))) (set! bl-return #f))
    (set! bl-files-only files-only)
    (set! bl-marks (hash))
    (switch-to-buffer! b)
    (buffer-disable-undo! b)
    (set-buffer-mode! b "buffer-menu-mode")
    (bl-draw! bl-return bl-return 2)))

;;;###autoload
(define-command! "list-buffers" "バッファの一覧を見せる（C-u ならファイルのバッファだけ）"
  (lambda () (buffer-list-show (and (prefix-arg) #t))))

;; ---------------------------------------------------------------------------
;; コマンド
;; ---------------------------------------------------------------------------

(define-command! "Buffer-menu-this-window" "この行のバッファを、このウィンドウに出す"
  (lambda () (let ([b (bl-target)]) (when b (switch-to-buffer! b)))))

(define-command! "Buffer-menu-other-window" "この行のバッファを、ほかのウィンドウに出して選ぶ"
  (lambda () (let ([b (bl-target)]) (when b (pop-to-buffer! b)))))

(define-command! "Buffer-menu-switch-other-window" "この行のバッファを、ほかのウィンドウに出す（選ばない）"
  (lambda () (let ([b (bl-target)]) (when b (display-buffer b)))))

(define-command! "Buffer-menu-1-window" "このウィンドウだけにして、この行のバッファを出す"
  (lambda ()
    (let ([b (bl-target)])
      (when b
        (delete-other-windows! (selected-window))
        (switch-to-buffer! b)))))

;; 印を付けて（外して）、n 行動く
(define (bl-mark! mark step)
  (let ([b (bl-target)] [line (bl-current-line)])
    (when b
      (set! bl-marks (if mark (hash-insert bl-marks (buffer-name b) mark) (hash-remove bl-marks (buffer-name b))))
      (bl-redraw! (+ line step)))))

(define-command! "Buffer-menu-delete" "消す印を付けて次の行へ" (lambda () (bl-mark! 'delete 1)))
(define-command! "Buffer-menu-delete-backwards" "消す印を付けて前の行へ" (lambda () (bl-mark! 'delete -1)))
(define-command! "Buffer-menu-save" "保存する印を付けて次の行へ" (lambda () (bl-mark! 'save 1)))
(define-command! "Buffer-menu-unmark" "印を外して次の行へ" (lambda () (bl-mark! #f 1)))

(define-command! "Buffer-menu-backup-unmark" "前の行の印を外す"
  (lambda ()
    (bl-check!)
    (let ([line (- (bl-current-line) 1)])
      (when (>= line 2)
        (goto-char! (line-start line))
        (bl-mark! #f 0)))))

(define-command! "Buffer-menu-unmark-all" "すべての印を外す"
  (lambda ()
    (bl-check!)
    (set! bl-marks (hash))
    (bl-redraw! (bl-current-line))))

(define-command! "Buffer-menu-execute" "印のとおりに保存し、消す"
  (lambda ()
    (bl-check!)
    (let ([line (bl-current-line)] [errors '()] [killed 0] [saved 0])
      (for-each
       (lambda (b)
         (let ([mark (hash-try-get bl-marks (buffer-name b))])
           (cond
             [(equal? mark 'save)
              (if (buffer-file-name b)
                  (begin (save-buffer! b) (set! saved (+ saved 1)))
                  (set! errors (cons (string-append (buffer-name b) " はファイルのバッファではない") errors)))]
             [(equal? mark 'delete)
              (let ([name (buffer-name b)])
                (if (and (buffer-file-name b) (buffer-modified? b))
                    (set! errors (cons (string-append name " は未保存なので消さない") errors))
                    (begin
                      (when (equal? b bl-return) (set! bl-return #f))
                      (kill-buffer! b)
                      (set! killed (+ killed 1)))))])))
       (bl-entries))
      (set! bl-marks (hash))
      (bl-redraw! line)
      (message (if (null? errors)
                   (string-append "保存 " (number->string saved) "、消した " (number->string killed))
                   (car errors))))))

(define-command! "Buffer-menu-not-modified" "未保存の印を外す（保存はしない）"
  (lambda ()
    (let ([b (bl-target)])
      (when b
        (set-buffer-modified! b #f)
        (bl-redraw! (bl-current-line))))))

(define-command! "Buffer-menu-toggle-read-only" "読み取り専用を切り替える"
  (lambda ()
    (let ([b (bl-target)])
      (when b
        (set-buffer-read-only! b (not (buffer-read-only? b)))
        (bl-redraw! (bl-current-line))))))

(define-command! "Buffer-menu-toggle-files-only" "ファイルのバッファだけを見せるかを切り替える"
  (lambda ()
    (bl-check!)
    (set! bl-files-only (not bl-files-only))
    (bl-redraw! 2)
    (message (if bl-files-only "ファイルのバッファだけを見せる" "すべてのバッファを見せる"))))

(define-command! "revert-buffer-list" "一覧を作り直す"
  (lambda ()
    (bl-check!)
    (bl-redraw! (bl-current-line))))

(define-command! "Buffer-menu-quit" "一覧を開く前のバッファに戻る"
  (lambda ()
    (bl-check!)
    (let ([back (and bl-return (buffer-live? bl-return) bl-return)])
      (switch-to-buffer! (or back (other-buffer))))))

(define-mode! "buffer-menu-mode" "Buffer Menu"
  '(("RET" "Buffer-menu-this-window") ("f" "Buffer-menu-this-window")
    ("o" "Buffer-menu-other-window") ("C-o" "Buffer-menu-switch-other-window")
    ("1" "Buffer-menu-1-window")
    ("n" "next-line") ("SPC" "next-line") ("p" "previous-line")
    ("d" "Buffer-menu-delete") ("k" "Buffer-menu-delete") ("C-d" "Buffer-menu-delete-backwards")
    ("s" "Buffer-menu-save") ("u" "Buffer-menu-unmark") ("DEL" "Buffer-menu-backup-unmark")
    ("U" "Buffer-menu-unmark-all")
    ("x" "Buffer-menu-execute")
    ("~" "Buffer-menu-not-modified") ("%" "Buffer-menu-toggle-read-only")
    ("T" "Buffer-menu-toggle-files-only")
    ("g" "revert-buffer-list")
    ("q" "Buffer-menu-quit")))
