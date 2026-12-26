;; PHP の埋め込み（syake）: /** … */ のコメントの中の PHPDoc（/* … */ と // は、ふつうのコメント）
((comment) @injection.content
  (#match? @injection.content "^/\\*\\*[^*/]")
  (#set! injection.language "phpdoc"))
