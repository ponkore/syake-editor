//! 測るエディタの定義と、実行ファイルの見つけ方。
//!
//! syake はこのリポジトリの `target/release/syake` を測る。比べるための vim / neovim / helix は、
//! `--compare` を付けたときだけ測る（起動の引数などは spikes/editor-baseline/ と同じ）。
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Vim,
    Nvim,
    Helix,
    /// syake。バックエンドが起動していない状態から
    SyakeCold,
    /// syake。バックエンドが起動済みの状態から
    SyakeWarm,
}

impl Kind {
    pub fn is_syake(self) -> bool {
        matches!(self, Kind::SyakeCold | Kind::SyakeWarm)
    }
}

pub struct Editor {
    pub kind: Kind,
    pub name: &'static str,
    pub program: PathBuf,
    pub version: String,
    pub env: Vec<(String, String)>,
    /// ハイライトするか（しないものはハイライトの時間を測らない）
    pub highlights: bool,
}

/// キー操作。複数の要素は、間を空けて順に送る（ESC の直後の文字が Alt と解釈されないように）
pub struct Keys {
    pub open_line: &'static [&'static [u8]],
    pub top: &'static [&'static [u8]],
    pub end: &'static [&'static [u8]],
    pub page_down: &'static [u8],
    pub quit: &'static [&'static [u8]],
    pub leave_insert: &'static [&'static [u8]],
}

impl Editor {
    pub fn args(&self, file: &Path, empty_config: &Path) -> Vec<String> {
        let f = file.display().to_string();
        match self.kind {
            Kind::Vim | Kind::Nvim => vec!["--clean".into(), "-n".into(), f],
            Kind::Helix => vec!["-c".into(), empty_config.display().to_string(), f],
            Kind::SyakeCold | Kind::SyakeWarm => vec![f],
        }
    }

    pub fn keys(&self) -> Keys {
        match self.kind {
            Kind::Vim | Kind::Nvim => Keys {
                open_line: &[b"o"],
                top: &[b"gg"],
                end: &[b"G"],
                page_down: b"\x06",
                quit: &[b"\x1b", b":qa!\r"],
                leave_insert: &[b"\x1b"],
            },
            Kind::Helix => Keys {
                open_line: &[b"o"],
                top: &[b"gg"],
                end: &[b"ge"],
                page_down: b"\x06",
                quit: &[b"\x1b", b":q!\r"],
                leave_insert: &[b"\x1b"],
            },
            Kind::SyakeCold | Kind::SyakeWarm => Keys {
                // C-e で行末へ、Enter で改行
                open_line: &[b"\x05", b"\r"],
                // M-< / M->（ESC と文字を 1 回で送る）
                top: &[b"\x1b<"],
                end: &[b"\x1b>"],
                page_down: b"\x16",
                // C-x C-c はクライアントだけが終わる（バックエンドは残る）
                quit: &[b"\x18\x03"],
                leave_insert: &[],
            },
        }
    }
}

pub fn exe(name: &str) -> String {
    if cfg!(windows) { format!("{name}.exe") } else { name.to_string() }
}

pub fn which(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|d| d.join(exe(name))).find(|p| p.is_file())
}

fn first_existing(cands: impl IntoIterator<Item = PathBuf>) -> Option<PathBuf> {
    cands.into_iter().find(|p| p.is_file())
}

/// `C:\Program Files\Vim\vim91\vim.exe` のように、版の入ったフォルダの下を探す
fn glob_dir(base: &Path, prefix: &str, rest: &str) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(base)
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.file_name().to_string_lossy().starts_with(prefix))
                .map(|e| e.path().join(rest))
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v.reverse();
    v
}

pub fn version_of(program: &Path, env: &[(String, String)]) -> String {
    let mut c = Command::new(program);
    c.arg("--version");
    for (k, v) in env {
        c.env(k, v);
    }
    match c.output() {
        Ok(o) => String::from_utf8_lossy(&o.stdout).lines().next().unwrap_or("").trim().to_string(),
        Err(e) => format!("（--version に失敗: {e}）"),
    }
}

