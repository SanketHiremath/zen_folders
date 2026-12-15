//! One tab's folder contents: listing, live updates, sort/group/filter, selection, rename,
//! drag & drop, and the Details / List / Icons / This Mac renderings.

use zen_core::i18n::{tr, trf, trn};
use crate::fit_text::fit_text;
use crate::actions::*;
use crate::assets::icon;
use crate::icons::{self, IconKey};
use crate::selection::Selection;
use crate::state::{FolderPrefs, ViewMode};
use crate::text_input::{InputEvent, TextInput};
use crate::theme::{theme, Theme};
use compact_str::CompactString;
use gpui::{
    div, img, prelude::*, px, svg, uniform_list, AnyElement, App, Context, Entity, EventEmitter,
    ExternalPaths, FocusHandle, Focusable, FontWeight, Global, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, Pixels, Point, ScrollStrategy, SharedString, Subscription,
    Task, UniformListScrollHandle, Window,
};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Instant, SystemTime};
use zen_core::{format, Entry, EntryKind, Filter, GroupBy, ListError, SortColumn, SortSpec};
use zen_devices::Volume;
use zen_watch::Diff;
use zen_search::{Query, SearchEvent, SearchOpts, Summary};
use std::collections::HashMap;

pub const ROW_H: f32 = 26.;
/// Width of the search-results Folder column.
pub const FOLDER_COL_W: f32 = 220.;
/// Pseudo-location for the "This Mac" drives overview.
pub const THIS_MAC: &str = "zen://this-mac";

/// Pseudo-location for the Trash (Recycle Bin view).
pub const TRASH: &str = "zen://trash";

pub fn trash() -> PathBuf {
    PathBuf::from(TRASH)
}
pub fn is_trash(p: &Path) -> bool {
    p.as_os_str() == TRASH
}

/// Which trash folders the Trash view lists (system, or a test override).
pub struct TrashConfig(pub zen_trash::TrashRoots);
impl Global for TrashConfig {}

pub fn this_mac() -> PathBuf {
    PathBuf::from(THIS_MAC)
}
pub fn is_this_mac(p: &Path) -> bool {
    p.as_os_str() == THIS_MAC
}

/// Paths currently on the clipboard as "cut" (rendered dimmed).
#[derive(Default)]
pub struct CutSet(pub HashSet<PathBuf>);
impl Global for CutSet {}

/// Payload for in-app drags.
#[derive(Clone)]
pub struct DraggedFiles {
    pub paths: Vec<PathBuf>,
}

/// Header being dragged to reorder columns.
#[derive(Clone)]
pub struct DraggedColumn {
    ix: usize,
    label: SharedString,
}

impl Render for DraggedColumn {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        div().px_2().py_1().rounded_sm().bg(t.popover).border_1().border_color(t.border).text_xs().text_color(t.text).shadow_md().child(self.label.clone())
    }
}

struct DragPreview {
    label: SharedString,
}

impl Render for DragPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        div()
            .px_3()
            .py_1()
            .rounded_md()
            .bg(t.accent)
            .text_color(t.accent_text)
            .text_sm()
            .shadow_lg()
            .child(self.label.clone())
    }
}

#[derive(Clone, Debug)]
pub enum FolderEvent {
    Navigate(PathBuf),
    /// Eject button on a This Mac drive tile.
    Eject(PathBuf),
    /// ⌘-double-click or middle-click on a folder.
    OpenInNewTab(PathBuf),
    /// Rename was asked for with several items selected.
    BatchRename,
    OpenFiles(Vec<PathBuf>),
    /// Right-click; `on_item` is false for the empty background.
    ContextMenu { position: Point<Pixels>, on_item: bool },
    /// Rename committed in the inline editor.
    RenameCommit { from: PathBuf, new_name: String },
    /// Files dropped onto `dest` (in-app drag or from another app).
    Drop { paths: Vec<PathBuf>, dest: PathBuf, force_copy: bool },
    /// The folder was deleted or its volume unmounted.
    Gone,
    /// Selection, contents or prefs changed (refresh chrome/status bar).
    Changed,
    PrefsChanged(FolderPrefs),
    /// Column widths (by logical column) and display order.
    ColumnsChanged([f32; 4], [usize; 4]),
    /// Space pressed (not part of a type-ahead name).
    QuickLook,
}

#[derive(Clone)]
enum Row {
    Header(SharedString, usize),
    Item(usize),
}

/// Rubber-band selection in progress. Y coordinates are in list-content space (scroll-independent).
struct Marquee {
    start: Point<Pixels>,
    current: Point<Pixels>,
    /// Selection before the drag (kept when ⌘ is held).
    base: Option<Selection>,
}

/// Recursive / Spotlight search shown in place of the folder listing.
pub struct SearchState {
    pub text: String,
    /// Results' names are relative to this (search root, or `/` for Spotlight).
    pub base: PathBuf,
    pub running: bool,
    pub scanned: usize,
    pub summary: Option<Summary>,
    pub error: Option<String>,
    pub content_term: Option<String>,
    locations: HashMap<CompactString, String>,
    matches: HashMap<CompactString, Vec<(u64, String)>>,
    cancel: Arc<AtomicBool>,
    saved_selection: Vec<CompactString>,
    _task: Option<Task<()>>,
}

impl Drop for SearchState {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// Trash view data: the trash items behind each row.
struct TrashState {
    items: HashMap<CompactString, zen_trash::TrashItem>,
    locations: HashMap<CompactString, String>,
}

struct Renaming {
    name: CompactString,
    input: Entity<TextInput>,
    _subs: Vec<Subscription>,
}

pub struct FolderView {
    pub path: PathBuf,
    entries: Vec<Entry>,
    rows: Vec<Row>,
    pub prefs: FolderPrefs,
    filter: Filter,
    show_ext: bool,
    pub selection: Selection,
    loading: bool,
    error: Option<ListError>,
    generation: u64,
    _list_task: Option<Task<()>>,
    _watch: Option<zen_watch::WatchHandle>,
    _watch_task: Option<Task<()>>,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    renaming: Option<Renaming>,
    typeahead: (String, Instant),
    columns: [f32; 4],
    col_order: [usize; 4],
    resizing: Option<(usize, Pixels, f32)>,
    /// Names to select (and optionally rename) once they show up in the listing.
    pending_select: Vec<CompactString>,
    pending_rename: Option<CompactString>,
    volumes: Vec<Volume>,
    drop_hover: Option<CompactString>,
    content_width: Pixels,
    rename_next_render: Option<CompactString>,
    /// Set by an item's mouse-down so the background handler (which runs after it) doesn't
    /// clear the selection for the same event.
    item_hit: bool,
    marquee: Option<Marquee>,
    pub search: Option<SearchState>,
    trash_state: Option<TrashState>,
    /// Press on an already-selected item: narrow to it on mouse-up unless the press became a drag.
    pending_collapse: Option<(CompactString, Point<Pixels>)>,
    tag_cache: std::cell::RefCell<HashMap<PathBuf, Vec<zen_core::tags::Tag>>>,
}

impl EventEmitter<FolderEvent> for FolderView {}

impl Focusable for FolderView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl FolderView {
    pub fn new(
        path: PathBuf,
        prefs: FolderPrefs,
        show_hidden: bool,
        show_ext: bool,
        columns: [f32; 4],
        col_order: [usize; 4],
        cx: &mut Context<Self>,
    ) -> Self {
        let mut v = Self {
            path,
            entries: Vec::new(),
            rows: Vec::new(),
            prefs,
            filter: Filter { show_hidden, query: String::new() },
            show_ext,
            selection: Selection::default(),
            loading: false,
            error: None,
            generation: 0,
            _list_task: None,
            _watch: None,
            _watch_task: None,
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
            renaming: None,
            typeahead: (String::new(), Instant::now()),
            columns,
            col_order,
            resizing: None,
            pending_select: Vec::new(),
            pending_rename: None,
            volumes: Vec::new(),
            drop_hover: None,
            content_width: px(800.),
            rename_next_render: None,
            item_hit: false,
            marquee: None,
            search: None,
            trash_state: None,
            pending_collapse: None,
            tag_cache: Default::default(),
        };
        v.load(cx);
        v
    }

    // ---------------------------------------------------------------- data

    /// Navigates this view to `path` (history is the Workspace's job).
    pub fn set_path(&mut self, path: PathBuf, prefs: FolderPrefs, cx: &mut Context<Self>) {
        self.path = path;
        self.prefs = prefs;
        self.search = None;
        self.filter.query.clear();
        self.selection.clear();
        self.renaming = None;
        self.load(cx);
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = self.search.as_ref().map(|s| s.text.clone()) {
            self.search = None;
            self.start_search(&text, cx);
            return;
        }
        self.load(cx);
    }

    /// Real path of a row (search results store a path relative to the search base).
    pub fn item_path(&self, name: &str) -> PathBuf {
        self.icon_base().join(name)
    }

