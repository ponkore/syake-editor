# 第三者のライセンス（Cargo の管理外のもの）

cargo-about が扱えない部品を手作業で並べる。構想書 §7-4 の「Cargo の管理外の依存は手作業で確認し、表記に加える」に当たる。
MIT、Apache-2.0、BSD-3-Clause、Unicode-3.0 の本文は、Cargo の依存の部分に載っているものと同じなので、ここでは著作権の表示だけを載せる。

確認日: 2026-12-14（各リポジトリの LICENSE を読んで確認した）

## libghostty-vt 1.0.0（静的ライブラリ）

**1.1.0**（2026-12-20。syake-editor の `cargo xtask ghostty-vt` で Zig でビルドしたもの）では、オブジェクトが 1 つ増えた（`utf8_count`。Ghostty 自身の `src/simd/utf8_count.cpp` で、simdutf を呼ぶだけ）。部品と依存のパッケージの版は 1.0.0 と同じなので、下の表は変わらない（Ghostty の行のオブジェクトに `utf8_count.o` が加わる）。

`libghostty-vt.a`（macOS の xcframework）に入っているオブジェクトから部品を特定した。Windows でソースからビルドした `ghostty-vt-static.lib` にも、同じ部品（highway、simdutf、wuffs、compiler_rt）が入っている（EmbTerm の調査メモ）。

| 部品 | オブジェクト | ライセンス | 著作権の表示 | 出どころ |
|---|---|---|---|---|
| Ghostty（Zig と C++ の部分） | `ghostty-vt-static_zcu.o`、`vt.o`、`base64.o`、`codepoint_width.o`、`index_of.o` | MIT | Copyright (c) 2024 Mitchell Hashimoto, Ghostty contributors | https://github.com/ghostty-org/ghostty |
| uucode 0.2.0（Unicode の表。Zig のパッケージ） | `ghostty-vt-static_zcu.o` の中 | MIT | Copyright (c) 2026 Jacob Sandlund | https://github.com/jacobsandlund/uucode |
| 　Unicode Character Database（uucode が含む） | 同上 | Unicode-3.0 | Copyright © 1991-2025 Unicode, Inc. | https://www.unicode.org/ |
| 　Björn Höhrmann の UTF-8 デコーダ（uucode が含む） | 同上 | MIT（**未確認**。uucode の `licenses/LICENSE_Bjoern_Hoehrmann` を読んでいない） | Copyright (c) 2008-2009 Bjoern Hoehrmann | 同上 |
| simdutf | `simdutf.o` | Apache-2.0 OR MIT | Copyright 2021 The simdutf authors | https://github.com/simdutf/simdutf |
| Highway | `highway_zcu.o`、`abort.o`、`per_target.o`、`targets.o` | Apache-2.0 OR BSD-3-Clause | Copyright (c) The Highway Project Authors | https://github.com/google/highway |
| Wuffs v0.4（0.4.0-alpha） | `wuffs-v0.4.o` | Apache-2.0 OR MIT（`wuffs-v0.4.c` の SPDX の行） | Copyright 2017 The Wuffs Authors | https://github.com/google/wuffs |
| Zig の compiler_rt | `compiler_rt.o` | MIT | Copyright (c) Zig contributors | https://github.com/ziglang/zig |
| libc++ のヘッダ（インライン展開された部分だけ） | C++ のオブジェクトの中 | Apache-2.0 WITH LLVM-exception | LLVM Project contributors | https://github.com/llvm/llvm-project |

- libc++ は、ヘッダの中のインライン関数がオブジェクトに入るだけで、ライブラリ本体はリンクしない（アーカイブの外に求めるシンボルは OS の libc のものだけで、C++ のランタイムは求めていない）。LLVM-exception により、コンパイルした形での配布には表記の義務が無い。念のため一覧には載せる
- オブジェクトの一覧は `scripts/run-all.rs` の項目 7 で `third-party/ghostty-vt-objects.txt` と照合する。libghostty-vt を更新して部品が増えたら、この表を見直す

## 再配布版の ConPTY（同梱する場合。構想書 §8）

| 部品 | ライセンス | 著作権の表示 | 出どころ |
|---|---|---|---|
| `conpty.dll`、`OpenConsole.exe`（NuGet の `Microsoft.Windows.Console.ConPTY`） | MIT | Copyright (c) Microsoft Corporation | https://github.com/microsoft/terminal |

- NuGet のページのライセンスは MIT で、リポジトリの LICENSE も MIT（Microsoft 独自の条項は無い）。同梱するなら、この表示と MIT の本文を含めればよい
- パッケージの中のファイルに個別の表示があるかは確かめていない（nupkg を開いていない）

## tree-sitter の文法

同梱する文法だけを、文法ごとにここに加える（構想書 §7-4）。まだ選んでいない。
