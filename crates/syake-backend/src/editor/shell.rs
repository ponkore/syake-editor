//! M-!（shell-command）、M-|（shell-command-on-region）、M-&（async-shell-command）。emacs と同じキーと動き
//! （docs/concept-r4.md §5-6）。
//!
//! - コマンドは裏のスレッドで動かす（`crate::shell`）。M-! と M-| は、終わるまでエコー領域に「実行中」を出し、
//!   C-g で止める。終わったら、出力が 1 行ならエコー領域に、2 行以上なら `*Shell Command Output*` を
//!   ほかのウィンドウに出す（ウィンドウが 1 つなら分ける）
//! - C-u M-! は出力をポイントに入れ、C-u M-| はリージョンを出力で置き換える（1 回の undo で戻る）
//! - M-&（と、末尾に `&` を付けた M-!）は、出力を `*Async Shell Command*` に届いたそばから足していく。
//!   そのバッファを閉じると止める
//! - コマンドはバッファのファイルのフォルダで動かす（無ければプロジェクトのルート）

use syake_buffer::{AnchorId, Bias, Buffer};

use super::Editor;
use super::minibuf::Read;
use crate::shell::{self, ShellEv, ShellReq, StreamDecoder};

pub(super) const OUTPUT: &str = "*Shell Command Output*";
pub(super) const ASYNC: &str = "*Async Shell Command*";

/// どのコマンドとして読むか
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellKind {
    /// M-!（`insert` なら C-u。出力をポイントに入れる）
    Command { insert: bool },
    /// M-|（`replace` なら C-u。リージョンを出力で置き換える）
    Region { replace: bool },
    /// M-&
    Async,
}

/// 出力をどこへ出すか
enum Target {
    /// エコー領域か *Shell Command Output*
    Output,
    /// バッファの位置に入れる（C-u M-!）
    Insert { buf: u32, at: AnchorId },
    /// バッファの範囲を置き換える（C-u M-|）
    Replace { buf: u32, start: AnchorId, end: AnchorId },
    /// 届いたそばから足す（M-&）
    Async { buf: u32, dec: StreamDecoder },
}

/// 動いているコマンド
pub(super) struct ShellRun {
    view: u32,
    command: String,
    target: Target,
    out: Vec<u8>,
    enc: Option<&'static encoding_rs::Encoding>,
}

impl ShellRun {
    /// 終わるまでエコー領域で待つもの（M-! と M-|）
    fn waits(&self) -> bool {
        !matches!(self.target, Target::Async { .. })
    }
}

impl Editor {
    /// M-! / M-| / M-&: コマンドを読む
    pub(super) fn shell_command_read(&mut self, id: u32, kind: ShellKind) -> Result<(), String> {
        if matches!(kind, ShellKind::Region { .. }) {
            self.mark(id).ok_or("マークが無い")?;
        }
        let modifies = matches!(kind, ShellKind::Command { insert: true } | ShellKind::Region { replace: true });
        if modifies && self.cur(id).read_only {
            return Err(format!("{} は読み取り専用", self.cur(id).name));
        }
        let prompt = match kind {
            ShellKind::Command { .. } => "シェルのコマンド: ",
            ShellKind::Region { .. } => "リージョンを渡すシェルのコマンド: ",
            ShellKind::Async => "非同期で動かすシェルのコマンド: ",
        };
        self.read(id, prompt, "", None, Read::Shell(kind));
        Ok(())
    }