pub struct Overrides {
    pub vim: Option<PathBuf>,
    pub nvim: Option<PathBuf>,
    pub hx: Option<PathBuf>,
    pub syake: Option<PathBuf>,
}

/// syake の実行ファイル（既定はリポジトリの target/release）
pub fn syake_program(repo: &Path, o: &Overrides) -> Option<PathBuf> {
    o.syake.clone().or_else(|| {
        let dir = std::env::var_os("CARGO_TARGET_DIR").map(PathBuf::from).unwrap_or_else(|| repo.join("target"));
        first_existing([dir.join("release").join(exe("syake"))])
    })
}

/// 文法のライブラリ（Rust）が syake の隣にあるか
pub fn has_rust_grammar(program: &Path) -> bool {
    let name = if cfg!(windows) {
        "syake_grammar_rust.dll"
    } else if cfg!(target_os = "macos") {
        "libsyake_grammar_rust.dylib"
    } else {
        "libsyake_grammar_rust.so"
    };
    program.parent().is_some_and(|d| d.join(name).is_file())
}

/// エディタを探す。見つからないものは除く（理由を notes に書く）
pub fn discover(
    here: &Path,
    repo: &Path,
    o: &Overrides,
    syake_env: &[(String, String)],
    compare: bool,
    notes: &mut Vec<String>,
) -> Vec<Editor> {
    let mut out = Vec::new();

    match syake_program(repo, o) {
        Some(p) => {
            let hl = has_rust_grammar(&p);
            if !hl {
                notes.push("syake の隣に文法のライブラリが無いので、ハイライトは測らない（ルートで cargo build --release する）".into());
            }
            let version = version_of(&p, syake_env);
            for (kind, name) in
                [(Kind::SyakeCold, "syake（バックエンド無し）"), (Kind::SyakeWarm, "syake（バックエンド有り）")]
            {
                out.push(Editor {
                    kind,
                    name,
                    program: p.clone(),
                    version: version.clone(),
                    env: syake_env.to_vec(),
                    highlights: hl,
                });
            }
        }
        None => {
            notes.push("syake が見つからない（ルートで cargo build --release する。--syake でパスを渡せる）".into())
        }
    }
    if !compare {
        return out;
    }

    let o = &Overrides {
        vim: o.vim.clone().or_else(|| which("vim")).map(|p| resolve_shim(&p)),
        nvim: o.nvim.clone().map(|p| resolve_shim(&p)),
        hx: o.hx.clone().or_else(|| which("hx")).map(|p| resolve_shim(&p)),
        syake: None,
    };
    let pf = std::env::var_os("ProgramFiles").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Program Files"));

    // vim
    let vim = o.vim.clone().or_else(|| first_existing(glob_dir(&pf.join("Vim"), "vim", "vim.exe")));
    match vim {
        Some(p) => out.push(Editor {
            kind: Kind::Vim,
            name: "vim",
            version: version_of(&p, &[]),
            program: p,
            env: vec![],
            highlights: true,
        }),
        None => notes.push("vim が見つからない（--vim でパスを渡せる）".into()),
    }

    // neovim（spikes/editor-baseline/.tools のものも探す）
    let tools = here.join("../../spikes/editor-baseline/.tools");
    let nvim = o.nvim.clone().or_else(|| {
        let cands: Vec<PathBuf> = if cfg!(windows) {
            vec![tools.join("nvim-win64/bin/nvim.exe"), pf.join("Neovim/bin/nvim.exe")]
        } else if cfg!(target_os = "macos") {
            vec![tools.join(format!(
                "nvim-macos-{}/bin/nvim",
                if cfg!(target_arch = "aarch64") { "arm64" } else { "x86_64" }
            ))]
        } else {
            vec![tools.join("nvim-linux-x86_64/bin/nvim")]
        };
        first_existing(cands).or_else(|| which("nvim").map(|p| resolve_shim(&p)))
    });
    match nvim {
        Some(p) => out.push(Editor {
            kind: Kind::Nvim,
            name: "neovim",
            version: version_of(&p, &[]),
            program: p,
            env: vec![],
            highlights: true,
        }),
        None => notes.push("neovim が見つからない（--nvim でパスを渡せる）".into()),
    }

    // helix
    match o.hx.clone() {
        Some(p) => {
            let (program, mut env) = resolve_helix_wrapper(&p);
            // rust-analyzer があると LSP を起動してしまうので、PATH から外す（素の状態を測る）
            env.push(("PATH".into(), path_without("rust-analyzer")));
            // 利用者の設定を読まないようにする（Unix の XDG。config.toml は -c で空のものを渡す）
            env.push(("XDG_CONFIG_HOME".into(), here.join("data/xdg-config").display().to_string()));
            let version = version_of(&program, &env);
            out.push(Editor { kind: Kind::Helix, name: "helix", version, program, env, highlights: true });
        }
        None => notes.push("helix が見つからない（--hx でパスを渡せる）".into()),
    }
    out
}

