;; PHP の埋め込み（syake）: <?php の外の HTML。ファイルの中の text をまとめて 1 つの HTML として解析する
;; （syake では、画面に見えている分をまとめる）
((text) @injection.content
  (#set! injection.language "html")
  (#set! injection.combined))
