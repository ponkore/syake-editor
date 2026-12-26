# 同梱の拡張、テーマ、アイコンと、その直し方

同梱のファイルは、Steel の拡張（`scheme/`）、テーマ（`themes/`）、アイコンの表（`icons.toml`）（構想書 `docs/concept-r4.md` §4-5 の「同梱の拡張」、§4-8）。

## インストールしたものを元に、自分用に直す

配布物にも、同梱のファイルと設定の見本（`config-sample.toml`）が入っている。入れた方法によって、次の場所にある。

| 入れた方法 | 同梱のファイル | 設定のフォルダ |
|---|---|---|
| Homebrew（macOS / Linux） | `$(brew --prefix syake)/libexec/` | `~/.config/syake/` |
| スクリプト（macOS / Linux） | `~/.local/share/syake/current/` | `~/.config/syake/` |
| Scoop（Windows） | `%USERPROFILE%\scoop\apps\syake\current\` | `%APPDATA%\syake\` |
| スクリプト（Windows） | `%LOCALAPPDATA%\Programs\syake\current\` | `%APPDATA%\syake\` |

**同梱のファイルを直しても、動作は変わらない**（syake は、実行ファイルに埋め込んだ同じ内容のものを使う）。直したいファイルだけを、設定のフォルダの同じ場所に写して直す。保存するとすぐに反映する。次は、スクリプトで入れたときの例。

```sh
# macOS / Linux
mkdir -p ~/.config/syake/scheme/syake
cp ~/.local/share/syake/current/scheme/syake/calendar.scm ~/.config/syake/scheme/syake/
```

```powershell
# Windows
New-Item -ItemType Directory -Force "$env:APPDATA\syake\scheme\syake" | Out-Null
Copy-Item "$env:LOCALAPPDATA\Programs\syake\current\scheme\syake\calendar.scm" "$env:APPDATA\syake\scheme\syake\"
```

- 写したものは、syake を新しくしてもそのまま使われる（同梱のものの改良は入らない）。更新で動かなくなったら、新しい同梱のものと見比べるか、写したものを消して同梱のものに戻す
- テーマ（`themes/`）、アイコン（`icons.toml`）、メッセージの訳（`messages/`）は、変えたい項目だけを書けば足りる（下の各節）

以下の説明に出てくる `docs/` と `crates/` は、リポジトリの中のパス（配布物には入っていない）。

## scheme/（同梱の Steel の拡張）

| ファイル | モジュール | 中身 |
|---|---|---|
| `scheme/syake/calendar.scm` | `syake/calendar` | カレンダー（`M-x calendar`。§5-15）。`define-mode` でモードを作る見本 |
| `scheme/syake/mode-line.scm` | `syake/mode-line` | モードラインを作る道具と、見本の形（starship 風、絵文字。§5-16） |
| `scheme/syake/buffer-list.scm` | `syake/buffer-list` | バッファの一覧（`C-x C-b`。§5-18） |
| `scheme/syake/project-search.scm` | `syake/project-search` | プロジェクト全体の検索と置き換え（`C-x p g`、`C-x p r`）の一覧。探すことと、ファイルの置き換えは Rust |
| `scheme/syake/changes.scm` | `syake/changes` | 変更の塊を元に戻す（`C-x v n` と、差分の画面の `u`。§5-7）。差分を作ることと、戻すことは Rust |
| `scheme/syake/browse-url.scm` | `syake/browse-url` | 文書のリンクをたどる、開く、写す（プレビューの `TAB` と `RET`、文書の `C-c C-o`。§5-9）。リンクを読むことと、手元のファイルを開くことは Rust |
| `scheme/syake/truncate.scm` | `syake/truncate` | 長い行を折り返すかの切り替え（`C-x x t`）と、横送り（`C-x <`、`C-x >`。§4-6）。描くことと、ポイントに合わせて横にずらすことは Rust |
| `scheme/syake/multiple-cursors.scm` | `syake/multiple-cursors` | マルチカーソルの足し方（`M-n`、`M-p`、`C-x m`。§5-1）。カーソルを持つことと、コマンドをカーソルごとに動かすことは Rust |
| `scheme/syake/structural-edit.scm` | `syake/structural-edit` | 括弧の構造編集（`C-x j`。§5-1）。括弧と引用符の対応を読むことと、釣り合いを保つ編集（`editor.strict_pairs`）は Rust |
| `scheme/syake/mouse.scm` | `syake/mouse` | 右クリックのメニューと、`Ctrl` / `Alt` を付けたクリック（§5-17）。押した所の計算、語や行の選択、メニューの描画は Rust |
| `scheme/syake/customize.scm` | `syake/customize` | 設定の一覧（`M-x customize`。§4-6）。値の確かめ方と、設定のファイルの書き換えは Rust |
| `scheme/syake/undo-tree.scm` | `syake/undo-tree` | undo の履歴の一覧（`C-x u`。§4-4-1）。履歴を持つことと、時点の間を移ることは Rust |
| `scheme/syake/interaction.scm` | `syake/interaction` | Scheme の式を、書いた所で評価する（`M-x steel-interaction`、`C-x C-e`、`C-M-x`。§4-5） |
| `scheme/syake/minibuffer.scm` | `syake/minibuffer` | ミニバッファの注記とキー（`M-x minibuffer-setup-keys`。§5-1） |
| `scheme/syake/shell.scm` | `syake/shell` | シェルに重ねるモードと履歴（`M-x shell-mode`、`M-x shell-setup-keys`、`M-x shell-cd-here`。§5-6） |
| `scheme/syake/vterm.scm` | `syake/vterm` | 埋め込みの端末を開くコマンド（`M-x vterm`、`vterm-other-window`、`vterm-project`、`vterm-run`）と、init.scm から使う `vterm-app`（§5-23） |
| `scheme/syake/filer.scm` | `syake/filer` | ファイラー（`C-x d`）を端末のペインに出す形（§5-8） |
| `scheme/syake/keyhelp.scm` | `syake/keyhelp` | キーバインドの一覧（`C-h b`、`M-x describe-bindings`。§5-21） |
| `scheme/syake/help.scm` | `syake/help` | モードの説明（`C-h m`、`M-x describe-mode`。§5-21） |
| `scheme/syake/csv.scm` | `syake/csv` | CSV / TSV のコマンド（`TAB`、`M-x csv-align-mode`、`M-x csv-set-separator`。§5-22） |
| `scheme/syake/ai.scm` | `syake/ai` | AI プロバイダの層（足し方はファイルの先頭。§5-12） |
| `scheme/syake/calc.scm` | `syake/calc` | 計算機（`C-x * c`、`C-x * q`。§5-25）。式を読むことと計算は Rust |
| `scheme/syake/org.scm` | `syake/org` | Org の見出し、リスト、TODO、日付、表の編集（§5-24）。文書を読むことと、行を隠すことは Rust |
| `scheme/syake/org-agenda.scm` | `syake/org-agenda` | Org の予定の一覧（`M-x org-agenda`。§5-24）。ファイルを読んで予定を集めることは Rust |
| `scheme/syake/plamo.scm` | `syake/plamo` | 手元の llama-server で動かす PLaMo 3 Translate（§5-12） |
| `scheme/syake/deepl.scm` | `syake/deepl` | DeepL の API（§5-12） |
| `scheme/syake/translate.scm` | `syake/translate` | 翻訳（`C-c T` のキー。§5-12） |
| `scheme/syake/theme.scm` | `syake/theme` | テーマを選ぶ、作る（`M-x load-theme`、`M-x edit-theme`。§5-13） |

- 1 つのファイルが 1 つの Steel のモジュール。名前は `scheme/` からのパスで、拡張子を除く。同梱のものは `syake/` の下に置く
- バックエンドのビルド（`crates/syake-backend/build.rs`）が、ここの `.scm` をすべて実行ファイルに埋め込む。配布物に入れるのは、直すときの元にするため。足したら、ビルドし直せば入る
- `;;;###autoload` を付けた `define-command!`（名前と説明は 1 行に書く）は、起動のときに名前だけを並べ、初めて呼ばれたときにモジュールを読む。`define-minor-mode` にも付けられる（名前と表示名のすぐ後に `(doc "…")` を書く）。ほかのコマンド、モード、フックは、読んだときに登録する
- キーや設定を少し変えるだけなら、ファイルを直さずに、init.scm に `(use-mode calendar-mode (keys ("t" calendar-goto-today)))` のように書く（`docs/extend/functions.adoc` の「あるモードを調整する」）。拡張を読む前に書いてよい
- 一覧や結果を見せるモードは、`(parent special-mode)` で `q` などのキーと読み取り専用を引き継ぐ。設定は、モードなら `option`、モードの無い拡張なら `define-options` で作る。作り方の手引きは `docs/extend/modes.adoc`
- `syake/filer` だけは、コマンドではなく `C-x d` の出し方を決めるので、**起動のたびに読む**（init.scm より先。init.scm の `(set-filer-launcher! …)` で上書きできる）
- モジュールの中では、provide したものだけが外から見える。init.scm から `(require "syake/calendar")` すると使える
- 組み込みの `steel/time` などは、モジュールの中では `(require-builtin steel/time)` が要る。ホスト API と、その上の prelude（`with-current-buffer`、`save-excursion`）は使える。init.scm で定義したものも見えるが、読む順によるので頼らない

