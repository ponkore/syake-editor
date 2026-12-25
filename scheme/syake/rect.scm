;;; syake/rect — 矩形編集（emacs の rect.el。docs/concept-r4.md §5-1、§10-6 の 2）
;;;
;;; ポイントとマークを向かい合う角とする矩形を扱う。桁は表示の幅（タブと全角の文字も数える）。
;;; キーは emacs と同じ:
;;;
;;;   C-x r k    kill-rectangle          矩形を消して覚える
;;;   C-x r M-w  copy-rectangle-as-kill  矩形を覚える（消さない）
;;;   C-x r d    delete-rectangle        矩形を消す（覚えない）
;;;   C-x r y    yank-rectangle          覚えた矩形を、ポイントを左上の角にして入れる
;;;   C-x r o    open-rectangle          矩形の所に空白を入れ、文字を右へずらす
;;;   C-x r c    clear-rectangle         矩形を空白にする
;;;   C-x r t    string-rectangle        矩形の各行を、入れた文字列で置き換える
;;;   C-x r N    rectangle-number-lines  矩形の左に、行の番号を入れる
;;;
;;; C-x SPC（rectangle-mark-mode。組み込み）で矩形を選ぶと、選んでいる矩形に色が付き、その間は C-w（kill）、
;;; M-w（覚える）、DEL / C-d（消す）、C-t（置き換え）、C-o（開く）が矩形に効く。矩形のコマンドを使うと、選択を解く。
;;; 選んでいる間のポイントの桁は、上下に動いて保っている桁（短い行を通っても、矩形の幅を保つ。emacs と同じ）。
;;;
;;; 覚えた矩形は (killed-rectangle)（行の文字列のリスト。幅のそろうように右を空白で埋める）。kill ring にも、行を
;;; 改行でつないだものを入れる（C-y で、ふつうの文字として貼れる。OS のクリップボードにも入る）。
;;;
;;; 自分で矩形のコマンドを作るには、init.scm で (require "syake/rect") し、rect-bounds（矩形の行と桁）、
;;; rect-for-each!（矩形の各行の始めと終わりの位置で関数を呼ぶ）、rect-extract を使う。例:
;;;
;;;   (require "syake/rect")
;;;   ;; 矩形の中の文字を大文字にする
;;;   (define-command! "upcase-rectangle" "矩形を大文字にする"
;;;     (lambda ()
;;;       (rect-for-each!
;;;        (lambda (line s e)
;;;          (replace-region! s e (string-upcase (buffer-substring s e)))))))

(provide killed-rectangle
         rect-bounds
         rect-for-each!
         rect-extract
         rect-insert-lines!)

