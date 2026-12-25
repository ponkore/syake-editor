//! OS のクリップボード（docs/concept-r4.md §5-13）。kill ring とつなぐ（emacs の interprogram-cut / paste）。
//!
//! - kill したら書く。書くのは専用のスレッドで行い、続けて kill したときは最後の内容だけを書く
//! - C-y の前に読む。最後に書いたか読んだ内容と違えば（ほかのアプリでコピーした）、kill ring の先頭に入れる
//! - 書き方: macOS は pbcopy / pbpaste、Windows は Win32 の API（clipboard-win）、Linux などは wl-copy /
//!   wl-paste（Wayland）か xclip（X11）。使えなければ何もしない（*Messages* に 1 度だけ知らせる）
//! - 改行は `\n` にそろえて比べる（Windows は書くときに `\r\n` にする）
//! - OSC 52（端末のクリップボード）は、クライアントが書く（SSH 越しでも届くように）
//!
//! テストでは OS のクリップボードを使わない（[`Clipboard::enable`] を呼ぶのは本物のバックエンドだけ）。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use syake_i18n::tr;

/// 読み書きする先
enum Io {
    /// 使わない（テスト、設定で切ったとき）
    None,
    Os,
    /// テスト用（書いた内容を覚える）
    #[cfg(test)]
    Fake(Arc<Mutex<Option<String>>>),
}

/// 書く専用のスレッドとの間で持つもの
#[derive(Default)]
struct Writer {
    /// 次に書く内容（続けて頼まれたら、最後のものだけ）
    next: Mutex<Option<String>>,
    wake: Condvar,
    /// 書いている途中か、書くものが残っている（その間は読まない。読むと、書く前の内容を新しいものと思ってしまう）
    busy: AtomicBool,
}

pub struct Clipboard {
    io: Io,
    writer: Option<Arc<Writer>>,
    /// 最後に書いたか読んだ内容（改行は \n）
    last: Option<String>,
    /// 使えないことを知らせた
    reported: bool,
}

impl Default for Clipboard {
    fn default() -> Self {
        Self { io: Io::None, writer: None, last: None, reported: false }
    }
}

/// 改行を \n にそろえる
fn normalize(s: &str) -> String {
    s.replace("\r\n", "\n")
}

impl Clipboard {
    /// OS のクリップボードを使い始める（書くスレッドを起動する）
    pub fn enable(&mut self) {
        let w = Arc::new(Writer::default());
        let ww = w.clone();
        let spawned = std::thread::Builder::new().name("clipboard".into()).spawn(move || {
            loop {
                let text = {
                    let mut g = ww.next.lock().expect("壊れない");
                    while g.is_none() {
                        g = ww.wake.wait(g).expect("壊れない");
                    }
                    g.take().expect("上で確かめた")
                };
                if let Err(e) = os::write(&text) {
                    log!("クリップボードに書けなかった: {e}");
                }
                // 次が無ければ、書き終えた（頼む側と同じ鍵の中で決める）
                let g = ww.next.lock().expect("壊れない");
                if g.is_none() {
                    ww.busy.store(false, Ordering::SeqCst);
                }
            }
        });
        if spawned.is_ok() {
            self.io = Io::Os;
            self.writer = Some(w);
        }
    }

    /// テスト用: 覚えるだけのクリップボードにする
    #[cfg(test)]
    pub fn fake(&mut self) -> Arc<Mutex<Option<String>>> {
        let cell = Arc::new(Mutex::new(None));
        self.io = Io::Fake(cell.clone());
        cell
    }

    /// kill した内容を書く。使えなければ、知らせる文を返す（1 度だけ）
    pub fn write(&mut self, text: &str) -> Option<String> {
        self.last = Some(normalize(text));
        match &self.io {
            Io::None => None,
            #[cfg(test)]
            Io::Fake(c) => {
                *c.lock().expect("壊れない") = Some(text.to_string());
                None
            }
            Io::Os => {
                if !os::available() {
                    return self.report();
                }
                let w = self.writer.as_ref().expect("Os なら起動した");
                let mut g = w.next.lock().expect("壊れない");
                *g = Some(text.to_string());
                w.busy.store(true, Ordering::SeqCst);
                drop(g);
                w.wake.notify_one();
                None
            }
        }
    }

