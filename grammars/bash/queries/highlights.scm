;; bash の問い合わせ（文法のクレートのもの）の前に足す分（syake）。同じ範囲なら先に書いた方が勝つ

;; 変数を宣言するコマンド（emacs の sh-mode ではキーワードの色。クレートの問い合わせには export だけがある）
[
  "declare"
  "local"
  "readonly"
  "typeset"
] @keyword
