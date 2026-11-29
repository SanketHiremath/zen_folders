//! Zen Folders — a fast, Windows-Explorer-style file manager for macOS.

mod actions;
mod assets;
mod chrome;
mod folder_view;
mod icons;
mod open_request;
mod overlays;
mod preview_pane;
mod selection;
mod state;
mod text_input;
mod theme;
mod updater;
mod workspace;

#[cfg(test)]
mod ui_tests;

use gpui::{
    point, px, size, App, AppContext, Application, Bounds, Menu, MenuItem, TitlebarOptions,
    WindowBounds, WindowOptions,
};

/// Globals and key bindings shared by the app and the UI tests.
pub fn init(cx: &mut App) {
    cx.set_global(icons::IconCache::default());
    actions::bind_keys(cx);
    text_input::bind_keys(cx);
}

fn main() {
    // Every "open in Zen" entry point (Open With, open -a, zen:// links, Services, argv) feeds
    // this channel; the window turns requests into tabs.
    let (open_tx, open_rx) = async_channel::unbounded::<Vec<String>>();
    let args: Vec<String> = std::env::args().skip(1).filter(|a| !a.starts_with("-psn")).collect();
    if !args.is_empty() {
        let _ = open_tx.send_blocking(args);
    }
    let app = Application::new().with_assets(assets::Assets);
    let tx = open_tx.clone();
    app.on_open_urls(move |urls| {
        let _ = tx.send_blocking(urls);
    });
    app.run(move |cx: &mut App| {
        init(cx);
        let tx = open_tx.clone();
        zen_mac::services::register(move |paths| {
            let _ = tx.send_blocking(paths.into_iter().map(|p| p.to_string_lossy().into_owned()).collect());
        });
        zen_mac::set_app_icon(include_bytes!("../assets/appicon/AppIcon-1024.png"));
        cx.on_action(|_: &actions::Quit, cx| cx.quit());
        cx.set_menus(vec![
            Menu {
                name: "Zen Folders".into(),
                items: vec![
                    MenuItem::action("About Zen Folders", actions::About),
                    MenuItem::action("Check for Updates…", actions::CheckForUpdates),
                    MenuItem::action("Automatically Check for Updates (On/Off)", actions::ToggleAutoUpdate),
                    MenuItem::separator(),
                    MenuItem::action("Quit Zen Folders", actions::Quit),
                ],
            },
            Menu {
                name: "File".into(),
                items: vec![
                    MenuItem::action("New Tab", actions::NewTab),
                    MenuItem::action("New Folder", actions::NewFolder),
                    MenuItem::separator(),
                    MenuItem::action("Close Tab", actions::CloseTab),
                    MenuItem::action("Properties", actions::Properties),
                ],
            },
            Menu {
                name: "Edit".into(),
                items: vec![
                    MenuItem::action("Undo", actions::Undo),
                    MenuItem::action("Redo", actions::Redo),
                    MenuItem::separator(),
                    MenuItem::action("Cut", actions::Cut),
                    MenuItem::action("Copy", actions::Copy),
                    MenuItem::action("Paste", actions::Paste),
                    MenuItem::action("Select All", actions::SelectAll),
                ],
            },
            Menu {
                name: "View".into(),
                items: vec![
                    MenuItem::action("Large Icons", actions::ViewIconsLarge),
                    MenuItem::action("List", actions::ViewList),
                    MenuItem::action("Details", actions::ViewDetails),
                    MenuItem::separator(),
                    MenuItem::action("Preview Pane", actions::TogglePreviewPane),
                    MenuItem::action("Details Pane", actions::ToggleDetailsPane),
                    MenuItem::action("Quick Look", actions::QuickLook),
                    MenuItem::separator(),
                    MenuItem::action("Show Hidden Items", actions::ToggleHidden),
                    MenuItem::action("Show File Extensions", actions::ToggleExtensions),
                ],
            },
            Menu {
                name: "Go".into(),
                items: vec![
                    MenuItem::action("Back", actions::GoBack),
                    MenuItem::action("Forward", actions::GoForward),
                    MenuItem::action("Up", actions::GoUp),
                    MenuItem::action("Go to Address…", actions::FocusAddress),
                ],
            },
        ]);

        let bounds = Bounds::centered(None, size(px(1180.), px(740.)), cx);
        let opened = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("Zen Folders".into()),
                    appears_transparent: true,
                    traffic_light_position: Some(point(px(14.), px(14.))),
                }),
                window_min_size: Some(size(px(720.), px(420.))),
                // The tab strip sits in the transparent titlebar. A movable window lets macOS turn
                // any drag there — including dragging a tab — into a window move, so the window is
                // marked unmovable and the strip's empty area moves it explicitly.
                is_movable: false,
                ..Default::default()
            },
            |window, cx| cx.new(|cx| workspace::Workspace::new(window, cx)),
        );
        match opened {
            Ok(handle) => {
                cx.spawn(async move |cx| {
                    while let Ok(inputs) = open_rx.recv().await {
                        let targets = open_request::group(&open_request::parse(&inputs));
                        let _ = handle.update(cx, |ws, window, cx| ws.open_targets(targets, window, cx));
                        let _ = cx.update(|cx| cx.activate(true));
                    }
                })
                .detach();
            }
            Err(_) => {
                eprintln!("zen: failed to open window");
                cx.quit();
            }
        }
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        cx.activate(true);
    });
}
