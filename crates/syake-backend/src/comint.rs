//! comint（M-x shell）の裏側: シェルを PTY（Windows は ConPTY）で動かし、出力を libghostty-vt で解釈する
//! （docs/concept-r4.md §5-6。スパイクは spikes/comint-pty）。
//!
//! - PTY の読みのスレッドが、出力を受けるたびに端末（[`Vt`]）へ渡し、**画面から押し出された行（もう書き換わらない
//!   行）を写し取る**（[`Vt::committed`]）。libghostty-vt のスクロールバックには上限があるので、写さないと消える。
//!   どこまで写したかは、追跡つきの位置（TrackedRef）で覚える
//! - 編集スレッドは起こされたら [`Vt::snapshot`] で、写し取った行と、いまの画面の行（カーソルの行まで）を受け取る
//! - 行ごとに、OSC 133（シェル統合）の印からプロンプトの終わりの桁を持つ
//!
//! ロックの順番: 端末（`vt`）→ 知らせ（`info`）。端末のロックを持ったまま、知らせのロックを取ってよい
//! （端末の知らせのコールバックは、端末のロックの中で呼ばれる）。逆はしない。

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use syake_pty::{ExitStatus, Pty, PtyOptions, PtyWriter};
use syake_vt::{CellSemantic, Effects, Terminal, TrackedRef};

/// 起こしてもらう（出力が届いた、終わった）
pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// 端末に一度に渡すバイト数（[`Vt::feed`]）
const FEED_CHUNK: usize = 1024;
/// スクロールバックの上限（バイト）。写した行はエディタのバッファにあるので、写すまでの間だけ持てばよい
const SCROLLBACK_BYTES: usize = 4 * 1024 * 1024;

/// 端末の 1 行
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Row {
    /// テキスト（行末の空白は libghostty-vt が落とす。折り返している行は端末の幅まで空白で埋める）
    pub text: String,
    /// 次の行へ折り返している（soft wrap）
    pub wraps: bool,
    /// プロンプト（OSC 133;A〜B）の終わりの桁。プロンプトが無ければ 0
    pub prompt_cols: u16,
}

/// 文字の幅の和（端末と同じ表で数える）
pub fn width(s: &str) -> usize {
    s.chars().map(|c| syake_vt::codepoint_width(c) as usize).sum()
}

/// `cols` 桁までの部分のバイト数（足りなければ全体）
pub fn byte_at_col(s: &str, cols: usize) -> usize {
    let mut w = 0;
    for (i, c) in s.char_indices() {
        if w >= cols {
            return i;
        }
        w += syake_vt::codepoint_width(c) as usize;
    }
    s.len()
}

/// 空白で `cols` 桁まで埋める
fn pad_to(s: &mut String, cols: usize) {
    let w = width(s);
    if w < cols {
        s.extend(std::iter::repeat_n(' ', cols - w));
    }
}

/// 画面の座標の行 `y` を読む
fn read_row(t: &Terminal, y: u32) -> Row {
    let (cols, _) = t.size();
    let mut text = t.text_range((0, y), (cols.saturating_sub(1), y), false).unwrap_or_default();
    let wraps = t.row_wraps(y);
    if wraps {
        pad_to(&mut text, cols as usize);
    }
    let prompt_cols = (0..cols).rev().find(|&x| t.cell_semantic(x, y) == CellSemantic::Prompt).map_or(0, |x| x + 1);
    Row { text, wraps, prompt_cols }
}

/// 端末の状態と、写し取った行（同じロックで守る）
pub struct Vt {
    pub term: Terminal,
    /// まだ写していない最初の行（画面の座標で追跡する）
    next: Option<TrackedRef>,
    /// 写し取ったが、まだ編集スレッドに渡していない行
    committed: Vec<Row>,
    /// 写す前にスクロールバックから捨てられて、追跡が切れた回数
    pub lost: usize,
    rows: u16,
    /// 前の snapshot の後に出力が届いた
    dirty: bool,
}

// TrackedRef は生ポインタを持つので Send ではない。Vt は Mutex の中でだけ使う（Terminal は Send）
unsafe impl Send for Vt {}

