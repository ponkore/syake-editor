//! ファイルを開く・保存する、外部変更（docs/concept-r4.md §5-14）。

use std::path::{Path, PathBuf};
use syake_i18n::tr;

use syake_buffer::Buffer;

use super::complete::Cand;
use super::diff::DiffKind;
use super::minibuf::{Read, YesNo};
use super::{BufEntry, Editor};
use crate::file::{self, EditorConfig, Format};
use crate::merge;

/// ファイルが消えたと判断するまで待つ時間（rename の直後に作り直す道具があるため）
pub const MISSING_GRACE: std::time::Duration = std::time::Duration::from_millis(500);

/// [`Editor::check_files`] の結果
#[derive(Debug, PartialEq, Eq)]
pub enum Recheck {
    No,
    /// この時間の後に、もう一度確かめる
    After(std::time::Duration),
}

/// バッファが開いているファイル
pub struct FileState {
    pub path: PathBuf,
    pub format: Format,
    /// 最後に読み込んだか保存した時点のディスクの中身のハッシュ。まだディスクに無いファイルは None
    pub disk_hash: Option<u64>,
    /// 読めないバイトを置き換え文字にした（保存すると壊れるので、保存しない）
    pub lossy: bool,
    /// 外部の変更と未保存の変更が衝突してマージしなかった。そのディスクの内容のハッシュ
    pub conflict: Option<u64>,
    /// ディスクから消えた（知らせ済み）
    pub missing: bool,
    /// 消えているのを一度見た（少し待ってから確かめ直す）
    missing_pending: bool,
}

impl FileState {
    fn new(path: PathBuf, format: Format, disk_hash: Option<u64>, lossy: bool) -> Self {
        Self { path, format, disk_hash, lossy, conflict: None, missing: false, missing_pending: false }
    }
}

/// ファイル名（バッファの名前と、短い知らせに使う）
pub(super) fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.display().to_string())
}

/// ミニバッファやエコー領域に見せるパス。Windows では区切りを `sep` にそろえる（macOS と Linux では、そのまま）
pub(super) fn path_text(p: &Path, sep: char) -> String {
    let s = p.display().to_string();
    match sep {
        _ if !cfg!(windows) => s,
        '/' => s.replace('\\', "/"),
        _ => s.replace('/', "\\"),
    }
}

/// パスを比べられる形にする（シンボリックリンクと、Windows の大文字と小文字）
pub(super) fn same_file(a: &Path, b: &Path) -> bool {
    let canon = |p: &Path| {
        let c = syake_protocol::project::canonical(p);
        if cfg!(windows) { PathBuf::from(c.to_string_lossy().to_lowercase()) } else { c }
    };
    a == b || canon(a) == canon(b)
}

impl Editor {
    /// ファイルの editorconfig。文字コードの指定が無ければ、設定の files.charset を使う
    /// （どちらも、その文字コードとして読めなければ中身から推測する）
    fn editorconfig(&self, path: &Path) -> EditorConfig {
        let mut ec = EditorConfig::for_path(path);
        if ec.charset.is_none()
            && let Some(c) = file::parse_coding(&self.global.charset)
        {
            ec.charset = Some((c.charset, c.bom));
        }
        ec
    }

    /// 新しいファイルの形式（editorconfig、無ければ設定の files.new_file_coding）
    pub(super) fn new_file_format(&self, path: &Path) -> file::Format {
        let d = file::parse_coding(&self.global.new_file_coding).expect("読み込むときに確かめた");
        EditorConfig::for_path(path).new_file_format_or(d)
    }

    /// 見せるパスの区切り（設定の display.path_separator。Windows だけで効く）
    pub(super) fn path_sep(&self) -> char {
        if cfg!(windows) && self.global.path_separator == "\\" { '\\' } else { '/' }
    }

    /// ミニバッファやエコー領域に見せるパス（区切りを設定に合わせる）
    pub(super) fn show_path(&self, p: &Path) -> String {
        path_text(p, self.path_sep())
    }

    /// 一覧などに見せる短いパス（ホームのフォルダを `~` にして、区切りを設定に合わせる。emacs の abbreviate-file-name）
    pub(super) fn short_path(&self, p: &Path) -> String {
        // Windows のパスは、大文字と小文字を区別しない
        let fold = |p: &Path| if cfg!(windows) { p.to_string_lossy().to_lowercase().into() } else { p.to_path_buf() };
        match std::env::home_dir().filter(|h| !h.as_os_str().is_empty()) {
            Some(home) if fold(p).starts_with(fold(&home)) => {
                let rest = p.components().skip(home.components().count());
                let short: PathBuf = std::iter::once(std::path::Component::Normal("~".as_ref())).chain(rest).collect();
                self.show_path(&short)
            }
            _ => self.show_path(p),
        }
    }

