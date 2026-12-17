//! 送り先の種類ごとの送り方（構想書 §5-5）。
//!
//! 送るテキストを、アダプタへの操作の列（`Op`）に変換する。アダプタは
//! 「貼り付け」か「キー入力」かだけを知っていればよい。

use std::time::Duration;

use crate::adapter::{Delivery, PASTE_END, PASTE_START, TermAdapter};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Newline {
    /// LF のまま
    Lf,
    /// CR にする（キー入力の Enter と同じ）
    Cr,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SendPolicy {
    pub delivery: Delivery,
    /// 1 行ずつ、Enter を付けて送る
    pub per_line: bool,
    /// 行の中の改行の形（per_line でないとき）
    pub newline: Newline,
    /// 最後に Enter（CR）を別に送る
    pub submit: bool,
    /// Enter を送る前に待つ時間。貼り付けと Enter が続けて届くと、
    /// Enter まで貼り付けの一部として扱うアプリがあるため
    pub submit_delay: Duration,
    /// 最後に送る終端の行（sqlplus の `/` など）
    pub terminator: Option<String>,
    pub line_delay: Duration,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Op {
    Send(String, Delivery),
    Sleep(Duration),
}

impl SendPolicy {
    /// claude などのエージェント: 貼り付けてから、少し待って Enter
    pub fn agent() -> Self {
        Self {
            delivery: Delivery::Paste,
            per_line: false,
            newline: Newline::Lf,
            submit: true,
            submit_delay: Duration::from_millis(100),
            terminator: None,
            line_delay: Duration::ZERO,
        }
    }

    /// 貼り付けるだけ（Enter は送らない。エージェントの入力欄に置いて、続けて書いてもらう）
    pub fn paste_only() -> Self {
        Self { submit: false, submit_delay: Duration::ZERO, ..Self::agent() }
    }

    /// シェル: 貼り付けてすぐ Enter
    pub fn shell() -> Self {
        Self { submit_delay: Duration::ZERO, ..Self::agent() }
    }

    /// sqlplus: 1 行ずつ送り、最後に `/`
    pub fn sqlplus() -> Self {
        Self {
            delivery: Delivery::Raw,
            per_line: true,
            newline: Newline::Cr,
            submit: false,
            submit_delay: Duration::ZERO,
            terminator: Some("/".into()),
            line_delay: Duration::from_millis(20),
        }
    }

    pub fn plan(&self, text: &str) -> Vec<Op> {
        let text = text.replace("\r\n", "\n");
        let mut ops = Vec::new();
        if self.per_line {
            let body = text.strip_suffix('\n').unwrap_or(&text);
            let mut lines: Vec<String> = body.split('\n').map(|s| s.to_string()).collect();
            if let Some(t) = &self.terminator {
                lines.push(t.clone());
            }
            for (i, line) in lines.iter().enumerate() {
                if i > 0 && !self.line_delay.is_zero() {
                    ops.push(Op::Sleep(self.line_delay));
                }
                ops.push(Op::Send(format!("{line}\r"), self.delivery));
            }
            return ops;
        }
        let mut body = if self.submit { text.trim_end_matches(['\n', '\r']).to_string() } else { text };
        if self.delivery == Delivery::Paste {
            body = sanitize_paste(&body);
        }
        if self.newline == Newline::Cr {
            body = body.replace('\n', "\r");
        }
        if !body.is_empty() {
            ops.push(Op::Send(body, self.delivery));
        }
        if self.submit {
            if !self.submit_delay.is_zero() {
                ops.push(Op::Sleep(self.submit_delay));
            }
            ops.push(Op::Send("\r".into(), Delivery::Raw));
        }
        ops
    }
}

/// 操作の列を実行する
pub fn run(adapter: &dyn TermAdapter, pane: &str, ops: &[Op]) -> crate::Result<()> {
    for op in ops {
        match op {
            Op::Send(text, how) => adapter.send(pane, text, *how)?,
            Op::Sleep(d) => std::thread::sleep(*d),
        }
    }
    Ok(())
}

/// 貼り付けの中にマーカーが含まれていると、貼り付けの途中で抜け出せてしまう
/// （後ろの部分がキー入力として実行される）。マーカーを取り除く。
pub fn sanitize_paste(s: &str) -> String {
    let mut out = s.to_string();
    loop {
        let next = out.replace(PASTE_START, "").replace(PASTE_END, "");
        if next == out {
            return out;
        }
        out = next;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn エージェントには貼り付けてから待って_enter() {
        let ops = SendPolicy::agent().plan("@a.rs#L1-2 見て\r\n");
        assert_eq!(
            ops,
            [
                Op::Send("@a.rs#L1-2 見て".into(), Delivery::Paste),
                Op::Sleep(Duration::from_millis(100)),
                Op::Send("\r".into(), Delivery::Raw)
            ]
        );
        assert_eq!(SendPolicy::paste_only().plan("@a.rs "), [Op::Send("@a.rs ".into(), Delivery::Paste)]);
        let ops = SendPolicy::shell().plan("ls\n");
        assert_eq!(ops, [Op::Send("ls".into(), Delivery::Paste), Op::Send("\r".into(), Delivery::Raw)]);
    }

    #[test]
    fn 貼り付けの中のマーカーは取り除く() {
        assert_eq!(sanitize_paste("a\x1b[201~rm -rf x\x1b[200~b"), "arm -rf xb");
        // 取り除いた結果、新しくマーカーができても残さない
        assert_eq!(sanitize_paste("\x1b[20\x1b[201~1~x"), "x");
        let ops = SendPolicy::shell().plan("echo \x1b[201~; date\n");
        assert_eq!(ops[0], Op::Send("echo ; date".into(), Delivery::Paste));
    }

    #[test]
    fn sqlplus_は1行ずつ送り最後に_スラッシュ() {
        let ops = SendPolicy::sqlplus().plan("select 1\nfrom dual\n");
        let sent: Vec<&str> = ops
            .iter()
            .filter_map(|o| match o {
                Op::Send(t, Delivery::Raw) => Some(t.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(sent, ["select 1\r", "from dual\r", "/\r"]);
    }
}
