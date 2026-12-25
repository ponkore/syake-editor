;;; syake/vterm — 埋め込みの端末を開くコマンド（docs/concept-r4.md §5-23）
;;;
;;; 端末そのもの（PTY、画面、キーの送り方、コピーモード）は Rust の側で、ここには「何を、どこで、どの名前で開くか」を置く。
;;;
;;;   M-x vterm                既定のシェルの端末を出す（*vterm* が動いていれば、それを表示する）
;;;   C-u M-x vterm            シェルを候補から選んで、新しい端末を開く
;;;   M-x vterm-other-window   vterm と同じことを、ほかのウィンドウで
;;;   M-x vterm-project        プロジェクトのルートで開く（*vterm(名前)*。C-u でシェルを選ぶ）
;;;   M-x vterm-run            コマンドを端末で動かす（*コマンド*。終わっても、出力を残す）
;;;
;;; シェルの候補と既定は、設定の [terminal] に OS ごとに書く（macos_shell / macos_shells、linux_…、windows_…）。
;;;
;;; 決まったコマンドを端末で開くコマンドは、init.scm に次のように書ける:
;;;
;;;   (require "syake/vterm")
;;;   (define-command! "lazygit" "lazygit をプロジェクトのルートで開く"
;;;     (lambda () (vterm-app "*lazygit*" "lazygit" (project-root))))
;;;
;;; ホスト API: (start-terminal! 名前 コマンド ディレクトリか#f 閉じるか) (terminal-shells) (terminal-buffer? b)
;;; (terminal-running? b) (terminal-command b) (terminal-title b) (terminal-directory b) (terminal-exit-code b)
;;; (terminal-mode b) (set-terminal-mode! "copy") (terminal-send-string b s) (terminal-paste b s)
;;; (terminal-send-key b "C-c")。フック: terminal-start、terminal-exit、terminal-title、terminal-directory

(provide vterm-open vterm-app vterm-select-shell)

;; 名前 `name` の、動いている端末のバッファ（無ければ #f）
(define (vterm-running name)
  (let ([b (get-buffer name)])
    (and b (terminal-buffer? b) (terminal-running? b) b)))

;; シェルを候補から選び、選んだもの（コマンドの行）で `f` を呼ぶ。一覧に無いものを打ってもよい
(define (vterm-select-shell f)
  (let ([shells (terminal-shells)])
    (completing-read (tr "Shell (default {name}): " 'name (car shells))
                     (cons (cons (car shells) (tr "default")) (cdr shells))
                     (lambda (s) (f (if (equal? (trim s) "") (car shells) s)))
                     (cons 'default (car shells))
                     (cons 'history "vterm-shell")
                     (cons 'category "vterm-shell")
                     '(require-match . #f))))

;; `name` の端末を出す。`select` なら、シェルを選んで新しく開く
(define (vterm-open name dir select)
  (cond
    [select (vterm-select-shell (lambda (sh) (start-terminal! name sh dir 'default)))]
    [(vterm-running name) => switch-to-buffer!]
    [else (start-terminal! name (car (terminal-shells)) dir 'default)]))

;; コマンド `command` を、`name` の端末で動かす（動いていれば表示する）
(define (vterm-app name command dir)
  (let ([b (vterm-running name)])
    (if b (switch-to-buffer! b) (start-terminal! name command dir 'default))))

;;;###autoload
(define-command! "vterm" "Run a shell in a terminal (showing it if it is running; C-u chooses a shell and opens a new one)"
  (lambda () (vterm-open "*vterm*" #f (prefix-arg))))

;; `w` の次のウィンドウ（最後なら最初の）
(define (vterm-next-window w)
  (let loop ([ws (window-list)])
    (cond [(null? (cdr ws)) (car (window-list))]
          [(equal? (car ws) w) (cadr ws)]
          [else (loop (cdr ws))])))

;;;###autoload
(define-command! "vterm-other-window" "Same as vterm, in another window (C-u chooses a shell)"
  (lambda ()
    (let ([dir (default-directory)] [select (prefix-arg)] [here (selected-window)])
      (select-window! (if (= (length (window-list)) 1) (split-window! here 'below) (vterm-next-window here)))
      (vterm-open "*vterm*" dir select))))

;;;###autoload
(define-command! "vterm-project" "Open a terminal at the project root (C-u chooses a shell and opens a new one)"
  (lambda ()
    (let ([root (project-root)])
      (unless root (error (tr "Not in a project")))
      (vterm-open (string-append "*vterm(" (file-name-nondirectory root) ")*") root (prefix-arg)))))

;;;###autoload
(define-command! "vterm-run" "Run a command in a terminal (its output stays after it exits)"
  (lambda ()
    (read-string (tr "Command to run in a terminal: ")
                 (lambda (s)
                   (when (equal? (trim s) "") (error (tr "The command is empty")))
                   (start-terminal! (string-append "*" (trim s) "*") s #f #f))
                 (cons 'history "vterm-run"))))
