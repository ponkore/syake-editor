//! 使う人が足した言語の、tree-sitter の文法を取ってきて作る（拡張の `install-grammar!`、`M-x install-language-grammar`。
//! emacs の `treesit-install-language-grammar` に当たる。docs/concept-r4.md §7-1）。
//!
//! 1 つの文法を裏のスレッドで、次の順に扱う。終わったら結果を溜めて、編集スレッドを起こす（[`crate::http::HttpJobs`] と
//! 同じ形）。
//!
//! 1. 文法のリポジトリを git で取る（最後の 1 つのコミットだけ）
//! 2. `src/parser.c` と、あれば `src/scanner.c`（`scanner.cc`）を、C のコンパイラーでライブラリにする
//! 3. 読み込んで、問い合わせ（`queries/highlights.scm`）と合うかを確かめる
//! 4. `~/.config/syake/grammars/<名前>/` に置く。使う人がフォルダの直下に書いた `highlights.scm` には触らない
//!
//! 途中のものは `grammars/.install-…` に作り、確かめてから名前を変えて置くので、失敗しても前の文法は残る。

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

use syake_i18n::tr;

use crate::lsp::which;

/// 取ってくるもの
#[derive(Clone, Debug)]
pub struct Install {
    /// 文法の名前（フォルダの名前と、`tree_sitter_<名前>`）
    pub name: String,
    /// リポジトリの場所（https:// か、手元のフォルダ）
    pub url: String,
    /// タグ、ブランチ、コミット（無ければ既定のブランチ）
    pub rev: Option<String>,
    /// リポジトリの中の、文法のフォルダ（1 つのリポジトリにいくつも入っているとき）
    pub subdir: Option<String>,
    /// 置き場所（`~/.config/syake/grammars`）
    pub dir: PathBuf,
}

/// 終わったもの（番号と結果）
type Done = (u64, Result<(), String>);

#[derive(Default)]
pub struct InstallJobs {
    wake: Option<crate::http::Wake>,
    done: Arc<Mutex<Vec<Done>>>,
    /// 動いているもの（番号 → 文法の名前）
    running: HashMap<u64, String>,
    next: u64,
}

impl InstallJobs {
    pub fn set_wake(&mut self, w: crate::http::Wake) {
        self.wake = Some(w);
    }

    /// 始めて、番号を返す。書き方の間違いは、始める前に返す
    pub fn start(&mut self, req: Install) -> Result<u64, String> {
        check(&req)?;
        if self.running.values().any(|n| *n == req.name) {
            return Err(tr!("The grammar {name} is already being installed", name = req.name));
        }
        self.next += 1;
        let job = self.next;
        let (done, wake) = (self.done.clone(), self.wake.clone());
        let name = req.name.clone();
        let run = move || {
            let r = install(&req);
            done.lock().expect("毒されない").push((job, r));
            if let Some(w) = wake {
                w();
            }
        };
        std::thread::Builder::new()
            .name(format!("grammar-{job}"))
            .spawn(run)
            .map_err(|e| tr!("Cannot make a thread: {error}", error = e))?;
        self.running.insert(job, name);
        Ok(job)
    }

    /// 終わったもの（番号、文法の名前、結果）
    pub fn take(&mut self) -> Vec<(u64, String, Result<(), String>)> {
        let all = std::mem::take(&mut *self.done.lock().expect("毒されない"));
        all.into_iter().filter_map(|(job, r)| Some((job, self.running.remove(&job)?, r))).collect()
    }
}

/// 書き方を確かめる。git のオプションや、ほかの取り方（`ext::` など）として読まれる値を通さない
fn check(req: &Install) -> Result<(), String> {
    if req.name.is_empty() || !req.name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return Err(tr!(
            "Use only letters, digits, - and _ in the name of a language or a grammar: {name}",
            name = req.name
        ));
    }
    let local = Path::new(&req.url).is_absolute();
    if !local && !req.url.starts_with("https://") && !req.url.starts_with("file://") {
        return Err(tr!("Write the source of a grammar as an https:// URL or an absolute path: {url}", url = req.url));
    }
    if let Some(rev) = req.rev.as_ref().filter(|r| r.is_empty() || r.starts_with('-') || r.contains([':', ' ', '+'])) {
        return Err(tr!("{rev} is not a branch, a tag or a commit", rev));
    }
    if let Some(sub) = &req.subdir
        && !Path::new(sub).components().all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
    {
        return Err(tr!(
            "Write the folder of the grammar as a relative path in the repository: {folder}",
            folder = sub
        ));
    }
    Ok(())
}

