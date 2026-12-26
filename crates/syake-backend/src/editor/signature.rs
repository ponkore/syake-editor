//! 引数のヒント（LSP の textDocument/signatureHelp。emacs の eldoc と、lsp-mode の lsp-signature に合わせる）。
//!
//! - サーバーが決めた文字（rust-analyzer なら `(` と `,`）を打ったら頼み、関数の形をエコー領域に出す。いまの引数は
//!   色を変える。いくつかの形があれば `（1/3）` を付ける
//! - 出している間は、編集やポイントの移動のたびに頼み直す（引数の位置を追う）。サーバーが何も返さなければ
//!   （括弧の外に出たら）消す。C-g、ミニバッファ、バッファの切り替えでも消す
//! - 頼んでいる間に変わったら、返事が届いてからもう一度頼む（まとめて 1 回）
//! - `M-x lsp-signature-activate` で、いつでも頼める。`signature.auto = false` なら、文字を打っても頼まない
//! - 出している間は、自動の説明（hover）を出さない（上書きしないように）

use std::ops::Range;
use syake_i18n::tr;

use serde_json::{Value, json};
use syake_buffer::Version;
use syake_protocol::msg::style;

use super::Editor;
use super::keymap::Cmd;
use super::lsp::ServerKey;

/// 返事を待っている頼み
pub(super) struct SigReq {
    pub id: i64,
    pub key: ServerKey,
    buf: u32,
    utf8: bool,
}

/// 出している引数のヒント
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Sig {
    buf: u32,
    text: String,
    /// いまの引数（`text` の中のバイトの範囲）
    active: Option<Range<usize>>,
    /// 頼み直す目安（最後に頼んだときの版とポイント）
    version: Version,
    point: usize,
}

/// 文字列の中の位置（UTF-16 か UTF-8 の数）を、バイトの位置にする
fn byte_of(s: &str, n: usize, utf8: bool) -> usize {
    if utf8 {
        return n.min(s.len());
    }
    let mut units = 0;
    for (i, c) in s.char_indices() {
        if units >= n {
            return i;
        }
        units += c.len_utf16();
    }
    s.len()
}

/// SignatureHelp を、見せる文字といまの引数の範囲にする（形が無ければ None）
fn parse(v: &Value, utf8: bool) -> Option<(String, Option<Range<usize>>)> {
    let sigs = v.get("signatures")?.as_array()?;
    if sigs.is_empty() {
        return None;
    }
    let i = v.get("activeSignature").and_then(Value::as_u64).unwrap_or(0) as usize;
    let i = if i < sigs.len() { i } else { 0 };
    let sig = &sigs[i];
    let label = sig.get("label")?.as_str()?.to_string();
    let ap = sig.get("activeParameter").or_else(|| v.get("activeParameter")).and_then(Value::as_u64);
    let params = sig.get("parameters").and_then(Value::as_array);
    let active = ap.and_then(|ap| params?.get(ap as usize)).and_then(|p| match p.get("label")? {
        Value::String(s) => {
            // 名前で探す（`(` の後から。関数の名前と同じ文字を拾わないように）
            let from = label.find('(').map_or(0, |i| i + 1);
            label[from..].find(s.as_str()).map(|i| from + i..from + i + s.len())
        }
        Value::Array(a) => {
            let s = byte_of(&label, a.first()?.as_u64()? as usize, utf8);
            let e = byte_of(&label, a.get(1)?.as_u64()? as usize, utf8);
            (s < e).then_some(s..e)
        }
        _ => None,
    });
    let text = if sigs.len() > 1 { tr!("{label} ({i}/{n})", label, i = i + 1, n = sigs.len()) } else { label };
    Some((text, active))
}

impl Editor {
    /// 引数のヒントを頼む（`trigger` は打った文字）
    fn signature_request(&mut self, id: u32, trigger: Option<char>) -> Result<(), String> {
        let retrigger = self.views[&id].sig.is_some();
        let ctx = match trigger {
            Some(c) => json!({ "triggerKind": 2, "triggerCharacter": c.to_string(), "isRetrigger": retrigger }),
            None if retrigger => json!({ "triggerKind": 3, "isRetrigger": true }),
            None => json!({ "triggerKind": 1, "isRetrigger": false }),
        };
        let (rid, key, utf8) = self.lsp_point_request(
            id,
            "textDocument/signatureHelp",
            "signatureHelpProvider",
            json!({ "context": ctx }),
        )?;
        let b = self.views[&id].buf;
        let v = self.views.get_mut(&id).expect("ある");
        v.sig_req = Some(SigReq { id: rid, key, buf: b, utf8 });
        v.sig_dirty = false;
        Ok(())
    }

    /// M-x lsp-signature-activate
    pub(super) fn signature_activate(&mut self, id: u32) -> Result<(), String> {
        self.signature_request(id, None)
    }