    /// 読んだコマンドを動かし始める
    pub(super) fn shell_command_start(&mut self, id: u32, kind: ShellKind, command: String) -> Result<(), String> {
        let mut command = command.trim().to_string();
        if command.is_empty() {
            return Err("コマンドが空".into());
        }
        // M-! の末尾の & は M-&（emacs と同じ）
        let mut kind = kind;
        if kind == (ShellKind::Command { insert: false })
            && let Some(c) = command.strip_suffix('&')
        {
            command = c.trim_end().to_string();
            kind = ShellKind::Async;
        }
        if kind != ShellKind::Async && self.shell_runs.values().any(|r| r.view == id && r.waits()) {
            return Err("ほかのシェルのコマンドを実行中（C-g で止める）".into());
        }
        let coding = crate::file::parse_coding(&self.global.shell_coding);
        let enc = shell::encoding_of(coding);
        // 入力の改行コード。指定（-unix / -dos）が無ければ、Windows は CRLF（Windows の sort などは、LF だけの
        // 入力を読めない。emacs と同じ）
        let crlf = match coding.and_then(|c| c.eol) {
            Some(eol) => eol == crate::file::Eol::Crlf,
            None => cfg!(windows),
        };
        let program = match &self.global.shell_program {
            p if p.is_empty() => shell::default_program(),
            p => p.clone(),
        };
        let p = self.point(id);
        let b = self.views[&id].buf;
        let mut input = None;
        let target = match kind {
            ShellKind::Command { insert: false } => Target::Output,
            ShellKind::Command { insert: true } => {
                let at = self.bufs.get_mut(&b).expect("ある").buf.create_anchor(Buffer::MARKS, p, Bias::Left);
                Target::Insert { buf: b, at }
            }
            ShellKind::Region { replace } => {
                let r = self.region(id)?;
                let mut text = self.cur(id).buf.slice(r.clone());
                if crlf {
                    text = text.replace('\n', "\r\n");
                }
                input = Some(match enc {
                    Some(e) => e.encode(&text).0.into_owned(),
                    None => text.into_bytes(),
                });
                if replace {
                    let e = &mut self.bufs.get_mut(&b).expect("ある").buf;
                    let start = e.create_anchor(Buffer::MARKS, r.start, Bias::Left);
                    let end = e.create_anchor(Buffer::MARKS, r.end, Bias::Right);
                    Target::Replace { buf: b, start, end }
                } else {
                    Target::Output
                }
            }
            ShellKind::Async => {
                let buf = self.async_output_buffer();
                self.show_in_other_window(id, buf);
                Target::Async { buf, dec: StreamDecoder::new(enc) }
            }
        };
        let cwd = self.default_directory(id);
        let job = self.shell.start(ShellReq { program, command: command.clone(), cwd, input });
        let waits = !matches!(target, Target::Async { .. });
        self.shell_runs.insert(job, ShellRun { view: id, command: command.clone(), target, out: Vec::new(), enc });
        if waits {
            self.echo(id, format!("実行中: {command}（C-g で止める）"));
        } else {
            self.echo(id, format!("{command} を動かし始めた（{ASYNC} を閉じると止める）"));
        }
        Ok(())
    }

    /// M-& の出力のバッファ。動いていなければ前のものを空にして使い、動いていれば別の名前で作る
    fn async_output_buffer(&mut self) -> u32 {
        let busy = |ed: &Editor, b: u32| {
            ed.shell_runs.values().any(|r| matches!(&r.target, Target::Async { buf, .. } if *buf == b))
        };
        if let Some(b) = self.buffer_by_name(ASYNC).filter(|b| !busy(self, *b)) {
            let e = &mut self.bufs.get_mut(&b).expect("ある").buf;
            let len = e.len_bytes();
            e.edit(0..len, "");
            e.clear_undo();
            e.set_base();
            return b;
        }
        let name = self.unique_name(ASYNC);
        self.create_buffer(&name, Buffer::new())
    }

    /// 裏で動いているコマンドからの知らせ
    pub fn poll_shell(&mut self) {
        for (job, ev) in self.shell.take() {
            let Some(run) = self.shell_runs.get_mut(&job) else { continue };
            match ev {
                ShellEv::Out(bytes) => match &mut run.target {
                    Target::Async { buf, dec } => {
                        let text = dec.push(&bytes, false);
                        let b = *buf;
                        self.append_output(b, &text);
                    }
                    _ => run.out.extend_from_slice(&bytes),
                },
                ShellEv::Done(result) => {
                    let run = self.shell_runs.remove(&job).expect("ある");
                    self.shell_finish(run, result);
                }
            }
        }
    }