/// 終わったら消すフォルダ
struct Work(PathBuf);

impl Drop for Work {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn install(req: &Install) -> Result<(), String> {
    let io = |p: &Path, e: std::io::Error| format!("{}: {e}", p.display());
    let to = req.dir.join(&req.name);
    // 手で git clone したフォルダは、使う人のもの。中を書き換えない
    if to.join(".git").exists() {
        return Err(tr!("{folder} is a git repository of your own; move it away first", folder = to.display()));
    }
    let git = which("git").ok_or_else(|| tr!("{program} was not found", program = "git"))?;
    std::fs::create_dir_all(&req.dir).map_err(|e| io(&req.dir, e))?;
    clean_old(&req.dir);
    let work = Work(req.dir.join(format!(".install-{}-{}", req.name, std::process::id())));
    let _ = std::fs::remove_dir_all(&work.0);
    let (repo, stage) = (work.0.join("repo"), work.0.join("new"));
    for d in [&repo, &stage] {
        std::fs::create_dir_all(d).map_err(|e| io(d, e))?;
    }
    fetch(&git, req, &repo)?;
    let root = req.subdir.as_ref().map_or_else(|| repo.clone(), |s| repo.join(s));
    let src = root.join("src");
    let parser = src.join("parser.c");
    if !parser.is_file() {
        return Err(tr!(
            "The repository has no {file} (the generated parser), so the grammar cannot be built",
            file = Path::new(req.subdir.as_deref().unwrap_or("")).join("src/parser.c").display()
        ));
    }
    if let Some(found) = exported_name(&parser)
        && found != req.name.replace('-', "_")
    {
        return Err(tr!(
            "The grammar in the repository is named {found}: add (grammar {found}) to define-language",
            found
        ));
    }
    let lib = format!("{}{}", req.name, std::env::consts::DLL_SUFFIX);
    build(&src, &work.0, &stage.join(&lib))?;
    // 問い合わせ。1 つのリポジトリに文法がいくつもあるときは、それぞれのフォルダか、名前の付いたフォルダにある
    let queries = [
        root.join("queries"),
        root.join("queries").join(&req.name),
        repo.join("queries").join(&req.name),
        repo.join("queries"),
    ];
    let from = queries.iter().find(|d| d.join("highlights.scm").is_file());
    let copy = |from: &Path, to: &Path| -> Result<(), String> {
        for f in ["highlights.scm", "injections.scm"] {
            if from.join(f).is_file() {
                std::fs::create_dir_all(to).map_err(|e| io(to, e))?;
                std::fs::copy(from.join(f), to.join(f)).map_err(|e| io(&to.join(f), e))?;
            }
        }
        Ok(())
    };
    if let Some(from) = from {
        copy(from, &stage.join("queries"))?;
    }
    // 使う人が書いた問い合わせがあれば、それと合うかを確かめる（置くのは、作ったものだけ）
    copy(&to, &stage)?;
    crate::syntax::Grammar::load_user(&req.name, &stage)?;
    std::fs::create_dir_all(&to).map_err(|e| io(&to, e))?;
    place(&stage.join(&lib), &to.join(&lib))?;
    if from.is_some() {
        // 前の版にあって、新しい版に無いものを残さない
        let _ = std::fs::remove_file(to.join("queries").join("injections.scm"));
        copy(&stage.join("queries"), &to.join("queries"))?;
    }
    Ok(())
}

/// 途中で止まって残った、前の作業のフォルダを消す（1 日より古いもの。ほかの syake が動かしているものには触らない）
fn clean_old(dir: &Path) {
    let old = |p: &Path| {
        let t = std::fs::metadata(p).and_then(|m| m.modified()).ok()?;
        Some(t.elapsed().ok()?.as_secs() > 24 * 3600)
    };
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if e.file_name().to_string_lossy().starts_with(".install-") && old(&e.path()) == Some(true) {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

/// ライブラリを置く。前のものは別の名前にしてから消す（読み込んでいるライブラリの中身を書き換えると、動いている syake が
/// 落ちる。Windows では、読み込んでいるものは消せないが、名前は変えられる。残ったものは次のときに消す）
fn place(from: &Path, to: &Path) -> Result<(), String> {
    let old = |n: usize| to.with_extension(format!("old{n}"));
    for n in 0..10 {
        let _ = std::fs::remove_file(old(n));
    }
    if to.exists() {
        let free = (0..10).map(old).find(|p| !p.exists()).unwrap_or_else(|| old(10));
        std::fs::rename(to, &free).map_err(|e| format!("{}: {e}", to.display()))?;
        let r = std::fs::rename(from, to).map_err(|e| format!("{}: {e}", to.display()));
        if r.is_err() {
            let _ = std::fs::rename(&free, to);
        }
        let _ = std::fs::remove_file(&free);
        return r;
    }
    std::fs::rename(from, to).map_err(|e| format!("{}: {e}", to.display()))
}

/// `parser.c` が書き出す言語の関数の名前（`tree_sitter_` の後）。関数は終わりの方にある
fn exported_name(parser: &Path) -> Option<String> {
    let text = std::fs::read(parser).ok()?;
    let tail = String::from_utf8_lossy(&text[text.len().saturating_sub(8 << 10)..]).into_owned();
    let re = regex::Regex::new(r"const TSLanguage \*\s*tree_sitter_(\w+)\s*\(").expect("正しい");
    re.captures(&tail).map(|c| c[1].to_string())
}

/// リポジトリの、最後の 1 つのコミットだけを取る
fn fetch(git: &Path, req: &Install, repo: &Path) -> Result<(), String> {
    let run_git = |args: &[&str]| {
        let mut c = Command::new(git);
        c.arg("-C").arg(repo);
        // 取ってきたものに、ほかのプログラムを動かさせない。つながらないときに、待ち続けない
        for o in [
            "protocol.ext.allow=never",
            "core.symlinks=false",
            "core.autocrlf=false",
            "http.lowSpeedLimit=1000",
            "http.lowSpeedTime=30",
        ] {
            c.args(["-c", o]);
        }
        // 端末や小窓で、名前やパスワードを尋ねさせない（無いリポジトリを、GitHub は「認証が要る」と答える）
        c.env("GIT_TERMINAL_PROMPT", "0").env("GCM_INTERACTIVE", "never").env("GIT_ASKPASS", "").env("SSH_ASKPASS", "");
        for v in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE"] {
            c.env_remove(v);
        }
        c.args(args);
        run(c)
    };
    run_git(&["init", "-q", "--template="])?;
    let rev = req.rev.as_deref().unwrap_or("HEAD");
    run_git(&["fetch", "-q", "--no-tags", "--depth", "1", "--", &req.url, rev])?;
    run_git(&["checkout", "-q", "FETCH_HEAD"])
}

/// `src` の C のソースから、ライブラリ `out` を作る。途中のものは `tmp` に置く
fn build(src: &Path, tmp: &Path, out: &Path) -> Result<(), String> {
    let mut files = vec![src.join("parser.c")];
    files.extend(["scanner.c", "scanner.cc", "scanner.cpp"].iter().map(|f| src.join(f)).find(|p| p.is_file()));
    let is_c = |f: &Path| f.extension().is_some_and(|e| e == "c");
    #[cfg(windows)]
    if std::env::var_os("CC").is_none()
        && let Some(cl) = find_msvc_tools::find_tool(std::env::consts::ARCH, "cl.exe")
    {
        let mut c = cl.to_command();
        c.current_dir(tmp).args(["/nologo", "/O2", "/LD", "/MD", "/utf-8", "/w", "/EHsc"]).arg("/I").arg(src);
        for f in &files {
            // 拡張子が .cc のものは、C++ と言わないと読まない
            let mut a = OsString::from(if is_c(f) { "/Tc" } else { "/Tp" });
            a.push(f);
            c.arg(a);
        }
        let mut a = OsString::from("/Fe:");
        a.push(out);
        c.arg(a);
        return run(c);
    }
    let cc = compiler("CC", &["cc", "gcc", "clang"], "cc")?;
    let command = |argv: &[OsString]| {
        let mut c = Command::new(&argv[0]);
        c.args(&argv[1..]).current_dir(tmp);
        c
    };
    let mut link = cc.clone();
    let mut objects = Vec::new();
    for f in &files {
        let (argv, std) = if is_c(f) {
            (cc.clone(), "-std=c11")
        } else {
            link = compiler("CXX", &["c++", "g++", "clang++"], "c++")?;
            (link.clone(), "-std=c++14")
        };
        let o = tmp.join(f.file_name().expect("ある")).with_extension("o");
        let mut c = command(&argv);
        c.args([std, "-O2", "-w"]);
        if cfg!(not(windows)) {
            c.arg("-fPIC");
        }
        run({
            c.arg("-I").arg(src).arg("-c").arg(f).arg("-o").arg(&o);
            c
        })?;
        objects.push(o);
    }
    let mut c = command(&link);
    c.arg("-shared").args(&objects).arg("-o").arg(out);
    run(c)
}

/// コンパイラーを探す。環境変数 `var`（引数も書ける）、`names`、zig の順
fn compiler(var: &str, names: &[&str], zig: &str) -> Result<Vec<OsString>, String> {
    if let Some(v) = std::env::var(var).ok().filter(|v| !v.trim().is_empty()) {
        // 空白を含むパスだけのことも、`ccache cc` のように引数が続くこともある
        return Ok(match which(&v) {
            Some(p) => vec![p.into()],
            None => v.split_whitespace().map(OsString::from).collect(),
        });
    }
    if let Some(p) = names.iter().find_map(|n| which(n)) {
        return Ok(vec![p.into()]);
    }
    if let Some(p) = which("zig") {
        return Ok(vec![p.into(), zig.into()]);
    }
    Err(if cfg!(windows) {
        tr!("No C compiler was found (install the C++ Build Tools of Visual Studio, or zig)")
    } else {
        tr!("No C compiler was found (looked for {names})", names = format!("{}, zig", names.join(", ")))
    })
}

/// プログラムを動かし、終わるまで待つ。失敗したら、出力から理由らしい 1 行を返す（すべての出力はログに残す）
fn run(mut c: Command) -> Result<(), String> {
    c.stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        c.creation_flags(CREATE_NO_WINDOW);
    }
    let program = Path::new(c.get_program()).file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let out = c.output().map_err(|e| tr!("Cannot start {program}: {error}", program, error = e))?;
    if out.status.success() {
        return Ok(());
    }
    let text = [out.stderr, out.stdout].map(|b| crate::shell::decode_all(&b, crate::shell::encoding_of(None))).concat();
    log!("{program} が失敗した（{}）: {text}", out.status);
    Err(format!("{program}: {}", reason(&text).unwrap_or_else(|| out.status.to_string())))
}

/// 出力の中の、理由らしい行（`fatal:` や `error` のある行。無ければ最後の行）
fn reason(text: &str) -> Option<String> {
    let lines = || text.lines().map(str::trim).filter(|l| !l.is_empty());
    let hit = |l: &&str| {
        let l = l.to_ascii_lowercase();
        l.contains("fatal") || l.contains("error")
    };
    let l = lines().find(hit).or_else(|| lines().next_back())?;
    Some(l.chars().take(300).collect())
}

#[cfg(test)]
pub mod tests {
    use super::*;

