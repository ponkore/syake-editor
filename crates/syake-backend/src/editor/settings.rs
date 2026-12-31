//! バッファごとに決まる設定（major mode ごとの設定。docs/concept-r4.md §4-6）。
//!
//! - 当てはめる順（後のものほど優先する）: 既定値 → 設定のファイル（`[mode.<名前>]` は、バッファの言語、モードの
//!   `parent`、モードの順）→ editorconfig（字下げとタブの幅だけ）→ そのバッファだけの値（拡張の
//!   `set-buffer-setting!`、display-line-numbers-mode）
//! - [`config::PER_MODE`] の設定は、`View::settings` や `Editor::global` ではなく、[`Editor::local`] から読む
//! - 描画の間に何度も読むので、当てはめたものをバッファに取っておく。言語、モード、設定が変わったら捨てる

use std::rc::Rc;

use super::{BufEntry, Editor};
use crate::config::{self, Ctx, Settings};
use crate::config_edit;
use crate::file::EditorConfig;
use syake_i18n::tr;
use toml_edit::Value;

/// editorconfig の字下げと、行末の空白
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct IndentEc {
    tabs: Option<bool>,
    width: Option<usize>,
    tab_width: Option<usize>,
    trim: Option<bool>,
}

impl IndentEc {
    pub(super) fn new(ec: &EditorConfig) -> Self {
        Self { tabs: ec.indent_tabs, width: ec.indent_size, tab_width: ec.tab_width, trim: ec.trim_trailing }
    }

    /// 設定に重ねる。変えた設定の名前を返す
    fn apply(&self, s: &mut Settings) -> Vec<&'static str> {
        let mut keys = Vec::new();
        if let Some(t) = self.trim {
            s.trim_trailing_whitespace = t;
            keys.push("files.trim_trailing_whitespace");
        }
        if let Some(n) = self.tab_width {
            s.tab_width = n.clamp(1, 16);
            keys.push("editor.tab_width");
        }
        if let Some(t) = self.tabs {
            s.indent_tabs = t;
            keys.push("editor.indent_tabs");
        }
        // タブで字下げするとだけ書いてあれば、1 段はタブ 1 つ（設定の幅は使わない）
        if let Some(n) = self.width.or((self.tabs == Some(true)).then_some(0)) {
            s.indent_width = n;
            keys.push("editor.indent_width");
        }
        keys
    }
}

