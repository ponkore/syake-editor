//! 定義へ移動と参照（LSP の textDocument/definition、textDocument/references。docs/concept-r4.md §10-3 の 7-3）。
//!
//! - M-.: 定義へ移る（emacs の xref-find-definitions）。定義が 1 つならすぐに移り、いくつかあればミニバッファで選ぶ
//! - M-?: 参照をミニバッファで選ぶ（xref-find-references。consult-xref と同じく `ファイル:行:桁: その行` を
//!   並べて絞り込む）。選んでいる間は、その場所を本文に見せる（下見。C-g なら元に戻る）
//! - M-,: 移る前の場所へ戻る（xref-go-back。ビューごとに 16 か所まで覚える）
//! - 移った先がサーバーのルートの外（Rust の標準ライブラリ、依存クレート）なら、読み取り専用で開き、飛んできた元の
//!   サーバーにつなぐ（そこからさらに定義へ移れる。helix と同じ）
//! - 型の定義へ（`lsp-find-type-definition`。textDocument/typeDefinition）と、実装へ（`lsp-find-implementation`。
//!   textDocument/implementation）も、定義と同じく 1 つならすぐに移り、いくつかあればミニバッファで選ぶ
//! - C-u M-? は、参照を `*xref*` バッファに出す（[`super::loclist`]）。ミニバッファで選んでいる途中なら C-c C-o で出す

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use syake_i18n::tr;

use serde_json::{Value, json};
use syake_buffer::{AnchorId, Bias, Buffer};

use super::Editor;
use super::complete::Cand;
use super::files::path_text;
use super::lsp::ServerKey;
use super::minibuf::Read;
use crate::lsp as proto;

/// 覚えておく、戻る場所の数（emacs の xref-marker-ring-length の昔の既定）
const BACK_MAX: usize = 16;

