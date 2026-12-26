# 第三者のライセンス（Cargo の管理外のもの）

cargo-about が扱えない部品を、手作業で並べる（docs/concept-r4.md §7-4）。
MIT、Apache-2.0、BSD-3-Clause、Unicode-3.0 の本文は、上の「Cargo の依存」に載っているものと同じなので、ここでは著作権の表示だけを載せる。

## libghostty-vt 1.1.0（静的にリンクしている）

| 部品 | ライセンス | 著作権の表示 | 出どころ |
|---|---|---|---|
| Ghostty | MIT | Copyright (c) 2024 Mitchell Hashimoto, Ghostty contributors | https://github.com/ghostty-org/ghostty |
| uucode 0.2.0（Unicode の表） | MIT | Copyright (c) 2026 Jacob Sandlund | https://github.com/jacobsandlund/uucode |
| Unicode Character Database（uucode が含む） | Unicode-3.0 | Copyright © 1991-2025 Unicode, Inc. | https://www.unicode.org/ |
| UTF-8 のデコーダ（uucode が含む） | MIT | Copyright (c) 2008-2009 Bjoern Hoehrmann | https://bjoern.hoehrmann.de/utf-8/decoder/dfa/ |
| simdutf | Apache-2.0 OR MIT | Copyright 2021 The simdutf authors | https://github.com/simdutf/simdutf |
| Highway | Apache-2.0 OR BSD-3-Clause | Copyright (c) The Highway Project Authors | https://github.com/google/highway |
| Wuffs 0.4 | Apache-2.0 OR MIT | Copyright 2017 The Wuffs Authors | https://github.com/google/wuffs |
| Zig の compiler_rt | MIT | Copyright (c) Zig contributors | https://github.com/ziglang/zig |
| libc++ のヘッダ（インライン展開された部分だけ） | Apache-2.0 WITH LLVM-exception | LLVM Project contributors | https://github.com/llvm/llvm-project |
| libstdc++ のヘッダ（Linux の配布物だけ。インライン展開された部分だけ） | GPL-3.0-or-later WITH GCC-exception-3.1 | Copyright (C) Free Software Foundation, Inc. | https://gcc.gnu.org/onlinedocs/libstdc++/manual/license.html |

## 取り込んだ tree-sitter の文法（`grammars/org` と `grammars/phpdoc` のライブラリにリンクしている）

| 部品 | ライセンス | 著作権の表示 | 出どころ |
|---|---|---|---|
| tree-sitter-org（コミット 219c0b2 の C のソース） | MIT | Copyright (c) 2021-2022 Emilia Simmons | https://github.com/nvim-orgmode/tree-sitter-org |
| tree-sitter-phpdoc（コミット 12d5030 の C のソース） | MIT | Copyright (c) 2025 Clayton Carter and other contributors | https://github.com/claytonrcarter/tree-sitter-phpdoc |

## 同梱のテーマの配色（実行ファイルに埋め込んでいる）

| 配色 | ライセンス | 著作権の表示 | 出どころ |
|---|---|---|---|
| Solarized | MIT | Copyright (c) 2011 Ethan Schoonover | https://github.com/altercation/solarized |
| gruvbox | MIT | Pavel Pertsev（リポジトリに著作権の表示は無い） | https://github.com/morhetz/gruvbox |
| Nord | MIT | Copyright (c) 2016-present Sven Greb | https://github.com/nordtheme/nord |
| Dracula | MIT | Copyright (c) 2023 Dracula Theme | https://github.com/dracula/dracula-theme |

## 再配布版の ConPTY（Windows の配布物だけ）

| 部品 | ライセンス | 著作権の表示 | 出どころ |
|---|---|---|---|
| `conpty.dll`、`OpenConsole.exe`（NuGet の `Microsoft.Windows.Console.ConPTY`） | MIT | Copyright (c) Microsoft Corporation. All rights reserved. | https://github.com/microsoft/terminal |
