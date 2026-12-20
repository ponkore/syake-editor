//! 構文のハイライト（tree-sitter。docs/concept-r4.md §7-1）。
//!
//! - 文法は動的ライブラリ（`grammars/` の下。取り決めは syake-grammar）で、実行時に読み込む。読み込みと
//!   ハイライトの問い合わせのコンパイル（Rust で 20〜30 ms）は、言語ごとに 1 度だけ、裏のスレッドで行う
//! - ファイルを開いたときの全体の解析も、裏のスレッドで行う（本文はハイライトを待たずに先に描画する）。
//!   その間の編集は、行と桁つきの編集としてバッファに溜めておき、解析が済んだら構文木に当ててから、差分の再解析をする
//! - 編集の後は、描画の前には構文木の位置をずらすだけ（[`Highlighter::shift`]）にして、画面に見えている範囲だけを
//!   問い合わせる。差分の再解析（[`Highlighter::sync`]。編集スレッドで。続けて打てば 0.5 ms 前後だが、キーの間が
//!   空くと CPU が遅い状態から始まるので数 ms かかる）は、描画を送った後に行う。ファイル全体の解析や問い合わせは、
//!   キー入力のたびにはしない
//! - ハイライトの名前（`@keyword` など）は、いくつかの色の番号（[`face`]）にまとめる。同じノードに
//!   いくつも名前が付いたら、問い合わせの中で先に書いた方を採る（色を付けない名前は数えない）。
//!   入れ子になったら内側の色が勝つ

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, mpsc};

use syake_buffer::{Buffer, PointEdit, Snapshot};
use syake_grammar::{AbiFn, HighlightsFn, LanguageFn};
use syake_protocol::msg::face;
use tree_sitter::{InputEdit, Language, Node, Parser, Point, Query, QueryCursor, StreamingIterator, Tree};

/// 言語（major mode の代わり。major mode を宣言的に定義できるようにするのは §5-9）
#[derive(Debug, PartialEq, Eq)]
pub struct Lang {
    /// 言語の名前。LSP の languageId にも使う（`typescriptreact` など）
    pub name: &'static str,
    /// モードラインに出す名前
    pub label: &'static str,
    /// 文法のライブラリの名前（`syake_grammar_<grammar>`）。JSX は JavaScript の文法を使う
    pub grammar: &'static str,
    /// LSP のサーバーの単位（設定の `lsp.<server>.command`）。JavaScript と TypeScript は 1 つのサーバーを共有する
    pub server: &'static str,
    /// 拡張子（小文字）
    exts: &'static [&'static str],
    /// ファイル名
    files: &'static [&'static str],
}

/// 文法を同梱している言語（`grammars/` の下と同じ）
pub static LANGS: &[Lang] = &[
    lang("rust", "Rust", "rust", "rust", &["rs"], &[]),
    lang("toml", "TOML", "toml", "toml", &["toml"], &["Cargo.lock"]),
    lang("json", "JSON", "json", "json", &["json"], &[]),
    lang("python", "Python", "python", "python", &["py", "pyi", "pyw"], &[]),
    lang("javascript", "JavaScript", "javascript", "typescript", &["js", "mjs", "cjs"], &[]),
    lang("javascriptreact", "JSX", "javascript", "typescript", &["jsx"], &[]),
    lang("typescript", "TypeScript", "typescript", "typescript", &["ts", "mts", "cts"], &[]),
    lang("typescriptreact", "TSX", "tsx", "typescript", &["tsx"], &[]),
    // Steel の init.scm と同梱の拡張（runtime/scheme/）も Scheme。R6RS と R7RS のライブラリ（.sls、.sld）も
    lang("scheme", "Scheme", "scheme", "scheme", &["scm", "ss", "sls", "sld", "sps"], &[]),
    lang("emacs-lisp", "Emacs-Lisp", "elisp", "elisp", &["el"], &[".emacs", "_emacs"]),
];

const fn lang(
    name: &'static str,
    label: &'static str,
    grammar: &'static str,
    server: &'static str,
    exts: &'static [&'static str],
    files: &'static [&'static str],
) -> Lang {
    Lang { name, label, grammar, server, exts, files }
}

