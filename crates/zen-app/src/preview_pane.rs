//! Right-hand Preview / Details pane (Windows Alt+P / Alt+Shift+P equivalents).

use crate::fit_text::fit_text;
use zen_core::i18n::{tr, trf, trn};
use crate::icons::{self, IconKey};
use crate::state::RightPane;
use crate::theme::{theme, Theme};
use gpui::{
    div, img, prelude::*, px, rgb, AnyElement, Context, FontWeight, HighlightStyle, Image,
    ImageFormat, ObjectFit, SharedString, StyledImage, StyledText, Task, Window,
};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use zen_core::{format, Entry};
use zen_preview::{CacheKey, MetaSection, PreviewCache, PreviewKind, Span};

/// Settle time before a selection change loads anything.
pub const DEBOUNCE: Duration = Duration::from_millis(120);
/// Loads faster than this never show a spinner.
const SPINNER_AFTER: Duration = Duration::from_millis(250);
const THUMB_PT: f64 = 512.;

/// What the pane is asked to show: the active folder's selection.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Target {
    pub dir: PathBuf,
    pub items: Vec<(PathBuf, Entry)>,
    /// Content-search matches for a single selected search result.
    pub matches: Vec<(u64, String)>,
    pub term: Option<String>,
}

#[derive(Clone)]
pub enum Content {
    Empty,
    Multi { count: usize, bytes: u64, kind: Option<String> },
    Folder { name: String, items: Option<usize>, bytes: Option<u64> },
    Text { lines: Arc<Vec<Vec<Span>>>, truncated: bool, footer: FileFooter },
    Image { image: Arc<Image>, footer: FileFooter },
    NoPreview { footer: FileFooter, reason: Option<String> },
    Details { path: PathBuf, title: String, kind: String, sections: Arc<Vec<MetaSection>> },
}

#[derive(Clone)]
pub struct FileFooter {
    pub path: PathBuf,
    pub name: String,
    pub kind: String,
    pub size: u64,
}

pub struct PreviewPane {
    pub mode: RightPane,
    target: Target,
    generation: u64,
    content: Content,
    loading_since: Option<Instant>,
    cancel: Arc<AtomicBool>,
    cache: PreviewCache<Content>,
    _task: Option<Task<()>>,
    /// Completed (non-stale) loads; lets tests verify debouncing.
    pub loads_completed: usize,
}

impl PreviewPane {
    pub fn new(mode: RightPane) -> Self {
        Self {
            mode,
            target: Target::default(),
            generation: 0,
            content: Content::Empty,
            loading_since: None,
            cancel: Arc::new(AtomicBool::new(false)),
            cache: PreviewCache::new(),
            _task: None,
            loads_completed: 0,
        }
    }

    pub fn set_mode(&mut self, mode: RightPane, cx: &mut Context<Self>) {
        if self.mode != mode {
            self.mode = mode;
            let t = std::mem::take(&mut self.target);
            self.set_target(t, cx);
        }
    }

