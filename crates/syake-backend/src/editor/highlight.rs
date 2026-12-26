//! 構文のハイライトを、バッファと描画につなぐ（解析と問い合わせは [`crate::syntax`]）。
//!
//! - ファイルを開いたとき（と、名前を変えて保存したとき）に、ファイル名から言語を決めて、裏で解析を始める
//! - 描画の前には、溜まった編集で構文木の位置をずらすだけにして、画面に見えている範囲だけに色を付ける。
//!   差分の再解析は描画を送った後に行い、色が変われば描き直す（キー入力から描画までを短くするため。§7-1）
//! - 文法を読み込めなければ、言語ごとに 1 度だけ知らせて、色を付けずに続ける

use super::Editor;
use crate::syntax::{self, Parsed};
use syake_i18n::tr;

impl Editor {
    /// バッファの言語をファイル名から決め、変わったら構文の解析を始め直す
    pub(super) fn set_language(&mut self, b: u32) {
        self.set_csv_by_name(b);
        let Some(e) = self.bufs.get_mut(&b) else { return };
        if let Some(f) = &e.file {
            let ec = crate::file::EditorConfig::for_path(&f.path);
            e.indent_ec = super::settings::IndentEc::new(&ec);
        }
        // 拡張のモードが決めていれば（define-mode の grammar）それ。ファイル名で決まらなければ、先頭の行の #! から
        e.mode_grammar = self.ext.mode_grammar(e);
        let lang = e.mode_grammar.or_else(|| {
            syntax::detect(&e.file.as_ref()?.path).or_else(|| {
                let end = e.buf.line_end(0);
                (end <= 512).then(|| syntax::detect_shebang(&e.buf.slice(0..end))).flatten()
            })
        });
        if e.lang != lang {
            e.lang = lang;
            self.restart_syntax(b);
            self.ext_mode_changed(b);
        } else {
            // 言語が同じでも、ファイルの名前で決まるモード（define-mode の files）は変わったかもしれない
            self.ext_mode_hooks(b);
        }
    }

    /// 開いているファイルの言語を決め直す（拡張で言語を足したとき）。文法を読めなかったものは、読み直す
    pub(super) fn redetect_languages(&mut self) {
        let ids: Vec<u32> = self.bufs.iter().filter(|(_, e)| e.file.is_some()).map(|(b, _)| *b).collect();
        for b in ids {
            let old = self.bufs[&b].lang;
            self.set_language(b);
            let e = &self.bufs[&b];
            if e.lang != old {
                self.lsp_attach(b);
            } else if e.syntax.as_ref().is_some_and(|s| s.failed()) {
                self.restart_syntax(b);
            }
        }
    }

    /// ファイルではないバッファの言語を決める（拡張の `set-buffer-language!`）
    pub(super) fn set_scratch_language(&mut self, b: u32, lang: Option<&'static syntax::Lang>) {
        let Some(e) = self.bufs.get_mut(&b) else { return };
        if e.lang != lang {
            e.lang = lang;
            self.restart_syntax(b);
            self.ext_mode_changed(b);
        }
    }

    /// 設定と言語に合わせて、構文の解析を始めるか、やめる
    fn restart_syntax(&mut self, b: u32) {
        let enabled = self.global.syntax;
        let Some(e) = self.bufs.get_mut(&b) else { return };
        e.syntax = None;
        e.buf.track_points(false);
        if let Some(lang) = e.lang
            && enabled
            && self.highlighter.available(lang)
        {
            e.syntax = Some(self.highlighter.start(lang, b, &mut e.buf));
        }
    }

    /// 設定（syntax.enabled）を当てはめる
    pub(super) fn apply_syntax_setting(&mut self) {
        let ids: Vec<u32> = self.bufs.keys().copied().collect();
        for b in ids {
            let e = &self.bufs[&b];
            if (self.global.syntax && e.lang.is_some()) != e.syntax.is_some() {
                self.restart_syntax(b);
            }
        }
    }

    /// 裏の解析が済んでいれば受け取る（編集スレッドが起こされたとき。描画の前にも）
    pub fn poll_syntax(&mut self) {
        for p in self.highlighter.poll() {
            self.finish_syntax(p);
        }
    }

    /// 描画の後で、編集のあったバッファを差分の再解析する。再解析したら true（描き直す）。
    /// 描画では構文木の位置をずらすだけにして、キー入力から描画までを短くしている（§7-1）
    pub fn reparse_syntax(&mut self) -> bool {
        let mut any = false;
        for e in self.bufs.values_mut() {
            if let Some(syn) = e.syntax.as_mut() {
                any |= self.highlighter.sync(syn, &mut e.buf);
            }
        }
        any
    }

    /// テスト用: 裏の解析がすべて済むまで待つ
    #[cfg(test)]
    pub(super) fn wait_syntax(&mut self) {
        for p in self.highlighter.wait() {
            self.finish_syntax(p);
        }
    }

    fn finish_syntax(&mut self, p: Parsed) {
        let b = p.buf;
        let Some(e) = self.bufs.get_mut(&b) else { return };
        let Some(syn) = e.syntax.as_mut() else { return };
        let lang = syn.lang;
        let Err(err) = self.highlighter.finish(syn, p, &mut e.buf) else { return };
        log!("{} の文法を読み込めない: {err}", lang.label);
        if !self.highlighter.report_once(lang) {
            return;
        }
        let msg = tr!(
            "Cannot load the grammar of {language}, so it is not highlighted: {error}",
            language = lang.label,
            error = err
        );
        self.log_message(&msg);
        for v in self.views.values_mut().filter(|v| v.shows(b)) {
            v.echo = msg.clone();
        }
    }

    /// 画面に見えている範囲の構文の色（範囲の先頭のオフセットと、バイトごとの色の番号）
    pub(super) fn highlight_view(&mut self, id: u32) -> Option<(usize, Vec<u8>)> {
        self.poll_syntax();
        let v = &self.views[&id];
        let (top, h) = (v.top.line, v.text_rows());
        let last = self.shown_end(id, h + 1);
        let e = self.bufs.get_mut(&v.buf)?;
        // Markdown のプレビューは、描いたときの色（コードブロックは文法の色）
        if let Some(pv) = &mut e.preview {
            let start = e.buf.line_start(top);
            let end = e.buf.line_start(top + h + 1);
            return Some((start, pv.faces(&mut self.highlighter, start..end)));
        }
        let syn = e.syntax.as_mut()?;
        self.highlighter.shift(syn, &mut e.buf);
        // 論理行はどれも画面の 1 行以上を占めるので、画面に見える行はこの範囲に入る
        let start = e.buf.line_start(top);
        let end = e.buf.line_start(last);
        Some((start, self.highlighter.highlight(syn, &e.buf, start..end)?))
    }
}
