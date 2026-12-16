//! The "What's new" window shown once after an update, and from the app menu.

use crate::overlays::{button, modal};
use crate::theme::theme;
use crate::updater::CURRENT;
use crate::workspace::Workspace;
use gpui::{div, prelude::*, px, AnyElement, Context, FontWeight, KeyDownEvent, Window};
use zen_core::i18n::{tr, trf};

/// Whether to announce `current`: once per version, and only to someone who already used the app.
pub fn should_show(seen: Option<&str>, current: &str, existing_install: bool) -> bool {
    seen != Some(current) && (seen.is_some() || existing_install)
}

/// What changed, as (heading, text), newest first.
fn notes() -> [(&'static str, &'static str); 7] {
    [
        (
            tr("Make it yours"),
            tr("Pick a theme, an accent colour, a background tint or your own background picture. Open it with the gear at the top right, or ⌘,."),
        ),
        (
            tr("Rename many files at once"),
            tr("Select several items and press F2 to replace text or number them. Undo brings every name back."),
        ),
        (tr("Photo thumbnails"), tr("Icon view now shows small previews of your photos, videos and PDFs.")),
        (
            tr("Open in a new tab"),
            tr("Double-click a folder with ⌘ held, or middle-click it, to open it in a new tab."),
        ),
        (
            tr("Languages"),
            tr("Zen Folders now speaks English, 中文, 日本語 and Deutsch, following your Mac's language."),
        ),
        (tr("Cloud in the sidebar"), tr("iCloud Drive and your other cloud folders now have their own section.")),
        (
            tr("Long names fit"),
            tr("Long file and folder names now end in … instead of being cut off, including Chinese and Japanese ones."),
        ),
    ]
}

impl Workspace {
    /// At launch: remembers the running version and, after an update, shows what's new.
    pub fn announce_new_version(&mut self, existing_install: bool, window: &mut Window, cx: &mut Context<Self>) {
        let show = should_show(self.state.last_seen_version.as_deref(), CURRENT, existing_install);
        if self.state.last_seen_version.as_deref() != Some(CURRENT) {
            self.state.last_seen_version = Some(CURRENT.to_string());
            self.persist(cx);
        }
        if show {
            self.open_whats_new(window, cx);
        }
    }

    pub fn open_whats_new(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        self.whats_new_open = true;
        window.focus(&self.whats_new_focus);
        cx.notify();
    }

    pub fn close_whats_new(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.whats_new_open = false;
        self.focus_view(window, cx);
        cx.notify();
    }

    pub fn render_whats_new(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.whats_new_open {
            return None;
        }
        let t = theme(cx);
        let list = notes().map(|(heading, text)| {
            div()
                .flex()
                .flex_col()
                .gap_0p5()
                .child(div().text_sm().font_weight(FontWeight::MEDIUM).text_color(t.text).child(heading))
                .child(div().text_sm().text_color(t.text_muted).child(text))
        });
        Some(modal(
            &t,
            div()
                .id("whats-new")
                .track_focus(&self.whats_new_focus)
                .on_key_down(cx.listener(|this, ev: &KeyDownEvent, w, cx| {
                    if matches!(ev.keystroke.key.as_str(), "escape" | "enter") {
                        this.close_whats_new(w, cx);
                    }
                    cx.stop_propagation();
                }))
                .w(px(520.))
                .p_5()
                .flex()
                .flex_col()
                .gap_3()
                .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).text_color(t.text).child(trf("What's new in Zen Folders {0}", &[&CURRENT])))
                .child(
                    div()
                        .id("whats-new-list")
                        .max_h(window.viewport_size().height - px(190.))
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .children(list),
                )
                .child(div().h(px(1.)).bg(t.divider))
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .child(button("whats-new-done", tr("Done"), true, &t).on_click(cx.listener(|this, _, w, cx| this.close_whats_new(w, cx)))),
                )
                .into_any_element(),
            cx,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::should_show;

    #[test]
    fn shown_once_per_version_to_existing_installs_only() {
        assert!(should_show(Some("1.2.4"), "1.3.0", true), "updated");
        assert!(should_show(None, "1.3.0", true), "updated from a version that didn't record one");
        assert!(!should_show(Some("1.3.0"), "1.3.0", true), "already seen");
        assert!(!should_show(None, "1.3.0", false), "a fresh install has nothing to catch up on");
    }
}
