//! 拡張（Steel）とエディタをつなぐ（docs/concept-r4.md §4-5。Engine は [`crate::ext`]）。
//!
//! - 読むファイル: ユーザーの `<設定のフォルダ>/init.scm` と、プロジェクトの `.syake/init.scm`（信頼したものだけ。
//!   プログラムを動かすので、§5-10 の信頼モデルに従う）
//! - Engine は裏で作り、できたら編集スレッドでファイルを読む。ファイルの中身が変わったら、新しい Engine を作って
//!   読み直し、エラーが無ければ差し替える（エラーなら前の Engine のまま。2026-12-20 に決めた）。関数を 1 つだけ
//!   定義し直しても古い呼び出し元に効かない問題（§4-5）は、Engine ごと作り直すので起きない
//! - コマンドは `define-command!` で名前の表に登録し、M-x と設定の `[keys]` から名前で呼ぶ
//! - ホスト関数は、編集スレッドのスレッドローカル変数（[`CTX`]）からエディタに触れる。Steel を動かしている間だけ置く
//! - 位置はバイトのオフセット（`isize` で受けて、範囲と文字の境界を確かめる）
//! - 1 つのコマンドは 1 回の undo で戻る（コマンドの前で区切る。ほかのバッファは、最初に編集する前に区切る）

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::time::Instant;

use regex::Regex;
use steel::SteelVal;
use steel::rerrs::{ErrorKind, SteelErr};
use steel::rvals::Custom;
use steel::steel_vm::engine::Engine;
use steel::steel_vm::register_fn::RegisterFn;
use syake_buffer::{AnchorId, AnchorSetId, Bias};

use super::keymap::Cmd;
use super::{Arg, Editor, SCRATCH};
use crate::ext::Ctl;

/// 拡張のファイルの名前
pub const INIT: &str = "init.scm";

/// バッファ（Steel の値）
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BufRef(u32);
impl Custom for BufRef {
    fn fmt(&self) -> Option<Result<String, std::fmt::Error>> {
        Some(Ok(format!("#<buffer {}>", self.0)))
    }
}

/// 編集してもずれない位置（Steel の値。§4-5 のハンドル）。番号で表に引く（消した Anchor の番号は使い回されるため）
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AnchorRef(u64);
impl Custom for AnchorRef {
    fn fmt(&self) -> Option<Result<String, std::fmt::Error>> {
        Some(Ok(format!("#<anchor {}>", self.0)))
    }
}

struct ExtCmd {
    doc: String,
    func: SteelVal,
}

/// 拡張の状態（エディタに 1 つ）
#[derive(Default)]
pub struct Ext {
    /// いまの Engine（作っている間と、Steel を動かしている間は無い）
    engine: Option<Engine>,
    /// 一度でも読み込んだ（それまでの呼び出しは待たせる）
    ready: bool,
    /// Engine を作っている（できたら rx に届く）
    rx: Option<mpsc::Receiver<Result<Engine, String>>>,
    /// 作っている間にファイルが変わった（できたら、もう一度作る）
    again: bool,
    /// 起こしてもらう（Engine ができたとき）
    wake: Option<Arc<dyn Fn() + Send + Sync>>,
    /// 読むファイル（ユーザー、プロジェクトの順）
    files: Vec<PathBuf>,
    /// 最後に読んだときの、ファイルの中身のハッシュ（変わったら読み直す）
    seen: Vec<Option<u64>>,
    cmds: BTreeMap<String, ExtCmd>,
    /// C-g との取り決め（読み取りタスクと共有する）
    pub ctl: Arc<Ctl>,
    /// 準備ができる前に呼ばれたコマンド（ビュー、名前、数引数）
    pending: Vec<(u32, String, Option<Arg>)>,
    /// 次に実行する拡張のコマンドの名前（Cmd::ExtCommand で実行する）
    pub(super) next: Option<String>,
    /// 拡張の Anchor（番号 → バッファ、Anchor）と、バッファごとの集まり
    anchors: BTreeMap<u64, (u32, AnchorId)>,
    anchor_sets: HashMap<u32, AnchorSetId>,
    next_anchor: u64,
    /// 最後に合った正規表現の位置（バッファ、グループごとの範囲）
    last_match: Option<(u32, Groups)>,
    regexes: HashMap<String, Regex>,
    /// C-g で止めた（クライアント、C-g の番号、動かした ms）。編集スレッドのループがクライアントに答える
    interrupted: Vec<(u32, u64, u64)>,
    /// プロジェクトの init.scm を、信頼していないので読まなかった（パス、中身）
    pub(super) untrusted: Option<(PathBuf, String)>,
}

impl Ext {
    /// Engine を作っている（テスト用）
    #[cfg(test)]
    pub(super) fn building(&self) -> bool {
        self.rx.is_some()
    }
}

/// 正規表現の一致の、グループごとの範囲（合わなかったグループは None）
type Groups = Vec<Option<(usize, usize)>>;

