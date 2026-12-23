;;; syake/deepl — DeepL の API を使う AI プロバイダ（docs/concept-r4.md §5-12）
;;;
;;; 名前は "deepl"。文章を DeepL に送る（送る前に内容を見せて確かめる。syake/ai の 'confirm-remote）。使うには、
;;; init.scm で API キーの取り出し方を書く（既定は環境変数 DEEPL_API_KEY）:
;;;
;;;   (require "syake/deepl")
;;;   (deepl-set! 'key '(command "gpg" "-dq" "~/.secrets/deepl.gpg"))
;;;   (require "syake/translate")
;;;   (translate-set! 'provider "deepl")       ; いつも使うなら。その場で選ぶには M-x translate-select-provider
;;;
;;; 無料のキー（:fx で終わる）は api-free.deepl.com、それ以外は api.deepl.com につなぐ。

(provide deepl-set!
         deepl-get)

(require "syake/ai")
(require-builtin steel/json)

(define deepl-options
  (hash 'key '(env "DEEPL_API_KEY")
        ;; つなぐ先（"https://…"。#f ならキーから決める）
        'endpoint #f
        'timeout 60))

(define (deepl-get key)
  (if (hash-contains? deepl-options key) (hash-ref deepl-options key) (error "deepl: そういう設定は無い" key)))

(define (deepl-set! key value)
  (deepl-get key)
  (set! deepl-options (hash-insert deepl-options key value)))

;; つなぐ先（用意をしたときに決める）
(define deepl-url #f)

(define (deepl-ready opts k)
  (ai-secret (deepl-get 'key)
             (lambda (key err)
               (if err
                   (k err)
                   (begin
                     (set! deepl-url
                           (or (deepl-get 'endpoint)
                               (if (ends-with? key ":fx") "https://api-free.deepl.com" "https://api.deepl.com")))
                     (k #f))))))

;; 言語の名前（"ja" → "JA"。"ja(easy)" の括弧は PLaMo だけのもの）
(define (deepl-lang s target)
  (let ([l (string-upcase (car (split-many s "(")))])
    (if (and target (equal? l "EN")) "EN-US" l)))

(define (deepl-body text opts)
  (let* ([o (hash 'text (list text) 'target_lang (deepl-lang (hash-ref opts 'target) #t))]
         [put (lambda (o key v) (if v (hash-insert o key v) o))]
         [source (hash-try-get opts 'source)]
         [form (hash-try-get opts 'form)])
    (value->jsexpr-string
     (put (put (put (put o 'source_lang (and source (deepl-lang source #f)))
                    'context (hash-try-get opts 'context))
               ;; prefer_ は、文体を選べない言語では無視される
               'formality (cond [(equal? form "plain") "prefer_less"] [(equal? form "polite") "prefer_more"] [else #f]))
          'model_type (and (equal? (hash-try-get opts 'quality) 'best) "prefer_quality_optimized")))))

(define (deepl-error status)
  (cond [(equal? status 403) "認証に失敗した（API キーを確かめる）"]
        [(equal? status 413) "文章が長すぎる"]
        [(equal? status 429) "要求が多すぎる（少し待ってからやり直す）"]
        [(equal? status 456) "使える文字数の上限に達した"]
        [else (string-append "HTTP " (number->string status))]))

(define (deepl-result body)
  (with-handler (lambda (e) #f)
    (hash-ref (car (hash-ref (string->jsexpr body) 'translations)) 'text)))

(define (deepl-translate text opts k)
  (ai-secret
   (deepl-get 'key)
   (lambda (key err)
     (if err
         (k #f err)
         (http-request
          "POST" (string-append deepl-url "/v2/translate")
          (list (cons "Authorization" (string-append "DeepL-Auth-Key " key))
                (cons "Content-Type" "application/json"))
          (deepl-body text opts) (deepl-get 'timeout)
          (lambda (status body)
            (cond
              [(not status) (k #f body)]
              [(equal? status 200)
               (let ([r (deepl-result body)]) (if r (k r #f) (k #f "応答を読めない")))]
              [else (k #f (deepl-error status))])))))))

(ai-define-provider! "deepl"
  (hash 'label "DeepL"
        'remote (lambda () (if deepl-url (regex-replace-all "^https?://" deepl-url "") "DeepL"))
        'ready deepl-ready
        'translate deepl-translate))