    /// ディレクトリを、ミニバッファの最初の文字列にする（後ろに区切りを付ける）
    pub(super) fn dir_input(&self, dir: &Path) -> String {
        let sep = self.path_sep();
        let mut s = self.show_path(dir);
        if !s.ends_with(sep) {
            s.push(sep);
        }
        s
    }

    /// ファイルを開くときの既定のディレクトリ（表示しているバッファのファイルのディレクトリ）
    pub(super) fn default_directory(&self, id: u32) -> PathBuf {
        // シェルのバッファでは、シェルのカレントディレクトリ（OSC 7）
        if let Some(d) = self.comint_dir(self.views[&id].buf) {
            return d;
        }
        if let Some(d) = self.vterm_dir(self.views[&id].buf) {
            return d;
        }
        self.cur(id)
            .file
            .as_ref()
            .and_then(|f| f.path.parent())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| self.default_dir.clone())
    }

    /// ビュー `id` が表示しているバッファのプロジェクトの名前（ルートのフォルダの名前。emacs の project-mode-line）。
    /// 既定のディレクトリ（ファイルのフォルダ、シェルのカレントディレクトリ）から探す。プロジェクトの外なら None
    pub(super) fn project_name(&mut self, id: u32) -> Option<String> {
        self.project_place(id).map(|p| p.0)
    }

    /// プロジェクトの名前と、ルートから見たフォルダ。フォルダごとに覚えておき、描くたびには探さない
    fn project_place(&mut self, id: u32) -> Option<(String, PathBuf)> {
        let dir = self.default_directory(id);
        if let Some(n) = self.project_names.get(&dir) {
            return n.clone();
        }
        let p = syake_protocol::project::Project::detect(&dir);
        let place = p.root().and_then(|r| {
            let name = r.file_name()?.to_string_lossy().into_owned();
            // ルートは、シンボリックリンクをたどった形のことがある
            let real = std::fs::canonicalize(&dir).ok();
            let from = |d: &Path| d.strip_prefix(r).ok().map(Path::to_path_buf);
            let rel = from(&dir).or_else(|| from(real.as_deref()?)).or_else(|| {
                let root = std::fs::canonicalize(r).ok()?;
                real.as_deref()?.strip_prefix(root).ok().map(Path::to_path_buf)
            });
            Some((name, rel.unwrap_or_default()))
        });
        self.project_names.insert(dir, place.clone());
        place
    }

    /// ファイルのバッファの場所を、フォルダごとに分けたもの（プロジェクトの中なら、プロジェクトの名前から。外なら
    /// ルートかホーム（`~`）から）
    pub(super) fn file_place(&mut self, id: u32) -> Option<Vec<String>> {
        let path = self.cur(id).file.as_ref()?.path.clone();
        let parts = |p: &Path| -> Vec<String> {
            p.components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .filter(|c| c != "/" && c != "\\")
                .collect()
        };
        Some(match self.project_place(id) {
            Some((name, dir)) => {
                let file = path.file_name().map(|n| n.to_string_lossy().into_owned());
                std::iter::once(name).chain(parts(&dir)).chain(file).collect()
            }
            None => parts(Path::new(&self.short_path(&path))),
        })
    }

    /// ミニバッファで入力したパスを、絶対パスにする（`~` を展開する）
    pub(super) fn expand_path(&self, id: u32, input: &str) -> PathBuf {
        let p = match input.strip_prefix('~') {
            Some(rest) if rest.is_empty() || rest.starts_with(['/', '\\']) => {
                let home = std::env::home_dir().unwrap_or_default();
                home.join(rest.trim_start_matches(['/', '\\']))
            }
            _ => PathBuf::from(input),
        };
        if p.is_absolute() { p } else { self.default_directory(id).join(p) }
    }

    /// ファイルを開いて、ビュー `id` に表示する。大きいファイルとバイナリファイルは、`force` でなければ尋ねる
    pub fn find_file(&mut self, id: u32, path: &Path, force: bool) {
        if !self.views.contains_key(&id) {
            return;
        }
        if let Err(e) = self.try_find_file(id, path, force) {
            self.echo(id, tr!("Cannot open {path}: {error}", path = self.show_path(path), error = e));
        }
    }

    fn try_find_file(&mut self, id: u32, path: &Path, force: bool) -> std::io::Result<()> {
        // すでに開いていれば、それを表示する
        if let Some(b) = self.bufs.values().find(|b| b.file.as_ref().is_some_and(|f| same_file(&f.path, path))) {
            let b = b.id;
            self.switch_to(id, b);
            return Ok(());
        }
        let ec = self.editorconfig(path);
        let (decoded, disk_hash) = match std::fs::metadata(path) {
            Ok(m) if m.is_dir() => return Err(std::io::Error::other(tr!("Cannot open a directory"))),
            Ok(m) => {
                let name = file_name(path);
                if !force && m.len() > self.global.large_file_mib << 20 {
                    let q = tr!("{name} is large ({size} MiB). Open it? (y / n) ", name, size = m.len() >> 20);
                    self.ask(id, q, YesNo::Open(path.to_path_buf()));
                    return Ok(());
                }
                let bytes = std::fs::read(path)?;
                if !force && file::looks_binary(&bytes) {
                    let q = tr!("{name} looks like a binary file. Open it? (y / n) ", name);
                    self.ask(id, q, YesNo::Open(path.to_path_buf()));
                    return Ok(());
                }
                (file::decode(&bytes, &ec), Some(file::hash(&bytes)))
            }
            // まだ無いファイルは空のバッファにする
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                (file::Decoded { text: String::new(), format: self.new_file_format(path), lossy: false }, None)
            }
            Err(e) => return Err(e),
        };
        let fmt = decoded.format.label();
        let lossy = decoded.lossy;
        let b = self.file_buffer(path, decoded, disk_hash);
        self.switch_to(id, b);
        self.update_watch();
        self.ext_hook(Some(id), b, "after-open", vec![super::ext::buffer_value(b)]);
        let name = &self.bufs[&b].name;
        let msg = match (lossy, disk_hash) {
            (true, _) => tr!(
                "{name} has bytes that cannot be decoded. This buffer will not be saved, to keep the file intact",
                name
            ),
            (false, None) => tr!("{name} (new file, {format})", name, format = fmt),
            (false, Some(_)) => tr!(
                "Opened {name} ({lines} lines, {format})",
                name,
                lines = self.bufs[&b].buf.line_count(),
                format = fmt
            ),
        };
        self.echo(id, msg);
        self.offer_recover(id, b);
        Ok(())
    }

    /// 読んだファイルのバッファを作る（言語、git、LSP をつなぐ。表示はしない）
    pub(super) fn file_buffer(&mut self, path: &Path, decoded: file::Decoded, disk_hash: Option<u64>) -> u32 {
        let b = self.create_buffer(&file_name(path), Buffer::from_text(&decoded.text));
        let lossy = decoded.lossy;
        self.bufs.get_mut(&b).expect("作った").file =
            Some(FileState::new(path.to_path_buf(), decoded.format, disk_hash, lossy));
        self.undo_file_load(b);
        self.set_language(b);
        self.git_attach(b);
        self.lsp_attach(b);
        b
    }

    /// ファイルのバッファを、尋ねずに開く（定義へ飛ぶときと、その下見。開いていればそのバッファ。表示はしない）。
    /// 大きいファイルとバイナリファイルは開かない
    pub(super) fn open_quietly(&mut self, path: &Path) -> Result<u32, String> {
        if let Some(b) = self.buffer_of_path(path) {
            return Ok(b);
        }
        let bytes = std::fs::read(path)
            .map_err(|e| tr!("Cannot open {path}: {error}", path = self.show_path(path), error = e))?;
        if bytes.len() as u64 > self.global.large_file_mib << 20 || file::looks_binary(&bytes) {
            return Err(tr!(
                "{path} is large or binary, so it was not opened (C-x C-f opens it)",
                path = self.show_path(path)
            ));
        }
        let ec = self.editorconfig(path);
        let decoded = file::decode(&bytes, &ec);
        let hash = file::hash(&bytes);
        let b = self.file_buffer(path, decoded, Some(hash));
        self.update_watch();
        Ok(b)
    }

    /// 開いたファイルに自動保存が残っていれば、復元するか尋ねる
    fn offer_recover(&mut self, id: u32, b: u32) {
        let Some(a) = &self.autosave else { return };
        let e = &self.bufs[&b];
        let Some(f) = &e.file else { return };
        let Some(rec) = a.read(&f.path) else { return };
        if rec.text == e.buf.text() {
            // 中身が同じなら、復元するものは無い
            a.remove(&f.path);
            return;
        }
        let (name, ago) = (&e.name, rec.ago());
        let q = if rec.disk_hash != f.disk_hash {
            tr!(
                "{name} has an auto-save file ({ago}; the file has changed since then). Recover it? (y / n) ",
                name,
                ago
            )
        } else {
            tr!("{name} has an auto-save file ({ago}). Recover it? (y / n) ", name, ago)
        };
        self.ask(id, q, YesNo::Recover(b));
    }

    /// 自動保存から復元する（1 つの undo のまとまりにする。保存するまでディスクは変えない）
    pub(super) fn recover(&mut self, id: u32, b: u32) {
        let Some(e) = self.bufs.get_mut(&b) else { return };
        let Some(f) = &e.file else { return };
        let Some(rec) = self.autosave.as_ref().and_then(|a| a.read(&f.path)) else {
            self.echo(id, tr!("The auto-save file was not found"));
            return;
        };
        let ours = e.buf.text();
        apply_diff(e, &ours, &rec.text);
        e.has_autosave = true;
        self.typing = None;
        let name = self.bufs[&b].name.clone();
        log!(
            "{} を自動保存から復元した",
            self.bufs[&b].file.as_ref().map(|f| f.path.display().to_string()).unwrap_or_default()
        );
        self.echo(id, tr!("Recovered {name} from the auto-save file (not saved yet; C-/ undoes this)", name));
    }

    /// ファイルから読み直す（revert-buffer）。`coding` があれば、その文字コードで読む。
    /// 未保存の変更があれば、`force` でなければ尋ねる。差分を編集として適用するので、ポイントは残り、undo できる
    pub(super) fn revert(&mut self, id: u32, b: u32, coding: Option<file::Coding>, force: bool) {
        let Some(e) = self.bufs.get(&b) else { return };
        let name = e.name.clone();
        let Some(f) = &e.file else {
            self.echo(id, tr!("{name} is not visiting a file", name));
            return;
        };
        if !force && e.buf.is_modified() {
            let q = tr!("Discard the unsaved changes to {name} and reread it? (y / n) ", name);
            self.ask(id, q, YesNo::Revert(b, coding));
            return;
        }
        let path = f.path.clone();
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(err) => {
                self.echo(id, tr!("Cannot read {path}: {error}", path = self.show_path(&path), error = err));
                return;
            }
        };
        let ec = self.editorconfig(&path);
        let decoded = match coding {
            Some(c) => file::decode_as(&bytes, c, &ec),
            None => file::decode(&bytes, &ec),
        };
        let e = self.bufs.get_mut(&b).expect("上で確かめた");
        let ours = e.buf.text();
        apply_diff(e, &ours, &decoded.text);
        e.buf.set_base();
        let f = e.file.as_mut().expect("上で確かめた");
        (f.disk_hash, f.format, f.lossy, f.conflict, f.missing) =
            (Some(file::hash(&bytes)), decoded.format, decoded.lossy, None, false);
        self.typing = None;
        // 文字コードを変えたかもしれないので、HEAD の内容も読み直す
        self.git_refresh(b);
        let label = decoded.format.label();
        log!("{} を読み直した（{label}）", path.display());
        let msg = if decoded.lossy {
            tr!(
                "Reread {name} as {coding}, but some bytes cannot be decoded. This buffer will not be saved",
                name,
                coding = label
            )
        } else {
            tr!("Reread {name} as {coding}", name, coding = label)
        };
        self.echo(id, msg);
    }

    /// 保存する（C-x C-s）。ファイルの無いバッファは、名前を尋ねる。
    /// ディスクの内容が外部で変わっていれば、`force` でなければ上書きするか尋ねる
    pub(super) fn save_buffer(&mut self, id: u32, b: u32, force: bool) {
        let e = &self.bufs[&b];
        let name = e.name.clone();
        let Some(f) = &e.file else {
            if e.name == super::SCRATCH || !e.read_only {
                self.start_write_file(id);
            }
            return;
        };
        if f.lossy {
            self.echo(
                id,
                tr!("{name} is not saved, because some characters could not be decoded when it was read", name),
            );
            return;
        }
        if !e.buf.is_modified() && f.disk_hash.is_some() && !f.missing {
            self.echo(id, tr!("(No changes need to be saved)"));
            return;
        }
        if !force {
            let disk = std::fs::read(&f.path).ok().map(|bytes| file::hash(&bytes));
            if disk.is_some() && disk != f.disk_hash {
                self.ask(id, tr!("{name} has changed on disk. Overwrite it? (y / n) ", name), YesNo::Overwrite(b));
                return;
            }
        }
        // 拡張の保存の前のフック（ここでの編集も保存する）
        self.ext_before_save(id, b);
        if self.bufs.contains_key(&b) && self.settings_of(Some(id), b).trim_trailing_whitespace {
            self.trim_trailing(b, None);
        }
        let Some(e) = self.bufs.get_mut(&b) else { return };
        let Some(f) = e.file.as_ref() else { return };
        // 末尾に改行が無ければ加える（元のファイルか editorconfig に従う）。undo できる 1 つの編集にする
        let len = e.buf.len_bytes();
        if f.format.final_newline && len > 0 && e.buf.slice(e.buf.prev_char(len)..len) != "\n" {
            e.buf.undo_boundary();
            e.buf.edit(len..len, "\n");
            e.buf.undo_boundary();
            self.typing = None;
        }
        let e = &self.bufs[&b];
        let f = e.file.as_ref().expect("上で確かめた");
        let bytes = match file::encode(&e.buf.text(), &f.format) {
            Ok(bytes) => bytes,
            Err(u) => {
                let msg = tr!(
                    "{char} cannot be encoded in {coding}, so the file was not saved",
                    char = u,
                    coding = f.format.charset.name()
                );
                self.echo(id, msg);
                return;
            }
        };
        let path = f.path.clone();
        match file::write(&path, &bytes) {
            Ok(method) => {
                let e = self.bufs.get_mut(&b).expect("ある");
                e.buf.set_base();
                let f = e.file.as_mut().expect("上で確かめた");
                (f.disk_hash, f.conflict, f.missing) = (Some(file::hash(&bytes)), None, false);
                let shown = self.show_path(&path);
                let msg = if method == file::Method::InPlace {
                    tr!("Saved {path} (rewritten in place)", path = shown)
                } else {
                    tr!("Saved {path}", path = shown)
                };
                self.echo(id, msg);
                self.lsp_saved(b);
                self.undo_file_save(b);
                // 言語が決まっていなければ、#! を書いて保存したかもしれないので決め直す（emacs と同じ）
                if self.bufs[&b].lang.is_none() {
                    self.set_language(b);
                    if self.bufs[&b].lang.is_some() {
                        self.lsp_attach(b);
                    }
                }
                self.ext_hook(Some(id), b, "after-save", vec![super::ext::buffer_value(b)]);
                // 設定のファイルなら、監視を待たずに読み直す
                if self.config_paths.contains(&path) {
                    self.check_config();
                }
                // アイコンの表も
                if self.icons_file().as_deref() == Some(path.as_path()) {
                    self.icons_check();
                }
                // テーマか訳のファイルなら、すぐに反映する（初めてフォルダを作ったなら、そこも監視する）
                let in_dir = |d: Option<PathBuf>| d.is_some_and(|d| path.parent() == Some(d.as_path()));
                if in_dir(self.theme_dir()) || in_dir(self.messages_dir()) {
                    self.check_config();
                    self.update_watch();
                }
                // 空にして保存したら、ファイルを消すか尋ねる（--wait のファイルは、頼んだプログラムが後で読む）
                if self.global.delete_empty
                    && self.bufs.get(&b).is_some_and(|e| e.buf.is_empty())
                    && !self.waited(&path)
                {
                    let name = &self.bufs[&b].name;
                    let q = tr!("{name} is empty. Delete the file and kill the buffer? (y / n) ", name);
                    self.ask(id, q, YesNo::DeleteEmpty(b, Vec::new()));
                }
            }
            Err(err) => self.echo(id, tr!("Cannot save {path}: {error}", path = self.show_path(&path), error = err)),
        }
    }

    /// 空にして保存したファイルを消して、バッファを閉じる。尋ねている間に、バッファかファイルに何か書かれていれば消さない
    pub(super) fn delete_empty(&mut self, id: u32, b: u32) {
        let Some(e) = self.bufs.get(&b) else { return };
        let Some(f) = &e.file else { return };
        let path = f.path.clone();
        let shown = self.show_path(&path);
        let disk = std::fs::read(&path).ok().map(|bytes| file::hash(&bytes));
        if !e.buf.is_empty() || disk.is_none() || disk != f.disk_hash {
            let name = e.name.clone();
            self.echo(id, tr!("{name} was not deleted, because it has changed since it was saved", name));
            return;
        }
        if let Err(err) = std::fs::remove_file(&path) {
            self.echo(id, tr!("Cannot delete {path}: {error}", path = shown, error = err));
            return;
        }
        self.undo_file_remove(&path);
        self.kill_and_ask(id, b);
        // プレビューも閉じるか尋ねていなければ、知らせる
        if self.views.get(&id).is_some_and(|v| v.mini.is_none()) {
            self.echo(id, tr!("Deleted {path}", path = shown));
        }
    }

    /// 別の名前で保存する（C-x C-w）。すでにあるファイルなら、上書きするか尋ねる
    pub(super) fn write_file(&mut self, id: u32, path: PathBuf, force: bool) {
        let b = self.views[&id].buf;
        if path.is_dir() {
            self.echo(id, tr!("{path} is a directory", path = self.show_path(&path)));
            return;
        }
        let same = self.bufs[&b].file.as_ref().is_some_and(|f| same_file(&f.path, &path));
        if !force && !same && path.exists() {
            self.ask(
                id,
                tr!("{name} already exists. Overwrite it? (y / n) ", name = file_name(&path)),
                YesNo::WriteOver(b, path),
            );
            return;
        }
        let format = match &self.bufs[&b].file {
            Some(f) => f.format,
            None => self.new_file_format(&path),
        };
        let name = file_name(&path);
        let e = self.bufs.get_mut(&b).expect("ある");
        // 元のファイルの自動保存は消す（新しい名前で書き出し直す）
        if let (true, Some(f), Some(a)) = (std::mem::take(&mut e.has_autosave), &e.file, &self.autosave) {
            a.remove(&f.path);
        }
        e.name = String::new();
        e.file = Some(FileState::new(path, format, None, false));
        let name = self.unique_name(&name);
        self.bufs.get_mut(&b).expect("ある").name = name;
        self.set_language(b);
        self.git_attach(b);
        self.lsp_attach(b);
        self.note_recent(id, b);
        self.save_buffer(id, b, true);
        self.update_watch();
    }

    /// 未保存のファイルのバッファを、1 つずつ尋ねて保存する（C-x s）
    pub(super) fn save_some_buffers(&mut self, id: u32) {
        let rest: Vec<u32> = self
            .bufs
            .values()
            .filter(|e| e.file.as_ref().is_some_and(|f| !f.lossy) && e.buf.is_modified())
            .map(|e| e.id)
            .collect();
        self.ask_save_next(id, rest);
    }

    pub(super) fn ask_save_next(&mut self, id: u32, mut rest: Vec<u32>) {
        rest.retain(|b| self.bufs.contains_key(b));
        if rest.is_empty() {
            self.echo(id, tr!("(No files need saving)"));
            return;
        }
        let b = rest[0];
        let name = &self.bufs[&b].name;
        self.ask(id, tr!("Save {name}? (y / n, ! saves all the rest) ", name), YesNo::SaveSome(rest));
    }

    /// C-x s の `!`: 残りをすべて保存する。確かめが要るもの（外部で変わったなど）と、保存できないものは残して知らせる
    pub(super) fn save_rest(&mut self, id: u32, rest: Vec<u32>) {
        let (mut n, mut held) = (0, Vec::new());
        for b in rest {
            if !self.bufs.contains_key(&b) {
                continue;
            }
            self.save_buffer(id, b, false);
            if let Some(v) = self.views.get_mut(&id) {
                v.mini = None;
            }
            match self.bufs.get(&b) {
                Some(e) if e.buf.is_modified() => held.push(e.name.clone()),
                _ => n += 1,
            }
        }
        let mut msg = tr!("Saved {n} files", n);
        if !held.is_empty() {
            msg += &tr!("  Not saved: {names} (use C-x C-s in each)", names = held.join(", "));
        }
        self.echo(id, msg);
    }

    // -----------------------------------------------------------------------
    // 外部変更（§5-14）
    // -----------------------------------------------------------------------

    /// 監視するディレクトリを、開いているファイルのディレクトリにする
    pub(super) fn update_watch(&mut self) {
        let mut dirs: Vec<PathBuf> =
            self.bufs.values().filter_map(|e| e.file.as_ref()?.path.parent().map(Path::to_path_buf)).collect();
        // 設定のファイルのフォルダ（あれば。保存したら読み直す）
        dirs.extend(self.config_paths.iter().filter_map(|p| p.parent()).filter(|d| d.is_dir()).map(Path::to_path_buf));
        // 設定のフォルダのテーマ（保存したら、すぐに色を変える）
        dirs.extend(self.theme_dir().filter(|d| d.is_dir()));
        // 設定のフォルダの訳（保存したら、すぐに読み直す）
        dirs.extend(self.messages_dir().filter(|d| d.is_dir()));
        // git のリポジトリのフォルダ（コミットや checkout で HEAD が変わったら、差分マーカーを作り直す）
        dirs.extend(self.git_dirs());
        dirs.sort();
        dirs.dedup();
        if let Some(w) = &mut self.watcher {
            let refs: Vec<&Path> = dirs.iter().map(PathBuf::as_path).collect();
            w.set(&refs);
        }
    }

    /// 開いているファイルがディスクで変わっていないか確かめ、変わっていれば反映する。
    /// 監視のイベント、クライアントの接続、端末のフォーカスをきっかけに呼ぶ。
    /// ファイルが消えていたら、少し待ってからもう一度確かめる（rename の直後に作り直す道具があるため）
    pub fn check_files(&mut self) -> Recheck {
        let ids: Vec<u32> = self.bufs.keys().copied().collect();
        let mut recheck = Recheck::No;
        for b in ids {
            if self.check_file(b) != Recheck::No {
                recheck = Recheck::After(MISSING_GRACE);
            }
        }
        recheck
    }

    fn check_file(&mut self, b: u32) -> Recheck {
        let Some(e) = self.bufs.get_mut(&b) else { return Recheck::No };
        let name = e.name.clone();
        let Some(f) = &mut e.file else { return Recheck::No };
        match std::fs::read(&f.path) {
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                if f.disk_hash.is_none() || f.missing {
                    // まだ保存していない新しいファイル、または知らせ済み
                    Recheck::No
                } else if !f.missing_pending {
                    f.missing_pending = true;
                    Recheck::After(MISSING_GRACE)
                } else {
                    f.missing_pending = false;
                    f.missing = true;
                    log!("{} はディスクから消えた", f.path.display());
                    self.echo_all(tr!(
                        "{name} was deleted from the disk (the buffer is kept; saving it creates the file again)",
                        name
                    ));
                    Recheck::No
                }
            }
            Err(err) => {
                log!("{} を読めない: {err}", f.path.display());
                Recheck::No
            }
            Ok(bytes) => {
                f.missing_pending = false;
                let h = file::hash(&bytes);
                if Some(h) == f.disk_hash {
                    f.missing = false;
                } else if f.conflict != Some(h) {
                    self.apply_external(b, &bytes, h);
                }
                Recheck::No
            }
        }
    }

    /// ディスクの内容（ハッシュは `h`）を反映する
    fn apply_external(&mut self, b: u32, bytes: &[u8], h: u64) {
        let ec = self.editorconfig(&self.bufs[&b].file.as_ref().expect("呼んだ側で確かめた").path);
        let e = self.bufs.get_mut(&b).expect("呼んだ側で確かめた");
        let name = e.name.clone();
        let f = e.file.as_mut().expect("呼んだ側で確かめた");
        let path = f.path.display().to_string();
        let decoded = file::decode(bytes, &ec);
        if decoded.lossy {
            f.conflict = Some(h);
            log!("{path} が外部で変わったが、読めないバイトがある");
            self.echo_all(tr!(
                "{name} was changed outside syake, but it has bytes that cannot be decoded, so it was not reread",
                name
            ));
            return;
        }
        let ours = e.buf.text();
        let modified = e.buf.is_modified();
        let target = if modified {
            match merge::merge3(&e.buf.base_text(), &ours, &decoded.text) {
                Ok(m) => m,
                Err(c) => {
                    f.conflict = Some(h);
                    log!("{path} の外部の変更が、未保存の変更と衝突した（{} か所）", c.count);
                    let cmd = super::keymap::Cmd::ResolveExternalConflict;
                    let command = self.keymap.keys_for(cmd).unwrap_or_else(|| format!("M-x {}", cmd.name()));
                    self.echo_all(tr!(
                        "Outside changes to {name} conflict with your unsaved changes ({count} places, from line {line}). Not merged ({command} chooses what to do)",
                        name,
                        count = c.count,
                        line = c.first_line,
                        command
                    ));
                    return;
                }
            }
        } else {
            decoded.text.clone()
        };
        apply_diff(e, &ours, &target);
        self.typing = None;
        let e = self.bufs.get_mut(&b).expect("ある");
        e.buf.set_base_text(&decoded.text);
        // 確認するまでモードラインに出す（C-x C-d で何が変わったかを見る。§5-3 の 2）
        e.unreviewed_external = true;
        let f = e.file.as_mut().expect("上で確かめた");
        (f.disk_hash, f.format, f.conflict, f.missing) = (Some(h), decoded.format, None, false);
        let cmd = super::keymap::Cmd::DiffSinceReviewed;
        let command = self.keymap.keys_for(cmd).unwrap_or_else(|| format!("M-x {}", cmd.name()));
        let msg = if modified {
            tr!(
                "Merged the outside changes to {name} (your unsaved changes are kept; {command} shows the changes)",
                name,
                command
            )
        } else {
            tr!("{name} was changed outside syake and reread ({command} shows the changes)", name, command)
        };
        log!("{path}: {msg}");
        self.echo_all(msg);
    }
}

