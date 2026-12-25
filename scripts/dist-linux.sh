#!/bin/sh
# Linux の配布物を、Docker の中で作る（docs/concept-r4.md §10-8）。CI（.github/workflows/dist-linux.yml）も手元もこれを使う。
#   使い方: scripts/dist-linux.sh [x86_64|aarch64]    無ければこのマシンの CPU。できたものは target/dist/ に置く
# 古いディストリビューションでも動くように、glibc 2.28 の環境（manylinux_2_28。AlmaLinux 8）で作る。実行ファイルは、
# ビルドした環境より古い glibc では動かない。文法のライブラリを dlopen で読むので、musl の静的リンクにはできない。
#   環境変数 DIST_DOCKER_ARGS: docker run に足す引数（例: "--memory 3g --cpuset-cpus 0-3"。メモリを
#   絞るときは、同時に動くコンパイラが減るように CPU も絞る。--cpus では Zig が数を減らさない）
# 変数のすぐ後に日本語が続くときは ${…} と書く（macOS の sh は、日本語まで変数の名前とみなす）
set -eu
image_tag=2026.12.24-1
# xtask/src/main.rs の ZIG_MINOR とそろえる。SHA256 は https://ziglang.org/download/index.json から写す
zig=0.17.1

arch=${1:-$(uname -m)}
case "$arch" in
  x86_64)
    platform=linux/amd64
    image=sha256:bebc4d849e2a03ded5255f6ab2bc20accf34e892eb2f2e5d9d8341acf8836058
    zig_sha=3581863e3cbcfd0fce0efc682ce7e9e93da96668a977791d356a26d2a7e9b17a ;;
  aarch64 | arm64)
    arch=aarch64
    platform=linux/arm64
    image=sha256:d2196af56918e44fe6bac0940fd5b8eeb5ca320fa0e451b1eb314780f7516ace
    zig_sha=a1546d5646eb184437918d6635ca6b762a0e889eac09cef720ee7a1ed3fe7795 ;;
  *) echo "dist-linux.sh: x86_64 か aarch64 を指定する（${arch}）" >&2; exit 1 ;;
esac

cd "$(dirname "$0")/.."
mkdir -p target/dist
tmp=$(mktemp -d target/dist/.linux.XXXXXX)
trap 'rc=$?; rm -rf "$tmp"; exit $rc' EXIT
trap 'exit 1' INT TERM
# git が管理しているファイルだけを渡す（ホストの target/ や .tools/ を混ぜない）
git ls-files -z >"$tmp/files"
COPYFILE_DISABLE=1 tar --no-xattrs --null -T "$tmp/files" -cf "$tmp/src.tar"
rm "$tmp/files"

# shellcheck disable=SC2086 # DIST_DOCKER_ARGS は、空白で分ける
docker run --rm -i --platform "$platform" ${DIST_DOCKER_ARGS:-} -v "$PWD/$tmp:/io" -e zig="$zig" -e zig_sha="$zig_sha" \
  -e arch="$arch" -e owner="$(id -u):$(id -g)" "quay.io/pypa/manylinux_2_28_$arch:$image_tag@$image" bash -s <<'IN'
set -euo pipefail
# ホームは、ほかの文字列と紛れない名前にする（xtask dist が、ビルドした環境のパスが残っていないかを調べるので）
export HOME=/build/home CARGO_HOME=/build/cargo RUSTUP_HOME=/build/rustup
# HOME が root のものと違うと、rustup が sudo と間違えて警告する
export RUSTUP_INIT_SKIP_SUDO_CHECK=yes
mkdir -p $HOME /build/syake /build/zig
tar -xf /io/src.tar -C /build/syake --no-same-owner
curl -fsSL --retry 3 -o /build/zig.tar.xz "https://ziglang.org/download/$zig/zig-$arch-linux-$zig.tar.xz"
echo "$zig_sha  /build/zig.tar.xz" | sha256sum -c -
tar -xJf /build/zig.tar.xz -C /build/zig --strip-components 1
curl -fsSL --retry 3 https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain stable --no-modify-path
export PATH=$CARGO_HOME/bin:/build/zig:$PATH
cd /build/syake
cargo xtask ghostty-vt
cargo xtask dist
cp target/dist/*.tar.gz target/dist/*.sha256 /io/
chown "$owner" /io/*.tar.gz /io/*.sha256
IN
rm "$tmp/src.tar"
for f in "$tmp"/*; do
  mv -f "$f" target/dist/
  echo "置いた: target/dist/$(basename "$f")"
done
