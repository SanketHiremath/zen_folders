//! Palettes: light, dark and dark gray, recoloured by the accent, tint and background image
//! chosen in Appearance.

use crate::appearance::{Appearance, Hue, ThemeChoice};
use gpui::{rgb, rgba, App, Global, Hsla, Rgba, WindowAppearance};

#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub dark: bool,
    /// Main content background. See-through when there is a background image.
    pub bg: Hsla,
    /// Always opaque: what the window is painted with behind everything.
    pub base: Hsla,
    /// Title/tab strip background.
    pub chrome: Hsla,
    /// Nav row + command bar background.
    pub toolbar: Hsla,
    /// Navigation pane background.
    pub sidebar: Hsla,
    pub border: Hsla,
    pub divider: Hsla,
    pub text: Hsla,
    pub text_muted: Hsla,
    pub text_faint: Hsla,
    pub accent: Hsla,
    pub accent_text: Hsla,
    pub selection: Hsla,
    pub selection_border: Hsla,
    pub selection_inactive: Hsla,
    pub hover: Hsla,
    pub input_bg: Hsla,
    pub input_border: Hsla,
    pub danger: Hsla,
    pub tab_active: Hsla,
    pub overlay: Hsla,
    pub popover: Hsla,
    pub capacity_track: Hsla,
    pub capacity_fill: Hsla,
    pub capacity_full: Hsla,
}

impl Global for Theme {}

impl Theme {
    /// The palette for the user's settings; `system` is what macOS is currently showing.
    pub fn build(a: &Appearance, system: WindowAppearance) -> Self {
        let system_dark = matches!(system, WindowAppearance::Dark | WindowAppearance::VibrantDark);
        let mut t = match a.theme {
            ThemeChoice::Light => Self::light(),
            ThemeChoice::Dark => Self::dark(),
            ThemeChoice::DarkGray => Self::dark_gray(),
            ThemeChoice::System if system_dark => Self::dark(),
            ThemeChoice::System => Self::light(),
        };
        if a.accent != Hue::default() {
            t.set_accent(a.accent);
        }
        if let Some(tint) = a.tint {
            t.tint(tint);
        }
        if a.image.is_some() {
            let alpha = 1. - a.strength.visibility();
            for c in [&mut t.bg, &mut t.chrome, &mut t.toolbar, &mut t.sidebar, &mut t.tab_active] {
                c.a = alpha;
            }
        }
        t
    }

    fn set_accent(&mut self, hue: Hue) {
        let accent: Hsla = rgb(hue.rgb(self.dark)).into();
        let bg = self.base;
        self.accent = accent;
        self.capacity_fill = accent;
        self.selection = mix(bg, accent, if self.dark { 0.30 } else { 0.18 });
        self.selection_border = mix(bg, accent, 0.5);
        // White text is hard to read on the bright dark-theme yellow.
        self.accent_text = if self.dark && hue == Hue::Yellow { rgb(0x1d1f24).into() } else { rgb(0xffffff).into() };
    }

    /// Washes the backgrounds with a little of `hue`; text stays as it was.
    fn tint(&mut self, hue: Hue) {
        let colour: Hsla = rgb(hue.rgb(self.dark)).into();
        let amount = if self.dark { 0.10 } else { 0.08 };
        for c in [
            &mut self.bg, &mut self.base, &mut self.chrome, &mut self.toolbar, &mut self.sidebar, &mut self.tab_active,
            &mut self.popover, &mut self.hover, &mut self.border, &mut self.divider,
        ] {
            *c = mix(*c, colour, amount);
        }
    }

    pub fn dark_gray() -> Self {
        Self {
            bg: rgb(0x2b2c2f).into(),
            base: rgb(0x2b2c2f).into(),
            chrome: rgb(0x202123).into(),
            toolbar: rgb(0x323337).into(),
            sidebar: rgb(0x2f3034).into(),
            tab_active: rgb(0x323337).into(),
            popover: rgb(0x38393e).into(),
            input_bg: rgb(0x383a3f).into(),
            input_border: rgb(0x494b52).into(),
            border: rgb(0x43454b).into(),
            divider: rgb(0x393b40).into(),
            hover: rgb(0x3a3c42).into(),
            selection_inactive: rgb(0x3d3f45).into(),
            capacity_track: rgb(0x46484f).into(),
            ..Self::dark()
        }
    }

