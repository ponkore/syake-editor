//! クライアントとバックエンドが共有するもの（docs/concept-r4.md §4-2、§4-3-1、§4-8、§5-10）。
//!
//! - [`handshake`] … 接続の最初の 8 バイト（目印 `SYKE` ＋ プロトコルの版）。**版が変わっても形を変えない**
//! - [`msg`]、[`frame`] … 以降のメッセージと、その送り方（「長さ ＋ postcard」）
//! - [`endpoint`] … 接続口（Unix ドメインソケット / 名前付きパイプ）、本人だけが使える権限、
//!   バックエンドの起動、情報ファイル
//! - [`project`] … プロジェクトのルートの検出と、接続先のバックエンドの決め方
//! - [`dirs`] … 実行時のフォルダ、状態のフォルダ、ログ
//! - [`sys`] … OS ごとの小さな処理（プロセスの生死、メモリ）
//!
//! このクレートは syake-buffer と syake-backend に依存しない（クライアントから使うため）。

pub mod dirs;
#[cfg(test)]
mod doc_tests;
pub mod endpoint;
pub mod frame;
pub mod handshake;
pub mod image;
pub mod msg;
pub mod project;
pub mod sys;

pub use handshake::{HANDSHAKE_LEN, Handshake, HandshakeError, MAGIC, PROTO_VERSION, RAW_SHUTDOWN};

/// この実行ファイルの版（表示用）。
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
