//! 配布物を作る（docs/concept-r4.md §10-8）。
//!
//! 1 つの書庫に、実行ファイル、文法のライブラリ、README、ライセンス、Windows では再配布版の ConPTY（§8 の C13）を
//! 入れる。バックエンドは、文法のライブラリを実行ファイルの隣の `grammars/` から、ConPTY を実行ファイルの隣から探す。
//! `scheme/`、`themes/`、`messages/`、`icons.toml` と設定の見本も入れる。どれも実行ファイルに埋め込んであり、syake は読まない。
//! 利用者が直すときの元にする（`CUSTOMIZE.md`）。

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::{conpty, output, root, run, sha256, system_tool};

const LICENSES: &str = "THIRD_PARTY_LICENSES.md";
const MANUAL: &str = "third-party/manual.md";
/// spikes/license-check で確かめた版（§7-4）
const CARGO_ABOUT: &str = "0.9.3";

/// 第三者のライセンスの文書（THIRD_PARTY_LICENSES.md）を作る。依存を変えたら作り直してコミットする。
/// about.toml に全 OS のターゲットを並べてあるので、どの OS で作っても同じになる
pub fn licenses() -> Result<(), String> {
    let root = root();
    let tools = root.join(".tools");
    let about = tools.join("bin").join(format!("cargo-about{}", std::env::consts::EXE_SUFFIX));
    if !about.exists() {
        run(Command::new(cargo())
            .args(["install", &format!("cargo-about@{CARGO_ABOUT}"), "--locked", "--features", "cli", "--root"])
            .arg(&tools))?;
    }
    let cargo_part =
        output(Command::new(&about).args(["about", "generate", "--locked", "about.hbs"]).current_dir(&root))?;
    let manual = std::fs::read_to_string(root.join(MANUAL)).map_err(|e| format!("{MANUAL}: {e}"))?;
    let text = format!("{}\n\n{}\n\n{manual}", stamp()?, cargo_part.replace("\r\n", "\n").trim());
    std::fs::write(root.join(LICENSES), text).map_err(|e| format!("{LICENSES}: {e}"))?;
    eprintln!("できた: {LICENSES}");
    Ok(())
}

/// 文書の 1 行目。何から作ったかを残し、古いままの文書を配らないようにする
fn stamp() -> Result<String, String> {
    let root = root();
    Ok(format!(
        "<!-- cargo xtask licenses で作った。Cargo.lock {} / {MANUAL} {} -->",
        sha256(&root.join("Cargo.lock"))?,
        sha256(&root.join(MANUAL))?
    ))
}

fn cargo() -> std::ffi::OsString {
    std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into())
}