    fn icon_base(&self) -> &Path {
        if is_trash(&self.path) && self.search.is_none() {
            return Path::new("/");
        }
        self.search.as_ref().map(|s| s.base.as_path()).unwrap_or(&self.path)
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn is_renaming(&self) -> bool {
        self.renaming.is_some()
    }

    pub fn is_trash_view(&self) -> bool {
        is_trash(&self.path) && self.search.is_none()
    }

    /// Trash items for the given rows (selection), or all items.
    pub fn trash_items(&self, only_selected: bool) -> Vec<zen_trash::TrashItem> {
        let Some(ts) = &self.trash_state else { return vec![] };
        self.entries
            .iter()
            .filter(|e| !only_selected || self.selection.is_selected(&e.name))
            .filter_map(|e| ts.items.get(&e.name).cloned())
            .collect()
    }

    /// Tags on a row (read lazily from the xattr, cached until the watcher reports a change).
    pub fn tags_for(&self, name: &str) -> Vec<zen_core::tags::Tag> {
        let p = self.item_path(name);
        if let Some(t) = self.tag_cache.borrow().get(&p) {
            return t.clone();
        }
        let t = zen_core::tags::read(&p);
        self.tag_cache.borrow_mut().insert(p, t.clone());
        t
    }

    pub fn invalidate_tags(&self, cx: &mut Context<Self>) {
        self.tag_cache.borrow_mut().clear();
        cx.notify();
    }

    pub fn is_searching(&self) -> bool {
        self.search.is_some()
    }

    pub fn search_text(&self) -> Option<&str> {
        self.search.as_ref().map(|s| s.text.as_str())
    }

    /// Status-bar text while a search is shown.
    pub fn search_status(&self) -> Option<String> {
        let s = self.search.as_ref()?;
        if let Some(e) = &s.error {
            return Some(e.clone());
        }
        let n = format::group_thousands(self.entries.len() as u64);
        Some(match (&s.summary, s.running) {
            (_, true) => trf("Searching… {0} results", &[&n]),
            (Some(sum), false) => {
                let mut t = trf("{0} results in {1} s", &[&n, &format!("{:.1}", sum.elapsed.as_secs_f64())]);
                if sum.capped {
                    t = trf("Showing first {0} results — refine your search", &[&n]);
                }
                if sum.unreadable > 0 {
                    t.push_str(&format!(" · {}", trf("{0} folders couldn't be searched", &[&sum.unreadable])));
                }
                t
            }
            (None, false) => trf("{0} results", &[&n]),
        })
    }

    /// Content-search matches for a row (preview pane Matches block).
    pub fn matches_for(&self, name: &str) -> (Vec<(u64, String)>, Option<String>) {
        match &self.search {
            Some(s) => (s.matches.get(name).cloned().unwrap_or_default(), s.content_term.clone()),
            None => (Vec::new(), None),
        }
    }

    /// Folder-column text for a search result.
    pub fn location_of(&self, name: &str) -> Option<&str> {
        if self.search.is_none() {
            return self.trash_state.as_ref().and_then(|t| t.locations.get(name)).map(String::as_str);
        }
        self.search.as_ref().and_then(|s| s.locations.get(name)).map(String::as_str)
    }

    /// Starts (or restarts) a search for `text` from this view's folder. Empty → back to folder.
    pub fn start_search(&mut self, text: &str, cx: &mut Context<Self>) {
        let q = Query::parse(text);
        if q.is_empty() {
            self.end_search(cx);
            return;
        }
        let saved_selection = match self.search.take() {
            Some(prev) => prev.saved_selection.clone(),
            None => self.selection_names(),
        };
        self.generation += 1;
        let gen = self.generation;
        self._list_task = None;
        self._watch = None;
        self._watch_task = None;
        self.entries.clear();
        self.rows.clear();
        self.error = None;
        self.loading = false;
        self.renaming = None;
        self.selection.clear();
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);

        let spotlight = is_this_mac(&self.path);
        let base = if spotlight { PathBuf::from("/") } else { self.path.clone() };
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = async_channel::unbounded::<SearchEvent>();
        let opts = SearchOpts { show_hidden: self.filter.show_hidden };
        let root = self.path.clone();
        let c2 = cancel.clone();
        let q2 = q.clone();
        let _ = std::thread::Builder::new().name("zen-search".into()).spawn(move || {
            let sink = |ev| {
                let _ = tx.send_blocking(ev);
            };
            if spotlight {
                zen_search::search_spotlight(&q2, opts, &c2, sink);
            } else {
                zen_search::search_folder(&root, &q2, opts, &c2, sink);
            }
        });
        let task = cx.spawn(async move |this, cx| {
            let mut chunks = 0usize;
            while let Ok(ev) = rx.recv().await {
                let alive = this.update(cx, |this, cx| {
                    if this.generation != gen {
                        return false;
                    }
                    this.apply_search_event(ev, &mut chunks, cx);
                    true
                });
                if !matches!(alive, Ok(true)) {
                    return;
                }
            }
        });
        self.search = Some(SearchState {
            text: text.to_string(),
            base,
            running: true,
            scanned: 0,
            summary: None,
            error: None,
            content_term: q.content.clone(),
            locations: HashMap::new(),
            matches: HashMap::new(),
            cancel,
            saved_selection,
            _task: Some(task),
        });
        cx.emit(FolderEvent::Changed);
        cx.notify();
    }

    fn apply_search_event(&mut self, ev: SearchEvent, chunks: &mut usize, cx: &mut Context<Self>) {
        let Some(s) = self.search.as_mut() else { return };
        match ev {
            SearchEvent::Hits(hits) => {
                for h in hits {
                    s.locations.insert(h.entry.name.clone(), h.location);
                    if !h.matches.is_empty() {
                        s.matches.insert(h.entry.name.clone(), h.matches);
                    }
                    self.entries.push(h.entry);
                }
                *chunks += 1;
                // Merge into the sorted view periodically to keep the UI smooth.
                if *chunks == 1 || chunks.is_multiple_of(16) {
                    self.resort();
                }
            }
            SearchEvent::Progress { scanned } => s.scanned = scanned,
            SearchEvent::Done(sum) => {
                s.running = false;
                s.summary = Some(sum);
                self.resort();
            }
            SearchEvent::Error(e) => {
                s.running = false;
                s.error = Some(e);
            }
        }
        cx.emit(FolderEvent::Changed);
        cx.notify();
    }

    /// Leaves search mode and shows the folder again with its previous selection.
    pub fn end_search(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.search.take() else { return };
        let restore = s.saved_selection.clone();
        drop(s);
        self.load(cx);
        if !restore.is_empty() {
            self.pending_select = restore;
            self.pending_rename = None;
        }
        cx.emit(FolderEvent::Changed);
    }

    fn selection_names(&self) -> Vec<CompactString> {
        self.selected_entries().iter().map(|e| e.name.clone()).collect()
    }