    /// 出力をバッファの末尾に足す（undo には残さず、変更の印も付けない）
    fn append_output(&mut self, b: u32, text: &str) {
        let Some(e) = self.bufs.get_mut(&b) else { return };
        if text.is_empty() {
            return;
        }
        let len = e.buf.len_bytes();
        e.buf.edit(len..len, text);
        e.buf.clear_undo();
        e.buf.set_base();
    }

    fn shell_finish(&mut self, run: ShellRun, result: Result<Option<i32>, String>) {
        let id = run.view;
        let code = match result {
            Ok(c) => c,
            Err(e) => {
                self.drop_targets(&run.target);
                self.log_message(&e);
                if self.views.contains_key(&id) {
                    self.echo(id, e);
                }
                return;
            }
        };
        let failed = match code {
            Some(0) => None,
            Some(n) => Some(format!("終了コード {n}")),
            None => Some("シグナルで終わった".to_string()),
        };
        match run.target {
            Target::Async { buf, mut dec } => {
                let rest = dec.push(&[], true);
                self.append_output(buf, &rest);
                let msg = format!("{} が終わった（{}）", run.command, failed.as_deref().unwrap_or("終了コード 0"));
                self.log_message(&msg);
                if self.views.contains_key(&id) {
                    self.echo(id, msg);
                }
            }
            Target::Output => {
                let text = shell::decode_all(&run.out, run.enc);
                self.shell_output(id, &text, failed);
            }
            Target::Insert { buf, at } => {
                let text = shell::decode_all(&run.out, run.enc);
                let Some(e) = self.bufs.get_mut(&buf) else { return };
                let p = e.buf.anchor(Buffer::MARKS, at);
                e.buf.remove_anchor(Buffer::MARKS, at);
                e.buf.undo_boundary();
                e.buf.set_undo_point(p);
                e.buf.edit(p..p, &text);
                e.buf.undo_boundary();
                self.after_shell_edit(id, buf, p, p + text.len(), failed);
            }
            Target::Replace { buf, start, end } => {
                let text = shell::decode_all(&run.out, run.enc);
                let Some(e) = self.bufs.get_mut(&buf) else { return };
                let (s, t) = (e.buf.anchor(Buffer::MARKS, start), e.buf.anchor(Buffer::MARKS, end));
                e.buf.remove_anchor(Buffer::MARKS, start);
                e.buf.remove_anchor(Buffer::MARKS, end);
                e.buf.undo_boundary();
                e.buf.set_undo_point(s);
                e.buf.edit(s..t.max(s), &text);
                e.buf.undo_boundary();
                self.after_shell_edit(id, buf, s, s + text.len(), failed);
            }
        }
    }

    /// 入れた（置き換えた）後: ポイントを先頭に、マークを末尾に置く（emacs と同じ）
    fn after_shell_edit(&mut self, id: u32, buf: u32, start: usize, end: usize, failed: Option<String>) {
        if self.views.get(&id).is_some_and(|v| v.buf == buf) {
            self.set_point(id, start);
            self.set_mark(id, end, false);
            match failed {
                Some(f) => self.echo(id, format!("（シェルのコマンドは{f}）")),
                None => self.echo(id, ""),
            }
        }
    }

