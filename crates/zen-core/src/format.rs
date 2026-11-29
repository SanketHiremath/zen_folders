use chrono::{DateTime, Local};
use std::time::SystemTime;

/// Explorer-style size for the Size column: always KB, rounded up, with thousands separators.
pub fn size_kb(bytes: u64) -> String {
    let kb = bytes.div_ceil(1024);
    format!("{} KB", group_thousands(kb))
}

/// Compact human size (status bar, capacity bars): "4.2 GB".
pub fn size_human(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["bytes", "KB", "MB", "GB", "TB"];
    if bytes < 1024 {
        return format!("{bytes} bytes");
    }
    let mut v = bytes as f64;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if v >= 100.0 {
        format!("{v:.0} {}", UNITS[u])
    } else {
        format!("{v:.1} {}", UNITS[u])
    }
}

pub fn group_thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// "28/11/2026 19:22"-style local timestamp for the Date modified column.
pub fn date(t: Option<SystemTime>) -> String {
    match t {
        Some(t) => DateTime::<Local>::from(t).format("%d/%m/%Y %H:%M").to_string(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(size_kb(0), "0 KB");
        assert_eq!(size_kb(1), "1 KB");
        assert_eq!(size_kb(5_000_000), "4,883 KB");
        assert_eq!(size_human(512), "512 bytes");
        assert_eq!(size_human(1536), "1.5 KB");
        assert_eq!(size_human(500 * 1024 * 1024 * 1024), "500 GB");
        assert_eq!(group_thousands(1234567), "1,234,567");
    }
}