/// 衝突をどうするかの候補（M-x resolve-external-conflict）
pub(super) fn conflict_cands() -> Vec<Cand> {
    [
        (
            "merge",
            tr!("Merge with conflict markers (<<<<<<< buffer, =======, >>>>>>> disk) and fix them in the buffer"),
        ),
        ("keep", tr!("Keep the buffer (ignore the changes on disk; saving overwrites them)")),
        ("disk", tr!("Use the contents on disk (discard the unsaved changes; C-/ undoes this)")),
        ("diff", tr!("Show the differences between the buffer and the disk (diff-buffer-with-file)")),
    ]
    .into_iter()
    .map(|(n, d)| Cand::new(n, d))
    .collect()
}

impl Editor {
    /// 外部の変更との衝突をどうするかを尋ねる（M-x resolve-external-conflict。§8 の B3）
    pub(super) fn resolve_conflict_start(&mut self, id: u32) -> Result<(), String> {
        let b = self.views[&id].buf;
        let e = &self.bufs[&b];
        if !e.file.as_ref().is_some_and(|f| f.conflict.is_some()) {
            return Err(tr!("{name} has no conflict with outside changes", name = e.name));
        }
        let prompt = tr!("{name} conflicts with outside changes. What to do?: ", name = e.name);
        self.read(id, prompt, "", None, Read::Conflict(b));
        Ok(())
    }

