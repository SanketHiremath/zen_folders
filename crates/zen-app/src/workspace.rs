//! The window's root view: tabs, navigation, clipboard, file operations, devices, dialogs and
//! persisted state. Rendering lives in `chrome.rs` and `overlays.rs`.

use zen_core::i18n::{tr, trf, trn};
use crate::actions::*;
use crate::folder_view::{is_this_mac, is_trash, this_mac, CutSet, FolderEvent, FolderView, TrashConfig};
use crate::preview_pane::{PreviewPane, Target};
use crate::state::{AppState, RightPane, SplitState, ViewMode};
use crate::text_input::{InputEvent, TextInput};
use crate::theme::Theme;
use compact_str::CompactString;
use gpui::{
    App, AppContext, Context, Entity, FocusHandle, Focusable, Pixels, Point, PromptLevel,
    SharedString, Subscription, Task, Window,
};
use std::collections::{HashSet, VecDeque};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};
use zen_core::{History, SortColumn};
use zen_devices::{DeviceEvent, DeviceMonitor, Volume};
use zen_ops::{
    ConflictReply, ConflictRequest, Job, JobHandle, JobId, JobKind, OpsEvent, OpsQueue, Progress,
    Summary, UndoJournal,
};

pub const SIDEBAR_W: f32 = 232.;
/// Typing pause before a search starts.
pub const SEARCH_DEBOUNCE: Duration = Duration::from_millis(250);

/// Two tabs grouped into one split-view unit (Chrome-style), by stable tab id.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pair {
    pub left: u64,
    pub right: u64,
    pub ratio: f32,
}

pub struct Tab {
    /// Stable identity (indices change when tabs move or close).
    pub id: u64,
    pub history: History,
    pub view: Entity<FolderView>,
    _sub: Subscription,
}

pub type MenuHandler = Rc<dyn Fn(&mut Workspace, &mut Window, &mut Context<Workspace>)>;

pub struct MenuItem {
    pub label: SharedString,
    pub shortcut: Option<SharedString>,
    pub enabled: bool,
    pub checked: bool,
    /// `None` renders a separator.
    pub handler: Option<MenuHandler>,
}

impl MenuItem {
    pub fn new(label: impl Into<SharedString>, f: impl Fn(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static) -> Self {
        Self { label: label.into(), shortcut: None, enabled: true, checked: false, handler: Some(Rc::new(f)) }
    }
    pub fn separator() -> Self {
        Self { label: "".into(), shortcut: None, enabled: false, checked: false, handler: None }
    }
    pub fn key(mut self, k: &'static str) -> Self {
        self.shortcut = Some(k.into());
        self
    }
    pub fn enabled(mut self, e: bool) -> Self {
        self.enabled = e;
        self
    }
    pub fn checked(mut self, c: bool) -> Self {
        self.checked = c;
        self
    }
}

pub struct ContextMenu {
    pub position: Point<Pixels>,
    pub items: Vec<MenuItem>,
    /// Shown as a native NSMenu (not drawn by GPUI).
    pub native: bool,
}

pub struct JobView {
    pub handle: JobHandle,
    pub title: String,
    pub progress: Progress,
    pub started: Instant,
    pub samples: VecDeque<(Instant, u64)>,
    pub speed_history: VecDeque<f32>,
    pub conflict: Option<ConflictRequest>,
    pub summary: Option<Summary>,
    pub job: Job,
}

impl JobView {
    /// Bytes per second over the last ~2 seconds.
    pub fn speed(&self) -> f64 {
        match (self.samples.front(), self.samples.back()) {
            (Some(a), Some(b)) if b.0 > a.0 => (b.1 - a.1) as f64 / (b.0 - a.0).as_secs_f64(),
            _ => 0.0,
        }
    }
}

pub struct PropsDialog {
    pub title: String,
    pub kind: String,
    /// A single folder, whose own entry isn't one of its subfolders.
    pub is_folder: bool,
    pub location: String,
    pub icon_path: Option<PathBuf>,
    pub created: Option<SystemTime>,
    pub modified: Option<SystemTime>,
    /// (bytes, files, folders); None while computing.
    pub size: Option<(u64, u64, u64)>,
    pub cancel: Arc<AtomicBool>,
    _task: Option<Task<()>>,
}

impl PropsDialog {
    /// Folders inside what's selected, once counted.
    pub fn subfolders(&self) -> Option<u64> {
        self.size.map(|(_, _, folders)| folders.saturating_sub(u64::from(self.is_folder)))
    }
}

pub struct ClipboardState {
    pub paths: Vec<PathBuf>,
    pub cut: bool,
    pub change_count: isize,
}

pub struct Workspace {
    pub focus: FocusHandle,
    pub tabs: Vec<Tab>,
    pub active: usize,
    closed_tabs: Vec<PathBuf>,
    pub address: Entity<TextInput>,
    pub editing_address: bool,
    pub search: Entity<TextInput>,
    pub volumes: Vec<Volume>,
    /// iCloud Drive, Google Drive, Dropbox… folders found on this Mac (label, folder).
    pub cloud: Vec<(String, PathBuf)>,
    _devices: Option<DeviceMonitor>,
    pub state: AppState,
    state_path: PathBuf,
    ops: OpsQueue,
    pub jobs: Vec<JobView>,
    undo: UndoJournal,
    clipboard: Option<ClipboardState>,
    pub menu: Option<ContextMenu>,
    pub props: Option<PropsDialog>,
    pub batch: Option<crate::batch_rename::BatchRename>,
    pub appearance_open: bool,
    pub appearance_focus: FocusHandle,
    pub whats_new_open: bool,
    pub whats_new_focus: FocusHandle,
    pub banner: Option<(String, Instant)>,
    pub conflict_apply_all: bool,
    pub preview: Entity<PreviewPane>,
    pub pane_resizing: Option<(Pixels, f32)>,
    /// Quick Look invocations (observable in headless tests, where no panel can appear).
    pub quick_look_requests: usize,
    search_debounce: Option<Task<()>>,
    /// Items in the Trash (None until counted or if unreadable).
    pub trash_count: Option<usize>,
    /// Finder's sidebar tags.
    pub favorite_tags: Vec<String>,
    /// Colour-tag names in the system language, indexed by Finder colour number.
    pub tag_labels: Vec<String>,
    pub update: crate::updater::UpdateState,
    pub update_cfg: zen_update::Config,
    last_menu_pos: Point<Pixels>,
    /// Grouped split-view pairs; the split is shown while the active tab belongs to one.
    pub pairs: Vec<Pair>,
    next_tab_id: u64,
    pub split_resizing: bool,
    pub sidebar_resizing: Option<(Pixels, f32)>,
    /// A tab is being dragged over the right third of the content area.
    pub snap_hint: bool,
    save_task: Option<Task<()>>,
    _tasks: Vec<Task<()>>,
    _subs: Vec<Subscription>,
}

impl Focusable for Workspace {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Workspace {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let path = AppState::path();
        Self::with_state_file(path, window, cx)
    }

    /// Opens the workspace with state loaded from, and saved to, `state_path`.
    pub fn with_state_file(state_path: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let existing_install = state_path.exists();
        let state = AppState::load_from(&state_path);
        // Before anything builds text.
        state.language.apply();
        crate::menus::install(cx);
        // Replaced below once the saved settings are loaded.
        cx.set_global(Theme::light());
        if !cx.has_global::<TrashConfig>() {
            let roots = match std::env::var("ZEN_TRASH_DIRS") {
                Ok(v) if !v.is_empty() => zen_trash::TrashRoots::custom(v.split(':').map(PathBuf::from).collect()),
                _ => zen_trash::TrashRoots::system(),
            };
            cx.set_global(TrashConfig(roots));
        }
        cx.set_global(CutSet::default());

        // Device monitor → UI.
        let (dev_tx, dev_rx) = async_channel::unbounded::<Vec<DeviceEvent>>();
        let (monitor, volumes) = DeviceMonitor::start(move |ev| {
            let _ = dev_tx.send_blocking(ev);
        });
        let dev_task = cx.spawn(async move |this, cx| {
            while let Ok(ev) = dev_rx.recv().await {
                if this.update(cx, |this, cx| this.on_device_events(ev, cx)).is_err() {
                    return;
                }
            }
        });

        // Ops worker events → UI.
        let (ops_tx, ops_rx) = crossbeam_channel::unbounded::<OpsEvent>();
        let (ui_tx, ui_rx) = async_channel::unbounded::<OpsEvent>();
        let _ = std::thread::Builder::new().name("zen-ops-bridge".into()).spawn(move || {
            for ev in ops_rx {
                if ui_tx.send_blocking(ev).is_err() {
                    return;
                }
            }
        });
        let ops_task = cx.spawn_in(window, async move |this, cx| {
            while let Ok(ev) = ui_rx.recv().await {
                if this.update_in(cx, |this, window, cx| this.on_ops_event(ev, window, cx)).is_err() {
                    return;
                }
            }
        });

        let preview = cx.new(|_| PreviewPane::new(state.right_pane));
        let address = cx.new(|cx| TextInput::new(tr("Type a path"), cx));
        let search = cx.new(|cx| TextInput::new(tr("Search"), cx));
        let s1 = cx.subscribe_in(&address, window, Self::on_address_event);
        let s2 = cx.subscribe_in(&search, window, |this, _, ev: &InputEvent, window, cx| match ev {
            InputEvent::Changed(q) => this.schedule_search(q.clone(), cx),
            InputEvent::Submitted(q) => {
                // Enter runs a pending search now; an unchanged query just moves focus to results.
                let pending = this.search_debounce.take().is_some();
                let same = this.view(cx).read(cx).search_text() == Some(q.as_str());
                if pending || !same {
                    let q = q.clone();
                    this.view(cx).update(cx, |v, cx| v.start_search(&q, cx));
                }
                this.focus_view(window, cx);
            }
            InputEvent::Dismissed => {
                this.end_search(cx);
                this.focus_view(window, cx);
            }
        });
        let s3 = cx.observe_window_appearance(window, |this, window, cx| {
            this.apply_appearance(window, cx);
            cx.notify();
        });
        let s4 = cx.on_app_quit(|this, _| {
            this.sync_state_from_tabs();
            let _ = this.state.save_to(&this.state_path);
            async {}
        });
        let ah = address.focus_handle(cx);
        let s5 = cx.on_blur(&ah, window, |this, _, cx| {
            this.editing_address = false;
            cx.notify();
        });

        let mut ws = Self {
            focus: cx.focus_handle(),
            tabs: Vec::new(),
            active: 0,
            closed_tabs: Vec::new(),
            address,
            editing_address: false,
            search,
            volumes,
            cloud: zen_core::paths::cloud_locations(&zen_core::paths::home()),
            _devices: Some(monitor),
            state,
            state_path,
            ops: OpsQueue::new(ops_tx),
            jobs: Vec::new(),
            undo: UndoJournal::default(),
            clipboard: None,
            menu: None,
            props: None,
            batch: None,
            appearance_open: false,
            appearance_focus: cx.focus_handle(),
            whats_new_open: false,
            whats_new_focus: cx.focus_handle(),
            banner: None,
            conflict_apply_all: false,
            preview,
            pane_resizing: None,
            quick_look_requests: 0,
            search_debounce: None,
            trash_count: None,
            favorite_tags: zen_core::tags::standard().into_iter().map(|t| t.name).collect(),
            tag_labels: zen_mac::tags::localized_labels(),
            update: Default::default(),
            update_cfg: Self::update_config(),
            last_menu_pos: Point::default(),
            pairs: Vec::new(),
            next_tab_id: 1,
            split_resizing: false,
            sidebar_resizing: None,
            snap_hint: false,
            save_task: None,
            _tasks: vec![dev_task, ops_task],
            _subs: vec![s1, s2, s3, s4, s5],
        };
        let tabs = ws.state.tabs.clone();
        for p in tabs {
            let p = if is_this_mac(&p) || is_trash(&p) || p.is_dir() { p } else { zen_core::paths::home() };
            ws.open_tab(p, window, cx);
        }
        ws.active = ws.state.active_tab.min(ws.tabs.len().saturating_sub(1));
        for s in ws.state.splits.clone() {
            if s.left < ws.tabs.len() && s.right < ws.tabs.len() && s.left != s.right {
                ws.pairs.push(Pair { left: ws.tabs[s.left].id, right: ws.tabs[s.right].id, ratio: s.ratio });
            }
        }
        ws.normalize_pairs();
        ws.apply_native_appearance();
        ws.apply_appearance(window, cx);
        ws.focus_view(window, cx);
        ws.update_title(window, cx);
        ws.update_preview(cx);
        ws.refresh_trash_count(cx);
        ws.start_update_timer(cx);
        if !cfg!(test) {
            ws.announce_new_version(existing_install, window, cx);
        }
        let labels = ws.tag_labels.clone();
        let favs = cx.background_executor().spawn(async move { zen_core::tags::favorites(&labels) });
        cx.spawn(async move |this, cx| {
            let favs = favs.await;
            let _ = this.update(cx, |this, cx| {
                this.favorite_tags = favs;
                cx.notify();
            });
        })
        .detach();
        ws
    }

