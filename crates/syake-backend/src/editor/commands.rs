//! 移動と編集のコマンド（docs/concept-r4.md §5-1）。
//!
//! 単語は「同じ種類の文字の並び」。英数字、ひらがな、カタカナ、漢字を別の種類にする
//! （emacs の日本語の単語の区切りと同じく、文字の種類が変わるところで区切る）。

use std::ops::Range;
use syake_i18n::tr;

use syake_buffer::Buffer;

use super::diff::DiffKind;
use super::keymap::Cmd;
use super::minibuf::Read;
use super::minibuf::Switch;
use super::render::byte_at_col;
use super::shell::ShellKind;
use super::{Arg, Editor};

/// 単語の文字の種類（0 は単語の文字ではない）
pub(super) fn word_class(c: char) -> u8 {
    match c {
        '\u{3041}'..='\u{309F}' => 2,
        '\u{30A0}'..='\u{30FF}' | '\u{31F0}'..='\u{31FF}' | '\u{FF66}'..='\u{FF9F}' => 3,
        '\u{4E00}'..='\u{9FFF}' | '\u{3400}'..='\u{4DBF}' | '\u{F900}'..='\u{FAFF}' | '々' | '〆' => 4,
        c if c.is_alphanumeric() => 1,
        _ => 0,
    }
}

/// kill を続けたときに追記するコマンド
pub(super) fn is_kill(c: Option<Cmd>) -> bool {
    matches!(c, Some(Cmd::KillLine | Cmd::KillWord | Cmd::BackwardKillWord | Cmd::KillRegion | Cmd::KillRingSave))
}

/// テキストを変えるコマンド（読み取り専用のバッファでは使えない）
fn modifies(c: Cmd) -> bool {
    use Cmd::*;
    matches!(
        c,
        SelfInsert
            | Newline
            | OpenLine
            | InsertTab
            | DeleteChar
            | DeleteBackwardChar
            | DeleteHorizontalSpace
            | DeleteTrailingWhitespace
            | JustOneSpace
            | DeleteIndentation
            | TransposeChars
            | KillSexp
            | TransposeSexps
            | UpcaseWord
            | DowncaseWord
            | CapitalizeWord
            | KillLine
            | KillWord
            | BackwardKillWord
            | KillRegion
            | Yank
            | YankPop
            | Undo
            | UndoRedo
            | CompletionAccept
            | QueryReplace
            | QueryReplaceRegexp
            | FillParagraph
    )
}

type R = Result<(), String>;

/// OSC 52 で送る大きさの上限（バイト）。大きすぎると受け付けない端末がある
const OSC52_MAX: usize = 100_000;

impl Editor {
    pub(super) fn buf(&self, id: u32) -> &Buffer {
        &self.cur(id).buf
    }

    /// 表示しているバッファを編集する
    pub(super) fn edit(&mut self, id: u32, range: Range<usize>, text: &str) {
        self.cur_mut(id).buf.edit(range, text);
    }

    /// ポイントに入れて、ポイントを後ろへ動かす（ポイントは Left なので、入れた文字の前に残るため）
    fn insert(&mut self, id: u32, s: &str) {
        let p = self.point(id);
        self.edit(id, p..p, s);
        self.set_point(id, p + s.len());
    }

    pub(super) fn mark(&self, id: u32) -> Option<usize> {
        let e = self.cur(id);
        e.mark_set.then(|| e.buf.anchor(Buffer::MARKS, e.mark))
    }

    pub(super) fn set_mark(&mut self, id: u32, offset: usize, active: bool) {
        let e = self.cur_mut(id);
        e.buf.move_anchor(Buffer::MARKS, e.mark, offset);
        e.mark_set = true;
        e.mark_active = active;
        e.rect_mark = false;
    }

    /// リージョン（マークとポイントの間）
    pub(super) fn region(&self, id: u32) -> Result<Range<usize>, String> {
        let m = self.mark(id).ok_or_else(|| tr!("The mark is not set"))?;
        let p = self.point(id);
        Ok(m.min(p)..m.max(p))
    }

    // -----------------------------------------------------------------------
    // 位置の計算
    // -----------------------------------------------------------------------

    pub(super) fn forward_word_from(&self, id: u32, p: usize) -> usize {
        let mut it = self.buf(id).chars_from(p).skip_while(|(_, c)| word_class(*c) == 0).peekable();
        let Some(&(_, first)) = it.peek() else { return self.buf(id).len_bytes() };
        let class = word_class(first);
        it.find(|(_, c)| word_class(*c) != class).map_or(self.buf(id).len_bytes(), |(o, _)| o)
    }

    fn backward_word_from(&self, id: u32, p: usize) -> usize {
        let mut it = self.buf(id).chars_before(p).skip_while(|(_, c)| word_class(*c) == 0).peekable();
        let Some(&(_, first)) = it.peek() else { return 0 };
        let class = word_class(first);
        let mut start = p;
        for (o, c) in it {
            if word_class(c) != class {
                break;
            }
            start = o;
        }
        start
    }

    fn line_is_blank(&self, id: u32, line: usize) -> bool {
        self.buf(id).line(line).trim().is_empty()
    }

