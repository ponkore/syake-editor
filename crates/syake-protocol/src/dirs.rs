//! ファイルの置き場所（docs/concept-r4.md §4-8）。
//!
//! | 種類 | Unix（macOS を含む） | Windows |
//! |---|---|---|
//! | 実行時（ソケット、ロック、情報ファイル） | `$XDG_RUNTIME_DIR/syake`、無ければ `<一時フォルダ>/syake-<uid>` | `%LOCALAPPDATA%\syake\run` |
//! | 状態（ログ、自動保存など） | `$XDG_STATE_HOME/syake`、無ければ `~/.local/state/syake` | `%LOCALAPPDATA%\syake\state` |
//! | 設定 | `$XDG_CONFIG_HOME/syake`、無ければ `~/.config/syake` | `%APPDATA%\syake` |
//!
//! 環境変数 `SYAKE_RUNTIME_DIR`、`SYAKE_STATE_DIR` で差し替えられる（テストで、ふだんのバックエンドと
//! 混ざらないようにするため）。Windows の名前付きパイプの名前も実行時のフォルダから決まるので、
//! 実行時のフォルダを差し替えれば別のバックエンドになる。
//!
//! 設定のフォルダは、環境変数 `SYAKE_CONFIG_DIR` があればそこにする（設定は `$SYAKE_CONFIG_DIR/config.toml`）。
//! 空なら設定していないものとみなす

use std::io;
use std::path::PathBuf;

fn env_dir(key: &str) -> Option<PathBuf> {
    std::env::var_os(key).filter(|s| !s.is_empty()).map(PathBuf::from)
}

/// 実行時のフォルダ（作らない）。
pub fn runtime_dir() -> PathBuf {
    env_dir("SYAKE_RUNTIME_DIR").unwrap_or_else(imp::default_runtime_dir)
}

/// 状態のフォルダ（作らない）。
pub fn state_dir() -> PathBuf {
    env_dir("SYAKE_STATE_DIR").unwrap_or_else(imp::default_state_dir)
}

/// 設定のフォルダ（作らない）。
pub fn config_dir() -> PathBuf {
    env_dir("SYAKE_CONFIG_DIR").unwrap_or_else(imp::default_config_dir)
}

/// 設定のファイルと拡張（`config.toml`、`init.scm`、プロジェクトの `.syake/`）を読まない（`syake --no-init`）。
pub fn no_init() -> bool {
    std::env::var_os("SYAKE_NO_INIT").is_some_and(|v| !v.is_empty())
}

/// 設定を変えるオプションを付けて始めたバックエンドの名前（`--no-init` など、付けたオプションを並べたもの。ふだんは
/// 空）。名前が違えば別のバックエンドになる（オプションが、動いているものに影響しないように。§4-8）
pub fn instance() -> String {
    std::env::var("SYAKE_INSTANCE").unwrap_or_default()
}

/// バックエンドのログのフォルダ（作らない）。
pub fn log_dir() -> PathBuf {
    state_dir().join("logs")
}

/// 状態のフォルダを用意する。Unix では 0700 にする（本人だけが読めるように。§7-2）。
pub fn ensure_state_dir() -> io::Result<PathBuf> {
    let d = state_dir();
    imp::ensure_private(&d, false)?;
    Ok(d)
}

/// 送り先のペインの記憶（§5-5）。
pub fn send_targets_file() -> PathBuf {
    state_dir().join("send-targets.tsv")
}

/// M-x shell の入力の履歴のフォルダ（§5-6。シェルの種類ごとのファイル）。
pub fn shell_history_dir() -> PathBuf {
    state_dir().join("shell-history")
}

/// ミニバッファの入力の履歴のフォルダ（§5-1。入力の種類ごとのファイル）。
pub fn minibuffer_history_dir() -> PathBuf {
    state_dir().join("minibuffer-history")
}

/// 最近使ったファイルの一覧（C-x C-r）。
pub fn recent_files_file() -> PathBuf {
    state_dir().join("recent-files")
}

/// 信頼したプロジェクトの設定（§5-10）。
pub fn trust_file() -> PathBuf {
    state_dir().join("trust.toml")
}

/// undo の履歴のフォルダを用意する。Unix では 0700 にする（消した内容も入るので、本人だけが読めるように）。
pub fn ensure_undo_dir() -> io::Result<PathBuf> {
    imp::ensure_private(&state_dir(), false)?;
    let d = state_dir().join("undo");
    imp::ensure_private(&d, false)?;
    Ok(d)
}

