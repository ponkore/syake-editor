//! ファイラー（yazi）との連携（docs/concept-r4.md §5-8）。
//!
//! - `C-x d`（filer）でファイラーを出す。始める場所は、いまのファイル（そのフォルダで、そのファイルに
//!   カーソルを置く）。`C-u C-x d` ならプロジェクトのルート。`C-x C-f` でフォルダを決めたときは、そのフォルダ
//! - yazi で開いた（`--chooser-file` に書いた）ファイルを、すべて開く。最後のものを表示する
//! - フォルダを 1 つだけ選んだら（yazi はフォルダの上の Enter でも書く）、そのフォルダで yazi を開き直す
//! - **出し方は 2 つ**。どちらも終わったら [`Editor::filer_done`] で受け取る
//!   - 端末のペイン（`set-filer-launcher!` で拡張が決める。tmux の popup、WezTerm の別ペインなど）。
//!     バックエンドが専用のスレッドでコマンドを動かす（[`crate::filer`]）
//!   - 端末の明け渡し（拡張が決めていないときの組み込み。クライアントが端末を一時的に yazi に渡す）。
//!     バックエンドは端末を持たないので、編集スレッドは頼みを [`Editor::filer_requests`] に積む

use std::path::{Path, PathBuf};
use syake_i18n::tr;

use syake_term::detect;

use super::Editor;
use crate::filer::{FilerReq, Wait};

/// クライアントに頼む、ファイラーの起動
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilerRequest {
    pub program: String,
    pub start: PathBuf,
    /// ファイラーに足す環境変数（[`Editor::filer_env`]）
    pub env: Vec<(String, String)>,
}

/// 拡張が `filer-run` / `filer-run-pane` で頼んだ起動（ホスト関数の中では動かせないので、
/// [`Editor::filer_launch`] が Steel から戻ってから動かす）
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FilerLaunch {
    pub command: Vec<String>,
    pub wait: Wait,
    /// C-g で閉じるときのコマンド（`filer-run` の 2 つ目の引数。無ければ、ペインの ID でアダプタが閉じる）
    pub cancel: Option<Vec<String>>,
}

impl Editor {
    /// ファイラーで選んだファイルを開く（`C-x d`。`root` ならプロジェクトのルートから）
    pub(super) fn filer(&mut self, id: u32, root: bool) -> Result<(), String> {
        let start = match (&self.project, root) {
            (Some(p), true) => p.clone(),
            _ => self.filer_start(id),
        };
        self.filer_at(id, start)
    }

    /// `start` からファイラーを出す
    pub(super) fn filer_at(&mut self, id: u32, start: PathBuf) -> Result<(), String> {
        let program = self.global.filer_program.trim().to_string();
        if program.is_empty() {
            return Err(tr!("No file manager is configured (filer.program in the settings)"));
        }
        if self.views[&id].filer_pending.is_some() {
            return Err(tr!("The file manager is already running"));
        }
        self.request_filer(id, program, start);
        Ok(())
    }

    /// 拡張が決めた出し方（端末のペイン）があればそれで、無ければクライアントに端末を明け渡してもらう
    fn request_filer(&mut self, id: u32, program: String, start: PathBuf) {
        self.views.get_mut(&id).expect("ある").filer_pending = Some(start.clone());
        self.filer_env = self.filer_env(&program);
        if self.filer_launch(id, &program, &start) {
            return;
        }
        let env = self.filer_env.clone();
        self.filer_requests.push((id, FilerRequest { program, start, env }));
    }

    /// ファイラーに足す環境変数。yazi なら、中の C-g で閉じられるように、C-g を足した設定のフォルダを作って
    /// `YAZI_CONFIG_HOME` で渡す（設定の filer.yazi_ctrl_g。作れなければ足さない）
    pub(super) fn filer_env(&mut self, program: &str) -> Vec<(String, String)> {
        if !self.global.filer_yazi_ctrl_g || !crate::filer::is_yazi(program) {
            return Vec::new();
        }
        // テストでは、ふだんの状態のフォルダを使わない。フォルダを決めたテストだけが作る
        #[cfg(test)]
        let Some(dest) = self.test_yazi_config.clone() else { return Vec::new() };
        #[cfg(not(test))]
        let dest = syake_protocol::dirs::state_dir().join("yazi-config");
        match crate::filer::yazi_overlay(crate::filer::yazi_user_config().as_deref(), &dest) {
            Ok(()) => vec![("YAZI_CONFIG_HOME".into(), dest.display().to_string())],
            Err(e) => {
                self.log_message(&tr!(
                    "Cannot write the yazi settings that add C-g (starting it without them): {error}",
                    error = e
                ));
                Vec::new()
            }
        }
    }