/// Steel を動かしている間の、エディタへの道（ホスト関数が使う）
struct Ctx {
    ed: *mut Editor,
    /// コマンドを実行したビュー（読み込みのときは無い）
    view: Option<u32>,
    /// いまのバッファ（`set-buffer!` で変わる）
    buf: u32,
    arg: Option<i64>,
    /// この呼び出しで編集したバッファ（undo を区切った）
    touched: Vec<u32>,
}

thread_local! {
    static CTX: RefCell<Option<Ctx>> = const { RefCell::new(None) };
}

fn err(msg: impl Into<String>) -> SteelErr {
    SteelErr::new(ErrorKind::Generic, msg.into())
}

/// エディタに触れる（Steel を動かしている間だけ）
fn with_ed<R>(f: impl FnOnce(&mut Editor, &mut Ctx) -> Result<R, String>) -> Result<R, SteelErr> {
    CTX.with(|c| {
        let mut g = c.borrow_mut();
        let ctx = g.as_mut().ok_or_else(|| err("エディタの外では使えない"))?;
        // SAFETY: ctx.ed は ext_run が &mut self から作り、Steel を動かしている間だけ置く。その間 ext_run は
        // self に触れない。ホスト関数は Steel を呼び返さないので、ここが入れ子になることは無い
        let ed = unsafe { &mut *ctx.ed };
        f(ed, ctx).map_err(err)
    })
}

impl Editor {
    // -----------------------------------------------------------------------
    // 読み込み
    // -----------------------------------------------------------------------

    /// 拡張を始める: 裏で Engine を作り、できたら `wake` で起こしてもらう（poll_ext で読む）
    pub fn ext_start(&mut self, files: Vec<PathBuf>, ctl: Arc<Ctl>, wake: Arc<dyn Fn() + Send + Sync>) {
        self.ext.files = files;
        self.ext.ctl = ctl;
        self.ext.wake = Some(wake);
        self.ext_build();
    }

    /// 拡張をいまのスレッドで読む（テスト用。Engine を作るのに 0.1〜0.2 秒かかる）
    #[cfg(test)]
    pub(super) fn ext_start_now(&mut self, files: Vec<PathBuf>) {
        self.ext.files = files;
        match crate::ext::build(install) {
            Ok(e) => self.ext_load(e),
            Err(e) => panic!("Engine を作れない: {e}"),
        }
    }