/// 編集スレッドに渡すもの
#[derive(Debug, Default)]
pub struct Snapshot {
    /// 前の snapshot の後に確定した行
    pub committed: Vec<Row>,
    /// いまの画面の行（まだ写していない最初の行から、カーソルの行まで）。カーソルの行は、カーソルの桁で切る
    /// （足りなければ空白で埋める）。代替画面（全画面のアプリ）なら、画面のすべての行
    pub live: Vec<Row>,
    pub alternate: bool,
}

impl Vt {
    fn new(term: Terminal, rows: u16) -> Vt {
        Vt { term, next: None, committed: Vec::new(), lost: 0, rows, dirty: true }
    }

    /// まだ写していない最初の行（画面の座標）
    fn next_row(&self) -> u32 {
        self.next.as_ref().and_then(|r| r.screen_row(&self.term)).unwrap_or(0)
    }

    /// 出力を渡す（読みのスレッド）。少しずつ渡し、そのたびに押し出された行を写す（一度に多くの行が届くと、
    /// 写す前にスクロールバックの上限を超えて消える。上限はページ単位なので、OS によって行数が違う）
    pub fn feed(&mut self, data: &[u8]) {
        for piece in data.chunks(FEED_CHUNK) {
            self.term.vt_write(piece);
            if !self.term.is_alternate_screen() {
                self.commit();
            }
        }
        self.dirty = true;
    }

    /// 画面から押し出された行を写す
    fn commit(&mut self) {
        let active_top = (self.term.total_rows() as u32).saturating_sub(self.rows as u32);
        let start = match &self.next {
            None => 0,
            Some(r) => match r.screen_row(&self.term) {
                Some(y) => y,
                None => {
                    self.lost += 1;
                    0
                }
            },
        };
        if start >= active_top {
            return;
        }
        for y in start..active_top {
            self.committed.push(read_row(&self.term, y));
        }
        self.next = self.term.track(0, active_top).ok();
    }

    /// 前の snapshot の後に出力が届いていれば、渡すものを作る
    pub fn snapshot(&mut self) -> Option<Snapshot> {
        if !std::mem::take(&mut self.dirty) {
            return None;
        }
        let total = self.term.total_rows() as u32;
        let active_top = total.saturating_sub(self.rows as u32);
        if self.term.is_alternate_screen() {
            let mut live: Vec<Row> = (active_top..total).map(|y| read_row(&self.term, y)).collect();
            while live.last().is_some_and(|r| r.text.is_empty()) {
                live.pop();
            }
            return Some(Snapshot { committed: std::mem::take(&mut self.committed), live, alternate: true });
        }
        let (cx, cy) = self.term.cursor();
        let cursor_row = active_top + cy as u32;
        let mut live: Vec<Row> = (self.next_row()..=cursor_row).map(|y| read_row(&self.term, y)).collect();
        if let Some(last) = live.last_mut() {
            // カーソルの桁で切る（右のプロンプトや、シェルの入力の候補の表示を含めない）。足りなければ埋める
            let cut = byte_at_col(&last.text, cx as usize);
            last.text.truncate(cut);
            pad_to(&mut last.text, cx as usize);
            last.wraps = false;
        }
        Some(Snapshot { committed: std::mem::take(&mut self.committed), live, alternate: false })
    }

    fn resize(&mut self, cols: u16, rows: u16) {
        if self.term.resize(cols, rows, 8, 16).is_ok() {
            self.rows = rows;
            if !self.term.is_alternate_screen() {
                self.commit();
            }
            self.dirty = true;
        }
    }
}

/// 端末からの知らせ
#[derive(Debug, Default)]
pub struct Info {
    /// カレントディレクトリ（OSC 7。URI のまま）
    pub pwd: Option<String>,
    /// OSC 133;D で知らされた終了コード（届いた順。知らされなければ None）
    pub command_ends: Vec<Option<i32>>,
    /// 子プロセスが終わった
    pub exited: Option<ExitStatus>,
    /// テスト: PTY を使わないときに書いたもの
    pub sent: Vec<u8>,
}

/// 端末が PTY に書き戻したいもの（DA・CPR などへの応答）を書く口。PTY ができる前に届いた応答は溜めておく
#[derive(Default)]
struct WriterSlot {
    writer: Option<PtyWriter>,
    pending: Vec<u8>,
}

struct Fx {
    slot: Arc<Mutex<WriterSlot>>,
    info: Arc<Mutex<Info>>,
    wake: Option<Wake>,
}

