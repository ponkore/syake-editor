//! クライアント: 接続（無ければバックエンドを起動）と、端末での表示。

use std::io::{self, Write};
use std::path::Path;
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncWriteExt, ReadHalf, WriteHalf};

use crate::endpoint::{self, Endpoint, SpawnInfo, Stream};
use crate::proto::*;

pub struct Conn {
    pub rd: ReadHalf<Stream>,
    pub wr: WriteHalf<Stream>,
    pub spawned: Option<SpawnInfo>,
    /// 接続（起動を含む）と版の確認が終わるまで
    #[allow(dead_code)]
    pub connect_time: Duration,
}

pub enum ConnectError {
    /// バックエンドの版が違う。stream は終了要求を送るために残す
    Mismatch { backend_proto: u32, stream: Stream },
    Io(io::Error),
}

impl std::fmt::Display for ConnectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConnectError::Mismatch { backend_proto, .. } => {
                write!(f, "バックエンドの版が違う（バックエンド {backend_proto}、クライアント {}）", proto_version())
            }
            ConnectError::Io(e) => write!(f, "{e}"),
        }
    }
}

impl From<io::Error> for ConnectError {
    fn from(e: io::Error) -> Self {
        ConnectError::Io(e)
    }
}

/// 接続する。つながらなければ（spawn なら）バックエンドを起動して、つながるまで待つ。
pub async fn connect_or_spawn(ep: &Endpoint, spawn: bool) -> Result<Conn, ConnectError> {
    let start = Instant::now();
    let mut spawned = None;
    let mut stream = match endpoint::connect(ep).await {
        Ok(s) => s,
        Err(e) if !spawn => return Err(e.into()),
        Err(_) => {
            spawned = Some(endpoint::spawn_backend(ep, &[])?);
            let mut last = None;
            let mut got = None;
            while start.elapsed() < Duration::from_secs(5) {
                match endpoint::connect(ep).await {
                    Ok(s) => {
                        got = Some(s);
                        break;
                    }
                    Err(e) => {
                        last = Some(e);
                        tokio::time::sleep(Duration::from_millis(2)).await;
                    }
                }
            }
            match got {
                Some(s) => s,
                None => return Err(last.unwrap_or_else(|| io::Error::other("timeout")).into()),
            }
        }
    };
    stream.write_all(&handshake_bytes(proto_version())).await?;
    let backend_proto = read_handshake(&mut stream).await?;
    if backend_proto != proto_version() {
        return Err(ConnectError::Mismatch { backend_proto, stream });
    }
    let (rd, wr) = tokio::io::split(stream);
    Ok(Conn { rd, wr, spawned, connect_time: start.elapsed() })
}

