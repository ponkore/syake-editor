// 静的ライブラリ（ar 形式。macOS の BSD 形式と、Windows の .lib の GNU/MS 形式）の
// メンバー名を 1 行ずつ出す。依存の無い 1 ファイルなので rustc だけでビルドできる。
//   rustc -O scripts/arlist.rs -o <出力先>
//   arlist <ライブラリ>
use std::{env, fs, process};

/// ar 形式のデータからメンバー名を取り出す（シンボル表と長い名前の表は除く）
pub fn members(data: &[u8]) -> Result<Vec<String>, String> {
    if !data.starts_with(b"!<arch>\n") {
        return Err("ar 形式ではない（macOS の fat ファイルは先に lipo -thin で取り出す）".into());
    }
    let mut pos = 8;
    let mut longnames: &[u8] = &[];
    let mut names = Vec::new();
    while pos + 60 <= data.len() {
        let h = &data[pos..pos + 60];
        let raw = String::from_utf8_lossy(&h[0..16]).trim_end().to_string();
        let size: usize = String::from_utf8_lossy(&h[48..58]).trim().parse().unwrap_or(0);
        let body_start = pos + 60;
        let body = &data[body_start..(body_start + size).min(data.len())];
        pos = body_start + size + (size & 1);
        let name = if raw == "/" || raw == "/SYM64/" {
            continue; // シンボル表
        } else if raw == "//" {
            longnames = body; // 長い名前の表
            continue;
        } else if let Some(n) = raw.strip_prefix("#1/") {
            // BSD 形式: 名前はデータの先頭に入っている
            let len: usize = n.parse().unwrap_or(0);
            String::from_utf8_lossy(&body[..len.min(body.len())]).trim_end_matches('\0').to_string()
        } else if let Some(off) = raw.strip_prefix('/').and_then(|s| s.parse::<usize>().ok()) {
            // GNU/MS 形式: 長い名前の表の位置
            let rest = longnames.get(off..).unwrap_or(&[]);
            let end = rest.iter().position(|&b| b == b'\n' || b == 0).unwrap_or(rest.len());
            String::from_utf8_lossy(&rest[..end]).trim_end_matches('/').to_string()
        } else {
            raw.trim_end_matches('/').to_string()
        };
        if name.starts_with("__.SYMDEF") {
            continue; // BSD 形式のシンボル表
        }
        names.push(name);
    }
    Ok(names)
}

/// メンバー名から、パスと拡張子を除いた名前にする（simdutf.o、C:\..\simdutf.obj → simdutf）
pub fn stem(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
    match base.rfind('.') {
        Some(i) if i > 0 => base[..i].to_string(),
        _ => base.to_string(),
    }
}

#[allow(dead_code)]
fn main() {
    let path = env::args().nth(1).unwrap_or_else(|| {
        eprintln!("使い方: arlist <ライブラリ>");
        process::exit(2)
    });
    let data = fs::read(&path).unwrap_or_else(|e| {
        eprintln!("{path}: {e}");
        process::exit(1)
    });
    match members(&data) {
        Ok(names) => names.iter().for_each(|n| println!("{n}")),
        Err(e) => {
            eprintln!("{path}: {e}");
            process::exit(1)
        }
    }
}
