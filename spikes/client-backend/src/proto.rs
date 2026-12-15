//! クライアントとバックエンドのプロトコル。
//!
//! - 接続の最初に、固定の 8 バイト（`SYKE` ＋ プロトコルの版 u32 LE）を互いに送る。
//!   ここは版が変わっても形を変えない。版が違えば、以降は 1 バイトの終了要求
//!   （`RAW_SHUTDOWN`）だけを受け付ける。古いバックエンドを新しいクライアントから
//!   止められるようにするため。
//! - 以降は「長さ u32 LE ＋ postcard」のメッセージ。

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::io;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub const PROTO_VERSION: u32 = 1;
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const MAGIC: &[u8; 4] = b"SYKE";
pub const RAW_SHUTDOWN: u8 = 0x01;
const MAX_FRAME: usize = 16 << 20;

/// 試験用に、環境変数 SYAKE_SPIKE_PROTO で版を偽れる。
pub fn proto_version() -> u32 {
    std::env::var("SYAKE_SPIKE_PROTO").ok().and_then(|s| s.parse().ok()).unwrap_or(PROTO_VERSION)
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Enter,
    Backspace,
    Tab,
    Left,
    Right,
    Up,
    Down,
    PageUp,
    PageDown,
    Home,
    End,
    Esc,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct KeyEv {
    pub key: Key,
    pub ctrl: bool,
    pub alt: bool,
}

impl KeyEv {
    pub fn plain(key: Key) -> Self {
        Self { key, ctrl: false, alt: false }
    }
    pub fn ch(c: char) -> Self {
        Self::plain(Key::Char(c))
    }
    pub fn ctrl(c: char) -> Self {
        Self { key: Key::Char(c), ctrl: true, alt: false }
    }
    pub fn alt(c: char) -> Self {
        Self { key: Key::Char(c), ctrl: false, alt: true }
    }
}

/// クライアント → バックエンド
#[derive(Serialize, Deserialize, Debug, Clone)]
pub enum C2S {
    Hello { version: String, cols: u16, rows: u16, pid: u32 },
    Open { path: String },
    Key { seq: u64, ev: KeyEv },
    /// C-g。バックエンドは受信したタスクの中ですぐに中断フラグを立てる（編集スレッドを待たない）
    Interrupt { seq: u64 },
    Resize { cols: u16, rows: u16 },
    /// 試験用のコマンド。busy: arg ミリ秒、中断フラグを見ながら CPU を使い続ける
    Command { seq: u64, name: String, arg: u64 },
    Stats,
    Shutdown,
    Detach,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct Span {
    pub text: String,
    /// 0: 本文 1: モードライン 2: エコー領域 3: バッファの外（~）
    pub style: u8,
}

pub type Row = Vec<Span>;

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    /// このクライアントのキー入力を、どの seq まで処理したか
    pub ack: u64,
    /// true なら画面全体（rows はすべての行）
    pub full: bool,
    pub cursor: (u16, u16),
    /// 変わった行だけ（行番号、内容）
    pub rows: Vec<(u16, Row)>,
}

#[derive(Serialize, Deserialize, Debug, Clone, Default)]
pub struct Stats {
    pub pid: u32,
    pub proto: u32,
    pub version: String,
    pub project: String,
    pub clients: u32,
    pub lines: u64,
    pub uptime_ms: u64,
    pub rss: u64,
    pub peak_rss: u64,
    /// Windows: ジョブオブジェクトの状態
    pub job: Option<String>,
    pub security: String,
}

/// バックエンド → クライアント
#[derive(Serialize, Deserialize, Debug, Clone)]
pub enum S2C {
    HelloOk { version: String, client_id: u32, pid: u32 },
    Frame(Frame),
    /// C-g を受けて中断した。busy: 実行中のコマンドを止めたか
    Interrupted { seq: u64, busy: bool, busy_ms: u64 },
    Stats(Stats),
    Bye,
}

pub async fn write_msg<W: AsyncWrite + Unpin, T: Serialize>(w: &mut W, msg: &T) -> io::Result<usize> {
    let body = postcard::to_stdvec(msg).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let mut buf = Vec::with_capacity(body.len() + 4);
    buf.extend_from_slice(&(body.len() as u32).to_le_bytes());
    buf.extend_from_slice(&body);
    w.write_all(&buf).await?;
    w.flush().await?;
    Ok(buf.len())
}

/// (メッセージ, 受信したバイト数)
pub async fn read_msg<R: AsyncRead + Unpin, T: DeserializeOwned>(r: &mut R) -> io::Result<(T, usize)> {
    let mut len = [0u8; 4];
    r.read_exact(&mut len).await?;
    let len = u32::from_le_bytes(len) as usize;
    if len > MAX_FRAME {
        return Err(io::Error::new(io::ErrorKind::InvalidData, format!("frame too large: {len}")));
    }
    let mut body = vec![0u8; len];
    r.read_exact(&mut body).await?;
    let msg = postcard::from_bytes(&body).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    Ok((msg, len + 4))
}

pub fn encoded_len<T: Serialize>(msg: &T) -> usize {
    postcard::to_stdvec(msg).map(|v| v.len() + 4).unwrap_or(0)
}

pub fn handshake_bytes(proto: u32) -> [u8; 8] {
    let mut b = [0u8; 8];
    b[..4].copy_from_slice(MAGIC);
    b[4..].copy_from_slice(&proto.to_le_bytes());
    b
}

/// 相手の 8 バイトを読み、版を返す。
pub async fn read_handshake<R: AsyncRead + Unpin>(r: &mut R) -> io::Result<u32> {
    let mut b = [0u8; 8];
    r.read_exact(&mut b).await?;
    if &b[..4] != MAGIC {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "bad magic"));
    }
    Ok(u32::from_le_bytes(b[4..].try_into().unwrap()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn framing_roundtrip_and_handshake() {
        let (mut a, mut b) = tokio::io::duplex(1 << 16);
        a.write_all(&handshake_bytes(7)).await.unwrap();
        assert_eq!(read_handshake(&mut b).await.unwrap(), 7);
        let msg = C2S::Key { seq: 42, ev: KeyEv::ctrl('g') };
        let n = write_msg(&mut a, &msg).await.unwrap();
        let (got, m) = read_msg::<_, C2S>(&mut b).await.unwrap();
        assert_eq!(n, m);
        assert!(matches!(got, C2S::Key { seq: 42, .. }));
    }

    #[tokio::test]
    async fn bad_magic_is_rejected() {
        let (mut a, mut b) = tokio::io::duplex(64);
        a.write_all(b"HTTP/1.1").await.unwrap();
        assert!(read_handshake(&mut b).await.is_err());
    }
}
