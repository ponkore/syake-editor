# license-check スパイク

構想書 §9 の 8「ライセンスの検査の整備」を確かめる。対応する節は §4-7（依存の一覧）と §7-4（ライセンスの方針）。

- **検査**: cargo-deny で、予定している依存がすべて §7-4 の許可リストに入るか。対応するすべての OS（Windows、macOS、Linux、FreeBSD）の依存をまとめて見る
- **表記の生成**: cargo-about で、配布物に付ける第三者のライセンスの文書（THIRD_PARTY_LICENSES）を作れるか
- **Cargo の管理外のもの**: libghostty-vt（Zig でビルドした静的ライブラリ）に入っている C/C++ の部品と、そのライセンスを特定する。部品が変わったら気づけるようにする
- 拒否すべきもの（LGPL など）が実際に拒否されるか

**状況**: 完了。macOS と Windows で 7 項目がすべて通った。

## 構成

| ファイル | 中身 |
|---|---|
| `Cargo.toml` | 予定している依存を全部並べたクレート（`syake-deps`）。ビルドはしない。cargo-deny と cargo-about は依存の情報だけを見る |
| `Cargo.lock` | 検査した版を固定したもの |
| `deny.toml` | cargo-deny の設定。許可リスト（§7-4）、例外、対象の OS、勧告、出どころ |
| `about.toml`、`about.hbs` | cargo-about の設定と、文書の雛形（Markdown） |
| `third-party/manual.md` | Cargo の管理外の部品のライセンスの一覧（libghostty-vt の部品、ConPTY） |
| `third-party/ghostty-vt-objects.txt` | libghostty-vt の静的ライブラリに入っているはずのオブジェクトの一覧 |
| `scripts/run-all.rs` | 検査の一式を実行して結果をまとめる。依存の無い 1 ファイルなので `rustc` だけでビルドできる |
| `scripts/arlist.rs` | 静的ライブラリ（ar 形式。macOS の BSD 形式、Windows の MS 形式）のメンバーの一覧を読む |
| `scripts/setup-tools.sh` | cargo-deny と cargo-about を `.tools/` に入れる（全体の環境は変えない） |
| `scripts/gen-licenses.sh` | 検査と文書の生成を続けて行い、`dist/THIRD_PARTY_LICENSES.md` を作る（本番の手順の案） |
| `dist/THIRD_PARTY_LICENSES.md` | 生成した文書の例（229 KB） |

`Cargo.toml` に並べた依存（§4-7 と、これまでのスパイクで使ったもの）:
crop、unicode-width、unicode-segmentation、regex、steel-core 0.8.3（sync なし）、tokio、tokio-util、serde、postcard、serde_json、crossterm、ratatui、tree-sitter、lsp-types、gix（必要な機能だけ）、notify、encoding_rs、chardetng、toml_edit、mimalloc、et-pty と et-vt（comint-pty スパイクのもの）、libc（Unix）、windows（Windows）。
版はどれもこの日の最新（gix 0.91、ratatui 0.30、tree-sitter 0.27、notify 9、toml_edit 0.25 など）。

## 実行方法

### macOS / Linux

```sh
cd spikes/license-check
scripts/setup-tools.sh                         # 初回だけ。数分かかる
rustc -O --edition 2024 scripts/run-all.rs -o .tools/run-all
.tools/run-all [libghostty-vt.a のパス]         # → license-check-result-macos.txt
scripts/gen-licenses.sh                        # → dist/THIRD_PARTY_LICENSES.md
```

### Windows（PowerShell）

```powershell
cd spikes\license-check
cargo install cargo-deny@0.22.3 --locked --root .tools
cargo install cargo-about@0.9.3 --locked --features cli --root .tools
rustc -O --edition 2024 scripts\run-all.rs -o .tools\run-all.exe
.tools\run-all.exe <EmbTerm>\vendor\ghostty-vt\lib\ghostty-vt-static.lib
```

- 結果は `license-check-result-windows.txt` に出る
- ライブラリのパスを省くと `..\..\..\EmbTerm\vendor\ghostty-vt\lib\ghostty-vt-static.lib` を見る（syake-editor と EmbTerm が同じフォルダに並んでいる場合）。無ければ 7 を飛ばす
- 版は `名前@版` の形で指定する（Windows で `--version 0.22.3` の形にすると、`0.22.3` がパッケージ名とみなされてエラーになった）
- `cargo-about` は `--features cli` を付けないと実行ファイルが入らない（cargo-deny と一緒に `cargo install` すると feature が両方に掛かって失敗するので、分けて入れる）
- 勧告の検査は RustSec のデータベースを `~/.cargo/advisory-dbs` に取ってくる（ネットワークが要る）

## 項目

1. 依存の数（OS ごと）
2. `cargo deny check` の 4 種類（advisories、bans、licenses、sources）がすべて通る
3. ライセンスの内訳（参考）
4. 例外の一覧（参考）
5. LGPL のクレート（rug → gmp-mpfr-sys）を依存に持つクレートが拒否される
6. `cargo about generate` で文書ができる
7. libghostty-vt の静的ライブラリのオブジェクトが、`third-party/ghostty-vt-objects.txt` と一致する

