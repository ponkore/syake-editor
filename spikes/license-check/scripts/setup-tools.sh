#!/bin/sh
# cargo-deny と cargo-about を、このフォルダの .tools に入れる（全体の環境は汚さない）
set -eu
here=$(cd "$(dirname "$0")/.." && pwd)
cargo install cargo-deny@0.22.3 --locked --root "$here/.tools"
cargo install cargo-about@0.9.3 --locked --features cli --root "$here/.tools"
