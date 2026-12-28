//! ミニバッファ（エコー領域での入力）。ビューごとに 1 つ。
//!
//! - 文字列の入力: ファイル名、バッファ名、行番号、コマンド名（M-x）、文字コード。
//!   行番号のほかは completion で候補を見せる（[`super::complete`]）
//! - y / n: 1 文字で答える（emacs の y-or-n-p）
//!
//! 入力中に使えるキー: 文字の入力、DEL、C-d、C-f / C-b、C-a / C-e、C-k、M-DEL、C-y、
//! M-p / M-n（履歴）、C-r（履歴を並べて選ぶ）、RET（決める）、C-g（やめる）。
//! 候補があるとき（vertico と同じ）: C-n / C-p と上下の矢印（選ぶ）、C-v / M-v と PageDown / PageUp、
//! M-< / M->、TAB（選んだ候補を入力に入れる）、RET（選んだ候補で決める）、M-RET（入力そのもので決める）。
//! ファイル名では、ディレクトリを選んで RET を押すとその中へ進み、`/` の直後の DEL（C-l でも）で 1 つ上へ戻る。
//! `/` の後に `/` か `~` を打つと、その前を捨てる（emacs の file-name-shadow と同じ）。Windows では `/C:/` でも

use std::path::PathBuf;
use syake_i18n::tr;

use syake_protocol::msg::{Key, KeyEv};

use super::complete::{self, Cand, Comp, Source};
use super::ext::MiniAct;
use super::keymap::{Cmd, Keymap, Lookup};
use super::{Editor, MESSAGES};
use crate::file::{self, Coding};

/// 履歴をファイルに残さない種類（そのときの候補から選ぶだけで、次に起動したときには意味が無いもの）
const TRANSIENT: &[&str] = &["xref", "conflict", "shell-history", "pane", "send-target", "coding", "recent-file"];

/// 履歴をメモリに残す数（`minibuffer.history_size` がこれより小さくても、メモリにはこれだけ残す）
const MEM_MAX: usize = 100;

/// 文字列を入力して何をするか
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Read {
    /// ファイルを開く（true なら、ほかのウィンドウで）
    FindFile(bool),
    WriteFile,
    /// 最近使ったファイル（候補のパス。新しい順）
    RecentFile(Vec<String>),
    SwitchBuffer(Switch),
    KillBuffer,
    GotoLine,
    Command,
    /// 文字コードを指定して読み直す（バッファ）
    Coding(u32),
    /// 送り先の種類（エージェント、シェル）
    SendTarget,
    /// 送り先のペイン
    SendPane(Box<super::send::PanePick>),
    /// 定義や参照の場所
    Xref(Box<super::xref::XrefPick>),
    /// 置き換える文字列（M-%。正規表現なら C-M-%）
    ReplaceFrom(bool),
    /// 置き換えた後の文字列（置き換える文字列、正規表現か）
    ReplaceTo(String, bool),
    /// シェルのコマンド（M-!、M-|、M-&）
    Shell(super::shell::ShellKind),
    /// Steel の式（M-:）
    Eval,
    /// 記号の新しい名前（いまの名前。M-x lsp-rename）
    Rename(String),
    /// 外部の変更との衝突をどうするか（バッファ。M-x resolve-external-conflict）
    Conflict(u32),
    /// シェルの入力の履歴（バッファ。M-r）
    ShellHistory(u32),
    /// 入力の履歴（元の文字列。新しい順）。選んだものを、開いていたミニバッファ（[`Mini::outer`]）か検索の文字列に入れる
    History(Vec<String>),
    /// 拡張の read-string / completing-read（§4-5）
    Ext(Box<ExtRead>),
}

/// 拡張が開いたミニバッファ（`read-string`、`completing-read`、`read-directory-name`）
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtRead {
    /// 答えを渡すコールバックの番号
    pub cb: u64,
    /// 候補（名前と注記）。空なら候補を出さない（read-string）
    pub cands: Vec<(String, String)>,
    /// 候補から選ばなければならない
    pub require_match: bool,
    /// フォルダの名前を読む（候補は、打ったフォルダの中のフォルダ）
    pub directory: bool,
    /// 履歴の名前（`minibuffer.history_size` のファイルの名前にもなる）
    pub history: String,
    /// 注記の関数とミニバッファのキーを引く名前（`set-annotation-function!` など）
    pub category: String,
    /// このミニバッファだけのキー（モードの名前。無ければ空）。上のもので割り当てたキーが先
    pub keymap: String,
}

/// バッファを切り替える先
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Switch {
    /// 選んでいるウィンドウ（C-x b）
    Here,
    /// ほかのウィンドウを選んで（C-x 4 b）
    OtherWindow,
    /// ほかのウィンドウに出すだけ（C-x 4 C-o）
    Display,
}

impl Read {
    pub(super) fn history_key(&self) -> &str {
        match self {
            Read::FindFile(_) | Read::WriteFile => "file",
            Read::RecentFile(_) => "recent-file",
            Read::SwitchBuffer(_) | Read::KillBuffer => "buffer",
            Read::GotoLine => "line",
            Read::Command => "command",
            Read::Coding(_) => "coding",
            Read::SendTarget => "send-target",
            Read::SendPane(_) => "pane",
            Read::Xref(_) => "xref",
            Read::ReplaceFrom(false) => "replace-from",
            Read::ReplaceFrom(true) => "replace-regexp-from",
            Read::ReplaceTo(..) => "replace-to",
            // 3 つのコマンドで履歴を分けない（emacs の shell-command-history と同じ）
            Read::Shell(_) => "shell",
            Read::Eval => "eval",
            Read::Rename(_) => "rename",
            Read::Conflict(_) => "conflict",
            Read::ShellHistory(_) => "shell-history",
            Read::History(_) => "history",
            Read::Ext(r) => &r.history,
        }
    }

