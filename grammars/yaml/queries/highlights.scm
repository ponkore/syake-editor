; syake が足した分（文法のクレートの問い合わせの前に置く。先に書いた方が勝つ）。
; キーは JSON のキーと同じ色にする（クレートの問い合わせの @property には、syake は色を付けない）
(block_mapping_pair
  key: (flow_node
    [
      (double_quote_scalar)
      (single_quote_scalar)
    ] @string.special.key))

(block_mapping_pair
  key: (flow_node
    (plain_scalar
      (string_scalar) @string.special.key)))

(flow_mapping
  (_
    key: (flow_node
      [
        (double_quote_scalar)
        (single_quote_scalar)
      ] @string.special.key)))

(flow_mapping
  (_
    key: (flow_node
      (plain_scalar
        (string_scalar) @string.special.key))))
