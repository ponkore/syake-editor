//! プロジェクトの設定を信頼する（docs/concept-r4.md §5-10。覚えておく所は [`crate::trust`]）。
//!
//! - プロジェクトの設定に、プログラムを動かす設定（LSP のコマンド、ファイラー）があり、その内容を信頼して
//!   いなければ、その設定だけを外して読み、エコー領域とモードライン（`[未信頼の設定]`）で知らせる
//! - `M-x trust-project` で、設定の内容（前に信頼した内容があれば、そこからの差分）を見せて y / n で尋ねる。
//!   見せた内容を信頼する（尋ねている間にファイルが変わっても、変わった後の内容は信頼しない）
//! - `M-x untrust-project` で信頼をやめる

use std::path::PathBuf;

use super::Editor;
use super::minibuf::YesNo;

impl Editor {
    /// プロジェクトの設定のファイル（ユーザーの設定の後ろのもの）を、信頼しているか
    pub(super) fn config_trusted(&self, path: &std::path::Path, content: &str) -> bool {
        self.config_paths.first().is_some_and(|u| u == path) || self.trust.is_trusted(path, content)
    }

    /// 信頼していないので外した設定を知らせる（設定を読み直して、外したものが変わったとき）
    pub(super) fn untrusted_notice(&self) -> Option<String> {
        let u = &self.config.untrusted;
        if u.is_empty() {
            return None;
        }
        let mut keys: Vec<&str> = u.iter().map(|(k, _)| *k).collect();
        keys.dedup();
        Some(format!(
            "プロジェクトの設定の {} はプログラムを動かすので、信頼するまで使わない（M-x trust-project で内容を見て信頼する）",
            keys.join("、")
        ))
    }

    /// プロジェクトの設定を信頼する（M-x trust-project）
    pub(super) fn trust_project(&mut self, id: u32) -> Result<(), String> {
        // 設定（config.toml）が先、拡張（init.scm）が後
        let (path, content, mut text) = if let Some((path, content)) = self.config.untrusted_file.clone() {
            let mut text = format!(
                "{}\n\nこのファイルには、プログラムを動かす設定がある（信頼するまで使わない）:\n",
                self.show_path(&path)
            );
            for (k, at) in &self.config.untrusted {
                text.push_str(&format!("  {k}（{at}）\n"));
            }
            (path, content, text)
        } else if let Some((path, content)) = self.ext.untrusted.clone() {
            let text = format!(
                "{}\n\nプロジェクトの拡張（Steel のプログラム）。信頼するまで読まない\n",
                self.show_path(&path)
            );
            (path, content, text)
        } else {
            return Err("信頼が要る設定は無い（プログラムを動かす設定が無いか、もう信頼している）".into());
        };
        match self.trust.previous(&path) {
            Some(prev) => {
                text.push_str("\n前に信頼した内容からの変更:\n\n");
                let u = super::diff::unified(prev, &content, 3);
                for l in &u.lines {
                    text.push_str(l);
                    text.push('\n');
                }
            }
            None => {
                text.push_str("\n内容:\n\n");
                text.push_str(&content);
            }
        }
        self.show_text(id, "*trust*", &text);
        self.ask(id, "この内容を信頼して、プログラムを動かす設定も使う？ (y / n) ", YesNo::Trust(path, content));
        Ok(())
    }

    /// y / n の答え
    pub(super) fn trust_answer(&mut self, id: u32, path: PathBuf, content: String, yes: bool) {
        if !yes {
            self.echo(id, "信頼しなかった（プログラムを動かす設定は使わない）");
            return;
        }
        if let Err(e) = self.trust.trust(&path, &content) {
            self.echo(id, format!("信頼を覚えられない: {e}"));
            return;
        }
        if path.file_name().is_some_and(|n| n == super::ext::INIT) {
            // 拡張は読み直す（読めたら知らせる）
            self.ext_reload();
            self.echo(id, "プロジェクトの拡張を信頼した（読み直す）");
            return;
        }
        self.reload_config(Some(id));
        if self.config.untrusted.is_empty() {
            let more = if self.ext.untrusted.is_some() {
                "。拡張（init.scm）は、もう一度 M-x trust-project で"
            } else {
                ""
            };
            self.echo(id, format!("プロジェクトの設定を信頼した（プログラムを動かす設定も使う）{more}"));
        } else {
            // 尋ねている間にファイルが変わった
            self.echo(id, "尋ねている間に設定が変わったので、まだ信頼していない（もう一度 M-x trust-project）");
        }
    }

    /// プロジェクトの設定の信頼をやめる（M-x untrust-project）
    pub(super) fn untrust_project(&mut self, id: u32) -> Result<(), String> {
        let Some(path) = self.config_paths.get(1).cloned() else {
            return Err("プロジェクトの設定は無い".into());
        };
        let init = path.with_file_name(super::ext::INIT);
        let (a, b) = (self.trust.untrust(&path)?, self.trust.untrust(&init)?);
        if !a && !b {
            return Err(format!("{} は信頼していない", self.show_path(&path)));
        }
        self.reload_config(Some(id));
        if b {
            self.ext_reload();
        }
        self.echo(id, "プロジェクトの設定の信頼をやめた");
        Ok(())
    }
}
