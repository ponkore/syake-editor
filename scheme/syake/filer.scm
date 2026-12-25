;;; syake/filer — ファイラー（yazi）を端末のペインに出す（docs/concept-r4.md §5-8、§5-5）
;;;
;;; この拡張は起動のたびに読まれ、C-x d（filer）の出し方を決める:
;;;
;;;   tmux    … フローティングのポップアップ（display-popup -E。閉じるまで待つ）
;;;   Rex     … フローティングのレイヤー（rex api call session.new_layer。そのブロックが閉じるまで待つ）。
;;;             (set-filer-rex-float! #f) で、上に分けたブロック（rex run --wait --split above）にできる
;;;   WezTerm … 上に分けたペイン（wezterm cli split-pane --top。そのペインが閉じるまで待つ）
;;;   （分ける向きは set-filer-split-direction! で変えられる。フローティングの大きさは set-filer-float-size!）
;;;   ファイラーが終わったら、本体が syake のペインにフォーカスを戻す
;;;   ファイラーを出している間に syake のペインで C-g を押すと、ファイラーのペインを閉じる（WezTerm と Rex。
;;;   tmux のポップアップは、出ている間 syake にキーが来ない）。yazi の中の C-g でも閉じる（設定の
;;;   filer.yazi_ctrl_g。本体が C-g を足した yazi の設定を作り、YAZI_CONFIG_HOME で渡す）
;;;   どれでもない（端末の中にいない、ほかの端末） … 端末を一時的に明け渡して出す（組み込み）
;;;
;;; 変えるには、設定のフォルダに scheme/syake/filer.scm を置く。この同梱の拡張の代わりに読まれるので、
;;; ビルドし直さなくてよい。init.scm に (set-filer-launcher! 自分の関数) と書いてもよい。
;;; 端末を明け渡す形（これまでの形）に戻すなら、init.scm に (set-filer-launcher! #f) と書く。
;;;
;;; 出し方を決める関数は (program start chooser dir) を受け取る:
;;;   program … 設定の filer.program（既定は "yazi"）
;;;   start   … 始める場所（ファイルかフォルダ）
;;;   chooser … 選んだファイルを書かせる一時ファイル（--chooser-file に渡す）
;;;   dir     … コマンドを動かすフォルダ（start がファイルならその親）
;;;
;;; その中で次のどちらかを呼ぶ。どちらも呼ばなければ、端末を明け渡す形になる:
;;;   (filer-run '("プログラム" "引数"…) [閉じるコマンド])  … コマンドが終わるまで待つ
;;;   (filer-run-pane '("プログラム" …) [閉じるコマンド])    … コマンドが出したペインの ID の、そのペインが閉じるまで待つ
;;; 閉じるコマンド（プログラムと引数のリスト）は、syake の側の C-g で動かす。省けば、出力からペインの ID が
;;; 分かれば（filer-run-pane、Rex の run --json）、端末のアダプタで閉じ、分からなければコマンドを止めるだけ。
;;;
;;; ファイラーに渡す環境変数（yazi の中の C-g のための YAZI_CONFIG_HOME など）:
;;;   (filer-env)            … ((名前 値) …)
;;;   (filer-wrap-env cmd)   … cmd を、環境変数を足して動かす形にする（syake exec-env 名前=値 … -- cmd。
;;;                            足すものが無ければ cmd のまま）。どの端末でも同じように渡せる
;;;
;;; 端末を調べる関数:
;;;   (term-kind)      … "tmux" / "rex" / "wezterm" / #f（クライアントが入っている端末。入れ子は内側）
;;;   (term-pane)      … 自分のペイン（ブロック）の ID か #f
;;;   (term-env "名前") … クライアントの端末の環境変数（TMUX、WEZTERM_PANE など）か #f
;;;   (shell-quote "文字列") … sh に渡す 1 つの語として囲む
;;;   (json-quote "文字列")  … JSON の文字列にする（rex api call に渡す JSON を組み立てるため）

(provide filer-launcher
         filer-command
         filer-float-size
         set-filer-float-size!
         filer-split-percent
         set-filer-split-percent!
         filer-split-direction
         set-filer-split-direction!
         filer-rex-float
         set-filer-rex-float!
         shell-line)

;; tmux のポップアップと、Rex のフローティングのレイヤーの大きさ（幅、高さ。"90%" のような割合。
;; tmux には "80" のような桁数も渡せるが、Rex では割合だけを使い、ほかは 90% にする）
(define float-size (list "90%" "90%"))
(define (filer-float-size) float-size)
(define (set-filer-float-size! w h) (set! float-size (list w h)))

;; 分けるペインの割合（%。WezTerm と Rex）
(define split-percent 50)
(define (filer-split-percent) split-percent)
(define (set-filer-split-percent! n) (set! split-percent n))

;; 分ける向き（WezTerm と Rex）: "above" / "below" / "left" / "right"。
;; 既定は上（エディタのペインを縦長にして使うので、横に分けると狭くなる。利用者の要望）
(define split-direction "above")
(define (filer-split-direction) split-direction)
(define (set-filer-split-direction! d)
  (if (member d (list "above" "below" "left" "right"))
      (set! split-direction d)
      (error (tr "set-filer-split-direction!: the direction must be above, below, left or right") d)))

;; WezTerm の split-pane の向きの引数
(define (wezterm-direction d)
  (cond [(equal? d "above") "--top"]
        [(equal? d "below") "--bottom"]
        [(equal? d "left") "--left"]
        [else "--right"]))

;; Rex でフローティングのレイヤーに出すか（#f なら分けたブロック）
(define rex-float #t)
(define (filer-rex-float) rex-float)
(define (set-filer-rex-float! b) (set! rex-float b))

;; "90%" を 0.9 にする（割合でなければ 0.9）
(define (size-fraction s)
  (let ([n (and (string? s)
                (> (string-length s) 1)
                (equal? (substring s (- (string-length s) 1) (string-length s)) "%")
                (string->number (substring s 0 (- (string-length s) 1))))])
    (if (and n (> n 0) (<= n 100))
        (exact->inexact (/ n 100))
        0.9)))

;; JSON の配列（中身は JSON の値の文字列）
(define (json-array items)
  (if (null? items)
      "[]"
      (string-append "[" (fold-items items) "]")))
(define (fold-items items)
  (if (null? (cdr items))
      (car items)
      (string-append (car items) "," (fold-items (cdr items)))))

;; Rex の session.new_layer に渡す JSON（ウィンドウの真ん中に、float-size の大きさで出す）。
;; shell は none でコマンドを直接動かし、PATH はバックエンドのものを写す（Rex のサーバーの PATH は
;; 短いことがあり、macOS で launchd から起動した Rex は /usr/bin:/bin:/usr/sbin:/sbin だけで、
;; Homebrew の yazi が見つからない）
(define (rex-layer-json cmd dir)
  (let* ([w (size-fraction (car float-size))]
         [h (size-fraction (car (cdr float-size)))]
         [x (/ (- 1.0 w) 2)]
         [y (/ (- 1.0 h) 2)]
         [path (maybe-get-env-var "PATH")]
         [env (if (Ok? path)
                  (string-append ",\"env\":{\"PATH\":" (json-quote (Ok->value path)) "}")
                  "")])
    (string-append
     "{\"bounds\":" (json-array (map number->string (list x y w h)))
     ",\"focus\":true"
     ",\"layout\":{\"block\":{\"flavor\":\"com.superlogical.terminal.shell\",\"label\":\"filer\""
     ",\"options\":{\"shell\":\"none\""
     ",\"command\":" (json-array (map json-quote cmd))
     ",\"cwd\":" (json-quote dir)
     env
     "}}}}")))

;; ファイラーのコマンド（yazi と同じく --chooser-file を受け付けるもの）
(define (filer-command program start chooser)
  (list program "--chooser-file" chooser start))

;; 引数の並びを、sh に渡す 1 行にする（tmux の display-popup はコマンドを sh で動かす）
(define (shell-line args)
  (cond
    [(null? args) ""]
    [(null? (cdr args)) (shell-quote (car args))]
    [else (string-append (shell-quote (car args)) " " (shell-line (cdr args)))]))

;; 端末ごとの出し方
(define (filer-launcher program start chooser dir)
  (let ([kind (term-kind)]
        [cmd (filer-wrap-env (filer-command program start chooser))])
    (cond
      ;; tmux: フローティングのポップアップ。-E で、コマンドが終わったら閉じる
      [(equal? kind "tmux")
       (filer-run (list "tmux" "display-popup" "-E"
                        "-w" (car float-size)
                        "-h" (car (cdr float-size))
                        "-d" dir
                        (shell-line cmd)))]
      ;; Rex: フローティングのレイヤー（rex run には指定が無いので、API の session.new_layer を呼ぶ）。
      ;; 結果の JSON の block_ids の最初のブロックが閉じるまで待つ（コマンドが終わるとレイヤーごと閉じる）。
      ;; -s（どのセッションか）は既定が無いので、自分のブロックを渡す
      [(and (equal? kind "rex") rex-float (term-pane))
       (filer-run-pane (list "rex" "api" "call" "-s" (term-pane) "session.new_layer" (rex-layer-json cmd dir)))]
      ;; Rex（(set-filer-rex-float! #f) のとき）: 自分のブロックを分けたブロック（向きは split-direction。--wait で、中のコマンドが終わるまで待つ）。
      ;; --json で、作ったブロックを先に出させる（syake の側の C-g で、そのブロックを閉じるため）。
      ;; -b（分割の起点）は --split と一緒でないと使えない。新しいウィンドウに出すなら、
      ;; --split / --ratio / -b を外して (list "rex" "run" "--wait" "--shell=none" "--env" "PATH" "-c" dir "--") にする。
      ;; --shell=none のコマンドは Rex のサーバーの環境で動き、その PATH は短い（macOS で launchd から
      ;; 起動した Rex は /usr/bin:/bin:/usr/sbin:/sbin だけで、Homebrew の yazi が見つからない）ので、
      ;; --env PATH でバックエンドの PATH を写す（yazi の中から呼ぶツールも、同じ PATH で見つかる）
      [(equal? kind "rex")
       (filer-run (append (list "rex" "run" "--wait" "--json" "--shell=none" "--env" "PATH" "-c" dir
                                "--split" split-direction "--ratio" (number->string split-percent))
                          (if (term-pane) (list "-b" (term-pane)) '())
                          (list "--")
                          cmd))]
      ;; WezTerm: 分けたペイン（向きは split-direction）。split-pane はすぐ終わるので、ペインが閉じるまで待つ
      [(equal? kind "wezterm")
       (filer-run-pane (append (list "wezterm" "cli" "split-pane" (wezterm-direction split-direction)
                                     "--percent" (number->string split-percent)
                                     "--cwd" dir "--")
                               cmd))]
      ;; 知らない端末: 何も頼まない（端末を明け渡す形になる）
      [else #f])))

(set-filer-launcher! filer-launcher)
