//! ミニバッファ（エコー領域での入力）。ビューごとに 1 つ。
//!
//! - 文字列の入力: ファイル名、バッファ名、行番号、コマンド名（M-x）。completion は手順 8 で作る
//! - y / n: 1 文字で答える（emacs の y-or-n-p）
//!
//! 入力中に使えるキー: 文字の入力、DEL、C-d、C-f / C-b、C-a / C-e、C-k、M-DEL、C-y、
//! M-p / M-n（履歴）、RET（決める）、C-g（やめる）

use std::path::PathBuf;

use syake_protocol::msg::{Key, KeyEv};

use super::Editor;
use super::keymap::Cmd;

/// 文字列を入力して何をするか
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Read {
    FindFile,
    WriteFile,
    SwitchBuffer,
    KillBuffer,
    GotoLine,
    Command,
}

impl Read {
    fn history_key(&self) -> &'static str {
        match self {
            Read::FindFile | Read::WriteFile => "file",
            Read::SwitchBuffer | Read::KillBuffer => "buffer",
            Read::GotoLine => "line",
            Read::Command => "command",
        }
    }
}

/// y / n で答えて何をするか
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum YesNo {
    /// 大きいファイルやバイナリファイルを開く
    Open(PathBuf),
    /// 外部で変わったファイルに上書きして保存する
    Overwrite(u32),
    /// 別の名前で保存するとき、すでにあるファイルに上書きする
    WriteOver(u32, PathBuf),
    /// 未保存の変更があるバッファを閉じる
    KillModified(u32),
    /// 未保存のバッファを順に保存する（先頭が、いま尋ねているもの）
    SaveSome(Vec<u32>),
    /// 開いたファイルを自動保存から復元する
    Recover(u32),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    Read(Read),
    YesNo(YesNo),
}

pub struct Mini {
    pub prompt: String,
    pub text: String,
    /// text の中のバイトの位置
    pub cursor: usize,
    pub kind: Kind,
    /// 空のまま RET を押したときの値
    default: Option<String>,
    /// 履歴の中の位置（M-p / M-n）
    hist: Option<usize>,
}

impl Mini {
    fn prev_char(&self) -> usize {
        self.text[..self.cursor].char_indices().next_back().map_or(0, |(i, _)| i)
    }

    fn next_char(&self) -> usize {
        self.text[self.cursor..].chars().next().map_or(self.cursor, |c| self.cursor + c.len_utf8())
    }

    fn insert(&mut self, s: &str) {
        self.text.insert_str(self.cursor, s);
        self.cursor += s.len();
    }
}

impl Editor {
    /// 文字列を尋ねる
    pub(super) fn read(
        &mut self,
        id: u32,
        prompt: impl Into<String>,
        initial: &str,
        default: Option<String>,
        kind: Read,
    ) {
        let v = self.views.get_mut(&id).expect("呼んだ側で確かめた");
        v.mini = Some(Mini {
            prompt: prompt.into(),
            text: initial.to_string(),
            cursor: initial.len(),
            kind: Kind::Read(kind),
            default,
            hist: None,
        });
        v.echo.clear();
    }

    /// y / n で尋ねる
    pub(super) fn ask(&mut self, id: u32, prompt: impl Into<String>, what: YesNo) {
        let Some(v) = self.views.get_mut(&id) else { return };
        v.mini = Some(Mini {
            prompt: prompt.into(),
            text: String::new(),
            cursor: 0,
            kind: Kind::YesNo(what),
            default: None,
            hist: None,
        });
        v.echo.clear();
    }

