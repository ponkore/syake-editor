# steel の Scheme 実行を TUI 側から割り込み中断する

- 調査日: 2026-12-11
- 対象: steel v0.8.3 / commit `b4c8eb61`
- 目的: steel を TUI アプリに組み込み、Ctrl-C 等の契機で Scheme の実行を中断する

## 結論

**できる。** 専用の公開 API が既に存在する。
`Engine::get_thread_state_controller()` で `ThreadStateController` を取得して TUI 側に渡し、
中断させたいタイミングで `.interrupt()` を呼ぶ。

`ThreadStateController` は内部が `Arc<AtomicBool>` + `Arc<AtomicCell<ThreadState>>` なので
`Clone + Send + Sync`。`Engine` 本体をスレッド間で動かす必要はない。

```rust
use steel::steel_vm::{engine::Engine, ThreadStateController};
```

## 仕組み

VM はバイトコード実行ループの**毎命令の先頭**でフラグをチェックしている。

| 場所 | 内容 |
|---|---|
| `crates/steel-core/src/steel_vm/vm.rs:2535` | 実行ループ先頭の `self.safepoint_or_interrupt()?` |
| `crates/steel-core/src/steel_vm/vm.rs:1792` | `safepoint_or_interrupt()` 本体。`ThreadState::Interrupted` なら `stop!(Generic => "Thread: {:?} - Interrupted by user")` で `SteelErr` を発生させスタックを巻き戻す |
| `crates/steel-core/src/steel_vm/vm.rs:463`| `ThreadStateController` 本体（`interrupt` / `suspend` / `resume` / `pause_for_safepoint`） |
| `crates/steel-core/src/steel_vm/vm.rs:316` | `ThreadState` enum（`Running` / `Interrupted` / `Suspended` / `PausedAtSafepoint`） |
| `crates/steel-core/src/steel_vm/engine.rs:1582` | `Engine::get_thread_state_controller()` |

feature フラグによるゲートは無く**常に有効**。
（`Cargo.toml` に `interrupt` という feature 名はあるが、現在どこもゲートしていない残骸。
`grep -rn 'feature = "interrupt"'` → ヒット 0 件）

## リポジトリ内の参考実装

1. **`crates/steel-repl/src/repl.rs:295-320`** — Ctrl-C で中断する実装そのもの
2. **`crates/steel-core/src/steel_vm/interrupt.rs`** — タイムアウトで自動中断する `InterruptHandler`。
   「別スレッドから `ThreadStateController` を叩く」最小パターン。これを TUI のキーイベント駆動に
   置き換えるのが一番手数が少ない

REPL 側の該当コード:

```rust
let safepoint = self.vm.get_thread_state_controller();
let ctrlc_safepoint = safepoint.clone();

ctrlc::set_handler(move || {
    ctrlc_safepoint.clone().interrupt();
}).unwrap();

let clear_interrupted = move || { safepoint.resume(); };
```

## 動作検証

デフォルト feature（= `sync` なし）/ Windows で既存テストを実行し、両方 pass。

```
$ cargo test -p steel-core --lib steel_vm::interrupt
test steel_vm::interrupt::check_engine_does_not_timeout ... ok
test steel_vm::interrupt::check_engine_timeout_infinite_loop ... ok
test result: ok. 2 passed; 0 failed
```

- `check_engine_timeout_infinite_loop`: `(define (loop) (loop)) (loop)` を別スレッドからの
  `controller.interrupt()` で止め `res.is_err()` を確認 → **純粋な Scheme の無限ループは確実に中断できる**
- `check_engine_does_not_timeout`: 割り込み機構が有効でも正常な実行を誤って殺さないことを確認

## TUI への組み込み（推奨構成）

TUI は描画を止めたくないので、**Engine を専用ワーカースレッドに置く**構成が素直。

