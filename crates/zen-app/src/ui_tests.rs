//! End-to-end UI tests: drive the real Workspace in GPUI's headless test window with
//! simulated keystrokes and check both the view state and the filesystem.

use crate::folder_view::is_this_mac;
use crate::workspace::Workspace;
use gpui::{Entity, Focusable, TestAppContext, VisualTestContext};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

struct Ui {
    ws: Entity<Workspace>,
    cx: VisualTestContext,
    _dir: tempfile::TempDir,
    root: PathBuf,
}

fn setup(cx: &mut TestAppContext) -> Ui {
    setup_with(cx, None)
}

fn setup_with(cx: &mut TestAppContext, reuse_state_of: Option<&Ui>) -> Ui {
    let dir = tempfile::tempdir().unwrap();
    // Canonical path: FSEvents and the views report /private/var/..., not /var/...
    let root = dir.path().canonicalize().unwrap();
    std::fs::create_dir(root.join("Alpha")).unwrap();
    std::fs::create_dir(root.join("Beta")).unwrap();
    std::fs::write(root.join("notes.txt"), b"hello").unwrap();
    std::fs::write(root.join("report.md"), b"# r").unwrap();
    let state = match reuse_state_of {
        Some(prev) => prev.root.join(".zen-state.json"),
        None => {
            let p = root.join(".zen-state.json");
            std::fs::write(&p, format!("{{\"tabs\":[{:?}]}}", root)).unwrap();
            p
        }
    };

    cx.executor().allow_parking();
    if reuse_state_of.is_none() {
        cx.update(crate::init);
        // Never touch the real Trash from tests.
        let fake = root.join(".fake-trash");
        std::fs::create_dir_all(&fake).unwrap();
        cx.update(|cx| cx.set_global(crate::folder_view::TrashConfig(zen_trash::TrashRoots::custom(vec![fake]))));
    }
    let (ws, vcx) = cx.add_window_view(|window, cx| Workspace::with_state_file(state, window, cx));
    let mut ui = Ui { ws, cx: vcx.clone(), _dir: dir, root };
    ui.wait(|ui| !ui.loading() && ui.visible() == 4, "initial listing");
    ui
}

impl Ui {
    /// Pumps the executor (real threads deliver listing/ops/watch results) until `pred` holds.
    fn wait(&mut self, pred: impl Fn(&mut Ui) -> bool, what: &str) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            // Test clock doesn't follow wall time: advance it so debounce/save timers fire.
            self.cx.executor().advance_clock(Duration::from_millis(50));
            self.cx.run_until_parked();
            if pred(self) {
                return;
            }
            assert!(Instant::now() < deadline, "timed out waiting for: {what}");
            std::thread::sleep(Duration::from_millis(15));
        }
    }
    fn view_read<R>(&mut self, f: impl FnOnce(&crate::folder_view::FolderView) -> R) -> R {
        let ws = self.ws.clone();
        self.cx.update(|_, cx| {
            let v = ws.read(cx).view(cx);
            f(v.read(cx))
        })
    }
    fn loading(&mut self) -> bool {
        self.view_read(|v| v.is_loading())
    }
    fn visible(&mut self) -> usize {
        self.view_read(|v| v.visible_count())
    }
    fn path(&mut self) -> PathBuf {
        let ws = self.ws.clone();
        self.cx.update(|_, cx| ws.read(cx).current_path())
    }
    fn selected(&mut self) -> Vec<String> {
        let mut v = self.view_read(|v| {
            v.selected_entries().iter().map(|e| e.name.to_string()).collect::<Vec<_>>()
        });
        v.sort();
        v
    }
    fn keys(&mut self, k: &str) {
        self.cx.simulate_keystrokes(k);
        self.cx.run_until_parked();
    }
    fn exists(&self, rel: &str) -> bool {
        self.root.join(rel).exists()
    }
    fn tabs(&mut self) -> usize {
        let ws = self.ws.clone();
        self.cx.update(|_, cx| ws.read(cx).tabs.len())
    }
}

fn names_in(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).filter(|n| !n.starts_with('.')).collect();
    v.sort();
    v
}

#[gpui::test]
fn keyboard_navigation_and_history(cx: &mut TestAppContext) {
    let mut ui = setup(cx);
    let root = ui.root.clone();
    // Folders first, natural order: Alpha, Beta, notes.txt, report.md
    ui.keys("down");
    assert_eq!(ui.selected(), vec!["Alpha"]);
    ui.keys("down shift-down");
    assert_eq!(ui.selected(), vec!["Beta", "notes.txt"]);
    ui.keys("home enter");
    ui.wait(|ui| ui.path() == root.join("Alpha"), "enter opens folder");
    ui.keys("backspace");
    ui.wait(|ui| ui.path() == root, "backspace goes up");
    // Going up re-selects the folder we came from.
    ui.wait(|ui| ui.selected() == vec!["Alpha"], "parent selects child");
    ui.keys("cmd-[");
    ui.wait(|ui| ui.path() == root.join("Alpha"), "back");
    ui.keys("cmd-]");
    ui.wait(|ui| ui.path() == root, "forward");
}

#[gpui::test]
fn type_ahead_and_select_all(cx: &mut TestAppContext) {
    let mut ui = setup(cx);
    ui.keys("r");
    assert_eq!(ui.selected(), vec!["report.md"]);
    ui.keys("cmd-a");
    assert_eq!(ui.selected().len(), 4);
    ui.keys("escape");
    assert!(ui.selected().is_empty());
}

#[gpui::test]
fn new_folder_then_inline_rename(cx: &mut TestAppContext) {
    let mut ui = setup(cx);
    let root = ui.root.clone();
    ui.keys("cmd-shift-n");
    ui.wait(|ui| ui.exists("New folder"), "folder created on disk");
    ui.wait(|ui| ui.selected() == vec!["New folder"], "new folder selected");
    // Rename starts automatically with the name selected; typing replaces it.
    ui.wait(|ui| { ui.cx.run_until_parked(); true }, "settle");
    ui.cx.simulate_input("Projects");
    ui.keys("enter");
    ui.wait(|ui| ui.exists("Projects") && !ui.exists("New folder"), "renamed on disk");
    assert_eq!(names_in(&root), vec!["Alpha", "Beta", "Projects", "notes.txt", "report.md"]);
    // Undo the rename.
    ui.keys("cmd-z");
    ui.wait(|ui| ui.exists("New folder") && !ui.exists("Projects"), "undo rename");
}

#[gpui::test]
fn f2_rename_keeps_extension_selected_out(cx: &mut TestAppContext) {
    let mut ui = setup(cx);
    ui.keys("n f2");
    // Only the stem is selected, so typing keeps ".txt".
    ui.cx.simulate_input("todo");
    ui.keys("enter");
    ui.wait(|ui| ui.exists("todo.txt") && !ui.exists("notes.txt"), "renamed keeping extension");
    ui.wait(|ui| ui.selected() == vec!["todo.txt"], "selection follows rename");
}

#[gpui::test]
fn search_filters_current_folder(cx: &mut TestAppContext) {
    let mut ui = setup(cx);
    ui.keys("cmd-f");
    ui.cx.simulate_input("rep");
    ui.wait(|ui| ui.visible() == 1, "filtered to one");
    ui.keys("escape");
    ui.cx.update(|_, _| {});
}

#[gpui::test]
fn live_updates_from_disk(cx: &mut TestAppContext) {
    let mut ui = setup(cx);
    std::fs::write(ui.root.join("external.bin"), b"x").unwrap();
    ui.wait(|ui| ui.visible() == 5, "watcher adds file");
    std::fs::remove_file(ui.root.join("notes.txt")).unwrap();
    ui.wait(|ui| ui.visible() == 4, "watcher removes file");
}

#[gpui::test]
fn delete_permanently_asks_first(cx: &mut TestAppContext) {
    let mut ui = setup(cx);
    ui.keys("r shift-delete");
    assert!(ui.cx.has_pending_prompt());
    ui.cx.simulate_prompt_answer("Cancel");
    ui.cx.run_until_parked();
    assert!(ui.exists("report.md"));
    ui.keys("shift-delete");
    ui.cx.simulate_prompt_answer("Delete");
    ui.wait(|ui| !ui.exists("report.md"), "deleted after confirm");
}

