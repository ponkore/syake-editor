//! 開発用のタスク（docs/concept-r4.md §8 の C1）。
//!
//! ```text
//! cargo xtask ghostty-vt [--force]
//!     libghostty-vt（comint の VT の解釈。crates/syake-vt が静的にリンクする）を、ソースから Zig でビルドして
//!     .tools/ghostty-vt/<版>/<CPU>-<OS>/ に置く（lib/ と include/。macOS と Windows でフォルダを共有しても
//!     混ざらないよう、OS ごとに分ける）。ソースと依存の tarball は SHA256 で確かめる。
//!     要るもの: zig 0.17.x、curl、tar（Windows はどちらも OS に入っているものを使う）。
//!     SHA256 は Unix では sha256sum か shasum、Windows では certutil で求める。
//!     空から作ると 2〜4 分かかる。できていれば何もしない（作り直すなら --force）
//! cargo xtask ghostty-vt-prefix
//!     ビルドの置き場所を表示する
//! cargo xtask fetch-conpty [--force] [--dir <フォルダ>]（Windows だけ）
//!     再配布版の ConPTY（NuGet の Microsoft.Windows.Console.ConPTY）を取り、SHA256 と署名を確かめて、
//!     target/release（か <フォルダ>）の syake.exe の隣に置く（conpty.dll と x64/OpenConsole.exe）。
//!     M-x vterm の中のアプリの画像などは、OS 同梱の ConPTY では出ない（conpty.rs）
//! cargo xtask licenses
//!     第三者のライセンスの文書（THIRD_PARTY_LICENSES.md）を cargo-about で作り直す（無ければ .tools/ に入れる）。
//!     依存を変えたら（Cargo.lock が変わったら）作り直してコミットする
//! cargo xtask dist
//!     この OS の配布物を target/dist/ に作る（.tar.gz、Windows は .zip と、その SHA256。dist.rs）
//! ```
//!
//! 外部のクレートは使わない（取得と検証は OS のコマンドで行う）。

mod conpty;
mod dist;

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

