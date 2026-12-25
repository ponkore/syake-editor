;;; syake/migemo — ローマ字で日本語を探す（migemo。外部の cmigemo を使う。docs/concept-r4.md §5-1、§10-6 の 2）
;;;
;;; インクリメンタルサーチ（C-s / C-r）で、打ったローマ字を cmigemo で正規表現に変えて探す（kaki と打てば
;;; 「かき」「カキ」「柿」「書き」なども見つかる）。設定の search.migemo を true にすると、検索を migemo で始める。
;;; 検索の中の M-m で切り替える。正規表現で探すとき（C-M-s、M-r）は使わない。
;;;
;;; cmigemo は動かしたままにして、行で問い合わせる（初めて使うときに起動する）。入れ方:
;;;
;;;   macOS   brew install cmigemo
;;;   Windows KaoriYa の cmigemo（cmigemo-default-win64）を PATH に置く（scoop で、URL を書いた manifest から
;;;           入れてもよい。scoop の bucket には無い）
;;;   Linux   apt install cmigemo など
;;;
;;; 辞書（utf-8 の migemo-dict）は、cmigemo の置き場所から探す（share/cmigemo/utf-8、dict/utf-8 など）。
;;; 見つからないときや、変えたいときは init.scm で:
;;;
;;;   (require "syake/migemo")
;;;   (migemo-set-command! "/path/to/cmigemo")
;;;   (migemo-set-dictionary! "/path/to/utf-8/migemo-dict")
;;;   (migemo-set-user-dictionaries! '("/path/to/my-dict"))   ; cmigemo の -u（8 つまで）
;;;
;;; 変え方をまるごと替えるなら、文字列を取って正規表現（か #f。#f なら文字列のまま探す）を返す関数を
;;; (set-isearch-migemo-function! f) で渡す。正規表現の書き方は Rust の regex。migemo-pattern を包んでもよい:
;;;
;;;   (set-isearch-migemo-function!
;;;     (lambda (s) (if (< (string-length s) 2) #f (migemo-pattern s))))   ; 1 文字では使わない
;;;
;;; 作り: 打った文字列を、英字の続き（A-Z a-z 0-9 ' -）とほかの文字に分け、英字の続きだけを cmigemo に渡す
;;; （cmigemo は ( [ | ? などを逃がさないので）。ほかの文字は、そのままの文字として探す。英字が無ければ #f。

(provide migemo-pattern
         migemo-set-command!
         migemo-set-dictionary!
         migemo-set-user-dictionaries!
         migemo-restart!
         migemo-dictionary-path)

(define migemo-command "cmigemo")
(define migemo-dictionary #f)
(define migemo-user-dictionaries '())
;; 答えを待つ時間（ms。初めは辞書を読むので少し長く）
(define migemo-timeout 3000)
;; 動かしている cmigemo（pipe-process-open の番号）
(define migemo-proc #f)
;; 変えた結果（英字の続き → 正規表現）
(define migemo-cache (hash))
(define migemo-cache-count 0)

(define (migemo-restart!)
  (when migemo-proc
    (pipe-process-close! migemo-proc))
  (set! migemo-proc #f)
  (set! migemo-cache (hash))
  (set! migemo-cache-count 0))

(define (migemo-set-command! c)
  (set! migemo-command c)
  (migemo-restart!))

(define (migemo-set-dictionary! d)
  (set! migemo-dictionary d)
  (migemo-restart!))

(define (migemo-set-user-dictionaries! ds)
  (set! migemo-user-dictionaries ds)
  (migemo-restart!))

;; 辞書の候補（cmigemo の置き場所から。Homebrew や apt は bin/../share/cmigemo、KaoriYa や scoop は dict）
(define (migemo-dictionary-candidates exe)
  (let ([d (parent-name exe)])
    (append
     (map (lambda (rel) (string-append d rel))
          (list "/dict/utf-8/migemo-dict"
                "/../share/cmigemo/utf-8/migemo-dict"
                "/../share/migemo/utf-8/migemo-dict"
                "/../dict/utf-8/migemo-dict"
                ;; scoop（PATH にあるのは shims の中の代わりのもの）
                "/../apps/cmigemo/current/dict/utf-8/migemo-dict"))
     (list "/opt/homebrew/share/cmigemo/utf-8/migemo-dict"
           "/usr/local/share/cmigemo/utf-8/migemo-dict"
           "/usr/share/cmigemo/utf-8/migemo-dict"
           "/usr/share/migemo/utf-8/migemo-dict"))))

(define (migemo-first-file paths)
  (cond
    [(null? paths) #f]
    [(is-file? (car paths)) (car paths)]
    [else (migemo-first-file (cdr paths))]))

;; 使う辞書（指定が無ければ探す。見つからなければ #f）
(define (migemo-dictionary-path)
  (or migemo-dictionary
      (let ([exe (executable-find migemo-command)])
        (and exe (migemo-first-file (migemo-dictionary-candidates exe))))))

(define (migemo-start!)
  (let ([exe (executable-find migemo-command)])
    (when (not exe)
      (error (tr "{command} was not found (not in PATH). Install it (such as with brew install cmigemo), or set it with (migemo-set-command! \"…\")"
                 'command migemo-command)))
    (let ([dict (migemo-dictionary-path)])
      (when (not dict)
        (error (tr "The migemo dictionary (migemo-dict in utf-8) was not found (set it with (migemo-set-dictionary! \"…\"))")))
      (set! migemo-proc
            (pipe-process-open
             (append (list exe "-q" "-n" "-d" dict)
                     (apply append (map (lambda (u) (list "-u" u)) migemo-user-dictionaries))))))))

;; ローマ字の続きを作る文字（A-Z a-z 0-9 ' -）
(define (migemo-word-char? c)
  (let ([n (char->integer c)])
    (or (and (>= n 65) (<= n 90))
        (and (>= n 97) (<= n 122))
        (and (>= n 48) (<= n 57))
        (= n 39)
        (= n 45))))

;; 文字列を、(英字の続きか . 文字列) のリストに分ける
(define (migemo-split s)
  (let loop ([cs (string->list s)] [cur '()] [word #f] [acc '()])
    (let ([flush (lambda () (if (null? cur) acc (cons (cons word (list->string (reverse cur))) acc)))])
      (cond
        [(null? cs) (reverse (flush))]
        [(or (null? cur) (eq? word (migemo-word-char? (car cs))))
         (loop (cdr cs) (cons (car cs) cur) (migemo-word-char? (car cs)) acc)]
        [else (loop (cdr cs) (list (car cs)) (migemo-word-char? (car cs)) (flush))]))))

;; 英字の続きを cmigemo で正規表現にする（覚えておく。答えが無ければ、そのままの文字として）
(define (migemo-query word)
  (let ([hit (hash-try-get migemo-cache word)])
    (if hit
        hit
        (begin
          (when (or (not migemo-proc) (not (pipe-process-live? migemo-proc)))
            (migemo-start!))
          (let ([r (pipe-process-query migemo-proc word migemo-timeout)])
            (if (and r (> (string-length r) 0))
                (begin
                  (when (> migemo-cache-count 2000)
                    (set! migemo-cache (hash))
                    (set! migemo-cache-count 0))
                  (set! migemo-cache (hash-insert migemo-cache word r))
                  (set! migemo-cache-count (+ migemo-cache-count 1))
                  r)
                (regex-quote word)))))))

(define (migemo-any-word? parts)
  (cond
    [(null? parts) #f]
    [(car (car parts)) #t]
    [else (migemo-any-word? (cdr parts))]))

;; 打った文字列 → 探す正規表現（英字が無ければ #f で、文字列のまま探す）
(define (migemo-pattern s)
  (let ([parts (migemo-split s)])
    (if (migemo-any-word? parts)
        (apply string-append
               (map (lambda (p) (if (car p) (migemo-query (cdr p)) (regex-quote (cdr p)))) parts))
        #f)))

(set-isearch-migemo-function! migemo-pattern)