    fn ext_build(&mut self) {
        if self.ext.rx.is_some() {
            self.ext.again = true;
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.ext.rx = Some(rx);
        let wake = self.ext.wake.clone();
        crate::ext::build_in_background(install, move |r| {
            let _ = tx.send(r);
            if let Some(w) = wake {
                w();
            }
        });
    }

    /// Engine ができていれば、ファイルを読む
    pub fn poll_ext(&mut self) {
        let Some(rx) = &self.ext.rx else { return };
        let r = match rx.try_recv() {
            Ok(r) => r,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => Err("Engine を作るスレッドが落ちた".into()),
        };
        self.ext.rx = None;
        match r {
            Ok(engine) => self.ext_load(engine),
            Err(e) => {
                log!("拡張の Engine を作れない: {e}");
                self.log_message(&format!("拡張の Engine を作れない: {e}"));
                self.ext.ready = true;
            }
        }
        if std::mem::take(&mut self.ext.again) {
            self.ext_build();
        }
    }

    /// ファイルの中身（ハッシュ）
    fn ext_hashes(&self) -> Vec<Option<u64>> {
        self.ext.files.iter().map(|p| std::fs::read(p).ok().map(|b| crate::file::hash(&b))).collect()
    }

    /// 拡張のファイルが変わっていれば読み直す（設定と同じきっかけで）
    pub(super) fn ext_check(&mut self) {
        if !self.ext.files.is_empty() && self.ext.ready && self.ext_hashes() != self.ext.seen {
            self.ext_build();
        }
    }

    /// 読み直す（M-x reload-config）
    pub(super) fn ext_reload(&mut self) {
        if !self.ext.files.is_empty() {
            self.ext_build();
        }
    }

    /// 新しい Engine にファイルを読む。エラーが無ければ（初めてならエラーがあっても）差し替える
    fn ext_load(&mut self, engine: Engine) {
        let startup = !self.ext.ready;
        let old_engine = self.ext.engine.replace(engine);
        let old_cmds = std::mem::take(&mut self.ext.cmds);
        let first_anchor = self.ext.next_anchor;
        self.ext.seen = self.ext_hashes();
        self.ext.untrusted = None;
        let mut errors = Vec::new();
        let mut loaded = Vec::new();
        for (i, path) in self.ext.files.clone().into_iter().enumerate() {
            let Ok(src) = std::fs::read_to_string(&path) else { continue };
            // プロジェクトの init.scm は、信頼したものだけ読む
            if i > 0 && !self.trust.is_trusted(&path, &src) {
                self.ext.untrusted = Some((path, src));
                continue;
            }
            let p = path.clone();
            match self.ext_run(None, None, move |e| e.compile_and_run_raw_program_with_path(src, p).map(|_| ())) {
                Ok(()) => loaded.push(path),
                Err(e) => errors.push(e),
            }
        }
        let names = loaded.iter().map(|p| label(p)).collect::<Vec<_>>().join("、");
        // エラーがあれば前の Engine に戻す（初めて読むときは、エラーがあっても読めた所までを使う）
        let keep_old = !errors.is_empty() && old_engine.is_some();
        if !keep_old {
            // 前の Engine の Anchor を外す
            let old: Vec<u64> = self.ext.anchors.range(..first_anchor).map(|(k, _)| *k).collect();
            self.ext_remove_anchors(&old);
            drop(old_cmds);
            drop(old_engine);
            if !loaded.is_empty() {
                log!("拡張を読んだ: {names}（コマンド {} 個）", self.ext.cmds.len());
            }
            if !startup && errors.is_empty() {
                let msg = if loaded.is_empty() {
                    "拡張を外した".to_string()
                } else {
                    format!("拡張を読み直した（{names}）")
                };
                self.echo_all(msg);
            }
        } else {
            // 前の Engine に戻す（読みかけの Anchor は外す）
            let new: Vec<u64> = self.ext.anchors.range(first_anchor..).map(|(k, _)| *k).collect();
            self.ext_remove_anchors(&new);
            self.ext.engine = old_engine;
            self.ext.cmds = old_cmds;
        }
        if let Some(first) = errors.first() {
            let keep = if keep_old { "（前の拡張のまま）" } else { "" };
            let short = first.short.clone();
            for e in &errors {
                log!("拡張のエラー: {}", e.full);
                self.log_message(&format!("拡張のエラー:\n{}", e.full));
            }
            let msg = format!("拡張のエラー{keep}: {short}（詳しくは *Messages*）");
            self.ext_notify(msg);
        }
        if self.ext.untrusted.is_some() {
            let notice =
                "プロジェクトの .syake/init.scm は、信頼するまで読まない（M-x trust-project で内容を見て信頼する）";
            log!("{notice}");
            if startup {
                self.ext_notify(notice.into());
            } else {
                self.log_message(notice);
            }
        }
        self.ext.ready = true;
        self.ext_check_bindings();
        for (id, name, arg) in std::mem::take(&mut self.ext.pending) {
            if self.views.contains_key(&id) {
                self.ext.next = Some(name);
                self.views.get_mut(&id).expect("上で確かめた").arg = arg;
                self.run_with(id, Cmd::ExtCommand, None);
            }
        }
    }

    /// 知らせる。まだクライアントがつないでいなければ、最初につないだクライアントに（設定のエラーと同じ）
    fn ext_notify(&mut self, msg: String) {
        if self.views.is_empty() {
            self.log_message(&msg);
            self.config_error.get_or_insert(msg);
        } else {
            self.echo_all(msg);
        }
    }

    /// 設定の `[keys]` で割り当てた拡張のコマンドが無ければ、*Messages* に残す
    fn ext_check_bindings(&mut self) {
        let missing: Vec<String> = self
            .keymap
            .ext_bindings()
            .into_iter()
            .filter(|(_, n)| !self.ext.cmds.contains_key(&**n))
            .map(|(k, n)| format!("{k} = \"{n}\""))
            .collect();
        if !missing.is_empty() {
            let msg =
                format!("設定の [keys] の {} は、組み込みのコマンドにも拡張（init.scm）にも無い", missing.join("、"));
            log!("{msg}");
            self.log_message(&msg);
        }
    }

    /// 設定を読み直した後（キーの割り当てが変わったかもしれない）
    pub(super) fn ext_after_config(&mut self) {
        if self.ext.ready {
            self.ext_check_bindings();
        }
    }

    fn ext_remove_anchors(&mut self, serials: &[u64]) {
        for s in serials {
            if let Some((b, a)) = self.ext.anchors.remove(s)
                && let (Some(e), Some(set)) = (self.bufs.get_mut(&b), self.ext.anchor_sets.get(&b))
            {
                e.buf.remove_anchor(*set, a);
            }
        }
    }

    /// バッファを消した
    pub(super) fn ext_buffer_killed(&mut self, b: u32) {
        self.ext.anchor_sets.remove(&b);
        self.ext.anchors.retain(|_, (x, _)| *x != b);
        if self.ext.last_match.as_ref().is_some_and(|(x, _)| *x == b) {
            self.ext.last_match = None;
        }
    }

    // -----------------------------------------------------------------------
    // 呼び出し
    // -----------------------------------------------------------------------

    /// Steel を動かす。エラーは整形した文字列（ファイル、行、桁つき）で返す
    fn ext_run<R>(
        &mut self,
        view: Option<u32>,
        arg: Option<Arg>,
        f: impl FnOnce(&mut Engine) -> Result<R, SteelErr>,
    ) -> Result<R, ExtError> {
        let Some(mut engine) = self.ext.engine.take() else {
            return Err(ExtError::plain("拡張のコマンドの中から、拡張のコマンドは呼べない（関数として呼ぶ）"));
        };
        let buf = match view {
            Some(v) => self.views[&v].buf,
            None => self.buffer_by_name(SCRATCH).or_else(|| self.bufs.keys().next().copied()).unwrap_or_default(),
        };
        let ctl = self.ext.ctl.clone();
        let ctx = Ctx { ed: self as *mut Editor, view, buf, arg: arg.map(|a| a.count()), touched: Vec::new() };
        CTX.with(|c| *c.borrow_mut() = Some(ctx));
        ctl.begin(engine.get_thread_state_controller());
        let t = Instant::now();
        let r = f(&mut engine);
        let interrupted = ctl.end();
        CTX.with(|c| c.borrow_mut().take());
        let ms = t.elapsed().as_millis() as u64;
        let r = r.map_err(|e| match interrupted {
            Some(_) => ExtError::plain(format!("C-g で中断した（{ms} ms 実行）")),
            None => {
                let full = engine.raise_error_to_string(e.clone()).unwrap_or_else(|| e.to_string());
                ExtError { short: short_error(&e, &full), full: full.trim_end().to_string() }
            }
        });
        self.ext.engine = Some(engine);
        if let Some((client, seq)) = interrupted {
            self.ext.interrupted.push((client, seq, ms));
        }
        r
    }

    /// C-g で止めた呼び出し（クライアント、C-g の番号、動かした ms）。編集スレッドのループが答える
    pub fn take_ext_interrupted(&mut self) -> Vec<(u32, u64, u64)> {
        std::mem::take(&mut self.ext.interrupted)
    }

    /// 拡張のコマンドがあるか（準備ができる前は、あるかもしれない）
    pub(super) fn ext_command_names(&self) -> Vec<(String, String)> {
        self.ext.cmds.iter().map(|(n, c)| (n.clone(), c.doc.clone())).collect()
    }

    /// 一度でも読み込んだ（それまでは、名前の分からないコマンドも待たせる）
    pub(super) fn ext_ready(&self) -> bool {
        self.ext.ready || self.ext.files.is_empty()
    }

    pub(super) fn ext_has_command(&self, name: &str) -> bool {
        self.ext.cmds.contains_key(name)
    }

    pub(super) fn ext_doc(&self, name: &str) -> Option<&str> {
        self.ext.cmds.get(name).map(|c| c.doc.as_str())
    }

    /// 拡張のコマンドを実行する（Cmd::ExtCommand から）
    pub(super) fn ext_command(&mut self, id: u32, arg: Option<Arg>) -> Result<(), String> {
        let name = self.ext.next.take().ok_or("拡張のコマンドの名前が無い")?;
        if !self.ext.ready {
            self.ext.pending.push((id, name, arg));
            self.echo(id, "拡張を読み込んでいる。できたら実行する");
            return Ok(());
        }
        let func = match self.ext.cmds.get(&name) {
            Some(c) => c.func.clone(),
            None => return Err(format!("{name} というコマンドは無い")),
        };
        self.ext_run(Some(id), arg, move |e| e.call_function_with_args(func, Vec::new()).map(|_| ())).map_err(|e| {
            if e.full != e.short {
                self.log_message(&e.full);
            }
            e.short
        })
    }

    /// M-:（eval-expression）。式を評価して、値をエコー領域に出す
    pub(super) fn ext_eval(&mut self, id: u32, src: String) {
        if !self.ext.ready || self.ext.engine.is_none() {
            self.echo(id, "拡張を読み込んでいる（少し待ってから）");
            return;
        }
        let before = self.bufs[&self.views[&id].buf].buf.version();
        self.before_command(id, Cmd::EvalExpression);
        let r = self.ext_run(Some(id), None, move |e| e.compile_and_run_raw_program(src));
        match r {
            Ok(vals) => {
                let v = vals.last().map(display).unwrap_or_default();
                // 値を出す（エコー領域が使われていなければ）
                if self.views.get(&id).is_some_and(|v| v.echo.is_empty()) || self.cur(id).buf.version() == before {
                    self.echo(id, v);
                }
            }
            Err(e) => {
                if e.full != e.short {
                    self.log_message(&e.full);
                }
                self.echo(id, e.short);
            }
        }
    }
}

/// 拡張のエラー: エコー領域に出す 1 行と、*Messages* に残す全体（ファイル、行、桁、下線つき）
struct ExtError {
    short: String,
    full: String,
}

impl ExtError {
    fn plain(msg: impl Into<String>) -> Self {
        let msg = msg.into();
        ExtError { short: msg.clone(), full: msg }
    }
}

/// 1 行の形: 「init.scm:3:5: 内容」（ホスト関数のエラーは、種類の Generic を付けない）
fn short_error(e: &SteelErr, full: &str) -> String {
    let s = e.to_string();
    let s = s.strip_prefix("Error: ").unwrap_or(&s);
    let s = s.strip_prefix("Generic: ").unwrap_or(s).trim().to_string();
    // 場所（報告の「┌─ /path/init.scm:3:5」）。ファイルの名前だけにする
    let at = full.lines().find_map(|l| l.split_once("┌─")).map(|(_, p)| p.trim().to_string());
    match at {
        // M-: の式にはファイルが無い（「:1:2」）ので、場所を付けない
        Some(p) if !p.starts_with(':') => {
            let name = p.rsplit(['/', '\\']).next().unwrap_or(&p).to_string();
            format!("{name}: {s}")
        }
        _ => s,
    }
}

/// 値を見せる形（文字列は引用符を付けない。emacs の message と同じ）
fn display(v: &SteelVal) -> String {
    match v {
        SteelVal::StringV(s) => s.to_string(),
        SteelVal::Void => String::new(),
        v => v.to_string(),
    }
}

// ---------------------------------------------------------------------------
// ホスト API
// ---------------------------------------------------------------------------

/// バッファの位置（isize で受けて確かめる）
fn pos(ed: &Editor, b: u32, n: isize) -> Result<usize, String> {
    let buf = &ed.bufs.get(&b).ok_or("バッファは消された")?.buf;
    let len = buf.len_bytes();
    if n < 0 || n as usize > len {
        return Err(format!("位置 {n} はバッファの範囲の外（0〜{len}）"));
    }
    if !buf.is_char_boundary(n as usize) {
        return Err(format!("位置 {n} は文字の境界ではない"));
    }
    Ok(n as usize)
}

fn int(n: usize) -> isize {
    n as isize
}

impl Editor {
    /// 拡張から見たバッファ `b` のポイント（コマンドのビューが表示していればそのポイント、無ければバッファのポイント）
    fn ext_point(&self, ctx: &Ctx, b: u32) -> usize {
        match ctx.view {
            Some(v) if self.views.get(&v).is_some_and(|v| v.buf == b) => self.point(v),
            _ => {
                let e = &self.bufs[&b];
                e.buf.anchor(syake_buffer::Buffer::MARKS, e.point)
            }
        }
    }

