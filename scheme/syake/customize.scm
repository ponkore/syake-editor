;;; syake/customize — 画面の中で設定を変える（M-x customize。docs/concept-r4.md §4-6）
;;;
;;; すべての設定を表ごとに並べる。変えた値は、ユーザーの設定のファイル（config.toml）に、コメントと並びを残したまま
;;; 書き込み、すぐに反映する。設定の一覧、値の確かめ方、ファイルの書き換えは Rust（settings-list、save-setting!）。
;;;
;;;   RET / e   値を変える（on と off は切り替え、決まった値は選ぶ、ほかは打つ）
;;;   d         既定に戻す（設定のファイルから消す）
;;;   TAB       説明と既定値を出す、しまう       n / p   次（前）の設定
;;;   /         名前と説明で絞り込む（空で戻す） c       変えたものだけを出す（戻す）
;;;   o         設定のファイルのその行を開く     g       読み直す             q   閉じる
;;;
;;; [mode.<名前>] と [profile.<名前>]、キーの割り当ては、ここでは変えられない（M-x find-config-file で書く）。

(provide customize-show)

(define cz-buffer-name "*Customize*")

;; 設定のハッシュのリスト（settings-list の順）
(define cz-settings '())
;; 行（1 から） → 設定の名前（説明の行も、その設定）と、名前 → 見出しの行
(define cz-rows (hash))
(define cz-lines (hash))
;; 説明を出している設定の名前
(define cz-open '())
;; 絞り込み（空なら無し）と、変えたものだけか
(define cz-filter "")
(define cz-changed-only #f)

;; 値の見せ方（TOML に近い形）
(define (cz-show v)
  (cond [(equal? v #t) "true"]
        [(equal? v #f) "false"]
        [(number? v) (number->string v)]
        [(string? v) (string-append "\"" v "\"")]
        [else
         (string-append
          "["
          (let loop ([ls v] [acc ""])
            (if (null? ls) acc (loop (cdr ls) (string-append acc (if (equal? acc "") "" ", ") (cz-show (car ls))))))
          "]")]))

(define (cz-spaces n) (make-string (max 0 n) #\space))
(define (cz-pad s w) (string-append s (cz-spaces (- w (string-width s)))))

(define (cz-clip s w)
  (let loop ([cs (string->list s)] [acc '()] [used 0])
    (cond [(null? cs) s]
          [(> (+ used (string-width (string (car cs)))) (- w 1))
           (string-append (list->string (reverse acc)) "…")]
          [else (loop (cdr cs) (cons (car cs) acc) (+ used (string-width (string (car cs)))))])))

;; ---------------------------------------------------------------------------
;; 描く
;; ---------------------------------------------------------------------------

(define (cz-get key)
  (let loop ([ls cz-settings])
    (cond [(null? ls) #f] [(equal? (hash-ref (car ls) 'key) key) (car ls)] [else (loop (cdr ls))])))

(define (cz-changed? s) (not (equal? (hash-ref s 'value) (hash-ref s 'default))))

(define (cz-listed? s)
  (and (or (not cz-changed-only) (hash-ref s 'origin))
       (or (equal? cz-filter "")
           (string-contains? (hash-ref s 'key) cz-filter)
           (string-contains? (string-downcase (hash-ref s 'doc)) cz-filter))))

;; `editor.tab_width` を、表の名前と、その中の名前に分ける
(define (cz-split key)
  (let loop ([cs (string->list key)] [acc '()])
    (if (equal? (car cs) #\.)
        (cons (list->string (reverse acc)) (list->string (cdr cs)))
        (loop (cdr cs) (cons (car cs) acc)))))

;; 設定 1 つ分の（行の数、insert-styled! に渡すリスト）
(define (cz-pieces s)
  (let* ([key (hash-ref s 'key)]
         [open (member key cz-open)]
         [origin (hash-ref s 'origin)]
         [value (cz-clip (cz-show (hash-ref s 'value)) 44)]
         [head (list (list (if open "▾ " "▸ ") 'dim)
                     (list (cz-pad (cdr (cz-split key)) 28) 'bold)
                     " "
                     (if (cz-changed? s) (list value 'string) value)
                     (cz-spaces (- 24 (string-width value)))
                     (list (string-append "  " (or origin (tr "default"))) 'dim)
                     "\n")])
    (if open
        (cons 3 (append head
                        (list (list (string-append "    " (hash-ref s 'doc) "\n") 'comment)
                              (list (string-append "    " (tr "Default: {value}" 'value (cz-show (hash-ref s 'default)))
                                                   (if (null? (hash-ref s 'choices))
                                                       ""
                                                       (string-append "  " (tr "Choices: {choices}" 'choices
                                                                               (cz-show (hash-ref s 'choices)))))
                                                   "\n")
                                    'comment))))
        (cons 1 head))))

;; 一覧を描き直して、設定 `key` の行（無ければ最初の設定）にポイントを置く
(define (cz-draw! b key)
  (set! cz-settings (settings-list))
  (let loop ([ls (filter cz-listed? cz-settings)] [sec ""] [line 5] [rows (hash)] [lines (hash)]
                                                  [out (list (cz-header))])
    (if (null? ls)
        (begin
          (set! cz-rows rows)
          (set! cz-lines lines)
          (cz-write! b (apply append (reverse out))))
        (let* ([s (car ls)]
               [k (hash-ref s 'key)]
               [here (car (cz-split k))]
               [new (not (equal? here sec))]
               [at (if new (+ line 2) line)]
               [p (cz-pieces s)])
          (loop (cdr ls) here (+ at (car p)) (cz-add-rows rows k at (car p)) (hash-insert lines k at)
                (cons (cdr p)
                      (if new (cons (list "\n" (list (string-append "[" here "]\n") 'heading)) out) out))))))
  (goto-char! (line-start (or (and key (hash-try-get cz-lines key)) (min 7 (line-count))))))

(define (cz-add-rows rows key at n)
  (if (= n 0) rows (cz-add-rows (hash-insert rows (+ at (- n 1)) key) key at (- n 1))))

(define (cz-header)
  (list (list (tr "Settings") 'heading)
        (cond [(not (equal? cz-filter "")) (tr "  (only those with \"{text}\")" 'text cz-filter)]
              [cz-changed-only (tr "  (only those in the configuration files)")]
              [else ""])
        "\n"
        (list (string-append (tr "RET: change  d: back to the default  TAB: description  /: filter  c: changed only") "\n"
                             (tr "o: open the configuration file  g: refresh  q: close") "\n"
                             (tr "Changes are written to config.toml at once.") "\n")
              'comment)))

(define (cz-write! b pieces)
  (set-buffer-read-only! b #f)
  (delete-region! (point-min) (point-max))
  (clear-faces!)
  (goto-char! 0)
  (insert-styled! pieces)
  (set-buffer-read-only! b #t)
  (set-buffer-modified! b #f))

(define (customize-show)
  (let ([b (get-buffer-create cz-buffer-name)])
    (set! cz-filter "")
    (set! cz-changed-only #f)
    (switch-to-buffer! b)
    (buffer-disable-undo! b)
    (set-buffer-mode! b 'customize-mode)
    (cz-draw! b #f)))

;;;###autoload
(define-command! "customize" "Change the settings in a list (they are written to config.toml)" customize-show)

;; ---------------------------------------------------------------------------
;; 変える
;; ---------------------------------------------------------------------------

(define (cz-check!)
  (unless (equal? (buffer-name (current-buffer)) cz-buffer-name) (user-error (tr "Not the list of settings"))))

;; ポイントの行の設定
(define (cz-at-point)
  (cz-check!)
  (let ([key (hash-try-get cz-rows (line-number-at-pos (point)))])
    (or (and key (cz-get key)) (user-error (tr "Not on the line of a setting")))))

(define (cz-refresh! key)
  (let ([b (get-buffer cz-buffer-name)])
    (when (and b (equal? (current-buffer) b)) (cz-draw! b key))))

;; 値 `v`（'default なら既定に戻す）を書き込む。ほかの所で決めた値が勝っていたら、そのことを知らせる
(define (cz-save! key v)
  (let ([done (save-setting! key v)])
    (cz-refresh! key)
    (let* ([s (cz-get key)] [now (cz-show (hash-ref s 'value))])
      (message (if done
                   (tr "{key} is now {value}" 'key key 'value now)
                   (tr "Saved, but {key} is still {value} because of {origin}" 'key key 'value now 'origin
                       (or (hash-ref s 'origin) (tr "default"))))))))

(define (cz-edit! s)
  (let* ([key (hash-ref s 'key)]
         [value (hash-ref s 'value)]
         [choices (hash-ref s 'choices)]
         [prompt (string-append key ": ")])
    (cond
      [(and (null? choices) (boolean? value)) (cz-save! key (not value))]
      [(not (null? choices))
       (let ([names (map (lambda (c) (if (string? c) c (cz-show c))) choices)])
         (completing-read prompt names
                          (lambda (x) (cz-save! key (cz-choice x choices)))
                          (cons 'default (if (string? value) value (cz-show value)))))]
      [else
       (read-string prompt
                    ;; 文字列の設定はそのまま、ほかは TOML の書き方で打つ
                    (lambda (x) (cz-save! key x))
                    (cons 'initial (if (string? value) value (cz-show value)))
                    '(history . "customize"))])))

(define (cz-choice x choices)
  (let loop ([ls choices])
    (cond [(null? ls) x] [(and (not (string? (car ls))) (equal? (cz-show (car ls)) x)) (car ls)] [else (loop (cdr ls))])))

;; n 個先の設定の行へ
(define (cz-move! n)
  (cz-check!)
  (let* ([lines (map (lambda (k) (hash-ref cz-lines k))
                     (filter (lambda (k) (hash-contains? cz-lines k)) (map (lambda (s) (hash-ref s 'key)) cz-settings)))]
         [here (line-number-at-pos (point))]
         [ls (if (> n 0) (filter (lambda (l) (> l here)) lines) (reverse (filter (lambda (l) (< l here)) lines)))]
         [k (- (abs n) 1)])
    (cond [(null? ls) (user-error (if (> n 0) (tr "No next setting") (tr "No previous setting")))]
          [else (goto-char! (line-start (list-ref ls (min k (- (length ls) 1)))))])))

(define-mode customize-mode "Customize"
  (parent special-mode)
  (doc "The list of settings (M-x customize). Changes are written to config.toml, keeping its comments.")
  (hook (lambda (b) (set-buffer-setting! b "editor.word_wrap" #t)))
  (cmd customize-edit ("RET" "e") "Change the value of the setting" (cz-edit! (cz-at-point)))
  (cmd customize-reset "d" "Put the setting back to its default (remove it from config.toml)"
    (cz-save! (hash-ref (cz-at-point) 'key) 'default))
  (cmd customize-toggle-doc "TAB" "Show or hide the description of the setting"
    (let ([key (hash-ref (cz-at-point) 'key)])
      (set! cz-open (if (member key cz-open) (filter (lambda (k) (not (equal? k key))) cz-open) (cons key cz-open)))
      (cz-refresh! key)))
  (cmd customize-next "n" "Next setting" (cz-move! (or (prefix-arg) 1)))
  (cmd customize-previous "p" "Previous setting" (cz-move! (- (or (prefix-arg) 1))))
  (cmd customize-filter "/" "List only the settings that have a text in the name or the description"
    (cz-check!)
    (read-string (tr "Settings that have (empty for all): ")
                 (lambda (x)
                   (set! cz-filter (string-downcase (trim x)))
                   (cz-refresh! #f))
                 (cons 'initial cz-filter)))
  (cmd customize-changed "c" "List only the settings in the configuration files, or all of them"
    (cz-check!)
    (set! cz-changed-only (not cz-changed-only))
    (cz-refresh! #f))
  (cmd customize-open-file "o" "Open the configuration file at the setting"
    (let ([name (cdr (cz-split (hash-ref (cz-at-point) 'key)))])
      (run-command "find-config-file")
      (goto-char! 0)
      (when (search-forward (string-append "^" name " *=")) (goto-char! (line-start (line-number-at-pos (point)))))))
  (cmd customize-refresh "g" "Refresh the list"
    (cz-check!)
    (cz-refresh! (hash-try-get cz-rows (line-number-at-pos (point))))))
