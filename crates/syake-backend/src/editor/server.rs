//! `$EDITOR` として待つクライアント（`syake --wait`。docs/concept-r4.md §5-3 の 4）。
//!
//! emacsclient と同じ形にする:
//! - `--wait` で開いたファイルは、ビューごとに覚える（まだ開いていなければ、待つために開いたと覚える）
//! - `C-x #`（server-edit）で、表示しているファイルを保存して「終わった」にする。待っているファイルが
//!   すべて終われば、クライアントに [`syake_protocol::msg::S2C::WaitDone`] を送る（クライアントは終了する）
//! - `M-x server-edit-abort` は保存せずに取りやめる（クライアントは 0 でない終了コードで終わる。
//!   git はコミットを取りやめる）
//! - 待つために開いたバッファは、終わったら閉じる（emacs の server-kill-new-buffers と同じ）。
//!   未保存の変更が残っていれば閉じない
//!
//! emacsclient と違うところ（2026-12-19。利用者が決めた）:
//! - バッファを閉じても終わらない（呼び元に戻らない）。閉じた後の `C-x #` で、保存せずに「終わった」にして戻る
//!   （終了コードは 0）。閉じたファイルを開き直せば、また待っているファイルになる
//! - `C-x C-c` は、変更が無くても「変更をとりやめますか？」と尋ね、y なら server-edit-abort と同じ（終了コードは
//!   0 でない）、n なら編集に戻る。待っていないクライアントの C-x C-c は、クライアントだけで処理する（バックエンドが
//!   止まっていても終われるように）。`--wait` のクライアントはバックエンドに送る

use std::path::{Path, PathBuf};

use super::files::same_file;
use super::keymap::Cmd;
use super::minibuf::YesNo;
use super::{Editor, View};

/// 待っているファイル
pub(super) struct WaitFile {
    path: PathBuf,
    /// 待つために開いた（開く前にはバッファが無かった）
    new_buf: bool,
    /// バッファを閉じた（`C-x #` で、保存せずに終わったことにする）
    closed: bool,
}

impl View {
    /// `--wait` で開いたファイルを待っている
    pub(super) fn waiting(&self) -> bool {
        !self.wait.is_empty()
    }
}

impl Editor {
    /// ファイルを開く（クライアントの `Open`）。`wait` なら、編集が終わるまで待つファイルとして覚える
    pub fn open_file(&mut self, id: u32, path: &Path, wait: bool) {
        if !wait {
            self.find_file(id, path, false);
            return;
        }
        if !self.views.contains_key(&id) {
            return;
        }
        let existed = self.buffer_of_path(path).is_some();
        self.find_file(id, path, false);
        let opened = self.buffer_of_path(path).is_some();
        let done = self.keymap.keys_for(Cmd::ServerEdit).unwrap_or_else(|| "M-x server-edit".into());
        let v = self.views.get_mut(&id).expect("上で確かめた");
        let asking = v.mini.is_some();
        // 開けなかった（ディレクトリ、読めない）。大きいファイルなどで尋ねているときは、答えを待つ
        if !opened && !asking {
            if !v.waiting() {
                self.finished.push((id, true));
            }
            return;
        }
        v.wait.push(WaitFile { path: path.to_path_buf(), new_buf: !existed, closed: false });
        if !asking {
            // 開いたときの知らせ（行数など）の後ろに付ける（*Messages* には残さない）
            let hint = format!("編集が終わったら {done}（保存して戻る）。取りやめるなら M-x server-edit-abort");
            v.echo = if v.echo.is_empty() { hint } else { format!("{}。{hint}", v.echo) };
        }
    }

    /// ファイルを開いているバッファ
    pub(super) fn buffer_of_path(&self, path: &Path) -> Option<u32> {
        self.bufs.values().find(|e| e.file.as_ref().is_some_and(|f| same_file(&f.path, path))).map(|e| e.id)
    }

