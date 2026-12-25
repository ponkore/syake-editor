//! 記号の名前を変える（`M-x lsp-rename`。LSP の textDocument/rename。emacs の eglot-rename と同じ）。
//!
//! - ポイントの記号の新しい名前をミニバッファで読み（いまの名前を入れておく）、サーバーに頼む
//! - 返事の WorkspaceEdit（`changes` か `documentChanges` の TextDocumentEdit）を、ファイルごとのバッファに当てる。
//!   開いていないファイルは開く。ファイルを作る、名前を変える、消す操作（CreateFile など）が入っていれば、何も当てずに
//!   知らせる。読み取り専用のバッファが入っていても、何も当てない
//! - 当てたバッファは保存しない（emacs と同じ。C-x s でまとめて保存できる）。バッファごとに 1 回の undo で戻せる
//! - 頼んだ後にそのバッファを編集していたら、返事を捨てる（位置がずれるため）

use std::collections::BTreeMap;
use std::ops::Range;
use std::path::PathBuf;
use syake_i18n::tr;

use serde_json::{Value, json};
use syake_buffer::Version;

use super::Editor;
use super::capf::is_word;
use super::lsp::ServerKey;
use super::minibuf::Read;
use crate::lsp as proto;

/// 返事を待っている頼み
pub(super) struct RenameReq {
    pub id: i64,
    pub key: ServerKey,
    buf: u32,
    version: Version,
    utf8: bool,
    from: String,
    to: String,
}

/// WorkspaceEdit を、ファイルごとの編集（LSP の TextEdit のまま）にする。当てられない操作があればその理由
pub(super) fn workspace_edits(v: &Value) -> Result<BTreeMap<PathBuf, Vec<Value>>, String> {
    let mut out: BTreeMap<PathBuf, Vec<Value>> = BTreeMap::new();
    let mut add = |uri: &str, edits: &Value| -> Result<(), String> {
        let path = proto::uri_to_path(uri).ok_or_else(|| tr!("{uri} is not a file", uri))?;
        out.entry(path).or_default().extend(edits.as_array().into_iter().flatten().cloned());
        Ok(())
    };
    if let Some(dc) = v.get("documentChanges").and_then(Value::as_array) {
        for c in dc {
            if let Some(kind) = c.get("kind").and_then(Value::as_str) {
                return Err(tr!("The change includes file operations ({kind}), so it was not applied", kind));
            }
            let uri = c.get("textDocument").and_then(|t| t.get("uri")).and_then(Value::as_str).unwrap_or("");
            add(uri, c.get("edits").unwrap_or(&Value::Null))?;
        }
    } else if let Some(ch) = v.get("changes").and_then(Value::as_object) {
        for (uri, edits) in ch {
            add(uri, edits)?;
        }
    }
    Ok(out)
}

impl Editor {
    /// ポイントの記号（識別子）の範囲
    fn symbol_at_point(&self, id: u32) -> Option<Range<usize>> {
        let b = self.buf(id);
        let p = self.point(id);
        let start = b.chars_before(p).take_while(|(_, c)| is_word(*c)).last().map_or(p, |(o, _)| o);
        let end = b.chars_from(p).find(|(_, c)| !is_word(*c)).map_or(b.len_bytes(), |(o, _)| o);
        (start < end).then_some(start..end)
    }

    /// M-x lsp-rename: 新しい名前を読む
    pub(super) fn lsp_rename(&mut self, id: u32) -> Result<(), String> {
        let b = self.views[&id].buf;
        let e = &self.bufs[&b];
        let doc = e.lsp.as_ref().ok_or_else(|| tr!("{name} has no language server", name = e.name))?;
        let s = &self.servers[&doc.key];
        if !s.has("renameProvider") {
            return Err(tr!("{name} does not support renaming (it may not be ready yet)", name = s.name));
        }
        let r = self.symbol_at_point(id).ok_or_else(|| tr!("No symbol at point"))?;
        let from = self.buf(id).slice(r);
        self.read(id, tr!("New name for {from}: ", from), &from.clone(), None, Read::Rename(from));
        Ok(())
    }

