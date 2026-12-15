//! syake: 実行ファイルは 1 つにし、サブコマンドで役割を分ける（docs/concept-r4.md §4-8）。

mod cli;

use std::process::ExitCode;

use cli::Command;
use syake_protocol::project::Project;

fn main() -> ExitCode {
    let cmd = match cli::parse(std::env::args_os().skip(1)) {
        Ok(c) => c,
        Err(msg) => {
            eprintln!("syake: {msg}");
            eprintln!("詳しくは syake --help");
            return ExitCode::from(2);
        }
    };
    match run(cmd) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("syake: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run(cmd: Command) -> std::io::Result<()> {
    // バックエンドとして起動する実行ファイル（自分自身）
    let exe = || std::env::current_exe();
    match cmd {
        Command::Help => {
            println!("{}", cli::USAGE);
            Ok(())
        }
        Command::Version => {
            println!("syake {}（プロトコル {}）", syake_protocol::APP_VERSION, syake_protocol::PROTO_VERSION);
            Ok(())
        }
        Command::Client { files, wait } => syake_client::run(syake_client::Options { files, wait }, &exe()?),
        // ルートはクライアントが検出して渡す。ここでは検出し直さない
        Command::Backend { project } => syake_backend::run(project.map_or(Project::None, Project::Root)),
        Command::Start => syake_client::start(&exe()?),
        Command::List => syake_client::list(),
        Command::Kill => syake_client::kill(false),
        Command::KillAll => syake_client::kill(true),
        Command::Mcp => syake_client::mcp(),
    }
}