### ビルドし直さずに直す

`<設定のフォルダ>/scheme/syake/calendar.scm` があれば、同梱のものの代わりに使い、保存すると読み直す（設定のフォルダは `~/.config/syake`、Windows は `%APPDATA%\syake`。`SYAKE_CONFIG_DIR` があればそこ）。リポジトリで作るときは、そのフォルダをリポジトリへのリンクにすると、保存するたびに試せる:

```sh
# macOS / Linux
mkdir -p ~/.config/syake/scheme && ln -s "$PWD/scheme/syake" ~/.config/syake/scheme/syake
```

```powershell
# Windows（ジャンクション）
New-Item -ItemType Directory -Force "$env:APPDATA\syake\scheme" | Out-Null
New-Item -ItemType Junction -Path "$env:APPDATA\syake\scheme\syake" -Target "$PWD\scheme\syake"
```

使い終わったらリンクを消す（残すと、ビルドした実行ファイルの同梱のものではなく、リンクの先を使い続ける）。

### テスト

`crates/syake-backend/src/editor/tests.rs` の「同梱の拡張」と「モードライン」の節（`cargo test -p syake-backend カレンダー`、`cargo test -p syake-backend モードライン`）。

## themes/（同梱のテーマ）

`themes/<名前>.toml` が、設定の `colors.theme` と `M-x load-theme` で選べるテーマになる（§5-13 の「作った内容（テーマの拡充）」）。`default` だけはファイルが無い（端末の 16 色だけの、Rust の既定の色）。

