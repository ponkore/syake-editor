;;; syake/ai — AI プロバイダの層（docs/concept-r4.md §5-12）
;;;
;;; 翻訳（syake/translate）などのコマンドと、実際に仕事をするもの（手元の LLM、外部の API）の間に入る。コマンドは
;;; プロバイダの名前だけを知っていればよく、プロバイダは 1 つの文章を処理する関数を用意すればよい。
;;;
;;; 同梱のプロバイダは syake/plamo（手元の llama-server で動かす PLaMo 3 Translate。外に送らない）と syake/deepl
;;; （DeepL の API）。足すには init.scm で:
;;;
;;;   (require "syake/ai")
;;;   (ai-define-provider! "my-llm"
;;;     (hash 'label "社内の LLM"
;;;           'remote (lambda () "llm.example.com")   ; 送り先。手元で動くなら #f
;;;           'ready (lambda (opts k) (k #f))         ; 使う前の用意。できなければ (k "理由")
;;;           'translate (lambda (text opts k)        ; 1 つの文章を処理する。(k 結果 #f) か (k #f "理由")
;;;                        (http-request "POST" … (lambda (status body) … (k … #f))))))
;;;
;;;   - opts はハッシュ。翻訳では 'target（訳す先。"ja" など）、'source（元の言語。#f なら任せる）、'form（"plain"、
;;;     "polite"、#f）、'quality（'fast か 'best）、'context（前の段落の原文。無ければ #f）
;;;   - 'translate のほかの仕事（要約など）も、同じ形の関数を好きな名前で置けばよい。ai-each に名前を渡して使う
;;;   - 'status（引数なしで、状態の文字列を返す）と 'stop（引数なし。常駐しているものを止める）は、無くてもよい
;;;   - 結果の関数 k は、ちょうど 1 回呼ぶ
;;;
;;; 外に送るときの約束:
;;;
;;;   - 'remote が送り先を返すプロバイダでは、送る前に、送る文章のすべてを *ai-send* に出して確かめる。毎回確かめるのを
;;;     やめるには (ai-set! 'confirm-remote #f)
;;;   - API キーは、取り出し方だけを設定に書く（ai-secret）。ファイルにもログにも書かない

(provide ai-define-provider!
         ai-provider-names
         ai-provider-label
         ai-provider-call
         ai-set!
         ai-get
         ai-secret
         ai-prepare
         ai-each
         ai-cancel!
         ai-running)

;; ---------------------------------------------------------------------------
;; 設定
;; ---------------------------------------------------------------------------

(define-options ai
  (confirm-remote #t "Whether to show what is sent and ask before sending it outside")
  (max-failures 3 "Give up the rest after this number of failures in a row (so that an authentication error does not try everything)"))

(define (ai-get key) (option-ref 'ai key))
(define (ai-set! key value) (option-set! 'ai key value))

;; ---------------------------------------------------------------------------
;; プロバイダ
;; ---------------------------------------------------------------------------

(define ai-providers (hash))

(define (ai-define-provider! name spec)
  (set! ai-providers (hash-insert ai-providers name spec)))

(define (ai-provider-names) (hash-keys->list ai-providers))

(define (ai-find name)
  (or (hash-try-get ai-providers name)
      (error (tr "There is no AI provider named {name} ({names})" 'name name 'names (string-join (ai-provider-names) (tr ", "))))))

(define (ai-provider-label name)
  (let ([label (hash-try-get (ai-find name) 'label)]) (if label (tr label) name)))

;; プロバイダの、引数の要らない関数（'status、'stop、'remote）を呼ぶ。無ければ #f
(define (ai-provider-call name key)
  (let ([f (hash-try-get (ai-find name) key)]) (and f (f))))

;; ---------------------------------------------------------------------------
;; API キー
;; ---------------------------------------------------------------------------

;; 取り出した値（取り出し方 → 値）。メモリの中だけに置く
(define ai-secrets (hash))

(define (ai-expand-arg s) (if (starts-with? s "~/") (expand-file-name s) s))

;; 取り出し方 spec の値を (k 値 #f) か (k #f 理由) で渡す。spec は
;;   '(env "DEEPL_API_KEY")                              環境変数
;;   '(command "gpg" "-dq" "~/.secrets/deepl.gpg")       コマンドの出力（1 行。キーだけを出すこと）
(define (ai-secret spec k)
  (cond
    [(hash-try-get ai-secrets spec) (k (hash-ref ai-secrets spec) #f)]
    [(equal? (car spec) 'env)
     (let ([v (getenv (cadr spec))])
       (if (and v (not (equal? (trim v) "")))
           (k (trim v) #f)
           (k #f (tr "The environment variable {name} has no API key" 'name (cadr spec)))))]
    [(equal? (car spec) 'command)
     (if (not (executable-find (cadr spec)))
         (k #f (tr "The command that gets the API key was not found: {command}" 'command (cadr spec)))
         (run-process (map ai-expand-arg (cdr spec))
                      (lambda (out code)
                        (let ([v (trim out)])
                          ;; 出力そのものは、キーかもしれないので見せない
                          (cond
                            [(not (equal? code 0))
                             (k #f (tr "The command that gets the API key failed: {command}" 'command (cadr spec)))]
                            [(or (equal? v "") (regex-match "\\s" v))
                             (k #f (tr "The output of the command that gets the API key is not one word (print only the key): {command}" 'command (cadr spec)))]
                            [else
                             (set! ai-secrets (hash-insert ai-secrets spec v))
                             (k v #f)])))))]
    [else (error (tr "Write how to get the API key as '(env \"name\") or '(command \"program\" \"argument\" …)"))]))

;; ---------------------------------------------------------------------------
;; 送る前の用意と確かめ
;; ---------------------------------------------------------------------------

(define ai-send-buffer "*ai-send*")

(define (ai-count-chars texts) (apply + (map string-length texts)))

(define (ai-show-texts! texts where)
  (let ([b (get-buffer-create ai-send-buffer)])
    (with-current-buffer b
      (set-buffer-read-only! b #f)
      (delete-region! (point-min) (point-max))
      (insert! (string-append (tr "What is sent to {where}" 'where where) "\n\n" (string-join texts "\n\n") "\n"))
      (goto-char! 0)
      (set-buffer-modified! b #f)
      (set-buffer-read-only! b #t))
    (display-buffer b)
    b))

;; プロバイダを使えるようにし、外に送るなら確かめてから、(k) を呼ぶ。使えないか、断られたら知らせるだけ
(define (ai-prepare name texts opts k)
  (let* ([p (ai-find name)]
         [ready (hash-try-get p 'ready)]
         [go (lambda ()
               (let ([where (ai-provider-call name 'remote)])
                 (if (and where (ai-get 'confirm-remote))
                     (let ([b (ai-show-texts! texts where)])
                       (y-or-n-p (tr "Send {n} texts ({chars} characters) to {name} ({where})? (see {buffer})"
                                    'name (ai-provider-label name) 'where where 'n (length texts)
                                    'chars (ai-count-chars texts) 'buffer ai-send-buffer)
                                 (lambda (yes)
                                   (when (buffer-live? b) (kill-buffer! b))
                                   (if yes (k) (message (tr "Not sent"))))))
                     (k))))])
    (if ready
        (ready opts (lambda (err)
                      (if err (message (string-append (ai-provider-label name) ": " err)) (go))))
        (go))))

;; ---------------------------------------------------------------------------
;; 順に処理する
;; ---------------------------------------------------------------------------

;; 止めるたびに進める（前の番号の仕事は、次に進まない）
(define ai-epoch 0)
;; 動いている仕事の数
(define ai-running-count 0)

(define (ai-running) ai-running-count)

;; 動いている仕事をすべて止める（止めた数を返す）
(define (ai-cancel!)
  (let ([n ai-running-count])
    (set! ai-epoch (+ ai-epoch 1))
    (set! ai-running-count 0)
    n))

;; units（(データ . 文章) のリスト）を、1 つずつ順に処理する。手元の LLM は並べて頼んでも速くならず、順に出せば、
;; それが進み具合の表示になる。
;;
;;   (on-each データ 文章 結果 理由 番号 全体の数)   1 つ終わるたびに。結果と理由のどちらかが #f。
;;                                                  #f を返せば、残りをやめる
;;   (on-done 済んだ数 全体の数 失敗の数)            終わったら（ai-cancel! で止めたときは呼ばない）
;;   chain が #t なら、前の文章を opts の 'context に入れる（続いた文では、訳語が安定する）
(define (ai-each name op units opts chain on-each on-done)
  (let ([f (or (hash-try-get (ai-find name) op)
               (error (tr "{name} cannot do {op}" 'name (ai-provider-label name) 'op (symbol->string op))))]
        [epoch ai-epoch]
        [total (length units)])
    (define (finish done errors)
      (set! ai-running-count (max 0 (- ai-running-count 1)))
      (on-done done total errors))
    (define (step rest previous i errors streak)
      (if (null? rest)
          (finish (- i 1) errors)
          (let ([data (car (car rest))] [text (cdr (car rest))])
            (f text (hash-insert opts 'context (and chain previous))
               (lambda (result err)
                 (when (= epoch ai-epoch)
                   (let ([go-on (on-each data text result err i total)]
                         [errors (if err (+ errors 1) errors)]
                         [streak (if err (+ streak 1) 0)])
                     (if (or (not go-on) (>= streak (ai-get 'max-failures)))
                         (finish i errors)
                         (step (cdr rest) text (+ i 1) errors streak)))))))))
    (set! ai-running-count (+ ai-running-count 1))
    (step units #f 1 0 0)))
