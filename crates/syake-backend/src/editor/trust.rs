//! プロジェクトの設定を信頼する（docs/concept-r4.md §5-10。覚えておく所は [`crate::trust`]）。
//!
//! - プロジェクトの設定に、プログラムを動かす設定（LSP のコマンド、ファイラー）があり、その内容を信頼して
//!   いなければ、その設定だけを外して読み、エコー領域とモードライン（`[未信頼の設定]`）で知らせる
//! - `M-x trust-project` で、設定の内容（前に信頼した内容があれば、そこからの差分）を見せて y / n で尋ねる。
//!   見せた内容を信頼する（尋ねている間にファイルが変わっても、変わった後の内容は信頼しない）
//! - `M-x untrust-project` で信頼をやめる

use std::path::PathBuf;
use syake_i18n::tr;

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
        Some(tr!(
            "{keys} in the project configuration runs programs, so it is not used until you trust it (M-x trust-project shows the contents)",
            keys = keys.join(&tr!(", "))
        ))
    }

    /// プロジェクトの設定を信頼する（M-x trust-project）
    pub(super) fn trust_project(&mut self, id: u32) -> Result<(), String> {
        // 設定（config.toml）が先、拡張（init.scm）が後
        let (path, content, mut text) = if let Some((path, content)) = self.config.untrusted_file.clone() {
            let mut text = format!(
                "{}\n\n{}\n",
                self.show_path(&path),
                tr!("This file has settings that run programs (they are not used until you trust it):")
            );
            for (k, at) in &self.config.untrusted {
                text.push_str(&format!("  {k}{}\n", tr!(" ({source})", source = at)));
            }
            (path, content, text)
        } else if let Some((path, content)) = self.ext.untrusted.clone() {
            let text = format!(
                "{}\n\n{}\n",
                self.show_path(&path),
                tr!("The extension of the project (a Steel program). It is not loaded until you trust it")
            );
            (path, content, text)
        } else {
            return Err(tr!("No settings need your trust (none run programs, or you already trust them)"));
        };
        match self.trust.previous(&path) {
            Some(prev) => {
                text.push_str(&tr!("\nChanges from the contents you trusted before:\n\n"));
                let u = super::diff::unified(prev, &content, 3);
                for l in &u.lines {
                    text.push_str(l);
                    text.push('\n');
                }
            }
            None => {
                text.push_str(&tr!("\nContents:\n\n"));
                text.push_str(&content);
            }
        }
        self.show_text(id, "*trust*", &text);
        self.ask(
            id,
            tr!("Trust these contents, and use the settings that run programs? (y / n) "),
            YesNo::Trust(path, content),
        );
        Ok(())
    }

    /// y / n の答え
    pub(super) fn trust_answer(&mut self, id: u32, path: PathBuf, content: String, yes: bool) {
        if !yes {
            self.echo(id, tr!("Not trusted (the settings that run programs are not used)"));
            return;
        }
        if let Err(e) = self.trust.trust(&path, &content) {
            self.echo(id, tr!("Cannot save the trust: {error}", error = e));
            return;
        }
        if path.file_name().is_some_and(|n| n == super::ext::INIT) {
            // 拡張は読み直す（読めたら知らせる）
            self.ext_reload();
            self.echo(id, tr!("Trusted the extension of the project (loading it)"));
            return;
        }
        self.reload_config(Some(id));
        if self.config.untrusted.is_empty() {
            let more = if self.ext.untrusted.is_some() {
                tr!(". For the extension (init.scm), run M-x trust-project again")
            } else {
                String::new()
            };
            self.echo(
                id,
                tr!("Trusted the project configuration (the settings that run programs are used){more}", more),
            );
        } else {
            // 尋ねている間にファイルが変わった
            self.echo(
                id,
                tr!("The settings changed while asking, so they are not trusted yet (run M-x trust-project again)"),
            );
        }
    }

    /// プロジェクトの設定の信頼をやめる（M-x untrust-project）
    pub(super) fn untrust_project(&mut self, id: u32) -> Result<(), String> {
        let Some(path) = self.config_paths.get(1).cloned() else {
            return Err(tr!("The project has no settings"));
        };
        let init = path.with_file_name(super::ext::INIT);
        let (a, b) = (self.trust.untrust(&path)?, self.trust.untrust(&init)?);
        if !a && !b {
            return Err(tr!("{path} is not trusted", path = self.show_path(&path)));
        }
        self.reload_config(Some(id));
        if b {
            self.ext_reload();
        }
        self.echo(id, tr!("Stopped trusting the project configuration"));
        Ok(())
    }
}