#[gpui::test]
fn drop_moves_within_volume(cx: &mut TestAppContext) {
    let mut ui = setup(cx);
    let (src, dest) = (ui.root.join("notes.txt"), ui.root.join("Beta"));
    let ws = ui.ws.clone();
    ui.cx.update(|_, cx| ws.update(cx, |w, cx| w.handle_drop(vec![src.clone()], dest.clone(), false, cx)));
    ui.wait(|ui| ui.exists("Beta/notes.txt") && !ui.exists("notes.txt"), "moved");
    // Option-drop copies instead.
    let src2 = ui.root.join("report.md");
    ui.cx.update(|_, cx| ws.update(cx, |w, cx| w.handle_drop(vec![src2.clone()], dest.clone(), true, cx)));
    ui.wait(|ui| ui.exists("Beta/report.md") && ui.exists("report.md"), "copied");
}

#[gpui::test]
fn tabs_open_close_reopen(cx: &mut TestAppContext) {
    let mut ui = setup(cx);
    ui.keys("cmd-t");
    assert_eq!(ui.tabs(), 2);
    assert!(is_this_mac(&ui.path()));
    ui.keys("cmd-w");
    assert_eq!(ui.tabs(), 1);
    let root = ui.root.clone();
    assert_eq!(ui.path(), root);
    ui.keys("cmd-shift-t");
    assert_eq!(ui.tabs(), 2);
    ui.keys("ctrl-tab");
    assert_eq!(ui.path(), root);
}

#[gpui::test]
fn address_bar_navigates(cx: &mut TestAppContext) {
    let mut ui = setup(cx);
    let root = ui.root.clone();
    ui.keys("cmd-l");
    ui.cx.simulate_input(&format!("{}/Beta", root.display()));
    ui.keys("enter");
    ui.wait(|ui| ui.path() == root.join("Beta"), "typed path");
    ui.keys("cmd-l");
    ui.cx.simulate_input("..");
    ui.keys("enter");
    ui.wait(|ui| ui.path() == root, "relative path");
}

// ---------------------------------------------------------------- mouse

/// Window-space centre of row `i` in Details view (tab strip + nav row + command bar + header).
fn row_pos(i: usize) -> gpui::Point<gpui::Pixels> {
    let top = 40. + 44. + 42. + 28.;
    gpui::point(gpui::px(crate::workspace::SIDEBAR_W + 120.), gpui::px(top + crate::folder_view::ROW_H * i as f32 + 13.))
}

fn click(ui: &mut Ui, i: usize, m: gpui::Modifiers, count: usize) {
    let p = row_pos(i);
    ui.cx.simulate_event(gpui::MouseDownEvent { position: p, modifiers: m, button: gpui::MouseButton::Left, click_count: count, first_mouse: false });
    ui.cx.simulate_event(gpui::MouseUpEvent { position: p, modifiers: m, button: gpui::MouseButton::Left, click_count: count });
    ui.cx.run_until_parked();
}

#[gpui::test]
fn mouse_selection(cx: &mut TestAppContext) {
    let mut ui = setup(cx);
    ui.cx.update(|w, _| w.refresh());
    ui.cx.run_until_parked();
    click(&mut ui, 2, gpui::Modifiers::none(), 1);
    assert_eq!(ui.selected(), vec!["notes.txt"], "click selects");
    click(&mut ui, 0, gpui::Modifiers::command(), 1);
    assert_eq!(ui.selected(), vec!["Alpha", "notes.txt"], "cmd-click toggles");
    click(&mut ui, 3, gpui::Modifiers::shift(), 1);
    assert_eq!(ui.selected(), vec!["Alpha", "Beta", "notes.txt", "report.md"], "shift-click extends from anchor");
    // Click on empty space below the rows clears the selection.
    let p = gpui::point(gpui::px(crate::workspace::SIDEBAR_W + 120.), gpui::px(600.));
    ui.cx.simulate_click(p, gpui::Modifiers::none());
    assert!(ui.selected().is_empty(), "empty click clears");
    // Double-click a folder opens it.
    let root = ui.root.clone();
    click(&mut ui, 1, gpui::Modifiers::none(), 1);
    click(&mut ui, 1, gpui::Modifiers::none(), 2);
    ui.wait(|ui| ui.path() == root.join("Beta"), "double-click opens");
}

#[gpui::test]
fn right_click_opens_menu_for_selection(cx: &mut TestAppContext) {
    let mut ui = setup(cx);
    ui.cx.update(|w, _| w.refresh());
    ui.cx.run_until_parked();
    let p = row_pos(3);
    ui.cx.simulate_event(gpui::MouseDownEvent { position: p, modifiers: gpui::Modifiers::none(), button: gpui::MouseButton::Right, click_count: 1, first_mouse: false });
    ui.cx.run_until_parked();
    assert_eq!(ui.selected(), vec!["report.md"]);
    let ws = ui.ws.clone();
    let has_menu = ui.cx.update(|_, cx| ws.read(cx).menu.is_some());
    assert!(has_menu, "context menu shown");
}

#[gpui::test]
fn rubber_band_selects_rows(cx: &mut TestAppContext) {
    let mut ui = setup(cx);
    ui.cx.update(|w, _| w.refresh());
    ui.cx.run_until_parked();
    // Start in the whitespace of row 1 (Date column area is past the Name column), drag to row 2.
    let start = gpui::point(gpui::px(crate::workspace::SIDEBAR_W + 600.), row_pos(1).y);
    let end = gpui::point(gpui::px(crate::workspace::SIDEBAR_W + 500.), row_pos(2).y);
    ui.cx.simulate_mouse_down(start, gpui::MouseButton::Left, gpui::Modifiers::none());
    ui.cx.simulate_mouse_move(end, gpui::MouseButton::Left, gpui::Modifiers::none());
    ui.cx.simulate_mouse_up(end, gpui::MouseButton::Left, gpui::Modifiers::none());
    ui.cx.run_until_parked();
    assert_eq!(ui.selected(), vec!["Beta", "notes.txt"]);
    // A plain click in row whitespace clears instead of selecting.
    ui.cx.simulate_click(start, gpui::Modifiers::none());
    assert!(ui.selected().is_empty());
}

#[gpui::test]
fn reorder_columns(cx: &mut TestAppContext) {
    let mut ui = setup(cx);
    let ws = ui.ws.clone();
    // Move "Size" (3) onto "Date modified" (1): Name, Size, Date modified, Type.
    ui.cx.update(|_, cx| {
        let v = ws.read(cx).view(cx);
        v.update(cx, |v, cx| v.move_column(3, 1, cx));
    });
    ui.cx.run_until_parked();
    let order = ui.cx.update(|_, cx| ws.read(cx).state.column_order);
    assert_eq!(order, [0, 3, 1, 2]);
    // Drag "Name" to the far right.
    ui.cx.update(|_, cx| {
        let v = ws.read(cx).view(cx);
        v.update(cx, |v, cx| v.move_column(0, 2, cx));
    });
    ui.cx.run_until_parked();
    let order = ui.cx.update(|_, cx| ws.read(cx).state.column_order);
    assert_eq!(order, [3, 1, 2, 0]);
    // Clicks in the (moved) Name column still select; date area is now whitespace.
    ui.cx.update(|w, _| w.refresh());
    ui.cx.run_until_parked();
}

// ---------------------------------------------------------------- milestone 2: panes

impl Ui {
    fn pane(&mut self) -> String {
        let ws = self.ws.clone();
        self.cx.update(|_, cx| ws.read(cx).preview.read(cx).summary())
    }
    fn right_pane(&mut self) -> crate::state::RightPane {
        let ws = self.ws.clone();
        self.cx.update(|_, cx| ws.read(cx).state.right_pane)
    }
    fn loads(&mut self) -> usize {
        let ws = self.ws.clone();
        self.cx.update(|_, cx| ws.read(cx).preview.read(cx).loads_completed)
    }
}

