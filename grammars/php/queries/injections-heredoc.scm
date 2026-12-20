;; PHP の埋め込み（syake）: ヒアドキュメントの中を、終わりの名前の言語で（<<<HTML など。文法のあるものだけ）
(heredoc
  (heredoc_body) @injection.content
  (heredoc_end) @injection.language)

(nowdoc
  (nowdoc_body) @injection.content
  (heredoc_end) @injection.language)
