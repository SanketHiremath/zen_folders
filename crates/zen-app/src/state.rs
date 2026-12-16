//! Persisted app state: tabs, pinned folders, view preferences, column widths.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use zen_core::{GroupBy, SortSpec};

pub const SIDEBAR_MIN: f32 = 160.;
pub const SIDEBAR_MAX: f32 = 420.;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ViewMode {
    #[default]
    Details,
    List,
    IconsSmall,
    IconsMedium,
    IconsLarge,
}

impl ViewMode {
    pub fn icon_px(self) -> Option<f32> {
        match self {
            ViewMode::IconsSmall => Some(32.),
            ViewMode::IconsMedium => Some(64.),
            ViewMode::IconsLarge => Some(96.),
            _ => None,
        }
    }
}

/// Two tabs side by side: `left` and `right` tab indices, divider at `ratio` of the width.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct SplitState {
    pub left: usize,
    pub right: usize,
    pub ratio: f32,
}

/// Right-hand pane (Windows View ▸ Preview pane / Details pane).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum RightPane {
    #[default]
    Off,
    Preview,
    Details,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FolderPrefs {
    pub mode: ViewMode,
    pub sort: SortSpec,
    pub group: GroupBy,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct AppState {
    pub tabs: Vec<PathBuf>,
    pub active_tab: usize,
    pub pins: Vec<PathBuf>,
    pub show_hidden: bool,
    pub show_extensions: bool,
    /// Name, Date modified, Type, Size.
    pub columns: [f32; 4],
    /// Display order of the Details columns (logical indices).
    pub column_order: [usize; 4],
    pub default_prefs: FolderPrefs,
    pub folders: HashMap<PathBuf, FolderPrefs>,
    pub right_pane: RightPane,
    pub pane_width: f32,
    /// Check GitHub for new versions at launch and daily.
    pub auto_update: bool,
    pub skipped_version: Option<String>,
    pub last_update_check: Option<u64>,
    pub update_etag: Option<String>,
    /// v1.1 single split (read for migration only).
    pub split: Option<SplitState>,
    /// Grouped split-view tab pairs (tab indices at save time).
    pub splits: Vec<SplitState>,
    /// Navigation pane width (px).
    pub sidebar_width: f32,
    pub appearance: crate::appearance::Appearance,
    pub language: crate::appearance::LanguageChoice,
    /// The version whose "What's new" has been shown or skipped.
    pub last_seen_version: Option<String>,
}

impl Default for AppState {
    fn default() -> Self {
        let home = zen_core::paths::home();
        Self {
            tabs: vec![home.clone()],
            active_tab: 0,
            pins: ["", "Desktop", "Documents", "Downloads"]
                .iter()
                .map(|s| if s.is_empty() { home.clone() } else { home.join(s) })
                .collect(),
            show_hidden: false,
            show_extensions: true,
            columns: [300., 150., 150., 90.],
            column_order: [0, 1, 2, 3],
            default_prefs: FolderPrefs::default(),
            folders: HashMap::new(),
            right_pane: RightPane::Off,
            pane_width: 340.,
            auto_update: true,
            skipped_version: None,
            last_update_check: None,
            update_etag: None,
            split: None,
            splits: Vec::new(),
            sidebar_width: crate::workspace::SIDEBAR_W,
            appearance: Default::default(),
            language: Default::default(),
            last_seen_version: None,
        }
    }
}

impl AppState {
    /// `$ZEN_STATE` overrides the location (used for testing and multiple profiles).
    pub fn path() -> PathBuf {
        if let Some(p) = std::env::var_os("ZEN_STATE") {
            return PathBuf::from(p);
        }
        dirs::data_dir()
            .unwrap_or_else(|| zen_core::paths::home().join("Library/Application Support"))
            .join("zen")
            .join("state.json")
    }

    /// Loads state; a corrupt file is moved aside to `state.json.bak` and defaults are used.
    pub fn load_from(path: &Path) -> Self {
        match std::fs::read(path) {
            Ok(bytes) => match serde_json::from_slice::<AppState>(&bytes) {
                Ok(s) => s.sanitized(),
                Err(_) => {
                    let _ = std::fs::rename(path, path.with_extension("json.bak"));
                    Self::default()
                }
            },
            Err(_) => Self::default(),
        }
    }

    fn sanitized(mut self) -> Self {
        if self.tabs.is_empty() {
            self.tabs.push(zen_core::paths::home());
        }
        self.active_tab = self.active_tab.min(self.tabs.len() - 1);
        let mut seen = self.column_order;
        seen.sort_unstable();
        if seen != [0, 1, 2, 3] {
            self.column_order = [0, 1, 2, 3];
        }
        self.pane_width = self.pane_width.clamp(220., 900.);
        self.sidebar_width = self.sidebar_width.clamp(SIDEBAR_MIN, SIDEBAR_MAX);
        if let Some(s) = self.split.take() {
            self.splits.push(s);
        }
        let n = self.tabs.len();
        let mut used = std::collections::HashSet::new();
        self.splits.retain(|s| s.left != s.right && s.left < n && s.right < n && used.insert(s.left) && used.insert(s.right));
        for s in &mut self.splits {
            s.ratio = s.ratio.clamp(0.2, 0.8);
        }
        for w in &mut self.columns {
            *w = w.clamp(60., 1200.);
        }
        self
    }

    /// Atomic write: temp file + rename.
    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        let bytes = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        std::fs::write(&tmp, bytes)?;
        std::fs::rename(&tmp, path)
    }

    pub fn prefs_for(&self, p: &Path) -> FolderPrefs {
        self.folders.get(p).copied().unwrap_or(self.default_prefs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_corrupt_recovery() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("zen/state.json");
        let s = AppState {
            show_hidden: true,
            tabs: vec!["/tmp".into(), "/usr".into()],
            active_tab: 1,
            ..Default::default()
        };
        s.save_to(&p).unwrap();
        let l = AppState::load_from(&p);
        assert!(l.show_hidden);
        assert_eq!(l.active_tab, 1);

        std::fs::write(&p, b"{not json").unwrap();
        let l = AppState::load_from(&p);
        assert!(!l.show_hidden);
        assert!(p.with_extension("json.bak").exists());
    }

    #[test]
    fn milestone1_state_still_loads() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("state.json");
        std::fs::write(&p, br#"{"tabs":["/tmp"],"show_hidden":true}"#).unwrap();
        let s = AppState::load_from(&p);
        assert!(s.show_hidden);
        assert_eq!(s.right_pane, RightPane::Off);
        assert_eq!(s.pane_width, 340.);
    }

    #[test]
    fn sanitizes() {
        let mut s = AppState::default();
        s.tabs.clear();
        s.active_tab = 9;
        s.columns = [1., 99999., 100., 100.];
        let s = s.sanitized();
        assert_eq!(s.tabs.len(), 1);
        assert_eq!(s.active_tab, 0);
        assert_eq!(s.columns[0], 60.);
    }
}
