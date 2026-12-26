//! Org の文書の構造（見出し、TODO、予定、日付、表）。docs/concept-r4.md §5-24。
//!
//! 色付け（[`crate::org`]）とは別に、行を順に読んで調べる。画面と操作は同梱の拡張 `syake/org` と `syake/org-agenda`、
//! ここは読むことと計算だけ。決まりは emacs の org に合わせた:
//!
//! - 見出しは、行の頭の `*` の並びと空白。ブロックの中でも見出しになる（org と同じ。中身には `,*` と書く）
//! - 予定（`SCHEDULED:`、`DEADLINE:`、`CLOSED:`）は、見出しのすぐ下の行
//! - 日付は `<2026-12-30 Wed 15:30-16:00 +1w -3d>`（有効）と `[…]`（無効。予定の一覧には出さない）

use std::ops::Range;
use std::sync::LazyLock;

use regex::Regex;

use crate::org::Words;

macro_rules! re {
    ($s:expr) => {{
        static RE: LazyLock<Regex> = LazyLock::new(|| Regex::new($s).expect("正しい正規表現"));
        &*RE
    }};
}

/// 日付（グレゴリオ暦）
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Date {
    pub year: i32,
    pub month: u32,
    pub day: u32,
}

impl Date {
    pub fn new(year: i32, month: u32, day: u32) -> Option<Self> {
        (1..=12).contains(&month).then_some(())?;
        (1..=days_in_month(year, month)).contains(&day).then_some(Self { year, month, day })
    }

    pub fn today() -> Self {
        let d = jiff::ZonedDateTime::now().date();
        Self { year: d.year().into(), month: d.month() as u32, day: d.day() as u32 }
    }

    /// 1970-01-01 からの日数（Howard Hinnant の days_from_civil）
    pub fn days(self) -> i64 {
        let y = i64::from(self.year) - i64::from(self.month <= 2);
        let era = y.div_euclid(400);
        let yoe = y.rem_euclid(400);
        let mp = i64::from((self.month + 9) % 12);
        let doy = (153 * mp + 2) / 5 + i64::from(self.day) - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        era * 146_097 + doe - 719_468
    }

    pub fn from_days(days: i64) -> Self {
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z.rem_euclid(146_097);
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
        let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
        Self { year: (yoe + era * 400 + i64::from(month <= 2)) as i32, month, day }
    }

    pub fn add_days(self, n: i64) -> Self {
        Self::from_days(self.days() + n)
    }

    /// 月を足す（無い日になれば、その月の最後の日）
    pub fn add_months(self, n: i64) -> Self {
        let m = i64::from(self.year) * 12 + i64::from(self.month) - 1 + n;
        let (year, month) = (m.div_euclid(12) as i32, m.rem_euclid(12) as u32 + 1);
        Self { year, month, day: self.day.min(days_in_month(year, month)) }
    }

    /// 曜日（0 が日曜）
    pub fn weekday(self) -> u32 {
        (self.days() + 4).rem_euclid(7) as u32
    }

    /// `2026-12-30`
    pub fn iso(self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }

    /// `2026-12-30 Wed`（日付の印の中の書き方。どの環境でも読めるように、曜日は英語）
    pub fn stamp(self) -> String {
        format!("{} {}", self.iso(), WEEKDAYS[self.weekday() as usize])
    }

    pub fn parse(s: &str) -> Option<Self> {
        let c = re!(r"^(\d{4})-(\d{2})-(\d{2})$").captures(s)?;
        Self::new(c[1].parse().ok()?, c[2].parse().ok()?, c[3].parse().ok()?)
    }
}

const WEEKDAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const WEEKDAYS_JA: [&str; 7] = ["日", "月", "火", "水", "木", "金", "土"];
/// 曜日の後ろに付く言葉
const WEEKDAY_ENDS: &[&str] = &["曜日", "曜"];
/// 日を表す言葉と、今日から何日後か
const DAY_WORDS: &[(&str, i64)] = &[("", 0), (".", 0), ("today", 0), ("tomorrow", 1)];
const DAY_WORDS_JA: &[(&str, i64)] = &[("今日", 0), ("明日", 1), ("明後日", 2), ("あさって", 2)];

