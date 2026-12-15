#!/bin/sh
# ライセンスの検査と、第三者のライセンスの文書の生成（構想書 §7-4）。
#   1. cargo-deny: 許可していないライセンス、勧告（RustSec）、出どころを検査する
#   2. cargo-about: Cargo の依存のライセンスの本文を集める
#   3. Cargo の管理外のもの（third-party/manual.md）を後ろに付ける
# 出力: dist/THIRD_PARTY_LICENSES.md
set -eu
here=$(cd "$(dirname "$0")/.." && pwd)
cd "$here"
PATH="$here/.tools/bin:$PATH"
cargo deny check
mkdir -p dist
cargo about generate about.hbs -o dist/THIRD_PARTY_LICENSES.cargo.md
{
  cat dist/THIRD_PARTY_LICENSES.cargo.md
  echo
  cat third-party/manual.md
} > dist/THIRD_PARTY_LICENSES.md
rm dist/THIRD_PARTY_LICENSES.cargo.md
echo "生成した: dist/THIRD_PARTY_LICENSES.md（$(wc -c < dist/THIRD_PARTY_LICENSES.md | tr -d ' ') バイト）"
