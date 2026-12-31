//! AsciiDoc と LaTeX のプレビューが、描き方（Markdown と同じ pulldown-cmark のイベント）を積むもの。
//! 開いたタグを覚えておき、閉じるときに対のものを出す。

use std::ops::Range;

use pulldown_cmark::{CodeBlockKind, CowStr, Event, HeadingLevel, LinkType, Tag, TagEnd};

/// 行き先の印（この後ろに名前）。次に書く行が、`#名前` のリンクの行き先になる
pub(in crate::editor) const ANCHOR: char = '\u{2}';

pub(in crate::editor) fn anchor(id: &str) -> Event<'static> {
    Event::InlineHtml(CowStr::from(format!("{ANCHOR}{id}")))
}

/// イベントと、その元の位置
pub(in crate::editor) type Ev = (Event<'static>, Range<usize>);

#[derive(Default)]
pub(in crate::editor) struct Sink {
    pub evs: Vec<Ev>,
    open: Vec<TagEnd>,
}

impl Sink {
    pub fn start(&mut self, t: Tag<'static>, r: Range<usize>) {
        self.open.push(t.to_end());
        self.evs.push((Event::Start(t), r));
    }

    /// いちばん内側のタグを閉じる
    pub fn end(&mut self, r: Range<usize>) {
        if let Some(e) = self.open.pop() {
            self.evs.push((Event::End(e), r));
        }
    }

    /// 開いているタグの数
    pub fn depth(&self) -> usize {
        self.open.len()
    }

    /// `depth` の数まで閉じる
    pub fn end_to(&mut self, depth: usize, r: Range<usize>) {
        while self.open.len() > depth {
            self.end(r.clone());
        }
    }

    pub fn ev(&mut self, e: Event<'static>, r: Range<usize>) {
        self.evs.push((e, r));
    }

    pub fn text(&mut self, s: impl Into<String>, r: Range<usize>) {
        let s = s.into();
        if !s.is_empty() {
            self.ev(Event::Text(CowStr::from(s)), r);
        }
    }

    /// コメントの色の文字（Markdown の段落の中の HTML と同じ描き方）
    pub fn note(&mut self, s: impl Into<String>, r: Range<usize>) {
        self.ev(Event::InlineHtml(CowStr::from(s.into())), r);
    }

    /// 文字だけの段落（`face` は強調などのタグ）
    pub fn para_with(&mut self, s: impl Into<String>, wrap: Option<Tag<'static>>, r: Range<usize>) {
        self.start(Tag::Paragraph, r.clone());
        let d = self.depth();
        if let Some(t) = wrap {
            self.start(t, r.clone());
        }
        self.text(s, r.clone());
        self.end_to(d, r.clone());
        self.end(r);
    }

    /// コードブロック（行ごとに元の位置を付ける）
    pub fn code<'a>(&mut self, lang: &str, lines: impl IntoIterator<Item = (&'a str, usize)>, r: Range<usize>) {
        self.start(Tag::CodeBlock(CodeBlockKind::Fenced(CowStr::from(lang.to_string()))), r.clone());
        for (l, at) in lines {
            self.text(format!("{l}\n"), at..at + l.len());
        }
        self.end(r);
    }
}

/// 目次の 1 行（見出しの段、見出しの ID、題）
pub(in crate::editor) type TocLine = (usize, String, Vec<Ev>);

/// 目次（題と、見出しへのリンクの入れ子のリスト）
pub(in crate::editor) fn contents(title: String, heads: Vec<TocLine>, r: Range<usize>) -> Vec<Ev> {
    let mut out = Sink::default();
    out.para_with(title, Some(Tag::Strong), r.clone());
    let mut open: Vec<usize> = Vec::new();
    for (level, id, text) in heads {
        while open.len() > 1 && open.last().is_some_and(|l| *l > level) {
            // 項目とリストを閉じる
            out.end(r.clone());
            out.end(r.clone());
            open.pop();
        }
        if open.last().is_some_and(|l| *l >= level) {
            out.end(r.clone());
        } else {
            out.start(Tag::List(None), r.clone());
            open.push(level);
        }
        out.start(Tag::Item, r.clone());
        out.start(link(format!("#{}", id.replace('%', "%25"))), r.clone());
        out.evs.extend(text.into_iter().map(|(e, _)| (e, r.clone())));
        out.end(r.clone());
    }
    out.end_to(0, r);
    out.evs
}

/// 見出し。`id` は、文書の中のリンクの行き先になる名前
pub(in crate::editor) fn heading_id(level: usize, id: String) -> Tag<'static> {
    match heading(level) {
        Tag::Heading { level, classes, attrs, .. } => {
            Tag::Heading { level, id: Some(CowStr::from(id)), classes, attrs }
        }
        t => t,
    }
}

pub(in crate::editor) fn heading(level: usize) -> Tag<'static> {
    Tag::Heading {
        level: HeadingLevel::try_from(level.clamp(1, 6)).unwrap_or(HeadingLevel::H6),
        id: None,
        classes: Vec::new(),
        attrs: Vec::new(),
    }
}

pub(in crate::editor) fn link(url: impl Into<String>) -> Tag<'static> {
    Tag::Link {
        link_type: LinkType::Inline,
        dest_url: CowStr::from(url.into()),
        title: CowStr::from(""),
        id: CowStr::from(""),
    }
}

pub(in crate::editor) fn image(url: impl Into<String>) -> Tag<'static> {
    Tag::Image {
        link_type: LinkType::Inline,
        dest_url: CowStr::from(url.into()),
        title: CowStr::from(""),
        id: CowStr::from(""),
    }
}
