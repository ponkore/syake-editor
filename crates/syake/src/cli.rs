//! 引数の解釈（docs/concept-r4.md §4-8）。
//!
//! サブコマンドは最初の引数だけで判定する。`list` などと同じ名前のファイルを開くときは
//! `syake -- list` か `syake ./list` とする。

use std::ffi::OsString;
use std::path::PathBuf;

use syake_i18n::tr;

#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    /// `syake [--wait | --edit | --preview] [ファイル...]`
    Client {
        files: Vec<PathBuf>,
        wait: bool,
        edit: bool,
        preview: bool,
    },
    /// `syake backend --project DIR` / `syake backend --no-project`（内部用）。None はプロジェクトなし
    Backend {
        project: Option<PathBuf>,
    },
    Start,
    List,
    Kill,
    KillAll,
    Mcp,
    /// `syake exec-env 名前=値 … -- プログラム 引数…`（内部用）。環境変数を足してプログラムを動かす
    /// （環境変数を渡す手段の無い端末で、ファイラーに YAZI_CONFIG_HOME などを渡すため）
    ExecEnv {
        env: Vec<(OsString, OsString)>,
        command: Vec<OsString>,
    },
    Help,
    Version,
}

/// 設定を変えるオプション（どのサブコマンドの前にも書ける）。付けると、ふだんとは別のバックエンドになる
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Options {
    /// config.toml と init.scm（プロジェクトの .syake/ のものも）を読まない
    pub no_init: bool,
    /// 設定のフォルダ
    pub config_dir: Option<PathBuf>,
}

impl Options {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// 引数から [`Options`] を取り出し、残りを返す（`--` の後ろは見ない）。内部用のサブコマンドの引数には触らない
pub fn split_options<I: IntoIterator<Item = OsString>>(args: I) -> Result<(Options, Vec<OsString>), String> {
    let mut opts = Options::default();
    let mut rest = Vec::new();
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        let internal = rest.is_empty() && (a == "backend" || a == "exec-env");
        if internal || a == "--" {
            rest.push(a);
            rest.extend(it);
            break;
        }
        match a.to_str() {
            Some("--no-init") => opts.no_init = true,
            Some("--config-dir") => {
                opts.config_dir = Some(it.next().ok_or_else(|| tr!("--config-dir needs a folder"))?.into());
            }
            Some(s) if s.starts_with("--config-dir=") => {
                let dir = &s["--config-dir=".len()..];
                if dir.is_empty() {
                    return Err(tr!("--config-dir needs a folder"));
                }
                opts.config_dir = Some(dir.into());
            }
            _ => rest.push(a),
        }
    }
    Ok((opts, rest))
}

/// 使い方（書き方、説明の原文）。説明の改行の後は、説明の桁にそろえる
const USAGE: &[(&str, &str)] = &[
    ("syake [FILE...]", "Open files (starts the backend if it is not running)"),
    (
        "syake --wait FILE...",
        "As $EDITOR: wait until the editing is done (C-x #).\nThe exit code is 1 if it is aborted (M-x server-edit-abort)",
    ),
    ("syake --edit FILE...", "Like --wait, but in M-x vterm and M-x shell, opens the files in the syake around it"),
    (
        "syake --preview FILE...",
        "Open files and show the preview in the whole screen (Markdown, AsciiDoc, LaTeX and Org)",
    ),
    ("syake start", "Start the backend of this project"),
    ("syake list", "List the running backends (with the protocol versions of this syake and the backends)"),
    ("syake kill", "Stop the backend of this project"),
    ("syake kill-all", "Stop all the backends"),
    ("syake mcp", "MCP server on the standard input and output"),
    (
        "--no-init",
        "Do not read config.toml or init.scm (nor those in .syake/ of the project).\nUses a separate backend, so running ones are not affected",
    ),
    (
        "--config-dir=DIR",
        "Read the settings and the extensions from this folder (also in a separate backend).\nThese two also go before start, kill and mcp",
    ),
    ("syake --help | --version", "Show this help, or the version"),
];

pub fn usage() -> String {
    let mut out = tr!("Usage:") + "\n";
    for (syntax, doc) in USAGE {
        for (i, line) in syake_i18n::text(doc).lines().enumerate() {
            out.push_str(&format!("  {:<26} {line}\n", if i == 0 { syntax } else { "" }));
        }
    }
    out + "\n" + &tr!("To open a file that has the name of a subcommand, write it like `syake -- list`.")
}