    fn req(dir: &Path, url: &str) -> Install {
        Install { name: "org".into(), url: url.into(), rev: None, subdir: None, dir: dir.to_path_buf() }
    }

    /// 同梱の Org の文法のソースから、文法 `name` のリポジトリを作る
    pub fn repo(at: &Path, sub: &str, name: &str) {
        let vendor = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../grammars/org/vendor");
        let src = at.join(sub).join("src");
        std::fs::create_dir_all(src.join("tree_sitter")).unwrap();
        std::fs::create_dir_all(at.join(sub).join("queries")).unwrap();
        for f in ["parser.c", "scanner.c"] {
            let text = std::fs::read_to_string(vendor.join(f)).unwrap();
            std::fs::write(src.join(f), text.replace("tree_sitter_org", &format!("tree_sitter_{name}"))).unwrap();
        }
        for f in std::fs::read_dir(vendor.join("tree_sitter")).unwrap().flatten() {
            std::fs::copy(f.path(), src.join("tree_sitter").join(f.file_name())).unwrap();
        }
        std::fs::write(at.join(sub).join("queries/highlights.scm"), "(headline) @keyword\n").unwrap();
        commit(at);
    }

    fn commit(at: &Path) {
        for args in [
            &["init", "-q", "--template="][..],
            &["add", "-A"],
            &["-c", "user.name=t", "-c", "user.email=t@example.com", "commit", "-q", "--no-gpg-sign", "-m", "x"],
        ] {
            let mut c = Command::new("git");
            c.env("GIT_CONFIG_GLOBAL", "/dev/null").env("GIT_CONFIG_NOSYSTEM", "1");
            assert!(c.arg("-C").arg(at).args(args).status().unwrap().success());
        }
    }

