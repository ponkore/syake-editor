# editor-baseline スパイク

構想書 §9 の 6「基準値の測定」を行う。対応する節は §7-1（軽量）。vim / neovim / helix で、§7-1 の指標を同じ方法で測り、目標を決める材料にする。比べるために、client-backend スパイクの骨格（syake 骨格）も同じ方法で測る。

- **起動**: バックエンドが起動していない状態からの起動時間。syake 骨格は、バックエンドが起動済みの状態から接続して、最初に描画するまでの時間も測る
- **1 万行の Rust ファイルをハイライト付きで開く時間**
- **アイドル時のメモリ**（子のプロセスも含める。syake 骨格はクライアントとバックエンドを分けて出す）
- **キー入力から描画までの遅延**。ページ送りと、末尾への移動も測る
- **tree-sitter の処理の時間**（`ts-bench`）: helix の遅延の原因の切り分けと、私たちが tree-sitter を使う場合の目安にする

**状況**: 完了。macOS と Windows で測った（Windows は 1 回目で道具の問題が見つかり、直して 2 回目で測った）。

## 方法

疑似端末（PTY、120x40）の中でエディタを起動し、出力を vt100 クレートで画面に組み立てる。画面に何かが出た時刻を、読み取りスレッドが出力を受け取った時刻で測る。

- **本文が見えた**: 画面に 1 行目の `SYAKE_BASELINE_MARKER` が出た
- **ハイライトされた**: 本文の領域で、空白以外の文字の前景色が 3 種類以上になった
- **静止**: 出力が一定の時間（起動は 300 ms）止まった。最後の出力の時刻
- **キー入力**: 1 行目の下に行を開き、`z` を 1 つずつ 100 回打つ（ファイルには `z` を含めない）。「画面に出た」は、打った数の `z` が画面に並んだ時刻
- **端末への問い合わせ**: エディタが送ってくる問い合わせ（DA1、カーソル位置、背景色、DECRQM、XTGETTCAP など）には、ふつうの端末と同じように答える。答えないと、エディタによっては応答を待って遅くなるため。何を問い合わせてきたかも記録する
- 起動は各 10 回測る。その前に 1 回起動して捨てる（ディスクのキャッシュを温めるため）

設定は素の状態にそろえた。

| エディタ | 起動の引数など |
|---|---|
| vim | `--clean -n`（利用者の設定とプラグインを読まない。スワップファイルを作らない） |
| neovim | `--clean -n` |
| helix | `-c <空の設定>`。rust-analyzer を PATH から外す（LSP を起動させない）。macOS では `XDG_CONFIG_HOME` も空のフォルダにする。Homebrew の `hx` はシェルスクリプトなので、本体を直接起動する（`HELIX_RUNTIME` は同じものを渡す） |
| syake 骨格 | `syake-spike <FILE>`。名前空間（`SYAKE_SPIKE_NS`）を分ける。ハイライトはしない |

## 構成

| ファイル | 中身 |
|---|---|
| `src/main.rs` | 測定の手順と、結果のまとめ |
| `src/term.rs` | 疑似端末の中でエディタを動かす。画面の組み立て、問い合わせへの応答、時刻の記録 |
| `src/editors.rs` | 測るエディタの定義（引数、キー操作）と、実行ファイルの見つけ方 |
| `src/files.rs` | 測定に使う Rust のファイル（`data/small.rs` 69 行、`data/big.rs` 9,989 行）を作る |
| `src/mem.rs` | プロセスとその子孫のメモリ（macOS は RSS、Windows はワーキングセット） |
| `src/bin/ts-bench.rs` | tree-sitter の処理の時間を、ライブラリを直接呼んで測る |
| `.tools/` | macOS で使った neovim（公式のリリース版 v0.13.0。全体の環境は変えていない） |

依存（測定用の道具だけが使う）: portable-pty 0.9、vt100 0.18、sysinfo 0.40（どれも MIT）。ts-bench は tree-sitter 0.27 と tree-sitter-rust 0.24（どれも MIT）。

