; PHPDoc のハイライト（PHP の `/** … */` に埋め込む）。emacs の php-mode の色の付け方に合わせる: タグは属性、型は型の
; 色、変数と版は定数。説明の文には色を付けない（元のコメントの色のまま）

(tag_name) @attribute

[
  (primitive_type)
  (named_type)
] @type

(variable_name) @constant

(uri) @markup.link.url
(email_address) @markup.link.url
(version) @constant