    /// Recounts the Trash in the background (nav pane badge).
    pub fn refresh_trash_count(&mut self, cx: &mut Context<Self>) {
        let roots = cx.global::<TrashConfig>().0.clone();
        let task = cx.background_executor().spawn(async move { zen_trash::list(&roots).map(|v| v.len()).ok() });
        cx.spawn(async move |this, cx| {
            let n = task.await;
            let _ = this.update(cx, |this, cx| {
                this.trash_count = n;
                cx.notify();
            });
        })
        .detach();
    }

    /// Folder prefs, with Recycle-Bin defaults for the Trash (newest deletions first).
    pub fn prefs_for(&self, p: &Path) -> crate::state::FolderPrefs {
        if is_trash(p) && !self.state.folders.contains_key(p) {
            let mut prefs = self.state.default_prefs;
            prefs.mode = ViewMode::Details;
            prefs.sort = zen_core::SortSpec { column: SortColumn::Modified, ascending: false };
            return prefs;
        }
        self.state.prefs_for(p)
    }

    // ---------------------------------------------------------------- tabs

    pub fn view(&self, _cx: &App) -> Entity<FolderView> {
        self.tabs[self.active].view.clone()
    }

    pub fn current_path(&self) -> PathBuf {
        self.tabs[self.active].history.current().to_path_buf()
    }

    fn open_tab(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let prefs = self.prefs_for(&path);
        let (hidden, ext, cols, order) = (self.state.show_hidden, self.state.show_extensions, self.state.columns, self.state.column_order);
        let volumes = self.volumes.clone();
        let p2 = path.clone();
        let view = cx.new(|cx| {
            let mut v = FolderView::new(p2, prefs, hidden, ext, cols, order, cx);
            v.set_volumes(volumes, cx);
            v
        });
        let sub = cx.subscribe_in(&view, window, Self::on_folder_event);
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        self.tabs.push(Tab { id, history: History::new(path), view, _sub: sub });
        self.active = self.tabs.len() - 1;
    }

    /// Opens `path` in a new tab behind the current one.
    pub fn open_in_new_tab(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.active;
        self.open_tab(path, window, cx);
        self.active = current;
        self.schedule_save(cx);
        cx.notify();
    }

    pub fn activate_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if ix < self.tabs.len() {
            // A grouped pair shows as a split whenever one of its tabs is active.
            self.active = ix;
            self.menu = None;
            self.sync_search_box(cx);
            self.focus_view(window, cx);
            self.update_title(window, cx);
            self.update_preview(cx);
            self.schedule_save(cx);
            cx.notify();
        }
    }

    pub fn close_tab_at(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.len() == 1 {
            window.remove_window();
            return;
        }
        // Closing one tab of a pair leaves its partner as a normal tab (focused, like Chrome).
        let id = self.tabs[ix].id;
        let partner = self.pairs.iter().find(|p| p.left == id || p.right == id).map(|p| if p.left == id { p.right } else { p.left });
        self.pairs.retain(|p| p.left != id && p.right != id);
        let active_id = if ix == self.active { partner } else { Some(self.tabs[self.active].id) };
        let tab = self.tabs.remove(ix);
        self.closed_tabs.push(tab.history.current().to_path_buf());
        self.active = active_id.and_then(|i| self.ix_of(i)).unwrap_or_else(|| ix.min(self.tabs.len() - 1));
        self.activate_tab(self.active, window, cx);
    }

    pub fn move_tab(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        if from == to || from >= self.tabs.len() || to >= self.tabs.len() {
            return;
        }
        let moved = self.tabs[from].id;
        let t = self.tabs.remove(from);
        self.tabs.insert(to, t);
        // Grouped tabs travel together: pull partners back next to each other.
        self.normalize_pairs();
        self.active = self.ix_of(moved).unwrap_or(to);
        self.schedule_save(cx);
        cx.notify();
    }

    fn new_tab(&mut self, _: &NewTab, window: &mut Window, cx: &mut Context<Self>) {
        self.open_tab(this_mac(), window, cx);
        self.activate_tab(self.active, window, cx);
    }
    fn close_tab(&mut self, _: &CloseTab, window: &mut Window, cx: &mut Context<Self>) {
        self.close_tab_at(self.active, window, cx);
    }
    fn reopen_tab(&mut self, _: &ReopenTab, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(p) = self.closed_tabs.pop() {
            self.open_tab(p, window, cx);
            self.activate_tab(self.active, window, cx);
        }
    }
    fn next_tab(&mut self, _: &NextTab, window: &mut Window, cx: &mut Context<Self>) {
        self.activate_tab((self.active + 1) % self.tabs.len(), window, cx);
    }
    fn prev_tab(&mut self, _: &PrevTab, window: &mut Window, cx: &mut Context<Self>) {
        self.activate_tab((self.active + self.tabs.len() - 1) % self.tabs.len(), window, cx);
    }

    pub fn tab_title_cx(&self, ix: usize, cx: &App) -> String {
        match self.tabs[ix].view.read(cx).search_text() {
            Some(q) => trf("{0} — Search results", &[&q]),
            None => self.tab_title(ix),
        }
    }

    pub fn tab_title(&self, ix: usize) -> String {
        let p = self.tabs[ix].history.current();
        if is_this_mac(p) {
            tr("This Mac").into()
        } else if is_trash(p) {
            tr("Trash").into()
        } else {
            self.path_label(p)
        }
    }

    pub fn path_label(&self, p: &Path) -> String {
        if let Some(v) = self.volumes.iter().find(|v| v.mount_point == p) {
            return v.name.clone();
        }
        if let Some((label, _)) = self.cloud.iter().find(|(_, c)| c == p) {
            return label.clone();
        }
        zen_core::paths::display_name(p, &self.root_name())
    }

    pub fn root_name(&self) -> String {
        self.volumes.iter().find(|v| v.is_root).map(|v| v.name.clone()).unwrap_or_else(|| "Macintosh HD".into())
    }

    pub(crate) fn update_title(&self, window: &mut Window, _cx: &mut Context<Self>) {
        window.set_window_title(&format!("{} — Zen Folders", self.tab_title(self.active)));
    }

    pub fn focus_view(&self, window: &mut Window, cx: &mut Context<Self>) {
        let h = self.view(cx).focus_handle(cx);
        window.focus(&h);
    }

    fn reset_search(&mut self, cx: &mut Context<Self>) {
        self.search.update(cx, |s, cx| s.set_text("", None, cx));
    }

    // ---------------------------------------------------------- navigation

    pub fn navigate(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        // Pseudo-locations (zen://this-mac, zen://trash) must not be normalized ("//" would collapse).
        let path = if path.to_string_lossy().starts_with("zen://") { path } else { zen_core::paths::normalize(&path) };
        self.tabs[self.active].history.push(path.clone());
        self.load_current(window, cx);
    }

    fn load_current(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.current_path();
        let prefs = self.prefs_for(&path);
        self.editing_address = false;
        self.menu = None;
        self.reset_search(cx);
        self.view(cx).update(cx, |v, cx| v.set_path(path, prefs, cx));
        self.focus_view(window, cx);
        self.update_title(window, cx);
        self.schedule_save(cx);
        cx.notify();
    }

