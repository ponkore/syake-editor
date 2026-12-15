//! Steel 組み込みの試作。concept-r3 §4-5、§9 スパイク 1。
//!
//! - [`host`]: Engine を専用のワーカースレッドで動かし、ジョブ番号つきで実行・中断（C-g）する
//! - [`editor`]: エディタ状態の最小模型と、Steel から呼べるホスト API

pub mod editor;
pub mod host;