/// ファイル名から言語を決める
pub fn detect(path: &Path) -> Option<&'static Lang> {
    let name = path.file_name()?.to_str()?;
    let ext = path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase);
    LANGS.iter().find(|l| l.files.contains(&name) || ext.as_deref().is_some_and(|e| l.exts.contains(&e)))
}

/// ハイライトの名前を色の番号にまとめる。色を付けない名前（variable、property、operator、punctuation など）は NONE
pub fn face_of(name: &str) -> u8 {
    let mut parts = name.split('.');
    let head = parts.next().unwrap_or("");
    let sub: Vec<&str> = parts.collect();
    match (head, sub.as_slice()) {
        ("comment", _) => face::COMMENT,
        ("string", ["special", "key", ..]) => face::TYPE,
        ("string", ["special", ..]) => face::CONSTANT,
        ("string" | "character", _) => face::STRING,
        ("keyword" | "conditional" | "repeat" | "include" | "exception", _) => face::KEYWORD,
        ("variable", ["builtin", ..]) => face::KEYWORD,
        ("function" | "method", ["macro", ..]) => face::ATTRIBUTE,
        ("function" | "method", _) => face::FUNCTION,
        ("type" | "constructor" | "module" | "namespace", _) => face::TYPE,
        ("constant" | "number" | "boolean" | "float" | "escape", _) => face::CONSTANT,
        ("attribute" | "label", _) => face::ATTRIBUTE,
        // JSX のタグの名前（コンポーネントは型のようなもの）
        ("tag", _) => face::TYPE,
        _ => face::NONE,
    }
}

/// 読み込んだ文法と、コンパイルしたハイライトの問い合わせ
pub struct Grammar {
    language: Language,
    query: Query,
    /// 問い合わせの capture の番号 → 色の番号
    faces: Vec<u8>,
}

impl Grammar {
    /// 文法のライブラリが書き出した関数から作る（問い合わせのコンパイルに数十 ms かかる）。
    ///
    /// # Safety
    /// 関数は syake-grammar の取り決めのとおりのものであること
    pub unsafe fn from_exports(abi: AbiFn, lang: LanguageFn, highlights: HighlightsFn) -> Result<Self, String> {
        // SAFETY: 取り決めのとおりの関数（引数は無い）
        let v = unsafe { abi() };
        if v != syake_grammar::ABI {
            return Err(format!("取り決めの版が違う（ライブラリは {v}、syake は {}）", syake_grammar::ABI));
        }
        // SAFETY: tree-sitter の CLI が作った言語の関数
        let language = Language::new(unsafe { tree_sitter_language::LanguageFn::from_raw(lang) });
        let abi_range = tree_sitter::MIN_COMPATIBLE_LANGUAGE_VERSION..=tree_sitter::LANGUAGE_VERSION;
        if !abi_range.contains(&language.abi_version()) {
            return Err(format!(
                "tree-sitter の版と合わない（文法は ABI {}、読めるのは {}〜{}）",
                language.abi_version(),
                abi_range.start(),
                abi_range.end()
            ));
        }
        let mut len = 0usize;
        // SAFETY: 書き込める len を渡す。返る文字列はライブラリの中にあり、ライブラリは閉じない
        let src = unsafe { std::slice::from_raw_parts(highlights(&mut len), len) };
        let src = std::str::from_utf8(src).map_err(|e| format!("ハイライトの問い合わせが UTF-8 ではない: {e}"))?;
        let query = Query::new(&language, src).map_err(|e| format!("ハイライトの問い合わせのエラー: {e}"))?;
        let faces = query.capture_names().iter().map(|n| face_of(n)).collect();
        Ok(Self { language, query, faces })
    }