## 結果（2026-12-14、macOS、M1 Max）

`results/2026-12-14-macos-m1max.txt`。**7/7 OK**。

| 項目 | 結果 |
|---|---|
| 依存の数 | すべての OS で 349。Windows 304、macOS 297、Linux 292、FreeBSD 293 |
| advisories | 勧告 0 件 |
| bans | 同じクレートの複数の版が 13 組（警告だけ。hashbrown が 4 版、windows-sys、syn、parking_lot など） |
| licenses | 例外 1 件（xxhash-rust）で通る |
| sources | crates.io 以外の出どころ無し（et-pty と et-vt は path の依存） |
| 拒否の確認 | rug と gmp-mpfr-sys（LGPL-3.0+）を拒否した |
| cargo about | 11 秒、229 KB、本文の節 134 個 |
| libghostty-vt | x86_64 と arm64 のどちらも 12 個のオブジェクトが一覧と一致 |
| 検査の時間 | cargo deny の 1 種類あたり 0.7〜1 秒 |

### 分かったこと

**許可リストに入らないものは 1 つだけだった**

- **xxhash-rust 0.8（BSL-1.0）**。notify 9 がポーリングの監視（ファイルの中身のハッシュ）に使う。notify 8 は使っていない
- BSL-1.0（Boost Software License）は OSI が承認した寛容なライセンスで、**バイナリだけを配布する場合は表記の義務も無い**。MIT の方針と矛盾しない
- いまは `deny.toml` でこのクレートに限って認める例外にした。許可リストに BSL-1.0 を加えるか、notify 8 に留めるかを決める必要がある（**案**: 許可リストに加える）

**OR の選択で通っているもの**（cargo-deny は許可リストに入る方を選ぶ）

| ライセンス | クレート | 通った理由 |
|---|---|---|
| Unlicense | memchr、aho-corasick、walkdir、jiff など 11 個 | `Unlicense OR MIT` |
| BSL-1.0 | ryu | `Apache-2.0 OR BSL-1.0` |
| BlueOak-1.0.0 | anymap3 | `BlueOak-1.0.0 OR MIT OR Apache-2.0` |
| MIT-0 | dunce | `CC0-1.0 OR MIT-0 OR Apache-2.0` |
| Apache-2.0 WITH LLVM-exception | rustix、linux-raw-sys | `... OR Apache-2.0 OR MIT` |

**条件付きのもの（MPL-2.0）**

- im-rc、bitmaps、sized-chunks（どれも steel-core が使う）。steel-embed スパイクで分かっていたとおり
- 改変しなければ、MPL-2.0 の義務は「ソースの入手先を知らせる」ことと「ライセンスの本文を付ける」ことだけ。生成した文書はクレートごとにリポジトリの URL を載せるので、これで満たせる

**cargo-about の文書**

- ライセンスの本文が同じものはまとめて 1 節にする。MIT は著作権の行がクレートごとに違うので、120 節になった（全体で 134 節、229 KB）
- 同じクレートが `MIT OR Apache-2.0` のときは、`about.toml` の `accepted` で先に書いたもの（MIT）を選ぶ。そのため Apache-2.0 の節は 5 クレートだけ
- ビルド時にだけ使う依存（cc、autocfg など）は配布物に入らないので、文書からは除いた（`ignore-build-dependencies`）。cargo-deny の検査では除かない（厳しい方に寄せる）
- 雛形は Handlebars。`{{name}}` は HTML のエスケープをするので（`"` が `&quot;` になる）、Markdown に出すときは `{{{name}}}` を使う

**libghostty-vt の中身**（`third-party/manual.md`）

| 部品 | オブジェクト | ライセンス |
|---|---|---|
| Ghostty | `ghostty-vt-static_zcu.o`、`vt.o`、`base64.o`、`codepoint_width.o`、`index_of.o` | MIT |
| uucode 0.2.0（Unicode の表） | `ghostty-vt-static_zcu.o` の中 | MIT。含む UCD のデータは Unicode-3.0 |
| simdutf | `simdutf.o` | Apache-2.0 OR MIT |
| Highway | `highway_zcu.o`、`abort.o`、`per_target.o`、`targets.o` | Apache-2.0 OR BSD-3-Clause |
| Wuffs v0.4（alpha） | `wuffs-v0.4.o` | Apache-2.0 OR MIT |
| Zig の compiler_rt | `compiler_rt.o` | MIT |
| libc++ のヘッダ | C++ のオブジェクトの中（インライン展開された部分） | Apache-2.0 WITH LLVM-exception |

