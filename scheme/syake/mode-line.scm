;;; syake/mode-line — モードラインを作るための道具と、見本の形（docs/concept-r4.md §4-5、§5-16）
;;;
;;; init.scm で次のように使う:
;;;
;;;   (require "syake/mode-line")
;;;   (mode-line-preset! 'starship)   ; Nerd Font の記号を使う（starship 風）
;;;   (mode-line-preset! 'emoji)      ; 絵文字を使う（フォントを選ばない）
;;;   (mode-line-preset! 'default)    ; 組み込みのモードラインに戻す
;;;
;;;   (header-line-preset! 'path)     ; 上の行に、ファイルの場所を出す（'none で消す）
;;;
;;; 時刻は、config.toml の display.mode_line_time（"%H:%M" など）を書くと出る（(ml 'time)）。
;;; カーソルのある関数や見出しの名前は、display.mode_line_function を true にすると出る（(ml 'function)）。
;;; 関数を呼ぶのは、要素、ポイント、バッファの中身が変わったときと、拡張の処理が動いたときだけ。外の状態を読むなら、
;;; 変わったときに (force-mode-line-update!) を呼ぶ。
;;;
;;; 自分で作るなら、set-mode-line! に「部品のリストを返す関数」を渡す。部品は:
;;;   "文字列"                       そのまま
;;;   (list "文字列" '名前)          define-face! で作った色で
;;;   (list "文字列" '(face 文字の色 背景 飾り…))   その場で決めた色で（色は "#rrggbb"、0〜255、#f）
;;;   (list 'click "コマンド" 部品…)  押すと、コマンドを動かす（部品はいくつでも。入れ子にもできる）
;;;   'fill / (list 'fill "─" '色)   残りの幅を埋める（いくつも置けば等しく分ける）
;;;   #f、'()                        何も出さない
;;;   部品のリスト                   入れ子にできる
;;; 要素は (ml 'buffer-name) のように読む（mode-line-element の短い名前）。

(provide ml
         ml-num
         click
         powerline
         powerline-right
         mode-line-preset!
         mode-line-starship
         mode-line-emoji
         header-line-preset!
         header-line-path
         mode-line-icon-of)

;; 要素を読む
(define (ml name) (mode-line-element name))

;; 数の要素を文字列にする（無いか 0 なら #f）
(define (ml-num name)
  (let ([n (ml name)])
    (if (and n (> n 0)) (number->string n) #f)))

;; 押すとコマンド cmd を動かす部品
(define (click cmd . parts) (cons 'click (cons cmd parts)))

;; 空の文字列と #f を除く
(define (present? s) (and s (not (equal? s ""))))

;; ------------------------------------------------------------------------
;; powerline: (文字列 文字の色 背景 飾り…) の並びを、矢印でつないだ部品にする。文字列の代わりに
;; (cons "コマンド" 文字列) と書くと、押したときにコマンドを動かす
;; ------------------------------------------------------------------------

;; 部品の文字列（無ければ #f）と、それを色 face で出す部品
(define (seg-text s) (if (pair? (car s)) (cdr (car s)) (car s)))
(define (seg-part s face)
  (let ([part (list (seg-text s) face)]) (if (pair? (car s)) (click (car (car s)) part) part)))

;; 左寄せの並び。矢印の色は、左の背景を文字の色に、右の背景を背景にする（最後は `tail` の背景へ）
(define (powerline segs sep tail-bg)
  (let loop ([segs (filter-segs segs)] [acc '()])
    (if (null? segs)
        (reverse acc)
        (let* ([s (car segs)]
               [text (car s)]
               [fg (cadr s)]
               [bg (caddr s)]
               [flags (cdddr s)]
               [next-bg (if (null? (cdr segs)) tail-bg (caddr (cadr segs)))])
          (loop (cdr segs)
                (cons (list sep (list 'face bg next-bg))
                      (cons (seg-part s (append (list 'face fg bg) flags)) acc)))))))

;; 右寄せの並び。矢印は左向きで、各部品の前に置く（最初の矢印は `head` の背景から）
(define (powerline-right segs sep head-bg)
  (let loop ([segs (filter-segs segs)] [prev head-bg] [acc '()])
    (if (null? segs)
        (reverse acc)
        (let* ([s (car segs)]
               [text (car s)]
               [fg (cadr s)]
               [bg (caddr s)]
               [flags (cdddr s)])
          (loop (cdr segs)
                bg
                (cons (seg-part s (append (list 'face fg bg) flags))
                      (cons (list sep (list 'face bg prev)) acc)))))))

;; 文字列が #f か空の部品を除く
(define (filter-segs segs)
  (cond
    [(null? segs) '()]
    [(present? (seg-text (car segs))) (cons (car segs) (filter-segs (cdr segs)))]
    [else (filter-segs (cdr segs))]))

;; ------------------------------------------------------------------------
;; 見本の形
;; ------------------------------------------------------------------------

;; 言語とモードの記号（Nerd Font）。無ければファイルの記号
(define icons
  (hash "Rust" ""
        "Python" ""
        "JavaScript" ""
        "TypeScript" ""
        "Go" ""
        "C" ""
        "C++" ""
        "Markdown" ""
        "TOML" ""
        "JSON" ""
        "YAML" ""
        "Shell" ""
        "Bash" ""
        "PHP" ""
        "HTML" ""
        "CSS" ""
        "C#" "󰌛"
        "Scheme" ""
        "Calendar" ""))

(define (mode-line-icon-of mode)
  (if (hash-contains? icons mode) (hash-ref icons mode) ""))

;; 位置と行・桁（L12 C3 All）
(define (position-text)
  (string-append "L" (number->string (ml 'line)) " C" (number->string (ml 'column)) " " (ml 'position)))

;; git の変更（+3 ~1 -2）。無ければ #f
(define (git-changes)
  (let ([parts (filter present?
                       (list (let ([n (ml-num 'git-added)]) (and n (string-append "+" n)))
                             (let ([n (ml-num 'git-changed)]) (and n (string-append "~" n)))
                             (let ([n (ml-num 'git-removed)]) (and n (string-append "-" n)))))])
    (if (null? parts) #f (join-with parts " "))))

(define (join-with strs sep)
  (if (null? strs)
      ""
      (let loop ([rest (cdr strs)] [acc (car strs)])
        (if (null? rest) acc (loop (cdr rest) (string-append acc sep (car rest)))))))

;; 関数の名前、LSP、シェルなど、モードの後ろに付けるもの
(define (extras)
  (filter present? (list (ml 'function) (ml 'lsp) (ml 'overlay) (ml 'shell))))

;; starship 風（Nerd Font が要る）。左にプロジェクト、バッファ、git、モード、右に位置と文字コード
(define (mode-line-starship)
  (let* ([active (ml 'active?)]
         [dim "#3a3a3a"]
         [tint (lambda (color) (if active color dim))]
         [white "#ffffff"]
         [state (cond
                  [(ml 'read-only?) " "]
                  [(ml 'modified?) " "]
                  [else ""])]
         [branch (ml 'git-branch)]
         [changes (git-changes)]
         [mode (ml 'mode)]
         [errors (ml-num 'errors)]
         [warnings (ml-num 'warnings)]
         [flags (ml 'flags)]
         [project (ml 'project)])
    (list
     (powerline
      (list (list (cons "project-search" (and project (string-append "  " project " "))) white (tint "#5f5f87"))
            (list (cons "switch-to-buffer" (string-append " " state (ml 'buffer-name) " ")) white (tint "#005f87") 'bold)
            (list (and flags (string-append " " flags " ")) white (tint "#af0000"))
            (list (cons "vc-diff" (and branch
                       (string-append "  " branch (if changes (string-append " " changes) "") " ")))
                  white
                  (tint "#5f8700"))
            (list (cons "describe-mode" (and mode (string-append " " (mode-line-icon-of mode) " " mode " "))) white (tint "#875f87"))
            (list (let ([xs (extras)]) (if (null? xs) #f (string-append " " (join-with xs " ") " ")))
                  white
                  (tint "#5f5f5f"))
            (list (cons "flymake-show-buffer-diagnostics" (and (or errors warnings)
                       (string-append " "
                                      (if errors (string-append " " errors " ") "")
                                      (if warnings (string-append " " warnings " ") ""))))
                  white
                  (tint "#af5f00")))
      ""
      "#262626")
     (list 'fill (list 'face #f "#262626"))
     (powerline-right (list (list (cons "calendar" (and (ml 'time) (string-append " " (ml 'time) " "))) white (tint "#3a3a3a"))
                            (list (cons "revert-buffer-with-coding-system" (and (ml 'coding) (string-append " " (ml 'coding) " "))) white (tint "#5f5f5f"))
                            (list (cons "goto-line" (string-append " " (position-text) " ")) "#000000" (tint "#87afd7") 'bold))
                      ""
                      "#262626"))))

;; 絵文字を使う（Nerd Font が無くてもよい）。色は背景を変えず、文字の色だけ
(define (mode-line-emoji)
  (let* ([active (ml 'active?)]
         [state (cond
                  [(ml 'read-only?) "🔒"]
                  [(ml 'modified?) "📝"]
                  [else "📄"])]
         [branch (ml 'git-branch)]
         [changes (git-changes)]
         [mode (ml 'mode)]
         [errors (ml-num 'errors)]
         [warnings (ml-num 'warnings)]
         [flags (ml 'flags)]
         [project (ml 'project)]
         [xs (extras)]
         [bold (if active '(face #f #f bold) '(face #f #f))])
    (list " "
          (and project (list (click "project-search" "📁 " project) "  "))
          state
          " "
          (click "switch-to-buffer" (list (ml 'buffer-name) bold))
          (and flags (list (string-append "  ⛔ " flags) '(face "#ff5f5f" #f bold)))
          (and branch (click "vc-diff" "  🌿 " branch (if changes (string-append " " changes) "")))
          (and mode (click "describe-mode" "  🧩 " mode))
          (if (null? xs) #f (list "  " (join-with xs " ")))
          (and errors (click "flymake-show-buffer-diagnostics" (string-append "  🔴 " errors)))
          (and warnings (click "flymake-show-buffer-diagnostics" (string-append "  🟡 " warnings)))
          'fill
          (and (ml 'coding) (list (click "revert-buffer-with-coding-system" (ml 'coding)) "  "))
          (click "goto-line" "📍 " (position-text))
          (and (ml 'time) (click "calendar" "  🕒 " (ml 'time)))
          " ")))

;; 見本の形を選ぶ（'starship、'emoji、'default）
(define (mode-line-preset! name)
  (cond
    [(equal? name 'starship) (set-mode-line! mode-line-starship)]
    [(equal? name 'emoji) (set-mode-line! mode-line-emoji)]
    [(equal? name 'default) (set-mode-line! #f)]
    [else (error (tr "mode-line-preset!: the name must be starship, emoji or default") name)]))

;; ------------------------------------------------------------------------
;; ヘッダーライン（ウィンドウの上の行）
;; ------------------------------------------------------------------------

;; ファイルの場所（プロジェクトの中なら、プロジェクトの名前から）。ファイルのバッファでなければ出さない
(define (header-line-path)
  (let ([parts (ml 'path)])
    (and parts
         (let ([rev (reverse parts)])
           (list " "
                 (map (lambda (dir) (string-append dir " › ")) (reverse (cdr rev)))
                 (list (car rev) '(face #f #f bold)))))))

;; 見本の形を選ぶ（'path、'none）
(define (header-line-preset! name)
  (cond
    [(equal? name 'path) (set-header-line! header-line-path)]
    [(equal? name 'none) (set-header-line! #f)]
    [else (error (tr "header-line-preset!: the name must be path or none") name)]))
