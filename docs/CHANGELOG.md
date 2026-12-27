# 変更履歴

syake の、使う人に関わる変更を版ごとにまとめています。新しいものが上です。書き方は [Keep a Changelog](https://keepachangelog.com/ja/1.1.0/) に、版の付け方は[セマンティック バージョニング](https://semver.org/lang/ja/)に合わせています。0.x の間は、設定やコマンドの名前が変わることがあります。

## [未公開]

## [0.6.0] - 2026-12-27

### 追加

- Scheme の式を、書いた所で評価できるようにしました。`M-x steel-interaction` で開く `*steel*` では、式の後ろで `C-j` を打つと、値が次の行に入ります。`.scm` のファイルでは、`C-x C-e` でカーソルの前の式を、`C-M-x` で外側の式を評価します。`M-x eval-region` と `M-x eval-buffer` もあります。
- `C-x` などを打った後に、続けて打てるキーの一覧を出せるようにしました（emacs の which-key に当たるものです）。既定では出しません。設定 `which_key.enabled` を `true` にすると、1 秒後に出ます。まとまりの名前は、拡張の `set-prefix-name!` で付けられます。
- 起動のオプションを加えました。`syake --no-init` は、`config.toml` と `init.scm` を読まずに始めます（プロジェクトの `.syake/` のものも読みません）。`syake --config-dir=フォルダ` は、設定と拡張をそのフォルダから読みます。どちらも、ふだんとは別のバックエンドを使うので、動いている syake には影響しません。止めるときは、同じオプションを付けて `syake --no-init kill` のようにします。`syake kill-all` なら、すべて止まります。
- Markdown と Org の、文の中の数式（`$x^2$` など）に色を付けるようにしました。
- Org のファイルで、`#+TODO:` の行に書いた語にも色を付けるようにしました。
- Org のファイルを、emacs の org-mode と同じキーで編集できるようにしました。`TAB` で見出しを畳み、`C-c C-t` で TODO を切り替え、`M-<up>` などで見出しやリストを動かします。チェックボックス、優先度、タグ、予定と締め切り、表のそろえにも対応しています。
- Org のファイルの見出しの `*` を、段ごとの記号（`◉`、`○`、`✸`、`✿`）で見せるようにしました（emacs の org-bullets に当たるものです）。ファイルの中身は変わりません。設定 `org.bullets` で、記号を変えられます。空にすると、`*` のまま出ます。
- Org のファイルのプレビュー（`M-x preview`、`M-x org-preview`）を加えました。`C-c C-o` で、ほかのファイルや見出しへのリンクも開けます。
- Org の予定の一覧（emacs の org-agenda に当たるもの）を加えました。`M-x org-agenda` で、1 週間の予定か TODO の一覧を出します。一覧の中で、TODO、優先度、予定の日、締め切りを変えられます。集めるファイルは、設定の `org.agenda_files` で決めます。
- 計算機を加えました（emacs の `M-x calc` に当たるものです）。`C-x * c` で開き、`1 RET 2 +` のように、数を積んで計算します。`'` で `2*(3+4)` のような式も打てます。関数、2 進や 16 進、分数での表示、桁の区切り、計算を戻すことができます。`C-x * q` では、式を 1 つ打って答えだけを見られます。数は分数のまま持つので、`0.1 + 0.2` は 0.3 になります。
- Common Lisp、Racket、Clojure、Less に色を付けるようにしました。括弧の編集、コメント、字下げも、その言語に合わせます。`#!` の行が `racket` のファイルは、Scheme ではなく Racket として開くようになりました。
- PHP の `/** … */` のコメントで、`@param` などのタグ、型、変数に色を付けるようにしました（PHPDoc）。
- syake に無い言語を、自分で足せるようにしました。tree-sitter の文法を `~/.config/syake/grammars/` に置き、`init.scm` に `(define-language zig "Zig" (extensions "zig") …)` と書きます。色付けのほか、コメント、字下げ、言語サーバーも決められます。
- 拡張の `set-language-server!` で、設定に項目の無い言語（Clojure など）にも、言語サーバーをつなげられるようにしました。
- 大きなファイルでは、色付けをやめるようにしました。設定 `syntax.max_file_mib`（既定は 5）より大きいファイルが対象です。色付けには、ファイルの 50 倍くらいのメモリーを使うためです。
- 文書のプレビューで、脚注の `[1]` から本文へ、本文の印から参照へ移れるようにしました（`RET` か `Ctrl` + クリック）。Markdown と Org では、元のファイルでも `C-c C-o` で移れます。
- AsciiDoc のプレビューで、`include::`（手元のファイル。`lines`、`tag`、`leveloffset`、`indent` も）、`ifdef::` などの条件、目次（`:toc:`、`toc::[]`）、表のセルの結合（`2+|`、`.3+|`）が使えるようになりました。
- LaTeX のプレビューが、次のものを扱えるようになりました。
  - `\newcommand`、`\def`、`\DeclareMathOperator` で定義したマクロ
  - 章や節、式、図、表、定理の番号と、`\ref`、`\eqref`、`\cref` などの参照（`\begin{document}` のある文書だけ）
  - 目次（`\tableofcontents`）、`\graphicspath`、表のセルの結合（`\multicolumn`、`\multirow`）
  - BibTeX の文献（`\bibliography`、`\addbibresource`）。`[1]` から文献へ移れます。元のファイルの `\cite` で `C-c C-o` を押すと、`.bib` のその項目を開きます
- 文書のプレビューのリンクを、端末に伝えるようにしました（OSC 8）。対応する端末では、リンクの上にマウスを置くと行き先が出て、`Shift` を押しながらのクリックで開けます（押すキーは端末によります）。設定の `display.hyperlinks` で止められます。
- 設定の一覧の中で値を変えられるようにしました（`M-x customize`）。変えた値は、コメントと並びを残したまま `config.toml` に書き込みます。拡張からも `settings-list` と `save-setting!` で使えます。
- モードラインに、git のブランチの名前が出るようになりました（`display.mode_line_branch`）。時刻も出せます（`display.mode_line_time = "%H:%M"`）。
- ウィンドウの上に、ヘッダーラインを出せるようにしました（拡張の `set-header-line!`、`set-buffer-header-line!`）。ファイルの場所を出す見本があります（`(header-line-preset! 'path)`）。
- Org の見出しで `S-<right>` と `S-<left>` を押すと、TODO の語が次、前のものに替わるようにしました。日付の上では日が動き、`S-<up>` と `S-<down>` では優先度が変わります。TODO の語は、設定の `org.todo_keywords` でも決められます（`["TODO IN-PROGRESS | DONE"]` など）。
- キーの割り当てに、`S-<right>` や `S-<f5>` のような、Shift を付けた矢印やファンクションキーを書けるようにしました。
- AsciiDoc のプレビューで、`format=csv`、`format=tsv`、`format=dsv` と `separator` を付けた表を出せるようにしました。これまでは、中身が出ませんでした。
- `init.scm` などの `.scm` のファイルと `*steel*` で、関数の名前の補完と説明が使えるようになりました。候補は、言語サーバーの補完と同じ小窓に、打っている間に出ます（`C-M-i` でも出せます）。`C-h .` でカーソルの所の関数の説明を、`C-h f`（`M-x describe-function`）で名前を選んで説明を読めます。自分で書いた関数では、定義のすぐ上のコメントが説明になります。
- Dockerfile、Vim script（`.vimrc` など）、差分（`.diff`、`.patch`）、ログ（`.log`）に色を付けるようにしました。Dockerfile の `RUN` の中は、シェルとして色が付きます。ログでは、日時、`ERROR` や `WARN`、例外、スタックトレースなどを見分けます。差分とログは、大きなファイルでも色が付きます。Markdown のコードブロックの中でも使えます。
- 足した言語の文法を、`M-x install-language-grammar` で入れられるようにしました（emacs の `treesit-install-language-grammar` に当たるものです）。`define-language` に `(source "https://…")` と書いておくと、git で取ってきて、C のコンパイラーで作り、`~/.config/syake/grammars/` に置きます。開いているファイルには、すぐに色が付きます。
- Markdown、AsciiDoc、LaTeX のファイルで、`C-c C-c p` を押すとプレビューが出るようにしました（`M-x preview` と同じです。キーは emacs の markdown-mode に合わせました）。

### 変更

- 文書のプレビューの表で、行の間にも罫線を引くようにしました。設定 `markdown.preview_table_rules` を `false` にすると、これまでどおり見出しの下だけになります。
- 文書の見出しを、段ごとに違う色で見せるようにしました。Markdown、AsciiDoc、LaTeX、Org のファイルと、プレビューで効きます。色は、テーマの `heading`（1 段目）と `heading_2` から `heading_6` で変えられます。
- 色付けのための解析に時間がかかるときは、裏で行うようにしました。大きなファイルで、書きかけの所があっても、キー入力が止まりません。縮めた JavaScript のような、とても長い行も速く描きます。
- 文書のプレビューで、ウィンドウより広い表は、長い語（URL など）をセルの中で折り返して、幅に収めるようにしました。
- 拡張のモードラインの関数を、要素やポイント、バッファの中身が変わったときだけ呼ぶようにしました。外の状態を読む関数では、変わったときに `force-mode-line-update!` を呼んでください。
- プレビューを出している文書を `C-x k` で閉じたとき、続けて、プレビューも閉じるかを尋ねるようにしました。`y` なら、プレビューのために分けたウィンドウごと閉じます。

### 修正

- マルチカーソルで打った後の undo の履歴（`C-x u`）で、変更のあらましが、打った文字の数だけ「行」と「か所」に数えられていたのを直しました。
- 拡張の `run-command` で動かしたコマンドがバッファを替えたとき、続きの処理が前のバッファで動いていたのを直しました。
- 拡張の `completing-read` で、`default` に書いた候補が、何も打たずに `RET` を押したときの答えになるように直しました。これまでは、いつも先頭の候補になっていました。
- Homebrew の zsh を更新した後、前から開いていた端末で syake を起動すると、`M-x shell` と `M-x vterm` の zsh で `function definition file not found` というエラーが並ぶことがあったのを直しました。

## [0.5.0] - 2026-12-26

### 追加

- Homebrew（`brew install ponkore/tap/syake`）と Scoop（`scoop install ponkore/syake`）でインストールできるようにしました。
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
- undo の履歴を木で残すようにしました。戻してから編集しても、戻す前の内容は消えません。`C-x u` で履歴の一覧を開き、時刻と変更のあらましを見ながら、どの時点にも移れます。開いたときの内容との差分も見られます。拡張からは `undo-states`、`undo-goto!` などで使えます。
- マルチカーソルを加えました。`M-n` と `M-p` で同じ語にカーソルを足し、`C-x m a` で同じ文字列のすべてに、`C-x m l` で選んだ行のそれぞれに置きます。入力、移動、削除、kill と yank などが、カーソルごとに動きます。`C-M-i` で出した補完の候補は、すべてのカーソルに入ります。`C-g` で 1 つに戻ります。拡張からは `add-cursor!` などで使えます。色は、テーマの `multiple_cursor` で変えられます。
- 括弧を組のまま組み替えるコマンドを加えました。`C-x j` の後の `s` と `b` で、項目を括弧に入れたり出したりします（`C-M-<right>` と `C-M-<left>` でも動きます）。`u` で括弧を外し、`r` で種類を替え、`w` で囲み、`x` で囲みごと中の 1 つに置き換えます。拡張からは `enclosing-pair`、`next-item` などで使えます。
- 消すときに括弧の対応を保つ設定 `editor.strict_pairs` と、対にする文字を足す設定 `editor.pairs`（`"「」"` など）を加えました。どちらも言語やモードごとに変えられます。
- マウスでできることを増やしました。ダブルクリックで語か括弧の中、トリプルクリックで行を選びます。中ボタンで貼り付け、右クリックでメニューを出します。`Alt` + クリックでカーソルを足し、`Ctrl` + クリックでリンクか定義を開きます。横のホイール、補完とミニバッファの候補のクリックも使えます。ウィンドウの端まで引くと、続けてスクロールします。検索の結果などの一覧では、ダブルクリックが `RET` と同じです。
- マウスの操作に、`<mouse-1>`、`<double-mouse-1>`、`<C-mouse-1>`、`<wheel-left>` などの名前で、コマンドを割り当てられるようにしました。右クリックのメニューの中身は、拡張の `set-context-menu!` で変えられます。
- 保存のときに行末の空白を消す設定 `files.trim_trailing_whitespace` を加えました。`.editorconfig` の `trim_trailing_whitespace` にも従います。`M-x delete-trailing-whitespace` もあります。
- 長い行を単語の切れ目で折り返す設定 `editor.word_wrap` と、切り替える `M-x toggle-word-wrap` を加えました。日本語では、行頭と行末の禁則にも従います。

### 変更

- `C-x u` は、undo ではなく、undo の履歴の一覧を開くようになりました。undo は `C-/` です。
- 文書のプレビューの `RET` は、リンクの上ではリンクを開くようになりました。いつも元の文書へ移るキーとして、`o` を加えました。
- Markdown のプレビューで、文章の中にそのまま書いた URL もリンクとして見せるようにしました。
- 参照や診断の一覧で、ファイルの見出しに色を付けました。
- `.editorconfig` の `tab_width` と `indent_size` を、タブを表示する幅にも使うようにしました。
- `.editorconfig` に `trim_trailing_whitespace = true` と書いてあるファイルは、保存のときに行末の空白を消すようになりました。

### 修正

- `C-M-f` などの S 式の移動で、Rust の `'('` や Scheme の `#\(` の括弧を数えないようにしました。続いている文字列（`"a""b"`）も、1 つずつ移動します。
- `C-SPC` で範囲を選んでいるときに `M-<` か `M->` を押すと、選択が解けていたのを直しました。バッファの端まで範囲が伸びます。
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

[未公開]: https://github.com/ponkore/syake-editor/compare/v0.6.0...main
[0.6.0]: https://github.com/ponkore/syake-editor/compare/v0.5.0...v0.6.0
[0.5.0]: https://github.com/ponkore/syake-editor/compare/v0.4.0...v0.5.0
[0.4.0]: https://github.com/ponkore/syake-editor/compare/v0.3.1...v0.4.0
[0.3.1]: https://github.com/ponkore/syake-editor/compare/v0.3.0...v0.3.1
[0.3.0]: https://github.com/ponkore/syake-editor/releases/tag/v0.3.0
