;;; syake/project-search — プロジェクト全体の検索と置き換え（C-x p g、C-x p r）と、フォルダを選んでの検索（M-x rgrep）
;;;
;;; ファイルを探すこと（裏のスレッド）と、ファイルを安全に置き換えることは Rust が受け持つ（project-grep と
;;; grep-replace!）。尋ねる流れ、一覧（*search*）の並べ方と色、キーは、このファイルで決めている。
;;;
;;; 時間のかかる検索では、見つかった分から一覧に足していく（ps-progress）。並びはいつもパスの順。置き換えるもの（C-x p r）と
;;; 探し直し（g）は、そろってから一度に見せる。C-g でやめると、そこまでの一覧が残る。
;;;
;;;   C-x p g   探す文字列を尋ねて、一致した行を *search* に並べる。何も打たなければ、リージョンかポイントの語
;;;   C-x p r   置き換えた後の文字列も尋ねて、変更前と変更後の行を並べる
;;;   M-x rgrep 探すフォルダを尋ねて、その下を探す（プロジェクトの外でもよい）。一覧の r で置き換えられる
;;;   C-r       （尋ねている間に）前に打ったものから選ぶ
;;;   M-r       （尋ねている間に）文字列と正規表現を切り替える
;;;   C-u       を付けると、探す範囲（フォルダか *.rs など）も尋ねる。プロジェクトの外では、いつも尋ねる
;;;
;;; 一覧のキー:
;;;
;;;   n / p     次（前）の項目へ移り、その場所をほかのウィンドウに見せる
;;;   RET       その場所へ移る（M-, で戻る）        C-o   ほかのウィンドウに見せるだけ
;;;   g         探し直す                            q     閉じる
;;;   r         置き換える（置き換えた後の文字列を打ち直す）
;;;   d         置き換えるものから外す / 戻す（ファイルの見出しでは、そのファイルのすべて）
;;;
;;; 置き換えを確かめている間に足すキー。1 つずつ置き換えるキーは M-% と同じ、まとめて当てるのとやめるのは
;;; emacs の wgrep と同じ:
;;;
;;;   SPC / y   置き換えて次へ      !   ここから後ろをすべて
;;;   C-c C-c   一覧のすべて        C-c C-k   やめて、検索の結果に戻る
;;;
;;; init.scm から、尋ねずに始めるコマンドを作れる:
;;;
;;;   (require "syake/project-search")
;;;   (define-command! "list-todo" "TODO を一覧にする" (lambda () (project-search "TODO|FIXME" #t)))

(provide project-search project-replace directory-search)

(define ps-buffer-name "*search*")

;; いまの一覧: 探したもの（'text 'regex 'root 'files 'to 'dir のハッシュ。'dir は、フォルダを選んで探したか）、一致（届いた順）、
;; ファイルごとの一致の番号のリスト（見せる順）、行（0 から）ごとの一致の番号（ファイルの見出しは 'file、題は #f）、
;; 印（番号 → 'off か 'done）、題
(define ps-query #f)
(define ps-matches (vector))
(define ps-groups '())
(define ps-rows (vector))
(define ps-marks (hash))
(define ps-title '())
;; 最後に始めた検索の番号と、いま一覧に足している検索の番号（無ければ #f）、その一覧をウィンドウに出したか、
;; 出したときにポイントを置いた行（動かしていなければ、足した後も最初の項目に置く）
(define ps-run 0)
(define ps-live #f)
(define ps-shown #f)
(define ps-home #f)
;; 尋ねている途中のもの（M-r で読み直すため。'regex 'narrow 'replace 'dir 'word のハッシュ）
(define ps-asking #f)

(define (ps-planning?) (and ps-query (hash-ref ps-query 'to) #t))
(define (ps-match i) (vector-ref ps-matches i))
(define (ps-count i) (grep-match-count (ps-match i)))
(define (ps-mark i) (hash-try-get ps-marks i))
(define (ps-indexes) (range 0 (vector-length ps-matches)))

;; 改行を 1 行に見せる
(define (ps-one-line s) (regex-replace-all "\n" s "↵"))

;; ---------------------------------------------------------------------------
;; 尋ねる
;; ---------------------------------------------------------------------------

;; 何も打たなかったときに探すもの（1 行の中のリージョンか、ポイントの語。無ければ #f）
(define (ps-word)
  (if (and (region-active?) (not (rectangle-mark-active?)))
      (let ([s (buffer-substring (min (mark) (point)) (max (mark) (point)))])
        (if (or (equal? (trim s) "") (regex-match "\n" s)) #f s))
      (word-at-point)))

;; *search* の中か（続けて探すときは、その検索と同じ所を探す）
(define (ps-in-list?) (and ps-query (equal? (buffer-name (current-buffer)) ps-buffer-name)))

;; 探すフォルダ（*search* では、その検索と同じ所）。プロジェクトの外なら #f
(define (ps-root)
  (if (ps-in-list?) (hash-ref ps-query 'root) (or (project-root) (backend-project-root))))

(define (ps-ask narrow replace dir)
  (ps-read (hash 'regex #f 'narrow narrow 'replace replace 'dir dir 'word (ps-word)) ""))

(define (ps-read ask initial)
  (let* ([regex (hash-ref ask 'regex)]
         [replace (hash-ref ask 'replace)]
         [word (hash-ref ask 'word)]
         ;; 正規表現では、既定の文字列をそのままの文字として探す形にする
         [def (and word (if regex (regex-quote word) word))]
         [what (cond [(and (hash-ref ask 'dir) regex) (tr "Search a folder for regexp")]
                     [(hash-ref ask 'dir) (tr "Search a folder for")]
                     [(and replace regex) (tr "Replace regexp in project")]
                     [replace (tr "Replace in project")]
                     [regex (tr "Search project for regexp")]
                     [else (tr "Search project")])])
    (set! ps-asking ask)
    (read-string (if def (tr "{what} (default {default}): " 'what what 'default def) (string-append what ": "))
                 (lambda (text) (ps-read-done ask text))
                 (cons 'initial initial)
                 (cons 'default def)
                 (cons 'history (if regex "project-search-regexp" "project-search"))
                 '(category . "search")
                 '(keymap . "project-search-minibuffer-mode"))))

(define-mode project-search-minibuffer-mode ""
  (doc "Keys of the minibuffer that asks what to search for in the project (C-x p g and C-x p r).")
  (cmd project-search-toggle-regexp "M-r" "Switch between a string and a regular expression"
    (let ([text (minibuffer-contents)] [at (minibuffer-point)])
      (when (and text ps-asking)
        (ps-read (hash-insert ps-asking 'regex (not (hash-ref ps-asking 'regex))) text)
        (set-minibuffer-point! at)))))

(define (ps-read-done ask text)
  (project-grep-check text (cons 'regex (hash-ref ask 'regex)))
  (let* ([root (ps-root)]
         [q (hash 'text text
                  'regex (hash-ref ask 'regex)
                  'root (or root (default-directory))
                  'files ""
                  'to #f
                  'dir (or (hash-ref ask 'dir) (and (ps-in-list?) (hash-ref ps-query 'dir))))])
    (if (hash-ref ask 'dir)
        (read-directory-name (tr "In folder: ")
                             (lambda (dir) (ps-dir-done ask (hash-insert q 'root (expand-file-name dir))))
                             (cons 'initial (ps-folder-input (if (ps-in-list?) root (default-directory)))))
        (ps-ask-files ask q root))))

;; フォルダを選んだ。C-u を付けていれば、ファイルの名前の形も尋ねる
(define (ps-dir-done ask q)
  (apply project-grep-check (hash-ref q 'text) (ps-options q))
  (ps-ask-files ask q #t))

;; 範囲を尋ねる。プロジェクトの外（root が #f）では、いまのフォルダでよいかを確かめてもらう
(define (ps-ask-files ask q root)
  (if (or (hash-ref ask 'narrow) (not root))
      (read-string (tr "Search in (folder or *.rs): ")
                   (lambda (files) (ps-files-done ask (hash-insert q 'files (trim files))))
                   (cons 'initial (if root "" (ps-folder-input (default-directory))))
                   '(history . "project-search-files")
                   '(category . "search"))
      (ps-files-done ask q)))

(define (ps-folder-input dir)
  (let ([s (abbreviate-file-name dir)])
    (cond [(or (ends-with? s "/") (ends-with? s "\\")) s]
          [(regex-match "\\\\" s) (string-append s "\\")]
          [else (string-append s "/")])))

(define (ps-files-done ask q)
  (if (hash-ref ask 'replace)
      (begin
        ;; 置き換えた後の文字列を打ってもらう前に、範囲の誤りを知らせる
        (apply project-grep-check (hash-ref q 'text) (ps-options q))
        (ps-read-to q "" #f))
      (ps-start! q #f)))

(define (ps-read-to q initial refresh)
  (read-string (tr "Replace {text} with: " 'text (hash-ref q 'text))
               (lambda (to) (ps-start! (hash-insert q 'to to) refresh))
               (cons 'initial initial)
               '(history . "project-replace-to")
               '(category . "search")))

;; ---------------------------------------------------------------------------
;; 探す
;; ---------------------------------------------------------------------------

(define (ps-options q)
  (map (lambda (k) (cons k (hash-ref q k))) '(regex root files to)))

;; 探し始める。refresh なら、いまの一覧を作り直す（ポイントと、外した印を保つ）
(define (ps-start! q refresh)
  (set! ps-run (+ ps-run 1))
  (let ([run ps-run])
    (apply project-grep (hash-ref q 'text) (lambda (r) (ps-done run q refresh r))
           ;; 見つかった分から見せるのは、新しく探すときだけ
           (if (or refresh (hash-ref q 'to))
               (ps-options q)
               (cons (cons 'progress (lambda (r) (ps-progress run q (hash-insert r 'searching #t)))) (ps-options q)))))
  (message (tr "Searching for {text}…" 'text (hash-ref q 'text))))

;; ミニバッファなどを使っている間は、邪魔をしないように *Messages* だけに残す
(define (ps-say r text) ((if (equal? (hash-ref r 'state) 'busy) log-message message) text))

;; 途中の結果が届いた。初めの一致で一覧を作り、後は足していく
(define (ps-progress run q r)
  (cond
    [(not (equal? ps-live run))
     (when (> (hash-ref r 'count) 0)
       (ps-fill! q r #f)
       (set! ps-live run)
       (set! ps-shown #f))]
    ;; 一覧のバッファを閉じたら、もう見ないので、やめる
    [(not (get-buffer ps-buffer-name)) (project-grep-cancel!)]
    [else (ps-add! r)])
  (ps-show-live! run r))

;; 足している一覧を、まだ出していなければ出す（ほかのことをしていれば、画面は変えない）
(define (ps-show-live! run r)
  (when (and (equal? ps-live run) (not ps-shown) (equal? (hash-ref r 'state) 'idle))
    (set! ps-shown #t)
    (ps-pop!)))

(define (ps-done run q refresh r)
  (cond
    [(equal? ps-live run) (ps-finish! run q r)]
    ;; 途中でやめて、見せるものも無かった
    [(hash-ref r 'stopped) #f]
    [else (ps-done-at-once q refresh r)]))

;; 足してきた一覧を仕上げる（一致はすべて届いている。題を直して、知らせる）
(define (ps-finish! run q r)
  (when (get-buffer ps-buffer-name)
    (ps-add! (hash-insert r 'matches '()))
    (ps-show-live! run r))
  (set! ps-live #f)
  ;; 次の検索を始めたためにやめたのなら、その知らせを消さない
  (when (= run ps-run)
    (let ([n (hash-ref r 'count)] [text (hash-ref q 'text)])
      (ps-say r (cond [(hash-ref r 'stopped) (tr "Stopped searching ({n} matches so far)" 'n n)]
                      [ps-shown (tr "{n} matches for {text}" 'n n 'text text)]
                      [else (tr "{n} matches for {text} (in {buffer})" 'n n 'text text 'buffer ps-buffer-name)])))))

(define (ps-done-at-once q refresh r)
  (let* ([n (hash-ref r 'count)]
         [text (hash-ref q 'text)]
         [state (hash-ref r 'state)]
         [say (lambda (text) (ps-say r text))])
    (cond
      [(and (= n 0) (not refresh)) (say (tr "No matches for {text}" 'text text))]
      [(and (not refresh) (not (equal? state 'idle)))
       ;; ほかのことをしているので、画面は変えない
       (ps-fill! q r #f)
       (say (tr "{n} matches for {text} (in {buffer})" 'n n 'text text 'buffer ps-buffer-name))]
      [else
       (ps-fill! q r refresh)
       (unless refresh (ps-pop!))
       (say (if (hash-ref q 'to)
                (tr "{n} places to replace (SPC: one by one, C-c C-c: all)" 'n n)
                (tr "{n} matches for {text}" 'n n 'text text)))])))

;; 一覧をほかのウィンドウに出して選び、最初の項目にポイントを置く
(define (ps-pop!)
  (unless (equal? (buffer-name (current-buffer)) ps-buffer-name) (pop-to-other-window!))
  (switch-to-buffer! (get-buffer-create ps-buffer-name))
  (set! ps-home (ps-first-line))
  (goto-char! (line-start ps-home)))

;; 最初の項目の行
(define (ps-first-line) (or (ps-find-row 1 number?) 1))

;; ---------------------------------------------------------------------------
;; 描く
;; ---------------------------------------------------------------------------

;; 結果を一覧にする
(define (ps-fill! q r refresh)
  (let* ([b (get-buffer-create ps-buffer-name)]
         [old-rows ps-rows]
         [old-matches ps-matches]
         [off (if refresh (ps-off-keys) (hash))])
    (set! ps-query q)
    (set! ps-title (ps-title-lines q r))
    (set! ps-matches (list->vector (hash-ref r 'matches)))
    (set! ps-groups (ps-group (ps-indexes)))
    (set! ps-live #f)
    (set! ps-marks (hash))
    (unless (hash-empty? off)
      (for-each (lambda (i) (when (hash-contains? off (grep-match-key (ps-match i))) (ps-set-mark! i 'off)))
                (ps-indexes)))
    (buffer-disable-undo! b)
    (set-buffer-mode! b (if (ps-planning?) 'project-replace-mode 'project-search-mode))
    (ps-draw! b
              (lambda (line)
                ;; 同じ場所の項目の行（無ければ同じ行）
                (let ([i (and refresh (ps-row-in old-rows line))])
                  (or (and (number? i) (ps-row-of-place (vector-ref old-matches i))) line))))))

;; 外した項目の印（ファイルと行の中身）
(define (ps-off-keys)
  (let loop ([is (ps-indexes)] [acc (hash)])
    (cond [(null? is) acc]
          [(equal? (ps-mark (car is)) 'off) (loop (cdr is) (hash-insert acc (grep-match-key (ps-match (car is))) #t))]
          [else (loop (cdr is) acc)])))

(define (ps-set-mark! i mark)
  (set! ps-marks (if mark (hash-insert ps-marks i mark) (hash-remove ps-marks i))))

(define (ps-title-lines q r)
  (let* ([to (hash-ref q 'to)]
         [text (hash-ref q 'text)]
         [n (hash-ref r 'count)]
         [files (hash-ref r 'files)]
         [files-in (hash-ref q 'files)]
         ;; フォルダを選んで探したなら、その場所も見せる
         [searched (hash-ref r 'searched)]
         [note (cond [(hash-ref r 'stopped) (tr "  Stopped after {n} files" 'n searched)]
                     [(hash-try-get r 'searching) (tr "  Searching… {n} files so far" 'n searched)]
                     [else ""])]
         [scope (if (hash-ref q 'dir)
                    (trim (string-append (abbreviate-file-name (hash-ref q 'root)) "  " files-in))
                    files-in)]
         [head (cond
                 [to (tr "Replace: {text} → {to} ({n} places, {files} files)"
                         'text (ps-one-line text) 'to (ps-one-line to) 'n n 'files files)]
                 [(hash-ref q 'regex)
                  (tr "Regexp search: {text} ({n} matches, {files} files)" 'text text 'n n 'files files)]
                 [else (tr "Search: {text} ({n} matches, {files} files)" 'text text 'n n 'files files)])])
    (append
     (list (string-append head (if (equal? scope "") "" (tr " in {files}" 'files scope)) note))
     (if to
         (list (tr "SPC: replace and go on, n: skip, !: replace the rest, C-c C-c: replace all")
               (tr "d: exclude / include, r: change the replacement, C-c C-k: quit"))
         '())
     (if (hash-ref r 'limit)
         (list (tr "Stopped at {n} lines; narrow the search to see the rest" 'n (hash-ref r 'limit)))
         '())
     (if (> (hash-ref r 'skipped) 0)
         (list (tr "{n} files were not searched (unreadable or too large)" 'n (hash-ref r 'skipped)))
         '()))))

;; 項目の行（insert-styled! に渡す形）。置き換えるものは、変更前と変更後の 2 行。外したものは薄くする
(define (ps-pieces i)
  (let* ([m (ps-match i)]
         [mark (ps-mark i)]
         [sign (cond [(equal? mark 'off) "x "] [(equal? mark 'done) "+ "] [else "  "])]
         [head (string-append (number->string (grep-match-line m)) ":" (number->string (grep-match-column m)) ": ")]
         [dim (lambda (pieces) (list (list (apply string-append pieces) 'dim)))]
         [plain (lambda (pieces) pieces)]
         [before (append (list sign head)
                         (grep-match-text m (cond [mark #f] [(ps-planning?) 'removed] [else 'highlight])))])
    (append
     ((if mark dim plain) before)
     (list "\n")
     (if (ps-planning?)
         ;; 変更後の行は、変更前の行と桁をそろえる
         (let ([arrow (string-append sign (make-string (max 0 (- (string-length head) 3)) #\space) "=> ")])
           (append ((if (equal? mark 'off) dim plain)
                    (cons arrow (grep-match-replacement m (if (equal? mark 'off) #f 'added))))
                   (list "\n")))
         '()))))

;; 一致の番号を、ファイルごとに分ける（同じファイルのものは続いている）
(define (ps-group is)
  (let loop ([is is] [label #f] [group '()] [groups '()])
    (let ([close (lambda () (if (null? group) groups (cons (reverse group) groups)))])
      (if (null? is)
          (reverse (close))
          (let ([l (grep-match-label (ps-match (car is)))])
            (if (equal? l label)
                (loop (cdr is) label (cons (car is) group) groups)
                (loop (cdr is) l (list (car is)) (close))))))))

;; 1 つのファイルの、見出しと項目。逆の順に acc の前に足す（ps-group-rows も同じ）
(define (ps-group-pieces group acc)
  (let loop ([is group] [acc (cons "\n" (cons (list (grep-match-label (ps-match (car group))) 'heading) acc))])
    (if (null? is) acc (loop (cdr is) (ps-prepend (ps-pieces (car is)) acc)))))

(define (ps-group-rows group acc)
  (let ([two (ps-planning?)])
    (let loop ([is group] [acc (cons 'file acc)])
      (cond [(null? is) acc]
            [two (loop (cdr is) (cons (car is) (cons (car is) acc)))]
            [else (loop (cdr is) (cons (car is) acc))]))))

;; ファイルの並び groups を、f で逆の順に acc の前に足す
(define (ps-fold-groups f groups acc)
  (if (null? groups) acc (ps-fold-groups f (cdr groups) (f (car groups) acc))))

(define (ps-title-pieces) (map (lambda (l) (string-append l "\n")) ps-title))

(define (ps-set-rows!)
  (set! ps-rows (list->vector (reverse (ps-fold-groups ps-group-rows ps-groups (map (lambda (l) #f) ps-title))))))

(define (ps-windows b) (filter (lambda (w) (equal? (window-buffer w) b)) (window-list)))

;; 描き直す。出しているウィンドウのポイントは、(place いまの行) の行の頭に置く
(define (ps-draw! b place)
  (let ([windows (map (lambda (w) (cons w (with-current-buffer b (line-number-at-pos (window-point w)))))
                      (ps-windows b))])
    (with-current-buffer b
      (set-buffer-read-only! b #f)
      (delete-region! (point-min) (point-max))
      (clear-faces!)
      (goto-char! 0)
      (ps-set-rows!)
      (insert-styled! (reverse (ps-fold-groups ps-group-pieces ps-groups (reverse (ps-title-pieces)))))
      (set-buffer-read-only! b #t)
      (set-buffer-modified! b #f))
    (for-each (lambda (w)
                (let ([line (place (cdr w))])
                  (set-window-point! (car w) (with-current-buffer b (line-start (max 1 (min line (line-count))))))))
              windows)))

;; items を逆の順に acc の前に足す
(define (ps-prepend items acc)
  (if (null? items) acc (ps-prepend (cdr items) (cons (car items) acc))))

;; 届いた一致を、一覧のパスの順の所に足して、題を直す。どのウィンドウも、ポイントのある項目と、見えている所を保つ
(define (ps-add! r)
  (let* ([b (get-buffer ps-buffer-name)]
         [base (vector-length ps-matches)]
         [new (hash-ref r 'matches)]
         [titles (length ps-title)])
    (unless (null? new)
      (set! ps-matches (list->vector (append (vector->list ps-matches) new))))
    ;; places: 足す行（いまの番号）と、そこに足すファイル。後ろの行から順に並ぶ
    (let* ([merged (ps-merge (ps-group (range base (vector-length ps-matches))) (+ titles 1))]
           [places (cdr merged)]
           [windows (map (lambda (w) (ps-window-place b w)) (ps-windows b))])
      (set! ps-groups (car merged))
      (set! ps-title (ps-title-lines ps-query r))
      (with-current-buffer b
        (set-buffer-read-only! b #f)
        (for-each (lambda (p)
                    (goto-char! (line-start (car p)))
                    (insert-styled! (reverse (ps-group-pieces (cdr p) '()))))
                  places)
        (delete-region! (point-min) (line-start (+ titles 1)))
        (goto-char! 0)
        (insert-styled! (ps-title-pieces))
        (set-buffer-read-only! b #t)
        (set-buffer-modified! b #f))
      (ps-set-rows!)
      (let ([moved (lambda (line)
                     (if (<= line titles)
                         line
                         (+ line
                            (- (length ps-title) titles)
                            (apply + (map (lambda (p) (if (<= (car p) line) (length (ps-group-rows (cdr p) '())) 0))
                                          places)))))]
            [home ps-home])
        (set! ps-home (ps-first-line))
        (for-each (lambda (w) (ps-restore-window! b w home moved)) windows)))))

;; ウィンドウの、ポイントの行と桁、見えている初めの行
(define (ps-window-place b w)
  (with-current-buffer b
    (let* ([p (window-point w)] [line (line-number-at-pos p)])
      (list w line (- p (line-start line)) (line-number-at-pos (window-start w))))))

;; 足した後の位置に戻す。最初の項目から動かしていなければ、足した後の最初の項目に置く
(define (ps-restore-window! b place home moved)
  (let* ([w (car place)]
         [line (cadr place)]
         [col (caddr place)]
         [top (cadddr place)]
         [stay (and (equal? line home) (= col 0))]
         [line (if stay ps-home (moved line))])
    (set-window-point! w (with-current-buffer b (min (+ (line-start line) col) (line-end line))))
    (unless (or stay (= (moved top) top))
      (set-window-start! w (with-current-buffer b (line-start (moved top)))))))

;; いまの並び（ps-groups）に、ファイルの並び new を混ぜる。(混ぜた並び . ((行 . ファイル) …)) を返す。line は最初のファイルの行
(define (ps-merge new line)
  (let ([first (lambda (group) (ps-match (car group)))])
    (let loop ([old ps-groups] [new new] [line line] [acc '()] [places '()])
      (cond
        [(null? new) (cons (append (reverse acc) old) places)]
        [(or (null? old) (grep-match-before? (first (car new)) (first (car old))))
         (loop old (cdr new) line (cons (car new) acc) (cons (cons line (car new)) places))]
        [else
         (loop (cdr old) new (+ line (length (ps-group-rows (car old) '()))) (cons (car old) acc) places)]))))

;; すべてを描き直す（行の数は変わらない）
(define (ps-redraw!) (ps-draw! (current-buffer) (lambda (line) line)))

;; 項目 i の行だけを描き直す
(define (ps-redraw-item! i)
  (let* ([b (current-buffer)]
         [line (ps-find-row 1 (lambda (v) (equal? v i)))]
         [s (line-start line)]
         [t (line-start (+ line (if (ps-planning?) 2 1)))])
    (set-buffer-read-only! b #f)
    (remove-faces! s t)
    (delete-region! s t)
    (goto-char! s)
    (insert-styled! (ps-pieces i))
    (set-buffer-read-only! b #t)
    (set-buffer-modified! b #f)
    (goto-char! s)))

;; ---------------------------------------------------------------------------
;; 行と項目（行は 1 から）
;; ---------------------------------------------------------------------------

(define (ps-row-in rows line)
  (and (<= 1 line (vector-length rows)) (vector-ref rows (- line 1))))
(define (ps-row line) (ps-row-in ps-rows line))
(define (ps-line) (line-number-at-pos (point)))

;; 行 line から後ろで、(ok? 行の中身) が真になる最初の行（無ければ #f）
(define (ps-find-row line ok?)
  (cond [(> line (vector-length ps-rows)) #f]
        [(ok? (ps-row line)) line]
        [else (ps-find-row (+ line 1) ok?)]))

;; 一致 m と同じ場所（ファイルと行）の項目の行（無ければ #f）
(define (ps-row-of-place m)
  (let ([line (grep-match-line m)] [file (grep-match-file m)])
    (ps-find-row 1 (lambda (v)
                     (and (number? v)
                          (= (grep-match-line (ps-match v)) line)
                          (equal? (grep-match-file (ps-match v)) file))))))

;; まだ置き換えていない（外してもいない）項目か
(define (ps-pending? v) (and (number? v) (not (ps-mark v))))

;; 一覧の中で動かしているかを確かめる
(define (ps-check!)
  (unless (equal? (buffer-name (current-buffer)) ps-buffer-name) (user-error (tr "Not a list of matches")))
  (unless ps-query (user-error (tr "The extensions were reloaded, so the list no longer works (search again)"))))

(define (ps-check-replacing!)
  (ps-check!)
  (unless (ps-planning?) (user-error (tr "Not a list of replacements"))))

(define (ps-item-at-point)
  (ps-check!)
  (let ([v (ps-row (ps-line))])
    (if (number? v) v (user-error (tr "No location on this line")))))

;; ---------------------------------------------------------------------------
;; 移る
;; ---------------------------------------------------------------------------

;; 項目の場所を、ほかのウィンドウに見せる（選ぶウィンドウは変えない）
(define (ps-show! i)
  (let* ([m (ps-match i)] [b (find-file-noselect (grep-match-file m))] [here (selected-window)])
    (pop-to-other-window!)
    (when (equal? (selected-window) here) (user-error (tr "The window is too small to show it")))
    (switch-to-buffer! b)
    (goto-char! (grep-match-point m))
    (select-window! here)))

;; 項目の場所へ移る
(define (ps-goto! i)
  (let* ([m (ps-match i)] [b (find-file-noselect (grep-match-file m))])
    (pop-to-other-window!)
    (xref-push-point!)
    (switch-to-buffer! b)
    (goto-char! (grep-match-point m))))

;; n 個先（負なら前）の項目へ移って見せる。変更後の行には止まらない
(define (ps-move! n)
  (ps-check!)
  (let ([step (if (< n 0) -1 1)])
    (let loop ([k (abs n)] [line (ps-line)])
      (if (= k 0)
          (begin
            (goto-char! (line-start line))
            (when (number? (ps-row line)) (ps-show! (ps-row line))))
          (let ([cur (ps-row line)])
            (let find ([l (+ line step)])
              (cond
                [(or (< l 1) (> l (vector-length ps-rows)))
                 (user-error (if (< n 0) (tr "First item") (tr "Last item")))]
                [(and (number? (ps-row l)) (not (equal? (ps-row l) cur)) (not (equal? (ps-row l) (ps-row (- l 1)))))
                 (loop (- k 1) l)]
                [else (find (+ l step))])))))))

;; 行 line から後ろの、これから置き換える項目へ移って見せる（無ければ動かない）
(define (ps-next-pending! line)
  (let ([l (ps-find-row line ps-pending?)])
    (when l
      (goto-char! (line-start l))
      ;; 見せられなくても（ウィンドウが小さいなど）、置き換えは続けられる
      (with-handler (lambda (e) #f) (ps-show! (ps-row l))))))

;; ---------------------------------------------------------------------------
;; 外す、置き換える
;; ---------------------------------------------------------------------------

(define (ps-sum items) (apply + (map ps-count items)))

(define (ps-toggle!)
  (ps-check!)
  (let* ([line (ps-line)]
         [v (ps-row line)]
         [next (ps-find-row (+ line 1) (lambda (x) (if (number? v) (not (equal? x v)) (not (number? x)))))]
         [items (cond
                  [(number? v) (list v)]
                  ;; ファイルの見出し: 次の見出しまでのすべて
                  [(equal? v 'file) (ps-items-in (+ line 1) (or next (+ (vector-length ps-rows) 1)))]
                  [else (user-error (tr "No item on this line"))])]
         [items (filter (lambda (i) (not (equal? (ps-mark i) 'done))) items)])
    (when (null? items) (user-error (tr "Already replaced (C-/ in the file undoes it)")))
    ;; 1 つでも置き換えるものがあれば外し、すべて外してあれば戻す
    (let ([mark (if (null? (filter ps-pending? items)) #f 'off)])
      (for-each (lambda (i) (ps-set-mark! i mark)) items))
    (if (number? v) (ps-redraw-item! v) (ps-redraw!))
    (goto-char! (line-start (or next line)))
    (let ([n (ps-sum (filter ps-pending? (ps-indexes)))] [total (ps-sum (ps-indexes))])
      (message (if (ps-planning?)
                   (tr "{n} of {total} places will be replaced" 'n n 'total total)
                   (tr "{n} of {total} places will be replaced (r starts replacing)" 'n n 'total total))))))

;; 行 from から to の前までの項目（重ならないように）
(define (ps-items-in from to)
  (let loop ([line from] [last #f] [acc '()])
    (if (>= line to)
        (reverse acc)
        (let ([v (ps-row line)])
          (if (and (number? v) (not (equal? v last)))
              (loop (+ line 1) v (cons v acc))
              (loop (+ line 1) last acc))))))

;; 項目を置き換えて、印を付ける（描き直しはしない）。結果のハッシュを返す。1 つも置き換えられなければ、理由を知らせて終わる
(define (ps-replace! items)
  ;; 探し直している途中なら、いま見えているものを置き換える
  (project-grep-cancel!)
  (let ([r (grep-replace! (map ps-match items))])
    (when (= (hash-ref r 'count) 0) (user-error (or (ps-skipped r) (tr "Nothing to replace"))))
    (let loop ([is items] [done (hash-ref r 'done)])
      (unless (null? is)
        (when (car done) (ps-set-mark! (car is) 'done))
        (loop (cdr is) (cdr done))))
    r))

;; 置き換えなかったものの知らせ（無ければ #f）
(define (ps-skipped r)
  (and (hash-ref r 'reason)
       (tr "{n} places were not replaced: {why}" 'n (hash-ref r 'skipped) 'why (hash-ref r 'reason))))

;; この行の項目を置き換えて、次へ移る（置き換えないものの上なら、次へ移るだけ）
(define (ps-replace-and-next!)
  (ps-check-replacing!)
  (let* ([line (ps-line)] [i (ps-row line)] [next (ps-find-row line ps-pending?)])
    (cond
      [(not next) (user-error (tr "No more places to replace after this line"))]
      [(not (equal? (ps-row next) i)) (ps-next-pending! line)]
      [else
       (let ([r (ps-replace! (list i))])
         ;; 改行を入れると、後ろの項目の行の番号も変わる
         (if (regex-match "\n" (hash-ref ps-query 'to)) (ps-redraw!) (ps-redraw-item! i))
         (ps-next-pending! line)
         (message (tr "Replaced {n} places, {left} left (not saved)"
                      'n (hash-ref r 'count) 'left (ps-sum (filter ps-pending? (ps-indexes))))))])))

;; 行 line から後ろを、すべて置き換える
(define (ps-replace-from! line)
  (ps-check-replacing!)
  (let ([r (ps-replace! (filter ps-pending? (ps-items-in line (+ (vector-length ps-rows) 1))))])
    (ps-redraw!)
    (message (string-append
              (tr "Replaced {n} places in {files} files (not saved; C-x s saves them)"
                  'n (hash-ref r 'count) 'files (hash-ref r 'files))
              (if (ps-skipped r) (string-append "  " (ps-skipped r)) "")))))

;; 探し直す。すべて置き換えた後なら、残っている一致を見せる（置き換えた後の文字列を、また置き換えないように）
(define (ps-revert!)
  (ps-check!)
  (let ([finished (and (not (hash-empty? ps-marks))
                       (null? (filter ps-pending? (ps-indexes)))
                       (not (null? (filter (lambda (i) (equal? (ps-mark i) 'done)) (ps-indexes)))))])
    (ps-start! (if finished (hash-insert ps-query 'to #f) ps-query) #t)))

;; ---------------------------------------------------------------------------
;; モードとコマンド
;; ---------------------------------------------------------------------------

(define-mode project-search-mode "Search"
  (parent special-mode)
  (doc "The list of matches in the project (C-x p g). r replaces them, after showing every change.")
  (cmd project-search-goto "RET" "Go to the place on this line of the list (in another window)"
    (ps-goto! (ps-item-at-point)))
  (cmd project-search-show "C-o" "Show the place on this line of the list in another window"
    (ps-show! (ps-item-at-point)))
  (cmd project-search-next "n" "Move to the next item in the list and show its place" (ps-move! (or (prefix-arg) 1)))
  (cmd project-search-previous "p" "Move to the previous item in the list and show its place"
    (ps-move! (- 0 (or (prefix-arg) 1))))
  (cmd project-search-refresh "g" "Search again for the same thing" (ps-revert!))
  (cmd project-replace-matches "r" "Replace the matches of this list (shows the changes first)"
    (ps-check!)
    (ps-read-to ps-query (or (hash-ref ps-query 'to) "") #t))
  (cmd project-replace-toggle "d" "Exclude the item on this line from the replacement, or include it again (on a file name, the whole file)"
    (ps-toggle!)))

(define-mode project-replace-mode "Replace"
  (parent project-search-mode)
  (doc "The changes that C-x p r is about to make. Nothing is saved; C-x s saves the files.")
  (cmd project-replace-and-next ("SPC" "y") "Replace the item on this line of the list and go to the next one"
    (ps-replace-and-next!))
  (cmd project-replace-rest "!" "Replace the item on this line of the list and all the items after it"
    (ps-replace-from! (ps-line)))
  (cmd project-replace-apply "C-c C-c" "Make the replacements of this list (the files are not saved)"
    (ps-replace-from! 1))
  (cmd project-replace-quit "C-c C-k" "Quit replacing and go back to the list of matches"
    (ps-check-replacing!)
    (ps-start! (hash-insert ps-query 'to #f) #t)))

;; 尋ねずに探す: (project-search "文字列" [正規表現か] ["*.rs" などの範囲])
(define (project-search text . opts) (ps-begin! text #f opts))
;; 尋ねずに、フォルダの下を探す: (directory-search "文字列" "~/notes" [正規表現か] ["*.md" などの範囲])
(define (directory-search text dir . opts) (ps-begin-in! text #f (expand-file-name dir) #t opts))
;; 尋ねずに、置き換えるものを並べる（置き換えるのは、一覧で SPC や C-c C-c を押したとき）
(define (project-replace text to . opts) (ps-begin! text to opts))

(define (ps-begin! text to opts)
  (ps-begin-in! text to (or (ps-root) (default-directory)) (and (ps-in-list?) (hash-ref ps-query 'dir)) opts))

(define (ps-begin-in! text to root dir opts)
  (ps-start! (hash 'text text
                   'to to
                   'regex (and (pair? opts) (car opts) #t)
                   'files (or (and (pair? opts) (pair? (cdr opts)) (cadr opts)) "")
                   'root root
                   'dir dir)
             #f))

;;;###autoload
(define-command! "project-search" "Search the files of the project and list the matches (C-u to choose the files, M-r for regexp)"
  (lambda () (ps-ask (and (prefix-arg) #t) #f #f)))

;;;###autoload
(define-command! "project-replace" "Search the files of the project and list what to replace (C-u to choose the files, M-r for regexp)"
  (lambda () (ps-ask (and (prefix-arg) #t) #t #f)))

;;;###autoload
(define-command! "rgrep" "Search the files under a folder you choose and list the matches (C-u to choose the files, M-r for regexp)"
  (lambda () (ps-ask (and (prefix-arg) #t) #f #t)))
