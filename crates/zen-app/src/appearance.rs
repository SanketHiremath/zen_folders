//! Look-and-feel settings (theme, accent, background tint and image) and their dialog.

use crate::fit_text::fit_text;
use zen_core::i18n::{tr, Lang};
use crate::overlays::{button, modal};
use crate::theme::{theme, Theme};
use crate::workspace::Workspace;
use gpui::{div, prelude::*, px, rgb, AnyElement, Context, FontWeight, KeyDownEvent, SharedString, Window};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum ThemeChoice {
    /// Follow macOS.
    #[default]
    System,
    Light,
    Dark,
    DarkGray,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum LanguageChoice {
    /// Follow macOS.
    #[default]
    System,
    English,
    Chinese,
    Japanese,
    German,
}

impl LanguageChoice {
    pub const ALL: [LanguageChoice; 5] = [Self::System, Self::English, Self::Chinese, Self::Japanese, Self::German];

    /// Each language is listed under its own name, so it can be found from any other.
    pub fn label(self) -> &'static str {
        match self {
            Self::System => tr("System"),
            Self::English => "English",
            Self::Chinese => "中文",
            Self::Japanese => "日本語",
            Self::German => "Deutsch",
        }
    }

    pub fn resolve(self) -> Lang {
        match self {
            Self::System if cfg!(test) => Lang::En,
            Self::System => Lang::from_id(&zen_mac::preferred_language()),
            Self::English => Lang::En,
            Self::Chinese => Lang::Zh,
            Self::Japanese => Lang::Ja,
            Self::German => Lang::De,
        }
    }

    /// Makes this the language everything is drawn in.
    pub fn apply(self) {
        if cfg!(test) {
            zen_core::i18n::set_thread_language(Some(self.resolve()));
        } else {
            zen_core::i18n::set_language(self.resolve());
        }
    }
}

/// Colours offered for the accent and the background tint.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Hue {
    #[default]
    Blue,
    Purple,
    Pink,
    Red,
    Orange,
    Yellow,
    Green,
    Graphite,
}

impl Hue {
    pub const ALL: [Hue; 8] = [Hue::Blue, Hue::Purple, Hue::Pink, Hue::Red, Hue::Orange, Hue::Yellow, Hue::Green, Hue::Graphite];

    /// Brighter on dark backgrounds, deeper on light ones so it stays readable as text.
    pub fn rgb(self, dark: bool) -> u32 {
        let (light, night) = match self {
            Hue::Blue => (0x2f6fed, 0x4d8bff),
            Hue::Purple => (0x8a46d6, 0xb07cf5),
            Hue::Pink => (0xd6387f, 0xf2649f),
            Hue::Red => (0xd33b3b, 0xff6b66),
            Hue::Orange => (0xc96a0c, 0xf59432),
            Hue::Yellow => (0xa67c00, 0xe8b830),
            Hue::Green => (0x1f8a46, 0x3fc46c),
            Hue::Graphite => (0x6b707a, 0x9aa0ab),
        };
        if dark {
            night
        } else {
            light
        }
    }
}

/// How much of the background image shows through the panels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum ImageStrength {
    Subtle,
    #[default]
    Medium,
    Strong,
}

impl ImageStrength {
    pub fn visibility(self) -> f32 {
        match self {
            Self::Subtle => 0.12,
            Self::Medium => 0.22,
            Self::Strong => 0.38,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Appearance {
    pub theme: ThemeChoice,
    pub accent: Hue,
    pub tint: Option<Hue>,
    pub image: Option<PathBuf>,
    pub strength: ImageStrength,
}

/// Formats the image decoder can read (not HEIC).
fn is_supported_image(p: &Path) -> bool {
    let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    ["png", "jpg", "jpeg", "webp", "gif", "bmp", "tif", "tiff"].contains(&ext.as_str())
}

impl Workspace {
    /// Rebuilds the palette from the settings and the current macOS appearance.
    pub fn apply_appearance(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let t = Theme::build(&self.state.appearance, window.appearance());
        cx.set_global(t);
        cx.refresh_windows();
    }

    /// Makes native menus, Quick Look and the window controls match the chosen theme.
    pub fn apply_native_appearance(&self) {
        if cfg!(test) {
            return;
        }
        zen_mac::set_appearance(match self.state.appearance.theme {
            ThemeChoice::System => None,
            ThemeChoice::Light => Some(false),
            ThemeChoice::Dark | ThemeChoice::DarkGray => Some(true),
        });
    }

    pub fn change_appearance(&mut self, window: &mut Window, cx: &mut Context<Self>, change: impl FnOnce(&mut Appearance)) {
        change(&mut self.state.appearance);
        self.apply_native_appearance();
        self.apply_appearance(window, cx);
        // Code previews are highlighted for light or dark.
        self.update_preview(cx);
        self.persist(cx);
        cx.notify();
    }

    pub fn set_language(&mut self, choice: LanguageChoice, window: &mut Window, cx: &mut Context<Self>) {
        self.state.language = choice;
        choice.apply();
        // Text that was built ahead of drawing has to be rebuilt.
        crate::menus::install(cx);
        self.address.update(cx, |i, cx| i.set_placeholder(tr("Type a path"), cx));
        self.search.update(cx, |i, cx| i.set_placeholder(tr("Search"), cx));
        for tab in &self.tabs {
            tab.view.update(cx, |v, cx| v.relabel(cx));
        }
        self.update_title(window, cx);
        self.update_preview(cx);
        self.persist(cx);
        cx.refresh_windows();
    }

    pub fn open_appearance(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        self.appearance_open = true;
        window.focus(&self.appearance_focus);
        cx.notify();
    }

    pub fn close_appearance(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.appearance_open = false;
        self.focus_view(window, cx);
        cx.notify();
    }

    fn choose_background(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let answer = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(tr("Use as Background").into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(files))) = answer.await else { return };
            let Some(file) = files.into_iter().next() else { return };
            let _ = this.update_in(cx, |this, window, cx| {
                if is_supported_image(&file) {
                    this.change_appearance(window, cx, |a| a.image = Some(file));
                } else {
                    this.show_banner(tr("Choose a PNG, JPEG, WebP, GIF, BMP or TIFF picture").to_string(), cx);
                }
            });
        })
        .detach();
    }