pub fn parse<I: IntoIterator<Item = OsString>>(args: I) -> Result<Command, String> {
    let args: Vec<OsString> = args.into_iter().collect();
    let sub = args.first().and_then(|a| a.to_str());
    let rest = &args[args.len().min(1)..];
    let simple = |cmd: Command| {
        if rest.is_empty() {
            Ok(cmd)
        } else {
            Err(tr!("{command} takes no arguments", command = sub.unwrap_or_default()))
        }
    };
    match sub {
        Some("start") => simple(Command::Start),
        Some("list") => simple(Command::List),
        Some("kill") => simple(Command::Kill),
        Some("kill-all") => simple(Command::KillAll),
        Some("mcp") => simple(Command::Mcp),
        Some("backend") => parse_backend(rest),
        Some("exec-env") => parse_exec_env(rest),
        _ => parse_client(&args),
    }
}

fn parse_backend(rest: &[OsString]) -> Result<Command, String> {
    match rest {
        [flag, dir] if flag == "--project" => Ok(Command::Backend { project: Some(PathBuf::from(dir)) }),
        [flag] if flag == "--no-project" => Ok(Command::Backend { project: None }),
        _ => Err(tr!("backend needs --project DIR or --no-project")),
    }
}

fn parse_exec_env(rest: &[OsString]) -> Result<Command, String> {
    let sep = rest.iter().position(|a| a == "--").ok_or_else(|| tr!("exec-env needs -- and a program"))?;
    let env = rest[..sep]
        .iter()
        .map(|a| {
            let s = a.to_str().ok_or_else(|| tr!("The environment variables of exec-env must be UTF-8"))?;
            let (k, v) = s
                .split_once('=')
                .filter(|(k, _)| !k.is_empty())
                .ok_or_else(|| tr!("Not NAME=VALUE: {text}", text = s))?;
            Ok((OsString::from(k), OsString::from(v)))
        })
        .collect::<Result<Vec<_>, String>>()?;
    let command = rest[sep + 1..].to_vec();
    if command.is_empty() {
        return Err(tr!("exec-env needs a program after --"));
    }
    Ok(Command::ExecEnv { env, command })
}

