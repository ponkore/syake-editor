//! プロジェクトのルートの検出と、接続先のバックエンドの決め方（docs/concept-r4.md §4-2、§5-10。§8 の A1、A2 の案）。
//!
//! - ファイルを指定して起動したら、**そのファイルから**ルートを探す。指定しなければカレントディレクトリから
//! - 親へたどり、次の順で探す。同じ順位の中では近いものを採る
//!   1. `.syake-project`（明示の印。monorepo の中の小さなプロジェクトなどに置く）
//!   2. `.git`（ディレクトリかファイル。worktree と submodule ではファイルになる）
//!   3. その他のパターン（`.jj`、`.hg`、`.vscode`）
//! - ホームディレクトリそのものは、`.syake-project` が無い限りルートにしない
//!   （`~/.vscode` や、ホームで git を使う dotfiles の管理で、ホーム全体が 1 つのプロジェクトになるのを防ぐ）
//! - どれも無ければ「プロジェクトなし」。プロジェクト外のファイルは、プロジェクトなしのバックエンド 1 つでまとめて扱う

use std::io;
use std::path::{Path, PathBuf};

use syake_i18n::tr;

pub const MARKER: &str = ".syake-project";
const VCS: &[&str] = &[".git"];
const OTHERS: &[&str] = &[".jj", ".hg", ".vscode"];

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Project {
    Root(PathBuf),
    None,
}

impl Project {
    /// ディレクトリから探す。
    pub fn detect(dir: &Path) -> Project {
        detect_with(dir, std::env::home_dir().as_deref(), None)
    }

    /// 開くファイルから探す。ファイルやフォルダがまだ無ければ、存在する一番近い親から探す。
    pub fn for_file(file: &Path) -> io::Result<Project> {
        let abs = if file.is_absolute() { file.to_path_buf() } else { std::env::current_dir()?.join(file) };
        let mut dir = if abs.is_dir() { abs.as_path() } else { abs.parent().unwrap_or(&abs) };
        while !dir.exists() {
            match dir.parent() {
                Some(p) => dir = p,
                None => break,
            }
        }
        Ok(Project::detect(dir))
    }

    /// カレントディレクトリから探す。
    pub fn for_cwd() -> io::Result<Project> {
        Ok(Project::detect(&std::env::current_dir()?))
    }

    pub fn root(&self) -> Option<&Path> {
        match self {
            Project::Root(p) => Some(p),
            Project::None => None,
        }
    }

    /// 表示用
    pub fn describe(&self) -> String {
        match self {
            Project::Root(p) => display_path(p),
            Project::None => tr!("(no project)"),
        }
    }

    /// 接続口の名前を決めるための文字列。Windows ではパスの大文字と小文字を区別しない
    pub(crate) fn id(&self) -> String {
        match self {
            Project::Root(p) => {
                let s = p.display().to_string();
                if cfg!(windows) { s.to_lowercase() } else { s }
            }
            Project::None => "\0noproject".into(),
        }
    }
}

/// パスを正規化する（シンボリックリンクとジャンクションをたどる）。たどれなければそのまま。
/// Windows では `\\?\` を外した、ふつうの形にする（[`simplify`]）
pub fn canonical(p: &Path) -> PathBuf {
    p.canonicalize().map(|c| simplify(&c)).unwrap_or_else(|_| p.to_path_buf())
}

