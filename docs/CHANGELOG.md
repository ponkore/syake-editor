# 変更履歴

syake の、使う人に関わる変更を版ごとにまとめています。新しいものが上です。書き方は [Keep a Changelog](https://keepachangelog.com/ja/1.1.0/) に、版の付け方は[セマンティック バージョニング](https://semver.org/lang/ja/)に合わせています。0.x の間は、設定やコマンドの名前が変わることがあります。

## [未公開]

### 追加

- Homebrew（`brew install ponkore/tap/syake`）と Scoop（`scoop install ponkore/syake`）でインストールできるようにしました。中身は 0.4.0 と同じです。
- コマンドの説明（`M-x`、`C-h k` など）、エコー領域などのメッセージ、設定の説明（`M-x describe-settings`）と `M-x find-config-file` が入れる雛形、同梱の拡張（カレンダー、ヘルプ、翻訳など）、`syake` コマンドの出力を、英語と日本語で切り替えられるようにしました。設定 `display.language` で決めます。既定の `"auto"` では、環境の言語が日本語なら日本語、ほかは英語になります。
- 訳を、設定のフォルダの `messages/ja.toml` で変えられるようにしました。拡張には、文を訳す `tr` と、いまの言語を返す `ui-language` を加えました。
- Org のファイル（`.org`）に色を付けるようにしました。`#+begin_src` のブロックには、その言語の色が付きます。
- プロジェクト全体の検索（`C-x p g`、`M-x project-search`）を加えました。`.gitignore` に書いたファイルを除いて探し、一致した所を `*search*` バッファに並べます。未保存の変更も探します。
- プロジェクト全体の置き換え（`C-x p r`、`M-x project-replace`、検索の結果での `r`）を加えました。変更前と変更後を並べて見せ、`SPC` で 1 つずつ確かめながらか、`C-c C-c` でまとめて置き換えます。置き換えない所は `d` で外せます。
- 検索と置き換えの一覧は、同梱の拡張 `syake/project-search` で作っています。表示とキーを変えられます。自分の一覧を作るための関数（`project-grep`、`grep-replace!`、`insert-styled!` など）と、操作を断るための `user-error` も加えました。
- `C-x s` で `!` と答えると、残りをすべて保存するようにしました。
- 変更を元に戻せるようにしました。ファイルの中では `C-x v n` で、カーソルの行か、選んだ範囲の変更を戻します。差分の画面（`C-x C-d`、`C-x v =`）では、`u` でその行の変更を、`@@` の行ならその下をすべて戻します。拡張から使う関数（`buffer-changes`、`change-revert!` など）も加えました。
- 差分で、変えた行の中の変わった語の背景を濃くするようにしました。差分の画面と、`C-c C-d` で重ねた差分の両方で効きます。設定 `diff.refine` で止められます。色は、テーマの `diff_added_word` と `diff_removed_word` で変えられます。
- 言語やモードごとに設定を変えられるようにしました。`config.toml` の `[mode.python.editor]` のような表か、プロファイルの条件の `mode` に書きます。変えられるのは、タブと字下げの幅、`M-q` の桁数、括弧の補完、行番号、補完の自動表示などです。`M-x describe-settings` に、いまのバッファで効いている値と、どこで決めたかが出ます。
- 字下げの幅を決める `editor.indent_width` と、タブで字下げする `editor.indent_tabs` を加えました。`.editorconfig` があれば、そちらを優先します。
- 拡張から、バッファの設定を読む `buffer-setting` と、そのバッファだけ変える `set-buffer-setting!` を加えました。`add-mode-hook!` には、言語の名前も書けます。
- 文書のプレビューで、リンクをたどって開けるようにしました。`TAB` と `S-TAB` でリンクへ移り、`RET` で開き、`w` で行き先をコピーします。Web ページは OS の既定のアプリで、手元のファイルと見出しは syake の中で開きます。元の文書では `C-c C-o` で、ほかのファイルでは `M-x browse-url-at-point` で開けます。開き方は、拡張の `set-browse-url-function!` で変えられます。
- 長い行を折り返さずに見せられるようにしました。`C-x x t`（`M-x toggle-truncate-lines`）で、いまのバッファだけ切り替えます。設定 `editor.truncate_lines` なら、いつも（`true`）か、左右に分けて幅が狭いウィンドウだけ（`"split"`）折り返しません。言語やモードごとにも変えられます。
- 折り返していないときに、`C-x <` と `C-x >` で横に送れるようにしました。CSV でも使えます。拡張からは `window-hscroll` と `set-window-hscroll!` で使えます。

### 変更

- 文書のプレビューの `RET` は、リンクの上ではリンクを開くようになりました。いつも元の文書へ移るキーとして、`o` を加えました。
- Markdown のプレビューで、文章の中にそのまま書いた URL もリンクとして見せるようにしました。
- 参照や診断の一覧で、ファイルの見出しに色を付けました。
- `.editorconfig` の `tab_width` と `indent_size` を、タブを表示する幅にも使うようにしました。

### 修正

- `M-x shell` を始めたときに、拡張のフック `comint-directory` が `comint-start` より先に呼ばれることがあったのを直しました。

## [0.4.0] - 2026-12-25

### 追加

- 拡張でモードを作る `define-mode` を加えました。対象のファイル、キー、コマンド、設定、説明を並べて書けます。ほかのモードに重ねる `define-minor-mode`、同梱の拡張のキーや設定を変える `use-mode`、設定を定める `define-options`、モードの引き継ぎ（`parent`）もあります。
- `C-h m`（`M-x describe-mode`）で、いまのバッファのモードの説明、設定、キーの一覧を見られます。
- 手引き「[モードの作り方](extend/modes.adoc)」を書きました。
- 設定 `editor.scroll_error_top_bottom` と `editor.next_screen_context_lines` を加えました。
- 拡張の関数 `abbreviate-file-name` を加えました。

### 変更

- `C-v` のページめくりが、最後のページを残して止まるようにしました（emacs と同じ）。これまでは、ほとんど空白の画面まで進みました。
- バッファの一覧（`C-x C-b`）のパスの区切りを、`display.path_separator` に合わせました。既定は `/` なので、Windows で `~\…` と出ていたパスは `~/…` になります。

### 修正

- Windows のバッファの一覧で、`C-x C-f` から開いたファイルのパスも、ホームのフォルダを `~` に縮めて出すようにしました。

## [0.3.1] - 2026-12-25

### 追加

- Linux の配布物（x86_64、arm64。glibc 2.28 以降）を加えました。
- 「[Scheme の関数一覧](extend/functions.adoc)」を書きました。

### 変更

- 括弧の自動補完が、`.txt` のように言語の決まっていないファイルでも効くようにしました（括弧だけです）。

### 修正

- 拡張の `find-file!` で、相対パスと `~` を使えるようにしました。これまでは、相対パスで開いたバッファからプログラムを起動できませんでした。

## [0.3.0] - 2026-12-24

最初に公開した版です。

### 追加

- `gh` を使わずに動くインストールのスクリプト（macOS と Windows）と、使い方の文書を加えました。

### 削除

- はてなブログへ投稿する拡張（`M-x htnblog`）を、同梱から外しました。

## 公開する前の版

書庫は公開していません。

### 0.2.0 - 2026-12-24

- **追加**: `C-x C-f` でフォルダに決めると、そのフォルダで yazi を出します。
- **変更**: 配布物のフォルダを整理しました。文法のライブラリは `grammars/` に、同梱の拡張、テーマ、アイコンの表は `runtime/` から `scheme/`、`themes/`、`icons.toml` に移しました。

### 0.1.1 - 2026-12-24

- **追加**: 配布物に、同梱の拡張、テーマ、アイコンの表と、設定の見本を入れました。設定のフォルダに写して直せます。

### 0.1.0 - 2026-12-23

最初の配布物です（macOS の arm64 と Windows の x64）。12 月 15 日に作り始めてから、ここまでに次のものを作りました。

| 時期 | 主なもの |
|---|---|
| 12 月 15〜16 日（Phase 1） | クライアントとバックエンドの骨格、文字コードに対応したファイルの読み書き、外部の変更への追従、自動保存と復元、emacs の基本的な編集、`M-x`、インクリメンタルサーチ、TOML の設定、tree-sitter による色付け |
| 12 月 17〜19 日（Phase 2） | 前に見たときからの差分、git の変更の印と履歴と blame、端末のペインへの文脈送り、`syake --wait`、yazi との連携、LSP（診断、補完、定義、説明、参照）、`M-%`、クリップボード、ウィンドウの分割 |
| 12 月 19〜21 日（Phase 3） | シェルのコマンド（`M-!`、`M-\|`、`M-&`）、MCP サーバー、`M-x shell`、Scheme による拡張、カレンダー、モードラインの作り替え、マウス、正規表現の検索と置き換え、`M-q`、括弧の自動補完と S 式の移動、多くの言語の色付け、LSP の続き（名前の変更、診断の一覧など） |
| 12 月 21〜22 日（Phase 4） | Markdown のプレビュー、AsciiDoc と LaTeX の色付け、キーボードマクロ、矩形編集、migemo、yazi のフローティング表示 |
| 12 月 22〜23 日（Phase 5） | プレビューの画像と mermaid の図、AsciiDoc と LaTeX のプレビュー、テーマの拡充、読み取り専用の範囲、Nerd Font のアイコン、キーの一覧（`C-h b`）、CSV と TSV の列揃え、翻訳、埋め込みの端末（`M-x vterm`） |

作業ごとの細かな記録は、[設計の記録の、以前の版の「改版履歴」](https://github.com/ponkore/syake-editor/blob/32db2a1/docs/concept-r4.md#13-改版履歴)にあります。

[未公開]: https://github.com/ponkore/syake-editor/compare/v0.4.0...main
[0.4.0]: https://github.com/ponkore/syake-editor/compare/v0.3.1...v0.4.0
[0.3.1]: https://github.com/ponkore/syake-editor/compare/v0.3.0...v0.3.1
[0.3.0]: https://github.com/ponkore/syake-editor/releases/tag/v0.3.0