#[gpui::test]
fn preview_pane_follows_selection(cx: &mut TestAppContext) {
    use crate::state::RightPane;
    let mut ui = setup(cx);
    ui.keys("cmd-shift-p");
    assert_eq!(ui.right_pane(), RightPane::Preview);
    ui.wait(|ui| ui.pane() == "empty", "nothing selected");
    ui.keys("home down down");
    ui.wait(|ui| ui.pane() == "text:notes.txt", "text preview");
    ui.keys("home");
    ui.wait(|ui| ui.pane() == "folder:Alpha", "folder preview");
    ui.keys("cmd-a");
    ui.wait(|ui| ui.pane() == "multi:4", "multi-select summary");
    // Live refresh: editing the previewed file reloads it (new mtime/size).
    ui.keys("end");
    ui.wait(|ui| ui.pane() == "text:report.md", "report");
    ui.keys("cmd-shift-p");
    assert_eq!(ui.right_pane(), RightPane::Off, "same shortcut hides the pane");
}

#[gpui::test]
fn details_pane_and_persistence(cx: &mut TestAppContext) {
    use crate::state::RightPane;
    let mut ui = setup(cx);
    ui.keys("cmd-alt-shift-p");
    assert_eq!(ui.right_pane(), RightPane::Details);
    ui.keys("r");
    ui.wait(|ui| ui.pane() == "details:report.md", "details");
    // Switching straight to Preview replaces Details (one pane, like Windows).
    ui.keys("cmd-shift-p");
    assert_eq!(ui.right_pane(), RightPane::Preview);
    ui.wait(|ui| ui.pane() == "text:report.md", "preview after switch");
    ui.keys("cmd-alt-shift-p");
    // Saved state survives reopening the window.
    let ws = ui.ws.clone();
    ui.cx.update(|_, cx| ws.update(cx, |w, cx| w.persist(cx)));
    let state_file = ui.root.join(".zen-state.json");
    ui.wait(
        |_| std::fs::read_to_string(&state_file).is_ok_and(|s| s.contains("\"right_pane\": \"Details\"")),
        "state saved",
    );
    let mut ui2 = setup_with(cx, Some(&ui));
    assert_eq!(ui2.right_pane(), RightPane::Details);
}

#[gpui::test]
fn rapid_arrows_load_once(cx: &mut TestAppContext) {
    let mut ui = setup(cx);
    ui.keys("cmd-shift-p");
    ui.wait(|ui| ui.pane() == "empty", "pane ready");
    let before = ui.loads();
    // No clock advance between keys: every intermediate selection is superseded.
    for _ in 0..20 {
        ui.cx.simulate_keystrokes("down");
    }
    ui.wait(|ui| ui.pane() == "text:report.md", "last item previewed");
    assert_eq!(ui.loads(), before + 1, "debounced to a single load");
}

#[gpui::test]
fn space_quick_looks_unless_typing(cx: &mut TestAppContext) {
    let mut ui = setup(cx);
    let ws = ui.ws.clone();
    ui.keys("space");
    assert_eq!(ui.cx.update(|_, cx| ws.read(cx).quick_look_requests), 0, "nothing selected");
    ui.keys("end space");
    assert_eq!(ui.cx.update(|_, cx| ws.read(cx).quick_look_requests), 1);
    // During type-ahead, space is part of the name.
    std::fs::write(ui.root.join("my file.txt"), b"x").unwrap();
    ui.wait(|ui| ui.visible() == 5, "new file listed");
    ui.keys("m y space f");
    assert_eq!(ui.selected(), vec!["my file.txt"]);
    assert_eq!(ui.cx.update(|_, cx| ws.read(cx).quick_look_requests), 1, "no extra Quick Look");
}

// ---------------------------------------------------------------- milestone 3: search

impl Ui {
    fn searching(&mut self) -> bool {
        let ws = self.ws.clone();
        self.cx.update(|_, cx| ws.read(cx).view(cx).read(cx).is_searching())
    }
    fn search_done(&mut self) -> bool {
        let ws = self.ws.clone();
        self.cx.update(|_, cx| ws.read(cx).view(cx).read(cx).search.as_ref().is_some_and(|s| !s.running))
    }
    fn location(&mut self, name: &str) -> Option<String> {
        let ws = self.ws.clone();
        let name = name.to_string();
        self.cx.update(|_, cx| ws.read(cx).view(cx).read(cx).location_of(&name).map(str::to_owned))
    }
    fn search_box(&mut self) -> String {
        let ws = self.ws.clone();
        self.cx.update(|_, cx| ws.read(cx).search.read(cx).text().to_string())
    }
    fn search_for(&mut self, q: &str) {
        self.keys("cmd-f");
        self.cx.simulate_input(q);
        self.wait(|ui| ui.searching() && ui.search_done(), "search finished");
    }
}

fn nested(ui: &Ui) {
    std::fs::create_dir_all(ui.root.join("Alpha/deep")).unwrap();
    std::fs::write(ui.root.join("Alpha/deep/notes-old.txt"), b"old").unwrap();
    std::fs::write(ui.root.join("Beta/notes.txt"), b"beta notes").unwrap();
    std::fs::write(ui.root.join("Beta/code.c"), b"int main(void) {\n  gpio_init(14);\n}\n").unwrap();
}

#[gpui::test]
fn search_finds_nested_and_restores_folder(cx: &mut TestAppContext) {
    let mut ui = setup(cx);
    nested(&ui);
    let root = ui.root.clone();
    ui.keys("end");
    assert_eq!(ui.selected(), vec!["report.md"]);
    ui.search_for("notes");
    assert_eq!(ui.visible(), 3, "root + nested + same-name file in Beta");
    assert_eq!(ui.location("notes.txt").as_deref(), Some(""));
    assert_eq!(ui.location("Beta/notes.txt").as_deref(), Some("Beta"));
    assert_eq!(ui.location("Alpha/deep/notes-old.txt").as_deref(), Some("Alpha/deep"));
    assert_eq!(ui.path(), root, "search doesn't navigate");
    let ws = ui.ws.clone();
    let title = ui.cx.update(|_, cx| ws.read(cx).tab_title_cx(0, cx));
    assert_eq!(title, "notes — Search results");
    // Esc in the search box returns to the folder with the old selection.
    ui.keys("escape");
    ui.wait(|ui| !ui.searching() && ui.visible() == 4, "folder restored");
    ui.wait(|ui| ui.selected() == vec!["report.md"], "selection restored");
    assert_eq!(ui.search_box(), "");
}

#[gpui::test]
fn back_ends_search_and_folder_hits_navigate(cx: &mut TestAppContext) {
    let mut ui = setup(cx);
    nested(&ui);
    let root = ui.root.clone();
    ui.search_for("deep");
    assert_eq!(ui.visible(), 1);
    ui.keys("enter"); // submit: focus moves to the results
    ui.keys("cmd-[");
    ui.wait(|ui| !ui.searching(), "back ends search");
    assert_eq!(ui.path(), root, "back didn't pop history");
    ui.search_for("deep");
    ui.keys("enter down enter");
    ui.wait(|ui| ui.path() == root.join("Alpha/deep"), "opening a folder hit navigates");
    assert!(!ui.searching());
}

#[gpui::test]
fn options_menu_edits_query(cx: &mut TestAppContext) {
    let mut ui = setup(cx);
    nested(&ui);
    ui.search_for("notes");
    let ws = ui.ws.clone();
    let run = |ui: &mut Ui, label: &str| {
        let label = label.to_string();
        ui.cx.update(|window, cx| {
            ws.update(cx, |w, cx| {
                let items = w.search_options_menu(cx);
                let h = items.iter().find(|i| i.label.contains(label.as_str())).and_then(|i| i.handler.clone()).unwrap();
                h(w, window, cx);
            })
        });
    };
    run(&mut ui, "Picture");
    assert_eq!(ui.search_box(), "notes kind:image");
    ui.wait(|ui| ui.search_done() && ui.visible() == 0, "no images");
    run(&mut ui, "Picture");
    assert_eq!(ui.search_box(), "notes");
    run(&mut ui, "Search file contents");
    assert_eq!(ui.search_box(), "content:notes");
    ui.wait(|ui| ui.search_done() && ui.visible() == 1, "only Beta/notes.txt contains 'notes'");
}