```rust
use steel::steel_vm::{engine::Engine, ThreadStateController};
use std::sync::mpsc;

enum Job { Eval(String) }

// --- ワーカースレッド側 ---
let (job_tx, job_rx) = mpsc::channel::<Job>();
let (res_tx, res_rx) = mpsc::channel::<Result<String, String>>();
let (ctrl_tx, ctrl_rx) = mpsc::channel::<ThreadStateController>();

std::thread::spawn(move || {
    let mut engine = Engine::new();
    ctrl_tx.send(engine.get_thread_state_controller()).unwrap();

    for Job::Eval(src) in job_rx {
        // 重要: 前回の割り込み状態を必ずクリアしてから走らせる
        engine.get_thread_state_controller().resume();

        let out = engine.compile_and_run_raw_program(src)
            .map(|vs| format!("{:?}", vs))
            .map_err(|e| e.to_string());
        let _ = res_tx.send(out);
    }
});

let controller = ctrl_rx.recv().unwrap();

// --- TUI のイベントループ側 ---
// crossterm などで Ctrl-C を拾ったら
controller.interrupt();   // → Scheme 側が Err("... Interrupted by user") で返る
```

`controller.interrupt()` はノンブロッキングで戻り値も待たない。
Scheme 側の実行は `Err` として返るので、TUI はそれを「中断されました」と表示すればよい。
エラー時に VM 内部のスタックはクリアされる（`vm.rs:1243`, `vm.rs:1253`）ので、
**同じ Engine をそのまま次の評価に再利用できる**。

## 注意点（実用上の肝）

### `resume()` が必須
`interrupt()` すると `paused` フラグが立ったままになる。クリアせずに次を実行すると**即座にエラー**。
REPL の `clear_interrupted()` がこれに相当。
逆に「実行が返ってくるまでは `resume()` しない」ことも重要（下記の例外ハンドラの項を参照）。

### Engine を別スレッドに置くなら `sync` feature が必要
デフォルトの steel は内部が `Rc`/`RefCell`（`crates/steel-core/src/gc.rs:43-59`）なので
`Engine` は `!Send`。ワーカースレッド構成にするなら `features = ["sync"]`。
`ThreadStateController` 自体はどちらの構成でも `Send + Sync`。

### ネイティブコード中は割り込めない
チェックは opcode 境界のみ。Rust 側の組み込み関数や FFI 呼び出しの内部でブロックしている間
（ソケット read、`thread-join!`、巨大なリスト構築など）は中断されない。
長時間ブロックし得る関数を自分で `register_fn` するなら、**関数側にもキャンセルフラグを見る仕組みを入れる**必要がある。

### Scheme 側の例外ハンドラ
割り込みは通常の `SteelErr` なので、理屈上 Scheme の例外ハンドラに捕まり得る
（`vm.rs:1200` 付近でハンドラを探している）。
ただし `paused` が立ったままなのでハンドラ本体の実行中に再度割り込まれ、結果として外へ抜ける。
だからこそ「返ってくるまで `resume()` しない」のが重要。

### `Engine::with_interrupted(Arc<AtomicBool>)` は使わない
フィールドに保存されるだけで、現在どこからも読まれていない（`vm.rs:408`, `vm.rs:930`）。
実質デッド API。

### Engine をメインスレッドに置く場合
TUI がブロックする箇所（キー入力待ちなど）を `engine.enter_safepoint(|| ...)` で囲む
（`engine.rs:247`）。Scheme 側から `spawn-thread!` されたスレッドの GC セーフポイントが
止まらなくなる。REPL も同じ理由で `repl.rs:331` でそうしている。

## 補足: Scheme レベルの API

Scheme から spawn したスレッドを Scheme 側で止めることもできる
（`crates/steel-core/src/steel_vm/vm/threads.rs:124-152`）。

- `(thread-interrupt handle)`
- `(thread-suspend handle)`
- `(thread-resume handle)`

いずれもドキュメントコメントに *"this will not interrupt any native code"* と明記されている。
