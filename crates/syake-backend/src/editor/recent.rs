//! 最近使ったファイル（C-x C-r。emacs の recentf に当たるもの）。
//!
//! - ファイルのバッファをウィンドウに出すたびに、いちばん新しいものにする（開いたときだけでなく、C-x b などで戻った
//!   ときも。候補を選んでいる間の下見は数えない）。`syake --wait` で開いたファイル（コミットのメッセージなど）は残さない
//! - 状態のフォルダの `recent-files` に、1 行に 1 つ、新しいものほど後ろに書く（書き方は [`super::history`]）。
//!   バックエンドはプロジェクトごとに動くが、ファイルは 1 つなので、ほかのプロジェクトで使ったものも出る
//! - 残す数は設定の `files.recent_max`（0 なら残さない）
//! - 消えたファイルは、候補に出さない（残した記録は消さない。つないでいないドライブのこともあるため）

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use syake_i18n::tr;

use super::files::same_file;
use super::minibuf::Read;
use super::{Editor, history};

/// 候補のファイルがあるかを確かめるのに待つ時間。過ぎたら、残りはあるものとして出す（つながらないネットワークの
/// ドライブなどで、止まらないように）
const EXISTS_WAIT: Duration = Duration::from_millis(200);

impl Editor {
    /// ウィンドウに出したバッファ `b` のファイルを、いちばん新しいものにする
    pub(super) fn note_recent(&mut self, id: u32, b: u32) {
        let max = self.global.recent_max;
        let Some(path) = self.bufs.get(&b).and_then(|e| e.file.as_ref()).map(|f| f.path.clone()) else { return };
        // 候補を選んでいる間の下見と、--wait のファイル
        let skip = self.recent_hold
            || self.views.get(&id).is_none_or(|v| v.mini.is_some())
            || self.views.values().any(|v| v.waits_for(&path));
        if max == 0 || skip {
            return;
        }
        if self.recent.is_none() {
            // 初めてのときに読む（多すぎれば、ここで書き直す）
            self.recent = Some(self.load_recent());
        }
        let text = path.to_string_lossy().into_owned();
        let list = self.recent.as_mut().expect("上で読んだ");
        if list.last() == Some(&text) {
            return;
        }
        list.retain(|x| *x != text);
        list.push(text);
        if list.len() > max {
            list.drain(..list.len() - max);
        }
        if let Some(file) = &self.recent_file {
            history::append(file, list.last().expect("足した"));
        }
    }

    fn load_recent(&self) -> Vec<String> {
        self.recent_file.as_ref().map_or_else(Vec::new, |f| history::load(f, self.global.recent_max, true))
    }

    /// 最近使ったファイル（新しい順。いま表示しているファイルは最後。消えたものは除く）
    pub(super) fn recent_files(&mut self, id: Option<u32>) -> Vec<PathBuf> {
        if self.global.recent_max == 0 {
            return Vec::new();
        }
        // ほかのバックエンドが足したものも出すので、読み直す
        if self.recent_file.is_some() || self.recent.is_none() {
            self.recent = Some(self.load_recent());
        }
        let list = self.recent.as_deref().unwrap_or_default().iter().rev().map(PathBuf::from).collect();
        let mut list = existing(list, EXISTS_WAIT);
        let cur = id.and_then(|id| self.cur(id).file.as_ref()).map(|f| f.path.clone());
        if let Some(i) = cur.and_then(|c| list.iter().position(|p| same_file(p, &c))) {
            list[i..].rotate_left(1);
        }
        list
    }

    /// C-x C-r: 最近使ったファイルから選んで開く
    pub(super) fn recent_file(&mut self, id: u32) -> Result<(), String> {
        let files: Vec<String> = self.recent_files(Some(id)).iter().map(|p| self.short_path(p)).collect();
        if files.is_empty() {
            return Err(match self.global.recent_max {
                0 => tr!("Recent files are not kept (files.recent_max is 0)"),
                _ => tr!("There are no recent files"),
            });
        }
        self.read(id, tr!("Recent file: "), "", None, Read::RecentFile(files));
        Ok(())
    }
}

/// あるファイルだけにする。`wait` を過ぎたら、まだ確かめていないものは残す
fn existing(list: Vec<PathBuf>, wait: Duration) -> Vec<PathBuf> {
    let (tx, rx) = std::sync::mpsc::channel();
    let paths = list.clone();
    std::thread::spawn(move || {
        for p in paths {
            // 確かめられない（権限が無いなど）ものは、あるものとする
            if tx.send(Path::try_exists(&p).unwrap_or(true)).is_err() {
                return;
            }
        }
    });
    let until = Instant::now() + wait;
    let ok: Vec<bool> =
        list.iter().map(|_| rx.recv_timeout(until.saturating_duration_since(Instant::now())).unwrap_or(true)).collect();
    list.into_iter().zip(ok).filter(|(_, ok)| *ok).map(|(p, _)| p).collect()
}
