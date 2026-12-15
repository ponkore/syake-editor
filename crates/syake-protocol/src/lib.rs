//! クライアントとバックエンドのプロトコル（docs/concept-r4.md §4-2、§4-3-1）。
//!
//! - 接続の最初に、固定の 8 バイト（目印 `SYKE` ＋ プロトコルの版 u32 LE）を互いに送る。
//!   **ここは版が変わっても形を変えない**。版が違えば、バックエンドは 1 バイトの終了要求
//!   （[`RAW_SHUTDOWN`]）だけを受け付ける。新しいクライアントから古いバックエンドを
//!   止めて起動し直せるようにするため。
//! - 以降は「長さ ＋ postcard」のメッセージ（Phase 1 で `spikes/client-backend/` から移す）。
//! - 接続口の名前と実行時のフォルダ（§4-2、§4-8）は、クライアントとバックエンドの両方が使うので、
//!   このクレートに置く予定。

use std::fmt;

/// 接続の最初の 4 バイト。
pub const MAGIC: [u8; 4] = *b"SYKE";

/// プロトコルの版。メッセージの形を変えたら上げる。
pub const PROTO_VERSION: u32 = 1;

/// 接続の最初に交換するバイト数。版が変わっても変えない。
pub const HANDSHAKE_LEN: usize = 8;

/// 版が違うときに、バックエンドが受け付ける唯一の要求（終了）。
pub const RAW_SHUTDOWN: u8 = 0x01;

/// 接続の最初に交換する 8 バイト。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Handshake {
    pub version: u32,
}

impl Handshake {
    /// この実行ファイルの版。
    pub const fn current() -> Self {
        Self { version: PROTO_VERSION }
    }

    pub fn encode(self) -> [u8; HANDSHAKE_LEN] {
        let mut b = [0u8; HANDSHAKE_LEN];
        b[..4].copy_from_slice(&MAGIC);
        b[4..].copy_from_slice(&self.version.to_le_bytes());
        b
    }

    pub fn decode(b: &[u8; HANDSHAKE_LEN]) -> Result<Self, HandshakeError> {
        let magic: [u8; 4] = b[..4].try_into().expect("4 バイト");
        if magic != MAGIC {
            return Err(HandshakeError::BadMagic(magic));
        }
        let version = u32::from_le_bytes(b[4..].try_into().expect("4 バイト"));
        Ok(Self { version })
    }

    /// 相手とメッセージをやりとりできるか（版が同じか）。
    pub fn is_compatible(self) -> bool {
        self.version == PROTO_VERSION
    }
}

/// 相手が syake ではない（目印が違う）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HandshakeError {
    BadMagic([u8; 4]),
}

impl fmt::Display for HandshakeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadMagic(m) => write!(f, "接続の相手が syake ではない（目印 {m:02x?}）"),
        }
    }
}

impl std::error::Error for HandshakeError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 形は固定() {
        // この形は版が変わっても変えない。変えると、古いバックエンドを止められなくなる
        assert_eq!(&Handshake { version: 1 }.encode(), b"SYKE\x01\x00\x00\x00");
        assert_eq!(HANDSHAKE_LEN, 8);
        assert_eq!(RAW_SHUTDOWN, 0x01);
    }

    #[test]
    fn 往復() {
        let h = Handshake { version: 0x0102_0304 };
        assert_eq!(Handshake::decode(&h.encode()), Ok(h));
        assert!(Handshake::current().is_compatible());
        assert!(!h.is_compatible());
    }

    #[test]
    fn 目印が違えばエラー() {
        let r = Handshake::decode(b"HTTP/1.1");
        assert_eq!(r, Err(HandshakeError::BadMagic(*b"HTTP")));
    }
}