| ファイル | 中身 |
|---|---|
| `dark.toml` / `light.toml` | 暗い背景と明るい背景の端末に合わせた色（背景は端末のまま） |
| `solarized-dark.toml` / `solarized-light.toml` | Solarized（背景も塗る） |
| `gruvbox-dark.toml` / `gruvbox-light.toml` | gruvbox（背景も塗る） |
| `nord.toml` | Nord（背景も塗る） |
| `dracula.toml` | Dracula（背景も塗る） |

- バックエンドのビルドが、ここの `.toml` をすべて実行ファイルに埋め込む。足したら、ビルドし直せば入る
- `<設定のフォルダ>/themes/<名前>.toml` があれば、同じ名前の同梱のものの代わりに使い、保存するとすぐに反映する。`inherits = "<同じ名前>"` と書けば、同梱のものを受け継いで一部だけ変えられる。`M-x edit-theme` でひな形を作れる（すべての項目を、受け継ぐ色でコメントにして並べる）

## icons.toml（ファイルの種類ごとのアイコン）

設定の `display.nerd_font_available` が true の端末で出す、Nerd Font のアイコンと色の表（§5-20）。実行ファイルに埋め込む。`<設定のフォルダ>/icons.toml` に変えたい項目だけを同じ形で書くと、この表に重なる（保存するとすぐに反映する）。

## messages/（画面のメッセージの訳）

原文は英語で、syake の中にある。`messages/ja.toml` が日本語の訳。`<設定のフォルダ>/messages/ja.toml` に、変えたい行だけを同じ形で書くと、この訳に重なる（保存するとすぐに反映する）。英語の文を変えたいときは、同じように `messages/en.toml` に書く。

```toml
[commands]                       # 組み込みのコマンドの説明。左はコマンドの名前
kill-line = "行の残りを切り取る"

[text]                           # ほかの文。左は英語の原文
"Close the calendar" = "カレンダーをしまう"
```
