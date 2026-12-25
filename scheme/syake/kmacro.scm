;;; syake/kmacro — キーボードマクロの名前、カウンタ、リング、編集（emacs の kmacro と edmacro。
;;; docs/concept-r4.md §5-1、§10-6 の 2）
;;;
;;; 記録と実行（C-x (、C-x )、C-x e）と、前に記録したマクロを残すリングは組み込み。ここでは:
;;;
;;;   C-x C-k n    kmacro-name-last-macro      名前を入れてコマンドにする（M-x で呼べる。このセッションの間だけ）。
;;;                                            init.scm に書く形を kill ring にも入れる（C-y で init.scm に貼れば残る）
;;;   M-x insert-kbd-macro                     名前を入れ、init.scm に書く形をポイントに入れる
;;;
;;;   カウンタ（記録を始めると 0 に戻る。C-u 5 C-x ( なら 5 から）:
;;;   C-x C-k C-i  kmacro-insert-counter       カウンタを入れて 1 足す（数引数があれば、その数を足す）
;;;   C-x C-k C-c  kmacro-set-counter          カウンタを決める（数引数か、ミニバッファで。記録の前なら、次の記録の始めの値）
;;;   C-x C-k C-a  kmacro-add-counter          カウンタに足す（数引数か、ミニバッファで）
;;;   C-x C-k C-f  kmacro-set-format           カウンタの書式（%d、%03d、%x、%X、%o。記録の前なら、次の記録からも）
;;;
;;;   リング（前に記録したマクロ。8 つまで）:
;;;   C-x C-k C-n  kmacro-cycle-ring-next      リングの次のマクロを、最後のマクロにする
;;;   C-x C-k C-p  kmacro-cycle-ring-previous  リングの前のマクロを、最後のマクロにする
;;;   C-x C-k C-v  kmacro-view-macro           最後のマクロを見せる
;;;   C-x C-k C-d  kmacro-delete-ring-head     最後のマクロを消す（リングの次のものが最後になる）
;;;   C-x C-k C-t  kmacro-swap-ring            最後のマクロと、リングの次のものを入れ替える
;;;
;;;   C-x C-k e / C-x C-k RET  kmacro-edit-macro  最後のマクロを *Edit Macro* バッファで直す
;;;                                            （キーを空白か改行で区切って書く。C-c C-c で決め、C-c C-k でやめる）
;;;
;;; 書く形は、組み込みの execute-kbd-macro を呼ぶコマンド（数引数は回数）:
;;;
;;;   (define-command! "my-macro" "キーボードマクロ: C-a C-k C-n"
;;;     (lambda () (execute-kbd-macro "C-a C-k C-n" (or (prefix-arg) 1))))
;;;
;;; ほかに組み込みの (last-kbd-macro)、(set-last-kbd-macro! "C-a C-k")（"" で無くす）、(kbd-macro-ring)、
;;; (set-kbd-macro-ring! '("C-a" …))、(kbd-macro-recording?) と、フック kmacro-start（記録を始めた後。数引数か #f）
;;; も使える。カウンタは (kmacro-counter)、(kmacro-set-counter-value! n) で読み書きできる。

(provide kmacro-form kmacro-counter kmacro-set-counter-value! kmacro-format-counter)

;; 文字列の中の " と \ を逃がす
(define (kmacro-quote s)
  (let loop ([cs (string->list s)] [acc '()])
    (cond
      [(null? cs) (list->string (reverse acc))]
      [(or (char=? (car cs) #\") (char=? (car cs) #\\)) (loop (cdr cs) (cons (car cs) (cons #\\ acc)))]
      [else (loop (cdr cs) (cons (car cs) acc))])))

;; init.scm に書く形
(define (kmacro-form name keys)
  (let ([n (kmacro-quote name)]
        [k (kmacro-quote keys)])
    (string-append "(define-command! \"" n "\" \"" (tr "Keyboard macro: {keys}" 'keys k) "\"\n"
                   "  (lambda () (execute-kbd-macro \"" k "\" (or (prefix-arg) 1))))\n")))

(define (kmacro-last-or-error)
  (let ([keys (last-kbd-macro)])
    (when (not keys)
      (error (tr "No keyboard macro (C-x ( records one)")))
    keys))

;;;###autoload
(define-command! "kmacro-name-last-macro" "Name the last keyboard macro and make it a command (and copy the code for init.scm to the kill ring)"
  (lambda ()
    (let ([keys (kmacro-last-or-error)])
      (read-string (tr "Name of the macro (to run it with M-x): ")
                   (lambda (name)
                     (when (equal? name "")
                       (error (tr "The name is empty")))
                     (define-command! name (tr "Keyboard macro: {keys}" 'keys keys)
                       (lambda () (execute-kbd-macro keys (or (prefix-arg) 1))))
                     (kill-new (kmacro-form name keys))
                     (message (tr "M-x {name} runs it (the text for init.scm is in the kill ring; C-y inserts it)" 'name name)))
                   '(history . "kmacro-name")))))

;;;###autoload
(define-command! "insert-kbd-macro" "Insert the last keyboard macro at point as code for init.scm"
  (lambda ()
    (let ([keys (kmacro-last-or-error)])
      (read-string (tr "Name of the macro (to run it with M-x): ")
                   (lambda (name) (insert! (kmacro-form name keys)))
                   '(history . "kmacro-name")))))

;; ---------------------------------------------------------------------------
;; カウンタ
;; ---------------------------------------------------------------------------

(define km-counter 0)
(define km-format "%d")
;; 記録の前に決めた、次の記録の始めの値と書式
(define km-initial #f)
(define km-default-format "%d")

(define (kmacro-counter) km-counter)
(define (kmacro-set-counter-value! n) (set! km-counter n))

;; 記録を始めたら、カウンタと書式を戻す（数引数があれば、その値から）
(add-hook! "kmacro-start"
           (lambda (arg)
             (set! km-counter (or arg km-initial 0))
             (set! km-initial #f)
             (set! km-format km-default-format)))

(define (km-digits n base upper)
  (let ([ds (if upper "0123456789ABCDEF" "0123456789abcdef")])
    (let loop ([n n] [acc '()])
      (let ([acc (cons (string-ref ds (remainder n base)) acc)])
        (if (< n base) (list->string acc) (loop (quotient n base) acc))))))

(define (km-pad s width zero)
  (if (< (string-length s) width)
      (km-pad (string-append (if zero "0" " ") s) width zero)
      s))

;; 書式で数を文字にする（%d、%5d、%05d、%x、%X、%o、%%。ほかの文字はそのまま）
(define (kmacro-format-counter fmt n)
  (let loop ([cs (string->list fmt)] [acc ""])
    (cond
      [(null? cs) acc]
      [(and (char=? (car cs) #\%) (pair? (cdr cs)))
       (let spec ([rest (cdr cs)] [zero #f] [width 0] [started #f])
         (let ([c (if (null? rest) #f (car rest))])
           (cond
             [(not c) (string-append acc "%")]
             [(and (char=? c #\0) (not started)) (spec (cdr rest) #t width #t)]
             [(and (char>=? c #\0) (char<=? c #\9))
              (spec (cdr rest) zero (+ (* width 10) (- (char->integer c) 48)) #t)]
             [(char=? c #\%) (loop (cdr rest) (string-append acc "%"))]
             [(member c (list #\d #\x #\X #\o))
              (let* ([base (cond [(char=? c #\d) 10] [(char=? c #\o) 8] [else 16])]
                     [digits (km-digits (abs n) base (char=? c #\X))]
                     [s (if (< n 0) (string-append "-" digits) digits)])
                (loop (cdr rest) (string-append acc (km-pad s width zero))))]
             [else (loop rest (string-append acc "%"))])))]
      [else (loop (cdr cs) (string-append acc (string (car cs))))])))

(define (km-read-number prompt k)
  (read-string prompt
               (lambda (s)
                 (let ([n (string->number s)])
                   (if (and n (integer? n)) (k n) (error (tr "Not a number: {text}" 'text s)))))
               '(history . "kmacro-counter")))

;;;###autoload
(define-command! "kmacro-insert-counter" "Insert the keyboard macro counter and add 1 (or the prefix argument)"
  (lambda ()
    (insert! (kmacro-format-counter km-format km-counter))
    (set! km-counter (+ km-counter (or (prefix-arg) 1)))))

;;;###autoload
(define-command! "kmacro-set-counter" "Set the keyboard macro counter (from the prefix argument or the minibuffer; before recording, the starting value)"
  (lambda ()
    (let ([set (lambda (n)
                 (set! km-counter n)
                 (unless (kbd-macro-recording?) (set! km-initial n))
                 (message (tr "Counter: {n}" 'n n)))])
      (if (prefix-arg) (set (prefix-arg)) (km-read-number (tr "Counter value: ") set)))))

;;;###autoload
(define-command! "kmacro-add-counter" "Add to the keyboard macro counter (from the prefix argument or the minibuffer)"
  (lambda ()
    (let ([add (lambda (n)
                 (set! km-counter (+ km-counter n))
                 (message (tr "Counter: {n}" 'n km-counter)))])
      (if (prefix-arg) (add (prefix-arg)) (km-read-number (tr "Add to the counter: ") add)))))

;;;###autoload
(define-command! "kmacro-set-format" "Set the format of the keyboard macro counter (%d, %03d, %x etc.; empty means %d)"
  (lambda ()
    (read-string (tr "Counter format (such as %d, %03d or %x): ")
                 (lambda (s)
                   (let ([f (if (equal? s "") "%d" s)])
                     (set! km-format f)
                     (unless (kbd-macro-recording?) (set! km-default-format f))
                     (message (tr "Counter format: {format} (example: {example})" 'format f 'example (kmacro-format-counter f km-counter)))))
                 '(history . "kmacro-format"))))

;; ---------------------------------------------------------------------------
;; リング
;; ---------------------------------------------------------------------------

(define (km-show)
  (let ([last (last-kbd-macro)] [n (length (kbd-macro-ring))])
    (message (if last
                 (if (= n 0)
                     (tr "Macro: {keys}" 'keys last)
                     (tr "Macro: {keys} ({n} more in the ring)" 'keys last 'n n))
                 (tr "No keyboard macro")))))

(define (km-ring-or-error)
  (let ([ring (kbd-macro-ring)])
    (when (null? ring) (error (tr "No other macros in the ring")))
    ring))

(define (km-butlast xs) (reverse (cdr (reverse xs))))

;;;###autoload
(define-command! "kmacro-cycle-ring-next" "Make the next macro in the keyboard macro ring the last macro"
  (lambda ()
    (let ([ring (km-ring-or-error)] [last (kmacro-last-or-error)])
      (set-last-kbd-macro! (car ring))
      (set-kbd-macro-ring! (append (cdr ring) (list last)))
      (km-show))))

;;;###autoload
(define-command! "kmacro-cycle-ring-previous" "Make the previous macro in the keyboard macro ring the last macro"
  (lambda ()
    (let ([ring (km-ring-or-error)] [last (kmacro-last-or-error)])
      (set-last-kbd-macro! (car (reverse ring)))
      (set-kbd-macro-ring! (cons last (km-butlast ring)))
      (km-show))))

;;;###autoload
(define-command! "kmacro-view-macro" "Show the last keyboard macro"
  (lambda () (km-show)))

;;;###autoload
(define-command! "kmacro-delete-ring-head" "Delete the last keyboard macro (the next in the ring becomes the last)"
  (lambda ()
    (kmacro-last-or-error)
    (let ([ring (kbd-macro-ring)])
      (if (null? ring)
          (set-last-kbd-macro! "")
          (begin
            (set-last-kbd-macro! (car ring))
            (set-kbd-macro-ring! (cdr ring))))
      (km-show))))

;;;###autoload
(define-command! "kmacro-swap-ring" "Swap the last keyboard macro with the next one in the ring"
  (lambda ()
    (let ([ring (km-ring-or-error)] [last (kmacro-last-or-error)])
      (set-last-kbd-macro! (car ring))
      (set-kbd-macro-ring! (cons last (cdr ring)))
      (km-show))))

;; ---------------------------------------------------------------------------
;; 編集（*Edit Macro*）
;; ---------------------------------------------------------------------------

(define km-edit-buffer-name "*Edit Macro*")
(define km-edit-return #f)
(define (km-edit-header)
  (string-append
   ";; " (tr "Edit the keyboard macro. C-c C-c finishes, C-c C-k cancels.") "\n"
   ";; " (tr "Separate keys with spaces or newlines (such as C-a C-k C-n; SPC is a space, RET is a newline). Lines that start with ;; are comments")
   "\n"))

;; 空白で区切った語のリスト
(define (km-words s)
  (let loop ([cs (string->list s)] [cur '()] [acc '()])
    (let ([flush (lambda () (if (null? cur) acc (cons (list->string (reverse cur)) acc)))])
      (cond
        [(null? cs) (reverse (flush))]
        [(or (char=? (car cs) #\space) (char=? (car cs) #\tab) (char=? (car cs) #\newline) (char=? (car cs) #\return))
         (loop (cdr cs) '() (flush))]
        [else (loop (cdr cs) (cons (car cs) cur) acc)]))))

;; キーを行に分ける（RET の後と、60 桁を超える前で改行する）
(define (km-layout keys)
  (let loop ([ks keys] [line ""] [acc ""])
    (cond
      [(null? ks) (if (equal? line "") acc (string-append acc line "\n"))]
      [else
       (let* ([k (car ks)]
              [line2 (if (equal? line "") k (string-append line " " k))])
         (cond
           [(equal? k "RET") (loop (cdr ks) "" (string-append acc line2 "\n"))]
           [(and (> (string-length line2) 60) (not (equal? line "")))
            (loop ks "" (string-append acc line "\n"))]
           [else (loop (cdr ks) line2 acc)]))])))

;; 注記の行（;; で始まる）を除いて、キーを空白でつなぐ
(define (km-parse text)
  (let loop ([lines (km-lines text)] [acc '()])
    (cond
      [(null? lines) (string-join (reverse acc) " ")]
      [(km-comment? (car lines)) (loop (cdr lines) acc)]
      [else (loop (cdr lines) (append (reverse (km-words (car lines))) acc))])))

(define (km-lines s)
  (let loop ([cs (string->list s)] [cur '()] [acc '()])
    (cond
      [(null? cs) (reverse (cons (list->string (reverse cur)) acc))]
      [(char=? (car cs) #\newline) (loop (cdr cs) '() (cons (list->string (reverse cur)) acc))]
      [else (loop (cdr cs) (cons (car cs) cur) acc)])))

(define (km-comment? line)
  (let ([ws (km-words line)])
    (and (pair? ws)
         (>= (string-length (car ws)) 2)
         (equal? (substring (car ws) 0 2) ";;"))))

(define (km-edit-close)
  (let ([b (current-buffer)] [back (and km-edit-return (buffer-live? km-edit-return) km-edit-return)])
    (switch-to-buffer! (or back (other-buffer)))
    (kill-buffer! b)))

;;;###autoload
(define-command! "kmacro-edit-macro" "Edit the last keyboard macro in the *Edit Macro* buffer (C-c C-c to finish)"
  (lambda ()
    (let ([keys (kmacro-last-or-error)] [cur (current-buffer)] [b (get-buffer-create km-edit-buffer-name)])
      (unless (equal? cur b) (set! km-edit-return cur))
      (switch-to-buffer! b)
      (set-buffer-read-only! b #f)
      (delete-region! (point-min) (point-max))
      (insert! (km-edit-header))
      (let ([body (point)])
        (insert! (km-layout (km-words keys)))
        (goto-char! body))
      (set-buffer-mode! b 'kmacro-edit-mode)
      (set-buffer-modified! b #f)
      (message (tr "C-c C-c finishes, C-c C-k cancels")))))

(define-mode kmacro-edit-mode "Edit Macro"
  (doc "A buffer to edit a keyboard macro. Separate keys with spaces or newlines.")
  (cmd kmacro-edit-finish "C-c C-c" "Make the contents of *Edit Macro* the last keyboard macro"
    (let ([spec (km-parse (buffer-string))])
      (when (equal? spec "")
        (error (tr "No keys (C-c C-k cancels)")))
      (set-last-kbd-macro! spec)
      (km-edit-close)
      (message (tr "Changed the macro: {keys}" 'keys spec))))
  (cmd kmacro-edit-abort "C-c C-k" "Leave *Edit Macro* without changing the macro"
    (km-edit-close)
    (message (tr "Canceled editing the macro"))))
