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
//! - 出力の色（SGR）も写す（設定の shell.color）。確定した出力の色は Anchor で持つ
//! - シェル統合の印の無いシェル（nyagos など）は、プロンプトの形（shell.prompt_regexp）で区切る
//! - 入力の履歴は、シェルの種類ごとに状態のフォルダの `shell-history/` に残す（shell.history_size）

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use syake_i18n::tr;

use std::ops::Range;

use steel::SteelVal;
use syake_buffer::{AnchorId, AnchorSetId, Bias, Buffer};
use syake_protocol::msg::Attr;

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
    /// 確定した出力の、プロンプトの最初の行の先頭（何行かにわたるプロンプトの区切り。C-c C-o など）
    prompt_starts: Vec<AnchorId>,
    /// 画面の出力の、プロンプトの最初の行の先頭（`live_start` からのバイト数）
    live_starts: Vec<usize>,
    /// シェル統合の印（OSC 133）が届いた。届かなければ、プロンプトの形で区切る
    osc133: bool,
    /// プロンプトの形（shell.prompt_regexp）
    prompt_re: Option<regex::Regex>,
    /// 確定した出力の色（始め、終わり、色）
    colors: Vec<(AnchorId, AnchorId, Attr)>,
    /// 画面の出力の色（`live_start` からのバイトの範囲）
    live_colors: Vec<(Range<usize>, Attr)>,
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

/// つないだ行。位置は、どれも `text` の中のバイト数
#[derive(Default)]
struct Joined {
    text: String,
    /// プロンプトの終わり
    prompts: Vec<usize>,
    /// プロンプトの最初の行の先頭
    starts: Vec<usize>,
    colors: Vec<(Range<usize>, Attr)>,
}

/// 行をつなぐ。折り返した行は改行を入れずに続ける。`terminate` なら最後の行にも改行を付ける
fn join_rows(rows: &[Row], terminate: bool) -> Joined {
    let mut text = String::new();
    let mut prompts = Vec::new();
    let mut starts = Vec::new();
    let mut colors = Vec::new();
    for (i, r) in rows.iter().enumerate() {
        if r.prompt_start {
            starts.push(text.len());
        }
        if r.prompt_cols > 0 {
            prompts.push(text.len() + comint::byte_at_col(&r.text, r.prompt_cols as usize));
        }
        let at = text.len();
        colors.extend(r.colors.iter().map(|(rg, a)| (at + rg.start..at + rg.end, *a)));
        text.push_str(&r.text);
        if !r.wraps && (terminate || i + 1 < rows.len()) {
            text.push('\n');
        }
    }
    Joined { text, prompts, starts, colors }
}

/// 履歴のファイルの名前（シェルの種類ごと。`zsh`、`pwsh` など）
fn history_name(program: &str) -> Option<String> {
    let file = program.rsplit(['/', '\\']).next().unwrap_or(program).to_lowercase();
    super::history::file_name(file.strip_suffix(".exe").unwrap_or(&file))
}

/// 行の頭がプロンプトの形に合えば、プロンプトとする（シェル統合の印の無いシェル）。折り返しの続きの行は見ない
fn mark_prompts(re: &regex::Regex, prev_wraps: bool, rows: &mut [Row]) {
    let mut prev = prev_wraps;
    for r in rows {
        if !prev
            && let Some(m) = re.find(&r.text)
            && m.start() == 0
            && m.end() > 0
        {
            r.prompt_cols = comint::width(&r.text[..m.end()]) as u16;
            r.prompt_start = true;
        }
        prev = r.wraps;
    }
}

impl Editor {
    /// 出力が届いたら起こしてもらう口（lib.rs が設定する）
    pub fn set_comint_wake(&mut self, wake: Wake) {
        self.comint_wake = Some(wake);
    }