    fn forward_paragraph_from(&self, id: u32, p: usize) -> usize {
        let b = self.buf(id);
        let last = b.line_count() - 1;
        let mut l = b.line_of(p);
        while l < last && self.line_is_blank(id, l) {
            l += 1;
        }
        while l < last && !self.line_is_blank(id, l) {
            l += 1;
        }
        if l == last && !self.line_is_blank(id, l) { b.len_bytes() } else { b.line_start(l) }
    }

    fn backward_paragraph_from(&self, id: u32, p: usize) -> usize {
        let b = self.buf(id);
        let mut l = b.line_of(p);
        if l > 0 && b.line_start(l) == p {
            l -= 1;
        }
        while l > 0 && self.line_is_blank(id, l) {
            l -= 1;
        }
        while l > 0 && !self.line_is_blank(id, l) {
            l -= 1;
        }
        b.line_start(l)
    }

    /// 行を `delta` だけ動かす（列は goal を保つ）
    fn move_lines(&mut self, id: u32, delta: i64) -> R {
        let p = self.point(id);
        let b = self.buf(id);
        let line = b.line_of(p);
        let (bid, m) = (self.views[&id].buf, self.metrics(id));
        let col = self.column_at(bid, p, m);
        let goal = self.views[&id].goal.unwrap_or(col);
        let last = b.line_count() - 1;
        let target = match self.hidden(bid) {
            None => (line as i64 + delta).clamp(0, last as i64) as usize,
            // 畳んだ行は飛び越す
            Some(h) => {
                let mut l = line;
                for _ in 0..delta.unsigned_abs() {
                    let next = if delta > 0 { h.down(l + 1) } else { h.up(l.saturating_sub(1)) };
                    if next > last || next == l {
                        break;
                    }
                    l = next;
                }
                l
            }
        };
        let off = if target == line && delta != 0 {
            // 先頭か末尾の行で、それ以上動けない
            let edge = if delta > 0 { b.len_bytes() } else { 0 };
            self.set_point(id, edge);
            self.views.get_mut(&id).expect("ある").goal = Some(goal);
            return Err(if delta > 0 { tr!("End of buffer") } else { tr!("Beginning of buffer") });
        } else {
            b.line_start(target) + byte_at_col(&self.line_cells(bid, target, m), goal, b.line(target).len())
        };
        self.set_point(id, off);
        self.views.get_mut(&id).expect("ある").goal = Some(goal);
        Ok(())
    }

    pub(super) fn goto_line(&mut self, id: u32, n: usize) {
        let b = self.buf(id);
        let line = n.saturating_sub(1).min(b.line_count() - 1);
        let off = b.line_start(line);
        let p = self.point(id);
        self.set_mark(id, p, false);
        self.set_point(id, off);
    }

    // -----------------------------------------------------------------------
    // kill と yank
    // -----------------------------------------------------------------------

    /// `range` を kill ring に入れる。直前も kill なら、最後のものに追記する（`before` なら前に）
    pub(super) fn push_kill(&mut self, id: u32, text: String, before: bool) {
        if is_kill(self.views[&id].last_cmd) && !self.kill_ring.is_empty() {
            let k = &mut self.kill_ring[0];
            if before {
                k.insert_str(0, &text);
            } else {
                k.push_str(&text);
            }
        } else if !text.is_empty() {
            self.kill_ring.insert(0, text);
            self.kill_ring.truncate(self.global.kill_ring_max);
        } else {
            return;
        }
        let t = self.kill_ring[0].clone();
        self.clipboard_out(id, t);
    }

    /// kill ring の先頭に入れる（前の kill に足さない。拡張の kill-new）。ビューが無ければ端末には書かない
    pub(super) fn kill_new(&mut self, id: Option<u32>, text: String) {
        if text.is_empty() {
            return;
        }
        self.kill_ring.insert(0, text.clone());
        self.kill_ring.truncate(self.global.kill_ring_max);
        match id {
            Some(id) => self.clipboard_out(id, text),
            None => {
                if self.global.clipboard_os
                    && let Some(msg) = self.clipboard.write(&text)
                {
                    self.log_message(&msg);
                }
            }
        }
    }

    /// kill した内容を、OS のクリップボードと端末のクリップボード（OSC 52）に書く（設定で切れる）
    pub(super) fn clipboard_out(&mut self, id: u32, text: String) {
        // カーソルごとに kill している間は、つないだものを後で書く
        if self.each_cursor {
            return;
        }
        if self.global.clipboard_os
            && let Some(msg) = self.clipboard.write(&text)
        {
            self.log_message(&msg);
        }
        if self.views[&id].settings.clipboard_osc52 && text.len() <= OSC52_MAX {
            self.osc52.retain(|(x, _)| *x != id);
            self.osc52.push((id, text));
        }
    }

    /// C-y の前に: ほかのアプリでコピーしたものが OS のクリップボードにあれば、kill ring の先頭に入れる
    pub(super) fn clipboard_in(&mut self) {
        if self.global.clipboard_os
            && let Some(t) = self.clipboard.take_new()
            && self.kill_ring.first() != Some(&t)
        {
            self.kill_ring.insert(0, t);
            self.kill_ring.truncate(self.global.kill_ring_max);
        }
    }

