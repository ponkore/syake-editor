;;; syake/minibuffer — ミニバッファを Scheme から変える（注記、キー、フック）
;;;
;;; ミニバッファ（C-x C-f、C-x b、M-x、拡張の completing-read など）の読み書きそのものは Rust が
;;; 受け持ち、拡張はそこに差し込む。差し込める所は 3 つ（§5-1）:
;;;
;;;   注記    (set-annotation-function! 'カテゴリ f) — 候補の右に薄く出す文字列を作る。描くたびに、
;;;           見えている候補のぶんだけ呼ばれる。バッファは変えられない（読むだけ）
;;;   キー    (set-minibuffer-keymap! 'カテゴリ "モードの名前") — そのミニバッファだけのキー。
;;;           組み込みのキーより先に引くので、RET や TAB も奪える（自己責任）
;;;   フック  (add-hook! 'minibuffer-setup f) / (add-hook! 'minibuffer-change f) / (add-hook! 'minibuffer-exit f)
;;;           change は入力が変わるたびに動く（例は syake/keyhelp の絞り込み）
;;;
;;; カテゴリは、組み込みのミニバッファなら file / buffer / command / line / coding / replace /
;;; shell / eval / rename / xref / conflict / shell-history / send-target / pane、拡張の
;;; completing-read / read-string なら '(category . "名前") で決めたもの（既定は ext）。
;;; (set-minibuffer-keymap! #f "モード") なら、どのミニバッファにも効く。
;;;
;;; init.scm から:
;;;
;;;   (require "syake/minibuffer")
;;;   (minibuffer-setup-keys!)                      ; 下の既定のキー（M-i、C-c C-f、C-c C-w）
;;;   (minibuffer-annotate-buffers!)                ; C-x b の候補に、ファイルのパスを出す
;;;
;;; 自分で足すなら:
;;;
;;;   (define-command! "my-mb-today" "今日の日付を入れる"
;;;     (lambda () (set-minibuffer-contents! (string-append (minibuffer-contents) "2026-12-21"))))
;;;   (define-mode! "my-minibuffer-mode" "" '(("M-t" "my-mb-today")))
;;;   (set-minibuffer-keymap! #f "my-minibuffer-mode")

(provide minibuffer-setup-keys!
         minibuffer-annotate-buffers!
         minibuffer-insert-word!
         minibuffer-insert-file-name!
         minibuffer-insert-buffer-name!)

;; ---------------------------------------------------------------------------
;; 入力に足す
;; ---------------------------------------------------------------------------

;; ミニバッファの入力の後ろに s を足す（ミニバッファが開いていなければ何もしない）
(define (mb-append! s)
  (when (and (minibuffer-active?) (string? s) (not (equal? s "")))
    (set-minibuffer-contents! (string-append (minibuffer-contents) s))))

;; M-i: ポイントの所の単語を入れる（emacs の M-n が「その場のもの」を出すのに当たる）
(define (minibuffer-insert-word!)
  (let ([w (word-at-point)])
    (if w (mb-append! w) (message "ポイントの所に単語が無い"))))

;; C-c C-f: いまのバッファのファイルの名前（パス）を入れる
(define (minibuffer-insert-file-name!)
  (let ([f (buffer-file-name (current-buffer))])
    (if f (mb-append! f) (message "ファイルのバッファではない"))))

;; C-c C-w: いまのバッファの名前を入れる
(define (minibuffer-insert-buffer-name!)
  (mb-append! (buffer-name (current-buffer))))

(define-command! "minibuffer-insert-word" "ポイントの所の単語を、ミニバッファに入れる"
  (lambda () (minibuffer-insert-word!)))
(define-command! "minibuffer-insert-file-name" "いまのバッファのファイルの名前を、ミニバッファに入れる"
  (lambda () (minibuffer-insert-file-name!)))
(define-command! "minibuffer-insert-buffer-name" "いまのバッファの名前を、ミニバッファに入れる"
  (lambda () (minibuffer-insert-buffer-name!)))

(define-mode! "minibuffer-mode" ""
  '(("M-i" "minibuffer-insert-word")
    ("C-c C-f" "minibuffer-insert-file-name")
    ("C-c C-w" "minibuffer-insert-buffer-name")))

;; どのミニバッファでも、上のキーを使えるようにする
(define (minibuffer-setup-keys!)
  (set-minibuffer-keymap! #f "minibuffer-mode"))

;;;###autoload
(define-command! "minibuffer-setup-keys" "ミニバッファに、syake/minibuffer の既定のキーを付ける"
  (lambda ()
    (minibuffer-setup-keys!)
    (message "ミニバッファのキー（M-i、C-c C-f、C-c C-w）を付けた")))

;; ---------------------------------------------------------------------------
;; 注記
;; ---------------------------------------------------------------------------

;; C-x b / C-x k の候補に、ファイルのパス（無ければ空）を出す
(define (minibuffer-annotate-buffers!)
  (set-annotation-function!
   'buffer
   (lambda (name)
     (let ([b (get-buffer name)])
       (if b (or (buffer-file-name b) "") "")))))

;;;###autoload
(define-command! "minibuffer-annotate-buffers" "C-x b の候補に、ファイルのパスを出す"
  (lambda ()
    (minibuffer-annotate-buffers!)
    (message "バッファの候補に、ファイルのパスを出すようにした")))
