//! 自作 Anchor（編集してもずれない位置の参照）の試作。concept-r3 §4-4、§9 スパイク 7 の後半。
//!
//! - [`edit`]: 編集の表現、位置の変換規則（寄り方 Left / Right）、版番号つきの編集ログ
//! - [`store`]: Anchor の格納方法 3 種類（EagerVec / SortedVec / LazyLog）
//! - [`buffer`]: crop の Rope ＋ 編集ログ ＋ Anchor をまとめた最小のバッファ
//! - [`testdata`]: テストとベンチマーク用のデータ生成

pub mod buffer;
pub mod edit;
pub mod store;
pub mod testdata;

pub use buffer::{Buffer, Snapshot};
pub use edit::{Bias, Edit, EditLog, Version};
pub use store::{AnchorId, AnchorStore, EagerVec, LazyLog, SortedVec};
