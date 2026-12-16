//! 測定に使う Rust のファイルを作る（毎回同じ内容。spikes/editor-baseline/ と同じもの）。
//! キー入力の測定で打つ文字（z）が画面に無いように、ファイルには z を含めない。
use std::fmt::Write as _;
use std::path::Path;

pub const MARKER: &str = "SYAKE_BASELINE_MARKER";
pub const END_MARKER: &str = "SYAKE_BASELINE_END";
pub const TYPE_CHAR: char = 'z';

fn block(s: &mut String, i: usize) {
    let _ = write!(
        s,
        r#"/// Item {i}: a documented record with a name and a list of values.
#[derive(Debug, Clone, PartialEq)]
pub struct Item{i} {{
    pub id: u64,
    pub name: String,
    values: Vec<i32>,
}}

impl Item{i} {{
    pub fn new(id: u64, name: &str) -> Self {{
        let values = (0..{n}).map(|v| v * {m}).collect();
        Self {{ id, name: name.to_string(), values }}
    }}

    pub fn total(&self) -> i64 {{
        // the sum of all values, plus a constant
        self.values.iter().map(|&v| v as i64).sum::<i64>() + {i}
    }}
}}

"#,
        n = i % 17 + 3,
        m = i % 7 + 1,
    );
}

fn file(blocks: usize) -> String {
    let mut s = String::new();
    let _ = writeln!(s, "const {MARKER}: u32 = 0;");
    let _ = writeln!(s, "use std::collections::HashMap;\n");
    for i in 0..blocks {
        block(&mut s, i);
    }
    let _ = writeln!(
        s,
        "fn main() {{\n    let mut map: HashMap<u64, String> = HashMap::new();\n    map.insert(1, \"one\".to_string());\n    println!(\"{{}}\", map.len());\n}}"
    );
    let _ = writeln!(s, "// {END_MARKER}");
    assert!(!s.contains(TYPE_CHAR));
    s
}

/// small.rs（約 60 行）と big.rs（約 1 万行）を作る。行数を返す
pub fn generate(dir: &Path) -> std::io::Result<(usize, usize)> {
    std::fs::create_dir_all(dir)?;
    let small = file(3);
    let big = file(499);
    std::fs::write(dir.join("small.rs"), &small)?;
    std::fs::write(dir.join("big.rs"), &big)?;
    Ok((small.lines().count(), big.lines().count()))
}