    fn ext_set_point(&mut self, ctx: &Ctx, b: u32, p: usize) {
        match ctx.view {
            Some(v) if self.views.get(&v).is_some_and(|v| v.buf == b) => self.set_point(v, p),
            _ => {
                let e = self.bufs.get_mut(&b).expect("確かめた");
                e.buf.move_anchor(syake_buffer::Buffer::MARKS, e.point, p);
            }
        }
    }

    /// 拡張からの編集（読み取り専用なら断る。この呼び出しで初めて編集するバッファは、undo を区切る）
    fn ext_edit(&mut self, ctx: &mut Ctx, range: std::ops::Range<usize>, text: &str) -> Result<(), String> {
        let b = ctx.buf;
        let e = self.bufs.get_mut(&b).ok_or("バッファは消された")?;
        if e.read_only {
            return Err(format!("{} は読み取り専用", e.name));
        }
        let first = !ctx.touched.contains(&b);
        if first {
            ctx.touched.push(b);
            if ctx.view.is_none_or(|v| self.views.get(&v).is_none_or(|v| v.buf != b)) {
                e.buf.undo_boundary();
            }
        }
        let e = self.bufs.get_mut(&b).expect("上で確かめた");
        e.buf.edit(range, text);
        Ok(())
    }

    fn ext_regex(&mut self, re: &str) -> Result<Regex, String> {
        if let Some(r) = self.ext.regexes.get(re) {
            return Ok(r.clone());
        }
        let r = Regex::new(re).map_err(|e| format!("正規表現が不正: {e}"))?;
        if self.ext.regexes.len() > 64 {
            self.ext.regexes.clear();
        }
        self.ext.regexes.insert(re.to_string(), r.clone());
        Ok(r)
    }

