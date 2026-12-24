#!/bin/sh
# GitHub Releases から syake を取って置く（macOS と Linux。docs/concept-r4.md §10-8）。
#   使い方: install.sh [版]    版は v0.1.0 の形。無ければ最新
# リポジトリが private の間は curl では取れないので、gh（GitHub CLI。gh auth login 済み）で取る。
# 置き場所: ~/.local/share/syake/<書庫の名前>/ に展開し、同じ所の current と ~/.local/bin/syake からリンクを張る。
#   環境変数 SYAKE_INSTALL_DIR と SYAKE_BIN_DIR で変えられる
# 変数のすぐ後に日本語が続くときは ${…} と書く（macOS の sh は、日本語まで変数の名前とみなす）
set -eu
# curl … | sh で途中までしか届かなかったときに、途中まで動かさない（{ } は、終わりまで読んでから動く）
{
repo=ponkore/syake-editor
version=${1:-}
dir=${SYAKE_INSTALL_DIR:-$HOME/.local/share/syake}
bin=${SYAKE_BIN_DIR:-$HOME/.local/bin}

die() {
  echo "install.sh: $*" >&2
  exit 1
}

case "$(uname -s)-$(uname -m)" in
  Darwin-arm64) target=aarch64-apple-darwin ;;
  Darwin-x86_64) target=x86_64-apple-darwin ;;
  Linux-x86_64) target=x86_64-unknown-linux-gnu ;;
  Linux-aarch64) target=aarch64-unknown-linux-gnu ;;
  *) die "$(uname -s) $(uname -m) の書庫は無い" ;;
esac
command -v curl >/dev/null || die "curl が要る"
[ ! -e "$bin/syake" ] || [ -L "$bin/syake" ] || die "$bin/syake がリンクではないので、書き換えない"
[ ! -e "$dir/current" ] || [ -L "$dir/current" ] || die "$dir/current がリンクではないので、書き換えない"

mkdir -p "$dir" "$bin"
# 展開した後の移動が 1 回で済むように、一時フォルダは置き場所の中に作る
tmp=$(mktemp -d "$dir/.tmp.XXXXXX")
trap 'rc=$?; rm -rf "$tmp"; exit $rc' EXIT
trap 'exit 1' INT TERM

if [ -z "$version" ]; then
  # releases/latest は、最新の版のページ（…/releases/tag/v0.1.0）へ転送される
  url=$(curl -fsS -o /dev/null -w '%{redirect_url}' "https://github.com/$repo/releases/latest" 2>/dev/null) || url=
  case "$url" in
    */releases/tag/*) version=${url##*/} ;;
    *) version=$(gh release view --repo "$repo" --json tagName --jq .tagName 2>/dev/null) || die "最新の版が分からない" ;;
  esac
fi
echo "syake ${version}（${target}）を取る"
file=syake-${version#v}-$target.tar.gz
from=https://github.com/$repo/releases/download/$version
cd "$tmp"
if ! curl -fsSL --remote-name-all "$from/$file" "$from/$file.sha256" 2>/dev/null; then
  gh release download "$version" --repo "$repo" --clobber --pattern "$file" --pattern "$file.sha256" 2>/dev/null ||
    die "$version に $target の書庫が無いか、取れない"
fi
if command -v sha256sum >/dev/null; then sha256sum -c "$file.sha256"; else shasum -a 256 -c "$file.sha256"; fi ||
  die "SHA256 が合わない"
tar -xzf "$file"
name=${file%.tar.gz}
"./$name/syake" --version >/dev/null || die "取った syake が動かない"

# 同じ版を入れ直すときは、古い方をどけてから置く
if [ -e "$dir/$name" ]; then mv "$dir/$name" "$tmp/old"; fi
mv "$name" "$dir/$name"
ln -sfn "$dir/$name" "$dir/current"
ln -sfn "$dir/$name/syake" "$bin/syake"
echo "置いた: $bin/syake → $dir/$name/syake"
echo "        $dir/current → $dir/$name"

# PATH の先に別の syake があれば知らせる
found=$(command -v syake || true)
if [ -z "$found" ]; then
  echo "$bin が PATH に無い。シェルの設定で PATH に加える"
elif [ "$found" != "$bin/syake" ]; then
  echo "注意: syake と打つと、別の場所の $found が動く"
fi
echo "動いている古い syake は、syake kill-all で止めて開き直すと新しくなる"
exit
}