## 実行方法

### macOS

```sh
cd spikes/editor-baseline
# neovim（入っていなければ。公式のリリース版を .tools に展開する）
curl -sL -o .tools/nvim.tar.gz https://github.com/neovim/neovim/releases/download/v0.13.0/nvim-macos-arm64.tar.gz
tar xzf .tools/nvim.tar.gz -C .tools
(cd ../client-backend && cargo build --release)   # syake 骨格
cargo build --release
target/release/editor-baseline      # → editor-baseline-result-macos.txt（約 2 分）
target/release/ts-bench             # → ts-bench-result-macos.txt
```

### Windows（PowerShell）

```powershell
winget install vim.vim
winget install Neovim.Neovim
winget install Helix.Helix
cd spikes\client-backend; cargo build --release; cd ..\editor-baseline
cargo build --release
.\target\release\editor-baseline.exe   # → editor-baseline-result-windows.txt
.\target\release\ts-bench.exe          # → ts-bench-result-windows.txt
```

- scoop で入れたもの（`scoop\shims\vim.exe` など）は、横の `.shim` に書かれた本体を直接起動する（shim は本体を子のプロセスとして起動するので、そのままだと起動の時間とメモリに shim の分が入る）
- エディタは PATH と、`C:\Program Files\Vim\vim*\vim.exe`、`C:\Program Files\Neovim\bin\nvim.exe`、`.tools\nvim-win64\bin\nvim.exe` から探す。見つからないものは飛ばす（結果に「注」が出る）。別の場所にあるときは `--vim`、`--nvim`、`--hx`、`--syake` でパスを渡す
- winget で入れた直後は PATH が古いままのことがある。新しい PowerShell を開いてから実行する
- Windows では `TERM` を設定しない（Windows のコンソールのアプリには、ふつう `TERM` が無い）。出力は ConPTY を通るので、どのエディタの時間にも ConPTY の分が含まれる
- helix の利用者の設定（`%AppData%\helix`）は、Windows では外せていない（`config.toml` は `-c` で空のものを渡すが、`languages.toml` は読まれる）。設定があれば、結果に書き添えてほしい
- 測定中は端末に何も表示しない時間が続く（エディタは裏の疑似端末で動いている）。進み具合は標準エラーに出る

## 結果（2026-12-14、macOS、M1 Max）

`results/2026-12-14-macos-m1max.txt`、`results/2026-12-14-macos-m1max-ts-bench.txt`。

エディタ: vim 9.2（Homebrew）、neovim 0.13.0（公式のリリース版）、helix 25.07.1（Homebrew）、syake 骨格（client-backend スパイク）。

### 起動（ミリ秒。10 回の中央値）

| | 最初の出力 | 本文が見えた | ハイライト | 静止 | メモリ |
|---|---|---|---|---|---|
| vim、small | 41 | 55 | 55 | 57 | 35.0 MiB |
| vim、big | 38 | 53 | 53 | 55 | 35.6 MiB |
| neovim、small | 24 | 57 | 57 | 119 | 27.9 MiB（2 プロセス） |
| neovim、big | 26 | 61 | 61 | 122 | 28.5 MiB（同） |
| helix、small | 147 | 148 | 148 | 148 | 29.2 MiB |
| helix、big | 199 | 200 | 200 | 200 | 44.2 MiB |
| syake 骨格、small、バックエンド無し | 19 | 20 | — | 20 | 5.3 MiB（クライアント 2.7 ＋ バックエンド 2.6） |
| syake 骨格、small、バックエンド有り | 14 | 14 | — | 14 | 5.5 MiB |
| syake 骨格、big、バックエンド無し | 19 | 19 | — | 19 | 5.8 MiB（2.7 ＋ 3.2） |
| syake 骨格、big、バックエンド有り | 14 | 14 | — | 15 | 6.9 MiB（2.5 ＋ 4.4） |

### 操作（big.rs。ミリ秒。中央値 / p95）