    /// 選んだとおりに衝突を片付ける。ディスクはもう一度読む（尋ねている間に変わったかもしれないので）
    pub(super) fn resolve_conflict(&mut self, id: u32, b: u32, choice: &str) {
        let Some(e) = self.bufs.get(&b) else { return };
        let name = e.name.clone();
        let Some(f) = e.file.as_ref().filter(|f| f.conflict.is_some()) else {
            self.echo(id, tr!("{name} has no conflict with outside changes", name));
            return;
        };
        let path = f.path.clone();
        if choice == "diff" {
            if self.views[&id].buf != b {
                self.switch_to(id, b);
            }
            if let Err(err) = self.show_diff(id, DiffKind::File) {
                self.echo(id, err);
            }
            return;
        }
        if choice == "disk" {
            self.revert(id, b, None, true);
            return;
        }
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(err) => {
                self.echo(id, tr!("Cannot read {path}: {error}", path = self.show_path(&path), error = err));
                return;
            }
        };
        let h = file::hash(&bytes);
        let decoded = file::decode(&bytes, &self.editorconfig(&path));
        if decoded.lossy {
            self.echo(
                id,
                tr!("The contents of {name} on disk have bytes that cannot be decoded (C-x RET r rereads it with another coding system)", name),
            );
            return;
        }
        let e = self.bufs.get_mut(&b).expect("上で確かめた");
        let ours = e.buf.text();
        let marked = match choice {
            "keep" => None,
            "merge" => {
                Some(merge::merge3_marked(&e.buf.base_text(), &ours, &decoded.text, (&tr!("Buffer"), &tr!("Disk"))))
            }
            _ => {
                self.echo(id, tr!("There is no choice named {choice}", choice));
                return;
            }
        };
        if let Some((m, _)) = &marked {
            apply_diff(e, &ours, m);
        }
        // ディスクの内容を基準にする（次の外部の変更は、これを祖先にしてマージする）。未保存の変更は残る
        e.buf.set_base_text(&decoded.text);
        let f = e.file.as_mut().expect("上で確かめた");
        (f.disk_hash, f.conflict, f.missing) = (Some(h), None, false);
        self.typing = None;
        let msg = match marked {
            None => tr!("Kept the buffer of {name} (the changes on disk were ignored; saving overwrites them)", name),
            Some((_, 0)) => tr!(
                "Merged the outside changes to {name} (the disk changed again, and there is no conflict any more)",
                name
            ),
            Some((m, n)) => {
                // ポイントを最初の印へ
                let first = if m.starts_with("<<<<<<< ") { Some(0) } else { m.find("\n<<<<<<< ").map(|i| i + 1) };
                if let Some(off) = first.filter(|_| self.views[&id].buf == b) {
                    self.set_point(id, off);
                }
                tr!("Marked {n} conflicts in {name} (fix the text from <<<<<<< to >>>>>>>, then save)", name, n)
            }
        };
        log!("{}: {msg}", path.display());
        self.echo(id, msg);
    }
}

