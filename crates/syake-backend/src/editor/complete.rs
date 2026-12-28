//! completion（vertico ＋ orderless 相当。docs/concept-r4.md §5-1）。
//!
//! - 候補はプロンプトの下に縦に並べる（最大 10 行。vertico と同じく、高さは増やすだけで減らさない）。
//!   選んでいる候補に色を付け、一致した文字にも色を付ける。プロンプトの前に「選んでいる番号/候補の数」を出す
//! - 一致（orderless）: 入力を空白で区切り、どの部分も候補に含まれていれば一致する（順は問わない）。
//!   大文字を含む部分だけ、大文字と小文字を区別する
//! - 名前を選ぶだけの入力（M-x、閉じるバッファ、文字コード）では、含まれる候補が無ければ、
//!   文字がその順に現れる候補を探す（flex）。ファイル名と切り替え先のバッファは、無い名前を入れることがあるので、
//!   思わぬ候補を選ばないように flex を使わない
//! - 並び: 履歴にあるもの（新しい順）、短い順、辞書順（vertico の既定）。バッファは最近表示した順。
//!   入力と同じ候補があれば先頭にする
//! - 初めに選ぶもの: 先頭の候補。ファイル名でディレクトリまでしか入れていなければ、入力そのもの（vertico の既定と同じ）

use std::ops::Range;
use std::path::{Path, PathBuf};

use super::search::{Pattern, smart_fold};

/// 候補を並べる行の数の上限の既定値（vertico-count。設定の completion.max_rows）
pub const MAX_ROWS: usize = 10;

/// 端末の高さ `rows` のうち、候補に使える行の数。ミニバッファ（プロンプトと候補）は高さの 1/4 まで
/// （emacs の max-mini-window-height の既定と同じ）。ただし少なくとも 1 行
pub fn available_rows(rows: usize) -> usize {
    (rows / 4).saturating_sub(1).max(1).min(rows.saturating_sub(3))
}

/// 1 つのディレクトリから読む候補の上限
const MAX_FILES: usize = 20_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Files,
    Buffers,
    Commands,
    Codings,
    /// そのほかの決まった候補（送り先など）。渡した順に並べる
    Choices,
}

#[derive(Clone, Debug)]
pub struct Cand {
    pub text: String,
    /// 候補の右に薄く出す説明（キーバインド、ファイルのパスなど）
    pub annot: String,
    pub is_dir: bool,
}

impl Cand {
    pub fn new(text: impl Into<String>, annot: impl Into<String>) -> Self {
        Self { text: text.into(), annot: annot.into(), is_dir: false }
    }
}

pub struct Comp {
    pub source: Source,
    /// 候補から選ばなければならない（入力そのものは選べない）
    pub require_match: bool,
    /// Files: フォルダだけを候補にする
    pub dirs_only: bool,
    cands: Vec<Cand>,
    /// Files: 候補を読んだディレクトリ（入力のうち、最後の区切りまで）
    dir_part: Option<String>,
    /// 絞り込んだ候補（cands の添字と、一致した範囲）
    pub shown: Vec<(usize, Vec<Range<usize>>)>,
    /// 選んでいる候補（shown の添字）。None は入力そのもの
    pub sel: Option<usize>,
    /// 表示の先頭（shown の添字）
    pub scroll: usize,
    /// 表示する行の数
    pub height: usize,
    /// 行の数の上限（設定から）
    pub max_rows: usize,
    /// 最後に絞り込んだ入力
    last: Option<String>,
}

/// 入力をディレクトリの部分（最後の区切りまで）と名前に分ける
pub fn split_dir(input: &str) -> (&str, &str) {
    let seps: &[char] = if cfg!(windows) { &['/', '\\'] } else { &['/'] };
    match input.rfind(seps) {
        Some(i) => input.split_at(i + 1),
        None => ("", input),
    }
}

/// orderless の一致。どの部分も含まれていれば、一致した範囲を返す
fn literal(input: &str, cand: &str) -> Option<Vec<Range<usize>>> {
    input.split_whitespace().map(|w| Pattern::new(w, smart_fold(w)).find_in(cand)).collect()
}

/// flex の一致。入力の文字が（空白を除いて）その順に現れれば、それぞれの文字の範囲を返す
fn flex(input: &str, cand: &str) -> Option<Vec<Range<usize>>> {
    let fold = smart_fold(input);
    let mut out = Vec::new();
    let mut it = cand.char_indices();
    for c in input.chars().filter(|c| !c.is_whitespace()) {
        let p = Pattern::new(c.encode_utf8(&mut [0; 4]), fold);
        loop {
            let (i, d) = it.next()?;
            if p.find_in(d.encode_utf8(&mut [0; 4])).is_some() {
                out.push(i..i + d.len_utf8());
                break;
            }
        }
    }
    Some(out)
}

/// 履歴（新しい順）、短い順、辞書順に並べる
fn sort_by_history(cands: &mut [Cand], hist: &[String], full: impl Fn(&Cand) -> String) {
    let rank = |c: &Cand| {
        let f = full(c);
        hist.iter().rev().position(|h| *h == f).unwrap_or(usize::MAX)
    };
    cands.sort_by_cached_key(|c| (rank(c), c.text.chars().count(), c.text.clone()));
}

