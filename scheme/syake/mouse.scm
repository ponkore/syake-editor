;;; syake/mouse — 右クリックのメニューと、修飾キーを付けたクリック
;;;
;;; 押した所の計算、語や行の選択、メニューの描画と操作は Rust が受け持つ。メニューに並べるものと、修飾キーを付けた
;;; クリックの動きは、このファイルで決めている。
;;;
;;;   右クリック        メニューを出す（項目まで引いて離しても選べる。n / p と RET でも。C-g で閉じる）
;;;   Alt + クリック    そこにカーソルを足す（マルチカーソル）
;;;   Ctrl + クリック   リンクがあれば開き、無ければ定義へ移る（M-, で戻る）
;;;
;;; 割り当ては、設定の [keys] で変えられる。名前は <mouse-1>（左）、<mouse-2>（中）、<mouse-3>（右）、<double-mouse-1>、
;;; <triple-mouse-1>、<C-mouse-1>、<M-mouse-1>、<wheel-up>、<wheel-left> など。モードの cmd のキーにも書ける。
;;; 名前が mouse- で始まらないコマンドは、先に押した所へポイントを移してから動く。
;;;
;;; メニューに項目を足すには、init.scm にこう書く（項目は、見せる文字とコマンドの名前）:
;;;
;;;   (require "syake/mouse")
;;;   (set-context-menu!
;;;     (lambda () (append (context-menu-items) (list (list "翻訳" "translate-dwim")))))

(provide context-menu-items)

;; いまのポイントで使える項目
(define (context-menu-items)
  (let* ([b (current-buffer)]
         [region (region-active?)]
         [writable (not (buffer-read-only? b))]
         [terminal (terminal-buffer? b)]
         [link (link-at b (point))]
         [when-list (lambda (ok items) (if ok items '()))])
    (append
     (when-list (and region writable) (list (list (tr "Cut") "kill-region")))
     (when-list region (list (list (tr "Copy") "kill-ring-save")))
     (when-list terminal (list (list (tr "Paste") "vterm-yank")))
     (when-list (and writable (not terminal)) (list (list (tr "Paste") "yank")))
     (list (list (tr "Select all") "mark-whole-buffer"))
     (when-list (and writable (not terminal)) (list (list (tr "Undo") "undo")))
     (when-list (lsp-connected? b)
                (list (list (tr "Go to definition") "xref-find-definitions")
                      (list (tr "Find references") "xref-find-references")))
     (when-list link (list (list (tr "Open link") "open-link-at-point"))))))

;;;###autoload
(define-command! "mouse-context-menu" "Show a menu of commands where the mouse was pressed (or at point)"
  (lambda ()
    ;; 選んでいる範囲の中を押したなら、範囲を残す
    (let ([p (mouse-position)])
      (when (and p
                 (not (and (equal? (mouse-window) (selected-window))
                           (region-active?)
                           (<= (region-beginning) p (region-end)))))
        (mouse-set-point!)))
    (popup-menu! (if context-menu-function* (context-menu-function*) (context-menu-items)))))

(define (mouse-check!)
  (unless (mouse-position) (user-error (tr "This command is for the mouse"))))

;;;###autoload
(define-command! "mouse-add-cursor" "Add a cursor where the mouse was pressed"
  (lambda ()
    (mouse-check!)
    (if (equal? (mouse-window) (selected-window))
        (let ([p (mouse-position)])
          (push-cursor!)
          (deactivate-mark!)
          (goto-char! p))
        ;; ほかのウィンドウなら、そこへ移るだけ
        (mouse-set-point!))))

;;;###autoload
(define-command! "mouse-follow-link-or-definition" "Open the link where the mouse was pressed, or go to the definition of the symbol there"
  (lambda ()
    (mouse-check!)
    (let ([l (link-at (window-buffer (mouse-window)) (mouse-position))])
      (mouse-set-point!)
      (cond [l (open-link! l)]
            [(lsp-connected? (current-buffer)) (run-command "xref-find-definitions")]
            [else (user-error (tr "No link here"))]))))
