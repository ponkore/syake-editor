# syake-editor

AI 時代にマッチした、ターミナルから呼び出せる軽量 emacs。

- 基準文書: [`docs/concept-r4.md`](docs/concept-r4.md)
- 調査メモ: [`docs/notes/`](docs/notes/)
- 技術検証（スパイク）: [`spikes/README.md`](spikes/README.md)
- ライセンス: MIT

## 状況

### 進み具合

- Phase 1（MVP）: 手順 11（計測と見直し）まで済んだ（手順は `docs/concept-r4.md` §10-1）
- Phase 2（LSP、git、差分、エージェントとの連携など）: 2026-12-19 に締めた（§10-3）
- Phase 3（シェルのコマンド、MCP、comint、Steel の拡張）: 2026-12-21 に締めた（§10-5）
- §7-1 の目標: macOS、Windows、Linux（Docker の VM。参考）で満たした（Windows のハイライトの目標は 160 ms にずらした）
- Phase 4: AsciiDoc と LaTeX のハイライト、Markdown のプレビュー、編集の機能（キーボードマクロ、矩形編集、`C-M-v`、検索の一致の数、migemo）を作った（2026-12-22）。AI プロバイダと翻訳、テーマの拡充などは Phase 5 に回した（§10-6）。2026-12-22 に締めた
- Phase 5: Markdown のプレビューの画像と mermaid の図から始めた（§10-7）。mermaid の図を罫線の文字で描くこと、Rex、kitty、WezTerm で図と画像を画像で出すこと、AsciiDoc と LaTeX のプレビュー、バッファの一部を読み取り専用にすること、テーマの拡充、CSV / TSV の列揃え、AI プロバイダと翻訳、埋め込みの端末（`M-x vterm`）を作った。2026-12-23 に締めた
- Phase 6（いま）: 配布の書庫、インストールのスクリプト、Release（macOS の arm64 と Windows の x64）を作った。いまはリポジトリの公開の準備をしている（§10-8）

### できること

キーバインドは emacs の標準に合わせている（一覧は `docs/concept-r4.md` §5-2。`C-h k` でキーのコマンドを、`C-h b` でいまのバッファのキーの一覧を見られる）。

- **編集**
  - emacs の基本的な編集（移動、kill と yank、マーク、数引数、undo / redo）、複数のバッファ
  - OS のクリップボードとの連携（kill したら書き、`C-y` で読む。OSC 52 で端末にも書く）
  - 段落の詰め直し（`M-q`。日本語の禁則も）
  - キーボードマクロ（`C-x (` / `C-x )` / `C-x e`、続けて `e`）。カウンタ（`C-x C-k C-i` など）、リング（`C-x C-k C-n` / `C-p`）、`C-x C-k e` で直すこと、`C-x C-k n` で名前を付けてコマンドにすることもでき、Steel から `execute-kbd-macro` で動かせる
  - 矩形編集（`C-x SPC` で矩形を選んで色を付け、`C-w` / `M-w` / `C-t` などで矩形に効かせる。`C-x r k` / `C-x r y` / `C-x r t` / `C-x r o` / `C-x r c` / `C-x r N` など。Steel で書いた同梱の拡張で、自分の矩形のコマンドも作れる）
  - 言語の決まったファイルでは、`RET` で次の行を、`TAB` で今の行を字下げし、ポイントの括弧と対になる括弧に色を付ける
  - 括弧の自動補完: 開き括弧や引用符を打つと対の閉じ括弧を入れる（閉じ括弧を打てば飛び越え、空の対の `DEL` は両方を消し、リージョンがあれば囲み、対の中の `RET` は間に行を開く。設定の `editor.smartparens`）
  - S 式: `C-M-f` / `C-M-b` などで移動し、`C-M-k` で kill、`C-M-SPC` でリージョンに、`C-M-t` で入れ替える。カーソルの下が括弧のときに `%` を打つと、対になる括弧へ飛ぶ（vim の `%`。設定の `editor.percent_match`）