| | キー入力（small） | キー入力（big） | ページ送り | 末尾への移動 | 操作の後のメモリ |
|---|---|---|---|---|---|
| vim | 0.81 / 2.37 | 0.79 / 1.53 | 5.7 / 10.7 | 6.3 / 18.3 | 35.9 MiB |
| neovim | 1.90 / 5.99 | 1.89 / 6.19 | 7.0 / 12.5 | 7.9 / 21.6 | 30.0 MiB |
| helix | 3.76 / 9.18 | **35.8 / 37.5** | 2.5 / 4.3 | 5.2 / 13.0 | 48.4 MiB |
| syake 骨格 | 0.48 / 1.69 | 0.55 / 2.24 | 0.64 / 6.9 | 1.0 / 6.7 | 6.8 MiB |

### tree-sitter の処理（ts-bench、big.rs）

| 処理 | 時間 |
|---|---|
| ハイライトの問い合わせのコンパイル（94 パターン） | 29.4 ms |
| 注入の問い合わせのコンパイル | 2.1 ms |
| 全体の解析（1 万行、259 KB） | 中央 23.8 ms |
| ハイライトの問い合わせ（画面の分の 38 行） | 中央 0.063 ms |
| ハイライトの問い合わせ（ファイル全体） | 中央 18.1 ms |
| 差分の再解析（1 文字） | 中央 0.48 ms / p95 0.53 ms |
| 1 キー（再解析 ＋ 画面の分のハイライト） | 中央 0.55 ms / p95 0.60 ms |

### 分かったこと

**起動**

- vim と neovim は、本文が見えるまで 53〜61 ms だった。ファイルの大きさ（69 行と 1 万行）はほとんど効かない。正規表現の構文定義は、画面に見えている分だけを処理するため
  - neovim 0.13 には Rust の tree-sitter の文法が入っていないので、Rust のハイライトは vim と同じ正規表現の構文定義になる
- neovim は最初の描画の約 60 ms 後に、もう一度描画した（静止まで 120 ms）。端末への問い合わせ（背景色、truecolor の対応など）の応答を受けて描き直したと思われる（確かめていない）
- **helix は 148〜200 ms と遅く、ファイルが大きいほど遅い**。同じ内容で拡張子を `.txt` にすると 32〜36 ms だった。つまり、**Rust の文法と問い合わせの準備に 110〜170 ms** かかっている。ts-bench でも、ハイライトの問い合わせのコンパイルに 29 ms、全体の解析に 24 ms かかった（helix の問い合わせは tree-sitter-rust のものより大きい）
- syake 骨格は 14〜20 ms。ただし、ハイライトも Steel もまだ無いので、下限の値として見る

**キー入力**

- vim、neovim、syake 骨格は 0.5〜1.9 ms で、ファイルの大きさが効かない
- **helix は 1 万行の Rust で 35.8 ms と遅い**（69 行では 3.8 ms）。切り分けた結果:

  | ファイル | helix のキー入力（中央値） |
  |---|---|
  | big.rs（1 万行） | 35.8 ms |
  | コメントを除いた big.rs（9 千行） | 24.4 ms |
  | 同じ内容の big.txt（ハイライト無し） | 1.1 ms |
  | small.rs（69 行） | 3.8 ms |

  単語の補完（helix 25.07 の新しい機能）を切っても変わらなかった。**構文の処理がファイル全体に比例している**（コメントが多いと遅いので、コメントへの注入の処理も効いている可能性がある）。helix のソースは調べていない
- ts-bench では、差分の再解析と画面の分のハイライトを合わせて **1 キー 0.55 ms** だった。tree-sitter を使っても、**差分の再解析と、画面に見えている範囲だけの問い合わせにすれば、ファイルの大きさに依らず 1 ms 以下にできる**。ファイル全体の問い合わせ（18 ms）や全体の解析（24 ms）を、キー入力のたびに行ってはいけない

**ページ送りと末尾への移動**

- どのエディタも 10 ms 前後に収まった（p95 で 4〜22 ms）。helix は描画が速い（2.5 ms）。syake 骨格は 1 ms 以下（ハイライトが無い）
- 末尾への移動でも、helix のハイライトは遅れなかった（全体の解析は開いたときに済んでいるためと思われる）

