//! M-x shell（comint 風のシェル。docs/concept-r4.md §5-6）。
//!
//! - シェルは PTY（Windows は ConPTY）で動かし、出力は libghostty-vt で解釈する（`crate::comint`）。シェルの行編集の
//!   カーソル移動や再描画は端末が吸収し、バッファには端末に見えている文字を写す
//! - バッファは 3 つに分かれる:
//!   1. 確定した出力（画面から押し出された行。もう書き換わらない）
//!   2. 画面の出力（`live_start`〜`pmark`。出力が届くたびに、端末の画面から作り直す。カーソルの行はカーソルの桁まで）
//!   3. 入力（`pmark`〜末尾）。利用者がエディタで編集し、RET で「行 ＋ CR」を送る
//! - 送った入力は「画面の出力」の側に入れる（シェルがエコーしたものに置き換わる）。入力の履歴は、送った文字列を
//!   記録する（シェルのエコーは使わない）
//! - OSC 133 の印（シェル統合）で、行ごとにプロンプトの終わりを覚える（C-a、C-c C-p / C-c C-n、前の行で RET）
//! - 出力の編集は undo に残さない（出力が届くと undo の記録を捨てる。M-& と同じ）

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use syake_buffer::{AnchorId, AnchorSetId, Bias, Buffer};

use super::Editor;
use crate::comint::{self, Row, Session, Snapshot, SpawnReq, Wake};

pub(super) const SHELL: &str = "*shell*";

type R = Result<(), String>;

/// プロセスの状態（モードラインに出す）
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Status {
    Run,
    Exit(Option<u32>),
}

/// comint のバッファの状態
pub(super) struct ShellBuf {
    /// 動いているシェル（終わったら None）
    session: Option<Session>,
    program: String,
    status: Status,
    set: AnchorSetId,
    /// 画面の出力の始まり
    live_start: AnchorId,
    /// 入力の始まり（emacs の process-mark）
    pmark: AnchorId,
    /// 確定した出力の、プロンプトの終わり（入力の始まり）
    prompts: Vec<AnchorId>,
    /// 画面の出力の、プロンプトの終わり（`live_start` からのバイト数）
    live_prompts: Vec<usize>,
    /// 確定したが、論理行が画面の行へ続いている（折り返している）行
    pending: Vec<Row>,
    /// 送った入力
    history: Vec<String>,
    /// M-p / M-n で選んでいる履歴の位置
    hist_pos: Option<usize>,
    /// シェルのカレントディレクトリ（OSC 7）
    pub(super) dir: Option<PathBuf>,
}

/// 共通の先頭（文字の境界まで）のバイト数
fn common_prefix(a: &str, b: &str) -> usize {
    let mut n = 0;
    for ((i, x), y) in a.char_indices().zip(b.chars()) {
        if x != y {
            return i;
        }
        n = i + x.len_utf8();
    }
    n
}

/// 行をつなぐ。折り返した行は改行を入れずに続ける。`terminate` なら最後の行にも改行を付ける。
/// プロンプトの終わりの位置（つないだテキストの中のバイト数）も返す
fn join_rows(rows: &[Row], terminate: bool) -> (String, Vec<usize>) {
    let mut text = String::new();
    let mut prompts = Vec::new();
    for (i, r) in rows.iter().enumerate() {
        if r.prompt_cols > 0 {
            prompts.push(text.len() + comint::byte_at_col(&r.text, r.prompt_cols as usize));
        }
        text.push_str(&r.text);
        if !r.wraps && (terminate || i + 1 < rows.len()) {
            text.push('\n');
        }
    }
    (text, prompts)
}

impl Editor {
    /// 出力が届いたら起こしてもらう口（lib.rs が設定する）
    pub fn set_comint_wake(&mut self, wake: Wake) {
        self.comint_wake = Some(wake);
    }

    /// シェルのスレッドに渡す口（起こすのは、前に起こしてから poll_comint を呼ぶまでに 1 回だけ）
    fn comint_wake_fn(&self) -> Wake {
        let pending = self.comint_pending.clone();
        let wake = self.comint_wake.clone();
        Arc::new(move || {
            if !pending.swap(true, Ordering::SeqCst)
                && let Some(w) = &wake
            {
                w();
            }
        })
    }

