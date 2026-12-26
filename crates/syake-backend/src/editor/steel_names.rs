//! Scheme（Steel）の名前の、補完と説明（docs/concept-r4.md §4-5）。言語サーバーの代わりに、エディタの中で作る。
//!
//! - 使える所: 言語が Scheme で、言語サーバーにつないでいないバッファ（`init.scm`、`*steel*` など）
//! - 名前の元: 動いている Engine の大域の名前とマクロ、Steel の構文、バッファに書いた定義、ポイントを含む
//!   いちばん外側の式の中の記号（引数や `let` の変数）
//! - 説明の元: syake の関数は「Scheme の関数一覧」（docs/extend/functions.adoc。実行ファイルに入れてある）、
//!   Steel の関数は Steel に入っている説明、自分の関数は定義の上に書いたコメント。どれも無ければ、引数の数だけ
//! - 小窓と 1 行の説明は、LSP のもの（[`super::capf`]、[`super::hover`]）をそのまま使う

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Arc, LazyLock};

use regex::Regex;
use steel::SteelVal;
use steel::steel_vm::builtin::{Arity, get_function_name};
use steel::steel_vm::engine::Engine;

use super::Editor;

/// 「Scheme の関数一覧」
const FUNCTIONS: &str = include_str!("../../../../docs/extend/functions.adoc");

/// 定義を探すファイルの大きさの上限
const SOURCE_LIMIT: usize = 1 << 20;

/// 名前の種類（LSP の CompletionItemKind の番号。小窓の右に出す短い名前が決まる）
pub(super) const FUNCTION: u8 = 3;
pub(super) const VARIABLE: u8 = 6;
const KEYWORD: u8 = 14;
const STRUCT: u8 = 22;

/// Steel の構文（大域の名前にも、マクロの一覧にも無いもの）と、その形
const SYNTAX: &[&str] = &[
    "(and expr ...)",
    "(begin expr ...)",
    "(case key [(datum ...) expr ...] ... [else expr ...])",
    "(cond [test expr ...] ... [else expr ...])",
    "(define name expr)",
    "(define (name arg ...) expr ...)",
    "(define-syntax name (syntax-rules (literal ...) [pattern template] ...))",
    "(do ([var init step] ...) (test expr ...) body ...)",
    "(if test then else)",
    "(lambda (arg ...) expr ...)",
    "(let ([var expr] ...) body ...)",
    "(let name ([var expr] ...) body ...)",
    "(let* ([var expr] ...) body ...)",
    "(letrec ([var expr] ...) body ...)",
    "(or expr ...)",
    "(provide name ...)",
    "(quasiquote expr)",
    "(quote expr)",
    "(require module ...)",
    "(set! name expr)",
    "(struct name (field ...))",
    "(syntax-rules (literal ...) [pattern template] ...)",
    "(unless test expr ...)",
    "(unquote expr)",
    "(when test expr ...)",
    "(while test expr ...)",
    "(with-handler handler expr ...)",
];

/// 名前 1 つ
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Entry {
    /// 呼ぶときの形（`(insert! 文字列)`）。分からなければ空
    pub sigs: Vec<String>,
    /// 説明（markdown）
    pub doc: String,
    pub kind: u8,
    /// どこのものか（小窓の右に出す）
    pub from: &'static str,
}

impl Entry {
    /// 引数だけ（小窓で、名前の後ろに薄く出す）
    pub fn args(&self, name: &str) -> String {
        let s = self.sigs.first().and_then(|s| s.strip_prefix('(')?.strip_prefix(name)?.strip_suffix(')'));
        s.unwrap_or("").to_string()
    }

    /// 小窓に出す説明（LSP の hover と同じ形の markdown）
    pub fn markdown(&self) -> Option<String> {
        match (self.sigs.is_empty(), self.doc.is_empty()) {
            (true, true) => None,
            (true, false) => Some(self.doc.clone()),
            (false, _) => Some(format!("```scheme\n{}\n```\n\n{}", self.sigs.join("\n"), self.doc)),
        }
    }
}