    /// C-x #: 表示しているファイルを保存して「終わった」にする。待っているファイルが残っていれば、次を表示する
    pub(super) fn server_edit(&mut self, id: u32) -> Result<(), String> {
        let v = &self.views[&id];
        if !v.waiting() {
            return Err("待っているファイルは無い（syake --wait で開いたときに使う）".into());
        }
        let b = v.buf;
        let path = self.bufs[&b].file.as_ref().map(|f| f.path.clone());
        let Some(i) = path.and_then(|p| v.wait.iter().position(|w| same_file(&w.path, &p))) else {
            // 待っているファイルのバッファではない。待っているファイルへ移る
            let next = v.wait.iter().find_map(|w| self.buffer_of_path(&w.path));
            let Some(n) = next else {
                let wait = std::mem::take(&mut self.views.get_mut(&id).expect("ある").wait);
                // どれもバッファを閉じた: 保存せずに終わったことにする
                if wait.iter().all(|w| w.closed) {
                    self.finished.push((id, false));
                    self.echo(id, "待っているファイルは閉じてあるので、保存せずに編集を終えた");
                    return Ok(());
                }
                // 開くのをやめた（大きいファイルを開くか尋ねて n と答えた、など）
                self.finished.push((id, true));
                return Err("待っているファイルを開いていないので、取りやめた".into());
            };
            self.switch_to(id, n);
            return Err("このバッファは --wait で開いたものではない（待っているファイルへ移った）".into());
        };
        if self.bufs[&b].buf.is_modified() {
            self.save_buffer(id, b, false);
            // 保存できなかった、または尋ねている（外部で変わっていて上書きするか、など）
            if self.bufs[&b].buf.is_modified() {
                return Ok(());
            }
        }
        let w = self.views.get_mut(&id).expect("ある").wait.remove(i);
        self.finish_wait_file(id, b, &w);
        Ok(())
    }

    /// 1 つのファイルを終えた後: 待つために開いたバッファを閉じ、残りがあれば次を表示する。無ければ終わりを知らせる
    fn finish_wait_file(&mut self, id: u32, b: u32, w: &WaitFile) {
        let name = self.bufs[&b].name.clone();
        let shown_elsewhere = self.views.iter().any(|(vid, v)| *vid != id && v.buf == b);
        if w.new_buf && !shown_elsewhere && !self.bufs[&b].buf.is_modified() {
            self.kill_buffer_now(b);
        }
        let v = &self.views[&id];
        match v.wait.iter().find_map(|w| self.buffer_of_path(&w.path)) {
            Some(next) => {
                let rest = v.wait.len();
                self.switch_to(id, next);
                self.echo(id, format!("{name} を終えた（待っているファイルは、あと {rest} 個）"));
            }
            None => {
                self.views.get_mut(&id).expect("ある").wait.clear();
                self.finished.push((id, false));
                self.echo(id, format!("{name} の編集を終えた"));
            }
        }
    }

    /// M-x server-edit-abort: 保存せずに取りやめる（待つために開いた、変更の無いバッファは閉じる）
    pub(super) fn server_edit_abort(&mut self, id: u32) -> Result<(), String> {
        let wait = std::mem::take(&mut self.views.get_mut(&id).expect("ある").wait);
        if wait.is_empty() {
            return Err("待っているファイルは無い（syake --wait で開いたときに使う）".into());
        }
        for w in wait.iter().filter(|w| w.new_buf) {
            if let Some(b) = self.buffer_of_path(&w.path)
                && !self.bufs[&b].buf.is_modified()
                && !self.views.iter().any(|(vid, v)| *vid != id && v.buf == b)
            {
                self.kill_buffer_now(b);
            }
        }
        self.finished.push((id, true));
        self.echo(id, "編集を取りやめた");
        Ok(())
    }

    /// C-x C-c（`--wait` のクライアントから届く）: 編集を取りやめるか尋ねる。待っていなければ、クライアントを終える
    pub(super) fn kill_terminal(&mut self, id: u32) {
        if self.views.get(&id).is_some_and(View::waiting) {
            self.ask(id, "変更をとりやめますか？ (y / n) ", YesNo::AbortWait);
        } else {
            self.finished.push((id, false));
        }
    }

    /// 「変更をとりやめますか？」の答え
    pub(super) fn abort_wait_answer(&mut self, id: u32, yes: bool) {
        if !yes {
            let done = self.keymap.keys_for(Cmd::ServerEdit).unwrap_or_else(|| "M-x server-edit".into());
            self.echo(id, format!("編集に戻った（終えるなら {done}）"));
        } else if let Err(e) = self.server_edit_abort(id) {
            self.echo(id, e);
        }
    }

    /// バッファを閉じる前に: そのファイルを待っているビューでは「閉じた」と覚える（終わりにはしない。C-x # で戻る）
    pub(super) fn wait_buffer_killed(&mut self, b: u32) {
        let Some(path) = self.bufs.get(&b).and_then(|e| e.file.as_ref()).map(|f| f.path.clone()) else { return };
        let done = self.keymap.keys_for(Cmd::ServerEdit).unwrap_or_else(|| "M-x server-edit".into());
        let mut ids = Vec::new();
        for (id, v) in self.views.iter_mut() {
            for w in v.wait.iter_mut().filter(|w| same_file(&w.path, &path)) {
                w.closed = true;
                ids.push(*id);
            }
        }
        let name = self.bufs[&b].name.clone();
        for id in ids {
            self.echo(id, format!("待っている {name} を閉じた（{done} で、保存せずに編集を終える）"));
        }
    }
}