    /// ウィンドウに合わせた端末の大きさ。幅は 1 桁減らす（端末の幅いっぱいの行が、エディタで折り返さないように）
    pub(super) fn comint_size(&self, id: u32) -> (u16, u16) {
        let cols = self.term_cols(id).saturating_sub(1).clamp(10, 1000);
        let rows = self.views[&id].text_rows().clamp(2, 500);
        (cols as u16, rows as u16)
    }

    /// M-x shell。*shell* があれば表示し（シェルが終わっていれば起動し直す）、無ければ作る。`new`（C-u）なら新しく作る
    pub(super) fn shell(&mut self, id: u32, new: bool) -> R {
        let existing = self.buffer_by_name(SHELL).filter(|b| self.bufs[b].comint.is_some());
        let b = match existing {
            Some(b) if !new => b,
            _ => {
                let b = self.create_buffer(SHELL, Buffer::new());
                if let Err(e) = self.comint_start(id, b) {
                    self.kill_buffer_now(b);
                    return Err(e);
                }
                self.switch_to(id, b);
                return Ok(());
            }
        };
        self.switch_to(id, b);
        if self.bufs[&b].comint.as_ref().is_some_and(|c| c.session.is_none()) {
            self.comint_start(id, b)?;
        }
        let end = self.bufs[&b].buf.len_bytes();
        self.set_point(id, end);
        self.recenter_if_needed(id, end);
        Ok(())
    }

    /// シェルを起動して、バッファ `b` につなぐ
    fn comint_start(&mut self, id: u32, b: u32) -> R {
        let program = match &self.global.shell_interactive {
            p if p.is_empty() => comint::default_program(),
            p => p.clone(),
        };
        let cwd =
            self.bufs[&b].comint.as_ref().and_then(|c| c.dir.clone()).unwrap_or_else(|| self.default_directory(id));
        let (cols, rows) = self.comint_size(id);
        let (argv, mut env) = comint::launch(&program, &self.comint_files)
            .map_err(|e| format!("シェル統合のファイルを {} に書けない: {e}", self.comint_files.display()))?;
        env.extend(self.comint_env.iter().cloned());
        let req = SpawnReq { argv, env, cwd: cwd.clone(), cols, rows };
        let session =
            Session::spawn(req, self.comint_wake_fn()).map_err(|e| format!("{program} を起動できない: {e}"))?;
        self.log_message(&format!("シェル {program} を起動した（{}）", cwd.display()));
        self.comint_attach(b, session, program, cwd);
        Ok(())
    }

    /// シェルをバッファにつなぐ（起動し直すときは、履歴と確定した出力を残す）
    pub(super) fn comint_attach(&mut self, b: u32, session: Session, program: String, dir: PathBuf) {
        let e = self.bufs.get_mut(&b).expect("ある");
        let end = e.buf.len_bytes();
        match &mut e.comint {
            Some(c) => {
                e.buf.move_anchor(c.set, c.live_start, end);
                e.buf.move_anchor(c.set, c.pmark, end);
                c.session = Some(session);
                c.program = program;
                c.status = Status::Run;
                c.live_prompts.clear();
                c.pending.clear();
                c.hist_pos = None;
            }
            None => {
                let set = e.buf.add_anchor_set();
                let live_start = e.buf.create_anchor(set, end, Bias::Left);
                let pmark = e.buf.create_anchor(set, end, Bias::Left);
                e.comint = Some(ShellBuf {
                    session: Some(session),
                    program,
                    status: Status::Run,
                    set,
                    live_start,
                    pmark,
                    prompts: Vec::new(),
                    live_prompts: Vec::new(),
                    pending: Vec::new(),
                    history: Vec::new(),
                    hist_pos: None,
                    dir: Some(dir),
                });
            }
        }
        // 最初のプロンプトが来る前に、もう出力が溜まっているかもしれない
        self.comint_refresh(b);
    }

    /// テスト: PTY を使わないシェルの *shell* を作って表示する
    #[cfg(test)]
    pub(super) fn comint_test_open(&mut self, id: u32, session: Session) -> u32 {
        let b = self.create_buffer(SHELL, Buffer::new());
        let dir = self.default_dir.clone();
        self.comint_attach(b, session, "test".into(), dir);
        self.switch_to(id, b);
        b
    }

    /// テスト: シェル（Session）を見る
    #[cfg(test)]
    pub(super) fn comint_session(&self, b: u32) -> Option<&Session> {
        self.bufs[&b].comint.as_ref()?.session.as_ref()
    }