    /// Called whenever the selection (or the listing) changes. Identical targets are ignored,
    /// so a file's preview refreshes only when its size or mtime actually changed.
    pub fn set_target(&mut self, target: Target, cx: &mut Context<Self>) {
        if target == self.target && self.generation > 0 {
            return;
        }
        self.target = target;
        self.generation += 1;
        self.cancel.store(true, Ordering::Relaxed);
        self.cancel = Arc::new(AtomicBool::new(false));
        if self.mode == RightPane::Off {
            self._task = None;
            return;
        }
        let gen = self.generation;
        let target = self.target.clone();
        let mode = self.mode;
        let dark = theme(cx).dark;
        let cancel = self.cancel.clone();

        // Cheap cases render immediately.
        match target.items.len() {
            0 => return self.finish(gen, Content::Empty, cx),
            1 => {}
            n => {
                let bytes = target.items.iter().map(|(_, e)| e.size).sum();
                let first = target.items[0].1.type_label();
                let kind = target.items.iter().all(|(_, e)| e.type_label() == first).then_some(first);
                return self.finish(gen, Content::Multi { count: n, bytes, kind }, cx);
            }
        }
        let (path, entry) = target.items[0].clone();
        let key = CacheKey::new(&path, entry.modified, entry.size, cache_mode(mode, dark));
        if let Some(c) = self.cache.get(&key) {
            return self.finish(gen, c, cx);
        }

        self._task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DEBOUNCE).await;
            if this.update(cx, |this, _| this.generation != gen).unwrap_or(true) {
                return;
            }
            let _ = this.update(cx, |this, cx| {
                this.loading_since = Some(Instant::now());
                cx.notify();
            });
            // Re-render once the spinner threshold passes so it can appear.
            let spinner = cx.spawn({
                let this = this.clone();
                async move |cx| {
                    cx.background_executor().timer(SPINNER_AFTER).await;
                    let _ = this.update(cx, |_, cx| cx.notify());
                }
            });
            let p2 = path.clone();
            let e2 = entry.clone();
            let c2 = cancel.clone();
            let first = cx
                .background_executor()
                .spawn(async move { load(&p2, &e2, mode, dark, &c2) })
                .await;
            drop(spinner);
            let cacheable = !matches!(first, Content::Folder { .. });
            let _ = this.update(cx, |this, cx| {
                if this.generation == gen {
                    if cacheable {
                        this.cache.put(key.clone(), first.clone());
                    }
                    this.finish(gen, first.clone(), cx);
                }
            });
            // Folders: item count shows immediately, size follows.
            if let Content::Folder { name, items, .. } = first {
                let p3 = path.clone();
                let bytes = cx
                    .background_executor()
                    .spawn(async move {
                        let mut acc = 0u64;
                        walk_bytes(&p3, &cancel, &mut acc);
                        (!cancel.load(Ordering::Relaxed)).then_some(acc)
                    })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    if this.generation == gen {
                        this.content = Content::Folder { name, items, bytes };
                        cx.notify();
                    }
                });
            }
        }));
        cx.notify();
    }

    fn finish(&mut self, gen: u64, content: Content, cx: &mut Context<Self>) {
        if gen != self.generation {
            return;
        }
        self.content = content;
        self.loading_since = None;
        self.loads_completed += 1;
        cx.notify();
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn match_count(&self) -> usize {
        self.target.matches.len()
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn summary(&self) -> String {
        match &self.content {
            Content::Empty => "empty".into(),
            Content::Multi { count, .. } => format!("multi:{count}"),
            Content::Folder { name, .. } => format!("folder:{name}"),
            Content::Text { footer, .. } => format!("text:{}", footer.name),
            Content::Image { footer, .. } => format!("image:{}", footer.name),
            Content::NoPreview { footer, .. } => format!("none:{}", footer.name),
            Content::Details { title, .. } => format!("details:{title}"),
        }
    }
}

fn cache_mode(mode: RightPane, dark: bool) -> u8 {
    // Cached text is in one language; keep each language's separately.
    let language = zen_core::i18n::language() as u8 * 16;
    language
        + match (mode, dark) {
            (RightPane::Details, _) => 2,
            (_, true) => 1,
            _ => 0,
        }
}

fn footer(path: &Path, e: &Entry) -> FileFooter {
    FileFooter { path: path.to_path_buf(), name: e.name.to_string(), kind: e.type_label(), size: e.size }
}

/// Background work for one item.
fn load(path: &Path, e: &Entry, mode: RightPane, dark: bool, cancel: &AtomicBool) -> Content {
    if mode == RightPane::Details {
        return details(path, e);
    }
    match zen_preview::classify(path, e) {
        PreviewKind::Folder => {
            let items = std::fs::read_dir(path).ok().map(|rd| rd.count());
            Content::Folder { name: e.name.to_string(), items, bytes: None }
        }
        PreviewKind::Text => match zen_preview::load_text(path) {
            Ok(tp) => {
                let lines = zen_preview::highlight(&tp, dark);
                Content::Text { lines: Arc::new(lines), truncated: tp.truncated, footer: footer(path, e) }
            }
            Err(zen_preview::PreviewError::Binary) => thumbnail(path, e, cancel),
            Err(err) => Content::NoPreview { footer: footer(path, e), reason: Some(err.to_string()) },
        },
        PreviewKind::Thumbnail => thumbnail(path, e, cancel),
        PreviewKind::Unsupported => Content::NoPreview { footer: footer(path, e), reason: None },
    }
}

fn thumbnail(path: &Path, e: &Entry, cancel: &AtomicBool) -> Content {
    if cancel.load(Ordering::Relaxed) {
        return Content::Empty;
    }
    match zen_mac::preview::thumbnail(path, THUMB_PT, 2.0, Duration::from_secs(3)) {
        Some(png) => Content::Image { image: Arc::new(Image::from_bytes(ImageFormat::Png, png)), footer: footer(path, e) },
        None => Content::NoPreview { footer: footer(path, e), reason: None },
    }
}

fn details(path: &Path, e: &Entry) -> Content {
    let meta = std::fs::metadata(path).ok();
    let raw = zen_mac::preview::metadata(path);
    let has_dims = raw.iter().any(|(k, _)| k == "kMDItemPixelWidth");
    let fs = zen_preview::FsInfo {
        kind: e.type_label(),
        size: (e.kind == zen_core::EntryKind::File).then_some(e.size),
        location: path.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default(),
        created: meta.as_ref().and_then(|m| m.created().ok()),
        modified: meta.as_ref().and_then(|m| m.modified().ok()),
        pixel_size: if has_dims { None } else { zen_mac::preview::image_dimensions(path) },
    };
    Content::Details {
        path: path.to_path_buf(),
        title: e.name.to_string(),
        kind: e.type_label(),
        sections: Arc::new(zen_preview::details_sections(&fs, &raw)),
    }
}

fn walk_bytes(p: &Path, cancel: &AtomicBool, acc: &mut u64) {
    if cancel.load(Ordering::Relaxed) {
        return;
    }
    let Ok(m) = std::fs::symlink_metadata(p) else { return };
    if m.is_dir() {
        if let Ok(rd) = std::fs::read_dir(p) {
            for e in rd.flatten() {
                walk_bytes(&e.path(), cancel, acc);
            }
        }
    } else {
        *acc += m.len();
    }
}

// ---------------------------------------------------------------- rendering

/// Content-search hits for the selected result, term highlighted.
fn matches_block(matches: &[(u64, String)], term: Option<&str>, t: &Theme) -> impl IntoElement {
    let term_lc = term.map(str::to_lowercase).unwrap_or_default();
    div()
        .flex_none()
        .p_3()
        .border_b_1()
        .border_color(t.divider)
        .flex()
        .flex_col()
        .gap_1()
        .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(t.accent).child(tr("Matches")))
        .children(matches.iter().map(|(line, text)| {
            let mut hl = Vec::new();
            if !term_lc.is_empty() {
                let lower = text.to_lowercase();
                // Only highlight when lowercasing kept byte offsets aligned (ASCII-safe path).
                if lower.len() == text.len() {
                    let mut from = 0;
                    while let Some(pos) = lower[from..].find(&term_lc) {
                        let start = from + pos;
                        hl.push((start..start + term_lc.len(), HighlightStyle { background_color: Some(t.selection_border.opacity(0.45)), font_weight: Some(FontWeight::BOLD), ..Default::default() }));
                        from = start + term_lc.len();
                    }
                }
            }
            div()
                .flex()
                .gap_2()
                .text_xs()
                .font_family("Menlo")
                .whitespace_nowrap()
                .overflow_hidden()
                .child(div().w(px(36.)).flex_none().text_right().text_color(t.text_faint).child(line.to_string()))
                .child(div().min_w_0().text_color(t.text).child(StyledText::new(text.trim_start().to_string()).with_highlights(adjust(hl, text))))
        }))
}

