;;; syake/theme — テーマを選ぶ、作る（docs/concept-r4.md §5-13）
;;;
;;;   M-x load-theme   テーマを選んで、この端末（このクライアントのウィンドウ）で使う。設定は変えない
;;;                    （いつも使うなら config.toml の [colors] に theme = "名前" と書く）
;;;   M-x edit-theme   設定のフォルダの themes/<名前>.toml を開く。無ければ、ひな形を入れる（あるテーマの
;;;                    名前なら、そのテーマを受け継ぐ。新しい名前なら、いまのテーマを受け継ぐ。すべての項目を、
;;;                    受け継ぐ色でコメントにして並べるので、直したい行のコメントを外す）。保存すると、すぐに反映する
;;;
;;; テーマは TOML（[palette]、[syntax]、[ui]、inherits）。ホスト API は theme-names、current-theme、load-theme!、
;;; theme-file、theme-template、find-file!。init.scm から、コマンドの中で (load-theme! "nord") とも書ける。

(provide theme-edit!)

;; 名前のテーマのファイルを開き、無ければひな形を入れる
(define (theme-edit! name)
  (let* ([cur (current-theme)]
         [known (member name (theme-names))]
         [inherits (if known name cur)])
    (find-file! (theme-file name))
    (when (= (point-max) 0)
      (insert! (theme-template name inherits))
      (goto-char! 0))
    (message (tr "Edit the theme {name} (saving applies it at once; choose {name} with M-x load-theme)" 'name name))))

;;;###autoload
(define-command! "load-theme" "Choose a theme and use it in this terminal (colors.theme does not change)"
  (lambda ()
    ;; auto は、端末の背景の明暗で選ぶ（設定の colors.theme_dark と colors.theme_light）
    (completing-read (tr "Theme (now {name}): " 'name (current-theme)) (cons "auto" (theme-names))
                     (lambda (name)
                       (load-theme! name)
                       (message (tr "The theme is now {name} (to use it always, write theme = \"{name}\" in [colors] of config.toml)" 'name name)))
                     '(category . "theme"))))

;;;###autoload
(define-command! "edit-theme" "Open a theme file (created from a template to inherit from if there is none; saving applies it at once)"
  (lambda ()
    (completing-read (tr "Theme to edit (a new name makes one that inherits the current theme): ") (theme-names)
                     theme-edit!
                     '(require-match . #f)
                     (cons 'default (current-theme))
                     '(category . "theme"))))
