# スパイクの一覧

Phase 0（`docs/concept-r4.md` §9）の技術検証。どれも 2026-12-14 に、macOS（M1 Max）と Windows（x86_64）で行った。

- いまの作りは `docs/internals/` にまとめてある（入り口は `docs/internals/architecture.adoc`）。ここは、作り始める前の記録
- 判断に使った数値は `docs/concept-r4.md` の付録 A にまとめてある。詳細は各スパイクの README と `results/` にある
- 各 README の「concept-r3 §…」「構想書 §…」は r3 の節番号を指す。r4 も同じ番号を使っている
- 各スパイクは独立した Cargo プロジェクト。`cargo run --release` などの実行方法は各 README にある

## 一覧

| §9 | フォルダ | 確かめたこと | 結論 | r4 の節 | 結果（`results/`） |
|---|---|---|---|---|---|
| 1 | [`steel-embed/`](steel-embed/README.md) | Steel の組み込み。編集スレッドでの C-g による中断、`sync` なしで動くか、ジョブ番号による照合、ホスト API の書き心地、再読み込み | **Steel を採用**。C-g は 0.1 ms 以内、`sync` は不要。関数を再定義しても、コンパイル済みの呼び出し元には効かない | §4-3、§4-5、A-4 | macOS、Windows |
| 2 | [`comint-pty/`](comint-pty/README.md) | PTY（Windows は ConPTY）＋ libghostty-vt で comint 風のシェルを作れるか。OSC 133 による区切り、日本語、曖昧幅 | **成り立つ**。zsh / bash / pwsh / cmd / nyagos が動いた。確定した行を逐次バッファに写す仕組みが要る。nyagos のシェル統合と、pwsh の Ctrl-C の後の表示が残った | §5-6、§5-11 | macOS、Windows（再配布版の ConPTY、OS 同梱の ConPTY） |
| 3 | （無し） | libghostty-vt の各 OS 向けのビルドと CI | **一部確認**。macOS と Windows のリンクは確認済み。Linux / BSD と CI は後回し | §8 の C1 | — |
| 4 | [`term-adapter/`](term-adapter/README.md) | WezTerm / tmux / Rex を同じインターフェースで操作できるか（分割、送信、読み取り、送り先のペイン） | **扱える**。貼り付けの中のブラケットペーストのマーカーは送る側で取り除く。WezTerm の `get-text` は折り返しを復元できない。本体の `crates/syake-term` に移した（Phase 2 の手順 3） | §5-5、A-5 | macOS（tmux、WezTerm の mux サーバー、Rex）、Windows（WezTerm） |
| 5 | [`client-backend/`](client-backend/README.md) | クライアントとバックエンドの骨格。接続、描画の差分の転送、C-g の優先経路、版の確認、接続口の保護 | **問題なし**。キー入力の往復 0.1 ms 前後、C-g は 0.2 ms 以内。クライアントの fd やハンドルをバックエンドに引き継がせない。Windows はパイプの所有者を確かめる | §4-2、§4-3、§4-3-1、§7-2、A-1 | macOS、Windows（2 回） |
| 6 | [`editor-baseline/`](editor-baseline/README.md) | vim / neovim / helix と骨格の基準値（起動、キー入力、ページ送り、メモリ）。tree-sitter の処理時間（`ts-bench`） | **目標の案を決めた**。helix は tree-sitter の処理がファイル全体に比例して遅い。差分の再解析と画面の分の問い合わせなら 1 キー 1 ms 前後。Windows は ConPTY で 15.6 ms の刻みにそろうことがある | §7-1、A-6 | macOS、Windows（1 回目は道具の不具合で無効、2 回目が有効）、ts-bench（両 OS） |
| 7 | [`rope-compare/`](rope-compare/README.md) | ropey と crop の比較（編集、行の検索、クローン、UTF-16 との変換、API） | **crop を採用**、ropey は予備。Windows の標準ヒープでの遅さは mimalloc で解消 | §4-4、A-2 | macOS、Windows（それぞれ標準と mimalloc） |
| 7 | [`anchor-proto/`](anchor-proto/README.md) | 自作の Anchor の試作（変換規則、格納方法、版番号と編集ログ） | **設計どおりに作れる**。格納は SortedVec。LazyLog は一時停止が起きるので採らない | §4-4、A-3 | macOS、Windows |
| 8 | [`license-check/`](license-check/README.md) | cargo-deny と cargo-about の整備。libghostty-vt に入っている部品の特定 | **予定の依存はすべて許可の範囲**（例外は xxhash-rust の BSL-1.0 だけ）。表記の文書を生成できた | §4-7、§7-4、A-7 | macOS、Windows |

## 本体に移すもの

Phase 1 で、次のものをスパイクから本体に移す予定（`docs/concept-r4.md` §7-5、§10-1、§10-2）。

| もの | 移す元 |
|---|---|
| 骨格（接続、起動、版の確認、描画の差分、C-g）。**移した**（2026-12-15。`crates/`）。計測の `bench` は移していない | `client-backend/` |
| Anchor と編集ログ、そのテスト。**移した**（2026-12-15。`crates/syake-buffer`）。格納は SortedVec だけ。ベンチマークは移していない | `anchor-proto/` |
| `deny.toml`、`about.toml`、`about.hbs`（**移した**。2026-12-15）。表記の生成のスクリプトと手作業の部分（`third-party/`）はリリースの準備のときに移す | `license-check/` |
| 計測の道具（回帰の確認に使う）。**移した**（2026-12-16。`tools/bench/`）。本物の syake を測り、§7-1 の目標と比べる。`ts-bench` は移していない | `editor-baseline/` |
| VT と PTY（et-vt、et-pty）、シェル統合のスクリプト | `comint-pty/`（Phase 3） |

## その他

- `_bk/`: Windows で取った生の結果（ビルドのログを含む）。各スパイクの `results/` に反映済みなので、**git の管理外**にした。`results/` の先頭にある「元ファイル: spikes/…」は、ここにあったファイルを指す（rope-compare と anchor-proto の分は削除済み）
- ビルド成果物（`target/`）、ダウンロードした道具（`.tools/`）、`editor-baseline/data/` は、ルートの `.gitignore` で除外している
