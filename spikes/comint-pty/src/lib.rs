//! comint のスパイク（concept-r3 §5-6、§9 スパイク 2）。
//!
//! - [`session`]: シェルを PTY（Windows は ConPTY）で動かし、出力を libghostty-vt で解釈する
//! - [`transcript`]: 画面から「プロンプト・入力・出力」を取り出す（OSC 133 とカーソル位置による推定）
//! - [`shells`]: シェルごとの起動方法と、シナリオで送るコマンド

pub mod session;
pub mod shells;
pub mod transcript;
