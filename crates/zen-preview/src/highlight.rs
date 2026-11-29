use crate::TextPreview;
use std::sync::OnceLock;
use syntect::easy::HighlightLines;
use syntect::highlighting::{FontStyle, Theme, ThemeSet};
use syntect::parsing::{SyntaxReference, SyntaxSet};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub text: String,
    /// 0xRRGGBB
    pub rgb: u32,
    pub bold: bool,
    pub italic: bool,
}

struct Assets {
    syntaxes: SyntaxSet,
    light: Theme,
    dark: Theme,
}

/// Loaded on first use only (keeps memory flat while the preview pane is off).
fn assets() -> &'static Assets {
    static A: OnceLock<Assets> = OnceLock::new();
    A.get_or_init(|| {
        let mut themes = ThemeSet::load_defaults().themes;
        let light = themes.remove("InspiredGitHub").unwrap_or_default();
        let dark = themes.remove("base16-ocean.dark").unwrap_or_default();
        Assets { syntaxes: SyntaxSet::load_defaults_newlines(), light, dark }
    })
}

/// Extension aliases for embedded/firmware files syntect doesn't know by name.
fn alias(ext: &str) -> &str {
    match ext {
        "h" | "dts" | "dtsi" | "overlay" | "ino" => "c",
        "hpp" | "hh" | "cc" | "cxx" => "cpp",
        "mk" | "makefile" => "make",
        "kconfig" | "conf" | "cfg" | "ini" | "env" | "properties" | "gitignore" => "sh",
        "jsonc" => "json",
        "zsh" | "bash" | "fish" => "sh",
        "toml" | "lock" => "yaml",
        "tsx" | "ts" | "mjs" | "cjs" | "jsx" => "js",
        "cmake" => "txt",
        "s" | "asm" => "asm",
        other => other,
    }
}

fn syntax_for<'a>(ss: &'a SyntaxSet, tp: &TextPreview) -> &'a SyntaxReference {
    let ext = alias(&tp.ext_hint);
    ss.find_syntax_by_extension(ext)
        .or_else(|| ss.find_syntax_by_token(ext))
        .or_else(|| tp.lines.first().and_then(|l| ss.find_syntax_by_first_line(l)))
        .unwrap_or_else(|| ss.find_syntax_plain_text())
}

/// Highlights each line into coloured spans. Falls back to unstyled text on any error.
pub fn highlight(tp: &TextPreview, dark: bool) -> Vec<Vec<Span>> {
    let a = assets();
    let theme = if dark { &a.dark } else { &a.light };
    let syntax = syntax_for(&a.syntaxes, tp);
    let fallback_rgb = theme
        .settings
        .foreground
        .map(|c| (c.r as u32) << 16 | (c.g as u32) << 8 | c.b as u32)
        .unwrap_or(if dark { 0xe0e0e0 } else { 0x202020 });
    let mut h = HighlightLines::new(syntax, theme);
    tp.lines
        .iter()
        .map(|line| {
            let with_nl = format!("{line}\n");
            match h.highlight_line(&with_nl, &a.syntaxes) {
                Ok(ranges) => ranges
                    .into_iter()
                    .filter_map(|(style, text)| {
                        let text = text.trim_end_matches('\n');
                        (!text.is_empty()).then(|| Span {
                            text: text.to_string(),
                            rgb: (style.foreground.r as u32) << 16
                                | (style.foreground.g as u32) << 8
                                | style.foreground.b as u32,
                            bold: style.font_style.contains(FontStyle::BOLD),
                            italic: style.font_style.contains(FontStyle::ITALIC),
                        })
                    })
                    .collect(),
                Err(_) => vec![Span { text: line.clone(), rgb: fallback_rgb, bold: false, italic: false }],
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tp(ext: &str, src: &str) -> TextPreview {
        TextPreview { lines: src.lines().map(str::to_owned).collect(), truncated: false, ext_hint: ext.into() }
    }

    fn distinct_colours(lines: &[Vec<Span>]) -> usize {
        let mut c: Vec<u32> = lines.iter().flatten().map(|s| s.rgb).collect();
        c.sort_unstable();
        c.dedup();
        c.len()
    }

    #[test]
    fn highlights_common_languages() {
        for (ext, src) in [
            ("c", "#include <stdio.h>\nint main(void) { return 0; } // hi"),
            ("h", "#define LED_PIN 14\nvoid pir_init(void);"),
            ("rs", "fn main() { let x: u8 = 1; println!(\"{x}\"); }"),
            ("json", "{\"a\": [1, true, null]}"),
        ] {
            for dark in [false, true] {
                let out = highlight(&tp(ext, src), dark);
                assert_eq!(out.len(), src.lines().count());
                let joined: String = out[0].iter().map(|s| s.text.as_str()).collect();
                assert_eq!(joined, src.lines().next().unwrap(), "{ext}: text preserved");
                assert!(distinct_colours(&out) >= 3, "{ext} dark={dark}: expected real highlighting");
            }
        }
    }

    #[test]
    fn plain_text_fallback_and_shebang() {
        let out = highlight(&tp("weirdext", "just words"), false);
        assert_eq!(out[0].iter().map(|s| s.text.as_str()).collect::<String>(), "just words");
        let out = highlight(&tp("run", "#!/bin/bash\necho \"hi\" $HOME"), false);
        assert!(distinct_colours(&out) >= 2, "shebang picks a shell syntax");
    }
}