/// scoop の shim（`vim.exe` と、その横の `vim.shim`）は、本体を子のプロセスとして起動する。
/// 起動の時間とメモリに shim の分が入らないよう、`.shim` に書かれた本体を直接使う
fn resolve_shim(p: &Path) -> PathBuf {
    let shim = p.with_extension("shim");
    let Ok(text) = std::fs::read_to_string(&shim) else { return p.to_path_buf() };
    for line in text.lines() {
        if let Some(rest) = line.trim().strip_prefix("path") {
            let v = rest.trim_start().trim_start_matches('=').trim().trim_matches('"');
            let real = PathBuf::from(v);
            if real.is_file() {
                return real;
            }
        }
    }
    p.to_path_buf()
}

/// Homebrew の hx は HELIX_RUNTIME を設定して本体を exec するシェルスクリプト。
/// シェルの起動の時間を含めないよう、本体を直接起動する
fn resolve_helix_wrapper(p: &Path) -> (PathBuf, Vec<(String, String)>) {
    let real = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let Ok(text) = std::fs::read_to_string(&real) else { return (p.to_path_buf(), vec![]) };
    if !text.starts_with("#!") {
        return (p.to_path_buf(), vec![]);
    }
    let runtime = text.split("HELIX_RUNTIME:-").nth(1).and_then(|s| s.split('}').next()).map(|s| s.to_string());
    let bin = text.split("exec \"").nth(1).and_then(|s| s.split('"').next()).map(PathBuf::from);
    match (bin, runtime) {
        (Some(b), Some(r)) if b.is_file() => (b, vec![("HELIX_RUNTIME".into(), r)]),
        _ => (p.to_path_buf(), vec![]),
    }
}

fn path_without(tool: &str) -> String {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let dirs: Vec<PathBuf> = std::env::split_paths(&path).filter(|d| !d.join(exe(tool)).exists()).collect();
    std::env::join_paths(dirs).map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scoop_の_shim_は本体にする() {
        let d = std::env::temp_dir().join(format!("syake-bench-shim-{}", std::process::id()));
        std::fs::create_dir_all(d.join("apps/vim/current")).unwrap();
        let real = d.join("apps/vim/current/vim.exe");
        std::fs::write(&real, "").unwrap();
        let shim = d.join("vim.exe");
        std::fs::write(&shim, "").unwrap();
        std::fs::write(d.join("vim.shim"), format!("path = \"{}\"\n", real.display())).unwrap();
        assert_eq!(resolve_shim(&shim), real);
        // .shim が無ければそのまま
        let plain = d.join("hx.exe");
        std::fs::write(&plain, "").unwrap();
        assert_eq!(resolve_shim(&plain), plain);
        std::fs::remove_dir_all(&d).unwrap();
    }
}
