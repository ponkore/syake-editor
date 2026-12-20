;; CSS の問い合わせ（文法のクレートのもの）の前に足す分（syake。emacs の css-mode に合わせる）。
;; 同じ範囲なら先に書いた方が勝つ。クレートの問い合わせは、クラスや ID とプロパティの名前を @property
;; （syake では色を付けない名前）にしている

;; クラスと ID のセレクタ（css-selector。関数の色）
(class_selector
  (class_name) @function)

(id_selector
  (id_name) @function)

;; プロパティの名前（css-property。syake には変数の色が無いので、属性の色）
(property_name) @attribute

;; 疑似クラスと疑似要素（:hover、::before）。クレートの問い合わせでは @property が先に勝つので、ここに書く
(pseudo_class_selector
  (class_name) @attribute)

(pseudo_element_selector
  (tag_name) @attribute)

;; @media の条件の名前（max-width など）
(feature_name) @attribute