    /// 注記の関数とミニバッファのキーを引く名前（拡張が使う。§4-5）
    pub(super) fn category(&self) -> &str {
        match self {
            Read::FindFile(_) | Read::WriteFile => "file",
            Read::RecentFile(_) => "recent-file",
            Read::SwitchBuffer(_) | Read::KillBuffer => "buffer",
            Read::GotoLine => "line",
            Read::Command => "command",
            Read::Coding(_) => "coding",
            Read::SendTarget => "send-target",
            Read::SendPane(_) => "pane",
            Read::Xref(_) => "xref",
            Read::ReplaceFrom(_) | Read::ReplaceTo(..) => "replace",
            Read::Shell(_) => "shell",
            Read::Eval => "eval",
            Read::Rename(_) => "rename",
            Read::Conflict(_) => "conflict",
            Read::ShellHistory(_) => "shell-history",
            Read::History(_) => "history",
            Read::Ext(r) => &r.category,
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
    /// プロセスが動いているバッファ（comint、埋め込みの端末）を閉じる
    KillProcess(u32),
    /// 元の文書を閉じた後で、そのプレビューのバッファも閉じる
    KillPreview(u32),
    /// 未保存のバッファを順に保存する（先頭が、いま尋ねているもの）
    SaveSome(Vec<u32>),
    /// 空にして保存したファイルを消す（C-x s の途中なら、まだ尋ねていないバッファも）
    DeleteEmpty(u32, Vec<u32>),
    /// 開いたファイルを自動保存から復元する
    Recover(u32),
    /// 未保存の変更を捨てて読み直す（文字コードの指定があれば、その文字コードで）
    Revert(u32, Option<Coding>),
    /// プロジェクトの設定（このファイルの、この内容）を信頼する
    Trust(PathBuf, String),
    /// `--wait` の編集を取りやめる（C-x C-c）
    AbortWait,
    /// エージェント（MCP）が求めた保存を承認する（承認の番号）
    McpSave(u64),
    /// 拡張の y-or-n-p（コールバックの番号）
    Ext(u64),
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
    /// completion（行番号と y / n では None）
    pub comp: Option<Comp>,
    /// C-c を押した（場所を選んでいるときの C-c C-o）
    cc: bool,
    /// 打ちかけのキー（拡張のミニバッファのキーマップ。§4-5）
    pending: Vec<KeyEv>,
    /// `minibuffer-change` のフックに知らせた入力
    notified: String,
    /// 履歴から選んでいる間の、元のミニバッファ（検索から選んでいるなら None）
    outer: Option<Box<Mini>>,
}

/// 履歴の 1 つを、候補として 1 行に見せる形
fn history_line(h: &str) -> String {
    h.replace('\n', " ⏎ ")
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
    /// 履歴をファイルから読む（その種類について初めてのときだけ。`minibuffer.history_size` が 0 なら読まない）
    pub(super) fn load_history(&mut self, key: &str) {
        if self.history_loaded.contains(key) {
            return;
        }
        self.history_loaded.insert(key.to_string());
        let Some(path) = self.history_path(key) else { return };
        let loaded = super::history::load(&path, self.global.minibuffer_history_size, true);
        if !loaded.is_empty() {
            // すでにこの種類を使っていれば、読んだものを前に置く（重なれば新しい方を残す）
            let h = self.history.entry(key.to_string()).or_default();
            let mut v = loaded;
            v.append(h);
            super::history::dedup_keep_last(&mut v);
            *h = v;
        }
    }

    /// 履歴のファイル（残さない設定、残さない種類、テストでフォルダが無いときは None）
    fn history_path(&self, key: &str) -> Option<PathBuf> {
        if self.global.minibuffer_history_size == 0 || TRANSIENT.contains(&key) {
            return None;
        }
        let name = super::history::file_name(key)?;
        self.minibuffer_history_dir.as_ref().map(|d| d.join(name))
    }

    /// 履歴に 1 つ足す（同じものは 1 つにまとめ、多すぎれば古いものを捨て、ファイルにも足す）
    pub(super) fn push_history(&mut self, key: &str, text: &str) {
        let max = self.global.minibuffer_history_size.max(MEM_MAX);
        let h = self.history.entry(key.to_string()).or_default();
        h.retain(|x| x != text);
        h.push(text.to_string());
        if h.len() > max {
            let n = h.len() - max;
            h.drain(..n);
        }
        if let Some(path) = self.history_path(key) {
            super::history::append(&path, text);
        }
    }

    /// 文字列を尋ねる
    pub(super) fn read(
        &mut self,
        id: u32,
        prompt: impl Into<String>,
        initial: &str,
        default: Option<String>,
        kind: Read,
    ) {
        self.load_history(kind.history_key());
        let mut comp = self.completion_for(id, &kind);
        if let (Read::Ext(_), Some(c), Some(d)) = (&kind, &mut comp, &default) {
            c.prefer(d);
        }
        // 拡張が開いたミニバッファを開き直すとき（キーの中から read-string を呼んだとき）は、前の答えを待たない
        let mut old = self.views[&id].mini.as_ref();
        while let Some(m) = old {
            if let Kind::Read(Read::Ext(r)) = &m.kind {
                self.ext.forget_callback(r.cb);
            }
            old = m.outer.as_deref();
        }
        let v = self.views.get_mut(&id).expect("呼んだ側で確かめた");
        v.mini = Some(Mini {
            cc: false,
            pending: Vec::new(),
            notified: initial.to_string(),
            prompt: prompt.into(),
            text: initial.to_string(),
            cursor: initial.len(),
            kind: Kind::Read(kind),
            default,
            hist: None,
            comp,
            outer: None,
        });
        v.echo.clear();
        self.mini_refresh(id);
        self.mini_hook(id, "minibuffer-setup");
    }

    /// `key` の履歴を並べて選ぶ（ミニバッファと検索の C-r）。`filter` は初めの絞り込み。履歴が無ければ知らせる
    pub(super) fn history_open(&mut self, id: u32, key: &str, filter: String) {
        self.load_history(key);
        let items: Vec<String> = self.history.get(key).map(|h| h.iter().rev().cloned().collect()).unwrap_or_default();
        if TRANSIENT.contains(&key) || items.is_empty() {
            self.views.get_mut(&id).expect("呼んだ側で確かめた").echo = tr!("The input history is empty");
            return;
        }
        let kind = Read::History(items);
        let mut comp = self.completion_for(id, &kind);
        // 打ちかけの文字列で絞ると何も残らないなら、すべてを見せる
        let mut text = history_line(&filter);
        if let Some(c) = &mut comp {
            c.refresh(&text, &[], std::path::Path::new(""));
            if c.shown.is_empty() {
                text.clear();
            }
        }
        let v = self.views.get_mut(&id).expect("呼んだ側で確かめた");
        let outer = v.mini.take().map(Box::new);
        v.mini = Some(Mini {
            cc: false,
            pending: Vec::new(),
            notified: text.clone(),
            prompt: tr!("History: "),
            cursor: text.len(),
            text,
            kind: Kind::Read(kind),
            default: None,
            hist: None,
            comp,
            outer,
        });
        v.echo.clear();
        self.mini_refresh(id);
    }

    /// 履歴から選んでいれば、元の入力に戻る（`chosen` があれば、それを入れて）。選んでいなければ false
    pub(super) fn history_close(&mut self, id: u32, chosen: Option<String>) -> bool {
        let Some(v) = self.views.get_mut(&id) else { return false };
        if !matches!(v.mini.as_ref().map(|m| &m.kind), Some(Kind::Read(Read::History(_)))) {
            return false;
        }
        v.mini = v.mini.take().and_then(|m| m.outer).map(|m| *m);
        v.echo.clear();
        let Some(text) = chosen else { return true };
        match v.mini.as_mut() {
            Some(m) => {
                m.cursor = text.len();
                m.text = text;
                m.hist = None;
                self.mini_refresh(id);
            }
            None => self.isearch_set(id, &text),
        }
        true
    }

    /// 履歴から選んでいる途中の候補（元の文字列）と、元のミニバッファ
    pub(super) fn history_picking(m: &Mini) -> Option<(&str, &Mini)> {
        let Kind::Read(Read::History(items)) = &m.kind else { return None };
        let c = m.comp.as_ref()?;
        let i = c.selected_index()?;
        Some((items.get(i)?, m.outer.as_deref()?))
    }

    /// 入力の種類ごとの completion
    fn completion_for(&self, id: u32, kind: &Read) -> Option<Comp> {
        let hist = self.history.get(kind.history_key()).map(Vec::as_slice).unwrap_or(&[]);
        let comp = match kind {
            Read::FindFile(_) | Read::WriteFile => Comp::files(),
            // 新しい順のまま見せる
            Read::RecentFile(fs) => {
                Comp::new(Source::Choices, fs.iter().map(|f| Cand::new(f, "")).collect(), true, &[])
            }
            Read::SwitchBuffer(_) | Read::KillBuffer => {
                let cur = self.views[&id].buf;
                let mut ids: Vec<u32> = self.bufs.keys().copied().collect();
                // 最近表示した順。切り替えでは既定（直前のバッファ）を先頭に、いまのバッファを最後にする
                ids.sort_by_key(|b| std::cmp::Reverse(self.bufs[b].shown_at));
                if matches!(kind, Read::SwitchBuffer(_)) {
                    ids.retain(|b| *b != cur);
                    if let Some(d) = self.other_buffer(id, cur) {
                        ids.retain(|b| *b != d);
                        ids.insert(0, d);
                    }
                    ids.push(cur);
                } else {
                    ids.retain(|b| *b != cur);
                    ids.insert(0, cur);
                }
                let cands = ids
                    .iter()
                    .map(|b| {
                        let e = &self.bufs[b];
                        let m = if e.file.is_some() && e.buf.is_modified() { "* " } else { "" };
                        let f = e.file.as_ref().map(|f| self.show_path(&f.path)).unwrap_or_default();
                        Cand::new(&e.name, format!("{m}{f}"))
                    })
                    .filter(|c| *kind == Read::KillBuffer || c.text != MESSAGES || ids.len() == 1)
                    .collect();
                Comp::new(Source::Buffers, cands, *kind == Read::KillBuffer, hist)
            }
            Read::Command => {
                let mut cands: Vec<Cand> = Cmd::ALL
                    .iter()
                    .filter(|c| !matches!(**c, Cmd::SelfInsert | Cmd::ExtCommand))
                    .map(|c| {
                        let keys = self.keymap.keys_for(*c).map(|k| format!("{k}  ")).unwrap_or_default();
                        Cand::new(c.name(), format!("{keys}{}", c.doc()))
                    })
                    .collect();
                // 拡張（init.scm）のコマンド
                for (n, doc) in self.ext_command_names() {
                    let keys = self.keymap.keys_for_ext(&n).map(|k| format!("{k}  ")).unwrap_or_default();
                    cands.push(Cand::new(&n, format!("{keys}{doc}")));
                }
                Comp::new(Source::Commands, cands, true, hist)
            }
            Read::Coding(_) => {
                let cands = file::coding_names().into_iter().map(|(n, d)| Cand::new(n, d)).collect();
                Comp::new(Source::Codings, cands, true, hist)
            }
            // 送り先は並べた順（ペインは、記憶しているもの、それらしいものが先）のまま見せる
            Read::SendTarget => Comp::new(Source::Choices, self.send_target_cands(id), true, hist),
            Read::SendPane(p) => Comp::new(Source::Choices, Self::send_pane_cands(p), true, hist),
            // 場所は並べた順（いまのファイルが先）のまま見せる
            Read::Xref(p) => Comp::new(Source::Choices, Self::xref_cands(p), true, &[]),
            Read::Ext(r) if r.directory => {
                let mut c = Comp::files();
                c.dirs_only = true;
                c
            }
            Read::Ext(r) if !r.cands.is_empty() => {
                let cands = r.cands.iter().map(|(t, a)| Cand::new(t, a)).collect();
                Comp::new(Source::Choices, cands, r.require_match, hist)
            }
            Read::Conflict(_) => Comp::new(Source::Choices, super::files::conflict_cands(), true, &[]),
            // 履歴は新しい順のまま見せる
            Read::ShellHistory(b) => Comp::new(
                Source::Choices,
                self.comint_history_cands(*b).into_iter().map(|h| Cand::new(h, "")).collect(),
                true,
                &[],
            ),
            Read::History(items) => {
                Comp::new(Source::Choices, items.iter().map(|h| Cand::new(history_line(h), "")).collect(), true, &[])
            }
            Read::GotoLine
            | Read::ReplaceFrom(_)
            | Read::ReplaceTo(..)
            | Read::Shell(_)
            | Read::Eval
            | Read::Rename(_)
            | Read::Ext(_) => {
                return None;
            }
        };
        let mut comp = comp;
        comp.max_rows = self.views[&id].settings.completion_rows;
        Some(comp)
    }

    /// 拡張がミニバッファに割り当てたキー（カテゴリごと → 全体）を引く。引けたら true（組み込みのキーは見ない）
    fn mini_ext_key(&mut self, id: u32, ev: KeyEv) -> bool {
        let Some(Kind::Read(r)) = self.views[&id].mini.as_ref().map(|m| &m.kind) else { return false };
        let cat = r.category().to_string();
        let xref = matches!(r, Read::Xref(_));
        let own = if let Read::Ext(r) = r { r.keymap.clone() } else { String::new() };
        let mut keys = self.views[&id].mini.as_ref().map(|m| m.pending.clone()).unwrap_or_default();
        keys.push(ev);
        let found = {
            let shared = [Some(cat.as_str()), None].into_iter().filter_map(|c| self.ext.mini_keymap(c));
            let maps: Vec<&Keymap> = shared.chain(self.ext.mode_keymap(&own)).collect();
            if maps.is_empty() && keys.len() == 1 {
                return false;
            }
            maps.iter().find_map(|m| match m.lookup(&keys) {
                Lookup::None => None,
                r => Some(r),
            })
        };
        let set_pending = |ed: &mut Self, keys: Vec<KeyEv>| {
            if let Some(m) = ed.views.get_mut(&id).and_then(|v| v.mini.as_mut()) {
                m.pending = keys;
            }
        };
        match found {
            Some(Lookup::Prefix) => {
                let name = super::keymap::keys_name(&keys);
                set_pending(self, keys);
                self.echo(id, format!("{name}-"));
                true
            }
            Some(Lookup::Ext(name)) => {
                set_pending(self, Vec::new());
                self.views.get_mut(&id).expect("ある").typed = ev.plain_char();
                self.mini_run_ext(id, &name);
                true
            }
            // ミニバッファの中では、組み込みのコマンドは動かさない（バッファに効いてしまうため）
            Some(Lookup::Command(c)) => {
                set_pending(self, Vec::new());
                self.echo(
                    id,
                    tr!(
                        "{command} cannot be used in the minibuffer keymap (bind a command of an extension)",
                        command = c.name()
                    ),
                );
                true
            }
            _ => {
                let many = keys.len() > 1;
                set_pending(self, Vec::new());
                // 組み込みにも続きのあるキー（場所を選んでいるときの C-c C-o）は、拡張のプレフィックスと
                // 重なっても組み込みに渡す（拡張が C-c を飲み込んだので、組み込みの C-c の続きにする）
                if xref && keys.len() == 2 && keys[0] == KeyEv::ctrl('c') {
                    if let Some(m) = self.views.get_mut(&id).and_then(|v| v.mini.as_mut()) {
                        m.cc = true;
                    }
                    return false;
                }
                if many {
                    self.echo(
                        id,
                        tr!("{keys} is not available in the minibuffer", keys = super::keymap::keys_name(&keys)),
                    );
                }
                many
            }
        }
    }

    /// 拡張がミニバッファの入力を書き換える（`set-minibuffer-contents!`）
    pub(super) fn mini_set_contents(&mut self, id: u32, text: &str) {
        if let Some(m) = self.views.get_mut(&id).and_then(|v| v.mini.as_mut()) {
            m.text = text.to_string();
            m.cursor = m.text.len();
            m.hist = None;
        }
        self.mini_refresh(id);
    }

    /// 拡張がカーソルを動かす（文字の境界に合わせる）
    pub(super) fn mini_set_cursor(&mut self, id: u32, n: usize) {
        if let Some(m) = self.views.get_mut(&id).and_then(|v| v.mini.as_mut()) {
            m.cursor = m.text.floor_char_boundary(n);
        }
    }

    /// 拡張が候補を選ぶ（`minibuffer-select!`。`None` なら入力そのもの）
    pub(super) fn mini_select(&mut self, id: u32, n: Option<usize>) -> Result<(), String> {
        let Some(c) = self.views.get_mut(&id).and_then(|v| v.mini.as_mut()).and_then(|m| m.comp.as_mut()) else {
            return Err(tr!("This minibuffer shows no candidates"));
        };
        match n {
            Some(i) if i >= c.shown.len() => {
                return Err(tr!("There are only {count} candidates", count = c.shown.len()));
            }
            Some(i) => c.sel = Some(i),
            None if c.require_match => return Err(tr!("This minibuffer requires choosing a candidate")),
            None => c.sel = None,
        }
        Ok(())
    }

    /// ミニバッファのフックを積む（`minibuffer-setup`。カテゴリとプロンプトを渡す）。拡張のホスト関数の
    /// 中からも呼ばれるので、その場では動かさない（§4-5）
    pub(super) fn mini_hook(&mut self, id: u32, name: &'static str) {
        let Some(v) = self.views.get(&id) else { return };
        let Some(m) = v.mini.as_ref() else { return };
        let Kind::Read(r) = &m.kind else { return };
        let args =
            vec![steel::SteelVal::StringV(r.category().into()), steel::SteelVal::StringV(m.prompt.clone().into())];
        let b = v.buf;
        self.ext_hook(Some(id), b, name, args);
    }

    /// 入力が変わっていれば、`minibuffer-change` のフックを積む（カテゴリと、いまの入力。キーを 1 つ扱うたびに呼ぶ）
    pub(super) fn mini_change_hook(&mut self, id: u32) {
        let Some(v) = self.views.get_mut(&id) else { return };
        let b = v.buf;
        let Some(m) = v.mini.as_mut().filter(|m| m.text != m.notified) else { return };
        m.notified = m.text.clone();
        let Kind::Read(r) = &m.kind else { return };
        let args = vec![steel::SteelVal::StringV(r.category().into()), steel::SteelVal::StringV(m.text.clone().into())];
        self.ext_hook(Some(id), b, "minibuffer-change", args);
    }

    /// `minibuffer-exit` のフックを積む（カテゴリと、決めた文字列。C-g なら #f）
    pub(super) fn mini_exit_hook(&mut self, id: u32, category: &str, result: Option<&str>) {
        let Some(b) = self.views.get(&id).map(|v| v.buf) else { return };
        let args = vec![
            steel::SteelVal::StringV(category.into()),
            match result {
                Some(t) => steel::SteelVal::StringV(t.into()),
                None => steel::SteelVal::BoolV(false),
            },
        ];
        self.ext_hook(Some(id), b, "minibuffer-exit", args);
    }

    /// ミニバッファのキーに割り当てた拡張のコマンドを動かす（§4-5）
    fn mini_run_ext(&mut self, id: u32, name: &str) {
        self.ext.next = Some(name.to_string());
        self.before_command(id, Cmd::ExtCommand);
        if let Err(e) = self.ext_command(id, None) {
            self.echo(id, e);
        }
        // コマンドの中で頼まれたこと（minibuffer-exit! など）は、Steel から戻ってから行う
        self.mini_take_action(id);
        self.ext_flush();
    }

    /// 拡張が頼んだミニバッファの操作を行う
    pub(super) fn mini_take_action(&mut self, id: u32) {
        match self.ext.take_mini_action() {
            Some(MiniAct::Exit { as_input }) if self.views.get(&id).is_some_and(|v| v.mini.is_some()) => {
                self.mini_accept(id, as_input);
            }
            Some(MiniAct::Quit) if self.views.get(&id).is_some_and(|v| v.mini.is_some()) => self.keyboard_quit(id),
            _ => {}
        }
    }

    /// 入力に合わせて候補を絞り込み直す
    fn mini_refresh(&mut self, id: u32) {
        let dir = self.default_directory(id);
        let v = self.views.get_mut(&id).expect("呼んだ側で確かめた");
        let Some(m) = v.mini.as_mut() else { return };
        let Kind::Read(r) = &m.kind else { return };
        let hist = self.history.get(r.history_key()).map(Vec::as_slice).unwrap_or(&[]);
        if let Some(c) = m.comp.as_mut() {
            c.refresh(&m.text, hist, &dir);
        }
    }

    /// y / n で尋ねる
    pub(super) fn ask(&mut self, id: u32, prompt: impl Into<String>, what: YesNo) {
        let Some(v) = self.views.get_mut(&id) else { return };
        v.mini = Some(Mini {
            cc: false,
            pending: Vec::new(),
            notified: String::new(),
            prompt: prompt.into(),
            text: String::new(),
            cursor: 0,
            kind: Kind::YesNo(what),
            default: None,
            hist: None,
            comp: None,
            outer: None,
        });
        v.echo.clear();
    }

    /// ミニバッファの入力中のキー
    pub(super) fn mini_key(&mut self, id: u32, ev: KeyEv) {
        let sep = self.path_sep();
        let v = self.views.get_mut(&id).expect("呼んだ側で確かめた");
        let m = v.mini.as_mut().expect("呼んだ側で確かめた");
        // C-x s の `!`: 残りをすべて保存する
        if let (Kind::YesNo(YesNo::SaveSome(rest)), KeyEv { key: Key::Char('!'), ctrl: false, alt: false }) =
            (&m.kind, ev)
        {
            let rest = rest.clone();
            v.mini = None;
            self.save_rest(id, rest);
            return;
        }
        if let Kind::YesNo(what) = &m.kind {
            let yes = match ev {
                KeyEv { key: Key::Char('y' | 'Y' | ' '), ctrl: false, alt: false } => true,
                KeyEv { key: Key::Char('n' | 'N') | Key::Backspace | Key::Delete, ctrl: false, alt: false } => false,
                KeyEv { key: Key::Char('g'), ctrl: true, alt: false } => {
                    self.keyboard_quit(id);
                    return;
                }
                _ => {
                    v.echo = tr!("Please answer y or n");
                    return;
                }
            };
            let what = what.clone();
            v.mini = None;
            v.echo.clear();
            self.answer(id, what, yes);
            return;
        }
        v.echo.clear();
        // 拡張のミニバッファのキー（カテゴリごと → 全体。組み込みのキーより先に引く。§4-5）
        if self.mini_ext_key(id, ev) {
            return;
        }
        let Some(v) = self.views.get_mut(&id) else { return };
        let Some(m) = v.mini.as_mut() else { return };
        // 場所を選んでいるときの C-c C-o: `*xref*` バッファに出す
        if matches!(m.kind, Kind::Read(Read::Xref(_))) {
            if std::mem::take(&mut m.cc) {
                if ev == KeyEv::ctrl('o') {
                    let m = v.mini.take().expect("ある");
                    if let Kind::Read(Read::Xref(pick)) = m.kind {
                        self.xref_export(id, *pick);
                    }
                    return;
                }
            } else if ev == KeyEv::ctrl('c') {
                m.cc = true;
                v.echo = "C-c-".into();
                return;
            }
        }
        // C-r: 履歴を並べて選ぶ。選んでいる間は、C-r と M-p で 1 つ古いもの、C-s と M-n で 1 つ新しいものへ
        if matches!(m.kind, Kind::Read(Read::History(_))) {
            let step = match ev {
                KeyEv { key: Key::Char('r'), ctrl: true, alt: false }
                | KeyEv { key: Key::Char('p'), ctrl: false, alt: true } => 1,
                KeyEv { key: Key::Char('s'), ctrl: true, alt: false }
                | KeyEv { key: Key::Char('n'), ctrl: false, alt: true } => -1,
                _ => 0,
            };
            if let Some(c) = m.comp.as_mut().filter(|_| step != 0) {
                c.move_sel(step);
                return;
            }
        } else if let (Kind::Read(r), true) = (&m.kind, ev == KeyEv::ctrl('r')) {
            // ファイル名は、初めから長いパスが入っているので、絞り込みには使わない
            let files = m.comp.as_ref().is_some_and(|c| c.source == Source::Files);
            let (key, filter) = (r.history_key().to_string(), if files { String::new() } else { m.text.clone() });
            self.history_open(id, &key, filter);
            return;
        }
        let files = m.comp.as_ref().is_some_and(|c| c.source == Source::Files);
        // ファイル名では、C-l は DEL と同じ（区切りの直後なら 1 つ上へ）
        let ev = if files && ev == KeyEv::ctrl('l') { KeyEv::plain(Key::Backspace) } else { ev };
        let ctrl = |c: char| ev == KeyEv::ctrl(c);
        let alt = |c: char| ev == KeyEv::alt(c);
        if let Some(c) = m.comp.as_mut() {
            let page = c.height.max(1) as isize;
            let moved = match ev.key {
                Key::Down => Some(1),
                Key::Up => Some(-1),
                Key::PageDown => Some(page),
                Key::PageUp => Some(-page),
                _ if ctrl('n') => Some(1),
                _ if ctrl('p') => Some(-1),
                _ if ctrl('v') => Some(page),
                _ if alt('v') => Some(-page),
                _ => None,
            };
            if let Some(d) = moved {
                c.move_sel(d);
                return;
            }
            if alt('<') {
                c.first();
                return;
            }
            if alt('>') {
                c.last();
                return;
            }
            if ev == KeyEv::plain(Key::Tab) {
                match c.selected() {
                    Some((text, is_dir)) => {
                        m.text = text;
                        if is_dir {
                            m.text.push(sep);
                        }
                        m.cursor = m.text.len();
                    }
                    None => v.echo = tr!("No candidate is selected"),
                }
                self.mini_refresh(id);
                return;
            }
        }
        match ev.key {
            Key::Enter if ev.alt => self.mini_accept(id, true),
            Key::Enter => self.mini_accept(id, false),
            Key::Char(c) if !ev.ctrl && !ev.alt => {
                m.insert(c.encode_utf8(&mut [0; 4]));
                if files && m.cursor == m.text.len() {
                    shadow_file_name(&mut m.text, cfg!(windows));
                    m.cursor = m.text.len();
                }
            }
            Key::Tab if !ev.ctrl && !ev.alt && matches!(m.kind, Kind::Read(Read::Shell(_))) => {
                let (text, cursor) = (m.text.clone(), m.cursor);
                let dir = self.default_directory(id);
                let v = self.views.get_mut(&id).expect("ある");
                let m = v.mini.as_mut().expect("ある");
                match super::shell::complete_file_word(&text, cursor, &dir, sep) {
                    Ok(c) => {
                        m.text = c.text;
                        m.cursor = c.cursor;
                        v.echo = c.cands.unwrap_or_default();
                    }
                    Err(e) => v.echo = e,
                }
            }
            Key::Tab if !ev.ctrl && !ev.alt => v.echo = tr!("Nothing to complete"),
            Key::Backspace if files && !ev.alt && m.cursor == m.text.len() && ends_with_sep(&m.text) => {
                // ディレクトリを 1 つ上へ（vertico-directory-delete-char）
                let parent = complete::split_dir(&m.text[..m.text.len() - 1]).0.len();
                m.text.truncate(parent.max(1));
                m.cursor = m.text.len();
            }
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
            Key::Tab => v.echo = tr!("Nothing to complete"),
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
            _ if ctrl('m') || ctrl('j') => self.mini_accept(id, false),
            _ if ctrl('y') => {
                if let Some(t) = self.kill_ring.first().cloned() {
                    let m = self.views.get_mut(&id).expect("ある").mini.as_mut().expect("ある");
                    m.insert(&t);
                }
            }
            _ if alt('p') => self.mini_history(id, 1),
            _ if alt('n') => self.mini_history(id, -1),
            _ => v.echo = tr!("{key} is not available in the minibuffer", key = super::keymap::key_name(&ev)),
        }
        self.mini_refresh(id);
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
                v.echo = if dir > 0 {
                    tr!("Beginning of history; no previous item")
                } else {
                    tr!("End of history; no next item")
                };
                cur
            }
        };
        if next != m.hist {
            m.hist = next;
            m.text = next.map(|i| hist[hist.len() - 1 - i].clone()).unwrap_or_default();
            m.cursor = m.text.len();
        }
    }

