//! ファイラー（yazi）との連携（docs/concept-r4.md §5-8）。
//!
//! - `C-x d`（filer）で、クライアントの端末を一時的に yazi に明け渡す。始める場所は、いまのファイル
//!   （そのフォルダで、そのファイルにカーソルを置く）。`C-u C-x d` ならプロジェクトのルート
//! - yazi で開いた（`--chooser-file` に書いた）ファイルを、すべて開く。最後のものを表示する
//! - フォルダを 1 つだけ選んだら（yazi はフォルダの上の Enter でも書く）、そのフォルダで yazi を開き直す
//! - yazi はクライアントが動かす（バックエンドは端末を持たないので）。編集スレッドは頼みを
//!   [`Editor::filer_requests`] に積み、終わったら [`Editor::filer_done`] で受け取る

use std::path::{Path, PathBuf};

use super::Editor;

/// クライアントに頼む、ファイラーの起動
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilerRequest {
    pub program: String,
    pub start: PathBuf,
}

impl Editor {
    /// ファイラーで選んだファイルを開く（`C-x d`。`root` ならプロジェクトのルートから）
    pub(super) fn filer(&mut self, id: u32, root: bool) -> Result<(), String> {
        let program = self.global.filer_program.trim().to_string();
        if program.is_empty() {
            return Err("ファイラーが設定されていない（設定の filer.program）".into());
        }
        if self.views[&id].filer_pending {
            return Err("ファイラーはもう動いている".into());
        }
        let start = match (&self.project, root) {
            (Some(p), true) => p.clone(),
            _ => self.filer_start(id),
        };
        self.request_filer(id, program, start);
        Ok(())
    }

    fn request_filer(&mut self, id: u32, program: String, start: PathBuf) {
        self.views.get_mut(&id).expect("ある").filer_pending = true;
        self.filer_requests.push((id, FilerRequest { program, start }));
    }

    /// ファイラーを始める場所（いまのファイルがあれば、そのファイル。無ければ既定のディレクトリ）
    fn filer_start(&self, id: u32) -> PathBuf {
        match &self.cur(id).file {
            Some(f) if f.path.is_file() => f.path.clone(),
            _ => {
                let d = self.default_directory(id);
                // 消えたディレクトリなら、残っている上のディレクトリ
                d.ancestors().find(|a| a.is_dir()).map(Path::to_path_buf).unwrap_or(d)
            }
        }
    }

    /// ファイラーが終わった（クライアントから）
    pub fn filer_done(&mut self, id: u32, paths: Vec<String>, error: Option<String>) {
        let Some(v) = self.views.get_mut(&id) else { return };
        v.filer_pending = false;
        if let Some(e) = error {
            let msg = format!("ファイラーを起動できない: {e}（設定の filer.program で変えられる）");
            self.log_message(&msg);
            self.echo(id, msg);
            return;
        }
        let paths: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).filter(|p| p.is_absolute()).collect();
        if paths.is_empty() {
            self.echo(id, "ファイルを選ばなかった");
            return;
        }
        // フォルダを 1 つだけ選んだ（フォルダの上で Enter を押した）。そのフォルダで開き直す
        if let [dir] = &paths[..]
            && dir.is_dir()
        {
            let program = self.global.filer_program.trim().to_string();
            self.request_filer(id, program, dir.clone());
            return;
        }
        // 前から開き、最後のものを表示する（開けなかったものは、そのときの知らせが残る）。フォルダは開かない
        let (dirs, files): (Vec<&PathBuf>, Vec<&PathBuf>) = paths.iter().partition(|p| p.is_dir());
        let mut opened = 0;
        for p in &files {
            self.find_file(id, p, false);
            opened += usize::from(self.buffer_of_path(p).is_some());
        }
        let skipped =
            if dirs.is_empty() { String::new() } else { format!("。フォルダ {} 個は開かない", dirs.len()) };
        if paths.len() > 1 {
            self.echo(id, format!("{opened} 個のファイルを開いた（C-x b で切り替える）{skipped}"));
        }
    }
}
