//! ファイラー（yazi）を、このクライアントの端末で動かす（docs/concept-r4.md §5-8）。
//!
//! バックエンドに頼まれたら（`S2C::RunFiler`）、キーを読むスレッドを止め、端末を元の状態に戻してから
//! `program --chooser-file <一時ファイル> <start>` を動かす。終わったら端末を戻し、選んだファイルを返す。

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex};
use std::time::Duration;

use syake_i18n::tr;

/// キーを読むスレッドを止める / 動かす（ファイラーが端末を使っている間、キーを横取りしないように）
#[derive(Default)]
pub(crate) struct Gate {
    state: Mutex<State>,
    cv: Condvar,
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum State {
    #[default]
    Run,
    /// 止まってほしい（読むスレッドが次に確かめたときに止まる）
    PauseRequested,
    Paused,
}

impl Gate {
    /// 読むスレッドが、キーを待つ前に呼ぶ。止まってほしいと言われていれば、動かしてよくなるまで待つ
    pub fn checkpoint(&self) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if *st != State::PauseRequested {
            return;
        }
        *st = State::Paused;
        self.cv.notify_all();
        while *st != State::Run {
            st = self.cv.wait(st).unwrap_or_else(|e| e.into_inner());
        }
    }

    /// 読むスレッドを止め、止まるまで待つ（読むスレッドは [`POLL_SLOW`] ごとに確かめるので、長くてもその間）。
    /// `alive` が偽なら（読むスレッドが終わっている）待たない
    pub fn pause(&self, alive: bool) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        *st = State::PauseRequested;
        if !alive {
            return;
        }
        while *st != State::Paused {
            let (s, t) = self.cv.wait_timeout(st, Duration::from_secs(2)).unwrap_or_else(|e| e.into_inner());
            st = s;
            // 読むスレッドが応えない（端末が閉じたなど）。そのまま進める
            if t.timed_out() {
                break;
            }
        }
    }

    pub fn resume(&self) {
        *self.state.lock().unwrap_or_else(|e| e.into_inner()) = State::Run;
        self.cv.notify_all();
    }
}

/// キーを待つ時間。キーを読んだ直後（[`FAST_WINDOW`] の間）は短く待ち、ファイラーの頼み（キーの後に届く）に
/// すぐ応えられるようにする。しばらくキーが無ければ長く待つ（何もしていないときに起きる回数を減らす）
pub(crate) const POLL_FAST: Duration = Duration::from_millis(20);
pub(crate) const POLL_SLOW: Duration = Duration::from_millis(500);
pub(crate) const FAST_WINDOW: Duration = Duration::from_secs(3);

/// ファイラーを動かし、選んだファイル（絶対パス）を返す。端末の明け渡しは呼ぶ側がする
pub(crate) fn choose_files(program: &str, start: &str, env: &[(String, String)]) -> Result<Vec<String>, String> {
    let chooser = chooser_file().map_err(|e| tr!("Cannot create a temporary file: {error}", error = e))?;
    let status = std::process::Command::new(program)
        .arg("--chooser-file")
        .arg(&chooser)
        .arg(start)
        .envs(env.iter().map(|(k, v)| (k, v)))
        .status();
    let chosen = std::fs::read_to_string(&chooser).unwrap_or_default();
    let _ = std::fs::remove_file(&chooser);
    let status = status.map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => tr!("{program} was not found (not in PATH)", program),
        _ => tr!("Cannot start {program}: {error}", program, error = e),
    })?;
    let paths: Vec<String> =
        chosen.lines().map(|l| l.trim_end_matches('\r')).filter(|l| !l.is_empty()).map(String::from).collect();
    if paths.is_empty() && !status.success() {
        return Err(tr!("{program} failed ({status})", program, status));
    }
    Ok(paths.into_iter().map(|p| absolute(&p, start)).collect())
}

/// 相対パスなら、始めた場所から見たパスにする（yazi は絶対パスを書くが、ほかのファイラーのため）
fn absolute(p: &str, start: &str) -> String {
    let path = Path::new(p);
    if path.is_absolute() {
        return p.to_string();
    }
    let s = Path::new(start);
    let base = if s.is_dir() { s } else { s.parent().unwrap_or(s) };
    base.join(path).display().to_string()
}

/// 選んだファイルを受け取る一時ファイル（空のものを新しく作る。ほかの人が先に置いたものは使わない）
fn chooser_file() -> io::Result<PathBuf> {
    let dir = std::env::temp_dir();
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos());
    for i in 0..100u32 {
        let p = dir.join(format!("syake-chooser-{}-{nanos}-{i}.txt", std::process::id()));
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&p) {
            Ok(_) => return Ok(p),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::other(tr!("No unused name was found")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 見つからないファイラー() {
        let e = choose_files("syake-no-such-filer", "/", &[]).unwrap_err();
        assert!(e.contains("was not found"), "{e}");
    }

    /// yazi の代わりに、選んだことにするスクリプト
    #[cfg(unix)]
    #[test]
    fn 選んだファイルを受け取る() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("syake-filer-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("fake-yazi");
        // 引数: --chooser-file <file> <start>
        std::fs::write(&script, "#!/bin/sh\nprintf '%s/a.txt\\nb.txt\\n' \"$3\" > \"$2\"\n").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let start = dir.display().to_string();
        let got = choose_files(&script.display().to_string(), &start, &[]).unwrap();
        assert_eq!(got, [format!("{start}/a.txt"), dir.join("b.txt").display().to_string()]);
        // 何も選ばずに終わった（0 で終わる）
        std::fs::write(&script, "#!/bin/sh\nexit 0\n").unwrap();
        assert_eq!(choose_files(&script.display().to_string(), &start, &[]).unwrap(), Vec::<String>::new());
        // 足す環境変数を付けて動かす（yazi の中の C-g のための YAZI_CONFIG_HOME など）
        std::fs::write(&script, "#!/bin/sh\nprintf '%s\\n' \"$SYAKE_TEST_ENV\" > \"$2\"\n").unwrap();
        let env = [("SYAKE_TEST_ENV".to_string(), "/x/y".to_string())];
        assert_eq!(choose_files(&script.display().to_string(), &start, &env).unwrap(), ["/x/y"]);
        // 失敗した
        std::fs::write(&script, "#!/bin/sh\nexit 3\n").unwrap();
        assert!(choose_files(&script.display().to_string(), &start, &[]).unwrap_err().contains("failed ("));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn 読むスレッドを止めて動かす() {
        let g = std::sync::Arc::new(Gate::default());
        let (tx, rx) = std::sync::mpsc::channel();
        let g2 = g.clone();
        let h = std::thread::spawn(move || {
            for _ in 0..200 {
                g2.checkpoint();
                let _ = tx.send(());
                std::thread::sleep(Duration::from_millis(1));
            }
        });
        rx.recv().unwrap();
        g.pause(true);
        // 止まっている間は進まない
        while rx.try_recv().is_ok() {}
        std::thread::sleep(Duration::from_millis(20));
        assert!(rx.try_recv().is_err());
        g.resume();
        rx.recv_timeout(Duration::from_secs(2)).unwrap();
        h.join().unwrap();
    }
}
