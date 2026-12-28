//! MCP（`syake mcp`。docs/concept-r4.md §5-4）の道具の中身。`syake mcp` がエージェントから受けた呼び出しを、
//! そのまま編集スレッドに渡してくる。
//!
//! - 見せるのは、プロジェクトのルートの下のファイルだけ。設定の `mcp.exclude` に合うもの（`.env`、鍵など）は
//!   見せない（一覧にも出さない）。プロジェクトの無いバックエンドでは使えない
//! - 読むもの: エディタの状態（いま見ているファイル、カーソル、選択範囲、開いているファイル）、診断、バッファの中身
//!   （保存していない変更も含む）
//! - 変えるもの: バッファの文字列を置き換える（保存はしない。1 回の undo で戻る）、ファイルを開いて見せる
//! - 保存は、エディタで差分を見せて y / n で尋ね、利用者が y と答えたときだけ行う（§8 の C5。利用者が決めた）
//! - 行と桁は 1 から数える。桁は文字の数

use std::path::{Component, Path, PathBuf};
use syake_i18n::tr;

use serde_json::{Value, json};
use syake_buffer::Buffer;

use super::Editor;
use super::diff::DiffKind;
use super::minibuf::YesNo;

/// 呼び出しの答え（`syake mcp` への返事を送る）
pub type McpReply = Box<dyn FnOnce(Result<String, String>) + Send>;

/// 一度に返す行の数の上限（read_buffer）
const MAX_LINES: usize = 2000;
/// 選択範囲の文字列を返す上限（文字）
const MAX_SELECTION: usize = 10_000;

/// 保存の承認を待っているもの
pub(super) struct Approval {
    id: u64,
    buf: u32,
    view: u32,
    asked: bool,
    reply: Option<McpReply>,
}

fn str_arg<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args.get(key).and_then(Value::as_str).ok_or_else(|| tr!("{key} (a string) is required", key))
}

fn line_arg(args: &Value, key: &str) -> Option<usize> {
    args.get(key).and_then(Value::as_u64).map(|n| (n as usize).max(1))
}

/// パスの `.` と `..` を、ファイルシステムを見ずに畳む
fn normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            c => out.push(c),
        }
    }
    out
}

/// `*`（`/` をまたがない）、`**`（またぐ）、`?` だけのグロブ
fn glob(pat: &[u8], s: &[u8]) -> bool {
    match pat {
        [] => s.is_empty(),
        [b'*', b'*', rest @ ..] => {
            let rest = rest.strip_prefix(b"/").unwrap_or(rest);
            (0..=s.len()).any(|i| glob(rest, &s[i..]))
        }
        [b'*', rest @ ..] => (0..=s.len()).take_while(|&i| i == 0 || s[i - 1] != b'/').any(|i| glob(rest, &s[i..])),
        [b'?', rest @ ..] => !s.is_empty() && s[0] != b'/' && glob(rest, &s[1..]),
        [c, rest @ ..] => s.first() == Some(c) && glob(rest, &s[1..]),
    }
}

/// 除外のパターンに合うか。`/` を含むパターンはルートからの相対パスと、含まないものはパスのどれかの部分と比べる
pub(super) fn excluded(rel: &str, patterns: &[String]) -> bool {
    patterns.iter().any(|p| {
        if p.contains('/') {
            glob(p.as_bytes(), rel.as_bytes())
        } else {
            rel.split('/').any(|part| glob(p.as_bytes(), part.as_bytes()))
        }
    })
}

impl Editor {
    /// MCP の道具を呼ぶ。答えは `reply` で返す（保存は、利用者が答えるまで返さない）
    pub fn mcp_call(&mut self, tool: &str, args: &str, reply: McpReply) {
        let args: Value = if args.trim().is_empty() {
            json!({})
        } else {
            match serde_json::from_str(args) {
                Ok(v) => v,
                Err(e) => return reply(Err(tr!("The arguments are not valid JSON: {error}", error = e))),
            }
        };
        if self.project.is_none() {
            return reply(Err(tr!("This backend has no project, so MCP is not available")));
        }
        let r = match tool {
            "get_editor_state" => Ok(self.mcp_state()),
            "get_diagnostics" => self.mcp_diagnostics(&args),
            "read_buffer" => self.mcp_read(&args),
            "edit_buffer" => self.mcp_edit(&args),
            "open_file" => self.mcp_open(&args),
            "save_buffer" => return self.mcp_save(&args, reply),
            _ => Err(tr!("There is no tool named {tool}", tool)),
        };
        reply(r.map(|v| serde_json::to_string_pretty(&v).expect("JSON にできる")));
    }