/// `target/dist/syake-<版>-<ターゲット>.tar.gz`（Windows は .zip）と、その SHA256 を作る
pub fn dist() -> Result<(), String> {
    let root = root();
    let text = std::fs::read_to_string(root.join(LICENSES)).map_err(|e| format!("{LICENSES}: {e}"))?;
    if text.lines().next() != Some(stamp()?.as_str()) {
        return Err(format!("{LICENSES} が古い。cargo xtask licenses で作り直す"));
    }

    let host = output(Command::new("rustc").arg("-vV"))?;
    let host = host.lines().find_map(|l| l.strip_prefix("host: ")).ok_or("rustc -vV に host が無い")?;
    let build = root.join("target").join("dist-build");
    let homes = homes(&root);
    // ビルドした環境のパスを、パニックの場所などに残さない（C19）。後に書いたものが勝つので、狭いものを後に書く
    let mut flags: Vec<String> =
        homes.iter().map(|(from, to)| format!("--remap-path-prefix={}={to}", from.display())).collect();
    let mut cmd = Command::new(cargo());
    if cfg!(all(windows, target_env = "msvc")) {
        // .pdb は配らないので、実行ファイルに書く場所は名前だけにする
        flags.push("-Clink-arg=/PDBALTPATH:%_PDB%".into());
        // VC++ のランタイム（vcruntime140.dll）の入っていない PC でも動くように、静的に組み込む
        flags.push("-Ctarget-feature=+crt-static".into());
        // C のコードの __FILE__（assert の場所）。cl.exe の、頭のパスを切り落とすフラグ
        let trim: Vec<String> = homes.iter().map(|(from, _)| format!("/d1trimfile:{}\\", from.display())).collect();
        cmd.env("CFLAGS", trim.join(" "));
    } else if cfg!(target_os = "linux") {
        // 同じく __FILE__。gcc と clang のフラグ（macOS の assert は、ファイル名だけを残すので要らない）
        let map: Vec<String> =
            homes.iter().map(|(from, to)| format!("-ffile-prefix-map={}={to}", from.display())).collect();
        cmd.env("CFLAGS", map.join(" "));
    }
    run(cmd
        .args(["build", "--release", "--locked", "--workspace", "--exclude", "xtask", "--target-dir"])
        .arg(&build)
        .env("CARGO_ENCODED_RUSTFLAGS", flags.join("\x1f"))
        .current_dir(&root))?;

    let name = format!("syake-{}-{host}", env!("CARGO_PKG_VERSION"));
    let out = root.join("target").join("dist");
    let stage = out.join(&name);
    let _ = std::fs::remove_dir_all(&stage);
    let mut files: Vec<(PathBuf, PathBuf)> = Vec::new();
    let release = build.join("release");
    let exe = format!("syake{}", std::env::consts::EXE_SUFFIX);
    files.push((release.join(&exe), exe.into()));
    for lib in grammars(&root)? {
        files.push((release.join(&lib), Path::new("grammars").join(&lib)));
    }
    for f in ["README.md", "CUSTOMIZE.md", "LICENSE", LICENSES, "config-sample.toml", "icons.toml"] {
        files.push((root.join(f), f.into()));
    }
    for d in ["scheme", "themes", "messages"] {
        bundled(&root, Path::new(d), &mut files)?;
    }
    if cfg!(windows) {
        let (store, names) = conpty::store(false)?;
        files.extend(names.into_iter().map(|n| (store.join(&n), n)));
    }
    for (from, to) in &files {
        let to = stage.join(to);
        let dir = to.parent().expect("フォルダの中");
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        std::fs::copy(from, &to).map_err(|e| format!("{} を写せない: {e}", from.display()))?;
        if to.extension().is_some_and(|e| e == "dylib") {
            rename_dylib(&to)?;
        }
    }
    check_paths(&stage, &files, &homes)?;

    let archive = out.join(format!("{name}{}", if cfg!(windows) { ".zip" } else { ".tar.gz" }));
    let _ = std::fs::remove_file(&archive);
    let mut tar = Command::new(system_tool("tar"));
    if cfg!(windows) {
        tar.args(["-a", "-c", "-f"]);
    } else {
        // 作った人の名前と、macOS の拡張属性（._ のファイル）を入れない
        tar.env("COPYFILE_DISABLE", "1");
        if cfg!(target_os = "linux") {
            tar.args(["--owner=0", "--group=0", "--numeric-owner"]);
        } else {
            tar.args(["--uid", "0", "--gid", "0", "--uname", "", "--gname", ""]);
        }
        tar.args(["-c", "-z", "-f"]);
    }
    run(tar.arg(&archive).arg("-C").arg(&out).arg(&name))?;
    let hash = sha256(&archive)?;
    let file = archive.file_name().expect("名前がある").to_string_lossy().into_owned();
    let sums = out.join(format!("{file}.sha256"));
    std::fs::write(&sums, format!("{hash}  {file}\n")).map_err(|e| format!("{}: {e}", sums.display()))?;
    let size = std::fs::metadata(&archive).map_or(0, |m| m.len());
    eprintln!("できた: {}（{:.1} MB、ファイル {} 個）", archive.display(), size as f64 / 1e6, files.len());
    Ok(())
}

/// macOS の動的ライブラリは、自分の名前（install name）としてビルドした場所のパスを持つので、ファイル名だけにする
/// （syake はパスを指して読み込むので、この名前は使わない）。書き換えると署名が合わなくなるので、付け直す
fn rename_dylib(lib: &Path) -> Result<(), String> {
    let id = format!("@rpath/{}", lib.file_name().expect("名前がある").to_string_lossy());
    output(Command::new("install_name_tool").arg("-id").arg(id).arg(lib))?;
    output(Command::new("codesign").args(["--force", "--sign", "-"]).arg(lib))?;
    Ok(())
}

