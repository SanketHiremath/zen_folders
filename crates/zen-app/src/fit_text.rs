//! A label that ends in "…" when it doesn't fit, on one line or two.
//!
//! GPUI's own truncation keeps the first size it measured, which for a flexible row is the
//! untruncated one, and its line clamp puts the whole remainder on the last line. Long names,
//! Chinese and Japanese ones above all, ended up sliced through a character.

use gpui::{
    point, prelude::*, px, App, AvailableSpace, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, LayoutId,
    Pixels, ShapedLine, SharedString, Style, TextStyle, Window,
};

const ELLIPSIS: &str = "…";

/// Punctuation that may not begin a line in Chinese or Japanese.
const CLOSING: &str = "）」』】〉》。、，．！？：；)]}.,!?:;";

/// Splits `text` into at most `max_lines` (1 or 2) lines no wider than `width`.
/// `x(ix)` is where byte index `ix` of the unbroken text falls.
fn fit_lines(text: &str, max_lines: usize, width: f32, ellipsis: f32, x: &dyn Fn(usize) -> f32) -> Vec<String> {
    if x(text.len()) <= width {
        return vec![text.to_string()];
    }
    let ends = || text.char_indices().map(|(i, c)| i + c.len_utf8());
    // The longest piece from `start` that, with `extra` after it, fits.
    let longest = |start: usize, extra: f32| ends().rfind(|&e| e > start && x(e) - x(start) + extra <= width).unwrap_or(start);
    let cut = |start: usize| format!("{}{ELLIPSIS}", text[start..longest(start, ellipsis)].trim_end());

    let fits = longest(0, 0.);
    if max_lines < 2 || fits == 0 {
        return vec![cut(0)];
    }
    let breaks_before = |i: usize| {
        let (Some(prev), Some(next)) = (text[..i].chars().next_back(), text[i..].chars().next()) else { return false };
        !CLOSING.contains(next) && (matches!(prev, ' ' | '-' | '_') || !prev.is_ascii() || !next.is_ascii())
    };
    let brk = ends().rfind(|&i| i <= fits && breaks_before(i)).unwrap_or(fits);
    let rest = brk + (text[brk..].len() - text[brk..].trim_start().len());
    let second = if x(text.len()) - x(rest) <= width { text[rest..].to_string() } else { cut(rest) };
    vec![text[..brk].trim_end().to_string(), second]
}

/// `text` in the inherited text style, cut with "…" to the space the layout gives it.
pub fn fit_text(text: impl Into<SharedString>) -> FitText {
    // A file name may contain a line break, which shaping a single line rejects.
    let text: SharedString = text.into();
    let text = if text.contains(['\n', '\r']) { text.replace(['\n', '\r'], " ").into() } else { text };
    FitText { text, max_lines: 1, centered: false }
}

pub struct FitText {
    text: SharedString,
    max_lines: usize,
    centered: bool,
}

impl FitText {
    /// Up to two centred lines, for labels under icons.
    pub fn two_centered_lines(mut self) -> Self {
        self.max_lines = 2;
        self.centered = true;
        self
    }
}

fn shape(text: SharedString, style: &TextStyle, window: &mut Window) -> ShapedLine {
    let size = style.font_size.to_pixels(window.rem_size());
    let run = style.to_run(text.len());
    window.text_system().shape_line(text, size, &[run], None)
}

fn lines_for(text: &SharedString, max_lines: usize, width: Pixels, style: &TextStyle, window: &mut Window) -> Vec<String> {
    let whole = shape(text.clone(), style, window);
    let ellipsis = f32::from(shape(ELLIPSIS.into(), style, window).width);
    // Half a pixel of slack: layout rounds widths.
    fit_lines(text, max_lines, f32::from(width) + 0.5, ellipsis, &|ix| f32::from(whole.x_for_index(ix)))
}

impl IntoElement for FitText {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

impl Element for FitText {
    type RequestLayoutState = ();
    type PrepaintState = Vec<ShapedLine>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, _: &mut App) -> (LayoutId, ()) {
        let style = window.text_style();
        let line_height = style.line_height_in_pixels(window.rem_size());
        let (text, max_lines) = (self.text.clone(), self.max_lines);
        let layout = window.request_measured_layout(Style::default(), move |known, available, window, _| {
            let natural = shape(text.clone(), &style, window).width.ceil();
            let width = known.width.unwrap_or(match available.width {
                AvailableSpace::Definite(w) => natural.min(w),
                AvailableSpace::MinContent => px(0.),
                AvailableSpace::MaxContent => natural,
            });
            // Min-content is only asked to learn how far the box may shrink.
            let lines = if width > px(0.) && natural > width { max_lines } else { 1 };
            gpui::size(width, line_height * lines as f32)
        });
        (layout, ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        _: &mut App,
    ) -> Vec<ShapedLine> {
        let style = window.text_style();
        lines_for(&self.text, self.max_lines, bounds.size.width, &style, window)
            .into_iter()
            .map(|line| shape(line.into(), &style, window))
            .collect()
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        lines: &mut Vec<ShapedLine>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let line_height = window.text_style().line_height_in_pixels(window.rem_size());
        let mut y = bounds.top();
        for line in lines {
            let indent = if self.centered { ((bounds.size.width - line.width) / 2.).max(px(0.)) } else { px(0.) };
            // A line that can't be drawn leaves a gap, nothing worse.
            let _ = line.paint(point(bounds.left() + indent, y), line_height, window, cx);
            y += line_height;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fit_lines;

    /// Every character 10 wide, so widths are easy to read.
    fn fit(text: &str, max_lines: usize, width: f32) -> Vec<String> {
        fit_lines(text, max_lines, width, 10., &|ix| text[..ix].chars().count() as f32 * 10.)
    }

    #[test]
    fn short_text_is_left_alone() {
        assert_eq!(fit("notes.md", 1, 80.), ["notes.md"]);
        assert_eq!(fit("会議.pdf", 2, 100.), ["会議.pdf"]);
    }

    #[test]
    fn one_line_ends_in_an_ellipsis() {
        assert_eq!(fit("abcdefghij", 1, 50.), ["abcd…"]);
        assert_eq!(fit("这是一个非常长的文件名", 1, 50.), ["这是一个…"]);
    }

    #[test]
    fn second_line_is_cut_to_the_width() {
        assert_eq!(fit("这是一个非常长的中文文件名", 2, 50.), ["这是一个非", "常长的中…"]);
    }

    #[test]
    fn latin_words_break_at_spaces_and_separators() {
        assert_eq!(fit("summer holiday", 2, 90.), ["summer", "holiday"]);
        assert_eq!(fit("annual_report", 2, 90.), ["annual_", "report"]);
        assert_eq!(fit("abcdefghijkl", 2, 50.), ["abcde", "fghi…"]);
    }

    #[test]
    fn a_line_never_starts_with_closing_punctuation() {
        assert_eq!(fit("会議メモ版）.pdf", 2, 50.), ["会議メモ", "版）.p…"]);
    }

    #[test]
    fn nothing_fits_in_no_space() {
        assert_eq!(fit("abc", 2, 0.), ["…"]);
    }
}