    /// C-g: 端末のペインのファイラーを動かしていれば閉じる（選ばずに戻る）。閉じたなら true
    pub(super) fn filer_cancel(&mut self, id: u32) -> bool {
        if self.views.get(&id).is_none_or(|v| v.filer_pending.is_none()) || !self.filer_jobs.cancel(id) {
            return false;
        }
        self.echo(id, tr!("Closing the file manager"));
        true
    }

    /// 拡張の launcher（`set-filer-launcher!`）を呼び、頼まれたコマンドを動かし始める。
    /// launcher が無い、エラーになった、何も頼まなかったときは false（組み込みの出し方に落とす）。
    /// 起動の直後で Engine をまだ作っている間も false（そのときだけは、端末を明け渡す形になる）
    fn filer_launch(&mut self, id: u32, program: &str, start: &Path) -> bool {
        if self.ext_filer_launcher().is_none() {
            return false;
        }
        let chooser = match crate::filer::chooser_file() {
            Ok(p) => p,
            Err(e) => {
                self.log_message(&tr!("Cannot create the temporary files for the file manager: {error}", error = e));
                return false;
            }
        };
        let dir = if start.is_dir() { start.to_path_buf() } else { start.parent().unwrap_or(start).to_path_buf() };
        let launch = self.ext_filer_launch(id, program, start, &chooser, &dir);
        let Some(launch) = launch else {
            // 組み込みの出し方に落とすので、一時ファイルは要らない
            let _ = std::fs::remove_file(&chooser);
            return false;
        };
        let env = self.term_env(id);
        let kind = detect::candidates(&env).first().map(|c| c.kind);
        let req = FilerReq {
            command: launch.command,
            cwd: dir,
            env,
            kind,
            wait: launch.wait,
            chooser,
            cancel: launch.cancel,
        };
        self.filer_jobs.start(id, req);
        true
    }

    /// 端末のペインのファイラーが終わった（編集スレッドのループが呼ぶ）
    pub fn poll_filer(&mut self) {
        for done in self.filer_jobs.take() {
            match done.result {
                Ok(paths) => self.filer_done(done.view, paths, None),
                Err(e) => self.filer_done(done.view, Vec::new(), Some(e)),
            }
        }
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

    /// ファイラーが終わった（クライアントから、または端末のペインから）
    pub fn filer_done(&mut self, id: u32, paths: Vec<String>, error: Option<String>) {
        let Some(v) = self.views.get_mut(&id) else { return };
        let start = v.filer_pending.take();
        if let Some(e) = error {
            let msg = tr!(
                "Cannot start the file manager: {error} (change filer.program in the settings, or how it is shown with set-filer-launcher!)",
                error = e
            );
            self.log_message(&msg);
            self.echo(id, msg);
            return;
        }
        // 相対パスなら、始めた場所から見たパスにする（yazi は絶対パスを書くが、ほかのファイラーのため。
        // クライアントが動かす形では、クライアントが絶対パスにしてから送ってくる）
        let base = start.unwrap_or_default();
        let paths: Vec<PathBuf> = paths.iter().map(|p| absolute(p, &base)).filter(|p| p.is_absolute()).collect();
        if paths.is_empty() {
            self.echo(id, tr!("No file was chosen"));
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
            if dirs.is_empty() { String::new() } else { tr!(". Folders are not opened ({n})", n = dirs.len()) };
        if paths.len() > 1 {
            self.echo(id, tr!("Opened {n} files (C-x b switches between them){skipped}", n = opened, skipped));
        }
    }
}

/// 相対パスなら、始めた場所から見たパスにする
fn absolute(p: &str, start: &Path) -> PathBuf {
    let path = Path::new(p);
    if path.is_absolute() || start.as_os_str().is_empty() {
        return path.to_path_buf();
    }
    let base = if start.is_dir() { start } else { start.parent().unwrap_or(start) };
    base.join(path)
}