    /// 文法のライブラリを `dirs` から探して読み込む
    pub fn load(name: &str, dirs: &[PathBuf]) -> Result<Self, String> {
        let file = libloading::library_filename(format!("syake_grammar_{name}"));
        let Some(path) = dirs.iter().map(|d| d.join(&file)).find(|p| p.is_file()) else {
            let dirs: Vec<String> = dirs.iter().map(|d| d.display().to_string()).collect();
            return Err(format!("{} が無い（探した場所: {}）", file.to_string_lossy(), dirs.join("、")));
        };
        let err = |e: libloading::Error| format!("{}: {e}", path.display());
        // SAFETY: 文法のライブラリは実行ファイルと一緒に置いたもの（読み込むと、その初期化のコードが動く）。
        // 関数の型は取り決めのとおり
        unsafe {
            let lib = libloading::Library::new(&path).map_err(err)?;
            let abi = *lib.get::<AbiFn>(syake_grammar::SYM_ABI).map_err(err)?;
            let lang = *lib.get::<LanguageFn>(syake_grammar::SYM_LANGUAGE).map_err(err)?;
            let highlights = *lib.get::<HighlightsFn>(syake_grammar::SYM_HIGHLIGHTS).map_err(err)?;
            let g = Self::from_exports(abi, lang, highlights).map_err(|e| format!("{}: {e}", path.display()))?;
            // 言語の表と問い合わせの文字列はライブラリの中にあり、構文木が使い続けるので、ライブラリは閉じない
            std::mem::forget(lib);
            Ok(g)
        }
    }

    /// 全体を解析する
    fn parse(&self, parser: &mut Parser, snap: &Snapshot) -> Result<Tree, String> {
        parser.set_language(&self.language).map_err(|e| e.to_string())?;
        parser.parse_with_options(&mut |b, _| snap.chunk_at(b), None, None).ok_or_else(|| "解析できない".into())
    }

    /// 範囲 `range` の、バイトごとの色の番号
    fn highlight(&self, tree: &Tree, buf: &Buffer, range: Range<usize>) -> Vec<u8> {
        let mut cursor = QueryCursor::new();
        cursor.set_byte_range(range.clone());
        // #match? などの述語が、ノードの文字列を求める
        let text = |n: Node| std::iter::once(buf.slice(n.byte_range()).into_bytes());
        let mut caps = cursor.captures(&self.query, tree.root_node(), text);
        // (先頭, 末尾, パターンの番号, 色)
        let mut items: Vec<(usize, usize, usize, u8)> = Vec::new();
        while let Some((m, i)) = caps.next() {
            let c = m.captures()[*i];
            let f = self.faces[c.index as usize];
            if f != face::NONE {
                items.push((c.node.start_byte(), c.node.end_byte(), m.pattern_index, f));
            }
        }
        // 外側から内側へ塗る（内側の色が勝つ）。同じ範囲なら、問い合わせの中で先に書いた方だけを使う
        items.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)).then(a.2.cmp(&b.2)));
        let mut faces = vec![face::NONE; range.len()];
        let mut last = None;
        for (s, e, _, f) in items {
            if last == Some((s, e)) {
                continue;
            }
            last = Some((s, e));
            let (s, e) = (s.clamp(range.start, range.end) - range.start, e.clamp(range.start, range.end) - range.start);
            faces[s..e].fill(f);
        }
        faces
    }
}

/// 読み込んだ文法（言語ごとに 1 度だけ読み込む。読めなかったことも覚えておく）
type Cell = Arc<OnceLock<Result<Arc<Grammar>, String>>>;

/// 裏のスレッドでの解析の結果
pub struct Parsed {
    pub buf: u32,
    round: u64,
    result: Result<(Arc<Grammar>, Tree), String>,
}

/// バッファの構文の状態
pub struct Syntax {
    pub lang: &'static Lang,
    /// 解析を始めるたびに変える（古い解析の結果を捨てるため）
    round: u64,
    state: State,
}

enum State {
    /// 裏で文法を読み込み、全体を解析している
    Loading,
    Ready {
        grammar: Arc<Grammar>,
        tree: Tree,
        /// 編集を当てて位置をずらしただけで、まだ再解析していない
        stale: bool,
    },
    Failed,
}

/// 構文のハイライトの全体（編集スレッドが持つ）
pub struct Highlighter {
    /// 文法のライブラリを探す場所
    dirs: Vec<PathBuf>,
    grammars: HashMap<&'static str, Cell>,
    /// 差分の再解析に使う（編集スレッドで）
    parser: Parser,
    round: u64,
    tx: mpsc::Sender<Parsed>,
    rx: mpsc::Receiver<Parsed>,
    /// 裏で動いている解析の数
    jobs: usize,
    /// 裏の解析が済んだら、編集スレッドを起こす
    wake: Option<Arc<dyn Fn() + Send + Sync>>,
    /// 文法を読み込めなかったことを知らせた言語
    reported: HashSet<&'static str>,
}

