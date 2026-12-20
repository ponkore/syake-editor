;; Markdown の段落の中の埋め込み（syake）: 段落の中の HTML のタグ（`<br>`、`<kbd>` など）。開くタグと閉じるタグは
;; 別々のノードになり、`</kbd>` だけでは HTML として読めないので、段落の中のタグをまとめて 1 つの HTML として解析する
((html_tag) @injection.content
  (#set! injection.language "html")
  (#set! injection.combined))