    pub fn light() -> Self {
        Self {
            dark: false,
            bg: rgb(0xffffff).into(),
            base: rgb(0xffffff).into(),
            chrome: rgb(0xe9ebf0).into(),
            toolbar: rgb(0xf7f8fa).into(),
            sidebar: rgb(0xf3f4f7).into(),
            border: rgb(0xdcdfe5).into(),
            divider: rgb(0xeceef2).into(),
            text: rgb(0x1d1f24).into(),
            text_muted: rgb(0x60656f).into(),
            text_faint: rgb(0x9aa0aa).into(),
            accent: rgb(0x2f6fed).into(),
            accent_text: rgb(0xffffff).into(),
            selection: rgb(0xdbe7ff).into(),
            selection_border: rgb(0x99b9f5).into(),
            selection_inactive: rgb(0xe8ebf0).into(),
            hover: rgb(0xeef2f8).into(),
            input_bg: rgb(0xffffff).into(),
            input_border: rgb(0xd5d9e0).into(),
            danger: rgb(0xd93a3a).into(),
            tab_active: rgb(0xf7f8fa).into(),
            overlay: rgba(0x0000002e).into(),
            popover: rgb(0xfbfbfc).into(),
            capacity_track: rgb(0xe1e4ea).into(),
            capacity_fill: rgb(0x2f6fed).into(),
            capacity_full: rgb(0xd93a3a).into(),
        }
    }

    pub fn dark() -> Self {
        Self {
            dark: true,
            bg: rgb(0x1b1c1f).into(),
            base: rgb(0x1b1c1f).into(),
            chrome: rgb(0x141517).into(),
            toolbar: rgb(0x222327).into(),
            sidebar: rgb(0x1f2023).into(),
            border: rgb(0x33353a).into(),
            divider: rgb(0x2a2b2f).into(),
            text: rgb(0xe8e9ec).into(),
            text_muted: rgb(0xa2a6ae).into(),
            text_faint: rgb(0x6e727a).into(),
            accent: rgb(0x4d8bff).into(),
            accent_text: rgb(0xffffff).into(),
            selection: rgb(0x26395e).into(),
            selection_border: rgb(0x3d5c96).into(),
            selection_inactive: rgb(0x2c2e33).into(),
            hover: rgb(0x2a2c31).into(),
            input_bg: rgb(0x2a2b30).into(),
            input_border: rgb(0x3a3c42).into(),
            danger: rgb(0xff5c5c).into(),
            tab_active: rgb(0x222327).into(),
            overlay: rgba(0x00000066).into(),
            popover: rgb(0x2a2b30).into(),
            capacity_track: rgb(0x34363c).into(),
            capacity_fill: rgb(0x4d8bff).into(),
            capacity_full: rgb(0xff5c5c).into(),
        }
    }
}

/// `b` blended over `a` by `amount`, opaque.
fn mix(a: Hsla, b: Hsla, amount: f32) -> Hsla {
    let (a, b): (Rgba, Rgba) = (a.into(), b.into());
    let f = |x: f32, y: f32| x + (y - x) * amount;
    Rgba { r: f(a.r, b.r), g: f(a.g, b.g), b: f(a.b, b.b), a: 1. }.into()
}

pub fn theme(cx: &App) -> Theme {
    *cx.global::<Theme>()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::appearance::{Appearance, Hue, ImageStrength, ThemeChoice};

    fn built(a: &Appearance) -> Theme {
        Theme::build(a, WindowAppearance::Light)
    }

    #[test]
    fn theme_choice_overrides_the_system() {
        assert!(!built(&Appearance::default()).dark);
        assert!(Theme::build(&Appearance::default(), WindowAppearance::Dark).dark);
        let dark = Appearance { theme: ThemeChoice::Dark, ..Default::default() };
        assert!(built(&dark).dark);
        let gray = Appearance { theme: ThemeChoice::DarkGray, ..Default::default() };
        assert!(built(&gray).dark && built(&gray).bg != built(&dark).bg);
    }

    #[test]
    fn accent_and_tint_recolour_without_touching_text() {
        let plain = built(&Appearance::default());
        assert_eq!(plain.accent, Theme::light().accent, "defaults keep the original look");
        assert_eq!(plain.bg, Theme::light().bg);
        let pink = built(&Appearance { accent: Hue::Pink, ..Default::default() });
        assert!(pink.accent != plain.accent && pink.selection != plain.selection && pink.bg == plain.bg);
        let tinted = built(&Appearance { tint: Some(Hue::Green), ..Default::default() });
        assert!(tinted.bg != plain.bg && tinted.sidebar != plain.sidebar && tinted.text == plain.text);
    }

    #[test]
    fn a_background_image_makes_panels_see_through_but_not_menus() {
        let a = Appearance { image: Some("/p.png".into()), strength: ImageStrength::Strong, ..Default::default() };
        let t = built(&a);
        assert!(t.bg.a < 1. && t.sidebar.a < 1. && t.toolbar.a < 1. && t.chrome.a < 1.);
        assert_eq!((t.base.a, t.popover.a, t.input_bg.a), (1., 1., 1.));
    }
}
