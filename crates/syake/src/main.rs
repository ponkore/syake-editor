//! syake: 実行ファイルは 1 つにし、サブコマンドで役割を分ける（docs/concept-r4.md §4-8）。

mod cli;

use std::process::ExitCode;

use cli::Command;
use syake_i18n::tr;
use syake_protocol::project::Project;

fn main() -> ExitCode {
    // 訳は、初めて文を出すときに読む（バックエンドは、設定を読んだときに決め直す）
    syake_i18n::set_loader(|| {
        use syake_protocol::dirs;
        // --no-init なら、環境の言語だけで決める（無いフォルダを渡す）
        syake_i18n::Catalog::for_config(&if dirs::no_init() {
            dirs::state_dir().join("no-init")
        } else {
            dirs::config_dir()
        })
    });
    let parsed = cli::split_options(std::env::args_os().skip(1)).and_then(|(opts, rest)| {
        if !opts.is_default() {
            set_options(&opts)?;
        }
        cli::parse(rest)
    });
    let cmd = match parsed {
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

/// 設定を変えるオプションを、環境変数にする（クライアントと、そこから起動するバックエンドの両方が読む）。どれかを
/// 付けたら、環境から受け継いだものは使わない
fn set_options(opts: &cli::Options) -> Result<(), String> {
    let mut names = Vec::new();
    // SAFETY: main の始めで、ほかのスレッドはまだ無い
    unsafe {
        if opts.no_init {
            names.push("--no-init".to_string());
            std::env::set_var("SYAKE_NO_INIT", "1");
        } else {
            std::env::remove_var("SYAKE_NO_INIT");
        }
        if let Some(dir) = &opts.config_dir {
            let dir = dir
                .canonicalize()
                .ok()
                .filter(|d| d.is_dir())
                .map(|d| syake_protocol::project::simplify(&d))
                .ok_or_else(|| tr!("There is no folder named {path}", path = dir.display()))?;
            names.push(format!("--config-dir={}", dir.display()));
            std::env::set_var("SYAKE_CONFIG_DIR", dir);
        }
        std::env::set_var("SYAKE_INSTANCE", names.join(" "));
    }
    Ok(())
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
        Command::Client { files, wait, edit, preview } => {
            syake_client::run(syake_client::Options { files, wait, edit, preview }, &exe()?)
        }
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