/// 同梱のフォルダの下のファイル。`.DS_Store` などを配らないように、使う種類だけを拾う
fn bundled(root: &Path, dir: &Path, files: &mut Vec<(PathBuf, PathBuf)>) -> Result<(), String> {
    let err = |e: std::io::Error| format!("{}: {e}", dir.display());
    let mut names = std::fs::read_dir(root.join(dir)).map_err(err)?.collect::<Result<Vec<_>, _>>().map_err(err)?;
    names.sort_by_key(|e| e.file_name());
    for e in names {
        let to = dir.join(e.file_name());
        if e.path().is_dir() {
            bundled(root, &to, files)?;
        } else if to.extension().is_some_and(|x| x == "scm" || x == "toml") {
            files.push((e.path(), to));
        }
    }
    Ok(())
}

/// 文法のライブラリのファイル名。grammars/ のフォルダから数える（1 つでも足りなければ、写す所で失敗する）
fn grammars(root: &Path) -> Result<Vec<String>, String> {
    let dir = root.join("grammars");
    let mut v: Vec<String> = std::fs::read_dir(&dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .flatten()
        .filter(|e| e.path().join("Cargo.toml").exists())
        .map(|e| e.file_name().to_string_lossy().replace('-', "_"))
        // abi は、文法のライブラリに共通の部品（rlib）
        .filter(|n| n != "abi")
        .map(|n| format!("{}syake_grammar_{n}{}", std::env::consts::DLL_PREFIX, std::env::consts::DLL_SUFFIX))
        .collect();
    v.sort();
    Ok(v)
}

/// 配布物に残したくないフォルダと、置き換える名前（広いものから順に）
fn homes(root: &Path) -> Vec<(PathBuf, &'static str)> {
    let var = |n: &str| std::env::var_os(n).map(PathBuf::from).filter(|p| p.is_absolute());
    let home = var(if cfg!(windows) { "USERPROFILE" } else { "HOME" });
    let cargo = var("CARGO_HOME").or_else(|| Some(home.as_ref()?.join(".cargo")));
    let rustup = var("RUSTUP_HOME").or_else(|| Some(home.as_ref()?.join(".rustup")));
    [(home, "/home"), (rustup, "/rustup"), (cargo, "/cargo"), (Some(root.to_path_buf()), "/syake")]
        .into_iter()
        .filter_map(|(p, n)| Some((p?, n)))
        .collect()
}

/// ビルドした環境のパスが残っていないかを確かめる
fn check_paths(stage: &Path, files: &[(PathBuf, PathBuf)], homes: &[(PathBuf, &str)]) -> Result<(), String> {
    let mut bad = Vec::new();
    for (_, f) in files {
        let data = std::fs::read(stage.join(f)).map_err(|e| format!("{}: {e}", f.display()))?;
        for (home, _) in homes {
            let home = home.display().to_string();
            for s in [home.clone(), home.replace('\\', "/")] {
                let wide: Vec<u8> = s.encode_utf16().flat_map(u16::to_le_bytes).collect();
                for needle in [s.as_bytes(), &wide] {
                    if let Some(i) = find(&data, needle) {
                        let end = (i + 160).min(data.len());
                        let near: String = String::from_utf8_lossy(&data[i..end])
                            .chars()
                            .filter(|c| *c != '\0')
                            .take_while(|c| !c.is_control())
                            .collect();
                        bad.push(format!("  {}: {near}", f.display()));
                    }
                }
            }
        }
    }
    bad.dedup();
    if bad.is_empty() {
        Ok(())
    } else {
        Err(format!("ビルドした環境のパスが配布物に残っている:\n{}", bad.join("\n")))
    }
}

fn find(data: &[u8], needle: &[u8]) -> Option<usize> {
    let first = *needle.first()?;
    let mut i = 0;
    while let Some(n) = data[i..].iter().position(|b| *b == first) {
        i += n;
        if data[i..].starts_with(needle) {
            return Some(i);
        }
        i += 1;
    }
    None
}