impl Effects for Fx {
    fn write_pty(&mut self, data: &[u8]) {
        let mut s = self.slot.lock().expect("毒されない");
        match &s.writer {
            Some(w) => {
                w.write(data);
            }
            None => s.pending.extend_from_slice(data),
        }
    }
    fn pwd_changed(&mut self, pwd: &str) {
        self.info.lock().expect("毒されない").pwd = Some(pwd.to_string());
    }
    fn command_end(&mut self, exit_code: Option<i32>) {
        self.info.lock().expect("毒されない").command_ends.push(exit_code);
        if let Some(w) = &self.wake {
            w();
        }
    }
}

/// シェルの起こし方
pub struct SpawnReq {
    pub argv: Vec<OsString>,
    pub env: Vec<(OsString, Option<OsString>)>,
    pub cwd: PathBuf,
    pub cols: u16,
    pub rows: u16,
}

/// 動いているシェル 1 つ
pub struct Session {
    pub vt: Arc<Mutex<Vt>>,
    pub info: Arc<Mutex<Info>>,
    pty: Option<Pty>,
    size: (u16, u16),
}

fn new_vt(cols: u16, rows: u16, slot: Arc<Mutex<WriterSlot>>, info: Arc<Mutex<Info>>, wake: Option<Wake>) -> Vt {
    let mut term = Terminal::new(cols, rows, Box::new(Fx { slot, info, wake })).expect("libghostty-vt の端末を作れる");
    // 写すまでの間に行を落とさないよう、スクロールバックの上限を既定（10,000 バイト）より広げる
    let _ = term.set_scrollback_max_bytes(SCROLLBACK_BYTES);
    Vt::new(term, rows)
}

impl Session {
    /// シェルを PTY で起動する
    pub fn spawn(req: SpawnReq, wake: Wake) -> std::io::Result<Session> {
        let info = Arc::new(Mutex::new(Info::default()));
        let slot = Arc::new(Mutex::new(WriterSlot::default()));
        let vt = Arc::new(Mutex::new(new_vt(req.cols, req.rows, slot.clone(), info.clone(), Some(wake.clone()))));
        let opts = PtyOptions {
            argv: req.argv,
            cwd: Some(req.cwd),
            env: req.env,
            cols: req.cols,
            rows: req.rows,
            conpty_search: syake_pty::default_conpty_search(None),
            flags: 0,
        };
        let (v, w) = (vt.clone(), wake.clone());
        let (i, w2) = (info.clone(), wake);
        let pty = Pty::spawn(
            &opts,
            move |data| {
                v.lock().expect("毒されない").feed(data);
                w();
            },
            move |status| {
                i.lock().expect("毒されない").exited = Some(status);
                w2();
            },
        )?;
        {
            let mut s = slot.lock().expect("毒されない");
            let w = pty.writer();
            if !s.pending.is_empty() {
                w.write(&std::mem::take(&mut s.pending));
            }
            s.writer = Some(w);
        }
        for warning in pty.warnings() {
            log!("comint: {warning}");
        }
        Ok(Session { vt, info, pty: Some(pty), size: (req.cols, req.rows) })
    }

    #[cfg(test)]
    /// テスト: PTY を使わない（[`Session::feed`] で出力を渡し、書いたものは [`Info::sent`] に溜まる）
    pub fn detached(cols: u16, rows: u16) -> Session {
        let info = Arc::new(Mutex::new(Info::default()));
        let slot = Arc::new(Mutex::new(WriterSlot::default()));
        let vt = Arc::new(Mutex::new(new_vt(cols, rows, slot, info.clone(), None)));
        Session { vt, info, pty: None, size: (cols, rows) }
    }

    /// テスト: シェルの出力のつもりで渡す
    #[cfg(test)]
    pub fn feed(&self, data: &[u8]) {
        self.vt.lock().expect("毒されない").feed(data);
    }

    /// キー入力に当たるバイト列を送る
    pub fn write(&self, data: &[u8]) {
        match &self.pty {
            Some(p) => {
                p.write(data);
            }
            None => self.info.lock().expect("毒されない").sent.extend_from_slice(data),
        }
    }

    pub fn size(&self) -> (u16, u16) {
        self.size
    }

    /// 端末の大きさを変える（ウィンドウの大きさに合わせる）
    pub fn resize(&mut self, cols: u16, rows: u16) {
        if self.size == (cols, rows) {
            return;
        }
        self.size = (cols, rows);
        if let Some(p) = &self.pty {
            let _ = p.resize(cols, rows);
        }
        self.vt.lock().expect("毒されない").resize(cols, rows);
    }