    /// 正規表現で探す（前へ / 後ろへ）。合えばポイントを動かし、合った所の端を返す
    fn ext_search(&mut self, ctx: &Ctx, re: &str, forward: bool) -> Result<Option<usize>, String> {
        let r = self.ext_regex(re)?;
        let b = ctx.buf;
        let p = self.ext_point(ctx, b);
        let buf = &self.bufs[&b].buf;
        let caps = if forward {
            let text = buf.slice(p..buf.len_bytes());
            r.captures(&text).map(|c| shift(&c, p))
        } else {
            // 後ろへ: ポイントより前で終わる、最後の一致
            let text = buf.slice(0..p);
            r.captures_iter(&text).last().map(|c| shift(&c, 0))
        };
        let Some(groups) = caps else { return Ok(None) };
        let (s, e) = groups[0].expect("全体は合っている");
        let to = if forward { e } else { s };
        self.ext.last_match = Some((b, groups));
        self.ext_set_point(ctx, b, to);
        Ok(Some(to))
    }

    fn ext_match(&self, n: isize) -> Result<Option<(u32, usize, usize)>, String> {
        let Some((b, groups)) = &self.ext.last_match else { return Err("まだ何も探していない".into()) };
        if n < 0 || n as usize >= groups.len() {
            return Err(format!("グループ {n} は無い（0〜{}）", groups.len() - 1));
        }
        Ok(groups[n as usize].map(|(s, e)| (*b, s, e)))
    }

