;;; syake/truncate — 長い行を折り返すかどうかの切り替えと、横送り
;;;
;;; 折り返さずに描くことと、ポイントが見えるように横にずらすことは Rust が受け持つ。ここにはコマンドを置く。
;;;
;;;   C-x x t  折り返すかどうかを切り替える（このバッファだけ。数引数が正なら折り返さない、0 か負なら折り返す）
;;;   C-x <    右側の続きを見る（emacs の scroll-left。数引数なら、その桁だけ）
;;;   C-x >    左へ戻る（scroll-right）
;;;
;;;   M-x toggle-word-wrap  折り返すときに、単語の切れ目で折り返すかを切り替える（このバッファだけ）
;;;
;;; いつも折り返さないようにするには、設定 editor.truncate_lines に書く（言語やモードごとにも書ける）。
;;;
;;; ホスト API: (window-truncates? w) (window-hscroll w) (set-window-hscroll! w 桁)
;;; 送る量を変えるには、init.scm で自分のコマンドを作る:
;;;
;;;   (define-command! "scroll-left-a-little" "右側の続きを 10 桁だけ見る"
;;;     (lambda ()
;;;       (let ([w (selected-window)])
;;;         (set-window-hscroll! w (+ (window-hscroll w) 10)))))

;;;###autoload
(define-command! "toggle-truncate-lines" "Toggle whether long lines of this buffer are folded or cut at the edge of the window (a positive prefix argument cuts them)"
  (lambda ()
    (let* ([b (current-buffer)]
           [w (selected-window)]
           [n (prefix-arg)]
           [on (if n (> n 0) (not (window-truncates? w)))])
      (when (csv-align? b)
        (user-error (tr "Aligned CSV is never folded (M-x csv-align-mode turns the alignment off)")))
      (set-buffer-setting! b "editor.truncate_lines" on)
      ;; 埋め込みの端末は、設定によらず折り返す
      (when (and on (not (window-truncates? w)))
        (set-buffer-setting! b "editor.truncate_lines" 'default)
        (user-error (tr "Lines are always folded in a terminal buffer")))
      (message (if on
                   (tr "Long lines are cut at the edge (C-x < and C-x > scroll sideways)")
                   (tr "Long lines are folded"))))))

;;;###autoload
(define-command! "toggle-word-wrap" "Toggle whether long lines of this buffer are folded at word boundaries (a positive prefix argument turns it on)"
  (lambda ()
    (let* ([b (current-buffer)]
           [n (prefix-arg)]
           [on (if n (> n 0) (not (buffer-setting b "editor.word_wrap")))])
      (when (window-truncates? (selected-window))
        (user-error (tr "Lines are not folded here (C-x x t folds them)")))
      (set-buffer-setting! b "editor.word_wrap" on)
      (message (if on (tr "Folding at word boundaries") (tr "Folding at the edge of the window"))))))

;; 右へ `dir`（1 か -1）の向きに送る。量は、数引数か、ウィンドウの幅より 2 桁少ない数（emacs と同じ）
(define (tl-scroll! dir)
  (let* ([w (selected-window)]
         [old (window-hscroll w)]
         [n (or (prefix-arg) (max 1 (- (window-width w) 2)))])
    (unless (window-truncates? w)
      (user-error (tr "Long lines are folded here (C-x x t cuts them at the edge)")))
    (when (= old (set-window-hscroll! w (+ old (* dir n))))
      (user-error (if (> (* dir n) 0) (tr "No more text on the right") (tr "No more text on the left"))))))

;;;###autoload
(define-command! "scroll-left" "Scroll the text to the left, to show more on the right (by the window width, or by the prefix argument)"
  (lambda () (tl-scroll! 1)))

;;;###autoload
(define-command! "scroll-right" "Scroll the text to the right, to show more on the left (by the window width, or by the prefix argument)"
  (lambda () (tl-scroll! -1)))