- **ミニバッファと検索**
  - ミニバッファ（`C-x C-f`、`C-x b`、`M-x` など）。vertico ＋ orderless 風の completion 付き。`M-p` / `M-n` の入力の履歴は、種類ごとにファイルに残る。Scheme から、候補の注記、そのミニバッファだけのキー、フックを足せる
  - インクリメンタルサーチ（`C-s` / `C-r`。正規表現は `C-M-s` / `C-M-r`）。プロンプトに一致の数（`3/10`）を出す。migemo（`search.migemo`、検索の中の `M-m`、`M-x isearch-forward-migemo`。外部の cmigemo を使う）で、ローマ字で日本語も探せる
  - 尋ねながらの置き換え（`M-%`。正規表現は `C-M-%`）
- **ウィンドウとマウス**
  - ウィンドウの分割（`C-x 2` / `C-x 3` / `C-x o` / `C-x 0` / `C-x 1`）。大きさは `C-x ^` / `C-x }` / `C-x {` / `C-x +`、ほかのウィンドウで開くのは `C-x 4 f` / `C-x 4 b`、ほかのウィンドウのスクロールは `C-M-v` / `M-<prior>`
  - モードライン。init.scm で作り直せる（starship 風、絵文字の見本付き。プロジェクトの名前も出す）
  - マウス（押してポイントを置く、引いてリージョン、モードラインを引いてウィンドウの大きさを変える、ホイール。端末の文字の選択は Shift を押しながら）
- **ファイル**
  - 文字コード（UTF-8、UTF-16、Shift_JIS、EUC-JP、ISO-2022-JP など）、改行コード、BOM は元のまま保存する。判定を誤ったときは `C-x RET r` で文字コードを指定して読み直せる
  - 未保存の変更は自動保存し、バックエンドが落ちても、ファイルを開き直せば復元できる
  - 外部でファイルが変わったら読み直す。未保存の変更があれば 3-way マージし、衝突すればマージせずに知らせる。`M-x resolve-external-conflict` で、衝突した所に印を入れてマージするか、バッファかディスクのどちらかにするかを選べる
  - `C-x d` で yazi を出して、選んだファイルを開ける（tmux はフローティングのポップアップ、Rex はフローティングのレイヤー、WezTerm は上のペイン。終わったら syake のペインにフォーカスを戻す。yazi の中でも syake の側でも `C-g` で閉じる。端末が分からなければ画面を明け渡す。`C-x C-f` でフォルダに決めたときも、そのフォルダで yazi を出す。出し方は Steel で書けるので、ほかの端末にも合わせられる）
- **差分と git**
  - 何が変わったかは `C-x C-d` で、前回見た時点（確認済みにした時点）からの差分として見られる。`C-c C-d` で、その差分を編集中のバッファの中に重ねて見せる（加えた行に色を付け、消した行を挟む。`C-u C-c C-d` なら HEAD からの差分）
  - git のリポジトリのファイルは、HEAD から変えた行の左に印（`+` `~` `-`）を出す
  - `C-x v =` で HEAD からの差分、`C-x v l` でファイルの履歴（改名もたどる）、`C-x v g` で blame の列を見られる（git のコマンドは使わず、gix で読む）
- **LSP**（rust-analyzer、ruff server、TypeScript 7 の tsc、intelephense、csharp-ls など。PATH にあれば、その言語のファイルを開いたときに起動する。rust-analyzer は、プロジェクトを開いたときに先に起動しておく）
  - 診断をガターの印（E / W）と下線で見せる（`M-g n` / `M-g p` で移る。`M-x flymake-show-buffer-diagnostics` で一覧に）
  - 補完の候補はポイントの下に小窓で自動で出す（`M-TAB` でも出せる）。関数の引数などのスニペットは `TAB` で欄を順に移れる
  - `M-.` で定義へ移り（標準ライブラリなどプロジェクトの外は読み取り専用で開く）、`M-,` で戻る。型の定義と実装へも移れる
  - `M-?` で参照をミニバッファに並べ、選んでいる場所を見ながら移れる（`C-u M-?` なら `*xref*` バッファに残す）
  - 記号の名前を変える（`M-x lsp-rename`。ほかのファイルも）
  - `(` を打つと、関数の引数のヒントをエコー領域に出す。記号の上で止まると、型や関数の形をエコー領域に出す（`C-h .` で説明の全文を小窓に）
