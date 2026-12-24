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

(define ai-options
  (hash
   ;; 外に送る前に、送る内容を見せて確かめるか
   'confirm-remote #t
   ;; 続けてこの回数だけ失敗したら、残りをやめる（認証の誤りなどで、すべてを試し続けないように）
   'max-failures 3))

(define (ai-get key)
  (if (hash-contains? ai-options key) (hash-ref ai-options key) (error "ai: そういう設定は無い" key)))

(define (ai-set! key value)
  (ai-get key)
  (set! ai-options (hash-insert ai-options key value)))

;; ---------------------------------------------------------------------------
;; プロバイダ
;; ---------------------------------------------------------------------------

(define ai-providers (hash))

(define (ai-define-provider! name spec)
  (set! ai-providers (hash-insert ai-providers name spec)))

(define (ai-provider-names) (hash-keys->list ai-providers))

(define (ai-find name)
  (or (hash-try-get ai-providers name)
      (error (string-append "AI プロバイダ " name " は無い（" (string-join (ai-provider-names) "、") "）"))))

(define (ai-provider-label name)
  (or (hash-try-get (ai-find name) 'label) name))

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
           (k #f (string-append "環境変数 " (cadr spec) " に API キーが無い"))))]
    [(equal? (car spec) 'command)
     (if (not (executable-find (cadr spec)))
         (k #f (string-append "API キーを取り出すコマンド " (cadr spec) " が見つからない"))
         (run-process (map ai-expand-arg (cdr spec))
                      (lambda (out code)
                        (let ([v (trim out)])
                          ;; 出力そのものは、キーかもしれないので見せない
                          (cond
                            [(not (equal? code 0))
                             (k #f (string-append "API キーを取り出すコマンド " (cadr spec) " が失敗した"))]
                            [(or (equal? v "") (regex-match "\\s" v))
                             (k #f (string-append "API キーを取り出すコマンド " (cadr spec)
                                                  " の出力が 1 つの語ではない（キーだけを出すようにする）"))]
                            [else
                             (set! ai-secrets (hash-insert ai-secrets spec v))
                             (k v #f)])))))]
    [else (error "API キーの取り出し方は '(env \"名前\") か '(command \"プログラム\" \"引数\" …)")]))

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
      (insert! (string-append where " へ送る内容\n\n" (string-join texts "\n\n") "\n"))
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
                       (y-or-n-p (string-append (ai-provider-label name) "（" where "）へ "
                                                (number->string (length texts)) " 件、"
                                                (number->string (ai-count-chars texts))
                                                " 文字を送る？（内容は " ai-send-buffer "）")
                                 (lambda (yes)
                                   (when (buffer-live? b) (kill-buffer! b))
                                   (if yes (k) (message "送るのをやめた")))))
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
               (error (string-append (ai-provider-label name) " は " (symbol->string op) " をできない")))]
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
