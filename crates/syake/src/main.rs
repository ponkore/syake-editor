//! syake: 実行ファイルは 1 つにし、サブコマンドで役割を分ける（docs/concept-r4.md §4-8）。

mod cli;

use std::process::ExitCode;

use cli::Command;
use syake_i18n::tr;
use syake_protocol::project::Project;

fn main() -> ExitCode {
    // 訳は、初めて文を出すときに読む（バックエンドは、設定を読んだときに決め直す）
    syake_i18n::set_loader(|| syake_i18n::Catalog::for_config(&syake_protocol::dirs::config_dir()));
    let cmd = match cli::parse(std::env::args_os().skip(1)) {
        Ok(c) => c,
        Err(msg) => {
            eprintln!("syake: {msg}");
            eprintln!("{}", tr!("See syake --help"));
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
            println!("{}", cli::usage());
            Ok(())
        }
        Command::Version => {
            println!("{}", syake_client::version_text());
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
        Command::ExecEnv { env, command } => exec_env(env, command),
    }
}

/// 環境変数を足してプログラムを動かす（Unix では置き換わり、ほかでは終わるまで待って同じ終了コードで終わる）
fn exec_env(
    env: Vec<(std::ffi::OsString, std::ffi::OsString)>,
    command: Vec<std::ffi::OsString>,
) -> std::io::Result<()> {
    let (program, args) = command.split_first().expect("cli が確かめた");
    let mut cmd = std::process::Command::new(program);
    cmd.args(args).envs(env);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        Err(cmd.exec())
    }
    #[cfg(not(unix))]
    {
        let status = cmd.status()?;
        std::process::exit(status.code().unwrap_or(1));
    }
}