/// Engine の状態（拡張の世代、大域の名前とマクロの数）。変わったら作り直す
type Key = (u64, usize, usize);

/// 名前の一覧
#[derive(Default)]
pub(super) struct Catalog {
    key: Option<Key>,
    pub entries: BTreeMap<String, Entry>,
}

/// Scheme の記号に使う文字
pub(super) fn is_symbol(c: char) -> bool {
    c.is_alphanumeric() || "-_+*/<>=!?.:$%&~^".contains(c)
}

/// AsciiDoc の文を、説明の小窓の markdown にする
fn adoc_to_md(s: &str) -> String {
    static RES: LazyLock<Vec<(Regex, &str)>> = LazyLock::new(|| {
        [
            (r"`\+([^`]*?)\+`", "`$1`"),
            (r"link:[^\s\[\]]+\[([^\]]*)\]", "$1"),
            (r"<<[^<>,]+,([^<>]*)>>", "$1"),
            (r"(?m) \+$", ""),
            (r"\\\|", "|"),
        ]
        .into_iter()
        .map(|(re, to)| (Regex::new(re).expect("正しい"), to))
        .collect()
    });
    RES.iter().fold(s.to_string(), |s, (re, to)| re.replace_all(&s, *to).into_owned())
}

/// 呼ぶときの形の、先頭の名前
fn name_in(sig: &str) -> &str {
    let s = sig.trim_start_matches('(');
    s.split(|c: char| c.is_whitespace() || c == ')').next().unwrap_or("")
}

/// syake の関数（関数一覧の表から。1 行目に形だけがあるものが関数で、同じ行に説明があるものは、モードの項目など）
static SYAKE: LazyLock<BTreeMap<String, Entry>> = LazyLock::new(|| {
    let mut out: BTreeMap<String, Entry> = BTreeMap::new();
    let mut lines = FUNCTIONS.lines().peekable();
    let sig = |l: &str| {
        let s = l.trim_start_matches('|').trim_end_matches(" +").strip_prefix("`+(")?.strip_suffix("+`")?;
        Some(format!("({s}"))
    };
    while let Some(l) = lines.next() {
        if !l.starts_with("|`+(") {
            continue;
        }
        let Some(first) = sig(l) else { continue };
        let mut sigs = vec![first];
        while let Some(s) = lines.peek().filter(|l| !l.starts_with('|')).and_then(|l| sig(l)) {
            sigs.push(s);
            lines.next();
        }
        let mut doc = Vec::new();
        while let Some(l) = lines.next_if(|l| !l.is_empty() && *l != "|===") {
            doc.push(l.strip_prefix('|').filter(|_| doc.is_empty()).unwrap_or(l));
        }
        let doc = adoc_to_md(&doc.join("\n"));
        for s in &sigs {
            let name = name_in(s).to_string();
            let e = out.entry(name.clone()).or_default();
            (e.doc, e.kind, e.from) = (doc.clone(), FUNCTION, "syake");
            // 1 つの説明にまとめて書いてあるものは、その名前の形だけを出す
            e.sigs.push(s.clone());
        }
    }
    out
});

/// Steel に入っている説明を、形と説明に分ける（形は `(map func . lsts) -> list?` のような行）
fn steel_doc(name: &str, text: &str) -> (Vec<String>, String) {
    let (mut sigs, mut doc, mut code) = (Vec::new(), Vec::new(), false);
    for l in text.lines() {
        code ^= l.trim_start().starts_with("```");
        let t = l.trim();
        if !code && t.starts_with('(') && name_in(t) == name {
            sigs.push(t.split(" -> ").next().unwrap_or(t).trim_end().to_string());
        } else {
            // 箇条書きの `*` は、強調の印と読まれないように
            doc.push(l.strip_prefix("* ").map_or(l.to_string(), |r| format!("- {r}")));
        }
    }
    (sigs, doc.join("\n").trim().to_string())
}