/// 版の違うバックエンドを止めて、無くなるまで待つ
pub async fn shutdown_mismatched(ep: &Endpoint, mut stream: Stream) -> io::Result<Duration> {
    let start = Instant::now();
    stream.write_all(&[RAW_SHUTDOWN]).await?;
    let mut b = [0u8; 1];
    let _ = tokio::time::timeout(Duration::from_secs(3), stream.read(&mut b)).await;
    while start.elapsed() < Duration::from_secs(3) {
        if endpoint::connect(ep).await.is_err() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    Ok(start.elapsed())
}

/// 正常なバックエンドに終了を頼む
pub async fn request_shutdown(ep: &Endpoint) -> io::Result<bool> {
    match connect_or_spawn(ep, false).await {
        Ok(mut c) => {
            write_msg(&mut c.wr, &C2S::Shutdown).await?;
            let _ = tokio::time::timeout(Duration::from_secs(2), read_msg::<_, S2C>(&mut c.rd)).await;
            Ok(true)
        }
        Err(ConnectError::Mismatch { stream, .. }) => {
            shutdown_mismatched(ep, stream).await?;
            Ok(true)
        }
        Err(ConnectError::Io(_)) => Ok(false),
    }
}

pub async fn stats(ep: &Endpoint) -> io::Result<Stats> {
    let mut c = connect_or_spawn(ep, false).await.map_err(|e| io::Error::other(e.to_string()))?;
    write_msg(&mut c.wr, &C2S::Stats).await?;
    loop {
        if let (S2C::Stats(s), _) = read_msg::<_, S2C>(&mut c.rd).await? {
            return Ok(s);
        }
    }
}

// ------------------------------------------------------------------ 端末での表示

use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::style::{Attribute, Color, Print, ResetColor, SetAttribute, SetForegroundColor};
use crossterm::terminal::{self, ClearType};
use crossterm::{cursor, execute, queue};

enum Input {
    Key(KeyEv),
    Interrupt,
    Resize(u16, u16),
    Quit,
}

fn map_key(k: KeyEvent) -> Option<KeyEv> {
    let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
    let alt = k.modifiers.contains(KeyModifiers::ALT);
    let key = match k.code {
        KeyCode::Char(c) => Key::Char(if ctrl { c.to_ascii_lowercase() } else { c }),
        KeyCode::Enter => Key::Enter,
        KeyCode::Backspace => Key::Backspace,
        KeyCode::Tab => Key::Tab,
        KeyCode::Left => Key::Left,
        KeyCode::Right => Key::Right,
        KeyCode::Up => Key::Up,
        KeyCode::Down => Key::Down,
        KeyCode::PageUp => Key::PageUp,
        KeyCode::PageDown => Key::PageDown,
        KeyCode::Home => Key::Home,
        KeyCode::End => Key::End,
        KeyCode::Esc => Key::Esc,
        _ => return None,
    };
    Some(KeyEv { key, ctrl, alt })
}

fn paint(out: &mut impl Write, f: &Frame) -> io::Result<()> {
    queue!(out, cursor::Hide)?;
    if f.full {
        queue!(out, terminal::Clear(ClearType::All))?;
    }
    for (y, row) in &f.rows {
        queue!(out, cursor::MoveTo(0, *y))?;
        for sp in row {
            match sp.style {
                1 => queue!(out, SetAttribute(Attribute::Reverse))?,
                2 => queue!(out, SetForegroundColor(Color::Cyan))?,
                3 => queue!(out, SetForegroundColor(Color::DarkGrey))?,
                _ => {}
            }
            queue!(out, Print(&sp.text), SetAttribute(Attribute::Reset), ResetColor)?;
        }
        queue!(out, terminal::Clear(ClearType::UntilNewLine))?;
    }
    queue!(out, cursor::MoveTo(f.cursor.0, f.cursor.1), cursor::Show)?;
    out.flush()
}

pub fn interactive(file: Option<String>, restart: bool) -> io::Result<()> {
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    rt.block_on(interactive_async(file, restart))
}

async fn interactive_async(file: Option<String>, restart: bool) -> io::Result<()> {
    let cwd = std::env::current_dir()?;
    let ep = Endpoint::for_project(&endpoint::project_root(&cwd));
    let file = file.map(|f| Path::new(&f).canonicalize().map(|p| p.display().to_string()).unwrap_or(f));
    let mut conn = connect_with_restart(&ep, restart).await?;

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Input>();
    std::thread::spawn(move || {
        let mut prev_cx = false;
        while let Ok(ev) = event::read() {
            let msg = match ev {
                Event::Key(k) if k.kind != KeyEventKind::Release => {
                    let Some(kev) = map_key(k) else { continue };
                    let is = |c: char| kev.ctrl && kev.key == Key::Char(c);
                    if prev_cx && is('c') {
                        let _ = tx.send(Input::Quit);
                        break;
                    }
                    prev_cx = is('x');
                    if is('g') { Input::Interrupt } else { Input::Key(kev) }
                }
                Event::Resize(c, r) => Input::Resize(c, r),
                _ => continue,
            };
            if tx.send(msg).is_err() {
                break;
            }
        }
    });

    terminal::enable_raw_mode()?;
    let mut out = io::stdout();
    execute!(out, terminal::EnterAlternateScreen)?;
    let result = run_session(&ep, &mut conn, &mut rx, &mut out, file.as_deref(), restart).await;
    execute!(out, terminal::LeaveAlternateScreen)?;
    terminal::disable_raw_mode()?;
    if let Err(e) = &result {
        eprintln!("エラー: {e}");
    }
    result
}

async fn connect_with_restart(ep: &Endpoint, restart: bool) -> io::Result<Conn> {
    match connect_or_spawn(ep, true).await {
        Ok(c) => Ok(c),
        Err(ConnectError::Mismatch { backend_proto, stream }) => {
            eprintln!("バックエンドの版が違う（バックエンド {backend_proto}、クライアント {}）。", proto_version());
            let yes = restart || {
                eprint!("バックエンドを再起動しますか？ [y/N] ");
                let mut s = String::new();
                io::stdin().read_line(&mut s)?;
                s.trim().eq_ignore_ascii_case("y")
            };
            if !yes {
                return Err(io::Error::other("中止した"));
            }
            shutdown_mismatched(ep, stream).await?;
            connect_or_spawn(ep, true).await.map_err(|e| io::Error::other(e.to_string()))
        }
        Err(ConnectError::Io(e)) => Err(e),
    }
}

async fn hello(conn: &mut Conn, file: Option<&str>) -> io::Result<()> {
    let (cols, rows) = terminal::size()?;
    write_msg(&mut conn.wr, &C2S::Hello { version: APP_VERSION.into(), cols, rows, pid: std::process::id() }).await?;
    if let Some(f) = file {
        write_msg(&mut conn.wr, &C2S::Open { path: f.into() }).await?;
    }
    Ok(())
}

async fn run_session(
    ep: &Endpoint,
    conn: &mut Conn,
    rx: &mut tokio::sync::mpsc::UnboundedReceiver<Input>,
    out: &mut io::Stdout,
    file: Option<&str>,
    restart: bool,
) -> io::Result<()> {
    hello(conn, file).await?;
    let mut seq = 0u64;
    loop {
        tokio::select! {
            m = read_msg::<_, S2C>(&mut conn.rd) => match m {
                Ok((S2C::Frame(f), _)) => paint(out, &f)?,
                Ok((S2C::Bye, _)) => return Ok(()),
                Ok(_) => {}
                Err(_) => {
                    // バックエンドが落ちた。起動し直してつなぎ直す
                    execute!(out, cursor::MoveTo(0, 0), terminal::Clear(ClearType::All),
                        Print("バックエンドとの接続が切れた。起動し直しています…"))?;
                    *conn = connect_with_restart(ep, restart).await?;
                    hello(conn, file).await?;
                }
            },
            i = rx.recv() => match i {
                Some(Input::Key(ev)) => { seq += 1; write_msg(&mut conn.wr, &C2S::Key { seq, ev }).await?; }
                Some(Input::Interrupt) => { seq += 1; write_msg(&mut conn.wr, &C2S::Interrupt { seq }).await?; }
                Some(Input::Resize(cols, rows)) => { write_msg(&mut conn.wr, &C2S::Resize { cols, rows }).await?; }
                Some(Input::Quit) | None => { let _ = write_msg(&mut conn.wr, &C2S::Detach).await; return Ok(()); }
            },
        }
    }
}
