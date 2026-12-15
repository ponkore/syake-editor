//! 端末の画面から、comint のバッファに流す内容を取り出す。
//!
//! # 確定した行の取り出し（[`Committer`]）
//! libghostty-vt のスクロールバックには上限がある（既定は 10,000 バイト。実測で 600 行ほど）。
//! 上限を超えた行は消えるので、**画面の上から押し出されてスクロールバックに入った行（もう書き換わらない行）を、
//! 出力が届くたびにエディタ側へ写す**。どこまで写したかは、libghostty-vt の追跡つきの位置（TrackedRef）で覚える。
//! スクロールバックの古い行が捨てられても、この位置は同じ行を指し続ける。
//!
//! # 区切り方
//! - [`blocks`]: OSC 133 でシェルが付けた印（プロンプト・入力・出力）で「プロンプト ＋ 入力 ＋ 出力」の組に分ける
//! - [`Mark`] と [`output_between`]: OSC 133 が無いときの代わり。コマンドを送る前と、出力が止まった後の
//!   カーソルの行から、間の行を出力とみなす

use std::time::{Duration, Instant};

use et_vt::{CellSemantic, RenderState, Terminal, TrackedRef};

/// 1 行分の内容
#[derive(Debug, Clone, Default)]
pub struct RowData {
    /// 同じ種別が続く区間（種別, 始まりの桁, 終わりの桁, テキスト）
    pub runs: Vec<(CellSemantic, u16, u16, String)>,
    /// 次の行へ折り返している（soft wrap）
    pub wraps: bool,
}

impl RowData {
    pub fn text(&self) -> String {
        let mut s = String::new();
        for r in &self.runs {
            s.push_str(&r.3);
        }
        s
    }
}

/// 画面の座標の行 `y` を読む
pub fn read_row(t: &Terminal, y: u32) -> RowData {
    let (cols, _) = t.size();
    let mut spans: Vec<(CellSemantic, u16, u16)> = Vec::new();
    for x in 0..cols {
        let k = t.cell_semantic(x, y);
        match spans.last_mut() {
            Some(last) if last.0 == k => last.2 = x,
            _ => spans.push((k, x, x)),
        }
    }
    let runs = if spans.len() == 1 {
        // 区切りが無い行は 1 回で読む
        let text = t.text_range((0, y), (cols - 1, y), false).unwrap_or_default();
        vec![(spans[0].0, 0, cols - 1, text)]
    } else {
        spans
            .into_iter()
            .map(|(k, x0, x1)| (k, x0, x1, t.text_range((x0, y), (x1, y), false).unwrap_or_default()))
            .collect()
    };
    RowData { runs, wraps: t.row_wraps(y) }
}

/// 確定した行（スクロールバックに入った行）をエディタ側へ写す
#[derive(Default)]
pub struct Committer {
    /// まだ写していない最初の行（画面の座標で追跡する）
    next: Option<TrackedRef>,
    pub rows: Vec<RowData>,
    /// 写す前にスクロールバックから捨てられて、追跡が切れた回数
    pub lost: usize,
    pub time: Duration,
}

// TrackedRef は生ポインタを持つので Send ではない。Committer は端末と同じ Mutex の中でだけ使う
unsafe impl Send for Committer {}

impl Committer {
    /// まだ写していない最初の行（画面の座標）
    pub fn next_row(&self, t: &Terminal) -> u32 {
        match &self.next {
            None => 0,
            Some(r) => r.screen_row(t).unwrap_or(0),
        }
    }

    /// 出力を端末に渡した後に呼ぶ
    pub fn update(&mut self, t: &Terminal, screen_rows: u16) {
        let start_t = Instant::now();
        let active_top = (t.total_rows() as u32).saturating_sub(screen_rows as u32);
        let start = match &self.next {
            None => 0,
            Some(r) => match r.screen_row(t) {
                Some(y) => y,
                None => {
                    self.lost += 1;
                    0
                }
            },
        };
        if start >= active_top {
            return;
        }
        for y in start..active_top {
            self.rows.push(read_row(t, y));
        }
        self.next = t.track(0, active_top).ok();
        self.time += start_t.elapsed();
    }

    /// 確定した行 ＋ 今の画面の行（まだ書き換わりうる）
    pub fn all_rows(&self, t: &Terminal) -> Vec<RowData> {
        let mut v = self.rows.clone();
        let total = t.total_rows() as u32;
        for y in self.next_row(t)..total {
            v.push(read_row(t, y));
        }
        v
    }