/// 引数の数から作った形（名前が分からないので `_`）
fn arity_sig(name: &str, v: &SteelVal) -> Option<String> {
    let (n, more) = match v {
        SteelVal::Closure(c) if c.is_multi_arity() => (c.arity().saturating_sub(1), " ..."),
        SteelVal::Closure(c) => (c.arity(), ""),
        SteelVal::BoxedFunction(f) => (f.get_arity()? as usize, ""),
        SteelVal::FuncV(f) => match get_function_name(*f)?.arity {
            Arity::Exact(n) => (n, ""),
            Arity::AtLeast(n) | Arity::Range(n, _) => (n, " ..."),
            Arity::AtMost(_) => (0, " ..."),
        },
        _ => return None,
    };
    Some(format!("({name}{}{more})", " _".repeat(n)))
}

/// `text` の `open`（開き括弧）から、対になる閉じ括弧までの範囲
fn group(text: &str, open: usize) -> Option<&str> {
    let mut depth = 0usize;
    for (i, c) in text[open..].char_indices().take(2000) {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(&text[open..open + i + 1]);
                }
            }
            _ => {}
        }
    }
    None
}

/// 空白と改行を 1 つの空白にまとめる
fn squeeze(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// ソースに書いてある定義（`define`、`define-syntax`、`struct`）。説明は、すぐ上のコメント
pub(super) fn definitions(text: &str) -> Vec<(String, Entry)> {
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r#"(?m)^([ \t]*)\((define-syntax|define|struct)[ \t]+(\(*)([^\s()\[\]"'`,;]+)[ \t]*(\(lambda[ \t]*\(|\()?"#,
        )
        .expect("正しい")
    });
    let mut out = Vec::new();
    for c in RE.captures_iter(text) {
        let (word, name) = (&c[2], &c[4]);
        let at = c.get(0).expect("ある");
        let next = c.get(5).map(|m| (m.as_str().len(), m.end() - 1));
        let args = |open: usize| group(text, open).map(squeeze);
        let (kind, sig) = match word {
            "define-syntax" => (KEYWORD, None),
            "struct" => {
                let fields = next.and_then(|(_, o)| args(o)).unwrap_or_default();
                (STRUCT, Some(fields.trim_matches(['(', ')']).to_string()))
            }
            // (define (name arg …) …)
            _ if !c[3].is_empty() => (FUNCTION, None),
            // (define name (lambda (arg …) …))
            _ if next.is_some_and(|(n, _)| n > 1) => {
                let a = next.and_then(|(_, o)| args(o)).unwrap_or_default();
                let a = a.strip_prefix('(').and_then(|a| a.strip_suffix(')')).unwrap_or("").to_string();
                (FUNCTION, Some(a))
            }
            _ => (VARIABLE, None),
        };
        let sigs = match (kind, sig) {
            (_, Some(a)) if a.is_empty() => vec![format!("({name})")],
            (_, Some(a)) => vec![format!("({name} {a})")],
            (FUNCTION, None) => {
                let o = c.get(3).expect("ある");
                args(o.end() - 1).into_iter().collect()
            }
            _ => Vec::new(),
        };
        // すぐ上の、続いているコメント
        let mut doc: Vec<&str> = Vec::new();
        for l in text[..at.start()].lines().rev() {
            let Some(t) = l.trim_start().strip_prefix(';') else { break };
            let t = t.trim_start_matches(';').trim();
            if !t.starts_with("@doc") && !t.starts_with("###") && !(t.len() > 3 && t.chars().all(|c| c == '-')) {
                doc.push(t);
            }
        }
        doc.reverse();
        let doc = doc.join("\n").trim().to_string();
        let entry = |kind, sigs, doc: &str| Entry { sigs, doc: doc.to_string(), kind, from: "" };
        if word == "struct" {
            let sig = sigs.first().cloned().unwrap_or_default();
            for f in sig.trim_matches(['(', ')']).split(' ').skip(1).filter(|f| !f.starts_with('#')) {
                out.push((format!("{name}-{f}"), entry(FUNCTION, vec![format!("({name}-{f} {name})")], "")));
            }
            out.push((format!("{name}?"), entry(FUNCTION, vec![format!("({name}? value)")], "")));
        }
        out.push((name.to_string(), entry(kind, sigs, &doc)));
    }
    out
}