    /// RET: 入力を決める。候補を選んでいれば、その候補で決める（`as_input` なら入力そのもので決める）
    pub(super) fn mini_accept(&mut self, id: u32, as_input: bool) {
        let sep = self.path_sep();
        let v = self.views.get_mut(&id).expect("ある");
        let m = v.mini.as_mut().expect("ある");
        if let Kind::Read(Read::History(items)) = &m.kind {
            match m.comp.as_ref().and_then(Comp::selected_index).and_then(|i| items.get(i).cloned()) {
                Some(h) => drop(self.history_close(id, Some(h))),
                None => v.echo = tr!("No matching candidates"),
            }
            return;
        }
        let selected = m.comp.as_ref().filter(|_| !as_input).and_then(Comp::selected);
        let text = match selected {
            // ディレクトリを選んだら、その中へ進む（vertico-directory-enter）
            Some((dir, true)) => {
                m.text = format!("{dir}{sep}");
                m.cursor = m.text.len();
                self.mini_refresh(id);
                return;
            }
            Some((text, false)) => text,
            None if m.text.is_empty() => m.default.clone().unwrap_or_default(),
            None => m.text.clone(),
        };
        if let Some(c) = &m.comp
            && c.require_match
            && !c.is_candidate(&text)
            && !text.is_empty()
        {
            v.echo = tr!("No matching candidates");
            return;
        }
        let m = v.mini.take().expect("ある");
        let Kind::Read(r) = m.kind else { return };
        if !text.is_empty() {
            self.push_history(r.history_key(), &text);
        }
        self.mini_exit_hook(id, r.category(), Some(&text));
        match r {
            Read::FindFile(other) => {
                if text.is_empty() {
                    return;
                }
                let p = self.expand_path(id, &text);
                if other {
                    self.pop_to_other_window(id);
                }
                // フォルダなら、そこからファイラーを出す（emacs が dired を開くのに当たる）
                if p.is_dir() {
                    if let Err(e) = self.filer_at(id, p) {
                        self.echo(id, e);
                    }
                    return;
                }
                self.find_file(id, &p, false);
            }
            Read::RecentFile(_) => {
                if !text.is_empty() {
                    let p = self.expand_path(id, &text);
                    self.find_file(id, &p, false);
                }
            }
            Read::WriteFile => {
                if text.is_empty() {
                    return;
                }
                let p = self.expand_path(id, &text);
                self.write_file(id, p, false);
            }
            Read::SwitchBuffer(how) => {
                let b = match self.buffer_by_name(&text) {
                    Some(b) => b,
                    // emacs と同じく、無ければ作る
                    None if !text.is_empty() => self.create_buffer(&text, syake_buffer::Buffer::new()),
                    None => return,
                };
                match how {
                    Switch::Here => self.switch_to(id, b),
                    Switch::OtherWindow => {
                        self.pop_to_other_window(id);
                        self.switch_to(id, b);
                    }
                    Switch::Display => self.display_buffer(id, b),
                }
            }
            Read::KillBuffer => match self.buffer_by_name(&text) {
                Some(b) => self.kill_buffer(id, b),
                None => self.echo(id, tr!("No buffer named {name}", name = text)),
            },
            Read::GotoLine => match text.trim().parse::<usize>() {
                Ok(n) => self.goto_line(id, n),
                Err(_) => self.echo(id, tr!("Not a line number: {text}", text)),
            },
            Read::Command => match Cmd::by_name(text.trim()).filter(|c| *c != Cmd::ExtCommand) {
                None if self.ext_has_command(text.trim()) || !self.ext_ready() => {
                    let name = text.trim().to_string();
                    let keys = self.keymap.keys_for_ext(&name);
                    self.ext.next = Some(name);
                    self.mx_take_arg(id);
                    self.run_with(id, Cmd::ExtCommand, None);
                    if let Some(keys) = keys
                        && self.views.get(&id).is_some_and(|v| v.echo.is_empty() && v.mini.is_none())
                    {
                        self.echo(id, tr!("You can run this command with {keys}", keys));
                    }
                }
                Some(cmd) => {
                    self.mx_take_arg(id);
                    self.run_with(id, cmd, None);
                    if let Some(keys) = self.keymap.keys_for(cmd)
                        && self.views.get(&id).is_some_and(|v| v.echo.is_empty() && v.mini.is_none())
                    {
                        self.echo(id, tr!("You can run this command with {keys}", keys));
                    }
                }
                None => self.echo(id, tr!("No command named {name}", name = text)),
            },
            Read::SendTarget => self.send_target_chosen(id, &text),
            Read::SendPane(p) => self.send_pane_chosen(id, *p, &text),
            Read::Xref(p) => self.xref_chosen(id, *p, &text),
            Read::ReplaceFrom(regex) => self.replace_from_read(id, text, regex),
            Read::Eval => self.ext_eval(id, text),
            Read::Rename(from) => self.lsp_rename_to(id, from, text),
            Read::Conflict(b) => self.resolve_conflict(id, b, &text),
            Read::ShellHistory(b) => {
                if let Err(e) = self.comint_history_chosen(id, b, &text) {
                    self.echo(id, e);
                }
            }
            // 上で済ませた
            Read::History(_) => {}
            Read::Ext(r) => self.ext_answer(id, r.cb, steel::SteelVal::StringV(text.into())),
            Read::ReplaceTo(from, regex) => self.replace_start(id, from, text, regex),
            Read::Shell(k) => {
                if let Err(e) = self.shell_command_start(id, k, text) {
                    self.echo(id, e);
                }
            }
            Read::Coding(b) => match file::parse_coding(&text) {
                Some(c) => self.revert(id, b, Some(c), false),
                None => self.echo(id, tr!("No coding system named {name}", name = text)),
            },
        }
    }