    /// 画面の座標の行を、確定した行からの通し番号にする
    pub fn absolute(&self, t: &Terminal, screen_row: u32) -> usize {
        self.rows.len() + screen_row.saturating_sub(self.next_row(t)) as usize
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Block {
    pub prompt: String,
    pub input: String,
    pub output: String,
    /// プロンプトが始まる行（通し番号）
    pub first_row: usize,
}

/// OSC 133 の印でブロックに分ける。印が 1 つも無ければ、全体が 1 つのブロックの出力になる
pub fn blocks(rows: &[RowData]) -> Vec<Block> {
    let mut out: Vec<Block> = Vec::new();
    // 今書き足している欄（種別と、最後に書いた行）
    let mut cur: Option<(CellSemantic, usize)> = None;
    for (y, row) in rows.iter().enumerate() {
        let wrapped_from_prev = y > 0 && rows[y - 1].wraps;
        for (k, _, _, text) in &row.runs {
            // 空白だけの区間（行末の空のセルなど）は、区切りの判断に使わない
            if text.is_empty() {
                continue;
            }
            let mut k = *k;
            // シェルが C（コマンドの開始）を出さないとき（cmd / nyagos のプロンプト、bash 3.2）は、
            // 出力も「入力」の印のまま残る。入力は 1 論理行とみなし、改行の後の「入力」は出力として扱う
            if k == CellSemantic::Input {
                if let Some((ck, row_y)) = cur {
                    let next_line = row_y != y && !wrapped_from_prev;
                    if ck == CellSemantic::Output || (ck == CellSemantic::Input && next_line) {
                        k = CellSemantic::Output;
                    }
                }
            }
            // 新しいブロックの始まり: 入力・出力の後にプロンプトが来た
            let new_block = match cur {
                None => true,
                Some((ck, _)) => k == CellSemantic::Prompt && ck != CellSemantic::Prompt,
            };
            if new_block {
                out.push(Block { first_row: y, ..Default::default() });
                cur = None;
            }
            let b = out.last_mut().unwrap();
            let field = match k {
                CellSemantic::Prompt => &mut b.prompt,
                CellSemantic::Input => &mut b.input,
                CellSemantic::Output => &mut b.output,
            };
            if let Some((ck, row_y)) = cur {
                // 同じ欄が次の行に続く: 端末が折り返したのでなければ改行を入れる
                if ck == k && row_y != y && !wrapped_from_prev {
                    field.push('\n');
                }
            }
            field.push_str(text);
            cur = Some((k, y));
        }
    }
    for b in &mut out {
        for f in [&mut b.prompt, &mut b.input, &mut b.output] {
            *f = f.trim_end_matches(['\n', ' ']).trim_start_matches('\n').to_string();
        }
    }
    out
}

/// OSC 133 の印がどこかにあるか
pub fn has_semantic_marks(rows: &[RowData]) -> bool {
    rows.iter().any(|r| r.runs.iter().any(|x| x.0 != CellSemantic::Output))
}

/// コマンドを送る前（または出力が止まった後）のカーソルの位置と、その行のプロンプト
#[derive(Debug, Clone)]
pub struct Mark {
    pub col: u16,
    /// 確定した行からの通し番号
    pub row: usize,
    pub prompt: String,
}

pub fn mark(t: &Terminal, c: &Committer, screen_rows: u16) -> Mark {
    let (x, y) = t.cursor();
    let screen_row = (t.total_rows() as u32).saturating_sub(screen_rows as u32) + y as u32;
    let prompt =
        if x > 0 { t.text_range((0, screen_row), (x - 1, screen_row), false).unwrap_or_default() } else { String::new() };
    Mark { col: x, row: c.absolute(t, screen_row), prompt }
}

/// 行 `from`〜`to`（含まない）をつなげる。端末が折り返した行は改行を入れずにつなぐ
pub fn join_rows(rows: &[RowData], from: usize, to: usize) -> String {
    let mut s = String::new();
    for y in from..to.min(rows.len()) {
        s.push_str(&rows[y].text());
        if !rows[y].wraps && y + 1 < to {
            s.push('\n');
        }
    }
    s.trim_end_matches(['\n', ' ']).to_string()
}

/// `before`（コマンドを送る前）と `after`（出力が止まった後）の間の出力。入力の行（折り返しを含む）は飛ばす
pub fn output_between(rows: &[RowData], before: &Mark, after: &Mark) -> String {
    let mut y = before.row;
    while y < rows.len() && rows[y].wraps {
        y += 1;
    }
    y += 1;
    if y >= after.row {
        return String::new();
    }
    join_rows(rows, y, after.row)
}

/// 表示中の画面（ビューポート）のセルを読む: 文字ごとに (行, 桁, 文字, 前景色) を返す
pub fn viewport_cells(t: &Terminal) -> Vec<(u16, u16, char, Option<(u8, u8, u8)>)> {
    let mut v = Vec::new();
    let Ok(mut rs) = RenderState::new() else { return v };
    if rs.update(t).is_err() {
        return v;
    }
    let mut rows = rs.all_rows();
    let mut buf = Vec::new();
    while let Some(y) = rows.next_row() {
        let mut cells = rows.cells();
        let mut x = 0u16;
        while cells.next_cell() {
            cells.graphemes(&mut buf);
            if let Some(&c) = buf.first() {
                let fg = cells.fg().map(|c| (c.r, c.g, c.b));
                v.push((y, x, c, fg));
            }
            x += 1;
        }
    }
    v
}