/// ディレクトリの中身（隠しファイルも含む）
fn read_dir(dir: &Path) -> Vec<Cand> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    rd.filter_map(Result::ok)
        .take(MAX_FILES)
        .map(|e| {
            // シンボリックリンクはリンク先で判断する
            let is_dir = std::fs::metadata(e.path()).is_ok_and(|m| m.is_dir());
            Cand { text: e.file_name().to_string_lossy().into_owned(), annot: String::new(), is_dir }
        })
        .collect()
}

/// ファイル名の入力のディレクトリの部分を、絶対パスにする（`~` を展開する）
pub fn expand_dir(dir_part: &str, default_dir: &Path) -> PathBuf {
    let p = match dir_part.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with(['/', '\\']) => {
            std::env::home_dir().unwrap_or_default().join(rest.trim_start_matches(['/', '\\']))
        }
        _ => PathBuf::from(dir_part),
    };
    if p.is_absolute() { p } else { default_dir.join(p) }
}

impl Comp {
    /// 候補が決まっているもの（バッファ、コマンド、文字コード、送り先など）。Buffers と Choices は渡した順のまま、
    /// ほかは履歴などで並べる
    pub fn new(source: Source, mut cands: Vec<Cand>, require_match: bool, hist: &[String]) -> Self {
        if !matches!(source, Source::Buffers | Source::Choices) {
            sort_by_history(&mut cands, hist, |c| c.text.clone());
        }
        Self {
            source,
            require_match,
            dirs_only: false,
            cands,
            dir_part: None,
            shown: Vec::new(),
            sel: None,
            scroll: 0,
            height: 0,
            max_rows: MAX_ROWS,
            last: None,
        }
    }

    /// 既定の候補を先頭にする（何も打たずに RET を押したときの答えになる。vertico と同じ）
    pub fn prefer(&mut self, text: &str) {
        if let Some(i) = self.cands.iter().position(|c| c.text == text) {
            self.cands[..=i].rotate_right(1);
        }
    }

    /// ファイル名（候補は入力のディレクトリの中身）
    pub fn files() -> Self {
        Self::new(Source::Files, Vec::new(), false, &[])
    }