    /// Drops search results whose files no longer exist (after trash/move/delete).
    pub fn prune_missing(&mut self, cx: &mut Context<Self>) {
        let Some(base) = self.search.as_ref().map(|s| s.base.clone()) else { return };
        let before = self.entries.len();
        self.entries.retain(|e| std::fs::symlink_metadata(base.join(e.name.as_str())).is_ok());
        if self.entries.len() != before {
            let names: HashSet<&str> = self.entries.iter().map(|e| e.name.as_str()).collect();
            self.selection.retain(|n| names.contains(n));
            self.rebuild_rows();
            cx.emit(FolderEvent::Changed);
            cx.notify();
        }
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.generation += 1;
        let gen = self.generation;
        self.entries.clear();
        self.rows.clear();
        self.error = None;
        self._watch = None;
        self._watch_task = None;
        self.trash_state = None;
        self.tag_cache.borrow_mut().clear();
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        if is_trash(&self.path) {
            self.loading = true;
            let roots = cx.global::<TrashConfig>().0.clone();
            let task = cx.background_executor().spawn(async move {
                let res = zen_trash::list(&roots);
                (res, roots)
            });
            self._list_task = Some(cx.spawn(async move |this, cx| {
                let (res, roots) = task.await;
                let _ = this.update(cx, |this, cx| {
                    if this.generation == gen {
                        this.apply_trash(res, &roots, cx);
                    }
                });
            }));
            cx.notify();
            return;
        }
        if is_this_mac(&self.path) {
            self.loading = false;
            self._list_task = None;
            cx.emit(FolderEvent::Changed);
            cx.notify();
            return;
        }
        self.loading = true;
        let (tx, rx) = async_channel::unbounded::<Result<Vec<Entry>, ListError>>();
        let path = self.path.clone();
        let _ = std::thread::Builder::new().name("zen-list".into()).spawn(move || {
            let cancel = AtomicBool::new(false);
            let res = zen_core::list_dir(&path, 500, &cancel, |chunk| {
                if tx.send_blocking(Ok(chunk)).is_err() {
                    cancel.store(true, Ordering::Relaxed);
                }
            });
            if let Err(e) = res {
                let _ = tx.send_blocking(Err(e));
            }
        });
        self._list_task = Some(cx.spawn(async move |this, cx| {
            let mut chunks = 0usize;
            while let Ok(msg) = rx.recv().await {
                chunks += 1;
                let ok = this.update(cx, |this, cx| {
                    if this.generation != gen {
                        return false;
                    }
                    match msg {
                        Ok(chunk) => {
                            this.entries.extend(chunk);
                            // Sort eagerly for the first paint, then only periodically.
                            if chunks == 1 || chunks.is_multiple_of(16) {
                                this.resort();
                                cx.notify();
                            }
                        }
                        Err(e) => {
                            this.error = Some(e);
                            cx.notify();
                        }
                    }
                    true
                });
                if !matches!(ok, Ok(true)) {
                    return;
                }
            }
            let _ = this.update(cx, |this, cx| {
                if this.generation == gen {
                    this.loading = false;
                    this.resort();
                    this.apply_pending(cx);
                    this.start_watch(cx);
                    cx.emit(FolderEvent::Changed);
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    fn apply_trash(&mut self, res: Result<Vec<zen_trash::TrashItem>, zen_trash::TrashError>, roots: &zen_trash::TrashRoots, cx: &mut Context<Self>) {
        self.loading = false;
        match res {
            Ok(items) => {
                let mut state = TrashState { items: HashMap::new(), locations: HashMap::new() };
                let home = zen_core::paths::home();
                for item in items {
                    let (Some(parent), Some(fname)) = (item.path.parent(), item.path.file_name().and_then(|n| n.to_str())) else { continue };
                    let Ok(mut e) = Entry::read(parent, fname) else { continue };
                    let rel: CompactString = item.path.strip_prefix("/").unwrap_or(&item.path).to_string_lossy().as_ref().into();
                    e.name = rel.clone();
                    // "Date deleted" lives in the Date column; folders show their total size.
                    e.modified = Some(item.deleted);
                    e.size = item.size;
                    let loc = match item.original.as_ref().and_then(|o| o.parent()) {
                        Some(p) => match p.strip_prefix(&home) {
                            Ok(r) if r.as_os_str().is_empty() => "~".to_string(),
                            Ok(r) => format!("~/{}", r.display()),
                            Err(_) => p.display().to_string(),
                        },
                        None => tr("Unknown").to_string(),
                    };
                    state.locations.insert(rel.clone(), loc);
                    state.items.insert(rel, item);
                    self.entries.push(e);
                }
                self.trash_state = Some(state);
                self.resort();
                // Live updates: re-list whenever the home Trash changes.
                if let Some(first) = roots.0.first() {
                    let (tx, rx) = async_channel::unbounded::<()>();
                    self._watch = zen_watch::watch(&first.dir, move |_| {
                        let _ = tx.send_blocking(());
                    })
                    .ok();
                    let gen = self.generation;
                    self._watch_task = Some(cx.spawn(async move |this, cx| {
                        if rx.recv().await.is_ok() {
                            let _ = this.update(cx, |this, cx| {
                                if this.generation == gen {
                                    this.load(cx);
                                }
                            });
                        }
                    }));
                }
            }
            Err(zen_trash::TrashError::PermissionDenied) => self.error = Some(ListError::PermissionDenied(self.path.clone())),
            Err(e) => self.error = Some(ListError::Io { path: self.path.clone(), source: std::io::Error::other(e.to_string()) }),
        }
        cx.emit(FolderEvent::Changed);
        cx.notify();
    }

    fn start_watch(&mut self, cx: &mut Context<Self>) {
        if self.error.is_some() {
            return;
        }
        let (tx, rx) = async_channel::unbounded::<Vec<Diff>>();
        self._watch = zen_watch::watch(&self.path, move |batch| {
            let _ = tx.send_blocking(batch);
        })
        .ok();
        let gen = self.generation;
        self._watch_task = Some(cx.spawn(async move |this, cx| {
            while let Ok(batch) = rx.recv().await {
                let alive = this.update(cx, |this, cx| {
                    if this.generation == gen {
                        this.apply_diffs(batch, cx);
                    }
                });
                if alive.is_err() {
                    return;
                }
            }
        }));
    }

    fn apply_diffs(&mut self, batch: Vec<Diff>, cx: &mut Context<Self>) {
        for d in batch {
            match d {
                Diff::Upsert(e) => {
                    // Tag edits arrive as xattr changes: drop the cached tags for this row.
                    let key = self.icon_base().join(e.name.as_str());
                    self.tag_cache.borrow_mut().remove(&key);
                    match self.entries.iter_mut().find(|x| x.name == e.name) {
                        Some(slot) => *slot = e,
                        None => self.entries.push(e),
                    }
                }
                Diff::Removed(name) => self.entries.retain(|x| x.name != name),
                Diff::Rescan => {
                    self.load(cx);
                    return;
                }
                Diff::Gone => {
                    cx.emit(FolderEvent::Gone);
                    return;
                }
            }
        }
        self.resort();
        let names: HashSet<&str> = self.entries.iter().map(|e| e.name.as_str()).collect();
        self.selection.retain(|n| names.contains(n));
        self.apply_pending(cx);
        cx.emit(FolderEvent::Changed);
        cx.notify();
    }

    fn resort(&mut self) {
        self.prefs.sort.sort(&mut self.entries);
        self.rebuild_rows();
    }

    fn rebuild_rows(&mut self) {
        let visible = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| self.search.is_some() || self.filter.matches(e))
            .map(|(i, _)| i);
        let group = if self.prefs.mode.icon_px().is_some() { GroupBy::None } else { self.prefs.group };
        if group == GroupBy::None {
            self.rows = visible.map(Row::Item).collect();
            return;
        }
        let now = SystemTime::now();
        let mut keyed: Vec<((u8, String), usize)> = visible
            .filter_map(|i| group.key(&self.entries[i], now).map(|k| (k, i)))
            .collect();
        // Stable sort keeps the entry order inside each group.
        keyed.sort_by(|a, b| a.0.cmp(&b.0));
        let mut rows = Vec::with_capacity(keyed.len() + 8);
        let mut i = 0;
        while i < keyed.len() {
            let key = keyed[i].0.clone();
            let start = i;
            while i < keyed.len() && keyed[i].0 == key {
                i += 1;
            }
            rows.push(Row::Header(key.1.into(), i - start));
            rows.extend(keyed[start..i].iter().map(|(_, idx)| Row::Item(*idx)));
        }
        self.rows = rows;
    }

    /// Selects `names` (and starts renaming `rename`) as soon as they are listed.
    pub fn expect_items(&mut self, names: Vec<CompactString>, rename: Option<CompactString>, window: &mut Window, cx: &mut Context<Self>) {
        self.pending_select = names;
        self.pending_rename = rename;
        self.apply_pending(cx);
        if self.pending_rename.is_none() && self.renaming.is_some() {
            if let Some(r) = &self.renaming {
                let h = r.input.focus_handle(cx);
                window.focus(&h);
            }
        }
    }

    fn apply_pending(&mut self, cx: &mut Context<Self>) {
        if self.pending_select.is_empty() {
            return;
        }
        let present: Vec<CompactString> = self
            .pending_select
            .iter()
            .filter(|n| self.entries.iter().any(|e| e.name == **n))
            .cloned()
            .collect();
        if present.len() != self.pending_select.len() {
            return; // wait for the rest
        }
        self.selection.select_many(present.iter().map(|n| n.as_str()));
        if let Some(first) = present.first() {
            self.scroll_to_name(first);
        }
        self.pending_select.clear();
        if let Some(name) = self.pending_rename.take() {
            self.begin_rename_deferred(name, cx);
        }
        // Tell the Workspace: the preview pane and status bar follow selection changes.
        cx.emit(FolderEvent::Changed);
        cx.notify();
    }

    // ------------------------------------------------------------ queries

    fn order(&self) -> Vec<&str> {
        self.rows
            .iter()
            .filter_map(|r| match r {
                Row::Item(i) => Some(self.entries[*i].name.as_str()),
                Row::Header(..) => None,
            })
            .collect()
    }

    pub fn visible_count(&self) -> usize {
        self.rows.iter().filter(|r| matches!(r, Row::Item(_))).count()
    }

    pub fn selected_entries(&self) -> Vec<&Entry> {
        self.entries.iter().filter(|e| self.selection.is_selected(&e.name)).collect()
    }

    pub fn selected_paths(&self) -> Vec<PathBuf> {
        self.selected_entries().iter().map(|e| self.item_path(&e.name)).collect()
    }

    pub fn selected_bytes(&self) -> u64 {
        self.selected_entries().iter().map(|e| e.size).sum()
    }

    pub fn is_loading(&self) -> bool {
        self.loading
    }

    pub fn entry(&self, name: &str) -> Option<&Entry> {
        self.entries.iter().find(|e| e.name == name)
    }

    fn scroll_to_name(&self, name: &str) {
        let per_row = self.items_per_row();
        if let Some(pos) = self.rows.iter().position(|r| matches!(r, Row::Item(i) if self.entries[*i].name == name)) {
            self.scroll.scroll_to_item(pos / per_row.max(1), ScrollStrategy::Center);
        }
    }

    // ------------------------------------------------------------ prefs

    /// Rebuilds text stored ahead of drawing (type names, group headings) after a language change.
    pub fn relabel(&mut self, cx: &mut Context<Self>) {
        self.resort();
        cx.notify();
    }

    pub fn set_mode(&mut self, mode: ViewMode, cx: &mut Context<Self>) {
        self.prefs.mode = mode;
        self.rebuild_rows();
        cx.emit(FolderEvent::PrefsChanged(self.prefs));
        cx.notify();
    }

    pub fn set_sort(&mut self, sort: SortSpec, cx: &mut Context<Self>) {
        self.prefs.sort = sort;
        self.resort();
        cx.emit(FolderEvent::PrefsChanged(self.prefs));
        cx.notify();
    }

    pub fn set_group(&mut self, group: GroupBy, cx: &mut Context<Self>) {
        self.prefs.group = group;
        self.rebuild_rows();
        cx.emit(FolderEvent::PrefsChanged(self.prefs));
        cx.notify();
    }

    pub fn set_show_hidden(&mut self, v: bool, cx: &mut Context<Self>) {
        self.filter.show_hidden = v;
        self.rebuild_rows();
        cx.notify();
    }

    pub fn set_show_ext(&mut self, v: bool, cx: &mut Context<Self>) {
        self.show_ext = v;
        cx.notify();
    }


    pub fn set_volumes(&mut self, v: Vec<Volume>, cx: &mut Context<Self>) {
        self.volumes = v;
        if is_this_mac(&self.path) {
            cx.notify();
        }
    }

    /// Moves logical column `from` to the display slot currently held by `to`.
    pub fn move_column(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        if from == to {
            return;
        }
        let mut order: Vec<usize> = self.col_order.iter().copied().filter(|c| *c != from).collect();
        let at = order.iter().position(|c| *c == to).unwrap_or(order.len());
        let from_pos = self.col_order.iter().position(|c| *c == from).unwrap_or(0);
        let to_pos = self.col_order.iter().position(|c| *c == to).unwrap_or(0);
        // Dragging right inserts after the target, dragging left inserts before it.
        order.insert(if from_pos < to_pos { at + 1 } else { at }, from);
        for (slot, c) in order.into_iter().enumerate().take(4) {
            self.col_order[slot] = c;
        }
        cx.emit(FolderEvent::ColumnsChanged(self.columns, self.col_order));
        cx.notify();
    }

    pub fn set_columns(&mut self, c: [f32; 4], order: [usize; 4], cx: &mut Context<Self>) {
        self.columns = c;
        self.col_order = order;
        cx.notify();
    }

    // ------------------------------------------------------------ actions

    fn open_selected(&mut self, _: &Open, _: &mut Window, cx: &mut Context<Self>) {
        if self.is_trash_view() {
            cx.emit(FolderEvent::QuickLook);
            return;
        }
        let sel = self.selected_entries();
        if sel.is_empty() {
            return;
        }
        let (dirs, files): (Vec<&Entry>, Vec<&Entry>) = sel.into_iter().partition(|e| e.is_navigable());
        let files: Vec<PathBuf> = files.iter().map(|e| self.item_path(&e.name)).collect();
        if let Some(d) = dirs.first() {
            let p = self.item_path(&d.name);
            cx.emit(FolderEvent::Navigate(p));
        }
        if !files.is_empty() {
            cx.emit(FolderEvent::OpenFiles(files));
        }
    }

    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        let order: Vec<String> = self.order().into_iter().map(str::to_owned).collect();
        self.selection.select_all(&order.iter().map(String::as_str).collect::<Vec<_>>());
        cx.emit(FolderEvent::Changed);
        cx.notify();
    }

    fn step(&mut self, delta: isize, extend: bool, cx: &mut Context<Self>) {
        let order: Vec<String> = self.order().into_iter().map(str::to_owned).collect();
        let refs: Vec<&str> = order.iter().map(String::as_str).collect();
        if let Some(i) = self.selection.move_cursor(delta, extend, &refs) {
            self.scroll_to_name(refs[i]);
        }
        cx.emit(FolderEvent::Changed);
        cx.notify();
    }

    fn items_per_row(&self) -> usize {
        match self.prefs.mode.icon_px() {
            Some(sz) => {
                let tile = sz + 56.;
                ((f32::from(self.content_width) - 24.) / tile).floor().max(1.) as usize
            }
            None => 1,
        }
    }

    fn select_next(&mut self, _: &SelectNext, _: &mut Window, cx: &mut Context<Self>) {
        self.step(1, false, cx)
    }
    fn select_prev(&mut self, _: &SelectPrev, _: &mut Window, cx: &mut Context<Self>) {
        self.step(-1, false, cx)
    }
    fn select_next_ext(&mut self, _: &SelectNextExtend, _: &mut Window, cx: &mut Context<Self>) {
        self.step(1, true, cx)
    }
    fn select_prev_ext(&mut self, _: &SelectPrevExtend, _: &mut Window, cx: &mut Context<Self>) {
        self.step(-1, true, cx)
    }
    fn select_first(&mut self, _: &SelectFirst, _: &mut Window, cx: &mut Context<Self>) {
        self.step(isize::MIN / 2, false, cx)
    }
    fn select_last(&mut self, _: &SelectLast, _: &mut Window, cx: &mut Context<Self>) {
        self.step(isize::MAX / 2, false, cx)
    }
    fn cancel(&mut self, _: &Cancel, _: &mut Window, cx: &mut Context<Self>) {
        if self.renaming.take().is_none() {
            self.selection.clear();
            cx.emit(FolderEvent::Changed);
        }
        cx.notify();
    }

    fn on_key_down(&mut self, ev: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let m = ev.keystroke.modifiers;
        if m.platform || m.control || m.alt || self.renaming.is_some() {
            return;
        }
        let Some(ch) = ev.keystroke.key_char.as_deref() else { return };
        if ch.chars().count() != 1 || ch.chars().any(char::is_control) {
            return;
        }
        if self.typeahead_push(ch, cx) {
            cx.stop_propagation();
        }
    }

    fn typeahead_active(&self) -> bool {
        !self.typeahead.0.is_empty() && self.typeahead.1.elapsed().as_millis() <= 900
    }

    /// Appends to the type-ahead buffer and jumps to the first match. Returns true on a hit.
    fn typeahead_push(&mut self, ch: &str, cx: &mut Context<Self>) -> bool {
        if !self.typeahead_active() {
            self.typeahead.0.clear();
        }
        self.typeahead.0.push_str(&ch.to_lowercase());
        self.typeahead.1 = Instant::now();
        let prefix = self.typeahead.0.clone();
        let hit = self.order().into_iter().find(|n| n.to_lowercase().starts_with(&prefix)).map(str::to_owned);
        if let Some(name) = hit {
            self.selection.select_only(&name);
            self.scroll_to_name(&name);
            cx.emit(FolderEvent::Changed);
            cx.notify();
            return true;
        }
        false
    }

    fn quick_look(&mut self, _: &QuickLook, _: &mut Window, cx: &mut Context<Self>) {
        // Space continues a type-ahead name ("my f…") instead of opening Quick Look.
        if self.typeahead_active() {
            self.typeahead_push(" ", cx);
            return;
        }
        if self.renaming.is_none() {
            cx.emit(FolderEvent::QuickLook);
        }
    }

    /// Selected items in display order (for the preview pane and Quick Look).
    pub fn selected_items(&self) -> Vec<(PathBuf, Entry)> {
        self.rows
            .iter()
            .filter_map(|r| match r {
                Row::Item(i) if self.selection.is_selected(&self.entries[*i].name) => {
                    let e = &self.entries[*i];
                    Some((self.item_path(&e.name), e.clone()))
                }
                _ => None,
            })
            .collect()
    }

    /// Index of the cursor item within `selected_items()`.
    pub fn cursor_index(&self) -> usize {
        let items = self.selected_items();
        self.selection
            .cursor()
            .and_then(|c| items.iter().position(|(_, e)| e.name == c))
            .unwrap_or(0)
    }

    // ------------------------------------------------------------ rename

    /// Every item in the view, selected or not.
    pub fn all_paths(&self) -> Vec<PathBuf> {
        self.entries.iter().map(|e| self.item_path(&e.name)).collect()
    }

    /// Starts inline rename of the selected item, or the batch dialog when several are selected.
    pub fn begin_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.selection.len() > 1 {
            if !self.is_trash_view() {
                cx.emit(FolderEvent::BatchRename);
            }
            return;
        }
        let Some(name) = self.selection.cursor().map(CompactString::from).or_else(|| {
            self.selected_entries().first().map(|e| e.name.clone())
        }) else {
            return;
        };
        self.begin_rename_named(name, window, cx);
    }

    fn begin_rename_deferred(&mut self, name: CompactString, cx: &mut Context<Self>) {
        // Needs a Window; picked up on the next render.
        self.rename_next_render = Some(name);
        cx.notify();
    }

    fn begin_rename_named(&mut self, name: CompactString, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.entry(&name) else { return };
        let file_name = entry.file_name().to_string();
        let stem_len = if entry.kind == EntryKind::Dir || entry.ext.is_empty() {
            file_name.len()
        } else {
            file_name.len().saturating_sub(entry.ext.len() + 1)
        };
        let input = cx.new(|cx| {
            let mut i = TextInput::new("", cx);
            i.set_text(file_name.clone(), Some(0..stem_len), cx);
            i
        });
        let from = self.item_path(&name);
        let from2 = from.clone();
        let sub = cx.subscribe_in(&input, window, move |this, _, ev: &InputEvent, window, cx| match ev {
            InputEvent::Submitted(text) => {
                this.finish_rename(Some((from.clone(), text.clone())), window, cx);
            }
            InputEvent::Dismissed => this.finish_rename(None, window, cx),
            InputEvent::Changed(_) => {}
        });
        let ih = input.focus_handle(cx);
        let blur = cx.on_blur(&ih, window, move |this, window, cx| {
            // Explorer commits on focus loss.
            let text = this.renaming.as_ref().map(|r| r.input.read(cx).text().to_string());
            if let Some(text) = text {
                this.finish_rename(Some((from2.clone(), text)), window, cx);
            }
        });
        window.focus(&ih);
        self.scroll_to_name(&name);
        self.renaming = Some(Renaming { name, input, _subs: vec![sub, blur] });
        cx.notify();
    }

    fn finish_rename(&mut self, commit: Option<(PathBuf, String)>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(r) = self.renaming.take() else { return };
        if let Some((from, text)) = commit {
            let text = text.trim().to_string();
            let (folder, old_file) = match r.name.rsplit_once('/') {
                Some((d, f)) => (Some(d), f),
                None => (None, r.name.as_str()),
            };
            if !text.is_empty() && text != old_file {
                let new_name = match folder {
                    Some(d) => format!("{d}/{text}"),
                    None => text.clone(),
                };
                self.selection.rename(&r.name, &new_name);
                // Search results have no watcher: update the row optimistically.
                if self.search.is_some() {
                    if let Some(e) = self.entries.iter_mut().find(|e| e.name == r.name) {
                        e.name = new_name.as_str().into();
                    }
                    if let Some(s) = self.search.as_mut() {
                        if let Some(loc) = s.locations.remove(&r.name) {
                            s.locations.insert(new_name.as_str().into(), loc);
                        }
                    }
                    self.resort();
                }
                cx.emit(FolderEvent::RenameCommit { from, new_name: text });
            }
        }
        window.focus(&self.focus);
        cx.notify();
    }

    // ------------------------------------------------------------ mouse

    fn click_item(&mut self, name: &str, ev: &MouseDownEvent, cx: &mut Context<Self>) {
        self.item_hit = true;
        let m = ev.modifiers;
        // ⌘-double-click on a folder opens a tab, so its second click mustn't toggle selection.
        let opens_tab = m.platform && self.entry(name).is_some_and(|e| e.is_navigable());
        if ev.click_count == 2 && (!m.platform || opens_tab) && !m.shift {
            return; // handled by on_click double-click
        }
        if ev.button == MouseButton::Right && self.selection.is_selected(name) {
            return; // keep multi-selection for the context menu
        }
        // Pressing on part of a multi-selection keeps it intact so it can be dragged; a plain
        // click (no movement) narrows it on mouse-up — Windows/Finder behaviour.
        if ev.button == MouseButton::Left && !m.platform && !m.shift && self.selection.is_selected(name) && self.selection.len() > 1 {
            self.pending_collapse = Some((name.into(), ev.position));
            return;
        }
        self.pending_collapse = None;
        let order: Vec<String> = self.order().into_iter().map(str::to_owned).collect();
        let refs: Vec<&str> = order.iter().map(String::as_str).collect();
        self.selection.click(name, m.platform, m.shift, &refs);
        cx.emit(FolderEvent::Changed);
        cx.notify();
    }

    fn list_geometry(&self) -> (gpui::Bounds<Pixels>, Pixels) {
        let st = self.scroll.0.borrow();
        (st.base_handle.bounds(), st.base_handle.offset().y)
    }

    fn in_row_whitespace(&self, p: Point<Pixels>) -> bool {
        if self.prefs.mode != ViewMode::Details {
            return false;
        }
        let (b, _) = self.list_geometry();
        // Row margin (4) + padding (8), then columns in display order.
        let before: f32 = self.col_order.iter().take_while(|c| **c != 0).map(|c| self.columns[*c]).sum();
        let start = b.origin.x + px(12. + before);
        p.x < start || p.x > start + px(self.columns[0])
    }

    fn begin_marquee(&mut self, p: Point<Pixels>, cmd: bool) {
        if self.prefs.mode.icon_px().is_some() || (is_this_mac(&self.path) && self.search.is_none()) {
            return;
        }
        let (b, off) = self.list_geometry();
        if !b.contains(&p) {
            return;
        }
        let content = Point::new(p.x, p.y - off);
        self.marquee = Some(Marquee { start: content, current: content, base: cmd.then(|| self.selection.clone()) });
    }

    fn update_marquee(&mut self, p: Point<Pixels>, cx: &mut Context<Self>) {
        let (b, off) = self.list_geometry();
        let Some(m) = self.marquee.as_mut() else { return };
        m.current = Point::new(p.x, p.y - off);
        let lo = f32::from(m.start.y.min(m.current.y) - b.origin.y);
        let hi = f32::from(m.start.y.max(m.current.y) - b.origin.y);
        let first = (lo / ROW_H).floor().max(0.) as usize;
        let last = ((hi / ROW_H).floor().max(0.) as usize).min(self.rows.len().saturating_sub(1));
        let mut sel = m.base.clone().unwrap_or_default();
        if m.base.is_none() {
            sel.clear();
        }
        let names: Vec<&str> = (first..=last)
            .filter_map(|i| match self.rows.get(i) {
                Some(Row::Item(ix)) => Some(self.entries[*ix].name.as_str()),
                _ => None,
            })
            .collect();
        for n in &names {
            if !sel.is_selected(n) {
                sel.toggle(n);
            }
        }
        if self.rows.is_empty() {
            sel.clear();
        }
        self.selection = sel;
        cx.emit(FolderEvent::Changed);
        cx.notify();
    }

    fn render_marquee(&self, t: &Theme) -> Option<AnyElement> {
        let m = self.marquee.as_ref()?;
        let (_, off) = self.list_geometry();
        let (a, b) = (m.start, m.current);
        let x0 = a.x.min(b.x);
        let y0 = a.y.min(b.y) + off;
        let w = (a.x - b.x).abs();
        let h = (a.y - b.y).abs();
        if w < px(2.) && h < px(2.) {
            return None;
        }
        Some(
            gpui::deferred(
                gpui::anchored()
                    .position(Point::new(x0, y0))
                    .child(div().w(w).h(h).border_1().border_color(t.accent).bg(t.accent.opacity(0.15))),
            )
            .into_any_element(),
        )
    }

    /// Mouse-up on an item: finish a deferred "click on a selected item".
    fn release_item(&mut self, name: &str, ev: &gpui::MouseUpEvent, cx: &mut Context<Self>) {
        let Some((pending, down_at)) = self.pending_collapse.take() else { return };
        let moved = (ev.position.x - down_at.x).abs() > px(4.) || (ev.position.y - down_at.y).abs() > px(4.);
        if pending == name && !moved {
            self.selection.select_only(name);
            cx.emit(FolderEvent::Changed);
            cx.notify();
        }
    }

    fn open_item(&mut self, name: &str, cx: &mut Context<Self>) {
        if self.is_trash_view() {
            // Trashed items preview instead of launching apps (Recycle Bin behaviour).
            cx.emit(FolderEvent::QuickLook);
            return;
        }
        let Some(e) = self.entry(name) else { return };
        let p = self.item_path(&e.name);
        if e.is_navigable() {
            cx.emit(FolderEvent::Navigate(p));
        } else {
            cx.emit(FolderEvent::OpenFiles(vec![p]));
        }
    }

    /// Double-click: ⌘ on a folder opens it in a new tab.
    fn double_click(&mut self, name: &str, new_tab: bool, cx: &mut Context<Self>) {
        match self.entry(name) {
            Some(e) if new_tab && e.is_navigable() && !self.is_trash_view() => {
                cx.emit(FolderEvent::OpenInNewTab(self.item_path(&e.name)));
            }
            _ => self.open_item(name, cx),
        }
    }

    fn drag_payload(&self, name: &str) -> DraggedFiles {
        let paths = if self.selection.is_selected(name) {
            self.selected_paths()
        } else {
            vec![self.item_path(name)]
        };
        DraggedFiles { paths }
    }

    // ------------------------------------------------------------ render helpers

    fn entry_icon(&self, e: &Entry, size: f32, cx: &mut App) -> AnyElement {
        let key = IconKey::for_entry(self.icon_base(), e);
        match icons::icon(&key, cx) {
            Some(image) => img(image).size(px(size)).flex_none().into_any_element(),
            None => div().size(px(size)).flex_none().into_any_element(),
        }
    }

    fn name_cell(&self, e: &Entry, t: &Theme) -> AnyElement {
        if let Some(r) = self.renaming.as_ref().filter(|r| r.name == e.name) {
            return div()
                .flex_1()
                .h(px(20.))
                .px_1()
                .rounded_sm()
                .border_1()
                .border_color(t.accent)
                .bg(t.input_bg)
                .flex()
                .items_center()
                .child(r.input.clone())
                .into_any_element();
        }
        let hits = self.search.as_ref().and_then(|s| s.matches.get(&e.name)).map(Vec::len).unwrap_or(0);
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap_1p5()
            .child(div().min_w_0().overflow_hidden().child(fit_text(e.display_name(self.show_ext).to_string())))
            .children(tag_dots(&self.tags_for(&e.name), t))
            .when(hits > 0, |d| {
                d.child(
                    div()
                        .flex_none()
                        .px_1p5()
                        .rounded_full()
                        .bg(t.selection)
                        .text_xs()
                        .text_color(t.accent)
                        .child(if hits >= zen_search::MAX_MATCHES_PER_FILE { format!("{hits}+") } else { hits.to_string() }),
                )
            })
            .into_any_element()
    }

    fn render_row(&self, ix: usize, t: &Theme, focused: bool, cx: &mut Context<Self>) -> AnyElement {
        let Some(row) = self.rows.get(ix) else { return div().into_any_element() };
        let e = match row {
            Row::Header(label, count) => {
                return div()
                    .id(("group", ix))
                    .h(px(ROW_H))
                    .px_3()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.accent)
                    .child(format!("{label} ({count})"))
                    .child(div().flex_1().h(px(1.)).bg(t.divider))
                    .into_any_element();
            }
            Row::Item(i) => &self.entries[*i],
        };
        let name = e.name.clone();
        let selected = self.selection.is_selected(&name);
        let is_cursor = self.selection.cursor() == Some(name.as_str());
        let cut = cx.global::<CutSet>().0.contains(&self.item_path(&name));
        let dir_target = e.is_navigable().then(|| self.item_path(&name));
        let hover_drop = self.drop_hover.as_deref() == Some(name.as_str());
        let details = self.prefs.mode == ViewMode::Details;
        let cols = self.columns;
        let icon_el = self.entry_icon(e, 16., cx);
        let name_el = self.name_cell(e, t);
        let (n1, n2, n3, n4, n5) = (name.clone(), name.clone(), name.clone(), name.clone(), name.clone());

        let mut row = div()
            .id(SharedString::from(format!("row-{name}")))
            .h(px(ROW_H))
            .mx_1()
            .px_2()
            .flex()
            .items_center()
            .rounded_sm()
            .border_1()
            .border_color(gpui::transparent_black())
            .text_sm()
            .text_color(t.text)
            .when(cut || e.flags.hidden, |d| d.opacity(0.55))
            .when(!selected, |d| d.hover(|s| s.bg(t.hover)))
            .when(selected, |d| {
                d.bg(if focused { t.selection } else { t.selection_inactive })
            })
            .when(selected && is_cursor && focused, |d| d.border_color(t.selection_border))
            .when(hover_drop, |d| d.border_color(t.accent).bg(t.selection))
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                window.focus(&this.focus);
                // Whitespace right of the Name column starts a rubber band (Explorer behaviour).
                if this.in_row_whitespace(ev.position) {
                    return;
                }
                this.click_item(&n1, ev, cx);
            }))
            .on_mouse_up(MouseButton::Left, cx.listener({
                let n = name.clone();
                move |this, ev: &gpui::MouseUpEvent, _, cx| this.release_item(&n, ev, cx)
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                window.focus(&this.focus);
                this.click_item(&n2, ev, cx);
                cx.emit(FolderEvent::ContextMenu { position: ev.position, on_item: true });
                cx.stop_propagation();
            }))
            .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, _, cx| {
                if ev.click_count() == 2 && !this.in_row_whitespace(ev.position()) {
                    this.double_click(&n3, ev.modifiers().platform, cx);
                }
            }));
        let drag_handle = |id: &str| {
            div()
                .id(SharedString::from(format!("{id}-{name}")))
                .on_drag(self.drag_payload(&name), drag_preview)
        };