    /// 新しい名前を読んだ: サーバーに頼む
    pub(super) fn lsp_rename_to(&mut self, id: u32, from: String, to: String) {
        let to = to.trim().to_string();
        if to.is_empty() || to == from {
            self.echo(id, tr!("Not renamed"));
            return;
        }
        match self.lsp_point_request(id, "textDocument/rename", "renameProvider", json!({ "newName": to })) {
            Ok((rid, key, utf8)) => {
                let b = self.views[&id].buf;
                let version = self.bufs[&b].buf.version();
                self.views.get_mut(&id).expect("ある").rename_req =
                    Some(RenameReq { id: rid, key, buf: b, version, utf8, from, to });
                self.echo(id, tr!("Asked the language server to rename…"));
            }
            Err(e) => self.echo(id, e),
        }
    }

    /// 返事が届いた（名前の変更の頼みでなければ false）
    pub(super) fn rename_response(&mut self, key: &ServerKey, rid: i64, result: &Result<Value, String>) -> bool {
        let Some(id) = self
            .views
            .iter()
            .find(|(_, v)| v.rename_req.as_ref().is_some_and(|r| r.id == rid && r.key == *key))
            .map(|(id, _)| *id)
        else {
            return false;
        };
        let req = self.views.get_mut(&id).expect("上で見つけた").rename_req.take().expect("上で確かめた");
        if self.bufs.get(&req.buf).is_none_or(|e| e.buf.version() != req.version) {
            self.echo(id, tr!("The buffer changed after the request, so nothing was renamed"));
            return true;
        }
        let edit = match result {
            Ok(v) if !v.is_null() => v,
            Ok(_) => {
                self.echo(id, tr!("Nothing to rename"));
                return true;
            }
            Err(e) => {
                self.echo(id, tr!("Cannot rename: {error}", error = e));
                return true;
            }
        };
        match self.apply_workspace_edit(edit, req.utf8) {
            Ok((files, n)) => {
                let msg = tr!(
                    "Renamed {from} to {to} ({n} places in {files} files; not saved)",
                    from = req.from,
                    to = req.to,
                    files,
                    n
                );
                self.echo(id, msg);
            }
            Err(e) => self.echo(id, e),
        }
        true
    }

    /// WorkspaceEdit を当てる。当てたファイルの数と、編集の数を返す
    pub(super) fn apply_workspace_edit(&mut self, edit: &Value, utf8: bool) -> Result<(usize, usize), String> {
        let files = workspace_edits(edit)?;
        // 先にすべてのバッファを用意し、当てられるかを確かめる（途中で止まらないように）
        let mut bufs = Vec::new();
        for (path, edits) in files {
            let b = self.open_quietly(&path)?;
            let e = self.bufs.get_mut(&b).expect("開いた");
            if e.read_only {
                return Err(tr!("{name} is read-only, so nothing was renamed", name = e.name));
            }
            let snap = e.buf.snapshot();
            let mut ranges = super::capf::parse_edits(Some(&Value::Array(edits)), &snap, utf8);
            // 後ろから当てる（前の位置がずれないように）
            ranges.sort_by_key(|(r, _)| std::cmp::Reverse((r.start, r.end)));
            bufs.push((b, ranges));
        }
        self.typing = None;
        let mut count = 0;
        let n_files = bufs.iter().filter(|(_, r)| !r.is_empty()).count();
        for (b, ranges) in bufs {
            let e = self.bufs.get_mut(&b).expect("開いた");
            e.buf.undo_boundary();
            for (r, text) in ranges {
                e.buf.edit(r, &text);
                count += 1;
            }
            e.buf.undo_boundary();
        }
        Ok((n_files, count))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_edit_を読む() {
        let a = std::env::temp_dir().join("a.rs");
        let u = proto::path_to_uri(&a);
        let e = json!({ "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 1 } }, "newText": "x" });
        let changes = json!({ "changes": { u.clone(): [e.clone(), e.clone()] } });
        let got = workspace_edits(&changes).unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got.values().next().unwrap().len(), 2);
        let dc = json!({ "documentChanges": [{ "textDocument": { "uri": u, "version": 1 }, "edits": [e] }] });
        assert_eq!(workspace_edits(&dc).unwrap().values().next().unwrap().len(), 1);
        let create = json!({ "documentChanges": [{ "kind": "create", "uri": "file:///x" }] });
        assert!(workspace_edits(&create).unwrap_err().contains("create"));
    }
}