    /// ミニバッファの入力中のキー
    pub(super) fn mini_key(&mut self, id: u32, ev: KeyEv) {
        let v = self.views.get_mut(&id).expect("呼んだ側で確かめた");
        let m = v.mini.as_mut().expect("呼んだ側で確かめた");
        if let Kind::YesNo(what) = &m.kind {
            let yes = match ev {
                KeyEv { key: Key::Char('y' | 'Y' | ' '), ctrl: false, alt: false } => true,
                KeyEv { key: Key::Char('n' | 'N') | Key::Backspace | Key::Delete, ctrl: false, alt: false } => false,
                KeyEv { key: Key::Char('g'), ctrl: true, alt: false } => {
                    self.keyboard_quit(id);
                    return;
                }
                _ => {
                    v.echo = "y か n で答えてください".into();
                    return;
                }
            };
            let what = what.clone();
            v.mini = None;
            v.echo.clear();
            self.answer(id, what, yes);
            return;
        }
        let ctrl = |c: char| ev == KeyEv::ctrl(c);
        let alt = |c: char| ev == KeyEv::alt(c);
        match ev.key {
            Key::Enter => self.mini_accept(id),
            Key::Char(c) if !ev.ctrl && !ev.alt => m.insert(c.encode_utf8(&mut [0; 4])),
            Key::Tab if !ev.ctrl && !ev.alt => v.echo = "（completion は手順 8 で作る）".into(),
            Key::Backspace if ev.alt => {
                let start = word_start(&m.text, m.cursor);
                m.text.replace_range(start..m.cursor, "");
                m.cursor = start;
            }
            Key::Backspace => {
                let p = m.prev_char();
                m.text.replace_range(p..m.cursor, "");
                m.cursor = p;
            }
            Key::Delete => {
                let n = m.next_char();
                m.text.replace_range(m.cursor..n, "");
            }
            Key::Left => m.cursor = m.prev_char(),
            Key::Right => m.cursor = m.next_char(),
            Key::Home => m.cursor = 0,
            Key::End => m.cursor = m.text.len(),
            Key::Up => self.mini_history(id, 1),
            Key::Down => self.mini_history(id, -1),
            _ if ctrl('f') => m.cursor = m.next_char(),
            _ if ctrl('b') => m.cursor = m.prev_char(),
            _ if ctrl('a') => m.cursor = 0,
            _ if ctrl('e') => m.cursor = m.text.len(),
            _ if ctrl('d') => {
                let n = m.next_char();
                m.text.replace_range(m.cursor..n, "");
            }
            _ if ctrl('k') => m.text.truncate(m.cursor),
            _ if ctrl('g') => self.keyboard_quit(id),
            _ if ctrl('m') || ctrl('j') => self.mini_accept(id),
            _ if ctrl('y') => {
                if let Some(t) = self.kill_ring.first().cloned() {
                    let m = self.views.get_mut(&id).expect("ある").mini.as_mut().expect("ある");
                    m.insert(&t);
                }
            }
            _ if alt('p') => self.mini_history(id, 1),
            _ if alt('n') => self.mini_history(id, -1),
            _ => v.echo = format!("{} はミニバッファでは使えない", super::keymap::key_name(&ev)),
        }
    }

    /// 履歴を 1 つ前（`dir` = 1）か後ろ（-1）へ
    fn mini_history(&mut self, id: u32, dir: isize) {
        let v = self.views.get_mut(&id).expect("ある");
        let m = v.mini.as_mut().expect("ある");
        let Kind::Read(r) = &m.kind else { return };
        let hist = self.history.get(r.history_key()).map(Vec::as_slice).unwrap_or(&[]);
        let next = match (m.hist, dir) {
            (None, 1) if !hist.is_empty() => Some(0),
            (Some(i), 1) if i + 1 < hist.len() => Some(i + 1),
            (Some(0), -1) => None,
            (Some(i), -1) => Some(i - 1),
            (cur, _) => {
                v.echo = if dir > 0 { "履歴の先頭".into() } else { "履歴の末尾".into() };
                cur
            }
        };
        if next != m.hist {
            m.hist = next;
            m.text = next.map(|i| hist[hist.len() - 1 - i].clone()).unwrap_or_default();
            m.cursor = m.text.len();
        }
    }