    /// シェルから届いたものを、バッファに写す（lib.rs が、起こされたときに呼ぶ）
    pub fn poll_comint(&mut self) {
        self.comint_pending.store(false, Ordering::SeqCst);
        let bufs: Vec<u32> = self
            .bufs
            .iter()
            .filter(|(_, e)| e.comint.as_ref().is_some_and(|c| c.session.is_some()))
            .map(|(b, _)| *b)
            .collect();
        for b in bufs {
            self.comint_refresh(b);
        }
    }

    fn comint_refresh(&mut self, b: u32) {
        let Some(s) = self.bufs[&b].comint.as_ref().and_then(|c| c.session.as_ref()) else { return };
        // 終わったかを先に見る（終わりは、出力を読み終えてから知らされる。後で見ると、最後の出力を取りこぼす）
        let (pwd, exited) = {
            let i = s.info.lock().expect("毒されない");
            (i.pwd.clone(), i.exited)
        };
        let snap = s.vt.lock().expect("毒されない").snapshot();
        if let Some(p) = pwd.and_then(|u| comint::pwd_path(&u)) {
            self.bufs.get_mut(&b).expect("ある").comint.as_mut().expect("ある").dir = Some(p);
        }
        if let Some(snap) = snap {
            self.comint_apply(b, snap);
        }
        if let Some(status) = exited {
            self.comint_exited(b, status.code);
        }
    }

    /// 端末の行をバッファに写す
    fn comint_apply(&mut self, b: u32, snap: Snapshot) {
        let e = self.bufs.get_mut(&b).expect("ある");
        let c = e.comint.as_mut().expect("comint のバッファ");
        // 確定した行のうち、論理行が終わっているもの（折り返して画面の行へ続くものは、まだ足さない）
        let mut rows = std::mem::take(&mut c.pending);
        rows.extend(snap.committed);
        let done = rows.iter().rposition(|r| !r.wraps).map_or(0, |i| i + 1);
        c.pending = rows.split_off(done);
        let (committed, committed_prompts) = join_rows(&rows, true);
        let live_rows: Vec<Row> =
            if snap.alternate { snap.live } else { c.pending.iter().cloned().chain(snap.live).collect() };
        let (live, live_prompts) = join_rows(&live_rows, false);
        let ls = e.buf.anchor(c.set, c.live_start);
        let pm = e.buf.anchor(c.set, c.pmark);
        let new = committed.clone() + &live;
        let old = e.buf.slice(ls..pm);
        let new_ls = ls + committed.len();
        let new_pm = ls + new.len();
        let (set, live_start, pmark) = (c.set, c.live_start, c.pmark);
        c.live_prompts = live_prompts;
        if old != new {
            // 入力の始まりにあるポイントは、出力の後ろへ動かす（Anchor は前に寄るので、編集の後で動かす）
            let ids: Vec<u32> = self.views.keys().copied().collect();
            let mut at_pmark = Vec::new();
            for &id in &ids {
                self.for_each_window(id, |ed, w| at_pmark.push(ed.views[&w].buf == b && ed.point(w) == pm));
            }
            let e = self.bufs.get_mut(&b).expect("ある");
            let own_point = e.buf.anchor(Buffer::MARKS, e.point) == pm;
            let p = common_prefix(&old, &new);
            e.buf.edit(ls + p..pm, &new[p..]);
            e.buf.clear_undo();
            e.buf.set_base();
            if own_point {
                e.buf.move_anchor(Buffer::MARKS, e.point, new_pm);
            }
            let mut i = 0;
            for &id in &ids {
                self.for_each_window(id, |ed, w| {
                    if at_pmark[i] {
                        ed.set_point(w, new_pm);
                        ed.recenter_if_needed(w, new_pm);
                    }
                    i += 1;
                });
            }
        }
        let e = self.bufs.get_mut(&b).expect("ある");
        e.buf.move_anchor(set, live_start, new_ls);
        e.buf.move_anchor(set, pmark, new_pm);
        let anchors: Vec<AnchorId> =
            committed_prompts.iter().map(|o| e.buf.create_anchor(set, ls + o, Bias::Left)).collect();
        e.comint.as_mut().expect("ある").prompts.extend(anchors);
    }

