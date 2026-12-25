//! バックエンドへの接続。つながらなければ起動して、つながるまで待つ（§4-2）。

use std::io;
use std::path::Path;
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncWriteExt, ReadHalf, WriteHalf};

use syake_i18n::tr;
use syake_protocol::endpoint::{self, Endpoint, SpawnInfo, Stream};
use syake_protocol::frame::{read_handshake, read_msg, write_handshake, write_msg};
use syake_protocol::msg::{C2S, S2C, Stats};
use syake_protocol::{Handshake, PROTO_VERSION, RAW_SHUTDOWN};

/// 起動してから、つながるまで待つ時間の上限。
const SPAWN_TIMEOUT: Duration = Duration::from_secs(5);

pub struct Conn {
    pub rd: ReadHalf<Stream>,
    pub wr: WriteHalf<Stream>,
    /// このクライアントがバックエンドを起動したか
    pub spawned: Option<SpawnInfo>,
}

pub enum ConnectError {
    /// バックエンドの版が違う。stream は終了要求を送るために残す
    Mismatch {
        backend_proto: u32,
        stream: Stream,
    },
    Io(io::Error),
}

/// 版が違うことの知らせ
pub fn mismatch_text(backend_proto: u32) -> String {
    tr!(
        "The backend is of a different version (backend: protocol {backend}, client: protocol {client})",
        backend = backend_proto,
        client = PROTO_VERSION
    )
}

impl std::fmt::Display for ConnectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConnectError::Mismatch { backend_proto, .. } => f.write_str(&mismatch_text(*backend_proto)),
            ConnectError::Io(e) => write!(f, "{e}"),
        }
    }
}

impl From<io::Error> for ConnectError {
    fn from(e: io::Error) -> Self {
        ConnectError::Io(e)
    }
}

impl From<ConnectError> for io::Error {
    fn from(e: ConnectError) -> Self {
        match e {
            ConnectError::Io(e) => e,
            m => io::Error::other(m.to_string()),
        }
    }
}

/// 接続する。つながらず、`spawn_exe` があれば、それでバックエンドを起動してつながるまで待つ。
pub async fn connect_or_spawn(ep: &Endpoint, spawn_exe: Option<&Path>) -> Result<Conn, ConnectError> {
    let start = Instant::now();
    let mut spawned = None;
    let mut stream = match (endpoint::connect(ep).await, spawn_exe) {
        (Ok(s), _) => s,
        (Err(e), None) => return Err(e.into()),
        (Err(_), Some(exe)) => {
            spawned = Some(endpoint::spawn_backend(ep, exe)?);
            loop {
                match endpoint::connect(ep).await {
                    Ok(s) => break s,
                    Err(e) if start.elapsed() > SPAWN_TIMEOUT => {
                        let log = ep.log_path();
                        return Err(io::Error::new(
                            e.kind(),
                            tr!("Cannot connect to the backend ({error}). Log: {log}", error = e, log = log.display()),
                        )
                        .into());
                    }
                    Err(_) => tokio::time::sleep(Duration::from_millis(2)).await,
                }
            }
        }
    };
    write_handshake(&mut stream, Handshake::current()).await?;
    let backend = read_handshake(&mut stream).await?;
    if !backend.is_compatible() {
        return Err(ConnectError::Mismatch { backend_proto: backend.version, stream });
    }
    let (rd, wr) = tokio::io::split(stream);
    Ok(Conn { rd, wr, spawned })
}

/// 版の違うバックエンドを止めて、無くなるまで待つ。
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

/// バックエンドに終了を頼む。動いていなければ false。
pub async fn request_shutdown(ep: &Endpoint) -> io::Result<bool> {
    match connect_or_spawn(ep, None).await {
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

/// バックエンドの状態を問い合わせる。
pub async fn stats(conn: &mut Conn) -> io::Result<Stats> {
    write_msg(&mut conn.wr, &C2S::Stats).await?;
    loop {
        if let (S2C::Stats(s), _) = read_msg::<_, S2C>(&mut conn.rd).await? {
            return Ok(s);
        }
    }
}