impl Highlighter {
    /// 文法のライブラリを `dirs` から探す
    pub fn new(dirs: Vec<PathBuf>) -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            dirs,
            grammars: HashMap::new(),
            parser: Parser::new(),
            round: 0,
            tx,
            rx,
            jobs: 0,
            wake: None,
            reported: HashSet::new(),
        }
    }

    /// 文法のライブラリの置き場所: 実行ファイルと同じフォルダ（`cargo build` でそこにできる。配布するときも同梱する）
    pub fn default_dirs() -> Vec<PathBuf> {
        std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)).into_iter().collect()
    }

    pub fn set_wake(&mut self, wake: Arc<dyn Fn() + Send + Sync>) {
        self.wake = Some(wake);
    }

    /// 言語の文法を使えるかもしれない（探す場所があるか、読み込んである）。テストのエディタは探す場所を持たない
    pub fn available(&self, lang: &Lang) -> bool {
        !self.dirs.is_empty() || self.grammars.contains_key(lang.grammar)
    }

    /// 文法を読み込めなかったことを、まだ知らせていなければ true（言語ごとに 1 度だけ知らせる）
    pub fn report_once(&mut self, lang: &'static Lang) -> bool {
        self.reported.insert(lang.grammar)
    }

    /// テスト用: 文法を読み込んだことにする
    #[cfg(test)]
    pub fn insert(&mut self, name: &'static str, g: Grammar) {
        let cell = OnceLock::new();
        let _ = cell.set(Ok(Arc::new(g)));
        self.grammars.insert(name, Arc::new(cell));
    }

    /// バッファの解析を裏で始める。済んだら [`Highlighter::poll`] で受け取る
    pub fn start(&mut self, lang: &'static Lang, buf_id: u32, buf: &mut Buffer) -> Syntax {
        self.round += 1;
        let round = self.round;
        // スナップショットから後の編集を溜めておき、解析が済んだら構文木に当てる
        buf.track_points(true);
        let snap = buf.snapshot();
        let cell = self.grammars.entry(lang.grammar).or_default().clone();
        let dirs = self.dirs.clone();
        let tx = self.tx.clone();
        let wake = self.wake.clone();
        self.jobs += 1;
        let job = move || {
            let g = cell.get_or_init(|| Grammar::load(lang.grammar, &dirs).map(Arc::new)).clone();
            let result = g.and_then(|g| {
                let tree = g.parse(&mut Parser::new(), &snap)?;
                Ok((g, tree))
            });
            let _ = tx.send(Parsed { buf: buf_id, round, result });
            if let Some(w) = wake {
                w();
            }
        };
        if let Err(e) = std::thread::Builder::new().name("syntax".into()).spawn(job) {
            log!("構文の解析のスレッドを作れない: {e}");
        }
        Syntax { lang, round, state: State::Loading }
    }

    /// 済んだ解析の結果（無ければ空）
    pub fn poll(&mut self) -> Vec<Parsed> {
        let out: Vec<Parsed> = self.rx.try_iter().collect();
        self.jobs -= out.len();
        out
    }

    /// テスト用: 裏の解析がすべて済むまで待つ
    #[cfg(test)]
    pub fn wait(&mut self) -> Vec<Parsed> {
        let mut out = Vec::new();
        while self.jobs > 0 {
            let p = self.rx.recv_timeout(std::time::Duration::from_secs(10)).expect("解析が終わらない");
            self.jobs -= 1;
            out.push(p);
        }
        out
    }

    /// 解析の結果を構文の状態に入れる（解析の後の編集を当てて、差分の再解析をする）。
    /// 古い解析の結果なら何もせずに Ok(false)。文法を読めなければ Err（理由）
    pub fn finish(&mut self, syn: &mut Syntax, p: Parsed, buf: &mut Buffer) -> Result<bool, String> {
        if p.round != syn.round {
            return Ok(false);
        }
        match p.result {
            Ok((grammar, tree)) => {
                syn.state = State::Ready { grammar, tree, stale: false };
                self.sync(syn, buf);
                Ok(true)
            }
            Err(e) => {
                syn.state = State::Failed;
                buf.track_points(false);
                Err(e)
            }
        }
    }

    /// 溜まった編集を構文木に当てて、位置をずらすだけ（再解析はしない。描画の前に）。
    /// キー入力から描画までを短くするため、色は古い構文木のまま（ずらした位置で）付け、
    /// 再解析は描画を送った後に `sync` で行う（§7-1）
    pub fn shift(&mut self, syn: &mut Syntax, buf: &mut Buffer) {
        let State::Ready { tree, stale, .. } = &mut syn.state else { return };
        let edits = buf.take_point_edits();
        for e in &edits {
            tree.edit(&input_edit(e));
        }
        *stale |= !edits.is_empty();
    }

    /// 溜まった編集を構文木に当てて、差分の再解析をする。再解析したら true
    pub fn sync(&mut self, syn: &mut Syntax, buf: &mut Buffer) -> bool {
        self.shift(syn, buf);
        let State::Ready { grammar, tree, stale } = &mut syn.state else { return false };
        if !*stale || self.parser.set_language(&grammar.language).is_err() {
            return false;
        }
        *stale = false;
        if let Some(t) = self.parser.parse_with_options(&mut |b, _| buf.chunk_at(b), Some(tree), None) {
            *tree = t;
        }
        true
    }

    /// 範囲 `range` の、バイトごとの色の番号（構文木がまだ無ければ None）
    pub fn highlight(&self, syn: &Syntax, buf: &Buffer, range: Range<usize>) -> Option<Vec<u8>> {
        match &syn.state {
            State::Ready { grammar, tree, .. } => Some(grammar.highlight(tree, buf, range)),
            _ => None,
        }
    }
}