    /// 候補に使う入力の部分（ファイル名ではディレクトリの後ろ）
    fn query<'a>(&self, input: &'a str) -> &'a str {
        if self.source == Source::Files { split_dir(input).1 } else { input }
    }

    /// 入力が変わっていれば、候補を絞り込み直す
    pub fn refresh(&mut self, input: &str, hist: &[String], default_dir: &Path) {
        if self.last.as_deref() == Some(input) {
            return;
        }
        self.last = Some(input.to_string());
        if self.source == Source::Files {
            let dir_part = split_dir(input).0;
            if self.dir_part.as_deref() != Some(dir_part) {
                let mut cands = read_dir(&expand_dir(dir_part, default_dir));
                cands.retain(|c| c.is_dir || !self.dirs_only);
                sort_by_history(&mut cands, hist, |c| format!("{dir_part}{}", c.text));
                self.cands = cands;
                self.dir_part = Some(dir_part.to_string());
            }
        }
        let q = self.query(input);
        let filter = |f: fn(&str, &str) -> Option<Vec<Range<usize>>>| -> Vec<(usize, Vec<Range<usize>>)> {
            self.cands.iter().enumerate().filter_map(|(i, c)| Some((i, f(q, &c.text)?))).collect()
        };
        let mut shown = filter(literal);
        let allow_flex =
            matches!(self.source, Source::Commands | Source::Codings | Source::Choices) || self.require_match;
        if shown.is_empty() && allow_flex && !q.trim().is_empty() {
            shown = filter(flex);
        }
        // 入力と同じ候補を先頭にする
        if let Some(i) = shown.iter().position(|(i, _)| self.cands[*i].text == q) {
            let x = shown.remove(i);
            shown.insert(0, x);
        }
        self.shown = shown;
        self.scroll = 0;
        self.sel = if self.shown.is_empty() || (self.source == Source::Files && q.is_empty()) { None } else { Some(0) };
        self.height = self.height.max(self.shown.len().min(self.max_rows));
    }

    pub fn cand(&self, shown_idx: usize) -> &Cand {
        &self.cands[self.shown[shown_idx].0]
    }

    /// 選んでいる候補の、入力として入れる文字列（ファイル名ではディレクトリの部分を付ける）と、ディレクトリか
    pub fn selected(&self) -> Option<(String, bool)> {
        let c = self.cand(self.sel?);
        let text = match &self.dir_part {
            Some(d) if self.source == Source::Files => format!("{d}{}", c.text),
            _ => c.text.clone(),
        };
        Some((text, c.is_dir))
    }

    /// 選んでいる候補の、渡した順での番号（Buffers と Choices だけ）
    pub fn selected_index(&self) -> Option<usize> {
        self.shown.get(self.sel?).map(|(i, _)| *i)
    }

    /// 入力が候補のどれかと同じか（require_match のとき、入力そのものを受け付けるか）
    pub fn is_candidate(&self, input: &str) -> bool {
        let q = self.query(input);
        self.cands.iter().any(|c| c.text == q)
    }

    /// 選ぶ候補を `delta` だけ動かす（端で止まる。入力そのものは、require_match でなければ先頭の前で選べる）
    pub fn move_sel(&mut self, delta: isize) {
        if self.shown.is_empty() {
            return;
        }
        let last = self.shown.len() as isize - 1;
        let lowest = if self.require_match { 0 } else { -1 };
        let cur = self.sel.map_or(-1, |s| s as isize);
        let next = (cur + delta).clamp(lowest, last);
        self.sel = (next >= 0).then_some(next as usize);
    }

    pub fn first(&mut self) {
        self.sel = (!self.shown.is_empty()).then_some(0);
    }

    pub fn last(&mut self) {
        self.sel = self.shown.len().checked_sub(1);
    }

    /// 表示する行の数（端末の高さに収める）と、表示の先頭を、選んでいる候補が見えるように直す
    pub fn rows(&mut self, available: usize) -> usize {
        let h = self.height.min(available);
        if let Some(s) = self.sel {
            if s < self.scroll {
                self.scroll = s;
            } else if h > 0 && s >= self.scroll + h {
                self.scroll = s + 1 - h;
            }
        }
        h
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(c: &Comp) -> Vec<String> {
        (0..c.shown.len()).map(|i| c.cand(i).text.clone()).collect()
    }

    fn cands(xs: &[&str]) -> Vec<Cand> {
        xs.iter().map(|x| Cand::new(*x, "")).collect()
    }

    #[test]
    fn 空白で区切った部分がどの順でも含まれれば一致する() {
        assert_eq!(literal("buf kill", "kill-buffer"), Some(vec![5..8, 0..4]));
        assert_eq!(literal("Buf", "kill-buffer"), None, "大文字を含む部分は区別する");
        assert_eq!(literal("", "x"), Some(vec![]));
        assert_eq!(flex("ff", "find-file"), Some(vec![0..1, 5..6]));
        assert_eq!(flex("xyz", "find-file"), None);
    }

    #[test]
    fn 履歴_短い順_辞書順に並べ_同じものを先頭にする() {
        let hist = vec!["find-file".to_string()];
        let mut c = Comp::new(Source::Commands, cands(&["save-buffer", "find-file", "undo", "yank"]), true, &hist);
        c.refresh("", &hist, Path::new("/"));
        assert_eq!(names(&c), ["find-file", "undo", "yank", "save-buffer"]);
        c.refresh("u", &hist, Path::new("/"));
        assert_eq!(names(&c), ["undo", "save-buffer"]);
        c.refresh("save-buffer", &hist, Path::new("/"));
        assert_eq!(c.sel, Some(0));
        // 含まれる候補が無ければ flex
        c.refresh("sb", &hist, Path::new("/"));
        assert_eq!(names(&c), ["save-buffer"]);
        // require_match なら、入力そのものは選べない
        c.refresh("", &hist, Path::new("/"));
        c.move_sel(-1);
        assert_eq!(c.sel, Some(0));
        c.move_sel(100);
        assert_eq!(c.sel, Some(3));
        assert_eq!(c.rows(2), 2);
        assert_eq!(c.scroll, 2, "選んでいる候補が見えるようにする");
    }

    #[test]
    fn ファイル名はディレクトリの中身から選ぶ() {
        let d = std::env::temp_dir().join(format!("syake-complete-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("sub")).unwrap();
        std::fs::write(d.join("alpha.txt"), "").unwrap();
        std::fs::write(d.join("beta.txt"), "").unwrap();
        let mut c = Comp::files();
        let dir = format!("{}/", d.display());
        c.refresh(&dir, &[], Path::new("/"));
        assert_eq!(names(&c), ["sub", "beta.txt", "alpha.txt"]);
        assert_eq!(c.sel, None, "ディレクトリまでなら入力そのもの");
        c.refresh(&format!("{dir}ta"), &[], Path::new("/"));
        assert_eq!(names(&c), ["beta.txt"]);
        assert_eq!(c.selected(), Some((format!("{dir}beta.txt"), false)));
        c.refresh(&format!("{dir}bt"), &[], Path::new("/"));
        assert!(names(&c).is_empty(), "ファイル名には flex を使わない");
        assert_eq!(c.sel, None);
        c.refresh(&format!("{dir}s"), &[], Path::new("/"));
        assert_eq!(c.selected(), Some((format!("{dir}sub"), true)));
        // 相対パスは既定のディレクトリから
        c.refresh("al", &[], &d);
        assert_eq!(names(&c), ["alpha.txt"]);
        assert_eq!(split_dir("a/b/c"), ("a/b/", "c"));
        assert_eq!(split_dir("c"), ("", "c"));
        let _ = std::fs::remove_dir_all(&d);
    }
}