    fn root(&self) -> &Path {
        self.project.as_deref().expect("呼んだ側で確かめた")
    }

    /// ルートからの相対パス（`/` で区切る）。ルートの外か、除外するものなら None
    fn mcp_rel(&self, path: &Path) -> Option<String> {
        let root = self.root();
        let rel = normalize(path).strip_prefix(normalize(root)).ok()?.to_path_buf();
        let rel = rel.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/");
        if rel.is_empty() || excluded(&rel, &self.global.mcp_exclude) {
            return None;
        }
        // シンボリックリンクでルートの外を指していないか（あるものだけ確かめる）
        if let (Ok(real), Ok(real_root)) = (path.canonicalize(), root.canonicalize())
            && !real.starts_with(&real_root)
        {
            return None;
        }
        Some(rel)
    }

    /// 引数のファイル（ルートからの相対パスか絶対パス）
    fn mcp_path(&self, args: &Value) -> Result<(PathBuf, String), String> {
        let file = str_arg(args, "file")?;
        let p = Path::new(file);
        let path = normalize(&if p.is_absolute() { p.to_path_buf() } else { self.root().join(p) });
        match self.mcp_rel(&path) {
            Some(rel) => Ok((path, rel)),
            None => Err(tr!("{file} is outside the project or hidden (mcp.exclude)", file)),
        }
    }

    /// 開いているバッファ
    fn mcp_buffer(&self, args: &Value) -> Result<(u32, String), String> {
        let (path, rel) = self.mcp_path(args)?;
        let b = self.buffer_of_path(&path).ok_or_else(|| tr!("{file} is not open in the editor", file = rel))?;
        Ok((b, rel))
    }

    /// いちばん最近キーを打ったクライアント
    pub(super) fn active_view(&self) -> Option<u32> {
        self.views.iter().max_by_key(|(_, v)| v.last_input).map(|(id, _)| *id)
    }

    /// オフセットの {line, column}（1 から）
    fn mcp_pos(&self, b: u32, off: usize) -> Value {
        let buf = &self.bufs[&b].buf;
        let line = buf.line_of(off);
        let col = buf.slice(buf.line_start(line)..off).chars().count();
        json!({ "line": line + 1, "column": col + 1 })
    }

    /// バッファの名前とファイル（見せないファイルなら、名前だけ）
    fn mcp_buf_label(&self, b: u32) -> (Value, bool) {
        let e = &self.bufs[&b];
        match e.file.as_ref().and_then(|f| self.mcp_rel(&f.path)) {
            Some(rel) => (json!({ "file": rel, "buffer": e.name, "modified": e.buf.is_modified() }), true),
            None if e.file.is_some() => {
                (json!({ "file": null, "buffer": null, "note": tr!("Outside the project, or a hidden file") }), false)
            }
            None => (json!({ "file": null, "buffer": e.name }), true),
        }
    }

