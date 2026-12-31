# syake-editor

**syake is a lightweight, Emacs-like text editor for the terminal**, written in Rust and extensible in Steel (Scheme). It is designed to sit next to a coding agent such as Claude Code: review what the agent changed, fix it by hand, and send files and line ranges back to it. The user interface is in English and Japanese; the documentation is currently in Japanese only.

---

syake は、ターミナルで動く、軽い emacs 風のテキストエディタです。

Claude Code などのエージェントを隣のペインで動かしながら、**変更を確かめて、少し直して、指示を送り返す**。そうした使い方に向けて作っています。チャットやファイル管理は抱え込まず、端末やほかの道具に任せます。

[![左のペインで syake が README.md の変更を差分で見せ、右のペインで Claude Code が同じファイルを編集している](docs/images/syake-and-agent.png)](docs/images/syake-and-agent.png)

*左が syake、右が Claude Code です。エージェントが変えた所を、`C-x C-d` の差分で確かめています。*

> [!NOTE]
> まだ若いソフトウェアです（0.x）。設定やコマンドの名前は、版が上がると変わることがあります。

## 特徴

- **すぐ開きます。** 1 万行の Rust のファイルでも、約 20 ミリ秒で本文が見えます（M1 Max の macOS で計測）。プロジェクトごとにバックエンドが常駐し、エディタを閉じても、開いていたファイルはそのまま残ります。
- **emacs の指使いで使えます。** 移動、kill と yank、`M-x`、インクリメンタルサーチ、矩形編集、キーボードマクロなど、キーは emacs の標準に合わせています。プロジェクト全体の検索と置き換え、マルチカーソル、undo の履歴の一覧も使えます。
- **エージェントと連携します。** 前に見たときからの変更を差分で確かめ（`C-x C-d`）、選んだ行を `@path#L10-20` の形でエージェントに送れます（`C-c C-a`）。MCP サーバーとして、エディタの状態をエージェントに見せることもできます。
- **コードを読む機能がそろっています。** LSP（診断、補完、定義への移動、名前の変更）、約 30 の言語の色付け（tree-sitter）、git の変更の印と blame があります。
- **端末の中で文書を読めます。** Markdown、AsciiDoc、LaTeX、Org のプレビューを隣に出せます。mermaid の図も描きます。
- **日本語をきちんと扱います。** Shift_JIS や EUC-JP のファイルを元の文字コードのまま保存し、段落の詰め直しでは禁則処理をします。
- **Scheme で拡張できます。** コマンド、キー、フック、モードラインを `init.scm` に書き、保存するとすぐに反映されます。ただし、emacs のように内部まで作り替えられるわけではありません（[いまの制限](#いまの制限)）。

すべての機能は[機能の一覧](docs/guide/features.adoc)にあります。

## インストール

| OS | CPU | 配布物 |
|---|---|---|
| macOS | Apple Silicon（arm64） | あります |
| Windows | x64 | あります |
| Linux | x86_64、arm64 | あります（glibc 2.28 以降。Alpine などの musl では動きません） |

### Homebrew（macOS、Linux）

```sh
brew install ponkore/tap/syake
```

### Scoop（Windows）

```powershell
scoop bucket add ponkore https://github.com/ponkore/scoop-bucket
scoop install ponkore/syake
```

### スクリプトで入れる

Homebrew や Scoop を使っていなければ、次のスクリプトで入れられます。両方で入れると、`PATH` で先にあるほうが動くので、どちらか一方にしてください。

macOS と Linux では、次を実行します。

```sh
curl -fsSL https://raw.githubusercontent.com/ponkore/syake-editor/main/scripts/install.sh | sh
```

`~/.local/share/syake/` に展開し、`~/.local/bin/syake` からリンクを張ります。`~/.local/bin` が `PATH` に入っていなければ、シェルの設定で加えてください。

Windows では、PowerShell で次を実行します。

```powershell
irm https://raw.githubusercontent.com/ponkore/syake-editor/main/scripts/install.ps1 | iex
```

`%LOCALAPPDATA%\Programs\syake\` に展開します。続けて、Windows の設定（環境変数）で、ユーザーの `Path` に `%LOCALAPPDATA%\Programs\syake\current` を加え、端末を開き直してください。

### yazi も入れておく（おすすめ）

syake には、emacs の dired に当たる機能がありません。フォルダの中を見て回ったり、ファイルをコピー、改名、削除したりするのは、ファイラーの [yazi](https://github.com/sxyazi/yazi) に任せています。無くても編集はできますが、`C-x d` などが使えないので、できるだけ一緒に入れてください。

```sh
brew install yazi            # macOS（Linux は、下の yazi の説明をご覧ください）
```

```powershell
winget install sxyazi.yazi   # Windows（scoop install yazi でも入ります）
```

ほかのインストール方法や、一緒に入れておくとよいものは、[yazi の説明](https://yazi-rs.github.io/docs/installation)をご覧ください。

### 確認、更新、削除

- **確認**: `syake --version` で版が出れば使えます。
- **更新**: `syake kill-all` でバックエンドを止めてから、入れた方法に合わせて次を実行します。先に保存しておくと安心です。保存していない変更があれば、次にそのファイルを開いたときに、復元するかどうかを尋ねます。
  - Homebrew: `brew update && brew upgrade syake`
  - Scoop: `scoop update` に続けて `scoop update syake`
  - スクリプト: インストールと同じコマンド
- **削除**: `syake kill-all` の後で、`brew uninstall syake` か `scoop uninstall syake` を実行します。スクリプトで入れたときは、上のフォルダと、リンク（Windows は `Path` の項目）を消します。

新しい版が Homebrew と Scoop に届くまでには、公開から 1 日ほどかかることがあります。

スクリプトは [GitHub Releases](https://github.com/ponkore/syake-editor/releases) から書庫を取り、SHA256 を確かめてから置きます。実行ファイルには署名をしていないので、ブラウザで書庫を取って展開すると、OS が警告を出すことがあります。

## 最初の 5 分

```sh
syake README.md
```

`C-x` は「Ctrl を押しながら x」、`M-x` は「Alt（Option）を押しながら x」を表します。Alt が端末に届かないときは、`ESC` を押して離してから `x` を押しても同じです。

| したいこと | キー |
|---|---|
| **困ったら、とにかく取り消す** | `C-g` |
| 保存する | `C-x C-s` |
| 終了する | `C-x C-c` |
| 元に戻す | `C-/` |
| ファイルを開く | `C-x C-f` |
| 最近使ったファイルを開く | `C-x C-r` |
| フォルダを見て回って、ファイルを選ぶ（yazi） | `C-x d` |
| 開いているファイルを切り替える | `C-x b` |
| 検索する（続けて押すと次へ） | `C-s` |
| 範囲を選び始める / コピー / 切り取り / 貼り付け | `C-SPC` / `M-w` / `C-w` / `C-y` |
| 名前でコマンドを探して実行する | `M-x` |
| キーの一覧を見る / あるキーの働きを調べる | `C-h b` / `C-h k` |

> [!IMPORTANT]
> `C-x C-c` は、保存していない変更があっても、尋ねずに終了します。変更はバックエンドに残っていて、同じプロジェクトで `syake` を開き直すと続きから編集できます。ディスクに書くのは `C-x C-s` を押したときです。

### エージェントと使う

WezTerm、tmux、Rex の中で、隣のペインに Claude Code などを動かしておきます。

1. エージェントがファイルを変えると、開いているバッファにも反映されます。
2. `C-x C-d` で、前に確かめたときからの変更を差分で見ます。
3. 直してほしい行を選んで `C-c C-a` を押すと、エージェントの入力欄に `@src/main.rs#L10-20` のような参照が入り、そのペインに移ります。続けて指示を書けます。

次の設定もできます。

```sh
# エージェントに、開いているファイル、選択範囲、診断を見せる（MCP）
claude mcp add syake -- syake mcp

# git のコミットメッセージや、Claude Code の Ctrl-G で syake を使う（終えるときは C-x #）
export EDITOR="syake --edit"
```

## 設定する

`M-x find-config-file` で設定ファイル（TOML）が開きます。すべての設定が、説明と既定値の付いたコメントで入っているので、変えたい行のコメントを外して保存してください。すぐに反映されます。

```toml
[colors]
theme = "nord"      # M-x load-theme で、見ながら選べます

[keys]
"C-z" = "undo"
```

- 置き場所、端末や OS ごとの設定: [設定](docs/guide/configuration.adoc)
- `init.scm` での拡張: [Scheme で拡張する](docs/extend/init-scm.adoc)
- 同梱の拡張、テーマ、アイコンを自分用に直す: [CUSTOMIZE.md](CUSTOMIZE.md)

## 対応する端末

ふだん使って確かめているのは、macOS と Windows の **WezTerm** と **Rex** です。**tmux** は macOS で確かめています。ほかの端末でも編集はできますが、次のものは端末によります。

| 機能 | 使える端末 |
|---|---|
| ペインとの連携（`C-c C-a` など） | WezTerm、tmux、Rex |
| プレビューの中の画像 | WezTerm、Rex、kitty |

次の機能は、外部のプログラムがあると使えます。無くても、ほかの機能は動きます。

| 機能 | 必要なもの |
|---|---|
| LSP | 言語ごとのサーバー（rust-analyzer、ruff、intelephense など）。`PATH` にあれば自動で起動します |
| ファイラー（`C-x d`、`C-x C-f` でフォルダを選んだとき） | [yazi](https://github.com/sxyazi/yazi)（dired の代わりです。[入れておくのがおすすめです](#yazi-も入れておくおすすめ)） |
| Linux でのクリップボード | wl-copy と wl-paste（Wayland）、または xclip（X11） |
| ローマ字での日本語の検索 | cmigemo |
| 翻訳（`C-c T`） | llama-server と PLaMo 3 Translate のモデル、または DeepL の API キー |

## いまの制限

- 文書は日本語だけです。画面のメッセージは、日本語と英語を切り替えられます。
- Intel の Mac の配布物はありません。[ソースからビルド](docs/internals/building.adoc)してください。
- emacs lisp は動きません。拡張は Scheme（Steel）で書きます。
- Scheme でできるのは、用意された関数を使ってコマンドやフックなどを足すことです。エディタの本体は Rust で書いてあり、emacs のように、動いている内部の関数や変数を書き換えることはできません。関数を定義し直しても、前からある関数の中では、前のものが使われます（[emacs とのちがい](docs/extend/init-scm.adoc#emacs-differences)）。
- dired はありません。代わりに yazi を使います。
- git は見るだけです。コミットなどの操作は、git のコマンドやほかの道具で行ってください。

## 文書

- [文書の入り口](docs/index.adoc): 使い方、拡張、内部の作り
- [変更履歴](docs/CHANGELOG.md)
- [ソースからビルドする](docs/internals/building.adoc)
- [全体のしくみ](docs/internals/architecture.adoc): 内部の作りの入り口
- [設計の記録](docs/concept-r4.md): 決めたことと、その理由や計測の結果（長い作業記録です）

## ライセンス

[MIT](LICENSE) です。含まれている第三者のソフトウェアのライセンスは [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md) にあります。
