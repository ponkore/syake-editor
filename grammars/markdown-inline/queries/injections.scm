;; Markdown の段落の中の埋め込み（syake）: 段落の中の HTML のタグ（`<br>`、`<kbd>` など）
((html_tag) @injection.content
  (#set! injection.language "html"))