    fn go_back(&mut self, _: &GoBack, window: &mut Window, cx: &mut Context<Self>) {
        if self.view(cx).read(cx).is_searching() {
            self.end_search(cx);
            self.focus_view(window, cx);
            return;
        }
        if self.tabs[self.active].history.back().is_some() {
            self.load_current(window, cx);
        }
    }
    fn go_forward(&mut self, _: &GoForward, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs[self.active].history.forward().is_some() {
            self.load_current(window, cx);
        }
    }
    pub fn go_up(&mut self, _: &GoUp, window: &mut Window, cx: &mut Context<Self>) {
        let cur = self.current_path();
        if is_this_mac(&cur) {
            return;
        }
        if is_trash(&cur) {
            self.navigate(this_mac(), window, cx);
            return;
        }
        // Volume roots and "/" go up to This Mac, like drives under This PC.
        let is_volume_root = self.volumes.iter().any(|v| v.mount_point == cur);
        let parent = match cur.parent() {
            Some(p) if !is_volume_root => p.to_path_buf(),
            _ => this_mac(),
        };
        let child = cur.file_name().map(|n| CompactString::from(n.to_string_lossy().as_ref()));
        self.navigate(parent, window, cx);
        if let Some(n) = child {
            self.view(cx).update(cx, |v, cx| v.expect_items(vec![n], None, window, cx));
        }
    }
    pub(crate) fn refresh(&mut self, _: &Refresh, _: &mut Window, cx: &mut Context<Self>) {
        self.view(cx).update(cx, |v, cx| v.reload(cx));
    }
    fn focus_address(&mut self, _: &FocusAddress, window: &mut Window, cx: &mut Context<Self>) {
        self.begin_address_edit(window, cx);
    }
    pub fn begin_address_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let cur = self.current_path();
        let text = if is_this_mac(&cur) { String::new() } else { cur.to_string_lossy().into_owned() };
        let len = text.len();
        self.address.update(cx, |a, cx| a.set_text(text, Some(0..len), cx));
        self.editing_address = true;
        let h = self.address.focus_handle(cx);
        window.focus(&h);
        cx.notify();
    }
    fn focus_search(&mut self, _: &FocusSearch, window: &mut Window, cx: &mut Context<Self>) {
        let h = self.search.focus_handle(cx);
        self.search.update(cx, |s, cx| s.select_all_text(cx));
        window.focus(&h);
    }

    fn on_address_event(&mut self, _: &Entity<TextInput>, ev: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            InputEvent::Submitted(text) => {
                let cur = self.current_path();
                let base = if is_this_mac(&cur) { zen_core::paths::home() } else { cur };
                let target = zen_core::paths::parse_user_path(text, &base);
                self.editing_address = false;
                if target.is_dir() {
                    self.navigate(target, window, cx);
                } else if target.exists() {
                    let _ = zen_mac::open(&target);
                    self.focus_view(window, cx);
                } else {
                    self.show_banner(trf("Zen can't find '{0}'. Check the spelling and try again.", &[&text.trim()]), cx);
                    self.focus_view(window, cx);
                }
            }
            InputEvent::Dismissed => {
                self.editing_address = false;
                self.focus_view(window, cx);
            }
            InputEvent::Changed(_) => {}
        }
        cx.notify();
    }

    // -------------------------------------------------------- folder events

    fn on_folder_event(&mut self, view: &Entity<FolderView>, ev: &FolderEvent, window: &mut Window, cx: &mut Context<Self>) {
        let is_active = self.tabs.get(self.active).is_some_and(|t| t.view == *view);
        match ev {
            FolderEvent::Navigate(p) if is_active => self.navigate(p.clone(), window, cx),
            FolderEvent::Navigate(_) => {}
            FolderEvent::Eject(p) => self.eject(p.clone(), window, cx),
            FolderEvent::OpenInNewTab(p) => self.open_in_new_tab(p.clone(), window, cx),
            FolderEvent::BatchRename => self.open_batch_rename(window, cx),
            FolderEvent::OpenFiles(paths) => {
                let paths = paths.clone();
                cx.background_executor()
                    .spawn(async move {
                        for p in paths {
                            let _ = zen_mac::open(&p);
                        }
                    })
                    .detach();
            }
            FolderEvent::ContextMenu { position, on_item } => {
                let items = if *on_item { self.item_menu(cx) } else { self.background_menu(cx) };
                self.open_menu(*position, items, window, cx);
            }
            FolderEvent::RenameCommit { from, new_name } => {
                self.submit(Job::new(JobKind::Rename { new_name: new_name.clone() }, vec![from.clone()], None), cx);
            }
            FolderEvent::Drop { paths, dest, force_copy } => self.handle_drop(paths.clone(), dest.clone(), *force_copy, cx),
            FolderEvent::Gone => {
                // Folder deleted or drive unplugged: fall back to This Mac (no history entry).
                if let Some(tab) = self.tabs.iter_mut().find(|t| t.view == *view) {
                    tab.history.replace(this_mac());
                    let prefs = self.prefs_for(&this_mac());
                    view.update(cx, |v, cx| v.set_path(this_mac(), prefs, cx));
                }
                if is_active {
                    self.update_title(window, cx);
                }
                cx.notify();
            }
            FolderEvent::Changed => {
                if is_active {
                    self.update_preview(cx);
                }
                cx.notify();
            }
            FolderEvent::QuickLook => {
                let (items, idx) = {
                    let v = view.read(cx);
                    (v.selected_items(), v.cursor_index())
                };
                if !items.is_empty() {
                    self.quick_look_requests += 1;
                    if !cfg!(test) {
                        zen_mac::preview::quick_look(items.into_iter().map(|(p, _)| p).collect(), idx);
                    }
                }
            }
            FolderEvent::PrefsChanged(p) => {
                let path = view.read(cx).path.clone();
                self.state.folders.insert(path, *p);
                self.state.default_prefs.mode = p.mode;
                self.schedule_save(cx);
                cx.notify();
            }
            FolderEvent::ColumnsChanged(c, order) => {
                self.state.columns = *c;
                self.state.column_order = *order;
                for t in &self.tabs {
                    if t.view != *view {
                        t.view.update(cx, |v, cx| v.set_columns(*c, *order, cx));
                    }
                }
                self.schedule_save(cx);
            }
        }
    }

    // ------------------------------------------------------------ search

    /// Debounces typing: the search starts 250 ms after the last keystroke.
    fn schedule_search(&mut self, text: String, cx: &mut Context<Self>) {
        self.search_debounce = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SEARCH_DEBOUNCE).await;
            let _ = this.update(cx, |this, cx| {
                this.search_debounce = None;
                this.view(cx).update(cx, |v, cx| v.start_search(&text, cx));
                cx.notify();
            });
        }));
    }

    /// Leaves search mode in the active tab and clears the box.
    pub fn end_search(&mut self, cx: &mut Context<Self>) {
        self.search_debounce = None;
        self.reset_search(cx);
        self.view(cx).update(cx, |v, cx| v.end_search(cx));
        cx.notify();
    }

    fn sync_search_box(&mut self, cx: &mut Context<Self>) {
        let text = self.view(cx).read(cx).search_text().unwrap_or("").to_string();
        self.search.update(cx, |s, cx| s.set_text(text, None, cx));
    }

    /// Replaces the search text (from the options menu) and runs it immediately.
    pub fn set_search_text(&mut self, text: String, cx: &mut Context<Self>) {
        self.search_debounce = None;
        self.search.update(cx, |s, cx| s.set_text(text.clone(), None, cx));
        self.view(cx).update(cx, |v, cx| v.start_search(&text, cx));
        cx.notify();
    }

    pub fn search_options_menu(&self, cx: &App) -> Vec<MenuItem> {
        use zen_search::{Kind, Query};
        let text = self.search.read(cx).text().to_string();
        let q = Query::parse(&text);
        let header = |label: &'static str| MenuItem::new(label, |_, _, _| {}).enabled(false);
        let mut items = vec![header(tr("Kind"))];
        for k in Kind::ALL {
            let t = text.clone();
            items.push(
                MenuItem::new(format!("    {}", k.label()), move |ws, _, cx| {
                    let mut q = Query::parse(&t);
                    q.toggle_kind(k);
                    ws.set_search_text(q.to_text(), cx);
                })
                .checked(q.kinds.contains(&k)),
            );
        }
        items.push(MenuItem::separator());
        items.push(header(tr("Date modified")));
        for (val, label) in [("today", tr("Today")), ("thisweek", tr("This week")), ("thismonth", tr("This month")), ("thisyear", tr("This year"))] {
            let t = text.clone();
            let on = q.get("modified") == Some(val);
            items.push(
                MenuItem::new(format!("    {label}"), move |ws, _, cx| {
                    let mut q = Query::parse(&t);
                    if on { q.remove("modified") } else { q.set("modified", val) }
                    ws.set_search_text(q.to_text(), cx);
                })
                .checked(on),
            );
        }
        items.push(MenuItem::separator());
        items.push(header(tr("Size")));
        for (val, label) in [("empty", tr("Empty (0 KB)")), ("small", tr("Small (< 1 MB)")), ("large", tr("Large (128 MB – 1 GB)")), ("huge", tr("Huge (> 1 GB)"))] {
            let t = text.clone();
            let on = q.get("size") == Some(val);
            items.push(
                MenuItem::new(format!("    {label}"), move |ws, _, cx| {
                    let mut q = Query::parse(&t);
                    if on { q.remove("size") } else { q.set("size", val) }
                    ws.set_search_text(q.to_text(), cx);
                })
                .checked(on),
            );
        }
        items.push(MenuItem::separator());
        items.push(header(tr("Tag")));
        for tag in self.favorite_tags.iter().take(8) {
            let t = text.clone();
            let tag = tag.clone();
            let on = q.tags.iter().any(|x| x.eq_ignore_ascii_case(&tag));
            items.push(
                MenuItem::new(format!("    {tag}"), move |ws, _, cx| {
                    let mut q = Query::parse(&t);
                    if on { q.remove("tag") } else { q.set("tag", &tag) }
                    ws.set_search_text(q.to_text(), cx);
                })
                .checked(on),
            );
        }
        items.push(MenuItem::separator());
        let t = text.clone();
        let content_on = q.content.is_some();
        items.push(
            MenuItem::new(tr("Search file contents"), move |ws, _, cx| {
                let mut q = Query::parse(&t);
                if content_on { q.disable_content() } else { q.enable_content() }
                ws.set_search_text(q.to_text(), cx);
            })
            .checked(content_on)
            .enabled(content_on || !q.terms.is_empty()),
        );
        let t = text;
        let ign = q.include_ignored;
        items.push(
            MenuItem::new(tr("Include ignored and hidden files"), move |ws, _, cx| {
                let mut q = Query::parse(&t);
                if ign { q.remove("ignored") } else { q.set("ignored", "yes") }
                ws.set_search_text(q.to_text(), cx);
            })
            .checked(ign),
        );
        items
    }

    // ------------------------------------------------------------ right pane

    /// Feeds the active folder's selection to the preview/details pane.
    pub fn update_preview(&mut self, cx: &mut Context<Self>) {
        if self.state.right_pane == RightPane::Off {
            return;
        }
        let v = self.view(cx);
        let target = {
            let v = v.read(cx);
            let items = v.selected_items();
            let (matches, term) = match items.as_slice() {
                [(_, e)] => v.matches_for(&e.name),
                _ => (Vec::new(), None),
            };
            Target { dir: v.path.clone(), items, matches, term }
        };
        self.preview.update(cx, |p, cx| p.set_target(target, cx));
    }

    pub fn set_right_pane(&mut self, pane: RightPane, cx: &mut Context<Self>) {
        // Choosing the pane that's already shown hides it (toggle semantics, like Windows).
        let pane = if self.state.right_pane == pane { RightPane::Off } else { pane };
        self.state.right_pane = pane;
        self.preview.update(cx, |p, cx| p.set_mode(pane, cx));
        self.update_preview(cx);
        self.schedule_save(cx);
        cx.notify();
    }

    fn about(&mut self, _: &About, window: &mut Window, cx: &mut Context<Self>) {
        let detail = trf("Version {0}\nA Windows-style file explorer for macOS, built in Rust.", &[&env!("CARGO_PKG_VERSION")]);
        drop(window.prompt(PromptLevel::Info, "Zen Folders", Some(&detail), &[tr("OK")], cx));
    }

    fn toggle_preview_pane(&mut self, _: &TogglePreviewPane, _: &mut Window, cx: &mut Context<Self>) {
        self.set_right_pane(RightPane::Preview, cx);
    }

    fn toggle_details_pane(&mut self, _: &ToggleDetailsPane, _: &mut Window, cx: &mut Context<Self>) {
        self.set_right_pane(RightPane::Details, cx);
    }

    // ------------------------------------------------------------ clipboard

    fn selected_paths(&self, cx: &App) -> Vec<PathBuf> {
        self.view(cx).read(cx).selected_paths()
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        self.set_clipboard(false, cx);
    }
    fn cut(&mut self, _: &Cut, _: &mut Window, cx: &mut Context<Self>) {
        self.set_clipboard(true, cx);
    }

    fn set_clipboard(&mut self, cut: bool, cx: &mut Context<Self>) {
        let paths = self.selected_paths(cx);
        if paths.is_empty() {
            return;
        }
        match zen_mac::pasteboard_write_files(&paths) {
            Ok(change_count) => {
                cx.global_mut::<CutSet>().0 = if cut { paths.iter().cloned().collect() } else { HashSet::new() };
                self.clipboard = Some(ClipboardState { paths, cut, change_count });
                cx.refresh_windows();
            }
            Err(e) => self.show_banner(e.to_string(), cx),
        }
    }

    pub fn can_paste(&self) -> bool {
        let p = self.current_path();
        !is_this_mac(&p) && !is_trash(&p)
    }

    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        let dest = self.current_path();
        if is_this_mac(&dest) {
            return;
        }
        let paths = zen_mac::pasteboard_read_files();
        if paths.is_empty() {
            return;
        }
        let ours_cut = self
            .clipboard
            .as_ref()
            .is_some_and(|c| c.cut && c.change_count == zen_mac::pasteboard_change_count() && c.paths == paths);
        let kind = if ours_cut { JobKind::Move } else { JobKind::Copy };
        if ours_cut {
            self.clipboard = None;
            cx.global_mut::<CutSet>().0.clear();
        }
        self.submit(Job::new(kind, paths, Some(dest)), cx);
    }

    pub fn handle_drop(&mut self, paths: Vec<PathBuf>, dest: PathBuf, force_copy: bool, cx: &mut Context<Self>) {
        if paths.is_empty() || is_this_mac(&dest) {
            return;
        }
        let dest_dev = std::fs::metadata(&dest).map(|m| m.dev()).ok();
        let same_volume = paths.iter().all(|p| std::fs::symlink_metadata(p).map(|m| m.dev()).ok() == dest_dev);
        let kind = if same_volume && !force_copy { JobKind::Move } else { JobKind::Copy };
        self.submit(Job::new(kind, paths, Some(dest)), cx);
    }

    // ------------------------------------------------------------ file ops

    pub fn submit(&mut self, job: Job, cx: &mut Context<Self>) {
        let title = job_title(&job, self);
        let handle = self.ops.submit(job.clone());
        self.jobs.push(JobView {
            handle,
            title,
            progress: Progress::default(),
            started: Instant::now(),
            samples: VecDeque::new(),
            speed_history: VecDeque::new(),
            conflict: None,
            summary: None,
            job,
        });
        cx.notify();
    }

    fn on_ops_event(&mut self, ev: OpsEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            OpsEvent::Started { .. } => {}
            OpsEvent::Progress { id, progress } => {
                if let Some(j) = self.job_mut(id) {
                    let now = Instant::now();
                    j.samples.push_back((now, progress.bytes_done));
                    while j.samples.front().is_some_and(|s| now - s.0 > Duration::from_secs(2)) {
                        j.samples.pop_front();
                    }
                    let sp = j.speed() as f32;
                    j.speed_history.push_back(sp);
                    if j.speed_history.len() > 40 {
                        j.speed_history.pop_front();
                    }
                    j.progress = progress;
                }
            }
            OpsEvent::Conflict { id, request } => {
                if let Some(j) = self.job_mut(id) {
                    j.conflict = Some(request);
                }
            }
            OpsEvent::Finished { id, summary } => self.on_job_finished(id, summary, window, cx),
        }
        cx.notify();
    }

    fn job_mut(&mut self, id: JobId) -> Option<&mut JobView> {
        self.jobs.iter_mut().find(|j| j.handle.id == id)
    }

    fn on_job_finished(&mut self, id: JobId, summary: Summary, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ix) = self.jobs.iter().position(|j| j.handle.id == id) else { return };
        self.view(cx).update(cx, |v, cx| v.prune_missing(cx));
        if matches!(self.jobs[ix].job.kind, JobKind::Trash | JobKind::DeletePermanently | JobKind::RestoreFromTrash { .. }) {
            self.refresh_trash_count(cx);
            if self.view(cx).read(cx).is_trash_view() {
                self.view(cx).update(cx, |v, cx| v.reload(cx));
            }
        }
        if let Some(u) = summary.undo.clone() {
            self.undo.push(u);
        }
        let job = self.jobs[ix].job.clone();
        // Select the results in the active folder (and rename brand-new folders/files).
        let cur = self.current_path();
        let outputs_here: Vec<CompactString> = summary
            .outputs
            .iter()
            .filter(|p| p.parent() == Some(cur.as_path()))
            .filter_map(|p| p.file_name().map(|n| CompactString::from(n.to_string_lossy().as_ref())))
            .collect();
        if !outputs_here.is_empty() {
            let rename = matches!(job.kind, JobKind::NewFolder { .. } | JobKind::NewFile { .. } | JobKind::Compress { .. })
                .then(|| outputs_here[0].clone());
            self.view(cx).update(cx, |v, cx| v.expect_items(outputs_here, rename, window, cx));
        }
        if !summary.failures.is_empty() {
            let n = summary.failures.len();
            let first = &summary.failures[0];
            let name = first.0.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            if matches!(job.kind, JobKind::Rename { .. } | JobKind::RenameMany { .. } | JobKind::NewFolder { .. } | JobKind::NewFile { .. }) {
                self.show_banner(trf("Couldn't rename or create '{0}': {1}", &[&name, &first.1]), cx);
                self.jobs.remove(ix);
                return;
            }
            let _ = n;
            self.jobs[ix].summary = Some(summary);
            self.jobs[ix].conflict = None;
            return; // keep the card with Retry / Dismiss
        }
        self.jobs[ix].summary = Some(summary);
        self.jobs[ix].conflict = None;
        // Fade quick jobs out shortly after they finish.
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(1200)).await;
            let _ = this.update(cx, |this, cx| {
                this.jobs.retain(|j| j.handle.id != id);
                cx.notify();
            });
        });
        task.detach();
    }

    pub fn dismiss_job(&mut self, id: JobId, cx: &mut Context<Self>) {
        self.jobs.retain(|j| j.handle.id != id);
        cx.notify();
    }

    pub fn retry_job(&mut self, id: JobId, cx: &mut Context<Self>) {
        let Some(j) = self.jobs.iter().find(|j| j.handle.id == id) else { return };
        let failed: Vec<PathBuf> = j.summary.as_ref().map(|s| s.failures.iter().map(|f| f.0.clone()).collect()).unwrap_or_default();
        let mut job = j.job.clone();
        job.sources = failed;
        self.dismiss_job(id, cx);
        self.submit(job, cx);
    }

    pub fn resolve_conflict(&mut self, id: JobId, reply: ConflictReply, cx: &mut Context<Self>) {
        if let Some(j) = self.job_mut(id) {
            j.conflict = None;
            j.handle.resolve(reply);
        }
        cx.notify();
    }

    fn trash(&mut self, _: &Trash, _: &mut Window, cx: &mut Context<Self>) {
        let paths = self.selected_paths(cx);
        if !paths.is_empty() {
            self.submit(Job::new(JobKind::Trash, paths, None), cx);
        }
    }

    fn delete_permanently(&mut self, _: &DeletePermanently, window: &mut Window, cx: &mut Context<Self>) {
        let paths = self.selected_paths(cx);
        if paths.is_empty() {
            return;
        }
        let msg = if paths.len() == 1 {
            trf(
                "Are you sure you want to permanently delete \"{0}\"?",
                &[&paths[0].file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()],
            )
        } else {
            trf("Are you sure you want to permanently delete these {0} items?", &[&paths.len()])
        };
        let answer = window.prompt(PromptLevel::Warning, &msg, Some(tr("This can't be undone.")), &[tr("Delete"), tr("Cancel")], cx);
        cx.spawn(async move |this, cx| {
            if answer.await == Ok(0) {
                let _ = this.update(cx, |this, cx| this.submit(Job::new(JobKind::DeletePermanently, paths, None), cx));
            }
        })
        .detach();
    }

    fn rename(&mut self, _: &Rename, window: &mut Window, cx: &mut Context<Self>) {
        self.view(cx).update(cx, |v, cx| v.begin_rename(window, cx));
    }

    fn new_folder(&mut self, _: &NewFolder, _: &mut Window, cx: &mut Context<Self>) {
        let dest = self.current_path();
        if !is_this_mac(&dest) {
            self.submit(Job::new(JobKind::NewFolder { name: tr("New folder").into() }, vec![], Some(dest)), cx);
        }
    }

    fn new_file(&mut self, _: &NewFile, _: &mut Window, cx: &mut Context<Self>) {
        let dest = self.current_path();
        if !is_this_mac(&dest) {
            self.submit(Job::new(JobKind::NewFile { name: tr("New Text Document.txt").into() }, vec![], Some(dest)), cx);
        }
    }

    fn undo(&mut self, _: &Undo, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(rec) = self.undo.take_undo() {
            self.run_reverse(rec, true, cx);
        }
    }

    fn redo(&mut self, _: &Redo, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(rec) = self.undo.take_redo() {
            self.run_reverse(rec, false, cx);
        }
    }

    fn run_reverse(&mut self, rec: zen_ops::UndoRecord, is_undo: bool, cx: &mut Context<Self>) {
        let task = cx.background_executor().spawn(async move { zen_ops::reverse(&rec) });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| match res {
                Ok(inv) if is_undo => this.undo.undone(inv),
                Ok(inv) => this.undo.redone(inv),
                Err(e) => this.show_banner(if is_undo { trf("Couldn't undo: {0}", &[&e]) } else { trf("Couldn't redo: {0}", &[&e]) }, cx),
            });
        })
        .detach();
    }

    pub fn undo_label(&self) -> Option<String> {
        self.undo.peek_undo().map(|u| trf("Undo {0}", &[&tr(u.verb())]))
    }
    pub fn redo_label(&self) -> Option<String> {
        self.undo.peek_redo().map(|u| trf("Redo {0}", &[&tr(u.verb())]))
    }

    fn copy_path(&mut self, _: &CopyPath, _: &mut Window, cx: &mut Context<Self>) {
        let mut paths = self.selected_paths(cx);
        if paths.is_empty() {
            paths.push(self.current_path());
        }
        let text = paths.iter().map(|p| p.to_string_lossy().into_owned()).collect::<Vec<_>>().join("\n");
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
    }

    fn open_in_terminal(&mut self, _: &OpenInTerminal, _: &mut Window, cx: &mut Context<Self>) {
        let sel = self.view(cx).read(cx).selected_entries().first().filter(|e| e.is_navigable()).map(|e| e.name.clone());
        let dir = match sel {
            Some(n) => self.current_path().join(n.as_str()),
            None => self.current_path(),
        };
        if !is_this_mac(&dir) {
            let _ = zen_mac::open_in_terminal(&dir);
        }
    }

    fn reveal_in_finder(&mut self, _: &RevealInFinder, _: &mut Window, cx: &mut Context<Self>) {
        let p = self.selected_paths(cx).into_iter().next().unwrap_or_else(|| self.current_path());
        if !is_this_mac(&p) {
            let _ = zen_mac::reveal_in_finder(&p);
        }
    }

    // ------------------------------------------------------------ open requests & share

    /// Opens requested folders as tabs (reusing a tab already showing the folder) and selects
    /// requested files.
    pub fn open_targets(&mut self, targets: Vec<crate::open_request::OpenTarget>, window: &mut Window, cx: &mut Context<Self>) {
        for t in targets {
            if !t.folder.is_dir() {
                self.show_banner(trf("Zen can't find '{0}'", &[&t.folder.display()]), cx);
                continue;
            }
            match self.tabs.iter().position(|tab| tab.history.current() == t.folder && !tab.view.read(cx).is_searching()) {
                Some(ix) => self.activate_tab(ix, window, cx),
                None => {
                    self.open_tab(t.folder.clone(), window, cx);
                    self.activate_tab(self.active, window, cx);
                }
            }
            if !t.select.is_empty() {
                let names: Vec<CompactString> = t
                    .select
                    .iter()
                    .filter(|p| p.exists())
                    .filter_map(|p| p.file_name().map(|n| CompactString::from(n.to_string_lossy().as_ref())))
                    .collect();
                if names.len() < t.select.len() {
                    self.show_banner(tr("Some requested items no longer exist").into(), cx);
                }
                self.view(cx).update(cx, |v, cx| v.expect_items(names, None, window, cx));
            }
        }
        cx.notify();
    }

    pub fn can_share(&self, cx: &App) -> bool {
        let v = self.view(cx).read(cx);
        !v.selection.is_empty() && !v.is_trash_view() && !(is_this_mac(&v.path) && v.search.is_none())
    }

    /// Native share sheet for the selection, anchored at `pos` (window coordinates).
    pub fn share_at(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        if !self.can_share(cx) {
            return;
        }
        let paths = self.view(cx).read(cx).selected_paths();
        if !cfg!(test) {
            zen_mac::share::show(paths, f32::from(pos.x) as f64, f32::from(pos.y) as f64);
        }
    }

    fn share_action(&mut self, _: &Share, window: &mut Window, cx: &mut Context<Self>) {
        let pos = window.mouse_position();
        self.share_at(pos, cx);
    }

    /// Writes state to disk immediately (before quitting for an update).
    pub fn save_now(&mut self) {
        self.sync_state_from_tabs();
        let _ = self.state.save_to(&self.state_path);
    }

    // ------------------------------------------------------------ archives, tags, trash

    pub fn compress_selection(&mut self, cx: &mut Context<Self>) {
        let paths = self.view(cx).read(cx).selected_paths();
        let Some(dest) = paths.first().and_then(|p| p.parent()).map(Path::to_path_buf) else { return };
        let name = zen_archive::zip_name_for(&paths);
        self.submit(Job::new(JobKind::Compress { name }, paths, Some(dest)), cx);
    }

    pub fn extract_selection(&mut self, here: bool, cx: &mut Context<Self>) {
        let paths: Vec<PathBuf> = self.view(cx).read(cx).selected_paths().into_iter().filter(|p| zen_archive::is_archive_name(p)).collect();
        if !paths.is_empty() {
            self.submit(Job::new(JobKind::Extract { here }, paths, None), cx);
        }
    }

    /// Adds (`on`) or removes a tag across the selection, then refreshes the dots.
    pub fn toggle_tag(&mut self, name: String, on: bool, cx: &mut Context<Self>) {
        let paths = self.view(cx).read(cx).selected_paths();
        if paths.is_empty() {
            return;
        }
        let task = cx.background_executor().spawn(async move {
            paths.iter().filter_map(|p| zen_mac::tags::toggle_tag(p, &name, on).err().map(|e| (p.clone(), e.to_string()))).collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let errors = task.await;
            let _ = this.update(cx, |this, cx| {
                this.view(cx).update(cx, |v, cx| v.invalidate_tags(cx));
                if let Some((p, e)) = errors.first() {
                    let n = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    this.show_banner(trf("Couldn't tag \"{0}\": {1}", &[&n, &e]), cx);
                }
            });
        })
        .detach();
    }

    /// Restores the selection (or everything) to its original location.
    pub fn restore_from_trash(&mut self, all: bool, _window: &mut Window, cx: &mut Context<Self>) {
        let items = self.view(cx).read(cx).trash_items(!all);
        if items.is_empty() {
            return;
        }
        let (known, unknown): (Vec<_>, Vec<_>) = items.into_iter().partition(|i| i.original.is_some());
        let mut sources = Vec::new();
        let mut targets = Vec::new();
        for it in &known {
            match zen_trash::restore_target(it, None) {
                Ok(t) => {
                    sources.push(it.path.clone());
                    targets.push(t);
                }
                Err(e) => self.show_banner(e.to_string(), cx),
            }
        }
        if !sources.is_empty() {
            self.submit(Job::new(JobKind::RestoreFromTrash { targets }, sources, None), cx);
        }
        if unknown.is_empty() {
            return;
        }
        if cfg!(test) {
            self.show_banner(trf("{0} item(s) have no known original location", &[&unknown.len()]), cx);
            return;
        }
        // Ask where items with an unknown origin should go.
        let answer = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(tr("Restore Here").into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(dirs))) = answer.await else { return };
            let Some(dir) = dirs.into_iter().next() else { return };
            let _ = this.update(cx, |this, cx| {
                let mut sources = Vec::new();
                let mut targets = Vec::new();
                for it in &unknown {
                    if let Ok(t) = zen_trash::restore_target(it, Some(&dir)) {
                        sources.push(it.path.clone());
                        targets.push(t);
                    }
                }
                if !sources.is_empty() {
                    this.submit(Job::new(JobKind::RestoreFromTrash { targets }, sources, None), cx);
                }
            });
        })
        .detach();
    }

    /// Nav-pane tag: every file with that tag, via Spotlight.
    pub fn show_tag(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        if !is_this_mac(&self.current_path()) {
            self.navigate(this_mac(), window, cx);
        }
        let token = if name.contains(char::is_whitespace) { format!("tag:\"{name}\"") } else { format!("tag:{name}") };
        self.set_search_text(token, cx);
    }

    pub fn empty_trash(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let items = self.view(cx).read(cx).trash_items(false);
        if items.is_empty() {
            return;
        }
        let bytes: u64 = items.iter().map(|i| i.size).sum();
        let msg = trf("Permanently erase {0} item(s) in the Trash ({1})?", &[&items.len(), &zen_core::format::size_human(bytes)]);
        let answer = window.prompt(PromptLevel::Warning, &msg, Some(tr("You can't undo this action.")), &[tr("Empty Trash"), tr("Cancel")], cx);
        let paths: Vec<PathBuf> = items.into_iter().map(|i| i.path).collect();
        cx.spawn(async move |this, cx| {
            if answer.await == Ok(0) {
                let _ = this.update(cx, |this, cx| this.submit(Job::new(JobKind::DeletePermanently, paths, None), cx));
            }
        })
        .detach();
    }

    // ------------------------------------------------------------ view prefs

    fn set_mode(&mut self, m: ViewMode, cx: &mut Context<Self>) {
        self.view(cx).update(cx, |v, cx| v.set_mode(m, cx));
    }
    fn view_details(&mut self, _: &ViewDetails, _: &mut Window, cx: &mut Context<Self>) {
        self.set_mode(ViewMode::Details, cx)
    }
    fn view_list(&mut self, _: &ViewList, _: &mut Window, cx: &mut Context<Self>) {
        self.set_mode(ViewMode::List, cx)
    }
    fn view_icons_s(&mut self, _: &ViewIconsSmall, _: &mut Window, cx: &mut Context<Self>) {
        self.set_mode(ViewMode::IconsSmall, cx)
    }
    fn view_icons_m(&mut self, _: &ViewIconsMedium, _: &mut Window, cx: &mut Context<Self>) {
        self.set_mode(ViewMode::IconsMedium, cx)
    }
    fn view_icons_l(&mut self, _: &ViewIconsLarge, _: &mut Window, cx: &mut Context<Self>) {
        self.set_mode(ViewMode::IconsLarge, cx)
    }

    pub fn toggle_hidden_files(&mut self, cx: &mut Context<Self>) {
        self.state.show_hidden = !self.state.show_hidden;
        let v = self.state.show_hidden;
        for t in &self.tabs {
            t.view.update(cx, |fv, cx| fv.set_show_hidden(v, cx));
        }
        self.schedule_save(cx);
        cx.notify();
    }
    fn toggle_hidden(&mut self, _: &ToggleHidden, _: &mut Window, cx: &mut Context<Self>) {
        self.toggle_hidden_files(cx);
    }
    pub fn toggle_extensions(&mut self, cx: &mut Context<Self>) {
        self.state.show_extensions = !self.state.show_extensions;
        let v = self.state.show_extensions;
        for t in &self.tabs {
            t.view.update(cx, |fv, cx| fv.set_show_ext(v, cx));
        }
        self.schedule_save(cx);
        cx.notify();
    }
    fn toggle_ext_action(&mut self, _: &ToggleExtensions, _: &mut Window, cx: &mut Context<Self>) {
        self.toggle_extensions(cx);
    }

    // ------------------------------------------------------------ menus

    fn trash_menu(&self, cx: &App) -> Vec<MenuItem> {
        let n = self.view(cx).read(cx).selection.len();
        vec![
            MenuItem::new(if n > 1 { trf("Restore {0} items", &[&n]) } else { tr("Restore").into() }, |ws, w, cx| ws.restore_from_trash(false, w, cx)),
            MenuItem::new(tr("Quick Look"), |ws, w, cx| ws.dispatch(Box::new(QuickLook), w, cx)).key("Space"),
            MenuItem::separator(),
            MenuItem::new(tr("Delete permanently"), |ws, w, cx| ws.delete_permanently(&DeletePermanently, w, cx)).key("⇧Del"),
            MenuItem::separator(),
            MenuItem::new(tr("Properties"), |ws, w, cx| ws.properties(&Properties, w, cx)).key("⌘I"),
        ]
    }

    /// "Compress to ZIP file" / "Extract all" / "Extract here" entries for the selection.
    fn archive_items(&self, paths: &[PathBuf]) -> Vec<MenuItem> {
        let mut items = vec![MenuItem::separator(), MenuItem::new(tr("Compress to ZIP file"), |ws, _, cx| ws.compress_selection(cx))];
        if !paths.is_empty() && paths.iter().all(|p| zen_archive::is_archive_name(p)) {
            items.push(MenuItem::new(tr("Extract all"), |ws, _, cx| ws.extract_selection(false, cx)));
            items.push(MenuItem::new(tr("Extract here"), |ws, _, cx| ws.extract_selection(true, cx)));
        }
        items
    }

    /// Tag row: the 7 colours plus custom tags already used in the selection/folder.
    pub(crate) fn tag_items(&self, cx: &App) -> Vec<MenuItem> {
        let v = self.view(cx).read(cx);
        let sel: Vec<String> = v.selected_entries().iter().map(|e| e.name.to_string()).collect();
        let sel_tags: Vec<Vec<String>> = sel.iter().map(|n| v.tags_for(n).into_iter().map(|t| t.name).collect()).collect();
        let all_have = |tag: &str| !sel_tags.is_empty() && sel_tags.iter().all(|ts| ts.iter().any(|t| t.eq_ignore_ascii_case(tag)));
        let mut names: Vec<(String, &'static str)> = zen_core::tags::standard_tags(&self.tag_labels)
            .into_iter()
            .map(|t| {
                let dot = match t.color {
                    zen_core::tags::TagColor::Red => "🔴",
                    zen_core::tags::TagColor::Orange => "🟠",
                    zen_core::tags::TagColor::Yellow => "🟡",
                    zen_core::tags::TagColor::Green => "🟢",
                    zen_core::tags::TagColor::Blue => "🔵",
                    zen_core::tags::TagColor::Purple => "🟣",
                    _ => "⚪",
                };
                (t.name, dot)
            })
            .collect();
        for ts in &sel_tags {
            for t in ts {
                if !names.iter().any(|(n, _)| n.eq_ignore_ascii_case(t)) {
                    names.push((t.clone(), "◯"));
                }
            }
        }
        let mut items = vec![MenuItem::separator(), MenuItem::new(tr("Tags"), |_, _, _| {}).enabled(false)];
        for (name, dot) in names {
            let on = all_have(&name);
            let n2 = name.clone();
            items.push(MenuItem::new(format!("{dot}  {name}"), move |ws, _, cx| ws.toggle_tag(n2.clone(), !on, cx)).checked(on));
        }
        items
    }

    fn item_menu(&self, cx: &App) -> Vec<MenuItem> {
        if self.view(cx).read(cx).is_trash_view() {
            return self.trash_menu(cx);
        }
        let v = self.view(cx).read(cx);
        let sel = v.selected_entries();
        let single = sel.len() == 1;
        let first_path = sel.first().map(|e| v.item_path(&e.name));
        let mut items = vec![MenuItem::new(tr("Open"), |ws, w, cx| ws.dispatch(Box::new(Open), w, cx)).key("↩")];
        if let (true, Some(p)) = (single && sel[0].is_navigable(), first_path.clone()) {
            items.push(MenuItem::new(tr("Open in new tab"), move |ws, w, cx| ws.open_in_new_tab(p.clone(), w, cx)));
        }
        if let (true, Some(p)) = (single, first_path.clone()) {
            if !sel[0].is_navigable() {
                let apps = zen_mac::apps_for(&p);
                for app in apps.into_iter().take(6) {
                    let p = p.clone();
                    let label = trf("Open with {0}", &[&app.name]);
                    items.push(MenuItem::new(label, move |_, _, _| {
                        let _ = zen_mac::open_with(&p, &app.path);
                    }));
                }
            }
        }
        items.extend([
            MenuItem::separator(),
            MenuItem::new(tr("Cut"), |ws, w, cx| ws.cut(&Cut, w, cx)).key("⌘X"),
            MenuItem::new(tr("Copy"), |ws, w, cx| ws.copy(&Copy, w, cx)).key("⌘C"),
            MenuItem::new(tr("Paste"), |ws, w, cx| ws.paste(&Paste, w, cx)).key("⌘V").enabled(self.can_paste()),
            MenuItem::separator(),
            MenuItem::new(tr("Rename"), |ws, w, cx| ws.rename(&Rename, w, cx)).key("F2").enabled(!sel.is_empty()),
            MenuItem::new(tr("Delete"), |ws, w, cx| ws.trash(&Trash, w, cx)).key("Del"),
            MenuItem::new(tr("Delete permanently"), |ws, w, cx| ws.delete_permanently(&DeletePermanently, w, cx)).key("⇧Del"),
            MenuItem::separator(),
            MenuItem::new(tr("Copy path"), |ws, w, cx| ws.copy_path(&CopyPath, w, cx)).key("⌥⌘C"),
        ]);
        let sel_paths = v.selected_paths();
        if self.split().is_some() {
            let can = self.other_pane_path().is_some();
            items.push(MenuItem::separator());
            items.push(MenuItem::new(tr("Copy to other pane"), |ws, _, cx| ws.transfer_to_other_pane(false, cx)).key("F5").enabled(can));
            items.push(MenuItem::new(tr("Move to other pane"), |ws, _, cx| ws.transfer_to_other_pane(true, cx)).key("F6").enabled(can));
        }
        items.push(MenuItem::new(tr("Share…"), |ws, _, cx| {
            let pos = ws.last_menu_pos;
            ws.share_at(pos, cx);
        }).enabled(self.can_share(cx)));
        items.extend(self.archive_items(&sel_paths));
        items.extend(self.tag_items(cx));
        items.push(MenuItem::separator());
        if let (true, Some(p)) = (single && sel[0].is_navigable(), first_path) {
            let pinned = self.state.pins.contains(&p);
            items.push(MenuItem::new(
                if pinned { tr("Unpin from Quick access") } else { tr("Pin to Quick access") },
                move |ws, _, cx| ws.toggle_pin(p.clone(), cx),
            ));
        }
        items.extend([
            MenuItem::new(tr("Open in Terminal"), |ws, w, cx| ws.open_in_terminal(&OpenInTerminal, w, cx)),
            MenuItem::new(tr("Reveal in Finder"), |ws, w, cx| ws.reveal_in_finder(&RevealInFinder, w, cx)),
            MenuItem::separator(),
            MenuItem::new(tr("Properties"), |ws, w, cx| ws.properties(&Properties, w, cx)).key("⌘I"),
        ]);
        items
    }

    fn background_menu(&self, cx: &App) -> Vec<MenuItem> {
        let v = self.view(cx).read(cx);
        let mode = v.prefs.mode;
        let can = self.can_paste();
        vec![
            MenuItem::new(tr("Details"), |ws, _, cx| ws.set_mode(ViewMode::Details, cx)).checked(mode == ViewMode::Details),
            MenuItem::new(tr("List"), |ws, _, cx| ws.set_mode(ViewMode::List, cx)).checked(mode == ViewMode::List),
            MenuItem::new(tr("Large icons"), |ws, _, cx| ws.set_mode(ViewMode::IconsLarge, cx)).checked(mode == ViewMode::IconsLarge),
            MenuItem::new(tr("Medium icons"), |ws, _, cx| ws.set_mode(ViewMode::IconsMedium, cx)).checked(mode == ViewMode::IconsMedium),
            MenuItem::new(tr("Small icons"), |ws, _, cx| ws.set_mode(ViewMode::IconsSmall, cx)).checked(mode == ViewMode::IconsSmall),
            MenuItem::separator(),
            MenuItem::new(tr("Refresh"), |ws, w, cx| ws.refresh(&Refresh, w, cx)).key("F5"),
            MenuItem::new(tr("Paste"), |ws, w, cx| ws.paste(&Paste, w, cx)).key("⌘V").enabled(can),
            MenuItem::new(self.undo_label().unwrap_or_else(|| tr("Undo").into()), |ws, w, cx| ws.undo(&Undo, w, cx))
                .key("⌘Z")
                .enabled(self.undo.peek_undo().is_some()),
            MenuItem::separator(),
            MenuItem::new(tr("New folder"), |ws, w, cx| ws.new_folder(&NewFolder, w, cx)).key("⇧⌘N").enabled(can),
            MenuItem::new(tr("New text document"), |ws, w, cx| ws.new_file(&NewFile, w, cx)).enabled(can),
            MenuItem::separator(),
            MenuItem::new(tr("Open in Terminal"), |ws, w, cx| ws.open_in_terminal(&OpenInTerminal, w, cx)).enabled(can),
            MenuItem::new(tr("Properties"), |ws, w, cx| ws.properties(&Properties, w, cx)).key("⌘I").enabled(can),
        ]
    }

    pub fn sort_menu(&self, cx: &App) -> Vec<MenuItem> {
        let p = self.view(cx).read(cx).prefs;
        let col = |c: SortColumn, label: &'static str| {
            MenuItem::new(label, move |ws, _, cx| {
                let s = ws.view(cx).read(cx).prefs.sort;
                let s = zen_core::SortSpec { column: c, ascending: s.ascending };
                ws.view(cx).update(cx, |v, cx| v.set_sort(s, cx));
            })
            .checked(p.sort.column == c)
        };
        let dir = |asc: bool, label: &'static str| {
            MenuItem::new(label, move |ws, _, cx| {
                let s = ws.view(cx).read(cx).prefs.sort;
                let s = zen_core::SortSpec { column: s.column, ascending: asc };
                ws.view(cx).update(cx, |v, cx| v.set_sort(s, cx));
            })
            .checked(p.sort.ascending == asc)
        };
        let grp = |g: zen_core::GroupBy, label: &'static str| {
            MenuItem::new(label, move |ws, _, cx| ws.view(cx).update(cx, |v, cx| v.set_group(g, cx))).checked(p.group == g)
        };
        vec![
            col(SortColumn::Name, tr("Name")),
            col(SortColumn::Modified, tr("Date modified")),
            col(SortColumn::Type, tr("Type")),
            col(SortColumn::Size, tr("Size")),
            MenuItem::separator(),
            dir(true, tr("Ascending")),
            dir(false, tr("Descending")),
            MenuItem::separator(),
            grp(zen_core::GroupBy::None, tr("Group by: (None)")),
            grp(zen_core::GroupBy::Type, tr("Group by: Type")),
            grp(zen_core::GroupBy::DateModified, tr("Group by: Date modified")),
            grp(zen_core::GroupBy::Size, tr("Group by: Size")),
        ]
    }

    pub fn view_menu(&self, cx: &App) -> Vec<MenuItem> {
        let mode = self.view(cx).read(cx).prefs.mode;
        vec![
            MenuItem::new(tr("Large icons"), |ws, _, cx| ws.set_mode(ViewMode::IconsLarge, cx)).checked(mode == ViewMode::IconsLarge).key("⌘1"),
            MenuItem::new(tr("Medium icons"), |ws, _, cx| ws.set_mode(ViewMode::IconsMedium, cx)).checked(mode == ViewMode::IconsMedium),
            MenuItem::new(tr("Small icons"), |ws, _, cx| ws.set_mode(ViewMode::IconsSmall, cx)).checked(mode == ViewMode::IconsSmall),
            MenuItem::new(tr("List"), |ws, _, cx| ws.set_mode(ViewMode::List, cx)).checked(mode == ViewMode::List).key("⌘2"),
            MenuItem::new(tr("Details"), |ws, _, cx| ws.set_mode(ViewMode::Details, cx)).checked(mode == ViewMode::Details).key("⌘3"),
            MenuItem::separator(),
            MenuItem::new(tr("Preview pane"), |ws, _, cx| ws.set_right_pane(RightPane::Preview, cx)).checked(self.state.right_pane == RightPane::Preview).key("⇧⌘P"),
            MenuItem::new(tr("Details pane"), |ws, _, cx| ws.set_right_pane(RightPane::Details, cx)).checked(self.state.right_pane == RightPane::Details).key("⌥⇧⌘P"),
            MenuItem::separator(),
            MenuItem::new(tr("Hidden items"), |ws, _, cx| ws.toggle_hidden_files(cx)).checked(self.state.show_hidden).key("⇧⌘."),
            MenuItem::new(tr("File name extensions"), |ws, _, cx| ws.toggle_extensions(cx)).checked(self.state.show_extensions),
        ]
    }

    pub fn new_menu(&self) -> Vec<MenuItem> {
        let can = self.can_paste();
        vec![
            MenuItem::new(tr("Folder"), |ws, w, cx| ws.new_folder(&NewFolder, w, cx)).key("⇧⌘N").enabled(can),
            MenuItem::new(tr("Text document"), |ws, w, cx| ws.new_file(&NewFile, w, cx)).enabled(can),
        ]
    }

    pub fn more_menu(&self, cx: &App) -> Vec<MenuItem> {
        let has_sel = !self.view(cx).read(cx).selection.is_empty();
        let can_other = self.other_pane_path().is_some() && has_sel;
        vec![
            MenuItem::new(if self.split().is_some() { tr("Separate views") } else { tr("Split view") }, |ws, w, cx| ws.toggle_split(&ToggleSplit, w, cx)).key("⌘\\"),
            MenuItem::new(tr("Copy to other pane"), |ws, _, cx| ws.transfer_to_other_pane(false, cx)).key("F5").enabled(can_other),
            MenuItem::new(tr("Move to other pane"), |ws, _, cx| ws.transfer_to_other_pane(true, cx)).key("F6").enabled(can_other),
            MenuItem::separator(),
            MenuItem::new(self.undo_label().unwrap_or_else(|| tr("Undo").into()), |ws, w, cx| ws.undo(&Undo, w, cx))
                .key("⌘Z")
                .enabled(self.undo.peek_undo().is_some()),
            MenuItem::new(self.redo_label().unwrap_or_else(|| tr("Redo").into()), |ws, w, cx| ws.redo(&Redo, w, cx))
                .key("⇧⌘Z")
                .enabled(self.undo.peek_redo().is_some()),
            MenuItem::separator(),
            MenuItem::new(tr("Select all"), |ws, w, cx| ws.dispatch(Box::new(SelectAll), w, cx)).key("⌘A"),
            MenuItem::new(tr("Copy path"), |ws, w, cx| ws.copy_path(&CopyPath, w, cx)).key("⌥⌘C"),
            MenuItem::new(tr("Open in Terminal"), |ws, w, cx| ws.open_in_terminal(&OpenInTerminal, w, cx)),
            MenuItem::new(tr("Delete permanently"), |ws, w, cx| ws.delete_permanently(&DeletePermanently, w, cx)).enabled(has_sel),
            MenuItem::separator(),
            MenuItem::new(tr("Properties"), |ws, w, cx| ws.properties(&Properties, w, cx)).key("⌘I"),
            MenuItem::separator(),
            MenuItem::new(tr("Appearance…"), |ws, w, cx| ws.open_appearance(w, cx)).key("⌘,"),
        ]
    }

    pub fn crumb_menu(&self, dir: &Path) -> Vec<MenuItem> {
        let mut subdirs: Vec<PathBuf> = std::fs::read_dir(dir)
            .map(|rd| {
                rd.flatten()
                    .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                    .filter(|e| self.state.show_hidden || !e.file_name().to_string_lossy().starts_with('.'))
                    .map(|e| e.path())
                    .collect()
            })
            .unwrap_or_default();
        subdirs.sort_by(|a, b| {
            natord_cmp(&a.file_name().unwrap_or_default().to_string_lossy(), &b.file_name().unwrap_or_default().to_string_lossy())
        });
        subdirs
            .into_iter()
            .take(40)
            .map(|p| {
                let label = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                MenuItem::new(label, move |ws, w, cx| ws.navigate(p.clone(), w, cx))
            })
            .collect()
    }

    /// Shows a menu: a native NSMenu in the app, a GPUI-drawn one in headless tests.
    pub fn open_menu(&mut self, position: Point<Pixels>, items: Vec<MenuItem>, window: &mut Window, cx: &mut Context<Self>) {
        self.last_menu_pos = position;
        let native = !cfg!(test) && std::env::var_os("ZEN_GPUI_MENUS").is_none();
        if native {
            let spec: Vec<zen_mac::menu::NativeMenuItem> = items
                .iter()
                .map(|i| zen_mac::menu::NativeMenuItem {
                    label: i.label.to_string(),
                    enabled: i.enabled,
                    checked: i.checked,
                    separator: i.handler.is_none(),
                    shortcut: i.shortcut.as_ref().map(|s| s.to_string()),
                })
                .collect();
            let (tx, rx) = async_channel::bounded::<Option<usize>>(1);
            zen_mac::menu::popup(spec, f32::from(position.x) as f64, f32::from(position.y) as f64, move |pick| {
                let _ = tx.send_blocking(pick);
            });
            cx.spawn_in(window, async move |this, cx| {
                let pick = rx.recv().await.ok().flatten();
                let _ = this.update_in(cx, |this, window, cx| match pick {
                    Some(ix) => this.run_menu_item(ix, window, cx),
                    None => {
                        this.menu = None;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        self.menu = Some(ContextMenu { position, items, native });
        cx.notify();
    }

    pub fn run_menu_item(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let handler = self.menu.as_ref().and_then(|m| m.items.get(ix)).filter(|i| i.enabled).and_then(|i| i.handler.clone());
        self.menu = None;
        if let Some(h) = handler {
            self.focus_view(window, cx);
            h(self, window, cx);
        }
        cx.notify();
    }

    fn dispatch(&mut self, action: Box<dyn gpui::Action>, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_view(window, cx);
        window.dispatch_action(action, cx);
    }

    fn cancel(&mut self, _: &Cancel, _: &mut Window, cx: &mut Context<Self>) {
        if self.menu.take().is_some() || self.props.is_some() {
            self.close_props(cx);
            cx.notify();
        } else {
            cx.propagate();
        }
    }

    // ------------------------------------------------------------ properties

    fn properties(&mut self, _: &Properties, _: &mut Window, cx: &mut Context<Self>) {
        let mut paths = self.selected_paths(cx);
        if paths.is_empty() {
            let cur = self.current_path();
            if is_this_mac(&cur) {
                return;
            }
            paths.push(cur);
        }
        let first = paths[0].clone();
        let meta = std::fs::metadata(&first).ok();
        let (title, kind) = if paths.len() == 1 {
            let entry = first.parent().and_then(|d| zen_core::Entry::read(d, &first.file_name()?.to_string_lossy()).ok());
            (
                self.path_label(&first),
                entry.map(|e| e.type_label()).unwrap_or_else(|| tr("File folder").into()),
            )
        } else {
            (trn(paths.len() as u64, "{0} item", "{0} items"), tr("Multiple types").into())
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let c2 = cancel.clone();
        let p2 = paths.clone();
        let compute = cx.background_executor().spawn(async move {
            let mut acc = (0u64, 0u64, 0u64);
            for p in &p2 {
                walk_size(p, &c2, &mut acc);
            }
            acc
        });
        let task = cx.spawn(async move |this, cx| {
            let size = compute.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(d) = this.props.as_mut() {
                    d.size = Some(size);
                    cx.notify();
                }
            });
        });
        self.props = Some(PropsDialog {
            title,
            kind,
            is_folder: paths.len() == 1 && std::fs::symlink_metadata(&first).is_ok_and(|m| m.is_dir()),
            location: first.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default(),
            icon_path: (paths.len() == 1).then(|| first.clone()),
            created: meta.as_ref().and_then(|m| m.created().ok()),
            modified: meta.as_ref().and_then(|m| m.modified().ok()),
            size: None,
            cancel,
            _task: Some(task),
        });
        cx.notify();
    }

    pub fn close_props(&mut self, cx: &mut Context<Self>) {
        if let Some(d) = self.props.take() {
            d.cancel.store(true, Ordering::Relaxed);
        }
        cx.notify();
    }

    // ------------------------------------------------------------ devices & pins

    fn on_device_events(&mut self, events: Vec<DeviceEvent>, cx: &mut Context<Self>) {
        for ev in events {
            match ev {
                DeviceEvent::Appeared(v) => {
                    if !self.volumes.iter().any(|x| x.id == v.id) {
                        self.volumes.push(v);
                    }
                }
                DeviceEvent::Disappeared(id) => self.volumes.retain(|v| v.id != id),
                DeviceEvent::Changed(v) => {
                    if let Some(slot) = self.volumes.iter_mut().find(|x| x.id == v.id) {
                        *slot = v;
                    }
                }
            }
        }
        self.volumes.sort_by(|a, b| b.is_root.cmp(&a.is_root).then(a.name.cmp(&b.name)));
        self.cloud = zen_core::paths::cloud_locations(&zen_core::paths::home());
        let vols = self.volumes.clone();
        for t in &self.tabs {
            t.view.update(cx, |v, cx| v.set_volumes(vols.clone(), cx));
        }
        cx.notify();
    }

    pub fn eject(&mut self, mount: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.path_label(&mount);
        self.show_banner(trf("Ejecting {0}…", &[&name]), cx);
        let task = cx.background_executor().spawn({
            let mount = mount.clone();
            async move { zen_devices::eject(&mount) }
        });
        cx.spawn_in(window, async move |this, cx| {
            let res = task.await;
            let _ = this.update_in(cx, |this, window, cx| match res {
                Ok(()) => this.show_banner(trf("{0} can now be safely removed.", &[&name]), cx),
                Err(e) => {
                    this.banner = None;
                    // Fire-and-forget alert; the answer isn't needed.
                    drop(window.prompt(PromptLevel::Warning, &trf("Problem ejecting \"{0}\"", &[&name]), Some(&e.to_string()), &[tr("OK")], cx));
                }
            });
        })
        .detach();
    }

    pub fn toggle_pin(&mut self, p: PathBuf, cx: &mut Context<Self>) {
        if let Some(i) = self.state.pins.iter().position(|x| *x == p) {
            self.state.pins.remove(i);
        } else {
            self.state.pins.push(p);
        }
        self.schedule_save(cx);
        cx.notify();
    }

    // ------------------------------------------------------------ misc

    pub fn show_banner(&mut self, msg: String, cx: &mut Context<Self>) {
        self.banner = Some((msg, Instant::now()));
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(5)).await;
            let _ = this.update(cx, |this, cx| {
                if this.banner.as_ref().is_some_and(|b| b.1.elapsed() >= Duration::from_millis(4900)) {
                    this.banner = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn sync_state_from_tabs(&mut self) {
        self.state.tabs = self.tabs.iter().map(|t| t.history.current().to_path_buf()).collect();
        self.state.active_tab = self.active;
        self.state.split = None;
        self.state.splits = self
            .pairs
            .iter()
            .filter_map(|p| Some(SplitState { left: self.ix_of(p.left)?, right: self.ix_of(p.right)?, ratio: p.ratio }))
            .collect();
    }

    pub fn ix_of(&self, id: u64) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }

    /// The pair a tab belongs to (by index).
    pub fn pair_of(&self, ix: usize) -> Option<Pair> {
        let id = self.tabs.get(ix)?.id;
        self.pairs.iter().copied().find(|p| p.left == id || p.right == id)
    }

    /// The split currently on screen (the active tab's pair), as tab indices.
    pub fn split(&self) -> Option<SplitState> {
        let p = self.pair_of(self.active)?;
        Some(SplitState { left: self.ix_of(p.left)?, right: self.ix_of(p.right)?, ratio: p.ratio })
    }

    pub fn set_split_ratio(&mut self, ratio: f32) {
        let Some(id) = self.tabs.get(self.active).map(|t| t.id) else { return };
        if let Some(p) = self.pairs.iter_mut().find(|p| p.left == id || p.right == id) {
            p.ratio = ratio.clamp(0.2, 0.8);
        }
    }

    /// Keeps each pair adjacent in the strip (right immediately after left), preserving the
    /// active tab. Drops pairs whose tabs no longer exist.
    fn normalize_pairs(&mut self) {
        let active_id = self.tabs.get(self.active).map(|t| t.id);
        let ids: Vec<u64> = self.tabs.iter().map(|t| t.id).collect();
        self.pairs.retain(|p| ids.contains(&p.left) && ids.contains(&p.right) && p.left != p.right);
        for p in self.pairs.clone() {
            let (Some(li), Some(ri)) = (self.ix_of(p.left), self.ix_of(p.right)) else { continue };
            if ri != li + 1 {
                let t = self.tabs.remove(ri);
                let li = self.ix_of(p.left).unwrap_or(0);
                self.tabs.insert(li + 1, t);
            }
        }
        if let Some(a) = active_id.and_then(|id| self.ix_of(id)) {
            self.active = a;
        }
    }

    /// Groups `left` and `right` (indices) into a pair, splitting either out of an existing pair.
    fn make_pair(&mut self, left: usize, right: usize, ratio: f32) {
        let (l, r) = (self.tabs[left].id, self.tabs[right].id);
        self.pairs.retain(|p| p.left != l && p.right != l && p.left != r && p.right != r);
        self.pairs.push(Pair { left: l, right: r, ratio });
        self.normalize_pairs();
    }

    // ------------------------------------------------------------ split view

    /// Shows tab `ix` in a right-hand pane beside the focused tab (drag-to-snap / ⌘\).
    pub fn snap_tab_right(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if ix >= self.tabs.len() {
            return;
        }
        let mut left = self.active;
        if left == ix {
            // Snapping the only visible tab: pair it with a neighbour, or a fresh This Mac tab.
            left = if self.tabs.len() > 1 {
                if ix == 0 { 1 } else { ix - 1 }
            } else {
                self.open_tab(this_mac(), window, cx);
                self.tabs.len() - 1
            };
        }
        let right_id = self.tabs[ix].id;
        self.make_pair(left, ix, 0.5);
        self.snap_hint = false;
        let ix = self.ix_of(right_id).unwrap_or(ix);
        self.activate_tab(ix, window, cx);
    }

    /// "Separate views": ungroups the active tab's pair (both stay as normal tabs).
    pub fn unsplit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.tabs.get(self.active).map(|t| t.id) else { return };
        let before = self.pairs.len();
        self.pairs.retain(|p| p.left != id && p.right != id);
        if self.pairs.len() != before {
            self.activate_tab(self.active, window, cx);
        }
    }

    pub fn toggle_split_for_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_split(&ToggleSplit, window, cx);
    }

    fn toggle_split(&mut self, _: &ToggleSplit, window: &mut Window, cx: &mut Context<Self>) {
        if self.split().is_some() {
            self.unsplit(window, cx);
            return;
        }
        // Pair with the next ungrouped tab, or a new This Mac tab.
        let left = self.active;
        let candidate = (1..self.tabs.len()).map(|k| (left + k) % self.tabs.len()).find(|&i| self.pair_of(i).is_none());
        let right = match candidate {
            Some(i) => i,
            None => {
                self.open_tab(this_mac(), window, cx);
                self.tabs.len() - 1
            }
        };
        let left_id = self.tabs[left].id;
        self.make_pair(left, right, 0.5);
        let left = self.ix_of(left_id).unwrap_or(0);
        self.activate_tab(left, window, cx);
    }

    /// The tab shown in the other pane, if split.
    pub fn other_pane(&self) -> Option<usize> {
        self.split().map(|s| if self.active == s.left { s.right } else { s.left })
    }

    pub fn other_pane_path(&self) -> Option<PathBuf> {
        let p = self.tabs.get(self.other_pane()?)?.history.current().to_path_buf();
        (!is_this_mac(&p) && !is_trash(&p)).then_some(p)
    }

    fn focus_other_pane(&mut self, _: &FocusOtherPane, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(o) = self.other_pane() {
            self.activate_tab(o, window, cx);
        }
    }

    /// Copies (or moves) the selection into the other pane's folder.
    pub fn transfer_to_other_pane(&mut self, mv: bool, cx: &mut Context<Self>) {
        let Some(dest) = self.other_pane_path() else { return };
        let paths = self.view(cx).read(cx).selected_paths();
        if paths.is_empty() || self.view(cx).read(cx).is_trash_view() {
            return;
        }
        let kind = if mv { JobKind::Move } else { JobKind::Copy };
        self.submit(Job::new(kind, paths, Some(dest)), cx);
    }

    fn copy_to_other_pane(&mut self, _: &CopyToOtherPane, window: &mut Window, cx: &mut Context<Self>) {
        if self.split().is_none() {
            // Outside split view F5 keeps its Explorer meaning: Refresh.
            self.refresh(&Refresh, window, cx);
            return;
        }
        self.transfer_to_other_pane(false, cx);
    }

    fn move_to_other_pane(&mut self, _: &MoveToOtherPane, _: &mut Window, cx: &mut Context<Self>) {
        self.transfer_to_other_pane(true, cx);
    }

    pub fn persist(&mut self, cx: &mut Context<Self>) {
        self.schedule_save(cx);
    }

    fn schedule_save(&mut self, cx: &mut Context<Self>) {
        self.save_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(800)).await;
            let Ok((state, path)) = this.update(cx, |this, _| {
                this.sync_state_from_tabs();
                (this.state.clone(), this.state_path.clone())
            }) else {
                return;
            };
            cx.background_executor()
                .spawn(async move {
                    let _ = state.save_to(&path);
                })
                .await;
        }));
    }

    /// Wires all Workspace-level action handlers onto the root element.
    pub fn register_actions(&self, el: gpui::Stateful<gpui::Div>, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        use gpui::InteractiveElement;
        el.on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_action(cx.listener(Self::rename))
            .on_action(cx.listener(Self::trash))
            .on_action(cx.listener(Self::delete_permanently))
            .on_action(cx.listener(Self::new_folder))
            .on_action(cx.listener(Self::new_file))
            .on_action(cx.listener(Self::properties))
            .on_action(cx.listener(|this, _: &ShowAppearance, window, cx| this.open_appearance(window, cx)))
            .on_action(cx.listener(|this, _: &WhatsNew, window, cx| this.open_whats_new(window, cx)))
            .on_action(cx.listener(Self::copy_path))
            .on_action(cx.listener(Self::open_in_terminal))
            .on_action(cx.listener(Self::reveal_in_finder))
            .on_action(cx.listener(Self::go_up))
            .on_action(cx.listener(Self::go_back))
            .on_action(cx.listener(Self::go_forward))
            .on_action(cx.listener(Self::refresh))
            .on_action(cx.listener(Self::focus_address))
            .on_action(cx.listener(Self::focus_search))
            .on_action(cx.listener(Self::new_tab))
            .on_action(cx.listener(Self::close_tab))
            .on_action(cx.listener(Self::reopen_tab))
            .on_action(cx.listener(Self::next_tab))
            .on_action(cx.listener(Self::prev_tab))
            .on_action(cx.listener(Self::toggle_hidden))
            .on_action(cx.listener(Self::toggle_ext_action))
            .on_action(cx.listener(Self::view_details))
            .on_action(cx.listener(Self::view_list))
            .on_action(cx.listener(Self::view_icons_s))
            .on_action(cx.listener(Self::view_icons_m))
            .on_action(cx.listener(Self::view_icons_l))
            .on_action(cx.listener(Self::toggle_preview_pane))
            .on_action(cx.listener(Self::about))
            .on_action(cx.listener(Self::toggle_split))
            .on_action(cx.listener(Self::focus_other_pane))
            .on_action(cx.listener(Self::copy_to_other_pane))
            .on_action(cx.listener(Self::move_to_other_pane))
            .on_action(cx.listener(Self::share_action))
            .on_action(cx.listener(Self::check_for_updates_action))
            .on_action(cx.listener(Self::toggle_auto_update))
            .on_action(cx.listener(Self::toggle_details_pane))
            .capture_action(cx.listener(Self::cancel))
    }

    pub fn can_go_back(&self) -> bool {
        self.tabs[self.active].history.can_back()
    }
    pub fn can_go_forward(&self) -> bool {
        self.tabs[self.active].history.can_forward()
    }
}