/// 内側で使うだけの名前（マクロが展開する先など）は出さない
fn internal(name: &str) -> bool {
    name.starts_with(['#', '%'])
        || name.contains("__")
        || name.starts_with("mangler")
        || ["minibuffer-option", "grep-options"].contains(&name)
        || name.strip_suffix('*').is_some_and(|n| {
            SYAKE.contains_key(n) || ["mode-clause", "toggle-minor-mode"].contains(&n) && !SYAKE.contains_key(name)
        })
}

impl Catalog {
    fn build(key: Option<Key>, engine: Option<&Engine>, sources: &[String]) -> Self {
        let mut entries = SYAKE.clone();
        let mut add = |name: String, e: Entry| {
            entries.entry(name).or_insert(e);
        };
        for s in SYNTAX {
            let name = name_in(s);
            let sigs = SYNTAX.iter().filter(|s| name_in(s) == name).map(|s| s.to_string()).collect();
            add(name.to_string(), Entry { sigs, kind: KEYWORD, from: "steel", ..Entry::default() });
        }
        if let Some(e) = engine {
            // 自分のファイルの定義（形とコメント）
            let mut own: BTreeMap<String, Entry> = sources.iter().flat_map(|s| definitions(s)).collect();
            for name in e.readable_globals(0).into_iter().map(|n| n.resolve().to_string()) {
                if internal(&name) {
                    continue;
                }
                if let Some(d) = own.remove(&name) {
                    add(name, d);
                    continue;
                }
                let value = e.extract_value(&name).ok();
                let sig = value.as_ref().and_then(|v| arity_sig(&name, v));
                let builtin = |v: &SteelVal| {
                    matches!(v, SteelVal::BuiltIn(_) | SteelVal::MutFunc(_)) || super::ext::is_function(v)
                };
                let function = sig.is_some() || value.as_ref().is_some_and(builtin);
                let (sigs, doc) = e.get_doc_for_identifier(&name).map(|d| steel_doc(&name, &d)).unwrap_or_default();
                let entry = Entry {
                    sigs: if sigs.is_empty() { sig.into_iter().collect() } else { sigs },
                    doc,
                    kind: if function { FUNCTION } else { VARIABLE },
                    from: "steel",
                };
                add(name, entry);
            }
            for name in e.in_scope_macros().keys().map(|n| n.resolve().to_string()) {
                if !internal(&name) {
                    let from = if own.contains_key(&name) { "" } else { "steel" };
                    add(name.clone(), Entry { kind: KEYWORD, from, ..own.remove(&name).unwrap_or_default() });
                }
            }
        }
        Self { key, entries }
    }
}

impl Editor {
    /// Scheme の名前の補完と説明を、エディタの中で作るバッファか（言語サーバーにつないでいれば、そちらに任せる）
    pub(super) fn steel_names_on(&self, b: u32) -> bool {
        self.bufs.get(&b).is_some_and(|e| e.lsp.is_none() && e.lang.is_some_and(|l| l.name == "scheme"))
    }

    /// 補完などの単語の文字（Scheme では、記号の文字）
    pub(super) fn word_char(&self, b: u32) -> fn(char) -> bool {
        match self.bufs.get(&b).and_then(|e| e.lang) {
            Some(l) if l.name == "scheme" => is_symbol,
            _ => super::capf::is_word,
        }
    }

