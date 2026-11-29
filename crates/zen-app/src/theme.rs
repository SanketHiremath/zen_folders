//! Light/dark palettes, swapped when the macOS appearance changes.

use gpui::{rgb, rgba, App, Global, Hsla, WindowAppearance};

#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub dark: bool,
    /// Main content background.
    pub bg: Hsla,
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
    pub fn for_appearance(a: WindowAppearance) -> Self {
        match a {
            WindowAppearance::Dark | WindowAppearance::VibrantDark => Self::dark(),
            WindowAppearance::Light | WindowAppearance::VibrantLight => Self::light(),
        }
    }

    pub fn light() -> Self {
        Self {
            dark: false,
            bg: rgb(0xffffff).into(),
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

pub fn theme(cx: &App) -> Theme {
    *cx.global::<Theme>()
}
