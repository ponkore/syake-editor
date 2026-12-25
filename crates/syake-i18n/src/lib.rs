//! 画面のメッセージの言語を切り替える（docs/internals/messages.adoc）。
//!
//! - 原文は英語で、コード（Rust と Steel の拡張）に書く。訳だけを外のファイル（`messages/<言語>.toml`）に置く
//! - 訳は、組み込みのコマンドの説明なら名前（`[commands]`）で、ほかの文は原文（`[text]`）で引く。無ければ原文を出す
//! - 同梱の訳に、設定のフォルダの `messages/<言語>.toml` を重ねる（書いた項目だけを置き換える）
//! - 言語はプロセスで 1 つ。見せるときに引くので、切り替えるとすぐに変わる

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::fmt::{Display, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, RwLock};

/// 同梱の訳（日本語）
pub const JA: &str = include_str!("../../../messages/ja.toml");

/// 画面の言語
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Lang {
    /// 英語（原文）。ほかの言語の端末でもこれにする
    #[default]
    En,
    Ja,
}

impl Lang {
    /// 設定の値と、訳のファイルの名前
    pub fn code(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::Ja => "ja",
        }
    }

    /// `ja`、`ja-JP`、`ja_JP.UTF-8` などから。訳の無い言語は英語
    pub fn parse(tag: &str) -> Lang {
        let lang = tag.split(['-', '_', '.', '@']).next().unwrap_or_default();
        if lang.eq_ignore_ascii_case("ja") { Lang::Ja } else { Lang::En }
    }

    /// 設定の値から（`auto` なら、環境の言語）
    pub fn from_setting(value: &str) -> Lang {
        if value == "auto" { Lang::system() } else { Lang::parse(value) }
    }

    /// 環境の言語。環境変数（syake だけの SYAKE_LANG、POSIX の順に LC_ALL、LC_MESSAGES、LANG）、無ければ OS の設定
    pub fn system() -> Lang {
        Lang::detect(|k| std::env::var(k).ok(), sys_locale::get_locale)
    }

    fn detect(env: impl Fn(&str) -> Option<String>, os: impl Fn() -> Option<String>) -> Lang {
        let var = ["SYAKE_LANG", "LC_ALL", "LC_MESSAGES", "LANG"].iter().find_map(|k| env(k).filter(|v| !v.is_empty()));
        Lang::parse(&var.or_else(os).unwrap_or_default())
    }
}

/// 1 つの言語の訳
#[derive(Clone, Debug, Default)]
pub struct Catalog {
    pub lang: Lang,
    commands: HashMap<String, String>,
    text: HashMap<String, String>,
}

/// 設定のフォルダの訳のファイル
pub fn user_file(config_dir: &Path, lang: Lang) -> PathBuf {
    config_dir.join("messages").join(format!("{}.toml", lang.code()))
}

impl Catalog {
    /// 同梱の訳に、`user` のファイルを重ねる。`user` が読めなければ、同梱のものだけにして、その理由も返す
    pub fn load(lang: Lang, user: Option<&Path>) -> (Catalog, Option<String>) {
        let mut base = Catalog { lang, ..Default::default() };
        if lang == Lang::Ja {
            base.merge(JA).expect("同梱の訳は正しい（テストで確かめている）");
        }
        let Some(p) = user.filter(|p| p.is_file()) else { return (base, None) };
        let mut c = base.clone();
        match std::fs::read_to_string(p).map_err(|e| e.to_string()).and_then(|t| c.merge(&t)) {
            Ok(()) => (c, None),
            Err(e) => (base, Some(format!("{}: {e}", p.display()))),
        }
    }

    /// 設定のフォルダの `config.toml` の display.language と、訳のファイルから。読めない設定は無いものとみなす
    /// （誤りはバックエンドが知らせる）
    pub fn for_config(dir: &Path) -> Catalog {
        let conf = std::fs::read_to_string(dir.join("config.toml")).unwrap_or_default();
        let doc = toml_edit::Document::parse(conf).ok();
        let setting = doc.as_ref().and_then(|d| d.get("display")?.get("language")?.as_str()).unwrap_or("auto");
        let lang = Lang::from_setting(setting);
        Catalog::load(lang, Some(&user_file(dir, lang))).0
    }

