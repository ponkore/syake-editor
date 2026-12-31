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
//!
//! M-x vterm と M-x shell の中では、syake の画面は開かない。代わりに `syake --edit` が、外側（こちら）の画面に
//! ファイルを出して待つ（[`OuterEdit`]）。操作は `--wait` と同じで、終わると端末のバッファに戻る。`C-x C-c` は
//! 外側のクライアントを終えるだけで、編集は残る（つなぎ直して続けられる）

use std::path::{Path, PathBuf};
use syake_i18n::tr;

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

/// 中の端末の `syake --edit` が待っているファイル
pub(super) struct OuterEdit {
    /// 待っている接続（`finished` に入れて、終わりを知らせる）
    conn: u32,
    /// ファイルを出したビュー
    view: u32,
    /// 呼び出した端末のバッファ（終わったら戻る）
    back: Option<u32>,
    files: Vec<WaitFile>,
}

impl View {
    /// `--wait` で開いたファイルを待っている
    pub(super) fn waiting(&self) -> bool {
        !self.wait.is_empty()
    }

    /// `path` を `--wait` で開いて、待っているか
    pub(super) fn waits_for(&self, path: &Path) -> bool {
        self.wait.iter().any(|w| same_file(&w.path, path))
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
        self.recent_hold = true;
        self.find_file(id, path, false);
        self.recent_hold = false;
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
            let hint = tr!(
                "When you finish editing, press {keys} (save and return). M-x server-edit-abort cancels",
                keys = done
            );
            v.echo = if v.echo.is_empty() { hint } else { tr!("{message}. {hint}", message = v.echo, hint) };
        }
    }

    /// ファイルを開いているバッファ
    pub(super) fn buffer_of_path(&self, path: &Path) -> Option<u32> {
        self.bufs.values().find(|e| e.file.as_ref().is_some_and(|f| same_file(&f.path, path))).map(|e| e.id)
    }

    /// C-x #: 表示しているファイルを保存して「終わった」にする。待っているファイルが残っていれば、次を表示する
    pub(super) fn server_edit(&mut self, id: u32) -> Result<(), String> {
        if let Some(i) = self.outer_edit_at(id) {
            return self.outer_edit_done(id, i);
        }
        let v = &self.views[&id];
        if !v.waiting() {
            return Err(tr!("No files are waiting (for files opened with syake --wait)"));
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
                    self.echo(id, tr!("The waiting files are killed, so the edit ended without saving"));
                    return Ok(());
                }
                // 開くのをやめた（大きいファイルを開くか尋ねて n と答えた、など）
                self.finished.push((id, true));
                return Err(tr!("The waiting files are not open, so the edit was canceled"));
            };
            self.switch_to(id, n);
            return Err(tr!("This buffer was not opened with --wait (moved to the waiting file)"));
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
        let shown_elsewhere = self.shown_elsewhere(id, b);
        if w.new_buf && !shown_elsewhere && !self.bufs[&b].buf.is_modified() {
            self.kill_buffer_now(b);
        }
        let v = &self.views[&id];
        match v.wait.iter().find_map(|w| self.buffer_of_path(&w.path)) {
            Some(next) => {
                let rest = v.wait.len();
                self.switch_to(id, next);
                self.echo(id, tr!("Finished {name} ({rest} waiting files are left)", name, rest));
            }
            None => {
                self.views.get_mut(&id).expect("ある").wait.clear();
                self.finished.push((id, false));
                self.echo(id, tr!("Finished editing {name}", name));
            }
        }
    }

    /// M-x server-edit-abort: 保存せずに取りやめる（待つために開いた、変更の無いバッファは閉じる）
    pub(super) fn server_edit_abort(&mut self, id: u32) -> Result<(), String> {
        if let Some(i) = self.outer_edit_at(id) {
            let conn = self.outer_edits[i].conn;
            self.outer_edit_drop(i);
            self.finished.push((conn, true));
            self.echo(id, tr!("Canceled the edit"));
            return Ok(());
        }
        let wait = std::mem::take(&mut self.views.get_mut(&id).expect("ある").wait);
        if wait.is_empty() {
            return Err(tr!("No files are waiting (for files opened with syake --wait)"));
        }
        for w in wait.iter().filter(|w| w.new_buf) {
            if let Some(b) = self.buffer_of_path(&w.path)
                && !self.bufs[&b].buf.is_modified()
                && !self.shown_elsewhere(id, b)
            {
                self.kill_buffer_now(b);
            }
        }
        self.finished.push((id, true));
        self.echo(id, tr!("Canceled the edit"));
        Ok(())
    }

    /// C-x C-c（`--wait` のクライアントから届く）と M-x kill-syake: 編集を取りやめるか尋ねる。待っていなければ、クライアントを終える
    pub(super) fn kill_terminal(&mut self, id: u32) {
        if self.views.get(&id).is_some_and(View::waiting) {
            self.ask(id, tr!("Cancel the edit? (y / n) "), YesNo::AbortWait);
        } else {
            self.finished.push((id, false));
        }
    }

    /// 「変更をとりやめますか？」の答え
    pub(super) fn abort_wait_answer(&mut self, id: u32, yes: bool) {
        if !yes {
            let done = self.keymap.keys_for(Cmd::ServerEdit).unwrap_or_else(|| "M-x server-edit".into());
            self.echo(id, tr!("Back to editing ({keys} finishes)", keys = done));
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
        for o in &mut self.outer_edits {
            for w in o.files.iter_mut().filter(|w| same_file(&w.path, &path)) {
                w.closed = true;
                ids.push(o.view);
            }
        }
        ids.retain(|id| self.views.contains_key(id));
        let name = self.bufs[&b].name.clone();
        for id in ids {
            self.echo(
                id,
                tr!(
                    "Killed {name}, which is being waited for ({keys} ends the edit without saving)",
                    name,
                    keys = done
                ),
            );
        }
    }

    // -----------------------------------------------------------------------
    // 中の端末の syake --edit
    // -----------------------------------------------------------------------

    /// バッファ `b` の端末で動くプログラムに渡す環境変数（中で syake が動いたときに、外側を見つけられるように）
    pub(super) fn inside_env(&mut self, b: u32) -> (std::ffi::OsString, Option<std::ffi::OsString>) {
        use syake_protocol::endpoint::{INSIDE_ENV, inside_value};
        let token = self.inside.len() as u64 + 1;
        self.inside.insert(token, b);
        (INSIDE_ENV.into(), Some(inside_value(std::process::id(), token).into()))
    }

    /// `path` の編集が終わるのを、誰かが待っているか（`--wait` か `--edit`）
    pub(super) fn waited(&self, path: &Path) -> bool {
        self.views.values().any(|v| v.waits_for(path))
            || self.outer_edits.iter().any(|o| o.files.iter().any(|w| same_file(&w.path, path)))
    }

    /// 番号 `token` の端末で動いた `syake --edit`（接続 `conn`）のファイルを、その端末を見ているビューに出す
    pub fn outer_edit(&mut self, conn: u32, token: u64, paths: &[String]) {
        let back = self.inside.get(&token).copied().filter(|b| self.bufs.contains_key(b));
        // 端末を見ているビュー。無ければ、最後に使ったビュー
        let view =
            self.views.iter().max_by_key(|(_, v)| (back.is_some_and(|b| v.shows(b)), v.last_input)).map(|(id, _)| *id);
        let Some(id) = view else {
            self.finished.push((conn, true));
            return;
        };
        // 端末のウィンドウに出す
        if let Some(w) = back.and_then(|b| self.views[&id].other_window_showing(b))
            && back != Some(self.views[&id].buf)
        {
            self.select_window(id, w);
        }
        let mut files = Vec::new();
        for p in paths {
            let path = Path::new(p);
            let new_buf = self.buffer_of_path(path).is_none();
            self.recent_hold = true;
            self.find_file(id, path, false);
            self.recent_hold = false;
            // 開けなければ除く。大きいファイルなどで尋ねているときは、答えを待つ
            if self.buffer_of_path(path).is_some() || self.views[&id].mini.is_some() {
                files.push(WaitFile { path: path.to_path_buf(), new_buf, closed: false });
            }
        }
        if files.is_empty() {
            self.finished.push((conn, true));
            return;
        }
        self.outer_edits.push(OuterEdit { conn, view: id, back, files });
        if self.views[&id].mini.is_none() {
            let done = self.keymap.keys_for(Cmd::ServerEdit).unwrap_or_else(|| "M-x server-edit".into());
            let hint = tr!(
                "When you finish editing, press {keys} (save and return). M-x server-edit-abort cancels",
                keys = done
            );
            self.echo(id, hint);
        }
    }

    /// 待っていた `syake --edit` が、終わる前にいなくなった（C-c で止めた、端末を閉じた）
    pub fn outer_edit_gone(&mut self, conn: u32) {
        if let Some(i) = self.outer_edits.iter().position(|o| o.conn == conn) {
            self.outer_edit_drop(i);
        }
    }

    /// ビュー `id` の C-x # が終える `--edit`: 見ているファイルを待っているもの。`--wait` のファイルを待っている
    /// ビューでなければ、見ている端末から来たもの、このビューに出したもの、つなぎ直す前のビューに出したものの順
    fn outer_edit_at(&self, id: u32) -> Option<usize> {
        let v = &self.views[&id];
        if let Some(f) = &self.bufs[&v.buf].file
            && let Some(i) = self.outer_edits.iter().position(|o| o.files.iter().any(|w| same_file(&w.path, &f.path)))
        {
            return Some(i);
        }
        if v.waiting() {
            return None;
        }
        let find = |f: &dyn Fn(&OuterEdit) -> bool| self.outer_edits.iter().rposition(f);
        find(&|o| o.back == Some(v.buf))
            .or_else(|| find(&|o| o.view == id))
            .or_else(|| find(&|o| !self.views.contains_key(&o.view)))
    }

    /// `--edit` のファイルを保存して「終わった」にする（[`Editor::server_edit`] と同じ動き）
    fn outer_edit_done(&mut self, id: u32, i: usize) -> Result<(), String> {
        let b = self.views[&id].buf;
        let conn = self.outer_edits[i].conn;
        let path = self.bufs[&b].file.as_ref().map(|f| f.path.clone());
        let at = path.and_then(|p| self.outer_edits[i].files.iter().position(|w| same_file(&w.path, &p)));
        let Some(at) = at else {
            // 待っているファイルのバッファではない。待っているファイルへ移る
            if let Some(n) = self.outer_edits[i].files.iter().find_map(|w| self.buffer_of_path(&w.path)) {
                self.switch_to(id, n);
                return Err(tr!("Moved to the file that is being waited for"));
            }
            let closed = self.outer_edits[i].files.iter().all(|w| w.closed);
            self.outer_edit_drop(i);
            self.finished.push((conn, !closed));
            return if closed {
                self.echo(id, tr!("The waiting files are killed, so the edit ended without saving"));
                Ok(())
            } else {
                Err(tr!("The waiting files are not open, so the edit was canceled"))
            };
        };
        if self.bufs[&b].buf.is_modified() {
            self.save_buffer(id, b, false);
            // 保存できなかった、または尋ねている
            if self.bufs[&b].buf.is_modified() {
                return Ok(());
            }
        }
        let name = self.bufs[&b].name.clone();
        let w = self.outer_edits[i].files.remove(at);
        let next = self.outer_edits[i].files.iter().find_map(|w| self.buffer_of_path(&w.path));
        let to = next.or(self.outer_edits[i].back).filter(|n| self.bufs.contains_key(n));
        if w.new_buf && !self.shown_elsewhere(id, b) {
            self.kill_buffer_now(b);
        }
        if let Some(n) = to {
            self.switch_to(id, n);
        }
        if next.is_some() {
            let rest = self.outer_edits[i].files.len();
            self.echo(id, tr!("Finished {name} ({rest} waiting files are left)", name, rest));
        } else {
            self.outer_edits.remove(i);
            self.finished.push((conn, false));
            self.echo(id, tr!("Finished editing {name}", name));
        }
        Ok(())
    }

    /// `--edit` を忘れる: 待つために開いた、変更の無いバッファを閉じ、それを見ていたビューは端末に戻す
    fn outer_edit_drop(&mut self, i: usize) {
        let o = self.outer_edits.remove(i);
        let bufs: Vec<(u32, bool)> =
            o.files.iter().filter_map(|w| Some((self.buffer_of_path(&w.path)?, w.new_buf))).collect();
        let back = o.back.filter(|b| self.bufs.contains_key(b));
        for (b, new_buf) in bufs {
            // 変更があれば、バッファを残す。見せたままにする
            if self.bufs[&b].buf.is_modified() {
                continue;
            }
            if let Some(t) = back
                && self.views.get(&o.view).is_some_and(|v| v.buf == b)
            {
                self.switch_to(o.view, t);
            }
            if new_buf && !self.views.values().any(|v| v.shows(b)) {
                self.kill_buffer_now(b);
            }
        }
    }
}