/// Windows の `\\?\C:\...`（canonicalize の結果）を `C:\...` に、`\\?\UNC\srv\share` を `\\srv\share` にする。
/// LSP のサーバー、git、ミニバッファに渡すパスを、ふつうの形にそろえる（サーバーは `\\?\` の URI を
/// 自分の知っているファイルと結び付けられない）。ふつうの形で扱えない長さ（260 文字以上）なら、そのまま
pub fn simplify(p: &Path) -> PathBuf {
    let Some(s) = p.to_str() else { return p.to_path_buf() };
    let out = if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = s.strip_prefix(r"\\?\")
        && let [d, b':', more @ ..] = rest.as_bytes()
        && d.is_ascii_alphabetic()
        && matches!(more, [] | [b'\\', ..])
    {
        rest.to_string()
    } else {
        return p.to_path_buf();
    };
    if out.len() >= 260 { p.to_path_buf() } else { PathBuf::from(out) }
}

/// `ceiling` があれば、それより上は探さない（テストで、一時フォルダの外にある本物のホームなどを
/// 見に行かないようにするため。Windows では一時フォルダがホームの下にある）。
fn detect_with(dir: &Path, home: Option<&Path>, ceiling: Option<&Path>) -> Project {
    let dir = canonical(dir);
    let home = home.map(canonical);
    let ceiling = ceiling.map(canonical);
    let find = |patterns: &[&str], allow_home: bool| {
        dir.ancestors()
            .take_while(|d| ceiling.as_deref().is_none_or(|c| d.starts_with(c)))
            .filter(|d| allow_home || Some(*d) != home.as_deref())
            .find(|d| patterns.iter().any(|p| d.join(p).exists()))
            .map(Path::to_path_buf)
    };
    find(&[MARKER], true)
        .or_else(|| find(VCS, false))
        .or_else(|| find(OTHERS, false))
        .map_or(Project::None, Project::Root)
}

/// Windows の `\\?\C:\...`（canonicalize の結果）を、表示用に `C:\...` にする（[`simplify`]）
pub fn display_path(p: &Path) -> String {
    simplify(p).display().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    struct Tmp(PathBuf);
    impl Tmp {
        fn new(name: &str) -> Self {
            let p = std::env::temp_dir().join(format!("syake-project-test-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&p);
            fs::create_dir_all(&p).unwrap();
            // detect と同じ形（Windows では `\\?\` を外した形）にする
            Tmp(canonical(&p))
        }
        fn mk(&self, rel: &str) -> PathBuf {
            let p = self.0.join(rel);
            fs::create_dir_all(&p).unwrap();
            p
        }
        fn touch(&self, rel: &str) {
            fs::write(self.0.join(rel), "").unwrap();
        }
    }
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// 偽のホーム（`<一時フォルダ>/home`）で探す。一時フォルダより上は探さない
    fn detect(dir: &Path, home: &Path) -> Project {
        detect_with(dir, Some(home), home.parent())
    }

    #[test]
    fn 近い_git_を採る() {
        let t = Tmp::new("git");
        let home = t.mk("home");
        t.mk("home/repo/.git");
        t.mk("home/repo/sub/inner/.git");
        let src = t.mk("home/repo/src");
        let inner = t.mk("home/repo/sub/inner/x");
        assert_eq!(detect(&src, &home), Project::Root(t.0.join("home/repo")));
        assert_eq!(detect(&inner, &home), Project::Root(t.0.join("home/repo/sub/inner")));
    }

    #[test]
    fn worktree_の_git_ファイル() {
        let t = Tmp::new("worktree");
        let home = t.mk("home");
        t.mk("home/wt/src");
        t.touch("home/wt/.git");
        assert_eq!(detect(&t.0.join("home/wt/src"), &home), Project::Root(t.0.join("home/wt")));
    }

    #[test]
    fn 印は_git_より優先() {
        let t = Tmp::new("marker");
        let home = t.mk("home");
        t.mk("home/mono/.git");
        let pkg = t.mk("home/mono/packages/a/src");
        t.touch("home/mono/packages/a/.syake-project");
        assert_eq!(detect(&pkg, &home), Project::Root(t.0.join("home/mono/packages/a")));
        // 外側に印があれば、内側の .git（submodule など）より優先する
        t.mk("home/mono/packages/a/vendor/lib/.git");
        let lib = t.mk("home/mono/packages/a/vendor/lib/src");
        assert_eq!(detect(&lib, &home), Project::Root(t.0.join("home/mono/packages/a")));
    }

    #[test]
    fn その他のパターンは_git_の後() {
        let t = Tmp::new("others");
        let home = t.mk("home");
        t.mk("home/outer/.git");
        t.mk("home/outer/inner/.vscode");
        let d = t.mk("home/outer/inner/src");
        assert_eq!(detect(&d, &home), Project::Root(t.0.join("home/outer")));
        let t2 = Tmp::new("others2");
        let home2 = t2.mk("home");
        t2.mk("home/p/.hg");
        let d2 = t2.mk("home/p/src");
        assert_eq!(detect(&d2, &home2), Project::Root(t2.0.join("home/p")));
    }

    #[test]
    fn ホームはルートにしない() {
        let t = Tmp::new("home");
        let home = t.mk("home");
        t.mk("home/.vscode");
        t.mk("home/.git");
        let d = t.mk("home/notes");
        assert_eq!(detect(&d, &home), Project::None);
        // 印があればホームでもよい
        t.touch("home/.syake-project");
        assert_eq!(detect(&d, &home), Project::Root(home.clone()));
    }

    #[test]
    fn まだ無いファイルは存在する親から() {
        let t = Tmp::new("newfile");
        t.mk("repo/.git");
        let p = Project::for_file(&t.0.join("repo/new/dir/file.rs")).unwrap();
        assert_eq!(p, Project::Root(t.0.join("repo")));
    }

    #[test]
    fn 表示用のパス() {
        assert_eq!(display_path(Path::new(r"\\?\C:\Users\a")), r"C:\Users\a");
        assert_eq!(display_path(Path::new(r"\\?\UNC\srv\share")), r"\\srv\share");
        assert_eq!(display_path(Path::new("/home/a")), "/home/a");
    }

    #[test]
    fn ふつうの形のパスにする() {
        let s = |p: &str| simplify(Path::new(p));
        assert_eq!(s(r"\\?\C:\"), PathBuf::from(r"C:\"));
        assert_eq!(s(r"\\?\c:\Projects\a.rs"), PathBuf::from(r"c:\Projects\a.rs"));
        assert_eq!(s(r"\\?\UNC\srv\share\a.rs"), PathBuf::from(r"\\srv\share\a.rs"));
        // ドライブ文字でないもの、長すぎるものはそのまま
        assert_eq!(s(r"\\?\Volume{x}\a"), PathBuf::from(r"\\?\Volume{x}\a"));
        let long = format!(r"\\?\C:\{}", "a".repeat(300));
        assert_eq!(s(&long), PathBuf::from(&long));
        assert_eq!(s("/home/a"), PathBuf::from("/home/a"));
        // Windows では canonicalize の結果から外す
        let d = canonical(&std::env::temp_dir());
        assert!(!d.display().to_string().starts_with(r"\\?\"), "{}", d.display());
    }
}
