; syake が足した分（文法のクレートの問い合わせの前に置く。先に書いた方が勝つ）。
; 数は定数の色（クレートの問い合わせは、literal をまず文字列にするので）
((literal) @number
  (#match? @number "^[-+]?[0-9]+$"))

((literal) @float
  (#match? @float "^[-+]?[0-9]*\\.[0-9]*$"))

; 関数の呼び出しの名前は関数の色（クレートの問い合わせは、名前をまず型（表の名前）にするので）
(invocation
  (object_reference
    name: (identifier) @function.call))