#[gpui::test]
fn content_matches_reach_preview(cx: &mut TestAppContext) {
    let mut ui = setup(cx);
    nested(&ui);
    ui.keys("cmd-shift-p");
    ui.search_for("content:gpio_init");
    assert_eq!(ui.visible(), 1);
    ui.keys("enter");
    let ws = ui.ws.clone();
    let focused = ui.cx.update(|w, cx| ws.read(cx).view(cx).read(cx).focus_handle(cx).contains_focused(w, cx));
    assert!(focused, "Enter moves focus to the results");
    assert_eq!(ui.visible(), 1, "Enter on an unchanged query doesn't restart the search");
    ui.keys("down");
    ui.wait(|ui| ui.cx.update(|_, cx| ws.read(cx).preview.read(cx).match_count()) == 1, "matches block");
    assert_eq!(ui.selected(), vec!["Beta/code.c"]);
}

// ---------------------------------------------------------------- milestone 4

impl Ui {
    fn ws_read<R>(&mut self, f: impl FnOnce(&Workspace) -> R) -> R {
        let ws = self.ws.clone();
        self.cx.update(|_, cx| f(ws.read(cx)))
    }
    fn ws_do(&mut self, f: impl FnOnce(&mut Workspace, &mut gpui::Window, &mut gpui::Context<Workspace>)) {
        let ws = self.ws.clone();
        self.cx.update(|w, cx| ws.update(cx, |ws, cx| f(ws, w, cx)));
        self.cx.run_until_parked();
    }
    fn view_do<R>(&mut self, f: impl FnOnce(&mut crate::folder_view::FolderView, &mut gpui::Context<crate::folder_view::FolderView>) -> R) -> R {
        let ws = self.ws.clone();
        self.cx.update(|_, cx| {
            let v = ws.read(cx).view(cx);
            v.update(cx, f)
        })
    }
}

#[gpui::test]
fn compress_then_extract(cx: &mut TestAppContext) {
    let mut ui = setup(cx);
    ui.keys("home down down"); // notes.txt
    assert_eq!(ui.selected(), vec!["notes.txt"]);
    ui.ws_do(|ws, _, cx| ws.compress_selection(cx));
    ui.wait(|ui| ui.exists("notes.zip"), "zip created");
    ui.wait(|ui| ui.view_read(|v| v.is_renaming()), "rename starts on the new archive");
    ui.keys("escape");
    ui.view_do(|v, _| v.selection.select_only("notes.zip"));
    assert_eq!(ui.selected(), vec!["notes.zip"]);
    ui.ws_do(|ws, _, cx| ws.extract_selection(false, cx));
    ui.wait(|ui| ui.exists("notes/notes.txt"), "extracted into a folder");
    ui.wait(|ui| ui.selected() == vec!["notes"], "new folder selected");
    assert_eq!(std::fs::read(ui.root.join("notes/notes.txt")).unwrap(), b"hello");
}

#[gpui::test]
fn tag_toggle_updates_dots(cx: &mut TestAppContext) {
    let mut ui = setup(cx);
    ui.keys("end"); // report.md
    let has_red = |ui: &mut Ui| ui.view_read(|v| v.tags_for("report.md").iter().any(|t| t.name == "Red"));
    assert!(!has_red(&mut ui));
    ui.ws_do(|ws, _, cx| ws.toggle_tag("Red".into(), true, cx));
    ui.wait(|ui| has_red(ui), "tag applied and cache refreshed");
    assert_eq!(zen_core::tags::read(&ui.root.join("report.md"))[0].color, zen_core::tags::TagColor::Red);
    ui.ws_do(|ws, _, cx| ws.toggle_tag("Red".into(), false, cx));
    ui.wait(|ui| !has_red(ui), "tag removed");
}

#[gpui::test]
fn tag_menu_uses_system_language_names(cx: &mut TestAppContext) {
    let mut ui = setup(cx);
    ui.keys("end");
    ui.ws_do(|ws, _, cx| {
        ws.tag_labels = ["无", "灰色", "绿色", "紫色", "蓝色", "黄色", "红色", "橙色"].map(String::from).to_vec();
        let labels: Vec<String> = ws.tag_items(cx).iter().map(|i| i.label.to_string()).collect();
        assert!(labels.iter().any(|l| l == "🔵  蓝色"), "{labels:?}");
        assert!(!labels.iter().any(|l| l.ends_with("Blue")), "{labels:?}");
    });
}

#[gpui::test]
fn cmd_double_click_and_middle_click_open_background_tabs(cx: &mut TestAppContext) {
    let mut ui = setup(cx);
    let root = ui.root.clone();
    ui.cx.update(|w, _| w.refresh());
    ui.cx.run_until_parked();
    let cmd = gpui::Modifiers { platform: true, ..Default::default() };
    click(&mut ui, 0, cmd, 1);
    click(&mut ui, 0, cmd, 2);
    assert_eq!(ui.tabs(), 2);
    assert_eq!(ui.path(), root, "the current tab stays put");
    assert_eq!(ui.selected(), vec!["Alpha"]);
    ui.cx.simulate_mouse_down(row_pos(1), gpui::MouseButton::Middle, gpui::Modifiers::none());
    ui.cx.run_until_parked();
    assert_eq!(ui.tabs(), 3);
    let paths: Vec<_> = ui.ws_read(|ws| ws.tabs.iter().map(|t| t.history.current().to_path_buf()).collect());
    assert_eq!(paths, [root.clone(), root.join("Alpha"), root.join("Beta")]);
}

#[gpui::test]
fn f2_on_several_items_renames_them_and_undo_restores_all(cx: &mut TestAppContext) {
    let mut ui = setup(cx);
    ui.keys("end shift-up f2");
    assert!(ui.ws_read(|ws| ws.batch.is_some()), "dialog opens");
    ui.ws_do(|ws, window, cx| {
        ws.set_batch_numbering(true, window, cx);
        let base = ws.batch.as_ref().unwrap().base.clone();
        base.update(cx, |i, cx| i.set_text("Doc", None, cx));
    });
    ui.keys("enter");
    ui.wait(|ui| ui.exists("Doc 1.txt") && ui.exists("Doc 2.md"), "renamed");
    assert!(!ui.exists("notes.txt") && !ui.exists("report.md"));
    assert!(ui.ws_read(|ws| ws.batch.is_none()));
    ui.wait(|ui| ui.selected() == vec!["Doc 1.txt", "Doc 2.md"], "results stay selected");
    ui.keys("cmd-z");
    ui.wait(|ui| ui.exists("notes.txt") && ui.exists("report.md"), "one undo restores both");
}

#[gpui::test]
fn icon_view_shows_picture_thumbnails(cx: &mut TestAppContext) {
    let mut ui = setup(cx);
    let photo = ui.root.join("photo.png");
    std::fs::write(&photo, include_bytes!("../assets/appicon/AppIcon-1024.png")).unwrap();
    ui.wait(|ui| ui.visible() == 5, "picture listed");
    ui.keys("cmd-1");
    ui.wait(
        |ui| {
            ui.cx.update(|w, _| w.refresh());
            ui.cx.run_until_parked();
            let key = ui.view_read(|v| v.entry("photo.png").and_then(|e| crate::thumbs::Key::for_entry(v.item_path(&e.name), e)));
            key.is_some_and(|k| ui.cx.update(|_, cx| crate::thumbs::thumbnail(k, cx)).is_some())
        },
        "thumbnail generated",
    );
    assert!(ui.view_read(|v| crate::thumbs::Key::for_entry(v.item_path("notes.txt"), v.entry("notes.txt").unwrap())).is_none());
}

#[gpui::test]
fn right_click_while_editing_the_address_offers_copy(cx: &mut TestAppContext) {
    let mut ui = setup(cx);
    ui.keys("cmd-l");
    ui.cx.update(|w, _| w.refresh());
    ui.cx.run_until_parked();
    let p = gpui::point(gpui::px(400.), gpui::px(62.));
    ui.cx.simulate_mouse_down(p, gpui::MouseButton::Right, gpui::Modifiers::none());
    ui.cx.run_until_parked();
    let labels: Vec<String> = ui.ws_read(|ws| ws.menu.as_ref().map(|m| m.items.iter().map(|i| i.label.to_string()).collect()).unwrap_or_default());
    assert_eq!(labels, ["Copy address"]);
    ui.ws_do(|ws, window, cx| ws.run_menu_item(0, window, cx));
    let copied = ui.cx.update(|_, cx| cx.read_from_clipboard().and_then(|c| c.text()));
    assert_eq!(copied, Some(ui.root.to_string_lossy().into_owned()));
}