    fn merge(&mut self, text: &str) -> Result<(), String> {
        let doc = toml_edit::Document::parse(text).map_err(|e| e.to_string())?;
        for (name, item) in doc.iter() {
            let table = match name {
                "commands" => &mut self.commands,
                "text" => &mut self.text,
                _ => return Err(format!("[{name}]: unknown table (use [commands] and [text])")),
            };
            let t = item.as_table_like().ok_or_else(|| format!("[{name}] must be a table"))?;
            for (k, v) in t.iter() {
                let v = v.as_str().ok_or_else(|| format!("[{name}] \"{k}\": the translation must be a string"))?;
                // 原文に無い {名前} は、埋められずにそのまま出てしまう
                if name == "text"
                    && let Some(n) = placeholders(v).difference(&placeholders(k)).next()
                {
                    return Err(format!("[text] \"{k}\": {{{n}}} is not in the original message"));
                }
                table.insert(k.to_string(), v.to_string());
            }
        }
        Ok(())
    }

    /// 訳のある、組み込みのコマンドの名前
    pub fn command_names(&self) -> impl Iterator<Item = &str> {
        self.commands.keys().map(String::as_str)
    }

    /// 訳のある原文
    pub fn sources(&self) -> impl Iterator<Item = &str> {
        self.text.keys().map(String::as_str)
    }
}

/// 使っている訳。決めるまでは [`set_loader`] のもの、それも無ければ英語
static CURRENT: RwLock<Option<Arc<Catalog>>> = RwLock::new(None);

/// 訳を決めないうちに文を出すときに、訳を読むもの
static LOADER: OnceLock<fn() -> Catalog> = OnceLock::new();

thread_local! {
    /// このスレッドだけの訳（[`set_in_thread`]、[`with`]）
    static LOCAL: RefCell<Option<Arc<Catalog>>> = const { RefCell::new(None) };
}

/// 使う訳を決める
pub fn set(c: Catalog) {
    *CURRENT.write().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(c));
}

/// 訳を決めないうちに文を出すときの、読み方を決める。クライアントはふつう文を出さないので、起動のたびには読まない
pub fn set_loader(f: fn() -> Catalog) {
    let _ = LOADER.set(f);
}

/// このスレッドだけの訳を決める（並んで動くテストが、互いの言語を変えないように）
pub fn set_in_thread(c: Catalog) {
    LOCAL.set(Some(Arc::new(c)));
}

/// `f` の間だけ、このスレッドの訳を替える
pub fn with<R>(c: Catalog, f: impl FnOnce() -> R) -> R {
    struct Restore(Option<Arc<Catalog>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            LOCAL.set(self.0.take());
        }
    }
    let _restore = Restore(LOCAL.replace(Some(Arc::new(c))));
    f()
}

fn current() -> Option<Arc<Catalog>> {
    LOCAL.with_borrow(Clone::clone).or_else(|| CURRENT.read().unwrap_or_else(|e| e.into_inner()).clone()).or_else(
        || {
            let c = Arc::new(LOADER.get()?());
            Some(CURRENT.write().unwrap_or_else(|e| e.into_inner()).get_or_insert(c).clone())
        },
    )
}

/// いまの言語
pub fn lang() -> Lang {
    current().map(|c| c.lang).unwrap_or_default()
}

/// 組み込みのコマンドの説明
pub fn command(name: &str, source: &str) -> String {
    current().and_then(|c| c.commands.get(name).cloned()).unwrap_or_else(|| source.to_string())
}

/// 文の訳（`{名前}` は埋めない）
pub fn text(source: &str) -> String {
    current().and_then(|c| c.text.get(source).cloned()).unwrap_or_else(|| source.to_string())
}