- **シェル**
  - シェルのコマンド（`M-!`、リージョンを渡す `M-|`、裏で動かす `M-&`）。標準エラーは `*Shell Command Errors*` に分け、`TAB` でファイル名を補う
  - `M-x shell`: PTY で動かし、出力を色ごと libghostty-vt で解釈する（zsh、bash、pwsh、cmd、nyagos）
    - ふだんの設定を読んだうえでプロンプトに印を付けるので、`M-p` の履歴（ファイルに残る）、`M-r` の履歴の検索、`C-c C-p` のプロンプトへの移動、`C-c C-o` の直前の出力を消すこと、`C-c C-c` の Ctrl-C、終了コードが使える。印を付けられないシェルは、プロンプトの形で区切る
    - Scheme から、キー、起動／入力／出力／終了／フォルダのフック、入力を書いて送るホスト関数を使える
  - `M-x vterm`: バッファの中で動く端末（vim、less、claude などの全画面のアプリも動く）。`C-u M-x vterm` で、シェルを候補から選ぶ。既定のシェルと候補は、設定の `[terminal]` に OS ごとに書く
    - `C-c`、`C-x`、`C-u`、`C-h`、`M-x`、`M-:` のほかのキーは、端末に送る。`C-c C-c` で C-c を送る
    - `C-c C-t` でコピーモード（`M-w` で写して戻る）、`C-c C-y` で貼り付け、`C-c M-d` ですべてのキーを送る（`M-RET` で戻る）、`C-c C-p` / `C-c C-n` でプロンプトの間を移る
    - 中で動かした syake を終えるには、`ESC` `x` と打って `kill-syake`（`C-x C-c` は外の syake が取る。`ESC` は端末に送るので、続けて打った `x` と合わせて中の `M-x` になる）。`C-c C-x` `C-c C-c` と打って、中に `C-x C-c` を送ってもよい
    - 画像を出せる端末（Rex、kitty、WezTerm）では、yazi などのアプリの画像（kitty graphics）も出る（設定の `terminal.images`）。Windows では、再配布版の ConPTY が要る（`cargo xtask fetch-conpty`。「ビルドとテスト」）
- **Steel（Scheme）による拡張**
  - `init.scm` に、コマンド、フック、ミニバッファやプロセスの非同期のコールバック、ウィンドウの操作、言語ごとのモードを書ける
  - Steel で書いた同梱の拡張: カレンダー（`M-x calendar`）、バッファの一覧（`C-x C-b`）、キーバインドの一覧（`C-h b`。`/` で打つたびに絞り込む）、はてなブログへの投稿（`M-x htnblog`）、翻訳（`C-c T`。手元の llama-server で動かす PLaMo か、DeepL）
- **端末とエージェントとの連携**
  - `EDITOR="syake --wait"` にすれば、git のコミットメッセージや Claude Code の Ctrl-G から呼べる（`C-x #` で保存して戻る）
  - WezTerm、tmux、Rex の中では、`C-c C-a` でファイルとリージョンの行を `@path#L10-20` の形でエージェントのペインに送れる（`C-c C-r` はシェルのペインへ。送り先のペインは最初に選び、記憶する）