    /// シェルのスレッドに渡す口（起こすのは、前に起こしてから poll_comint を呼ぶまでに 1 回だけ）
    pub(super) fn comint_wake_fn(&self) -> Wake {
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
        let (argv, mut env) = comint::launch(&program, &self.comint_files).map_err(|e| {
            tr!(
                "Cannot write the shell integration files to {dir}: {error}",
                dir = self.comint_files.display(),
                error = e
            )
        })?;
        env.push(self.inside_env(b));
        env.extend(self.comint_env.iter().cloned());
        let req = SpawnReq { argv, env, cwd: cwd.clone(), cols, rows };
        let session = Session::spawn(req, self.comint_wake_fn())
            .map_err(|e| tr!("Cannot start {program}: {error}", program, error = e))?;
        self.log_message(&tr!("Started the shell {program} ({dir})", program, dir = cwd.display()));
        self.comint_attach(b, session, program, cwd);
        Ok(())
    }

    /// シェルをバッファにつなぐ（起動し直すときは、履歴と確定した出力を残す）
    pub(super) fn comint_attach(&mut self, b: u32, session: Session, program: String, dir: PathBuf) {
        session.vt.lock().expect("毒されない").colors = self.global.shell_color;
        let pat = self.global.shell_prompt_regexp.clone();
        let prompt_re = match regex::Regex::new(&pat) {
            _ if pat.is_empty() => None,
            Ok(re) => Some(re),
            Err(err) => {
                self.log_message(&tr!(
                    "shell.prompt_regexp is not a valid regular expression (ignored): {error}",
                    error = err
                ));
                None
            }
        };
        let history = if self.bufs[&b].comint.is_none() { self.comint_load_history(&program) } else { Vec::new() };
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
                c.live_starts.clear();
                c.live_colors.clear();
                c.osc133 = false;
                c.prompt_re = prompt_re;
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
                    prompt_starts: Vec::new(),
                    live_starts: Vec::new(),
                    osc133: false,
                    prompt_re,
                    colors: Vec::new(),
                    live_colors: Vec::new(),
                    pending: Vec::new(),
                    history,
                    hist_pos: None,
                    dir: Some(dir),
                });
            }
        }
        // 拡張のフック（起動し直したときも）。ここで set-buffer-mode! すると、キーを足せる。
        // 溜まっている出力のフック（comint-directory など）より先に積む
        let program = self.bufs[&b].comint.as_ref().expect("ある").program.clone();
        let args = vec![super::ext::buffer_value(b), SteelVal::StringV(program.into())];
        self.ext_hook(None, b, "comint-start", args);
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
            let c = self.bufs.get_mut(&b).expect("ある").comint.as_mut().expect("ある");
            let changed = c.dir.as_ref() != Some(&p);
            c.dir = Some(p.clone());
            if changed {
                // 拡張のフック（cd したとき。シェル統合の印が無いシェルでは来ない）
                let args = vec![super::ext::buffer_value(b), SteelVal::StringV(p.display().to_string().into())];
                self.ext_hook(None, b, "comint-directory", args);
            }
        }
        if let Some(snap) = snap {
            self.comint_apply(b, snap);
        }
        if let Some(status) = exited {
            self.comint_exited(b, status.code);
        }
    }

    /// 端末の行をバッファに写す
    fn comint_apply(&mut self, b: u32, mut snap: Snapshot) {
        let e = self.bufs.get_mut(&b).expect("ある");
        let c = e.comint.as_mut().expect("comint のバッファ");
        if snap.committed.iter().chain(&snap.live).any(|r| r.prompt_cols > 0) {
            c.osc133 = true;
        }
        // シェル統合の印が無ければ、プロンプトの形で区切る（全画面のアプリの画面は見ない）
        if !c.osc133
            && !snap.alternate
            && let Some(re) = &c.prompt_re
        {
            let prev = c.pending.last().is_some_and(|r| r.wraps);
            mark_prompts(re, prev, &mut snap.committed);
            let prev = snap.committed.last().map_or(prev, |r| r.wraps);
            mark_prompts(re, prev, &mut snap.live);
        }
        // 確定した行のうち、論理行が終わっているもの（折り返して画面の行へ続くものは、まだ足さない）
        let mut rows = std::mem::take(&mut c.pending);
        rows.extend(snap.committed);
        let done = rows.iter().rposition(|r| !r.wraps).map_or(0, |i| i + 1);
        c.pending = rows.split_off(done);
        let Joined { text: committed, prompts: committed_prompts, starts: committed_starts, colors: committed_colors } =
            join_rows(&rows, true);
        let live_rows: Vec<Row> =
            if snap.alternate { snap.live } else { c.pending.iter().cloned().chain(snap.live).collect() };
        let Joined { text: live, prompts: live_prompts, starts: live_starts, colors: live_colors } =
            join_rows(&live_rows, false);
        let ls = e.buf.anchor(c.set, c.live_start);
        let pm = e.buf.anchor(c.set, c.pmark);
        let new = committed.clone() + &live;
        let old = e.buf.slice(ls..pm);
        let new_ls = ls + committed.len();
        let new_pm = ls + new.len();
        let (set, live_start, pmark) = (c.set, c.live_start, c.pmark);
        // 画面の出力の位置は、写した後の live_start（確定した出力の後ろ）から数える
        c.live_prompts = live_prompts;
        c.live_starts = live_starts;
        c.live_colors = live_colors;
        // 拡張のフックに渡す、新しく書いた分（§4-5。画面の書き換えでは、変わった所から後ろ）
        let mut added = None;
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
            if p < new.len() {
                added = Some(new[p..].to_string());
            }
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
        let starts: Vec<AnchorId> =
            committed_starts.iter().map(|o| e.buf.create_anchor(set, ls + o, Bias::Left)).collect();
        let colors: Vec<(AnchorId, AnchorId, Attr)> = committed_colors
            .iter()
            .map(|(r, a)| {
                let ids = e.buf.create_anchors(set, &[(ls + r.start, Bias::Right), (ls + r.end, Bias::Left)]);
                (ids[0], ids[1], *a)
            })
            .collect();
        let c = e.comint.as_mut().expect("ある");
        c.prompts.extend(anchors);
        c.prompt_starts.extend(starts);
        c.colors.extend(colors);
        // 拡張のフック（バッファに書いた分。書き換えたときは、変わった所から後ろを渡す）
        if let Some(added) = added {
            let args = vec![super::ext::buffer_value(b), SteelVal::StringV(added.into())];
            self.ext_hook(None, b, "comint-output", args);
        }
    }

    /// 見えている範囲 `range` の、シェルの出力の色（バイトの範囲と色）
    pub(super) fn comint_colors(&self, b: u32, range: Range<usize>) -> Vec<(Range<usize>, Attr)> {
        let e = &self.bufs[&b];
        let Some(c) = e.comint.as_ref() else { return Vec::new() };
        let ls = e.buf.anchor(c.set, c.live_start);
        let pm = e.buf.anchor(c.set, c.pmark);
        // 確定した出力の色は前から順に並ぶので、見えている範囲の手前までは二分探索で飛ばす
        let first = c.colors.partition_point(|(_, t, _)| e.buf.anchor(c.set, *t) <= range.start);
        let mut out: Vec<(Range<usize>, Attr)> = c.colors[first..]
            .iter()
            .map(|(s, t, a)| (e.buf.anchor(c.set, *s)..e.buf.anchor(c.set, *t), *a))
            .take_while(|(r, _)| r.start < range.end)
            .filter(|(r, _)| !r.is_empty())
            .collect();
        out.extend(
            c.live_colors
                .iter()
                .map(|(r, a)| (ls + r.start..(ls + r.end).min(pm), *a))
                .filter(|(r, _)| r.start < r.end && r.start < range.end && r.end > range.start),
        );
        out
    }

    /// シェルが終わった: 終わったことをバッファに書く（emacs の「Process shell finished」）
    fn comint_exited(&mut self, b: u32, code: Option<u32>) {
        let e = self.bufs.get_mut(&b).expect("ある");
        let c = e.comint.as_mut().expect("ある");
        if let Some(s) = c.session.take() {
            let _ = s.close();
        }
        c.status = Status::Exit(code);
        let msg = super::shell::exited(&c.program, code);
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
        // 拡張のフック（終了コード。分からなければ #f）
        let code = code.map_or(SteelVal::BoolV(false), |n| SteelVal::IntV(n as isize));
        self.ext_hook(None, b, "comint-exit", vec![super::ext::buffer_value(b), code]);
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
        let c = e.comint.as_ref().ok_or_else(|| tr!("Not a shell buffer"))?;
        Ok((c.set, e.buf.anchor(c.set, c.live_start), e.buf.anchor(c.set, c.pmark)))
    }

    fn comint_session_of(&self, id: u32) -> Result<&Session, String> {
        let c = self.cur(id).comint.as_ref().ok_or_else(|| tr!("Not a shell buffer"))?;
        c.session.as_ref().ok_or_else(|| tr!("The shell is not running (M-x shell starts it again)"))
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
        let added = !input.trim().is_empty() && c.history.last() != Some(&input);
        if added {
            c.history.push(input.clone());
        }
        c.hist_pos = None;
        let program = c.program.clone();
        // 送った入力は画面の出力の側に入れる（シェルがエコーしたものに置き換わる）
        e.buf.move_anchor(set, c.pmark, end);
        e.buf.clear_undo();
        let mut bytes = input.replace("\r\n", "\n").replace('\n', "\r").into_bytes();
        bytes.push(b'\r');
        self.comint_session_of(id)?.write(&bytes);
        self.set_point(id, end);
        if added {
            self.comint_save_history(&program, &input);
        }
        // 拡張のフック（送った入力。送る前に止めることはできない）
        let b = self.views[&id].buf;
        let args = vec![super::ext::buffer_value(b), SteelVal::StringV(input.into())];
        self.ext_hook(Some(id), b, "comint-input", args);
        Ok(())
    }

    /// 拡張が読む、シェルのプログラムの名前
    pub(super) fn comint_program(&self, b: u32) -> Option<String> {
        Some(self.bufs.get(&b)?.comint.as_ref()?.program.clone())
    }

    /// 拡張が読む、入力の履歴（古い順）
    pub(super) fn comint_history_list(&self, b: u32) -> Option<Vec<String>> {
        Some(self.bufs.get(&b)?.comint.as_ref()?.history.clone())
    }

    /// 拡張から見た終了コード（動いていれば #f、分からなければ #f）
    pub(super) fn comint_exit_code(&self, b: u32) -> Option<isize> {
        match self.bufs.get(&b)?.comint.as_ref()?.status {
            Status::Exit(code) => code.map(|n| n as isize),
            Status::Run => None,
        }
    }

    /// 拡張が読む、入力中の文字列（プロンプトの後ろ）
    pub(super) fn comint_ext_input(&mut self, id: u32) -> Result<String, String> {
        let (_, _, pm) = self.comint_marks(id)?;
        let b = &self.cur(id).buf;
        Ok(b.slice(pm..b.len_bytes()))
    }

    /// 拡張が入力中の文字列を書き換える（M-p と同じ所をいじる）
    pub(super) fn comint_ext_set_input(&mut self, id: u32, text: &str) -> R {
        let (_, _, pm) = self.comint_marks(id)?;
        let e = self.cur_mut(id);
        let end = e.buf.len_bytes();
        e.buf.edit(pm..end, text);
        let end = e.buf.len_bytes();
        self.set_point(id, end);
        Ok(())
    }

    /// 拡張が、シェルにそのまま書く（フックやタイマーの中からも使える）
    pub(super) fn comint_ext_send(&mut self, b: u32, bytes: &[u8]) -> R {
        let Some(s) = self.bufs.get(&b).and_then(|e| e.comint.as_ref()).and_then(|c| c.session.as_ref()) else {
            return Err(tr!("The shell is not running"));
        };
        s.write(bytes);
        Ok(())
    }

    /// 入力の履歴のファイル（残さない設定、テストでフォルダが無いときは None）
    fn comint_history_path(&self, program: &str) -> Option<PathBuf> {
        let name = history_name(program)?;
        (self.global.shell_history_size > 0).then(|| self.comint_history_dir.as_ref().map(|d| d.join(name))).flatten()
    }

    /// 入力の履歴を読む（多すぎれば、古いものを捨てて書き直す）
    fn comint_load_history(&self, program: &str) -> Vec<String> {
        match self.comint_history_path(program) {
            Some(path) => super::history::load(&path, self.global.shell_history_size, false),
            None => Vec::new(),
        }
    }

    /// 入力の履歴の 1 つをファイルの末尾に足す
    fn comint_save_history(&self, program: &str, input: &str) {
        if let Some(path) = self.comint_history_path(program) {
            super::history::append(&path, input);
        }
    }

    /// M-r（comint-history-isearch-backward-regexp の代わり）: 入力の履歴をミニバッファで絞り込んで選ぶ
    pub(super) fn comint_history_search(&mut self, id: u32) -> R {
        self.comint_marks(id)?;
        let b = self.views[&id].buf;
        if self.bufs[&b].comint.as_ref().is_some_and(|c| c.history.is_empty()) {
            return Err(tr!("The input history is empty"));
        }
        self.read(id, tr!("Input history: "), "", None, super::minibuf::Read::ShellHistory(b));
        Ok(())
    }

    /// M-r の候補（新しい順。同じものは 1 つ。改行は ⏎ で見せる）
    pub(super) fn comint_history_cands(&self, b: u32) -> Vec<String> {
        let Some(c) = self.bufs.get(&b).and_then(|e| e.comint.as_ref()) else { return Vec::new() };
        let mut seen = std::collections::HashSet::new();
        c.history.iter().rev().map(|h| h.replace('\n', " ⏎ ")).filter(|h| seen.insert(h.clone())).collect()
    }

    /// M-r で選んだ履歴を入力にする
    pub(super) fn comint_history_chosen(&mut self, id: u32, b: u32, shown: &str) -> R {
        if self.views[&id].buf != b {
            return Err(tr!("Not a shell buffer"));
        }
        let (_, _, pm) = self.comint_marks(id)?;
        let e = self.cur_mut(id);
        let c = e.comint.as_mut().expect("上で確かめた");
        let pos =
            c.history.iter().rposition(|h| h.replace('\n', " ⏎ ") == shown).ok_or_else(|| tr!("Not in the history"))?;
        let text = c.history[pos].clone();
        c.hist_pos = Some(pos);
        let end = e.buf.len_bytes();
        e.buf.edit(pm..end, &text);
        let end = e.buf.len_bytes();
        self.set_point(id, end);
        Ok(())
    }

    /// 画面に残っている行も確定させる（もう写し直さないので、出力を編集できる）
    fn comint_freeze(&mut self, id: u32) {
        let b = self.views[&id].buf;
        if let Some(s) = self.bufs[&b].comint.as_ref().and_then(|c| c.session.as_ref()) {
            s.vt.lock().expect("毒されない").commit_above_cursor();
            self.comint_refresh(b);
        }
    }

    /// いまのプロンプト（何行かにわたるなら、その最初の行）の行
    fn comint_current_prompt_line(&self, id: u32) -> Result<usize, String> {
        let e = self.cur(id);
        let c = e.comint.as_ref().ok_or_else(|| tr!("Not a shell buffer"))?;
        let pm = e.buf.anchor(c.set, c.pmark);
        let pm_line = e.buf.line_of(pm);
        let ls = e.buf.anchor(c.set, c.live_start);
        let starts = c
            .prompt_starts
            .iter()
            .map(|a| e.buf.anchor(c.set, *a))
            .chain(c.live_starts.iter().map(|o| ls + o))
            .map(|o| e.buf.line_of(o))
            .filter(|l| *l <= pm_line);
        Ok(starts.max().unwrap_or(pm_line))
    }

    /// 直前のコマンドの出力の範囲（前の入力の行の次の行から、いまのプロンプトの最初の行の前まで）
    fn comint_last_output(&mut self, id: u32) -> Result<Range<usize>, String> {
        self.comint_freeze(id);
        let cur = self.comint_current_prompt_line(id)?;
        let qs = self.comint_prompts(id);
        let b = &self.cur(id).buf;
        let prev =
            qs.iter().map(|q| b.line_of(*q)).filter(|l| *l < cur).max().ok_or_else(|| tr!("No previous input"))?;
        let (start, end) = (b.line_start(prev + 1), b.line_start(cur));
        Ok(start..end.max(start))
    }

    /// C-c C-o（comint-delete-output）: 直前のコマンドの出力を消す（C-u なら kill ring に入れる）
    pub(super) fn comint_delete_output(&mut self, id: u32, save: bool) -> R {
        let r = self.comint_last_output(id)?;
        if r.is_empty() {
            return Err(tr!("No output to delete"));
        }
        let text = self.cur(id).buf.slice(r.clone());
        if save {
            self.push_kill(id, text, false);
        }
        self.comint_replace_output(id, r, &tr!("*** output flushed ***\n"));
        Ok(())
    }

    /// C-c M-o（comint-clear-buffer）: いまのプロンプトより前をすべて消す
    pub(super) fn comint_clear_buffer(&mut self, id: u32) -> R {
        self.comint_freeze(id);
        let cur = self.comint_current_prompt_line(id)?;
        let end = self.cur(id).buf.line_start(cur);
        if end == 0 {
            return Err(tr!("Nothing to delete"));
        }
        self.comint_replace_output(id, 0..end, "");
        Ok(())
    }

    /// 確定した出力の `r` を置き換える（画面の出力と入力の始まりは、置き換えた分だけずらす）
    fn comint_replace_output(&mut self, id: u32, r: Range<usize>, text: &str) {
        let p = self.point(id);
        let e = self.cur_mut(id);
        let c = e.comint.as_mut().expect("呼んだ側で確かめた");
        let (set, ls_id, pm_id) = (c.set, c.live_start, c.pmark);
        let (ls, pm) = (e.buf.anchor(set, ls_id), e.buf.anchor(set, pm_id));
        let shift = |o: usize| if o >= r.end { o - r.len() + text.len() } else { o };
        e.buf.edit(r.clone(), text);
        e.buf.move_anchor(set, ls_id, shift(ls));
        e.buf.move_anchor(set, pm_id, shift(pm));
        e.buf.clear_undo();
        e.buf.set_base();
        let np = if r.contains(&p) { r.start } else { shift(p) };
        self.set_point(id, np);
    }

    /// C-c C-r（comint-show-output）: 直前のコマンドの出力の始まりを、ウィンドウの先頭に出す
    pub(super) fn comint_show_output(&mut self, id: u32) -> R {
        let r = self.comint_last_output(id)?;
        let line = self.cur(id).buf.line_of(r.start);
        self.set_point(id, r.start);
        let v = self.views.get_mut(&id).expect("ある");
        v.top.line = line;
        v.top.row = 0;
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
            return Err(tr!("The input history is empty"));
        }
        let len = c.history.len() as i64;
        let pos = c.hist_pos.map_or(len, |p| p as i64) + n;
        let text = if pos < 0 {
            return Err(tr!("Beginning of the history"));
        } else if pos >= len {
            if c.hist_pos.is_none() {
                return Err(tr!("End of the history"));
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
        let q = target.ok_or(if n < 0 { tr!("No previous prompt") } else { tr!("No next prompt") })?;
        self.set_point(id, q);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 行をつなぐ() {
        let r = |t: &str, wraps: bool, p: u16| Row {
            text: t.into(),
            wraps,
            prompt_cols: p,
            prompt_start: p > 0,
            colors: Vec::new(),
            ..Row::default()
        };
        let j = join_rows(&[r("$ ", false, 2), r("abc", true, 0), r("def", false, 0)], true);
        assert_eq!((j.text.as_str(), j.prompts, j.starts), ("$ \nabcdef\n", vec![2], vec![0]));
        let j = join_rows(&[r("a", false, 0), r("b", false, 0)], false);
        assert_eq!(j.text, "a\nb");
        assert_eq!(history_name(r"C:\Program Files\PowerShell\7\pwsh.exe").as_deref(), Some("pwsh"));
        assert_eq!(history_name("/bin/zsh").as_deref(), Some("zsh"));
        assert_eq!(common_prefix("あいう", "あいx"), "あい".len());
        assert_eq!(common_prefix("ab", "abc"), 2);
    }
}
