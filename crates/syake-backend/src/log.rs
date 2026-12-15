//! バックエンドのログ（§4-8）。標準エラー出力に、時刻とプロセス番号を付けて書く。
//! 標準エラー出力は、クライアントが起動するときにログファイルにつないでいる。
//!
//! エディタ内の `*Messages*` 相当のバッファにも出すのは、バッファを持てるようになってから。

use std::time::{SystemTime, UNIX_EPOCH};

pub fn write(msg: &str) {
    eprintln!("{} [{}] {msg}", now_utc(), std::process::id());
}

/// `2026-12-15T01:02:03.456Z`
fn now_utc() -> String {
    let d = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    format_utc(d.as_secs(), d.subsec_millis())
}

fn format_utc(secs: u64, millis: u32) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{millis:03}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

/// 1970-01-01 からの日数 → (年, 月, 日)。Howard Hinnant の days_from_civil の逆
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 時刻の形式() {
        assert_eq!(format_utc(0, 0), "1970-01-01T00:00:00.000Z");
        assert_eq!(format_utc(951_782_400, 5), "2000-02-29T00:00:00.005Z");
        assert_eq!(format_utc(1_797_292_800 + 3661, 999), "2026-12-15T01:01:01.999Z");
    }
}