fn parse_client(args: &[OsString]) -> Result<Command, String> {
    let mut files = Vec::new();
    let mut wait = false;
    let mut edit = false;
    let mut preview = false;
    let mut only_files = false;
    for a in args {
        if only_files {
            files.push(PathBuf::from(a));
            continue;
        }
        match a.to_str() {
            Some("--") => only_files = true,
            Some("-h" | "--help") => return Ok(Command::Help),
            Some("-V" | "--version") => return Ok(Command::Version),
            Some("--wait") => wait = true,
            Some("--edit") => edit = true,
            Some("--preview") => preview = true,
            Some(s) if s.starts_with('-') && s != "-" => return Err(tr!("Unknown option: {option}", option = s)),
            _ => files.push(PathBuf::from(a)),
        }
    }
    if wait && files.is_empty() {
        return Err(tr!("--wait needs files to open"));
    }
    if edit && files.is_empty() {
        return Err(tr!("--edit needs files to open"));
    }
    if preview && files.is_empty() {
        return Err(tr!("--preview needs files to open"));
    }
    if preview && (wait || edit) {
        return Err(tr!("--preview cannot be used with --wait or --edit"));
    }
    Ok(Command::Client { files, wait, edit, preview })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(args: &[&str]) -> Result<Command, String> {
        parse(args.iter().map(OsString::from))
    }

    fn client(files: &[&str], wait: bool) -> Command {
        Command::Client { files: files.iter().map(PathBuf::from).collect(), wait, edit: false, preview: false }
    }

    #[test]
    fn クライアント() {
        assert_eq!(p(&[]), Ok(client(&[], false)));
        assert_eq!(p(&["a.rs", "b.rs"]), Ok(client(&["a.rs", "b.rs"], false)));
        assert_eq!(p(&["--wait", "a.rs"]), Ok(client(&["a.rs"], true)));
        assert_eq!(p(&["a.rs", "--wait"]), Ok(client(&["a.rs"], true)));
        assert!(p(&["--wait"]).is_err());
        let one = |edit, preview| Ok(Command::Client { files: vec!["a".into()], wait: false, edit, preview });
        assert_eq!(p(&["--edit", "a"]), one(true, false));
        assert_eq!(p(&["--preview", "a"]), one(false, true));
        assert!(p(&["--preview"]).is_err() && p(&["--preview", "--wait", "a"]).is_err());
        assert!(p(&["--edit"]).is_err());
        assert!(p(&["--nope"]).is_err());
    }

    #[test]
    fn サブコマンド() {
        assert_eq!(p(&["start"]), Ok(Command::Start));
        assert_eq!(p(&["list"]), Ok(Command::List));
        assert_eq!(p(&["kill"]), Ok(Command::Kill));
        assert_eq!(p(&["kill-all"]), Ok(Command::KillAll));
        assert_eq!(p(&["mcp"]), Ok(Command::Mcp));
        assert!(p(&["list", "x"]).is_err());
        assert_eq!(p(&["backend", "--project", "/p"]), Ok(Command::Backend { project: Some("/p".into()) }));
        assert_eq!(p(&["backend", "--no-project"]), Ok(Command::Backend { project: None }));
        assert!(p(&["backend"]).is_err());
        assert_eq!(
            p(&["exec-env", "A=1", "B=x=y", "--", "yazi", "--chooser-file", "f"]),
            Ok(Command::ExecEnv {
                env: vec![("A".into(), "1".into()), ("B".into(), "x=y".into())],
                command: ["yazi", "--chooser-file", "f"].iter().map(OsString::from).collect(),
            })
        );
        assert!(p(&["exec-env", "A=1"]).is_err());
        assert!(p(&["exec-env", "A=1", "--"]).is_err());
        assert!(p(&["exec-env", "=1", "--", "x"]).is_err());
    }

    #[test]
    fn サブコマンドと同じ名前のファイル() {
        assert_eq!(p(&["--", "list"]), Ok(client(&["list"], false)));
        assert_eq!(p(&["./list"]), Ok(client(&["./list"], false)));
        // 2 番目以降はサブコマンドとみなさない
        assert_eq!(p(&["a.rs", "list"]), Ok(client(&["a.rs", "list"], false)));
        // -- の後ろはオプションとみなさない
        assert_eq!(p(&["--", "--wait"]), Ok(client(&["--wait"], false)));
    }

    #[test]
    fn 設定を変えるオプション() {
        let get = |args: &[&str]| {
            split_options(args.iter().map(OsString::from)).map(|(o, r)| {
                (o.no_init, o.config_dir, r.into_iter().map(|a| a.into_string().unwrap()).collect::<Vec<_>>())
            })
        };
        let rest = |xs: &[&str]| xs.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(get(&["a.rs"]), Ok((false, None, rest(&["a.rs"]))));
        assert_eq!(get(&["--no-init", "a.rs"]), Ok((true, None, rest(&["a.rs"]))));
        assert_eq!(
            get(&["a.rs", "--config-dir=/c", "--wait"]),
            Ok((false, Some("/c".into()), rest(&["a.rs", "--wait"])))
        );
        assert_eq!(get(&["--config-dir", "/c", "kill"]), Ok((false, Some("/c".into()), rest(&["kill"]))));
        assert_eq!(get(&["--", "--no-init"]), Ok((false, None, rest(&["--", "--no-init"]))));
        assert_eq!(
            get(&["exec-env", "A=1", "--", "x", "--no-init"]),
            Ok((false, None, rest(&["exec-env", "A=1", "--", "x", "--no-init"])))
        );
        assert!(get(&["--config-dir"]).is_err() && get(&["--config-dir="]).is_err());
    }

    #[test]
    fn 使い方は説明の桁をそろえる() {
        let en = usage();
        assert!(en.starts_with("Usage:\n  syake [FILE...]            Open files"), "{en}");
        assert!(en.contains("\n                             The exit code is 1"), "{en}");
        assert!(en.lines().all(|l| l.len() <= 120), "{en}");
        let ja = syake_i18n::Catalog::load(syake_i18n::Lang::Ja, None).0;
        let ja = syake_i18n::with(ja, usage);
        assert!(ja.starts_with("使い方:\n  syake [FILE...]            ファイルを開く"), "{ja}");
        assert_eq!(ja.lines().count(), en.lines().count());
    }

    #[test]
    fn ヘルプと版() {
        assert_eq!(p(&["--help"]), Ok(Command::Help));
        assert_eq!(p(&["-h"]), Ok(Command::Help));
        assert_eq!(p(&["--version"]), Ok(Command::Version));
        assert_eq!(p(&["a.rs", "-V"]), Ok(Command::Version));
    }
}
