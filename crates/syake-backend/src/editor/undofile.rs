//! undo の履歴をファイルに残す（設定の `files.undo_history`。既定では残さない）。
//!
//! - 保存するたびに、状態のフォルダの `undo/` に書く（消した内容も入るので、本人だけが読める）。書くのは自動保存の
//!   スレッドで行い、編集を待たせない
//! - 開いたときに、中身が書いたときと同じなら戻す。外で変わっていれば、位置が合わないので使わない
//! - 保存していない編集は入らない（自動保存から戻せば、1 回の編集として、この履歴の続きになる）
//! - `--wait` と `--edit` で開いたファイル（コミットのメッセージなど）は残さない
//! - 長く使わないものは、バックエンドの起動のときに消す（[`KEEP`]）
//!
//! 形式: `syake-undo 1` の行、`path: `、`text: `（本文のハッシュ）、`sum: `（記録のハッシュ）の行、空行、その後に
//! [`syake_buffer::Buffer::undo_dump`] のバイト列

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::Editor;
use crate::autosave::{fnv1a, key_path, stem_for};

const MAGIC: &str = "syake-undo 1";

/// 1 つのファイルに残す記録の大きさ
const LIMIT: usize = 4 * 1024 * 1024;

/// 最後に書いてから、これだけたてば消す
const KEEP: Duration = Duration::from_secs(90 * 24 * 60 * 60);

fn header(path: &Path, text: &str, data: &[u8]) -> String {
    let path = key_path(path);
    format!("{MAGIC}\npath: {}\ntext: {:016x}\nsum: {:016x}\n\n", path.display(), fnv1a(text.as_bytes()), fnv1a(data))
}

/// 見出しが、`path` の本文 `text` と記録に合っていれば、記録を返す
fn body<'a>(bytes: &'a [u8], path: &Path, text: &str) -> Option<&'a [u8]> {
    let at = bytes.windows(2).position(|w| w == b"\n\n")? + 2;
    let (head, data) = bytes.split_at(at);
    (head == header(path, text, data).as_bytes()).then_some(data)
}

/// 長く使っていないものを消す
pub fn sweep(dir: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for f in rd.flatten().filter(|f| f.path().extension().is_some_and(|x| x == "undo")) {
        let old = f.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|d| d > KEEP);
        if old {
            let _ = std::fs::remove_file(f.path());
        }
    }
}

impl Editor {
    fn undo_file(&self, path: &Path) -> Option<PathBuf> {
        Some(self.undo_dir.as_ref()?.join(format!("{}.undo", stem_for(path))))
    }

    /// 保存したバッファ `b` の undo の履歴を書く
    pub(super) fn undo_file_save(&mut self, b: u32) {
        let Some(path) = self.bufs.get(&b).and_then(|e| e.file.as_ref()).map(|f| f.path.clone()) else { return };
        if !self.global.undo_history || self.waited(&path) {
            return;
        }
        let Some(file) = self.undo_file(&path) else { return };
        let e = self.bufs.get_mut(&b).expect("ある");
        let data = e.buf.undo_dump(LIMIT);
        let Some(a) = &self.autosave else { return };
        match data {
            Some(data) => {
                let mut bytes = header(&path, &e.buf.text(), &data).into_bytes();
                bytes.extend(data);
                a.write_raw(file, bytes);
            }
            None => a.remove_raw(file),
        }
    }

    /// 開いたばかりのバッファ `b` に、残してある履歴を戻す
    pub(super) fn undo_file_load(&mut self, b: u32) {
        if !self.global.undo_history {
            return;
        }
        let Some(path) = self.bufs[&b].file.as_ref().filter(|f| !f.lossy).map(|f| f.path.clone()) else { return };
        let Some(bytes) = self.undo_file(&path).and_then(|f| std::fs::read(f).ok()) else { return };
        let e = self.bufs.get_mut(&b).expect("ある");
        if let Some(data) = body(&bytes, &path, &e.buf.text())
            && !e.buf.undo_restore(data)
        {
            log!("{} の undo の履歴を読めない", path.display());
        }
    }

    /// 消したファイルの履歴も消す
    pub(super) fn undo_file_remove(&self, path: &Path) {
        if let (Some(a), Some(f)) = (&self.autosave, self.undo_file(path))
            && f.exists()
        {
            a.remove_raw(f);
        }
    }
}
