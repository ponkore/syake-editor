// スパイク: ライセンスの検査の一式を実行し、結果を 1 つのファイルにまとめる。
// 依存の無い 1 ファイルなので、rustc だけでビルドできる（macOS、Linux、Windows で同じもの）。
//
//   rustc -O scripts/run-all.rs -o .tools/run-all          （Windows は .tools\run-all.exe）
//   .tools/run-all [libghostty-vt の静的ライブラリ] [出力ファイル]
//
// このスパイクのフォルダで実行する。cargo-deny と cargo-about は .tools/bin から使う
// （scripts/setup-tools.sh、または README の手順で入れる）。
#[path = "arlist.rs"]
mod arlist;

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::Instant;
use std::{env, fs};

const TARGETS: &[&str] = &[
    "all",
    "x86_64-pc-windows-msvc",
    "aarch64-apple-darwin",
    "x86_64-unknown-linux-gnu",
    "x86_64-unknown-freebsd",
];

struct Report {
    text: String,
    pass: u32,
    total: u32,
}

impl Report {
    fn line(&mut self, s: impl AsRef<str>) {
        println!("{}", s.as_ref());
        let _ = writeln!(self.text, "{}", s.as_ref());
    }
    fn check(&mut self, ok: bool) {
        self.total += 1;
        if ok {
            self.pass += 1;
        }
        self.line(if ok { "  => OK" } else { "  => NG" });
    }
}

fn run(dir: &Path, args: &[&str]) -> (Output, u128) {
    let t0 = Instant::now();
    let out = Command::new(args[0])
        .args(&args[1..])
        .current_dir(dir)
        .output()
        .unwrap_or_else(|e| panic!("{} を起動できない: {e}", args.join(" ")));
    (out, t0.elapsed().as_millis())
}

fn text(o: &Output) -> String {
    let mut s = String::from_utf8_lossy(&o.stdout).into_owned();
    s.push_str(&String::from_utf8_lossy(&o.stderr));
    s
}

fn first_line(o: &Output) -> String {
    text(o).lines().next().unwrap_or("").trim().to_string()
}