**メモリ**

- vim 35 MiB、neovim 28〜30 MiB（TUI のプロセスと、`--embed` のサーバの 2 つ）、helix 29〜48 MiB（ファイルが大きいと増える。構文木の分と思われる）
- vim の 35 MiB は、Homebrew の vim の RSS（共有ライブラリの分を含む）。リンクしているのは ncurses、libsodium、gettext だけだった。何が大きいかは調べていない
- syake 骨格はクライアント 2.5〜2.9 MiB、バックエンド 2.6〜4.4 MiB。Steel（ヒープ 24 MiB。§4-5）と tree-sitter の構文木が加わる

**端末への問い合わせ**（自分のクライアントの設計の参考）

| エディタ | 問い合わせ |
|---|---|
| vim | DA2、カーソル位置、DECRQM ?12（カーソルの点滅）、前景色と背景色（OSC 10/11）、画素での大きさ |
| neovim | DA1、DECRQM ?2026（同期出力）・?2027・?2031・?2048・?69、DECRQSS、XTGETTCAP（truecolor の対応など）、kitty keyboard、背景色 |
| helix | DA1、kitty keyboard |

- 記録したのは問い合わせの種類だけで、送ってきた順序は記録していない

### 目標の案（構想書 §7-1 に入れる候補）

Windows の値は「Windows の結果（2 回目）」を参照。

| 指標 | 案（macOS / Windows） | 根拠（vim、neovim。骨格） |
|---|---|---|
| バックエンドが起動していない状態から本文が見えるまで | 50 ms / 100 ms 以下 | macOS: vim 53〜55、neovim 57〜61、骨格 19。Windows: vim 72〜86、neovim 152〜195、骨格 58〜72 |
| 起動済みのバックエンドに接続して本文が見えるまで | 20 ms / 40 ms 以下 | 骨格: macOS 14、Windows 25〜40 |
| 1 万行の Rust ファイルのハイライトが付くまで | 100 ms / 150 ms 以下。本文はハイライトを待たずに先に出す | 解析 ＋ 問い合わせのコンパイル: macOS 53 ms、Windows 61 ms。helix は 200 / 355 ms |
| キー入力から描画まで | 中央値 2 ms 以下、p95 5 ms 以下。**ファイルの大きさに依らない**（Windows は ConPTY の遅れを除く） | macOS: vim 0.8、neovim 1.9。Windows: neovim 1.1。tree-sitter の 1 キーの処理は 0.55 / 1.03 ms |
| ページ送り | p95 10 ms 以下（Windows は ConPTY の遅れを除く） | macOS: vim 10.7、helix 4.3。Windows: helix 1.9、骨格 1.5 |
| アイドル時のメモリ | クライアント 5 / 10 MiB 以下、バックエンド 40 / 45 MiB 以下（Steel の 24 MiB を含む） | macOS: vim 35、neovim 28、helix 29〜44。Windows: vim 29、neovim 33、helix 20〜36（ワーキングセット） |

### 注意

- 時間には、疑似端末の受け渡しと、vt100 で画面を組み立てる時間が含まれる（どのエディタにも同じだけ掛かる。1 ms より十分小さい）
- 「ハイライトされた」は前景色が 3 種類以上になったことで判定しているので、ハイライトが部分的でも成り立つ
- 実際の端末（WezTerm など）での描画の時間は含まない

### 実装の中で直したこと（macOS）

- 条件がすでに成り立っていたときに「今の時刻」を返していたので、ハイライトの時刻が静止の時刻より後になることがあった。最後の出力の時刻を返すようにした
- syake 骨格の使い方は `syake-spike <FILE>` で、`client` というサブコマンドは無い（最初、`client` をファイル名として開かせてしまった）
- 切り分けで `--big` に相対パスを渡すと、エディタの作業フォルダ（`data/`）から見たパスになった。絶対パスを渡す
- 途中の試行で、syake 骨格のバックエンドが 1 つ残った（原因は分からなかった）。測定の最後に、このスパイクの `data` を開いているバックエンドを探して止めるようにした
- ts-bench の tree-sitter は C のビルドが要るので、feature（`ts-bench`、既定で有効）に分けた。macOS から Windows 向けの型検査は `--no-default-features` で行う