    /// コマンドの後で: 区切りの文字を打ったら頼み、出していれば頼み直す
    pub(super) fn signature_after_command(&mut self, id: u32, cmd: Cmd, ch: Option<char>) {
        let Some(v) = self.views.get_mut(&id) else { return };
        if cmd == Cmd::KeyboardQuit || v.mini.is_some() || v.sig.as_ref().is_some_and(|s| s.buf != v.buf) {
            v.sig = None;
            v.sig_req = None;
            return;
        }
        if cmd == Cmd::LspSignatureActivate {
            return;
        }
        let b = v.buf;
        let Some(doc) = self.bufs.get(&b).and_then(|e| e.lsp.as_ref()) else { return };
        let Some(s) = self.servers.get(&doc.key).filter(|s| s.has("signatureHelpProvider")) else { return };
        let triggered = cmd == Cmd::SelfInsert
            && self.local(id).signature_auto
            && ch.is_some_and(|c| {
                let caps = s.caps.get("signatureHelpProvider");
                let has = |k: &str| {
                    caps.and_then(|p| p.get(k))
                        .and_then(Value::as_array)
                        .is_some_and(|a| a.iter().any(|t| t.as_str() == Some(c.encode_utf8(&mut [0; 4]))))
                };
                has("triggerCharacters") || has("retriggerCharacters")
            });
        let v = &self.views[&id];
        let version = self.bufs[&b].buf.version();
        let p = self.point(id);
        let moved = v.sig.as_ref().is_some_and(|s| s.version != version || s.point != p);
        if !triggered && !moved {
            return;
        }
        if v.sig_req.is_some() {
            self.views.get_mut(&id).expect("ある").sig_dirty = true;
            return;
        }
        let trigger = if triggered { ch } else { None };
        if self.signature_request(id, trigger).is_err() {
            self.views.get_mut(&id).expect("ある").sig = None;
        }
    }

    /// 返事が届いた（引数のヒントの頼みでなければ false）
    pub(super) fn signature_response(&mut self, key: &ServerKey, rid: i64, result: &Result<Value, String>) -> bool {
        let Some(id) = self
            .views
            .iter()
            .find(|(_, v)| v.sig_req.as_ref().is_some_and(|r| r.id == rid && r.key == *key))
            .map(|(id, _)| *id)
        else {
            return false;
        };
        let req = self.views.get_mut(&id).expect("上で見つけた").sig_req.take().expect("上で確かめた");
        let v = &self.views[&id];
        if v.buf != req.buf || v.mini.is_some() {
            return true;
        }
        // 頼んでいる間に変わっていれば、頼み直す
        if v.sig_dirty {
            let _ = self.signature_request(id, None);
            return true;
        }
        let version = self.bufs[&req.buf].buf.version();
        let point = self.point(id);
        let parsed = match result {
            Ok(r) => parse(r, req.utf8),
            Err(e) => {
                log!("signatureHelp の頼みが失敗した: {e}");
                None
            }
        };
        let v = self.views.get_mut(&id).expect("ある");
        v.sig = parsed.map(|(text, active)| Sig { buf: req.buf, text, active, version, point });
        true
    }

    /// エコー領域に出す引数のヒント（エコー領域が空で、いまのバッファのものを出しているとき）
    pub(super) fn signature_spans(&self, id: u32) -> Option<Vec<(String, u8)>> {
        let v = &self.views[&id];
        let s = v.sig.as_ref().filter(|s| s.buf == v.buf && v.echo.is_empty())?;
        Some(match &s.active {
            Some(r) => vec![
                (s.text[..r.start].to_string(), style::ECHO),
                (s.text[r.clone()].to_string(), style::CAND_MATCH),
                (s.text[r.end..].to_string(), style::ECHO),
            ],
            None => vec![(s.text.clone(), style::ECHO)],
        })
    }

    /// 引数のヒントを出しているか（自動の説明を出さないため）
    pub(super) fn signature_shown(&self, id: u32) -> bool {
        self.views.get(&id).is_some_and(|v| v.sig.is_some() || v.sig_req.is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 引数のヒントを読む() {
        let v = json!({ "signatures": [{ "label": "fn add(a: i32, b: i32) -> i32",
            "parameters": [{ "label": "a: i32" }, { "label": [15, 21] }] }], "activeParameter": 1 });
        let (text, active) = parse(&v, true).unwrap();
        assert_eq!(&text[active.unwrap()], "b: i32");
        // 形がいくつか。activeParameter は形の中のものが先
        let v = json!({ "signatures": [{ "label": "f(x)", "parameters": [{ "label": "x" }] },
            { "label": "f(x, y)", "parameters": [{ "label": "x" }, { "label": "y" }], "activeParameter": 1 }],
            "activeSignature": 1, "activeParameter": 0 });
        let (text, active) = parse(&v, true).unwrap();
        assert_eq!(text, "f(x, y)（2/2）");
        assert_eq!(&text[active.unwrap()], "y");
        // 名前で探すときは、括弧の後から（関数の名前の `f` を拾わない）
        let v =
            json!({ "signatures": [{ "label": "f(f: u8)", "parameters": [{ "label": "f" }] }], "activeParameter": 0 });
        assert_eq!(parse(&v, true).unwrap().1, Some(2..3));
        // UTF-16 の位置
        let v = json!({ "signatures": [{ "label": "関数(引数: u8)", "parameters": [{ "label": [3, 9] }] }], "activeParameter": 0 });
        let (text, active) = parse(&v, false).unwrap();
        assert_eq!(&text[active.unwrap()], "引数: u8");
        assert!(parse(&json!({ "signatures": [] }), true).is_none());
        assert!(parse(&Value::Null, true).is_none());
    }
}