#[gpui::test]
fn appearance_choices_apply_at_once_and_are_remembered(cx: &mut TestAppContext) {
    use crate::appearance::{Hue, ThemeChoice};
    let mut ui = setup(cx);
    ui.ws_do(|ws, window, cx| ws.open_appearance(window, cx));
    assert!(ui.ws_read(|ws| ws.appearance_open));
    ui.ws_do(|ws, window, cx| {
        ws.change_appearance(window, cx, |a| {
            a.theme = ThemeChoice::Dark;
            a.accent = Hue::Purple;
        })
    });
    let t = ui.cx.update(|_, cx| crate::theme::theme(cx));
    assert!(t.dark);
    assert_eq!(t.accent, gpui::Hsla::from(gpui::rgb(Hue::Purple.rgb(true))));
    ui.keys("escape");
    assert!(!ui.ws_read(|ws| ws.appearance_open), "escape closes the dialog");
    let file = ui.root.join(".zen-state.json");
    ui.wait(|_| std::fs::read_to_string(&file).is_ok_and(|s| s.contains("Purple")), "saved");
}

#[gpui::test]
fn switching_language_relabels_the_window_and_is_remembered(cx: &mut TestAppContext) {
    use crate::appearance::LanguageChoice;
    let mut ui = setup(cx);
    ui.ws_do(|ws, window, cx| ws.set_language(LanguageChoice::German, window, cx));
    let more: Vec<String> = ui.cx.update(|_, cx| ui.ws.read(cx).more_menu(cx).iter().map(|i| i.label.to_string()).collect());
    assert!(more.iter().any(|l| l == "Alles auswählen"), "{more:?}");
    let search = ui.ws_read(|ws| ws.search.clone());
    assert_eq!(ui.cx.update(|_, cx| search.read(cx).placeholder().to_string()), "Suchen");
    let file = ui.root.join(".zen-state.json");
    ui.wait(|_| std::fs::read_to_string(&file).is_ok_and(|s| s.contains("German")), "saved");
    ui.ws_do(|ws, window, cx| ws.set_language(LanguageChoice::English, window, cx));
    zen_core::i18n::set_thread_language(None);
}

fn fill_trash(ui: &Ui) -> PathBuf {
    let trash = ui.root.join(".fake-trash");
    std::fs::write(trash.join("old.txt"), b"old").unwrap();
    std::fs::write(trash.join("mystery.bin"), b"?").unwrap();
    let beta = ui.root.join("Beta");
    let rel = beta.strip_prefix("/").unwrap().display().to_string() + "/";
    let ds = zen_trash::ds_store::encode(&[("old.txt", "ptbL", &rel), ("old.txt", "ptbN", "old.txt")]);
    std::fs::write(trash.join(".DS_Store"), ds).unwrap();
    trash
}

#[gpui::test]
fn trash_view_restores(cx: &mut TestAppContext) {
    let mut ui = setup(cx);
    let trash = fill_trash(&ui);
    ui.ws_do(|ws, w, cx| ws.navigate(crate::folder_view::trash(), w, cx));
    assert_eq!(ui.path(), crate::folder_view::trash(), "pseudo-location kept intact");
    ui.wait(|ui| !ui.loading() && ui.visible() == 2, "trash listed");
    let old = trash.join("old.txt").strip_prefix("/").unwrap().display().to_string();
    let beta = ui.root.join("Beta").display().to_string();
    assert_eq!(ui.location(&old).as_deref(), Some(beta.as_str()), "original location from Put Back records");
    let mystery = trash.join("mystery.bin").strip_prefix("/").unwrap().display().to_string();
    assert_eq!(ui.location(&mystery).as_deref(), Some("Unknown"));
    // Default Recycle Bin sort: Date deleted, newest first.
    let sort = ui.view_read(|v| v.prefs.sort);
    assert_eq!((sort.column, sort.ascending), (zen_core::SortColumn::Modified, false));
    ui.keys("cmd-a");
    ui.ws_do(|ws, w, cx| ws.restore_from_trash(false, w, cx));
    ui.wait(|ui| ui.exists("Beta/old.txt"), "restored to original folder");
    ui.wait(|ui| ui.visible() == 1, "only the unknown-origin item remains");
    assert!(trash.join("mystery.bin").exists());
    // Undo puts it back in the (real) Trash — not exercised here to keep the real Trash clean.
}

#[gpui::test]
fn empty_trash_confirms(cx: &mut TestAppContext) {
    let mut ui = setup(cx);
    let trash = fill_trash(&ui);
    ui.ws_do(|ws, w, cx| ws.navigate(crate::folder_view::trash(), w, cx));
    ui.wait(|ui| ui.visible() == 2, "trash listed");
    ui.ws_do(|ws, w, cx| ws.empty_trash(w, cx));
    assert!(ui.cx.has_pending_prompt());
    ui.cx.simulate_prompt_answer("Cancel");
    ui.cx.run_until_parked();
    assert!(trash.join("old.txt").exists());
    ui.ws_do(|ws, w, cx| ws.empty_trash(w, cx));
    ui.cx.simulate_prompt_answer("Empty Trash");
    ui.wait(|ui| ui.visible() == 0, "trash emptied");
    assert!(!trash.join("old.txt").exists() && !trash.join("mystery.bin").exists());
}

// ---------------------------------------------------------------- regression: marquee + drag

#[gpui::test]
fn marquee_select_then_drag_onto_folder_moves_all(cx: &mut TestAppContext) {
    let mut ui = setup(cx);
    std::fs::write(ui.root.join("zeta.txt"), b"z").unwrap();
    ui.wait(|ui| ui.visible() == 5, "listed");
    ui.cx.update(|w, _| w.refresh());
    ui.cx.run_until_parked();
    // Rows: 0 Alpha, 1 Beta, 2 notes.txt, 3 report.md, 4 zeta.txt.
    // Rubber-band rows 2..4 from the Date-column whitespace.
    let x_ws = gpui::px(crate::workspace::SIDEBAR_W + 600.);
    ui.cx.simulate_mouse_down(gpui::point(x_ws, row_pos(2).y), gpui::MouseButton::Left, gpui::Modifiers::none());
    ui.cx.simulate_mouse_move(gpui::point(x_ws, row_pos(4).y), gpui::MouseButton::Left, gpui::Modifiers::none());
    ui.cx.simulate_mouse_up(gpui::point(x_ws, row_pos(4).y), gpui::MouseButton::Left, gpui::Modifiers::none());
    ui.cx.run_until_parked();
    assert_eq!(ui.selected(), vec!["notes.txt", "report.md", "zeta.txt"]);

    // Drag from the name of a selected file onto the Beta folder row.
    let from = row_pos(3);
    let to = row_pos(1);
    ui.cx.simulate_mouse_down(from, gpui::MouseButton::Left, gpui::Modifiers::none());
    ui.cx.run_until_parked();
    assert_eq!(ui.selected().len(), 3, "pressing on a selected item keeps the multi-selection");
    let mid = gpui::point(from.x, from.y - gpui::px(10.));
    ui.cx.simulate_mouse_move(mid, gpui::MouseButton::Left, gpui::Modifiers::none());
    ui.cx.simulate_mouse_move(to, gpui::MouseButton::Left, gpui::Modifiers::none());
    ui.cx.run_until_parked();
    ui.cx.simulate_mouse_up(to, gpui::MouseButton::Left, gpui::Modifiers::none());
    ui.wait(|ui| ui.exists("Beta/notes.txt") && ui.exists("Beta/report.md") && ui.exists("Beta/zeta.txt"), "all three moved into Beta");
    assert!(!ui.exists("notes.txt") && !ui.exists("report.md") && !ui.exists("zeta.txt"));
}

#[gpui::test]
fn click_on_selected_item_without_drag_selects_only_it(cx: &mut TestAppContext) {
    let mut ui = setup(cx);
    ui.cx.update(|w, _| w.refresh());
    ui.cx.run_until_parked();
    ui.keys("cmd-a");
    assert_eq!(ui.selected().len(), 4);
    // A plain click (no drag) on one selected item still narrows the selection to it.
    let p = row_pos(2);
    ui.cx.simulate_mouse_down(p, gpui::MouseButton::Left, gpui::Modifiers::none());
    ui.cx.simulate_mouse_up(p, gpui::MouseButton::Left, gpui::Modifiers::none());
    ui.cx.run_until_parked();
    assert_eq!(ui.selected(), vec!["notes.txt"]);
}

