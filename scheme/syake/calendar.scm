;;; syake/calendar — カレンダー（emacs の M-x calendar に当たるもの）
;;;
;;; M-x calendar で、前の月、今月、次の月を並べて見せる。日曜と祝日（日本）は赤、土曜は青、今日に下線を付け、
;;; 下にその 3 か月の祝日を並べる。キーは emacs の calendar-mode に合わせた:
;;;
;;;   C-f / C-b（← →）   1 日進む / 戻る          C-n / C-p（↓ ↑）   1 週進む / 戻る
;;;   C-a / C-e           週の始め / 終わり        M-a / M-e           月の始め / 終わり
;;;   M-< / M->           年の始め / 終わり        M-} / M-{           1 か月進む / 戻る
;;;   C-x ] / C-x [       1 年進む / 戻る          > / <               表示を 1 か月先 / 前へ
;;;   C-v / M-v           表示を 3 か月先 / 前へ   .                   今日
;;;   g d                 日付を入れて移る         o                   年と月を入れて、その月を真ん中に
;;;   p d                 1 年の何日目か           h                   祝日の名前
;;;   q                   閉じる
;;;
;;; 数引数（C-u 3 C-f など）も使える。init.scm から (require "syake/calendar") すると、下で provide した
;;; 関数を使える。たとえば (calendar-set-week-start! 1) で週を月曜から始める。
;;;
;;; 祝日は「国民の祝日に関する法律」に従って計算する（振替休日と国民の休日を含む）。2007 年以降は今の法律の
;;; とおりで、それより前の年は一部違うことがある。春分の日と秋分の日は計算式による（1980〜2099 年）。法律が
;;; 変われば、ここを直す。

(provide calendar-show
         calendar-set-week-start!
         calendar-holiday-name
         calendar-holidays
         calendar-day-of-week
         calendar-date->days
         calendar-days->date)

;; 今日の日付（local-time/now!）
(require-builtin steel/time)

;; ---------------------------------------------------------------------------
;; 日付の計算（グレゴリオ暦。1970-01-01 からの日数で数える。Howard Hinnant の days_from_civil）
;; ---------------------------------------------------------------------------

(define (calendar-date->days y m d)
  (let* ([y (if (<= m 2) (- y 1) y)]
         [era (quotient (if (>= y 0) y (- y 399)) 400)]
         [yoe (- y (* era 400))]
         [doy (+ (quotient (+ (* 153 (if (> m 2) (- m 3) (+ m 9))) 2) 5) (- d 1))]
         [doe (+ (* yoe 365) (quotient yoe 4) (- (quotient yoe 100)) doy)])
    (+ (* era 146097) doe -719468)))

(define (calendar-days->date z)
  (let* ([z (+ z 719468)]
         [era (quotient (if (>= z 0) z (- z 146096)) 146097)]
         [doe (- z (* era 146097))]
         [yoe (quotient (+ (- doe (quotient doe 1460)) (quotient doe 36524) (- (quotient doe 146096))) 365)]
         [y (+ yoe (* era 400))]
         [doy (- doe (+ (* 365 yoe) (quotient yoe 4) (- (quotient yoe 100))))]
         [mp (quotient (+ (* 5 doy) 2) 153)]
         [d (+ (- doy (quotient (+ (* 153 mp) 2) 5)) 1)]
         [m (if (< mp 10) (+ mp 3) (- mp 9))])
    (list (if (<= m 2) (+ y 1) y) m d)))

;; 曜日（0 が日曜、6 が土曜）
(define (cal-dow-of-days z) (modulo (+ z 4) 7))
(define (calendar-day-of-week y m d) (cal-dow-of-days (calendar-date->days y m d)))

(define (cal-leap? y)
  (and (= 0 (remainder y 4)) (or (not (= 0 (remainder y 100))) (= 0 (remainder y 400)))))

(define (cal-days-in-month y m)
  (cond [(= m 2) (if (cal-leap? y) 29 28)]
        [(or (= m 4) (= m 6) (= m 9) (= m 11)) 30]
        [else 31]))

;; 月の番号（年 × 12 ＋ 月 − 1）と、その逆
(define (cal-month-index y m) (+ (* y 12) (- m 1)))
(define (cal-index->month i) (list (quotient i 12) (+ 1 (remainder i 12))))

;; n か月先の同じ日（月の日数を超えれば月末）
(define (cal-add-months date n)
  (let* ([ym (cal-index->month (+ (cal-month-index (car date) (cadr date)) n))]
         [y (car ym)]
         [m (cadr ym)])
    (list y m (min (list-ref date 2) (cal-days-in-month y m)))))

(define (cal-add-days date n)
  (calendar-days->date (+ (calendar-date->days (car date) (cadr date) (list-ref date 2)) n)))

(define (cal-key date) (calendar-date->days (car date) (cadr date) (list-ref date 2)))

;; 今日（端末ではなく、バックエンドの時刻と時間帯）
(define (cal-today)
  (let ([s (local-time/now! "%Y-%m-%d")])
    (list (string->number (substring s 0 4)) (string->number (substring s 5 7)) (string->number (substring s 8 10)))))

;; ---------------------------------------------------------------------------
;; 日本の祝日
;; ---------------------------------------------------------------------------

;; m 月の第 n の wd 曜日（0 が日曜）の日
(define (cal-nth-weekday y m n wd)
  (+ 1 (modulo (- wd (calendar-day-of-week y m 1)) 7) (* 7 (- n 1))))

;; 春分の日（base 20.8431）と秋分の日（base 23.2488）。1980〜2099 年の計算式
(define (cal-equinox y base)
  (exact (floor (- (+ base (* 0.242194 (- y 1980))) (floor (/ (- y 1980) 4.0))))))

;; 法律で決まった日（振替休日と国民の休日の前）。(月 日 名前) のリスト
(define (cal-base-holidays y)
  (define (h m d name) (list (list m d name)))
  (define none '())
  (append
   (h 1 1 "元日")
   (if (>= y 2000) (h 1 (cal-nth-weekday y 1 2 1) "成人の日") (h 1 15 "成人の日"))
   (if (>= y 1967) (h 2 11 "建国記念の日") none)
   (if (>= y 2020) (h 2 23 "天皇誕生日") none)
   (h 3 (cal-equinox y 20.8431) "春分の日")
   (cond [(>= y 2007) (h 4 29 "昭和の日")]
         [(>= y 1989) (h 4 29 "みどりの日")]
         [else (h 4 29 "天皇誕生日")])
   (h 5 3 "憲法記念日")
   (if (>= y 2007) (h 5 4 "みどりの日") none)
   (h 5 5 "こどもの日")
   ;; 2020 年と 2021 年は、東京オリンピックのために海の日、山の日、スポーツの日を動かした
   (cond [(= y 2020) (h 7 23 "海の日")]
         [(= y 2021) (h 7 22 "海の日")]
         [(>= y 2003) (h 7 (cal-nth-weekday y 7 3 1) "海の日")]
         [(>= y 1996) (h 7 20 "海の日")]
         [else none])
   (cond [(= y 2020) (h 8 10 "山の日")]
         [(= y 2021) (h 8 8 "山の日")]
         [(>= y 2016) (h 8 11 "山の日")]
         [else none])
   (cond [(>= y 2003) (h 9 (cal-nth-weekday y 9 3 1) "敬老の日")]
         [(>= y 1966) (h 9 15 "敬老の日")]
         [else none])
   (h 9 (cal-equinox y 23.2488) "秋分の日")
   (cond [(= y 2020) (h 7 24 "スポーツの日")]
         [(= y 2021) (h 7 23 "スポーツの日")]
         [(>= y 2022) (h 10 (cal-nth-weekday y 10 2 1) "スポーツの日")]
         [(>= y 2000) (h 10 (cal-nth-weekday y 10 2 1) "体育の日")]
         [(>= y 1966) (h 10 10 "体育の日")]
         [else none])
   (h 11 3 "文化の日")
   (h 11 23 "勤労感謝の日")
   (if (and (>= y 1989) (<= y 2018)) (h 12 23 "天皇誕生日") none)
   ;; その年だけの祝日
   (cond [(= y 1959) (h 4 10 "皇太子明仁親王の結婚の儀")]
         [(= y 1989) (h 2 24 "昭和天皇の大喪の礼")]
         [(= y 1990) (h 11 12 "即位礼正殿の儀")]
         [(= y 1993) (h 6 9 "皇太子徳仁親王の結婚の儀")]
         [(= y 2019) (append (h 5 1 "天皇の即位の日") (h 10 22 "即位礼正殿の儀の行われる日"))]
         [else none])))

(define (cal-insert-all t y xs)
  (if (null? xs)
      t
      (let ([x (car xs)])
        (cal-insert-all (hash-insert t (calendar-date->days y (car x) (cadr x)) (list-ref x 2)) y (cdr xs)))))

;; 前の日と次の日が祝日に挟まれた平日（日曜でない日）は、国民の休日（1985 年から）
(define (cal-add-national t y)
  (if (< y 1986)
      t
      (let loop ([ks (hash-keys->list t)] [acc t])
        (if (null? ks)
            acc
            (let ([k (+ (car ks) 1)])
              (loop (cdr ks)
                    (if (and (hash-contains? t (+ k 1)) (not (hash-contains? t k)) (not (= 0 (cal-dow-of-days k))))
                        (hash-insert acc k "国民の休日")
                        acc)))))))

;; 日曜の祝日の後の、最初の祝日でない日は、振替休日（1973 年から。2007 年からの決まりで数える）
(define (cal-add-substitute t y)
  (define (next-free acc k) (if (hash-contains? acc k) (next-free acc (+ k 1)) k))
  (if (< y 1973)
      t
      (let loop ([ks (hash-keys->list t)] [acc t])
        (if (null? ks)
            acc
            (let ([k (car ks)])
              (loop (cdr ks) (if (= 0 (cal-dow-of-days k)) (hash-insert acc (next-free acc (+ k 1)) "振替休日") acc)))))))

;; 年の祝日（日数 → 名前）。年ごとに覚えておく
(define cal-holiday-cache (hash))
(define (cal-year-holidays y)
  (let ([c (hash-try-get cal-holiday-cache y)])
    (if c
        c
        (let ([t (if (< y 1949)
                     (hash)
                     (cal-add-substitute (cal-add-national (cal-insert-all (hash) y (cal-base-holidays y)) y) y))])
          (set! cal-holiday-cache (hash-insert cal-holiday-cache y t))
          t))))

;; その日の祝日の名前（祝日でなければ #f）
(define (calendar-holiday-name y m d)
  (hash-try-get (cal-year-holidays y) (calendar-date->days y m d)))

;; 年（と月）の祝日を日付の順に: ((年 月 日) 名前) のリスト。m が #f なら 1 年分
(define (calendar-holidays y m)
  (let ([t (cal-year-holidays y)]
        [first (if m (calendar-date->days y m 1) (calendar-date->days y 1 1))]
        [last (if m (calendar-date->days y m (cal-days-in-month y m)) (calendar-date->days y 12 31))])
    (let loop ([k last] [acc '()])
      (if (< k first)
          acc
          (loop (- k 1)
                (let ([name (hash-try-get t k)])
                  (if name (cons (list (calendar-days->date k) name) acc) acc)))))))

;; ---------------------------------------------------------------------------
;; 表示
;; ---------------------------------------------------------------------------

(define cal-buffer-name "*Calendar*")
;; 週の始まり（0 が日曜、1 が月曜）
(define cal-week-start 0)
(define (calendar-set-week-start! n) (set! cal-week-start (modulo n 7)))

(define cal-day-names '("日" "月" "火" "水" "木" "金" "土"))
(define (cal-day-name dow) (list-ref cal-day-names dow))

;; 1 か月の幅は 20 桁（2 桁の日と空白を 7 つ）。左に 1 桁、月の間に 4 桁空ける
(define cal-block-width 20)
(define cal-gap "    ")

;; 真ん中に見せている月 (年 月) と、選んでいる日 (年 月 日)。読み直した後は #f（今日から描き直す）
(define cal-shown #f)
(define cal-cursor #f)
;; 描いた日の位置: 日数 → 下の桁の位置、位置 → 日数
(define cal-pos-of (hash))
(define cal-date-at (hash))

(define (cal-width s)
  (let loop ([cs (string->list s)] [n 0])
    (if (null? cs) n (loop (cdr cs) (+ n (if (< (char->integer (car cs)) 128) 1 2))))))

(define (cal-spaces n) (make-string (max 0 n) #\space))
(define (cal-title y m) (string-append (number->string y) "年" (number->string m) "月"))
(define (cal-format date)
  (string-append (number->string (car date)) "年" (number->string (cadr date)) "月"
                 (number->string (list-ref date 2)) "日（"
                 (cal-day-name (calendar-day-of-week (car date) (cadr date) (list-ref date 2))) "）"))

;; 書き出し: 空白は溜めておき、空白でないものを書くときに書く（行末に空白を残さない）
(define cal-pending "")
(define (cal-space! s) (set! cal-pending (string-append cal-pending s)))
(define (cal-newline!) (set! cal-pending "") (insert! "\n"))
(define (cal-emit! text face)
  (insert! cal-pending)
  (set! cal-pending "")
  (let ([s (point)])
    (insert! text)
    (when face (put-face! s (point) face))
    s))

;; 曜日の色（日曜は赤、土曜は青）
(define (cal-dow-face dow) (cond [(= dow 0) 'error] [(= dow 6) 'attribute] [else #f]))

(define (cal-month-offset y m) (modulo (- (calendar-day-of-week y m 1) cal-week-start) 7))

(define (cal-each-month f y m)
  (for-each (lambda (i) (let ([ym (cal-index->month (+ (cal-month-index y m) i))]) (f (+ i 1) (car ym) (cadr ym))))
            '(-1 0 1)))

;; 日付の 1 つを書く（位置を覚え、色を付ける）
(define (cal-emit-day! y m d today)
  (let* ([z (calendar-date->days y m d)]
         [holiday (calendar-holiday-name y m d)]
         [face (if holiday 'error (cal-dow-face (cal-dow-of-days z)))]
         ;; 1 桁の日は、前の空白には色を付けない
         [s (begin (when (< d 10) (cal-space! " ")) (cal-emit! (number->string d) face))]
         [last (if (< d 10) s (+ s 1))])
    (when (equal? today (list y m d)) (put-face! s (+ last 1) 'underline))
    (set! cal-pos-of (hash-insert cal-pos-of z last))
    ;; 2 桁のどちらの上でも、その日（1 桁の日は前の空白も）
    (set! cal-date-at (hash-insert (hash-insert cal-date-at (if (< d 10) (- s 1) s) z) last z))))

(define (cal-draw! y m)
  (let ([b (current-buffer)] [today (cal-today)])
    (set-buffer-read-only! b #f)
    (delete-region! (point-min) (point-max))
    (clear-faces!)
    (goto-char! 0)
    (set! cal-pos-of (hash))
    (set! cal-date-at (hash))
    (set! cal-pending "")
    ;; 月の見出し
    (cal-each-month
     (lambda (i y m)
       (let* ([t (cal-title y m)] [left (quotient (- cal-block-width (cal-width t)) 2)])
         (cal-space! (if (= i 0) " " cal-gap))
         (cal-space! (cal-spaces left))
         (cal-emit! t #f)
         (cal-space! (cal-spaces (- cal-block-width left (cal-width t))))))
     y m)
    (cal-newline!)
    ;; 曜日
    (cal-each-month
     (lambda (i y m)
       (cal-space! (if (= i 0) " " cal-gap))
       (for-each (lambda (c)
                   (when (> c 0) (cal-space! " "))
                   (let ([dow (modulo (+ c cal-week-start) 7)]) (cal-emit! (cal-day-name dow) (cal-dow-face dow))))
                 '(0 1 2 3 4 5 6)))
     y m)
    (cal-newline!)
    ;; 週（6 行）
    (for-each
     (lambda (r)
       (cal-each-month
        (lambda (i y m)
          (cal-space! (if (= i 0) " " cal-gap))
          (let ([off (cal-month-offset y m)] [dim (cal-days-in-month y m)])
            (for-each (lambda (c)
                        (when (> c 0) (cal-space! " "))
                        (let ([d (+ (* r 7) c (- off) 1)])
                          (if (and (>= d 1) (<= d dim)) (cal-emit-day! y m d today) (cal-space! "  "))))
                      '(0 1 2 3 4 5 6))))
        y m)
       (cal-newline!))
     '(0 1 2 3 4 5))
    ;; 祝日の一覧
    (cal-newline!)
    (let ([hs (let loop ([is '(-1 0 1)] [acc '()])
                (if (null? is)
                    acc
                    (let ([ym (cal-index->month (+ (cal-month-index y m) (car is)))])
                      (loop (cdr is) (append acc (calendar-holidays (car ym) (cadr ym)))))))])
      (if (null? hs)
          (insert! " （この 3 か月に祝日は無い）\n")
          (for-each (lambda (h)
                      (let ([s (point)])
                        (insert! (string-append " " (cal-format (car h)) " " (cadr h) "\n"))
                        (put-face! (+ s 1) (- (point) 1) 'error)))
                    hs)))
    (set-buffer-read-only! b #t)
    (set! cal-shown (list y m))))

(define (cal-visible? date)
  (and cal-shown
       (<= (abs (- (cal-month-index (car date) (cadr date)) (cal-month-index (car cal-shown) (cadr cal-shown)))) 1)))

;; date に移る（見えていなければ、その月を真ん中に描き直す）。日付と祝日をエコー領域に出す
(define (cal-goto! date)
  (unless (cal-visible? date) (cal-draw! (car date) (cadr date)))
  (set! cal-cursor date)
  (goto-char! (hash-ref cal-pos-of (cal-key date)))
  (let ([h (calendar-holiday-name (car date) (cadr date) (list-ref date 2))])
    (message (if h (string-append (cal-format date) " " h) (cal-format date)))))

;; ポイントの日（日の上でなければ、最後に選んだ日。読み直した後は今日）
(define (cal-cursor-date)
  (let ([z (hash-try-get cal-date-at (point))])
    (cond [z (calendar-days->date z)]
          [cal-cursor cal-cursor]
          [else (cal-today)])))

(define (cal-check!)
  (unless (equal? (buffer-name (current-buffer)) cal-buffer-name)
    (error "カレンダー（M-x calendar）の中で使う"))
  ;; 拡張を読み直した後は、描いた内容を覚えていないので描き直す
  (unless cal-shown
    (let ([d (cal-cursor-date)]) (cal-draw! (car d) (cadr d)))))

(define (cal-count) (or (prefix-arg) 1))

;; カレンダーを出す（date を選ぶ）
(define (calendar-show date)
  (let ([b (get-buffer-create cal-buffer-name)])
    (switch-to-buffer! b)
    (buffer-disable-undo! b)
    (set-buffer-mode! b "calendar-mode")
    (set! cal-shown #f)
    (cal-goto! date)))

;; ---------------------------------------------------------------------------
;; コマンド
;; ---------------------------------------------------------------------------

;;;###autoload
(define-command! "calendar" "カレンダーを出す（前の月、今月、次の月。日本の祝日に色を付ける）"
  (lambda () (calendar-show (cal-today))))

(define-syntax cal-defmove
  (syntax-rules ()
    [(_ name doc (date n) body)
     (define-command! name doc
       (lambda ()
         (cal-check!)
         (let ([date (cal-cursor-date)] [n (cal-count)])
           (cal-goto! body))))]))

(cal-defmove "calendar-forward-day" "1 日進む" (date n) (cal-add-days date n))
(cal-defmove "calendar-backward-day" "1 日戻る" (date n) (cal-add-days date (- n)))
(cal-defmove "calendar-forward-week" "1 週進む" (date n) (cal-add-days date (* 7 n)))
(cal-defmove "calendar-backward-week" "1 週戻る" (date n) (cal-add-days date (* -7 n)))
(cal-defmove "calendar-forward-month" "1 か月進む" (date n) (cal-add-months date n))
(cal-defmove "calendar-backward-month" "1 か月戻る" (date n) (cal-add-months date (- n)))
(cal-defmove "calendar-forward-year" "1 年進む" (date n) (cal-add-months date (* 12 n)))
(cal-defmove "calendar-backward-year" "1 年戻る" (date n) (cal-add-months date (* -12 n)))
(cal-defmove "calendar-beginning-of-week" "週の始めへ" (date n)
             (cal-add-days date (- (modulo (- (calendar-day-of-week (car date) (cadr date) (list-ref date 2)) cal-week-start) 7))))
(cal-defmove "calendar-end-of-week" "週の終わりへ" (date n)
             (cal-add-days date (- 6 (modulo (- (calendar-day-of-week (car date) (cadr date) (list-ref date 2)) cal-week-start) 7))))
(cal-defmove "calendar-beginning-of-month" "月の始めへ" (date n) (list (car date) (cadr date) 1))
(cal-defmove "calendar-end-of-month" "月の終わりへ" (date n)
             (list (car date) (cadr date) (cal-days-in-month (car date) (cadr date))))
(cal-defmove "calendar-beginning-of-year" "年の始めへ" (date n) (list (car date) 1 1))
(cal-defmove "calendar-end-of-year" "年の終わりへ" (date n) (list (car date) 12 31))

;; 表示を n か月ずらす。選んでいる日が見えなくなれば、真ん中の月の 1 日を選ぶ（emacs と同じ）
(define (cal-scroll! n)
  (cal-check!)
  (let* ([date (cal-cursor-date)]
         [ym (cal-index->month (+ (cal-month-index (car cal-shown) (cadr cal-shown)) n))])
    (cal-draw! (car ym) (cadr ym))
    (cal-goto! (if (cal-visible? date) date (list (car ym) (cadr ym) 1)))))

(define-command! "calendar-scroll-left" "表示を 1 か月先へ" (lambda () (cal-scroll! (cal-count))))
(define-command! "calendar-scroll-right" "表示を 1 か月前へ" (lambda () (cal-scroll! (- (cal-count)))))
(define-command! "calendar-scroll-left-three-months" "表示を 3 か月先へ" (lambda () (cal-scroll! (* 3 (cal-count)))))
(define-command! "calendar-scroll-right-three-months" "表示を 3 か月前へ" (lambda () (cal-scroll! (* -3 (cal-count)))))

(define-command! "calendar-goto-today" "今日へ" (lambda () (cal-check!) (cal-goto! (cal-today))))

;; 文字列の中の数の並び（"2027-1-5"、"2027/01/05"、"2027年1月5日" → (2027 1 5)）
(define (cal-numbers s)
  (let loop ([cs (string->list s)] [cur '()] [acc '()])
    (define (flush) (if (null? cur) acc (cons (string->number (list->string (reverse cur))) acc)))
    (cond [(null? cs) (reverse (flush))]
          [(and (char>=? (car cs) #\0) (char<=? (car cs) #\9)) (loop (cdr cs) (cons (car cs) cur) acc)]
          [else (loop (cdr cs) '() (flush))])))

(define (cal-valid? y m d)
  (and (>= y 1) (<= y 9999) (>= m 1) (<= m 12) (>= d 1) (<= d (cal-days-in-month y m))))

(define-command! "calendar-goto-date" "日付を入れて移る（2027-1-5 など）"
  (lambda ()
    (cal-check!)
    (read-string "日付（年-月-日）: "
                 (lambda (s)
                   (let ([ns (cal-numbers s)])
                     (if (and (= (length ns) 3) (cal-valid? (car ns) (cadr ns) (list-ref ns 2)))
                         (cal-goto! ns)
                         (message (string-append s " は日付ではない（2027-1-5 のように入れる）"))))))))

(define-command! "calendar-other-month" "年と月を入れて、その月を真ん中に見せる（2027-1 など）"
  (lambda ()
    (cal-check!)
    (read-string "年-月: "
                 (lambda (s)
                   (let ([ns (cal-numbers s)])
                     (if (and (= (length ns) 2) (cal-valid? (car ns) (cadr ns) 1))
                         (let ([d (cal-cursor-date)])
                           (cal-draw! (car ns) (cadr ns))
                           (cal-goto! (if (cal-visible? d) d (list (car ns) (cadr ns) 1))))
                         (message (string-append s " は年と月ではない（2027-1 のように入れる）"))))))))

(define-command! "calendar-print-day-of-year" "選んでいる日が 1 年の何日目か"
  (lambda ()
    (cal-check!)
    (let* ([d (cal-cursor-date)]
           [z (cal-key d)]
           [n (+ 1 (- z (calendar-date->days (car d) 1 1)))]
           [rest (- (calendar-date->days (car d) 12 31) z)])
      (message (string-append (cal-format d) "は 1 年の " (number->string n) " 日目（残り "
                              (number->string rest) " 日）")))))

(define-command! "calendar-cursor-holidays" "選んでいる日の祝日"
  (lambda ()
    (cal-check!)
    (let* ([d (cal-cursor-date)] [h (calendar-holiday-name (car d) (cadr d) (list-ref d 2))])
      (message (string-append (cal-format d) (if h (string-append " は " h) " は祝日ではない"))))))

(define-command! "calendar-exit" "カレンダーを閉じる"
  (lambda ()
    (let ([b (get-buffer cal-buffer-name)])
      (set! cal-shown #f)
      (when b (kill-buffer! b)))))

(define-mode! "calendar-mode" "Calendar"
  '(("C-f" "calendar-forward-day") ("<right>" "calendar-forward-day")
    ("C-b" "calendar-backward-day") ("<left>" "calendar-backward-day")
    ("C-n" "calendar-forward-week") ("<down>" "calendar-forward-week")
    ("C-p" "calendar-backward-week") ("<up>" "calendar-backward-week")
    ("C-a" "calendar-beginning-of-week") ("C-e" "calendar-end-of-week")
    ("M-a" "calendar-beginning-of-month") ("M-e" "calendar-end-of-month")
    ("M-<" "calendar-beginning-of-year") ("M->" "calendar-end-of-year")
    ("M-}" "calendar-forward-month") ("M-{" "calendar-backward-month")
    ("C-x ]" "calendar-forward-year") ("C-x [" "calendar-backward-year")
    (">" "calendar-scroll-left") ("<" "calendar-scroll-right")
    ("C-v" "calendar-scroll-left-three-months") ("<next>" "calendar-scroll-left-three-months")
    ("M-v" "calendar-scroll-right-three-months") ("<prior>" "calendar-scroll-right-three-months")
    ("." "calendar-goto-today")
    ("g d" "calendar-goto-date")
    ("o" "calendar-other-month")
    ("p d" "calendar-print-day-of-year")
    ("h" "calendar-cursor-holidays")
    ("q" "calendar-exit")))