    fn ext_anchor(&self, a: AnchorRef) -> Result<(u32, usize), String> {
        let (b, id) = *self.ext.anchors.get(&a.0).ok_or("この Anchor は消された")?;
        let set = self.ext.anchor_sets.get(&b).ok_or("バッファは消された")?;
        let e = self.bufs.get(&b).ok_or("バッファは消された")?;
        Ok((b, e.buf.anchor(*set, id)))
    }

    fn ext_make_anchor(&mut self, b: u32, p: usize, bias: Bias) -> AnchorRef {
        let e = self.bufs.get_mut(&b).expect("確かめた");
        let set = *self.ext.anchor_sets.entry(b).or_insert_with(|| e.buf.add_anchor_set());
        let id = e.buf.create_anchor(set, p, bias);
        let n = self.ext.next_anchor;
        self.ext.next_anchor += 1;
        self.ext.anchors.insert(n, (b, id));
        AnchorRef(n)
    }

    fn ext_buffer(&self, b: BufRef) -> Result<u32, String> {
        self.bufs.contains_key(&b.0).then_some(b.0).ok_or_else(|| "バッファは消された".into())
    }
}

/// 合った位置をバッファの位置にずらす
fn shift(c: &regex::Captures, base: usize) -> Groups {
    c.iter().map(|m| m.map(|m| (base + m.start(), base + m.end()))).collect()
}

/// 拡張の Scheme の部分（ホスト関数の上に作るもの）
const PRELUDE: &str = r#"
;; いまのバッファを b にして body を動かし、元に戻す
(define-syntax with-current-buffer
  (syntax-rules ()
    [(_ b body ...)
     (let ([%old (current-buffer)])
       (set-buffer! b)
       (let ([%r (begin body ...)])
         (set-buffer! %old)
         %r))]))

;; ポイントを動かしても、元に戻す
(define-syntax save-excursion
  (syntax-rules ()
    [(_ body ...)
     (let ([%a (make-anchor (point))])
       (let ([%r (begin body ...)])
         (goto-char! (anchor-pos %a))
         (delete-anchor! %a)
         %r))]))
"#;

/// Engine にホスト API を登録する（Engine を作るスレッドで）
fn install(e: &mut Engine) -> Result<(), String> {
    e.register_type::<BufRef>("buffer?");
    e.register_type::<AnchorRef>("anchor?");

    // --- コマンド
    e.register_fn("define-command!", |name: String, doc: String, func: SteelVal| {
        with_ed(|ed, _| {
            if !matches!(func, SteelVal::Closure(_) | SteelVal::FuncV(_) | SteelVal::BoxedFunction(_)) {
                return Err(format!("{name}: 3 つ目の引数は関数（lambda）"));
            }
            if Cmd::by_name(&name).is_some() {
                return Err(format!("{name} は組み込みのコマンドの名前"));
            }
            ed.ext.cmds.insert(name, ExtCmd { doc, func });
            Ok(())
        })
    });
    e.register_fn("run-command", |name: String| {
        with_ed(|ed, ctx| {
            let cmd = Cmd::by_name(&name).ok_or_else(|| format!("{name} という組み込みのコマンドは無い"))?;
            let id = ctx.view.ok_or("コマンドの中でだけ使える")?;
            if ed.views.get(&id).map(|v| v.buf) != Some(ctx.buf) {
                return Err(
                    "run-command は、コマンドを実行したバッファでだけ使える（set-buffer! の後は使えない）".into()
                );
            }
            ed.exec(id, cmd, None, None)
        })
    });
    e.register_fn("prefix-arg", || with_ed(|_, ctx| Ok(ctx.arg.map(|n| n as isize))));
    e.register_fn("message", |v: SteelVal| {
        with_ed(|ed, ctx| {
            let text = display(&v);
            match ctx.view {
                Some(id) if ed.views.contains_key(&id) => ed.echo(id, text),
                _ => {
                    log!("拡張: {text}");
                    ed.log_message(&text);
                }
            }
            Ok(())
        })
    });

    // --- バッファ
    e.register_fn("current-buffer", || with_ed(|_, ctx| Ok(BufRef(ctx.buf))));
    e.register_fn("set-buffer!", |b: BufRef| {
        with_ed(|ed, ctx| {
            ctx.buf = ed.ext_buffer(b)?;
            Ok(())
        })
    });
    e.register_fn("switch-to-buffer!", |b: BufRef| {
        with_ed(|ed, ctx| {
            let b = ed.ext_buffer(b)?;
            let id = ctx.view.ok_or("コマンドの中でだけ使える")?;
            ed.switch_to(id, b);
            ctx.buf = b;
            Ok(())
        })
    });
    e.register_fn("buffer-name", |b: BufRef| with_ed(|ed, _| Ok(ed.bufs[&ed.ext_buffer(b)?].name.clone())));
    e.register_fn("buffer-file-name", |b: BufRef| {
        with_ed(|ed, _| Ok(ed.bufs[&ed.ext_buffer(b)?].file.as_ref().map(|f| f.path.display().to_string())))
    });
    e.register_fn("buffer-modified?", |b: BufRef| with_ed(|ed, _| Ok(ed.bufs[&ed.ext_buffer(b)?].buf.is_modified())));
    e.register_fn("buffer-list", || with_ed(|ed, _| Ok(ed.bufs.keys().map(|b| BufRef(*b)).collect::<Vec<_>>())));
    e.register_fn("get-buffer", |name: String| with_ed(|ed, _| Ok(ed.buffer_by_name(&name).map(BufRef))));

    // --- 位置
    e.register_fn("point", || with_ed(|ed, ctx| Ok(int(ed.ext_point(ctx, ctx.buf)))));
    e.register_fn("point-min", || 0isize);
    e.register_fn("point-max", || with_ed(|ed, ctx| Ok(int(ed.bufs[&ctx.buf].buf.len_bytes()))));
    e.register_fn("goto-char!", |n: isize| {
        with_ed(|ed, ctx| {
            let p = pos(ed, ctx.buf, n)?;
            ed.ext_set_point(ctx, ctx.buf, p);
            Ok(n)
        })
    });
    e.register_fn("forward-chars", |n: isize, count: isize| {
        with_ed(|ed, ctx| {
            let mut p = pos(ed, ctx.buf, n)?;
            let buf = &ed.bufs[&ctx.buf].buf;
            for i in 0..count.unsigned_abs() {
                if i % 4096 == 4095 && ed.ext.ctl.cancelled() {
                    return Err("C-g で中断した".into());
                }
                let q = if count > 0 { buf.next_char(p) } else { buf.prev_char(p) };
                if q == p {
                    return Err(if count > 0 {
                        "バッファの末尾を越える"
                    } else {
                        "バッファの先頭を越える"
                    }
                    .into());
                }
                p = q;
            }
            Ok(int(p))
        })
    });
    e.register_fn("mark", || {
        with_ed(|ed, ctx| {
            let e = &ed.bufs[&ctx.buf];
            Ok(e.mark_set.then(|| int(e.buf.anchor(syake_buffer::Buffer::MARKS, e.mark))))
        })
    });
    e.register_fn("set-mark!", |n: isize| {
        with_ed(|ed, ctx| {
            let p = pos(ed, ctx.buf, n)?;
            let e = ed.bufs.get_mut(&ctx.buf).expect("確かめた");
            e.buf.move_anchor(syake_buffer::Buffer::MARKS, e.mark, p);
            e.mark_set = true;
            Ok(())
        })
    });
    e.register_fn("region-active?", || with_ed(|ed, ctx| Ok(ed.bufs[&ctx.buf].mark_active)));
    for (name, end) in [("region-beginning", false), ("region-end", true)] {
        e.register_fn(name, move || {
            with_ed(move |ed, ctx| {
                let e = &ed.bufs[&ctx.buf];
                if !e.mark_set {
                    return Err("マークが無い".into());
                }
                let m = e.buf.anchor(syake_buffer::Buffer::MARKS, e.mark);
                let p = ed.ext_point(ctx, ctx.buf);
                Ok(int(if end { m.max(p) } else { m.min(p) }))
            })
        });
    }

    // --- テキスト
    e.register_fn("buffer-substring", |s: isize, t: isize| {
        with_ed(|ed, ctx| {
            let (a, b) = (pos(ed, ctx.buf, s)?, pos(ed, ctx.buf, t)?);
            Ok(ed.bufs[&ctx.buf].buf.slice(a.min(b)..a.max(b)))
        })
    });
    e.register_fn("buffer-string", || with_ed(|ed, ctx| Ok(ed.bufs[&ctx.buf].buf.text())));
    e.register_fn("char-after", |n: isize| {
        with_ed(|ed, ctx| {
            let p = pos(ed, ctx.buf, n)?;
            Ok(ed.bufs[&ctx.buf].buf.chars_from(p).next().map(|(_, c)| c))
        })
    });
    e.register_fn("char-before", |n: isize| {
        with_ed(|ed, ctx| {
            let p = pos(ed, ctx.buf, n)?;
            Ok(ed.bufs[&ctx.buf].buf.chars_before(p).next().map(|(_, c)| c))
        })
    });
    e.register_fn("insert!", |text: String| {
        with_ed(|ed, ctx| {
            let p = ed.ext_point(ctx, ctx.buf);
            ed.ext_edit(ctx, p..p, &text)?;
            ed.ext_set_point(ctx, ctx.buf, p + text.len());
            Ok(())
        })
    });
    e.register_fn("delete-region!", |s: isize, t: isize| {
        with_ed(|ed, ctx| {
            let (a, b) = (pos(ed, ctx.buf, s)?, pos(ed, ctx.buf, t)?);
            ed.ext_edit(ctx, a.min(b)..a.max(b), "")
        })
    });
    e.register_fn("replace-region!", |s: isize, t: isize, text: String| {
        with_ed(|ed, ctx| {
            let (a, b) = (pos(ed, ctx.buf, s)?, pos(ed, ctx.buf, t)?);
            ed.ext_edit(ctx, a.min(b)..a.max(b), &text)
        })
    });

    // --- 行（行の番号は 1 から。emacs と同じ）
    e.register_fn("line-count", || with_ed(|ed, ctx| Ok(int(ed.bufs[&ctx.buf].buf.line_count()))));
    e.register_fn("line-number-at-pos", |n: isize| {
        with_ed(|ed, ctx| {
            let p = pos(ed, ctx.buf, n)?;
            Ok(int(ed.bufs[&ctx.buf].buf.line_of(p) + 1))
        })
    });
    for (name, end) in [("line-start", false), ("line-end", true)] {
        e.register_fn(name, move |line: isize| {
            with_ed(move |ed, ctx| {
                let buf = &ed.bufs[&ctx.buf].buf;
                let n = buf.line_count();
                if line < 1 || line as usize > n {
                    return Err(format!("行 {line} は無い（1〜{n}）"));
                }
                let l = line as usize - 1;
                Ok(int(if end { buf.line_end(l) } else { buf.line_start(l) }))
            })
        });
    }
    for (name, end) in [("line-beginning-position", false), ("line-end-position", true)] {
        e.register_fn(name, move || {
            with_ed(move |ed, ctx| {
                let p = ed.ext_point(ctx, ctx.buf);
                let buf = &ed.bufs[&ctx.buf].buf;
                let l = buf.line_of(p);
                Ok(int(if end { buf.line_end(l) } else { buf.line_start(l) }))
            })
        });
    }

    // --- 探す（正規表現は Rust の regex）
    e.register_fn("search-forward", |re: String| with_ed(|ed, ctx| Ok(ed.ext_search(ctx, &re, true)?.map(int))));
    e.register_fn("search-backward", |re: String| with_ed(|ed, ctx| Ok(ed.ext_search(ctx, &re, false)?.map(int))));
    e.register_fn("looking-at?", |re: String| {
        with_ed(|ed, ctx| {
            let r = ed.ext_regex(&format!(r"\A(?:{re})"))?;
            let p = ed.ext_point(ctx, ctx.buf);
            let buf = &ed.bufs[&ctx.buf].buf;
            let end = buf.len_bytes();
            // 行をまたぐ表現もあるので末尾まで渡す（大きなバッファでは重い。必要になったら範囲を絞る）
            let text = buf.slice(p..end);
            match r.captures(&text) {
                Some(c) => {
                    let groups = shift(&c, p);
                    ed.ext.last_match = Some((ctx.buf, groups));
                    Ok(true)
                }
                None => Ok(false),
            }
        })
    });
    e.register_fn("match-beginning", |n: isize| with_ed(|ed, _| Ok(ed.ext_match(n)?.map(|(_, s, _)| int(s)))));
    e.register_fn("match-end", |n: isize| with_ed(|ed, _| Ok(ed.ext_match(n)?.map(|(_, _, e)| int(e)))));
    e.register_fn("match-string", |n: isize| {
        with_ed(|ed, _| Ok(ed.ext_match(n)?.and_then(|(b, s, e)| ed.bufs.get(&b).map(|x| x.buf.slice(s..e)))))
    });

    // --- Anchor（編集してもずれない位置）
    for (name, bias) in [("make-anchor", Bias::Left), ("make-anchor-after", Bias::Right)] {
        e.register_fn(name, move |n: isize| {
            with_ed(move |ed, ctx| {
                let p = pos(ed, ctx.buf, n)?;
                Ok(ed.ext_make_anchor(ctx.buf, p, bias))
            })
        });
    }
    e.register_fn("anchor-pos", |a: AnchorRef| with_ed(|ed, _| Ok(int(ed.ext_anchor(a)?.1))));
    e.register_fn("anchor-buffer", |a: AnchorRef| with_ed(|ed, _| Ok(BufRef(ed.ext_anchor(a)?.0))));
    e.register_fn("move-anchor!", |a: AnchorRef, n: isize| {
        with_ed(|ed, _| {
            let (b, _) = ed.ext_anchor(a)?;
            let p = pos(ed, b, n)?;
            let (_, id) = ed.ext.anchors[&a.0];
            let set = ed.ext.anchor_sets[&b];
            ed.bufs.get_mut(&b).expect("確かめた").buf.move_anchor(set, id, p);
            Ok(())
        })
    });
    e.register_fn("delete-anchor!", |a: AnchorRef| {
        with_ed(|ed, _| {
            ed.ext_remove_anchors(&[a.0]);
            Ok(())
        })
    });

    e.compile_and_run_raw_program(PRELUDE).map_err(|e| format!("拡張の準備（prelude）に失敗した: {e}"))?;
    Ok(())
}

/// 知らせるときのファイルの呼び名（init.scm、.syake/init.scm）
fn label(p: &Path) -> String {
    match p.parent().and_then(|d| d.file_name()) {
        Some(d) if d == ".syake" => format!(".syake/{INIT}"),
        _ => INIT.to_string(),
    }
}

/// ファイルのパス（ユーザーの設定のフォルダ、プロジェクトのルート）
pub fn init_files(config_dir: &Path, project: Option<&Path>) -> Vec<PathBuf> {
    let mut v = vec![config_dir.join(INIT)];
    if let Some(root) = project {
        v.push(root.join(".syake").join(INIT));
    }
    v
}