/// 文を訳し、`{名前}` を埋める。ふだんは [`tr!`] から使う（Steel の `tr` は直に呼ぶ）
pub fn format(source: &str, args: &[(&str, &dyn Display)]) -> String {
    let t = text(source);
    let mut out = String::with_capacity(t.len() + 16);
    for p in parts(&t) {
        match p {
            Part::Text(s) => out.push_str(s),
            Part::Name(n) => match args.iter().find(|(k, _)| *k == n) {
                Some((_, v)) => write!(out, "{v}").expect("String には書ける"),
                None => write!(out, "{{{n}}}").expect("String には書ける"),
            },
        }
    }
    out
}

enum Part<'a> {
    Text(&'a str),
    Name(&'a str),
}

/// 文を、そのままの所と `{名前}` に分ける。`{{` と `}}` は波括弧の文字（Rust の format! と同じ）。
/// 名前の形でないものは、そのままの文字とみなす
fn parts(s: &str) -> Vec<Part<'_>> {
    let mut out = Vec::new();
    let (mut from, mut i) = (0, 0);
    let b = s.as_bytes();
    while i < b.len() {
        match b[i] {
            c @ (b'{' | b'}') if b.get(i + 1) == Some(&c) => {
                out.push(Part::Text(&s[from..=i]));
                i += 2;
                from = i;
            }
            b'{' => match s[i + 1..].find('}').map(|n| &s[i + 1..i + 1 + n]).filter(|n| is_name(n)) {
                Some(n) => {
                    out.push(Part::Text(&s[from..i]));
                    out.push(Part::Name(n));
                    i += n.len() + 2;
                    from = i;
                }
                None => i += 1,
            },
            _ => i += 1,
        }
    }
    out.push(Part::Text(&s[from..]));
    out
}

