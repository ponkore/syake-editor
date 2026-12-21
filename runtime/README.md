# runtime（同梱のファイル）

エディタが実行時に使う、同梱のファイルを置く（構想書 `docs/concept-r4.md` §4-5 の「同梱の拡張」、§4-8）。いまは Steel の拡張だけで、この先テーマなども置く。

## scheme/（同梱の Steel の拡張）

| ファイル | モジュール | 中身 |
|---|---|---|
| `scheme/syake/calendar.scm` | `syake/calendar` | カレンダー（`M-x calendar`。§5-15） |
| `scheme/syake/mode-line.scm` | `syake/mode-line` | モードラインを作る道具と、見本の形（starship 風、絵文字。§5-16） |
| `scheme/syake/buffer-list.scm` | `syake/buffer-list` | バッファの一覧（`C-x C-b`。§5-18） |
| `scheme/syake/htnblog.scm` | `syake/htnblog` | はてなブログへの投稿（`M-x htnblog`。§5-19） |
| `scheme/syake/minibuffer.scm` | `syake/minibuffer` | ミニバッファの注記とキー（`M-x minibuffer-setup-keys`。§5-1） |
| `scheme/syake/shell.scm` | `syake/shell` | シェルのモードと履歴（`M-x shell-setup-keys`、`M-x shell-cd-here`。§5-6） |
| `scheme/syake/filer.scm` | `syake/filer` | ファイラー（`C-x d`）を端末のペインに出す形（§5-8） |

- 1 つのファイルが 1 つの Steel のモジュール。名前は `scheme/` からのパスで、拡張子を除く。同梱のものは `syake/` の下に置く
- バックエンドのビルド（`crates/syake-backend/build.rs`）が、ここの `.scm` をすべて実行ファイルに埋め込む。配布するときに、このフォルダを一緒に置く必要は無い。足したら、ビルドし直せば入る
- `;;;###autoload` を付けた `define-command!`（名前と説明は 1 行に書く）は、起動のときに名前だけを並べ、初めて呼ばれたときにモジュールを読む。ほかのコマンド、モード、フックは、読んだときに登録する
- `syake/filer` だけは、コマンドではなく `C-x d` の出し方を決めるので、**起動のたびに読む**（init.scm より先。init.scm の `(set-filer-launcher! …)` で上書きできる）
- モジュールの中では、provide したものだけが外から見える。init.scm から `(require "syake/calendar")` すると使える
- 組み込みの `steel/time` などは、モジュールの中では `(require-builtin steel/time)` が要る。ホスト API と、その上の prelude（`with-current-buffer`、`save-excursion`）は使える。init.scm で定義したものも見えるが、読む順によるので頼らない

### ビルドし直さずに直す

`<設定のフォルダ>/scheme/syake/calendar.scm` があれば、同梱のものの代わりに使い、保存すると読み直す（設定のフォルダは `~/.config/syake`、Windows は `%APPDATA%\syake`。`SYAKE_CONFIG_DIR` があればそこ）。リポジトリで作るときは、そのフォルダをリポジトリへのリンクにすると、保存するたびに試せる:

```sh
# macOS / Linux
mkdir -p ~/.config/syake/scheme && ln -s "$PWD/runtime/scheme/syake" ~/.config/syake/scheme/syake
```

```powershell
# Windows（ジャンクション）
New-Item -ItemType Directory -Force "$env:APPDATA\syake\scheme" | Out-Null
New-Item -ItemType Junction -Path "$env:APPDATA\syake\scheme\syake" -Target "$PWD\runtime\scheme\syake"
```

使い終わったらリンクを消す（残すと、ビルドした実行ファイルの同梱のものではなく、リンクの先を使い続ける）。

### テスト

`crates/syake-backend/src/editor/tests.rs` の「同梱の拡張」と「モードライン」の節（`cargo test -p syake-backend カレンダー`、`cargo test -p syake-backend モードライン`）。