    fn wait(j: &mut InstallJobs) -> Result<(), String> {
        for _ in 0..6000 {
            if let Some((_, _, r)) = j.take().pop() {
                return r;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("終わらない");
    }

    #[test]
    fn 書き方を確かめる() {
        let d = Path::new("/x");
        let ok = |r: &Install| check(r).is_ok();
        assert!(ok(&req(d, "https://example.com/a")));
        assert!(ok(&req(d, "file:///a")));
        for url in ["http://example.com/a", "ext::sh -c x", "--upload-pack=x", "git@example.com:a", "a/b", ""] {
            assert!(!ok(&req(d, url)), "{url}");
        }
        let with = |rev: &str, sub: &str| Install {
            rev: Some(rev.into()),
            subdir: Some(sub.into()),
            ..req(d, "https://example.com/a")
        };
        assert!(ok(&with("v0.1", "a/b")));
        for (rev, sub) in [("-x", "a"), ("a:b", "a"), ("", "a"), ("a", "../b"), ("a", "/b")] {
            assert!(!ok(&with(rev, sub)), "{rev} {sub}");
        }
        assert!(!ok(&Install { name: "../a".into(), ..req(d, "https://example.com/a") }));
    }

    #[test]
    fn 理由の行を選ぶ() {
        assert_eq!(reason("a\nfatal: no\nb\n").as_deref(), Some("fatal: no"));
        assert_eq!(reason("a\nb\n\n").as_deref(), Some("b"));
        assert_eq!(reason("\n"), None);
    }

    #[test]
    fn 取ってきて作り_置き直す() {
        let t = Work(std::env::temp_dir().join(format!("syake-grammar-install-{}", std::process::id())));
        let (r, d) = (t.0.join("repo"), t.0.join("grammars"));
        std::fs::create_dir_all(&r).unwrap();
        repo(&r, "sub", "org");
        let url = r.display().to_string();
        let mut j = InstallJobs::default();
        // フォルダを書かなければ、parser.c が無い
        j.start(req(&d, &url)).unwrap();
        assert!(j.start(req(&d, &url)).is_err(), "同じものは 1 つずつ");
        let e = wait(&mut j).unwrap_err();
        assert!(e.contains("parser.c"), "{e}");
        assert!(!d.join("org").exists());
        let good = Install { subdir: Some("sub".into()), ..req(&d, &url) };
        // 名前が違う
        j.start(Install { name: "orgx".into(), ..good.clone() }).unwrap();
        let e = wait(&mut j).unwrap_err();
        assert!(e.contains("(grammar org)"), "{e}");
        j.start(good.clone()).unwrap();
        wait(&mut j).unwrap();
        crate::syntax::Grammar::load_user("org", &d.join("org")).unwrap();
        // 使う人の問い合わせは残り、作り直せる。壊れた版なら、前のものが残る
        std::fs::write(d.join("org/highlights.scm"), "(headline) @string\n").unwrap();
        j.start(good.clone()).unwrap();
        wait(&mut j).unwrap();
        assert_eq!(std::fs::read_to_string(d.join("org/highlights.scm")).unwrap(), "(headline) @string\n");
        let lib = d.join(format!("org/org{}", std::env::consts::DLL_SUFFIX));
        let before = std::fs::metadata(&lib).unwrap().modified().unwrap();
        std::fs::write(r.join("sub/src/scanner.c"), "#error broken\n").unwrap();
        commit(&r);
        j.start(good).unwrap();
        let e = wait(&mut j).unwrap_err();
        assert!(e.contains("broken"), "{e}");
        assert_eq!(std::fs::metadata(&lib).unwrap().modified().unwrap(), before);
        // 途中のものは残らない
        let left: Vec<_> = std::fs::read_dir(&d).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(left, ["org"]);
    }
}
