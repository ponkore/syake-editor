;;; syake/calc — 計算機（emacs の M-x calc のうち、数の計算）
;;;
;;; 式を読むことと計算、数の見せ方は Rust（calc-eval、calc-apply、calc-format）。数を積む所（スタック）、表示、キーは、
;;; このファイルで決めている。キーは emacs の calc に合わせた。
;;;
;;;   C-x * c   計算機（*Calculator*）を開く。M-x calc
;;;   C-x * q   式を 1 つ打って、答えだけを見る。M-x quick-calc（C-u を付けると、答えをバッファに入れる）
;;;   C-x * g   リージョンの中の数を、計算機に積む
;;;
;;; 計算機の中のキー（1: が一番上の数）:
;;;
;;;   0〜9 .    数を打つ。RET か SPC で積む。+ などを続けて打てば、積んでから計算する。
;;;             1.5e3、16#ff、0xff、1:3（分数）とも書ける。負の数は _ で始める
;;;   '         式を打つ（'2*(3+4)）。$ は一番上の数、$$ はその下
;;;   + - * /   足す、引く、掛ける、割る     ^ べき乗   % 余り   \ 商（整数）
;;;   n & Q !   符号を変える、逆数、平方根、階乗
;;;   A F R     絶対値、切り捨て、四捨五入
;;;   S C T     sin、cos、tan（m d で度、m r でラジアン）
;;;   L E B     自然対数、e のべき、対数（底は一番上の数）     P 円周率
;;;   I H       次の関数を、逆関数（I S は asin）、10 を底とするもの（H L は log10）にする
;;;   RET       一番上の数をもう 1 つ積む     DEL 捨てる     TAB 上の 2 つを入れ替える     M-TAB 上の 3 つを回す
;;;   U / D     戻す / やり直す
;;;   d 0 / d 2 / d 6 / d 8    10 進 / 2 進 / 16 進 / 8 進で見せる     d g 桁の区切り
;;;   d n / d f / d s / d o    ふつう / 小数点の後の桁を決める / 指数 / 分数       p 見せる桁数
;;;   y         一番上の数を、計算機を開く前のバッファに入れる     M-w コピー     C-y 貼り付け     q 閉じる
;;;
;;; 数引数を付けると、+ などは上の n 個をまとめて計算する（C-u 5 + は 5 つの和）。

(define calc-buffer-name "*Calculator*")