    /// RET: 入力を決める
    fn mini_accept(&mut self, id: u32) {
        let v = self.views.get_mut(&id).expect("ある");
        let m = v.mini.take().expect("ある");
        let Kind::Read(r) = m.kind else { return };
        let text = if m.text.is_empty() { m.default.unwrap_or_default() } else { m.text };
        if !text.is_empty() {
            let h = self.history.entry(r.history_key()).or_default();
            h.retain(|x| *x != text);
            h.push(text.clone());
        }
        match r {
            Read::FindFile => {
                if text.is_empty() {
                    return;
                }
                let p = self.expand_path(id, &text);
                self.find_file(id, &p, false);
            }
            Read::WriteFile => {
                if text.is_empty() {
                    return;
                }
                let p = self.expand_path(id, &text);
                self.write_file(id, p, false);
            }
            Read::SwitchBuffer => {
                let b = match self.buffer_by_name(&text) {
                    Some(b) => b,
                    // emacs と同じく、無ければ作る
                    None if !text.is_empty() => self.create_buffer(&text, syake_buffer::Buffer::new()),
                    None => return,
                };
                self.switch_to(id, b);
            }
            Read::KillBuffer => match self.buffer_by_name(&text) {
                Some(b) => self.kill_buffer(id, b),
                None => self.echo(id, format!("{text} というバッファは無い")),
            },
            Read::GotoLine => match text.trim().parse::<usize>() {
                Ok(n) => self.goto_line(id, n),
                Err(_) => self.echo(id, format!("行の番号ではない: {text}")),
            },
            Read::Command => match Cmd::by_name(text.trim()) {
                Some(cmd) => {
                    self.run_with(id, cmd, None);
                    if let Some(keys) = self.keymap.keys_for(cmd)
                        && self.views.get(&id).is_some_and(|v| v.echo.is_empty() && v.mini.is_none())
                    {
                        self.echo(id, format!("このコマンドは {keys} でも実行できる"));
                    }
                }
                None => self.echo(id, format!("{text} というコマンドは無い")),
            },
        }
    }

    /// y / n の答え
    fn answer(&mut self, id: u32, what: YesNo, yes: bool) {
        match what {
            YesNo::Open(p) if yes => self.find_file(id, &p, true),
            YesNo::Open(p) => self.echo(id, format!("{} を開くのをやめた", p.display())),
            YesNo::Overwrite(b) if yes && self.bufs.contains_key(&b) => self.save_buffer(id, b, true),
            YesNo::WriteOver(b, p) if yes && self.views[&id].buf == b => self.write_file(id, p, true),
            YesNo::Overwrite(_) | YesNo::WriteOver(..) => self.echo(id, "保存をやめた"),
            YesNo::KillModified(b) if yes && self.bufs.contains_key(&b) => self.kill_buffer_now(b),
            YesNo::KillModified(_) => self.echo(id, "閉じるのをやめた"),
            YesNo::Recover(b) if yes => self.recover(id, b),
            YesNo::Recover(_) => self.echo(id, "復元しなかった（自動保存は、このバッファを変更して書き出すまで残る）"),
            YesNo::SaveSome(mut rest) => {
                let b = rest.remove(0);
                if yes && self.bufs.contains_key(&b) {
                    self.save_buffer(id, b, false);
                    // 上書きを尋ねていれば、そちらを先に答えてもらう
                    if self.views.get(&id).is_some_and(|v| v.mini.is_some()) {
                        return;
                    }
                }
                if !rest.is_empty() {
                    self.ask_save_next(id, rest);
                }
            }
        }
    }

    /// バッファを閉じる。未保存の変更があれば尋ねる
    pub(super) fn kill_buffer(&mut self, id: u32, b: u32) {
        let e = &self.bufs[&b];
        if e.file.is_some() && e.buf.is_modified() {
            let q = format!("{} に未保存の変更がある。それでも閉じる？ (y / n) ", e.name);
            self.ask(id, q, YesNo::KillModified(b));
        } else {
            self.kill_buffer_now(b);
        }
    }
}

/// M-DEL: カーソルの前の単語の先頭
fn word_start(s: &str, cursor: usize) -> usize {
    let before = &s[..cursor];
    let trimmed = before.trim_end_matches(|c: char| !c.is_alphanumeric());
    trimmed.trim_end_matches(char::is_alphanumeric).len()
}
