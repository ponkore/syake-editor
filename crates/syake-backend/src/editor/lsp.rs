//! LSP をバッファにつなぐ（docs/concept-r4.md §10-3 の 7。サーバーとのやりとりは [`crate::lsp`]）。
//!
//! - サーバーは (プロジェクトのルート, 言語) ごとに 1 つ。その言語のファイルを開いたときに、設定のコマンドが
//!   PATH にあれば起動する（無ければ *Messages* に 1 度だけ知らせる）。プロジェクトの外のファイルには付けない
//!   （プロジェクトが無ければ、ファイルのフォルダをルートにする）
//! - 同期: 変わった所を 1 つの置き換えにまとめて送る（サーバーが差分を受け付けなければ全体）。位置は UTF-8 で
//!   数えることを先に申し出て、サーバーが UTF-16 を選べば変換する
//! - 診断: 届いた診断を、送った版のスナップショットで位置にし、編集ログでいまの版に合わせて Anchor に載せる。
//!   ガターの列（E / W / I）、下線、ポイントの行のエコー、`M-g n` / `M-g p` で見せる
//! - 診断は、サーバーが送ってくるもの（push。textDocument/publishDiagnostics）と、こちらから問い合わせるもの
//!   （pull。textDocument/diagnostic。TypeScript 7 の `tsc --lsp` はこれだけ）の両方を受ける。両方を返すサーバー
//!   （rust-analyzer は cargo check の結果を push で、ほかを pull で返す）のために、出どころごとに分けて持ち、
//!   見せるときに合わせる。pull は、開いたときと送った後に問い合わせる（返事を待つ間の変更は、まとめて 1 回）

use std::collections::{BTreeMap, VecDeque};
use std::ops::Range;
use std::path::{Path, PathBuf};
use syake_i18n::tr;

use serde_json::{Value, json};
use syake_buffer::{AnchorId, AnchorSetId, Bias, Snapshot};
use syake_protocol::msg::face;

use super::Editor;
use crate::lsp::{self, Conn, Incoming, ServerId};

/// 覚えておく、送った版の数（診断が古い版に対して届いたときに、位置を合わせるため）
const HISTORY: usize = 32;

/// pull の診断の問い合わせが取り消されたとき、続けて問い合わせ直す回数の上限（取り消しが続くサーバーで回り続けないように）
const MAX_CANCELS: u8 = 5;