impl Syntax {
    /// 構文木がある（テスト用）
    #[cfg(test)]
    pub fn is_ready(&self) -> bool {
        matches!(self.state, State::Ready { .. })
    }

    /// 構文木の S 式（テスト用。差分の再解析が全体の解析と同じになるかを確かめる）
    #[cfg(test)]
    pub fn sexp(&self) -> Option<String> {
        match &self.state {
            State::Ready { tree, .. } => Some(tree.root_node().to_sexp()),
            _ => None,
        }
    }
}

fn point(p: (usize, usize)) -> Point {
    Point { row: p.0, column: p.1 }
}

fn input_edit(e: &PointEdit) -> InputEdit {
    InputEdit {
        start_byte: e.start,
        old_end_byte: e.old_end,
        new_end_byte: e.new_end,
        start_position: point(e.start_point),
        old_end_position: point(e.old_end_point),
        new_end_position: point(e.new_end_point),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// テスト用: Rust の文法（動的ライブラリではなく、テストに直接リンクしたもの）
    pub(crate) fn rust_grammar() -> Grammar {
        // SAFETY: syake-grammar-rust が取り決めのとおりに書き出した関数
        unsafe {
            Grammar::from_exports(
                syake_grammar_rust::syake_grammar_abi,
                syake_grammar_rust::syake_grammar_language,
                syake_grammar_rust::syake_grammar_highlights,
            )
        }
        .unwrap()
    }

    fn rust_highlighter() -> Highlighter {
        let mut h = Highlighter::new(vec![]);
        h.insert("rust", rust_grammar());
        h
    }

    fn rust() -> &'static Lang {
        detect(Path::new("a.rs")).unwrap()
    }

    /// 範囲の色を、(文字列, 色) の並びにする（色の無いところは除く）
    fn spans(text: &str, faces: &[u8]) -> Vec<(String, u8)> {
        let mut out: Vec<(String, u8)> = Vec::new();
        let mut start = 0;
        for i in 1..=faces.len() {
            if i == faces.len() || faces[i] != faces[start] {
                if faces[start] != face::NONE {
                    out.push((text[start..i].to_string(), faces[start]));
                }
                start = i;
            }
        }
        out
    }

    #[test]
    fn 言語の判定() {
        let name = |p: &str| detect(Path::new(p)).map(|l| l.name);
        assert_eq!(name("src/main.rs"), Some("rust"));
        assert_eq!(name("A.RS"), Some("rust"));
        assert_eq!(name("Cargo.toml"), Some("toml"));
        assert_eq!(name("Cargo.lock"), Some("toml"));
        assert_eq!(name("x/package.json"), Some("json"));
        assert_eq!(name("t.py"), Some("python"));
        assert_eq!(name("a.js"), Some("javascript"));
        assert_eq!(name("a.MJS"), Some("javascript"));
        assert_eq!(name("a.jsx"), Some("javascriptreact"));
        assert_eq!(name("a.ts"), Some("typescript"));
        assert_eq!(name("a.d.ts"), Some("typescript"));
        assert_eq!(name("a.tsx"), Some("typescriptreact"));
        // JSX は JavaScript の文法を使い、JavaScript と TypeScript は 1 つのサーバーを共有する
        let l = detect(Path::new("a.jsx")).unwrap();
        assert_eq!((l.grammar, l.server), ("javascript", "typescript"));
        assert_eq!(name("init.scm"), Some("scheme"));
        assert_eq!(name("lib.SLD"), Some("scheme"));
        assert_eq!(name("init.el"), Some("emacs-lisp"));
        assert_eq!(name(".emacs"), Some("emacs-lisp"));
        assert_eq!(name("README.md"), None);
        assert_eq!(name("Makefile"), None);
    }

    #[test]
    fn ハイライトの名前と色() {
        assert_eq!(face_of("keyword"), face::KEYWORD);
        assert_eq!(face_of("keyword.function"), face::KEYWORD);
        assert_eq!(face_of("variable.builtin"), face::KEYWORD);
        assert_eq!(face_of("variable"), face::NONE);
        assert_eq!(face_of("variable.parameter"), face::NONE);
        assert_eq!(face_of("function.macro"), face::ATTRIBUTE);
        assert_eq!(face_of("function.method"), face::FUNCTION);
        assert_eq!(face_of("string.special.key"), face::TYPE);
        assert_eq!(face_of("string.special"), face::CONSTANT);
        assert_eq!(face_of("comment.documentation"), face::COMMENT);
        assert_eq!(face_of("punctuation.bracket"), face::NONE);
    }

    #[test]
    fn 全体を裏で解析し_画面の範囲だけ色を付ける() {
        let mut h = rust_highlighter();
        let text = "// c\nfn main() {\n    let s = \"x\";\n    println!(\"{s}\");\n}\n";
        let mut buf = Buffer::from_text(text);
        let mut syn = h.start(rust(), 1, &mut buf);
        assert!(h.highlight(&syn, &buf, 0..buf.len_bytes()).is_none(), "解析が済むまでは色が無い");
        for p in h.wait() {
            assert_eq!(h.finish(&mut syn, p, &mut buf), Ok(true));
        }
        let all = h.highlight(&syn, &buf, 0..buf.len_bytes()).unwrap();
        let got = spans(text, &all);
        for want in [
            ("// c".to_string(), face::COMMENT),
            ("fn".into(), face::KEYWORD),
            ("main".into(), face::FUNCTION),
            ("let".into(), face::KEYWORD),
            ("\"x\"".into(), face::STRING),
            ("println!".into(), face::ATTRIBUTE),
        ] {
            assert!(got.contains(&want), "{want:?} が無い: {got:?}");
        }
        // 範囲を限ると、その範囲の分だけ（2 行目）
        let r = buf.line_start(1)..buf.line_end(1);
        let part = h.highlight(&syn, &buf, r.clone()).unwrap();
        assert_eq!(part.len(), r.len());
        assert_eq!(part, all[r]);
    }

    #[test]
    fn 解析の間の編集も_差分の再解析も_全体の解析と同じ構文木になる() {
        let mut h = rust_highlighter();
        let mut buf = Buffer::from_text("fn a() {}\n");
        let mut syn = h.start(rust(), 1, &mut buf);
        // 解析が済む前の編集（2 行にまたがる置き換え、日本語を含む）
        buf.edit(3..4, "bc");
        buf.edit(buf.len_bytes()..buf.len_bytes(), "// 日本語\nstruct S;\n");
        for p in h.wait() {
            h.finish(&mut syn, p, &mut buf).unwrap();
        }
        let fresh = |buf: &mut Buffer| {
            let mut h2 = rust_highlighter();
            let mut s2 = h2.start(rust(), 2, buf);
            for p in h2.wait() {
                h2.finish(&mut s2, p, buf).unwrap();
            }
            s2.sexp().unwrap()
        };
        assert_eq!(syn.sexp(), Some(fresh(&mut buf)));
        // 構文木ができた後の編集（差分の再解析）
        let at = buf.text().find("struct").unwrap();
        buf.edit(at..at, "enum E { A }\n");
        buf.undo();
        buf.edit(0..0, "/* x\n */\n");
        h.sync(&mut syn, &mut buf);
        assert_eq!(syn.sexp(), Some(fresh(&mut buf)));
    }

    #[test]
    fn 古い解析の結果は捨てる() {
        let mut h = rust_highlighter();
        let mut buf = Buffer::from_text("fn a() {}\n");
        let old = h.start(rust(), 1, &mut buf);
        let mut new = h.start(rust(), 1, &mut buf);
        for p in h.wait() {
            let stale = p.round == old.round;
            assert_eq!(h.finish(&mut new, p, &mut buf), Ok(!stale), "古い方の結果は使わない");
        }
        assert!(new.is_ready());
    }

    /// `cargo build` で作った文法のライブラリ（target/debug など）を、テストの実行ファイルの上のフォルダから探す
    fn built_grammar_dir() -> PathBuf {
        let file = libloading::library_filename("syake_grammar_rust");
        let exe = std::env::current_exe().unwrap();
        exe.ancestors()
            .map(Path::to_path_buf)
            .find(|d| d.join(&file).is_file())
            .unwrap_or_else(|| panic!("{} が無い。先に cargo build で文法のライブラリを作る", file.to_string_lossy()))
    }

    #[test]
    #[ignore = "先に cargo build で文法のライブラリを作る（CI では作ってから --include-ignored で実行する）"]
    fn 動的ライブラリの文法を読み込んで色を付ける() {
        let mut h = Highlighter::new(vec![built_grammar_dir()]);
        let samples = [
            ("a.rs", "fn main() {}\n", "fn", face::KEYWORD),
            ("a.toml", "[a]\nb = 1 # c\n", "# c", face::COMMENT),
            ("a.json", "{\"a\": true}\n", "true", face::CONSTANT),
            ("a.py", "def f():\n    return 1\n", "return", face::KEYWORD),
            ("a.js", "const a = 1; // c\n", "// c", face::COMMENT),
            ("a.jsx", "const a = <Foo x={1} />;\n", "Foo", face::TYPE),
            ("a.ts", "let a: number = 1;\n", "number", face::TYPE),
            ("a.tsx", "interface I {}\nconst a = <div />;\n", "interface", face::KEYWORD),
            ("a.scm", "(define (sq x) \"s\") ; c\n", "sq", face::FUNCTION),
            ("a.el", "(defun f (x) (when x 1))\n", "when", face::KEYWORD),
        ];
        assert_eq!(samples.len(), LANGS.len(), "同梱するすべての言語を確かめる");
        for (file, text, word, want) in samples {
            let mut buf = Buffer::from_text(text);
            let mut syn = h.start(detect(Path::new(file)).unwrap(), 1, &mut buf);
            for p in h.wait() {
                h.finish(&mut syn, p, &mut buf).unwrap_or_else(|e| panic!("{file}: {e}"));
            }
            let faces = h.highlight(&syn, &buf, 0..buf.len_bytes()).unwrap();
            let at = text.find(word).unwrap();
            assert!(faces[at..at + word.len()].iter().all(|f| *f == want), "{file}: {word} の色 {faces:?}");
        }
    }

    #[test]
    fn 文法のライブラリが無ければ理由を返す() {
        let mut h = Highlighter::new(vec![PathBuf::from("/無い/フォルダ")]);
        let mut buf = Buffer::from_text("{}");
        let mut syn = h.start(detect(Path::new("a.json")).unwrap(), 1, &mut buf);
        let p = h.wait().pop().unwrap();
        let e = h.finish(&mut syn, p, &mut buf).unwrap_err();
        assert!(e.contains("syake_grammar_json") && e.contains("無い"), "{e}");
        assert_eq!(buf.pending_point_edits(), 0, "失敗したら編集を溜めない");
        buf.edit(0..0, " ");
        assert_eq!(buf.pending_point_edits(), 0);
    }
}
