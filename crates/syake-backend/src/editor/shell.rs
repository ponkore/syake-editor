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
//! - M-! と M-| の標準エラーは、別のバッファ（設定の shell.error_buffer）に入れ、何か出たらほかのウィンドウに出す
//!   （emacs の shell-command-default-error-buffer）。C-u M-! で標準エラーがバッファに混ざらない
//! - コマンドを読むとき、TAB でポイントの前の語をファイル名として補う（シェルの補完と同じく、
//!   1 つなら補い、いくつもあれば共通の部分まで補って、候補をエコー領域に並べる）

use syake_buffer::{AnchorId, Bias, Buffer};
use syake_i18n::tr;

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
    /// 標準エラー（分けるときだけ）
    err: Vec<u8>,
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
            self.mark(id).ok_or_else(|| tr!("The mark is not set"))?;
        }
        let modifies = matches!(kind, ShellKind::Command { insert: true } | ShellKind::Region { replace: true });
        if modifies && self.cur(id).read_only {
            return Err(tr!("{name} is read-only", name = self.cur(id).name));
        }
        let prompt = match kind {
            ShellKind::Command { .. } => tr!("Shell command: "),
            ShellKind::Region { .. } => tr!("Shell command on region: "),
            ShellKind::Async => tr!("Async shell command: "),
        };
        self.read(id, prompt, "", None, Read::Shell(kind));
        Ok(())
    }

    /// 読んだコマンドを動かし始める
    pub(super) fn shell_command_start(&mut self, id: u32, kind: ShellKind, command: String) -> Result<(), String> {
        let mut command = command.trim().to_string();
        if command.is_empty() {
            return Err(tr!("The command is empty"));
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
            return Err(tr!("Another shell command is running (C-g stops it)"));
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
        let waits = !matches!(target, Target::Async { .. });
        let split_stderr = waits && !self.global.shell_error_buffer.is_empty();
        let job = self.shell.start(ShellReq {
            program,
            command: command.clone(),
            cwd,
            input,
            split_stderr,
            direct: false,
            env: Vec::new(),
        });
        let run = ShellRun { view: id, command: command.clone(), target, out: Vec::new(), err: Vec::new(), enc };
        self.shell_runs.insert(job, run);
        if waits {
            self.echo(id, tr!("Running: {command} (C-g stops it)", command));
        } else {
            self.echo(id, tr!("Started {command} (killing {buffer} stops it)", command, buffer = ASYNC));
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
                ShellEv::Err(bytes) => run.err.extend_from_slice(&bytes),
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
            Some(n) => Some(tr!("exit code {code}", code = n)),
            None => Some(tr!("killed by a signal")),
        };
        let errors = shell::decode_all(&run.err, run.enc);
        // 標準エラーは、出力を見せた後で別のウィンドウに（出力が *Shell Command Output* なら、その下に分ける）
        let failed = if errors.is_empty() || !self.views.contains_key(&id) {
            failed
        } else {
            let name = self.global.shell_error_buffer.clone();
            let lines = errors.lines().count();
            Some(match failed {
                Some(f) => tr!("{status}, {lines} lines on stderr ({name})", status = f, lines, name),
                None => tr!("{lines} lines on stderr ({name})", lines, name),
            })
        };
        self.shell_finish_target(run, failed);
        if !errors.is_empty() && self.views.contains_key(&id) {
            self.shell_show_errors(id, &errors);
        }
    }

    fn shell_finish_target(&mut self, run: ShellRun, failed: Option<String>) {
        let id = run.view;
        match run.target {
            Target::Async { buf, mut dec } => {
                let rest = dec.push(&[], true);
                self.append_output(buf, &rest);
                let msg = tr!(
                    "{command} finished ({status})",
                    command = run.command,
                    status = failed.unwrap_or_else(|| tr!("exit code 0"))
                );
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

    /// 標準エラーを shell.error_buffer に入れて、ほかのウィンドウに出す。*Shell Command Output* を出していれば、
    /// そのウィンドウを上下に分けて下に出す
    fn shell_show_errors(&mut self, id: u32, text: &str) {
        let name = self.global.shell_error_buffer.clone();
        let b = match self.buffer_by_name(&name) {
            Some(b) => b,
            None => self.create_buffer(&name, Buffer::new()),
        };
        {
            let e = &mut self.bufs.get_mut(&b).expect("ある").buf;
            let len = e.len_bytes();
            e.edit(0..len, text);
            e.clear_undo();
            e.set_base();
        }
        let out_win = self.buffer_by_name(OUTPUT).and_then(|o| self.views[&id].other_window_showing(o));
        if let Some(w) = out_win.filter(|_| !self.views[&id].shows(b))
            && self.split_other_window_for(id, w, b)
        {
            return;
        }
        self.show_in_other_window(id, b);
        self.for_window_showing(id, b, |ed, id| ed.set_point(id, 0));
    }

    /// 入れた（置き換えた）後: ポイントを先頭に、マークを末尾に置く（emacs と同じ）
    fn after_shell_edit(&mut self, id: u32, buf: u32, start: usize, end: usize, failed: Option<String>) {
        if self.views.get(&id).is_some_and(|v| v.buf == buf) {
            self.set_point(id, start);
            self.set_mark(id, end, false);
            match failed {
                Some(f) => self.echo(id, tr!("(The shell command failed: {status})", status = f)),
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
                Some(f) => tr!("(The shell command failed with no output: {status})", status = f),
                None => tr!("(The shell command succeeded with no output)"),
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
        let note = failed.map(|f| tr!(" ({status})", status = f)).unwrap_or_default();
        let body = text.strip_suffix('\n').unwrap_or(text);
        if !body.contains('\n') {
            self.echo(id, format!("{body}{note}"));
            return;
        }
        self.show_in_other_window(id, b);
        self.for_window_showing(id, b, |ed, id| ed.set_point(id, 0));
        let lines = body.lines().count();
        self.echo(id, tr!("{lines} lines of output ({buffer}){note}", lines, buffer = OUTPUT, note));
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

/// TAB で補ったもの
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Completed {
    pub text: String,
    pub cursor: usize,
    /// 候補がいくつもあれば、その一覧
    pub cands: Option<String>,
}

/// シェルか端末のプロセスが終わったことの知らせ
pub(super) fn exited(program: &str, code: Option<u32>) -> String {
    match code {
        Some(0) => tr!("Process {program} finished", program),
        Some(code) => tr!("Process {program} exited with code {code}", program, code),
        None => tr!("Process {program} exited (code unknown)", program),
    }
}

/// シェルのコマンドの、ポイントの前の語をファイル名として補う（`sep` はディレクトリの後ろに付ける区切り）。
/// Unix では、空白などの前の `\` を逃がしとして読み、補った名前にも付ける。`"` で始まる語は逃がさない
pub(super) fn complete_file_word(
    text: &str,
    cursor: usize,
    dir: &std::path::Path,
    sep: char,
) -> Result<Completed, String> {
    const SPECIAL: &[char] = &[' ', '\t', '\'', '"', '\\', '(', ')', '&', ';', '|', '<', '>', '$', '`', '*', '?', '['];
    let unix = !cfg!(windows);
    let before = &text[..cursor];
    // 語の始まり（Unix では `\ ` は語の中。`"` の中の空白も語の中）
    let mut start = 0;
    let mut quoted = false;
    let mut it = before.char_indices();
    while let Some((i, c)) = it.next() {
        if unix && c == '\\' && !quoted {
            it.next();
        } else if c == '"' {
            quoted = !quoted;
        } else if c.is_whitespace() && !quoted {
            start = i + c.len_utf8();
        }
    }
    let raw = &before[start..];
    let (quote, body) = match raw.strip_prefix('"') {
        Some(rest) => ("\"", rest),
        None => ("", raw),
    };
    let word = if unix && quote.is_empty() {
        let mut w = String::new();
        let mut cs = body.chars();
        while let Some(c) = cs.next() {
            w.push(if c == '\\' { cs.next().unwrap_or('\\') } else { c });
        }
        w
    } else {
        body.to_string()
    };
    let (dir_part, name) = super::complete::split_dir(&word);
    let fold = |s: &str| if cfg!(windows) { s.to_lowercase() } else { s.to_string() };
    let rd = std::fs::read_dir(super::complete::expand_dir(dir_part, dir)).map_err(|_| tr!("Nothing to complete"))?;
    let mut cands: Vec<(String, bool)> = rd
        .filter_map(Result::ok)
        .map(|e| (e.file_name().to_string_lossy().into_owned(), std::fs::metadata(e.path()).is_ok_and(|m| m.is_dir())))
        .filter(|(n, _)| fold(n).starts_with(&fold(name)) && (name.starts_with('.') || !n.starts_with('.')))
        .collect();
    if cands.is_empty() {
        return Err(tr!("Nothing to complete"));
    }
    cands.sort();
    // 共通の部分（文字の単位で）
    let first = &cands[0].0;
    let mut common = first.len();
    for (c, _) in &cands[1..] {
        let n = first
            .char_indices()
            .zip(c.chars())
            .take_while(|((_, a), b)| fold(&a.to_string()) == fold(&b.to_string()))
            .last()
            .map_or(0, |((i, a), _)| i + a.len_utf8());
        common = common.min(n);
    }
    let mut done = first[..common].to_string();
    let single = cands.len() == 1;
    if single {
        done.push(if cands[0].1 { sep } else { ' ' });
    }
    let escape = |s: &str| -> String {
        if !unix || !quote.is_empty() {
            return s.to_string();
        }
        s.chars().fold(String::new(), |mut out, c| {
            if SPECIAL.contains(&c) {
                out.push('\\');
            }
            out.push(c);
            out
        })
    };
    let mut new_word = format!("{quote}{}", escape(dir_part));
    match done.strip_suffix(' ') {
        // 引用符の中のファイル名は、引用符を閉じてから空白
        Some(d) if single && !quote.is_empty() => new_word.push_str(&format!("{d}\" ")),
        Some(d) if single => new_word.push_str(&(escape(d) + " ")),
        _ => new_word.push_str(&escape(&done)),
    }
    let mut out = text[..start].to_string();
    out.push_str(&new_word);
    let cursor = out.len();
    out.push_str(&text[before.len()..]);
    let list = (!single).then(|| {
        let names: Vec<String> =
            cands.iter().take(30).map(|(n, d)| if *d { format!("{n}{sep}") } else { n.clone() }).collect();
        let more = if cands.len() > 30 { tr!(" … ({count} more)", count = cands.len() - 30) } else { String::new() };
        format!("{}{more}", names.join("  "))
    });
    Ok(Completed { text: out, cursor, cands: list })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn シェルのコマンドの語をファイル名として補う() {
        let d = std::env::temp_dir().join(format!("syake-shell-complete-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("src dir")).unwrap();
        for f in ["main.rs", "map.txt", ".hidden", "src dir/x.txt"] {
            std::fs::write(d.join(f), "").unwrap();
        }
        let c = |t: &str| complete_file_word(t, t.len(), &d, '/');
        // 1 つなら補って空白を付ける。後ろの入力はそのまま
        let r = complete_file_word("cat mai | wc", 7, &d, '/').unwrap();
        assert_eq!((r.text.as_str(), r.cursor, r.cands), ("cat main.rs  | wc", 12, None));
        // いくつもあれば共通の部分まで、候補を並べる
        let r = c("cat ma").unwrap();
        assert_eq!((r.text.as_str(), r.cands.as_deref()), ("cat ma", Some("main.rs  map.txt")));
        // 隠しファイルは . で始めたときだけ
        assert_eq!(c("cat .h").unwrap().text, "cat .hidden ");
        assert!(c("cat zz").is_err());
        if cfg!(windows) {
            assert_eq!(c("type sr").unwrap().text, "type src dir/");
        } else {
            // 空白は逃がす。逃がした語の続きも補う
            assert_eq!(c("ls sr").unwrap().text, "ls src\\ dir/");
            assert_eq!(c("ls src\\ dir/").unwrap().text, "ls src\\ dir/x.txt ");
            assert_eq!(c("ls \"src dir/").unwrap().text, "ls \"src dir/x.txt\" ");
        }
        let _ = std::fs::remove_dir_all(&d);
    }
}