- **色付け**
  - tree-sitter で構文に色を付ける: Rust、TOML、JSON、Python、JavaScript、TypeScript（JSX、TSX も）、Scheme（Steel の init.scm も）、Emacs Lisp、Markdown（段落の中の強調やリンク、```rust などのコードブロックはその言語の色も）、シェル（bash、sh、zsh）、PHP（`<?php` の外の HTML も）、HTML（`<script>` の中の JavaScript、`<style>` の中の CSS も）、CSS、SCSS、C#、YAML（Markdown の front matter も）、SQL、AsciiDoc（段落の中の強調やリンク、`[source,rust]` のブロックはその言語の色も）、LaTeX（数式、見出し、`\begin{minted}{python}` の中の Python も）。拡張子の無いファイルは `#!` の行で言語を決める
  - カラーテーマは設定の `colors.theme` で選ぶ（同梱は `default`、`dark`、`light`、`solarized-dark`、`solarized-light`、`gruvbox-dark`、`gruvbox-light`、`nord`、`dracula`）。テーマは TOML のファイルで、文字の背景、構文の色、モードライン、検索の一致、ガターなど画面のすべての色を決める。`M-x load-theme` で試し、`M-x edit-theme` で設定のフォルダの `themes/<名前>.toml` に自分のテーマを作る（ほかのテーマを受け継いで一部だけ変えられる。保存するとすぐに反映する）。`[colors]` で色を 1 つずつ変えることもできる
  - Nerd Font を使う端末では、設定の `display.nerd_font_available = true`（端末ごとに決められる）で、ミニバッファの候補とバッファの一覧にファイルの種類ごとのアイコンを出す。文字と色は設定のフォルダの `icons.toml` で変えられる
- **CSV / TSV**
  - `.csv` と `.tsv` を開くと、列をそろえて見せる（見た目だけで、ファイルの中身は変えない）。折り返さずに横にスクロールし、1 行目を上に固定する。`TAB` と `S-TAB` で項目を移る。`M-x csv-align-mode` と `M-x csv-header-line` で切り替え、`M-x csv-set-separator` で区切りを変える。設定は `[csv]`
- **Markdown のプレビュー**
  - `M-x markdown-preview` で、端末の文字と色で描いたプレビューを隣のウィンドウに出す（分ける向きは設定の `markdown.preview_split`（既定の `"auto"` は、端末が縦長なら下、横長なら右）、`M-x markdown-preview-toggle-split` で切り替え）。打つたびに描き直し、元のポイントの所に追従する（`M-x markdown-preview-toggle-follow` で切り替え）。見出し、強調、リスト、タスク、引用、表（ウィンドウの幅に合わせる）、脚注に対応し、コードブロックはその言語の色。mermaid のコードブロックは罫線の文字の図にする（設定の `markdown.preview_mermaid`）。Rex と kitty（それらの上の tmux も）と WezTerm では、mermaid の図と手元の画像のファイル（PNG、JPEG、GIF、WebP、SVG）を画像で出す（設定の `markdown.preview_images`）。プレビューの `RET` で元の所へ移る。左右の余白は設定の `markdown.preview_margin`、表のさらに内側の余白は `markdown.preview_table_margin`（どちらも既定 2 桁）
  - `M-x preview`（`asciidoc-preview`、`latex-preview`）で、AsciiDoc と LaTeX も同じようにプレビューする（LaTeX は組版せず、見出し、段落、リスト、表、コード、脚注、定理などの文章の形を見せる。数式は `α²`、`(a+b)/2` のように読める文字にする）
- **設定**
  - TOML の設定は、保存するとすぐに反映する（端末や OS ごとのプロファイル、キーバインドも書ける）
  - プロジェクトの設定（`.syake/config.toml`）のうち、プログラムを動かす設定は、`M-x trust-project` で内容を見て信頼するまで使わない

## 構成

