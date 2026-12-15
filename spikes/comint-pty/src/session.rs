//! シェルを PTY（Windows は ConPTY）で動かし、出力を libghostty-vt で解釈する。
//!
//! - 読みのスレッド（et-pty）が出力を受けるたびに、端末（`Mutex<Terminal>`）へ渡す
//! - 端末からの応答（DA・CPR など）は PTY に書き戻す。PTY ができる前に届いた応答は溜めておき、後で書く
//! - OSC 133;D（コマンドの終わり）は終了コードと一緒に記録する
//!
//! ロックの順番: 端末 → 状態。状態のロックを持ったまま端末のロックを取らない。

use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use et_pty::{ExitStatus, Pty, PtyOptions, PtyWriter};
use et_vt::{Effects, Terminal};

use crate::shells::ShellSpec;
use crate::transcript::{self, Committer, Mark, RowData};

/// 端末と、確定した行の写し。同じロックで守る
pub struct Vt {
    pub term: Terminal,
    pub committer: Committer,
}

#[derive(Default)]
struct WriterSlot {
    writer: Option<PtyWriter>,
    pending: Vec<u8>,
}

pub struct State {
    pub last_output: Instant,
    pub bytes: u64,
    /// OSC 133;D を受けた順の終了コード（知らされなければ None）
    pub command_ends: Vec<Option<i32>>,
    pub exited: Option<ExitStatus>,
}

struct Shared {
    state: Mutex<State>,
    cv: Condvar,
}

struct Fx {
    slot: Arc<Mutex<WriterSlot>>,
    shared: Arc<Shared>,
}

impl Effects for Fx {
    fn write_pty(&mut self, data: &[u8]) {
        let mut s = self.slot.lock().unwrap();
        match &s.writer {
            Some(w) => {
                w.write(data);
            }
            None => s.pending.extend_from_slice(data),
        }
    }
    fn command_end(&mut self, exit_code: Option<i32>) {
        self.shared.state.lock().unwrap().command_ends.push(exit_code);
    }
}

pub struct Session {
    pty: Pty,
    vt: Arc<Mutex<Vt>>,
    shared: Arc<Shared>,
    pub cols: u16,
    pub rows: u16,
    /// どの PTY で動いているか（Windows では再配布版の ConPTY か OS 同梱か）
    pub pty_kind: String,
    pub warnings: Vec<String>,
}

/// Windows: 再配布版の conpty.dll を探す場所。`SYAKE_CONPTY_DIR` → EmbTerm の vendor/conpty → exe の隣
fn conpty_search() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = Vec::new();
    if let Some(d) = std::env::var_os("SYAKE_CONPTY_DIR") {
        if d.is_empty() {
            // 空にすると OS 同梱の ConPTY だけを使う
            return Vec::new();
        }
        v.push(d.into());
    }
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    v.push(root.join("vendor/conpty"));
    v.push(root.join("../../../EmbTerm/vendor/conpty"));
    v.push(root.join("../../EmbTerm/vendor/conpty"));
    v.extend(et_pty::default_conpty_search(None));
    v
}

impl Session {
    pub fn spawn(spec: &ShellSpec, cols: u16, rows: u16) -> std::io::Result<Session> {
        let shared = Arc::new(Shared {
            state: Mutex::new(State { last_output: Instant::now(), bytes: 0, command_ends: Vec::new(), exited: None }),
            cv: Condvar::new(),
        });
        let slot = Arc::new(Mutex::new(WriterSlot::default()));
        let term = Terminal::new(cols, rows, Box::new(Fx { slot: slot.clone(), shared: shared.clone() }))
            .map_err(|e| std::io::Error::other(format!("libghostty-vt: {e}")))?;
        let vt = Arc::new(Mutex::new(Vt { term, committer: Committer::default() }));

        let mut env: Vec<(OsString, Option<OsString>)> = et_pty::terminal_env();
        env.push(("TERM_PROGRAM".into(), Some("syake-comint-spike".into())));
        env.extend(spec.env.iter().cloned());
        let opts = PtyOptions {
            argv: spec.argv.clone(),
            cwd: None,
            env,
            cols,
            rows,
            conpty_search: conpty_search(),
            flags: 0,
        };

        let (v, sh) = (vt.clone(), shared.clone());
        let sh2 = shared.clone();
        let pty = Pty::spawn(
            &opts,
            move |data| {
                {
                    let mut g = v.lock().unwrap();
                    let vt = &mut *g;
                    vt.term.vt_write(data);
                    vt.committer.update(&vt.term, rows);
                }
                {
                    let mut s = sh.state.lock().unwrap();
                    s.bytes += data.len() as u64;
                    s.last_output = Instant::now();
                }
                sh.cv.notify_all();
            },
            move |status| {
                sh2.state.lock().unwrap().exited = Some(status);
                sh2.cv.notify_all();
            },
        )?;
        {
            let mut s = slot.lock().unwrap();
            let w = pty.writer();
            if !s.pending.is_empty() {
                w.write(&std::mem::take(&mut s.pending));
            }
            s.writer = Some(w);
        }
        let pty_kind = pty.kind().to_string();
        let warnings = pty.warnings().to_vec();
        Ok(Session { pty, vt, shared, cols, rows, pty_kind, warnings })
    }

