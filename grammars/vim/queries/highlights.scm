; 文法のクレートの問い合わせより先に見る分

; set のオプションの名前（クレートのものではキーワードと同じ色になる）
[
  (no_option)
  (inv_option)
  (default_option)
  (option_name)
] @attribute

; g: や s: の印と、<leader> などのキー
(scope) @type
(keycode) @constant

; 決めている関数の名前（クレートのものでは、大文字で始まると定数の色になる）
(function_declaration name: (identifier) @function)
(function_declaration name: (scoped_identifier (identifier) @function))