    fn mcp_state(&mut self) -> Value {
        let active = self.active_view().map(|id| {
            let mut windows = Vec::new();
            self.for_each_window(id, |ed, id| {
                let v = &ed.views[&id];
                let b = v.buf;
                let (mut w, shown) = ed.mcp_buf_label(b);
                if shown {
                    let p = ed.point(id);
                    w["cursor"] = ed.mcp_pos(b, p);
                    let h = v.text_rows();
                    let last = ed.bufs[&b].buf.line_count();
                    w["visible_lines"] = json!([v.top.line + 1, (v.top.line + h).min(last)]);
                    let e = &ed.bufs[&b];
                    if e.mark_active && e.mark_set {
                        let m = e.buf.anchor(Buffer::MARKS, e.mark);
                        let (s, t) = (m.min(p), m.max(p));
                        let text = e.buf.slice(s..t);
                        let n = text.chars().count();
                        let text: String = text.chars().take(MAX_SELECTION).collect();
                        w["selection"] = json!({
                            "start": ed.mcp_pos(b, s), "end": ed.mcp_pos(b, t), "text": text, "truncated": n > MAX_SELECTION,
                        });
                    }
                }
                windows.push(w);
            });
            // 選んでいるウィンドウを先に
            json!({ "selected": windows[0], "windows": windows })
        });
        let files: Vec<Value> = self
            .bufs
            .values()
            .filter_map(|e| {
                let rel = self.mcp_rel(&e.file.as_ref()?.path)?;
                let diags = self.diagnostics(e.id);
                let count = |s: u8| diags.iter().filter(|d| d.severity == s).count();
                Some(json!({
                    "file": rel, "modified": e.buf.is_modified(), "lines": e.buf.line_count(),
                    "errors": count(1), "warnings": count(2),
                }))
            })
            .collect();
        json!({
            "project": self.root().display().to_string(),
            "clients": self.views.len(),
            "active_client": active,
            "open_files": files,
        })
    }

    fn mcp_diagnostics(&self, args: &Value) -> Result<Value, String> {
        let bufs: Vec<(u32, String)> = if args.get("file").is_some() {
            vec![self.mcp_buffer(args)?]
        } else {
            self.bufs.values().filter_map(|e| Some((e.id, self.mcp_rel(&e.file.as_ref()?.path)?))).collect()
        };
        let mut out = Vec::new();
        for (b, rel) in bufs {
            for d in self.diagnostics(b) {
                let sev = match d.severity {
                    1 => "error",
                    2 => "warning",
                    3 => "info",
                    _ => "hint",
                };
                let (s, t) = (self.mcp_pos(b, d.range.start), self.mcp_pos(b, d.range.end));
                out.push(json!({
                    "file": rel, "line": s["line"], "column": s["column"], "end_line": t["line"], "end_column": t["column"],
                    "severity": sev, "message": d.message, "source": d.source,
                }));
            }
        }
        Ok(json!({ "diagnostics": out }))
    }

    fn mcp_read(&self, args: &Value) -> Result<Value, String> {
        let (b, rel) = self.mcp_buffer(args)?;
        let buf = &self.bufs[&b].buf;
        let total = buf.line_count();
        let start = line_arg(args, "start_line").unwrap_or(1).min(total);
        let want_end = line_arg(args, "end_line").unwrap_or(total).clamp(start, total);
        let end = want_end.min(start + MAX_LINES - 1);
        let text = buf.slice(buf.line_start(start - 1)..buf.line_start(end));
        Ok(json!({
            "file": rel, "modified": buf.is_modified(), "total_lines": total,
            "start_line": start, "end_line": end, "truncated": end < want_end, "text": text,
        }))
    }

    fn mcp_edit(&mut self, args: &Value) -> Result<Value, String> {
        let (path, rel) = self.mcp_path(args)?;
        let old = str_arg(args, "old_string")?;
        let new = str_arg(args, "new_string")?;
        let all = args.get("replace_all").and_then(Value::as_bool).unwrap_or(false);
        let b = match self.buffer_of_path(&path) {
            Some(b) => b,
            None if path.exists() => self.open_quietly(&path)?,
            // 無いファイルは、old_string が空なら新しいバッファにする
            None if old.is_empty() => {
                let decoded =
                    crate::file::Decoded { text: String::new(), format: self.new_file_format(&path), lossy: false };
                let b = self.file_buffer(&path, decoded, None);
                self.update_watch();
                b
            }
            None => return Err(tr!("{file} does not exist (to create it, use an empty old_string)", file = rel)),
        };
        let e = &self.bufs[&b];
        if e.read_only {
            return Err(tr!("{file} is read-only", file = rel));
        }
        let text = e.buf.text();
        let hits: Vec<usize> = if old.is_empty() {
            if !text.is_empty() {
                return Err(tr!("An empty old_string is allowed only when writing to an empty file"));
            }
            vec![0]
        } else {
            text.match_indices(old).map(|(i, _)| i).collect()
        };
        match hits.len() {
            0 => return Err(tr!("old_string was not found in {file} (unsaved changes were searched too)", file = rel)),
            n if n > 1 && !all => {
                return Err(tr!(
                    "old_string occurs {n} times in {file}. Include the surrounding lines to make it unique, or set replace_all to true",
                    file = rel,
                    n
                ));
            }
            _ => {}
        }
        // 読み取り専用の範囲（後ろから置き換えるので、前の所の位置は変わらない）
        if hits.iter().any(|&i| e.buf.blocks(&(i..i + old.len()), new)) {
            return Err(tr!("The place of old_string in {file} includes read-only text", file = rel));
        }
        let e = self.bufs.get_mut(&b).expect("ある");
        e.buf.undo_boundary();
        e.buf.set_undo_point(hits[0]);
        for &i in hits.iter().rev() {
            e.buf.edit(i..i + old.len(), new);
        }
        e.buf.undo_boundary();
        self.typing = None;
        let msg = tr!("The agent (MCP) changed {file} ({n} places; not saved)", file = rel, n = hits.len());
        self.log_message(&msg);
        let ids: Vec<u32> = self.views.iter().filter(|(_, v)| v.shows(b)).map(|(id, _)| *id).collect();
        for id in ids {
            self.echo(id, msg.clone());
        }
        let first = self.mcp_pos(b, hits[0]);
        Ok(json!({
            "file": rel, "replacements": hits.len(), "line": first["line"],
            "note": tr!("The buffer in the editor was changed. To write it to disk, ask the user to save it with save_buffer"),
        }))
    }

