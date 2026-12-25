;;; syake/shell — M-x shell（comint）を Scheme から変える
;;;
;;; PTY で動かすこと、出力を写すこと、プロンプトの印は Rust が受け持ち（§5-6）、拡張はそこに差し込む。
;;; 差し込める所:
;;;
;;;   キー    define-minor-mode で作ったモードを、シェルのバッファに重ねて付ける（下の shell-mode）。
;;;           モードのキーは組み込みの comint のキーより先に引くので、RET も奪える（自己責任）
;;;   フック  comint-start（バッファ、プログラムの名前）、comint-input（バッファ、送った文字列）、
;;;           comint-output（バッファ、確定した出力）、comint-exit（バッファ、終了コードか #f）、
;;;           comint-directory（バッファ、ディレクトリ。シェル統合の印があるシェルだけ）
;;;   API     (shell-buffer? b)、(comint-running? b)、(comint-program b)、(comint-directory b)、
;;;           (comint-exit-code b)、(comint-input)、(set-comint-input! "…")、(comint-send-input)、
;;;           (comint-send-string b "…")、(comint-send-control b #\c)、(comint-history b)、
;;;           (start-shell! #f)
;;;
;;; 入力をいじる 3 つ（comint-input、set-comint-input!、comint-send-input）は、いまのバッファが
;;; そのウィンドウに出ているシェルのときだけ使える。送るだけの 2 つ（comint-send-string、
;;; comint-send-control）は、フックやタイマーの中からも使える。
;;;
;;; init.scm から:
;;;
;;;   (require "syake/shell")
;;;   (shell-setup-keys!)        ; 起動したシェルに、いつも shell-mode を付ける（C-c C-l で履歴を選ぶ）
;;;
;;; いま開いているシェルだけなら、そのバッファで M-x shell-mode（もう一度で外す）。
;;;
;;; 自分で足すなら:
;;;
;;;   (add-hook! 'comint-exit (lambda (b code) (message (string-append "終わった: " (number->string (or code -1))))))

(provide shell-setup-keys! shell-insert-history! shell-cd-here! shell-dirname shell-quote shell-cd-command)

;; ---------------------------------------------------------------------------
;; パス
;; ---------------------------------------------------------------------------

;; パスの、最後の区切りより前（区切りが無ければ #f。根っこなら "/"）
(define (shell-dirname path)
  (let loop ([cs (reverse (string->list path))])
    (cond
      [(null? cs) #f]
      [(or (equal? (car cs) #\/) (equal? (car cs) #\\))
       (let ([d (list->string (reverse (cdr cs)))])
         (if (equal? d "") "/" d))]
      [else (loop (cdr cs))])))

;; プログラムの名前（パスと .exe を除き、小文字にしたもの。"/bin/zsh" → "zsh"）
(define (shell-program-name program)
  (let* ([base (let loop ([cs (reverse (string->list program))] [acc '()])
                 (cond
                   [(null? cs) (list->string acc)]
                   [(or (equal? (car cs) #\/) (equal? (car cs) #\\)) (list->string acc)]
                   [else (loop (cdr cs) (cons (car cs) acc))]))]
         [name (string-downcase base)]
         [n (string-length name)])
    (if (and (> n 4) (equal? (substring name (- n 4) n) ".exe")) (substring name 0 (- n 4)) name)))

;; cd に渡すパスを、シェルに合わせてくくる
;; - cmd、nyagos: 空白があれば " " でくくる（' ' は使えない）
;; - pwsh、powershell: ' ' でくくり、中の ' は '' にする（$ や ` をそのまま渡す）
;; - それ以外（zsh、bash、sh、fish など）: ' ' でくくり、中の ' は '\'' にする（$ や ` や " をそのまま渡す）
(define (shell-quote s program)
  (let ([name (shell-program-name (or program ""))])
    (cond
      [(member name '("cmd" "nyagos"))
       (if (member #\space (string->list s)) (string-append "\"" s "\"") s)]
      [(member name '("pwsh" "powershell"))
       (string-append "'" (string-replace s "'" "''") "'")]
      [else (string-append "'" (string-replace s "'" "'\\''") "'")])))

;; フォルダ d へ移るコマンド（cmd はドライブもまたげるように cd /d）
(define (shell-cd-command d program)
  (string-append (if (equal? (shell-program-name (or program "")) "cmd") "cd /d " "cd ")
                 (shell-quote d program)))

;; ---------------------------------------------------------------------------
;; コマンド
;; ---------------------------------------------------------------------------

;; C-c C-l: 入力の履歴をミニバッファで選んで、入力にする（M-r は絞り込んで選ぶ。こちらは新しい順に並べる）
(define (shell-insert-history!)
  (let ([h (comint-history (current-buffer))])
    (if (or (not h) (null? h))
        (message (tr "The input history is empty"))
        (completing-read (tr "History: ") (reverse h)
                         (lambda (s) (set-comint-input! s))
                         '(category . "shell-history-ext")
                         '(require-match . #f)))))

;; M-x shell-cd-here: いまのバッファのファイルのフォルダへ、シェルで cd する
;; （シェルを出して `cd <フォルダ>` を送る。起動した直後は、プロンプトが出るまで待ってから使う）
(define (shell-cd-here!)
  (let* ([f (buffer-file-name (current-buffer))]
         [d (and f (shell-dirname f))])
    (if (not d)
        (message (tr "This buffer is not visiting a file"))
        (begin
          (let ([b (start-shell! #f)])
            (set-comint-input! (shell-cd-command d (comint-program b)))
            (comint-send-input))))))

;;;###autoload
(define-command! "shell-cd-here" "Change the shell's directory to that of the current buffer"
  (lambda () (shell-cd-here!)))

;;;###autoload
(define-minor-mode shell-mode ""
  (doc "Add keys to shell buffers (M-x shell) to choose an input from the history")
  (cmd shell-insert-history "C-c C-l" "Choose an input from the history and use it as the shell input"
    (shell-insert-history!)))

;; シェルを起動したら shell-mode を付ける（起動し直したときも）
(define (shell-setup-keys!)
  (add-hook! 'comint-start (lambda (b program) (set-minor-mode! b 'shell-mode #t))))

;;;###autoload
(define-command! "shell-setup-keys" "Turn on shell-mode from syake/shell in shell buffers"
  (lambda ()
    (shell-setup-keys!)
    (message (tr "shell-mode is added to shells started from now on (C-c C-l chooses from the history)"))))