    /// M-! と M-| の出力を見せる。1 行ならエコー領域に、2 行以上なら *Shell Command Output* を
    /// ほかのウィンドウに（どちらでも、そのバッファに入れておく。emacs と同じ）
    fn shell_output(&mut self, id: u32, text: &str, failed: Option<String>) {
        if !self.views.contains_key(&id) {
            return;
        }
        if text.is_empty() {
            let msg = match failed {
                Some(f) => format!("（シェルのコマンドは{f}。出力は無い）"),
                None => "（シェルのコマンドは出力なしで終わった）".to_string(),
            };
            self.echo(id, msg);
            return;
        }
        let b = match self.buffer_by_name(OUTPUT) {
            Some(b) => b,
            None => self.create_buffer(OUTPUT, Buffer::new()),
        };
        {
            let e = &mut self.bufs.get_mut(&b).expect("ある").buf;
            let len = e.len_bytes();
            e.edit(0..len, text);
            e.clear_undo();
            e.set_base();
        }
        let note = failed.map(|f| format!("（{f}）")).unwrap_or_default();
        let body = text.strip_suffix('\n').unwrap_or(text);
        if !body.contains('\n') {
            self.echo(id, format!("{body}{note}"));
            return;
        }
        self.show_in_other_window(id, b);
        self.for_window_showing(id, b, |ed, id| ed.set_point(id, 0));
        let lines = body.lines().count();
        self.echo(id, format!("出力は {lines} 行（{OUTPUT}）{note}"));
    }

    /// C-g: このクライアントが待っているコマンドを止める（止めたら true）
    pub(super) fn shell_cancel_view(&mut self, id: u32) -> bool {
        let jobs: Vec<u64> =
            self.shell_runs.iter().filter(|(_, r)| r.view == id && r.waits()).map(|(j, _)| *j).collect();
        for j in &jobs {
            self.shell.cancel(*j);
            let run = self.shell_runs.remove(j).expect("ある");
            self.drop_targets(&run.target);
        }
        !jobs.is_empty()
    }

    /// バッファを閉じるとき: その出力を受けているコマンドを止める
    pub(super) fn shell_buffer_killed(&mut self, b: u32) {
        let jobs: Vec<u64> = self
            .shell_runs
            .iter()
            .filter(|(_, r)| match &r.target {
                Target::Async { buf, .. } | Target::Insert { buf, .. } | Target::Replace { buf, .. } => *buf == b,
                Target::Output => false,
            })
            .map(|(j, _)| *j)
            .collect();
        for j in jobs {
            self.shell.cancel(j);
            self.shell_runs.remove(&j);
        }
    }

    /// クライアントが離れたとき: 待っていたコマンドを止める（M-& は動かし続ける）
    pub(super) fn shell_view_removed(&mut self, id: u32) {
        self.shell_cancel_view(id);
    }

    fn drop_targets(&mut self, t: &Target) {
        let anchors: Vec<(u32, AnchorId)> = match t {
            Target::Insert { buf, at } => vec![(*buf, *at)],
            Target::Replace { buf, start, end } => vec![(*buf, *start), (*buf, *end)],
            _ => Vec::new(),
        };
        for (b, a) in anchors {
            if let Some(e) = self.bufs.get_mut(&b) {
                e.buf.remove_anchor(Buffer::MARKS, a);
            }
        }
    }

    /// バックエンドを止めるとき: 動いているコマンドを止める（プロセスグループを分けているので、放っておくと残る）
    pub fn shell_shutdown(&mut self) {
        let jobs: Vec<u64> = self.shell_runs.keys().copied().collect();
        for j in jobs {
            self.shell.cancel(j);
        }
        self.shell_runs.clear();
        let until = std::time::Instant::now() + std::time::Duration::from_millis(500);
        while self.shell.running() > 0 && std::time::Instant::now() < until {
            std::thread::sleep(std::time::Duration::from_millis(5));
            self.shell.take();
        }
    }

    /// テスト: 動いているコマンドがすべて終わるまで待つ
    #[cfg(test)]
    pub(super) fn shell_wait(&mut self) {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while !self.shell_runs.is_empty() || self.shell.running() > 0 {
            assert!(std::time::Instant::now() < until, "シェルのコマンドが終わらない");
            std::thread::sleep(std::time::Duration::from_millis(5));
            self.poll_shell();
        }
    }
}