/// Shifts highlight ranges after trimming leading whitespace from the displayed line.
fn adjust(hl: Vec<(std::ops::Range<usize>, HighlightStyle)>, text: &str) -> Vec<(std::ops::Range<usize>, HighlightStyle)> {
    let cut = text.len() - text.trim_start().len();
    hl.into_iter()
        .filter(|(r, _)| r.start >= cut)
        .map(|(r, s)| (r.start - cut..r.end - cut, s))
        .collect()
}

fn big_icon(path: &Path, size: f32, t: &Theme, cx: &mut Context<PreviewPane>) -> AnyElement {
    let key = if path.is_dir() && path.extension().is_none() {
        IconKey::Folder
    } else {
        IconKey::Path(path.to_path_buf())
    };
    match icons::icon(&key, cx) {
        Some(im) => img(im).size(px(size)).into_any_element(),
        None => div().size(px(size)).rounded_lg().bg(t.divider).into_any_element(),
    }
}

fn caption(t: &Theme, title: String, sub: String) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap_1()
        .text_center()
        .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).text_color(t.text).child(title))
        .child(div().text_xs().text_color(t.text_muted).child(sub))
}

fn file_caption(t: &Theme, f: &FileFooter) -> impl IntoElement {
    caption(t, f.name.clone(), format!("{} · {}", f.kind, format::size_human(f.size)))
}

fn centered(content: impl IntoElement) -> gpui::Div {
    div().size_full().p_4().flex().flex_col().items_center().justify_center().gap_3().child(content)
}

fn text_lines(lines: &[Vec<Span>], t: &Theme) -> impl IntoElement {
    let digits = lines.len().max(1).to_string().len();
    div()
        .id("preview-text")
        .w_full()
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .overflow_x_hidden()
        .py_2()
        .font_family("Menlo")
        .text_xs()
        .children(lines.iter().enumerate().map(|(i, spans)| {
            let mut text = String::new();
            let mut hl = Vec::with_capacity(spans.len());
            for s in spans {
                let start = text.len();
                text.push_str(&s.text);
                hl.push((
                    start..text.len(),
                    HighlightStyle {
                        color: Some(rgb(s.rgb).into()),
                        font_weight: s.bold.then_some(FontWeight::BOLD),
                        font_style: s.italic.then_some(gpui::FontStyle::Italic),
                        ..Default::default()
                    },
                ));
            }
            div()
                .flex()
                .whitespace_nowrap()
                .child(
                    div()
                        .w(px(8. * digits as f32 + 14.))
                        .flex_none()
                        .pr_2()
                        .text_right()
                        .text_color(t.text_faint)
                        .child((i + 1).to_string()),
                )
                .child(div().min_w_0().overflow_hidden().child(StyledText::new(text).with_highlights(hl)))
        }))
}