/// libghostty-vt の版。上げるときは下の SHA256 を
/// https://release.files.ghostty.org/libghostty-vt/<版>/SHA256SUMS から写し、crates/syake-vt/build.rs の版もそろえる。
/// 静的ライブラリの部品が変わっていないかも確かめる（spikes/license-check の third-party/ghostty-vt-objects.txt）
const GHOSTTY_VT_VERSION: &str = "1.1.0";
const GHOSTTY_VT_SHA256: &str = "e6bc7f1299b57c74c61fbf8d8a05cc102974d0a848731dae568bb7a362eee570";
const GHOSTTY_VT_DEPS_SHA256: &str = "a4165a3ad16193a0740eb77d1b1379d43cfd90f42d42a89bf74ce21794eb5ac8";
/// Zig の版。libghostty-vt の build.zig.zon の minimum_zig_version と minor までそろえる
const ZIG_MINOR: &str = "0.17.";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let force = args.iter().any(|a| a == "--force");
    let result = match args.first().map(String::as_str) {
        Some("ghostty-vt") => ghostty_vt(force),
        Some("ghostty-vt-prefix") => {
            println!("{}", prefix().display());
            Ok(())
        }
        Some("fetch-conpty") => match args.iter().position(|a| a == "--dir") {
            Some(i) => match args.get(i + 1) {
                Some(d) => conpty::fetch(force, Some(d.into())),
                None => Err("--dir の後にフォルダを書く".into()),
            },
            None => conpty::fetch(force, None),
        },
        Some("licenses") => dist::licenses(),
        Some("dist") => dist::dist(),
        _ => {
            eprintln!(
                "使い方: cargo xtask ghostty-vt [--force] | ghostty-vt-prefix | fetch-conpty [--force] [--dir <フォルダ>] | licenses | dist"
            );
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().expect("ワークスペースの下にある").to_path_buf()
}

/// このマシンの CPU と OS（crates/syake-vt/build.rs の名前と同じ形。例: aarch64-macos、x86_64-windows）
fn host() -> String {
    format!("{}-{}", std::env::consts::ARCH, std::env::consts::OS)
}

/// ビルドの置き場所（crates/syake-vt/build.rs が探す場所と同じ）
fn prefix() -> PathBuf {
    root().join(".tools").join("ghostty-vt").join(GHOSTTY_VT_VERSION).join(host())
}

fn run(cmd: &mut Command) -> Result<(), String> {
    eprintln!("> {cmd:?}");
    let status = cmd.status().map_err(|e| format!("{cmd:?}: {e}"))?;
    status.success().then_some(()).ok_or_else(|| format!("{cmd:?} が失敗した（{status}）"))
}

fn output(cmd: &mut Command) -> Result<String, String> {
    let out = cmd.output().map_err(|e| format!("{cmd:?}: {e}"))?;
    if !out.status.success() {
        return Err(format!("{cmd:?} が失敗した（{}）", out.status));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Windows に付いているコマンド（System32 の curl.exe、tar.exe）。Git for Windows の tar（GNU tar）が PATH の
/// 先にあると、`C:\...` を「ホスト名:パス」と取り違えるので、フルパスで呼ぶ
fn system_tool(name: &str) -> PathBuf {
    if cfg!(windows) {
        let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
        Path::new(&root).join("System32").join(format!("{name}.exe"))
    } else {
        PathBuf::from(name)
    }
}

/// SHA256 を求める
fn sha256(file: &Path) -> Result<String, String> {
    let hash: String = if cfg!(windows) {
        let out = output(Command::new("certutil").arg("-hashfile").arg(file).arg("SHA256"))?;
        // 2 行目がハッシュ（古い certutil は 2 桁ごとに空白を入れる）
        out.lines().nth(1).unwrap_or_default().chars().filter(|c| c.is_ascii_hexdigit()).collect()
    } else {
        let out = output(Command::new("sha256sum").arg(file))
            .or_else(|_| output(Command::new("shasum").args(["-a", "256"]).arg(file)))?;
        out.split_whitespace().next().unwrap_or_default().to_string()
    };
    if hash.len() == 64 { Ok(hash) } else { Err(format!("{} の SHA256 を求められない", file.display())) }
}

/// SHA256 を求めて照合する
fn verify_sha256(file: &Path, expected: &str) -> Result<(), String> {
    let actual = sha256(file)?;
    if actual.eq_ignore_ascii_case(expected) {
        Ok(())
    } else {
        Err(format!("{} の SHA256 が一致しない\n  期待: {expected}\n  実際: {actual}", file.display()))
    }
}

fn download(url: &str, dest: &Path, sha256: &str) -> Result<(), String> {
    if dest.exists() && verify_sha256(dest, sha256).is_ok() {
        return Ok(());
    }
    run(Command::new(system_tool("curl")).args(["-sSfL", "--retry", "3", "-o"]).arg(dest).arg(url))?;
    verify_sha256(dest, sha256)
}

/// Zig に渡すターゲット。Windows は MSVC の ABI を明示する（Rust の x86_64-pc-windows-msvc とリンクする）。
/// macOS と Linux はこのマシンのもの（-Dcpu=baseline で、古い CPU でも動くようにする）
fn zig_target() -> Option<String> {
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x86_64",
        "aarch64" => "aarch64",
        _ => return None,
    };
    cfg!(windows).then(|| format!("{arch}-windows-msvc"))
}

/// 共有ライブラリ（.dylib、.so、Windows の DLL と import library）を消し、静的ライブラリだけを残す。
/// 同じフォルダに共有ライブラリがあると、リンカがそちらを選ぶことがある（macOS で、テストの実行ファイルが
/// `@rpath/libghostty-vt.1.dylib` を読もうとして起動できなかった）
fn remove_shared(prefix: &Path) -> Result<(), String> {
    let lib = prefix.join("lib");
    for e in std::fs::read_dir(&lib).map_err(|e| format!("{}: {e}", lib.display()))?.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.ends_with(".dylib") || name.contains(".so") || name == "ghostty-vt.lib" {
            std::fs::remove_file(e.path()).map_err(|e| format!("{name}: {e}"))?;
        }
    }
    let _ = std::fs::remove_dir_all(prefix.join("bin"));
    Ok(())
}

fn ghostty_vt(force: bool) -> Result<(), String> {
    let prefix = prefix();
    let lib = prefix.join("lib").join(if cfg!(windows) { "ghostty-vt-static.lib" } else { "libghostty-vt.a" });
    if lib.exists() && !force {
        eprintln!("{} は用意済み（作り直すなら --force）", prefix.display());
        return Ok(());
    }
    let zig = output(Command::new("zig").arg("version"))
        .map_err(|e| format!("zig が見つからない（{ZIG_MINOR}x を入れる）: {e}"))?;
    if !zig.trim().starts_with(ZIG_MINOR) {
        return Err(format!("zig {ZIG_MINOR}x が要る（いまは {}）", zig.trim()));
    }

    let v = GHOSTTY_VT_VERSION;
    let work = root().join(".tools").join("ghostty-vt");
    let dl = work.join("dl");
    std::fs::create_dir_all(&dl).map_err(|e| e.to_string())?;
    let base = format!("https://release.files.ghostty.org/libghostty-vt/{v}");
    let src_tgz = dl.join(format!("libghostty-vt-{v}.tar.gz"));
    let deps_tgz = dl.join(format!("libghostty-vt-{v}-deps.tar.gz"));
    download(&format!("{base}/libghostty-vt-{v}.tar.gz"), &src_tgz, GHOSTTY_VT_SHA256)?;
    download(&format!("{base}/libghostty-vt-{v}-deps.tar.gz"), &deps_tgz, GHOSTTY_VT_DEPS_SHA256)?;

    // 展開し直す（前のビルドの残りを使わない）。OS ごとに分ける（共有したフォルダで同時に作っても混ざらない）。
    // 名前は短くする: Windows では、ビルドの途中で動かす道具のパスが 260 文字の上限を超えると失敗する
    // （.zig-cache の下の exe を、依存のフォルダからの相対パスで呼ぶ）
    let build = work.join(format!("b-{}", std::env::consts::OS));
    let _ = std::fs::remove_dir_all(&build);
    std::fs::create_dir_all(&build).map_err(|e| e.to_string())?;
    for (tgz, dir, name) in
        [(&src_tgz, format!("libghostty-vt-{v}"), "src"), (&deps_tgz, format!("libghostty-vt-{v}-deps"), "deps")]
    {
        run(Command::new(system_tool("tar")).arg("-xzf").arg(tgz).arg("-C").arg(&build))?;
        std::fs::rename(build.join(&dir), build.join(name)).map_err(|e| format!("{dir} を {name} にできない: {e}"))?;
    }

    // Zig のキャッシュは新しい空のものにする（PACKAGING-LIBGHOSTTY.md の注意。ほかの Zig のビルドが
    // 残したパッケージがあると --system で失敗することがある）。--system で、取得をせず tarball の依存だけを使う
    let _ = std::fs::remove_dir_all(&prefix);
    let mut cmd = Command::new("zig");
    cmd.arg("build")
        .arg("--prefix")
        .arg(&prefix)
        .arg("--system")
        .arg(build.join("deps"))
        .args(["-Doptimize=ReleaseFast", "-Dcpu=baseline"])
        .env("ZIG_GLOBAL_CACHE_DIR", build.join("zig-cache"))
        .current_dir(build.join("src"));
    if let Some(t) = zig_target() {
        cmd.arg(format!("-Dtarget={t}"));
    }
    run(&mut cmd)?;
    if !lib.exists() {
        return Err(format!("{} ができていない", lib.display()));
    }
    remove_shared(&prefix)?;
    // ソースとキャッシュは大きい（数百 MB）ので消す。tarball は残す（作り直すときに使う）
    let _ = std::fs::remove_dir_all(&build);
    eprintln!("できた: {}", lib.display());
    Ok(())
}
