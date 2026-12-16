//! The macOS menu bar; rebuilt when the language changes.

use crate::actions;
use gpui::{App, Menu, MenuItem};
use zen_core::i18n::tr;

pub fn install(cx: &mut App) {
    cx.set_menus(vec![
        Menu {
            name: "Zen Folders".into(),
            items: vec![
                MenuItem::action(tr("About Zen Folders"), actions::About),
                MenuItem::action(tr("What's New…"), actions::WhatsNew),
                MenuItem::action(tr("Appearance…"), actions::ShowAppearance),
                MenuItem::action(tr("Check for Updates…"), actions::CheckForUpdates),
                MenuItem::action(tr("Automatically Check for Updates (On/Off)"), actions::ToggleAutoUpdate),
                MenuItem::separator(),
                MenuItem::action(tr("Quit Zen Folders"), actions::Quit),
            ],
        },
        Menu {
            name: tr("File").into(),
            items: vec![
                MenuItem::action(tr("New Tab"), actions::NewTab),
                MenuItem::action(tr("New Folder"), actions::NewFolder),
                MenuItem::separator(),
                MenuItem::action(tr("Close Tab"), actions::CloseTab),
                MenuItem::action(tr("Properties"), actions::Properties),
            ],
        },
        Menu {
            name: tr("Edit").into(),
            items: vec![
                MenuItem::action(tr("Undo"), actions::Undo),
                MenuItem::action(tr("Redo"), actions::Redo),
                MenuItem::separator(),
                MenuItem::action(tr("Cut"), actions::Cut),
                MenuItem::action(tr("Copy"), actions::Copy),
                MenuItem::action(tr("Paste"), actions::Paste),
                MenuItem::action(tr("Select All"), actions::SelectAll),
            ],
        },
        Menu {
            name: tr("View").into(),
            items: vec![
                MenuItem::action(tr("Large Icons"), actions::ViewIconsLarge),
                MenuItem::action(tr("List"), actions::ViewList),
                MenuItem::action(tr("Details"), actions::ViewDetails),
                MenuItem::separator(),
                MenuItem::action(tr("Preview Pane"), actions::TogglePreviewPane),
                MenuItem::action(tr("Details Pane"), actions::ToggleDetailsPane),
                MenuItem::action(tr("Quick Look"), actions::QuickLook),
                MenuItem::separator(),
                MenuItem::action(tr("Show Hidden Items"), actions::ToggleHidden),
                MenuItem::action(tr("Show File Extensions"), actions::ToggleExtensions),
            ],
        },
        Menu {
            name: tr("Go").into(),
            items: vec![
                MenuItem::action(tr("Back"), actions::GoBack),
                MenuItem::action(tr("Forward"), actions::GoForward),
                MenuItem::action(tr("Up"), actions::GoUp),
                MenuItem::action(tr("Go to Address…"), actions::FocusAddress),
            ],
        },
    ]);
}