impl Editor {
    /// 行末の空白とタブを消す（`range` があれば、その中の行だけ。読み取り専用の範囲は残す）。1 つの undo のまとまりにし、
    /// 消した行の数を返す
    pub(super) fn trim_trailing(&mut self, b: u32, range: Option<std::ops::Range<usize>>) -> usize {
        let buf = &mut self.bufs.get_mut(&b).expect("ある").buf;
        let range = range.unwrap_or(0..buf.len_bytes());
        let mut cuts = Vec::new();
        for l in buf.line_of(range.start)..=buf.line_of(range.end) {
            let text = buf.line(l);
            let keep = text.trim_end_matches([' ', '\t']).len();
            let start = buf.line_start(l);
            let r = (start + keep).max(range.start)..(start + text.len()).min(range.end);
            if r.start < r.end && !buf.blocks(&r, "") {
                cuts.push(r);
            }
        }
        if cuts.is_empty() {
            return 0;
        }
        self.typing = None;
        let buf = &mut self.bufs.get_mut(&b).expect("ある").buf;
        buf.undo_boundary();
        for r in cuts.iter().rev() {
            buf.edit(r.clone(), "");
        }
        buf.undo_boundary();
        cuts.len()
    }
}

/// 差分を「編集」として適用する（変わっていない部分の Anchor はそのまま残る）。1 つの undo のまとまりにする
pub(super) fn apply_diff(e: &mut BufEntry, ours: &str, target: &str) {
    e.buf.undo_boundary();
    for (range, text) in merge::changes(ours, target).into_iter().rev() {
        e.buf.edit(range, &text);
    }
    e.buf.undo_boundary();
}