    /// シェルが終わった: 終わったことをバッファに書く（emacs の「Process shell finished」）
    fn comint_exited(&mut self, b: u32, code: Option<u32>) {
        let e = self.bufs.get_mut(&b).expect("ある");
        let c = e.comint.as_mut().expect("ある");
        if let Some(s) = c.session.take() {
            let _ = s.close();
        }
        c.status = Status::Exit(code);
        let how = match code {
            Some(0) => "終了した".to_string(),
            Some(n) => format!("終了した（終了コード {n}）"),
            None => "終了した（終了コードは不明）".to_string(),
        };
        let msg = format!("プロセス {} は{how}", c.program);
        let end = e.buf.len_bytes();
        let sep = if end == 0 || e.buf.slice(e.buf.prev_char(end)..end) == "\n" { "" } else { "\n" };
        let text = format!("{sep}{msg}\n");
        e.buf.edit(end..end, &text);
        e.buf.clear_undo();
        e.buf.set_base();
        let end = e.buf.len_bytes();
        let c = e.comint.as_ref().expect("ある");
        let (set, ls, pm) = (c.set, c.live_start, c.pmark);
        e.buf.move_anchor(set, ls, end);
        e.buf.move_anchor(set, pm, end);
        let name = e.name.clone();
        self.log_message(&format!("{name}: {msg}"));
    }

    /// ウィンドウの大きさが変わったら、端末の大きさを合わせる（lib.rs が、イベントを処理するたびに呼ぶ）。
    /// いくつものウィンドウに表示していれば、最近キーを打ったクライアントの、選んでいるウィンドウに合わせる
    pub fn comint_tick(&mut self) {
        let bufs: Vec<u32> = self
            .bufs
            .iter()
            .filter(|(_, e)| e.comint.as_ref().is_some_and(|c| c.session.is_some()))
            .map(|(b, _)| *b)
            .collect();
        if bufs.is_empty() {
            return;
        }
        let mut ids: Vec<u32> = self.views.keys().copied().collect();
        ids.sort_by_key(|id| std::cmp::Reverse(self.views[id].last_input));
        let mut want: Vec<(u32, (u16, u16))> = Vec::new();
        for id in ids {
            self.for_each_window(id, |ed, w| {
                let b = ed.views[&w].buf;
                if bufs.contains(&b) && !want.iter().any(|(x, _)| *x == b) {
                    want.push((b, ed.comint_size(w)));
                }
            });
        }
        let mut changed = false;
        for (b, (cols, rows)) in want {
            if let Some(s) = self.bufs.get_mut(&b).and_then(|e| e.comint.as_mut()).and_then(|c| c.session.as_mut())
                && s.size() != (cols, rows)
            {
                s.resize(cols, rows);
                changed = true;
            }
        }
        if changed {
            self.poll_comint();
        }
    }

    /// モードラインに出す状態
    pub(super) fn comint_label(&self, b: u32) -> Option<String> {
        let c = self.bufs[&b].comint.as_ref()?;
        Some(match c.status {
            Status::Run => "  (Shell:run)".into(),
            Status::Exit(Some(n)) => format!("  (Shell:exit {n})"),
            Status::Exit(None) => "  (Shell:exit)".into(),
        })
    }

    /// シェルのカレントディレクトリ（OSC 7 で知らされたもの。C-x C-f などの既定のフォルダ）
    pub(super) fn comint_dir(&self, b: u32) -> Option<PathBuf> {
        self.bufs[&b].comint.as_ref()?.dir.clone()
    }

    /// プロセスが動いている comint のバッファか（閉じる前に尋ねる）
    pub(super) fn comint_running(&self, b: u32) -> bool {
        self.bufs[&b].comint.as_ref().is_some_and(|c| c.session.is_some())
    }

    /// バッファを閉じるとき: シェルを止める（裏のスレッドで）
    pub(super) fn comint_buffer_killed(&mut self, b: u32) {
        if let Some(s) = self.bufs.get_mut(&b).and_then(|e| e.comint.as_mut()).and_then(|c| c.session.take()) {
            let _ = s.close();
        }
    }

    /// バックエンドを止めるとき: すべてのシェルを止める（少しだけ待つ）
    pub fn comint_shutdown(&mut self) {
        let sessions: Vec<Session> =
            self.bufs.values_mut().filter_map(|e| e.comint.as_mut().and_then(|c| c.session.take())).collect();
        let waits: Vec<_> = sessions.into_iter().map(Session::close).collect();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(3);
        for w in waits {
            let _ = w.recv_timeout(until.saturating_duration_since(std::time::Instant::now()));
        }
    }