        if let Some(target) = dir_target {
            let t2 = target.clone();
            let t3 = target.clone();
            row = row
                .on_mouse_down(MouseButton::Middle, cx.listener(move |_, _, _, cx| cx.emit(FolderEvent::OpenInNewTab(t3.clone()))))
                .drag_over::<DraggedFiles>(|s, _, _, _| s)
                .on_drag_move::<DraggedFiles>(cx.listener(move |this, ev: &gpui::DragMoveEvent<DraggedFiles>, _, cx| {
                    let inside = ev.bounds.contains(&ev.event.position);
                    let cur = this.drop_hover.as_deref() == Some(n4.as_str());
                    if inside && !cur {
                        this.drop_hover = Some(n4.clone());
                        cx.notify();
                    } else if !inside && cur {
                        this.drop_hover = None;
                        cx.notify();
                    }
                }))
                .on_drop(cx.listener(move |this, files: &DraggedFiles, window, cx| {
                    this.drop_hover = None;
                    if files.paths.contains(&target) {
                        return;
                    }
                    let force_copy = window.modifiers().alt;
                    cx.emit(FolderEvent::Drop { paths: files.paths.clone(), dest: target.clone(), force_copy });
                    cx.stop_propagation();
                }))
                .on_drop(cx.listener(move |this, ext: &ExternalPaths, window, cx| {
                    this.drop_hover = None;
                    let force_copy = window.modifiers().alt;
                    cx.emit(FolderEvent::Drop { paths: ext.paths().to_vec(), dest: t2.clone(), force_copy });
                    cx.stop_propagation();
                }));
        }
        let _ = n5;

