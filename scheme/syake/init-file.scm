;;; syake/init-file — 拡張のファイル（init.scm）を開く
;;;
;;;   M-x find-init-file   設定のフォルダの init.scm を開く（M-x find-config-file の、拡張の側）。無ければ、書き方の
;;;                        見本をコメントで入れる。保存すると、ファイルができて、すぐに読み直される

;; init.scm の場所（ユーザーの config.toml の隣）。設定を読まずに起動していれば #f
(define (if-path)
  (let ([files (hash-ref (settings-context (current-buffer)) 'files)])
    (and (pair? files) (regex-replace-all "[^/\\\\]*$" (car files) "init.scm"))))

(define (if-template)
  (string-append
   ";;; init.scm\n;;;\n"
   (tr ";;; Extensions of syake, written in Scheme. Saving this file loads it again.\n;;; How to write them: docs/extend/init-scm.adoc\n;;; Functions: C-h f, or docs/extend/functions.adoc\n")
   "\n"
   (tr ";; A command to call with M-x (bind a key to it in config.toml)\n")
   ";; (define-command! \"insert-rule\" \"Insert a horizontal rule\"\n"
   ";;   (lambda () (insert! \"----\\n\")))\n"))

;;;###autoload
(define-command! "find-init-file" "Open your extension file, init.scm (starting from a template if there is none)"
  (lambda ()
    (let* ([path (or (if-path) (user-error (tr "No configuration file is in use")))]
           [dir (regex-replace-all "[/\\\\][^/\\\\]*$" path "")])
      ;; フォルダが無いと保存できない
      (unless (path-exists? dir) (create-directory! dir))
      (find-file! path)
      (when (and (not (path-exists? path)) (= (point-max) 0))
        (insert! (if-template))
        (goto-char! 0)
        (message (tr "{name} does not exist, so a template was inserted (saving creates the file)" 'name "init.scm"))))))
