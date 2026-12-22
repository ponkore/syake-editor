;; LaTeX の埋め込み（syake）。tree-sitter の流儀に、syake の `injection.replace` を足したもの
;; （grammars/abi の説明）。埋め込む言語の文法が無ければ、元の色（等幅の定数の色）のまま

;; `\begin{minted}{python}` の中身は、その言語の色だけにする
(minted_environment
  (begin
    language: (curly_group_text
      (text) @injection.language))
  (source_code) @injection.content
  (#set! injection.replace))

;; `\begin{pycode}`（pythontex）の中身は Python
(pycode_environment
  (source_code) @injection.content
  (#set! injection.language "python")
  (#set! injection.replace))