    /// 閉じる。子と子孫を止めるまで待つことがある（最大で猶予 ＋ 2 秒）ので、別のスレッドで閉じる。
    /// 閉じ終わったら値を送る
    pub fn close(mut self) -> std::sync::mpsc::Receiver<()> {
        let (tx, rx) = std::sync::mpsc::channel();
        match self.pty.take() {
            Some(mut p) => {
                std::thread::spawn(move || {
                    p.close(Duration::from_millis(500));
                    let _ = tx.send(());
                });
            }
            None => {
                let _ = tx.send(());
            }
        }
        rx
    }
}

// ---------------------------------------------------------------------------
// シェルの起動とシェル統合（docs/concept-r4.md §5-6、§8 の C11）
// ---------------------------------------------------------------------------

const ZSHENV: &str = include_str!("../shell-integration/zsh/.zshenv");
const ZSHRC: &str = include_str!("../shell-integration/zsh/.zshrc");
const BASHRC: &str = include_str!("../shell-integration/bashrc");
const PWSH: &str = include_str!("../shell-integration/integration.ps1");

/// cmd.exe のプロンプトに足す印（$e は ESC）。終了コードと C（コマンドの開始）は出せない
const CMD_BEFORE: &str = r"$e]133;D$e\$e]7;file://localhost/$P$e\$e]133;A$e\";
const CMD_AFTER: &str = r"$e]133;B$e\";

/// 既定のシェル: Unix は $SHELL（無ければ /bin/sh）、Windows は pwsh（PATH に無ければ cmd.exe）
pub fn default_program() -> String {
    if cfg!(windows) {
        if find_in_path("pwsh.exe").is_some() { "pwsh.exe".into() } else { "cmd.exe".into() }
    } else {
        std::env::var("SHELL").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/bin/sh".into())
    }
}

fn find_in_path(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?).map(|d| d.join(name)).find(|p| p.is_file())
}

/// シェルの種類（プログラムの名前から決める）
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellType {
    Zsh,
    Bash,
    Pwsh,
    Cmd,
    /// そのまま起動する（fish 4 は自分で OSC 133 を出す。nyagos などは印が無い）
    Other,
}

pub fn shell_type(program: &str) -> ShellType {
    // Windows のパスも、どの OS でも同じに読む（\ でも区切る）
    let file = program.rsplit(['/', '\\']).next().unwrap_or(program).to_lowercase();
    let name = file.strip_suffix(".exe").unwrap_or(&file);
    match name {
        "zsh" => ShellType::Zsh,
        "bash" => ShellType::Bash,
        "pwsh" | "powershell" => ShellType::Pwsh,
        "cmd" => ShellType::Cmd,
        _ => ShellType::Other,
    }
}

/// シェル統合のファイルを `dir` に書く（同じ中身なら書かない）
fn write_integration(dir: &Path) -> std::io::Result<()> {
    for (name, text) in [("zsh/.zshenv", ZSHENV), ("zsh/.zshrc", ZSHRC), ("bashrc", BASHRC), ("integration.ps1", PWSH)]
    {
        let p = dir.join(name);
        if std::fs::read_to_string(&p).is_ok_and(|t| t == text) {
            continue;
        }
        std::fs::create_dir_all(p.parent().expect("フォルダの下"))?;
        std::fs::write(&p, text)?;
    }
    Ok(())
}

/// 環境変数の書き換え（`None` は消す）
pub type EnvChanges = Vec<(OsString, Option<OsString>)>;