fn days_in_month(y: i32, m: u32) -> u32 {
    match m {
        2 if y % 4 == 0 && (y % 100 != 0 || y % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// 期間（`1w`、`3d`）を足す
fn add_span(d: Date, n: i64, unit: char) -> Date {
    match unit {
        'w' => d.add_days(7 * n),
        'm' => d.add_months(n),
        'y' => d.add_months(12 * n),
        // 時間の繰り返しは、日の単位では動かさない
        'h' => d,
        _ => d.add_days(n),
    }
}

/// 日付の印（`<…>` か `[…]`）
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stamp {
    pub date: Date,
    /// 始まりと終わりの時刻（`15:30`、`15:30-16:00`。書いてあるとおり）
    pub time: Option<String>,
    /// 繰り返し（`+1w`、`++1w`、`.+1d`）の印、数、単位
    pub repeat: Option<(String, i64, char)>,
    /// 締め切りの何日前から知らせるか（`-3d`）
    pub warn: Option<i64>,
    /// 有効な日付（`<…>`）
    pub active: bool,
}

const STAMP: &str = r"([<\[])(\d{4}-\d{2}-\d{2})(?: +[^\s\d>\]+\-.]+)?(?: +(\d{1,2}:\d{2}(?:-\d{1,2}:\d{2})?))?((?: +(?:\.\+|\+\+|\+|--|-)\d+[hdwmy](?:/\d+[hdwmy])?)*) *[>\]]";

/// `text` の中の日付の印（位置と中身）
pub fn stamps(text: &str) -> Vec<(Range<usize>, Stamp)> {
    re!(STAMP)
        .captures_iter(text)
        .filter_map(|c| {
            let mut s = Stamp {
                date: Date::parse(&c[2])?,
                time: c.get(3).map(|m| m.as_str().to_string()),
                repeat: None,
                warn: None,
                active: &c[1] == "<",
            };
            for m in re!(r"(\.\+|\+\+|\+|--|-)(\d+)([hdwmy])").captures_iter(&c[4]) {
                let (n, unit) = (m[2].parse().ok()?, m[3].chars().next()?);
                if m[1].starts_with('-') {
                    s.warn = Some(add_span(s.date, n, unit).days() - s.date.days());
                } else {
                    s.repeat = Some((m[1].to_string(), n, unit));
                }
            }
            Some((c.get(0)?.range(), s))
        })
        .collect()
}

impl Stamp {
    /// 繰り返しを 1 つ進めた日（済ませたとき）。`+` は 1 回ぶん、`++` は今日より後になるまで、`.+` は今日から
    pub fn next(&self, today: Date) -> Option<Date> {
        let (how, n, unit) = self.repeat.as_ref()?;
        if *n <= 0 || *unit == 'h' {
            return None;
        }
        Some(match how.as_str() {
            ".+" => add_span(today, *n, *unit),
            "++" => {
                let mut k = 1;
                // 月の終わりがずれないように、いつも始めの日から数える
                while add_span(self.date, k * n, *unit) <= today && k < 100_000 {
                    k += 1;
                }
                add_span(self.date, k * n, *unit)
            }
            _ => add_span(self.date, *n, *unit),
        })
    }

    /// `from` から `to` までの間の、当たる日（繰り返しも含めて）
    pub fn days_in(&self, from: Date, to: Date) -> Vec<Date> {
        let mut out = Vec::new();
        let Some((_, n, unit)) = self.repeat.as_ref().filter(|r| r.1 > 0 && r.2 != 'h') else {
            return if (from..=to).contains(&self.date) { vec![self.date] } else { out };
        };
        for k in 0..100_000 {
            let d = add_span(self.date, k * n, *unit);
            if d > to {
                break;
            }
            if d >= from {
                out.push(d);
            }
        }
        out
    }
}

/// 日付の印 `text` の繰り返しを 1 つ進めたもの（繰り返しが無ければ None）
pub fn shift_stamp(text: &str, today: Date) -> Option<String> {
    let (r, s) = stamps(text).into_iter().next()?;
    let next = s.next(today)?;
    let body = &text[r.start + 1..r.end];
    // 日付と曜日だけを替える（時刻と、繰り返しの印は残す）
    let m = re!(r"^\d{4}-\d{2}-\d{2}(?: +[^\s\d>\]+\-.]+)?").find(body)?;
    Some(format!("{}{}{}{}", &text[..r.start + 1], next.stamp(), &body[m.end()..], &text[r.end..]))
}

/// 行 `line` のバイト位置 `at` にある日付の印を、`n` だけ動かしたもの（印の範囲と、新しい文字）。`by_field` なら、`at` の
/// 所にある年、月、日、時、分（分は 5 分ずつ）を、でなければ日を動かす。印の上でなければ None
pub fn move_stamp(line: &str, at: usize, n: i64, by_field: bool) -> Option<(Range<usize>, String)> {
    let (r, s) = stamps(line).into_iter().find(|(r, _)| r.start <= at && at <= r.end)?;
    let text = &line[r.clone()];
    let m = re!(r"^\d{4}-\d{2}-\d{2}(?: +[^\s\d>\]+\-.]+)?").find(&text[1..])?;
    let (head, tail) = (1 + m.end(), &text[1 + m.end()..]);
    let i = at - r.start;
    let time = re!(r"^( +)(\d{1,2}):(\d{2})(?:-(\d{1,2}):(\d{2}))?").captures(tail);
    let mut day = 0;
    let mut date = s.date;
    let mut rest = tail.to_string();
    match (&time, i) {
        (_, _) if !by_field => day = n,
        (_, 1..=5) => date = date.add_months(12 * n),
        (_, 6..=8) => date = date.add_months(n),
        (Some(c), _) if i > head && i <= head + c.get(0)?.end() => {
            let i = i - head;
            let num = |k: usize| c.get(k).and_then(|m| m.as_str().parse::<i64>().ok());
            // 終わりの時刻の上なら終わりだけ、始まりの上なら両方を動かす
            let at_end = c.get(4).is_some_and(|m| i >= m.start());
            let hours = if at_end { i <= c.get(4)?.end() } else { i <= c.get(2)?.end() };
            let (h, m) = if at_end { (num(4)?, num(5)?) } else { (num(2)?, num(3)?) };
            let old = h * 60 + m;
            // 分は、5 分の区切りに合わせる
            let new = match (hours, n >= 0) {
                (true, _) => old + 60 * n,
                (false, true) => old.div_euclid(5) * 5 + 5 * n,
                (false, false) => (old + 4).div_euclid(5) * 5 + 5 * n,
            };
            let clock = |t: i64| format!("{:02}:{:02}", t.rem_euclid(1440) / 60, t.rem_euclid(1440) % 60);
            let end = num(4).zip(num(5)).map(|(h, m)| h * 60 + m);
            let times = match end {
                Some(_) if at_end => format!("{}-{}", &tail[c.get(2)?.start()..c.get(3)?.end()], clock(new)),
                Some(e) => format!("{}-{}", clock(new), clock(e + new - old)),
                None => clock(new),
            };
            if !at_end {
                day = new.div_euclid(1440);
            }
            rest = format!("{}{times}{}", &c[1], &tail[c.get(0)?.end()..]);
        }
        _ => day = n,
    }
    Some((r, format!("{}{}{rest}", &text[..1], date.add_days(day).stamp())))
}

/// 打った日付を読む: `2026-12-30`、`12/30`、`30`、`+3`、`+2w`、`fri`、`金`、`today`、`明日`。後ろに時刻
/// （`15:30`、`15:30-16:00`）を付けられる。年や月を省けば、今日より後で、いちばん近い日
pub fn read_date(text: &str, today: Date) -> Option<(Date, Option<String>)> {
    let text = text.trim();
    let (day, time) = match re!(r"^(.*?)\s*(\d{1,2}:\d{2}(?:-\d{1,2}:\d{2})?)$").captures(text) {
        Some(c) => (c.get(1)?.as_str(), Some(c[2].to_string())),
        None => (text, None),
    };
    let day = day.trim().to_lowercase();
    let next = |f: &dyn Fn(Date) -> bool| (0..366 * 5).map(|n| today.add_days(n)).find(|d| f(*d));
    let date = if let Some(d) = Date::parse(&day.replace('/', "-")) {
        d
    } else if let Some(c) = re!(r"^([+-]\d+)([dwmy]?)$").captures(&day) {
        add_span(today, c[1].parse().ok()?, c[2].chars().next().unwrap_or('d'))
    } else if let Some(c) = re!(r"^(\d{1,2})[-/](\d{1,2})$").captures(&day) {
        let (m, d) = (c[1].parse::<u32>().ok()?, c[2].parse::<u32>().ok()?);
        next(&|x| (x.month, x.day) == (m, d))?
    } else if let Some(c) = re!(r"^(\d{1,2})$").captures(&day) {
        let d = c[1].parse::<u32>().ok()?;
        next(&|x| x.day == d)?
    } else {
        match DAY_WORDS.iter().chain(DAY_WORDS_JA).find(|w| w.0 == day) {
            Some((_, n)) => today.add_days(*n),
            None => {
                let en: String = day.chars().take(3).collect();
                let ja = WEEKDAY_ENDS.iter().find_map(|e| day.strip_suffix(e)).unwrap_or(&day);
                let i = WEEKDAYS
                    .iter()
                    .position(|n| n.eq_ignore_ascii_case(&en))
                    .or_else(|| WEEKDAYS_JA.iter().position(|n| *n == ja))?;
                next(&|x| x.weekday() as usize == i)?
            }
        }
    };
    Some((date, time))
}

/// 見出し
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Headline {
    /// 行（0 から）と、まとまりの最後の行（下の段の見出しも含む）
    pub line: usize,
    pub last: usize,
    pub level: usize,
    pub todo: Option<String>,
    /// TODO の語が、済んだもの
    pub done: bool,
    pub priority: Option<char>,
    /// 題（TODO、優先度、タグを除く）
    pub title: String,
    pub tags: Vec<String>,
    pub scheduled: Option<Stamp>,
    pub deadline: Option<Stamp>,
    /// 題と本文の、有効な日付
    pub stamps: Vec<Stamp>,
}

/// 見出しの行なら、段
pub fn heading_level(line: &str) -> Option<usize> {
    let n = line.len() - line.trim_start_matches('*').len();
    (n > 0 && line[n..].starts_with(' ')).then_some(n)
}

/// 文書の見出し（前から順に）
pub fn outline(text: &str, words: &Words) -> Vec<Headline> {
    let mut out: Vec<Headline> = Vec::new();
    // 開いている見出し（out の番号）
    let mut open: Vec<usize> = Vec::new();
    let mut count = 0;
    for (i, line) in text.lines().enumerate() {
        count = i + 1;
        let Some(level) = heading_level(line) else {
            let Some(h) = out.last_mut() else { continue };
            if i == h.line + 1 && re!(r"^\s*(?:SCHEDULED|DEADLINE|CLOSED):").is_match(line) {
                for c in re!(r"(SCHEDULED|DEADLINE):\s*(<[^>\n]*>)").captures_iter(line) {
                    let s = stamps(&c[2]).into_iter().next().map(|x| x.1);
                    if &c[1] == "SCHEDULED" { h.scheduled = s } else { h.deadline = s }
                }
            } else if line.contains('<') {
                h.stamps.extend(stamps(line).into_iter().map(|x| x.1).filter(|s| s.active));
            }
            continue;
        };
        while let Some(&k) = open.last().filter(|k| out[**k].level >= level) {
            out[k].last = i - 1;
            open.pop();
        }
        let mut h = Headline { line: i, level, ..Default::default() };
        let mut rest = line[level..].trim();
        if let Some(w) = rest.split_whitespace().next()
            && let Some(done) = words.state(w)
        {
            (h.todo, h.done) = (Some(w.to_string()), done);
            rest = rest[w.len()..].trim_start();
        }
        if let Some(c) = re!(r"^\[#([A-Za-z0-9])\]\s*").captures(rest) {
            h.priority = c[1].chars().next();
            rest = &rest[c[0].len()..];
        }
        if let Some(c) = re!(r"(?:^|\s+):([^\s:]+(?::[^\s:]+)*):$").captures(rest) {
            h.tags = c[1].split(':').map(str::to_string).collect();
            rest = &rest[..c.get(0).expect("ある").start()];
        }
        h.title = rest.trim_end().to_string();
        h.stamps = stamps(rest).into_iter().map(|x| x.1).filter(|s| s.active).collect();
        open.push(out.len());
        out.push(h);
    }
    for k in open {
        out[k].last = count.saturating_sub(1).max(out[k].line);
    }
    out
}

/// 予定の種類
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Scheduled,
    Deadline,
    /// 題か本文に書いた日付
    Stamp,
}

/// 予定の一覧の 1 行
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// 載せる日
    pub date: Date,
    pub kind: Kind,
    /// 過ぎた日数（これからの締め切りなら負。当たる日なら 0）
    pub late: i64,
    pub time: Option<String>,
    /// 見出しの番号
    pub head: usize,
}

/// `from` から `to` までの予定（emacs の org-agenda と同じ決まり。並べ替えはしない）
///
/// - 予定と締め切りと日付は、当たる日に載せる（繰り返しも）
/// - 済んでいない予定は、過ぎたら今日にも載せる。締め切りは、過ぎたものと、`warn` 日前（`-3d` があればその日数）から
///   今日にも載せる
pub fn agenda(heads: &[Headline], today: Date, from: Date, to: Date, warn: i64) -> Vec<Entry> {
    let mut out = Vec::new();
    for (head, h) in heads.iter().enumerate() {
        for (kind, s) in [(Kind::Scheduled, &h.scheduled), (Kind::Deadline, &h.deadline)] {
            let Some(s) = s else { continue };
            let days = s.days_in(from, to);
            let now = (from..=to).contains(&today) && !h.done && !days.contains(&today);
            out.extend(days.into_iter().map(|date| Entry { date, kind, late: 0, time: s.time.clone(), head }));
            if !now {
                continue;
            }
            let late = today.days() - s.date.days();
            if late > 0 || (kind == Kind::Deadline && -late <= s.warn.unwrap_or(warn)) {
                out.push(Entry { date: today, kind, late, time: None, head });
            }
        }
        for s in &h.stamps {
            let days = s.days_in(from, to).into_iter();
            out.extend(days.map(|date| Entry { date, kind: Kind::Stamp, late: 0, time: s.time.clone(), head }));
        }
    }
    out
}

/// 表のセルが数か（org-table-number-regexp に近い）
pub fn is_number(s: &str) -> bool {
    re!(r"^[<>]?[-+^.0-9]*[0-9][-+^.0-9eEdDx()%:,]*$").is_match(s)
}

/// 表の行を桁でそろえる（`width` は文字列の表示の幅）。数だけの列は右に寄せる。どの行も `|` で始まること
pub fn format_table(text: &str, width: impl Fn(&str) -> usize) -> Option<String> {
    let lines: Vec<&str> = text.lines().collect();
    if lines.is_empty() || !lines.iter().all(|l| l.trim_start().starts_with('|')) {
        return None;
    }
    let indent = &lines[0][..lines[0].len() - lines[0].trim_start().len()];
    // None は横線
    let rows: Vec<Option<Vec<&str>>> = lines
        .iter()
        .map(|l| {
            let l = l.trim();
            let body = &l[1..];
            if body.starts_with('-') {
                return None;
            }
            Some(body.strip_suffix('|').unwrap_or(body).split('|').map(str::trim).collect())
        })
        .collect();
    let ncol = rows.iter().flatten().map(Vec::len).max().unwrap_or(1);
    let cell = |r: &Vec<&'_ str>, i: usize| r.get(i).copied().unwrap_or("").to_string();
    let col = |i: usize| rows.iter().flatten().map(move |r| cell(r, i));
    let widths: Vec<usize> = (0..ncol).map(|i| col(i).map(|c| width(&c)).max().unwrap_or(0).max(1)).collect();
    // 中身のある所の半分以上が数なら、数の列（org-table-number-fraction）
    let right: Vec<bool> = (0..ncol)
        .map(|i| {
            let (n, all) =
                col(i).filter(|c| !c.is_empty()).fold((0, 0), |(n, a), c| (n + usize::from(is_number(&c)), a + 1));
            n > 0 && n * 2 >= all
        })
        .collect();
    let mut out = String::new();
    for r in &rows {
        out.push_str(indent);
        match r {
            None => {
                let line: Vec<String> = widths.iter().map(|w| "-".repeat(w + 2)).collect();
                out.push_str(&format!("|{}|", line.join("+")));
            }
            Some(r) => {
                for (i, w) in widths.iter().enumerate() {
                    let c = cell(r, i);
                    let pad = " ".repeat(w - width(&c));
                    let (a, b) = if right[i] { (pad.as_str(), "") } else { ("", pad.as_str()) };
                    out.push_str(&format!("| {a}{c}{b} "));
                }
                out.push('|');
            }
        }
        out.push('\n');
    }
    if !text.ends_with('\n') {
        out.pop();
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> Date {
        Date::parse(s).unwrap()
    }

    #[test]
    fn 日付の印を動かす() {
        let l = "予定 <2026-12-31 Thu 23:50-23:55 +1w> 後";
        let at = |s: &str| l.find(s).unwrap();
        let go = |p: usize, n, f| move_stamp(l, p, n, f).map(|(r, s)| format!("{}{s}{}", &l[..r.start], &l[r.end..]));
        let is = |s: &str| Some(format!("予定 <{s} +1w> 後"));
        assert_eq!(go(at("2026"), 1, false), is("2027-01-01 Fri 23:50-23:55"));
        assert_eq!(go(at("2026"), -1, true), is("2025-12-31 Wed 23:50-23:55"));
        assert_eq!(go(at("12-31"), 2, true), is("2027-02-28 Sun 23:50-23:55"));
        assert_eq!(go(at("31 Thu"), 1, true), is("2027-01-01 Fri 23:50-23:55"));
        assert_eq!(go(at("23:50"), 1, true), is("2027-01-01 Fri 00:50-00:55"));
        assert_eq!(go(at("50-"), 1, true), is("2026-12-31 Thu 23:55-00:00"));
        assert_eq!(go(at("23:55"), -1, true), is("2026-12-31 Thu 23:50-22:55"));
        assert_eq!(go(at("+1w"), 1, true), is("2027-01-01 Fri 23:50-23:55"));
        assert_eq!(go(0, 1, true), None);
        let (_, s) = move_stamp("[2026-01-05 Mon 9:03]", 19, -1, true).unwrap();
        assert_eq!(s, "[2026-01-05 Mon 09:00]");
    }

    #[test]
    fn 日付を計算する() {
        assert_eq!(d("1970-01-01").days(), 0);
        for s in ["1999-12-31", "2000-02-29", "2024-02-29", "2026-12-26", "2100-03-01"] {
            assert_eq!(Date::from_days(d(s).days()), d(s));
        }
        assert_eq!((d("2026-12-26").weekday(), d("2026-12-26").stamp().as_str()), (6, "2026-12-26 Sat"));
        assert_eq!(d("2026-01-31").add_months(1), d("2026-02-28"));
        assert_eq!(d("2026-01-31").add_months(-2), d("2025-11-30"));
        assert!(Date::parse("2026-02-29").is_none() && Date::parse("2026-13-01").is_none());
    }

    #[test]
    fn 日付の印を読む() {
        let one = |s: &str| stamps(s).pop().unwrap().1;
        let s = one("a <2026-12-30 Wed 15:30-16:00 +1w -3d> b");
        assert_eq!((s.date, s.time.as_deref(), s.active), (d("2026-12-30"), Some("15:30-16:00"), true));
        assert_eq!((s.repeat.clone().unwrap(), s.warn), (("+".into(), 1, 'w'), Some(3)));
        assert_eq!(one("<2026-12-30 水 .+2d>").repeat.unwrap(), (".+".into(), 2, 'd'));
        assert!(!one("[2026-12-30]").active);
        assert!(stamps("<2026-02-30> <x> 2026-12-30").is_empty());
        let today = d("2027-01-10");
        let next = |s: &str| shift_stamp(s, today);
        assert_eq!(next("<2026-12-30 Wed 09:00 +1w>").unwrap(), "<2027-01-06 Wed 09:00 +1w>");
        assert_eq!(next("<2026-12-30 水 ++1w>").unwrap(), "<2027-01-13 Wed ++1w>");
        assert_eq!(next("<2026-12-30 .+3d>").unwrap(), "<2027-01-13 Wed .+3d>");
        assert_eq!(next("<2026-12-30>"), None);
        let s = one("<2026-12-31 Thu +1m>");
        let days: Vec<String> = s.days_in(d("2027-01-01"), d("2027-04-01")).into_iter().map(Date::iso).collect();
        assert_eq!(days, ["2027-01-31", "2027-02-28", "2027-03-31"]);
    }

    #[test]
    fn 打った日付を読む() {
        let today = d("2026-12-26"); // 土
        let r = |s: &str| read_date(s, today).map(|(x, t)| (x.iso(), t.unwrap_or_default()));
        for (s, want) in [
            ("", "2026-12-26"),
            ("2027-1-5".replace("-1-5", "-01-05").as_str(), "2027-01-05"),
            ("2027/01/05", "2027-01-05"),
            ("+3", "2026-12-29"),
            ("-1", "2026-12-25"),
            ("+2w", "2027-01-09"),
            ("12/30", "2026-12-30"),
            ("1/5", "2027-01-05"),
            ("5", "2027-01-05"),
            ("fri", "2027-01-01"),
            ("Saturday", "2026-12-26"),
            ("月曜", "2026-12-28"),
            ("明日", "2026-12-27"),
        ] {
            assert_eq!(r(s).unwrap().0, want, "{s}");
        }
        assert_eq!(r("fri 9:30-10:00").unwrap(), ("2027-01-01".into(), "9:30-10:00".into()));
        assert_eq!(r("15:00").unwrap(), ("2026-12-26".into(), "15:00".into()));
        assert!(r("そのうち").is_none() && r("13/40").is_none());
    }

    #[test]
    fn 見出しを読む() {
        let text = "#+title: x\n* TODO [#A] 買い物 <2026-12-28> :home:shop:\nSCHEDULED: <2026-12-27 Sun> DEADLINE: <2026-12-31 Thu -2d>\n本文 <2026-12-29 Tue 10:00> [2026-12-01]\n** DONE b\n* c\n*太字* ではない\n";
        let hs = outline(text, &Words::default());
        assert_eq!(hs.iter().map(|h| (h.line, h.last, h.level)).collect::<Vec<_>>(), [(1, 4, 1), (4, 4, 2), (5, 6, 1)]);
        let h = &hs[0];
        assert_eq!((h.todo.as_deref(), h.done, h.priority), (Some("TODO"), false, Some('A')));
        assert_eq!((h.title.as_str(), h.tags.join(",").as_str()), ("買い物 <2026-12-28>", "home,shop"));
        assert_eq!(h.scheduled.as_ref().unwrap().date, d("2026-12-27"));
        assert_eq!(h.deadline.as_ref().unwrap().warn, Some(2));
        assert_eq!(h.stamps.iter().map(|s| s.date.iso()).collect::<Vec<_>>(), ["2026-12-28", "2026-12-29"]);
        assert!(hs[1].done && hs[2].todo.is_none());
    }

    #[test]
    fn 予定を集める() {
        let text = "* TODO 予定\nSCHEDULED: <2026-12-24 Thu 9:00>\n* TODO 締切\nDEADLINE: <2027-01-05 Tue>\n* TODO 先の締切\nDEADLINE: <2027-01-05 Tue -3d>\n* DONE 済\nSCHEDULED: <2026-12-23 Wed>\n* 毎週 <2026-12-14 Mon 10:00 +1w>\n* 無効 [2026-12-26]\n";
        let hs = outline(text, &Words::default());
        let got: Vec<String> = agenda(&hs, d("2026-12-26"), d("2026-12-21"), d("2026-12-28"), 14)
            .iter()
            .map(|e| {
                format!(
                    "{} {:?} {} {} {}",
                    &e.date.iso()[5..],
                    e.kind,
                    e.late,
                    e.time.as_deref().unwrap_or("-"),
                    hs[e.head].title.split(' ').next().unwrap()
                )
            })
            .collect();
        assert_eq!(
            got,
            [
                "12-24 Scheduled 0 9:00 予定",
                "12-26 Scheduled 2 - 予定",
                "12-26 Deadline -10 - 締切",
                "12-23 Scheduled 0 - 済",
                "12-21 Stamp 0 10:00 毎週",
                "12-28 Stamp 0 10:00 毎週",
            ]
        );
    }

    #[test]
    fn 表をそろえる() {
        let w = |s: &str| s.chars().map(|c| if c.is_ascii() { 1 } else { 2 }).sum();
        assert_eq!(
            format_table("|名前|数|\n|-\n|a|1|\n| bb |20|x\n", w).unwrap(),
            "| 名前 | 数 |   |\n|------+----+---|\n| a    |  1 |   |\n| bb   | 20 | x |\n"
        );
        assert_eq!(format_table("  |a|b", w).unwrap(), "  | a | b |");
        assert_eq!(format_table("a|b", w), None);
    }
}
