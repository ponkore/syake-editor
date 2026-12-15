//! 外部コマンドの呼び出し。テキストは引数ではなく標準入力で渡す
//! （Windows のコマンドラインの長さの上限と、引用符の扱いを避けるため）。

use std::collections::BTreeMap;
use std::fmt;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Debug)]
pub struct CliError {
    pub op: String,
    pub code: Option<i32>,
    pub message: String,
}

impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.code {
            Some(c) => write!(f, "{} が失敗（終了コード {}）: {}", self.op, c, self.message.trim()),
            None => write!(f, "{} が失敗: {}", self.op, self.message.trim()),
        }
    }
}

impl std::error::Error for CliError {}

pub type Result<T> = std::result::Result<T, CliError>;

pub struct Cli {
    pub program: PathBuf,
    base: Vec<String>,
    times: Mutex<BTreeMap<String, Vec<Duration>>>,
}

impl Cli {
    pub fn new(program: PathBuf, base: &[&str]) -> Self {
        Self {
            program,
            base: base.iter().map(|s| s.to_string()).collect(),
            times: Mutex::new(BTreeMap::new()),
        }
    }

    /// `op` は所要時間の集計に使う名前。
    pub fn run(&self, op: &str, args: &[String], stdin: Option<&[u8]>) -> Result<String> {
        let start = Instant::now();
        let mut cmd = Command::new(&self.program);
        cmd.args(&self.base).args(args);
        cmd.stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() });
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = cmd.spawn().map_err(|e| CliError {
            op: op.into(),
            code: None,
            message: format!("{} を起動できない: {e}", self.program.display()),
        })?;
        let writer = stdin.map(|data| {
            let mut pipe = child.stdin.take().expect("stdin is piped");
            let data = data.to_vec();
            std::thread::spawn(move || {
                let _ = pipe.write_all(&data);
            })
        });
        let out = child.wait_with_output().map_err(|e| CliError {
            op: op.into(),
            code: None,
            message: e.to_string(),
        })?;
        if let Some(w) = writer {
            let _ = w.join();
        }
        self.times.lock().unwrap().entry(op.to_string()).or_default().push(start.elapsed());
        if !out.status.success() {
            let mut message = String::from_utf8_lossy(&out.stderr).into_owned();
            if message.trim().is_empty() {
                message = String::from_utf8_lossy(&out.stdout).into_owned();
            }
            return Err(CliError { op: op.into(), code: out.status.code(), message });
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    pub fn times(&self) -> BTreeMap<String, Vec<Duration>> {
        self.times.lock().unwrap().clone()
    }

    pub fn clear_times(&self) {
        self.times.lock().unwrap().clear();
    }
}

pub fn args(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| s.to_string()).collect()
}