    fn mcp_open(&mut self, args: &Value) -> Result<Value, String> {
        let (path, rel) = self.mcp_path(args)?;
        let id = self.active_view().ok_or_else(|| tr!("The editor has no client (open a file with syake first)"))?;
        self.find_file(id, &path, false);
        let b = self.views[&id].buf;
        if !self.bufs[&b].file.as_ref().is_some_and(|f| super::files::same_file(&f.path, &path)) {
            return Err(tr!("Could not open {file} ({reason})", file = rel, reason = self.views[&id].echo));
        }
        if let Some(line) = line_arg(args, "line") {
            let buf = &self.bufs[&b].buf;
            let l = (line - 1).min(buf.line_count() - 1);
            let start = buf.line_start(l);
            let line_text = buf.slice(start..buf.line_end(l));
            let col = line_arg(args, "column").unwrap_or(1) - 1;
            let off = start + line_text.char_indices().nth(col).map_or(line_text.len(), |(i, _)| i);
            self.set_point(id, off);
            self.recenter_if_needed(id, off);
        }
        self.echo(id, tr!("The agent (MCP) opened {file}", file = rel));
        let p = self.point(id);
        Ok(json!({ "file": rel, "cursor": self.mcp_pos(b, p) }))
    }

    /// 保存を求める。差分を見せて y / n で尋ね、答えたら返事をする
    fn mcp_save(&mut self, args: &Value, reply: McpReply) {
        let r = (|| {
            let (b, rel) = self.mcp_buffer(args)?;
            let e = &self.bufs[&b];
            let f = e.file.as_ref().expect("ファイルのバッファ");
            if !e.buf.is_modified() && f.disk_hash.is_some() {
                return Err(tr!("{file} has no changes to save", file = rel));
            }
            let disk = std::fs::read(&f.path).ok().map(|bytes| crate::file::hash(&bytes));
            if disk.is_some() && disk != f.disk_hash {
                return Err(tr!(
                    "{file} has changed on disk (the user decides in the editor whether to reread or overwrite it)",
                    file = rel
                ));
            }
            let view = self
                .active_view()
                .ok_or_else(|| tr!("The editor has no client, so the user cannot be asked to approve saving"))?;
            Ok((b, view))
        })();
        match r {
            Ok((buf, view)) => {
                self.next_approval += 1;
                let id = self.next_approval;
                self.approvals.push(Approval { id, buf, view, asked: false, reply: Some(reply) });
                self.mcp_tick();
            }
            Err(e) => reply(Err(e)),
        }
    }