fn natord_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    // zen_core uses natord internally; keep the same ordering for menus.
    let ea = zen_core::Entry { name: a.into(), ext: Default::default(), kind: zen_core::EntryKind::Dir, size: 0, modified: None, created: None, flags: Default::default() };
    let eb = zen_core::Entry { name: b.into(), ..ea.clone() };
    zen_core::SortSpec::default().compare(&ea, &eb)
}

fn walk_size(p: &Path, cancel: &AtomicBool, acc: &mut (u64, u64, u64)) {
    if cancel.load(Ordering::Relaxed) {
        return;
    }
    let Ok(m) = std::fs::symlink_metadata(p) else { return };
    if m.is_dir() {
        acc.2 += 1;
        if let Ok(rd) = std::fs::read_dir(p) {
            for e in rd.flatten() {
                walk_size(&e.path(), cancel, acc);
            }
        }
    } else {
        acc.0 += m.len();
        acc.1 += 1;
    }
}

fn job_title(job: &Job, ws: &Workspace) -> String {
    let n = job.sources.len();
    let items = if n == 1 {
        trf("\"{0}\"", &[&job.sources[0].file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()])
    } else {
        trn(n as u64, "{0} item", "{0} items")
    };
    let to = job.dest.as_deref().map(|d| ws.path_label(d)).unwrap_or_default();
    match &job.kind {
        JobKind::Copy => trf("Copying {0} to {1}", &[&items, &to]),
        JobKind::Move => trf("Moving {0} to {1}", &[&items, &to]),
        JobKind::Trash => trf("Deleting {0}", &[&items]),
        JobKind::DeletePermanently => trf("Permanently deleting {0}", &[&items]),
        JobKind::Rename { new_name } => trf("Renaming to \"{0}\"", &[new_name]),
        JobKind::RenameMany { .. } => trf("Renaming {0}", &[&items]),
        JobKind::NewFolder { .. } => tr("Creating folder").into(),
        JobKind::NewFile { .. } => tr("Creating file").into(),
        JobKind::Compress { name } => trf("Compressing {0} to \"{1}\"", &[&items, name]),
        JobKind::Extract { .. } => trf("Extracting {0}", &[&items]),
        JobKind::RestoreFromTrash { .. } => trf("Restoring {0}", &[&items]),
    }
}