        if details {
            let mut name_cell = Some(
                drag_handle("name").w(px(cols[0])).flex_none().flex().items_center().gap_2().pr_2().child(icon_el).child(name_el).into_any_element(),
            );
            let order = self.col_order;
            let cells: Vec<AnyElement> = order
                .iter()
                .map(|c| match c {
                    0 => name_cell.take().unwrap_or_else(|| div().into_any_element()),
                    1 => cell(format::date(e.modified), cols[1], t.text_muted).into_any_element(),
                    2 => cell(e.type_label(), cols[2], t.text_muted).into_any_element(),
                    _ => div()
                        .w(px(cols[3]))
                        .flex_none()
                        .flex()
                        .justify_end()
                        .pr_2()
                        .text_color(t.text_muted)
                        .child(if e.kind == EntryKind::File { format::size_kb(e.size) } else { String::new() })
                        .into_any_element(),
                })
                .collect();
            let mut cells = cells;
            if let Some(loc) = self.location_of(&name) {
                let at = order.iter().position(|c| *c == 0).map(|p| p + 1).unwrap_or(1);
                let loc = if loc.is_empty() { ".".to_string() } else { loc.to_string() };
                cells.insert(at.min(cells.len()), cell(loc, FOLDER_COL_W, t.text_muted).into_any_element());
            }
            row.children(cells).into_any_element()
        } else {
            row.child(drag_handle("name").flex().flex_1().min_w_0().items_center().gap_2().child(icon_el).child(name_el))
                .into_any_element()
        }
    }

    fn render_tile(&self, idx: usize, size: f32, t: &Theme, focused: bool, cx: &mut Context<Self>) -> AnyElement {
        let e = &self.entries[idx];
        let name = e.name.clone();
        let selected = self.selection.is_selected(&name);
        let cut = cx.global::<CutSet>().0.contains(&self.item_path(&name));
        let thumb = crate::thumbs::Key::for_entry(self.icon_base().join(e.name.as_str()), e)
            .and_then(|key| crate::thumbs::thumbnail(key, cx));
        let icon_el = match thumb {
            Some(image) => img(image).size(px(size)).flex_none().object_fit(gpui::ObjectFit::Contain).into_any_element(),
            None => self.entry_icon(e, size, cx),
        };
        let label: AnyElement = if self.renaming.as_ref().is_some_and(|r| r.name == name) {
            self.name_cell(e, t)
        } else {
            div()
                .w_full()
                .text_xs()
                .child(fit_text(e.display_name(self.show_ext).to_string()).two_centered_lines())
                .into_any_element()
        };
        let (n1, n2, n3) = (name.clone(), name.clone(), name.clone());
        let dir_target = e.is_navigable().then(|| self.item_path(&name));
        let mut tile = div()
            .id(SharedString::from(format!("tile-{name}")))
            .w(px(size + 48.))
            .p_1()
            .flex()
            .flex_col()
            .items_center()
            .gap_1()
            .rounded_md()
            .border_1()
            .border_color(gpui::transparent_black())
            .text_color(t.text)
            .when(cut || e.flags.hidden, |d| d.opacity(0.55))
            .when(!selected, |d| d.hover(|s| s.bg(t.hover)))
            .when(selected, |d| d.bg(if focused { t.selection } else { t.selection_inactive }).border_color(t.selection_border))
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                window.focus(&this.focus);
                this.click_item(&n1, ev, cx);
            }))
            .on_mouse_up(MouseButton::Left, cx.listener({
                let n = name.clone();
                move |this, ev: &gpui::MouseUpEvent, _, cx| this.release_item(&n, ev, cx)
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                window.focus(&this.focus);
                this.click_item(&n2, ev, cx);
                cx.emit(FolderEvent::ContextMenu { position: ev.position, on_item: true });
                cx.stop_propagation();
            }))
            .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, _, cx| {
                if ev.click_count() == 2 {
                    this.double_click(&n3, ev.modifiers().platform, cx);
                }
            }))
            .on_drag(self.drag_payload(&name), drag_preview)
            .child(icon_el)
            .child(label)
            .children(tag_dots(&self.tags_for(&name), t));
        if let Some(target) = dir_target {
            let t3 = target.clone();
            tile = tile
                .on_mouse_down(MouseButton::Middle, cx.listener(move |_, _, _, cx| cx.emit(FolderEvent::OpenInNewTab(t3.clone()))))
                .drag_over::<DraggedFiles>({ let c = t.accent; move |s, _, _, _| s.border_color(c) })
                .on_drop(cx.listener(move |_, files: &DraggedFiles, window, cx| {
                    if files.paths.contains(&target) {
                        return;
                    }
                    let force_copy = window.modifiers().alt;
                    cx.emit(FolderEvent::Drop { paths: files.paths.clone(), dest: target.clone(), force_copy });
                    cx.stop_propagation();
                }));
        }
        tile.into_any_element()
    }

    fn render_header(&self, t: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let date_label = if self.is_trash_view() { tr("Date deleted") } else { tr("Date modified") };
        let cols = [
            (tr("Name"), SortColumn::Name),
            (date_label, SortColumn::Modified),
            (tr("Type"), SortColumn::Type),
            (tr("Size"), SortColumn::Size),
        ];
        let sort = self.prefs.sort;
        div()
            .h(px(28.))
            .mx_1()
            .px_2()
            .flex()
            .items_center()
            .border_b_1()
            .border_color(t.divider)
            .text_xs()
            .text_color(t.text_muted)
            .children(self.header_cells(&cols, sort, t, cx))
    }

    fn header_cells(&self, cols: &[(&'static str, SortColumn); 4], sort: SortSpec, t: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut out: Vec<AnyElement> = self.col_order.into_iter().map(|i| {
                let (label, col) = cols[i];
                let active = sort.column == col;
                let accent = t.accent;
                div()
                    .id(("col-slot", i))
                    .w(px(self.columns[i]))
                    .drag_over::<DraggedColumn>(move |s, _, _, _| s.border_l_2().border_color(accent))
                    .on_drop(cx.listener(move |this, d: &DraggedColumn, _, cx| this.move_column(d.ix, i, cx)))
                    .flex_none()
                    .h_full()
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .id(("col", i))
                            .flex_1()
                            .h_full()
                            .flex()
                            .items_center()
                            .gap_1()
                            .when(i == 3, |d| d.justify_end().pr_2())
                            .rounded_sm()
                            .hover(|s| s.bg(t.hover))
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let s = this.prefs.sort.toggled(col);
                                this.set_sort(s, cx);
                            }))
                            .on_drag(DraggedColumn { ix: i, label: label.into() }, |d: &DraggedColumn, _, _, cx| cx.new(|_| d.clone()))
                            .child(label)
                            .when(active, |d| {
                                d.child(
                                    svg()
                                        .path(icon(if sort.ascending { "up" } else { "chevron-down" }))
                                        .size(px(10.))
                                        .text_color(t.text_muted),
                                )
                            }),
                    )
                    .child(
                        // Column resize handle.
                        div()
                            .id(("resize", i))
                            .w(px(5.))
                            .h(px(16.))
                            .flex_none()
                            .cursor_col_resize()
                            .child(div().mx_auto().w(px(1.)).h_full().bg(t.divider))
                            .on_mouse_down(MouseButton::Left, cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                this.resizing = Some((i, ev.position.x, this.columns[i]));
                                cx.stop_propagation();
                            })),
                    )
                    .into_any_element()
            }).collect();
        if self.search.is_some() || self.is_trash_view() {
            let active = sort.column == SortColumn::Folder;
            let folder_label = if self.is_trash_view() { tr("Original location") } else { tr("Folder") };
            let at = self.col_order.iter().position(|c| *c == 0).map(|p| p + 1).unwrap_or(1);
            let folder = div()
                .id("col-folder")
                .w(px(FOLDER_COL_W))
                .flex_none()
                .h_full()
                .flex()
                .items_center()
                .gap_1()
                .rounded_sm()
                .hover(|s| s.bg(t.hover))
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| {
                    let s = this.prefs.sort.toggled(SortColumn::Folder);
                    this.set_sort(s, cx);
                }))
                .child(folder_label)
                .when(active, |d| {
                    d.child(svg().path(icon(if sort.ascending { "up" } else { "chevron-down" })).size(px(10.)).text_color(t.text_muted))
                })
                .into_any_element();
            out.insert(at.min(out.len()), folder);
        }
        out
    }

    fn render_this_mac(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id("this-mac")
            .size_full()
            .overflow_y_scroll()
            .p_4()
            .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).text_color(t.text_muted).mb_3().child(tr("Devices and drives")))
            .child(div().flex().flex_wrap().gap_3().children(self.volumes.iter().enumerate().map(|(i, v)| {
                let p = v.mount_point.clone();
                let ep = v.mount_point.clone();
                let ejectable = v.is_external() && v.ejectable;
                let frac = v.used_fraction();
                let icon_el = match icons::icon(&IconKey::Path(v.mount_point.clone()), cx) {
                    Some(im) => img(im).size(px(44.)).into_any_element(),
                    None => svg().path(icon(if v.is_external() { "usb" } else { "drive" })).size(px(40.)).text_color(t.text_muted).into_any_element(),
                };
                div()
                    .id(("vol", i))
                    .w(px(280.))
                    .overflow_hidden()
                    .p_3()
                    .flex()
                    .gap_3()
                    .items_center()
                    .rounded_lg()
                    .border_1()
                    .border_color(t.divider)
                    .hover(|s| s.bg(t.hover))
                    .cursor_pointer()
                    .on_click(cx.listener(move |_, ev: &gpui::ClickEvent, _, cx| {
                        if ev.click_count() >= 1 {
                            cx.emit(FolderEvent::Navigate(p.clone()));
                        }
                    }))
                    .child(icon_el)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .child(div().flex_1().min_w_0().text_sm().text_color(t.text).overflow_hidden().child(fit_text(
                                        if v.read_only { trf("{0} (read-only)", &[&v.name]) } else { v.name.to_string() },
                                    )))
                                    .when(ejectable, |d| {
                                        d.child(
                                            div()
                                                .id(("vol-eject", i))
                                                .flex_none()
                                                .size(px(20.))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .rounded_sm()
                                                .hover(|s| s.bg(t.hover))
                                                .on_click(cx.listener(move |_, _, _, cx| {
                                                    cx.stop_propagation();
                                                    cx.emit(FolderEvent::Eject(ep.clone()));
                                                }))
                                                .child(svg().path(icon("eject")).size(px(12.)).text_color(t.text_muted)),
                                        )
                                    }),
                            )
                            .child(capacity_bar(frac, t))
                            .child(div().text_xs().text_color(t.text_muted).overflow_hidden().child(fit_text(trf(
                                "{0} free of {1}",
                                &[&format::size_human(v.free), &format::size_human(v.total)],
                            ))))
                            .child(div().text_xs().text_color(t.text_faint).overflow_hidden().child(fit_text(v.format.to_string()))),
                    )
            })))
            .into_any_element()
    }

    fn render_message(&self, t: &Theme, msg: String, privacy: bool, cx: &mut Context<Self>) -> AnyElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_3()
            .text_color(t.text_muted)
            .child(svg().path(icon("properties")).size(px(32.)).text_color(t.text_faint))
            .child(div().text_sm().child(msg))
            .when(privacy, |d| {
                d.child(
                    div()
                        .id("grant-access")
                        .px_3()
                        .py_1()
                        .rounded_md()
                        .bg(t.accent)
                        .text_color(t.accent_text)
                        .text_sm()
                        .cursor_pointer()
                        .child(tr("Open Privacy & Security settings"))
                        .on_click(cx.listener(|_, _, _, _| {
                            let _ = zen_mac::open(Path::new(
                                "x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles",
                            ));
                        })),
                )
            })
            .into_any_element()
    }
}