/// 場所（LSP の位置のまま。桁はサーバーの数え方）
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Loc {
    pub path: PathBuf,
    pub line: u32,
    pub character: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum XrefKind {
    Definition,
    References,
    TypeDefinition,
    Implementation,
}

impl XrefKind {
    fn what(self) -> String {
        match self {
            XrefKind::Definition => tr!("Definitions"),
            XrefKind::References => tr!("References to the symbol"),
            XrefKind::TypeDefinition => tr!("Type definitions"),
            XrefKind::Implementation => tr!("Implementations"),
        }
    }
}

/// 返事を待っている頼み
pub(super) struct XrefReq {
    pub id: i64,
    pub key: ServerKey,
    kind: XrefKind,
    buf: u32,
    utf8: bool,
    /// `*xref*` バッファに出す（C-u M-?）
    list: bool,
}

/// ミニバッファで場所を選んでいる（[`Read::Xref`]）
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct XrefPick {
    pub locs: Vec<Loc>,
    /// 候補の表示（`locs` と同じ順）
    pub labels: Vec<String>,
    key: ServerKey,
    utf8: bool,
    /// 選び始めたときのバッファとポイント
    origin: (u32, usize),
    /// 下見のために開いたバッファ（選ばなかったものは、終わったら閉じる）
    opened: Vec<u32>,
    /// 下見しているもの
    shown: Option<usize>,
    /// 何を選んでいるか（`*xref*` の見出し）
    what: String,
}

/// LSP の Location / LocationLink（またはその並び）を読む
fn parse_locations(v: &Value) -> Vec<Loc> {
    let one = |l: &Value| -> Option<Loc> {
        let uri = l.get("targetUri").or_else(|| l.get("uri"))?.as_str()?;
        let range = l.get("targetSelectionRange").or_else(|| l.get("range"))?;
        let start = range.get("start")?;
        Some(Loc {
            path: proto::uri_to_path(uri)?,
            line: start.get("line")?.as_u64()? as u32,
            character: start.get("character")?.as_u64()? as u32,
        })
    };
    let mut out: Vec<Loc> = match v {
        Value::Array(a) => a.iter().filter_map(one).collect(),
        Value::Object(_) => one(v).into_iter().collect(),
        _ => Vec::new(),
    };
    out.dedup();
    out
}

/// パスを短く見せる（ルートの中なら相対、ホームの中なら `~/…`）
pub(super) fn short_path(p: &Path, root: &Path, sep: char) -> String {
    if let Ok(r) = p.strip_prefix(root) {
        return path_text(r, sep);
    }
    if let Some(home) = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        && let Ok(r) = p.strip_prefix(&home)
    {
        return format!("~{sep}{}", path_text(r, sep));
    }
    path_text(p, sep)
}

fn canon(p: &Path) -> PathBuf {
    syake_protocol::project::canonical(p)
}

impl Editor {
    /// M-. / M-? など（`list` なら `*xref*` バッファに出す）
    pub(super) fn xref_find(&mut self, id: u32, kind: XrefKind, list: bool) -> Result<(), String> {
        let (method, cap, extra) = match kind {
            XrefKind::Definition => ("textDocument/definition", "definitionProvider", json!({})),
            XrefKind::References => {
                ("textDocument/references", "referencesProvider", json!({ "context": { "includeDeclaration": true } }))
            }
            XrefKind::TypeDefinition => ("textDocument/typeDefinition", "typeDefinitionProvider", json!({})),
            XrefKind::Implementation => ("textDocument/implementation", "implementationProvider", json!({})),
        };
        let (rid, key, utf8) = self.lsp_point_request(id, method, cap, extra)?;
        let b = self.views[&id].buf;
        self.views.get_mut(&id).expect("ある").xref_req = Some(XrefReq { id: rid, key, kind, buf: b, utf8, list });
        Ok(())
    }

    /// 返事が届いた（定義や参照の頼みでなければ false）
    pub(super) fn xref_response(&mut self, key: &ServerKey, rid: i64, result: &Result<Value, String>) -> bool {
        let Some(id) = self
            .views
            .iter()
            .find(|(_, v)| v.xref_req.as_ref().is_some_and(|r| r.id == rid && r.key == *key))
            .map(|(id, _)| *id)
        else {
            return false;
        };
        let req = self.views.get_mut(&id).expect("上で見つけた").xref_req.take().expect("上で確かめた");
        // 頼んだ後にバッファを替えたり、ミニバッファを使っていたりすれば捨てる
        if self.views[&id].buf != req.buf || self.views[&id].mini.is_some() {
            return true;
        }
        let what = req.kind.what();
        let locs = match result {
            Ok(v) => parse_locations(v),
            Err(e) => {
                self.echo(id, tr!("{what}: the request failed: {error}", what, error = e));
                return true;
            }
        };
        match (req.kind, locs.len()) {
            (_, 0) => self.echo(id, tr!("{what}: not found", what)),
            _ if req.list => {
                let pick = self.xref_labels(id, &req, locs, &what);
                self.xref_list(id, pick);
            }
            (XrefKind::Definition | XrefKind::TypeDefinition | XrefKind::Implementation, 1) => {
                let p = self.point(id);
                self.xref_push(id, req.buf, p);
                if let Err(e) = self.goto_loc(id, Some(&req.key), req.utf8, &locs[0]) {
                    self.xref_pop(id);
                    self.echo(id, e);
                }
            }
            _ => self.xref_pick(id, req, locs, &what),
        }
        true
    }

    /// 場所をミニバッファで選ぶ
    fn xref_pick(&mut self, id: u32, req: XrefReq, locs: Vec<Loc>, what: &str) {
        let pick = self.xref_labels(id, &req, locs, what);
        let n = pick.locs.len();
        self.read(id, tr!("{what} ({n}): ", what, n), "", None, Read::Xref(Box::new(pick)));
        self.xref_preview(id);
    }

    /// 場所を並べ、候補の表示を作る
    fn xref_labels(&self, id: u32, req: &XrefReq, mut locs: Vec<Loc>, what: &str) -> XrefPick {
        // いまのファイルを先に、ファイルと位置の順に
        let cur = self.bufs[&req.buf].file.as_ref().map(|f| canon(&f.path));
        locs.sort_by_key(|l| (Some(canon(&l.path)) != cur, l.path.clone(), l.line, l.character));
        let mut texts: HashMap<PathBuf, Vec<String>> = HashMap::new();
        let sep = self.path_sep();
        let labels = locs
            .iter()
            .map(|l| {
                let lines = texts.entry(l.path.clone()).or_insert_with(|| match self.buffer_of_path(&l.path) {
                    Some(b) => self.bufs[&b].buf.text().lines().map(str::to_string).collect(),
                    None => std::fs::read(&l.path)
                        .map(|b| String::from_utf8_lossy(&b).lines().map(str::to_string).collect())
                        .unwrap_or_default(),
                });
                let text = lines.get(l.line as usize).map_or("", |s| s.trim());
                format!("{}:{}:{}: {text}", short_path(&l.path, &req.key.root, sep), l.line + 1, l.character + 1)
            })
            .collect();
        let origin = (req.buf, self.point(id));
        XrefPick {
            locs,
            labels,
            key: req.key.clone(),
            utf8: req.utf8,
            origin,
            opened: Vec::new(),
            shown: None,
            what: what.to_string(),
        }
    }

    /// `*xref*` バッファに出す
    fn xref_list(&mut self, id: u32, pick: XrefPick) {
        let entries = pick
            .locs
            .iter()
            .zip(&pick.labels)
            .map(|(l, label)| {
                // `ファイル:行:桁: その行` を、見出しのファイルと `行:桁: その行` に分ける
                let (file, rest) = split_label(label);
                super::loclist::Entry {
                    loc: l.clone(),
                    file: file.to_string(),
                    text: rest.to_string(),
                    marks: Vec::new(),
                    found: None,
                    change: None,
                }
            })
            .collect();
        let title = tr!("{what} ({n})", what = pick.what, n = pick.locs.len());
        self.show_loclist(id, "*xref*", &title, entries, Some(pick.key), pick.utf8, super::loclist::Source::Xref);
    }

    /// C-c C-o: 選んでいる途中の場所を `*xref*` バッファに出す
    pub(super) fn xref_export(&mut self, id: u32, pick: XrefPick) {
        self.xref_restore(id, &pick, None);
        self.xref_list(id, pick);
    }

    /// 選んでいる場所を本文に見せる（ミニバッファのキーの後で呼ぶ）
    pub(super) fn xref_preview(&mut self, id: u32) {
        let Some(v) = self.views.get(&id) else { return };
        let Some(m) = &v.mini else { return };
        let super::minibuf::Kind::Read(Read::Xref(pick)) = &m.kind else { return };
        let sel =
            m.comp.as_ref().and_then(|c| c.selected()).and_then(|(t, _)| pick.labels.iter().position(|l| *l == t));
        if sel.is_none() || sel == pick.shown {
            return;
        }
        let i = sel.expect("上で確かめた");
        let (loc, key, utf8) = (pick.locs[i].clone(), pick.key.clone(), pick.utf8);
        let was_open = self.buffer_of_path(&loc.path).is_some();
        let echo = std::mem::take(&mut self.views.get_mut(&id).expect("ある").echo);
        let r = self.goto_loc(id, Some(&key), utf8, &loc);
        let v = self.views.get_mut(&id).expect("ある");
        v.echo = echo;
        let cur = v.buf;
        if let Some(m) = v.mini.as_mut()
            && let super::minibuf::Kind::Read(Read::Xref(pick)) = &mut m.kind
        {
            pick.shown = Some(i);
            if r.is_ok() && !was_open && !pick.opened.contains(&cur) {
                pick.opened.push(cur);
            }
        }
        if let Err(e) = r {
            self.echo(id, e);
        }
    }

    /// 場所を選んだ
    pub(super) fn xref_chosen(&mut self, id: u32, pick: XrefPick, text: &str) {
        let Some(i) = pick.labels.iter().position(|l| l == text) else {
            self.xref_restore(id, &pick, None);
            self.echo(id, tr!("There is no location named {name}", name = text));
            return;
        };
        // 元の場所に戻ってから移る（戻る場所と、C-x b の既定を元の場所にする）
        let loc = pick.locs[i].clone();
        let target = self.buffer_of_path(&loc.path);
        self.xref_restore(id, &pick, target);
        let (b, p) = pick.origin;
        self.xref_push(id, b, p);
        if let Err(e) = self.goto_loc(id, Some(&pick.key), pick.utf8, &loc) {
            self.xref_pop(id);
            self.echo(id, e);
        }
    }

    /// 選ぶのをやめた（C-g）: 元の場所に戻す
    pub(super) fn xref_cancel(&mut self, id: u32, pick: &XrefPick) {
        self.xref_restore(id, pick, None);
    }

    /// 元のバッファとポイントに戻し、下見で開いたバッファを閉じる（`keep` は閉じない）
    fn xref_restore(&mut self, id: u32, pick: &XrefPick, keep: Option<u32>) {
        let (b, p) = pick.origin;
        if self.bufs.contains_key(&b) {
            self.switch_to(id, b);
            self.set_point(id, p);
        }
        for &o in &pick.opened {
            let shown_elsewhere = self.shown_elsewhere(id, o);
            if Some(o) != keep && self.bufs.get(&o).is_some_and(|e| !e.buf.is_modified()) && !shown_elsewhere {
                self.kill_buffer_now(o);
            }
        }
    }

    /// 場所へ移る（ファイルを開き、サーバーのルートの外なら読み取り専用にして元のサーバーにつなぐ）
    pub(super) fn goto_loc(&mut self, id: u32, key: Option<&ServerKey>, utf8: bool, loc: &Loc) -> Result<(), String> {
        let b = match self.buffer_of_path(&loc.path) {
            Some(b) => b,
            None => {
                let outside = key.is_some_and(|k| !canon(&loc.path).starts_with(canon(&k.root)));
                self.lsp_foreign = key.filter(|_| outside).cloned();
                let r = self.open_quietly(&loc.path);
                self.lsp_foreign = None;
                let b = r?;
                if outside {
                    self.bufs.get_mut(&b).expect("開いた").read_only = true;
                }
                b
            }
        };
        self.switch_to(id, b);
        let buf = &mut self.bufs.get_mut(&b).expect("ある").buf;
        let snap = buf.snapshot();
        let pos = json!({ "line": loc.line, "character": loc.character });
        let off = super::lsp::offset(&snap, &pos, utf8).unwrap_or(0);
        self.set_point(id, off);
        Ok(())
    }

    /// 戻る場所を覚える（M-, で戻る）
    pub(super) fn xref_push_at(&mut self, id: u32, b: u32, p: usize) {
        self.xref_push(id, b, p);
    }

    fn xref_push(&mut self, id: u32, b: u32, p: usize) {
        let Some(e) = self.bufs.get_mut(&b) else { return };
        let a = e.buf.create_anchor(Buffer::MARKS, p, Bias::Left);
        let v = self.views.get_mut(&id).expect("ある");
        v.xref_back.push((b, a));
        if v.xref_back.len() > BACK_MAX {
            let (ob, oa) = v.xref_back.remove(0);
            if let Some(e) = self.bufs.get_mut(&ob) {
                e.buf.remove_anchor(Buffer::MARKS, oa);
            }
        }
    }

    /// 戻る場所を 1 つ取り出す（閉じたバッファのものは飛ばす）
    fn xref_pop(&mut self, id: u32) -> Option<(u32, usize)> {
        loop {
            let (b, a): (u32, AnchorId) = self.views.get_mut(&id)?.xref_back.pop()?;
            if let Some(e) = self.bufs.get_mut(&b) {
                let p = e.buf.anchor(Buffer::MARKS, a);
                e.buf.remove_anchor(Buffer::MARKS, a);
                return Some((b, p));
            }
        }
    }

    /// M-,
    pub(super) fn xref_go_back(&mut self, id: u32) -> Result<(), String> {
        let (b, p) = self.xref_pop(id).ok_or_else(|| tr!("No location to go back to"))?;
        self.switch_to(id, b);
        self.set_point(id, p);
        Ok(())
    }

    /// 候補（ミニバッファの completion）
    pub(super) fn xref_cands(pick: &XrefPick) -> Vec<Cand> {
        pick.labels.iter().map(|l| Cand::new(l, "")).collect()
    }
}

/// 候補の表示を、ファイルとその後ろに分ける（`a.rs:3:5: text` → `a.rs`、`3:5: text`）
fn split_label(label: &str) -> (&str, &str) {
    // パスに `:` が入ることがある（Windows のドライブ）ので、`:数字:数字:` の所を探す
    let digits = |s: &str| s.split(':').next().is_some_and(|d| !d.is_empty() && d.bytes().all(|c| c.is_ascii_digit()));
    for (i, _) in label.match_indices(':') {
        let rest = &label[i + 1..];
        if digits(rest) && rest.split_once(':').is_some_and(|(_, r)| digits(r)) {
            return (&label[..i], rest);
        }
    }
    (label, "")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 候補の表示をファイルと残りに分ける() {
        assert_eq!(split_label("src/a.rs:3:5: let x"), ("src/a.rs", "3:5: let x"));
        assert_eq!(split_label("C:/x/a.rs:10:1: f(a:b)"), ("C:/x/a.rs", "10:1: f(a:b)"));
    }

    #[test]
    fn 場所を読む() {
        let b = std::env::temp_dir().join("b.rs");
        let c = std::env::temp_dir().join("c.rs");
        let (bu, cu) = (proto::path_to_uri(&b), proto::path_to_uri(&c));
        let link = json!([{ "targetUri": bu, "targetRange": { "start": { "line": 1, "character": 0 } },
            "targetSelectionRange": { "start": { "line": 3, "character": 4 }, "end": { "line": 3, "character": 8 } } }]);
        let got = parse_locations(&link);
        assert_eq!((got[0].line, got[0].character), (3, 4));
        assert_eq!(canon(&got[0].path), canon(&b));
        let one = json!({ "uri": cu, "range": { "start": { "line": 0, "character": 2 } } });
        assert_eq!(parse_locations(&one).len(), 1);
        assert!(parse_locations(&Value::Null).is_empty());
        // 同じ場所は 1 つにする
        let dup = json!([one.clone(), one]);
        assert_eq!(parse_locations(&dup).len(), 1);
    }
}