fn main() {
    let here = env::current_dir().unwrap();
    if !here.join("deny.toml").exists() {
        eprintln!("license-check のフォルダで実行すること（deny.toml が無い）");
        std::process::exit(2);
    }
    // .tools/bin を PATH の先頭に置き、cargo deny / cargo about が見つかるようにする
    let tools = here.join(".tools").join("bin");
    let mut paths: Vec<PathBuf> = vec![tools.clone()];
    paths.extend(env::split_paths(&env::var_os("PATH").unwrap_or_default()));
    // SAFETY: スレッドを作る前に 1 回だけ変える
    unsafe { env::set_var("PATH", env::join_paths(paths).unwrap()) };

    let args: Vec<String> = env::args().skip(1).collect();
    let lib_name = if cfg!(windows) { "ghostty-vt-static.lib" } else { "libghostty-vt.a" };
    let lib = args.first().map(PathBuf::from).unwrap_or_else(|| {
        here.join("../../../EmbTerm/vendor/ghostty-vt/lib").join(lib_name)
    });
    let out_path = args.get(1).map(PathBuf::from).unwrap_or_else(|| {
        here.join(format!("license-check-result-{}.txt", env::consts::OS))
    });
    let tmp = env::temp_dir().join(format!("license-check-{}", std::process::id()));
    fs::create_dir_all(&tmp).unwrap();

    let mut r = Report { text: String::new(), pass: 0, total: 0 };
    r.line("== license-check スパイクの結果 ==");
    r.line(format!("OS: {} {}", env::consts::OS, env::consts::ARCH));
    for cmd in [&["rustc", "--version"][..], &["cargo", "--version"], &["cargo", "deny", "--version"], &["cargo", "about", "--version"]] {
        let (o, _) = run(&here, cmd);
        r.line(format!("{}: {}", cmd[..cmd.len() - 1].join(" "), first_line(&o)));
    }
    r.line("");

    // 1. 依存の数
    r.line("== 1. 依存の数（normal の依存。自分のクレートと path の依存も含む） ==");
    for t in TARGETS {
        let (o, _) = run(&here, &["cargo", "tree", "-e", "normal", "--target", t, "--prefix", "none"]);
        let set: BTreeSet<String> = String::from_utf8_lossy(&o.stdout)
            .lines()
            .map(|l| l.trim_end_matches(" (*)").to_string())
            .filter(|l| !l.is_empty())
            .collect();
        r.line(format!("  {t:<26} {}", set.len()));
    }
    r.line("");

    // 2. cargo deny check
    r.line("== 2. cargo deny check（advisories、bans、licenses、sources） ==");
    for c in ["advisories", "bans", "licenses", "sources"] {
        let (o, ms) = run(&here, &["cargo", "deny", "check", c]);
        let t = text(&o);
        let errs: Vec<&str> = t.lines().filter(|l| l.starts_with("error[")).collect();
        let warns: Vec<&str> = t.lines().filter(|l| l.starts_with("warning[")).collect();
        r.line(format!(
            "  {c}: exit={} error={} warning={} {ms} ms",
            o.status.code().unwrap_or(-1),
            errs.len(),
            warns.len()
        ));
        for l in errs.iter().chain(warns.iter()).take(20) {
            r.line(format!("    {l}"));
        }
        if !errs.is_empty() {
            // 拒否されたクレートの名前も出す（├ の行）
            for l in t.lines().filter(|l| l.trim_start().starts_with("├ ") && l.contains(" v") && !l.trim_end().ends_with(':')).take(10) {
                r.line(format!("    {}", l.trim()));
            }
        }
        r.check(o.status.success());
    }
    r.line("");

    // 3. ライセンスの内訳
    r.line("== 3. ライセンスの内訳（cargo deny list。複数のライセンスを持つクレートは各行に数える） ==");
    let (o, _) = run(&here, &["cargo", "deny", "list", "-l", "license", "-f", "human"]);
    let list = String::from_utf8_lossy(&o.stdout).into_owned();
    for l in list.lines() {
        r.line(format!("  {}", l.split(':').next().unwrap_or(l)));
    }
    r.line("  -- 注意して見るもの（OR の選択、例外、条件付きで通っているもの）");
    for l in list.lines() {
        if ["BlueOak", "MIT-0", "Unlicense", "MPL", "BSL", "Apache-2.0 WITH"].iter().any(|p| l.starts_with(p)) {
            let s: String = l.chars().take(200).collect();
            r.line(format!("    {s}"));
        }
    }
    r.line("");

    // 4. 例外
    r.line("== 4. 例外（deny.toml の exceptions） ==");
    let deny = fs::read_to_string(here.join("deny.toml")).unwrap();
    for l in deny.lines().filter(|l| l.trim_start().starts_with("{ allow")) {
        r.line(format!("  {}", l.trim()));
    }
    r.line("");

    // 5. 拒否されることの確認
    r.line("== 5. 拒否されることの確認（LGPL の rug を依存に持つクレート） ==");
    let neg = tmp.join("neg");
    fs::create_dir_all(neg.join("src")).unwrap();
    fs::copy(here.join("deny.toml"), neg.join("deny.toml")).unwrap();
    fs::write(neg.join("src/main.rs"), "fn main() {}\n").unwrap();
    fs::write(
        neg.join("Cargo.toml"),
        "[package]\nname = \"neg\"\nversion = \"0.1.0\"\nedition = \"2024\"\nlicense = \"MIT\"\npublish = false\n[dependencies]\nrug = \"1\"\n",
    )
    .unwrap();
    let (o, _) = run(&neg, &["cargo", "deny", "check", "licenses"]);
    r.line(format!("  exit={}（0 以外が期待どおり）", o.status.code().unwrap_or(-1)));
    let rejected: BTreeSet<String> = text(&o)
        .lines()
        .filter(|l| l.trim_start().starts_with("├ ") && l.contains(" v") && !l.trim_end().ends_with(':'))
        .map(|l| l.trim().trim_end_matches(" (*)").to_string())
        .collect();
    for l in &rejected {
        r.line(format!("    拒否: {}", l.trim_start_matches("├ ")));
    }
    r.check(!o.status.success() && !rejected.is_empty());
    r.line("");

    // 6. cargo about generate
    r.line("== 6. cargo about generate（第三者のライセンスの文書） ==");
    let about_out = tmp.join("about.md");
    let (o, ms) = run(&here, &["cargo", "about", "generate", "about.hbs", "-o", about_out.to_str().unwrap()]);
    let doc = fs::read_to_string(&about_out).unwrap_or_default();
    let sections = doc.lines().filter(|l| l.starts_with("## ") && l.contains('（')).count();
    r.line(format!(
        "  exit={} {ms} ms、{} バイト、本文の節 {sections} 個",
        o.status.code().unwrap_or(-1),
        doc.len()
    ));
    for l in doc.lines().filter(|l| l.starts_with("| ") && !l.starts_with("| ラ") && !l.starts_with("|-")) {
        r.line(format!("    {l}"));
    }
    for l in text(&o).lines().filter(|l| {
        let u = l.to_lowercase();
        u.contains("warn") || u.contains("error")
    }).take(5) {
        r.line(format!("    {l}"));
    }
    r.check(o.status.success() && sections > 0);
    r.line("");

    // 7. libghostty-vt の部品
    r.line("== 7. libghostty-vt の部品（third-party/ghostty-vt-objects.txt との照合） ==");
    if lib.exists() {
        let size = fs::metadata(&lib).map(|m| m.len()).unwrap_or(0);
        r.line(format!("  {}（{size} バイト）", lib.display()));
        let expected: BTreeSet<String> = fs::read_to_string(here.join("third-party/ghostty-vt-objects.txt"))
            .unwrap()
            .lines()
            .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
            .map(|l| l.trim().to_string())
            .collect();
        // macOS の xcframework は fat ファイル。アーキテクチャごとに取り出す
        let mut files: Vec<(String, PathBuf)> = Vec::new();
        let fat = fs::read(&lib).map(|d| d.starts_with(&[0xca, 0xfe, 0xba, 0xbe])).unwrap_or(false);
        if fat {
            let (o, _) = run(&here, &["lipo", "-archs", lib.to_str().unwrap()]);
            for a in String::from_utf8_lossy(&o.stdout).split_whitespace() {
                let p = tmp.join(format!("{a}.a"));
                run(&here, &["lipo", lib.to_str().unwrap(), "-thin", a, "-output", p.to_str().unwrap()]);
                files.push((a.to_string(), p));
            }
        } else {
            files.push(("single".into(), lib.clone()));
        }
        let mut ok = !files.is_empty();
        for (arch, f) in files {
            let data = fs::read(&f).unwrap_or_default();
            match arlist::members(&data) {
                Ok(names) => {
                    let actual: BTreeSet<String> = names.iter().map(|n| arlist::stem(n)).collect();
                    let missing: Vec<_> = expected.difference(&actual).collect();
                    let extra: Vec<_> = actual.difference(&expected).collect();
                    if missing.is_empty() && extra.is_empty() {
                        r.line(format!("    OK [{arch}]: 部品は一覧と同じ（{} 個、メンバー {} 個）", actual.len(), names.len()));
                    } else {
                        ok = false;
                        r.line(format!("    NG [{arch}]: 一覧に無い {extra:?}、見つからない {missing:?}"));
                        r.line("    third-party/manual.md を見直すこと");
                    }
                    for n in names.iter().take(20) {
                        r.line(format!("      {n}"));
                    }
                }
                Err(e) => {
                    ok = false;
                    r.line(format!("    NG [{arch}]: {e}"));
                }
            }
        }
        r.check(ok);
    } else {
        r.line(format!("  見つからない: {}（飛ばした。引数でパスを渡せる）", lib.display()));
    }
    r.line("");

    r.line(format!("== まとめ: {}/{} OK ==", r.pass, r.total));
    let _ = fs::remove_dir_all(&tmp);
    fs::write(&out_path, &r.text).unwrap();
    println!("保存した: {}", out_path.display());
}
