//! エディタの状態（最小の模型）と、Steel から呼べるホスト API。
//!
//! # 状態の置き場所
//! Steel に登録する Rust の関数は `Send + Sync + 'static` でなければならない（`sync` feature の有無によらない。
//! steel-core 0.8.3 の `SendSyncStatic` 境界）。そのため、`Rc<RefCell<_>>` を閉包で捕まえることはできない。
//!
//! この試作では、**エディタの状態を Steel の Engine と同じスレッドのスレッドローカル変数に置く**。
//! 登録する関数は何も捕まえず、呼ばれたときにスレッドローカル変数を参照する。
//! つまり「Steel のワーカースレッド ＝ 編集スレッド」（emacs と同じく、コマンドは編集スレッドで直列に動く）。
//! 比較のため、`Arc<Mutex<_>>` と「別スレッドへの要求と応答」で参照する関数も用意した（`install_bench_fns`）。

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use crop::Rope;
use steel::rerrs::{ErrorKind, SteelErr};
use steel::rvals::{Custom, SteelVal};
use steel::steel_vm::engine::Engine;
use steel::steel_vm::register_fn::RegisterFn;

/// 拡張コードに渡す位置のハンドル（Anchor の代わりの簡易版。寄り方つきで編集に追従する）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Marker(pub u32);
impl Custom for Marker {}

/// 登録されたコマンド（M-x やキーバインドから名前で呼ぶ）。
pub struct Command {
    pub doc: String,
    pub func: SteelVal,
}

pub struct Editor {
    pub rope: Rope,
    /// カーソル位置（バイトオフセット）
    pub point: usize,
    pub messages: Vec<String>,
    pub commands: BTreeMap<String, Command>,
    /// Marker の位置と寄り方（true = Right）
    markers: Vec<(usize, bool)>,
}

impl Editor {
    fn new() -> Self {
        Self {
            rope: Rope::new(),
            point: 0,
            messages: Vec::new(),
            commands: BTreeMap::new(),
            markers: Vec::new(),
        }
    }

    /// `range` を `text` で置き換え、Marker を追従させる（anchor-proto と同じ変換規則）。
    pub fn edit(&mut self, start: usize, end: usize, text: &str) {
        self.rope.replace(start..end, text);
        let (old_len, new_len) = (end - start, text.len());
        let transform = |pos: usize, right: bool| {
            if pos < start {
                pos
            } else if pos > end {
                pos - old_len + new_len
            } else if right {
                start + new_len
            } else {
                start
            }
        };
        for m in &mut self.markers {
            m.0 = transform(m.0, m.1);
        }
        self.point = transform(self.point, false);
    }

    pub fn line_count(&self) -> usize {
        self.rope.line_of_byte(self.rope.byte_len()) + 1
    }

    fn line_bounds(&self, pos: usize) -> (usize, usize) {
        let line = self.rope.line_of_byte(pos);
        let start = self.rope.byte_of_line(line);
        let end = if line + 1 < self.line_count() {
            self.rope.byte_of_line(line + 1) - 1
        } else {
            self.rope.byte_len()
        };
        (start, end)
    }

    /// Steel から渡された位置を検証する。負の数、範囲外、文字境界でない位置はエラー。
    fn pos(&self, n: isize) -> Result<usize, SteelErr> {
        if n < 0 || n as usize > self.rope.byte_len() {
            return Err(err(format!("位置 {n} はバッファの範囲外（0〜{}）", self.rope.byte_len())));
        }
        let p = n as usize;
        if !self.rope.is_char_boundary(p) {
            return Err(err(format!("位置 {n} は文字の境界ではない")));
        }
        Ok(p)
    }
}

fn err(msg: String) -> SteelErr {
    SteelErr::new(ErrorKind::Generic, msg)
}

thread_local! {
    static EDITOR: RefCell<Editor> = RefCell::new(Editor::new());
}

/// このスレッドのエディタ状態を使う。
pub fn with_editor<R>(f: impl FnOnce(&mut Editor) -> R) -> R {
    EDITOR.with(|e| f(&mut e.borrow_mut()))
}

/// 位置を Steel の整数にする。
fn int(p: usize) -> isize {
    p as isize
}

