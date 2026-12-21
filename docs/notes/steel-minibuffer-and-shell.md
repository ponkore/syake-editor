# ミニバッファと M-x shell を Steel から変えられるようにする（調査）

- 調査日: 2026-12-21
- 調べた環境: Windows 11（`C:\Projects\syake-editor`、main の 7cb0ebf）。計測はこの機械の release ビルド
- 目的: 次の 2 つについて「作るとしたらどうするか」を決める材料を集める（採用するかはまだ決めない）
  1. いまのミニバッファ回りを、ある程度 Steel で書けるようにする（利用者が Scheme で動きを変えられる）
  2. `M-x shell`（comint）も、根は Rust のまま、Scheme で変える余地を残す
- 構想書の対応: §4-5（拡張言語とホスト API）、§5-1（completion）、§5-6（シェル連携）、§8 の C2
- コミットはしていない。計測のために `crates/syake-backend/src/editor/tests.rs` へ一時のテストを足したが、計測の後に元へ戻した（`git status` は調査前と同じ）

---

## 0. 結論（先に）

| | 結論 | 形 |
|---|---|---|
| ミニバッファ | **できる。ただし「全部 Steel」ではなく「核は Rust、差し込み口を Steel」** | モードライン（§5-16）と同じ型。段 1〜4 に分けられ、段 1 だけでも十分に役に立つ |
| M-x shell | **できる。こちらの方が素直**（PTY と写し込みは Rust のまま、操作とキーを Scheme に出せる） | バッファの一覧（§5-18）と同じ型。ただし**段 0（キーマップの連結の修正）が必須の前提** |

要点を 5 つ。

1. **一致（絞り込み）を Scheme に出しても、性能は思ったほど落ちない。** 候補 500 件で Scheme 0.24 ms に対し、いまの Rust は 0.40 ms（いまの Rust が、候補ごとに `Pattern` を作り直しているため。→ §2-5 の計測）。つまり「Scheme にすると 100 倍遅い」ではなく同じ桁。判断は性能ではなく作りの素直さで決めてよい。
2. **ただしファイル名だけは別。** ディレクトリの候補は最大 20,000 件（`complete.rs:29`）で、Scheme では 6〜7 ms かかる。打鍵の予算（§7-1 の p95 0.7 ms）を明らかに超えるので、**ファイル名の一致は Rust のまま**にする。
3. **注記（marginalia 相当）を Scheme に出すのは、ほぼ費用ゼロで効果が大きい。** 見えている 10 行ぶんしか呼ばないので、モードラインの関数（1 回 20 µs）と同じ格好に収まる。
4. **ミニバッファの最大の壁はキーマップ。** いまのミニバッファのキーは `minibuf.rs:300` の `match` に直書きで、打ちかけのキー（プレフィックス）の仕組みも無い（xref の `C-c C-o` だけ `cc` フラグで特例にしてある）。ここを拡張に開くには、ミニバッファ専用の小さなキーマップと打ちかけの列が要る。
5. **comint は、いまのままでは拡張のモードのキーが 1 つも引かれない。** `mod.rs:1165` の `if / else` が「comint なら `shell_keymap`」で分岐を終えるため、`set-buffer-mode!` をシェルのバッファに付けてもキーは効かない。これを直すのが段 0 で、これ無しには何を足しても `RET` や `C-c` に手が届かない。

---

## 1. 調べた範囲

読んだところ:

| 対象 | ファイル |
|---|---|
| ミニバッファ | `crates/syake-backend/src/editor/minibuf.rs`（717 行） |
| 候補（vertico ＋ orderless 相当） | `crates/syake-backend/src/editor/complete.rs`（333 行） |
| 描画 | `crates/syake-backend/src/editor/render.rs`（`render` の後半、`candidate_rows`） |
| キーの流れ | `crates/syake-backend/src/editor/mod.rs:1090-1200`、`keymap.rs` |
| 拡張のつなぎ | `crates/syake-backend/src/editor/ext.rs`（2625 行）、`crates/syake-backend/src/ext.rs` |
| comint | `crates/syake-backend/src/editor/comint.rs`（934 行）、`crates/syake-backend/src/comint.rs` |
| M-! など | `crates/syake-backend/src/editor/shell.rs`、`crates/syake-backend/src/shell.rs` |
| 同梱の拡張の前例 | `runtime/scheme/syake/buffer-list.scm`、`mode-line.scm` |

計測もした（§2-5）。

---

## 2. ミニバッファ

### 2-1. いまの作り