## Windows の結果（1 回目、2026-12-14、x86_64）

`results/2026-12-14-windows-x86_64-1.txt`、`results/2026-12-14-windows-x86_64-ts-bench.txt`。

**この回の vim、neovim、helix の値は使えない**:

- neovim: macOS 用の `.tools/nvim-macos-arm64/bin/nvim` を拾って起動できなかった（このフォルダは macOS と Windows で共有されていた）。`.tools` は OS ごとのものだけを見るように直した
- vim と helix: scoop の shim（`scoop\shims\vim.exe`、0.1 MiB）を起動していた。shim が本体を子のプロセスとして起動するので、起動の時間に shim の分が入り、メモリにも shim の 8.3 MiB が足されていた。`.shim` に書かれた本体を直接起動するように直した

### ts-bench（Windows）

| 処理 | macOS（M1 Max） | Windows |
|---|---|---|
| ハイライトの問い合わせのコンパイル | 29.4 ms | 19.2 ms |
| 全体の解析（1 万行） | 23.8 ms | 41.9 ms |
| ハイライトの問い合わせ（画面の分） | 0.063 ms | 0.122 ms |
| ハイライトの問い合わせ（全体） | 18.1 ms | 35.4 ms |
| 1 キー（再解析 ＋ 画面の分のハイライト） | 0.55 ms / p95 0.60 | **1.03 ms / p95 1.50** |

- Windows でも 1 キーの処理は 1 ms 前後に収まる。全体の解析と全体の問い合わせは macOS の約 2 倍かかる

### 1 回目で分かったこと（shim の影響を受けないもの）

- **syake 骨格**: 本文が見えるまで、バックエンド無しで 70〜79 ms、有りで 40 ms（macOS は 19 ms と 14 ms）。キー入力は 0.59 ms、ページ送りは 1.04 ms で、macOS とほぼ同じ。メモリはクライアント 7.4 MiB、バックエンド 8.0〜8.6 MiB（ワーキングセット。DLL の分を含む。client-backend スパイクの値と同じ程度）
- **時間が 15.6 ms の倍数にそろう**: vim のキー入力（15.5 ms）、ページ送りと末尾への移動の「静止」（15.5 ms、31.3 ms）など。Windows のタイマーの刻み（15.6 ms）と同じ。最初の出力は 0.6 ms で来ているのに、画面の書き換えが次の刻みまで遅れている。ConPTY がコンソールの画面を端末向けの出力に変換する間隔と思われる（確かめていない）。syake 骨格と helix のキー入力の描画はそろわなかったので、アプリの出力の仕方（コンソールの API か、VT の出力か）で変わる可能性がある
- **カーソル位置の問い合わせ（CSI 6 n）は、どのアプリでも記録された**。アプリではなく、ConPTY が起動時に送ってくるものと思われる
- **helix のキー入力は 1 万行で 82.5 ms**（69 行では 1.9 ms）。macOS（35.8 ms）より遅く、ファイル全体に比例する処理が Windows ではさらに重い（shim は起動のときにしか効かないので、この値は使える）

## Windows の結果（2 回目、2026-12-14、x86_64）

`results/2026-12-14-windows-x86_64-2.txt`。エディタはどれも scoop で入れたもので、本体を直接起動した: vim 9.2、neovim 0.13.0、helix 25.07.1。

### 起動（ミリ秒。10 回の中央値）