/// 設定と、それぞれをどこで決めたか（既定のままのものは無い）
type Resolved = (Settings, Vec<(&'static str, String)>);

impl Editor {
    /// ビュー `id` のいまのバッファの設定
    pub(super) fn local(&self, id: u32) -> Rc<Settings> {
        self.settings_of(Some(id), self.views[&id].buf)
    }

    /// バッファ `b` の設定（`view` の端末で。ビューが無ければ、端末の条件のあるプロファイルは当てはめない）
    pub(super) fn settings_of(&self, view: Option<u32>, b: u32) -> Rc<Settings> {
        let term = view.and_then(|id| self.views.get(&id)?.term.term_program.as_deref());
        let e = &self.bufs[&b];
        if let Some((_, s)) = e.local.borrow().iter().find(|(t, _)| t.as_deref() == term) {
            return s.clone();
        }
        let s = Rc::new(self.resolve_settings(term, e).0);
        e.local.borrow_mut().push((term.map(str::to_string), s.clone()));
        s
    }

    pub(super) fn resolve_settings(&self, term: Option<&str>, e: &BufEntry) -> Resolved {
        let (mut s, mut origins) = self.config.resolve(&Ctx::for_term(term).with_modes(self.mode_names(e)));
        let mut from = |key: &'static str, at: String| {
            origins.retain(|(k, _)| *k != key);
            origins.push((key, at));
        };
        for key in e.indent_ec.apply(&mut s) {
            from(key, ".editorconfig".into());
        }
        for (key, v) in &e.own_settings {
            // 入れるときに確かめた
            let _ = s.set(key, v);
            from(key, tr!("this buffer"));
        }
        (s, origins)
    }

    /// 設定を当てはめるときの、バッファの言語とモードの名前（後のものほど優先する）
    pub(super) fn mode_names(&self, e: &BufEntry) -> Vec<String> {
        let mut names: Vec<String> = e.lang.map(|l| l.name.to_string()).into_iter().collect();
        if let Some(m) = self.ext.buffer_mode(e) {
            names.extend(self.ext.mode_chain(m).into_iter().rev().map(str::to_string));
        }
        names
    }

    /// そのバッファだけの値を決める（None なら、設定のファイルの値に戻す）
    pub(super) fn set_own_setting(&mut self, b: u32, key: &str, v: Option<Value>) -> Result<(), String> {
        let v = v.map(|v| config::check_local(key, &v).map(|k| (k, v))).transpose()?;
        let e = self.bufs.get_mut(&b).expect("ある");
        e.own_settings.retain(|(k, _)| *k != key);
        e.own_settings.extend(v);
        self.forget_local(b);
        Ok(())
    }

    /// 設定の値を、ユーザーの設定のファイルの `place`（基本の設定なら空、`["mode", "rust"]` など）に書き込んで反映する
    /// （None なら消す）。基本の設定で、ほかの所（プロファイル、プロジェクトの設定）で決めた値が勝って、端末 `term` での値が
    /// 書いたとおりにならなければ false を返す
    pub(super) fn save_setting(
        &mut self,
        term: Option<&str>,
        place: &[String],
        key: &str,
        v: Option<Value>,
    ) -> Result<bool, String> {
        let mut want = Settings::default();
        if let Some(v) = &v {
            want.set(key, v)?;
        }
        let default = Settings::default().get(key).ok_or_else(|| tr!("There is no setting named {key}", key))?;
        // モードとプロファイルでは、消すだけ（既定値のコメントに戻さない）
        let sample = if place.is_empty() { default.as_str() } else { "" };
        let path: Vec<&str> = place.iter().map(String::as_str).chain(key.split('.')).collect();
        self.edit_config(|old| match &v {
            Some(v) => config_edit::set(old, &path, v),
            None => config_edit::unset(old, &path, sample),
        })?;
        Ok(!place.is_empty() || self.config.resolve(&Ctx::for_term(term)).0.get(key) == want.get(key))
    }

    /// キー `keys` の割り当てを、設定のファイルに書き込んで反映する（`cmd` が None なら消す、空なら割り当てを外す）
    pub(super) fn save_key_binding(&mut self, place: &[String], keys: &str, cmd: Option<&str>) -> Result<(), String> {
        let want = super::keymap::parse_keys(keys)?;
        // 同じキーを別の書き方で書いてあれば、そちらを変える
        let places = self.config.places(0);
        let written = places.iter().filter(|p| p.path == place).flat_map(|p| &p.keys);
        let same = written.map(|k| k.0.as_str()).find(|k| super::keymap::parse_keys(k).is_ok_and(|k| k == want));
        let mut path: Vec<&str> = place.iter().map(String::as_str).collect();
        path.extend(["keys", same.unwrap_or(keys)]);
        self.edit_config(|old| match cmd {
            Some(c) => config_edit::set(old, &path, &c.into()),
            None => config_edit::unset(old, &path, ""),
        })
    }

    /// プロファイル `name` の条件を書き込む（空の条件は消す。無いプロファイルなら作る）
    pub(super) fn save_profile(&mut self, name: &str, when: &[(&str, Vec<String>)]) -> Result<(), String> {
        let exists = self.config.places(0).iter().any(|p| p.path == ["profile", name]);
        let value = |xs: &Vec<String>| match xs.as_slice() {
            [x] => Value::from(x.as_str()),
            xs => xs.iter().map(String::as_str).collect::<toml_edit::Array>().into(),
        };
        self.edit_config(|old| {
            if !exists {
                let when: Vec<_> = when.iter().filter(|w| !w.1.is_empty()).map(|(k, v)| (*k, value(v))).collect();
                return config_edit::add_profile(old, name, &when);
            }
            when.iter().try_fold(old.to_string(), |src, (k, v)| {
                let path = ["profile", name, "when", k];
                if v.is_empty() {
                    config_edit::unset(&src, &path, "")
                } else {
                    config_edit::set(&src, &path, &value(v))
                }
            })
        })
    }

    /// ユーザーの設定のファイルを `f` で書き換えて、反映する。新しいエラーが出るなら、書き込まない
    fn edit_config(&mut self, f: impl FnOnce(&str) -> Result<String, String>) -> Result<(), String> {
        let path = self
            .config_paths
            .first()
            .cloned()
            .ok_or_else(|| tr!("The configuration files are not used (--no-init)"))?;
        // 開いて直している途中なら、書き込むと食い違う
        let editing = |e: &BufEntry| {
            e.buf.is_modified() && e.file.as_ref().is_some_and(|f| super::files::same_file(&f.path, &path))
        };
        if let Some(e) = self.bufs.values().find(|e| editing(e)) {
            return Err(tr!("{name} has unsaved changes (save it first)", name = e.name));
        }
        let src = match std::fs::read_to_string(&path) {
            Ok(s) => Some(s),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(tr!("Cannot read {path}: {error}", path = self.show_path(&path), error = e)),
        };
        let old = src.unwrap_or_else(config::template);
        let new = f(&old)?;
        if new == old {
            return Ok(());
        }
        let before = config::check_text(&path, &old).len();
        if let Some(e) = config::check_text(&path, &new).into_iter().next().filter(|_| before == 0) {
            return Err(e.msg);
        }
        let dir = path.parent().map_or(Ok(()), std::fs::create_dir_all);
        dir.map_err(|e| e.to_string())
            .and_then(|()| crate::file::write(&path, new.as_bytes()).map_err(|e| e.to_string()))
            .map_err(|e| tr!("Cannot write {path}: {error}", path = self.show_path(&path), error = e))?;
        self.check_config();
        self.check_files();
        self.update_watch();
        Ok(())
    }

    /// 当てはめたバッファの設定を捨てる（次に使うときに決め直す）
    pub(super) fn forget_local(&mut self, b: u32) {
        if let Some(e) = self.bufs.get_mut(&b) {
            e.local.get_mut().clear();
        }
    }

    pub(super) fn forget_all_local(&mut self) {
        for e in self.bufs.values_mut() {
            e.local.get_mut().clear();
        }
    }

    /// 設定に書いたモードの名前のうち、言語にも、`define-mode` のモードにも無いものの知らせ
    pub(super) fn unknown_mode_notice(&self) -> Option<String> {
        let known = |m: &str| crate::syntax::named(m).is_some() || self.ext.has_major_mode(m);
        let bad: Vec<String> =
            self.config.modes.iter().filter(|(m, _)| !known(m)).map(|(m, at)| format!("{m} ({at})")).collect();
        (!bad.is_empty()).then(|| {
            tr!("The settings name languages or modes that do not exist: {names}", names = bad.join(&tr!(", ")))
        })
    }
}
