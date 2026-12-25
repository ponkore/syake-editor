//! 外部コマンドの呼び出し。テキストは引数ではなく標準入力で渡す
//! （Windows のコマンドラインの長さの上限と、引用符の扱いを避けるため）。

use std::fmt;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use syake_i18n::tr;

use syake_protocol::msg::TERM_ENV_VARS;

use crate::Env;

#[derive(Debug)]
pub struct CliError {
    pub op: String,
    pub code: Option<i32>,
    pub message: String,
}

impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.code {
            Some(code) => f.write_str(&tr!(
                "{command} failed (exit code {code}): {message}",
                command = self.op,
                code,
                message = self.message.trim()
            )),
            None => f.write_str(&tr!("{command} failed: {message}", command = self.op, message = self.message.trim())),
        }
    }
}

impl std::error::Error for CliError {}

pub type Result<T> = std::result::Result<T, CliError>;

pub(crate) fn error(op: &str, message: impl Into<String>) -> CliError {
    CliError { op: op.into(), code: None, message: message.into() }
}

pub struct Cli {
    pub program: PathBuf,
    base: Vec<String>,
    env: Env,
}

impl Cli {
    /// `env` はクライアントの端末の環境変数。呼び出すコマンドには、自分（バックエンド）の端末の
    /// 環境変数の代わりにこれを渡す（バックエンドを起動した端末と、クライアントの端末は違うことがある）
    pub fn new(program: PathBuf, base: &[&str], env: &Env) -> Self {
        Self { program, base: base.iter().map(|s| s.to_string()).collect(), env: env.clone() }
    }

    /// `op` はエラーの表示に使う名前。
    pub fn run(&self, op: &str, args: &[String], stdin: Option<&[u8]>) -> Result<String> {
        let mut cmd = Command::new(&self.program);
        cmd.args(&self.base).args(args);
        for k in TERM_ENV_VARS {
            cmd.env_remove(k);
        }
        cmd.envs(&self.env);
        cmd.stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() });
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
        #[cfg(windows)]
        {
            // バックエンドはコンソールを持たないので、コンソールのウィンドウが開かないようにする
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = cmd.spawn().map_err(|e| {
            error(op, tr!("Cannot start {program}: {error}", program = self.program.display(), error = e))
        })?;
        let writer = stdin.map(|data| {
            let mut pipe = child.stdin.take().expect("stdin は piped");
            let data = data.to_vec();
            std::thread::spawn(move || {
                let _ = pipe.write_all(&data);
            })
        });
        let out = child.wait_with_output().map_err(|e| error(op, e.to_string()))?;
        if let Some(w) = writer {
            let _ = w.join();
        }
        if !out.status.success() {
            let mut message = String::from_utf8_lossy(&out.stderr).into_owned();
            if message.trim().is_empty() {
                message = String::from_utf8_lossy(&out.stdout).into_owned();
            }
            return Err(CliError { op: op.into(), code: out.status.code(), message });
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    /// クライアントの端末の環境変数
    pub fn var(&self, k: &str) -> Option<&str> {
        self.env.get(k).map(String::as_str).filter(|s| !s.is_empty())
    }
}

pub fn args(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| s.to_string()).collect()
}

/// sh に渡す 1 つの語として囲む（tmux はコマンドを `sh -c` で実行する。拡張の `shell-quote` も使う）
pub fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

pub(crate) fn json(op: &str, out: &str) -> Result<serde_json::Value> {
    serde_json::from_str(out).map_err(|e| error(op, tr!("Cannot parse the JSON: {error}", error = e)))
}