| | 最初の出力 | 本文が見えた | 静止 | メモリ |
|---|---|---|---|---|
| vim、small | 16 | 72 | 89 | 29.0 MiB |
| vim、big | 17 | 86 | 102 | 29.3 MiB |
| neovim、small | 19 | 195（137〜228） | 195 | 32.5 MiB（2 プロセス） |
| neovim、big | 17 | 152（118〜274） | 163 | 33.1 MiB（同） |
| helix、small | 18 | 212 | 212 | 19.8 MiB |
| helix、big | 19 | 355 | 366 | 36.0 MiB |
| syake 骨格、small、バックエンド無し | 16 | 58 | 58 | 15.4 MiB（クライアント 7.4 ＋ バックエンド 8.0） |
| syake 骨格、small、バックエンド有り | 15 | 25 | 25 | 15.4 MiB |
| syake 骨格、big、バックエンド無し | 21 | 72 | 72 | 15.7 MiB（7.4 ＋ 8.3） |
| syake 骨格、big、バックエンド有り | 22 | 40 | 40 | 16.0 MiB（7.4 ＋ 8.6） |

ハイライトの時刻は、どれも本文が見えた時刻とほぼ同じだった（vim の big だけ 86.7 ms）。

### 操作（big.rs。ミリ秒。中央値 / p95）

| | キー入力（small） | キー入力（big） | ページ送り | 末尾への移動 | 操作の後のメモリ |
|---|---|---|---|---|---|
| vim | 15.6 / 16.2 | 15.6 / 16.1 | 15.7 / 16.6 | 32.4 / 32.7 | 30.1 MiB |
| neovim | 1.00 / 1.30 | 1.12 / 1.69 | 15.8 / 16.4 | 15.8 / 16.0 | 34.4 MiB |
| helix | 2.01 / 2.43 | **80.9 / 87.1** | 1.66 / 1.90 | 15.7 / 15.8 | 40.4 MiB |
| syake 骨格 | 0.55 / 0.88 | 0.58 / 1.01 | 1.11 / 1.48 | 15.5 / 15.9 | 15.9 MiB |

### 分かったこと（Windows）

- **起動は macOS より遅い**。vim は 72〜86 ms（macOS 53〜55）、neovim は 152〜195 ms で回ごとのばらつきが大きい（118〜274）、helix は 212〜355 ms。骨格もバックエンド無しで 58〜72 ms（macOS 19）、有りで 25〜40 ms（同 14）。プロセスの起動と ConPTY の分が大きい
- **ConPTY による 15.6 ms の刻み**: 画面の書き換えの多くが 15.6 ms（または 31 ms）にそろった。最初の出力は 1 ms 以内に来ているので、エディタの処理ではなく、ConPTY が画面の変化を端末向けの出力にする間隔と思われる（確かめていない）。そろうかどうかはエディタと操作によって違った:
  - vim は、キー入力も含めてすべてそろった
  - neovim と骨格は、キー入力はそろわず（1 ms 前後）、ページ送り（neovim）や末尾への移動（どちらも）はそろった
  - helix のページ送り（1.7 ms）と骨格のページ送り（1.1 ms）はそろわなかった
  - 実際の端末（Windows Terminal、WezTerm）も ConPTY を通るので、**Windows では操作によって最大 16 ms ほど遅れることがある**。私たちの側では避けられない。どういう出力のときにそろうのかは、必要になったら調べる（構想書 §8 の候補）
- **helix のキー入力は 1 万行で 80.9 ms**（69 行では 2.0 ms）。macOS の 35.8 ms より遅い。ts-bench の全体の解析も Windows は約 2 倍（42 ms）で、比例している
- **メモリ**（ワーキングセット。DLL の分を含む）: vim 29〜30 MiB、neovim 33〜34 MiB、helix 20〜40 MiB。骨格はクライアント 7.4 MiB、バックエンド 8.0〜8.6 MiB（macOS の 2〜3 倍。client-backend スパイクと同じ傾向）
- **問い合わせ**: Windows の neovim は kitty keyboard の問い合わせだけを送った（macOS では DA1、DECRQM、XTGETTCAP など）。`TERM` が無いと、送る問い合わせが減るようだ。カーソル位置の問い合わせ（CSI 6 n）はどのアプリでも記録されたので、ConPTY が起動時に送ってくるものと思われる

