//! 外部変更の検知のきっかけ（docs/concept-r4.md §5-14）。
//!
//! - ファイルではなく、ファイルのあるディレクトリを監視する（rename や削除で監視が外れないように）
//! - 短い間に届いたイベントはまとめる。イベントは「きっかけ」としてだけ使い、変わったかどうかは
//!   編集スレッドがファイルの中身のハッシュで判断する

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use notify::{RecursiveMode, Watcher};

/// イベントをまとめる時間
const DEBOUNCE: Duration = Duration::from_millis(80);

pub struct DirWatcher {
    inner: notify::RecommendedWatcher,
    dirs: BTreeSet<PathBuf>,
}

impl DirWatcher {
    /// `on_change` は、監視しているディレクトリで何かが変わったときに（まとめてから）呼ばれる。
    /// 引数は変わったパス（OS によっては、ディレクトリだけのこともある）
    pub fn new(on_change: impl Fn(Vec<PathBuf>) + Send + 'static) -> notify::Result<Self> {
        let (tx, rx) = mpsc::channel::<Vec<PathBuf>>();
        let inner = notify::recommended_watcher(move |r: notify::Result<notify::Event>| match r {
            Ok(ev) if !ev.kind.is_access() => {
                let _ = tx.send(ev.paths);
            }
            Ok(_) => {}
            // 取りこぼした（イベントが多すぎたなど）。どこが変わったか分からないので、確かめてもらう
            Err(_) => {
                let _ = tx.send(Vec::new());
            }
        })?;
        std::thread::Builder::new()
            .name("watch".into())
            .spawn(move || {
                while let Ok(mut paths) = rx.recv() {
                    while let Ok(more) = rx.recv_timeout(DEBOUNCE) {
                        paths.extend(more);
                    }
                    paths.sort();
                    paths.dedup();
                    on_change(paths);
                }
            })
            .map_err(notify::Error::io)?;
        Ok(Self { inner, dirs: BTreeSet::new() })
    }

    /// 監視するディレクトリを `dirs` にする（増えたものを加え、減ったものを外す）
    pub fn set(&mut self, dirs: &[&Path]) {
        let want: BTreeSet<PathBuf> = dirs.iter().map(|d| d.to_path_buf()).collect();
        for d in self.dirs.difference(&want) {
            let _ = self.inner.unwatch(d);
        }
        for d in want.difference(&self.dirs) {
            if let Err(e) = self.inner.watch(d, RecursiveMode::NonRecursive) {
                log!("{} を監視できない: {e}", d.display());
            }
        }
        self.dirs = want;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ディレクトリの変更をまとめて知らせる() {
        let dir = std::env::temp_dir().join(format!("syake-watch-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let dir = dir.canonicalize().unwrap();
        let (tx, rx) = mpsc::channel();
        let mut w = DirWatcher::new(move |p| tx.send(p).unwrap()).unwrap();
        w.set(&[&dir]);
        // 監視が始まるのを少し待つ（macOS の FSEvents は、監視を始める前の変更を知らせることがある）
        std::thread::sleep(Duration::from_millis(200));
        while rx.try_recv().is_ok() {}
        // 一時ファイルに書いて rename する（エディタや整形ツールの書き方）
        let tmp = dir.join("a.txt.tmp");
        for i in 0..5 {
            std::fs::write(&tmp, format!("{i}")).unwrap();
            std::fs::rename(&tmp, dir.join("a.txt")).unwrap();
        }
        let got = rx.recv_timeout(Duration::from_secs(5)).expect("知らせが来ない");
        assert!(got.is_empty() || got.iter().any(|p| p.starts_with(&dir)), "{got:?}");
        // まとめているので、5 回の書き換えでも知らせは少ない
        std::thread::sleep(Duration::from_millis(300));
        assert!(rx.try_iter().count() < 4);
        w.set(&[]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