impl Render for PreviewPane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let spinner = self.loading_since.is_some_and(|s| s.elapsed() >= SPINNER_AFTER);
        let body: AnyElement = match self.content.clone() {
            Content::Empty => centered(div().text_sm().text_color(t.text_faint).child(match self.mode {
                RightPane::Details => tr("Select an item to see its details"),
                _ => tr("Select a file to preview"),
            }))
            .into_any_element(),
            Content::Multi { count, bytes, kind } => centered(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .relative()
                            .size(px(96.))
                            .child(div().absolute().top(px(8.)).left(px(8.)).size(px(80.)).rounded_lg().border_1().border_color(t.border).bg(t.sidebar))
                            .child(div().absolute().top_0().left_0().size(px(80.)).rounded_lg().border_1().border_color(t.border).bg(t.base)),
                    )
                    .child(caption(
                        &t,
                        trn(count as u64, "{0} item selected", "{0} items selected"),
                        format!("{}{}", kind.map(|k| format!("{k} · ")).unwrap_or_default(), format::size_human(bytes)),
                    )),
            )
            .into_any_element(),
            Content::Folder { name, items, bytes } => {
                let dir = self.target.items.first().map(|(p, _)| p.clone()).unwrap_or_default();
                let sub = format!(
                    "{} · {}",
                    items.map(|n| trn(n as u64, "{0} item", "{0} items")).unwrap_or_else(|| tr("Unreadable").into()),
                    bytes.map(format::size_human).unwrap_or_else(|| tr("Calculating size…").into())
                );
                centered(div().flex().flex_col().items_center().gap_3().child(big_icon(&dir, 128., &t, cx)).child(caption(&t, name, sub)))
                    .into_any_element()
            }
            Content::Text { lines, truncated, footer } => div()
                .size_full()
                .flex()
                .flex_col()
                .child(text_lines(&lines, &t))
                .child(
                    div()
                        .p_3()
                        .border_t_1()
                        .border_color(t.divider)
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap_1()
                        .when(truncated, |d| d.child(div().text_xs().text_color(t.text_faint).child(trf("Showing first {0} lines", &[&lines.len()]))))
                        .child(file_caption(&t, &footer)),
                )
                .into_any_element(),
            Content::Image { image, footer } => centered(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_3()
                    .child(img(image).w_full().h(px(320.)).object_fit(ObjectFit::Contain))
                    .child(file_caption(&t, &footer)),
            )
            .into_any_element(),
            Content::NoPreview { footer, reason } => centered(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_3()
                    .child(big_icon(&footer.path, 96., &t, cx))
                    .child(file_caption(&t, &footer))
                    .child(div().text_xs().text_color(t.text_faint).child(match reason {
                        Some(r) => trf("Can't preview this file: {0}", &[&r]),
                        None => tr("No preview available").into(),
                    })),
            )
            .into_any_element(),
            Content::Details { path, title, kind, sections } => div()
                .id("details")
                .size_full()
                .overflow_y_scroll()
                .p_4()
                .flex()
                .flex_col()
                .gap_4()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(big_icon(&path, 56., &t, cx))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).text_color(t.text).overflow_hidden().child(fit_text(title)))
                                .child(div().text_xs().text_color(t.text_muted).child(kind)),
                        ),
                )
                .children(sections.iter().map(|s| {
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(t.accent).child(s.title))
                        .children(s.rows.iter().map(|(k, v)| {
                            div()
                                .flex()
                                .gap_3()
                                .text_xs()
                                .child(div().w(px(92.)).flex_none().text_color(t.text_muted).child(SharedString::from(k.clone())))
                                .child(div().flex_1().min_w_0().text_color(t.text).child(SharedString::from(v.clone())))
                        }))
                }))
                .into_any_element(),
        };
        let matches = self.target.matches.clone();
        let term = self.target.term.clone();
        div()
            .id("preview-pane")
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(t.bg)
            .when(!matches.is_empty(), |d| d.child(matches_block(&matches, term.as_deref(), &t)))
            .child(div().flex_1().min_h_0().child(body))
            .when(spinner, |d| {
                d.child(div().absolute().top(px(10.)).right(px(12.)).text_xs().text_color(t.text_faint).child(tr("Loading…")))
            })
    }
}
