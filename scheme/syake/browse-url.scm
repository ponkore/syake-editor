;;; syake/browse-url — 文書のリンクを、たどる、開く、写す
;;;
;;; リンクの場所と行き先を読むこと、手元のファイルと見出しを開くこと、外のアプリに渡してよい URL かを確かめることは
;;; Rust が受け持つ（links、link-at、open-link!）。どのリンクへ移るかと、いつ開くかは、このファイルで決めている。
;;;
;;;   プレビュー（M-x preview）の中で:
;;;     TAB / S-TAB  次 / 前のリンクへ（端まで行ったら、反対の端から）。行き先はエコー領域に出る
;;;     RET          リンクを開く。リンクの上でなければ、元の文書の同じ所へ
;;;     o            いつも、元の文書の同じ所へ
;;;     w            リンクの行き先を kill ring に入れる
;;;   元の文書（Markdown、AsciiDoc、LaTeX）で:
;;;     C-c C-o      ポイントの所のリンクを開く
;;;   どのバッファでも:
;;;     M-x browse-url-at-point  ポイントの所のリンクか、書いてある URL を開く
;;;
;;; 開くのは、http、https、mailto の URL（OS の既定のアプリで）、手元のファイル、見出し（どちらも syake の中で）だけ。
;;; 手元のファイルと見出しからは、M-, で戻れる。
;;;
;;; URL の開き方は、init.scm で変えられる:
;;;
;;;   ;; Firefox で開く（macOS）
;;;   (set-browse-url-function!
;;;     (lambda (url) (run-process (list "open" "-a" "Firefox" url) (lambda (out code) #f))))
;;;
;;;   ;; 開かずに、kill ring に入れる（SSH の先で使うときなど）
;;;   (set-browse-url-function! (lambda (url) (kill-new url) (message url)))

;; ポイントの所のリンク（直後でもよい）
(define (bu-link-here)
  (let ([b (current-buffer)] [p (point)])
    (or (link-at b p)
        (and (> p (line-start (line-number-at-pos p))) (link-at b (forward-chars p -1))))))

(define (bu-goto! l) (goto-char! (link-start l)))

;; 端まで行ったら、反対の端から
(define (bu-next! ls)
  (when (null? ls) (user-error (tr "No links")))
  (let ([after (filter (lambda (l) (> (link-start l) (point))) ls)])
    (bu-goto! (car (if (null? after) ls after)))))

;;;###autoload
(define-command! "preview-next-link" "Move to the next link"
  (lambda () (bu-next! (links (current-buffer)))))

;;;###autoload
(define-command! "preview-previous-link" "Move to the previous link"
  (lambda ()
    (let* ([ls (reverse (links (current-buffer)))]
           [before (filter (lambda (l) (< (link-start l) (point))) ls)])
      (when (null? ls) (user-error (tr "No links")))
      (bu-goto! (car (if (null? before) ls before))))))

;;;###autoload
(define-command! "preview-open-link" "Open the link at point; elsewhere, show the place at point in the source buffer"
  (lambda ()
    (let ([l (link-at (current-buffer) (point))])
      (if l (open-link! l) (run-command "markdown-preview-goto-source")))))

;;;###autoload
(define-command! "preview-copy-link" "Copy the address of the link at point to the kill ring"
  (lambda ()
    (let ([l (link-at (current-buffer) (point))])
      (unless l (user-error (tr "No link here (TAB moves to the next link)")))
      (kill-new (link-url l))
      (message (tr "Copied {url}" 'url (link-url l))))))

(define (bu-open-here!)
  (let ([l (bu-link-here)])
    (unless l (user-error (tr "No link here")))
    (open-link! l)))

;;;###autoload
(define-command! "open-link-at-point" "Open the link at point (a web page in the browser, a file or a heading in the editor)"
  (lambda () (bu-open-here!)))

;;;###autoload
(define-command! "browse-url-at-point" "Open the link or the URL at point (same as open-link-at-point)"
  (lambda () (bu-open-here!)))
