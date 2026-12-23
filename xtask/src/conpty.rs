//! 再配布版の ConPTY を取って、syake.exe の隣に置く（Windows だけ。docs/concept-r4.md §5-23 の「画像」、§8 の C13）。
//!
//! OS 同梱の ConPTY は、画像の列（kitty graphics）などを捨てる。再配布版（1.22 以降）は、そのまま通す。
//! syake（crates/syake-pty）は、`syake.exe` の隣の `conpty.dll` を先に使い、無ければ OS 同梱のものを使う。
//! `conpty.dll` は、自分の隣か `x64\`（ARM では `arm64\`）の下の `OpenConsole.exe` を使い、どちらにも無いと
//! 黙って OS 同梱の conhost を使うので、必ず 2 つをそろえて置く。

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::{download, output, root, run, system_tool};

/// 版。上げるときは SHA256 も書き換える（nuget.org の .nupkg を落として `certutil -hashfile <file> SHA256` で求める）
const VERSION: &str = "1.25.260930003";
const NUPKG_SHA256: &str = "02b07b349af66d801159bdf9e440d4a1ce78bb951f37fc8609731665afdae7ee";
const PACKAGE: &str = "microsoft.windows.console.conpty";

/// `dir` は置き場所（`None` なら target/release）
pub fn fetch(force: bool, dir: Option<PathBuf>) -> Result<(), String> {
    if !cfg!(windows) {
        return Err("fetch-conpty は Windows だけ（ConPTY は Windows の仕組み）".into());
    }
    let dest = match dir {
        Some(d) if d.is_dir() => d,
        Some(d) => return Err(format!("{} というフォルダが無い", d.display())),
        None => {
            let target = std::env::var_os("CARGO_TARGET_DIR").map_or_else(|| root().join("target"), PathBuf::from);
            target.join("release")
        }
    };
    let (store, files) = store(force)?;
    for f in &files {
        install(&store.join(f), &dest.join(f))?;
    }
    eprintln!("置いた: {}（ConPTY {VERSION}）。動いている syake は、起動し直すと使う", dest.display());
    Ok(())
}

/// 確かめたものを .tools/conpty/ に用意して、その場所と、置くファイルを返す
pub fn store(force: bool) -> Result<(PathBuf, [PathBuf; 2]), String> {
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        a => return Err(format!("{a} の ConPTY は無い")),
    };
    let store = root().join(".tools").join("conpty").join(VERSION).join(arch);
    let files = [PathBuf::from("conpty.dll"), Path::new(arch).join("OpenConsole.exe")];
    if force || files.iter().any(|f| !store.join(f).exists()) {
        extract(arch, &store, &files)?;
    }
    Ok((store, files))
}

/// 取って、SHA256 と署名を確かめ、`store` に置く
fn extract(arch: &str, store: &Path, files: &[PathBuf; 2]) -> Result<(), String> {
    let work = root().join(".tools").join("conpty");
    let dl = work.join("dl");
    std::fs::create_dir_all(&dl).map_err(|e| format!("{}: {e}", dl.display()))?;
    let nupkg = dl.join(format!("{PACKAGE}.{VERSION}.nupkg"));
    let url = format!("https://api.nuget.org/v3-flatcontainer/{PACKAGE}/{VERSION}/{PACKAGE}.{VERSION}.nupkg");
    download(&url, &nupkg, NUPKG_SHA256)?;

    // 毎回、新しい空のフォルダに展開する（.nupkg は zip。Windows の tar.exe で開ける）
    let tmp = work.join("tmp");
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
    run(Command::new(system_tool("tar")).arg("-xf").arg(&nupkg).arg("-C").arg(&tmp))?;
    let from = [
        tmp.join(format!("runtimes/win-{arch}/native/conpty.dll")),
        tmp.join(format!("build/native/runtimes/{arch}/OpenConsole.exe")),
    ];
    // 両方を確かめてから置く
    for f in &from {
        if !f.exists() {
            return Err(format!("パッケージに {} が無い（中の配置が変わった？）", f.display()));
        }
        verify_signature(f)?;
    }
    for (f, to) in from.iter().zip(files) {
        install(f, &store.join(to))?;
    }
    let _ = std::fs::remove_dir_all(&tmp);
    Ok(())
}

/// 写す。同じ中身なら何もしない（使っている最中のファイルは書き換えられないため）
fn install(from: &Path, to: &Path) -> Result<(), String> {
    let new = std::fs::read(from).map_err(|e| format!("{}: {e}", from.display()))?;
    if std::fs::read(to).is_ok_and(|old| old == new) {
        return Ok(());
    }
    if let Some(d) = to.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    std::fs::write(to, new).map_err(|e| {
        format!("{} に書けない: {e}\n（syake が使っている最中なら、syake kill-all で止めてからやり直す）", to.display())
    })
}

/// 署名が有効で、署名者が Microsoft であることを確かめる
fn verify_signature(file: &Path) -> Result<(), String> {
    let script = format!(
        "$s = Get-AuthenticodeSignature -LiteralPath '{}'; $s.Status; $s.SignerCertificate.Subject",
        file.display().to_string().replace('\'', "''")
    );
    // pwsh から動かすと PSModulePath が受け継がれ、powershell が pwsh のモジュールを読もうとして失敗するので外す
    let mut cmd = Command::new("powershell");
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", &script]).env_remove("PSModulePath");
    let out = output(&mut cmd)?;
    let mut lines = out.lines().map(str::trim);
    let (status, subject) = (lines.next().unwrap_or_default(), lines.next().unwrap_or_default());
    if status == "Valid" && subject.contains("O=Microsoft Corporation") {
        eprintln!("署名を確かめた: {}", file.display());
        Ok(())
    } else {
        Err(format!("{} の署名が正しくない（{status}、{subject}）", file.display()))
    }
}
