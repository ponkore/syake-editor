;;; syake/plamo — PLaMo 3 Translate を手元の llama-server で動かす AI プロバイダ（docs/concept-r4.md §5-12）
;;;
;;; 名前は "plamo"。文章はこの機械の外に出ない。emacs の設定の my-translate.el と同じ置き場所、同じポートを使う
;;; ので、モデルを置き直さなくてよく、どちらかが起動したサーバーをもう一方も使う。用意するもの:
;;;
;;;   - llama.cpp の llama-server（macOS は brew install llama.cpp。Windows は公式の vulkan の zip を
;;;     ~/.local/opt/llama.cpp-… に展開する）
;;;   - モデル（GGUF）。https://huggingface.co/pfnet の plamo-3-translate-0.8b-GGUF と -2b-GGUF から Q4_K_M を
;;;     ~/.local/share/plamo-models/ に置く
;;;
;;; モデルの使用条件（PLaMo コミュニティライセンス）: 訳文を自分で読むだけなら、何も要らない。訳文を外に出すときは
;;; 「Built with PLaMo」などの表示が要る。仕事で使うには登録が要る。使う前に、条文を確かめること。
;;;
;;; サーバーは初めて使うときに起動し、しばらく使わなければ止める（設定の 'idle-stop）。バックエンドが終わるときにも
;;; 止まる。止まっていたら、次に使うときに起動し直す。
;;;
;;; 設定は init.scm で (require "syake/plamo") してから (plamo-set! 'model-dir "~/models") のように変える（下の表）。

(provide plamo-set!
         plamo-get
         plamo-prompt)

(require "syake/ai")
(require-builtin steel/json)
(require-builtin steel/time)

(define-options plamo
  (command #f "Path of llama-server (#f looks in llama.cpp* under search-dirs, then in PATH)")
  (search-dirs '("~/.local/opt" "~/opt") "Where to look for llama.cpp* directories")
  (model-dir "~/.local/share/plamo-models" "Directory of the models")
  (profiles '((fast "0.8b" 18080 "PLaMo 3 0.8b")
              (best "-2b" 18081 "PLaMo 3 2b"))
            "Which model to use (quality, text in the file name, port, name to show)")
  (server-args '("-ngl" "99" "-c" "4096" "--parallel" "1" "-b" "512" "-ub" "256" "--no-webui") "Arguments of the server")
  ;; Windows の Intel の GPU（Vulkan）は、協調行列を切らないとサーバーごと落ちる
  (server-env (if (equal? (system-type) "windows") '(("GGML_VK_DISABLE_COOPMAT" . "1")) '())
              "Environment variables added for the server")
  (start-timeout 90 "Seconds to wait for the server to start")
  (timeout 180 "Seconds to wait for one text")
  (idle-stop 1800 "Seconds without use before the server is stopped (#f never stops it)"))

(define (plamo-get key) (option-ref 'plamo key))
(define (plamo-set! key value) (option-set! 'plamo key value))

;; ---------------------------------------------------------------------------
;; 使い分け（profile）
;; ---------------------------------------------------------------------------

(define (plamo-profile opts)
  (or (assoc (or (hash-try-get opts 'quality) 'fast) (plamo-get 'profiles))
      (car (plamo-get 'profiles))))

(define (plamo-match p) (list-ref p 1))
(define (plamo-port p) (list-ref p 2))
(define (plamo-label p) (list-ref p 3))

(define (plamo-first pred xs)
  (cond [(null? xs) #f] [(pred (car xs)) (car xs)] [else (plamo-first pred (cdr xs))]))

;; フォルダの中のパス（無ければ空）
(define (plamo-dir d)
  (let ([d (expand-file-name d)]) (if (is-dir? d) (read-dir d) '())))

(define (plamo-command)
  (or (plamo-get 'command)
      (plamo-first is-file?
                   (apply append
                          (map (lambda (d) (list (string-append d "/llama-server.exe") (string-append d "/llama-server")))
                               (filter (lambda (p) (starts-with? (file-name p) "llama.cpp"))
                                       (apply append (map plamo-dir (plamo-get 'search-dirs)))))))
      (executable-find "llama-server")))

(define (plamo-model p)
  (plamo-first (lambda (f) (and (ends-with? f ".gguf") (string-contains? (file-name f) (plamo-match p))))
               (plamo-dir (plamo-get 'model-dir))))

;; ---------------------------------------------------------------------------
;; サーバー
;; ---------------------------------------------------------------------------

;; ポート → 起動したプロセスの番号、出力の終わりの方、つながったか、止めるタイマー
(define plamo-procs (hash))
(define plamo-logs (hash))
(define plamo-up (hash))
(define plamo-timers (hash))

(define (plamo-ours? port)
  (let ([n (hash-try-get plamo-procs port)]) (and n (process-live? n))))

(define (plamo-tail s n)
  (let ([len (string-length s)]) (if (> len n) (substring s (- len n) len) s)))

(define (plamo-log! port s)
  (set! plamo-logs (hash-insert plamo-logs port
                                (plamo-tail (string-append (or (hash-try-get plamo-logs port) "") s) 2000))))

;; 起動する。できなければ理由の文字列、できれば #f
(define (plamo-start! p)
  (let ([exe (plamo-command)] [model (plamo-model p)] [port (plamo-port p)])
    (cond
      [(not exe) (tr "llama-server was not found (on macOS, brew install llama.cpp installs it)")]
      [(not model) (tr "{dir} has no .gguf file with {text} in its name" 'dir (plamo-get 'model-dir) 'text (plamo-match p))]
      [else
       (message (tr "Starting the translation server ({name})..." 'name (plamo-label p)))
       (set! plamo-logs (hash-insert plamo-logs port ""))
       (set! plamo-procs
             (hash-insert plamo-procs port
                          (start-process
                           (append (list exe "-m" model "--host" "127.0.0.1" "--port" (number->string port))
                                   (plamo-get 'server-args))
                           (lambda (s) (plamo-log! port s))
                           (lambda (code) (set! plamo-up (hash-insert plamo-up port #f)))
                           (plamo-get 'server-env))))
       #f])))

(define (plamo-url p path) (string-append "http://127.0.0.1:" (number->string (plamo-port p)) path))

(define (plamo-json s)
  (with-handler (lambda (e) #f) (string->jsexpr s)))

;; つながったサーバーが、使いたいモデルを動かしているか（ほかのプログラムが同じポートを使っているかもしれない）
(define (plamo-check-model p k)
  (http-request "GET" (plamo-url p "/props") #f #f 5
    (lambda (status body)
      (let* ([o (and (equal? status 200) (plamo-json body))]
             [path (and (hash? o) (hash-try-get o 'model_path))]
             [port (number->string (plamo-port p))])
        (cond
          [(not (string? path)) (k (tr "Port {port} is used by something other than llama-server" 'port port))]
          [(string-contains? path (plamo-match p))
           (set! plamo-up (hash-insert plamo-up (plamo-port p) #t))
           (k #f)]
          [else (k (tr "llama-server on port {port} is running another model ({path})" 'port port 'path path))])))))

;; サーバーが答えるまで待って (k #f)。だめなら (k 理由)
(define (plamo-ensure p k)
  (let ([until (+ (current-milliseconds) (* 1000 (plamo-get 'start-timeout)))] [port (plamo-port p)])
    (define (again started) (run-at-time 0.2 (lambda () (try started))))
    (define (try started)
      (http-request "GET" (plamo-url p "/health") #f #f 3
        (lambda (status body)
          (cond
            [(equal? status 200) (plamo-check-model p k)]
            [(> (current-milliseconds) until) (k (tr "The translation server does not answer (timed out)"))]
            ;; モデルを読んでいる
            [(equal? status 503) (again started)]
            [status (k (tr "Port {port} is used by something other than llama-server" 'port port))]
            [(plamo-ours? port) (again #t)]
            ;; 起動したのに落ちた
            [started (k (tr "The translation server crashed: {log}"
                            'log (trim (plamo-tail (or (hash-try-get plamo-logs port) "") 300))))]
            [else (let ([err (plamo-start! p)]) (if err (k err) (again #t)))]))))
    (if (hash-try-get plamo-up port) (k #f) (try #f))))

;; 使うたびに、止めるまでの時間を数え直す
(define (plamo-touch! p)
  (let* ([port (plamo-port p)] [old (hash-try-get plamo-timers port)] [secs (plamo-get 'idle-stop)])
    (when old (cancel-timer! old))
    (set! plamo-timers
          (hash-insert plamo-timers port
                       (and secs (plamo-ours? port) (run-at-time secs (lambda () (plamo-stop-port! port))))))))

;; 自分で起動したものだけを止める（止めたら #t）
(define (plamo-stop-port! port)
  (set! plamo-up (hash-insert plamo-up port #f))
  (and (plamo-ours? port) (kill-process! (hash-ref plamo-procs port))))

(define (plamo-stop!)
  (length (filter (lambda (p) (plamo-stop-port! (plamo-port p))) (plamo-get 'profiles))))

(define (plamo-status)
  (if (not (plamo-command))
      (tr "llama-server was not found")
      (string-join
       (map (lambda (p)
              (string-append (plamo-label p) ": "
                             (cond [(plamo-ours? (plamo-port p)) (tr "running")]
                                   [(hash-try-get plamo-up (plamo-port p)) (tr "using one started elsewhere")]
                                   [(plamo-model p) (tr "stopped")]
                                   [else (tr "no model")])))
            (plamo-get 'profiles))
       (tr ", "))))

;; ---------------------------------------------------------------------------
;; 訳す
;; ---------------------------------------------------------------------------

;; モデルの入力の書式（PFML3）。指示の文を書く欄は無く、渡せるのは言語、文脈、文体など決まったものだけ
(define plamo-reserved "<|plamo:")

(define (plamo-prompt text opts)
  (let ([context (hash-try-get opts 'context)]
        [source (hash-try-get opts 'source)]
        [target (or (hash-try-get opts 'target) "ja")]
        [form (hash-try-get opts 'form)])
    (string-append
     "<|plamo:tag|>dataset<|plamo:msg|>translation"
     (if (and context (not (string-contains? context plamo-reserved)))
         (string-append "<|plamo:tag|>context<|plamo:msg|>" context)
         "")
     "<|plamo:tag|>input"
     (if source (string-append "<|plamo:key|>lang<|plamo:val|>" source) "")
     "<|plamo:msg|>" text
     "<|plamo:tag|>output<|plamo:key|>lang<|plamo:val|>" target
     (if (and form (equal? target "ja")) (string-append "<|plamo:key|>form<|plamo:val|>" form) "")
     "<|plamo:msg|>")))

;; 生成する長さの上限（止まらなくなったときのため。訳文は、原文と同じくらいのトークンの数に収まる）
(define (plamo-limit text)
  (max 64 (min 2048 (quotient (* 5 (+ 8 (quotient (utf8-length text) 3))) 2))))

(define (plamo-post p text opts retry k)
  (http-request
   "POST" (plamo-url p "/completion") '(("Content-Type" . "application/json; charset=utf-8"))
   (value->jsexpr-string (hash 'prompt (plamo-prompt text opts)
                               'n_predict (plamo-limit text)
                               'temperature 0
                               'stop '("<|plamo:tag|>" "<|plamo:bos|>")
                               'cache_prompt #t))
   (plamo-get 'timeout)
   (lambda (status body)
     (plamo-touch! p)
     (let ([o (and (equal? status 200) (plamo-json body))])
       (cond
         [(and (hash? o) (equal? (hash-try-get o 'stop_type) "limit")) (k #f (tr "Cut off, because the output is too long"))]
         [(and (hash? o) (string? (hash-try-get o 'content))) (k (trim (hash-ref o 'content)) #f)]
         [status (k #f (string-append "HTTP " (number->string status)))]
         ;; サーバーが止まっていた（しばらく使わなかった、落ちた、起動した側が終わった）。一度だけ起動し直す
         [(and retry (not (string-contains? body (tr "Timed out (no response)"))))
          (set! plamo-up (hash-insert plamo-up (plamo-port p) #f))
          (plamo-ensure p (lambda (err) (if err (k #f err) (plamo-post p text opts #f k))))]
         [else (k #f body)])))))

(define (plamo-translate text opts k)
  (let ([p (plamo-profile opts)])
    (if (string-contains? text plamo-reserved)
        ;; そのまま渡すと、文章の中から翻訳の指定を書き換えられてしまう
        (k #f (tr "The text has a reserved word of the model ({word}…)" 'word plamo-reserved))
        (plamo-post p text opts #t k))))

(ai-define-provider! "plamo"
  (hash 'label "PLaMo (local)"
        'remote (lambda () #f)
        'ready (lambda (opts k) (plamo-ensure (plamo-profile opts) k))
        'translate plamo-translate
        'status plamo-status
        'stop plamo-stop!))