```
キー入力 → Editor::key（mod.rs:1121）
            └ v.mini.is_some() なら mini_key（ほかの経路より先。数引数もキーマップも通らない）
                 ├ Kind::YesNo → y / n / C-g だけ
                 └ Kind::Read  → minibuf.rs:300 の match（文字、DEL、C-f/C-b、C-n/C-p、TAB、RET、M-RET…）
                      ├ mini_refresh → Comp::refresh（complete.rs:173）で絞り込み直す
                      └ RET → mini_accept（minibuf.rs:485）→ Read ごとの match で実際の動きを呼ぶ
描画     → render.rs:635 でプロンプト ＋ 入力 ＋ `[知らせ]`、その下に candidate_rows
```

要の型は 4 つ。

- `Read`（`minibuf.rs:25`）: 「何を読んでいるか」の 20 種類。ファイル名、バッファ名、M-x、置き換え、シェルのコマンド、M-: など。**拡張のためのものは `Ext(u64)` と `ExtChoice(u64, Vec<String>)` の 2 つだけ**
- `YesNo`（`minibuf.rs:99`）: y / n で尋ねるもの 13 種類。拡張用は `Ext(u64)`
- `Mini`（`minibuf.rs:132`）: プロンプト、入力、カーソル、種類、既定値、履歴の位置、`Comp`、`cc`
- `Comp`（`complete.rs:55`）: 候補（`Cand { text, annot, is_dir }`）、絞り込んだ結果、選んでいる位置、スクロール

いま Steel からできること（`ext.rs:1641-1676`）:

```scheme
(read-string     "名前: "        (lambda (s) ...))
(completing-read "色: " '("赤" "青") (lambda (s) ...))
(y-or-n-p        "消す？"       (lambda (yes) ...))
```

いま Steel からできないこと:

| できないこと | いまの場所 |
|---|---|
| 初期値、既定値、require-match、履歴の分け方を指定する | `ext.rs:1641`（`read` には引数があるのに渡していない）、`minibuf.rs:73`（履歴の名前が `&'static str`） |
| 候補に注記（右の薄い説明）を付ける | `ext.rs:1597` の `ext_choices` が `annot` を空にしている |
| 一致の型を選ぶ（部分一致、flex、正規表現、migemo） | `complete.rs:86`（`literal`）、`:91`（`flex`）が固定。flex を使うかは `Source` で決め打ち |
| 並びを変える | `complete.rs:109`（履歴 → 短い順 → 辞書順）が固定 |
| ミニバッファの中でキーを足す／変える | `minibuf.rs:300` の `match` に直書き。打ちかけのキーの仕組みも無い |
| 候補を動的に作る（最近開いたファイル、プロジェクトのファイルなど） | `completion_for`（`minibuf.rs:190`）が `Read` ごとに作り方を決め打ち |
| ミニバッファが開いた／閉じたことを知る | フックが無い（`HOOKS` は `ext.rs:52` の 4 つだけ） |
| 選んでいる候補に対して別の動きをする（embark 相当） | `mini_accept` の match に無い |
| 既存の読み取り（`C-x C-f` など）に割り込む | 入口が無い |

### 2-2. 方針の比較

| 方針 | 中身 | 評価 |
|---|---|---|
| **A. ミニバッファを丸ごと Steel で書く** | `Mini` を持たず、入力も候補も Scheme 側の状態にする | **却下。** 打鍵のたびに Scheme が走り、ファイル名（20,000 件）で 6〜7 ms かかる。`C-x C-f` のような基本の操作が拡張のエラーで止まると復帰できない（init.scm が壊れていても編集は続けられる、という今の性質を失う） |
| **B. 核は Rust、差し込み口を Steel（推奨）** | `Mini` と `Comp` は Rust のまま。「候補の源」「注記」「一致の型」「キー」「フック」を拡張が差せるようにする | **推奨。** モードライン（§5-16）で実績のある型。段階を踏め、各段で止められる。壊れたら組み込みに戻せる |
| **C. ミニバッファを普通のバッファにする** | emacs のように、ミニバッファも 1 つのバッファにして、通常のコマンドとキーマップで編集する | 筋はいちばん良い（キーマップもコマンドも拡張も、すべて既存の仕組みに乗る）。ただし `Mini.text` / `cursor` / 描画 / `C-g` / ビューごとの扱いを全部作り直す**大工事**。Phase 4 以降の宿題にする |

以下は方針 B の段階案。

### 2-3. 段階案

#### 段 1（小）: `completing-read` / `read-string` を本気のものにする

いちばん費用対効果が高い。`Read::Ext` / `Read::ExtChoice` を 1 つの箱にまとめる。

```rust
// minibuf.rs
pub struct ExtRead {
    cb: u64,
    require_match: bool,
    history: String,          // 履歴の名前（拡張は "ext:色" のように分ける）
    cands: Vec<Cand>,         // text ＋ annot（空なら候補を出さない ＝ いまの read-string）
    category: String,         // 'file 'buffer 'command など（注記や一致の型を引く鍵）
    annotate: Option<SteelVal>, // 段 2
    keymap: Option<String>,     // 段 3
}
pub enum Read { /* ... */ Ext(Box<ExtRead>) }
```

