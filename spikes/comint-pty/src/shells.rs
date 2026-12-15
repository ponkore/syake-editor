//! 検証するシェルの起動方法と、シナリオで送るコマンド。
//!
//! 「統合あり」は、シェルが OSC 133（プロンプト・入力・出力の境界）を出すように設定して起動する。
//! 「そのまま」（`--as-is`）は、利用者のふだんの設定のまま起動する（OSC 133 が出るかどうかはシェル次第）。

use std::ffi::OsString;
use std::path::PathBuf;

pub struct Commands {
    /// (コマンド, 出力に含まれるはずの文字列)
    pub echo_ascii: (String, String),
    pub echo_japanese: (String, String),
    pub echo_ambiguous: (String, String),
    /// 赤い文字で "RED" を出すコマンド
    pub color: Option<String>,
    pub long_line: (String, String),
    /// 終了コード 3 で終わるコマンド
    pub fail: String,
    /// 30 秒ほどかかるコマンド（Ctrl-C で止める）
    pub sleep: String,
    /// 1〜3000 を 1 行ずつ出すコマンド
    pub many_lines: String,
    pub exit: String,
}

pub struct ShellSpec {
    pub name: String,
    pub argv: Vec<OsString>,
    pub env: Vec<(OsString, Option<OsString>)>,
    pub integrated: bool,
    /// 終了コードを OSC 133;D で知らせるか（cmd / nyagos のプロンプトでは知らせられない）
    pub reports_exit_code: bool,
    pub cmds: Commands,
}

fn shell_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("shell")
}

const LONG: &str = "abcdefghij";

fn long_text() -> String {
    LONG.repeat(25)
}

fn unix_cmds() -> Commands {
    Commands {
        echo_ascii: ("echo hello".into(), "hello".into()),
        echo_japanese: ("echo 日本語テスト".into(), "日本語テスト".into()),
        echo_ambiguous: ("echo ①★※─○".into(), "①★※─○".into()),
        color: Some(r"printf '\033[31mRED\033[0m\n'".into()),
        long_line: (format!("echo {}", long_text()), long_text()),
        fail: "(exit 3)".into(),
        sleep: "sleep 30".into(),
        many_lines: "seq 1 3000".into(),
        exit: "exit".into(),
    }
}

fn windows_cmds(cmd_style_loop: bool) -> Commands {
    let many = if cmd_style_loop {
        "for /l %i in (1,1,3000) do @echo %i".to_string()
    } else {
        r#"cmd /c "for /l %i in (1,1,3000) do @echo %i""#.to_string()
    };
    Commands {
        echo_ascii: ("echo hello".into(), "hello".into()),
        echo_japanese: ("echo 日本語テスト".into(), "日本語テスト".into()),
        echo_ambiguous: ("echo ①★※─○".into(), "①★※─○".into()),
        color: None,
        long_line: (format!("echo {}", long_text()), long_text()),
        fail: "cmd /c exit 3".into(),
        sleep: "ping -n 30 127.0.0.1".into(),
        many_lines: many,
        exit: "exit".into(),
    }
}

/// cmd.exe / nyagos のプロンプトに OSC 133 を入れる（$e は ESC）。終了コードは知らせられない
const CMD_PROMPT: &str = r"$e]133;D$e\$e]133;A$e\$P$G$e]133;B$e\";

impl ShellSpec {
    pub fn default_name() -> &'static str {
        if cfg!(windows) { "pwsh" } else { "zsh" }
    }

    pub fn new(name: &str, as_is: bool) -> Option<ShellSpec> {
        let dir = shell_dir();
        let integrated = !as_is;
        let s = |v: &[&str]| v.iter().map(OsString::from).collect::<Vec<_>>();
        let (argv, env, reports_exit_code, cmds): (Vec<OsString>, Vec<(OsString, Option<OsString>)>, bool, Commands) = match name {
            "zsh" => {
                let env = if integrated { vec![("ZDOTDIR".into(), Some(dir.join("zsh").into_os_string()))] } else { vec![] };
                (s(&["zsh", "-i"]), env, true, unix_cmds())
            }
            "bash" => {
                let argv = if integrated {
                    vec!["bash".into(), "--noprofile".into(), "--rcfile".into(), dir.join("bashrc").into_os_string(), "-i".into()]
                } else {
                    s(&["bash", "-i"])
                };
                (argv, vec![], true, unix_cmds())
            }
            "pwsh" | "powershell" => {
                let exe = if name == "pwsh" { "pwsh" } else { "powershell" };
                let argv = if integrated {
                    vec![
                        exe.into(),
                        "-NoLogo".into(),
                        "-NoProfile".into(),
                        "-NoExit".into(),
                        "-File".into(),
                        dir.join("integration.ps1").into_os_string(),
                    ]
                } else {
                    s(&[exe, "-NoLogo"])
                };
                let mut c = windows_cmds(false);
                c.color = Some("Write-Host RED -ForegroundColor Red".into());
                c.many_lines = "1..3000".into();
                c.sleep = "Start-Sleep 30".into();
                (argv, vec![], true, c)
            }
            "cmd" => {
                let env = if integrated { vec![("PROMPT".into(), Some(CMD_PROMPT.into()))] } else { vec![] };
                (s(&["cmd.exe"]), env, false, windows_cmds(true))
            }
            "nyagos" => {
                // --norc: ~/.nyagos などを読まない（プロンプトを PROMPT 環境変数で決める）
                let (argv, env) = if integrated {
                    (s(&["nyagos", "--norc"]), vec![("PROMPT".into(), Some(CMD_PROMPT.into()))])
                } else {
                    (s(&["nyagos"]), vec![])
                };
                (argv, env, false, windows_cmds(false))
            }
            _ => return None,
        };
        Some(ShellSpec { name: name.into(), argv, env, integrated, reports_exit_code: integrated && reports_exit_code, cmds })
    }
}
