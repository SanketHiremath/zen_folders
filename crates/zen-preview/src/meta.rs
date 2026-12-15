use zen_core::i18n::{tr, trf};
use std::time::SystemTime;
use zen_core::format;

/// A Spotlight attribute value, already converted from Foundation types.
#[derive(Clone, Debug, PartialEq)]
pub enum MetaValue {
    Str(String),
    Num(f64),
    Date(SystemTime),
    List(Vec<String>),
}

/// Filesystem facts always available (also for unindexed volumes).
#[derive(Clone, Debug, Default)]
pub struct FsInfo {
    pub kind: String,
    pub size: Option<u64>,
    pub location: String,
    pub created: Option<SystemTime>,
    pub modified: Option<SystemTime>,
    /// Fallback when Spotlight has no dimensions (read from the image header).
    pub pixel_size: Option<(u32, u32)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MetaSection {
    pub title: &'static str,
    pub rows: Vec<(String, String)>,
}

fn get<'a>(raw: &'a [(String, MetaValue)], key: &str) -> Option<&'a MetaValue> {
    raw.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}
fn num(raw: &[(String, MetaValue)], key: &str) -> Option<f64> {
    match get(raw, key)? {
        MetaValue::Num(n) => Some(*n),
        MetaValue::Str(s) => s.parse().ok(),
        _ => None,
    }
}
fn text(raw: &[(String, MetaValue)], key: &str) -> Option<String> {
    match get(raw, key)? {
        MetaValue::Str(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
        MetaValue::List(v) if !v.is_empty() => Some(v.join(", ")),
        MetaValue::Num(n) => Some(trim_num(*n)),
        _ => None,
    }
}
fn date(raw: &[(String, MetaValue)], key: &str) -> Option<SystemTime> {
    match get(raw, key)? {
        MetaValue::Date(d) => Some(*d),
        _ => None,
    }
}

fn trim_num(n: f64) -> String {
    if n.fract() == 0.0 {
        format!("{}", n as i64)
    } else {
        format!("{n:.2}").trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

/// "3:41", "1:02:03".
pub fn duration(secs: f64) -> String {
    let s = secs.round().max(0.0) as u64;
    let (h, m, s) = (s / 3600, (s / 60) % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

fn exposure(secs: f64) -> String {
    if secs > 0.0 && secs < 1.0 {
        format!("1/{} s", (1.0 / secs).round() as u64)
    } else {
        format!("{} s", trim_num(secs))
    }
}

fn push(rows: &mut Vec<(String, String)>, label: &str, v: Option<String>) {
    if let Some(v) = v {
        rows.push((label.to_string(), v));
    }
}

/// Builds the Details pane sections from filesystem facts plus Spotlight attributes.
pub fn details_sections(fs: &FsInfo, raw: &[(String, MetaValue)]) -> Vec<MetaSection> {
    let mut general = Vec::new();
    push(&mut general, tr("Type"), (!fs.kind.is_empty()).then(|| fs.kind.clone()));
    push(&mut general, tr("Size"), fs.size.map(|b| trf("{0} ({1} bytes)", &[&format::size_human(b), &format::group_thousands(b)])));
    push(&mut general, tr("Location"), (!fs.location.is_empty()).then(|| fs.location.clone()));
    push(&mut general, tr("Created"), fs.created.map(|t| format::date(Some(t))));
    push(&mut general, tr("Modified"), fs.modified.map(|t| format::date(Some(t))));
    push(&mut general, tr("Last opened"), date(raw, "kMDItemLastUsedDate").map(|t| format::date(Some(t))));

    let mut media = Vec::new();
    let dims = match (num(raw, "kMDItemPixelWidth"), num(raw, "kMDItemPixelHeight")) {
        (Some(w), Some(h)) => Some((w as u32, h as u32)),
        _ => fs.pixel_size,
    };
    push(&mut media, tr("Dimensions"), dims.map(|(w, h)| format!("{w} × {h}")));
    push(&mut media, tr("Color space"), text(raw, "kMDItemColorSpace"));
    let camera = match (text(raw, "kMDItemAcquisitionMake"), text(raw, "kMDItemAcquisitionModel")) {
        (Some(make), Some(model)) if model.starts_with(&make) => Some(model),
        (Some(make), Some(model)) => Some(format!("{make} {model}")),
        (a, b) => a.or(b),
    };
    push(&mut media, tr("Camera"), camera);
    push(&mut media, tr("Lens"), text(raw, "kMDItemLensModel"));
    push(&mut media, tr("Aperture"), num(raw, "kMDItemFNumber").map(|f| format!("f/{}", trim_num(f))));
    push(&mut media, tr("Exposure"), num(raw, "kMDItemExposureTimeSeconds").map(exposure));
    push(&mut media, tr("ISO"), num(raw, "kMDItemISOSpeed").map(trim_num));
    push(&mut media, tr("Duration"), num(raw, "kMDItemDurationSeconds").map(duration));
    push(&mut media, tr("Codecs"), text(raw, "kMDItemCodecs"));
    push(&mut media, tr("Bitrate"), num(raw, "kMDItemTotalBitRate").map(|b| format!("{} kbps", (b / 1000.0).round() as u64)));
    push(&mut media, tr("Sample rate"), num(raw, "kMDItemAudioSampleRate").map(|r| format!("{} kHz", trim_num(r / 1000.0))));

    let mut doc = Vec::new();
    push(&mut doc, tr("Pages"), num(raw, "kMDItemNumberOfPages").map(trim_num));
    push(&mut doc, tr("Title"), text(raw, "kMDItemTitle"));
    push(&mut doc, tr("Authors"), text(raw, "kMDItemAuthors"));

    let mut origin = Vec::new();
    push(&mut origin, tr("Where from"), text(raw, "kMDItemWhereFroms"));

    [(tr("General"), general), (tr("Media"), media), (tr("Document"), doc), (tr("Origin"), origin)]
        .into_iter()
        .filter(|(_, rows)| !rows.is_empty())
        .map(|(title, rows)| MetaSection { title, rows })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(k: &str, v: MetaValue) -> (String, MetaValue) {
        (k.to_string(), v)
    }

    #[test]
    fn photo_metadata() {
        let raw = vec![
            s("kMDItemPixelWidth", MetaValue::Num(4032.0)),
            s("kMDItemPixelHeight", MetaValue::Num(3024.0)),
            s("kMDItemAcquisitionMake", MetaValue::Str("Apple".into())),
            s("kMDItemAcquisitionModel", MetaValue::Str("iPhone 15 Pro".into())),
            s("kMDItemFNumber", MetaValue::Num(1.78)),
            s("kMDItemExposureTimeSeconds", MetaValue::Num(1.0 / 120.0)),
            s("kMDItemISOSpeed", MetaValue::Num(80.0)),
            s("kMDItemWhereFroms", MetaValue::List(vec!["https://example.com/a.jpg".into()])),
        ];
        let fs = FsInfo { kind: "JPEG Image".into(), size: Some(2_100_000), ..Default::default() };
        let secs = details_sections(&fs, &raw);
        let titles: Vec<_> = secs.iter().map(|s| s.title).collect();
        assert_eq!(titles, ["General", "Media", "Origin"]);
        let media: std::collections::HashMap<_, _> = secs[1].rows.iter().cloned().collect();
        assert_eq!(media["Dimensions"], "4032 × 3024");
        assert_eq!(media["Camera"], "Apple iPhone 15 Pro");
        assert_eq!(media["Aperture"], "f/1.78");
        assert_eq!(media["Exposure"], "1/120 s");
        assert_eq!(media["ISO"], "80");
        assert_eq!(secs[0].rows[1].1, "2.0 MB (2,100,000 bytes)");
    }

    #[test]
    fn audio_and_fallbacks() {
        let raw = vec![
            s("kMDItemDurationSeconds", MetaValue::Num(221.4)),
            s("kMDItemAudioSampleRate", MetaValue::Num(44100.0)),
            s("kMDItemTotalBitRate", MetaValue::Num(256_000.0)),
            s("kMDItemAcquisitionModel", MetaValue::Str("Canon EOS R5".into())),
            s("kMDItemAcquisitionMake", MetaValue::Str("Canon".into())),
        ];
        let secs = details_sections(&FsInfo { pixel_size: Some((10, 20)), ..Default::default() }, &raw);
        let media: std::collections::HashMap<_, _> = secs[0].rows.iter().cloned().collect();
        assert_eq!(media["Duration"], "3:41");
        assert_eq!(media["Sample rate"], "44.1 kHz");
        assert_eq!(media["Bitrate"], "256 kbps");
        assert_eq!(media["Camera"], "Canon EOS R5", "make not repeated");
        assert_eq!(media["Dimensions"], "10 × 20", "header fallback");
        assert_eq!(duration(3723.0), "1:02:03");
    }
}