Scheme 側は、ホスト関数を全引数で登録し、prelude（`ext.rs:998`）に既定値つきの包みを置く（Steel は `(define (f a . rest) ...)` が書けるので、キーワードもどきの連想リストで受けられる）。

```scheme
;; prelude
(define (completing-read prompt cands f . opts)
  (completing-read* prompt cands f
                    (opt opts 'initial "")
                    (opt opts 'default #f)
                    (opt opts 'require-match #t)
                    (opt opts 'history "ext")
                    (opt opts 'category 'choice)
                    (opt opts 'annotate #f)))

;; 使う側
(completing-read "ブランチ: " branches
                 (lambda (s) (checkout s))
                 '(require-match . #t)
                 '(history . "branch")
                 (cons 'annotate (lambda (c) (branch-date c))))
```

候補は `("名前" . "注記")` の対も受け付ける（`headers_of`（`ext.rs:2452`）と同じ書き方）。

- 触るところ: `ext.rs` の `read-string` / `completing-read`、`minibuf.rs` の `Read`・`history_key`・`completion_for`・`mini_accept`、`mod.rs:325`（`history` の鍵を `String` にする）
- 大きさ: 小（100〜150 行）。危なくない
- これだけで「ブランチを選ぶ」「タグを選ぶ」のような拡張が、組み込みの M-x と同じ見た目で書けるようになる

#### 段 2（小〜中）: 注記の関数と、ミニバッファを読む API

**注記の関数**は、`candidate_rows`（`render.rs:1091`）が見えている行（最大 10 行）のぶんだけ呼ぶ。モードラインと同じく `pure`（`ext.rs:318` の `writable`）で、バッファもポイントも変えられない約束にする。呼ぶのは描画のときで、ホスト関数の中ではないので再入の心配も無い（§2-4）。

```scheme
(set-annotation-function! 'buffer (lambda (name) (buffer-file-name (get-buffer name))))
(set-annotation-function! 'command (lambda (name) (string-append "  " (command-doc name))))
```

**いまのミニバッファを読む／書く API**（コマンドからも、ミニバッファのキーからも使う）:

```scheme
(minibuffer-active?)            ;; #t / #f
(minibuffer-prompt)             ;; "ファイル: "
(minibuffer-contents)           ;; いまの入力
(set-minibuffer-contents! "…")  ;; 入力を置き換える（カーソルは末尾）
(minibuffer-candidates)         ;; 絞り込んだ後の候補（見えているぶんだけ、ではなく全部）
(minibuffer-selected)           ;; 選んでいる候補 or #f
(minibuffer-select! 3)          ;; 選び直す
(minibuffer-exit!)              ;; RET と同じ
(minibuffer-exit-input!)        ;; M-RET と同じ
(minibuffer-quit!)              ;; C-g と同じ
```

**フック**（`HOOKS`（`ext.rs:52`）に足す）: `minibuffer-setup`（プロンプト、カテゴリ）、`minibuffer-exit`（決めた文字列 or #f）。emacs の `minibuffer-setup-hook` に当たる。

- 触るところ: `ext.rs`（ホスト関数 7〜8 個とフック名）、`render.rs:1091`（注記を引く）、`minibuf.rs`
- 大きさ: 中（200〜300 行）
- 注意: `minibuffer-candidates` が 20,000 件返ると、リストを作るだけで 0.08 ms（§2-5）。件数の上限（例: 1,000）を決めて切るか、`(minibuffer-candidates n)` で先頭 n 件に限る

#### 段 3（中）: ミニバッファのキーマップ

いまのミニバッファには**打ちかけのキー（プレフィックス）の仕組みが無い**。`C-c C-o`（xref）は `Mini.cc`（`minibuf.rs:145`、使うのは `:330` 近辺）という専用のフラグで特例にしてある。拡張に開くなら、ここを一般化する。

```rust
// Mini に足す
pending: Vec<KeyEv>,          // 打ちかけのキー
// mini_key の先頭で
//   1. 拡張のミニバッファのキーマップを引く（カテゴリごと → 全体 の順）
//   2. Prefix なら pending に積んで echo に "C-c-" を出す
//   3. 当たらなければ、今までどおりの match へ
```

Scheme 側は `define-mode!`（`ext.rs:1971`）をそのまま流用できる（モードの実体は `Keymap` だけなので）。

```scheme
(define-mode! "minibuffer-file-mode" "" '(("C-c C-r" "my/insert-recent-file")
                                          ("M-s"     "my/switch-to-grep")))
(set-minibuffer-keymap! 'file "minibuffer-file-mode")  ;; カテゴリごと
(set-minibuffer-keymap! #f   "my-minibuffer-mode")     ;; 全体
```

