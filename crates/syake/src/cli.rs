//! 引数の解釈（docs/concept-r4.md §4-8）。
//!
//! サブコマンドは最初の引数だけで判定する。`list` などと同じ名前のファイルを開くときは
//! `syake -- list` か `syake ./list` とする。

use std::ffi::OsString;
use std::path::PathBuf;

#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    /// `syake [--wait] [ファイル...]`
    Client {
        files: Vec<PathBuf>,
        wait: bool,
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

pub const USAGE: &str = "\
使い方:
  syake [ファイル...]          ファイルを開く（バックエンドが無ければ起動する）
  syake --wait ファイル...     $EDITOR として、編集が終わる（C-x #）まで待つ。
                               取りやめる（M-x server-edit-abort）と終了コードは 1
  syake start                  このプロジェクトのバックエンドを起動しておく
  syake list                   動いているバックエンドの一覧（自身とバックエンドのプロトコルの版も）
  syake kill                   このプロジェクトのバックエンドを止める
  syake kill-all               すべてのバックエンドを止める
  syake mcp                    標準入出力の MCP サーバー
  syake --help | --version

サブコマンドと同じ名前のファイルを開くときは `syake -- list` のようにする。";

pub fn parse<I: IntoIterator<Item = OsString>>(args: I) -> Result<Command, String> {
    let args: Vec<OsString> = args.into_iter().collect();
    let sub = args.first().and_then(|a| a.to_str());
    let rest = &args[args.len().min(1)..];
    let simple = |cmd: Command| {
        if rest.is_empty() { Ok(cmd) } else { Err(format!("{} は引数を取りません", sub.unwrap_or_default())) }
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
        _ => Err("backend には --project DIR か --no-project を指定してください".into()),
    }
}

fn parse_exec_env(rest: &[OsString]) -> Result<Command, String> {
    let sep = rest.iter().position(|a| a == "--").ok_or("exec-env には -- とプログラムを指定してください")?;
    let env = rest[..sep]
        .iter()
        .map(|a| {
            let s = a.to_str().ok_or("exec-env の環境変数は UTF-8 で")?;
            let (k, v) = s.split_once('=').filter(|(k, _)| !k.is_empty()).ok_or(format!("名前=値 でない: {s}"))?;
            Ok((OsString::from(k), OsString::from(v)))
        })
        .collect::<Result<Vec<_>, String>>()?;
    let command = rest[sep + 1..].to_vec();
    if command.is_empty() {
        return Err("exec-env の -- の後ろにプログラムを指定してください".into());
    }
    Ok(Command::ExecEnv { env, command })
}

fn parse_client(args: &[OsString]) -> Result<Command, String> {
    let mut files = Vec::new();
    let mut wait = false;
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
            Some(s) if s.starts_with('-') && s != "-" => return Err(format!("知らないオプション: {s}")),
            _ => files.push(PathBuf::from(a)),
        }
    }
    if wait && files.is_empty() {
        return Err("--wait には開くファイルを指定してください".into());
    }
    Ok(Command::Client { files, wait })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(args: &[&str]) -> Result<Command, String> {
        parse(args.iter().map(OsString::from))
    }

    fn client(files: &[&str], wait: bool) -> Command {
        Command::Client { files: files.iter().map(PathBuf::from).collect(), wait }
    }

    #[test]
    fn クライアント() {
        assert_eq!(p(&[]), Ok(client(&[], false)));
        assert_eq!(p(&["a.rs", "b.rs"]), Ok(client(&["a.rs", "b.rs"], false)));
        assert_eq!(p(&["--wait", "a.rs"]), Ok(client(&["a.rs"], true)));
        assert_eq!(p(&["a.rs", "--wait"]), Ok(client(&["a.rs"], true)));
        assert!(p(&["--wait"]).is_err());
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
    fn ヘルプと版() {
        assert_eq!(p(&["--help"]), Ok(Command::Help));
        assert_eq!(p(&["-h"]), Ok(Command::Help));
        assert_eq!(p(&["--version"]), Ok(Command::Version));
        assert_eq!(p(&["a.rs", "-V"]), Ok(Command::Version));
    }
}