    /// y / n の答え
    fn answer(&mut self, id: u32, what: YesNo, yes: bool) {
        match what {
            YesNo::Open(p) if yes => self.find_file(id, &p, true),
            YesNo::Open(p) => self.echo(id, tr!("{path} was not opened", path = self.show_path(&p))),
            YesNo::Overwrite(b) if yes && self.bufs.contains_key(&b) => self.save_buffer(id, b, true),
            YesNo::WriteOver(b, p) if yes && self.views[&id].buf == b => self.write_file(id, p, true),
            YesNo::Overwrite(_) | YesNo::WriteOver(..) => self.echo(id, tr!("Not saved")),
            YesNo::KillModified(b) if yes && self.bufs.contains_key(&b) => self.kill_and_ask(id, b),
            YesNo::KillModified(_) => self.echo(id, tr!("Not killed")),
            YesNo::KillProcess(b) if yes && self.bufs.contains_key(&b) => self.kill_and_ask(id, b),
            YesNo::KillProcess(_) => self.echo(id, tr!("Not killed")),
            YesNo::KillPreview(b) => {
                // 尋ねている間に、ほかの端末で閉じているかもしれない
                let Some(name) = self.bufs.get(&b).map(|e| e.name.clone()) else { return };
                if yes {
                    self.close_popped_windows(b);
                    self.kill_buffer_now(b);
                } else {
                    self.echo(id, tr!("{name} was kept", name));
                }
            }
            YesNo::DeleteEmpty(b, rest) => {
                if yes {
                    self.delete_empty(id, b);
                } else if let Some(f) = self.bufs.get(&b).and_then(|e| e.file.as_ref()) {
                    self.echo(id, tr!("Saved {path}", path = self.show_path(&f.path)));
                }
                // C-x s の続き
                if !rest.is_empty() && self.views.get(&id).is_some_and(|v| v.mini.is_none()) {
                    self.ask_save_next(id, rest);
                }
            }
            YesNo::Recover(b) if yes => self.recover(id, b),
            YesNo::Recover(_) => self.echo(
                id,
                tr!("Not recovered (the auto-save file is kept until this buffer is changed and auto-saved again)"),
            ),
            YesNo::Revert(b, c) if yes => self.revert(id, b, c, true),
            YesNo::Revert(..) => self.echo(id, tr!("Not reread")),
            YesNo::Trust(path, content) => self.trust_answer(id, path, content, yes),
            YesNo::AbortWait => self.abort_wait_answer(id, yes),
            YesNo::McpSave(a) => self.mcp_answer(id, a, yes),
            YesNo::Ext(n) => self.ext_answer(id, n, steel::SteelVal::BoolV(yes)),
            YesNo::SaveSome(mut rest) => {
                let b = rest.remove(0);
                if yes && self.bufs.contains_key(&b) {
                    self.save_buffer(id, b, false);
                    // 空のファイルを消すか尋ねていれば、その後で続ける
                    if let Some(Kind::YesNo(YesNo::DeleteEmpty(_, left))) =
                        self.views.get_mut(&id).and_then(|v| v.mini.as_mut()).map(|m| &mut m.kind)
                    {
                        *left = rest;
                        return;
                    }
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

    /// M-x に付けた数引数を、これから動かすコマンドのものにする
    fn mx_take_arg(&mut self, id: u32) {
        let v = self.views.get_mut(&id).expect("ある");
        v.arg = v.mx_arg.take();
    }

    /// バッファを閉じる。未保存の変更があれば尋ねる
    pub(super) fn kill_buffer(&mut self, id: u32, b: u32) {
        let e = &self.bufs[&b];
        if e.file.is_some() && e.buf.is_modified() {
            let q = tr!("{name} has unsaved changes. Kill it anyway? (y / n) ", name = e.name);
            self.ask(id, q, YesNo::KillModified(b));
        } else if self.comint_running(b) {
            let q = tr!("The shell of {name} is running. Stop it and kill the buffer? (y / n) ", name = e.name);
            self.ask(id, q, YesNo::KillProcess(b));
        } else if self.vterm_running(b) {
            let q = tr!("The terminal of {name} is running. Stop it and kill the buffer? (y / n) ", name = e.name);
            self.ask(id, q, YesNo::KillProcess(b));
        } else {
            self.kill_and_ask(id, b);
        }
    }

    /// バッファを閉じて、そのプレビューがあれば、それも閉じるかを尋ねる
    pub(super) fn kill_and_ask(&mut self, id: u32, b: u32) {
        let preview = self.preview_of(b);
        self.kill_buffer_now(b);
        if let Some(e) = preview.and_then(|p| self.bufs.get(&p)) {
            let (p, q) = (e.id, tr!("Kill {name} too? (y / n) ", name = e.name));
            self.ask(id, q, YesNo::KillPreview(p));
        }
    }
}

/// 区切りで終わっているか
fn ends_with_sep(s: &str) -> bool {
    s.ends_with('/') || (cfg!(windows) && s.ends_with('\\'))
}

/// 区切りの後に打ったら、その前を捨てる（emacs の file-name-shadow と同じ）。`//` なら `/`、`/~` なら `~`
/// （emacs は `~/` まで待つが、`~` を打った時点で捨てる）。`windows` なら、`/C:/` で `C:/`（ドライブ文字）
fn shadow_file_name(text: &mut String, windows: bool) {
    let Some(last) = text.chars().next_back() else { return };
    let body = &text[..text.len() - last.len_utf8()];
    // 前に何かあって、区切りで終わっている
    let after_sep = |s: &str| s.len() > 1 && ends_with_sep(s);
    if last == '~' && after_sep(body) {
        *text = "~".into();
    } else if ends_with_sep(text) && after_sep(body) {
        *text = text[body.len()..].to_string();
    } else if windows
        && ends_with_sep(text)
        && let [.., d, b':'] = body.as_bytes()
        && d.is_ascii_alphabetic()
        && after_sep(&body[..body.len() - 2])
    {
        *text = text[body.len() - 2..].to_string();
    }
}

/// M-DEL: カーソルの前の単語の先頭
fn word_start(s: &str, cursor: usize) -> usize {
    let before = &s[..cursor];
    let trimmed = before.trim_end_matches(|c: char| !c.is_alphanumeric());
    trimmed.trim_end_matches(char::is_alphanumeric).len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shadow(s: &str, windows: bool) -> String {
        let mut t = s.to_string();
        shadow_file_name(&mut t, windows);
        t
    }

    #[test]
    fn 区切りの後に打つと_その前を捨てる() {
        assert_eq!(shadow("/a/b//", false), "/");
        assert_eq!(shadow("/a/b/~", false), "~");
        assert_eq!(shadow("~", false), "~");
        assert_eq!(shadow("~/", false), "~/");
        assert_eq!(shadow("/a/b~", false), "/a/b~", "名前の途中の ~ はそのまま");
        assert_eq!(shadow("/a/b/c", false), "/a/b/c");
        assert_eq!(shadow("/", false), "/");
        // Windows のドライブ文字
        assert_eq!(shadow("C:/Users/a/D:/", true), "D:/");
        assert_eq!(shadow("C:/Users/a/d:/", true), "d:/");
        assert_eq!(shadow("C:/", true), "C:/", "前に何も無ければそのまま");
        assert_eq!(shadow("C:/Users/ab:/", true), "C:/Users/ab:/", "ドライブ文字は 1 文字");
        assert_eq!(shadow("/a/C:/", false), "/a/C:/", "Windows でなければ捨てない");
    }
}