- ミニバッファの中で動くコマンドは、§2-3 の段 2 の API だけを使う（バッファの編集はしない）。`run-command` は使えない（`ext.rs:1039` が「コマンドを実行したバッファでだけ」と断る）
- 触るところ: `minibuf.rs:300` の頭、`Mini`、`ext.rs`
- 大きさ: 中（150〜250 行）。`C-c` の特例を一般化するぶん、xref のテストを直す必要がある
- これで embark 風（候補に対して別の動きをする）が書けるようになる

#### 段 4（中）: 候補の源と一致の型

**候補の源**（新しい読み取りを増やす、既存に候補を足す）:

```scheme
;; 新しい読み取り（候補は開くときに 1 回だけ作る）
(define-completion-source! 'recentf (lambda () (recent-files)))
;; 既存の読み取りに足す（C-x C-f の候補に、最近開いたものを混ぜる）
(add-completion-source! 'file 'recentf)
```

ここで**再入の制約**（§2-4）に当たる。`completing-read` は Scheme から呼ばれ、その中で `read()` → `completion_for()` が走るので、そこで Scheme の関数を呼ぶと「拡張のコマンドの中から、拡張のコマンドは呼べない」になる。逃げ道は 2 つ。

- (a) 源は「開くときに 1 回だけ」呼ぶことにし、ホスト関数の中ではなく**次のループ（`ext_flush` の所）**で呼んで候補を埋める。埋まるまでの 1 描画は候補 0 件で出る（`[候補を作っている]` と出せばよい）
- (b) 源を使う読み取りは、Scheme 側から始めるときだけ候補を先に作って渡す（いまの `completing-read` と同じ形）。Rust 発の `C-x C-f` には足せない

**一致の型**は、性能の都合で 2 段構えにする。

```scheme
(set-completion-styles! 'command '(literal flex))   ;; Rust が持っている型を選ぶ（速い）
(set-completion-styles! 'file    '(literal))
(set-completion-matcher! 'branch (lambda (input cand) ...))  ;; Scheme の述語（遅い。件数に上限）
```

Scheme の述語は、候補が多いと打鍵のたびに効いてくる（§2-5。500 件で 0.24 ms、20,000 件で 5.9 ms）。**候補が N 件（たとえば 2,000）を超えたら Rust の型に落とす**という規則を入れ、落としたことをエコー領域に出さない（うるさいので `*Messages*` だけ）。

一致した範囲（色を付けるところ）も返してもらう必要がある。`((始め . 終わり) ...)` のリストか、`#t`（色を付けない）を許す形がよい。

- 触るところ: `complete.rs`（`refresh` と `literal` / `flex` の呼び分け）、`minibuf.rs:190`、`ext.rs`
- 大きさ: 中〜大（300 行＋）。ここだけは、作るかどうかを性能の計測の後で決めてよい

### 2-4. 作るときに必ず当たる制約

1. **`ext_run` は入れ子にできない**（`ext.rs:683`）。`self.ext.engine.take()` で Engine を取り出す作りなので、**ホスト関数の中から Scheme を呼び返せない**。「Scheme が `completing-read` を呼ぶ → その中で Scheme の候補の関数を呼ぶ」は動かない。描画のとき（モードライン、注記）と、ループのフックのとき（`ext_flush`）は Engine が戻っているので呼べる
2. **`pure` の約束**（`ext.rs:318`）。描画から呼ぶ関数（注記）は、バッファもポイントも変えられない。モードラインと同じ扱いにする
3. **世代（era）**（`ext.rs:251` 近辺）。init.scm を読み直すと Engine ごと作り直すので、ミニバッファが待っているコールバックは「拡張を読み直したので、取りやめた」になる（`ext_answer`、`ext.rs:1589`）。注記の関数や源も世代で持ち、古い世代のものは使わない
4. **履歴の鍵が `&'static str`**（`minibuf.rs:73`、`mod.rs:325`）。拡張が履歴を分けるには `String` にする必要がある。合わせて「履歴はバックエンドを止めると消える」ことも思い出しておく（シェルの入力の履歴だけはファイルに残している）
5. **壊れたときの逃げ道**。モードラインは「関数がエラーになったら知らせて組み込みに戻す」（§4-5）。ミニバッファも同じにする。とくに `C-x C-f` と `M-x` は、拡張が壊れていても必ず動くこと

### 2-5. 計測（この Windows 機、release）

候補は `command-0-name` … の形。Scheme 側は `string-contains?`（Steel 0.8.3 にある）。それぞれ 5〜20 回の最小値。

