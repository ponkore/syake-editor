;;; syake/structural-edit — 括弧を、組のまま組み替える（emacs の smartparens、paredit）
;;;
;;; 括弧と引用符の対応を読むことは Rust が受け持つ（enclosing-pair、next-item など）。どう組み替えるかは、この
;;; ファイルで決めている。コマンドの名前は smartparens に合わせた。| はポイント。
;;;
;;;   C-x j s   次の項目を中へ入れる          f(a|), b    →  f(a|, b)      C-M-<right> でも
;;;   C-x j b   最後の項目を外へ出す          f(a|, b)    →  f(a|), b      C-M-<left> でも
;;;   C-x j S   前の項目を中へ入れる          a (b|)      →  (a b|)
;;;   C-x j B   最初の項目を外へ出す          (a b|)      →  a (b|)
;;;   C-x j u   囲んでいる対を外す            f((a|))     →  f(a|)
;;;   C-x j r   囲んでいる対を、次に打った文字のものに替える            (a|)  →  [a|]
;;;   C-x j w   次の項目（リージョンがあれば、それ）を、次に打った文字で囲む   |a b  →  (|a) b
;;;   C-x j x   囲んでいる対ごと、次の項目（リージョンがあれば、それ）だけに置き換える   f(|a, b)  →  |a
;;;
;;; 「項目」は、空白か区切り（, と ;）までの、つながったもの（a.b(c) など）。Lisp では空白だけで区切る。
;;; HTML のタグ、LaTeX の \\begin と \\end、シェルの if と fi なども、対として扱う。r と w では、< でタグの名前を、
;;; \\ で LaTeX の環境の名前を尋ねる。
;;; 数引数の数だけ繰り返す。u と r は、文字列の中では引用符に効く。何行かの項目を動かしたら、字下げも合わせる。
;;;
;;; 組み替え方を作れる。たとえば、囲んでいる対の中身を消す:
;;;
;;;   (define-command! "delete-inside-pair" "囲んでいる対の中身を消す"
;;;     (lambda ()
;;;       (let ([e (or (enclosing-pair (point)) (user-error "対の中ではない"))])
;;;         (delete-region! (list-ref e 1) (list-ref e 2)))))
;;;   (each-cursor-command! "delete-inside-pair" #t)

;; 対（enclosing-pair の結果）の、開きの始めと終わり、閉じの始めと終わり
(define (se-open e) (list-ref e 0))
(define (se-open-end e) (list-ref e 1))
(define (se-close e) (list-ref e 2))
(define (se-close-end e) (list-ref e 3))
(define (se-open-text e) (buffer-substring (se-open e) (se-open-end e)))
(define (se-close-text e) (buffer-substring (se-close e) (se-close-end e)))

(define (se-times f)
  (let loop ([k (abs (or (prefix-arg) 1))])
    (when (> k 0) (f) (loop (- k 1)))))

(define (se-no-pair) (user-error (tr "No enclosing pair")))

;; 位置 pos を囲んでいる括弧（引用符は飛ばして、その外の括弧）
(define (se-bracket pos)
  (let ([e (enclosing-pair pos)])
    ;; r#"…"# のように、開きと閉じの違う引用符もある
    (if (and e (or (equal? (se-open-text e) (se-close-text e)) (regex-match "[\"'`]$" (se-open-text e))))
        (se-bracket (se-open e))
        e)))

(define (se-insert! pos text) (save-excursion (goto-char! pos) (insert! text)))
(define (se-blank? from to) (equal? (trim (buffer-substring from to)) ""))
;; 位置 pos の前後がどちらも語の文字で、くっつけると 1 つの語になるか
(define (se-touching? pos)
  (and (> pos (point-min)) (< pos (point-max))
       (regex-match "^\\w\\w$" (buffer-substring (forward-chars pos -1) (forward-chars pos 1)))))

;; 行 from から to までを、from 行の望ましい字下げに合わせてずらす（行の中の形は保つ）。字下げで意味の変わる言語
;; （Python など）では何もしない
(define (se-reindent! from to)
  (when (<= from to)
    (let ([want (wanted-indentation from)])
      (when want (shift-lines! from to (- want (line-indentation from)))))))

;; 項目 r が行の頭から始まっていれば、その最初と最後の行（でなければ #f）
(define (se-lines-of r)
  (let ([from (line-number-at-pos (car r))])
    (and (se-blank? (line-start from) (car r)) (cons from (line-number-at-pos (cadr r))))))
(define (se-reindent-lines! ls) (when ls (se-reindent! (car ls) (cdr ls))))

;; ---------------------------------------------------------------------------
;; 入れる、出す
;; ---------------------------------------------------------------------------

;; 閉じだけの行（`}` だけの行など。後ろにも何も無い）なら、その行の番号（でなければ #f）
(define (se-own-line e)
  (let ([line (line-number-at-pos (se-close e))])
    (and (> line (line-number-at-pos (se-open e)))
         (se-blank? (line-start line) (se-close e))
         (se-blank? (se-close-end e) (line-end line))
         line)))
;; 行 line の頭から、次の行の頭まで（最後の行なら、前の改行から）を消す
(define (se-delete-line! line)
  (if (< line (line-count))
      (delete-region! (line-start line) (line-start (+ line 1)))
      (delete-region! (line-end (- line 1)) (line-end line))))
;; 項目の後ろに続く区切り（; と ,）の後ろ
(define (se-after-separator pos)
  (if (and (< pos (point-max)) (member (char-after pos) (list #\; #\,))) (forward-chars pos 1) pos))

;; 括弧 e の後ろの項目を中へ入れる。無ければ、その外の括弧で試す
(define (se-slurp-forward! e)
  (unless e (user-error (tr "Nothing after the brackets to take in")))
  (let ([item (next-item (se-close-end e))])
    (if (not item)
        (se-slurp-forward! (se-bracket (se-open e)))
        (let ([close (se-close-text e)]
              [empty (se-blank? (se-open-end e) (se-close e))]
              [lines (se-lines-of item)]
              [own (se-own-line e)])
          (if (and own lines (not empty))
              ;; 閉じだけの行を、項目の次の行へ動かす
              (let ([prefix (buffer-substring (line-start own) (se-close e))])
                (se-insert! (se-after-separator (cadr item)) (string-append "\n" prefix close))
                (se-delete-line! own)
                (se-reindent! (- (car lines) 1) (- (cdr lines) 1)))
              (begin
                (se-insert! (cadr item) close)
                ;; 空の括弧に入れるなら、間の空白と区切りは要らない
                (delete-region! (se-close e) (if empty (car item) (se-close-end e)))
                (when (se-touching? (se-close e)) (se-insert! (se-close e) " "))
                (unless empty (se-reindent-lines! lines))))))))

;; 括弧 e の最後の項目を外へ出す
(define (se-barf-forward! e)
  (unless e (se-no-pair))
  (let ([last (previous-item (se-close e))])
    (unless last (user-error (tr "Nothing in the brackets to move out")))
    (let* ([before (previous-item (car last))]
           [to (if before (cadr before) (se-open-end e))]
           [close (se-close-text e)]
           [lines (se-lines-of last)]
           [own (se-own-line e)])
      (if (and own lines (> (car lines) (line-number-at-pos (se-open e))))
          ;; 閉じだけの行を、項目の前の行へ動かす
          (let ([prefix (buffer-substring (line-start own) (se-close e))])
            (se-delete-line! own)
            (se-insert! (line-start (car lines)) (string-append prefix close "\n"))
            (se-reindent! (+ (car lines) 1) (+ (cdr lines) 1)))
          (begin
            (delete-region! (se-close e) (se-close-end e))
            (se-insert! to (if (= to (car last)) (string-append close " ") close))
            (se-reindent-lines! lines))))))

(define (se-slurp-backward! e)
  (unless e (user-error (tr "Nothing before the brackets to take in")))
  (let ([item (previous-item (se-open e))])
    (if (not item)
        (se-slurp-backward! (se-bracket (se-open e)))
        (let ([open (se-open-text e)] [empty (se-blank? (se-open-end e) (se-close e))])
          (delete-region! (if empty (cadr item) (se-open e)) (se-open-end e))
          (when (and (not empty) (se-touching? (se-open e))) (se-insert! (se-open e) " "))
          (se-insert! (car item) open)))))

(define (se-barf-backward! e)
  (unless e (se-no-pair))
  (let ([first (next-item (se-open-end e))])
    (unless first (user-error (tr "Nothing in the brackets to move out")))
    (let* ([after (next-item (cadr first))]
           [to (if after (car after) (se-close e))]
           [open (se-open-text e)])
      (se-insert! to (if (= to (cadr first)) (string-append " " open) open))
      (delete-region! (se-open e) (se-open-end e)))))

;;;###autoload
(define-command! "sp-forward-slurp-sexp" "Take the item after the enclosing brackets into them: f(a), b becomes f(a, b)"
  (lambda () (se-times (lambda () (se-slurp-forward! (or (se-bracket (point)) (se-no-pair)))))))

;;;###autoload
(define-command! "sp-forward-barf-sexp" "Move the last item in the enclosing brackets out of them: f(a, b) becomes f(a), b"
  (lambda () (se-times (lambda () (se-barf-forward! (se-bracket (point)))))))

;;;###autoload
(define-command! "sp-backward-slurp-sexp" "Take the item before the enclosing brackets into them: a (b) becomes (a b)"
  (lambda () (se-times (lambda () (se-slurp-backward! (or (se-bracket (point)) (se-no-pair)))))))

;;;###autoload
(define-command! "sp-backward-barf-sexp" "Move the first item in the enclosing brackets out of them: (a b) becomes a (b)"
  (lambda () (se-times (lambda () (se-barf-backward! (se-bracket (point)))))))

;; ---------------------------------------------------------------------------
;; 外す、替える、囲む
;; ---------------------------------------------------------------------------

;;;###autoload
(define-command! "sp-unwrap-sexp" "Remove the enclosing brackets or quotation marks, and keep what is in them"
  (lambda ()
    (se-times
     (lambda ()
       (let* ([e (or (enclosing-pair (point)) (se-no-pair))]
              [first (next-item (se-open-end e))]
              ;; 中身が次の行から始まっていれば、その行から閉じ括弧の前まで
              [lines (and first (se-lines-of first) (cons (line-number-at-pos (car first)) (line-number-at-pos (cadr (or (previous-item (se-close e)) first)))))])
         (se-delete-mark! (se-close e) (se-close-end e))
         (let ([gone (se-delete-mark! (se-open e) (se-open-end e))])
           (se-reindent-lines! (and lines (cons (- (car lines) gone) (- (cdr lines) gone))))))))))

;; 対の片方を消す。タグや begin のような 2 文字以上のものだけの行は、行ごと消す。消した行の数を返す
(define (se-delete-mark! from to)
  (let ([line (line-number-at-pos from)])
    (if (and (> (- to from) 1) (> (line-count) 1)
             (se-blank? (line-start line) from) (se-blank? to (line-end line)))
        (begin (se-delete-line! line) 1)
        (begin (delete-region! from to) 0))))

;; 打った文字の対で f を呼ぶ。< ならタグの、\ なら LaTeX の環境の名前を尋ねてから
(define (se-with-typed-pair f)
  (let* ([c (typed-key)] [pair (and c (pair-of c))])
    (cond [pair (f pair)]
          [(equal? c "<")
           (se-with-name (tr "Tag: ")
             (lambda (s) (f (list (string-append "<" s ">") (string-append "</" (car (split-whitespace s)) ">")))))]
          [(equal? c "\\")
           (se-with-name (tr "Environment: ")
             (lambda (s) (f (list (string-append "\\begin{" s "}") (string-append "\\end{" s "}")))))]
          [else (user-error (tr "{key} is not a character of a pair" 'key (or c "")))])))
(define (se-with-name prompt f)
  (read-string prompt (lambda (s) (let ([s (trim s)]) (unless (equal? s "") (f s))))))

;;;###autoload
(define-command! "sp-rewrap-sexp" "Change the enclosing brackets or quotation marks to the kind typed next"
  (lambda ()
    (unless (enclosing-pair (point)) (se-no-pair))
    (read-key! (tr "Change the pair to: ") "sp-rewrap-sexp-with")))

;;;###autoload
(define-command! "sp-rewrap-sexp-with" "Change the enclosing pair to the kind just typed (used by sp-rewrap-sexp)"
  (lambda ()
    (se-with-typed-pair
     (lambda (to)
       (let ([e (or (enclosing-pair (point)) (se-no-pair))])
         (delete-region! (se-close e) (se-close-end e))
         (se-insert! (se-close e) (cadr to))
         ;; ポイントが中身の先頭にあれば、開きの後ろに残す
         (if (= (point) (se-open-end e))
             (se-change-open! e (car to))
             (save-excursion (se-change-open! e (car to)))))))))

;; 開きを text に替える（ポイントは、その後ろになる）
(define (se-change-open! e text)
  (goto-char! (se-open e))
  (insert! text)
  (delete-region! (point) (+ (point) (- (se-open-end e) (se-open e)))))

;; 囲むもの: リージョンか、次の項目
(define (se-target)
  (cond [(and (region-active?) (< (region-beginning) (region-end))) (list (region-beginning) (region-end))]
        [(next-item (point)) => (lambda (item) item)]
        [else (user-error (tr "Nothing after point"))]))

;;;###autoload
(define-command! "sp-wrap-sexp" "Wrap the next item, or the region, in the kind of brackets or quotation marks typed next"
  (lambda ()
    (se-target)
    (read-key! (tr "Wrap in: ") "sp-wrap-sexp-with")))

;;;###autoload
(define-command! "sp-wrap-sexp-with" "Wrap the next item, or the region, in the pair just typed (used by sp-wrap-sexp)"
  (lambda ()
    (se-with-typed-pair
     (lambda (pair)
       (let ([r (se-target)])
         (goto-char! (cadr r))
         (insert! (cadr pair))
         (goto-char! (car r))
         (insert! (car pair))
         (deactivate-mark!))))))

;;;###autoload
(define-command! "sp-raise-sexp" "Replace the enclosing brackets (and the function name before them) with the next item, or the region"
  (lambda ()
    (let* ([r (se-target)]
           [text (buffer-substring (car r) (cadr r))]
           [e (or (se-bracket (car r)) (se-no-pair))]
           ;; f( や 'の f と ' も、囲みのうち
           [name (previous-item (se-open e))]
           [from (if (and name (= (cadr name) (se-open e))) (car name) (se-open e))]
           [at (max 0 (min (- (point) (car r)) (- (cadr r) (car r))))]
           ;; 何行かにまたがるなら、始めの行の字下げが変わった分だけ、残りの行もずらす
           [old (line-indentation (line-number-at-pos (car r)))]
           [rows (- (line-number-at-pos (cadr r)) (line-number-at-pos (car r)))]
           [safe (wanted-indentation (line-number-at-pos (car r)))])
      (replace-region! from (se-close-end e) text)
      (goto-char! (+ from at))
      (when (and safe (> rows 0))
        (let ([l (line-number-at-pos from)])
          (shift-lines! (+ l 1) (+ l rows) (- (line-indentation l) old))))
      (deactivate-mark!))))