    /// 待っている承認を、ミニバッファが空いたクライアントで尋ねる
    pub fn mcp_tick(&mut self) {
        let mut i = 0;
        while i < self.approvals.len() {
            let a = &self.approvals[i];
            if a.asked {
                i += 1;
                continue;
            }
            if !self.bufs.contains_key(&a.buf) {
                let mut a = self.approvals.remove(i);
                a.reply.take().expect("一度だけ")(Err(tr!("The buffer was killed")));
                continue;
            }
            // 尋ねる前にクライアントが離れていれば、いま使っているクライアントで尋ねる
            let view = if self.views.contains_key(&a.view) { Some(a.view) } else { self.active_view() };
            let Some(view) = view else {
                let mut a = self.approvals.remove(i);
                a.reply.take().expect("一度だけ")(Err(tr!(
                    "The editor has no client, so the user cannot be asked to approve saving"
                )));
                continue;
            };
            let busy = self.views[&view].mini.is_some() || self.approvals.iter().any(|x| x.asked && x.view == view);
            if busy {
                i += 1;
                continue;
            }
            let (id, b) = (a.id, a.buf);
            self.approvals[i].view = view;
            self.approvals[i].asked = true;
            self.mcp_ask(view, id, b);
            i += 1;
        }
    }

    /// 差分（ディスク → バッファ）をほかのウィンドウに出して、y / n で尋ねる
    fn mcp_ask(&mut self, view: u32, approval: u64, b: u32) {
        self.with_other_window(view, |ed, id| {
            ed.switch_to(id, b);
            if ed.show_diff(id, DiffKind::File).is_ok() {
                // 最初の変更（@@ の行）をウィンドウの先頭にする（小さいウィンドウでも変えた行が見えるように）
                let p = ed.point(id);
                let line = ed.cur(id).buf.line_of(p);
                ed.views.get_mut(&id).expect("ある").top = super::render::Top { line, row: 0 };
            }
        });
        let e = &self.bufs[&b];
        let rel = e.file.as_ref().and_then(|f| self.mcp_rel(&f.path)).unwrap_or_else(|| e.name.clone());
        // 差分はほかのウィンドウに出している
        let q = tr!("The agent asks to save {file}. Save it? (y / n) ", file = rel);
        self.ask(view, q, YesNo::McpSave(approval));
    }

    /// 保存の承認の答え（C-g は n と同じ）
    pub(super) fn mcp_answer(&mut self, view: u32, approval: u64, yes: bool) {
        let Some(i) = self.approvals.iter().position(|a| a.id == approval) else { return };
        let mut a = self.approvals.remove(i);
        let reply = a.reply.take().expect("一度だけ");
        let Some(e) = self.bufs.get(&a.buf) else {
            reply(Err(tr!("The buffer was killed")));
            return;
        };
        let name = e.name.clone();
        if !yes {
            self.echo(view, tr!("{name} was not saved (the agent was told so)", name));
            reply(Err(tr!("The user refused to save the file (the changes stay in the buffer)")));
            return;
        }
        self.save_buffer(view, a.buf, false);
        let e = &self.bufs[&a.buf];
        if e.buf.is_modified() {
            reply(Err(tr!("Could not save the file: {reason}", reason = self.views[&view].echo)));
        } else {
            // 空のファイルを消すか尋ねていれば、保存の知らせは消えている
            let e = &self.views[&view].echo;
            let msg = if e.is_empty() { tr!("Saved {path}", path = name) } else { e.clone() };
            reply(Ok(json!({ "saved": true, "message": msg }).to_string()));
        }
    }

    /// クライアントが離れたとき: そのクライアントで尋ねていた承認を、ほかのクライアントで尋ね直す
    pub(super) fn mcp_view_removed(&mut self, id: u32) {
        for a in self.approvals.iter_mut().filter(|a| a.view == id) {
            a.asked = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 除外のパターン() {
        let pats: Vec<String> = [".env", ".env.*", "*.pem", ".git/**", "secrets/*.json"].map(String::from).to_vec();
        assert!(excluded(".env", &pats));
        assert!(excluded("app/.env.local", &pats));
        assert!(excluded("certs/server.pem", &pats));
        assert!(excluded(".git/config", &pats));
        assert!(excluded("secrets/a.json", &pats));
        assert!(!excluded("secrets/sub/a.json", &pats), "* は / をまたがない");
        assert!(!excluded("src/env.rs", &pats));
        assert!(!excluded(".envrc", &pats));
    }
}