| 処理 | 500 件 | 20,000 件 |
|---|---|---|
| Scheme で 1 語の部分一致 | 0.24 ms | 5.9 ms |
| Scheme で 2 語の部分一致（orderless 相当） | 0.27 ms | 7.2 ms |
| Scheme から候補ごとにホスト関数を 1 回（`string-width`） | 0.24 ms | 7.2 ms |
| いまの Rust（`Comp::refresh`、1 語） | 0.40 ms | 4.2 ms |
| いまの Rust（`Comp::refresh`、2 語） | 0.67 ms | 9.1 ms |
| Rust で `Pattern` を先に作って絞り込む（1 語） | 0.07 ms | 3.1 ms |
| Rust で `Pattern` を先に作って絞り込む（2 語） | 0.11 ms | 4.7 ms |
| 20,000 件のリストを Scheme から返すだけ | — | 0.08 ms |
| `M-:` 1 回の下限（式のコンパイルを含む） | 0.07 ms | — |

読み取れること:

- **Scheme の 1 候補あたりは 0.3 µs 前後**。候補が 1,000 件までなら 0.3 ms 以内で、打鍵の予算に入る
- **いまの Rust の絞り込みは、候補ごとに `Pattern::new` を呼んでいる**（`complete.rs:86` の `literal` が `input.split_whitespace().map(|w| Pattern::new(...))` を候補ごとに実行）。語ごとに `Vec<char>` を作り直すので、500 件で 0.40 ms。**先に作れば 0.07 ms（約 6 倍）**。これは Steel の件とは別に、直す価値がある（`Comp::refresh` の中で語ごとの `Pattern` を 1 度だけ作る。10〜20 行）
- Rust と Scheme の差が 20,000 件で小さいのは、一致が多い入力では「一致した範囲（`Vec<Range>`）を作る費用」が効くため。Rust 側の測り方は、いまの `refresh` そのものを測っているので、Scheme の列と厳密な同条件ではない（Scheme 側は件数だけを数えている）
- **ファイル名は Scheme に出さない**（20,000 件で 6〜7 ms）。段 4 の「件数で落とす」規則で自動的にそうなる

### 2-6. ミニバッファの段階まとめ

| 段 | 中身 | 大きさ | 止めてよいか |
|---|---|---|---|
| 1 | `completing-read` / `read-string` の引数（初期値、既定値、require-match、履歴、注記つきの候補） | 小 | ここで止めても十分役に立つ |
| 2 | 注記の関数、ミニバッファを読む／書く API、`minibuffer-setup` / `minibuffer-exit` フック | 小〜中 | ここで止めると「見た目と知らせ」は自由になる |
| 3 | ミニバッファのキーマップ（打ちかけのキーの一般化を含む） | 中 | ここまで来ると embark 風が書ける |
| 4 | 候補の源、一致の型と並び | 中〜大 | 性能の線引きが要る。最後でよい |

---

## 3. M-x shell（comint）

### 3-1. いまの作り

```
PTY（syake-pty）→ libghostty-vt（syake-vt）→ Session（crate::comint）
   └ 出力が届くと編集スレッドを起こす → poll_comint（comint.rs:317）
        └ comint_refresh → comint_apply（comint.rs:350）
             ├ 確定した行と画面の行をバッファへ写す（最小の範囲を置き換え、undo は消す）
             ├ live_start / pmark（Anchor）を動かす
             └ プロンプトの位置と色を Anchor で覚える
キー: shell_keymap（keymap.rs:360 の SHELL_KEYS。RET、C-c C-c、M-p/M-n、M-r、C-c C-o …）
入力: comint_send_input（comint.rs:606）が pmark〜末尾を「入力 ＋ CR」として PTY に書く
履歴: ShellBuf.history（送った文字列）＋ 状態のフォルダの shell-history/<シェル>
```

バッファは 3 つに分かれる（確定した出力 / 画面の出力 / 入力）。**画面の出力は、出力が届くたびに作り直す**。これが、拡張に開くときにいちばん気をつけるところ。

### 3-2. いま Steel からできないこと

| できないこと | 理由（場所） |
|---|---|
| **シェルのバッファにモードのキーを足す** | `mod.rs:1165` の `if / else` が comint で終わる。`set-buffer-mode!` を付けても引かれない |
| シェルが起きた／終わったことを知る | フックが無い |
| 送る入力を見る／書き換える | 入口が無い（`comint_send_input` は Rust の中で閉じている） |
| 届いた出力を見る | 入口が無い |
| シェルに文字列を送る | 入口が無い |
| 入力の位置（pmark）や、直前の出力の範囲を知る | `comint_marks`、`comint_last_output` は `pub(super)` |
| いまのフォルダ（OSC 7）、終了コード、プログラム名を読む | `comint_dir` などは `pub(super)` |
| 履歴を読む／足す | 同上 |
| シェルを Scheme から起こす | `shell()`（`comint.rs:196`）は `M-x shell` 専用で、プログラムは `shell.interactive`（TOML）固定 |

なお `shell.program` / `shell.interactive` / `shell.color` / `shell.prompt_regexp` / `shell.history_size` / `shell.coding` / `shell.error_buffer` は TOML にあり、ホットリロードも効く（`config.rs:281-293`）。**値で済むものは TOML のままでよい**（§4-6 の「TOML と Steel の境界」）。Scheme が要るのは「振る舞い」。

