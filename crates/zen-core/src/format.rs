use crate::i18n::{language, tr, Lang};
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
        return format!("{bytes} {}", tr("bytes"));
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
        let number = format!("{v:.1}");
        let number = if language() == Lang::De { number.replace('.', ",") } else { number };
        format!("{number} {}", UNITS[u])
    }
}

pub fn group_thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    let separator = if language() == Lang::De { '.' } else { ',' };
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(separator);
        }
        out.push(ch);
    }
    out
}

/// "28/11/2026 19:22"-style local timestamp for the Date modified column.
pub fn date(t: Option<SystemTime>) -> String {
    match t {
        Some(t) => {
            let pattern = match language() {
                Lang::En => "%d/%m/%Y %H:%M",
                Lang::De => "%d.%m.%Y %H:%M",
                Lang::Zh | Lang::Ja => "%Y/%m/%d %H:%M",
            };
            DateTime::<Local>::from(t).format(pattern).to_string()
        }
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_and_dates_follow_the_language() {
        let t = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_800_000_000);
        crate::i18n::set_thread_language(Some(Lang::De));
        assert_eq!(size_human(1536), "1,5 KB");
        assert_eq!(size_kb(5_000_000), "4.883 KB");
        assert!(date(Some(t)).contains(".01.2027"), "{}", date(Some(t)));
        crate::i18n::set_thread_language(Some(Lang::Ja));
        assert!(date(Some(t)).starts_with("2027/01/"));
        crate::i18n::set_thread_language(None);
    }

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