- 部品の特定には、アーカイブのメンバー名と、オブジェクトの中のソースのパス（`zig-pkg/uucode-0.2.0-...`、`zig-pkg/.../hwy`、`release/c/wuffs-v0.4.c`）を使った
- アーカイブの外に求めるシンボルは 40 個で、すべて macOS の libSystem のもの（malloc、mmap、memcpy、exp など）だった。C++ のランタイム（`std::`、`__cxa_*`）は 1 つも求めていない。**libc++ のライブラリ本体はリンクしていない**。LLVM-exception により、コンパイルした形での配布には表記の義務が無い
- **どれも許可リストに入る**。Cargo の依存の文書の後ろに `third-party/manual.md` を付ければ、配布物の表記になる
- 部品が増えたら気づけるように、オブジェクトの一覧と照合する（項目 7）。libghostty-vt を更新したときに確かめる

**ConPTY の再配布版**（同梱するなら。§8）

- NuGet の `Microsoft.Windows.Console.ConPTY` は MIT（microsoft/terminal のリポジトリと同じ）。Microsoft 独自の条項は無い。同梱しても許可リストの範囲に収まる

**道具**

- cargo-deny 0.22.3、cargo-about 0.9.3。`.tools/` に入れて 22 MB
- 依存の解決だけで検査するので、**ビルドは要らない**。Windows のクレートも macOS から検査できる（`[graph] targets` で対象の OS を並べる）
- そのため、CI では 1 つの OS で検査すれば足りる。手作業の部分（libghostty-vt の部品）だけは、OS ごとのライブラリで照合する

### 未確認のこと

- uucode に含まれる Björn Höhrmann の UTF-8 デコーダのライセンスの本文（`licenses/LICENSE_Bjoern_Hoehrmann`）を読んでいない。通常は MIT
- ConPTY の nupkg の中のファイルに個別の表示があるか
- tree-sitter の文法は、まだどれを同梱するか決めていないので対象外（§7-4 のとおり、文法ごとに確かめる）

### 実装の中で直したこと（macOS）

- gix 0.91 では `max-performance-safe` の feature が無くなっていた。ハッシュの実装を選ぶ `sha1` の feature を明示する必要がある
- cargo-about は `--features cli` を付けないと実行ファイルが入らない
- 静的ライブラリのメンバーを読む処理: macOS の BSD 形式では、シンボル表の名前（`__.SYMDEF SORTED`）もデータの中にあるので、名前を読んだ後で除く必要があった。Windows の MS 形式（長い名前の表 `//`）は、Rust で Windows 向けに作った `.lib` で確かめた
- 一括実行の sh で、`$rc（` の全角の括弧が変数名の一部とみなされた（`${rc}` と書く必要がある）。Windows でも同じものを動かすため、一括実行は Rust の 1 ファイルに置き換えた

## Windows の結果（2026-12-14、x86_64）

`results/2026-12-14-windows-x86_64.txt`。**7/7 OK**。rustc 1.99.1、cargo-deny 0.22.3、cargo-about 0.9.3。

| 項目 | macOS | Windows |
|---|---|---|
| 依存の数（すべての OS / Windows / macOS / Linux / FreeBSD） | 349 / 304 / 297 / 292 / 293 | 同じ |
| advisories | 0 件、0.8 秒 | 0 件、17.3 秒（初回の勧告のデータベースの取得を含む） |
| bans | 重複 13 組（警告） | 同じ |
| licenses / sources | 通る | 同じ |
| ライセンスの内訳と例外 | — | macOS とまったく同じ |
| 拒否の確認 | rug、gmp-mpfr-sys を拒否 | 同じ |
| cargo about | 11 秒、228,631 バイト、134 節 | 39 秒、**同じバイト数**、134 節 |
| libghostty-vt | fat の 2 アーキテクチャとも 12 個 | `ghostty-vt-static.lib`（13 MB）の 12 個の `.obj` が一覧と一致 |

### 分かったこと

- **検査の結果は OS に依らない**。依存の数、ライセンスの内訳、生成した文書の大きさまで macOS と一致した。依存の解決だけで検査するので、CI では 1 つの OS で検査すれば足りる（予想どおり）
- **Windows の libghostty-vt も同じ 12 の部品**（Ghostty、uucode、simdutf、Highway、Wuffs、compiler_rt）。ソースからビルドした Windows 版と、配布された macOS 版の xcframework で、部品の構成は同じだった。`third-party/manual.md` は両方の OS で使える
- Windows の `.lib` のメンバー名は、Zig のキャッシュのパス付き（`.zig-cache\o\<ハッシュ>\simdutf.obj`）。compiler_rt だけはビルドしたときの絶対パス（`C:\Projects\EmbTerm\vendor\zig-cache\...`）が入っていた。照合はパスと拡張子を除いた名前で行うので影響は無い。ただし、**ビルドした環境のパスが静的ライブラリに残る**（配布するバイナリにも残るかは、リンク後に確かめる必要がある）
- cargo-about は Windows の方が遅い（39 秒。macOS は 11 秒）。理由は調べていない。ビルドのたびではなく、リリースのときに 1 回実行すればよい
- `cargo install` で版を `--version 0.22.3` の形で指定すると、`0.22.3` がパッケージ名とみなされてエラーになった（macOS の cargo 1.100 では通る）。`cargo-deny@0.22.3` の形なら通る