### 3-3. 段階案

#### 段 0（必須・小）: キーマップの連結を直す

```rust
// mod.rs:1165 のあたり
// いま: diff → log → comint → locs → （どれでもなければ）拡張のモード
// 直す: 組み込みの local（diff / log / comint / locs）と、拡張のモードの両方を持ち、順に引く
let builtin = /* 今と同じ */;
let ext_mode = self.ext.buffer_mode(...).and_then(|m| self.ext.mode_keymap(m));
let lookup = |keys| ext_mode.lookup(keys) → builtin.lookup(keys) → self.keymap.lookup(keys);
```

- 引く順は「拡張 → 組み込み → 全体」を勧める（emacs も minor mode が major より先）。利用者が `RET` を奪うこともできるが、それは利用者の責任
- `Lookup::Prefix` の扱いに注意: 拡張が `g d` を持ち、組み込みが `g` を持つときは、拡張のプレフィックスを優先する（いまの `lookup` の閉包と同じ考え）
- 大きさ: 小（30〜50 行＋テスト）。**この段は、comint に限らず差分・履歴・xref のバッファにも効く**（どのバッファにも拡張のキーを足せるようになる）

#### 段 1（小）: フック

`HOOKS`（`ext.rs:52`）に足す。どれも `ext_flush` で動かす（積んでから、コマンドの後とループで動かす。世代つき）。

| フック | 引数 | 積む場所 |
|---|---|---|
| `comint-start` | バッファ、プログラム名 | `comint_attach`（`comint.rs:241`） |
| `comint-input` | バッファ、送った入力 | `comint_send_input`（`comint.rs:606`）の末尾 |
| `comint-output` | バッファ、届いた文字列 | `comint_apply`（`comint.rs:350`）で `old != new` のとき |
| `comint-exit` | バッファ、終了コード（#f もあり） | `comint_exited`（`comint.rs:459`） |
| `comint-directory` | バッファ、パス | `comint_refresh` で OSC 7 が変わったとき |

注意:

- **`comint-output` は頻度が高い**。フックが 1 つも無ければ何も作らずに抜ける（`hooks.get("comint-output").is_none()`）。渡すのは「今回足した文字列」だけにし、画面の作り直しのぶん（同じ行が何度も）を渡さないようにする。費用は 1 回 3〜9 µs ＋ 文字列（§4-5 の計測）
- **`comint-input` は観測だけ**にする。いまの `add-hook!` は戻り値を見ない（`ext_call`、`ext.rs:1548`）ので、「書き換え」「取り消し」はフックでは表せない。書き換えたいなら段 0 ＋ 段 2 で `RET` を拡張のコマンドに差し替える方が軽い（§3-4 の例）
- 大きさ: 小〜中（150 行＋テスト）

#### 段 2（中）: ホスト API

```scheme
;; 調べる
(shell-buffer? b)            ;; comint のバッファか
(comint-running? b)          ;; 動いているか
(comint-program b)           ;; "pwsh"
(comint-exit-code b)         ;; 終了コード or #f
(comint-directory b)         ;; OSC 7 のフォルダ
(comint-input-start b)       ;; pmark の位置（Anchor でなく、そのときの位置）
(comint-input b)             ;; いまの入力
(comint-prompts b)           ;; プロンプトの終わりの位置のリスト
(comint-last-output b)       ;; (始め . 終わり) or #f

;; 変える・送る
(set-comint-input! b "ls -l")
(comint-send-input b)        ;; いまの RET と同じ（履歴にも入る）
(comint-send-string b "ls\r") ;; そのまま PTY へ（改行は呼ぶ側の責任）
(comint-send-control b #\c)  ;; C-c C-c と同じ
(comint-history b)           ;; 新しい順のリスト
(comint-add-history! b "…")
(start-shell! "*shell*<2>" '("pwsh" "-NoLogo") "C:/work")  ;; バッファを返す
```

注意:

- **出力の領域を Scheme が編集すると壊れる。** `comint_apply` は `live_start`〜`pmark` を毎回作り直すので、そこに `insert!` しても次の出力で消える。`insert!` / `delete-region!` / `replace-region!` は、comint のバッファでは **pmark より前を断る**のがよい（読み取り専用のバッファを断るのと同じ扱い。`ext.rs:1187`）
- **`put-face!` も、画面の出力に付けたものは消える。** 確定した出力（`live_start` より前）に付けたものは Anchor で残る。説明に書く
- `start-shell!` はプログラムを動かすので、**プロジェクトの init.scm（未信頼）からは断る**か、§5-10 の信頼モデルに従う。`run-process` が既にあるので新しい危険は増えないが、`shell.interactive` を「プログラムを動かす設定」として印を付けているのと揃える
- 大きさ: 中（300〜400 行）。`comint.rs` の `pub(super)` を `ext.rs` から使えるようにするだけのものが多い