/// ホスト API を Engine に登録する。`cancel` はホスト関数（ネイティブコード）の中断用フラグ。
pub fn install(engine: &mut Engine, cancel: Arc<AtomicBool>) {
    engine.register_type::<Marker>("marker?");

    // --- 位置とカーソル
    engine.register_fn("point", || with_editor(|e| int(e.point)));
    engine.register_fn("point-min", || 0isize);
    engine.register_fn("point-max", || with_editor(|e| int(e.rope.byte_len())));
    engine.register_fn("goto-char", |n: isize| -> Result<isize, SteelErr> {
        with_editor(|e| {
            e.point = e.pos(n)?;
            Ok(n)
        })
    });
    engine.register_fn("line-count", || with_editor(|e| int(e.line_count())));
    engine.register_fn("line-beginning-position", || with_editor(|e| int(e.line_bounds(e.point).0)));
    engine.register_fn("line-end-position", || with_editor(|e| int(e.line_bounds(e.point).1)));

    // --- テキストの取得と編集
    engine.register_fn("insert", |text: String| {
        with_editor(|e| {
            let p = e.point;
            e.edit(p, p, &text);
            e.point = p + text.len();
        })
    });
    engine.register_fn("delete-region", |s: isize, t: isize| -> Result<(), SteelErr> {
        with_editor(|e| {
            let (a, b) = (e.pos(s)?, e.pos(t)?);
            let (a, b) = (a.min(b), a.max(b));
            e.edit(a, b, "");
            Ok(())
        })
    });
    engine.register_fn("buffer-substring", |s: isize, t: isize| -> Result<String, SteelErr> {
        with_editor(|e| {
            let (a, b) = (e.pos(s)?, e.pos(t)?);
            Ok(e.rope.byte_slice(a.min(b)..a.max(b)).to_string())
        })
    });
    engine.register_fn("buffer-string", || with_editor(|e| e.rope.to_string()));
    engine.register_fn("search-forward", |needle: String| -> SteelVal {
        with_editor(|e| {
            let rest = e.rope.byte_slice(e.point..).to_string();
            match rest.find(&needle) {
                Some(i) => {
                    e.point += i + needle.len();
                    SteelVal::IntV(int(e.point))
                }
                None => SteelVal::BoolV(false),
            }
        })
    });
    engine.register_fn("message", |text: String| with_editor(|e| e.messages.push(text)));

    // --- Marker（位置のハンドル）
    engine.register_fn("make-marker", |n: isize, right: bool| -> Result<Marker, SteelErr> {
        with_editor(|e| {
            let p = e.pos(n)?;
            e.markers.push((p, right));
            Ok(Marker(e.markers.len() as u32 - 1))
        })
    });
    engine.register_fn("marker-position", |m: Marker| with_editor(|e| int(e.markers[m.0 as usize].0)));

    // --- コマンドの登録（ホスト側の表に名前で登録し、呼ぶたびに名前で引く）
    engine.register_fn("define-command!", |name: String, doc: String, func: SteelVal| {
        with_editor(|e| {
            e.commands.insert(name, Command { doc, func });
        })
    });

    // --- 時間のかかるネイティブ関数（中断の検証用）
    // 中断フラグを確認するもの
    let c = cancel.clone();
    engine.register_fn("host-busy", move |ms: isize| -> Result<(), SteelErr> {
        let until = Instant::now() + Duration::from_millis(ms.max(0) as u64);
        while Instant::now() < until {
            if c.load(Ordering::Relaxed) {
                return Err(err("host-busy: 中断された".into()));
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        Ok(())
    });
    // 中断フラグを確認しないもの
    engine.register_fn("host-busy-uncancellable", |ms: isize| {
        std::thread::sleep(Duration::from_millis(ms.max(0) as u64));
    });
}

/// ホスト関数の呼び出しの費用を比べるための関数。
/// - `noop`: 何もしない（呼び出しそのものの費用）
/// - `point`: スレッドローカル変数から読む（`install` で登録済み）
/// - `point-mutex`: `Arc<Mutex<_>>` から読む
/// - `point-remote`: 別スレッドに要求を送り、応答を待つ（編集状態が別スレッドにある構成の模型）
pub fn install_bench_fns(engine: &mut Engine) {
    engine.register_fn("noop", || 0isize);

    let shared = Arc::new(Mutex::new(0isize));
    engine.register_fn("point-mutex", move || *shared.lock().unwrap());

    let (req_tx, req_rx) = mpsc::channel::<mpsc::SyncSender<isize>>();
    std::thread::spawn(move || {
        for reply in req_rx {
            let _ = reply.send(0);
        }
    });
    let req_tx = Mutex::new(req_tx);
    engine.register_fn("point-remote", move || {
        let (tx, rx) = mpsc::sync_channel(1);
        req_tx.lock().unwrap().send(tx).unwrap();
        rx.recv().unwrap()
    });
}