| フォルダ | 内容 |
|---|---|
| `crates/syake` | 実行ファイル。サブコマンドの振り分け（§4-8） |
| `crates/syake-protocol` | クライアントとバックエンドが共有するもの（メッセージ、接続口、プロジェクトの検出、置き場所） |
| `crates/syake-buffer` | Rope、Anchor、編集ログ、undo（§4-4、§4-4-1） |
| `crates/syake-backend` | プロジェクト単位で常駐するバックエンド（git は gix で読む） |
| `crates/syake-client` | 薄いクライアント。`syake-buffer` と `syake-backend` には依存しない |
| `crates/syake-term` | ターミナルアダプタ（WezTerm、tmux、Rex の CLI を呼ぶ。`spikes/term-adapter/` から移した） |
| `grammars/` | tree-sitter の文法。1 つずつ動的ライブラリにし、バックエンドが実行時に読み込む（`grammars/abi` が取り決め） |
| `docs/` | 基準文書と調査メモ |
| `tools/bench/` | 計測の道具（構想書 §7-1 の目標と比べる）。独立した Cargo プロジェクトで、ワークスペースには入れていない。使い方は `tools/bench/README.md` |
| `spikes/` | Phase 0 の技術検証。それぞれ独立した Cargo プロジェクトで、ワークスペースには入れていない |

## 入れ方

配布物は GitHub Releases に置いてある（macOS の arm64 と、Windows の x64）。リポジトリが private の間は、GitHub CLI（`gh auth login` 済み）で取る。

```sh
# macOS（~/.local/share/syake/ に展開し、~/.local/bin/syake からリンクを張る）
gh api repos/ponkore/syake-editor/contents/scripts/install.sh -H 'Accept: application/vnd.github.raw' | sh
```

```powershell
# Windows（PowerShell 7.4 以降。%LOCALAPPDATA%\Programs\syake\ に展開する。その中の current を PATH に加える）
gh api repos/ponkore/syake-editor/contents/scripts/install.ps1 -H 'Accept: application/vnd.github.raw' > $env:TEMP\install-syake.ps1
& $env:TEMP\install-syake.ps1
```