    /// 名前の一覧。Engine が変わっていれば作り直す（Steel を動かしている間は、前に作ったもの）
    pub(super) fn steel_catalog(&mut self) -> Arc<Catalog> {
        let key = self.ext.steel_engine().map(|(era, e)| (era, e.globals().len(), e.in_scope_macros().len()));
        if let Some(c) = self.ext.names.as_ref().filter(|c| key.is_none() || c.key == key) {
            return c.clone();
        }
        let Some((_, engine)) = self.ext.steel_engine() else {
            return Arc::new(Catalog::build(None, None, &[]));
        };
        // init.scm と、そこから読んだファイル
        let mut files: BTreeSet<PathBuf> = self.ext.init_paths().into_iter().collect();
        files.extend(engine.modules().keys().filter(|p| p.is_absolute()).cloned());
        let small = |p: &PathBuf| std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.len() <= SOURCE_LIMIT as u64);
        let sources: Vec<String> =
            files.iter().filter(|p| small(p)).filter_map(|p| std::fs::read_to_string(p).ok()).collect();
        let c = Arc::new(Catalog::build(key, Some(engine), &sources));
        self.ext.names = Some(c.clone());
        c
    }

    /// ポイントの前後の記号の範囲（無ければ None）
    fn steel_symbol(&self, id: u32) -> Option<std::ops::Range<usize>> {
        let p = self.point(id);
        let buf = self.buf(id);
        let s = buf.chars_before(p).take_while(|(_, c)| is_symbol(*c)).last().map_or(p, |(o, _)| o);
        let e = buf.chars_from(p).take_while(|(_, c)| is_symbol(*c)).last().map_or(p, |(o, c)| o + c.len_utf8());
        (s < e).then_some(s..e)
    }

    /// バッファに書いてある定義（大きすぎるバッファでは見ない）
    fn steel_definitions(&self, id: u32) -> Vec<(String, Entry)> {
        let buf = self.buf(id);
        if buf.len_bytes() > SOURCE_LIMIT { Vec::new() } else { definitions(&buf.slice(0..buf.len_bytes())) }
    }

    /// ポイントの所の補完の候補（名前、種類や形、並べる順）。文字列とコメントの中では出さない。`auto` なら、
    /// 定義する名前を打っている所（`(define na|`）でも出さない（新しい名前なので）
    pub(super) fn steel_completions(&mut self, id: u32, auto: bool) -> Vec<(String, Entry, String)> {
        static NAMING: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"\((?:define(?:-[a-z-]+)?|struct)\s+\(*$").expect("正しい"));
        let p = self.point(id);
        let word = self.steel_symbol(id);
        let start = word.as_ref().map_or(p, |w| w.start);
        let line = self.buf(id).line_start(self.buf(id).line_of(p));
        if self.in_string_or_comment(id, p) || auto && NAMING.is_match(&self.buf(id).slice(line..start)) {
            return Vec::new();
        }
        let catalog = self.steel_catalog();
        let mut all: BTreeMap<String, (u8, Entry)> = BTreeMap::new();
        for (n, e) in self.steel_definitions(id) {
            all.insert(n, (0, e));
        }
        let known = |n: &str| all.contains_key(n) || catalog.entries.contains_key(n);
        let local: Vec<String> =
            self.form_symbols(id, p, word.as_ref()).into_iter().filter(|n| !known(n) && n != "...").collect();
        for n in local {
            all.insert(n, (0, Entry { kind: VARIABLE, ..Entry::default() }));
        }
        for (n, e) in &catalog.entries {
            // syake と自分のもの、説明のあるもの、ほかの順
            let rank = if e.from != "steel" { 1 } else { 2 + u8::from(e.doc.is_empty() && e.kind != KEYWORD) };
            all.entry(n.clone()).or_insert_with(|| (rank, e.clone()));
        }
        all.into_iter().map(|(n, (rank, e))| (n.clone(), e, format!("{rank}{n}"))).collect()
    }

    /// 名前の説明（markdown）。いまのバッファの定義が先
    pub(super) fn steel_doc_of(&mut self, id: u32, name: &str) -> Option<String> {
        let own = self.steel_definitions(id).into_iter().rev().find(|(n, _)| n == name);
        if let Some(md) = own.and_then(|(_, e)| e.markdown()) {
            return Some(md);
        }
        self.steel_catalog().entries.get(name)?.markdown()
    }

    /// ポイントの所の説明: 記号の説明。無ければ、囲んでいる式で呼んでいるものの説明
    pub(super) fn steel_doc_at_point(&mut self, id: u32) -> Option<String> {
        let p = self.point(id);
        let at = self.steel_symbol(id).filter(|_| !self.in_string_or_comment(id, p));
        let name = at.map(|r| self.buf(id).slice(r));
        if let Some(md) = name.and_then(|n| self.steel_doc_of(id, &n)) {
            return Some(md);
        }
        let head = self.form_head(id, p)?;
        self.steel_doc_of(id, &head)
    }

    /// ポイントの所の記号か、囲んでいる式で呼んでいるもののうち、説明のある名前（C-h f の既定）
    pub(super) fn steel_name_at_point(&self, id: u32) -> Option<String> {
        let names = &self.ext.names.as_ref()?.entries;
        let at = self.steel_symbol(id).map(|r| self.buf(id).slice(r));
        at.into_iter().chain(self.form_head(id, self.point(id))).find(|n| names.contains_key(n))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 関数一覧から説明を作る() {
        let doc = &SYAKE["define-command!"];
        assert_eq!(doc.args("define-command!"), " 名前 説明 f");
        assert!(doc.doc.starts_with("`M-x` から呼べるコマンドを作ります。"), "{}", doc.doc);
        assert!(SYAKE.len() > 300, "{}", SYAKE.len());
        assert!(!SYAKE.contains_key("doc"), "モードの項目は関数ではない");
        for (n, e) in SYAKE.iter() {
            assert!(!e.doc.is_empty() && !e.sigs.is_empty(), "{n}");
            assert!(e.sigs.iter().all(|s| name_in(s) == n && s.ends_with(')')), "{n}: {:?}", e.sigs);
            for bad in ["+`", "link:", "<<", "\n|", " +\n"] {
                assert!(!e.doc.contains(bad), "{n}: {bad:?}: {}", e.doc);
            }
        }
    }

    #[test]
    fn ソースの定義を読む() {
        let src = concat!(
            ";; ほかの話\n\n;;;###autoload\n;; 2 倍に\n;; する\n(define (twice x [n 2]\n  . rest) (* x n))\n",
            "(define size 3)\n(define add\n  1)\n(define sub (lambda (a b) a))\n(define ((curry a) b) a)\n",
            "(define-syntax my-when (syntax-rules () [(_ a) a]))\n;; 点\n(struct Pos (x y) #:transparent)\n",
            "  (define inner '(1 2))\n; (define no 1)\n",
        );
        let d: BTreeMap<_, _> = definitions(src).into_iter().collect();
        let sig = |n: &str| d[n].sigs.join("|");
        assert_eq!((sig("twice").as_str(), d["twice"].doc.as_str()), ("(twice x [n 2] . rest)", "2 倍に\nする"));
        assert_eq!((d["size"].kind, sig("size").as_str(), d["add"].kind), (VARIABLE, "", VARIABLE));
        assert_eq!(sig("sub"), "(sub a b)");
        assert_eq!(d["my-when"].kind, KEYWORD);
        assert_eq!(
            (sig("Pos").as_str(), sig("Pos-y").as_str(), sig("Pos?").as_str()),
            ("(Pos x y)", "(Pos-y Pos)", "(Pos? value)")
        );
        assert_eq!(d["Pos"].doc, "点");
        assert_eq!(d["inner"].kind, VARIABLE);
        assert!(!d.contains_key("no"));
    }

    #[test]
    fn steel_の説明を分ける() {
        let (s, d) =
            steel_doc("f", "説明。\n\n(f a b) -> int?\n\n* a : int?\n# Examples\n```scheme\n(f 1 2) ;; => 3\n```");
        assert_eq!(s, ["(f a b)"]);
        assert_eq!(d, "説明。\n\n\n- a : int?\n# Examples\n```scheme\n(f 1 2) ;; => 3\n```");
    }
}
