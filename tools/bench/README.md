# syake-bench（計測の道具）

構想書 §7-1 の指標を測り、目標と比べる（§7-5。Phase 1 の手順 11）。道具は `spikes/editor-baseline/` から移した。測り方も同じで、疑似端末（120x40）の中でエディタを起動し、出力を vt100 クレートで画面に組み立てて、画面に出た時刻で測る。

CI では動かさない。節目（Phase の終わり、依存の更新）に、macOS と Windows で手で動かす。

## 測るもの

| 指標 | 中身 |
|---|---|
| 起動 | バックエンドが起動していない状態から、と起動済みの状態から。`small.rs`（69 行）と `big.rs`（9,989 行）。最初の出力、本文が見えた、ハイライトされた（3 色以上）、出力が止まった。各 10 回の中央値（その前に 1 回、捨てる回） |
| キー入力 | 1 行目の下に行を開いて `z` を 100 回。打ってから、最初の出力と、画面に出た時刻 |
| ページ送り | 先頭から `C-v` を 20 回 |
| 末尾への移動 | `M->` を 5 回 |
| メモリ | クライアントとバックエンドを分けて（macOS は RSS、Windows はワーキングセット）。バックエンドは、ハイライトあり、なし（`syntax.enabled = false`）、小さいファイルでも測る |

最後に「§7-1 の目標との比較」として、目標を満たしたかどうかを出す。バックエンドのメモリの目標には、Phase 3 で載せる Steel の 24 MiB を足して比べる。Windows のキー入力とページ送りは、ConPTY の刻みを除くため、最初の出力の時刻で比べる。

syake は、ふだんのバックエンドや設定と混ざらないように、一時フォルダの下に実行時・状態・設定のフォルダを作って動かす（環境変数 `SYAKE_RUNTIME_DIR`、`SYAKE_STATE_DIR`、`SYAKE_CONFIG_DIR`）。測るファイル（`data/`）には `.syake-project` を置き、そこをプロジェクトのルートにする。

## 実行方法

先にワークスペースのルートで `cargo build --release` する（`target/release/syake` と、隣の文法のライブラリを測る）。

### macOS

```sh
cargo build --release              # ルートで
cd tools/bench
cargo run --release                # → syake-bench-result-macos.txt（約 1 分）
cargo run --release -- --compare   # vim / neovim / helix も測る（約 3 分）
```

### Windows（PowerShell）

```powershell
cargo build --release              # ルートで
cd tools\bench
cargo run --release                # → syake-bench-result-windows.txt
cargo run --release -- --compare   # vim / neovim / helix も測る
```

- `--compare` で比べるエディタの探し方、起動の引数、注意（scoop の shim、helix の設定など）は `spikes/editor-baseline/README.md` と同じ
- `CARGO_TARGET_DIR` を設定していれば、syake はそのフォルダの `release` から探す。別の場所の syake は `--syake PATH` で渡す
- 測っている間は、ほかの重い処理（ビルド、Spotlight の索引づくり、仮想マシンなど）を止めておく。CPU が休んだ状態から始まる分の遅れが大きく、結果がぶれる（下の「結果」）

### オプション

| オプション | 中身 |
|---|---|
| `--runs N` | 起動を測る回数（既定は 10） |
| `--compare` | vim / neovim / helix も測る |
| `--only syake,vim,neovim,helix` | 測るエディタを絞る |
| `--syake PATH` など | 実行ファイルを指定する（`--vim`、`--nvim`、`--hx` も） |
| `--syake-config FILE` | syake の設定（config.toml）を差し替える（切り分け用） |
| `--skip-startup` | 起動の計測を飛ばす（操作とメモリだけ） |
| `--out FILE` | 結果の保存先 |

## 結果

`results/` に置く。

### 2026-12-16、macOS（M1 Max）

`results/2026-12-16-macos-m1max.txt`。手順 11 の対策（キー入力の後の再解析を描画の後に回す）を入れた後の値。

**測った条件がよくない**: 仮想マシンが動いていて、計測の前半には Spotlight の索引づくりも動いていた。同じ日に測り直した値は、2026-12-14 のスパイクの値より遅い（vim の起動 53 → 64 ms、骨格の起動済みのバックエンドへの接続 14 → 20 ms）。静かな状態で測り直したい。

| 指標 | 値 | 目標 | |
|---|---|---|---|
| バックエンドが起動していない状態から本文が見えるまで（big.rs） | 32 ms | 50 ms 以下 | 満たす |
| 起動済みのバックエンドに接続して本文が見えるまで（big.rs） | 26 ms | 20 ms 以下 | 満たさない（同じ日の骨格は 20 ms） |
| 1 万行の Rust ファイルのハイライトが付くまで | 73 ms | 100 ms 以下 | 満たす |
| キー入力（big.rs）の中央値 / p95 | 1.8 / 8.2 ms | 2 / 5 ms 以下 | 中央値は満たす。p95 は満たさない |
| キー入力（small.rs）の中央値 / p95 | 1.8 / 4.7 ms | 2 / 5 ms 以下 | 満たす |
| ページ送りの p95 | 3.2 ms | 10 ms 以下 | 満たす |
| クライアントのメモリ（RSS） | 6.5 MiB | 5 MiB 以下 | 満たさない |
| バックエンドのメモリ（RSS）＋ Steel の 24 MiB | 22.8 ＋ 24 ＝ 46.8 MiB | 40 MiB 以下 | 満たさない |

調べたことと、目標の見直しの案は、構想書 §7-1 の「Phase 1 の終わりの計測」にまとめた。

### Windows

まだ測っていない。

## 構成

| ファイル | 中身 |
|---|---|
| `src/main.rs` | 測定の手順と、結果のまとめ、目標との比較 |
| `src/term.rs` | 疑似端末の中でエディタを動かす。画面の組み立て、問い合わせへの応答、時刻の記録 |
| `src/editors.rs` | 測るエディタの定義（引数、キー操作）と、実行ファイルの見つけ方 |
| `src/files.rs` | 測定に使う Rust のファイル（スパイクと同じ内容） |
| `src/mem.rs` | プロセスのメモリ |

ワークスペースには入れていない（測定用の依存 portable-pty、vt100、sysinfo を、本体の `Cargo.lock` と `cargo deny` の対象に入れないため）。どれも MIT。