- 新しい版にするときも同じ。どちらも SHA256 を確かめてから置く。その後、`syake kill-all` で古いバックエンドを止める
- 手元にリポジトリがあれば、`scripts/install.sh`（`scripts/install.ps1`）をそのまま動かせる。`v0.1.0` の形で版を選べる
- 消すときは、上のフォルダと、リンク（Windows は PATH の項目）を消す
- 同梱の拡張（`scheme/`）、テーマ（`themes/`）、アイコンの表（`icons.toml`）と、設定の見本（`config-sample.toml`）も、展開したフォルダに入っている（macOS は `~/.local/share/syake/current/`、Windows は `%LOCALAPPDATA%\Programs\syake\current\`）。自分用に直すときは、設定のフォルダに写して直す（その場で直しても効かない。`CUSTOMIZE.md`）

## 使い方（いまできること）

```sh
syake [ファイル]     # 開く。バックエンドが無ければ起動する。C-x C-c で終了（バックエンドは残る）
syake start          # このプロジェクトのバックエンドを起動しておく
syake list           # 動いているバックエンドの一覧（自身とバックエンドのプロトコルの版も出す）
syake kill           # このプロジェクトのバックエンドを止める（kill-all で全部）
```

- MCP: `claude mcp add syake -- syake mcp` で Claude Code に加えると、エージェントが、利用者がエディタで見ているファイル、カーソル、選択範囲、診断を読み、バッファを編集できる（保存は、エディタで差分を見せて y / n で尋ねる）。`.env` や鍵などは見せない（設定の `mcp.exclude`）

- プロジェクトのルートは、開くファイル（無ければカレントディレクトリ）から親へたどって決める。`.syake-project` → `.git` → `.jj` / `.hg` / `.vscode` の順。どれも無ければ「プロジェクトなし」のバックエンドになる
- バックエンドのログは `~/.local/state/syake/logs/`（Windows は `%LOCALAPPDATA%\syake\state\logs\`）
- 自動保存は `~/.local/state/syake/autosave/`（Windows は `%LOCALAPPDATA%\syake\state\autosave\`）。元のファイルの隣には置かない
- 設定は `~/.config/syake/config.toml`（Windows は `%APPDATA%\syake\config.toml`）と、プロジェクトの `.syake/config.toml`。`M-x find-config-file` で開くと、すべての設定をコメントにした雛形が入る。いまの値は `M-x describe-settings` で見られる
- 拡張は Steel（Scheme）で、設定のフォルダの `init.scm` と、プロジェクトの `.syake/init.scm`（`M-x trust-project` で信頼してから）に書く。保存するとすぐに読み直す（エラーなら前の拡張のまま、`*Messages*` にファイル、行、桁を出す）。`M-:` で式を評価できる。例:

  ```scheme
  ;; 行を複製する（設定の [keys] で "C-c d" = "dup-line" のように割り当てられる。M-x からも呼べる）
  (define-command! "dup-line" "行を複製する"
    (lambda ()
      (let ([t (buffer-substring (line-beginning-position) (line-end-position))])
        (goto-char! (line-end-position))
        (insert! (string-append "\n" t)))))
  ;; 保存の前に、行末の空白を消す
  (add-hook! 'before-save
    (lambda (b)
      (save-excursion
        (goto-char! 0)
        (let loop ()
          (when (search-forward "[ \t]+$")
            (delete-region! (match-beginning 0) (match-end 0))
            (loop))))))
  ;; ミニバッファで尋ねる、プログラムを動かす（どちらも答えや結果をコールバックで受け取る）
  (define-command! "git-status" "git status を出す"
    (lambda () (run-process '("git" "status" "--short") (lambda (out code) (message out)))))
  ;; 出力を少しずつ受け取り、ほかのウィンドウに出す（kill-process! で止められる）
  (define-command! "ping-here" "ping の出力をほかのウィンドウに出す"
    (lambda ()
      (let ([b (get-buffer-create "*ping*")])
        (display-buffer b)
        (start-process '("ping" "-c" "3" "localhost")
                       (lambda (s) (with-current-buffer b (goto-char! (point-max)) (insert! s)))
                       (lambda (code) (message "ping が終わった"))))))
  ;; Rust のファイルだけのキーとフック（言語の major mode につなぐ）
  (define-command! "rust-check" "cargo check を動かす"
    (lambda () (run-process '("cargo" "check") (lambda (out code) (message (if (eqv? code 0) "OK" "エラーがある"))))))
  (define-mode! "my-rust-mode" "Rust" '(("C-c C-c" "rust-check")))
  (set-language-mode! "rust" "my-rust-mode")
  (add-mode-hook! "my-rust-mode" (lambda (b) (message "Rust のファイル")))
  ```

  関数の一覧は `docs/concept-r4.md` §4-5 の「作った内容」（HTTP / HTTPS の要求を送る `http-request`、`xml-parse`、バッファの一部を読み取り専用にする `put-read-only!` なども）。長く動き続ける拡張は `C-g` で止まる
- 同梱の拡張（Steel で書いたもの。リポジトリの `scheme/`。実行ファイルに埋め込む）: `M-x calendar` で、前の月、今月、次の月のカレンダーを出す（日本の祝日に色を付ける。キーは emacs の calendar-mode と同じ。`q` で閉じる）。`C-x C-b` のバッファの一覧（キーは emacs の Buffer-menu-mode と同じ）。`M-x htnblog` で、はてなブログの記事を書いて `C-c C-c` で投稿する（認証は htnblog コマンドと同じ `~/.htnblog`。`docs/concept-r4.md` §5-19）。`C-c T t` でリージョンか段落を、`C-c T c` でコメントを（訳はコメントの下に出し、ファイルは変えない。`C-c T x` で消す）、`C-c T m` で Markdown を訳す。既定では手元の llama-server（`brew install llama.cpp`）と `~/.local/share/plamo-models/` の PLaMo 3 Translate の GGUF を使い、文章は外に送らない。DeepL も選べる（送る前に内容を確かめる。§5-12）。`M-x minibuffer-setup-keys` と `M-x minibuffer-annotate-buffers` で、ミニバッファにキー（`M-i` でポイントの単語を入れる、など）と注記（`C-x b` の候補にファイルのパス）を足す（`docs/concept-r4.md` §5-1）。`M-x shell-setup-keys` と `M-x shell-cd-here` で、シェルにキー（`C-c C-l` で入力の履歴を選ぶ）を足し、いまのバッファのフォルダへ `cd` する（§5-6）。`<設定のフォルダ>/scheme/syake/calendar.scm` を置けば、同梱のものの代わりに使う（`CUSTOMIZE.md`）
- モードラインは init.scm から作り直せる（`set-mode-line!`。要素の並び、色、記号や絵文字）。見本の形は `(require "syake/mode-line")` してから `(mode-line-preset! 'starship)`（Nerd Font が要る）か `(mode-line-preset! 'emoji)`。書かなければ組み込みのまま（`docs/concept-r4.md` §5-16）
- 環境変数 `SYAKE_CONFIG_DIR` があれば、ユーザーの設定は `$SYAKE_CONFIG_DIR/config.toml` にする。バックエンドは起動したときの環境変数を使うので、動いているバックエンドに変更を反映するには `syake kill` で止めてから開き直す
- 環境変数 `SYAKE_RUNTIME_DIR` と `SYAKE_STATE_DIR` で、実行時と状態のフォルダを差し替えられる（テストで使う）

## ビルドとテスト

初めに、comint（シェル）の VT の解釈に使う libghostty-vt をビルドする。Zig 0.17 が要る（macOS は `brew install zig`、Windows は `scoop install zig` など）。ソースと依存を取って SHA256 で確かめ、`.tools/ghostty-vt/<版>/<CPU>-<OS>/` に静的ライブラリを置く（macOS で 2 分、Windows で 4 分ほど。一度作れば、版を上げるまで作り直さない）。

```sh
cargo xtask ghostty-vt
```

Windows では、再配布版の ConPTY（Microsoft のもの。MIT）も取っておくとよい。無くても動くが、OS に入っている ConPTY は画像などの列を捨てるので、`M-x vterm` の中の画像が出ない。NuGet から取って SHA256 と署名を確かめ、`target/release/` の `syake.exe` の隣に置く（`cargo clean` をしたら、もう一度）。ほかの所の `syake.exe` に使うなら `--dir <フォルダ>` を付ける。動いている syake は、`syake kill-all` で止めて開き直すと使う。

```sh
cargo xtask fetch-conpty
```

```sh
cargo build
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt --all --check
```

- 文法のライブラリ（`libsyake_grammar_rust.dylib`、Windows は `syake_grammar_rust.dll` など）は、ワークスペースのルートで `cargo build` すると実行ファイルと同じフォルダにできる。`cargo build -p syake` や `cargo run` だけでは作られない（無ければ「文法を読み込めないので、色を付けない」と出て、色を付けずに動く）
- 文法のライブラリを読み込むテストは `#[ignore]` にしてある。`cargo build` の後に `cargo test -- --include-ignored` で実行する（CI はそうしている）

配布物は `cargo xtask dist` で作る。この OS の書庫が `target/dist/` にできる（.tar.gz、Windows は .zip）。展開したフォルダの `syake` を、PATH の通った所からリンクするか、フォルダを PATH に加えて使う。文法のライブラリは `syake` の隣の `grammars/` から探すので、`syake` だけを移さない。更新するときは、先に `syake kill-all` で止める。

ライセンスの検査（docs/concept-r4.md §7-4）。依存を加えたら必ず通す。`cargo xtask licenses` で `THIRD_PARTY_LICENSES.md` も作り直す。

```sh
cargo install cargo-deny@0.22.3 --locked   # 初回だけ
cargo deny check
```

CI（`.github/workflows/ci.yml`）は、main への push と pull request で、上の検査を macOS、Windows、Linux で行う（テストは `--include-ignored` で。`cargo deny check` は Linux で 1 回）。libghostty-vt は Zig を入れてビルドし、版ごとにキャッシュする。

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