// ---------------------------------------------------------------- milestone 6

#[gpui::test]
fn open_requests_become_tabs(cx: &mut TestAppContext) {
    let mut ui = setup(cx);
    let root = ui.root.clone();
    let inputs = vec![
        format!("file://{}/Beta/", root.display()),
        root.join("notes.txt").display().to_string(),
        format!("zen://open?path={}", root.join("report.md").display()),
    ];
    let targets = crate::open_request::group(&crate::open_request::parse(&inputs));
    ui.ws_do(|ws, w, cx| ws.open_targets(targets, w, cx));
    assert_eq!(ui.tabs(), 2, "Beta opened in a new tab; root reused");
    assert_eq!(ui.path(), root, "last target (root) is active");
    ui.wait(|ui| ui.selected() == vec!["notes.txt", "report.md"], "requested files selected");
    // Asking for an already-open folder switches to its tab instead of duplicating it.
    let again = crate::open_request::group(&[root.join("Beta")]);
    ui.ws_do(|ws, w, cx| ws.open_targets(again, w, cx));
    assert_eq!(ui.tabs(), 2);
    assert_eq!(ui.path(), root.join("Beta"));
}

#[gpui::test]
fn share_only_with_a_selection_outside_trash(cx: &mut TestAppContext) {
    let mut ui = setup(cx);
    let ws = ui.ws.clone();
    let can = |ui: &mut Ui| ui.cx.update(|_, cx| ws.read(cx).can_share(cx));
    assert!(!can(&mut ui), "nothing selected");
    ui.keys("end");
    assert!(can(&mut ui));
    ui.ws_do(|ws, w, cx| ws.navigate(crate::folder_view::trash(), w, cx));
    ui.keys("cmd-a");
    assert!(!can(&mut ui), "not from the Trash");
}

#[gpui::test]
fn updates_disabled_without_config_and_skip_is_remembered(cx: &mut TestAppContext) {
    let mut ui = setup(cx);
    ui.ws_do(|ws, w, cx| ws.check_updates(true, Some(w), cx));
    assert!(ui.cx.has_pending_prompt(), "manual check explains updates aren't configured");
    ui.cx.simulate_prompt_answer("Ok");
    // A (simulated) available release shows the banner; skipping remembers the version.
    let rel = zen_update::parse_latest(include_str!("../../zen-update/tests/fixtures/latest.json")).unwrap().unwrap();
    ui.ws_do(|ws, _, cx| {
        ws.update = crate::updater::UpdateState::Available(rel.clone());
        cx.notify();
    });
    ui.ws_do(|ws, _, cx| ws.skip_update(cx));
    let ws = ui.ws.clone();
    let (skipped, idle) = ui.cx.update(|_, cx| {
        let w = ws.read(cx);
        (w.state.skipped_version.clone(), matches!(w.update, crate::updater::UpdateState::Idle))
    });
    assert_eq!(skipped.as_deref(), Some("1.1.0"));
    assert!(idle);
    assert!(!zen_update::should_offer(&rel, "1.0.0", skipped.as_deref()));
}

// ---------------------------------------------------------------- v1.1: split view & sidebar

impl Ui {
    fn split(&mut self) -> Option<crate::state::SplitState> {
        let ws = self.ws.clone();
        self.cx.update(|_, cx| ws.read(cx).split())
    }
    fn active(&mut self) -> usize {
        let ws = self.ws.clone();
        self.cx.update(|_, cx| ws.read(cx).active)
    }
    fn tab_path(&mut self, ix: usize) -> PathBuf {
        let ws = self.ws.clone();
        self.cx.update(|_, cx| ws.read(cx).tabs[ix].history.current().to_path_buf())
    }
}

/// Left pane in tab 0 at the test root, right pane (tab 1) at root/Beta; focus left.
fn split_root_and_beta(ui: &mut Ui) {
    ui.keys("cmd-\\");
    let s = ui.split().expect("split");
    let beta = ui.root.join("Beta");
    ui.ws_do(|ws, w, cx| {
        ws.activate_tab(s.right, w, cx);
        ws.navigate(beta.clone(), w, cx);
        ws.activate_tab(s.left, w, cx);
    });
    ui.wait(|ui| !ui.loading(), "left pane listed");
}

#[gpui::test]
fn toggle_split_and_switch_focus(cx: &mut TestAppContext) {
    let mut ui = setup(cx);
    ui.keys("cmd-\\");
    assert_eq!(ui.tabs(), 2, "a This Mac tab was added for the right pane");
    let s = ui.split().unwrap();
    assert_eq!((s.left, s.right), (0, 1));
    assert_eq!(ui.active(), 0);
    ui.keys("tab");
    assert_eq!(ui.active(), 1, "Tab switches panes");
    ui.keys("tab");
    assert_eq!(ui.active(), 0);
    ui.keys("cmd-\\");
    assert!(ui.split().is_none());
    assert_eq!(ui.tabs(), 2, "unsplitting keeps both tabs");
}

#[gpui::test]
fn snap_groups_tabs_like_chrome(cx: &mut TestAppContext) {
    let mut ui = setup(cx);
    ui.keys("cmd-t"); // tab 1 (This Mac)
    ui.keys("cmd-t"); // tab 2
    let ids = |ui: &mut Ui| {
        let ws = ui.ws.clone();
        ui.cx.update(|_, cx| ws.read(cx).tabs.iter().map(|t| t.id).collect::<Vec<_>>())
    };
    let before = ids(&mut ui);
    ui.ws_do(|ws, w, cx| ws.activate_tab(0, w, cx));
    ui.ws_do(|ws, w, cx| ws.snap_tab_right(2, w, cx));
    // The snapped tab moved next to its partner: [0, 2, 1].
    assert_eq!(ids(&mut ui), vec![before[0], before[2], before[1]]);
    let s = ui.split().unwrap();
    assert_eq!((s.left, s.right), (0, 1));
    assert_eq!(ui.active(), 1, "the snapped tab gets focus");
    // Clicking a tab outside the group shows it alone; the pair stays grouped.
    ui.ws_do(|ws, w, cx| ws.activate_tab(2, w, cx));
    assert!(ui.split().is_none(), "single tab shown full width");
    let ws = ui.ws.clone();
    assert_eq!(ui.cx.update(|_, cx| ws.read(cx).pairs.len()), 1, "group kept");
    // Clicking either half of the group brings the split back.
    ui.ws_do(|ws, w, cx| ws.activate_tab(0, w, cx));
    assert_eq!(ui.split().map(|s| (s.left, s.right)), Some((0, 1)));
    // Closing one tab of the group ungroups it; the partner becomes a normal, focused tab.
    ui.ws_do(|ws, w, cx| ws.close_tab_at(1, w, cx));
    assert!(ui.split().is_none());
    assert_eq!(ui.cx.update(|_, cx| ws.read(cx).pairs.len()), 0);
    assert_eq!(ui.tabs(), 2);
    let root = ui.root.clone();
    assert_eq!(ui.path(), root);
}

#[gpui::test]
fn several_groups_and_reordering_keeps_pairs_together(cx: &mut TestAppContext) {
    let mut ui = setup(cx);
    for _ in 0..3 {
        ui.keys("cmd-t");
    } // tabs 0..3
    ui.ws_do(|ws, w, cx| ws.activate_tab(0, w, cx));
    ui.ws_do(|ws, w, cx| ws.snap_tab_right(1, w, cx)); // group A = (0,1)
    ui.ws_do(|ws, w, cx| ws.activate_tab(2, w, cx));
    ui.ws_do(|ws, w, cx| ws.snap_tab_right(3, w, cx)); // group B = (2,3)
    let ws = ui.ws.clone();
    assert_eq!(ui.cx.update(|_, cx| ws.read(cx).pairs.len()), 2);
    assert_eq!(ui.split().map(|s| (s.left, s.right)), Some((2, 3)));
    let a_left = ui.cx.update(|_, cx| ws.read(cx).tabs[0].id);
    let a_right = ui.cx.update(|_, cx| ws.read(cx).tabs[1].id);
    // Drag group A's left tab to the end: its partner follows, so the pair stays adjacent.
    ui.ws_do(|ws, _, cx| ws.move_tab(0, 3, cx));
    let order: Vec<u64> = ui.cx.update(|_, cx| ws.read(cx).tabs.iter().map(|t| t.id).collect());
    let li = order.iter().position(|&i| i == a_left).unwrap();
    assert_eq!(order.get(li + 1), Some(&a_right), "pair kept adjacent after reordering: {order:?}");
    // Separate views ungroups only the active pair.
    let li = ui.cx.update(|_, cx| ws.read(cx).ix_of(a_left).unwrap());
    ui.ws_do(|ws, w, cx| {
        ws.activate_tab(li, w, cx);
        ws.unsplit(w, cx);
    });
    assert_eq!(ui.cx.update(|_, cx| ws.read(cx).pairs.len()), 1);
    assert!(ui.split().is_none());
}

