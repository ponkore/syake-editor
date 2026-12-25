//! メッセージの送り方: 接続の最初に 8 バイトを交換し、以降は「長さ u32 LE ＋ postcard」。

use std::io;

use syake_i18n::tr;

use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::handshake::{HANDSHAKE_LEN, Handshake};

/// 1 つのメッセージの上限。壊れた長さで巨大な確保をしないため。
pub const MAX_FRAME: usize = 16 << 20;

fn invalid(e: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, e)
}

/// 送ったバイト数を返す。
pub async fn write_msg<W: AsyncWrite + Unpin, T: Serialize>(w: &mut W, msg: &T) -> io::Result<usize> {
    let body = postcard::to_stdvec(msg).map_err(invalid)?;
    let mut buf = Vec::with_capacity(body.len() + 4);
    buf.extend_from_slice(&(body.len() as u32).to_le_bytes());
    buf.extend_from_slice(&body);
    w.write_all(&buf).await?;
    w.flush().await?;
    Ok(buf.len())
}

/// (メッセージ, 受け取ったバイト数)
pub async fn read_msg<R: AsyncRead + Unpin, T: DeserializeOwned>(r: &mut R) -> io::Result<(T, usize)> {
    let mut len = [0u8; 4];
    r.read_exact(&mut len).await?;
    let len = u32::from_le_bytes(len) as usize;
    if len > MAX_FRAME {
        return Err(invalid(tr!("The message is too large ({n} bytes)", n = len)));
    }
    let mut body = vec![0u8; len];
    r.read_exact(&mut body).await?;
    let msg = postcard::from_bytes(&body).map_err(invalid)?;
    Ok((msg, len + 4))
}

pub async fn write_handshake<W: AsyncWrite + Unpin>(w: &mut W, h: Handshake) -> io::Result<()> {
    w.write_all(&h.encode()).await?;
    w.flush().await
}

/// 相手の 8 バイトを読む。目印が違えば `InvalidData`。
pub async fn read_handshake<R: AsyncRead + Unpin>(r: &mut R) -> io::Result<Handshake> {
    let mut b = [0u8; HANDSHAKE_LEN];
    r.read_exact(&mut b).await?;
    Handshake::decode(&b).map_err(invalid)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::msg::{C2S, KeyEv};

    #[tokio::test]
    async fn 往復() {
        let (mut a, mut b) = tokio::io::duplex(1 << 16);
        write_handshake(&mut a, Handshake { version: 7 }).await.unwrap();
        assert_eq!(read_handshake(&mut b).await.unwrap().version, 7);
        let msg = C2S::Key { seq: 42, ev: KeyEv::ctrl('g'), shift: false };
        let n = write_msg(&mut a, &msg).await.unwrap();
        let (got, m) = read_msg::<_, C2S>(&mut b).await.unwrap();
        assert_eq!(n, m);
        assert_eq!(got, msg);
    }

    #[tokio::test]
    async fn 目印が違えば拒否() {
        let (mut a, mut b) = tokio::io::duplex(64);
        a.write_all(b"HTTP/1.1").await.unwrap();
        assert_eq!(read_handshake(&mut b).await.unwrap_err().kind(), io::ErrorKind::InvalidData);
    }

    #[tokio::test]
    async fn 大きすぎる長さは拒否() {
        let (mut a, mut b) = tokio::io::duplex(64);
        a.write_all(&u32::MAX.to_le_bytes()).await.unwrap();
        assert_eq!(read_msg::<_, C2S>(&mut b).await.unwrap_err().kind(), io::ErrorKind::InvalidData);
    }
}
