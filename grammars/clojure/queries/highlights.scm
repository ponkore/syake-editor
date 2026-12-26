; Clojure（ClojureScript も）のハイライト。emacs の clojure-mode の色の付け方に合わせる: 特殊形式とマクロはキーワード、
; def で始まる定義の名前は関数、キーワード（:foo）は定数、名前空間は型。関数の呼び出しには付けない
; （grammars/scheme と同じ考え方）。文法のクレートの問い合わせは、リテラルとコメントだけなので使わない。
; 同じノードにいくつも名前が付いたら、先に書いた方を採る（syake の決まり。§7-1）

; #_ は次の式ごとコメントにする
[
  (comment)
  (dis_expr)
] @comment
; (comment …) も
((list_lit
  .
  value: (sym_lit
    name: (sym_name) @_c)) @comment
  (#eq? @_c "comment"))

[
  (str_lit)
  (regex_lit)
] @string

[
  (num_lit)
  (char_lit)
  (bool_lit)
  (nil_lit)
  (sym_val_lit)
  (kwd_lit)
] @constant

; ^:private、^String
(meta_lit) @attribute
(old_meta_lit) @attribute

(quoting_lit
  value: (sym_lit) @constant)
(var_quoting_lit
  value: (sym_lit) @function)

; #js、#inst
(tagged_or_ctor_lit
  tag: (sym_lit) @attribute)

; 引数の & と %、%1
((sym_name) @type
  (#match? @type "^(&|%[0-9&]?)$"))

; (ns 名前 …)、(defprotocol 名前 …)、(defrecord 名前 …)、(deftype 名前 …)
(list_lit
  .
  value: (sym_lit
    name: (sym_name) @_def)
  .
  value: (sym_lit
    name: (sym_name) @type)
  (#match? @_def "^(ns|in-ns|defprotocol|defrecord|deftype|definterface|defstruct)$"))
; (defn 名前 …)、(def 名前 …)、(defmethod 名前 …)、(s/def …) など
(list_lit
  .
  value: (sym_lit
    name: (sym_name) @_def)
  .
  value: (sym_lit
    name: (sym_name) @function)
  (#match? @_def "^(def[^ ]*|declare)$"))

; 特殊形式と clojure.core のマクロ（clojure.core/let のように名前空間を付けたものも）
(list_lit
  .
  value: (sym_lit
    name: (sym_name) @keyword)
  (#match? @keyword
    "^(def|def[a-z*+-]*[a-z*-]|declare|ns|in-ns|fn|fn\\*|let|let\\*|letfn|loop|loop\\*|recur|do|if|if-not|if-let|if-some|when|when-not|when-let|when-some|when-first|cond|condp|cond->|cond->>|case|and|or|for|doseq|dotimes|while|doto|\\.\\.|->|->>|as->|some->|some->>|quote|var|new|set!|throw|try|catch|finally|monitor-enter|monitor-exit|binding|with-[a-z-]+|locking|lazy-seq|lazy-cat|delay|future|sync|dosync|io!|time|assert|import|require|use|refer|refer-clojure|gen-class|gen-interface|proxy|proxy-super|reify|extend-type|extend-protocol|extend|memfn|amap|areduce|pvalues|vswap!|go|go-loop|alt!|alts!|thread|is|are|testing)$"))
