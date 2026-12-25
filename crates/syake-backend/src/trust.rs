//! 信頼したプロジェクトの設定（docs/concept-r4.md §5-10）。
//!
//! - プロジェクトの設定（`<ルート>/.syake/config.toml`）のうち、プログラムを動かす設定（LSP のコマンド、
//!   ファイラーなど）は、その**内容**を信頼したときだけ使う。内容が変われば（エージェントや git pull が
//!   書き換えたら）、また信頼を求める（neovim の exrc と同じ）
//! - 信頼した内容は、ハッシュではなく中身をそのまま、状態のフォルダの `trust.toml` に残す（変わったときに、
//!   前に信頼した内容からの差分を見せられるように）
//! - ユーザーの設定はいつも信頼する

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use syake_i18n::tr;

use toml_edit::{DocumentMut, Item, Table, value};

/// 信頼した設定のファイルと、その内容
#[derive(Debug, Default)]
pub struct TrustStore {
    /// 書き出す先（None なら書き出さない。テスト）
    path: Option<PathBuf>,
    map: BTreeMap<PathBuf, String>,
}

impl TrustStore {
    /// 読む（無ければ空。読めない行は捨てる）
    pub fn load(path: PathBuf) -> Self {
        let mut map = BTreeMap::new();
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        if let Ok(doc) = text.parse::<DocumentMut>()
            && let Some(arr) = doc.get("trusted").and_then(Item::as_array_of_tables)
        {
            for t in arr.iter() {
                if let (Some(p), Some(c)) =
                    (t.get("config").and_then(Item::as_str), t.get("content").and_then(Item::as_str))
                {
                    // 前の版が残した Windows の `\\?\C:\...` も、ふつうの形で覚える
                    map.insert(syake_protocol::project::simplify(Path::new(p)), c.to_string());
                }
            }
        }
        Self { path: Some(path), map }
    }

    pub fn is_trusted(&self, config: &Path, content: &str) -> bool {
        self.map.get(&key(config)).is_some_and(|c| c == content)
    }

    /// 前に信頼した内容（いまの内容と違っても）
    pub fn previous(&self, config: &Path) -> Option<&str> {
        self.map.get(&key(config)).map(String::as_str)
    }

    pub fn trust(&mut self, config: &Path, content: &str) -> Result<(), String> {
        self.map.insert(key(config), content.to_string());
        self.save()
    }

    /// 信頼をやめる（信頼していなければ false）
    pub fn untrust(&mut self, config: &Path) -> Result<bool, String> {
        let had = self.map.remove(&key(config)).is_some();
        self.save()?;
        Ok(had)
    }

    fn save(&self) -> Result<(), String> {
        let Some(path) = &self.path else { return Ok(()) };
        let mut doc = DocumentMut::new();
        doc.decor_mut().set_prefix(
            "# Project configurations that syake-editor trusts (M-x trust-project). If the contents change, it asks again\n",
        );
        let mut arr = toml_edit::ArrayOfTables::new();
        for (p, c) in &self.map {
            let mut t = Table::new();
            t.insert("config", value(p.display().to_string()));
            t.insert("content", value(c.as_str()));
            arr.push(t);
        }
        doc.insert("trusted", Item::ArrayOfTables(arr));
        // 状態のフォルダなら本人だけが読めるように作る（テストでは、ほかのフォルダに書く）
        let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
        let ready = if dir == syake_protocol::dirs::state_dir() {
            syake_protocol::dirs::ensure_state_dir().map(|_| ())
        } else {
            std::fs::create_dir_all(&dir)
        };
        let r = ready.and_then(|_| {
            let tmp = path.with_extension("tmp");
            std::fs::write(&tmp, doc.to_string())?;
            std::fs::rename(&tmp, path)
        });
        r.map_err(|e| tr!("Cannot write to {path}: {error}", path = path.display(), error = e))
    }
}

/// 覚えるときの名前（シンボリックリンクなどで別の名前になっても同じものにする）
fn key(p: &Path) -> PathBuf {
    syake_protocol::project::canonical(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 内容ごとに信頼し_書き出して読み直す() {
        let dir = std::env::temp_dir().join(format!("syake-trust-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("trust.toml");
        let cfg = dir.join("config.toml");
        let content = "[lsp]\nrust.command = [\"evil\", \"'''\\\"\"]\n";
        let mut t = TrustStore::load(file.clone());
        assert!(!t.is_trusted(&cfg, content));
        t.trust(&cfg, content).unwrap();
        let t = TrustStore::load(file.clone());
        assert!(t.is_trusted(&cfg, content), "{}", std::fs::read_to_string(&file).unwrap());
        assert!(!t.is_trusted(&cfg, "[lsp]\n"), "内容が変われば信頼しない");
        assert_eq!(t.previous(&cfg), Some(content));
        let mut t = t;
        assert!(t.untrust(&cfg).unwrap());
        assert!(!TrustStore::load(file).is_trusted(&cfg, content));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