    pub(super) fn kill(&mut self, id: u32, range: Range<usize>, before: bool) {
        let text = self.buf(id).slice(range.clone());
        self.push_kill(id, text, before);
        self.edit(id, range.clone(), "");
        self.set_point(id, range.start);
    }

    /// kill する。設定の editor.strict_pairs なら、括弧の釣り合いが崩れるときは断る
    fn kill_checked(&mut self, id: u32, range: Range<usize>, before: bool) -> R {
        if self.local(id).strict_pairs {
            self.strict_check(id, &range)?;
        }
        self.kill(id, range, before);
        Ok(())
    }

    fn yank_text(&mut self, id: u32, idx: usize) -> R {
        let t = self.kill_ring.get(idx).cloned().ok_or_else(|| tr!("The kill ring is empty"))?;
        let p = self.point(id);
        self.insert(id, &t);
        self.set_mark(id, p, false);
        self.yank_idx = idx;
        Ok(())
    }

    // -----------------------------------------------------------------------
    // 実行
    // -----------------------------------------------------------------------

    pub(super) fn exec(&mut self, id: u32, cmd: Cmd, arg: Option<Arg>, ch: Option<char>) -> R {
        use Cmd::*;
        let n = arg.map_or(1, |a| a.count());
        let raw = arg.is_some();
        if modifies(cmd) && self.cur(id).read_only {
            return Err(tr!("{name} is read-only", name = self.cur(id).name));
        }
        let p = self.point(id);
        let times = n.unsigned_abs() as usize;
        match cmd {
            // --- 移動 ---
            ForwardChar | BackwardChar => {
                let fwd = (cmd == ForwardChar) == (n >= 0);
                let mut q = p;
                for _ in 0..times {
                    let r = if fwd { self.buf(id).next_char(q) } else { self.buf(id).prev_char(q) };
                    if r == q {
                        self.set_point(id, q);
                        return Err(if fwd { tr!("End of buffer") } else { tr!("Beginning of buffer") });
                    }
                    q = r;
                }
                self.set_point(id, q);
            }
            NextLine => self.move_lines(id, n)?,
            PreviousLine => self.move_lines(id, -n)?,
            BeginningOfLine | EndOfLine => {
                let b = self.buf(id);
                let line = (b.line_of(p) as i64 + n - 1).clamp(0, b.line_count() as i64 - 1) as usize;
                let off = if cmd == BeginningOfLine { b.line_start(line) } else { b.line_end(line) };
                self.set_point(id, off);
            }
            BackToIndentation => {
                let b = self.buf(id);
                let line = b.line_of(p);
                let text = b.line(line);
                let indent = text.len() - text.trim_start_matches([' ', '\t']).len();
                self.set_point(id, b.line_start(line) + indent);
            }
            ForwardWord | BackwardWord => {
                let fwd = (cmd == ForwardWord) == (n >= 0);
                let mut q = p;
                for _ in 0..times {
                    q = if fwd { self.forward_word_from(id, q) } else { self.backward_word_from(id, q) };
                }
                self.set_point(id, q);
            }
            ForwardParagraph | BackwardParagraph => {
                let fwd = (cmd == ForwardParagraph) == (n >= 0);
                let mut q = p;
                for _ in 0..times {
                    q = if fwd { self.forward_paragraph_from(id, q) } else { self.backward_paragraph_from(id, q) };
                }
                self.set_point(id, q);
            }
            BeginningOfBuffer | EndOfBuffer => {
                // 範囲を選んでいる間は、マークを動かさずに範囲を伸ばす（emacs と同じ）
                let selecting = self.cur(id).mark_active;
                if !selecting {
                    self.set_mark(id, p, false);
                }
                let len = self.buf(id).len_bytes();
                // C-u 3 M-< は先頭から 3/10 の位置（emacs と同じ）
                let off = match (cmd, arg.and_then(|a| a.value)) {
                    (BeginningOfBuffer, Some(k)) => len * (k.clamp(0, 10) as usize) / 10,
                    (EndOfBuffer, Some(k)) => len - len * (k.clamp(0, 10) as usize) / 10,
                    (BeginningOfBuffer, None) => 0,
                    _ => len,
                };
                let off = self.buf(id).line_start(self.buf(id).line_of(off)).max(if off == len { len } else { 0 });
                self.set_point(id, off);
                if !selecting {
                    self.echo(id, tr!("Mark set"));
                }
            }
            MouseSetPoint => self.mouse_set_point(id)?,
            MouseDragRegion => self.mouse_drag_region(id)?,
            MouseSelectWord | MouseSelectLine => self.mouse_select_unit(id, cmd == MouseSelectLine)?,
            MouseYank => {
                self.mouse_set_point(id)?;
                self.views.get_mut(&id).expect("ある").drag = None;
                let live = self.vterm_live(self.views[&id].buf);
                return self.exec(id, if live { VtermYank } else { Yank }, None, None);
            }
            // ふだんは、マウスの下のウィンドウを動かす（[`Editor::mouse`] から）
            MwheelScroll => return Err(tr!("This command is for the mouse")),
            ScrollUp | ScrollDown => {
                let v = &self.views[&id];
                let page = v.text_rows().saturating_sub(v.settings.next_screen_context_lines).max(1) as isize;
                let rows = if raw { n as isize } else { page * n.signum() as isize };
                self.scroll_page(id, if cmd == ScrollUp { rows } else { -rows }, raw)?;
            }
            Recenter => self.recenter(id),
            ShellCommand => self.shell_command_read(id, ShellKind::Command { insert: raw })?,
            ShellCommandOnRegion => self.shell_command_read(id, ShellKind::Region { replace: raw })?,
            AsyncShellCommand => self.shell_command_read(id, ShellKind::Async)?,
            Shell => self.shell(id, raw)?,
            ComintSendInput => self.comint_send_input(id)?,
            ComintInterruptSubjob => self.comint_send_control(id, 0x03)?,
            ComintStopSubjob => self.comint_send_control(id, 0x1a)?,
            ComintQuitSubjob => self.comint_send_control(id, 0x1c)?,
            ComintSendEof => self.comint_send_eof(id)?,
            ComintDelcharOrMaybeEof => {
                if !self.comint_maybe_eof(id)? {
                    return self.exec(id, DeleteChar, arg, ch);
                }
            }
            ComintPreviousInput => self.comint_history(id, -n)?,
            ComintNextInput => self.comint_history(id, n)?,
            ComintKillInput => self.comint_kill_input(id)?,
            ComintBol => self.comint_bol(id)?,
            ComintPreviousPrompt => self.comint_prompt_move(id, -n)?,
            ComintNextPrompt => self.comint_prompt_move(id, n)?,
            ConsultHistory => self.comint_history_search(id)?,
            ComintDeleteOutput => self.comint_delete_output(id, raw)?,
            ComintShowOutput => self.comint_show_output(id)?,
            ComintClearBuffer => self.comint_clear_buffer(id)?,
            VtermSemiChar | VtermChar | VtermEmacs | VtermCopy | VtermCopyDone | VtermSendKey | VtermSendNextKey
            | VtermYank | VtermClear | VtermPreviousPrompt | VtermNextPrompt | VtermCopyOutput | VtermCopyAll => {
                self.vterm_command(id, cmd, n)?
            }
            SplitWindowBelow | SplitWindowRight => self.split_window(id, cmd == SplitWindowRight)?,
            OtherWindow => self.other_window(id, n)?,
            DeleteWindow => self.delete_window(id)?,
            DeleteOtherWindows => self.delete_other_windows(id)?,
            EnlargeWindow | ShrinkWindow => {
                self.enlarge_window(id, if cmd == EnlargeWindow { n } else { -n }, false)?
            }
            EnlargeWindowHorizontally | ShrinkWindowHorizontally => {
                self.enlarge_window(id, if cmd == EnlargeWindowHorizontally { n } else { -n }, true)?;
            }
            BalanceWindows => self.balance_windows(id),
            KillBufferAndWindow => {
                let b = self.views[&id].buf;
                let alone = self.views[&id].wins.others.is_empty();
                self.kill_buffer(id, b);
                // 閉じたら（尋ねていなければ）、ウィンドウも消す
                if !alone && !self.bufs.contains_key(&b) {
                    self.delete_window(id)?;
                }
            }
            GotoLine => match arg.and_then(|a| a.value) {
                Some(k) => self.goto_line(id, k.max(1) as usize),
                None => {
                    let (line, _) = self.line_col(id, p);
                    self.read(id, tr!("Goto line ({line}): ", line = line + 1), "", None, Read::GotoLine);
                }
            },

            // --- 編集 ---
            SelfInsert => {
                let c = ch.ok_or_else(|| tr!("No character to insert"))?;
                // 括弧と引用符の自動補完（数引数を付けたときは、そのまま入れる）
                if times == 1 && self.sp_insert(id, c) {
                    return Ok(());
                }
                self.insert(id, &c.to_string().repeat(times));
                if matches!(c, ')' | ']' | '}') && self.electric_indent(id) {
                    self.electric_close(id);
                }
            }
            Newline if times == 1 && self.sp_newline(id) => {}
            Newline if self.electric_indent(id) => {
                for _ in 0..times {
                    self.newline_and_indent(id);
                }
            }
            Newline => self.insert(id, &"\n".repeat(times)),
            OpenLine => {
                self.edit(id, p..p, &"\n".repeat(times));
            }
            InsertTab if self.electric_indent(id) && !raw => self.indent_for_tab(id),
            InsertTab => self.insert(id, &"\t".repeat(times)),
            QuotedInsert => {
                let v = self.views.get_mut(&id).expect("ある");
                v.quoted = true;
                v.echo = "C-q-".into();
            }
            // 空の対（`()` の間）の DEL は、両方を消す
            DeleteBackwardChar if !raw && self.sp_delete_pair(id) => {}
            DeleteChar | DeleteBackwardChar if !raw && self.local(id).strict_pairs => {
                self.strict_delete_char(id, cmd == DeleteChar)?;
            }
            DeleteChar | DeleteBackwardChar => {
                let fwd = (cmd == DeleteChar) == (n >= 0);
                let mut q = p;
                for _ in 0..times {
                    q = if fwd { self.buf(id).next_char(q) } else { self.buf(id).prev_char(q) };
                }
                if q == p {
                    return Err(if fwd { tr!("End of buffer") } else { tr!("Beginning of buffer") });
                }
                let range = p.min(q)..p.max(q);
                // 数引数を付けたときは kill ring に入れる（emacs と同じ）
                if raw {
                    self.kill_checked(id, range, !fwd)?;
                } else {
                    self.edit(id, range.clone(), "");
                    self.set_point(id, range.start);
                }
            }
            DeleteTrailingWhitespace => {
                let r = if self.cur(id).mark_active { Some(self.region(id)?) } else { None };
                let n = self.trim_trailing(self.views[&id].buf, r);
                self.echo(id, tr!("Deleted trailing whitespace on {n} lines", n));
            }
            DeleteHorizontalSpace | JustOneSpace => {
                let b = self.buf(id);
                let is_sp = |c: &(usize, char)| c.1 == ' ' || c.1 == '\t';
                let start = b.chars_before(p).take_while(is_sp).last().map_or(p, |(o, _)| o);
                let end = b.chars_from(p).find(|c| !is_sp(c)).map_or(b.len_bytes(), |(o, _)| o);
                let fill = if cmd == JustOneSpace { " " } else { "" };
                self.edit(id, start..end, fill);
                self.set_point(id, start + fill.len());
            }
            DeleteIndentation => {
                let b = self.buf(id);
                let line = b.line_of(p);
                if line == 0 {
                    return Ok(());
                }
                let text = b.line(line);
                let indent = text.len() - text.trim_start_matches([' ', '\t']).len();
                let prev = b.line(line - 1);
                let prev_trim = prev.trim_end_matches([' ', '\t']);
                let start = b.line_start(line - 1) + prev_trim.len();
                let end = b.line_start(line) + indent;
                let space = if prev_trim.is_empty() || indent == text.len() { "" } else { " " };
                self.edit(id, start..end, space);
                self.set_point(id, start);
            }
            TransposeChars => {
                let b = self.buf(id);
                let line_end = b.line_end(b.line_of(p));
                // 行末では、前の 2 文字を入れ替える
                let mid = if p == line_end { b.prev_char(p) } else { p };
                let a = b.prev_char(mid);
                let c = b.next_char(mid);
                if a == mid || c == mid {
                    return Err(tr!("No characters to transpose"));
                }
                let swapped = b.slice(mid..c) + &b.slice(a..mid);
                self.edit(id, a..c, &swapped);
                self.set_point(id, c);
            }
            // --- S 式（括弧の組、文字列、記号） ---
            ForwardSexp | BackwardSexp | ForwardList | BackwardList | DownList | BackwardUpList | KillSexp
            | MarkSexp | TransposeSexps => self.sexp_command(id, cmd, n)?,
            GotoMatchingParen => self.goto_matching_paren(id)?,
            UpcaseWord | DowncaseWord | CapitalizeWord => {
                let mut end = p;
                for _ in 0..times {
                    end = self.forward_word_from(id, end);
                }
                let text = self.buf(id).slice(p..end);
                let new = match cmd {
                    UpcaseWord => text.to_uppercase(),
                    DowncaseWord => text.to_lowercase(),
                    _ => capitalize(&text),
                };
                if new != text {
                    self.edit(id, p..end, &new);
                }
                self.set_point(id, p + new.len());
            }

            // --- kill と yank ---
            KillLine => {
                let b = self.buf(id);
                let line = b.line_of(p);
                let end = if raw {
                    let target = (line as i64 + n).clamp(0, b.line_count() as i64) as usize;
                    b.line_start(target)
                } else if self.local(id).strict_pairs {
                    self.strict_line_end(id)?
                } else {
                    let le = b.line_end(line);
                    // 行の残りが空白だけなら、改行まで kill する（emacs と同じ）
                    if b.slice(p..le).trim().is_empty() { b.next_char(le) } else { le }
                };
                if end == p {
                    return Err(tr!("End of buffer"));
                }
                self.kill_checked(id, p.min(end)..p.max(end), end < p)?;
            }
            KillWord | BackwardKillWord => {
                let fwd = (cmd == KillWord) == (n >= 0);
                let mut q = p;
                for _ in 0..times {
                    q = if fwd { self.forward_word_from(id, q) } else { self.backward_word_from(id, q) };
                }
                self.kill_checked(id, p.min(q)..p.max(q), !fwd)?;
            }
            KillRegion => {
                let r = self.region(id)?;
                // C-u C-w は、釣り合いが崩れても消す
                if raw {
                    self.kill(id, r, false);
                } else {
                    self.kill_checked(id, r, false)?;
                }
            }
            KillRingSave => {
                let r = self.region(id)?;
                let text = self.buf(id).slice(r);
                self.push_kill(id, text, false);
                self.cur_mut(id).mark_active = false;
                self.echo(id, tr!("Saved to the kill ring"));
            }
            Yank => {
                self.clipboard_in();
                self.yank_text(id, if raw { (n.max(1) - 1) as usize } else { 0 })?
            }
            YankPop => {
                if !matches!(self.views[&id].last_cmd, Some(Yank | YankPop)) {
                    return Err(tr!("The previous command was not a yank"));
                }
                let len = self.kill_ring.len();
                let r = self.region(id)?;
                self.edit(id, r.clone(), "");
                self.set_point(id, r.start);
                let idx = (self.yank_idx as i64 + n).rem_euclid(len as i64) as usize;
                self.yank_text(id, idx)?;
            }

            // --- マーク ---
            SetMark => {
                if raw {
                    // C-u C-SPC: マークへ戻る
                    let m = self.mark(id).ok_or_else(|| tr!("The mark is not set"))?;
                    self.set_point(id, m);
                } else if self.views[&id].last_cmd == Some(SetMark) && self.cur(id).mark_active {
                    self.cur_mut(id).mark_active = false;
                    self.echo(id, tr!("Mark deactivated"));
                } else {
                    self.set_mark(id, p, true);
                    self.echo(id, tr!("Mark set"));
                }
            }
            ExchangePointAndMark => {
                let m = self.mark(id).ok_or_else(|| tr!("The mark is not set"))?;
                self.set_mark(id, p, true);
                self.set_point(id, m);
            }
            MarkWholeBuffer => {
                let len = self.buf(id).len_bytes();
                self.set_mark(id, len, true);
                self.set_point(id, 0);
            }

            // --- undo ---
            Undo | UndoRedo => {
                for _ in 0..times {
                    let r = if cmd == Undo { self.cur_mut(id).buf.undo() } else { self.cur_mut(id).buf.redo() };
                    match r {
                        Some(q) => self.set_point(id, q),
                        None => {
                            return Err(if cmd == Undo {
                                tr!("No further undo information")
                            } else {
                                tr!("No further redo information")
                            });
                        }
                    }
                }
                self.echo(id, if cmd == Undo { "Undo" } else { "Redo" });
            }

            // --- ファイルとバッファ ---
            FindFile | FindFileOtherWindow => {
                let initial = self.dir_input(&self.default_directory(id));
                let other = cmd == FindFileOtherWindow;
                let prompt = if other { "Find file in other window: " } else { "Find file: " };
                self.read(id, prompt, &initial, None, Read::FindFile(other));
            }
            SaveBuffer => {
                let b = self.views[&id].buf;
                self.save_buffer(id, b, false);
            }
            WriteFile => self.start_write_file(id),
            SaveSomeBuffers => self.save_some_buffers(id),
            SwitchToBuffer | SwitchToBufferOtherWindow | DisplayBuffer => {
                let cur = self.views[&id].buf;
                let def = self.other_buffer(id, cur).map(|b| self.bufs[&b].name.clone());
                let (what, how) = match cmd {
                    SwitchToBuffer => (tr!("Switch to buffer"), Switch::Here),
                    SwitchToBufferOtherWindow => (tr!("Switch to buffer in other window"), Switch::OtherWindow),
                    _ => (tr!("Display buffer"), Switch::Display),
                };
                let prompt = match &def {
                    Some(d) => tr!("{what} ({default}): ", what, default = d),
                    None => format!("{what}: "),
                };
                self.read(id, prompt, "", def, Read::SwitchBuffer(how));
            }
            KillBuffer => {
                let name = self.cur(id).name.clone();
                self.read(id, tr!("Kill buffer ({name}): ", name), "", Some(name), Read::KillBuffer);
            }
            // 差分のバッファでは、差分を作り直す（diff-mode の g と同じ）
            RevertBuffer if self.cur(id).diff.is_some() => self.refresh_diff(id)?,
            RevertBuffer if self.cur(id).locs.is_some() => self.loc_refresh(id)?,
            RevertBuffer if self.cur(id).log.is_some() => self.vc_log_refresh(id)?,
            ScrollOtherWindow | ScrollOtherWindowDown => {
                let ws = self.window_ids(id);
                if ws.len() < 2 {
                    return Err(tr!("No other window"));
                }
                let sel = self.views[&id].wins.sel;
                let i = ws.iter().position(|w| *w == sel).expect("ある");
                let w = ws[(i + 1) % ws.len()];
                let c = if cmd == ScrollOtherWindow { ScrollUp } else { ScrollDown };
                self.in_window(id, w, |ed, id| ed.exec(id, c, arg, None))?;
            }
            RectangleMarkMode => {
                let p = self.point(id);
                let e = self.cur_mut(id);
                if e.mark_active && e.rect_mark {
                    e.rect_mark = false;
                    self.echo(id, tr!("Rectangle mark mode off (back to the normal region)"));
                } else {
                    if !e.mark_active {
                        self.set_mark(id, p, true);
                    }
                    self.cur_mut(id).rect_mark = true;
                    self.echo(id, tr!("Rectangle mark mode (C-w kills, M-w copies, C-x r t replaces, C-g quits)"));
                }
            }
            KmacroStartMacro => self.kmacro_start(id, arg.map(|a| a.count()))?,
            KmacroEndMacro => self.kmacro_end(id)?,
            KmacroEndAndCallMacro => self.kmacro_end_and_call(id, arg.map_or(1, |a| a.count()))?,
            MarkdownPreview => self.doc_preview(id, Some(super::preview::Doc::Markdown))?,
            AsciidocPreview => self.doc_preview(id, Some(super::preview::Doc::Asciidoc))?,
            LatexPreview => self.doc_preview(id, Some(super::preview::Doc::Latex))?,
            OrgPreview => self.doc_preview(id, Some(super::preview::Doc::Org))?,
            Preview => self.doc_preview(id, None)?,
            MarkdownPreviewToggleFollow | PreviewToggleFollow => self.markdown_preview_toggle_follow(id)?,
            MarkdownPreviewToggleSplit | PreviewToggleSplit => self.markdown_preview_toggle_split(id)?,
            MarkdownPreviewGotoSource => self.markdown_preview_goto_source(id)?,
            RevertBuffer if self.preview_refresh(id) => {}
            RevertBuffer => {
                let b = self.views[&id].buf;
                self.revert(id, b, None, false);
            }
            QuitWindow => self.quit_window(id),
            ServerEdit => self.server_edit(id)?,
            ServerEditAbort => self.server_edit_abort(id)?,
            SaveBuffersKillTerminal | KillSyake => self.kill_terminal(id),
            // C-u C-c C-a は参照ではなく、リージョンの中身を送る
            SendContextToAgent if arg.is_some_and(|a| a.universal > 0) => {
                self.send_region(id, crate::term::Target::Agent)?
            }
            SendContextToAgent => self.send_context_to_agent(id)?,
            SendRegionToAgent => self.send_region(id, crate::term::Target::Agent)?,
            SendRegion => self.send_region(id, crate::term::Target::Shell)?,
            SelectSendTarget => self.select_send_target(id)?,

            // --- 差分 ---
            DiffSinceReviewed => self.show_diff(id, DiffKind::Reviewed)?,
            DiffBufferWithFile => self.show_diff(id, DiffKind::File)?,
            ResolveExternalConflict => self.resolve_conflict_start(id)?,
            MarkReviewed => self.mark_reviewed(id),
            DiffHunkNext => self.diff_hunk_move(id, n)?,
            DiffHunkPrev => self.diff_hunk_move(id, -n)?,
            DiffGotoSource => self.diff_goto_source(id)?,

            // --- git ---
            VcDiff => self.vc_diff(id)?,
            VcNextChange => self.vc_change_move(id, n)?,
            VcPreviousChange => self.vc_change_move(id, -n)?,
            VcPrintLog => self.vc_print_log(id)?,
            VcLogShow => self.vc_log_show(id)?,
            VcAnnotate => self.vc_annotate(id)?,
            DiffOverlayMode => self.diff_overlay_mode(id, arg.is_some_and(|a| a.universal > 0))?,
            Filer => self.filer(id, arg.is_some_and(|a| a.universal > 0))?,
            FlymakeGotoNextError => self.diagnostic_move(id, n)?,
            FlymakeGotoPrevError => self.diagnostic_move(id, -n)?,
            LspRestart => self.lsp_restart(id)?,
            TrustProject => self.trust_project(id)?,
            UntrustProject => self.untrust_project(id)?,
            CompletionAtPoint => self.completion_at_point(id)?,
            XrefFindDefinitions => self.xref_find(id, super::xref::XrefKind::Definition, false)?,
            // C-u M-? は *xref* バッファに出す
            XrefFindReferences => self.xref_find(id, super::xref::XrefKind::References, raw)?,
            LspFindTypeDefinition => self.xref_find(id, super::xref::XrefKind::TypeDefinition, false)?,
            LspFindImplementation => self.xref_find(id, super::xref::XrefKind::Implementation, false)?,
            LspRename => self.lsp_rename(id)?,
            LspSignatureActivate => self.signature_activate(id)?,
            FlymakeShowBufferDiagnostics => {
                let b = self.views[&id].buf;
                self.diagnostics_list(id, Some(b))?;
            }
            FlymakeShowProjectDiagnostics => self.diagnostics_list(id, None)?,
            XrefGotoXref => self.loc_goto(id, true)?,
            XrefShowLocation => self.loc_goto(id, false)?,
            XrefNextLine => self.loc_next(id, n)?,
            XrefPrevLine => self.loc_next(id, -n)?,
            XrefGoBack => self.xref_go_back(id)?,
            DisplayLocalHelp => self.display_local_help(id)?,
            CompletionAccept => self.capf_accept(id)?,
            SnippetNextField => self.snippet_move(id, true)?,
            SnippetPrevField => self.snippet_move(id, false)?,
            DisplayLineNumbersMode => {
                let e = self.cur(id);
                if e.file.is_none() && e.name != super::SCRATCH {
                    return Err(tr!(
                        "Line numbers are not shown in {name} (only in files and *scratch*)",
                        name = e.name
                    ));
                }
                let on = self.gutter(id).numbers.is_none();
                self.set_own_setting(self.views[&id].buf, "gutter.line_numbers", Some(on.into()))?;
                let name = self.cur(id).name.clone();
                let msg = if on {
                    tr!("Showing line numbers in {name}", name)
                } else {
                    tr!("Hid the line numbers of {name}", name)
                };
                self.echo(id, msg);
            }
            RevertBufferWithCodingSystem => {
                let b = self.views[&id].buf;
                if self.bufs[&b].file.is_none() {
                    return Err(tr!("{name} is not visiting a file", name = self.bufs[&b].name));
                }
                let name = self.bufs[&b].name.clone();
                self.read(id, tr!("Coding system to reread {name} with: ", name), "", None, Read::Coding(b));
            }

            // --- 設定 ---
            DescribeSettings => self.describe_settings(id),
            FindConfigFile | FindProjectConfigFile => {
                let i = if cmd == FindConfigFile { 0 } else { 1 };
                let Some(p) = self.config_paths.get(i).cloned() else {
                    return Err(if i == 0 {
                        tr!("No configuration file is in use")
                    } else {
                        tr!("Not in a project, so there is no project configuration")
                    });
                };
                self.find_config_file(id, &p);
            }
            ReloadConfig => {
                if self.config_paths.is_empty() {
                    return Err(tr!("No configuration file is in use"));
                }
                self.reload_config(Some(id));
                self.ext_reload();
            }
            EvalExpression => self.read(id, "Eval: ", "", None, Read::Eval),
            ExtCommand => self.ext_command(id, arg)?,

            // --- 検索 ---
            IsearchForward | IsearchBackward => self.isearch_start(id, cmd == IsearchForward, false),
            IsearchForwardRegexp | IsearchBackwardRegexp => {
                self.isearch_start(id, cmd == IsearchForwardRegexp, true);
            }
            IsearchForwardMigemo | IsearchBackwardMigemo => {
                self.isearch_start(id, cmd == IsearchForwardMigemo, false);
                self.isearch_set_migemo(id, true);
            }
            QueryReplace => self.query_replace(id, false),
            QueryReplaceRegexp => self.query_replace(id, true),
            FillParagraph => self.fill_paragraph(id)?,

            // --- その他 ---
            ExecuteExtendedCommand => {
                // 数引数は、選んだコマンドに渡す（emacs と同じく、プロンプトの前に見せる）
                let prompt = arg.map_or("M-x ".to_string(), |a| match (a.value, a.universal) {
                    (None, 1) if !a.neg => "C-u M-x ".into(),
                    _ => format!("{} M-x ", a.count()),
                });
                self.read(id, &prompt, "", None, Read::Command);
                self.views.get_mut(&id).expect("ある").mx_arg = arg;
            }
            KeyboardQuit => self.keyboard_quit(id),
            UniversalArgument => {
                let v = self.views.get_mut(&id).expect("ある");
                let a = v.arg.get_or_insert_default();
                if a.value.is_none() && !a.neg {
                    a.universal += 1;
                } else {
                    // 数字の後の C-u は、数引数を終える（emacs と同じ）
                }
                v.echo = a.describe();
            }
            DigitArgument => {}
            NegativeArgument => {
                let v = self.views.get_mut(&id).expect("ある");
                let a = v.arg.get_or_insert_default();
                a.neg = !a.neg;
                v.echo = a.describe();
            }
            DescribeKey => {
                let v = self.views.get_mut(&id).expect("ある");
                v.describing = true;
                v.echo = "Describe key: ".into();
            }
            WhatCursorPosition => {
                let b = self.buf(id);
                let len = b.len_bytes();
                let (_, col) = self.line_col(id, p);
                let ch = b.chars_from(p).next().map(|(_, c)| c);
                let pct = p * 100 / len.max(1);
                let msg = match ch {
                    Some(c) => format!(
                        "Char: {} (U+{:04X})  point={p} of {len} ({pct}%)  column={col}",
                        printable(c),
                        c as u32
                    ),
                    None => format!("point={p} of {len} (EOB)  column={col}"),
                };
                self.echo(id, msg);
            }
        }
        Ok(())
    }