fn is_name(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// 文の中の `{名前}`
pub fn placeholders(s: &str) -> BTreeSet<&str> {
    parts(s).into_iter().filter_map(|p| if let Part::Name(n) = p { Some(n) } else { None }).collect()
}

/// 文を訳して String にする: `tr!("Saved {path}", path)`、`tr!("{n} lines", n = v.len())`。
/// 原文の `{名前}` と渡したものが合わなければ、コンパイルできない。`{n:>3}` のような書式は使えない
#[macro_export]
macro_rules! tr {
    ($src:literal $(, $name:ident $(= $value:expr)?)* $(,)?) => {{
        // 値は、どれもこの行の外の名前で評価する（先の引数の名前が、後の式を隠さないように）
        match ($(&$crate::tr!(@value $name $(= $value)?),)*) {
            ($($name,)*) => {
                // 名前が合うかを確かめるだけ（評価しない）
                let _ = ::core::format_args!($src $(, $name = $name)*);
                $crate::format($src, &[$((::core::stringify!($name), $name as &dyn ::core::fmt::Display)),*])
            }
        }
    }};
    (@value $name:ident) => { $name };
    (@value $name:ident = $value:expr) => { $value };
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ja(text: &str) -> Catalog {
        let mut c = Catalog { lang: Lang::Ja, ..Default::default() };
        c.merge(text).unwrap();
        c
    }

    #[test]
    fn 言語の名前を読む() {
        for t in ["ja", "ja-JP", "ja_JP.UTF-8", "JA", "ja@x"] {
            assert_eq!(Lang::parse(t), Lang::Ja, "{t}");
        }
        for t in ["", "en_US.UTF-8", "C", "C.UTF-8", "POSIX", "fr_FR", "jav"] {
            assert_eq!(Lang::parse(t), Lang::En, "{t}");
        }
    }

    #[test]
    fn 環境の言語は変数の順に見て_無ければosに尋ねる() {
        let detect = |vars: &[(&str, &str)], os: Option<&str>| {
            Lang::detect(|k| vars.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string()), || os.map(str::to_string))
        };
        assert_eq!(detect(&[], None), Lang::En);
        assert_eq!(detect(&[], Some("ja-JP")), Lang::Ja);
        assert_eq!(detect(&[("LANG", "en_US.UTF-8")], Some("ja-JP")), Lang::En);
        assert_eq!(detect(&[("LANG", "en_US.UTF-8"), ("LC_ALL", "ja_JP.UTF-8")], None), Lang::Ja);
        assert_eq!(detect(&[("LANG", "ja_JP.UTF-8"), ("LC_ALL", "")], None), Lang::Ja, "空の変数は無いのと同じ");
        assert_eq!(detect(&[("LC_ALL", "ja_JP.UTF-8"), ("SYAKE_LANG", "en")], Some("ja-JP")), Lang::En);
    }

    #[test]
    fn 訳して名前を埋める() {
        let c = ja("[text]\n\"{n} lines in {file}\" = \"{file} の {n} 行\"\n\"{{x}} {n}\" = \"{{x}} が {n}\"\n");
        let (n, path) = (3, "a.rs".to_string());
        with(c, || {
            assert_eq!(tr!("{n} lines in {file}", n, file = path), "a.rs の 3 行");
            assert_eq!(tr!("{{x}} {n}", n), "{x} が 3");
            assert_eq!(tr!("No translation: {n}", n), "No translation: 3");
            assert_eq!(lang(), Lang::Ja);
        });
        with(Catalog::default(), || assert_eq!(tr!("{n} lines in {file}", n, file = path), "3 lines in a.rs"));
        // 値に {名前} があっても、もう一度は埋めない
        with(Catalog::default(), || assert_eq!(tr!("{a} {b}", a = "{b}", b = 1), "{b} 1"));
    }

    #[test]
    fn 名前の形でない波括弧はそのまま() {
        assert!(placeholders("{} { x } {1} {a b} {").is_empty());
        assert_eq!(placeholders("{a} {{b}} {c-d}").into_iter().collect::<Vec<_>>(), ["a", "c-d"]);
        assert_eq!(format("あ{ い } {n}う", &[("n", &1)]), "あ{ い } 1う");
    }

    #[test]
    fn 訳のファイルの誤りを知らせる() {
        let err = |t: &str| Catalog::default().merge(t).unwrap_err();
        assert!(err("[x]\n").contains("[x]"));
        assert!(err("[text]\na = 1\n").contains("\"a\""));
        assert!(err("[text]\n\"{n} lines\" = \"{m} 行\"\n").contains("{m}"));
        assert!(!err("[text\n").is_empty());
    }

    #[test]
    fn 設定のフォルダの訳を重ねる() {
        let dir = std::env::temp_dir().join(format!("syake-i18n-{}", std::process::id()));
        let file = user_file(&dir, Lang::Ja);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "[commands]\nundo = \"もどす\"\n").unwrap();
        let (c, err) = Catalog::load(Lang::Ja, Some(&file));
        assert_eq!(err, None);
        with(c, || {
            assert_eq!(command("undo", "Undo"), "もどす");
            assert_eq!(command("yank", "x"), Catalog::load(Lang::Ja, None).0.commands["yank"], "ほかは同梱のもの");
        });
        // 壊れていれば、同梱のものだけにして知らせる
        std::fs::write(&file, "[commands]\nundo = 1\n").unwrap();
        let (c, err) = Catalog::load(Lang::Ja, Some(&file));
        assert!(err.unwrap().contains("undo"));
        assert_ne!(c.commands["undo"], "もどす");
        // config.toml の display.language から（クライアント）
        let conf = |s: &str| std::fs::write(dir.join("config.toml"), s).unwrap();
        conf("[display]\nlanguage = \"ja\"\n");
        std::fs::write(&file, "[commands]\nundo = \"もどす\"\n").unwrap();
        assert_eq!(Catalog::for_config(&dir).commands["undo"], "もどす");
        conf("display.language = \"en\"\n");
        assert_eq!(Catalog::for_config(&dir).lang, Lang::En);
        conf("[display\n");
        assert_eq!(Catalog::for_config(&dir).lang, Lang::system(), "読めなければ auto");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn 同梱の訳の名前はすべて使っている() {
        let c = Catalog::load(Lang::Ja, None).0;
        for (k, v) in &c.text {
            assert_eq!(placeholders(k), placeholders(v), "{k}");
            assert!(!v.is_empty(), "{k}");
        }
    }
}
