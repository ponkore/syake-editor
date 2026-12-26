//! 構文のハイライトを、バッファと描画につなぐ（解析と問い合わせは [`crate::syntax`]）。
//!
//! - ファイルを開いたとき（と、名前を変えて保存したとき）に、ファイル名から言語を決めて、裏で解析を始める
//! - 描画の前には、溜まった編集で構文木の位置をずらすだけにして、画面に見えている範囲だけに色を付ける。
//!   差分の再解析は描画を送った後に行い、色が変われば描き直す（キー入力から描画までを短くするため。§7-1）
//! - 文法を読み込めなければ、言語ごとに 1 度だけ知らせて、色を付けずに続ける

use super::Editor;
use crate::syntax::{self, Parsed};
use syake_i18n::tr;
use syake_protocol::msg::face;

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
        let max = self.global.syntax_max_file_mib;
        let Some(e) = self.bufs.get_mut(&b) else { return };
        e.syntax = None;
        e.buf.track_points(false);
        let Some(lang) = e.lang.filter(|l| enabled && self.highlighter.available(l)) else { return };
        if e.buf.len_bytes() as u64 > max << 20 && !syntax::any_size(lang) {
            let msg = tr!(
                "{name} is larger than {size} MiB, so it is not highlighted (syntax.max_file_mib)",
                name = e.name,
                size = max
            );
            self.syntax_notice(b, msg);
            return;
        }
        e.syntax = Some(self.highlighter.start(lang, b, &mut e.buf));
    }

    /// 色を付けないことの知らせ（`*Messages*` と、そのバッファを見ているクライアントのエコー領域）
    fn syntax_notice(&mut self, b: u32, msg: String) {
        self.log_message(&msg);
        for v in self.views.values_mut().filter(|v| v.shows(b)) {
            v.echo = msg.clone();
        }
    }

    /// 設定（syntax.enabled、syntax.max_file_mib）を当てはめる
    pub(super) fn apply_syntax_setting(&mut self) {
        let ids: Vec<u32> = self.bufs.keys().copied().collect();
        // Org の TODO の語が変わったら、色を付け直す
        if crate::org::set_default_words(&self.global.org_todo_keywords) {
            for b in &ids {
                if self.bufs[b].lang.is_some_and(|l| l.name == "org") {
                    self.restart_syntax(*b);
                }
            }
        }
        for b in ids {
            let e = &self.bufs[&b];
            let small = e.buf.len_bytes() as u64 <= self.global.syntax_max_file_mib << 20
                || e.lang.is_some_and(syntax::any_size);
            if (self.global.syntax && small && e.lang.is_some()) != e.syntax.is_some() {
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
        loop {
            let done = self.highlighter.wait();
            if done.is_empty() {
                return;
            }
            for p in done {
                self.finish_syntax(p);
            }
        }
    }

    fn finish_syntax(&mut self, p: Parsed) {
        let b = p.buf;
        let Some(e) = self.bufs.get_mut(&b) else { return };
        let Some(syn) = e.syntax.as_mut() else { return };
        let lang = syn.lang;
        let Err(err) = self.highlighter.finish(syn, p, &mut e.buf) else { return };
        if syn.too_slow() {
            let msg = tr!("Stopped highlighting {name} because parsing takes too long", name = e.name);
            log!("{msg}");
            self.syntax_notice(b, msg);
            return;
        }
        log!("{} の文法を読み込めない: {err}", lang.label);
        if !self.highlighter.report_once(lang) {
            return;
        }
        let msg = if lang.rules.is_some() {
            // 足した言語なら、入れ方も添える
            tr!(
                "No highlighting for {language} (M-x install-language-grammar installs its grammar): {error}",
                language = lang.label,
                error = err
            )
        } else {
            tr!(
                "Cannot load the grammar of {language}, so it is not highlighted: {error}",
                language = lang.label,
                error = err
            )
        };
        self.syntax_notice(b, msg);
    }

    /// 画面に出る行（`top` から `last` の前まで）に、とても長い行（縮めた JavaScript など）があって、まとめて問い合わせると
    /// 時間がかかる（1 MB で 0.1 秒くらい）なら、行ごとに、画面に見える辺りだけの範囲。無ければ None
    fn long_line_windows(&self, id: u32, top: usize, last: usize) -> Option<Vec<std::ops::Range<usize>>> {
        /// まとめて問い合わせてよい大きさ（バイト）と、1 行の中で問い合わせる大きさ
        const ALL: usize = 64 << 10;
        const LINE: usize = 16 << 10;
        let v = &self.views[&id];
        let b = &self.cur(id).buf;
        if b.line_start(last) - b.line_start(top) <= ALL {
            return None;
        }
        // 折り返しの無い行は画面の 1 行なので、桁は横のずれ。折り返す行は、先頭の行だけが途中から見える
        let (mut out, mut left) = (Vec::new(), ALL * 2);
        for line in top..last {
            let (s, e) = (b.line_start(line), b.line_start(line + 1));
            let row = if line == top { v.top.row } else { 0 };
            let from = if e - s > LINE && (row > 0 || v.hscroll > 0) {
                s + self.byte_at(id, super::render::Top { line, row }, v.hscroll, e - s)
            } else {
                s
            };
            let mut to = e.min(from + LINE.min(left));
            while !b.is_char_boundary(to) {
                to -= 1;
            }
            left -= (to - from).min(left);
            out.push(from..to);
        }
        Some(out)
    }

    /// 画面に見えている範囲の構文の色（範囲の先頭のオフセットと、バイトごとの色の番号）
    pub(super) fn highlight_view(&mut self, id: u32) -> Option<(usize, Vec<u8>)> {
        self.poll_syntax();
        let v = &self.views[&id];
        let (top, h) = (v.top.line, v.text_rows());
        let last = self.shown_end(id, h + 1);
        let long = self.long_line_windows(id, top, last);
        let v = &self.views[&id];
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
        // とても長い行があれば、画面に見える辺りだけ
        if let Some(ranges) = long {
            let mut faces = vec![face::NONE; end - start];
            for r in ranges {
                let part = self.highlighter.highlight(syn, &e.buf, r.clone())?;
                faces[r.start - start..r.end - start].copy_from_slice(&part);
            }
            return Some((start, faces));
        }
        Some((start, self.highlighter.highlight(syn, &e.buf, start..end)?))
    }
}