fn drag_preview(files: &DraggedFiles, _: Point<Pixels>, _: &mut Window, cx: &mut App) -> Entity<DragPreview> {
    let label = if files.paths.len() == 1 {
        files.paths[0].file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
    } else {
        trn(files.paths.len() as u64, "{0} item", "{0} items")
    };
    cx.new(|_| DragPreview { label: label.into() })
}

/// Up to three Finder-tag dots (grey outline for colourless tags).
fn tag_dots(tags: &[zen_core::tags::Tag], t: &Theme) -> Option<AnyElement> {
    if tags.is_empty() {
        return None;
    }
    Some(
        div()
            .flex_none()
            .flex()
            .gap(px(2.))
            .children(tags.iter().take(3).map(|tag| {
                let d = div().size(px(8.)).rounded_full();
                match tag.color.rgb() {
                    Some(c) => d.bg(gpui::rgb(c)),
                    None => d.border_1().border_color(t.text_faint),
                }
            }))
            .into_any_element(),
    )
}

fn cell(text: String, w: f32, color: gpui::Hsla) -> impl IntoElement {
    div().w(px(w)).flex_none().overflow_hidden().pr_2().text_color(color).child(fit_text(text))
}

pub fn capacity_bar(frac: f32, t: &Theme) -> impl IntoElement {
    let color = if frac > 0.9 { t.capacity_full } else { t.capacity_fill };
    div()
        .w_full()
        .h(px(5.))
        .rounded_full()
        .bg(t.capacity_track)
        .child(div().h_full().rounded_full().bg(color).w(gpui::relative(frac.clamp(0.0, 1.0))))
}