#### 段 3（中）: shell-mode を同梱の拡張へ寄せる

バッファの一覧（§5-18）でやったのと同じ形。Rust に残すのは「PTY、VT、写し込み、pmark、プロンプトの位置、履歴のファイル」。Scheme に出すのは「キーの束縛と、その上の操作」。

```
runtime/scheme/syake/shell.scm
  (define-mode! "shell-mode" "Shell"
    '(("RET"     "shell-send-input")
      ("C-c C-c" "shell-interrupt")
      ("M-p"     "shell-previous-input")
      ("M-r"     "shell-history")
      ("C-c C-o" "shell-delete-output") ...))
```

- 利点: 利用者が `<設定>/scheme/syake/shell.scm` で丸ごと差し替えられる（`runtime/README.md` の仕組み）。「`M-r` を consult 風に変える」「`C-c C-e` で直前の出力をエージェントに送る」が設定だけで書ける
- 互換の注意: `Cmd::Comint*`（`keymap.rs:60-80`）を消すと、設定の `[keys]` に書いた名前が壊れる。**Rust のコマンドは薄い入口として残し**、拡張側は別名（`shell-*`）で定義して、既定のキーだけ拡張側に向ける（`DEFAULT_EXT`（`keymap.rs:527`）に `C-x C-b` を入れたのと同じやり方）
- `comint_delete_output` などの「画面の行を先に確定させる」処理（`comint_freeze`、`comint.rs:719`）は Rust に残す（VT の都合を知っている必要がある）
- 大きさ: 中（Scheme 300 行＋ Rust の入口の整理）

#### 段 4（作らない方がよい）: 出力の整形（preoutput filter）

emacs の `comint-preoutput-filter-functions` に当たるもの。**勧めない。** 画面の出力は毎回作り直すので、同じ行に何度も Scheme が走る（プロンプトの再描画だけで何十回）。やりたいことは、たいてい次で足りる。

- 色を足す → 確定した出力に `put-face!`（`comint-output` フックの中で）
- 長いコマンドの終わりを知らせる → `comint-output` か `comint-exit` フック
- エラーを拾って一覧にする → `comint-output` フックで別のバッファへ（`*Messages*` や loclist）

### 3-4. 段 0 ＋ 段 2 で書けるようになるもの（例）

```scheme
;; 入力を書き換えてから送る（エイリアス、危ないコマンドの確認）
(define-command! "shell-send-input" "入力をシェルに送る（確認つき）"
  (lambda ()
    (let* ([b (current-buffer)]
           [s (comint-input b)])
      (cond
        [(equal? s "ll") (set-comint-input! b "ls -l") (comint-send-input b)]
        [(string-contains? s "rm -rf")
         (y-or-n-p "本当に送る？" (lambda (yes) (when yes (comint-send-input b))))]
        [else (comint-send-input b)]))))

(define-mode! "my-shell-mode" "Shell" '(("RET" "shell-send-input")))
(add-hook! 'comint-start (lambda (b . _) (set-buffer-mode! b "my-shell-mode")))
```

### 3-5. シェルの段階まとめ

| 段 | 中身 | 大きさ | 備考 |
|---|---|---|---|
| **0** | comint（と diff / log / xref）でも拡張のモードのキーを引く | 小 | **前提。これ単体でも価値がある** |
| 1 | フック 5 つ（start / input / output / exit / directory） | 小〜中 | `comint-output` の頻度に注意 |
| 2 | ホスト API（調べる・送る・履歴・起こす） | 中 | 出力の領域の編集を断る規則が要る |
| 3 | `shell-mode` を同梱の拡張 `syake/shell.scm` へ | 中 | `[keys]` の互換に注意 |
| 4 | 出力の整形 | — | 作らない |

---

## 4. 2 つに共通の論点