;; 数（一番上が先頭。"7/2" のような、丸めていない文字列）、戻す先とやり直す先（数のリストのリスト）
(define calc-stack '())
(define calc-undos '())
(define calc-redos '())
;; 角度の単位、基数、見せる桁数、桁の区切り、見せ方（"normal" "fix" "sci" "frac"）、fix の桁数
(define calc-angle 'deg)
(define calc-radix 10)
(define calc-digits 12)
(define calc-group #f)
(define calc-style "normal")
(define calc-places 2)
;; 次の関数にかかるもの（I と H）
(define calc-inverse #f)
(define calc-hyper #f)
;; 数を打ち終えたら、続けて行う演算のキー（無ければ #f）
(define calc-after #f)
;; 計算機を開く前のバッファ
(define calc-origin #f)

(define (calc-show n) (calc-format n calc-radix calc-digits calc-group calc-style calc-places))

(define (calc-on?) (equal? (buffer-name (current-buffer)) calc-buffer-name))
(define (calc-check!) (unless (calc-on?) (user-error (tr "Not in the calculator"))))

;; ---------------------------------------------------------------------------
;; 描く
;; ---------------------------------------------------------------------------

(define (calc-title)
  (string-append
   (tr "Calculator") "  "
   (string-join
    (append (list (tr "{n} digits" 'n calc-digits) (if (equal? calc-angle 'deg) (tr "degrees") (tr "radians")))
            (if (= calc-radix 10) '() (list (tr "radix {n}" 'n calc-radix)))
            (cond [(equal? calc-style "fix") (list (tr "fixed {n}" 'n calc-places))]
                  [(equal? calc-style "sci") (list (tr "scientific"))]
                  [(equal? calc-style "frac") (list (tr "fractions"))]
                  [else '()])
            (if calc-inverse (list "Inv") '())
            (if calc-hyper (list "Hyp") '()))
    ", ")))

(define (calc-draw!)
  (let ([b (get-buffer-create calc-buffer-name)])
    (buffer-disable-undo! b)
    (set-buffer-mode! b 'calc-mode)
    (with-current-buffer b
      (set-buffer-read-only! b #f)
      (delete-region! (point-min) (point-max))
      (clear-faces!)
      (goto-char! 0)
      (insert-styled!
       (cons (list (calc-title) 'heading)
             (cons "\n"
                   (let loop ([ns calc-stack] [k 1] [acc (list "    .")])
                     (if (null? ns)
                         acc
                         (loop (cdr ns) (+ k 1)
                               (cons (list (string-append (calc-index k) "  ") 'comment)
                                     (cons (string-append (calc-show (car ns)) "\n") acc))))))))
      (set-buffer-read-only! b #t)
      (set-buffer-modified! b #f))
    (for-each (lambda (w)
                (when (equal? (window-buffer w) b)
                  (set-window-point! w (with-current-buffer b (point-max)))))
              (window-list))
    (when (calc-on?) (goto-char! (point-max)))))

(define (calc-index k)
  (let ([s (string-append (number->string k) ":")]) (string-append (make-string (max 0 (- 3 (string-length s))) #\space) s)))

;; スタックを変えて、戻せるようにする
(define (calc-set! stack)
  (set! calc-undos (calc-take 200 (cons calc-stack calc-undos)))
  (set! calc-redos '())
  (set! calc-stack stack)
  (set! calc-inverse #f)
  (set! calc-hyper #f)
  (calc-draw!))

(define (calc-take n xs) (if (or (= n 0) (null? xs)) '() (cons (car xs) (calc-take (- n 1) (cdr xs)))))
(define (calc-drop n xs) (if (or (= n 0) (null? xs)) xs (calc-drop (- n 1) (cdr xs))))

(define (calc-need n)
  (calc-check!)
  (when (< (length calc-stack) n) (user-error (tr "There are not enough numbers on the stack"))))

;; ---------------------------------------------------------------------------
;; 計算
;; ---------------------------------------------------------------------------

;; 上の n 個を除いて、値を積む
(define (calc-replace! n value) (calc-set! (cons value (calc-drop n calc-stack))))

;; 2 つの数の演算。数引数があれば、上の n 個を下から順に
(define (calc-binary! op)
  (let ([n (max 2 (abs (or (prefix-arg) 2)))])
    (calc-need n)
    (let ([args (reverse (calc-take n calc-stack))])
      (let loop ([a (car args)] [rest (cdr args)])
        (if (null? rest)
            (calc-replace! n a)
            (loop (calc-apply op (list a (car rest)) calc-angle) (cdr rest)))))))

(define (calc-unary! op)
  (calc-need 1)
  (calc-replace! 1 (calc-apply op (list (car calc-stack)) calc-angle)))

;; I と H の付け方で変わる関数。forms は、(ふつう I H IH)
(define (calc-function! forms)
  (let ([op (list-ref forms (+ (if calc-inverse 1 0) (if calc-hyper 2 0)))])
    (if (string? op)
        (calc-unary! op)
        (begin (calc-need 1) (calc-replace! 1 (op (car calc-stack)))))))

(define (calc-square n) (calc-apply "*" (list n n) calc-angle))
(define (calc-exp10 n) (calc-apply "^" (list "10" n) calc-angle))

(define (calc-push! n) (calc-set! (cons n calc-stack)))

;; 演算のキーと、すること（数を打っている間のキーとも共に使う）
(define calc-operations
  (hash
   "+" (lambda () (calc-binary! "+"))
   "-" (lambda () (calc-binary! "-"))
   "*" (lambda () (calc-binary! "*"))
   "/" (lambda () (calc-binary! "/"))
   "^" (lambda () (calc-binary! "^"))
   "%" (lambda () (calc-binary! "%"))
   "\\" (lambda () (calc-binary! "idiv"))
   "n" (lambda () (calc-unary! "neg"))
   "&" (lambda () (calc-unary! "inv"))
   "!" (lambda () (calc-unary! "fact"))
   "A" (lambda () (calc-unary! "abs"))
   "F" (lambda () (calc-function! '("floor" "ceil" "floor" "ceil")))
   "R" (lambda () (calc-function! '("round" "trunc" "round" "trunc")))
   "Q" (lambda () (calc-function! (list "sqrt" calc-square "sqrt" calc-square)))
   "S" (lambda () (calc-function! '("sin" "asin" "sin" "asin")))
   "C" (lambda () (calc-function! '("cos" "acos" "cos" "acos")))
   "T" (lambda () (calc-function! '("tan" "atan" "tan" "atan")))
   "L" (lambda () (calc-function! (list "ln" "exp" "log10" calc-exp10)))
   "E" (lambda () (calc-function! (list "exp" "ln" calc-exp10 "log10")))
   "B" (lambda () (calc-binary! "log"))
   "P" (lambda () (calc-check!) (calc-push! (calc-eval "pi" '() calc-angle)))
   "I" (lambda () (calc-check!) (set! calc-inverse (not calc-inverse)) (calc-draw!))
   "H" (lambda () (calc-check!) (set! calc-hyper (not calc-hyper)) (calc-draw!))))
(define (calc-do! key) ((hash-ref calc-operations key)))

;; ---------------------------------------------------------------------------
;; 数と式を打つ
;; ---------------------------------------------------------------------------

(define (calc-read-number! initial)
  (calc-check!)
  (set! calc-after #f)
  (read-string (tr "Number: ")
               (lambda (s)
                 (let ([after calc-after] [s (trim s)])
                   (set! calc-after #f)
                   (unless (equal? s "") (calc-push! (calc-eval (calc-negative s) calc-stack calc-angle)))
                   (when after (calc-do! after))))
               (cons 'initial initial)
               '(history . "calc")
               '(category . "calc")
               '(keymap . "calc-entry-mode")))

;; 頭の _ は負の印
(define (calc-negative s) (if (starts-with? s "_") (string-append "-" (substring s 1 (string-length s))) s))

;; 演算のキーを打った: 数を積んでから、そのコマンドを動かす。数の一部になる文字（1e の後の - と、16# の後の英字）なら入れる
(define (calc-entry-key! key)
  (let* ([text (minibuffer-contents)]
         [at (minibuffer-point)]
         [before (substring text 0 at)]
         [hex (regex-match "#|^[-_]?0[xX]" text)])
    (if (or (equal? text "")
            (and hex (regex-match "[A-Za-z]" key))
            (and (not hex) (regex-match "[eE]$" before)))
        (begin (set-minibuffer-contents! (string-append before key (substring text at (string-length text))))
               (set-minibuffer-point! (+ at 1)))
        (begin (set! calc-after key) (minibuffer-exit!)))))

(define-mode calc-entry-mode ""
  (doc "Keys while typing a number in the calculator.")
  (cmd calc-entry-done "SPC" "Calculator: push the number being typed" (minibuffer-exit!))
  (cmd calc-entry-operate ("+" "-" "*" "/" "^" "%" "\\" "&" "!" "n" "Q" "S" "C" "T" "L" "B" "R" "A" "F" "I" "H" "P")
    "Calculator: push the number being typed and do the operation of this key"
    (calc-entry-key! (typed-key))))

(define (calc-read-expression! initial)
  (calc-check!)
  (read-string (tr "Algebraic: ")
               (lambda (s) (unless (equal? (trim s) "") (calc-push! (calc-eval s calc-stack calc-angle))))
               (cons 'initial initial)
               '(history . "calc")
               '(category . "calc")))

;; 文字列の中の数（3 桁ごとの , は除く）
(define (calc-numbers text)
  (map (lambda (m) (calc-eval (regex-replace-all "[,_]" (car m) "") '() calc-angle))
       (regex-match-all "[-+]?(?:0[xX][0-9a-fA-F]+|\\d+(?:,\\d{3})*(?:_\\d+)*(?:\\.\\d+)?(?:[eE][-+]?\\d+)?|\\.\\d+)" text)))

(define (calc-push-text! text)
  (let ([ns (calc-numbers text)])
    (when (null? ns) (user-error (tr "No numbers")))
    (calc-set! (append (reverse ns) calc-stack))
    (message (tr "Pushed {n} numbers" 'n (length ns)))))

;; ---------------------------------------------------------------------------
;; モード
;; ---------------------------------------------------------------------------

(define (calc-display! radix style)
  (calc-check!)
  (when radix (set! calc-radix radix))
  (when style (set! calc-style style))
  (calc-draw!))

;; 数を尋ねて f に渡す
(define (calc-ask prompt from to f)
  (read-string prompt
               (lambda (s)
                 (let ([n (string->number (trim s))])
                   (unless (and n (integer? n) (<= from n to)) (user-error (tr "Type a number from {from} to {to}" 'from from 'to to)))
                   (f n)
                   (calc-draw!)))
               '(category . "calc")))

(define-mode calc-mode "Calc"
  (parent special-mode)
  (doc "A calculator with a stack (M-x calc). Type numbers and then the operation: 1 RET 2 +. ' reads an expression.")
  (cmd calc-digit ("0" "1" "2" "3" "4" "5" "6" "7" "8" "9" "." "#") "Calculator: type a number" (calc-read-number! (typed-key)))
  (cmd calc-negative-number "_" "Calculator: type a negative number" (calc-read-number! "_"))
  (cmd calc-algebraic-entry "'" "Calculator: type an expression such as 2*(3+4)" (calc-read-expression! ""))
  (cmd calc-dollar-entry "$" "Calculator: type an expression that starts with the top of the stack" (calc-read-expression! "$"))
  (cmd calc-plus "+" "Calculator: add" (calc-do! "+"))
  (cmd calc-minus "-" "Calculator: subtract" (calc-do! "-"))
  (cmd calc-times "*" "Calculator: multiply" (calc-do! "*"))
  (cmd calc-divide "/" "Calculator: divide" (calc-do! "/"))
  (cmd calc-power "^" "Calculator: raise to a power" (calc-do! "^"))
  (cmd calc-mod "%" "Calculator: remainder" (calc-do! "%"))
  (cmd calc-idiv "\\" "Calculator: integer quotient" (calc-do! "\\"))
  (cmd calc-change-sign "n" "Calculator: change the sign" (calc-do! "n"))
  (cmd calc-inv "&" "Calculator: reciprocal" (calc-do! "&"))
  (cmd calc-factorial "!" "Calculator: factorial" (calc-do! "!"))
  (cmd calc-abs "A" "Calculator: absolute value" (calc-do! "A"))
  (cmd calc-floor "F" "Calculator: round down (I F: round up)" (calc-do! "F"))
  (cmd calc-round "R" "Calculator: round to an integer (I R: drop the fraction)" (calc-do! "R"))
  (cmd calc-sqrt "Q" "Calculator: square root (I Q: square)" (calc-do! "Q"))
  (cmd calc-sin "S" "Calculator: sine (I S: arcsine)" (calc-do! "S"))
  (cmd calc-cos "C" "Calculator: cosine (I C: arccosine)" (calc-do! "C"))
  (cmd calc-tan "T" "Calculator: tangent (I T: arctangent)" (calc-do! "T"))
  (cmd calc-ln "L" "Calculator: natural logarithm (H L: base 10)" (calc-do! "L"))
  (cmd calc-exp "E" "Calculator: power of e (H E: power of 10)" (calc-do! "E"))
  (cmd calc-log "B" "Calculator: logarithm of the second number, with the top of the stack as the base" (calc-do! "B"))
  (cmd calc-pi "P" "Calculator: push pi" (calc-do! "P"))
  (cmd calc-inverse-flag "I" "Calculator: use the inverse of the next function" (calc-do! "I"))
  (cmd calc-hyperbolic-flag "H" "Calculator: use base 10 for the next L or E" (calc-do! "H"))
  (cmd calc-enter ("RET" "SPC") "Calculator: push the top of the stack again"
    (calc-need 1) (calc-push! (car calc-stack)))
  (cmd calc-pop ("DEL" "C-d") "Calculator: drop the top of the stack (with a prefix argument, that many)"
    (let ([n (max 1 (abs (or (prefix-arg) 1)))]) (calc-need n) (calc-set! (calc-drop n calc-stack))))
  (cmd calc-roll-down "TAB" "Calculator: exchange the top two numbers"
    (calc-need 2) (calc-set! (cons (cadr calc-stack) (cons (car calc-stack) (cddr calc-stack)))))
  (cmd calc-roll-up "M-TAB" "Calculator: bring the third number to the top"
    (calc-need 3) (calc-set! (cons (caddr calc-stack) (cons (car calc-stack) (cons (cadr calc-stack) (cdr (cddr calc-stack)))))))
  (cmd calc-undo ("U" "C-/") "Calculator: undo the last change of the stack"
    (calc-check!)
    (when (null? calc-undos) (user-error (tr "Nothing to undo")))
    (set! calc-redos (cons calc-stack calc-redos))
    (set! calc-stack (car calc-undos))
    (set! calc-undos (cdr calc-undos))
    (calc-draw!))
  (cmd calc-redo "D" "Calculator: redo the change of the stack that was undone"
    (calc-check!)
    (when (null? calc-redos) (user-error (tr "Nothing to redo")))
    (set! calc-undos (cons calc-stack calc-undos))
    (set! calc-stack (car calc-redos))
    (set! calc-redos (cdr calc-redos))
    (calc-draw!))
  (cmd calc-reset #f "Calculator: drop all the numbers and go back to the first settings"
    (calc-check!)
    (set! calc-angle 'deg)
    (set! calc-radix 10)
    (set! calc-digits 12)
    (set! calc-group #f)
    (set! calc-style "normal")
    (calc-set! '()))
  (cmd calc-degrees-mode "m d" "Calculator: use degrees" (calc-check!) (set! calc-angle 'deg) (calc-draw!))
  (cmd calc-radians-mode "m r" "Calculator: use radians" (calc-check!) (set! calc-angle 'rad) (calc-draw!))
  (cmd calc-decimal-radix "d 0" "Calculator: show numbers in decimal" (calc-display! 10 #f))
  (cmd calc-binary-radix "d 2" "Calculator: show numbers in binary" (calc-display! 2 #f))
  (cmd calc-octal-radix "d 8" "Calculator: show numbers in octal" (calc-display! 8 #f))
  (cmd calc-hex-radix "d 6" "Calculator: show numbers in hexadecimal" (calc-display! 16 #f))
  (cmd calc-radix "d r" "Calculator: choose the radix to show numbers in"
    (calc-check!) (calc-ask (tr "Radix (2-36): ") 2 36 (lambda (n) (set! calc-radix n))))
  (cmd calc-group-digits "d g" "Calculator: separate groups of digits, or stop separating them"
    (calc-check!) (set! calc-group (not calc-group)) (calc-draw!))
  (cmd calc-normal-notation "d n" "Calculator: show numbers in the usual form" (calc-display! #f "normal"))
  (cmd calc-fix-notation "d f" "Calculator: show a fixed number of digits after the point"
    (calc-check!)
    (calc-ask (tr "Digits after the point (0-100): ") 0 100
              (lambda (n) (set! calc-places n) (set! calc-style "fix"))))
  (cmd calc-sci-notation "d s" "Calculator: show numbers with exponents" (calc-display! #f "sci"))
  (cmd calc-frac-notation "d o" "Calculator: show numbers as fractions" (calc-display! #f "frac"))
  (cmd calc-precision "p" "Calculator: choose how many digits to show"
    (calc-check!) (calc-ask (tr "Digits to show (3-100): ") 3 100 (lambda (n) (set! calc-digits n))))
  (cmd calc-copy-to-buffer "y" "Calculator: insert the top of the stack into the buffer you came from" (calc-yank-out!))
  (cmd calc-copy-as-kill "M-w" "Calculator: copy the top of the stack"
    (calc-need 1) (kill-new (calc-show (car calc-stack))) (message (tr "Copied {text}" 'text (calc-show (car calc-stack)))))
  (cmd calc-yank "C-y" "Calculator: push the numbers in the last killed text" (calc-check!) (calc-push-text! (or (current-kill) ""))))

;; 一番上の数を、開く前のバッファのポイントに入れる（出しているウィンドウがあれば、そのポイント）
(define (calc-yank-out!)
  (calc-need 1)
  (unless (and calc-origin (buffer-live? calc-origin)) (user-error (tr "The buffer you came from is gone")))
  (let* ([text (calc-show (car calc-stack))]
         [here (selected-window)]
         [ws (filter (lambda (w) (equal? (window-buffer w) calc-origin)) (window-list))])
    (if (null? ws)
        (with-current-buffer calc-origin (insert! text))
        (begin (select-window! (car ws)) (insert! text) (select-window! here)))
    (message (tr "Inserted {text} into {name}" 'text text 'name (buffer-name calc-origin)))))

(define (calc-open!)
  (unless (calc-on?)
    (set! calc-origin (current-buffer))
    (calc-draw!)
    (pop-to-buffer! (get-buffer-create calc-buffer-name))
    (goto-char! (point-max))))

;;;###autoload
(define-command! "calc" "Open the calculator (a stack calculator like M-x calc in emacs)"
  (lambda () (calc-open!)))

;;;###autoload
(define-command! "calc-grab-region" "Push the numbers in the region on the stack of the calculator"
  (lambda ()
    (unless (region-active?) (user-error (tr "The region is not active")))
    (let ([text (buffer-substring (min (mark) (point)) (max (mark) (point)))])
      (calc-open!)
      (calc-push-text! text))))

;;;###autoload
(define-command! "quick-calc" "Calculate an expression and show the answer, which is also copied (with a prefix argument, insert it)"
  (lambda ()
    (let ([into (prefix-arg)])
      (read-string (tr "Quick calc: ")
                   (lambda (s)
                     (let* ([n (calc-eval s calc-stack calc-angle)]
                            [text (calc-format n 10 calc-digits #f "normal" 0)]
                            [radix (lambda (r) (calc-format n r calc-digits #f "normal" 0))])
                       (if into
                           (insert! text)
                           (begin
                             (kill-new text)
                             ;; 整数なら、16 進、8 進、2 進も
                             (message (string-append (trim s) " => " text
                                                     (if (and (regex-match "^-?\\d{1,15}$" n))
                                                         (string-append "  (" (radix 16) ", " (radix 8) ", " (radix 2) ")")
                                                         "")))))))
                   '(history . "calc")
                   '(category . "calc")))))