impl Render for FolderView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(name) = self.rename_next_render.take() {
            cx.defer_in(window, move |this, window, cx| this.begin_rename_named(name, window, cx));
        }
        let t = theme(cx);
        // Tiles per row follow the list's real width (sidebar width, split panes, preview pane).
        let list_w = self.scroll.0.borrow().base_handle.bounds().size.width;
        self.content_width = if list_w > px(0.) { list_w } else { window.viewport_size().width - px(crate::workspace::SIDEBAR_W) };
        let here = self.path.clone();
        let here2 = here.clone();

        let body: AnyElement = if is_this_mac(&self.path) && self.search.is_none() {
            self.render_this_mac(&t, cx)
        } else if let Some(err) = &self.error {
            let privacy = matches!(err, ListError::PermissionDenied(_));
            let msg = match err {
                ListError::PermissionDenied(_) => tr("Zen doesn't have permission to open this folder.").to_string(),
                ListError::NotFound(_) => tr("This folder no longer exists.").to_string(),
                other => other.to_string(),
            };
            self.render_message(&t, msg, privacy, cx)
        } else if self.rows.is_empty() && !self.loading {
            let msg = match &self.search {
                Some(s) if s.running => tr("Searching…").to_string(),
                Some(s) => s.error.clone().unwrap_or_else(|| tr("No items match your search.").into()),
                None => tr("This folder is empty.").into(),
            };
            self.render_message(&t, msg, false, cx)
        } else if let Some(size) = self.prefs.mode.icon_px() {
            let per_row = self.items_per_row();
            let items: Vec<usize> = self.rows.iter().filter_map(|r| if let Row::Item(i) = r { Some(*i) } else { None }).collect();
            let row_count = items.len().div_ceil(per_row);
            let items = Arc::new(items);
            uniform_list(
                "icons",
                row_count,
                cx.processor(move |this, range: std::ops::Range<usize>, window, cx| {
                    let t = theme(cx);
                    let focused = this.focus.contains_focused(window, cx);
                    range
                        .map(|r| {
                            let start = r * per_row;
                            let end = (start + per_row).min(items.len());
                            div()
                                .px_3()
                                .py_1()
                                .flex()
                                .gap_1()
                                .children((start..end).map(|k| this.render_tile(items[k], size, &t, focused, cx)))
                        })
                        .collect()
                }),
            )
            .track_scroll(self.scroll.clone())
            .flex_1()
            .into_any_element()
        } else {
            uniform_list(
                "rows",
                self.rows.len(),
                cx.processor(|this, range: std::ops::Range<usize>, window, cx| {
                    let t = theme(cx);
                    let focused = this.focus.contains_focused(window, cx);
                    range.map(|ix| this.render_row(ix, &t, focused, cx)).collect()
                }),
            )
            .track_scroll(self.scroll.clone())
            .flex_1()
            .into_any_element()
        };

        div()
            .id("folder-view")
            .key_context("FolderView")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(t.bg)
            .on_action(cx.listener(Self::open_selected))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::select_next))
            .on_action(cx.listener(Self::select_prev))
            .on_action(cx.listener(Self::select_next_ext))
            .on_action(cx.listener(Self::select_prev_ext))
            .on_action(cx.listener(Self::select_first))
            .on_action(cx.listener(Self::select_last))
            .on_action(cx.listener(Self::cancel))
            .on_action(cx.listener(Self::quick_look))
            .on_key_down(cx.listener(Self::on_key_down))
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                if this.marquee.is_some() {
                    if ev.pressed_button == Some(MouseButton::Left) {
                        this.update_marquee(ev.position, cx);
                    } else {
                        this.marquee = None;
                        cx.notify();
                    }
                }
                if let Some((col, start_x, start_w)) = this.resizing {
                    let w = (start_w + f32::from(ev.position.x - start_x)).clamp(60., 1200.);
                    this.columns[col] = w;
                    cx.notify();
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| {
                if this.marquee.take().is_some() {
                    cx.notify();
                }
                if this.resizing.take().is_some() {
                    cx.emit(FolderEvent::ColumnsChanged(this.columns, this.col_order));
                }
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                // Click on empty space clears the selection.
                window.focus(&this.focus);
                if std::mem::take(&mut this.item_hit) {
                    return;
                }
                this.begin_marquee(ev.position, ev.modifiers.platform);
                if ev.modifiers.platform {
                    return;
                }
                if !this.selection.is_empty() {
                    this.selection.clear();
                    cx.emit(FolderEvent::Changed);
                    cx.notify();
                }
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                window.focus(&this.focus);
                this.selection.clear();
                cx.emit(FolderEvent::ContextMenu { position: ev.position, on_item: false });
            }))
            .on_drag_move::<DraggedFiles>(cx.listener(|this, ev: &gpui::DragMoveEvent<DraggedFiles>, window, cx| {
                // Leaving the window hands the drag to macOS so files can be dropped in other apps.
                let p = ev.event.position;
                let size = window.viewport_size();
                if p.x < px(0.) || p.y < px(0.) || p.x > size.width || p.y > size.height {
                    let paths = ev.drag(cx).paths.clone();
                    if zen_mac::drag::begin_file_drag(&paths) {
                        cx.stop_active_drag(window);
                        this.drop_hover = None;
                        cx.notify();
                    }
                }
            }))
            .on_drop(cx.listener(move |_, files: &DraggedFiles, window, cx| {
                if files.paths.iter().all(|p| p.parent() == Some(here.as_path())) {
                    return; // dropped back where it came from
                }
                let force_copy = window.modifiers().alt;
                cx.emit(FolderEvent::Drop { paths: files.paths.clone(), dest: here.clone(), force_copy });
            }))
            .on_drop(cx.listener(move |_, ext: &ExternalPaths, window, cx| {
                let force_copy = window.modifiers().alt;
                cx.emit(FolderEvent::Drop { paths: ext.paths().to_vec(), dest: here2.clone(), force_copy });
            }))
            .when(self.prefs.mode == ViewMode::Details && (!is_this_mac(&self.path) || self.search.is_some()) && self.error.is_none(), |d| {
                d.child(self.render_header(&t, cx))
            })
            .when(self.loading && self.rows.is_empty(), |d| {
                d.child(div().p_4().text_sm().text_color(t.text_faint).child(tr("Loading…")))
            })
            .child(body)
            .children(self.render_marquee(&t))
    }
}