    // -----------------------------------------------------------------------
    // コマンド
    // -----------------------------------------------------------------------

    /// comint のバッファの (Anchor の組, 画面の出力の始まり, 入力の始まり)
    fn comint_marks(&self, id: u32) -> Result<(AnchorSetId, usize, usize), String> {
        let e = self.cur(id);
        let c = e.comint.as_ref().ok_or("シェルのバッファではない")?;
        Ok((c.set, e.buf.anchor(c.set, c.live_start), e.buf.anchor(c.set, c.pmark)))
    }

    fn comint_session_of(&self, id: u32) -> Result<&Session, String> {
        let c = self.cur(id).comint.as_ref().ok_or("シェルのバッファではない")?;
        c.session.as_ref().ok_or_else(|| "シェルは動いていない（M-x shell で起動し直す）".into())
    }

    /// プロンプトの終わり（入力の始まり）の位置。前から順に
    /// OSC 133 の印が付いたプロンプトの数（テスト用。プロンプトの形によらずに、シェル統合が効いたかを見る）
    #[cfg(test)]
    pub(super) fn comint_marked_prompts(&self, b: u32) -> usize {
        self.bufs[&b].comint.as_ref().map_or(0, |c| c.prompts.len() + c.live_prompts.len())
    }

    fn comint_prompts(&self, id: u32) -> Vec<usize> {
        let e = self.cur(id);
        let Some(c) = e.comint.as_ref() else { return Vec::new() };
        let ls = e.buf.anchor(c.set, c.live_start);
        let mut v: Vec<usize> = c.prompts.iter().map(|a| e.buf.anchor(c.set, *a)).collect();
        v.extend(c.live_prompts.iter().map(|o| ls + o));
        // 入力の始まりも、プロンプトの終わりとみなす（シェル統合の無いシェルでも C-a などが使えるように）
        v.push(e.buf.anchor(c.set, c.pmark));
        v.sort_unstable();
        v.dedup();
        v
    }

    /// 行の中のプロンプトの終わり（無ければ行の先頭）
    fn comint_line_input_start(&self, id: u32, line: usize) -> usize {
        let b = &self.cur(id).buf;
        let (start, end) = (b.line_start(line), b.line_end(line));
        self.comint_prompts(id).into_iter().rfind(|q| (start..=end).contains(q)).unwrap_or(start)
    }

    /// RET（comint-send-input）: 入力をシェルに送る。前の行で押したら、その行の入力を末尾に写してから送る
    pub(super) fn comint_send_input(&mut self, id: u32) -> R {
        self.comint_session_of(id)?;
        let (set, _, pm) = self.comint_marks(id)?;
        let p = self.point(id);
        if p < pm {
            let b = &self.cur(id).buf;
            let line = b.line_of(p);
            let start = self.comint_line_input_start(id, line);
            let text = b.slice(start..b.line_end(line));
            let e = &mut self.cur_mut(id).buf;
            let end = e.len_bytes();
            e.edit(pm..end, &text);
        }
        let e = self.cur_mut(id);
        let end = e.buf.len_bytes();
        let input = e.buf.slice(pm..end);
        let c = e.comint.as_mut().expect("上で確かめた");
        if !input.trim().is_empty() && c.history.last() != Some(&input) {
            c.history.push(input.clone());
        }
        c.hist_pos = None;
        // 送った入力は画面の出力の側に入れる（シェルがエコーしたものに置き換わる）
        e.buf.move_anchor(set, c.pmark, end);
        e.buf.clear_undo();
        let mut bytes = input.replace("\r\n", "\n").replace('\n', "\r").into_bytes();
        bytes.push(b'\r');
        self.comint_session_of(id)?.write(&bytes);
        self.set_point(id, end);
        Ok(())
    }

    /// C-c C-c など: 制御文字を送る（シェルの行の入力ではなく、端末のキーとして）
    pub(super) fn comint_send_control(&mut self, id: u32, byte: u8) -> R {
        self.comint_session_of(id)?.write(&[byte]);
        Ok(())
    }