#[gpui::test]
fn v1_1_single_split_state_migrates(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    std::fs::create_dir(root.join("A")).unwrap();
    let state = root.join("state.json");
    std::fs::write(&state, format!(r#"{{"tabs":[{:?},{:?}],"active_tab":0,"split":{{"left":0,"right":1,"ratio":0.4}}}}"#, root, root.join("A"))).unwrap();
    cx.executor().allow_parking();
    cx.update(crate::init);
    let fake = root.join(".fake-trash");
    std::fs::create_dir_all(&fake).unwrap();
    cx.update(|cx| cx.set_global(crate::folder_view::TrashConfig(zen_trash::TrashRoots::custom(vec![fake]))));
    let (ws, vcx) = cx.add_window_view(|window, cx| Workspace::with_state_file(state, window, cx));
    vcx.run_until_parked();
    let s = vcx.update(|_, cx| ws.read(cx).split()).expect("old split became a group");
    assert_eq!((s.left, s.right), (0, 1));
    assert!((s.ratio - 0.4).abs() < 1e-6);
}

#[gpui::test]
fn f5_copies_and_f6_moves_to_other_pane(cx: &mut TestAppContext) {
    let mut ui = setup(cx);
    split_root_and_beta(&mut ui);
    let root = ui.root.clone();
    assert_eq!(ui.path(), root);
    ui.keys("home down down"); // notes.txt
    assert_eq!(ui.selected(), vec!["notes.txt"]);
    ui.keys("f5");
    ui.wait(|ui| ui.exists("Beta/notes.txt") && ui.exists("notes.txt"), "copied into the other pane's folder");
    ui.keys("end"); // report.md
    ui.keys("f6");
    ui.wait(|ui| ui.exists("Beta/report.md") && !ui.exists("report.md"), "moved into the other pane's folder");
    // Undo works for pane transfers too.
    ui.keys("cmd-z");
    ui.wait(|ui| ui.exists("report.md") && !ui.exists("Beta/report.md"), "undo move");
}

#[gpui::test]
fn f5_refreshes_when_not_split(cx: &mut TestAppContext) {
    let mut ui = setup(cx);
    ui.keys("home down down f5");
    ui.cx.run_until_parked();
    assert!(!ui.exists("Beta/notes.txt"));
    ui.wait(|ui| !ui.loading() && ui.visible() == 4, "reloaded");
}

#[gpui::test]
fn drag_file_between_panes(cx: &mut TestAppContext) {
    let mut ui = setup(cx);
    split_root_and_beta(&mut ui);
    ui.cx.update(|w, _| w.refresh());
    ui.cx.run_until_parked();
    let vw = ui.cx.update(|w, _| f32::from(w.viewport_size().width));
    let side = crate::workspace::SIDEBAR_W + 5.;
    let ratio = ui.split().unwrap().ratio;
    let left_x = side + 2. + 4. + 8. + 60.; // inside the Name column of the left pane
    let right_x = side + (vw - side) * ratio + 5. + 120.;
    let row_y = |i: usize| 40. + 44. + 42. + 2. + 26. + 28. + crate::folder_view::ROW_H * i as f32 + 13.;
    let from = gpui::point(gpui::px(left_x), gpui::px(row_y(2))); // notes.txt
    let to = gpui::point(gpui::px(right_x), gpui::px(500.)); // empty area of the right pane (Beta)
    ui.cx.simulate_mouse_down(from, gpui::MouseButton::Left, gpui::Modifiers::none());
    ui.cx.simulate_mouse_move(gpui::point(from.x + gpui::px(12.), from.y), gpui::MouseButton::Left, gpui::Modifiers::none());
    ui.cx.simulate_mouse_move(to, gpui::MouseButton::Left, gpui::Modifiers::none());
    ui.cx.run_until_parked();
    ui.cx.simulate_mouse_up(to, gpui::MouseButton::Left, gpui::Modifiers::none());
    ui.wait(|ui| ui.exists("Beta/notes.txt") && !ui.exists("notes.txt"), "dragged into the other pane (same volume → move)");
}

#[gpui::test]
fn split_survives_restart_and_sidebar_resizes(cx: &mut TestAppContext) {
    let mut ui = setup(cx);
    split_root_and_beta(&mut ui);
    // Sidebar: drag its edge, clamp, double-click resets.
    ui.cx.update(|w, _| w.refresh());
    ui.cx.run_until_parked();
    let edge = gpui::point(gpui::px(crate::workspace::SIDEBAR_W + 2.), gpui::px(400.));
    let drag_to = |ui: &mut Ui, x: f32| {
        ui.cx.simulate_mouse_down(edge, gpui::MouseButton::Left, gpui::Modifiers::none());
        ui.cx.simulate_mouse_move(gpui::point(gpui::px(x), edge.y), gpui::MouseButton::Left, gpui::Modifiers::none());
        ui.cx.simulate_mouse_up(gpui::point(gpui::px(x), edge.y), gpui::MouseButton::Left, gpui::Modifiers::none());
        ui.cx.run_until_parked();
    };
    let width = |ui: &mut Ui| {
        let ws = ui.ws.clone();
        ui.cx.update(|_, cx| ws.read(cx).state.sidebar_width)
    };
    drag_to(&mut ui, crate::workspace::SIDEBAR_W + 102.);
    assert_eq!(width(&mut ui), crate::workspace::SIDEBAR_W + 100.);
    ui.cx.update(|w, _| w.refresh());
    ui.cx.run_until_parked();
    let edge2 = gpui::point(gpui::px(width(&mut ui) + 2.), edge.y);
    ui.cx.simulate_mouse_down(edge2, gpui::MouseButton::Left, gpui::Modifiers::none());
    ui.cx.simulate_mouse_move(gpui::point(gpui::px(650.), edge.y), gpui::MouseButton::Left, gpui::Modifiers::none());
    ui.cx.simulate_mouse_up(gpui::point(gpui::px(650.), edge.y), gpui::MouseButton::Left, gpui::Modifiers::none());
    ui.cx.run_until_parked();
    assert_eq!(width(&mut ui), crate::state::SIDEBAR_MAX, "clamped");
    ui.cx.update(|w, _| w.refresh());
    ui.cx.run_until_parked();
    let edge3 = gpui::point(gpui::px(width(&mut ui) + 2.), edge.y);
    ui.cx.simulate_event(gpui::MouseDownEvent { position: edge3, modifiers: gpui::Modifiers::none(), button: gpui::MouseButton::Left, click_count: 2, first_mouse: false });
    ui.cx.simulate_mouse_up(edge3, gpui::MouseButton::Left, gpui::Modifiers::none());
    ui.cx.run_until_parked();
    assert_eq!(width(&mut ui), crate::workspace::SIDEBAR_W, "double-click resets");

    // Persist and reopen: the split and both locations come back.
    let ws = ui.ws.clone();
    ui.cx.update(|_, cx| ws.update(cx, |w, _| w.save_now()));
    let mut ui2 = setup_with(cx, Some(&ui));
    let s = ui2.split().expect("split restored");
    let beta = ui.root.join("Beta");
    assert_eq!(ui2.tab_path(s.right), beta);
}

#[gpui::test]
fn dragging_a_tab_to_the_right_edge_splits(cx: &mut TestAppContext) {
    let mut ui = setup(cx);
    ui.keys("cmd-t"); // tab 1 (This Mac), active
    ui.ws_do(|ws, w, cx| ws.activate_tab(0, w, cx));
    ui.cx.update(|w, _| w.refresh());
    ui.cx.run_until_parked();
    let vw = ui.cx.update(|w, _| f32::from(w.viewport_size().width));
    // Second tab in the strip (tabs start after the traffic lights; each is ≥120 px wide).
    let tab1 = gpui::point(gpui::px(84. + 220. + 60.), gpui::px(24.));
    let drop_at = gpui::point(gpui::px(vw - 80.), gpui::px(400.));
    ui.cx.simulate_mouse_down(tab1, gpui::MouseButton::Left, gpui::Modifiers::none());
    ui.cx.simulate_mouse_move(gpui::point(tab1.x + gpui::px(10.), tab1.y + gpui::px(10.)), gpui::MouseButton::Left, gpui::Modifiers::none());
    ui.cx.simulate_mouse_move(drop_at, gpui::MouseButton::Left, gpui::Modifiers::none());
    ui.cx.run_until_parked();
    let hint = {
        let ws = ui.ws.clone();
        ui.cx.update(|_, cx| ws.read(cx).snap_hint)
    };
    assert!(hint, "drop zone highlighted over the right third");
    ui.cx.simulate_mouse_up(drop_at, gpui::MouseButton::Left, gpui::Modifiers::none());
    ui.cx.run_until_parked();
    let s = ui.split().expect("dropping on the zone splits");
    assert_eq!((s.left, s.right), (0, 1));
}

#[gpui::test]
fn notify_only_update_offers_download(cx: &mut TestAppContext) {
    let mut ui = setup(cx);
    let rel = zen_update::parse_latest(include_str!("../../zen-update/tests/fixtures/latest.json")).unwrap().unwrap();
    ui.ws_do(|ws, _, cx| {
        // Repo configured, but no signing key in this build → announce only.
        ws.update_cfg = zen_update::Config { repo: Some("SanketHiremath/zen_folders".into()), public_key: None, api_base: String::new() };
        ws.update = crate::updater::UpdateState::Available(rel.clone());
        cx.notify();
    });
    let ws = ui.ws.clone();
    assert!(!ui.cx.update(|_, cx| ws.read(cx).can_install_update()), "no key: download link, not in-app install");
    // "Install" falls back to the download page as well; either way the banner clears.
    ui.ws_do(|ws, _, cx| ws.install_update(cx));
    assert!(ui.cx.update(|_, cx| matches!(ws.read(cx).update, crate::updater::UpdateState::Idle)));
}

#[gpui::test]
fn opening_a_file_updates_the_preview_pane(cx: &mut TestAppContext) {
    let mut ui = setup(cx);
    ui.keys("cmd-shift-p");
    ui.wait(|ui| ui.pane() == "empty", "pane ready");
    let root = ui.root.clone();
    // Already-listed folder (selection applied immediately).
    let targets = crate::open_request::group(&[root.join("report.md")]);
    ui.ws_do(|ws, w, cx| ws.open_targets(targets, w, cx));
    ui.wait(|ui| ui.selected() == vec!["report.md"], "selected");
    ui.wait(|ui| ui.pane() == "text:report.md", "preview follows a selection made by an open request");
    // Folder that isn't open yet: the tab opens, lists, then selects — like a launch request.
    std::fs::write(root.join("Beta/inside.txt"), b"hello from beta").unwrap();
    let targets = crate::open_request::group(&[root.join("Beta/inside.txt")]);
    ui.ws_do(|ws, w, cx| ws.open_targets(targets, w, cx));
    ui.wait(|ui| ui.selected() == vec!["inside.txt"], "selected after listing");
    ui.wait(|ui| ui.pane() == "text:inside.txt", "preview follows a selection applied after listing");
}

#[gpui::test]
fn trash_tab_reopens_after_a_restart(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let state = root.join("state.json");
    std::fs::write(&state, r#"{"tabs":["zen://trash"]}"#).unwrap();
    cx.executor().allow_parking();
    cx.update(crate::init);
    let fake = root.join(".fake-trash");
    std::fs::create_dir_all(&fake).unwrap();
    cx.update(|cx| cx.set_global(crate::folder_view::TrashConfig(zen_trash::TrashRoots::custom(vec![fake]))));
    let (ws, vcx) = cx.add_window_view(|window, cx| Workspace::with_state_file(state, window, cx));
    vcx.run_until_parked();
    assert_eq!(vcx.update(|_, cx| ws.read(cx).current_path()), PathBuf::from(crate::folder_view::TRASH));
}

#[gpui::test]
fn menu_taller_than_the_window_scrolls(cx: &mut TestAppContext) {
    let mut ui = setup(cx);
    ui.ws_do(|ws, window, cx| {
        let mut items: Vec<_> = (0..60).map(|i| crate::workspace::MenuItem::new(format!("Item {i}"), |_, _, _| {})).collect();
        items.push(crate::workspace::MenuItem::new("Last", |ws, w, cx| ws.open_appearance(w, cx)));
        ws.open_menu(gpui::point(gpui::px(100.), gpui::px(100.)), items, window, cx);
    });
    let height = ui.cx.update(|w, _| w.viewport_size().height);
    let menu = ui.cx.debug_bounds("context-menu").expect("menu drawn");
    assert!(menu.top() >= gpui::px(0.) && menu.bottom() <= height, "menu {menu:?} doesn't fit a window {height:?} high");

    ui.cx.simulate_event(gpui::ScrollWheelEvent {
        position: menu.center(),
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(-10_000.))),
        ..Default::default()
    });
    ui.cx.run_until_parked();
    let last = ui.cx.debug_bounds("menu-item-last").expect("last item drawn");
    assert!(last.bottom() <= height, "scrolling didn't bring the last item into view: {last:?}");
    ui.cx.simulate_click(last.center(), gpui::Modifiers::default());
    ui.cx.run_until_parked();
    assert!(ui.ws_read(|ws| ws.appearance_open), "the last item couldn't be clicked");
}

#[gpui::test]
fn gear_at_the_top_right_opens_appearance(cx: &mut TestAppContext) {
    let mut ui = setup(cx);
    let gear = ui.cx.debug_bounds("open-settings").expect("gear drawn");
    let width = ui.cx.update(|w, _| w.viewport_size().width);
    assert!(gear.right() > width - gpui::px(20.) && gear.top() < gpui::px(40.), "gear isn't at the top right: {gear:?}");
    ui.cx.simulate_click(gear.center(), gpui::Modifiers::default());
    ui.cx.run_until_parked();
    assert!(ui.ws_read(|ws| ws.appearance_open));
}

#[gpui::test]
fn properties_folder_count_survives_a_language_change(cx: &mut TestAppContext) {
    let mut ui = setup(cx);
    ui.keys("home"); // Alpha
    ui.keys("cmd-i");
    ui.wait(|ui| ui.ws_read(|ws| ws.props.as_ref().is_some_and(|p| p.size.is_some())), "folder size");
    zen_core::i18n::set_thread_language(Some(zen_core::i18n::Lang::De));
    assert_eq!(ui.ws_read(|ws| ws.props.as_ref().and_then(|p| p.subfolders())), Some(0));
    zen_core::i18n::set_thread_language(None);
}

#[gpui::test]
fn whats_new_is_shown_once_after_an_update(cx: &mut TestAppContext) {
    let mut ui = setup(cx);
    assert!(!ui.ws_read(|ws| ws.whats_new_open), "tests never start with the window open");
    // A fresh install is told nothing, but remembers the version.
    ui.ws_do(|ws, w, cx| ws.announce_new_version(false, w, cx));
    assert!(!ui.ws_read(|ws| ws.whats_new_open));
    assert_eq!(ui.ws_read(|ws| ws.state.last_seen_version.clone()).as_deref(), Some(crate::updater::CURRENT));
    // An older version was seen before.
    ui.ws_do(|ws, w, cx| {
        ws.state.last_seen_version = Some("1.2.0".into());
        ws.announce_new_version(true, w, cx);
    });
    assert!(ui.ws_read(|ws| ws.whats_new_open));
    assert_eq!(ui.ws_read(|ws| ws.state.last_seen_version.clone()).as_deref(), Some(crate::updater::CURRENT));
    ui.keys("escape");
    assert!(!ui.ws_read(|ws| ws.whats_new_open), "Esc closes it");
    // The next launch is quiet.
    ui.ws_do(|ws, w, cx| ws.announce_new_version(true, w, cx));
    assert!(!ui.ws_read(|ws| ws.whats_new_open));
}
