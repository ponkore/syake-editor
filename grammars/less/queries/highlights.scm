; Less のハイライトの、CSS の問い合わせ（grammars/css で足した分と、tree-sitter-css のもの）の前に置く分。
; 先に書いた方が勝つ

(js_comment) @comment

; 変数（@blue）は、SCSS の $blue や CSS のカスタムプロパティと同じく属性の色にする（syake には変数の色が無いので）
(variable) @attribute

; ミックスイン（.pad(@n) { … } の定義と、.pad(2px); の呼び出し）
(mixin_definition
  (class_name) @function)
(mixin_statement
  (function_name) @function)