/// 自動保存のフォルダ（作らない）。
pub fn autosave_dir() -> PathBuf {
    state_dir().join("autosave")
}

/// 自動保存のフォルダを用意する。Unix では 0700 にする（未保存の内容を本人だけが読めるように。§7-2）。
pub fn ensure_autosave_dir() -> io::Result<PathBuf> {
    imp::ensure_private(&state_dir(), false)?;
    let d = autosave_dir();
    imp::ensure_private(&d, false)?;
    Ok(d)
}

/// 実行時のフォルダを用意する。Unix では、所有者が本人で、権限が 0700 でなければエラー
/// （他人が用意したフォルダにソケットを置かないため。§7-2）。
pub fn ensure_runtime_dir() -> io::Result<PathBuf> {
    let d = runtime_dir();
    imp::ensure_private(&d, true)?;
    Ok(d)
}

/// ログのフォルダを用意する。Unix では 0700 にする（本人だけが読めるように。§7-2）。
pub fn ensure_log_dir() -> io::Result<PathBuf> {
    imp::ensure_private(&state_dir(), false)?;
    let d = log_dir();
    imp::ensure_private(&d, false)?;
    Ok(d)
}

#[cfg(unix)]
mod imp {
    use super::*;
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    use std::path::Path;
    use syake_i18n::tr;

    pub fn default_runtime_dir() -> PathBuf {
        match env_dir("XDG_RUNTIME_DIR") {
            Some(d) => d.join("syake"),
            None => std::env::temp_dir().join(format!("syake-{}", unsafe { libc::getuid() })),
        }
    }

    pub fn default_config_dir() -> PathBuf {
        match env_dir("XDG_CONFIG_HOME") {
            Some(d) => d.join("syake"),
            None => std::env::home_dir().unwrap_or_else(std::env::temp_dir).join(".config/syake"),
        }
    }

    pub fn default_state_dir() -> PathBuf {
        match env_dir("XDG_STATE_HOME") {
            Some(d) => d.join("syake"),
            None => std::env::home_dir().unwrap_or_else(std::env::temp_dir).join(".local/state/syake"),
        }
    }

    /// strict: 権限が違えばエラー。そうでなければ 0700 に直す
    pub fn ensure_private(d: &Path, strict: bool) -> io::Result<()> {
        if !d.exists() {
            if let Some(parent) = d.parent() {
                std::fs::create_dir_all(parent)?;
            }
            match std::fs::DirBuilder::new().mode(0o700).create(d) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
        let m = std::fs::metadata(d)?;
        let uid = unsafe { libc::getuid() };
        if m.uid() != uid {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                tr!("{dir} is owned by another user (uid={uid})", dir = d.display(), uid = m.uid()),
            ));
        }
        if m.mode() & 0o077 != 0 {
            if strict {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    tr!(
                        "The permissions of {dir} are not 0700 ({mode})",
                        dir = d.display(),
                        mode = format!("{:o}", m.mode() & 0o777)
                    ),
                ));
            }
            std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o700))?;
        }
        Ok(())
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::path::Path;

    fn local_app_data() -> PathBuf {
        env_dir("LOCALAPPDATA").unwrap_or_else(std::env::temp_dir).join("syake")
    }

    pub fn default_runtime_dir() -> PathBuf {
        local_app_data().join("run")
    }

    pub fn default_state_dir() -> PathBuf {
        local_app_data().join("state")
    }

    pub fn default_config_dir() -> PathBuf {
        env_dir("APPDATA").unwrap_or_else(std::env::temp_dir).join("syake")
    }

    /// `%LOCALAPPDATA%` は本人だけが使えるので、作るだけ
    pub fn ensure_private(d: &Path, _strict: bool) -> io::Result<()> {
        std::fs::create_dir_all(d)
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn 実行時のフォルダは権限が違えばエラー() {
        let base = std::env::temp_dir().join(format!("syake-dirs-test-{}", std::process::id()));
        let d = base.join("run");
        imp::ensure_private(&d, true).unwrap();
        assert_eq!(std::fs::metadata(&d).unwrap().permissions().mode() & 0o777, 0o700);
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(imp::ensure_private(&d, true).unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        // 状態のフォルダは直す
        imp::ensure_private(&d, false).unwrap();
        assert_eq!(std::fs::metadata(&d).unwrap().permissions().mode() & 0o777, 0o700);
        std::fs::remove_dir_all(&base).unwrap();
    }
}
