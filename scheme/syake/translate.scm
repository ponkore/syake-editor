;;; syake/translate — 翻訳（emacs の設定の my-translate.el を Steel に移したもの。docs/concept-r4.md §5-12）
;;;
;;;   C-c T t   translate-dwim        リージョンか、ポイントのある段落を訳して *translation* に出す
;;;   C-c T c   translate-comments    リージョンかバッファのコメントを訳し、それぞれのコメントの下に出す
;;;   C-c T m   translate-markdown    Markdown を、構造を保って訳し、別のバッファに出す
;;;   C-c T x   translate-clear       コメントの下に出した訳を消す
;;;   C-c T q   translate-cancel      動いている翻訳をやめる
;;;   C-c T p   translate-select-provider   訳すもの（プロバイダ）を選ぶ
;;;   C-c T s   translate-status      プロバイダの状態を見る
;;;   C-c T k   translate-stop-server 常駐しているサーバーを止める
;;;
;;; 上の 3 つは、C-u を付けると、丁寧な（遅い）方のモデルで訳す。
;;;
;;; 訳すのは AI プロバイダ（syake/ai）。既定は "plamo"（手元の llama-server。文章は外に出ない）。
;;;
;;; 約束:
;;;
;;;   - 元のバッファは書き換えない。人のリポジトリを読んでいる間に、差分を作らないため
;;;   - Markdown の記法、コードブロック、URL だけの行はプロバイダに渡さない。構造は、頼むのではなく、作りで守る
;;;   - 原文の `コード` と URL が訳文に残っているかを、そのままの文字列で確かめる。消えていたら、印を付けるか
;;;     （C-c T t、C-c T c）、原文のまま残す（C-c T m）
;;;   - 訳す先が日本語なら、もう日本語で書いてあるものは訳さない
;;;
;;; 設定は init.scm で (require "syake/translate") してから (translate-set! 'form "polite") のように変える（下の表）。

(provide translate-set!
         translate-get
         translate-segments
         translate-strip-comment
         translate-worth?
         translate-lost
         translate-md-parse)

(require "syake/ai")
(require "syake/plamo")
(require "syake/deepl")

(define translate-options
  (hash
   ;; 使うプロバイダの名前
   'provider "plamo"
   ;; 訳す先、元の言語（#f なら任せる）、日本語の文体（"plain" は常体、"polite" は敬体、#f なら任せる）
   'target "ja"
   'source #f
   'form "plain"
   ;; 前置引数の無いときと、あるときの質
   'quality 'fast
   'alt-quality 'best
   ;; コメントの訳の頭に付ける印と色
   'comment-prefix "▸ "
   'comment-face 'dim
   ;; 英字がこれより少ないコメントは訳さない（TODO や ok のような断片）
   'comment-min-letters 10
   ;; これより多いコメントを訳すときは、確かめる
   'ask-threshold 40
   ;; 見出しの訳に、原文を括弧で添えるか（目次のリンクは、原文の見出しから作った名前を指すので、消すと切れる）
   'keep-heading #t))

(define (translate-get key)
  (if (hash-contains? translate-options key)
      (hash-ref translate-options key)
      (error "translate: そういう設定は無い" key)))

(define (translate-set! key value)
  (translate-get key)
  (set! translate-options (hash-insert translate-options key value)))

(define tr-buffer-name "*translation*")

;; プロバイダに渡す opts（前置引数があれば、丁寧な方）
(define (tr-opts)
  (hash 'target (translate-get 'target)
        'source (translate-get 'source)
        'form (translate-get 'form)
        'context #f
        'quality (translate-get (if (prefix-arg) 'alt-quality 'quality))))

;; ---------------------------------------------------------------------------
;; 訳す価値があるか
;; ---------------------------------------------------------------------------

(define tr-cjk "[\\x{3041}-\\x{309F}\\x{30A0}-\\x{30FF}\\x{4E00}-\\x{9FFF}]")

(define (tr-count re s) (length (regex-match-all re s)))

;; もう訳す先の言葉で書いてあるものを除く。日本語の文字は、比率ではなく数で見る（識別子や URL の多い日本語の文では、
;; 比率が下がってすり抜ける。英語の文に日本語の文字はまず出てこない）
(define (tr-foreign? s)
  (let ([target (translate-get 'target)] [cjk (tr-count tr-cjk s)])
    (cond [(starts-with? target "ja") (<= cjk 1)]
          [(starts-with? target "en") (> cjk 1)]
          [else #t])))

;; 言葉が min 文字より少なくなく、訳す先の言葉ではない
(define (translate-worth? s min)
  (and (tr-foreign? s)
       (>= (+ (tr-count "[A-Za-z]" s) (* 3 (tr-count tr-cjk s))) min)))

;; ---------------------------------------------------------------------------
;; 訳文の確かめ
;; ---------------------------------------------------------------------------

(define (tr-dedupe xs)
  (let loop ([xs xs] [acc '()])
    (cond [(null? xs) (reverse acc)]
          [(member (car xs) acc) (loop (cdr xs) acc)]
          [else (loop (cdr xs) (cons (car xs) acc))])))

;; 原文の `コード` と URL のうち、訳文に無いもの。比べるのは、そのままの文字列（正規表現にすると、記号で誤る）
(define (translate-lost src dst)
  (filter (lambda (s) (not (string-contains? dst s)))
          (tr-dedupe (map car (append (regex-match-all "`[^`\\n]+`" src)
                                      (regex-match-all "https?://[^\\]\\s\"'<>)]+" src))))))

;; ---------------------------------------------------------------------------
;; 段落とコメント
;; ---------------------------------------------------------------------------

(define (tr-blank? s) (equal? (trim s) ""))

;; 空行で分け、段落の中の改行は空白にする（改行を残すと、そこで文が切れたものとして訳される）
(define (translate-segments text)
  (let loop ([ls (split-many text "\n")] [cur '()] [acc '()])
    (let ([flush (lambda () (if (null? cur) acc (cons (string-join (reverse cur) " ") acc)))])
      (cond [(null? ls) (reverse (flush))]
            [(tr-blank? (car ls)) (loop (cdr ls) '() (flush))]
            [else (loop (cdr ls) (cons (trim (car ls)) cur) acc)]))))

;; 行の頭のコメントの記号（長いものが先）と、終わりの記号
(define tr-comment-bol "^[ \\t]*(?:<!--|-->|///|//!|//|/\\*\\*|/\\*|\\*/|#\\||\\|#|#!|###|##|#|;;;|;;|;|--|%%|%|\\*)?[ \\t]*")
(define tr-comment-eol "[ \\t]*(?:\\*/|-->|\\|#)?[ \\t]*$")

(define (tr-strip-line line)
  (trim (regex-replace-all tr-comment-eol (regex-replace-all tr-comment-bol line "") "")))

;; コメントの記号と字下げを除き、1 行にする
(define (translate-strip-comment text)
  (string-join (filter (lambda (l) (not (equal? l ""))) (map tr-strip-line (split-many text "\n"))) " "))

;; 機械のための指示と、ライセンスの決まり文句は訳さない
(define tr-comment-skip
  (string-append
   "-\\*-|SPDX-License-Identifier|DO NOT EDIT|Code generated by|nolint|noqa|eslint-disable|prettier-ignore"
   "|@ts-ignore|@ts-expect-error|pylint:|mypy:|type:|pragma:|checkstyle:|NOSONAR"
   "|^[ \\t]*(?:Author|Maintainer|URL|Homepage|Keywords|Version|Copyright|Filename)[^:]{0,20}:"
   "|GNU General Public License|Free Software Foundation|WITHOUT ANY WARRANTY|is free software"
   "|Licensed under the|THE SOFTWARE IS PROVIDED"))

(define (tr-comment-prose? text)
  (and (translate-worth? text (translate-get 'comment-min-letters))
       (not (regex-match tr-comment-skip text))))

;; 前のコメント（終わりは a-end、桁は a-col）のすぐ次の行の、同じ字下げのコメントか
(define (tr-adjacent? a-end a-col start)
  (and (<= a-end start)
       (= a-col (column-at start))
       (regex-match "^[ \\t]*\\n[ \\t]*$" (buffer-substring a-end start))
       #t))

;; s から t のコメントを、訳す単位 ((始め . 終わり) . 文章) のリストにする。続いた行のコメントは 1 つにまとめ、
;; 中身の無いコメントの行（// だけの行）で分ける（そうしないと、ファイルの頭のライセンスと説明が 1 つになる）。
;; ドキュメントのコメントの中の、箇条書きと見出しは 1 つずつにし、``` の中のコードの例は訳さない
(define tr-comment-item "^(?:[-*+]|[0-9]+[.)])[ \\t]")
(define tr-comment-heading "^#{1,6}[ \\t]")

(define (tr-comment-units s t)
  (let ([ranges (comment-ranges s t)])
    (unless ranges
      (error "このバッファのコメントは分からない（構文木が無い。M-x で構文のハイライトを確かめる）"))
    (let loop ([rs ranges] [cur #f] [fence #f] [acc '()])
      ;; cur は (始め 終わり 桁 文章)。fence は ``` の中か
      (let ([flush (lambda ()
                     (if (and cur (tr-comment-prose? (list-ref cur 3)))
                         (cons (cons (cons (car cur) (cadr cur)) (list-ref cur 3)) acc)
                         acc))])
        (if (null? rs)
            (reverse (flush))
            (let* ([start (car (car rs))]
                   [end (cadr (car rs))]
                   [raw (buffer-substring start end)]
                   [text (if (and (= start 0) (starts-with? raw "#!")) "" (translate-strip-comment raw))])
              (cond
                [(regex-match "^```[^`]*$" text) (loop (cdr rs) #f (not fence) (flush))]
                [(or fence (equal? text "")) (loop (cdr rs) #f fence (flush))]
                [(and cur
                      (not (regex-match tr-comment-item text))
                      (not (regex-match tr-comment-heading text))
                      (not (regex-match tr-comment-heading (list-ref cur 3)))
                      (tr-adjacent? (cadr cur) (list-ref cur 2) start))
                 (loop (cdr rs)
                       (list (car cur) end (list-ref cur 2) (string-append (list-ref cur 3) " " text))
                       fence
                       acc)]
                [else (loop (cdr rs) (list start end (column-at start) text) fence (flush))])))))))

;; ---------------------------------------------------------------------------
;; 結果のバッファ
;; ---------------------------------------------------------------------------

;; 読み取り専用のバッファを、中で書き換える（変更の印は付けない）
(define (tr-with-buffer b thunk)
  (with-current-buffer b
    (set-buffer-read-only! b #f)
    (thunk)
    (set-buffer-modified! b #f)
    (set-buffer-read-only! b #t)))

(define (tr-insert-face! text face)
  (let ([s (point)])
    (insert! text)
    (when face (put-face! s (point) face))))

(define (tr-append! b parts)
  (tr-with-buffer b
    (lambda ()
      (save-excursion
        (goto-char! (point-max))
        (for-each (lambda (p) (tr-insert-face! (car p) (cdr p))) parts)))))

(define (tr-fresh-buffer! name)
  (let ([b (get-buffer-create name)])
    (tr-with-buffer b
      (lambda ()
        (delete-region! (point-min) (point-max))
        (clear-faces!)))
    (set-buffer-mode! b "translate-mode")
    (buffer-disable-undo! b)
    b))

(define (tr-progress what i total)
  (message (string-append what "を翻訳中... " (number->string i) "/" (number->string total))))

;; 終わりの知らせ
(define (tr-finish what done total errors extra)
  (message (string-append what "の翻訳が" (if (< done total) "途中で止まった（" "終わった（")
                          (number->string done) (if (< done total) (string-append "/" (number->string total)) "") " 件"
                          (if (> errors 0) (string-append "、" (number->string errors) " 件失敗") "")
                          extra "）")))

(define (tr-lost-text lost) (string-append "原文にあって訳文に無い: " (string-join lost " ")))

;; ---------------------------------------------------------------------------
;; リージョンか段落
;; ---------------------------------------------------------------------------

;; ポイントのある段落（空行の間）の範囲。空行にいれば、次の段落
(define (tr-paragraph)
  (let* ([n (line-count)]
         [line (lambda (l) (buffer-substring (line-start l) (line-end l)))]
         [here (let loop ([l (line-number-at-pos (point))])
                 (if (and (< l n) (tr-blank? (line l))) (loop (+ l 1)) l))]
         [first (let loop ([l here]) (if (or (<= l 1) (tr-blank? (line (- l 1)))) l (loop (- l 1))))]
         [last (let loop ([l here]) (if (or (>= l n) (tr-blank? (line (+ l 1)))) l (loop (+ l 1))))])
    (cons (line-start first) (line-end last))))

;; 訳す文章。プログラムの中なら、行の頭のコメントの記号を除く
(define (tr-source-text)
  (let* ([r (if (region-active?) (cons (region-beginning) (region-end)) (tr-paragraph))]
         [text (buffer-substring (car r) (cdr r))]
         [lang (buffer-language (current-buffer))])
    (if (or (not lang) (member lang '("markdown" "asciidoc" "latex")))
        text
        (string-join (map tr-strip-line (split-many text "\n")) "\n"))))

;; 結果のバッファを作り直すたびに進める（前の翻訳の続きを、新しい結果に混ぜない）
(define tr-token 0)

;;;###autoload
(define-command! "translate-dwim" "リージョンかポイントのある段落を訳して、別のバッファに出す（C-u なら丁寧なモデルで）"
  (lambda ()
    (let ([segments (translate-segments (tr-source-text))]
          [name (translate-get 'provider)]
          [opts (tr-opts)]
          [from (buffer-name (current-buffer))])
      (when (null? segments) (error "訳すものが無い"))
      (deactivate-mark!)
      (ai-prepare name segments opts
        (lambda ()
          (set! tr-token (+ tr-token 1))
          (let ([b (tr-fresh-buffer! tr-buffer-name)] [token tr-token])
            (tr-append! b (list (cons (string-append from " / " (ai-provider-label name) " → "
                                                     (translate-get 'target) "\n\n")
                                      'heading)))
            (display-buffer b)
            (ai-each name 'translate (map (lambda (s) (cons #f s)) segments) opts #t
              (lambda (data src dst err i total)
                (and (= token tr-token)
                     (buffer-live? b)
                     (let ([lost (if err '() (translate-lost src dst))])
                       (tr-progress "段落" i total)
                       (tr-append! b
                         (append
                          (list (cons (string-append src "\n\n") 'dim))
                          (list (if err
                                    (cons (string-append "訳せなかった: " err "\n") 'error)
                                    (cons (string-append dst "\n") #f)))
                          (if (null? lost) '() (list (cons (string-append "（" (tr-lost-text lost) "）\n") 'warning)))
                          (list (cons "\n" #f))))
                       #t)))
              (lambda (done total errors) (tr-finish "段落" done total errors "")))))))))

;; ---------------------------------------------------------------------------
;; コメント
;; ---------------------------------------------------------------------------

(define (tr-comments-run! b units name opts s t)
  (ai-prepare name (map cdr units) opts
    (lambda ()
      (when (buffer-live? b)
        ;; 出し直すので、同じ範囲の前の訳を消す
        (with-current-buffer b
          (remove-annotations! (min s (point-max)) (min t (point-max))))
        ;; 訳している間に編集しても付く所がずれないように、範囲を Anchor にする
        (let ([units (with-current-buffer b
                       (map (lambda (u)
                              (cons (cons (make-anchor-after (car (car u))) (make-anchor (cdr (car u)))) (cdr u)))
                            units))])
          (ai-each name 'translate units opts #f
            (lambda (range src dst err i total)
              (and (buffer-live? b)
                   (let ([from (anchor-pos (car range))] [to (anchor-pos (cdr range))]
                         [lost (if err '() (translate-lost src dst))])
                     (tr-progress "コメント" i total)
                     (when (< from to)
                       (with-current-buffer b
                         (put-annotation! from to
                                          (string-append (translate-get 'comment-prefix)
                                                         (if err (string-append "（訳せなかった: " err "）") dst)
                                                         (if (null? lost) "" (string-append " [" (tr-lost-text lost) "]")))
                                          (if err 'error (translate-get 'comment-face))
                                          (column-at from))))
                     (delete-anchor! (car range))
                     (delete-anchor! (cdr range))
                     #t)))
            (lambda (done total errors)
              (tr-finish "コメント" done total errors "。C-c T x で消す"))))))))

;;;###autoload
(define-command! "translate-comments" "リージョンかバッファのコメントを訳し、それぞれのコメントの下に出す（C-u なら丁寧なモデルで）"
  (lambda ()
    (let* ([b (current-buffer)]
           [region (region-active?)]
           [s (if region (region-beginning) (point-min))]
           [t (if region (region-end) (point-max))]
           [units (tr-comment-units s t)]
           [name (translate-get 'provider)]
           [opts (tr-opts)]
           [n (length units)])
      (when (null? units) (error "訳すコメントが無い（もう訳す先の言葉か、短すぎる）"))
      (deactivate-mark!)
      (if (> n (translate-get 'ask-threshold))
          (y-or-n-p (string-append "コメント " (number->string n) " 件を訳す？")
                    (lambda (yes)
                      (if yes (tr-comments-run! b units name opts s t) (message "やめた"))))
          (tr-comments-run! b units name opts s t)))))

;;;###autoload
(define-command! "translate-clear" "コメントの下に出した訳を消す（リージョンがあれば、その中だけ）"
  (lambda ()
    (let ([n (if (region-active?)
                 (remove-annotations! (region-beginning) (region-end))
                 (remove-annotations! (point-min) (point-max)))])
      (message (if (= n 0) "コメントの訳は出ていない" (string-append "コメントの訳を " (number->string n) " 件消した"))))))

;; ---------------------------------------------------------------------------
;; Markdown
;; ---------------------------------------------------------------------------
;;
;; 1 行（段落なら続きの行もまとめて）を (種類 部品 ...) にする。種類は table か other、部品は
;;   (lit . 文字列)   そのまま出す（記法、コード、URL）
;;   (tr . 文字列)    訳す
;; どこが表かは、ここで決めたものだけを使う。出したものから | で探し直すと、コードの中のパイプを表と間違える。

(define tr-md-fence "^[ \\t]*(```+|~~~+)")
(define tr-md-heading "^([ \\t]*#{1,6}[ \\t]+)(.*)$")
(define tr-md-item "^([ \\t]*(?:[-*+]|[0-9]+[.)])[ \\t]+(?:\\[[ xX]\\][ \\t]+)?)(.*)$")
(define tr-md-quote "^([ \\t]*>[ \\t]*)(.*)$")
;; HTML の始まり（空行まで続く。<https://…> は違う）
(define tr-md-html "^ {0,3}<(?:[A-Za-z][A-Za-z0-9-]*(?:[\\s/>]|$)|/|!)")
;; そのまま出す行: 空行、4 桁の字下げ（コードかもしれない）、HTML、リンクの定義
(define tr-md-literal "^[ \\t]*$|^(?:    |\\t)|^[ \\t]*<|^[ \\t]*\\[[^\\]]+\\]:[ \\t]")
(define tr-md-table "^[ \\t]*\\|")
(define tr-md-table-rule "^[ \\t]*\\|[ \\t:|-]+\\|?[ \\t]*$")

(define (tr-md-block? line)
  (and (or (regex-match tr-md-literal line)
           (regex-match tr-md-fence line)
           (regex-match tr-md-heading line)
           (regex-match tr-md-table line)
           (regex-match tr-md-item line)
           (regex-match tr-md-quote line))
       #t))

;; リンク、画像、コード、URL を除いた残りに言葉があるか（バッジや目次の、リンクだけの行を除くため）
(define (tr-md-worth? text)
  (let ([rest (regex-replace-all "https?://\\S+"
                (regex-replace-all "`[^`]*`"
                  (regex-replace-all "!?\\[[^\\]]*\\]\\([^)]*\\)" text " ") " ") " ")])
    (and (tr-foreign? text)
         (regex-match (string-append "[A-Za-z]{2}|" tr-cjk) rest)
         (not (regex-match "^\\s*<.*>\\s*$" text))
         #t)))

(define (tr-lit s) (cons 'lit s))
(define (tr-part s) (cons (if (tr-md-worth? s) 'tr 'lit) s))

;; 表の行を、セルごとの部品にする（\| は区切りではない）
(define tr-bar (string (integer->char 57344)))   ; 私用領域の文字（文章には出てこない）
(define (tr-md-cells line)
  (let* ([m (regex-match "^[ \\t]*\\|(.*?)\\|?[ \\t]*$" (string-replace line "\\|" tr-bar))])
    (map (lambda (c) (string-replace (trim c) tr-bar "\\|")) (split-many (list-ref m 1) "|"))))

(define (tr-md-row line)
  (let ([indent (car (regex-match "^[ \\t]*" line))])
    (cons (tr-lit (string-append indent "|"))
          (apply append
                 (map (lambda (c) (list (tr-lit " ") (tr-part c) (tr-lit " |"))) (tr-md-cells line))))))

(define (tr-md-heading-parts m)
  (let ([mark (list-ref m 1)] [body (trim (list-ref m 2))])
    (cond
      ;; 小文字だけの 1 語は、名前（# ureq など）とみなす
      [(or (not (tr-md-worth? body)) (regex-match "^[a-z0-9_.-]+$" body)) (list (tr-lit (car m)))]
      ;; リンクや画像のある見出しには、原文を添えない（同じバッジが 2 度並ぶ）
      [(and (translate-get 'keep-heading) (not (string-contains? body "](")))
       (list (tr-lit mark) (cons 'tr body) (tr-lit (string-append " (" body ")")))]
      [else (list (tr-lit mark) (cons 'tr body))])))

(define (translate-md-parse text)
  (let loop ([ls (split-many text "\n")] [fence #f] [acc '()])
    (define (next rest parts) (loop rest fence (cons (cons 'other parts) acc)))
    (if (null? ls)
        (reverse acc)
        (let ([line (car ls)] [rest (cdr ls)])
          (cond
            ;; コードブロックの中（閉じるのは、同じ記号が同じ数以上だけの行）
            [fence
             (let ([m (regex-match "^[ \\t]*(```+|~~~+)[ \\t]*$" line)])
               (loop rest
                     (if (and m (starts-with? (list-ref m 1) fence)) #f fence)
                     (cons (list 'other (tr-lit line)) acc)))]
            [(regex-match tr-md-fence line)
             => (lambda (m) (loop rest (list-ref m 1) (cons (list 'other (tr-lit line)) acc)))]
            ;; 先頭の YAML（--- から --- まで）
            [(and (null? acc) (regex-match "^---[ \\t]*$" line))
             (let yaml ([ls rest] [acc (list (list 'other (tr-lit line)))])
               (cond
                 [(null? ls) (reverse acc)]
                 [(regex-match "^(?:---|\\.\\.\\.)[ \\t]*$" (car ls))
                  (loop (cdr ls) #f (cons (list 'other (tr-lit (car ls))) acc))]
                 [else (yaml (cdr ls) (cons (list 'other (tr-lit (car ls))) acc))]))]
            [(regex-match tr-md-html line)
             (let html ([ls rest] [acc (cons (list 'other (tr-lit line)) acc)])
               (if (or (null? ls) (tr-blank? (car ls)))
                   (loop ls #f acc)
                   (html (cdr ls) (cons (list 'other (tr-lit (car ls))) acc))))]
            [(regex-match tr-md-literal line) (next rest (list (tr-lit line)))]
            [(regex-match tr-md-table line)
             (loop rest fence
                   (cons (cons 'table (if (regex-match tr-md-table-rule line) (list (tr-lit line)) (tr-md-row line)))
                         acc))]
            [(regex-match tr-md-heading line) => (lambda (m) (next rest (tr-md-heading-parts m)))]
            [else
             ;; 箇条書き、引用、段落。続きの行をつないで 1 つにする
             (let* ([m (or (regex-match tr-md-item line) (regex-match tr-md-quote line))]
                    [mark (if m (list-ref m 1) "")])
               (let join ([ls rest] [body (if m (list-ref m 2) line)] [raw (list line)])
                 (if (or (null? ls) (tr-md-block? (car ls)))
                     (if (tr-md-worth? body)
                         (next ls (list (tr-lit mark) (cons 'tr body)))
                         ;; 訳さないなら、改行もそのまま
                         (next ls (list (tr-lit (string-join (reverse raw) "\n")))))
                     (join (cdr ls) (string-append (trim-end body) " " (trim (car ls))) (cons (car ls) raw)))))])))))

;; 解析した結果から、(全体の文字列 訳す単位 表の範囲)。単位は ((始め . 終わり) . 文章)、位置はバイト
(define (tr-md-layout entries)
  (let loop ([es entries] [pos 0] [strs '()] [units '()] [tables '()] [table #f])
    (if (null? es)
        (list (string-join (reverse strs) "") (reverse units)
              (reverse (if table (cons (cons table pos) tables) tables)))
        (let* ([e (car es)]
               [is-table (equal? (car e) 'table)]
               [nl (if (null? strs) "" "\n")]
               ;; 表が終わった所は、この行の前の改行の手前
               [tables (if (and table (not is-table)) (cons (cons table pos) tables) tables)]
               [pos (+ pos (string-length nl))]
               [table (cond [(not is-table) #f] [table table] [else pos])])
          (let parts ([ps (cdr e)] [pos pos] [strs (cons nl strs)] [units units])
            (if (null? ps)
                (loop (cdr es) pos strs units tables table)
                (let* ([s (cdr (car ps))] [end (+ pos (utf8-length s))])
                  (parts (cdr ps) end (cons s strs)
                         (if (equal? (car (car ps)) 'tr) (cons (cons (cons pos end) s) units) units)))))))))

;; 訳すと幅が変わるので、表の桁をそろえ直す。s から t の行は、すべて表の行
(define (tr-md-align! s t)
  (let* ([lines (split-many (buffer-substring s t) "\n")]
         [indent (car (regex-match "^[ \\t]*" (car lines)))]
         [rows (map (lambda (l) (cons (and (regex-match tr-md-table-rule l) #t) (tr-md-cells l))) lines)]
         [cols (apply max (map (lambda (r) (length (cdr r))) rows))]
         [cell (lambda (r i) (if (< i (length (cdr r))) (list-ref (cdr r) i) ""))]
         [widths (map (lambda (i) (apply max 3 (map (lambda (r) (if (car r) 3 (string-width (cell r i)))) rows)))
                      (range 0 cols))]
         [pad (lambda (n c) (if (> n 0) (make-string n c) ""))])
    (replace-region! s t
      (string-join
       (map (lambda (r)
              (string-append
               indent "|"
               (string-join
                (map (lambda (i)
                       (let ([c (cell r i)] [w (list-ref widths i)])
                         (if (car r)
                             (string-append (if (starts-with? c ":") ":" "-") (pad w #\-) (if (ends-with? c ":") ":" "-"))
                             (string-append " " c (pad (- w (string-width c)) #\space) " "))))
                     ;; 行ごとの数だけ（足りないセルは足さない）
                     (range 0 (length (cdr r))))
                "|")
               "|"))
            rows)
       "\n"))))

;; 単位を訳文で置き換える。使えない訳なら #f を返し、原文のまま残す
(define (tr-md-put! b range src dst)
  (let ([dst (trim (regex-replace-all "\\s*\\n\\s*" dst " "))] [s (anchor-pos (car range))] [t (anchor-pos (cdr range))])
    (cond
      [(or (equal? dst "") (not (null? (translate-lost src dst)))) #f]
      ;; 表のセルに区切りが増えると、列がずれる
      [(and (string-contains? dst "|") (not (string-contains? src "|"))) #f]
      [else
       (tr-with-buffer b
         (lambda ()
           ;; 見出しの訳が原文と同じなら、添えた原文を除く
           (let* ([note (string-append " (" src ")")]
                  [end (+ t (utf8-length note))]
                  [dup (and (equal? dst (trim src))
                            (<= end (point-max))
                            (equal? (tr-substring t end) note))])
             (replace-region! s (if dup end t) dst))))
       #t])))

;; 文字の途中で切れる範囲なら ""
(define (tr-substring s t)
  (with-handler (lambda (e) "") (buffer-substring s t)))

;;;###autoload
(define-command! "translate-markdown" "Markdown のバッファかリージョンを、構造を保って訳し、別のバッファに出す（C-u なら丁寧なモデルで）"
  (lambda ()
    (let* ([src-buf (current-buffer)]
           [text (if (region-active?) (buffer-substring (region-beginning) (region-end)) (buffer-string))]
           [layout (tr-md-layout (translate-md-parse text))]
           [units (cadr layout)]
           [tables (list-ref layout 2)]
           [name (translate-get 'provider)]
           [opts (tr-opts)]
           [out-name (string-append "*translation: " (buffer-name src-buf) "*")]
           [kept 0])
      (when (null? units) (error "訳すものが無い（もう訳す先の言葉か、記法だけ）"))
      (deactivate-mark!)
      (ai-prepare name (map cdr units) opts
        (lambda ()
          ;; 初めは原文のまま入れ、訳せた所から置き換える（それが進み具合の表示になる）。前の結果は作り直す（訳して
          ;; いる途中なら、その翻訳は、バッファが無くなったので止まる）
          (let ([old (get-buffer out-name)]) (when old (kill-buffer! old)))
          (let* ([b (tr-fresh-buffer! out-name)]
                 [anchors (lambda (r) (cons (make-anchor (car r)) (make-anchor (cdr r))))])
            (tr-with-buffer b (lambda () (insert! (car layout)) (goto-char! 0)))
            (set-buffer-language! b "markdown")
            (let ([units (with-current-buffer b (map (lambda (u) (cons (anchors (car u)) (cdr u))) units))]
                  [tables (with-current-buffer b (map anchors tables))])
              (display-buffer b)
              (ai-each name 'translate units opts #t
                (lambda (range src dst err i total)
                  (and (buffer-live? b)
                       (begin
                         (tr-progress "Markdown " i total)
                         (unless (and (not err) (tr-md-put! b range src dst))
                           (set! kept (+ kept 1)))
                         #t)))
                (lambda (done total errors)
                  (when (buffer-live? b)
                    (tr-with-buffer b
                      (lambda ()
                        (for-each (lambda (r) (tr-md-align! (anchor-pos (car r)) (anchor-pos (cdr r)))) tables))))
                  (tr-finish "Markdown " done total errors
                             (if (> kept 0) (string-append "、" (number->string kept) " 件は原文のまま") "")))))))))))

;; ---------------------------------------------------------------------------
;; そのほか
;; ---------------------------------------------------------------------------

;;;###autoload
(define-command! "translate-cancel" "動いている翻訳をやめる"
  (lambda ()
    (message (if (> (ai-cancel!) 0) "翻訳をやめた" "動いている翻訳は無い"))))

;;;###autoload
(define-command! "translate-select-provider" "翻訳に使う AI プロバイダを選ぶ（このバックエンドが動いている間）"
  (lambda ()
    (completing-read "翻訳に使うもの: "
                     (map (lambda (n) (cons n (ai-provider-label n))) (ai-provider-names))
                     (lambda (name)
                       (translate-set! 'provider name)
                       (message (string-append "翻訳に " (ai-provider-label name) " を使う")))
                     (cons 'default (translate-get 'provider)))))

;;;###autoload
(define-command! "translate-status" "翻訳に使うプロバイダの状態を見る"
  (lambda ()
    (let* ([name (translate-get 'provider)] [status (ai-provider-call name 'status)] [n (ai-running)])
      (message (string-append "翻訳: " (ai-provider-label name) " → " (translate-get 'target)
                              (if (> n 0) (string-append "（翻訳中 " (number->string n) " 件）") "")
                              (if status (string-append "。" status) ""))))))

;;;###autoload
(define-command! "translate-stop-server" "翻訳のために起動したサーバーを止める"
  (lambda ()
    (ai-cancel!)
    (let ([n (or (ai-provider-call (translate-get 'provider) 'stop) 0)])
      (message (if (> n 0)
                   (string-append "翻訳サーバーを " (number->string n) " つ止めた")
                   "この syake が起動した翻訳サーバーは動いていない")))))

(define-mode! "translate-mode" "Translate"
  '(("q" "quit-window") ("n" "next-line") ("p" "previous-line") ("SPC" "scroll-up-command")))
