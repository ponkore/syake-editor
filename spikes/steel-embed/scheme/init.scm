;;; ユーザー設定（拡張）の例。コマンドを定義し、M-x やキーバインドから名前で呼ぶ。
;;; ホスト API: point / goto-char / insert / delete-region / buffer-substring / buffer-string
;;;            line-beginning-position / line-end-position / line-count / search-forward
;;;            message / make-marker / marker-position / define-command!

;; 補助関数
(define (current-line)
  (buffer-substring (line-beginning-position) (line-end-position)))

(define (repeat-string s n)
  (if (<= n 0) "" (string-append s (repeat-string s (- n 1)))))

;; 契約つきの関数（引数の検証。clojure.spec に近い使い方）
(define/contract (indent-string n)
  (->/c int? string?)
  (repeat-string " " n))

;; --- コマンド

(define-command! "duplicate-line" "現在の行を複製する"
  (lambda ()
    (let ([text (current-line)])
      (goto-char (line-end-position))
      (insert (string-append "\n" text)))))

(define-command! "indent-line" "現在の行の先頭に空白を 4 つ入れる"
  (lambda ()
    (let ([p (point)])
      (goto-char (line-beginning-position))
      (insert (indent-string 4))
      (goto-char (+ p 4)))))

(define-command! "count-lines" "行数をメッセージに出す"
  (lambda ()
    (message (string-append "行数: " (number->string (line-count))))))

(define-command! "wrap-with-marker" "カーソル位置の前後に印を入れる（Marker の追従を使う）"
  (lambda ()
    (let ([m (make-marker (point) #t)])   ; Right: 挿入されたら後ろへ動く
      (insert "<<")
      (goto-char (marker-position m))
      (insert ">>")
      (marker-position m))))

(define-command! "greet" "挨拶を挿入する（再読み込みの確認用）"
  (lambda () (insert "こんにちは v1")))