    /// ほかのアプリでコピーした新しい内容があれば返す（最後に書いたか読んだものと同じなら None）
    pub fn take_new(&mut self) -> Option<String> {
        let got = match &self.io {
            Io::None => return None,
            #[cfg(test)]
            Io::Fake(c) => c.lock().expect("壊れない").clone(),
            Io::Os => {
                if self.writer.as_ref().is_some_and(|w| w.busy.load(Ordering::SeqCst)) || !os::available() {
                    return None;
                }
                match os::read() {
                    Ok(t) => t,
                    Err(e) => {
                        log!("クリップボードを読めなかった: {e}");
                        None
                    }
                }
            }
        };
        let t = normalize(&got?);
        if t.is_empty() || self.last.as_deref() == Some(t.as_str()) {
            return None;
        }
        self.last = Some(t.clone());
        Some(t)
    }

    fn report(&mut self) -> Option<String> {
        if std::mem::replace(&mut self.reported, true) {
            return None;
        }
        Some(tr!(
            "The OS clipboard is not available ({reason}). Only the kill ring is used",
            reason = syake_i18n::text(os::NEEDS)
        ))
    }
}

#[cfg(target_os = "macos")]
mod os {
    use std::io::{self, Read, Write};
    use std::process::{Command, Stdio};

    pub const NEEDS: &str = "pbcopy and pbpaste are needed";

    pub fn available() -> bool {
        true
    }

    /// pbcopy と pbpaste は LANG で文字コードを決めるので、UTF-8 にする（バックエンドの環境に無いことがある）
    fn cmd(name: &str) -> Command {
        let mut c = Command::new(name);
        c.env("LANG", "en_US.UTF-8").env("LC_ALL", "en_US.UTF-8");
        c
    }

    pub fn write(text: &str) -> io::Result<()> {
        let mut child = cmd("pbcopy").stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
        child.stdin.take().expect("piped にした").write_all(text.as_bytes())?;
        child.wait()?;
        Ok(())
    }

    pub fn read() -> io::Result<Option<String>> {
        let mut child = cmd("pbpaste").stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
        let mut out = Vec::new();
        child.stdout.take().expect("piped にした").read_to_end(&mut out)?;
        child.wait()?;
        Ok(String::from_utf8(out).ok())
    }
}

#[cfg(windows)]
mod os {
    use std::io;

    pub const NEEDS: &str = "the Win32 clipboard";

    pub fn available() -> bool {
        true
    }

    /// ほかのアプリが開いていると失敗するので、少し待って何度か試す
    fn retry<T>(f: impl Fn() -> Result<T, clipboard_win::ErrorCode>) -> io::Result<T> {
        let mut last = None;
        for _ in 0..10 {
            match f() {
                Ok(v) => return Ok(v),
                Err(e) => last = Some(e),
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        Err(io::Error::other(last.map(|e| e.to_string()).unwrap_or_default()))
    }

    pub fn write(text: &str) -> io::Result<()> {
        let crlf = text.replace("\r\n", "\n").replace('\n', "\r\n");
        retry(|| clipboard_win::set_clipboard_string(&crlf))
    }

    pub fn read() -> io::Result<Option<String>> {
        // 文字列でないもの（画像など）だけがあるときは None
        Ok(retry(clipboard_win::get_clipboard_string).ok())
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
mod os {
    use std::io::{self, Read, Write};
    use std::process::{Command, Stdio};

    pub const NEEDS: &str = "wl-copy and wl-paste are needed on Wayland, xclip on X11";

    /// 使うコマンド（書く、読む）
    fn tools() -> Option<(Vec<&'static str>, Vec<&'static str>)> {
        let has = |name: &str| {
            std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(name).is_file()))
        };
        if std::env::var_os("WAYLAND_DISPLAY").is_some() && has("wl-copy") && has("wl-paste") {
            return Some((vec!["wl-copy"], vec!["wl-paste", "--no-newline"]));
        }
        if std::env::var_os("DISPLAY").is_some() && has("xclip") {
            return Some((vec!["xclip", "-selection", "clipboard"], vec!["xclip", "-selection", "clipboard", "-o"]));
        }
        None
    }

    pub fn available() -> bool {
        tools().is_some()
    }

    pub fn write(text: &str) -> io::Result<()> {
        let (w, _) = tools().ok_or_else(|| io::Error::other(syake_i18n::text(NEEDS)))?;
        let mut child = Command::new(w[0])
            .args(&w[1..])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        child.stdin.take().expect("piped にした").write_all(text.as_bytes())?;
        child.wait()?;
        Ok(())
    }

    pub fn read() -> io::Result<Option<String>> {
        let (_, r) = tools().ok_or_else(|| io::Error::other(syake_i18n::text(NEEDS)))?;
        let mut child = Command::new(r[0]).args(&r[1..]).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
        let mut out = Vec::new();
        child.stdout.take().expect("piped にした").read_to_end(&mut out)?;
        child.wait()?;
        Ok(String::from_utf8(out).ok())
    }
}