    pub fn render_appearance(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.appearance_open {
            return None;
        }
        let t = theme(cx);
        let a = self.state.appearance.clone();
        let section = |label: &'static str, content: gpui::Div| {
            div()
                .flex()
                .items_center()
                .gap_3()
                .min_h(px(30.))
                .child(div().w(px(130.)).flex_none().text_sm().text_color(t.text_muted).child(label))
                .child(content.flex_1().flex().flex_wrap().items_center().gap_2())
        };
        let swatch = |id: (&'static str, usize), colour: Option<u32>, on: bool| {
            div()
                .id(id)
                .size(px(22.))
                .rounded_full()
                .border_2()
                .border_color(if on { t.text } else { gpui::transparent_black() })
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .child(match colour {
                    Some(c) => div().size(px(14.)).rounded_full().bg(rgb(c)),
                    None => div().size(px(14.)).rounded_full().border_1().border_color(t.text_faint),
                })
        };

        let chosen = self.state.language;
        // Ids are by position: both rows have a "System" button, and labels change with language.
        let languages = div().children(LanguageChoice::ALL.into_iter().enumerate().map(|(i, choice)| {
            button(("language", i), choice.label(), chosen == choice, &t)
                .on_click(cx.listener(move |this, _, w, cx| this.set_language(choice, w, cx)))
        }));
        let themes = div().children(
            [(tr("System"), ThemeChoice::System), (tr("Light"), ThemeChoice::Light), (tr("Dark"), ThemeChoice::Dark), (tr("Dark gray"), ThemeChoice::DarkGray)]
                .into_iter()
                .enumerate()
                .map(|(i, (label, choice))| {
                    button(("theme", i), label, a.theme == choice, &t)
                        .on_click(cx.listener(move |this, _, w, cx| this.change_appearance(w, cx, |a| a.theme = choice)))
                }),
        );
        let accents = div().children(Hue::ALL.into_iter().enumerate().map(|(i, hue)| {
            swatch(("accent", i), Some(hue.rgb(t.dark)), a.accent == hue)
                .on_click(cx.listener(move |this, _, w, cx| this.change_appearance(w, cx, |a| a.accent = hue)))
        }));
        let tints = div().children(std::iter::once(None).chain(Hue::ALL.map(Some)).enumerate().map(|(i, tint)| {
            swatch(("tint", i), tint.map(|h| h.rgb(t.dark)), a.tint == tint)
                .on_click(cx.listener(move |this, _, w, cx| this.change_appearance(w, cx, |a| a.tint = tint)))
        }));
        let name = a.image.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned());
        let image = div()
            .child(button("bg-choose", tr("Choose image…"), false, &t).on_click(cx.listener(|this, _, w, cx| this.choose_background(w, cx))))
            .when_some(name, |d, name| {
                d.child(button("bg-remove", tr("Remove"), false, &t).on_click(cx.listener(|this, _, w, cx| this.change_appearance(w, cx, |a| a.image = None))))
                    .child(div().min_w_0().max_w(px(150.)).overflow_hidden().text_xs().text_color(t.text_faint).child(fit_text(SharedString::from(name))))
            });
        let strengths = div().children(
            [(tr("Subtle"), ImageStrength::Subtle), (tr("Medium"), ImageStrength::Medium), (tr("Strong"), ImageStrength::Strong)]
                .into_iter()
                .map(|(label, s)| {
                    button(label, label, a.strength == s, &t)
                        .on_click(cx.listener(move |this, _, w, cx| this.change_appearance(w, cx, |a| a.strength = s)))
                }),
        );

        Some(modal(
            &t,
            div()
                .id("appearance")
                .track_focus(&self.appearance_focus)
                .on_key_down(cx.listener(|this, ev: &KeyDownEvent, w, cx| {
                    if ev.keystroke.key == "escape" {
                        this.close_appearance(w, cx);
                    }
                    cx.stop_propagation();
                }))
                .w(px(600.))
                .p_5()
                .flex()
                .flex_col()
                .gap_3()
                .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).text_color(t.text).child(tr("Appearance")))
                .child(section(tr("Language"), languages))
                .child(section(tr("Theme"), themes))
                .child(section(tr("Accent colour"), accents))
                .child(section(tr("Background tint"), tints))
                .child(section(tr("Background image"), image))
                .when(a.image.is_some(), |d| d.child(section(tr("Image strength"), strengths)))
                .child(div().h(px(1.)).bg(t.divider))
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .child(button("look-reset", tr("Reset to default"), false, &t).on_click(cx.listener(|this, _, w, cx| this.change_appearance(w, cx, |a| *a = Appearance::default()))))
                        .child(button("look-done", tr("Done"), true, &t).on_click(cx.listener(|this, _, w, cx| this.close_appearance(w, cx)))),
                )
                .into_any_element(),
            cx,
        ))
    }
}
