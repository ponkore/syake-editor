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
;;;   (define-mode my-minibuffer-mode ""
;;;     (cmd my-mb-today "M-t" "今日の日付を入れる"
;;;       (set-minibuffer-contents! (string-append (minibuffer-contents) "2026-12-21"))))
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
    (if w (mb-append! w) (message (tr "No word at point")))))

;; C-c C-f: いまのバッファのファイルの名前（パス）を入れる
(define (minibuffer-insert-file-name!)
  (let ([f (buffer-file-name (current-buffer))])
    (if f (mb-append! f) (message (tr "This buffer is not visiting a file")))))

;; C-c C-w: いまのバッファの名前を入れる
(define (minibuffer-insert-buffer-name!)
  (mb-append! (buffer-name (current-buffer))))

(define-mode minibuffer-mode ""
  (doc "Keys that insert things from the current buffer into the minibuffer (M-x minibuffer-setup-keys adds them).")
  (cmd minibuffer-insert-word "M-i" "Insert the word at point into the minibuffer" (minibuffer-insert-word!))
  (cmd minibuffer-insert-file-name "C-c C-f" "Insert the current buffer's file name into the minibuffer"
    (minibuffer-insert-file-name!))
  (cmd minibuffer-insert-buffer-name "C-c C-w" "Insert the current buffer's name into the minibuffer"
    (minibuffer-insert-buffer-name!)))

;; どのミニバッファでも、上のキーを使えるようにする
(define (minibuffer-setup-keys!)
  (set-minibuffer-keymap! #f "minibuffer-mode"))

;;;###autoload
(define-command! "minibuffer-setup-keys" "Set up the default syake/minibuffer keys in the minibuffer"
  (lambda ()
    (minibuffer-setup-keys!)
    (message (tr "Added the minibuffer keys (M-i, C-c C-f, C-c C-w)"))))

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
(define-command! "minibuffer-annotate-buffers" "Show file paths next to the C-x b candidates"
  (lambda ()
    (minibuffer-annotate-buffers!)
    (message (tr "Buffer candidates now show the paths of the files"))))