/// サーバーの区別（ルートと言語）
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) struct ServerKey {
    pub root: PathBuf,
    pub lang: &'static str,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum State {
    /// initialize の応答を待っている
    Starting,
    Ready,
    /// 止まった（理由）
    Exited(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sync {
    None,
    Full,
    Incremental,
}

/// 進み具合（`$/progress`）
#[derive(Clone, Debug, Default)]
struct Progress {
    title: String,
    message: String,
    percentage: Option<u64>,
}

pub(super) struct Server {
    conn: Option<Conn>,
    id: ServerId,
    pub name: String,
    command: Vec<String>,
    state: State,
    next_id: i64,
    init_id: i64,
    /// 位置を UTF-8 で数える（false なら UTF-16）
    pub(super) utf8: bool,
    sync: Sync,
    /// 保存を知らせる（didSave）
    save: bool,
    /// 補完を受け付ける（区切りの文字。受け付けなければ None）
    completion: Option<Vec<String>>,
    /// 補完の候補の問い合わせ（completionItem/resolve）を受け付ける
    completion_resolve: bool,
    /// サーバーの capabilities（initialize の返事）
    pub(super) caps: Value,
    progress: BTreeMap<String, Progress>,
}

impl Server {
    /// 準備ができていて補完を受け付けていれば、補完を頼む区切りの文字
    pub(super) fn completion_triggers(&self) -> Option<&[String]> {
        (self.state == State::Ready).then_some(self.completion.as_deref()).flatten()
    }

    /// 準備ができていて、その機能（`hoverProvider` など）を受け付けている
    pub(super) fn has(&self, cap: &str) -> bool {
        self.state == State::Ready && self.caps.get(cap).is_some_and(|v| !v.is_null() && *v != json!(false))
    }

    pub(super) fn completion_resolve(&self) -> bool {
        self.state == State::Ready && self.completion_resolve
    }

    pub(super) fn request(&mut self, method: &str, params: Value) -> i64 {
        let id = self.next_id;
        self.next_id += 1;
        if let Some(c) = &self.conn {
            c.request(id, method, params);
        }
        id
    }

    pub(super) fn notify(&self, method: &str, params: Value) {
        if let Some(c) = &self.conn {
            c.notify(method, params);
        }
    }
}

/// バッファの、LSP の文書としての状態
pub(super) struct LspDoc {
    pub key: ServerKey,
    pub(super) uri: String,
    /// 文書の言語（languageId。1 つのサーバーが JavaScript と TypeScript を扱うので、サーバーの鍵とは別）
    language_id: &'static str,
    version: i32,
    /// サーバーに送った内容（まだ開いていなければ None）
    pub(super) sent: Option<Snapshot>,
    /// 送った版（診断の位置を合わせるのに使う）
    history: VecDeque<(i32, Snapshot)>,
    /// 診断（出どころごと。[`PUSH`] と [`PULL`]）
    diags: [DiagSet; 2],
    /// 問い合わせ中の pull の診断（頼んだ番号と、そのときの版）
    pull: Option<(i64, i32)>,
    /// 問い合わせ中に変わったので、返事が届いたらもう一度問い合わせる
    pull_again: bool,
    /// pull の問い合わせが続けて取り消された回数（問い合わせ直すのは、変更を送るまで MAX_CANCELS 回まで）
    pull_cancels: u8,
}

/// 診断の出どころ: サーバーが送ってきたもの
const PUSH: usize = 0;
/// 診断の出どころ: 問い合わせて返ってきたもの
const PULL: usize = 1;

/// 出どころ 1 つ分の診断（位置は Anchor の集まりに載せる）
#[derive(Default)]
struct DiagSet {
    set: Option<AnchorSetId>,
    diags: Vec<Diag>,
}

impl LspDoc {
    fn new(key: ServerKey, uri: String, language_id: &'static str) -> Self {
        let history = VecDeque::new();
        let diags = Default::default();
        Self {
            key,
            uri,
            language_id,
            version: 0,
            sent: None,
            history,
            diags,
            pull: None,
            pull_again: false,
            pull_cancels: 0,
        }
    }
}

struct Diag {
    severity: u8,
    message: String,
    source: Option<String>,
    start: AnchorId,
    end: AnchorId,
}

/// 描画などに使う診断（いまの位置）
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct DiagView {
    /// 1 エラー、2 警告、3 情報、4 ヒント
    pub severity: u8,
    pub range: Range<usize>,
    pub message: String,
    pub source: Option<String>,
}

impl DiagView {
    /// エコー領域に出す形（1 行目だけ）
    pub fn echo(&self) -> String {
        let first = self.message.lines().next().unwrap_or("");
        let src = self.source.as_ref().map(|s| tr!(" ({source})", source = s)).unwrap_or_default();
        format!("{}: {first}{src}", severity_glyph(self.severity).0)
    }
}

/// ガターの印と色
pub(super) fn severity_glyph(sev: u8) -> (&'static str, u8) {
    match sev {
        1 => ("E", face::DIAG_ERROR),
        2 => ("W", face::DIAG_WARNING),
        3 => ("I", face::DIAG_INFO),
        _ => ("H", face::DIAG_INFO),
    }
}

/// LSP の位置（行と、行の中の桁）
pub(super) fn position(snap: &Snapshot, off: usize, utf8: bool) -> Value {
    let line = snap.line_of(off);
    let ls = snap.line_start(line);
    let ch = if utf8 { off - ls } else { snap.to_utf16(off) - snap.to_utf16(ls) };
    json!({ "line": line, "character": ch })
}

/// LSP の位置からバイトのオフセットへ（行の外は行末に、文字の途中は前の境界に寄せる）
pub(super) fn offset(snap: &Snapshot, pos: &Value, utf8: bool) -> Option<usize> {
    let line = pos.get("line")?.as_u64()? as usize;
    let ch = pos.get("character")?.as_u64()? as usize;
    if line >= snap.line_count() {
        return Some(snap.len_bytes());
    }
    let (ls, le) = (snap.line_start(line), snap.line_end(line));
    let mut off = if utf8 { (ls + ch).min(le) } else { snap.from_utf16(snap.to_utf16(ls) + ch).min(le) };
    while !snap.is_char_boundary(off) {
        off -= 1;
    }
    Some(off)
}

/// プロジェクトのルートに、その言語の印（サーバーを先に起動する目安）があるか
fn has_marker(root: &Path, server: &str) -> bool {
    let names: &[&str] = match server {
        "rust" => &["Cargo.toml"],
        "typescript" => &["package.json", "tsconfig.json", "jsconfig.json"],
        "python" => &["pyproject.toml", "setup.py", "requirements.txt"],
        "php" => &["composer.json"],
        "csharp" => {
            return std::fs::read_dir(root).into_iter().flatten().flatten().any(|e| {
                let n = e.file_name();
                let n = n.to_string_lossy();
                n.ends_with(".sln") || n.ends_with(".slnx") || n.ends_with(".csproj")
            });
        }
        _ => return false,
    };
    names.iter().any(|n| root.join(n).is_file())
}

fn initialize_params(root: &Path) -> Value {
    let uri = lsp::path_to_uri(root);
    let name = root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    json!({
        "processId": std::process::id(),
        "clientInfo": { "name": "syake", "version": env!("CARGO_PKG_VERSION") },
        "rootUri": uri,
        "rootPath": root.display().to_string(),
        "workspaceFolders": [{ "uri": uri, "name": name }],
        "capabilities": {
            "general": { "positionEncodings": ["utf-8", "utf-16"] },
            "textDocument": {
                "synchronization": { "didSave": true, "dynamicRegistration": false },
                "publishDiagnostics": { "versionSupport": true, "relatedInformation": false },
                "diagnostic": { "dynamicRegistration": false, "relatedDocumentSupport": false },
                "hover": { "contentFormat": ["markdown", "plaintext"] },
                "definition": { "linkSupport": true },
                "typeDefinition": { "linkSupport": true },
                "implementation": { "linkSupport": true },
                "references": {},
                "rename": { "prepareSupport": false },
                "signatureHelp": {
                    "signatureInformation": {
                        "parameterInformation": { "labelOffsetSupport": true },
                        "activeParameterSupport": true
                    },
                    "contextSupport": true
                },
                "completion": {
                    "completionItem": {
                        "snippetSupport": true,
                        "insertReplaceSupport": true,
                        "labelDetailsSupport": true,
                        "deprecatedSupport": true,
                        // 説明（documentation）は使わないので、問い合わせたときだけ返してもらう（返事が小さくなる）。
                        // rust-analyzer は、additionalTextEdits だけでは resolveProvider を true にしない
                        "resolveSupport": { "properties": ["additionalTextEdits", "documentation"] }
                    },
                    "contextSupport": true,
                    "completionList": { "itemDefaults": ["editRange", "insertTextFormat"] }
                }
            },
            "window": { "workDoneProgress": true, "showMessage": {} },
            "workspace": {
                "workspaceFolders": true,
                "configuration": true,
                "diagnostics": { "refreshSupport": true },
                "workspaceEdit": { "documentChanges": true }
            }
        }
    })
}

impl Editor {
    // -----------------------------------------------------------------------
    // 起動と、バッファをつなぐ
    // -----------------------------------------------------------------------

    /// 言語のサーバーのコマンド（拡張か設定で決める。空なら使わない）。`server` は言語の [`crate::syntax::Lang::server`]
    fn lsp_command(&self, server: &str) -> Vec<String> {
        // 拡張で決めたもの（set-language-server!、define-language の lsp）
        if let Some(c) = self.ext.servers.get(server) {
            return c.clone();
        }
        let g = &self.global;
        match server {
            "rust" => g.lsp_rust.clone(),
            "python" => g.lsp_python.clone(),
            "toml" => g.lsp_toml.clone(),
            "json" => g.lsp_json.clone(),
            "typescript" => g.lsp_typescript.clone(),
            "php" => g.lsp_php.clone(),
            "csharp" => g.lsp_csharp.clone(),
            _ => Vec::new(),
        }
    }

    /// サーバーのルート（プロジェクトの中のファイルだけ。プロジェクトが無ければファイルのフォルダ）
    fn lsp_root(&self, path: &Path) -> Option<PathBuf> {
        let canon = syake_protocol::project::canonical;
        match &self.project {
            Some(root) => canon(path).starts_with(canon(root)).then(|| root.clone()),
            None => path.parent().map(Path::to_path_buf),
        }
    }

    fn lsp_which(&self, name: &str) -> Option<PathBuf> {
        #[cfg(test)]
        if self.lsp.fake.is_some() {
            return Some(PathBuf::from(name));
        }
        lsp::which(name)
    }

    /// ファイルのバッファに LSP をつなぐ（開いたとき、名前を変えて保存したとき、設定が変わったとき）
    pub(super) fn lsp_attach(&mut self, b: u32) {
        self.lsp_detach(b, true);
        if !self.global.lsp_enabled || !self.lsp.enabled() {
            return;
        }
        let Some(e) = self.bufs.get(&b) else { return };
        let (Some(f), Some(lang)) = (&e.file, e.lang) else { return };
        let cmd = self.lsp_command(lang.server);
        if cmd.is_empty() {
            return;
        }
        // 定義へ移って開いた、ルートの外のファイルは、飛んできた元のサーバーにつなぐ
        let foreign = e.lsp_foreign.clone().or_else(|| self.lsp_foreign.clone()).filter(|k| k.lang == lang.server);
        let key = match &foreign {
            Some(k) => k.clone(),
            None => {
                let Some(root) = self.lsp_root(&f.path) else { return };
                // JavaScript と TypeScript は、同じルートなら 1 つのサーバーにつなぐ
                ServerKey { root, lang: lang.server }
            }
        };
        let path = f.path.clone();
        if !self.servers.contains_key(&key) && !self.lsp_start(&key, &cmd, lang.label) {
            return;
        }
        let e = self.bufs.get_mut(&b).expect("ある");
        e.lsp_foreign = foreign;
        e.lsp = Some(LspDoc::new(key, lsp::path_to_uri(&path), lang.name));
        self.lsp_open(b);
    }

    /// バックエンドを起動したら（最初の描画を送った後に 1 度だけ）: 設定の `lsp.prestart` の言語のサーバーを、
    /// プロジェクトのルートにその言語の印があれば起動しておく（rust-analyzer の索引づくりを先に進めるため）
    pub fn lsp_prestart(&mut self) {
        if std::mem::replace(&mut self.lsp_prestarted, true) || !self.global.lsp_enabled || !self.lsp.enabled() {
            return;
        }
        let Some(root) = self.project.clone() else { return };
        for name in self.global.lsp_prestart.clone() {
            let Some(lang) = crate::syntax::server_lang(&name) else {
                self.log_message(&tr!("lsp.prestart: no language server for {name}", name));
                continue;
            };
            let key = ServerKey { root: root.clone(), lang: lang.server };
            let cmd = self.lsp_command(lang.server);
            if cmd.is_empty() || self.servers.contains_key(&key) || !has_marker(&root, lang.server) {
                continue;
            }
            if self.lsp_start(&key, &cmd, lang.label) {
                log!("LSP を先に起動した: {}（{}）", cmd.join(" "), root.display());
            }
        }
    }

    fn lsp_start(&mut self, key: &ServerKey, cmd: &[String], label: &str) -> bool {
        let Some(exe) = self.lsp_which(&cmd[0]) else {
            if self.lsp_missing.insert(cmd[0].clone()) {
                let msg = tr!(
                    "{command} was not found, so there is no language server for {language} (set lsp.{key}.command to change it)",
                    command = cmd[0],
                    language = label,
                    key = key.lang
                );
                log!("{msg}");
                self.log_message(&msg);
            }
            return false;
        };
        let mut full = cmd.to_vec();
        full[0] = exe.display().to_string();
        let name = Path::new(&cmd[0]).file_stem().map_or(cmd[0].clone(), |s| s.to_string_lossy().into_owned());
        match self.lsp.start(&full, &key.root, &name) {
            Ok(conn) => {
                log!("LSP を起動した: {}（{}）", full.join(" "), key.root.display());
                let mut s = Server {
                    id: conn.id,
                    conn: Some(conn),
                    name,
                    command: cmd.to_vec(),
                    state: State::Starting,
                    next_id: 1,
                    init_id: 0,
                    utf8: false,
                    sync: Sync::Full,
                    save: false,
                    completion: None,
                    completion_resolve: false,
                    caps: Value::Null,
                    progress: BTreeMap::new(),
                };
                s.init_id = s.request("initialize", initialize_params(&key.root));
                self.servers.insert(key.clone(), s);
                true
            }
            Err(e) => {
                let msg = tr!("Cannot start {name}: {error}", name, error = e);
                log!("{msg}");
                self.log_message(&msg);
                false
            }
        }
    }

    /// サーバーの準備ができていれば、文書を開く（didOpen）
    fn lsp_open(&mut self, b: u32) {
        let Some(e) = self.bufs.get_mut(&b) else { return };
        let Some(doc) = &mut e.lsp else { return };
        let Some(s) = self.servers.get(&doc.key) else { return };
        if s.state != State::Ready || doc.sent.is_some() {
            return;
        }
        let snap = e.buf.snapshot();
        s.notify(
            "textDocument/didOpen",
            json!({ "textDocument": {
                "uri": doc.uri, "languageId": doc.language_id, "version": doc.version, "text": snap.text()
            } }),
        );
        doc.history.push_back((doc.version, snap.clone()));
        doc.sent = Some(snap);
        self.lsp_pull(b);
    }

    /// バッファから LSP を外す（`close` なら didClose を送る）
    pub(super) fn lsp_detach(&mut self, b: u32, close: bool) {
        let Some(e) = self.bufs.get_mut(&b) else { return };
        let Some(doc) = e.lsp.take() else { return };
        for d in &doc.diags {
            if let Some(set) = d.set {
                e.buf.remove_anchor_set(set);
            }
        }
        if close
            && doc.sent.is_some()
            && let Some(s) = self.servers.get(&doc.key)
        {
            s.notify("textDocument/didClose", json!({ "textDocument": { "uri": doc.uri } }));
        }
    }

    /// サーバーを止める（shutdown と exit を送り、少し待っても終わらなければ止める）。つないでいたバッファは外す
    fn lsp_stop(&mut self, key: &ServerKey) {
        let Some(mut s) = self.servers.remove(key) else { return };
        if s.state == State::Ready {
            s.request("shutdown", Value::Null);
            s.notify("exit", Value::Null);
        }
        let ids: Vec<u32> =
            self.bufs.iter().filter(|(_, e)| e.lsp.as_ref().is_some_and(|d| d.key == *key)).map(|(b, _)| *b).collect();
        for b in ids {
            self.lsp_detach(b, false);
        }
        log!("LSP を止めた: {}（{}）", s.name, key.root.display());
    }

    /// すべてのサーバーを止める（バックエンドを止めるとき）
    pub fn lsp_shutdown_all(&mut self) {
        let keys: Vec<ServerKey> = self.servers.keys().cloned().collect();
        for k in keys {
            self.lsp_stop(&k);
        }
    }

    /// 設定が変わったら: コマンドが変わったサーバーを止め、つなぐべきバッファをつなぐ
    pub(super) fn lsp_reconfigure(&mut self) {
        self.lsp_missing.clear();
        let keys: Vec<ServerKey> = self.servers.keys().cloned().collect();
        for k in keys {
            let want = if self.global.lsp_enabled { self.lsp_command(k.lang) } else { Vec::new() };
            if want != self.servers[&k].command {
                self.lsp_stop(&k);
            }
        }
        let ids: Vec<u32> =
            self.bufs.iter().filter(|(_, e)| e.file.is_some() && e.lsp.is_none()).map(|(b, _)| *b).collect();
        for b in ids {
            self.lsp_attach(b);
        }
    }

    /// サーバーを起動し直す（M-x lsp-restart）
    pub(super) fn lsp_restart(&mut self, id: u32) -> Result<(), String> {
        let b = self.views[&id].buf;
        let key = match &self.bufs[&b].lsp {
            Some(d) => d.key.clone(),
            None => {
                // つないでいなければ、つないでみる（見つからなかったコマンドも探し直す）
                self.lsp_missing.clear();
                self.lsp_attach(b);
                return match &self.bufs[&b].lsp {
                    Some(_) => Ok(()),
                    None => Err(tr!("LSP is not available in {name} (see *Messages*)", name = self.bufs[&b].name)),
                };
            }
        };
        let ids: Vec<u32> =
            self.bufs.iter().filter(|(_, e)| e.lsp.as_ref().is_some_and(|d| d.key == key)).map(|(b, _)| *b).collect();
        self.lsp_stop(&key);
        self.lsp_missing.clear();
        for b in ids {
            self.lsp_attach(b);
        }
        let name = self.servers.get(&key).map_or("LSP".into(), |s| s.name.clone());
        self.echo(id, tr!("Restarted {name}", name));
        Ok(())
    }

    // -----------------------------------------------------------------------
    // 同期
    // -----------------------------------------------------------------------

    /// 変わったバッファの内容をサーバーに送る（編集スレッドがイベントを処理するたびに呼ぶ）
    pub fn lsp_tick(&mut self) {
        let mut sent = Vec::new();
        for (b, e) in self.bufs.iter_mut() {
            let Some(doc) = &mut e.lsp else { continue };
            let Some(old) = &doc.sent else { continue };
            if old.version() == e.buf.version() {
                continue;
            }
            let Some(s) = self.servers.get(&doc.key).filter(|s| s.state == State::Ready) else { continue };
            let new = e.buf.snapshot();
            let changes = match s.sync {
                Sync::None => None,
                Sync::Full => Some(json!([{ "text": new.text() }])),
                Sync::Incremental => {
                    let (pre, suf) = new.common_affixes(old);
                    let (old_end, new_end) = (old.len_bytes() - suf, new.len_bytes() - suf);
                    Some(json!([{
                        "range": { "start": position(old, pre, s.utf8), "end": position(old, old_end, s.utf8) },
                        "text": new.slice(pre..new_end)
                    }]))
                }
            };
            doc.version += 1;
            if let Some(changes) = changes {
                s.notify(
                    "textDocument/didChange",
                    json!({ "textDocument": { "uri": doc.uri, "version": doc.version }, "contentChanges": changes }),
                );
            }
            doc.history.push_back((doc.version, new.clone()));
            while doc.history.len() > HISTORY {
                doc.history.pop_front();
            }
            doc.sent = Some(new);
            doc.pull_cancels = 0;
            sent.push(*b);
        }
        for b in sent {
            self.lsp_pull(b);
        }
    }

    /// pull の診断を問い合わせる（サーバーが受け付けていれば）。問い合わせ中なら、返事が届いてからもう一度
    fn lsp_pull(&mut self, b: u32) {
        let Some(doc) = self.bufs.get_mut(&b).and_then(|e| e.lsp.as_mut()) else { return };
        let Some(s) = self.servers.get_mut(&doc.key) else { return };
        if doc.sent.is_none() || !s.has("diagnosticProvider") {
            return;
        }
        if doc.pull.is_some() {
            doc.pull_again = true;
            return;
        }
        let mut params = json!({ "textDocument": { "uri": doc.uri } });
        if let Some(i) = s.caps["diagnosticProvider"].get("identifier").and_then(Value::as_str) {
            params["identifier"] = json!(i);
        }
        doc.pull = Some((s.request("textDocument/diagnostic", params), doc.version));
        doc.pull_again = false;
    }

    /// pull の診断の返事。自分の返事でなければ false
    fn pull_response(&mut self, key: &ServerKey, id: i64, result: &Result<Value, String>) -> bool {
        let Some((b, version)) = self.bufs.iter().find_map(|(b, e)| {
            let d = e.lsp.as_ref().filter(|d| d.key == *key)?;
            d.pull.filter(|(i, _)| *i == id).map(|(_, v)| (*b, v))
        }) else {
            return false;
        };
        let doc = self.bufs.get_mut(&b).and_then(|e| e.lsp.as_mut()).expect("上で見つけた");
        doc.pull = None;
        let again = std::mem::take(&mut doc.pull_again);
        let uri = doc.uri.clone();
        match result {
            Ok(r) if r.get("kind").and_then(Value::as_str) == Some("full") => {
                doc.pull_cancels = 0;
                let items = r.get("items").cloned().unwrap_or_else(|| json!([]));
                self.lsp_diagnostics(key, &json!({ "uri": uri, "version": version, "diagnostics": items }), PULL);
            }
            // unchanged（前の結果のまま。previousResultId は送っていないので、ふつうは来ない）
            Ok(_) => {}
            // サーバーが取り消した（rust-analyzer は、続けて打つと取り消す）: 問い合わせ直す（LSP の取り決め）
            Err(e) if e.starts_with(lsp::CANCELLED) && doc.pull_cancels < MAX_CANCELS => {
                doc.pull_cancels += 1;
                log!("診断の問い合わせが取り消されたので、問い合わせ直す（{uri}）");
                self.lsp_pull(b);
                return true;
            }
            Err(e) => log!("診断を問い合わせられなかった（{uri}）: {e}"),
        }
        if again {
            self.lsp_pull(b);
        }
        true
    }

    /// 保存したことを知らせる
    pub(super) fn lsp_saved(&mut self, b: u32) {
        self.lsp_tick();
        let Some(doc) = self.bufs.get(&b).and_then(|e| e.lsp.as_ref()) else { return };
        let key = doc.key.clone();
        if let Some(s) = self.servers.get(&key).filter(|s| s.state == State::Ready && s.save) {
            s.notify("textDocument/didSave", json!({ "textDocument": { "uri": doc.uri } }));
        }
        // ほかのファイルの診断も変わりうる（TypeScript で、書き出した型を変えたなど）なら、開いている文書を問い合わせ直す
        let inter = self.servers.get(&key).is_some_and(|s| {
            s.caps.get("diagnosticProvider").and_then(|d| d.get("interFileDependencies")) == Some(&json!(true))
        });
        if inter {
            let bs: Vec<u32> = self
                .bufs
                .iter()
                .filter(|(x, e)| **x != b && e.lsp.as_ref().is_some_and(|d| d.key == key))
                .map(|(x, _)| *x)
                .collect();
            for x in bs {
                self.lsp_pull(x);
            }
        }
    }

    // -----------------------------------------------------------------------
    // 届いたもの
    // -----------------------------------------------------------------------

    pub fn poll_lsp(&mut self) {
        loop {
            let msgs = self.lsp.poll();
            if msgs.is_empty() {
                break;
            }
            for (sid, m) in msgs {
                self.lsp_incoming(sid, m);
            }
        }
    }

    fn lsp_incoming(&mut self, sid: ServerId, m: Incoming) {
        // 止めた（起動し直した）サーバーのものは捨てる
        let Some(key) = self.servers.iter().find(|(_, s)| s.id == sid).map(|(k, _)| k.clone()) else { return };
        match m {
            Incoming::Response { id, result } => self.lsp_response(&key, id, result),
            Incoming::Request { id, method, params } => {
                let s = &self.servers[&key];
                let answer = match method.as_str() {
                    "workspace/configuration" => {
                        let n = params.get("items").and_then(Value::as_array).map_or(0, Vec::len);
                        Ok(Value::Array(vec![Value::Null; n]))
                    }
                    "window/workDoneProgress/create" | "client/registerCapability" | "client/unregisterCapability" => {
                        Ok(Value::Null)
                    }
                    // pull の診断を、開いている文書のすべてについて問い合わせ直してほしい
                    "workspace/diagnostic/refresh" => {
                        let bs: Vec<u32> = self
                            .bufs
                            .iter()
                            .filter(|(_, e)| e.lsp.as_ref().is_some_and(|d| d.key == key))
                            .map(|(b, _)| *b)
                            .collect();
                        for b in bs {
                            self.lsp_pull(b);
                        }
                        Ok(Value::Null)
                    }
                    "workspace/workspaceFolders" => {
                        let name = key.root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                        Ok(json!([{ "uri": lsp::path_to_uri(&key.root), "name": name }]))
                    }
                    "window/showMessageRequest" => {
                        let msg = params.get("message").and_then(Value::as_str).unwrap_or("").to_string();
                        let name = s.name.clone();
                        self.log_message(&format!("[{name}] {msg}"));
                        Ok(Value::Null)
                    }
                    _ => Err((-32601, tr!("{method} is not supported", method))),
                };
                if let Some(c) = &self.servers[&key].conn {
                    c.respond(id, answer);
                }
            }
            Incoming::Notification { method, params } => match method.as_str() {
                "textDocument/publishDiagnostics" => self.lsp_diagnostics(&key, &params, PUSH),
                "$/progress" => self.lsp_progress(&key, &params),
                "window/showMessage" => {
                    let name = self.servers[&key].name.clone();
                    let msg = params.get("message").and_then(Value::as_str).unwrap_or("");
                    let msg = format!("[{name}] {msg}");
                    self.log_message(&msg);
                    // エラーと警告は、エコー領域にも出す
                    if params.get("type").and_then(Value::as_u64).is_some_and(|t| t <= 2) {
                        self.echo_all(msg);
                    }
                }
                "window/logMessage" => {
                    let name = &self.servers[&key].name;
                    log!("[{name}] {}", params.get("message").and_then(Value::as_str).unwrap_or(""));
                }
                _ => {}
            },
            Incoming::Exited { stderr } => {
                let s = self.servers.get_mut(&key).expect("上で見つけた");
                let why = stderr.last().cloned().unwrap_or_else(|| tr!("(unknown reason)"));
                s.state = State::Exited(why.clone());
                s.conn = None;
                s.progress.clear();
                let name = s.name.clone();
                for line in &stderr {
                    self.log_message(&format!("[{name}] {line}"));
                }
                self.echo_all(tr!("{name} stopped: {why} (M-x lsp-restart starts it again)", name, why));
                // 診断は古くなるので消す
                for e in self.bufs.values_mut() {
                    if let Some(doc) = e.lsp.as_mut().filter(|d| d.key == key) {
                        for d in &mut doc.diags {
                            if let Some(set) = d.set.take() {
                                e.buf.remove_anchor_set(set);
                            }
                            d.diags.clear();
                        }
                        doc.pull = None;
                    }
                }
            }
        }
    }

    fn lsp_response(&mut self, key: &ServerKey, id: i64, result: Result<Value, String>) {
        if self.pull_response(key, id, &result)
            || self.capf_response(key, id, &result)
            || self.xref_response(key, id, &result)
            || self.hover_response(key, id, &result)
            || self.rename_response(key, id, &result)
            || self.signature_response(key, id, &result)
        {
            return;
        }
        let s = self.servers.get_mut(key).expect("呼んだ側で確かめた");
        if id != s.init_id {
            return;
        }
        let caps = match result {
            Ok(r) => r.get("capabilities").cloned().unwrap_or(Value::Null),
            Err(e) => {
                s.state = State::Exited(tr!("Initialization failed: {error}", error = e));
                let msg = tr!("Failed to initialize {name}: {error}", name = s.name, error = e);
                self.log_message(&msg);
                self.echo_all(msg);
                return;
            }
        };
        s.utf8 = caps.get("positionEncoding").and_then(Value::as_str) == Some("utf-8");
        let sync = caps.get("textDocumentSync");
        let kind = match sync {
            Some(Value::Number(n)) => n.as_u64(),
            Some(o) => o.get("change").and_then(Value::as_u64),
            None => None,
        };
        s.sync = match kind {
            Some(2) => Sync::Incremental,
            Some(1) => Sync::Full,
            Some(_) => Sync::None,
            // 書いていなければ全体を送る（送らないと診断が古くなる）
            None => Sync::Full,
        };
        s.save = sync.and_then(|o| o.get("save")).is_some_and(|v| v.as_bool() != Some(false));
        s.caps = caps.clone();
        s.completion_resolve =
            caps.get("completionProvider").and_then(|c| c.get("resolveProvider")) == Some(&json!(true));
        s.completion = caps.get("completionProvider").filter(|v| !v.is_null()).map(|c| {
            let ts = c.get("triggerCharacters").and_then(Value::as_array);
            ts.into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect()
        });
        s.state = State::Ready;
        s.notify("initialized", json!({}));
        log!(
            "LSP の準備ができた: {}（位置は {}、同期は {:?}）",
            s.name,
            if s.utf8 { "UTF-8" } else { "UTF-16" },
            s.sync
        );
        let ids: Vec<u32> =
            self.bufs.iter().filter(|(_, e)| e.lsp.as_ref().is_some_and(|d| d.key == *key)).map(|(b, _)| *b).collect();
        for b in ids {
            self.lsp_open(b);
        }
    }

    fn lsp_progress(&mut self, key: &ServerKey, params: &Value) {
        let s = self.servers.get_mut(key).expect("呼んだ側で確かめた");
        let token = match params.get("token") {
            Some(Value::String(t)) => t.clone(),
            Some(v) => v.to_string(),
            None => return,
        };
        let Some(v) = params.get("value") else { return };
        let text = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
        match v.get("kind").and_then(Value::as_str) {
            Some("begin") => {
                let p = Progress {
                    title: text("title").unwrap_or_default(),
                    message: text("message").unwrap_or_default(),
                    percentage: v.get("percentage").and_then(Value::as_u64),
                };
                s.progress.insert(token, p);
            }
            Some("report") => {
                if let Some(p) = s.progress.get_mut(&token) {
                    if let Some(m) = text("message") {
                        p.message = m;
                    }
                    if let Some(n) = v.get("percentage").and_then(Value::as_u64) {
                        p.percentage = Some(n);
                    }
                }
            }
            Some("end") => {
                s.progress.remove(&token);
            }
            _ => {}
        }
    }

    /// 診断を載せる（`from` は出どころ。[`PUSH`] か [`PULL`]）。`params` は publishDiagnostics の形
    fn lsp_diagnostics(&mut self, key: &ServerKey, params: &Value, from: usize) {
        let Some(uri) = params.get("uri").and_then(Value::as_str) else { return };
        // URI の書き方の違い（%3A など）があっても、同じパスなら同じ文書
        let path = lsp::uri_to_path(uri);
        let Some(b) = self
            .bufs
            .iter()
            .find(|(_, e)| {
                e.lsp.as_ref().is_some_and(|d| {
                    d.key == *key && (d.uri == uri || path.is_some() && lsp::uri_to_path(&d.uri) == path)
                })
            })
            .map(|(b, _)| *b)
        else {
            return;
        };
        let utf8 = self.servers[key].utf8;
        let e = self.bufs.get_mut(&b).expect("上で見つけた");
        let doc = e.lsp.as_mut().expect("上で確かめた");
        let version = params.get("version").and_then(Value::as_i64);
        let snap = match version {
            Some(v) => doc.history.iter().find(|(x, _)| i64::from(*x) == v).map(|(_, s)| s.clone()),
            None => doc.sent.clone(),
        };
        // もう覚えていない古い版（後で新しい版の診断が届く）
        let Some(snap) = snap else { return };
        if let Some(v) = version {
            doc.history.retain(|(x, _)| i64::from(*x) >= v);
        }
        let base = snap.version();
        let log = e.buf.log();
        let mut items = Vec::new();
        let mut infos = Vec::new();
        for d in params.get("diagnostics").and_then(Value::as_array).into_iter().flatten() {
            let range = d.get("range");
            let pos = |k: &str| range.and_then(|r| r.get(k)).and_then(|p| offset(&snap, p, utf8));
            let (Some(s), Some(t)) = (pos("start"), pos("end")) else { continue };
            // 編集ログが残っていなければ捨てる（次の診断を待つ）
            let (Some(s), Some(t)) = (log.transform(s, Bias::Right, base), log.transform(t.max(s), Bias::Left, base))
            else {
                return;
            };
            items.push((s, Bias::Right));
            items.push((t.max(s), Bias::Left));
            let sev = d.get("severity").and_then(Value::as_u64).map_or(1, |n| n.clamp(1, 4) as u8);
            let message = d.get("message").and_then(Value::as_str).unwrap_or("").to_string();
            let source = d.get("source").and_then(Value::as_str).map(str::to_string);
            infos.push((sev, message, source));
        }
        if let Some(set) = doc.diags[from].set.take() {
            e.buf.remove_anchor_set(set);
        }
        let set = e.buf.add_anchor_set();
        let ids = e.buf.create_anchors(set, &items);
        let doc = e.lsp.as_mut().expect("上で確かめた");
        doc.diags[from].set = Some(set);
        doc.diags[from].diags = infos
            .into_iter()
            .zip(ids.chunks(2))
            .map(|((severity, message, source), a)| Diag { severity, message, source, start: a[0], end: a[1] })
            .collect();
    }

    // -----------------------------------------------------------------------
    // 見せる
    // -----------------------------------------------------------------------

    /// ポイントの位置を付けて頼む（textDocument/hover など）。サーバーに送ってある内容を先にそろえる。
    /// 頼んだ番号、サーバー、位置の数え方
    pub(super) fn lsp_point_request(
        &mut self,
        id: u32,
        method: &str,
        cap: &str,
        extra: Value,
    ) -> Result<(i64, ServerKey, bool), String> {
        let b = self.views[&id].buf;
        let e = &self.bufs[&b];
        let Some(doc) = &e.lsp else { return Err(tr!("{name} has no language server", name = e.name)) };
        let key = doc.key.clone();
        let s = &self.servers[&key];
        if !s.has(cap) {
            return Err(match s.state {
                State::Ready => tr!("{name} does not support {method}", name = s.name, method),
                _ => tr!("{name} is not ready yet", name = s.name),
            });
        }
        self.lsp_tick();
        let p = self.point(id);
        let doc = self.bufs[&b].lsp.as_ref().expect("上で確かめた");
        let snap =
            doc.sent.as_ref().ok_or_else(|| tr!("The document has not been opened in the language server yet"))?;
        let s = self.servers.get_mut(&key).expect("上で確かめた");
        let mut params = json!({ "textDocument": { "uri": doc.uri }, "position": position(snap, p, s.utf8) });
        if let (Value::Object(m), Value::Object(x)) = (&mut params, extra) {
            m.extend(x);
        }
        let utf8 = s.utf8;
        Ok((s.request(method, params), key, utf8))
    }

    /// バッファの診断（前から順に）
    pub(super) fn diagnostics(&self, b: u32) -> Vec<DiagView> {
        let Some(e) = self.bufs.get(&b) else { return Vec::new() };
        let Some(doc) = &e.lsp else { return Vec::new() };
        // 出どころ（push と pull）を合わせる
        let mut out: Vec<DiagView> = doc
            .diags
            .iter()
            .filter_map(|ds| Some((ds.set?, &ds.diags)))
            .flat_map(|(set, diags)| {
                diags.iter().map(move |d| {
                    let s = e.buf.anchor(set, d.start);
                    let t = e.buf.anchor(set, d.end).max(s);
                    DiagView { severity: d.severity, range: s..t, message: d.message.clone(), source: d.source.clone() }
                })
            })
            .collect();
        out.sort_by_key(|d| (d.range.start, d.severity));
        out
    }

    /// モードラインに出す LSP の状態（つないでいなければ None）
    /// バッファの LSP サーバーの名前（拡張のモードライン）
    pub(super) fn lsp_server_name(&self, b: u32) -> Option<String> {
        let doc = self.bufs.get(&b)?.lsp.as_ref()?;
        Some(self.servers.get(&doc.key)?.name.clone())
    }

    pub(super) fn lsp_label(&self, b: u32) -> Option<String> {
        let doc = self.bufs.get(&b)?.lsp.as_ref()?;
        let s = self.servers.get(&doc.key)?;
        let name = &s.name;
        Some(match &s.state {
            State::Starting => tr!(" [{name} starting]", name),
            State::Exited(_) => tr!(" [{name} stopped]", name),
            State::Ready => {
                if let Some(p) = s.progress.values().next() {
                    let pct = p.percentage.map(|n| format!(" {n}%")).unwrap_or_default();
                    let msg = if p.message.is_empty() { String::new() } else { format!(" {}", p.message) };
                    let text: String = format!("{}{msg}{pct}", p.title).chars().take(40).collect();
                    format!("  [{name}: {text}]")
                } else {
                    let ds = self.diagnostics(b);
                    let count = |sev: u8| ds.iter().filter(|d| d.severity == sev).count();
                    let mut counts = String::new();
                    for (sev, c) in [(1, "E"), (2, "W")] {
                        let n = count(sev);
                        if n > 0 {
                            counts.push_str(&format!(" {c}{n}"));
                        }
                    }
                    format!("  [{name}{counts}]")
                }
            }
        })
    }

    /// ポイントの所の診断を、エコー領域に出す（コマンドの後で、エコー領域が空のとき）
    pub(super) fn echo_diagnostic_at_point(&mut self, id: u32) {
        // 引数のヒントを出している間は、ヒントを先にする（引数を打っている途中の式は、たいてい診断が付く）
        if self.signature_shown(id) {
            return;
        }
        let Some(v) = self.views.get(&id) else { return };
        if !v.echo.is_empty() || v.mini.is_some() || v.isearch.is_some() {
            return;
        }
        let b = v.buf;
        if self.bufs[&b].lsp.is_none() {
            return;
        }
        let p = self.point(id);
        let buf = &self.bufs[&b].buf;
        let line = buf.line_of(p);
        let ds = self.diagnostics(b);
        let hit = ds
            .iter()
            .filter(|d| d.range.contains(&p) || d.range.start == p)
            .min_by_key(|d| d.severity)
            .or_else(|| ds.iter().filter(|d| buf.line_of(d.range.start) == line).min_by_key(|d| d.severity));
        if let Some(d) = hit {
            let msg = d.echo();
            self.views.get_mut(&id).expect("ある").echo = msg;
        }
    }

    /// 次（`n` が負なら前）の診断へ（`M-g n` / `M-g p`）
    pub(super) fn diagnostic_move(&mut self, id: u32, n: i64) -> Result<(), String> {
        let b = self.views[&id].buf;
        if self.bufs[&b].lsp.is_none() {
            return Err(tr!("{name} has no language server", name = self.bufs[&b].name));
        }
        let ds = self.diagnostics(b);
        let mut starts: Vec<usize> = ds.iter().map(|d| d.range.start).collect();
        starts.dedup();
        let cur = self.point(id);
        let mut p = cur;
        for _ in 0..n.unsigned_abs() {
            let next = if n >= 0 {
                starts.iter().copied().find(|s| *s > p)
            } else {
                starts.iter().rev().copied().find(|s| *s < p)
            };
            match next {
                Some(s) => p = s,
                None if p == cur => {
                    return Err(if n >= 0 {
                        tr!("No more diagnostics below")
                    } else {
                        tr!("No more diagnostics above")
                    });
                }
                None => break,
            }
        }
        self.set_point(id, p);
        if let Some(d) = ds.iter().filter(|d| d.range.start == p).min_by_key(|d| d.severity) {
            self.echo(id, d.echo());
        }
        Ok(())
    }
}