;; 覚えた矩形（行の文字列のリスト）。外からは (killed-rectangle) で読む（provide した変数を set! しても、
;; require した側には伝わらないので）
(define rect-killed '())
(define (killed-rectangle) rect-killed)

(define (rect-spaces n) (if (> n 0) (make-string n #\space) ""))

;; 矩形: (上の行 下の行 左の桁 右の桁)。行は 1 から
(define (rect-bounds)
  (let ([m (mark)])
    (when (not m)
      (error (tr "The mark is not set (set it with C-SPC; the mark and point are the corners of the rectangle)")))
    (let* ([p (point)]
           [lp (line-number-at-pos p)]
           [lm (line-number-at-pos m)]
           ;; 矩形を選んでいれば、上下に動いて保っている桁も見る（描いている矩形と同じにする）
           [cp (if (rectangle-mark-active?) (max (column-at p) (or (goal-column) 0)) (column-at p))]
           [cm (column-at m)])
      (list (min lp lm) (max lp lm) (min cp cm) (max cp cm)))))

;; 行の終わりの桁
(define (rect-line-end-column line) (column-at (line-end line)))

;; 矩形の各行で (f 行 始めの位置 終わりの位置) を呼ぶ（上から順に。位置は呼ぶ直前に求めるので、f は
;; その行を編集してよい）
(define (rect-for-each! f)
  (let* ([b (rect-bounds)]
         [top (list-ref b 0)]
         [bottom (list-ref b 1)]
         [left (list-ref b 2)]
         [right (list-ref b 3)])
    (let loop ([l top])
      (when (<= l bottom)
        (f l (pos-at-column l left) (pos-at-column l right))
        (loop (+ l 1))))))

;; 行 l の、桁 left から right までの文字（幅 right - left になるように空白で埋める。行が短ければ空白だけ。
;; 全角の文字が左の桁をまたげば、その文字は入れず、空白で埋める）
(define (rect-cut-line l left right)
  (let* ([s (pos-at-column l left)]
         [e (pos-at-column l right)]
         [sc (column-at s)])
    (if (< sc left)
        (rect-spaces (- right left))
        (let ([text (buffer-substring s e)]
              [pad (- sc left)])
          (string-append (rect-spaces pad) text (rect-spaces (- right left pad (string-width text))))))))

;; 矩形の中の文字（行のリスト）
(define (rect-extract)
  (let* ([b (rect-bounds)]
         [left (list-ref b 2)]
         [right (list-ref b 3)])
    (let loop ([l (list-ref b 1)] [acc '()])
      (if (< l (list-ref b 0))
          acc
          (loop (- l 1) (cons (rect-cut-line l left right) acc))))))

;; ポイントを矩形の左上の角へ
(define (rect-goto-corner b)
  (goto-char! (pos-at-column (list-ref b 0) (list-ref b 2))))

;; 行 l の桁 col へ（行が短ければ、空白で埋める）。その位置を返す
(define (rect-move-to-column! l col)
  (let* ([s (pos-at-column l col)]
         [sc (column-at s)])
    (if (< sc col)
        (begin
          (goto-char! s)
          (insert! (rect-spaces (- col sc)))
          (point))
        s)))

;; 行のリストを、ポイントの桁から下へ 1 行ずつ入れる（行が足りなければ足し、短い行は空白で埋める）。
;; ポイントは最後の行に入れた文字の後ろ
(define (rect-insert-lines! lines)
  (let* ([p (point)]
         [l0 (line-number-at-pos p)]
         [col (column-at p)])
    (let loop ([ls lines] [l l0])
      (when (not (null? ls))
        (when (> l (line-count))
          (goto-char! (point-max))
          (insert! "\n"))
        (goto-char! (rect-move-to-column! l col))
        (insert! (car ls))
        (loop (cdr ls) (+ l 1))))))

(define (rect-join lines)
  (if (null? lines)
      ""
      (let loop ([ls (cdr lines)] [acc (car lines)])
        (if (null? ls) acc (loop (cdr ls) (string-append acc "\n" (car ls)))))))

(define (rect-remember! lines)
  (set! rect-killed lines)
  (kill-new (rect-join lines)))

;; 矩形の文字を消す
(define (rect-delete!)
  (rect-for-each! (lambda (l s e) (when (< s e) (delete-region! s e)))))

;;;###autoload
(define-command! "kill-rectangle" "Kill the rectangle (C-x r y yanks it; it also goes to the kill ring)"
  (lambda ()
    (let ([b (rect-bounds)]
          [lines (rect-extract)])
      (rect-remember! lines)
      (rect-delete!)
      (rect-goto-corner b)
      (deactivate-mark!)
      (message (tr "Killed the rectangle ({n} lines)" 'n (length lines))))))

;;;###autoload
(define-command! "copy-rectangle-as-kill" "Copy the rectangle (it also goes to the kill ring)"
  (lambda ()
    (let ([lines (rect-extract)])
      (rect-remember! lines)
      (deactivate-mark!)
      (message (tr "Copied the rectangle ({n} lines)" 'n (length lines))))))

;;;###autoload
(define-command! "delete-rectangle" "Delete the rectangle (without copying it)"
  (lambda ()
    (let ([b (rect-bounds)])
      (rect-delete!)
      (rect-goto-corner b)
      (deactivate-mark!))))

;;;###autoload
(define-command! "yank-rectangle" "Yank the last killed rectangle with its top left corner at point"
  (lambda ()
    (when (null? rect-killed)
      (error (tr "No rectangle has been killed (C-x r k or C-x r M-w saves one)")))
    (let ([p (point)])
      (rect-insert-lines! rect-killed)
      (set-mark! p))))

;;;###autoload
(define-command! "open-rectangle" "Insert blank space in the rectangle, shifting text right (lines that end before the rectangle are left alone)"
  (lambda ()
    (let* ([b (rect-bounds)]
           [w (- (list-ref b 3) (list-ref b 2))])
      (rect-for-each!
       (lambda (l s e)
         (when (> (rect-line-end-column l) (list-ref b 2))
           (goto-char! s)
           (insert! (rect-spaces w)))))
      (rect-goto-corner b)
      (deactivate-mark!))))

;;;###autoload
(define-command! "clear-rectangle" "Blank out the rectangle (lines that end inside it are cut at its left edge)"
  (lambda ()
    (let* ([b (rect-bounds)]
           [right (list-ref b 3)])
      (rect-for-each!
       (lambda (l s e)
         (when (< s e)
           (let ([past (> (rect-line-end-column l) right)]
                 [w (- (column-at e) (column-at s))])
             (replace-region! s e (if past (rect-spaces w) ""))))))
      (rect-goto-corner b)
      (deactivate-mark!))))

;;;###autoload
(define-command! "string-rectangle" "Replace each line of the rectangle with a string (empty deletes the rectangle)"
  (lambda ()
    (let ([b (rect-bounds)])
      (read-string (tr "Replace the rectangle with: ")
                   (lambda (str)
                     (let loop ([l (list-ref b 0)])
                       (when (<= l (list-ref b 1))
                         (let* ([s (rect-move-to-column! l (list-ref b 2))]
                                [e (pos-at-column l (list-ref b 3))])
                           (replace-region! s (max s e) str))
                         (loop (+ l 1))))
                     (rect-goto-corner b)
                     (deactivate-mark!))
                   '(history . "string-rectangle")))))

;;;###autoload
(define-command! "rectangle-number-lines" "Insert line numbers along the left edge of the rectangle, starting from 1 or the prefix argument"
  (lambda ()
    (let* ([b (rect-bounds)]
           [first (or (prefix-arg) 1)]
           [last (+ first (- (list-ref b 1) (list-ref b 0)))]
           [w (string-length (number->string last))])
      (let loop ([l (list-ref b 0)] [n first])
        (when (<= l (list-ref b 1))
          (let* ([s (rect-move-to-column! l (list-ref b 2))]
                 [num (number->string n)])
            (goto-char! s)
            (insert! (string-append (rect-spaces (- w (string-length num))) num " ")))
          (loop (+ l 1) (+ n 1))))
      (rect-goto-corner b)
      (deactivate-mark!))))
