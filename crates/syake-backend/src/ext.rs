//! 拡張言語 Steel の Engine（docs/concept-r4.md §4-5）。エディタに触れる部分（ホスト API、読み込み、
//! コマンド）は [`crate::editor`] の `ext` に置く。
//!
//! - Engine は裏のスレッドで作り（`Engine::new()` は 115〜181 ms かかる）、編集スレッドに渡して、そこで動かす
//!   （steel-core の `sync` feature。2026-12-20 に決めた）。拡張のファイルを読み直すときも、新しい Engine を作る
//! - C-g: 接続の読み取りタスクが [`Ctl::interrupt`] を呼ぶ。編集スレッドで Steel を動かしている間だけ、
//!   Steel の VM を止める。「動いているかの確かめ」と「止める」は、動かし始めと終わりと同じロックの中で行う
//!   （終わった呼び出しへの中断が、次の呼び出しに当たらない。スパイクで確かめた規則）

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use steel::steel_vm::ThreadStateController;
pub use steel::steel_vm::engine::Engine;

/// Engine を作るスレッドのスタック（Steel のコンパイラは再帰が深い）
const BUILD_STACK: usize = 16 * 1024 * 1024;

/// 編集スレッドの Steel の呼び出しと、C-g（読み取りタスク）の間の取り決め
#[derive(Default)]
pub struct Ctl {
    inner: Mutex<CtlInner>,
    /// 中断された（長くかかるホスト関数が、途中で確かめる）
    cancel: AtomicBool,
}

#[derive(Default)]
struct CtlInner {
    /// いま Steel を動かしているなら、その Engine の止め方
    running: Option<ThreadStateController>,
    /// 動かしている間に C-g を受けた（クライアント、C-g の番号）
    interrupted: Option<(u32, u64)>,
}

impl Ctl {
    /// Steel を動かし始める（編集スレッド）
    pub fn begin(&self, c: ThreadStateController) {
        let mut g = self.inner.lock().expect("ロックできる");
        c.resume();
        g.running = Some(c);
        g.interrupted = None;
        self.cancel.store(false, Ordering::SeqCst);
    }

    /// 動かし終えた（編集スレッド）。C-g で止めたなら、そのクライアントと番号を返す
    pub fn end(&self) -> Option<(u32, u64)> {
        let mut g = self.inner.lock().expect("ロックできる");
        g.running = None;
        self.cancel.store(false, Ordering::SeqCst);
        g.interrupted.take()
    }

    /// C-g（読み取りタスク）。Steel を動かしていれば止めて true を返す
    pub fn interrupt(&self, client: u32, seq: u64) -> bool {
        let mut g = self.inner.lock().expect("ロックできる");
        let Some(c) = &g.running else { return false };
        c.interrupt();
        self.cancel.store(true, Ordering::SeqCst);
        g.interrupted = Some((client, seq));
        true
    }

    /// 中断されたか（長くかかるホスト関数が確かめる）
    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }
}

/// Engine を裏のスレッドで作る。`prepare` でホスト API を登録し、できたら `done` に渡す
pub fn build_in_background(
    prepare: fn(&mut Engine) -> Result<(), String>,
    done: impl FnOnce(Result<Engine, String>) + Send + 'static,
) {
    let r = std::thread::Builder::new().name("steel-build".into()).stack_size(BUILD_STACK).spawn(move || {
        done(build(prepare));
    });
    if let Err(e) = r {
        log!("拡張の Engine を作るスレッドを起動できない: {e}");
    }
}

/// Engine を作る（いまのスレッドで）
pub fn build(prepare: fn(&mut Engine) -> Result<(), String>) -> Result<Engine, String> {
    let mut e = Engine::new();
    prepare(&mut e)?;
    Ok(e)
}

/// Engine は `sync` feature なのでスレッドをまたいで渡せる（渡せなくなったらコンパイルで気づく）
const _: fn() = || {
    fn send<T: Send>() {}
    send::<Engine>();
    send::<Arc<Ctl>>();
};