    /// バイト列をそのまま送る（キー入力に相当）
    pub fn send(&self, data: &[u8]) {
        self.pty.write(data);
    }

    /// 1 行を入力して Enter を押す（comint の「入力を確定して送る」）
    pub fn send_line(&self, line: &str) {
        let mut b = line.as_bytes().to_vec();
        b.push(b'\r');
        self.send(&b);
    }

    /// Ctrl-C を送る
    pub fn interrupt(&self) {
        self.send(b"\x03");
    }

    pub fn with_term<R>(&self, f: impl FnOnce(&Terminal) -> R) -> R {
        f(&self.vt.lock().unwrap().term)
    }

    pub fn with_vt<R>(&self, f: impl FnOnce(&Vt) -> R) -> R {
        f(&self.vt.lock().unwrap())
    }

    /// 確定した行 ＋ 今の画面の行
    pub fn rows(&self) -> Vec<RowData> {
        self.with_vt(|v| v.committer.all_rows(&v.term))
    }

    pub fn mark(&self) -> Mark {
        self.with_vt(|v| transcript::mark(&v.term, &v.committer, self.rows))
    }

    pub fn with_state<R>(&self, f: impl FnOnce(&State) -> R) -> R {
        f(&self.shared.state.lock().unwrap())
    }

    /// 最後の出力から `d` 以上たったか
    pub fn idle_for(&self, d: Duration) -> bool {
        self.with_state(|s| s.last_output.elapsed() >= d)
    }

    pub fn command_end_count(&self) -> usize {
        self.with_state(|s| s.command_ends.len())
    }

    /// 出力が `quiet` の間止まるまで待つ。`timeout` を過ぎたら false
    pub fn wait_idle(&self, quiet: Duration, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut s = self.shared.state.lock().unwrap();
        loop {
            let now = Instant::now();
            let since = now.duration_since(s.last_output);
            if since >= quiet || s.exited.is_some() {
                return true;
            }
            if now >= deadline {
                return false;
            }
            let wait = (quiet - since).min(deadline - now);
            s = self.shared.cv.wait_timeout(s, wait).unwrap().0;
        }
    }

    /// 条件が満たされるまで待つ（出力が届くたびに確かめる）。`timeout` を過ぎたら false
    pub fn wait_until(&self, timeout: Duration, mut cond: impl FnMut(&Session) -> bool) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            if cond(self) {
                return true;
            }
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            let s = self.shared.state.lock().unwrap();
            if s.exited.is_some() {
                drop(s);
                return cond(self);
            }
            let _ = self.shared.cv.wait_timeout(s, (deadline - now).min(Duration::from_millis(50))).unwrap();
        }
    }

    /// OSC 133;D が `after` 個より多く届くまで待ち、届いた終了コードを返す
    pub fn wait_command_end(&self, after: usize, timeout: Duration) -> Option<Option<i32>> {
        let ok = self.wait_until(timeout, |s| s.command_end_count() > after);
        ok.then(|| self.with_state(|s| s.command_ends[after]))
    }

    /// 確定した行を含む全文。折り返しはつなぐ
    pub fn transcript_text(&self) -> String {
        let rows = self.rows();
        transcript::join_rows(&rows, 0, rows.len())
    }

    pub fn exited(&self) -> bool {
        self.with_state(|s| s.exited.is_some())
    }

    pub fn close(&mut self) {
        let _ = self.pty.close(Duration::from_millis(500));
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.close();
    }
}