    /// C-c C-d（comint-send-eof）: 入力があれば（改行を付けずに）送り、EOF（C-d）を送る
    pub(super) fn comint_send_eof(&mut self, id: u32) -> R {
        self.comint_session_of(id)?;
        let (set, _, pm) = self.comint_marks(id)?;
        let e = self.cur_mut(id);
        let end = e.buf.len_bytes();
        let input = e.buf.slice(pm..end);
        let c = e.comint.as_mut().expect("上で確かめた");
        e.buf.move_anchor(set, c.pmark, end);
        let mut bytes = input.into_bytes();
        bytes.push(0x04);
        self.comint_session_of(id)?.write(&bytes);
        Ok(())
    }

    /// C-d（comint-delchar-or-maybe-eof）: 入力が空で末尾にいれば EOF を送る（そうでなければ文字を消す。false を返す）
    pub(super) fn comint_maybe_eof(&mut self, id: u32) -> Result<bool, String> {
        let (_, _, pm) = self.comint_marks(id)?;
        let end = self.cur(id).buf.len_bytes();
        if pm == end && self.point(id) == end {
            self.comint_send_control(id, 0x04)?;
            return Ok(true);
        }
        Ok(false)
    }

    /// M-p / M-n（comint-previous-input / comint-next-input）: 入力を履歴のものに置き換える
    pub(super) fn comint_history(&mut self, id: u32, n: i64) -> R {
        let (_, _, pm) = self.comint_marks(id)?;
        let e = self.cur_mut(id);
        let c = e.comint.as_mut().expect("上で確かめた");
        if c.history.is_empty() {
            return Err("入力の履歴は無い".into());
        }
        let len = c.history.len() as i64;
        let pos = c.hist_pos.map_or(len, |p| p as i64) + n;
        let text = if pos < 0 {
            return Err("履歴の始まり".into());
        } else if pos >= len {
            if c.hist_pos.is_none() {
                return Err("履歴の終わり".into());
            }
            c.hist_pos = None;
            String::new()
        } else {
            c.hist_pos = Some(pos as usize);
            c.history[pos as usize].clone()
        };
        let end = e.buf.len_bytes();
        e.buf.edit(pm..end, &text);
        let end = e.buf.len_bytes();
        self.set_point(id, end);
        Ok(())
    }

    /// C-c C-u（comint-kill-input）: 入力を消す
    pub(super) fn comint_kill_input(&mut self, id: u32) -> R {
        let (_, _, pm) = self.comint_marks(id)?;
        let end = self.cur(id).buf.len_bytes();
        if pm < end {
            self.kill(id, pm..end, false);
        }
        Ok(())
    }

    /// C-a（comint-bol）: プロンプトの後ろへ（そこにいれば行の先頭へ）
    pub(super) fn comint_bol(&mut self, id: u32) -> R {
        let p = self.point(id);
        let b = &self.cur(id).buf;
        let line = b.line_of(p);
        let start = b.line_start(line);
        let q = self.comint_line_input_start(id, line);
        self.set_point(id, if p != q { q } else { start });
        Ok(())
    }

    /// C-c C-p / C-c C-n（comint-previous-prompt / comint-next-prompt）: 前（後）の行のプロンプトの後ろへ
    pub(super) fn comint_prompt_move(&mut self, id: u32, n: i64) -> R {
        let p = self.point(id);
        let b = &self.cur(id).buf;
        let line = b.line_of(p);
        let qs: Vec<usize> = self.comint_prompts(id);
        let target = if n < 0 {
            let before: Vec<usize> = qs.into_iter().filter(|q| b.line_of(*q) < line).collect();
            before.len().checked_sub(n.unsigned_abs() as usize).map(|i| before[i])
        } else {
            qs.into_iter().filter(|q| b.line_of(*q) > line).nth(n as usize - 1)
        };
        let q =
            target.ok_or(if n < 0 { "前のプロンプトは無い" } else { "後のプロンプトは無い" })?;
        self.set_point(id, q);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 行をつなぐ() {
        let r = |t: &str, wraps: bool, p: u16| Row { text: t.into(), wraps, prompt_cols: p };
        let (t, p) = join_rows(&[r("$ ", false, 2), r("abc", true, 0), r("def", false, 0)], true);
        assert_eq!((t.as_str(), p), ("$ \nabcdef\n", vec![2]));
        let (t, _) = join_rows(&[r("a", false, 0), r("b", false, 0)], false);
        assert_eq!(t, "a\nb");
        assert_eq!(common_prefix("あいう", "あいx"), "あい".len());
        assert_eq!(common_prefix("ab", "abc"), 2);
    }
}