/// シェルの引数と環境変数。ふだんの設定を読んだうえで、OSC 133（プロンプト・入力・出力の区切りと終了コード）と
/// OSC 7（カレントディレクトリ）を出す設定を足す。`dir` はシェル統合のファイルを置くフォルダ
pub fn launch(program: &str, dir: &Path) -> std::io::Result<(Vec<OsString>, EnvChanges)> {
    write_integration(dir)?;
    let mut env = syake_pty::terminal_env();
    // ページャは使わない（comint では画面を切り替えるアプリを扱えない）
    env.push(("PAGER".into(), Some("cat".into())));
    env.push(("GIT_PAGER".into(), Some("cat".into())));
    let p = OsString::from(program);
    let argv = match shell_type(program) {
        ShellType::Zsh => {
            // ZDOTDIR を統合のフォルダにする。利用者の ZDOTDIR（無ければ HOME）は SYAKE_USER_ZDOTDIR で渡し、
            // 統合の .zshenv と .zshrc が利用者のものを読む
            let user =
                std::env::var_os("ZDOTDIR").filter(|d| !d.is_empty()).or_else(|| std::env::home_dir().map(Into::into));
            if let Some(u) = user {
                env.push(("SYAKE_USER_ZDOTDIR".into(), Some(u)));
            }
            env.push(("ZDOTDIR".into(), Some(dir.join("zsh").into())));
            vec![p, "-i".into()]
        }
        ShellType::Bash => vec![p, "--rcfile".into(), dir.join("bashrc").into(), "-i".into()],
        ShellType::Pwsh => vec![
            p,
            "-NoLogo".into(),
            "-NoExit".into(),
            "-ExecutionPolicy".into(),
            "Bypass".into(),
            "-File".into(),
            dir.join("integration.ps1").into(),
        ],
        ShellType::Cmd => {
            let base = std::env::var("PROMPT").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "$P$G".into());
            env.push(("PROMPT".into(), Some(format!("{CMD_BEFORE}{base}{CMD_AFTER}").into())));
            vec![p]
        }
        ShellType::Other => vec![p],
    };
    Ok((argv, env))
}

/// OSC 7 の URI（`file://ホスト/パス`）をパスにする。%XX は戻す
pub fn pwd_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://").unwrap_or(uri);
    let path = &rest[rest.find('/')?..];
    let mut bytes = Vec::new();
    let b = path.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Ok(v) = u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("zz"), 16)
        {
            bytes.push(v);
            i += 3;
            continue;
        }
        bytes.push(b[i]);
        i += 1;
    }
    let mut s = String::from_utf8_lossy(&bytes).into_owned();
    // Windows: /C:/Users/... → C:/Users/...
    if s.len() >= 3 && s.as_bytes()[0] == b'/' && s.as_bytes()[2] == b':' && s.as_bytes()[1].is_ascii_alphabetic() {
        s.remove(0);
    }
    Some(PathBuf::from(s))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn シェルの種類() {
        assert_eq!(shell_type("/bin/zsh"), ShellType::Zsh);
        assert_eq!(shell_type("bash"), ShellType::Bash);
        assert_eq!(shell_type(r"C:\Program Files\PowerShell\7\pwsh.exe"), ShellType::Pwsh);
        assert_eq!(shell_type("powershell.exe"), ShellType::Pwsh);
        assert_eq!(shell_type("CMD.EXE"), ShellType::Cmd);
        assert_eq!(shell_type("nyagos"), ShellType::Other);
    }

    #[test]
    fn osc7_のパス() {
        assert_eq!(pwd_path("file://host/Users/a/my%20dir"), Some(PathBuf::from("/Users/a/my dir")));
        assert_eq!(pwd_path("file://localhost/C:/Users/a"), Some(PathBuf::from("C:/Users/a")));
        assert_eq!(pwd_path(r"file://localhost/C:\Users\a b"), Some(PathBuf::from(r"C:\Users\a b")));
        assert_eq!(pwd_path("file://host"), None);
    }

    #[test]
    fn 確定した行と画面の行() {
        let s = Session::detached(10, 3);
        // 3 行の端末に 5 行を出すと、上の 2 行（とプロンプトの手前まで）が確定する
        s.feed(b"l1\r\nl2\r\nlong-line-wraps\r\nl4\r\n\x1b]133;A\x07$ \x1b]133;B\x07");
        let snap = s.vt.lock().unwrap().snapshot().unwrap();
        let texts: Vec<&str> = snap.committed.iter().map(|r| r.text.as_str()).collect();
        assert_eq!(texts, ["l1", "l2", "long-line-"], "折り返した行は端末の幅まで");
        assert!(snap.committed[2].wraps);
        let live: Vec<(&str, u16)> = snap.live.iter().map(|r| (r.text.as_str(), r.prompt_cols)).collect();
        assert_eq!(live, [("wraps", 0), ("l4", 0), ("$ ", 2)], "カーソルの行は空白も残す");
        assert!(s.vt.lock().unwrap().snapshot().is_none(), "出力が無ければ渡さない");
    }
}
