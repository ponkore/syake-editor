# syake-editor

AI 時代にマッチした、ターミナルから呼び出せる軽量 emacs。

- 基準文書: [`docs/concept-r4.md`](docs/concept-r4.md)
- 調査メモ: [`docs/notes/`](docs/notes/)
- 技術検証（スパイク）: [`spikes/README.md`](spikes/README.md)
- ライセンス: MIT

状況: Phase 1（MVP）の準備中。ワークスペースの骨組みだけがあり、まだ動かない（`syake --help` と `syake --version` だけ動く）。

## 構成

| フォルダ | 内容 |
|---|---|
| `crates/syake` | 実行ファイル。サブコマンドの振り分け（§4-8） |
| `crates/syake-protocol` | クライアントとバックエンドのメッセージ、接続の最初の 8 バイト（§4-2） |
| `crates/syake-buffer` | Rope、Anchor、編集ログ、undo（§4-4、§4-4-1） |
| `crates/syake-backend` | プロジェクト単位で常駐するバックエンド |
| `crates/syake-client` | 薄いクライアント。`syake-buffer` と `syake-backend` には依存しない |
| `docs/` | 基準文書と調査メモ |
| `spikes/` | Phase 0 の技術検証。それぞれ独立した Cargo プロジェクトで、ワークスペースには入れていない |

## ビルドとテスト

```sh
cargo build
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt --all --check
```

ライセンスの検査（docs/concept-r4.md §7-4）。依存を加えたら必ず通す。

```sh
cargo install cargo-deny@0.22.3 --locked   # 初回だけ
cargo deny check
```

## macOS と Windows でフォルダを共有する場合

`target/` を両方の OS で使うと、ビルドの成果物が混ざって毎回作り直しになる。片方（または両方）で、ビルド先を OS ごとに分ける。共有フォルダの外（ローカルのディスク）に置くと、ビルドも速い。

```powershell
# Windows（PowerShell）。このプロジェクトで作業するセッションで設定する
$env:CARGO_TARGET_DIR = "$env:LOCALAPPDATA\cargo-target\syake-editor"
```

```sh
# macOS（zsh）
export CARGO_TARGET_DIR="$HOME/.cache/cargo-target/syake-editor"
```

`CARGO_TARGET_DIR` はすべての Cargo プロジェクトに効くので、シェルのプロファイルに無条件に書かない（他のプロジェクトも同じフォルダにビルドしてしまう）。このフォルダに入ったときだけ設定する仕組み（direnv など）を使うか、作業のたびに設定する。

改行はルートの `.gitattributes` で LF にそろえている。Windows の `core.autocrlf` は `false` のままでよい。
