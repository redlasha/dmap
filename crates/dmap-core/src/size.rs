//! 크기·기간 파싱과 표시. 표시는 2진(KiB…), 입력은 2진(KiB)·10진(KB) 모두.

pub fn parse_size(s: &str) -> Result<u64, String> {
    let t = s.trim();
    let split = t
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(t.len());
    let (num, unit) = t.split_at(split);
    let num: f64 = num.parse().map_err(|_| format!("bad size: {s}"))?;
    let mul: f64 = match unit.trim().to_ascii_lowercase().as_str() {
        "" | "b" => 1.0,
        "k" | "kib" => 1024.0,
        "m" | "mib" => 1024.0 * 1024.0,
        "g" | "gib" => 1024.0 * 1024.0 * 1024.0,
        "t" | "tib" => 1024f64.powi(4),
        "kb" => 1e3,
        "mb" => 1e6,
        "gb" => 1e9,
        "tb" => 1e12,
        _ => return Err(format!("bad size unit: {s}")),
    };
    Ok((num * mul).round() as u64)
}

/// "7d", "12h", "30m", "2w" → 초
pub fn parse_duration(s: &str) -> Result<i64, String> {
    let t = s.trim();
    if t.len() < 2 {
        return Err(format!("bad duration: {s}"));
    }
    let (n, u) = t.split_at(t.len() - 1);
    let n: i64 = n.parse().map_err(|_| format!("bad duration: {s}"))?;
    let mul = match u {
        "s" => 1,
        "m" => 60,
        "h" => 3600,
        "d" => 86400,
        "w" => 7 * 86400,
        _ => return Err(format!("bad duration unit: {s}")),
    };
    Ok(n * mul)
}

/// 사람이 읽는 2진 단위. 결정적(정수 연산 + 고정 소수 1자리).
pub fn human(bytes: u64) -> String {
    const U: [&str; 6] = ["B", "KiB", "MiB", "GiB", "TiB", "PiB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut unit = 0;
    let mut v = bytes as u128 * 10; // 소수 1자리 고정
    while v >= 1024 * 10 && unit < U.len() - 1 {
        v = (v * 10 / 1024 + 5) / 10; // 반올림
        unit += 1;
    }
    format!("{}.{} {}", v / 10, v % 10, U[unit])
}

#[cfg(test)]
mod t {
    use super::*;
    #[test]
    fn sizes() {
        assert_eq!(parse_size("1MiB").unwrap(), 1 << 20);
        assert_eq!(parse_size("1MB").unwrap(), 1_000_000);
        assert_eq!(parse_size("8 MiB").unwrap(), 8 << 20);
        assert_eq!(parse_size("100").unwrap(), 100);
        assert!(parse_size("1XB").is_err());
        assert_eq!(parse_duration("7d").unwrap(), 7 * 86400);
    }
    #[test]
    fn humans() {
        assert_eq!(human(0), "0 B");
        assert_eq!(human(1023), "1023 B");
        assert_eq!(human(1024), "1.0 KiB");
        assert_eq!(human(1536), "1.5 KiB");
        assert_eq!(human(1 << 30), "1.0 GiB");
        assert_eq!(human(197 * (1 << 30) + (1 << 29)), "197.5 GiB");
    }
}