    pub(super) fn start_write_file(&mut self, id: u32) {
        let initial = self.dir_input(&self.default_directory(id));
        self.read(id, "Write file: ", &initial, None, Read::WriteFile);
    }

    /// 読み取り専用のバッファ `name` に `text` を入れて表示する（あれば中身を入れ替える）
    pub(super) fn show_text(&mut self, id: u32, name: &str, text: &str) {
        let b = match self.buffer_by_name(name) {
            Some(b) => {
                let e = self.bufs.get_mut(&b).expect("ある");
                let len = e.buf.len_bytes();
                e.buf.edit(0..len, text);
                e.buf.clear_undo();
                e.buf.set_base();
                b
            }
            None => {
                let b = self.create_buffer(name, Buffer::from_text(text));
                self.bufs.get_mut(&b).expect("作った").read_only = true;
                b
            }
        };
        self.switch_to(id, b);
        self.set_point(id, 0);
    }
}

fn capitalize(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_word = false;
    for c in s.chars() {
        if word_class(c) != 0 {
            if in_word {
                out.extend(c.to_lowercase());
            } else {
                out.extend(c.to_uppercase());
            }
            in_word = true;
        } else {
            out.push(c);
            in_word = false;
        }
    }
    out
}

/// what-cursor-position で見せる文字（制御文字は ^M のように）
fn printable(c: char) -> String {
    match c {
        '\n' => "C-j".into(),
        '\t' => "TAB".into(),
        c if c.is_control() => format!("^{}", char::from_u32((c as u32 ^ 0x40) & 0x7F).unwrap_or('?')),
        c => c.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 単語の文字の種類() {
        assert_eq!(word_class('a'), 1);
        assert_eq!(word_class('9'), 1);
        assert_eq!(word_class('_'), 0);
        assert_eq!(word_class('ひ'), 2);
        assert_eq!(word_class('カ'), 3);
        assert_eq!(word_class('ー'), 3);
        assert_eq!(word_class('漢'), 4);
        assert_eq!(word_class('。'), 0);
        assert_eq!(capitalize("hello WORLD foo"), "Hello World Foo");
    }
}