1. **フックの名前を足す手続き。** `HOOKS`（`ext.rs:52`）は固定の配列で、`add-hook!` は名前が無ければ断る（親切なので良い作り）。足すときは配列と説明（§4-5）を同時に直す
2. **世代（era）と読み直し。** 拡張が持つもの（注記の関数、一致の述語、モードのキーマップ、フック）は、すべて Engine の世代で持ち、読み直したら捨てる。いまの `ui_faces` / `mode_line` / `modes` / `hooks` と同じ扱い
3. **壊れたときの逃げ道。** 「拡張のエラーで、組み込みの機能が使えなくなる」ことは避ける。モードラインの「エラーになったら組み込みに戻す」を、注記・一致・ミニバッファのキーにも当てる。`comint` の `RET` を拡張に渡す段 3 では、エラーのときに「組み込みの `comint-send-input` を動かす」のではなく、**エラーを出して何もしない**方が安全（二重に送らないため）
4. **TOML と Steel の境界**（§4-6）。値（候補の行数、履歴の数、プロンプトの正規表現、色を写すか）は TOML のまま。関数（候補の源、注記、一致、入力の書き換え）が Steel。いまの `shell.prompt_regexp` を Scheme の関数にはしない（出力の行ごとに呼ぶと高い）
5. **信頼モデル**（§5-10）。`start-shell!` はプログラムを動かす。いまも `run-process` があるので境界は変わらないが、プロジェクトの init.scm が未信頼なら読まない、という今の仕組みに素直に乗る
6. **テスト。** `editor/tests.rs` の「拡張」の節に `ext_ed` / `eval` / `mx` があるので、同じ形で足せる。comint は `comint_test_open`（`comint.rs:302`。PTY を使わない Session）があるので、フックとキーのテストは PTY 無しで書ける
7. **書き足す構想書。** §4-5 に「作った内容（ミニバッファの差し込み口）」「作った内容（comint の差し込み口）」を足し、§5-1 と §5-6 から参照する。§8 の C2（ホスト API の関数群）に追記

---

## 5. やるとしたらの順序（案）

いちばん費用が小さく、いちばん効くものから。

1. **段 0（シェル）: キーマップの連結**（小）。comint / diff / log / xref のどれにも拡張のキーを足せるようになる。ほかのどの段よりも先に入れる価値がある
2. **段 1（ミニバッファ）: `completing-read` の引数**（小）。拡張が「選ばせる UI」をまともに書けるようになる
3. **Rust の絞り込みの `Pattern` を先に作る**（小。Steel とは独立）。500 件で 0.40 → 0.07 ms
4. **段 1（シェル）: フック**（小〜中）
5. **段 2（ミニバッファ）: 注記の関数と、ミニバッファを読む API**（小〜中）
6. **段 2（シェル）: ホスト API**（中）
7. **段 3（ミニバッファ）: ミニバッファのキーマップ**（中）
8. **段 3（シェル）: `syake/shell.scm`**（中）
9. 段 4（ミニバッファ）: 候補の源と一致の型（中〜大。性能の線引きの後で）

1〜5 までで「ミニバッファと comint を Scheme から十分に触れる」状態になり、6 以降は「本体を Steel 主体にしていく」話になる。

---

## 6. 採用しない案

| 案 | 理由 |
|---|---|
| ミニバッファを丸ごと Scheme に | 打鍵のたびに Scheme が走る。ファイル名で 6〜7 ms。拡張が壊れると `C-x C-f` も使えなくなる |
| 一致の述語を、件数の上限なしに Scheme へ | 20,000 件で 5.9 ms。上限（2,000 件など）と Rust への落とし方を決めるなら可 |
| `shell.prompt_regexp` を Scheme の関数に | 出力の行ごとに呼ぶ。バーストで数千行 × 数 µs |
| comint の preoutput filter | 画面の行を毎回作り直すので、同じ行に何度も走る |
| ミニバッファを本物のバッファにする（方針 C） | 筋は良いが大工事。Phase 4 以降 |

---

## 7. 決めたいこと（利用者に聞きたいこと）

1. **どこまでを目標にするか。** 「拡張が自分の UI を作れればよい」（ミニバッファ段 1〜2、シェル段 0〜2）か、「組み込みの `C-x C-f` や `shell-mode` の動きまで差し替えたい」（段 3〜4）か
2. **キーを引く順。** 拡張のモードを組み込みの local（`SHELL_KEYS` など）より先に引くか、後にするか。先にすると `RET` を奪えるが、壊すこともできる
3. **一致の述語を Scheme に出すか。** 出すなら「候補 N 件まで」の N
4. **`shell-mode` を同梱の拡張に移すか。** 移すと設定で差し替えられるが、`Cmd::Comint*` の互換の面倒を見る必要がある
5. **ミニバッファの履歴をファイルに残すか**（いまはバックエンドを止めると消える。拡張が履歴を分けられるようにするなら、ついでに決めたい）

---

## 付録: 計測に使った一時のコード

`crates/syake-backend/src/editor/tests.rs` に `#[ignore]` のテストを 3 つ足して `cargo test -p syake-backend --release --lib 計測_… -- --ignored --nocapture` で動かし、**計測の後に元へ戻した**（コミットしていない）。

- Scheme 側: `init.scm` に候補を作る関数（`(range 0 n)` と `string-append`）、`string-contains?` の `filter`、`string-width` の `map` を定義し、`M-:` 経由で時間を測る
- Rust 側: `Comp::new` ＋ `Comp::refresh` をそのまま測るものと、`Pattern` を先に作って `find_in` だけを回すもの
- もう一度測るなら、同じ形で `ext_ed` / `eval` を使えばよい（`editor/tests.rs` の「拡張」の節）
